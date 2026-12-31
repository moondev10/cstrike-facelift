//! The scene behind CS2's main menu (`mainmenu.ts`'s `MapVanityPreviewPanel`): the vanity map
//! of the setting `ui_mainmenu_bkgnd_movie` (`de_dust2_vanity` unset) seen from its camera
//! `cam_default`, with the loadout's agent where the map stands its `vanity_character`, of the
//! team `ui_vanitysetting_team` names, holding what `ui_vanitysetting_loadoutslot_<team>`
//! names — a team and a weapon rolled and kept when the settings name none, as
//! `ItemInfo.GetOrUpdateVanityCharacterSettings` rolls them (CS2 keeps a loadout slot; the
//! loadout here has none, so the weapon is kept by its name).
//!
//! The map's particle systems run as the map places them (its dust, its blown papers: nothing
//! stops them at the ground, there being nothing here to trace a CS2 map by), and the scene's
//! sound plays (`UIPanorama.BG_<map>`).
//!
//! The main menu's vanity drop-downs pick the team and the weapon ([`picker`]: each weapon named
//! as the loadout paints it).
//!
//! The camera's depth of field blurs what is before and past the agent.
//!
//! The first of the player's chickens ([`chickens`]) is where the map has CS2's pet, passing its
//! time.
//!
//! Left out: the panel's mouse parallax.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Instant;

use cs_plugin::{Host, MenuScene, Stage};
use cs2_particles::world::{Definition, Effect, Painter};
use cs2_render::map::Map;
use cs2_items::loadout;
use cs2_models::chickens::{self, Chicken, ChickenLook, ChickensFrame};
use cs2_models::{Layer, VanityFrame};
use gs_common::rng::Rng;
use gs_render::{LayerDraw, View};

/// CS2's settings of the scene: its map, the agent's team, each team's weapon.
pub(crate) const MAP: (&str, &str) = ("ui_mainmenu_bkgnd_movie", "de_dust2");
/// The inspect popup's background map setting (`_GetBackGroundMap`: `mainmenu` the main menu's)
/// and its default [INFERENCE: the value three CS2 accounts' `cs2_machine_convars.vcfg` hold].
pub(crate) const INSPECT_MAP: (&str, &str) = ("ui_inspect_bkgnd_map", "warehouse");
pub(crate) const TEAM: &str = "ui_vanitysetting_team";
pub(crate) const WEAPON: [&str; 2] = ["ui_vanitysetting_loadoutslot_t", "ui_vanitysetting_loadoutslot_ct"];
/// The teams as the setting names them, by the loadout's.
const TEAMS: [&str; 2] = ["t", "ct"];
const _: () = assert!(loadout::T == 0 && loadout::CT == 1);
/// The panel's `camera` and `playername`.
const CAMERA: &str = "cam_default";
const CHARACTER: &str = "vanity_character";
/// Where the map has the player's pet.
const PET: &str = "cs_pet_placement";
/// The camera's far plane (its `ZFar`).
const FAR: f32 = 10000.0;

pub(crate) struct Vanity {
    /// The map being read on a thread of its own, then the map; neither when it cannot be read.
    loading: Option<Receiver<Option<Map>>>,
    map: Option<Map>,
    /// The map's particle systems, made at the scene's first frame, and what draws them.
    effects: Option<Effects>,
    targets: cs2_render::Targets,
    started: Instant,
    /// When the scene was last drawn (its effects step by the time since).
    last: Option<f64>,
    /// The sound event `mainmenu.ts` plays with the scene: `UIPanorama.BG_` and the setting's
    /// map.
    pub(crate) sound: String,
    /// The setting's map (`de_dust2`).
    name: String,
    /// The player's chicken, and the dice it passes its time by.
    pet: Option<Chicken>,
    dice: Rng,
}

impl Vanity {
    /// The scene of map `name` (`de_dust2`: its `de_dust2_vanity`), read in the background.
    pub(crate) fn start(device: &wgpu::Device, queue: &wgpu::Queue, targets: cs2_render::Targets, shadows: Arc<cs2_render::shadows::Shadows>, name: &str) -> Vanity {
        let (send, loading) = channel();
        let (device, queue, map) = (device.clone(), queue.clone(), format!("{name}_vanity"));
        let read = move || {
            let began = Instant::now();
            let loaded = Map::load_without(&device, &queue, targets, &map, shadows, &item_light).map_err(|e| log::warn!("CS2 menu scene {map}: {e}")).ok();
            if loaded.is_some() {
                log::info!("CS2 menu scene {map} loaded in {} ms", began.elapsed().as_millis());
            }
            // The game may have gone on without it.
            let _ = send.send(loaded);
        };
        let loading = std::thread::Builder::new().name("cs2 menu scene".to_owned()).spawn(read).map_err(|e| log::warn!("CS2 menu scene: {e}")).ok().map(|_| loading);
        Vanity { loading, map: None, effects: None, targets, started: Instant::now(), last: None, sound: format!("UIPanorama.BG_{name}"), name: name.to_owned(), pet: None, dice: Rng::new(1) }
    }

    /// The setting's map it is of (`de_dust2`).
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Its map, once read.
    pub(crate) fn map(&self) -> Option<&Map> {
        self.map.as_ref()
    }

    /// The scene is there to draw, or will be once its map is read (the menu is over black
    /// till then).
    pub(crate) fn coming(&mut self) -> bool {
        if let Some(loading) = &self.loading {
            match loading.try_recv() {
                Ok(map) => (self.map, self.loading) = (map.filter(|m| m.point(CAMERA).is_some()), None),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.loading = None,
            }
        }
        self.loading.is_some() || self.map.is_some()
    }

    /// The frame's scene: the map from its camera and the agent of `team` holding `weapon`.
    pub(crate) fn scene(&mut self, host: &Host, layer: &mut Layer, post: &Arc<cs2_goldsrc::Post>, size: (u32, u32), (team, weapon): (usize, &str)) -> Option<MenuScene> {
        let map = self.map.as_ref()?;
        let camera = map.point(CAMERA)?;
        light_items(map, None, None);
        let time = self.started.elapsed().as_secs_f64();
        let view = camera_view(camera.origin, camera.angles, camera.fov, time);
        let mut layers = Vec::new();
        if let Some(at) = map.point(CHARACTER) {
            let frame = VanityFrame { view: &view, width: size.0, height: size.1, origin: at.origin, yaw: at.angles.y, light: map.model_light(), team, weapon, inspect: false, agent: None, items: team, cheer: None, time };
            if let Some(agent) = layer.vanity(host.device, &frame) {
                layers.push((Stage::Opaque, agent));
            }
        }
        let cvar = |name: &str| host.cvars.string(name);
        if let Some(at) = map.point(PET).filter(|_| chickens::count(cvar) > 0) {
            let look = ChickenLook::read(cvar, 0);
            let pet = self.pet.get_or_insert_with(|| Chicken::new(look));
            pet.dress(look);
            // What it does goes on to the next; its head follows who looks at it.
            if pet.over() {
                pet.start(pet.idles([self.dice.float(0.0, 1.0), self.dice.float(0.0, 1.0)], true));
            }
            pet.watch(Some(view.origin), at.origin, at.angles.y);
            let light = map.model_light();
            let step = self.last.map_or(0.0, |last| (time - last).clamp(0.0, MAX_STEP)) as f32;
            let frame = ChickensFrame { view: &view, width: size.0, height: size.1, step, light: &|_| light };
            if let Some(draw) = layer.chickens(host.device, &frame, std::iter::once((&mut *pet, at.origin, at.angles.y))) {
                layers.push((Stage::Opaque, draw));
            }
            // (Nobody hears it in the menu.)
            pet.take_sounds();
        }
        Some(self.shoot(host, layer, post, size, (view, camera.lens), layers))
    }

    /// The inspect popup's scene ([`crate::inspect`]): the map from the item's camera, the item
    /// where the map places it, turned by the panel.
    pub(crate) fn inspect(&mut self, host: &Host, layer: &mut Layer, post: &Arc<cs2_goldsrc::Post>, size: (u32, u32), inspect: &mut crate::inspect::Inspect) -> Option<MenuScene> {
        let map = self.map.as_ref()?;
        let time = self.started.elapsed().as_secs_f64();
        let (origin, angles, fov, lens) = inspect.camera(map, time)?;
        // `_AdditionalMapLoadSettings`: an item's rim light on and the others off, the sun (on
        // de_nuke the main light) at 1.1; an agent with every item light off.
        let (shown, entity) = inspect.shown();
        let item = match shown {
            crate::inspect::Shown::Item(_) => entity.strip_prefix("item"),
            crate::inspect::Shown::Agent { .. } => None,
        };
        light_items(map, item, item.map(|_| (if self.name == "de_nuke" { "main_light" } else { "sun" }, 1.1)));
        let view = camera_view(origin, angles, fov, time);
        let mut layers = Vec::new();
        let transform = item.is_some().then(|| inspect.place(map, time)).flatten();
        // Looked at: the arms hold the weapon at the camera, inspecting it (the item is not
        // shown), as the game's view model with the player's own view model settings.
        if let Some(engine) = inspect.looked_at() {
            let right = host.cvar("cl_righthand") as i32 != 0;
            let vm = cs2_models::ViewModelFrame {
                view: &view,
                width: size.0,
                height: size.1,
                model: engine,
                origin: view.origin.to_array(),
                angles: [-view.angles.x, view.angles.y, view.angles.z],
                motion: None,
                fov: host.cvar("viewmodel_fov"),
                offset: ["viewmodel_offset_x", "viewmodel_offset_y", "viewmodel_offset_z"].map(|n| host.cvar(n)),
                light: map.model_light(),
                action: None,
                action_age: 0.0,
                silenced: false,
                time,
                mirrored: if engine == cs2_items::weapons::KNIFE { !right } else { right },
                own: true,
                team: if inspect.team == cs2_items::loadout::T { 1 } else { 2 },
                ammo: None,
                busy_for: None,
                in_time: false,
                weather: cs2_render::models::Weather::default(),
                shadows: true,
            };
            // The inspect pressed till a frame draws the arms (a press while they load is lost).
            if inspect.lookat_press {
                layer.inspect();
            }
            if let Some(arms) = layer.frame(&vm) {
                inspect.lookat_press = false;
                layers.push((Stage::ViewModel, arms));
            }
            return Some(self.shoot(host, layer, post, size, (view, lens), layers));
        }
        match inspect.shown().0 {
            crate::inspect::Shown::Item(item) => {
                if let Some(transform) = transform {
                    let frame = cs2_models::InspectFrame { view: &view, width: size.0, height: size.1, transform, light: map.model_light(), time };
                    if let Some(item) = layer.inspected(host.device, inspect.team, item, &frame) {
                        layers.push((Stage::Opaque, item));
                    }
                }
            }
            crate::inspect::Shown::Agent { team, agent, weapon, items, cheer } => {
                if let Some(at) = map.point(entity) {
                    let frame = VanityFrame { view: &view, width: size.0, height: size.1, origin: at.origin, yaw: at.angles.y, light: map.model_light(), team: *team, weapon, inspect: true, agent: agent.as_deref(), items: *items, cheer: cheer.as_deref(), time };
                    if let Some(agent) = layer.vanity(host.device, &frame) {
                        layers.push((Stage::Opaque, agent));
                    }
                }
            }
        }
        Some(self.shoot(host, layer, post, size, (view, lens), layers))
    }

    /// The map seen by `view` with its depth of field `lens`, its particle systems stepped to
    /// now, and `own` (the scene's models).
    fn shoot(&mut self, host: &Host, layer: &mut Layer, post: &Arc<cs2_goldsrc::Post>, size: (u32, u32), (view, lens): (View, Option<cs2_render::dof::Lens>), own: Vec<(Stage, Arc<dyn LayerDraw>)>) -> MenuScene {
        let step = self.last.replace(view.time).map_or(0.0, |last| (view.time - last).clamp(0.0, MAX_STEP)) as f32;
        let targets = self.targets;
        let (Some(map), effects) = (self.map.as_ref(), &mut self.effects) else { return MenuScene { view, layers: own, hdr: None } };
        let effects = effects.get_or_insert_with(|| Effects::of(host, layer.vpk(), map, targets));
        // The camera's depth of field over the scene; neither a level's scope nor its blinding,
        // nor its night vision's exposure.
        post.post.set_dof(lens);
        post.post.set_scope(None);
        post.post.set_flash(None);
        post.post.hold_exposure(false);
        let draws = map.draw(&cs2_goldsrc::camera(&view, size, view.time), &[], Vec::new());
        let mut layers: Vec<(Stage, Arc<dyn LayerDraw>)> = vec![
            (Stage::World, cs2_goldsrc::layer(draws.opaque)),
            (Stage::World, cs2_goldsrc::layer(draws.decals)),
            (Stage::Opaque, cs2_goldsrc::layer(draws.blended)),
            (Stage::Translucent, cs2_goldsrc::layer(draws.water)),
        ];
        layers.extend(own);
        // Its particle systems: their sprites over the scene, the models they draw (papers) in
        // the scene's light.
        if !effects.effects.is_empty() {
            effects.effects.iter_mut().for_each(|e| e.step(step, None));
            let view_proj = gs_render::camera::view_projection(&view, size.0, size.1);
            let (forward, right, up) = gs_render::camera::angle_vectors(view.angles);
            // The field of view across, by the projection.
            let focal = glam::Vec3::new(view_proj.x_axis.x, view_proj.y_axis.x, view_proj.z_axis.x).length().max(1e-3);
            let seen = cs2_particles::world::View {
                origin: view.origin.to_array(),
                forward: forward.to_array(),
                right: right.to_array(),
                up: up.to_array(),
                fov: 2.0 * (1.0 / focal).atan().to_degrees(),
                world_to_clip: view_proj.to_cols_array(),
                size: gs_render::scaled(size, gs_render::HdrResolve::scale(&**post)),
            };
            let all: Vec<&Effect> = effects.effects.iter().collect();
            effects.painter.begin_frame();
            let mut drawn = effects.painter.draw(host.device, host.queue, &all, &seen, Some(&draws.particles), cs2_particles::world::Look::CS2);
            post.post.set_glow(cs2_render::post::Glow { held: None, world: drawn.take_glow() });
            layers.push((Stage::Translucent, Arc::new(Particles(drawn))));
            let models: Vec<cs2_particles::world::ModelDraw> = effects.effects.iter().flat_map(Effect::models).collect();
            let light = map.model_light();
            let props: Vec<cs2_models::Prop> = models
                .iter()
                .map(|m| {
                    let [f, l, u] = m.axes.map(|a| glam::Vec3::from(a) * m.scale);
                    cs2_models::Prop { model: &m.model, transform: glam::Mat4::from_cols(f.extend(0.0), l.extend(0.0), u.extend(0.0), glam::Vec3::from(m.pos).extend(1.0)), light }
                })
                .collect();
            if let Some(draw) = layer.props(host.device, &cs2_models::PropsFrame { props: &props, view_proj, eye: view.origin }) {
                layers.push((Stage::Opaque, draw));
            }
        }
        MenuScene { view, layers, hdr: Some(Arc::clone(post) as Arc<dyn gs_render::HdrResolve>) }
    }
}

/// The view of a camera entity at `origin` facing `angles`, of vertical field of view `fov`
/// (`pin-fov: vertical`; the engine's is the horizontal one of a 4:3 screen), at `time`.
fn camera_view(origin: glam::Vec3, angles: glam::Vec3, fov: Option<f32>, time: f64) -> View {
    let mut view = View::new(origin, angles);
    view.fov = 2.0 * ((fov.unwrap_or(30.0).to_radians() / 2.0).tan() * 4.0 / 3.0).atan().to_degrees();
    view.zfar = FAR;
    view.time = time;
    view
}

/// The longest step of the scene's effects in a frame.
const MAX_STEP: f64 = 0.1;

/// The map's particle systems (`info_particle_system`, those started with it) where it places
/// them, and what draws them.
struct Effects {
    effects: Vec<Effect>,
    painter: Painter,
}

impl Effects {
    fn of(host: &Host, vpk: &Arc<cs2_assets::Vpk>, map: &Map, targets: cs2_render::Targets) -> Effects {
        let mut painter = Painter::new(host.device, host.queue, targets.color, Some(targets.depth), targets.samples);
        let effects = map
            .effects()
            .iter()
            .filter_map(|e| {
                let definition = Definition::load(vpk, &e.system).map_err(|err| log::warn!("CS2 menu scene effect {}: {err}", e.system)).ok()?;
                painter.prepare(host.device, host.queue, &definition);
                let mut effect = Effect::new(&definition, "", 1);
                effect.place(0, e.origin.to_array(), [e.rotation.x_axis.to_array(), e.rotation.y_axis.to_array(), e.rotation.z_axis.to_array()]);
                Some(effect)
            })
            .collect();
        Effects { effects, painter }
    }
}

/// The scene's particles drawn in the frame's pass.
#[derive(Debug)]
struct Particles(cs2_particles::world::Drawn);

impl LayerDraw for Particles {
    fn upload(&self, _write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {}

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.0.record(pass);
    }

    fn reads_depth(&self) -> bool {
        self.0.reads_depth()
    }

    fn passes(&self, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView) {
        self.0.passes(encoder, depth);
    }
}

/// The map's item lights as a screen sets them (`_SetLightingForItem`): only `light_item<shown>`
/// on (`""` the first item's; none: all off; `light_item_new…` stay off but on an item
/// acknowledged), and `brightened`'s brightness set (the sun's `SetLightBrightness`, another
/// light's `SetBrightness`; none: the map's own).
fn light_items(map: &Map, shown: Option<&str>, brightened: Option<(&str, f32)>) {
    let on = shown.map(|k| format!("light_item{k}"));
    map.set_lights(&|name, brightness| {
        if item_light(name) {
            return (Some(name) == on.as_deref()).then_some(1.0);
        }
        Some(match brightened {
            Some((light, to)) if light == name => (to - brightness).exp2(),
            _ => 1.0,
        })
    });
    map.set_sun_brightness(brightened.filter(|(light, _)| *light == "sun").map(|(_, to)| to));
}

/// The lights `mainmenu.ts` turns off as it shows the map (`InspectModelImage.DisableItemLighting`:
/// `light_item` and `light_item_new`, bare and numbered 1 to 10): an inspected item's.
fn item_light(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("light_item") else { return false };
    let number = rest.strip_prefix("_new").unwrap_or(rest);
    number.is_empty() || number.parse::<u32>().is_ok_and(|n| (1..=10).contains(&n) && !number.starts_with('0'))
}

/// The agent's team and weapon by the settings, rolled and kept (`host` runs the settings'
/// change) when they name none the loadout's team has.
pub(crate) fn settings(host: &Host) -> (usize, &'static str) {
    // The clock's low bits: a roll made once per setting.
    let roll = |n: usize| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as usize / 1000) % n.max(1);
    let team = match TEAMS.iter().position(|t| host.cvars.string(TEAM).eq_ignore_ascii_case(t)) {
        Some(t) => t,
        None => {
            let t = roll(2);
            host.command(&format!("{TEAM} {}", TEAMS[t]));
            t
        }
    };
    (team, weapon(host, team))
}

/// The inspect popup's map by its setting: the main menu's for `mainmenu` or none.
pub(crate) fn inspect_map<'a>(host: &'a Host) -> &'a str {
    match host.cvars.string(INSPECT_MAP.0) {
        "" | "mainmenu" => host.cvars.string(MAP.0),
        map => map,
    }
}

/// Team `team`'s weapon by its setting, rolled and kept when it names none of the team's.
pub(crate) fn weapon(host: &Host, team: usize) -> &'static str {
    let roll = |n: usize| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as usize / 1000) % n.max(1);
    let weapons = cs2_models::vanity_weapons(team);
    let named = |w: &&&str| w.strip_prefix("v_").and_then(|w| w.strip_suffix(".mdl")).is_some_and(|w| w.eq_ignore_ascii_case(host.cvars.string(WEAPON[team])));
    match weapons.iter().find(named) {
        Some(w) => w,
        None => {
            let w = weapons[roll(weapons.len())];
            host.command(&format!("{} {}", WEAPON[team], w.trim_start_matches("v_").trim_end_matches(".mdl")));
            w
        }
    }
}

/// The vanity drop-downs for the agent of `team` holding `weapon` (an engine view model of
/// [`cs2_models::vanity_weapons`]): the team's weapons, each its setting's value and its name as
/// CS2's inventory names the loadout's item (`InventoryAPI.GetItemName`, which the vanity
/// context menu lists: as `worn` names it).
pub(crate) fn picker(catalog: Option<&cs2_items::Catalog>, worn: &cs2_items::TeamLoadout, team: usize, weapon: &str) -> cs2_menu::game::Vanity {
    let weapons = cs2_models::vanity_weapons(team);
    let named = |w: &str| {
        let value = w.trim_start_matches("v_").trim_end_matches(".mdl").to_owned();
        let model = if w == cs2_items::weapons::KNIFE { Some(cs2_items::knife_model(&worn.knife)) } else { cs2_items::weapons::weapon(w).map(|g| g.model.to_owned()) };
        let name = catalog.zip(model).and_then(|(c, m)| Some(c.tagged_name(worn, &c.item_by_model(&m)?.name)));
        (value.clone(), name.unwrap_or_else(|| value.to_ascii_uppercase()))
    };
    cs2_menu::game::Vanity { team, weapons: weapons.iter().map(|w| named(w)).collect(), weapon: weapons.iter().position(|w| *w == weapon).unwrap_or(0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_item_lights_the_menu_turns_off_are_the_bare_and_the_numbered_to_ten() {
        for off in ["light_item", "light_item3", "light_item10", "light_item_new", "light_item_new7"] {
            assert!(item_light(off), "{off}");
        }
        // The map's own `light_item_new_5` is none of them, nor is another light.
        for on in ["light_item_new_5", "light_item11", "light_item0", "light_item_newer", "main_light", "sun"] {
            assert!(!item_light(on), "{on}");
        }
    }
}
