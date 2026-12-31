//! CS2's front end in the game: CS2's main menu, or its pause menu in a level, in place of
//! GameUI's game menu, and the loadout menu (`cs2-menu`'s documents, laid out and drawn on
//! threads of their own), run from what the game tells of its menu and drawn on the engine's
//! screen; over the main menu the game starts at, CS2's intro movie (`intro`); behind it, the
//! menu's scene (`vanity`: the vanity map with the loadout's agent).
//!
//! [`Frontend`] holds them for the plugin, which hands it the game's menu each frame it shows
//! ([`Frontend::game_menu`]), the window's events ([`Frontend::input`]) and the frames to draw
//! in ([`Frontend::draw_game_menu`], [`Frontend::draw_loadout`], [`Frontend::menu_scene`]).

mod inspect;
mod intro;
mod vanity;

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use cs_plugin::{GameMenu, Host, MenuScene};
use cs2_screen::Frames;
use cs2_menu::settings::Switches;
use cs2_render::crosshair::Params as CrosshairParams;
use cs2_models::Layer;
use gs_console::Console;
use gs_console::cvar::flags;
use gs_draw::Screen;
use gs_fs::PathId;
use gs_render::Renderer;
use winit::event::{ElementState, WindowEvent};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};

/// The loadout file in the game's config folder (the menu saves it): `cs2_loadout.txt`, or the
/// one `CS2_LOADOUT` names (test runs, which leave the player's own alone).
pub fn loadout_file() -> String {
    std::env::var("CS2_LOADOUT").ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "cs2_loadout.txt".to_owned())
}

/// The StatTrak™ kills' file beside it: `cs2_stattrak.txt`; a test run's loadout has its own.
pub fn counts_file() -> String {
    match std::env::var("CS2_LOADOUT").ok().filter(|n| !n.is_empty()) {
        Some(name) => format!("{}_stattrak.txt", name.trim_end_matches(".txt")),
        None => "cs2_stattrak.txt".to_owned(),
    }
}

/// `cl_skip_loading_screen` (on by default) and its label's token: on, the game starts at its
/// main menu without CS2's intro movie.
pub const SKIP_INTRO: (&str, &str) = ("cl_skip_loading_screen", "#CS2Port_SkipIntro");
/// `map_loading_screen` (on by default) and its label's token: off, a level loads without
/// CS2's loading screen, which holds each step of the loading back till it is drawn; the
/// game's own loading dialog shows over the menu instead.
pub const MAP_LOADING: (&str, &str) = ("map_loading_screen", "#CS2Port_MapLoadingScreen");

/// The menus' cvars (archived, hidden): the server browser's warning once its toggle is
/// ticked, CS2's settings of the main menu's scene, the intro movie and the loading screen.
pub fn register(console: &mut Console) {
    console.register_cvar(cs2_menu::game::NEVER_SHOW, "0", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(vanity::MAP.0, vanity::MAP.1, flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(vanity::INSPECT_MAP.0, vanity::INSPECT_MAP.1, flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    for name in [vanity::TEAM, vanity::WEAPON[0], vanity::WEAPON[1]] {
        console.register_cvar(name, "", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    }
    console.register_cvar(SKIP_INTRO.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(MAP_LOADING.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
}

/// The menus and what is drawn with them.
pub struct Frontend {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// The loadout menu, and its frames as last drawn.
    loadout: cs2_menu::Menu,
    loadout_frames: Frames,
    /// Open or close the loadout menu at the next frame.
    toggle_loadout: bool,
    /// The loadout worn is one the menu showed as a slider moved and has not saved.
    unsaved: bool,
    /// CS2's main and pause menu in place of GameUI's game menu, and its frames as last drawn.
    game: cs2_menu::game::GameMenu,
    game_frames: Frames,
    /// It showed this frame; it showed at the last one (it then takes the mouse unless a
    /// GameUI dialog has it).
    game_frame: bool,
    game_up: bool,
    game_dialog: bool,
    /// It was the main menu's (no level, none loading), last frame.
    main_menu: bool,
    /// CS2's intro movie over the main menu the game starts at, and whether the start was seen
    /// (the movie plays at it or never).
    intro: Option<intro::Intro>,
    intro_asked: bool,
    /// The scene behind the main menu, read when the game first shows the menu; what the CS2
    /// layers draw into, its agent's team and weapon once picked (by the settings they were
    /// picked from), and whether this frame's menu is over it.
    vanity: Option<vanity::Vanity>,
    targets: cs2_render::Targets,
    vanity_pick: Option<([String; 3], (usize, &'static str))>,
    /// The vanity drop-downs' contents, and the team, weapon and team's loadout they show.
    picker: Option<((usize, &'static str, cs2_items::TeamLoadout), cs2_menu::game::Vanity)>,
    scene: bool,
    /// The scene was drawn this frame: its sound plays.
    scene_drawn: bool,
    /// The item the loadout menu's inspect popup shows, its scene drawn in place of the frame's;
    /// the scene of its own background map when that is not the main menu's (the main menu's
    /// shows while it is read).
    inspect: Option<inspect::Inspect>,
    inspect_scene: Option<vanity::Vanity>,
    /// The sounds the looked-at weapon's animation started, for the menu to play.
    inspect_sounds: Vec<String>,
    /// The main menu's agent as its settings choose it, for the loadout menu, and the settings
    /// and loadout it was made from.
    vanity_choice: cs2_menu::VanityChoice,
    vanity_choice_of: Option<([String; 3], cs2_items::Loadout)>,
    /// The settings' crosshair preview's dynamic preview is on.
    dynamic_preview: bool,
}

impl Frontend {
    /// The menus, their text in `language`, the settings showing the plugin's `switches`.
    pub fn new(host: &Host, renderer: &Renderer, language: &str, switches: &'static [Switches]) -> Frontend {
        Frontend {
            device: host.device.clone(),
            queue: host.queue.clone(),
            loadout: cs2_menu::Menu::new(language),
            loadout_frames: Frames::new(host.device, host.queue, cs2_menu::ELEMENTS.len()),
            toggle_loadout: false,
            unsaved: false,
            game: cs2_menu::game::GameMenu::new(language, switches, host.fs),
            game_frames: Frames::new(host.device, host.queue, cs2_menu::game::ELEMENTS.len()),
            game_frame: false,
            game_up: false,
            game_dialog: false,
            main_menu: false,
            intro: None,
            intro_asked: false,
            vanity: None,
            targets: cs2_goldsrc::targets(renderer),
            vanity_pick: None,
            picker: None,
            scene: false,
            scene_drawn: false,
            inspect: None,
            inspect_scene: None,
            inspect_sounds: Vec::new(),
            vanity_choice: cs2_menu::VanityChoice::default(),
            vanity_choice_of: None,
            dynamic_preview: true,
        }
    }

    /// The settings' crosshair preview's dynamic preview is on (it starts on).
    pub fn dynamic_preview(&self) -> bool {
        self.dynamic_preview
    }

    /// A level is about to load: the scene behind the main menu and its agent are let go, some
    /// hundreds of megabytes of video memory nothing shows of in a level; the main menu reads
    /// them again as it comes back, in a second.
    pub fn level(&mut self, host: &Host, layer: &mut Layer) {
        self.let_scenes_go(host, layer);
        self.vanity_pick = None;
    }

    fn let_scenes_go(&mut self, host: &Host, layer: &mut Layer) {
        (self.vanity, self.inspect_scene) = (None, None);
        layer.forget_menu_agent();
        layer.shadows().let_atlas_go(host.device);
    }

    /// Opens or closes the loadout menu at the next frame (`cs2_menu`).
    pub fn toggle_loadout(&mut self) {
        self.toggle_loadout = true;
    }

    /// The main menu shows, the intro movie over.
    pub fn main_menu(&self) -> bool {
        self.game_up && self.main_menu && self.intro.is_none()
    }

    /// The loadout menu is open (it has the mouse).
    pub fn loadout_open(&self) -> bool {
        self.loadout.is_open()
    }

    /// CS2's main menu, or its pause menu in a level, while GameUI shows `menu`: its buttons
    /// run the game menu's commands, the loadout tab opens the loadout menu. `post`: the CS2
    /// layers' frame is post-processed (the scene behind the main menu needs it);
    /// `crosshair`: the shapes of the settings' crosshair preview, about its centre.
    pub fn game_menu(&mut self, host: &Host, menu: &mut GameMenu, layer: &mut Layer, post: bool, crosshair: &std::sync::Arc<CrosshairParams>) {
        // The game starting at its main menu plays CS2's intro movie over it.
        let main_menu = !menu.in_game && menu.loading.is_none();
        // Its scene is read at the first main menu, in the background.
        if main_menu && self.vanity.is_none() {
            self.vanity = Some(vanity::Vanity::start(host.device, host.queue, self.targets, layer.shadows(), host.cvars.string(vanity::MAP.0)));
        }
        // The agent's team and weapon by the settings, read again as they change; the agent is
        // loaded before the movie starts, which then plays unbroken.
        let named = [vanity::TEAM, vanity::WEAPON[0], vanity::WEAPON[1]].map(|name| host.cvars.string(name).to_owned());
        if main_menu && self.vanity_pick.as_ref().is_none_or(|(by, _)| *by != named) {
            let (team, weapon) = vanity::settings(host);
            self.vanity_pick = Some((named, (team, weapon)));
            layer.load_menu_agent(host.device, team, weapon, false);
        }
        if !std::mem::replace(&mut self.intro_asked, true) && main_menu && host.cvar(SKIP_INTRO.0) == 0.0 {
            self.intro = intro::Intro::start(host.size.1);
        }
        // A level loading ends the movie: its loading screen shows.
        if !main_menu {
            self.intro = None;
        }
        self.scene = main_menu && post && self.vanity.as_mut().is_some_and(vanity::Vanity::coming);
        // Laid out in the video mode's frame it is drawn in (a stretched or letterboxed
        // fullscreen mode shows that at the window's size).
        let size = host.size;
        let cvar = |name: &str| host.cvars.find(name).map(|c| c.string.clone());
        let binding = menu.binding;
        let keys = |command: &str| (0..=255u8).filter(|&k| binding(k).trim().eq_ignore_ascii_case(command)).map(gs_console::keys::key_name).collect();
        // CS2's loading screen, unless turned off: then the main menu (not the pause menu of
        // the level coming) under the game's own loading dialog.
        let skipped = menu.loading.is_some() && host.cvar(MAP_LOADING.0) == 0.0;
        let state = cs2_menu::game::State { in_game: menu.in_game && !skipped, scene: self.scene, never_warn: host.cvar(cs2_menu::game::NEVER_SHOW) != 0.0, size };
        // The vanity drop-downs over the scene, made again as the team, the weapon or the team's
        // loadout changes.
        if let Some(&(_, (team, weapon))) = self.vanity_pick.as_ref().filter(|_| self.scene) {
            let worn = &layer.loadout().teams[team.min(1)];
            if self.picker.as_ref().is_none_or(|((t, w, l), _)| (*t, *w) != (team, weapon) || !l.same_names(worn)) {
                let worn = worn.clone();
                let catalog = layer.catalog();
                let picked = vanity::picker(catalog.as_deref(), &worn, team, weapon);
                self.picker = Some(((team, weapon, worn), picked));
            }
        }
        let picker = self.picker.as_ref().filter(|_| self.scene).map(|(_, v)| v);
        let text = |token: &str| host.localize(token);
        let v = menu.video;
        let video = cs2_menu::settings::Video { modes: v.modes.clone(), mode: v.mode, windowed: v.windowed, renderer: v.renderer.clone(), renderers: v.renderers.clone() };
        let loading = menu.loading.filter(|_| !skipped).map(|l| cs2_menu::loading::Loading { map: l.map.clone(), fraction: l.fraction, status: l.status.clone(), secondary: l.secondary.clone() });
        let sync = cs2_menu::game::Game { cvar: &cvar, keys: &keys, text: &text, video: &video, crosshair, loading: loading.as_ref(), vanity: picker, panels: &menu.panels };
        for action in self.game.sync(state, &sync) {
            match action {
                cs2_menu::game::Action::Menu(c) => menu.commands.push(c.to_owned()),
                cs2_menu::game::Action::Run(text) => host.command(&text),
                cs2_menu::game::Action::Settings | cs2_menu::game::Action::Home => {}
                // A console command (`chooseteam`) runs in the game.
                cs2_menu::game::Action::Console(c) => {
                    host.command(c);
                    menu.commands.push("ResumeGame".to_owned());
                }
                cs2_menu::game::Action::Loadout => self.toggle_loadout = true,
                cs2_menu::game::Action::DynamicPreview(on) => self.dynamic_preview = on,
                cs2_menu::game::Action::Crosshair(values) => host.command(&cs2_gamehud::crosshair::import(&values, size.1)),
                cs2_menu::game::Action::Copy(text) => cs2_menu::set_clipboard(&text),
                // The original's spray file: sent at the next connection, as the original's.
                cs2_menu::game::Action::Spray(wad) => {
                    let written = host.fs.write_path(cs2_menu::spray::TEMPDECAL, PathId::GameConfig).map_err(|e| e.to_string()).and_then(|path| replace(&path, &wad).map_err(|e| e.to_string()));
                    if let Err(e) = written {
                        log::warn!("{}: {e}", cs2_menu::spray::TEMPDECAL);
                    }
                }
            }
        }
        // CS2's loading screen in place of the loading dialog once drawn (not under the loadout).
        menu.loading_shown = self.game.loading_shown() && !self.loadout.is_open();
        self.game_frame = true;
        self.game_dialog = menu.dialog;
        self.main_menu = main_menu;
    }

    /// The game menu as last drawn, the loadout menu opened from it in its place, and the
    /// intro movie over them; the interface's sounds they start go to `sounds`.
    pub fn draw_game_menu(&mut self, renderer: &mut Renderer, screen: &mut Screen, sounds: &mut Vec<String>) {
        if let Some(mut drawn) = self.game.take_drawn() {
            sounds.append(&mut drawn.sounds);
            self.game_frames.receive(renderer, drawn);
        }
        if !self.loadout.is_open() {
            self.game_frames.draw(screen, 0..self.game_frames.elements());
        }
        self.draw_loadout(renderer, screen, sounds);
        if let Some(movie) = self.intro.as_mut() {
            if movie.draw(&self.device, &self.queue, renderer, screen) {
                sounds.push(intro::SOUND.to_owned());
            }
            if !movie.playing() {
                self.intro = None;
            }
        }
    }

    /// The loadout menu as last drawn, while open; the sounds it and its inspect popup's
    /// looked-at weapon start go to `sounds`.
    pub fn draw_loadout(&mut self, renderer: &mut Renderer, screen: &mut Screen, sounds: &mut Vec<String>) {
        sounds.append(&mut self.inspect_sounds);
        if let Some(mut drawn) = self.loadout.take_drawn() {
            sounds.append(&mut drawn.sounds);
            self.loadout_frames.receive(renderer, drawn);
        }
        if self.loadout.is_open() {
            self.loadout_frames.draw(screen, 0..cs2_menu::ELEMENTS.len());
        }
    }

    /// The scene behind this frame's main menu, drawn by the CS2 layers through `post`; none
    /// while the intro movie covers it (the agent walks up once the movie is over).
    pub fn menu_scene(&mut self, host: &Host, layer: &mut Layer, post: &Arc<cs2_goldsrc::Post>, size: (u32, u32)) -> Option<MenuScene> {
        // The inspect popup's scene on its background map (`ui_inspect_bkgnd_map`), the main
        // menu's while that is read or when it is the main menu's (read now if the main menu has
        // not).
        if let Some(inspect) = self.inspect.as_mut() {
            let (main, want) = (host.cvars.string(vanity::MAP.0), vanity::inspect_map(host));
            let own = !want.eq_ignore_ascii_case(main);
            if own && self.inspect_scene.as_ref().is_none_or(|s| !s.name().eq_ignore_ascii_case(want)) {
                self.inspect_scene = Some(vanity::Vanity::start(host.device, host.queue, self.targets, layer.shadows(), want));
            }
            let ready = own && self.inspect_scene.as_mut().is_some_and(|s| s.coming() && s.map().is_some());
            let scene = match self.inspect_scene.as_mut().filter(|_| ready) {
                Some(scene) => scene,
                None => self.vanity.get_or_insert_with(|| vanity::Vanity::start(host.device, host.queue, self.targets, layer.shadows(), main)),
            };
            if !scene.coming() {
                return None;
            }
            let looking = inspect.looked_at().is_some();
            let drawn = scene.inspect(host, layer, post, size, inspect);
            if looking {
                self.inspect_sounds.extend(layer.take_sounds());
            }
            return drawn;
        }
        if !self.game_frame || !self.scene || self.intro.as_ref().is_some_and(intro::Intro::playing) {
            return None;
        }
        let pick = self.vanity_pick.as_ref()?.1;
        let scene = self.vanity.as_mut()?.scene(host, layer, post, size, pick);
        self.scene_drawn = scene.is_some();
        scene
    }

    /// The window's `event`, `key` the key it presses as `bind` names it, `cursor` where it
    /// leaves the pointer on the screen, `modifiers` the modifier keys held: taken by the intro
    /// movie while it plays (Enter, Space or Escape ends it; the other keys go on to the game,
    /// the console's opening it over the movie; nothing while a GameUI dialog is over it), by
    /// the loadout menu while it is open, by the game menu while it shows with no GameUI dialog
    /// over it.
    pub fn input(&mut self, event: &WindowEvent, key: Option<&str>, cursor: (i32, i32), modifiers: ModifiersState) -> bool {
        if let Some(movie) = self.intro.as_mut().filter(|m| m.playing())
            && !self.game_dialog
        {
            match event {
                WindowEvent::KeyboardInput { event: k, .. } if matches!(k.physical_key, PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space | KeyCode::Escape)) => {
                    if k.state == ElementState::Pressed {
                        movie.skip();
                    }
                    return true;
                }
                WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => return true,
                _ => {}
            }
        }
        if self.loadout.on_event(event, cursor, modifiers) {
            return true;
        }
        self.game_up && !self.game_dialog && self.game.on_event(event, key, cursor, modifiers)
    }

    /// The frame's end: the loadout menu's state (the game's loadout and team to it; a
    /// loadout it changed drawn and saved at once; laid out in the video mode's frame it is
    /// drawn in), and the scene's sound while the scene shows, which is what this gives.
    pub fn overlay(&mut self, host: &Host, layer: &mut Layer) -> Option<String> {
        self.game_up = std::mem::take(&mut self.game_frame);
        self.game_frames.trim();
        self.loadout_frames.trim();
        let sound = std::mem::take(&mut self.scene_drawn).then(|| self.vanity.as_ref().map(|v| v.sound.clone())).flatten();
        if std::mem::take(&mut self.toggle_loadout) {
            self.loadout.toggle();
        }
        let catalog = if self.loadout.opening() { layer.catalog() } else { None };
        if self.loadout.opening() || self.loadout.is_open() {
            self.update_vanity_choice(host, layer);
        }
        let worn = cs2_menu::Worn { catalog, loadout: layer.loadout(), counts: layer.counts(), team: layer.team(), vanity: &self.vanity_choice };
        for change in self.loadout.sync(worn, host.size) {
            match change {
                cs2_menu::Change::Loadout(loadout) => {
                    save(host, &loadout);
                    self.unsaved = false;
                    layer.set_loadout(*loadout);
                }
                cs2_menu::Change::Preview(loadout) => {
                    self.unsaved = true;
                    layer.set_loadout(*loadout);
                }
                cs2_menu::Change::Inspect(Some((team, slot))) => self.inspect = inspect_of(host, layer, team, &slot, self.vanity_choice.team),
                cs2_menu::Change::Inspect(None) | cs2_menu::Change::Close => self.inspect = None,
                cs2_menu::Change::Turn(across, up) => {
                    let map = inspect_scene(host, self.inspect_scene.as_ref(), self.vanity.as_ref()).and_then(vanity::Vanity::map);
                    if let (Some(inspect), Some(map)) = (self.inspect.as_mut(), map) {
                        inspect.drag(glam::Vec2::new(across, up), map);
                    }
                }
                cs2_menu::Change::Hold(held) => {
                    if let Some(inspect) = self.inspect.as_mut() {
                        inspect.hold(held);
                    }
                }
                cs2_menu::Change::Zoom(notches) => {
                    if let Some(inspect) = self.inspect.as_mut() {
                        inspect.zoom(notches);
                    }
                }
                cs2_menu::Change::Pan(across, down) => {
                    if let Some(inspect) = self.inspect.as_mut() {
                        inspect.pan(glam::Vec2::new(across, down));
                    }
                }
                cs2_menu::Change::InspectView(view) => {
                    use cs2_menu::view::InspectView;
                    if let Some(inspect) = self.inspect.as_mut() {
                        inspect.set_view(view == InspectView::Character, view == InspectView::Lookat);
                    }
                }
                cs2_menu::Change::InspectAgent(agent, team) => {
                    if let Some(inspect) = self.inspect.as_mut() {
                        inspect.set_agent(agent, team);
                    }
                }
                cs2_menu::Change::AgentWeapon(value) => {
                    if let Some(inspect) = self.inspect.as_mut()
                        && let Some(weapon) = cs2_models::vanity_weapons(inspect.team).iter().find(|w| w.trim_start_matches("v_").trim_end_matches(".mdl").eq_ignore_ascii_case(&value))
                    {
                        inspect.set_weapon(weapon);
                    }
                }
                cs2_menu::Change::CharZoom(close) => {
                    if let Some(inspect) = self.inspect.as_mut() {
                        inspect.char_zoom(close);
                    }
                }
                cs2_menu::Change::Cheer(cheer) => {
                    // The agent's own (`GetCharacterDefaultCheerByItemId`, `…DefeatByItemId`).
                    if let Some(inspect) = self.inspect.as_mut() {
                        let agent = layer.loadout().teams[inspect.team].agent.clone();
                        let named = layer.catalog().and_then(|c| c.item(&agent).and_then(|a| if cheer { a.default_cheer.clone() } else { a.default_defeat.clone() }));
                        if let Some(name) = named {
                            inspect.cheer(name);
                        }
                    }
                }
                cs2_menu::Change::ResetCount(item, finish) => layer.reset_count(&item, finish.as_deref()),
                cs2_menu::Change::Scenery(map) => host.command(&format!("{} {}", vanity::INSPECT_MAP.0, gs_common::token::quoted(&map))),
            }
        }
        // The menu shut: its popup with it, and a slider held is as let go.
        if !self.loadout.is_open() {
            self.inspect = None;
            // (The scenes its popup showed in a level too.)
            if !self.main_menu && (self.vanity.is_some() || self.inspect_scene.is_some()) {
                self.let_scenes_go(host, layer);
            }
            if std::mem::take(&mut self.unsaved) {
                save(host, layer.loadout());
            }
        }
        sound
    }
}

/// The file at `path` made `data`, the old one there until the new one is whole on the disk
/// (under a name of this process's own).
fn replace(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let new = path.with_extension(format!("{}.new", std::process::id()));
    let write = || {
        let mut file = std::fs::File::create(&new)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&new, path)
    };
    write().inspect_err(|_| _ = std::fs::remove_file(&new))
}

/// `loadout` into its file.
fn save(host: &Host, loadout: &cs2_items::Loadout) {
    let file = loadout_file();
    if let Err(e) = host.fs.write(&file, PathId::GameConfig, loadout.to_text().as_bytes()) {
        log::warn!("{file}: {e}");
    }
}

impl Frontend {
    /// The main menu's agent as its settings choose it, made again as they or the loadout's
    /// weapons' names change (not as a sticker is dragged).
    fn update_vanity_choice(&mut self, host: &Host, layer: &mut Layer) {
        let named = [vanity::TEAM, vanity::WEAPON[0], vanity::WEAPON[1]];
        let stale = self.vanity_choice_of.as_ref().is_none_or(|(by, worn)| by.iter().zip(named).any(|(v, n)| v != host.cvars.string(n)) || worn.teams.iter().zip(&layer.loadout().teams).any(|(a, b)| !a.same_names(b)));
        if !stale {
            return;
        }
        let (team, _) = vanity::settings(host);
        let catalog = layer.catalog();
        let worn = layer.loadout().clone();
        let teams = [cs2_items::loadout::T, cs2_items::loadout::CT].map(|t| vanity::picker(catalog.as_deref(), &worn.teams[t], t, vanity::weapon(host, t)));
        self.vanity_choice = cs2_menu::VanityChoice { team, teams };
        self.vanity_choice_of = Some((named.map(|n| host.cvars.string(n).to_owned()), worn));
    }
}

/// The scene the inspect popup shows: its own map's once read, else the main menu's.
fn inspect_scene<'a>(host: &Host, own: Option<&'a vanity::Vanity>, main: Option<&'a vanity::Vanity>) -> Option<&'a vanity::Vanity> {
    let want = vanity::inspect_map(host);
    own.filter(|s| s.name().eq_ignore_ascii_case(want) && s.map().is_some()).or(main)
}

/// The inspect scene of team `team`'s `slot` (a gun's camera by its loadout category; the agent
/// holding the team's main menu weapon, as `GetOrUpdateVanityCharacterSettings` gives it). A
/// gun or a knife may be shown on the main menu's agent (`_SetDropdown`: for an item of both
/// teams the main menu's team's, `vanity_team`, else the item's team's).
fn inspect_of(host: &Host, layer: &mut Layer, team: usize, slot: &cs2_menu::view::Slot, vanity_team: usize) -> Option<inspect::Inspect> {
    use cs2_items::weapons;
    let catalog = layer.catalog();
    let both = |name: &str| catalog.as_ref().and_then(|c| c.item(name)).is_some_and(|i| i.terrorists && i.counter_terrorists);
    let on = |item: Option<&str>| if item.is_some_and(both) { vanity_team } else { team };
    match slot {
        cs2_menu::view::Slot::Knife => {
            let knife = catalog.as_ref().and_then(|c| c.item_by_model(&cs2_items::knife_model(&layer.loadout().teams[team].knife)).map(|i| i.name.clone()));
            Some(inspect::Inspect::item(team, cs2_models::InspectItem::Knife, "melee", Some((weapons::KNIFE, on(knife.as_deref())))))
        }
        cs2_menu::view::Slot::Gloves => Some(inspect::Inspect::item(team, cs2_models::InspectItem::Gloves, "clothing", None)),
        cs2_menu::view::Slot::Agent => Some(inspect::Inspect::agent(team, vanity::weapon(host, team))),
        cs2_menu::view::Slot::Gun(name) => {
            let gun = weapons::WEAPONS.iter().find(|w| catalog.as_ref().and_then(|c| c.item_by_model(w.model)).is_some_and(|i| i.name == *name));
            let category = match gun.map(|g| g.category) {
                Some(weapons::PISTOL) => "secondary",
                Some(weapons::SMG) => "smg",
                Some(weapons::SNIPER | weapons::RIFLE) => "rifle",
                _ => "",
            };
            let held = gun.map(|g| (g.engine, on(Some(name))));
            Some(inspect::Inspect::item(team, cs2_models::InspectItem::Gun(name.clone()), category, held))
        }
    }
}
