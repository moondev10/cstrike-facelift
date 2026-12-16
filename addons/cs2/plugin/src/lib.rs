//! The CS2 layer as a plugin of the game ([`cs_plugin::Plugin`]), asked for with `CS2_MODELS`
//! (or `CS2_KNIFE`): everything of CS2 the game shows, read from the installed CS2. The plugin
//! itself is the wiring: it holds the layer's parts, each a crate of its own, hands them what
//! the game tells its plugins, and puts what they draw in the frame.
//!
//! - CS2's weapon and knife models in place of the view model (`cs2-models`, drawn by
//!   `cs2-render`; [`view`]), inspected with `+lookatweapon` or the flashlight key, moved by
//!   CS2's own view model motion; each recoil kick eased into the view ([`punch`]);
//! - the teams' CS2 agents in place of the player models, posed by the 1.6 animation, and
//!   CS2's weapons in the world ([`bodies`]);
//! - the map's world lit as CS2 lights its maps, CS2's decals where the bullets hit it, CS2's
//!   post-processing with its scope and its flashbang blinding (`cs2-goldsrc`; [`world`]);
//! - CS2's effects (`cs2-effects`): muzzle flashes, shell casings, grenade explosions, smoke
//!   grenades, the weather and what it does to the gun;
//! - CS2's HUD (`cs2-gamehud`, drawn by `cs2-hud`) and its crosshair (drawn by CS2's own
//!   program, `cs2-render`) in place of the original's;
//! - CS2's main menu with its scene and intro movie, its pause menu and the loadout menu
//!   (`cs2-frontend`, drawn by `cs2-menu`; F6 or `cs2_menu`), the loadout kept in the game's
//!   config folder;
//! - CS2's sounds (`cs2-sound`, played by `cs2-audio`) in place of the original's;
//! - CS2's look for the game UI's dialogs (`cs2-vgui`: options, server browser, console).
//!
//! Besides CS2's own: the sounds a server plays a joining player are left out ([`quiet`]).
//!
//! What the layer loads ahead of the frames, and when, is in [`precache`]; what the settings
//! switch, in [`switches`].

mod bodies;
mod precache;
mod punch;
mod quiet;
mod retexture;
mod switches;
mod view;
mod world;

use std::rc::Rc;
use std::sync::Arc;

use cs_client::hud::{ChatPrint, Hud, HudElement, HudEngine, HudLayer, MenuAction, MenuInput};
use cs_plugin::{GameMenu, Host, HudInputs, InputContext, Plugin, PluginAudio, RenderFrame, Stage, Takeover, VideoNeeds};
use cs2_effects::Effects;
use cs2_frontend::Frontend;
use cs2_gamehud::Cs2Hud;
use cs2_level::Scene;
use cs2_models::Layer;
use gs_assets::MapAssets;
use gs_console::{Args, Console};
use gs_draw::Screen;
use gs_fs::FileSystem;
use gs_render::Renderer;
use winit::event::{MouseScrollDelta, WindowEvent};
use winit::keyboard::ModifiersState;

use switches::{GRENADES, LEGS, SCOPE, WORLD};

/// The plugin when it is asked for: `CS2_MODELS` set (not `0`) or `CS2_KNIFE` naming a knife.
pub fn load() -> Option<Box<dyn Plugin>> {
    let asked = std::env::var("CS2_MODELS").is_ok_and(|v| !v.is_empty() && v != "0") || std::env::var("CS2_KNIFE").is_ok_and(|n| !n.is_empty());
    asked.then(|| Box::new(Cs2::default()) as Box<dyn Plugin>)
}

#[derive(Default)]
struct Cs2 {
    /// The CS2 models, drawn in place of the view model; `None` when the CS2 install did not
    /// load (the layer's other parts then stay off too).
    layer: Option<Layer>,
    /// CS2's post-processing of the CS2 layers' high-range light into the frame.
    post: Option<Arc<cs2_goldsrc::Post>>,
    /// CS2's menus: the main and pause menu, the loadout menu, the intro movie, the main
    /// menu's scene.
    frontend: Option<Frontend>,
    /// CS2's HUD.
    hud: Option<Cs2Hud>,
    /// CS2's effects in the world: muzzle flashes, shells, grenades, smokes, the weather.
    effects: Option<Effects>,
    /// The level's map drawn as a CS2 scene; `None` without the CS2 layer or a world.
    world: Option<Scene>,
    /// Whether the last frame drew the CS2 scene (the bullets' impacts take CS2's decals then).
    world_drawn: bool,
    /// The map's textures other plugins draw instead, made the scene's materials.
    retexturing: retexture::Retexturing,
    /// The inspect's and the reload's keys.
    keys: view::Keys,
    /// The modifier keys held (the chat entry's Ctrl and Shift).
    modifiers: ModifiersState,
    /// What the sounds hear of the view model and the teams.
    sounds: cs2_sound::Shared,
    /// The agents whose voices the sounds were last told (Terrorists', CTs').
    voiced: [String; 2],
    /// The local player's team at the last HUD update (`TeamInfo`: 1 T, 2 CT), whose players
    /// glow when [`switches::GLOW_TEAMMATES`] is on.
    local_team: Option<i32>,
    /// The engine's light at the view model was under [`view::VIEW_MODEL_MIN_LIGHT`] last frame.
    view_model_dark: bool,
    /// `cs2_where`: log the view model's place and the engine's light there at the next frame.
    where_asked: bool,
    /// [`switches::TARGET_ID`] was on at the last HUD update: CS2's target ID stands in for the
    /// status bar's player ID.
    target_id: bool,
    /// [`SCOPE`] was on at the last frame drawn: CS2's scope stands in for the HUD's.
    scope: bool,
    /// [`GRENADES`] was on at the last frame drawn, and how old the flash blinding the view was
    /// then.
    grenades: bool,
    flash_age: Option<f32>,
    /// [`LEGS`] or [`switches::OWN_SHADOW`] asked, at the last frame drawn, for the body of the
    /// player the view looks out of.
    unseen_body: bool,
    /// The view's recoil, eased in ([`punch`]).
    punch: punch::Ease,
    /// The view's share of the recoil ([`punch::Tracking`]), and whether CS2's crosshair showed
    /// where the shots go at the last frame drawn.
    tracking: punch::Tracking,
    recoil_shown: bool,
    /// What has been loaded ahead of the frames ([`precache`]).
    precache: precache::Precache,
    /// CS2's crosshair, drawn by its own program; `None` when it cannot be built.
    crosshair: Option<cs2_gamehud::crosshair::Drawer>,
    /// The local player's gun as the crosshair reads it, from the last frame drawn; that frame's
    /// time and length.
    aim: Option<cs2_gamehud::crosshair::Aim>,
    realtime: f64,
    frametime: f32,
    /// The settings' crosshair preview: its clock (from its first frame), what it keeps from
    /// frame to frame, its shapes as laid out and as last given to the menu.
    preview_clock: Option<(std::time::Instant, f64)>,
    preview_state: cs2_gamehud::crosshair::State,
    preview_params: cs2_render::crosshair::Params,
    preview: Arc<cs2_render::crosshair::Params>,
}

/// The CS2 models with the saved loadout; `CS2_KNIFE` (`karambit` or `knife_karambit`) sets both
/// teams' knife over the loadout file's.
fn layer(device: &wgpu::Device, queue: &wgpu::Queue, renderer: &Renderer, fs: &FileSystem) -> Option<Layer> {
    let named = std::env::var("CS2_KNIFE").ok().filter(|n| !n.is_empty());
    let mut loadout = fs.read(&cs2_frontend::loadout_file()).map(|d| cs2_items::Loadout::parse(&String::from_utf8_lossy(&d))).unwrap_or_default();
    if let Some(n) = named {
        let knife = if n.starts_with("knife_") { n } else { format!("knife_{n}") };
        for team in &mut loadout.teams {
            team.knife.clone_from(&knife);
        }
    }
    let language = fs.language().unwrap_or("english");
    Layer::new(device, queue, (cs2_render::post::FORMAT, renderer.depth_format()), cs2_render::post::samples(), loadout, language).map_err(|e| log::warn!("CS2 layer: {e}")).ok()
}

impl Plugin for Cs2 {
    fn name(&self) -> &'static str {
        "cs2"
    }

    /// Vulkan, over a choice of another. The models need 32 sampled textures a shader stage,
    /// which OpenGL does not give. Direct3D 12 compiles shaders with FXC (shader model 5.1):
    /// CS2's `spritecard` vertex programs use wave operations it does not have
    /// (`WaveActiveBitOr`: every particle), it cannot unroll the light loops of the map's
    /// foliage, complex and glass programs nor the AO proxies' (the game stopped there), and
    /// each smoke program takes it half a minute. CS2's HUD blends in linear light, as Panorama
    /// blends. The view is drawn at CS2's own 4× samples and resolved by its post-processing.
    fn video_needs(&self) -> VideoNeeds {
        VideoNeeds { unsupported: vec![wgpu::Backend::Gl, wgpu::Backend::Dx12], preferred: vec![wgpu::Backend::Vulkan], linear_blending: true, own_multisampling: true }
    }

    /// The inspect (as CS2's `+lookatweapon`), the loadout menu, the view model's placement, the
    /// crosshair and the HUD colour: client-side only, hidden from the server.
    fn register(&self, console: &mut Console) {
        switches::register(console);
    }

    /// The game UI's scheme in CS2's colours and Stratum2, and its icons (`cs2-vgui`).
    fn game_files(&mut self, fs: &FileSystem) -> Vec<(String, Vec<u8>)> {
        cs2_vgui::files(fs)
    }

    /// Stratum2 from the installed CS2, which that scheme names.
    fn fonts(&mut self) -> Vec<Vec<u8>> {
        cs2_vgui::fonts()
    }

    fn vgui_skin(&mut self) -> Option<Box<dyn gs_vgui::skin::Skin>> {
        Some(Box::new(cs2_vgui::Cs2Skin::default()))
    }

    /// The layer and what draws with it, at the antialiasing and the shadow maps' size the last
    /// session saved ([`switches::MSAA`], [`switches::SHADOWS`]).
    fn start(&mut self, host: &Host, renderer: &Renderer) {
        let config = host.fs.read("config.cfg").unwrap_or_default();
        let saved = |(name, _): (&str, &str)| switches::saved(&config, name).unwrap_or_default();
        cs2_render::post::set_samples(switches::msaa_samples(&saved(switches::MSAA)));
        cs2_render::shadows::set_size(switches::shadow_size(&saved(switches::SHADOWS)));
        log::info!("CS2 layer: {}x samples, {}-texel sun shadow maps", cs2_render::post::samples(), cs2_render::shadows::size());
        self.layer = layer(host.device, host.queue, renderer, host.fs);
        if let Some(layer) = self.layer.as_mut() {
            precache::Precache::start(layer);
        }
        self.post = self.layer.as_ref().map(|l| Arc::new(cs2_goldsrc::Post { post: cs2_render::post::Post::new(host.device, host.queue, l.shadows()), format: renderer.color_format() }));
        let language = host.fs.language().unwrap_or("english");
        self.frontend = self.layer.as_ref().map(|_| Frontend::new(host, renderer, language, switches::SWITCHES));
        self.hud = self.layer.as_ref().map(|_| Cs2Hud::spawn(language, host.device, host.queue));
        self.effects = self.layer.as_ref().map(|l| Effects::new(host.device, host.queue, renderer, l.vpk()));
        self.crosshair = self.layer.as_ref().and_then(|_| cs2_gamehud::crosshair::Drawer::new(host.device, host.queue));
    }

    /// The level's world for [`WORLD`], with the CS2 layer, and what a level loads ahead.
    fn level(&mut self, host: &Host, map: &MapAssets, renderer: &Renderer) {
        self.world = self.layer.as_ref().and_then(|l| Scene::new(host.device, host.queue, renderer, map, l.shadows()));
        self.retexturing.level();
        if let (Some(layer), Some(effects)) = (self.layer.as_mut(), self.effects.as_mut()) {
            self.precache.level(host, layer, effects, self.world.as_ref());
        }
    }

    /// The scene's materials made anew of the textures drawn instead, put in a couple a frame.
    fn frame(&mut self, host: &Host, _client: &cs_plugin::ClientFrame) {
        if let Some(world) = &self.world {
            self.retexturing.put(world, host.queue);
        }
    }

    fn world_images_shown(&mut self, _host: &Host, images: &[cs_plugin::WorldImage]) {
        if let Some(world) = &self.world {
            self.retexturing.take(world, images);
        }
    }

    /// The flashlight key inspects the gun as in CS2 (`impulse 100` stays local);
    /// `+lookatweapon` does it on any key. None of these reaches the server. `+reload` also
    /// ends an inspect, and goes on to the engine.
    fn command(&mut self, args: &Args) -> bool {
        if self.layer.is_none() {
            return false;
        }
        if let Some(taken) = self.keys.command(args) {
            return taken;
        }
        match args.arg(0).to_ascii_lowercase().as_str() {
            "cs2_menu" => {
                if let Some(frontend) = self.frontend.as_mut() {
                    frontend.toggle_loadout();
                }
            }
            "cs2_where" => self.where_asked = true,
            _ => return false,
        }
        true
    }

    /// The sounds the server has the client play as it joins, left out ([`quiet`]).
    fn server_text(&mut self, cvars: &gs_console::cvar::Cvars, text: &str, entered: Option<f32>) -> Option<String> {
        self.layer.as_ref()?;
        quiet::server_text(cvars, text, entered)
    }

    /// CS2's crosshair once its program is built; the HUD's elements while CS2's HUD does (the
    /// status bar's player ID while [`switches::TARGET_ID`] is on).
    fn replaces(&self, element: HudElement) -> bool {
        match element {
            HudElement::Crosshair => self.crosshair.is_some(),
            HudElement::StatusBar => self.hud.is_some() && self.target_id,
            HudElement::SniperScope => self.post.is_some() && self.scope,
            _ => self.hud.is_some(),
        }
    }

    fn motd_page_rect(&self) -> Option<(i32, i32, i32, i32)> {
        self.hud.as_ref().and_then(Cs2Hud::motd_page_rect)
    }

    fn suppresses(&self, element: HudElement) -> bool {
        element == HudElement::SpectatorMenu && self.hud.as_ref().is_some_and(Cs2Hud::in_team)
    }

    fn user_message(&mut self, hud: &Hud, eng: &dyn HudEngine, name: &str, data: &[u8]) {
        cs2_sound::message(&self.sounds, name, data);
        if let Some(cs2) = self.hud.as_mut() {
            cs2.message(name, data, hud.local_index(eng));
        }
    }

    fn chat_line(&mut self, print: &ChatPrint) {
        if let Some(cs2) = self.hud.as_mut() {
            cs2.chat_line(print);
        }
    }

    fn menu_input(&mut self, host: &Host, element: HudElement, input: &MenuInput) -> MenuAction {
        match self.hud.as_mut() {
            Some(cs2) if element == HudElement::BuyMenu => {
                if cs2.buy_input(input, &mut |command| host.command(command)) {
                    MenuAction::Close
                } else {
                    MenuAction::Stay
                }
            }
            Some(cs2) if element == HudElement::TeamMenu => cs2.team_input(input),
            Some(cs2) if element == HudElement::SpectatorMenu => cs2.spec_input(input),
            Some(cs2) if matches!(element, HudElement::ClassMenu | HudElement::TextWindow) => cs2.window_input(input),
            _ => MenuAction::Stay,
        }
    }

    fn update_hud(&mut self, host: &Host, hud: &Hud, eng: &dyn HudEngine, inputs: &HudInputs) {
        let teams = hud.players.iter().map(|p| p.teamnumber).collect();
        let local = hud.local_index(eng).and_then(|i| hud.players.get(i));
        let mut link = self.sounds.borrow_mut();
        link.teams = teams;
        link.local_dead = local.is_some_and(|p| matches!(p.teamnumber, 1 | 2) && p.dead);
        self.local_team = local.map(|p| p.teamnumber);
        if let (Some(layer), Some(local)) = (self.layer.as_mut(), local) {
            self.precache.held(layer, local.teamnumber, inputs.weapons);
        }
        // The agents' voices for the radio, again when the loadout's agents change.
        if let Some(layer) = self.layer.as_mut() {
            let agents = [cs2_items::loadout::T, cs2_items::loadout::CT].map(|t| layer.loadout().teams[t].agent.clone());
            if agents != self.voiced {
                link.voices = [cs2_items::loadout::T, cs2_items::loadout::CT].map(|t| layer.agent_voices(t));
                self.voiced = agents;
            }
        }
        drop(link);
        self.target_id = eng.cvar(switches::TARGET_ID.0) != 0.0;
        let Some(cs2) = self.hud.as_mut() else { return };
        let localize = |token: &str| host.localize(token);
        let layer_inputs = cs2_gamehud::Inputs {
            weapons: inputs.weapons,
            weapon: inputs.weapon,
            rebuy_key: (inputs.key_for)("rebuy"),
            autobuy_key: (inputs.key_for)("autobuy"),
            ammo_keys: [(inputs.key_for)("buyammo1"), (inputs.key_for)("buyammo2")],
            localize: &localize,
            localizer: host.localize,
            chat: inputs.chat.clone(),
            loadout: self.layer.as_ref().map(Layer::loadout),
            ours: inputs.ours,
            server: inputs.server,
            target_id: self.target_id,
            player_counts: eng.cvar(switches::PLAYER_COUNTS.0) != 0.0,
        };
        cs2.send(hud, eng, host.fs, host.size, &layer_inputs);
    }

    /// CS2's main menu, or its pause menu in a level, while GameUI shows: its buttons run the game
    /// menu's commands, the loadout tab opens the loadout menu.
    fn game_menu(&mut self, host: &Host, menu: &mut GameMenu) -> bool {
        let (Some(frontend), Some(layer)) = (self.frontend.as_mut(), self.layer.as_mut()) else { return false };
        // The settings' preview (`CCSGO_CrosshairPreview`): the crosshair about its centre, the
        // player's gun aiming in a level, animated while its dynamic preview is on.
        let (start, last) = *self.preview_clock.get_or_insert((std::time::Instant::now(), 0.0));
        let time = start.elapsed().as_secs_f64();
        self.preview_clock = Some((start, time));
        let mut settings = cs2_gamehud::crosshair::Settings::read(&|name| host.cvar(name));
        settings.rescale(host.size.1);
        let h = host.size.1 as f32;
        let frame = cs2_gamehud::crosshair::Frame {
            center: [0.0, 0.0],
            screen_height: h,
            scale: h / 1080.0,
            friendly: false,
            preview: true,
            animate: frontend.dynamic_preview(),
            time,
            frametime: (time - last) as f32,
            aim: self.aim.filter(|_| menu.in_game),
        };
        cs2_gamehud::crosshair::build(&settings, &frame, &mut self.preview_state, &mut self.preview_params);
        if *self.preview != self.preview_params {
            self.preview = Arc::new(self.preview_params.clone());
        }
        frontend.game_menu(host, menu, layer, self.post.is_some(), &self.preview);
        true
    }

    /// The game menu as last drawn; the loadout menu opened from it in its place.
    fn draw_game_menu(&mut self, renderer: &mut Renderer, screen: &mut Screen) {
        if let Some(frontend) = self.frontend.as_mut() {
            frontend.draw_game_menu(renderer, screen, &mut self.sounds.borrow_mut().ui);
        }
    }

    /// The CS2 HUD's fixed elements: the original's text (the server's messages, the status
    /// bar) keeps clear of them.
    fn hud_boxes(&self) -> Vec<[i32; 4]> {
        self.hud.as_ref().map(Cs2Hud::boxes).unwrap_or_default()
    }

    /// The HUD's elements at `layer`; the loadout menu over the viewport's.
    fn draw_hud(&mut self, renderer: &mut Renderer, screen: &mut Screen, layer: HudLayer) {
        if let Some(cs2) = self.hud.as_mut() {
            cs2.receive(renderer);
            cs2.draw(screen, layer);
            self.sounds.borrow_mut().ui.extend(cs2.take_sounds());
        }
        if layer == HudLayer::Viewport
            && let Some(frontend) = self.frontend.as_mut()
        {
            frontend.draw_loadout(renderer, screen, &mut self.sounds.borrow_mut().ui);
        }
    }

    /// CS2's crosshair at the screen's centre (`CSGOCrosshair`'s layer), its sizes those of the
    /// screen's height ([`Cs2::render`] writes them back).
    fn draw_crosshair(&mut self, renderer: &mut Renderer, screen: &mut Screen, cvars: &gs_console::cvar::Cvars) {
        let Some(crosshair) = self.crosshair.as_mut() else { return };
        let mut settings = cs2_gamehud::crosshair::Settings::read(&|name| cvars.value(name));
        settings.rescale(screen.height);
        self.recoil_shown = settings.recoil && self.aim.is_some();
        let (w, h) = (screen.width as f32, screen.height as f32);
        let frame = cs2_gamehud::crosshair::Frame {
            center: [(w * 0.5).floor(), (h * 0.5).floor()],
            screen_height: h,
            scale: h / 1080.0,
            friendly: false,
            preview: false,
            animate: false,
            time: self.realtime,
            frametime: self.frametime,
            aim: self.aim,
        };
        crosshair.draw(renderer, screen, &settings, &frame);
    }

    /// The view's punch: eased in, and CS2's share of it while CS2's crosshair shows where the
    /// shots go (the crosshair climbing with the spray by the rest).
    fn view_punch(&mut self, cvars: &gs_console::cvar::Cvars, punch: [f32; 3], frametime: f32) -> [f32; 3] {
        let eased = self.punch.view(cvars.value(punch::SWITCH.0) != 0.0, punch, frametime);
        self.tracking.view(std::mem::take(&mut self.recoil_shown), eased, frametime)
    }

    /// A stock view model the layer has a CS2 model for, or, for a server's own model of the
    /// weapon held, that weapon's stock one (whose sequences name the server's by index).
    fn view_model_stand_in(&self, path: &str, weapon: Option<i32>) -> Option<String> {
        let layer = self.layer.as_ref()?;
        if layer.replaces(path) {
            return Some(path.to_owned());
        }
        layer.stock_view_model(path, weapon?)
    }

    /// What CS2 does in place of the engine's.
    fn takes(&self, what: Takeover) -> bool {
        match what {
            // CS2's muzzle flashes (the view model's and the players' guns') and its shells
            // (`cs2-effects`).
            Takeover::ViewModelFlashes | Takeover::WorldFlashes | Takeover::ViewModelShells => self.effects.is_some(),
            // CS2's weather in place of the engine's raindrops and snowflakes.
            Takeover::Weather => self.effects.is_some() && self.world.is_some(),
            // CS2's smokes where the smoke grenades go off, while its world is drawn.
            Takeover::GrenadeSmokes => self.effects.as_ref().is_some_and(Effects::smokes) && self.world_drawn,
            // The legs or the shadow of the player the view looks out of, when switched on.
            Takeover::UnseenBody => self.unseen_body,
            // The grenades' bursts, when switched on ([`GRENADES`]).
            Takeover::GrenadeExplosions => self.effects.is_some() && self.grenades,
            // CS2's blinding in place of a flashbang's white fade, when switched on.
            Takeover::ScreenFlash => self.post.is_some() && self.grenades,
            // CS2's decals on the CS2 scene where the bullets hit the world, while it is drawn.
            Takeover::ImpactDecals => self.world_drawn,
            // CS2's blood of hits, once its systems loaded (at the first level).
            Takeover::Blood => self.effects.as_ref().is_some_and(Effects::bleeds),
        }
    }

    /// CS2's explosion of an HE grenade in the air (its systems loaded).
    fn explosion(&self, d: &cs_plugin::Detonation) -> bool {
        self.effects.as_ref().is_some_and(|e| e.explodes(d))
    }

    /// The scene behind this frame's main menu (`cs2-frontend`).
    fn menu_scene(&mut self, host: &Host, size: (u32, u32)) -> Option<cs_plugin::MenuScene> {
        let (frontend, layer, post) = (self.frontend.as_mut()?, self.layer.as_mut()?, self.post.as_ref()?);
        frontend.menu_scene(host, layer, post, size)
    }

    /// The world lit the CS2 way when switched on, CS2's weather and smokes, CS2's view model
    /// in place of the engine's (the one the layer named a stand-in for) with its muzzle
    /// flashes and shells, the grenades' bursts, and the teams' agents and CS2's weapons in
    /// place of the engine's models when switched on.
    fn render(&mut self, host: &Host, frame: &mut RenderFrame) {
        let lit = self.world.is_some() && host.cvar(WORLD.0) != 0.0;
        self.scope = host.cvar(SCOPE.0) != 0.0;
        self.grenades = host.cvar(GRENADES.0) != 0.0;
        self.unseen_body = self.layer.is_some() && (host.cvar(LEGS.0) != 0.0 || self.own_shadow(host));
        self.post_process(host, frame, lit);
        self.draw_world(host, frame, lit);
        let fired = match (self.effects.as_mut(), self.layer.as_ref()) {
            (Some(effects), Some(layer)) => Some(effects.world(host, layer, self.world.as_ref(), lit, frame)),
            _ => None,
        };
        if let Some(draw) = self.view_model(host, frame) {
            frame.take_view_model();
            frame.draw(Stage::ViewModel, draw);
        } else if self.layer.as_ref().is_some_and(Layer::view_model_loading) {
            // CS2's is loading: the engine's does not show in its place meanwhile.
            frame.take_view_model();
        }
        if let (Some(effects), Some(layer), Some(fired)) = (self.effects.as_mut(), self.layer.as_mut(), fired.as_ref()) {
            effects.bursts(host, layer, self.world.as_ref(), lit, frame, fired);
        }
        // CS2's weapons before the players: the legs, the last of these, are not come through
        // by a gun on the ground drawn after them.
        self.world_weapons(host, frame);
        self.player_models(host, frame);
        self.crosshair_frame(host, frame);
    }

    /// The menus take the keyboard and mouse while they have them; CS2's chat entry edits the
    /// open line its own way (a caret, a selection, the clipboard) and the wheel scrolls its
    /// history. The keys going down and up tell how long the flashlight key is held.
    fn input(&mut self, _host: &Host, event: &WindowEvent, cx: &mut InputContext) -> bool {
        self.keys.event(event);
        if let WindowEvent::ModifiersChanged(modifiers) = event {
            self.modifiers = modifiers.state();
        }
        if self.frontend.as_mut().is_some_and(|frontend| frontend.input(event, cx.key, cx.cursor)) {
            return true;
        }
        if self.hud.as_mut().is_some_and(|cs2| cs2.scoreboard_input(event, cx.cursor)) {
            return true;
        }
        let (Some(cs2), Some(line)) = (self.hud.as_mut(), cx.chat.as_mut()) else { return false };
        match event {
            WindowEvent::MouseWheel { delta, .. } => {
                let notches = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y.round() as i32,
                    MouseScrollDelta::PixelDelta(p) => p.y.signum() as i32,
                };
                cs2.chat_scroll(notches);
                notches != 0
            }
            _ => cs2.chat_event(event, line, cx.cursor, self.modifiers),
        }
    }

    /// The open menu takes the mouse, and CS2's chat while it is open, and the scoreboard once
    /// the mouse is put on it, as CS2's do.
    fn wants_cursor(&self, chat_open: bool) -> bool {
        self.frontend.as_ref().is_some_and(Frontend::loadout_open) || self.hud.as_ref().is_some_and(|h| chat_open || h.scoreboard_mouse())
    }

    /// The frame's end: the loadout menu's state (its frames are drawn with the HUD), and the
    /// main menu's scene's sound while the scene shows.
    fn overlay(&mut self, host: &Host, _target: &wgpu::TextureView, _size: (u32, u32)) {
        let (Some(frontend), Some(layer)) = (self.frontend.as_mut(), self.layer.as_mut()) else { return };
        let sound = frontend.overlay(host, layer);
        if self.sounds.borrow().ambience != sound {
            self.sounds.borrow_mut().ambience = sound;
        }
    }

    /// CS2's sounds, when the CS2 install loaded.
    fn sounds(&mut self, rate: u32) -> Option<PluginAudio> {
        self.layer.as_ref()?;
        Some(cs2_sound::start(rate, Rc::clone(&self.sounds)))
    }
}

impl Cs2 {
    /// What the crosshair is laid out by in this frame: its time, the gun's aim (its spread as
    /// CS2's inaccuracy, what its shots added as the accuracy penalty, where the shots go on the
    /// screen); and the sizes of another screen height rescaled to this one's, written back
    /// (`sub_180DB32B0`).
    fn crosshair_frame(&mut self, host: &Host, frame: &RenderFrame) {
        let Some(crosshair) = self.crosshair.as_ref() else { return };
        self.frametime = (frame.realtime - self.realtime).clamp(0.0, 1.0) as f32;
        self.realtime = frame.realtime;
        self.aim = frame.aim.map(|a| {
            let (w, h) = (frame.width as f32, frame.height as f32);
            let (fov_x, _) = gs_render::camera::field_of_view(frame.view.fov, frame.width, frame.height);
            let focal = w * 0.5 / (fov_x.to_radians() * 0.5).tan();
            // The shots' way in the view's: across it over along it, the screen's reach.
            let (forward, right, up) = gs_render::camera::angle_vectors(frame.view.angles);
            let mut aimed = frame.view.angles;
            (aimed.x, aimed.y, aimed.z) = (a.angles[0], a.angles[1], a.angles[2]);
            let (shot, _, _) = gs_render::camera::angle_vectors(aimed);
            let along = shot.dot(forward);
            let recoil = if along > 0.0 { [w * 0.5 + focal * shot.dot(right) / along, h * 0.5 - focal * shot.dot(up) / along] } else { [w * 0.5, h * 0.5] };
            cs2_gamehud::crosshair::Aim {
                inaccuracy: a.spread,
                spread: 0.0,
                penalty: a.penalty,
                focal,
                fov: frame.view.fov,
                recoil,
                on_ground: a.on_ground,
                ducking: a.ducking,
                speed: a.speed,
                shots: a.shots,
                drawing: a.drawing,
                recoil_magnitude: crosshair.recoil_magnitude(a.weapon, a.second),
            }
        });
        let mut settings = cs2_gamehud::crosshair::Settings::read(&|name| host.cvar(name));
        if settings.rescale(frame.height) {
            for (name, value) in settings.rescaled() {
                host.command(&format!("{name} {value}\n"));
            }
        }
    }
}
