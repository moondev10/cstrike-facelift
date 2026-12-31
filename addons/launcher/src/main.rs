//! A small launcher beside the game (`cstrike-game.exe`). The picture fills the window; a dark
//! bar down its left edge holds the Steam user, the game and a button to the game's folder. Over
//! the picture: the game's name, version and look, a button to the releases (a newer one when
//! there is: [`update`]), then a panel: a slide show of the servers played on and those the
//! friends are on (each over CS2's screenshot of its map: [`maps`]; a click joins it), and under
//! it three lists: the recent servers, the friends in Counter-Strike and the releases. The
//! friends online stand down the right edge. Start Game is in the bottom corner, with a menu
//! beside it (the player's name, the Steam login, the game's folder, the settings) and, left of
//! it, what is under way (CS2's shaders translated before a start in the CS2 look: [`shaders`];
//! the upscaler's files downloaded) or wrong. The settings (where Half-Life and Counter-Strike 2
//! are, more launch options, the game's plugins ([`plugins`])) open in a window over it
//! all. The game runs without the launcher as well; it only fills in its command line and
//! environment and keeps the list of the plugins that may run. Nothing updates by itself.

#![windows_subsystem = "windows"]

mod config;
mod download;
mod friends;
mod maps;
mod motion;
mod plugins;
mod servers;
mod shaders;
mod update;

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::ffi::OsStr;
use std::net::SocketAddrV4;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use addon_names::{cs2, upscale};
use config::Config;
use cs_plugin_file::settings::{Kind as SettingKind, Setting};
use plugins::Said;
use eframe::egui::{self, Align2, Color32, CornerRadius, FontFamily, FontId, Id, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Vec2, emath::easing, pos2, vec2};

const SIZE: Vec2 = vec2(1280.0, 720.0);
/// The text, muted text, the accent (Start Game, the list shown, what is on) lighter under a
/// hover and darker pressed, the lines under the game's name, found and not found, and the ink
/// on the accent.
const TEXT: Color32 = Color32::from_rgb(242, 242, 245);
const MUTED: Color32 = Color32::from_rgb(170, 174, 184);
const ACCENT: Color32 = Color32::from_rgb(255, 210, 46);
const ACCENT_HOT: Color32 = Color32::from_rgb(255, 224, 110);
const ACCENT_DOWN: Color32 = Color32::from_rgb(230, 186, 30);
const GOLD: Color32 = Color32::from_rgb(244, 226, 186);
const GOOD: Color32 = Color32::from_rgb(110, 210, 120);
const BAD: Color32 = Color32::from_rgb(235, 100, 90);
const INK: Color32 = Color32::from_rgb(14, 14, 16);
/// The dark bar down the left edge, the smoked glass under the slide show, the windows over the
/// page (the menu, the settings) and their edges.
const BAR: Color32 = Color32::from_rgba_premultiplied(8, 8, 10, 205);
const GLASS: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 120);
const WINDOW: Color32 = Color32::from_rgba_premultiplied(20, 21, 25, 248);
const GLASS_LINE: Color32 = Color32::from_rgba_premultiplied(30, 30, 32, 40);
/// The picture behind it all.
const BACKGROUND: &[u8] = include_bytes!("../assets/background.jpg");
/// Where in the picture the game's tile on the left bar is cut from (the gate and its crates),
/// and the slides without a map's screenshot (as wide as the slide show for its height).
const TILE_ART: Rect = Rect::from_min_max(pos2(0.62, 0.40), pos2(0.893, 0.81));
const SLIDE_ART: [Rect; 3] = [Rect::from_min_max(pos2(0.3615, 0.29), pos2(0.9585, 0.71)), Rect::from_min_max(pos2(0.3015, 0.21), pos2(0.8985, 0.63)), Rect::from_min_max(pos2(0.3915, 0.35), pos2(0.9885, 0.77))];
/// The servers last played on that are asked about.
const RECENT: usize = 6;
/// How often Steam is asked who is online and what they play.
const FRIENDS_EVERY: Duration = Duration::from_secs(5);
/// The friends' avatars down the right edge.
const RAIL: usize = 10;
/// The left bar's width, and where the game's column starts.
const SIDEBAR: f32 = 64.0;
const LEFT: f32 = 128.0;
/// The panel: where it starts, its size, the slide show's height at its top and its corners.
const PANEL_TOP: f32 = 360.0;
const PANEL: Vec2 = vec2(384.0, 316.0);
const BANNER: f32 = 180.0;
const BANNER_CORNERS: CornerRadius = CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 };
/// A row of the panel's lists, and how many show at once (the rest scroll).
const ROW: f32 = 24.0;
const ROWS: usize = 3;
/// How long a slide shows, how long the next takes to come in, and the slides at most.
const SLIDE_EVERY: f32 = 6.0;
const SLIDE_FADE: f32 = 0.45;
const SLIDES: usize = 6;
/// Start Game's size and its middle from the window's bottom-right corner; the menu button's.
const START: Vec2 = vec2(236.0, 56.0);
const START_FROM: Vec2 = vec2(241.0, 88.0);
const MENU_FROM: Vec2 = vec2(87.0, 88.0);
const MENU_RADIUS: f32 = 27.0;
/// The settings window's size: the plugins' list shows whole.
const SETTINGS: Vec2 = vec2(800.0, 660.0);

fn main() -> eframe::Result {
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
    let saved = std::fs::read_to_string(dir.join(config::FILE)).ok();
    // Where the games are is asked at the first start when either is not found, and at any
    // start while Half-Life is not (it is needed to play).
    let first = saved.is_none();
    let config = saved.map_or_else(Config::detected, |text| Config::parse(&text, Config::detected()));
    let hl_found = config::half_life_found(&config.half_life);
    let setup = !hl_found || (first && !config::cs2_found(&config.cs2));
    let missing = download::missing(&dir);
    // Opaque and square: a see-through window's corners come out white or black depending on
    // the GPU's surface, so the picture fills the whole window (Windows 11 rounds it itself).
    let viewport = egui::ViewportBuilder::default().with_inner_size(SIZE).with_resizable(false).with_decorations(false).with_title("Counter-Strike");
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "Counter-Strike",
        options,
        Box::new(move |cc| {
            let ctx = &cc.egui_ctx;
            fonts(ctx);
            style(ctx);
            let background = image::load_from_memory_with_format(BACKGROUND, image::ImageFormat::Jpeg).ok().map(|i| {
                let i = i.to_rgba8();
                ctx.load_texture("background", egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw()), egui::TextureOptions::LINEAR)
            });
            let repaint = ctx.clone();
            let servers = servers::ask(Path::new(&config.half_life), RECENT, move || repaint.request_repaint());
            let repaint = ctx.clone();
            let news = update::check(move || repaint.request_repaint());
            let repaint = ctx.clone();
            let maps = maps::Maps::new(config::cs2_package(&config.cs2), move || repaint.request_repaint());
            let profile = profile();
            // Steam's library beside the launcher (where `gs-steam` found it), for the friends.
            let dll = std::env::var_os("CSTRIKE_GAME_STEAM_API").map_or_else(|| dir.join("steam_api64.dll"), PathBuf::from);
            let steam_friends = profile.as_ref().and_then(|_| friends::Friends::new(&dll));
            let config_name = config::game_name(&config.half_life).unwrap_or_default();
            Ok(Box::new(Launcher {
                plugins: plugins::Plugins::read(&dir),
                dir,
                config,
                missing,
                download: None,
                error: None,
                background,
                servers,
                profile,
                steam_friends,
                online: Vec::new(),
                polled: None,
                friend_servers: (Vec::new(), Arc::default()),
                avatars: HashMap::new(),
                maps,
                opened: Instant::now(),
                slide: 0,
                slide_at: Instant::now(),
                slide_from: None,
                list: List::Servers,
                menu: false,
                settings: false,
                tab: Tab::Games,
                launching: None,
                player_name: config_name.clone(),
                config_name,
                setup,
                setup_error: None,
                shaders: None,
                after_shaders: None,
                repaint: ctx.clone(),
                news,
            }))
        }),
    )
}

/// Segoe UI from Windows' fonts when there (its regular for the text, semibold for buttons,
/// black for the title), egui's own otherwise.
fn fonts(ctx: &egui::Context) {
    let mut defs = egui::FontDefinitions::default();
    let dir = std::env::var_os("WINDIR").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from).join("Fonts");
    let fallback = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (family, file) in [("regular", "segoeui.ttf"), ("semibold", "seguisb.ttf"), ("black", "seguibl.ttf")] {
        let loaded = std::fs::read(dir.join(file)).ok().map(|data| defs.font_data.insert(family.to_owned(), Arc::new(egui::FontData::from_owned(data)))).is_some();
        let mut chain = if loaded { vec![family.to_owned()] } else { Vec::new() };
        chain.extend(fallback.iter().cloned());
        defs.families.insert(FontFamily::Name(family.into()), chain);
    }
    if defs.font_data.contains_key("regular")
        && let Some(p) = defs.families.get_mut(&FontFamily::Proportional)
    {
        p.insert(0, "regular".to_owned());
    }
    ctx.set_fonts(defs);
}

fn font(family: &str, size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(family.into()))
}

fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(15.0));
        s.text_styles.insert(egui::TextStyle::Button, font("semibold", 14.0));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.5));
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(14.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        let v = &mut s.visuals;
        v.extreme_bg_color = Color32::from_rgba_premultiplied(0, 0, 0, 150);
        v.selection.bg_fill = ACCENT.linear_multiply(0.5);
        v.override_text_color = Some(TEXT);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.noninteractive] {
            w.corner_radius = 8.into();
        }
    });
}

/// The logged-on Steam user: the avatar at the top of the left bar.
struct Profile {
    friends: gs_steam::SteamFriends,
    name: String,
    id: u64,
    avatar: Option<egui::TextureHandle>,
}

/// Steam's user when Steam runs (and `steam_api64.dll` is beside the launcher).
fn profile() -> Option<Profile> {
    let friends = gs_steam::SteamClient::init().ok()?.friends().ok()?;
    Some(Profile { name: friends.persona_name(), id: friends.steam_id(), friends, avatar: None })
}

/// The panel's lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum List {
    Servers,
    Friends,
    News,
}

const LISTS: [(List, &str); 3] = [(List::Servers, "Servers"), (List::Friends, "Friends"), (List::News, "News")];

/// The settings' pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Games,
    Plugins,
}

const TABS: [(Tab, &str); 2] = [(Tab::Games, "Games"), (Tab::Plugins, "Plugins")];

/// A slide of the slide show: the server it joins (none: the slide shown before there are
/// servers), its name, a line on it, its map.
struct Slide {
    join: Option<String>,
    title: String,
    line: String,
    map: Option<String>,
}

/// What a corner button shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Glyph {
    Close,
    Minimise,
    Gear,
}

struct Launcher {
    /// The launcher's folder, which the game is in.
    dir: PathBuf,
    config: Config,
    /// The game's plugins, as they were when the settings last opened, and which may run.
    plugins: plugins::Plugins,
    /// The upscaler's downloads not in place and their sizes in megabytes (each file checked
    /// against its digest: at start and after a download).
    missing: Vec<(&'static str, u64)>,
    download: Option<download::Shared>,
    error: Option<String>,
    background: Option<egui::TextureHandle>,
    servers: servers::Shared,
    profile: Option<Profile>,
    /// The friends online and what each plays, asked again every few seconds.
    steam_friends: Option<friends::Friends>,
    online: Vec<friends::Friend>,
    polled: Option<Instant>,
    /// The servers the friends in Counter-Strike are on (A2S ports), as asked.
    friend_servers: (Vec<SocketAddrV4>, servers::Shared),
    /// The friends' avatars Steam has given.
    avatars: HashMap<u64, egui::TextureHandle>,
    /// CS2's screenshots of the servers' maps.
    maps: maps::Maps,
    /// When the window opened (its intro).
    opened: Instant,
    /// The slide show: the slide shown, since when, and the one it came in over.
    slide: usize,
    slide_at: Instant,
    slide_from: Option<usize>,
    /// The panel's list shown.
    list: List,
    /// The menu beside Start Game open; the settings open, and their page shown.
    menu: bool,
    settings: bool,
    tab: Tab,
    /// The game started: when, and where it goes. The launch plays out, then the window closes.
    launching: Option<(Instant, String)>,
    /// The name the game plays under (its `config.cfg`'s when the launcher opened), as edited;
    /// a changed one goes to the game (`--nick`), which keeps it in its config from then on.
    player_name: String,
    config_name: String,
    /// Where the games are is being asked (the first start, or Half-Life not found), and what
    /// was wrong with the last folder picked.
    setup: bool,
    setup_error: Option<String>,
    /// CS2's shaders being checked and translated for this PC, before the game starts in CS2
    /// mode, and where the game goes once they are (`Some(None)`: no server).
    shaders: Option<shaders::Shared>,
    after_shaders: Option<Option<String>>,
    /// The window's context: threads ask it to paint again.
    repaint: egui::Context,
    /// GitHub's releases, once asked.
    news: update::Shared,
}

impl Launcher {
    /// Play: in CS2 mode CS2's shaders first ([`shaders`]: those not translated yet on this PC,
    /// shown left of Start Game as they go; at once when they all are), then [`Self::launch`].
    fn play(&mut self, server: Option<&str>) {
        if self.launching.is_some() || self.after_shaders.is_some() {
            return;
        }
        if self.cs2_look() {
            let repaint = self.repaint.clone();
            self.shaders = Some(shaders::start(self.dir.clone(), self.config.environment(), move || repaint.request_repaint()));
            self.after_shaders = Some(server.map(str::to_owned));
            return;
        }
        self.launch(server);
    }

    /// The game has CS2's look: its plugin runs, and CS2 is there.
    fn cs2_look(&self) -> bool {
        self.plugins.runs(cs2::ID) && config::cs2_found(&self.config.cs2)
    }

    /// The settings saved, the game started (straight to `server` when given); the launch
    /// plays out and the launcher closes.
    fn launch(&mut self, server: Option<&str>) {
        if self.launching.is_some() {
            return;
        }
        self.save();
        let steam = self.profile.is_some();
        // The game runs `name "<it>"`: no quote or command separator gets through.
        let name: String = self.player_name.trim().chars().filter(|c| !matches!(c, '"' | ';' | '\n' | '\r')).collect();
        let nick = (!name.is_empty() && name != self.config_name).then_some(name.as_str());
        let mut game = Command::new(self.dir.join(config::GAME));
        game.current_dir(&self.dir).args(self.config.arguments(server, steam, nick)).envs(self.config.environment());
        // The game is a console program: no console window of its own, what it prints to its log.
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            game.creation_flags(CREATE_NO_WINDOW);
        }
        if let Ok(log) = std::fs::File::create(self.dir.join(config::LOG))
            && let Ok(errors) = log.try_clone()
        {
            game.stdout(log).stderr(errors);
        }
        let started = game.spawn();
        match started {
            Ok(_) => self.launching = Some((Instant::now(), server.map_or_else(|| "Counter-Strike 1.6".to_owned(), |s| format!("Joining {s}")))),
            Err(e) => self.error = Some(format!("{}: {e}", config::GAME)),
        }
    }

    /// The settings written beside the game.
    fn save(&mut self) {
        if let Err(e) = std::fs::write(self.dir.join(config::FILE), self.config.text()) {
            self.error = Some(format!("{}: {e}", config::FILE));
        }
    }

    /// The settings opened, at their page `tab` when given, over the plugins as they are now.
    fn open_settings(&mut self, tab: Option<Tab>) {
        self.plugins = plugins::Plugins::read(&self.dir);
        self.tab = tab.unwrap_or(self.tab);
        self.menu = false;
        self.settings = true;
    }

    /// The player's word on the plugin in `file`.
    fn set_plugin(&mut self, file: &str, on: bool) {
        if let Err(e) = self.plugins.set(file, on) {
            self.error = Some(format!("The plugins' list: {e}"));
        }
    }

    /// The settings closed: saved, and the maps' screenshots taken from the CS2 folder now set.
    fn close_settings(&mut self) {
        self.settings = false;
        self.save();
        self.refresh_maps();
    }

    /// The maps' screenshots from the CS2 folder set, when it has changed.
    fn refresh_maps(&mut self) {
        let package = config::cs2_package(&self.config.cs2);
        if package != self.maps.package() {
            let repaint = self.repaint.clone();
            self.maps = maps::Maps::new(package, move || repaint.request_repaint());
        }
    }

    fn can_play(&self) -> bool {
        config::half_life_found(&self.config.half_life) && self.dir.join(config::GAME).is_file() && !self.preparing()
    }

    /// Whether CS2's shaders are being counted or translated, which the game waits for.
    fn preparing(&self) -> bool {
        self.shaders.as_ref().is_some_and(|p| shaders::lock(p).working())
    }

    /// How far the translation is, while there are modules to translate: done, of how many.
    fn translating(&self) -> Option<(usize, usize)> {
        let p = shaders::lock(self.shaders.as_ref()?);
        p.todo.filter(|_| p.working()).map(|todo| (p.done, todo))
    }

    /// What the upscaler's download is fetching and how far it is, while it runs.
    fn downloading(&self) -> Option<(&'static str, f32)> {
        let p = download::lock(self.download.as_ref()?);
        p.finished.is_none().then(|| (p.what, p.done as f32 / p.total.max(1) as f32))
    }

    /// The upscaler's download, once it has ended: the files checked again, what went wrong.
    fn poll_download(&mut self) {
        let finished = self.download.as_ref().and_then(|p| download::lock(p).finished.clone());
        if let Some(result) = finished {
            self.download = None;
            self.missing = download::missing(&self.dir);
            self.error = result.err();
        }
    }

    fn start_download(&mut self) {
        let repaint = self.repaint.clone();
        self.error = None;
        self.download = Some(download::start(self.dir.clone(), move || repaint.request_repaint()));
    }

    /// The look the game starts in, in two lines.
    fn looks(&self) -> (&'static str, &'static str) {
        let cs2 = self.cs2_look();
        let look = if cs2 { "Counter-Strike 2 look" } else { "Classic look" };
        let textures = match (self.plugins.runs(upscale::ID), cs2) {
            (true, true) => "AI textures and relief",
            (true, false) => "AI textures",
            (false, _) => "Original textures",
        };
        (look, textures)
    }

    /// The Steam user's avatar once Steam has it.
    fn profile_avatar(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        let p = self.profile.as_mut()?;
        if p.avatar.is_none() {
            match p.friends.avatar(p.id) {
                Some(a) => p.avatar = Some(ctx.load_texture("avatar", egui::ColorImage::from_rgba_unmultiplied([a.width as usize, a.height as usize], &a.rgba), egui::TextureOptions::LINEAR)),
                None => ctx.request_repaint_after(Duration::from_millis(300)),
            }
        }
        p.avatar.clone()
    }

    /// Where the window is dragged, and the top-right corner: the settings, minimise, close.
    fn window_bar(&mut self, ui: &mut egui::Ui, full: Rect) {
        let drag = Rect::from_min_max(pos2(full.left() + SIDEBAR, full.top()), pos2(full.right() - 140.0, full.top() + 60.0));
        if ui.interact(drag, Id::new("drag"), Sense::click_and_drag()).drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        let spot = |k: f32| Rect::from_center_size(pos2(full.right() - 36.0 - 40.0 * k, full.top() + 30.0), vec2(32.0, 32.0));
        if corner_button(ui, "close", spot(0.0), Glyph::Close).clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if corner_button(ui, "minimise", spot(1.0), Glyph::Minimise).clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        if corner_button(ui, "settings", spot(2.0), Glyph::Gear).on_hover_text("Settings").clicked() {
            self.open_settings(None);
        }
    }

    /// The dark bar down the left edge: the Steam user at the top; the game (picked) and a button
    /// to its folder at the bottom.
    fn sidebar(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        let bar = Rect::from_min_size(full.min, vec2(SIDEBAR, full.height()));
        let painter = ui.painter().clone();
        painter.rect_filled(bar, 0, BAR);
        painter.vline(bar.right(), bar.y_range(), Stroke::new(1.0, GLASS_LINE));
        let avatar = Rect::from_center_size(pos2(bar.center().x, full.top() + 36.0), vec2(36.0, 36.0));
        let id = Id::new("profile");
        let response = ui.interact(avatar, id, Sense::hover());
        let h = motion::hover(&ctx, id, response.hovered());
        match self.profile_avatar(&ctx) {
            Some(tex) => egui::Image::from_texture((tex.id(), tex.size_vec2())).corner_radius(10).paint_at(ui, avatar),
            None => {
                // No one logged on: a figure.
                painter.rect_filled(avatar, 10, Color32::from_gray(52));
                let c = avatar.center();
                painter.circle_filled(c + vec2(0.0, -5.0), 5.5, MUTED);
                painter.rect_filled(Rect::from_center_size(c + vec2(0.0, 8.5), vec2(20.0, 9.0)), CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 }, MUTED);
            }
        }
        if h > 0.0 {
            painter.rect_stroke(avatar.expand(3.0), 13, Stroke::new(1.5, TEXT.gamma_multiply(h)), StrokeKind::Inside);
        }
        response.on_hover_text(self.profile.as_ref().map_or("Steam is not running", |p| p.name.as_str()));
        let tile = Rect::from_center_size(pos2(bar.center().x, full.bottom() - 136.0), vec2(42.0, 42.0));
        if let Some(art) = &self.background {
            egui::Image::from_texture((art.id(), art.size_vec2())).uv(TILE_ART).corner_radius(9).paint_at(ui, tile);
        }
        painter.rect_stroke(tile.expand(4.0), 12, Stroke::new(2.0, TEXT), StrokeKind::Inside);
        ui.interact(tile, Id::new("game tile"), Sense::hover()).on_hover_text("Counter-Strike 1.6");
        painter.hline((bar.center().x - 12.0)..=(bar.center().x + 12.0), full.bottom() - 100.0, Stroke::new(1.0, Color32::from_white_alpha(36)));
        let folder = Rect::from_center_size(pos2(bar.center().x, full.bottom() - 66.0), vec2(36.0, 36.0));
        if folder_button(ui, folder).on_hover_text("Open the game's folder").clicked() {
            open(&self.dir);
        }
    }

    /// The game: a mark and its name as a logo, its version, its name and the look it starts in,
    /// and a button to the releases (a newer one, when there is).
    fn hero(&mut self, ui: &mut egui::Ui, full: Rect) {
        let x = full.left() + LEFT;
        let painter = ui.painter().clone();
        let mark_at = pos2(x + 15.0, full.top() + 84.0);
        mark(&painter, mark_at, TEXT);
        let name = spaced(&painter, "COUNTER-STRIKE", font("black", 24.0), TEXT, 1.0);
        painter.galley(pos2(x + 38.0, mark_at.y - name.size().y / 2.0), name, TEXT);
        let version = spaced(&painter, &format!("VERSION {}", env!("CARGO_PKG_VERSION")), font("semibold", 13.5), GOLD, 2.0);
        painter.galley(pos2(x, full.top() + 146.0), version, GOLD);
        painter.text(pos2(x - 2.0, full.top() + 162.0), Align2::LEFT_TOP, "Counter-Strike 1.6", font("semibold", 40.0), TEXT);
        let (look, textures) = self.looks();
        painter.text(pos2(x, full.top() + 222.0), Align2::LEFT_TOP, look, font("semibold", 19.0), GOLD);
        painter.text(pos2(x, full.top() + 248.0), Align2::LEFT_TOP, textures, font("semibold", 19.0), GOLD);
        let newer = update::newer(&update::lock(&self.news), env!("CARGO_PKG_VERSION")).map(|r| (format!("New version {}", r.tag), r.page.clone()));
        let (word, page, accent) = match newer {
            Some((word, page)) => (word, page, true),
            None => ("Release notes".to_owned(), update::RELEASES.to_owned(), false),
        };
        if outline_button(ui, pos2(x, full.top() + 292.0), &word, accent).clicked() {
            open(&page);
        }
    }

    /// The panel: the slide show, the tabs of its lists and the list shown.
    fn panel(&mut self, ui: &mut egui::Ui, full: Rect) {
        let panel = Rect::from_min_size(pos2(full.left() + LEFT, full.top() + PANEL_TOP), PANEL);
        let painter = ui.painter().clone();
        painter.rect(panel, 10, GLASS, Stroke::new(1.0, GLASS_LINE), StrokeKind::Inside);
        self.slide_show(ui, Rect::from_min_size(panel.min, vec2(PANEL.x, BANNER)));
        // The tabs; a short accent line slides under the one shown.
        let ty = panel.top() + BANNER + 22.0;
        let mut tx = panel.left() + 18.0;
        let mut under = tx;
        for (list, word) in LISTS {
            let galley = painter.layout_no_wrap(word.to_owned(), font("semibold", 15.5), Color32::PLACEHOLDER);
            let at = Rect::from_min_size(pos2(tx, ty - galley.size().y / 2.0), galley.size());
            let id = Id::new(("list", word));
            let response = ui.interact(at.expand(4.0), id, Sense::click());
            let shown = self.list == list;
            let h = motion::hover(ui.ctx(), id, response.hovered() && !shown);
            painter.galley(at.min, galley, if shown { TEXT } else { motion::mix(MUTED, TEXT, 0.7 * h) });
            if shown {
                under = at.center().x;
            }
            if response.clicked() {
                self.list = list;
            }
            tx = at.right() + 26.0;
        }
        let under = ui.ctx().animate_value_with_time(Id::new("list underline"), under, 0.2);
        painter.rect_filled(Rect::from_center_size(pos2(under, ty + 15.0), vec2(16.0, 3.0)), 1.5, ACCENT);
        let rows = Rect::from_min_size(pos2(panel.left() + 8.0, ty + 26.0), vec2(PANEL.x - 16.0, ROW * ROWS as f32));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rows), |ui| {
            egui::ScrollArea::vertical().id_salt(("rows", self.list as u8)).max_height(rows.height()).auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                self.rows(ui);
            });
        });
    }

    /// The list shown: the recent servers or the friends in Counter-Strike (a click joins one's
    /// server), or the releases (a click opens one's page).
    fn rows(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut join = None;
        match self.list {
            List::Servers => {
                let list = servers::lock(&self.servers).clone();
                if list.is_empty() {
                    row(ui, None, "The servers you play on show up here.", MUTED, "", MUTED, false);
                }
                for s in &list {
                    let response = match &s.state {
                        servers::State::Up { name, map, players, max_players } => row(ui, None, name, TEXT, &format!("{map}   {players}/{max_players}"), if *players > 0 { TEXT } else { MUTED }, true),
                        servers::State::Asking => row(ui, None, &s.address.to_string(), MUTED, "…", MUTED, true),
                        servers::State::Silent => row(ui, None, &s.address.to_string(), MUTED, "offline", MUTED, true),
                    };
                    if response.on_hover_text(format!("Join {}", s.address)).clicked() {
                        join = Some(s.address.to_string());
                    }
                }
            }
            List::Friends => {
                if self.steam_friends.is_none() {
                    row(ui, None, "Steam is not running", MUTED, "", MUTED, false);
                }
                let servers = servers::lock(&self.friend_servers.1).clone();
                let playing: Vec<friends::Friend> = self.online.iter().filter(|f| matches!(f.playing, friends::Playing::CounterStrike(_))).cloned().collect();
                if self.steam_friends.is_some() && playing.is_empty() {
                    row(ui, None, "No friends in Counter-Strike right now", MUTED, "", MUTED, false);
                }
                for f in &playing {
                    let server = match f.playing {
                        friends::Playing::CounterStrike(Some((game, query))) => Some((game, servers.iter().find(|s| s.address == query).map(|s| &s.state))),
                        _ => None,
                    };
                    let where_ = match server {
                        Some((_, Some(servers::State::Up { map, players, max_players, .. }))) => format!("{map}   {players}/{max_players}"),
                        Some((game, _)) => game.to_string(),
                        None => "In the menus".to_owned(),
                    };
                    let avatar = self.avatar(&ctx, f.id);
                    let response = row(ui, Some(avatar.as_ref()), &f.name, TEXT, &where_, if server.is_some() { GOOD } else { MUTED }, server.is_some());
                    if response.clicked()
                        && let Some((game, _)) = server
                    {
                        join = Some(game.to_string());
                    }
                }
            }
            List::News => {
                let news = update::lock(&self.news).clone();
                match news {
                    update::News::Asking => {
                        row(ui, None, "Asking GitHub…", MUTED, "", MUTED, false);
                    }
                    update::News::Failed => {
                        row(ui, None, "GitHub could not be reached", MUTED, "", MUTED, false);
                    }
                    update::News::Got(list) => {
                        if list.is_empty() {
                            row(ui, None, "No releases yet", MUTED, "", MUTED, false);
                        }
                        for r in &list {
                            let response = row(ui, None, &format!("{}   {}", r.tag, r.news), TEXT, &r.date, MUTED, true);
                            if response.on_hover_text(r.news.as_str()).clicked() {
                                open(&r.page);
                            }
                        }
                    }
                }
            }
        }
        if let Some(address) = join
            && self.can_play()
        {
            self.play(Some(&address));
        }
    }

    /// The slides: the servers the friends are on, then those last played on that answered, as
    /// many as [`SLIDES`]; one on the game before there are any.
    fn slides(&self) -> Vec<Slide> {
        let mut slides: Vec<Slide> = Vec::new();
        {
            let friend_servers = servers::lock(&self.friend_servers.1);
            for f in &self.online {
                let friends::Playing::CounterStrike(Some((game, query))) = f.playing else { continue };
                let Some(servers::State::Up { name, map, players, max_players }) = friend_servers.iter().find(|s| s.address == query).map(|s| &s.state) else { continue };
                let join = game.to_string();
                if slides.iter().all(|x| x.join.as_deref() != Some(join.as_str())) {
                    slides.push(Slide { join: Some(join), title: name.clone(), line: format!("{} is playing · {map} · {players}/{max_players}", f.name), map: Some(map.to_ascii_lowercase()) });
                }
            }
        }
        for s in servers::lock(&self.servers).iter() {
            let servers::State::Up { name, map, players, max_players } = &s.state else { continue };
            let join = s.address.to_string();
            if slides.iter().all(|x| x.join.as_deref() != Some(join.as_str())) {
                slides.push(Slide { join: Some(join), title: name.clone(), line: format!("{map} · {players}/{max_players} players"), map: Some(map.to_ascii_lowercase()) });
            }
        }
        slides.truncate(SLIDES);
        if slides.is_empty() {
            slides.push(Slide { join: None, title: "Counter-Strike 1.6".to_owned(), line: "The servers you play on show up here".to_owned(), map: None });
        }
        slides
    }

    /// The next slide `by` on of `n`, coming in over the one shown.
    fn turn_slide(&mut self, n: usize, by: usize) {
        let shown = self.slide % n;
        self.slide_from = Some(shown);
        self.slide = (shown + by) % n;
        self.slide_at = Instant::now();
    }

    /// The slide show at the panel's top: a slide every few seconds (held under the pointer,
    /// which brings arrows to turn them), each a server over its map; a click joins it.
    fn slide_show(&mut self, ui: &mut egui::Ui, banner: Rect) {
        let ctx = ui.ctx().clone();
        let slides = self.slides();
        let n = slides.len();
        let hovered = ui.rect_contains_pointer(banner);
        if n > 1 && !hovered && self.slide_at.elapsed().as_secs_f32() >= SLIDE_EVERY {
            self.turn_slide(n, 1);
        }
        let since = self.slide_at.elapsed().as_secs_f32();
        let shown = self.slide % n;
        let fade = easing::cubic_out(motion::span(since, 0.0, SLIDE_FADE));
        if fade < 1.0 {
            ctx.request_repaint();
        } else if n > 1 {
            ctx.request_repaint_after_secs((SLIDE_EVERY - since).max(0.05));
        }
        let zoom = 1.0 + 0.04 * motion::hover(&ctx, Id::new("banner"), hovered);
        if fade < 1.0
            && let Some(from) = self.slide_from
        {
            self.paint_slide(ui, banner, &slides[from % n], from % n, 1.0, zoom);
        }
        let slide = &slides[shown];
        self.paint_slide(ui, banner, slide, shown, fade, zoom);
        let painter = ui.painter().clone();
        gradient(&painter, Rect::from_min_max(pos2(banner.left(), banner.bottom() - 86.0), banner.max), Color32::TRANSPARENT, Color32::from_black_alpha(200), false);
        painter.rect_stroke(banner, BANNER_CORNERS, Stroke::new(1.0, Color32::from_white_alpha(36)), StrokeKind::Inside);
        let width = banner.width() - 32.0;
        painter.galley(pos2(banner.left() + 16.0, banner.bottom() - 52.0), elided(&painter, &slide.title, font("semibold", 17.0), TEXT.gamma_multiply(fade), width), TEXT);
        painter.galley(pos2(banner.left() + 16.0, banner.bottom() - 28.0), elided(&painter, &slide.line, FontId::proportional(13.0), GOLD.gamma_multiply(fade), width), GOLD);
        // Which slide of how many: small diamonds along the top.
        if n > 1 {
            let left = banner.center().x - (n as f32 - 1.0) * 7.0;
            for k in 0..n {
                let c = pos2(left + k as f32 * 14.0, banner.top() + 12.0);
                let (s, color) = if k == shown { (4.0, TEXT) } else { (3.0, Color32::from_white_alpha(110)) };
                painter.add(Shape::convex_polygon(vec![c + vec2(0.0, -s), c + vec2(s, 0.0), c + vec2(0.0, s), c + vec2(-s, 0.0)], color, Stroke::NONE));
            }
        }
        let mut response = ui.interact(banner, Id::new("banner"), if slide.join.is_some() { Sense::click() } else { Sense::hover() });
        if slide.join.is_some() {
            response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        let mut turn = 0;
        let arrows = motion::hover(&ctx, Id::new("banner arrows"), hovered && n > 1);
        if arrows > 0.0 {
            for (dir, x) in [(-1.0_f32, banner.left() + 24.0), (1.0, banner.right() - 24.0)] {
                let c = pos2(x, banner.center().y - 12.0);
                let id = Id::new(("banner arrow", dir < 0.0));
                let arrow = ui.interact(Rect::from_center_size(c, vec2(30.0, 30.0)), id, Sense::click());
                let h = motion::hover(&ctx, id, arrow.hovered());
                painter.circle_filled(c, 15.0, Color32::from_black_alpha(((110.0 + 80.0 * h) * arrows) as u8));
                let ink = Stroke::new(2.0, TEXT.gamma_multiply(arrows));
                painter.line_segment([c + vec2(-3.0 * dir, -6.0), c + vec2(3.0 * dir, 0.0)], ink);
                painter.line_segment([c + vec2(3.0 * dir, 0.0), c + vec2(-3.0 * dir, 6.0)], ink);
                if arrow.clicked() {
                    turn = if dir < 0.0 { n - 1 } else { 1 };
                }
            }
        }
        if turn > 0 {
            self.turn_slide(n, turn);
        } else if response.clicked()
            && let Some(join) = &slide.join
            && self.can_play()
        {
            self.play(Some(join));
        }
    }

    /// Slide `k` over the slide show by `alpha`, `zoom`ed in: its map's screenshot, else a part
    /// of the picture behind it all.
    fn paint_slide(&mut self, ui: &egui::Ui, banner: Rect, slide: &Slide, k: usize, alpha: f32, zoom: f32) {
        let ctx = ui.ctx().clone();
        let screenshot = slide.map.as_deref().and_then(|m| self.maps.get(&ctx, m));
        let (texture, uv) = match (&screenshot, &self.background) {
            (Some(t), _) => (t, cover_uv(t.size_vec2(), banner.size())),
            (None, Some(art)) => (art, SLIDE_ART[k % SLIDE_ART.len()]),
            (None, None) => {
                ui.painter().rect_filled(banner, BANNER_CORNERS, Color32::from_gray(30).gamma_multiply(alpha));
                return;
            }
        };
        let uv = Rect::from_center_size(uv.center(), uv.size() / zoom);
        egui::Image::from_texture((texture.id(), texture.size_vec2())).uv(uv).corner_radius(BANNER_CORNERS).tint(Color32::WHITE.gamma_multiply(alpha)).paint_at(ui, banner);
    }

    /// The bottom-right corner: Start Game, the menu button beside it, and left of it what is
    /// under way or wrong.
    fn corner(&mut self, ui: &mut egui::Ui, full: Rect) {
        let start = Rect::from_center_size(full.right_bottom() - START_FROM, START);
        if start_button(ui, start, self.can_play(), self.preparing()).clicked() {
            self.play(None);
        }
        if menu_button(ui, full.right_bottom() - MENU_FROM, self.menu).clicked() {
            self.menu = !self.menu;
        }
        self.status(ui, pos2(start.left() - 28.0, start.center().y));
    }

    /// Left of Start Game, ending at `at`: CS2's shaders translated or the upscaler's files
    /// downloaded (how far, a bar), else what went wrong, why the game cannot start, and the
    /// upscaler's files missing (a link that fetches them).
    fn status(&mut self, ui: &mut egui::Ui, at: Pos2) {
        let painter = ui.painter().clone();
        let under_way = self.translating().map(|(done, todo)| (format!("Preparing CS2 shaders · {done} / {todo}"), done as f32 / todo.max(1) as f32));
        let under_way = under_way.or_else(|| self.downloading().map(|(what, part)| (format!("Downloading {what} · {:.0}%", part * 100.0), part)));
        if let Some((words, part)) = under_way {
            painter.text(pos2(at.x, at.y - 5.0), Align2::RIGHT_BOTTOM, words, FontId::proportional(13.5), TEXT);
            let bar = Rect::from_min_max(pos2(at.x - 300.0, at.y + 2.0), pos2(at.x, at.y + 8.0));
            painter.rect_filled(bar, 3, Color32::from_white_alpha(40));
            painter.rect_filled(Rect::from_min_max(bar.min, pos2(bar.left() + bar.width() * part.clamp(0.0, 1.0), bar.bottom())), 3, ACCENT);
            return;
        }
        let mut lines: Vec<(&str, Color32)> = Vec::new();
        if let Some(e) = &self.error {
            lines.push((e.as_str(), BAD));
        }
        if !self.can_play() && !self.preparing() {
            lines.push(("Set the Half-Life folder in the settings to play.", BAD));
        }
        let files = self.plugins.runs(upscale::ID) && !self.missing.is_empty();
        let waiting = self.plugins.found.iter().filter(|f| matches!(self.plugins.said(f), Said::New | Said::Changed)).count();
        let count = lines.len() + usize::from(files) + usize::from(waiting > 0);
        let mut y = at.y - 10.0 * (count as f32 - 1.0);
        for (text, color) in lines {
            let galley = elided(&painter, text, FontId::proportional(13.5), color, 440.0);
            painter.galley(pos2(at.x - galley.size().x, y - galley.size().y / 2.0), galley, color);
            y += 20.0;
        }
        if waiting > 0 {
            let words = if waiting == 1 { "A new plugin is off until you let it run".to_owned() } else { format!("{waiting} new plugins are off until you let them run") };
            if status_link(ui, "plugins link", pos2(at.x, y), &words, "See").clicked() {
                self.open_settings(Some(Tab::Plugins));
            }
            y += 20.0;
        }
        if files {
            let mb: u64 = self.missing.iter().map(|(_, mb)| mb).sum();
            let names = self.missing.iter().map(|(n, _)| *n).collect::<Vec<_>>().join("\n");
            if status_link(ui, "files link", pos2(at.x, y), "AI textures need their files", &format!("Download {mb} MB")).on_hover_text(names).clicked() {
                self.start_download();
            }
        }
    }

    /// The menu over the menu button: the player's name, the Steam login, the game's folder, the
    /// settings. While it is open the page under it does not answer; a click on it closes the
    /// menu.
    fn menu_popup(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        let t = ctx.animate_bool_with_time(Id::new("menu shown"), self.menu, 0.14);
        if t <= 0.0 {
            return;
        }
        if self.menu && ui.interact(full, Id::new("menu outside"), Sense::click()).clicked() {
            self.menu = false;
        }
        let corner = full.right_bottom() - MENU_FROM + vec2(MENU_RADIUS, -MENU_RADIUS - 14.0 + 8.0 * (1.0 - t));
        let steam = self.profile.is_some();
        let (mut folder, mut settings) = (false, false);
        egui::Area::new(Id::new("menu")).order(egui::Order::Foreground).fixed_pos(corner).pivot(Align2::RIGHT_BOTTOM).show(&ctx, |ui| {
            ui.multiply_opacity(t);
            if !self.menu {
                ui.disable();
            }
            egui::Frame::new().fill(WINDOW).stroke(Stroke::new(1.0, GLASS_LINE)).corner_radius(12).inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                ui.set_width(264.0);
                ui.label(RichText::new("PLAYER NAME").font(font("semibold", 11.5)).color(MUTED));
                ui.add(egui::TextEdit::singleline(&mut self.player_name).hint_text("Player name").char_limit(31).desired_width(f32::INFINITY).margin(vec2(10.0, 7.0)).font(FontId::proportional(15.0)));
                ui.add_space(4.0);
                // How the game proves who it is to servers: Steam's ticket, or its own non-Steam one.
                ui.add_enabled_ui(steam, |ui| {
                    ui.horizontal(|ui| {
                        toggle(ui, &mut self.config.steam_auth);
                        ui.label("Log in with Steam");
                    });
                });
                if !steam {
                    ui.label(RichText::new("Steam is not running").small().color(MUTED));
                }
                ui.separator();
                folder = menu_item(ui, "Open the game's folder").clicked();
                settings = menu_item(ui, "Settings").clicked();
            });
        });
        if folder {
            open(&self.dir);
            self.menu = false;
        }
        if settings {
            self.open_settings(None);
        }
    }

    /// The settings, a window over the page shown `t` of the way in: their pages down its left
    /// (the games' folders and more launch options, the plugins), the page picked on its right.
    /// Nothing under it answers; closed, they are saved.
    fn settings_window(&mut self, ui: &mut egui::Ui, full: Rect, window: &eframe::Frame, t: f32) {
        ui.interact(full, Id::new("settings backdrop"), Sense::click());
        ui.painter().rect_filled(full, 0, Color32::from_black_alpha((150.0 * t) as u8));
        let modal = Rect::from_center_size(full.center() + vec2(0.0, 14.0 * (1.0 - t)), SETTINGS);
        let (mut close, mut pick, mut pick_builds, mut fetch) = (false, None, false, false);
        let downloading = self.downloading();
        // The plugins switched: their files, on or off.
        let mut switched: Vec<(String, bool)> = Vec::new();
        // Their settings set: whose, which, to what.
        let mut set: Vec<(String, String, String)> = Vec::new();
        ui.scope(|ui| {
            ui.multiply_opacity(t);
            if !self.settings {
                ui.disable();
            }
            let painter = ui.painter().clone();
            painter.rect(modal, 14, WINDOW, Stroke::new(1.0, GLASS_LINE), StrokeKind::Inside);
            let nav = Rect::from_min_size(modal.min, vec2(200.0, modal.height()));
            painter.rect_filled(nav, CornerRadius { nw: 14, sw: 14, ne: 0, se: 0 }, Color32::from_black_alpha(70));
            painter.text(nav.min + vec2(24.0, 28.0), Align2::LEFT_TOP, "Settings", font("semibold", 21.0), TEXT);
            for (i, (tab, word)) in TABS.into_iter().enumerate() {
                let item = Rect::from_min_size(pos2(nav.left() + 12.0, nav.top() + 82.0 + i as f32 * 44.0), vec2(nav.width() - 24.0, 38.0));
                let id = Id::new(("settings tab", i));
                let response = ui.interact(item, id, Sense::click());
                let shown = self.tab == tab;
                let h = motion::hover(ui.ctx(), id, response.hovered() && !shown);
                if shown {
                    painter.rect_filled(item, 8, Color32::from_white_alpha(18));
                    painter.rect_filled(Rect::from_min_size(pos2(item.left(), item.center().y - 8.0), vec2(3.0, 16.0)), 1.5, ACCENT);
                } else if h > 0.0 {
                    painter.rect_filled(item, 8, Color32::from_white_alpha((10.0 * h) as u8));
                }
                painter.text(pos2(item.left() + 16.0, item.center().y), Align2::LEFT_CENTER, word, font("semibold", 15.0), if shown { TEXT } else { motion::mix(MUTED, TEXT, h) });
                if response.clicked() {
                    self.tab = tab;
                }
            }
            close = corner_button(ui, "settings close", Rect::from_center_size(pos2(modal.right() - 30.0, modal.top() + 30.0), vec2(32.0, 32.0)), Glyph::Close).clicked();
            let content = Rect::from_min_max(pos2(nav.right() + 28.0, modal.top() + 24.0), pos2(modal.right() - 28.0, modal.bottom() - 24.0));
            let title = TABS.iter().find(|(tab, _)| *tab == self.tab).map_or("", |(_, word)| *word);
            painter.text(content.min, Align2::LEFT_TOP, title, font("semibold", 20.0), TEXT);
            ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_max(content.min + vec2(0.0, 48.0), content.max)), |ui| {
                egui::ScrollArea::vertical().id_salt("settings").auto_shrink(false).show(ui, |ui| match self.tab {
                    Tab::Games => {
                        card(ui, "Folders", |ui| {
                            if folder(ui, "Half-Life", &mut self.config.half_life, config::half_life_found) {
                                pick = Some(true);
                            }
                            ui.add_space(4.0);
                            if folder(ui, "Counter-Strike 2", &mut self.config.cs2, config::cs2_found) {
                                pick = Some(false);
                            }
                        });
                        card(ui, "Launch options", |ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.config.extra).hint_text("-windowed -w 1920 -h 1080").desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)));
                            ui.add_space(4.0);
                            switch(ui, &mut self.config.no_layers, true, "Keep other programs' overlays out", "A safer start, but no RivaTuner, Steam overlay or OBS game capture (window capture works)");
                        });
                    }
                    Tab::Plugins => {
                        card(ui, "Plugins", |ui| {
                            if self.plugins.found.is_empty() {
                                ui.label(RichText::new("None in the plugins folder").color(MUTED));
                            }
                            let said: Vec<Said> = self.plugins.found.iter().map(|f| self.plugins.said(f)).collect();
                            for (f, said) in self.plugins.found.iter_mut().zip(said) {
                                switched.extend(plugin_row(ui, f, said).map(|on| (f.file.clone(), on)));
                                if f.plugin.as_ref().is_ok_and(|m| m.id == upscale::ID) {
                                    fetch = upscaler_files(ui, downloading, &self.missing, self.error.as_deref());
                                }
                                if said == Said::On
                                    && let Some((cvar, value)) = plugin_settings(ui, f)
                                    && let Ok(m) = &f.plugin
                                {
                                    set.push((m.id.clone(), cvar, value));
                                }
                            }
                            ui.separator();
                            ui.horizontal(|ui| {
                                if pill_button(ui, "Open folder").clicked() {
                                    let dir = self.dir.join(cs_plugin_file::DIR);
                                    let _ = std::fs::create_dir_all(&dir);
                                    open(&dir);
                                }
                                ui.label(RichText::new("A plugin is code that runs as the game itself: let run only what you trust").small().color(MUTED));
                            });
                        });
                        card(ui, "Writing plugins", |ui| {
                            switch(ui, &mut self.config.dev_plugins, true, "Dev mode", "Every plugin not switched off runs, and a new build takes the old one's place in the running game");
                            ui.add_enabled_ui(self.config.dev_plugins, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label("Build folder");
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        pick_builds = pill_button(ui, "Browse…").clicked();
                                        if !self.config.dev_dir.is_empty() && !Path::new(&self.config.dev_dir).is_dir() {
                                            ui.label(RichText::new("not found").color(BAD));
                                        }
                                    });
                                });
                                let hint = "Your crate's target\\release; empty: the plugins folder alone";
                                ui.add(egui::TextEdit::singleline(&mut self.config.dev_dir).hint_text(hint).desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)));
                            });
                        });
                    }
                });
            });
        });
        if let Some(half_life) = pick {
            self.pick_folder(ui.ctx(), window, half_life);
        }
        for (file, on) in switched {
            self.set_plugin(&file, on);
        }
        for (id, cvar, value) in set {
            if let Err(e) = self.plugins.set_value(&id, &cvar, &value) {
                self.error = Some(format!("The plugin's setting is not kept: {e}"));
            }
        }
        if fetch {
            self.start_download();
        }
        if pick_builds && let Some(dir) = rfd::FileDialog::new().set_title("Where are your plugins built?").set_parent(window).pick_folder() {
            self.config.dev_dir = dir.display().to_string();
        }
        if close {
            self.close_settings();
        }
    }

    /// Steam, joined once it runs (asked again every few seconds until then); the friends
    /// online, asked of it every few seconds; the servers of those in Counter-Strike asked anew
    /// when they change.
    fn poll_friends(&mut self, ctx: &egui::Context) {
        if self.polled.is_some_and(|t| t.elapsed() < FRIENDS_EVERY) {
            return;
        }
        self.polled = Some(Instant::now());
        ctx.request_repaint_after(FRIENDS_EVERY);
        if self.profile.is_none() {
            self.profile = profile();
            let dll = std::env::var_os("CSTRIKE_GAME_STEAM_API").map_or_else(|| self.dir.join("steam_api64.dll"), PathBuf::from);
            self.steam_friends = self.profile.as_ref().and_then(|_| friends::Friends::new(&dll));
        }
        let Some(f) = &self.steam_friends else { return };
        self.online = f.online();
        let mut queried: Vec<SocketAddrV4> = self.online.iter().filter_map(|f| match f.playing { friends::Playing::CounterStrike(Some((_, query))) => Some(query), _ => None }).collect();
        queried.sort();
        queried.dedup();
        if queried != self.friend_servers.0 {
            let repaint = ctx.clone();
            self.friend_servers = (queried.clone(), servers::ask_all(queried, move || repaint.request_repaint()));
        }
    }

    /// A friend's avatar once Steam has it.
    fn avatar(&mut self, ctx: &egui::Context, id: u64) -> Option<egui::TextureHandle> {
        if let Some(t) = self.avatars.get(&id) {
            return Some(t.clone());
        }
        let a = self.profile.as_ref()?.friends.avatar(id);
        let Some(a) = a else {
            ctx.request_repaint_after(Duration::from_millis(300));
            return None;
        };
        let texture = ctx.load_texture(format!("avatar {id}"), egui::ColorImage::from_rgba_unmultiplied([a.width as usize, a.height as usize], &a.rgba), egui::TextureOptions::LINEAR);
        self.avatars.insert(id, texture.clone());
        Some(texture)
    }

    /// The friends online down the right edge, those in Counter-Strike first: their avatars,
    /// ringed in green while in Counter-Strike, dimmed while in no game; a hover tells what each
    /// plays, a click joins one's server.
    fn friends_rail(&mut self, ui: &mut egui::Ui, full: Rect) {
        if self.steam_friends.is_none() {
            return;
        }
        let ctx = ui.ctx().clone();
        let mut shown: Vec<friends::Friend> = self.online.clone();
        shown.sort_by_key(|f| match f.playing {
            friends::Playing::CounterStrike(Some(_)) => 0,
            friends::Playing::CounterStrike(None) => 1,
            friends::Playing::Other => 2,
            friends::Playing::Nothing => 3,
        });
        shown.truncate(RAIL);
        let mut join = None;
        for (i, f) in shown.iter().enumerate() {
            let spot = Rect::from_center_size(pos2(full.right() - 34.0, full.top() + 92.0 + i as f32 * 42.0), vec2(30.0, 30.0));
            let id = Id::new(("friend", f.id));
            let response = ui.interact(spot, id, Sense::click());
            let h = motion::hover(&ctx, id, response.hovered());
            ui.painter().circle_filled(spot.center() + vec2(0.0, 1.0), 17.0, Color32::from_black_alpha(90));
            let tint = if f.playing == friends::Playing::Nothing { Color32::from_gray(140) } else { Color32::WHITE };
            match self.avatar(&ctx, f.id) {
                Some(t) => egui::Image::from_texture((t.id(), t.size_vec2())).corner_radius(15).tint(tint).paint_at(ui, spot),
                None => {
                    ui.painter().circle_filled(spot.center(), 15.0, Color32::from_gray(70));
                    ui.painter().text(spot.center(), Align2::CENTER_CENTER, f.name.chars().next().unwrap_or('?').to_uppercase().to_string(), font("semibold", 14.0), TEXT);
                }
            }
            let in_cs = matches!(f.playing, friends::Playing::CounterStrike(_));
            let ring = motion::mix(if in_cs { GOOD } else { Color32::TRANSPARENT }, ACCENT, h);
            if ring.a() > 0 {
                ui.painter().circle_stroke(spot.center(), 17.0, Stroke::new(1.8, ring));
            }
            let about = match f.playing {
                friends::Playing::CounterStrike(Some(_)) => "In Counter-Strike: click to join",
                friends::Playing::CounterStrike(None) => "In Counter-Strike",
                friends::Playing::Other => "In another game",
                friends::Playing::Nothing => "Online",
            };
            let response = response.on_hover_text(format!("{}\n{about}", f.name));
            if response.clicked()
                && let friends::Playing::CounterStrike(Some((game, _))) = f.playing
            {
                join = Some(game.to_string());
            }
        }
        if let Some(address) = join
            && self.can_play()
        {
            self.play(Some(&address));
        }
    }

    /// The question at the first start (or while Half-Life is not found): where Half-Life is
    /// (needed to play) and where Counter-Strike 2 is (for the CS2 look), each picked in the
    /// system's folder dialog, a folder in or under the game's taken as the game's.
    fn setup_panel(&mut self, ui: &mut egui::Ui, full: Rect, window: &eframe::Frame) {
        ui.painter().rect_filled(full, 0, Color32::from_black_alpha(150));
        let card = Rect::from_center_size(full.center(), vec2(560.0, 336.0));
        ui.painter().rect(card, 14, WINDOW, Stroke::new(1.0, GLASS_LINE), StrokeKind::Inside);
        let (hl, cs2) = (config::half_life_found(&self.config.half_life), config::cs2_found(&self.config.cs2));
        let mut pick = None;
        let mut done = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(card.shrink(26.0)), |ui| {
            ui.label(RichText::new("Where are your games?").font(font("semibold", 24.0)).color(TEXT));
            ui.label(RichText::new("Show the launcher their folders once, it keeps them.").color(MUTED));
            ui.add_space(16.0);
            if game_row(ui, "Half-Life", &self.config.half_life, hl, "needed to play") {
                pick = Some(true);
            }
            ui.add_space(10.0);
            if game_row(ui, "Counter-Strike 2", &self.config.cs2, cs2, "optional: for the CS2 look") {
                pick = Some(false);
            }
            ui.add_space(10.0);
            if let Some(e) = &self.setup_error {
                ui.label(RichText::new(e).color(BAD));
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
                done = pill_button(ui, if hl { "Continue" } else { "Later" }).clicked();
            });
        });
        if let Some(half_life) = pick {
            self.pick_folder(ui.ctx(), window, half_life);
        }
        if done {
            self.setup = false;
            self.save();
            self.refresh_maps();
        }
    }

    /// The system's folder dialog for Half-Life's folder (or CS2's), over the launcher's
    /// window; a folder in or under the game's is taken as the game's, else what is wrong.
    fn pick_folder(&mut self, ctx: &egui::Context, window: &eframe::Frame, half_life: bool) {
        let (title, current) = if half_life { ("Where is Half-Life?", &self.config.half_life) } else { ("Where is Counter-Strike 2?", &self.config.cs2) };
        let steam = Path::new("C:\\Program Files (x86)\\Steam\\steamapps\\common");
        let start = Some(Path::new(current.as_str())).filter(|p| !current.is_empty() && p.is_dir()).unwrap_or(steam);
        let Some(picked) = rfd::FileDialog::new().set_title(title).set_directory(start).set_parent(window).pick_folder() else { return };
        self.setup_error = None;
        if half_life {
            match config::half_life_in(&picked) {
                Some(dir) => {
                    self.config.half_life = dir;
                    // Its servers and its player's name.
                    let repaint = ctx.clone();
                    self.servers = servers::ask(Path::new(&self.config.half_life), RECENT, move || repaint.request_repaint());
                    self.config_name = config::game_name(&self.config.half_life).unwrap_or_default();
                    if self.player_name.trim().is_empty() {
                        self.player_name = self.config_name.clone();
                    }
                }
                None => self.setup_error = Some(format!("No cstrike folder in {}", picked.display())),
            }
        } else {
            match config::cs2_in(&picked) {
                Some(dir) => self.config.cs2 = dir,
                None => self.setup_error = Some(format!("No Counter-Strike 2 in {}", picked.display())),
            }
        }
    }
}

/// `words` ending at `at` with a link after them, underlined under the pointer.
fn status_link(ui: &mut egui::Ui, id: &str, at: Pos2, words: &str, link: &str) -> egui::Response {
    let painter = ui.painter().clone();
    let link = painter.layout_no_wrap(link.to_owned(), font("semibold", 13.5), ACCENT);
    let link_at = Rect::from_min_size(pos2(at.x - link.size().x, at.y - link.size().y / 2.0), link.size());
    let response = ui.interact(link_at, Id::new(id), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        painter.hline(link_at.x_range(), link_at.bottom(), Stroke::new(1.0, ACCENT));
    }
    painter.galley(link_at.min, link, ACCENT);
    painter.text(pos2(link_at.left() - 10.0, at.y), Align2::RIGHT_CENTER, words, FontId::proportional(13.5), MUTED);
    response
}

/// `what` (a page, a folder) opened by the system: a page in the default browser.
fn open(what: impl AsRef<OsStr>) {
    #[cfg(windows)]
    let opener = "explorer";
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(not(any(windows, target_os = "macos")))]
    let opener = "xdg-open";
    let _ = Command::new(opener).arg(what).spawn();
}

/// `rect` shaded from `from` to `to`: left to right when `across`, else top to bottom.
fn gradient(painter: &egui::Painter, rect: Rect, from: Color32, to: Color32, across: bool) {
    let mut mesh = egui::Mesh::default();
    let (top_right, bottom_left) = if across { (to, from) } else { (from, to) };
    mesh.colored_vertex(rect.left_top(), from);
    mesh.colored_vertex(rect.right_top(), top_right);
    mesh.colored_vertex(rect.left_bottom(), bottom_left);
    mesh.colored_vertex(rect.right_bottom(), to);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(Shape::mesh(mesh));
}

/// The picture darkened where words stand on it: its left, its bottom, a little along its top.
fn shade(painter: &egui::Painter, full: Rect) {
    gradient(painter, Rect::from_min_max(full.min, pos2(full.left() + full.width() * 0.6, full.bottom())), Color32::from_black_alpha(140), Color32::TRANSPARENT, true);
    gradient(painter, Rect::from_min_max(pos2(full.left(), full.bottom() - 240.0), full.max), Color32::TRANSPARENT, Color32::from_black_alpha(130), false);
    gradient(painter, Rect::from_min_max(full.min, pos2(full.right(), full.top() + 90.0)), Color32::from_black_alpha(80), Color32::TRANSPARENT, false);
}

/// The logo's mark: a crosshair's ring and its four lines.
fn mark(painter: &egui::Painter, c: Pos2, color: Color32) {
    let ink = Stroke::new(2.2, color);
    painter.circle_stroke(c, 10.0, ink);
    for k in 0..4 {
        let a = k as f32 * FRAC_PI_2;
        let d = vec2(a.cos(), a.sin());
        painter.line_segment([c + d * 5.0, c + d * 15.0], ink);
    }
    painter.circle_filled(c, 1.6, color);
}

/// `text` laid out with `spacing` more between its letters.
fn spaced(painter: &egui::Painter, text: &str, font: FontId, color: Color32, spacing: f32) -> Arc<egui::Galley> {
    let format = egui::TextFormat { font_id: font, color, extra_letter_spacing: spacing, ..Default::default() };
    painter.layout_job(egui::text::LayoutJob::single_section(text.to_owned(), format))
}

/// A round button in a corner, its glyph white: a hover lights a disc under it (and turns the
/// gear).
fn corner_button(ui: &mut egui::Ui, name: &str, rect: Rect, glyph: Glyph) -> egui::Response {
    let id = Id::new(("corner button", name));
    let response = ui.interact(rect, id, Sense::click());
    let h = motion::hover(ui.ctx(), id, response.hovered());
    let p = motion::press(ui.ctx(), id, response.is_pointer_button_down_on());
    let painter = ui.painter();
    if h > 0.0 || p > 0.0 {
        painter.circle_filled(rect.center(), rect.width() / 2.0, Color32::from_white_alpha((26.0 * h + 16.0 * p) as u8));
    }
    let (c, ink) = (rect.center(), Stroke::new(1.5, TEXT));
    match glyph {
        Glyph::Close => {
            let s = 6.0;
            painter.line_segment([c + vec2(-s, -s), c + vec2(s, s)], ink);
            painter.line_segment([c + vec2(-s, s), c + vec2(s, -s)], ink);
        }
        Glyph::Minimise => {
            painter.line_segment([c + vec2(-6.0, 0.0), c + vec2(6.0, 0.0)], ink);
        }
        Glyph::Gear => {
            let turn = h * TAU / 16.0;
            for k in 0..8 {
                let a = turn + k as f32 * TAU / 8.0;
                let d = vec2(a.cos(), a.sin());
                painter.line_segment([c + d * 6.0, c + d * 9.0], Stroke::new(2.6, TEXT));
            }
            painter.circle_stroke(c, 6.2, Stroke::new(1.6, TEXT));
            painter.circle_stroke(c, 2.4, Stroke::new(1.5, TEXT));
        }
    }
    response
}

/// The game's folder on the left bar: a folder on a rounded square that lightens under a hover.
fn folder_button(ui: &mut egui::Ui, rect: Rect) -> egui::Response {
    let id = Id::new("folder button");
    let response = ui.interact(rect, id, Sense::click());
    let h = motion::hover(ui.ctx(), id, response.hovered());
    let painter = ui.painter();
    painter.rect_filled(rect, 10, motion::mix(Color32::from_rgba_premultiplied(46, 46, 52, 210), Color32::from_rgba_premultiplied(76, 76, 84, 230), h));
    let body = Rect::from_center_size(rect.center() + vec2(0.0, 1.5), vec2(18.0, 12.0));
    let ink = Stroke::new(1.5, TEXT);
    painter.rect_stroke(body, 2, ink, StrokeKind::Middle);
    painter.add(Shape::line(vec![body.left_top(), body.left_top() + vec2(0.0, -3.0), body.left_top() + vec2(6.0, -3.0), body.left_top() + vec2(8.0, 0.0)], ink));
    response
}

/// Start Game: the accent, lighter under a hover and darker pressed, a dark disc with the play
/// mark at its left; grey while the game cannot start ("Preparing…" while CS2's shaders are).
fn start_button(ui: &mut egui::Ui, rect: Rect, enabled: bool, preparing: bool) -> egui::Response {
    let id = Id::new("start");
    let mut response = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    let h = motion::hover(ui.ctx(), id, enabled && response.hovered());
    let p = motion::press(ui.ctx(), id, enabled && response.is_pointer_button_down_on());
    let painter = ui.painter();
    let r = Rect::from_center_size(rect.center(), rect.size() * (1.0 - 0.03 * p));
    let fill = if enabled { motion::mix(motion::mix(ACCENT, ACCENT_HOT, h), ACCENT_DOWN, p) } else { Color32::from_gray(120) };
    painter.rect_filled(r, r.height() / 2.0, fill);
    let disc = pos2(r.left() + 32.0, r.center().y);
    painter.circle_filled(disc, 14.0, INK);
    let tip = disc + vec2(1.5, 0.0);
    painter.add(Shape::convex_polygon(vec![tip + vec2(-4.0, -6.0), tip + vec2(6.0, 0.0), tip + vec2(-4.0, 6.0)], fill, Stroke::NONE));
    let word = if preparing { "Preparing…" } else { "Start Game" };
    painter.text(pos2((disc.x + 14.0 + r.right()) / 2.0, r.center().y), Align2::CENTER_CENTER, word, font("semibold", 18.0), INK);
    if !enabled && !preparing {
        response = response.on_hover_text("Set the Half-Life folder in the settings");
    }
    response
}

/// The round button beside Start Game that opens its menu: three lines, lighter under a hover
/// or while the menu is open.
fn menu_button(ui: &mut egui::Ui, centre: Pos2, open: bool) -> egui::Response {
    let id = Id::new("menu button");
    let response = ui.interact(Rect::from_center_size(centre, Vec2::splat(2.0 * MENU_RADIUS)), id, Sense::click());
    let h = motion::hover(ui.ctx(), id, response.hovered() || open);
    let painter = ui.painter();
    let fill = motion::mix(Color32::from_rgba_premultiplied(28, 28, 32, 190), Color32::from_rgba_premultiplied(62, 62, 68, 220), h);
    painter.circle(centre, MENU_RADIUS, fill, Stroke::new(1.0, Color32::from_white_alpha(30)));
    for k in [-1.0, 0.0, 1.0] {
        painter.line_segment([centre + vec2(-8.0, 6.0 * k), centre + vec2(8.0, 6.0 * k)], Stroke::new(1.8, TEXT));
    }
    response
}

/// A row of the menu: its word, a hover lighting it.
fn menu_item(ui: &mut egui::Ui, word: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let h = motion::hover(ui.ctx(), response.id, response.hovered());
    let painter = ui.painter();
    if h > 0.0 {
        painter.rect_filled(rect, 8, Color32::from_white_alpha((16.0 * h) as u8));
    }
    painter.text(pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, word, FontId::proportional(14.5), TEXT);
    response
}

/// A button framed in a thin line at `at` (the accent's when `accent`): a hover lights it.
fn outline_button(ui: &mut egui::Ui, at: Pos2, word: &str, accent: bool) -> egui::Response {
    let painter = ui.painter().clone();
    let color = if accent { ACCENT } else { TEXT };
    let galley = painter.layout_no_wrap(word.to_owned(), font("semibold", 13.5), color);
    let rect = Rect::from_min_size(at, vec2(galley.size().x + 30.0, 40.0));
    let id = Id::new("releases button");
    let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = motion::hover(ui.ctx(), id, response.hovered());
    let p = motion::press(ui.ctx(), id, response.is_pointer_button_down_on());
    let fill = motion::mix(motion::mix(Color32::from_black_alpha(50), Color32::from_white_alpha(26), h), Color32::from_white_alpha(40), p);
    painter.rect(rect, 7, fill, Stroke::new(1.2, color.gamma_multiply(0.7 + 0.3 * h)), StrokeKind::Inside);
    painter.galley(rect.center() - galley.size() / 2.0, galley, color);
    response
}

/// A row of the panel's lists: an avatar when given (`Some(None)`: not yet), `left` cut to fit
/// before `right`; answering a click when `live`, lit under a hover.
fn row(ui: &mut egui::Ui, avatar: Option<Option<&egui::TextureHandle>>, left: &str, left_color: Color32, right: &str, right_color: Color32, live: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), if live { Sense::click() } else { Sense::hover() });
    let h = motion::hover(ui.ctx(), response.id, live && response.hovered());
    let painter = ui.painter();
    if h > 0.0 {
        painter.rect_filled(rect, 6, Color32::from_white_alpha((16.0 * h) as u8));
    }
    let mut x = rect.left() + 10.0;
    if let Some(texture) = avatar {
        let spot = Rect::from_min_size(pos2(x, rect.center().y - 8.0), vec2(16.0, 16.0));
        match texture {
            Some(t) => egui::Image::from_texture((t.id(), t.size_vec2())).corner_radius(4).paint_at(ui, spot),
            None => {
                painter.rect_filled(spot, 4, Color32::from_gray(70));
            }
        }
        x = spot.right() + 8.0;
    }
    let right = painter.layout_no_wrap(right.to_owned(), FontId::proportional(13.0), right_color);
    let right_x = rect.right() - 10.0 - right.size().x;
    painter.galley(pos2(right_x, rect.center().y - right.size().y / 2.0), right, right_color);
    let left = elided(painter, left, FontId::proportional(13.5), left_color, (right_x - 12.0 - x).max(10.0));
    painter.galley(pos2(x, rect.center().y - left.size().y / 2.0), left, left_color);
    if live { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response }
}

/// A pill with a word, laid out where it stands: a hover warms it to the accent, a press
/// shrinks it.
fn pill_button(ui: &mut egui::Ui, word: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(word.to_owned(), font("semibold", 13.5), Color32::PLACEHOLDER);
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(28.0, 14.0), Sense::click());
    let h = motion::hover(ui.ctx(), response.id, response.hovered());
    let p = motion::press(ui.ctx(), response.id, response.is_pointer_button_down_on());
    let r = Rect::from_center_size(rect.center(), rect.size() * (1.0 + 0.03 * h - 0.05 * p));
    ui.painter().rect_filled(r, r.height() / 2.0, motion::mix(Color32::from_rgba_premultiplied(48, 50, 58, 210), ACCENT, h));
    ui.painter().galley(r.center() - galley.size() / 2.0, galley, motion::mix(TEXT, INK, h));
    response
}

/// One line of `text`, cut with an ellipsis at `width`.
fn elided(painter: &egui::Painter, text: &str, font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), egui::TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping { max_width: width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    painter.layout_job(job)
}

/// A card: a rounded panel with a small title over what is in it, as wide as the room.
fn card(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(Color32::from_rgba_premultiplied(30, 32, 38, 170)).corner_radius(12).inner_margin(egui::Margin::same(14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title.to_uppercase()).font(font("semibold", 12.0)).color(MUTED));
        ui.add_space(2.0);
        add(ui);
    });
    ui.add_space(10.0);
}

/// A game in the first start's question: its name and whether it is found (else `missing`, why
/// it is asked), its folder, and a button to pick it; whether that was pressed.
fn game_row(ui: &mut egui::Ui, name: &str, path: &str, found: bool, missing: &str) -> bool {
    let mut browse = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).font(font("semibold", 16.0)).color(TEXT));
                let (state, color) = if found { ("found", GOOD) } else { (missing, MUTED) };
                ui.label(RichText::new(state).color(color));
            });
            let shown = if path.is_empty() { "No folder yet" } else { path };
            ui.add(egui::Label::new(RichText::new(shown).small().color(MUTED)).truncate());
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            browse = pill_button(ui, "Browse…").clicked();
        });
    });
    browse
}

/// A folder: its name, a button to pick it and whether it is the folder looked for, then the path
/// to edit; whether the button was pressed.
fn folder(ui: &mut egui::Ui, name: &str, path: &mut String, found: fn(&str) -> bool) -> bool {
    let mut browse = false;
    ui.horizontal(|ui| {
        ui.label(name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            browse = pill_button(ui, "Browse…").clicked();
            if found(path) {
                ui.label(RichText::new("found").color(GOOD));
            } else {
                ui.label(RichText::new("not found").color(BAD));
            }
        });
    });
    ui.add(egui::TextEdit::singleline(path).desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)));
    browse
}

/// A switch with its name and a line on what it does; greyed out when it cannot be used.
fn switch(ui: &mut egui::Ui, on: &mut bool, enabled: bool, name: &str, about: &str) {
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            toggle(ui, on);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(name);
                ui.label(RichText::new(about).small().color(MUTED));
            });
        });
    });
}

/// A plugin's file: its switch, what it says of itself, and what there is to say of it; what it
/// was switched to.
fn plugin_row(ui: &mut egui::Ui, f: &plugins::Found, said: Said) -> Option<bool> {
    let mut on = said == Said::On;
    let was = on;
    let (name, version, about) = match &f.plugin {
        Ok(m) => (m.name.as_str(), m.version.as_str(), m.about.as_str()),
        Err(_) => (f.file.as_str(), "", ""),
    };
    let (word, color) = match said {
        Said::On | Said::Off => (String::new(), MUTED),
        Said::New => ("New: it runs once you switch it on".to_owned(), ACCENT),
        Said::Changed => ("Its file is not the one you let run: switch it on if you know why".to_owned(), ACCENT),
        Said::CannotRun => (f.plugin.as_ref().err().map(|e| format!("It {e}")).unwrap_or_default(), BAD),
    };
    ui.horizontal(|ui| {
        ui.add_enabled_ui(said != Said::CannotRun, |ui| toggle(ui, &mut on));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                ui.label(name);
                ui.label(RichText::new(version).small().color(MUTED));
            });
            for (text, color) in [(about, MUTED), (word.as_str(), color)] {
                if !text.is_empty() {
                    ui.label(RichText::new(text).small().color(color));
                }
            }
        })
        .response
        .on_hover_text(&f.file);
    });
    (on != was).then_some(on)
}

/// The upscaler's files, under its row: there, being fetched (what, how far), or a button to
/// fetch the `missing` ones; whether it was pressed.
fn upscaler_files(ui: &mut egui::Ui, downloading: Option<(&str, f32)>, missing: &[(&str, u64)], error: Option<&str>) -> bool {
    let mut fetch = false;
    ui.indent("upscaler files", |ui| {
        if let Some((what, part)) = downloading {
            ui.label(RichText::new(format!("Downloading {what}…")).small().color(MUTED));
            ui.add(egui::ProgressBar::new(part).show_percentage().fill(ACCENT.linear_multiply(0.6)));
            return;
        }
        if let Some(e) = error {
            ui.label(RichText::new(e).small().color(BAD));
        }
        if missing.is_empty() {
            ui.label(RichText::new("AI files ready").small().color(GOOD));
            return;
        }
        ui.horizontal(|ui| {
            let mb: u64 = missing.iter().map(|(_, mb)| mb).sum();
            let names = missing.iter().map(|(n, _)| *n).collect::<Vec<_>>().join("\n");
            ui.label(RichText::new("AI files are missing").small().color(MUTED));
            fetch = pill_button(ui, &format!("Download {mb} MB")).on_hover_text(names).clicked();
        });
    });
    fetch
}

/// The settings of a plugin that ran, folded away under its row: the cvar just set and its value.
fn plugin_settings(ui: &mut egui::Ui, f: &mut plugins::Found) -> Option<(String, String)> {
    if f.settings.is_empty() {
        return None;
    }
    let mut set = None;
    ui.indent(&f.file, |ui| {
        egui::CollapsingHeader::new(RichText::new("Settings").small().color(MUTED)).id_salt(&f.file).show(ui, |ui| {
            for (setting, value) in &mut f.settings {
                // (A slider is kept when it is let go.)
                let settled = ui.horizontal(|ui| setting_control(ui, setting, value)).inner;
                if settled {
                    set = Some((setting.cvar.clone(), value.clone()));
                }
            }
        });
    });
    set
}

/// A setting's label and control at `value`: whether it was set to another.
fn setting_control(ui: &mut egui::Ui, setting: &Setting, value: &mut String) -> bool {
    let number = value.trim().parse::<f32>().unwrap_or(0.0);
    match &setting.kind {
        SettingKind::Switch => {
            let mut on = number != 0.0;
            let changed = toggle(ui, &mut on).changed();
            ui.label(&setting.label);
            if changed {
                *value = u8::from(on).to_string();
            }
            changed
        }
        SettingKind::Slider { from, to, step } => {
            ui.label(&setting.label);
            let mut at = number;
            let slider = ui.add(egui::Slider::new(&mut at, *from..=*to).step_by(f64::from(*step)));
            if slider.changed() {
                *value = setting.slid(at);
            }
            slider.drag_stopped() || (slider.changed() && !slider.dragged())
        }
        SettingKind::Choice(options) => {
            ui.label(&setting.label);
            let was = number as usize;
            let mut at = was;
            egui::ComboBox::from_id_salt(&setting.cvar).show_index(ui, &mut at, options.len(), |k| options.get(k).cloned().unwrap_or_default());
            if at != was {
                *value = at.to_string();
            }
            at != was
        }
        SettingKind::Text => {
            ui.label(&setting.label);
            ui.add(egui::TextEdit::singleline(value).char_limit(127)).changed()
        }
    }
}

/// egui's toggle switch (its demo's): a pill whose knob slides to the accent when on.
fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let size = vec2(2.0, 1.0) * ui.spacing().interact_size.y * 0.8;
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let visuals = ui.style().interact_selectable(&response, *on);
        let radius = 0.5 * rect.height();
        let fill = if *on { ACCENT.linear_multiply(if ui.is_enabled() { 1.0 } else { 0.4 }) } else { visuals.bg_fill };
        ui.painter().rect(rect, radius, fill, visuals.bg_stroke, StrokeKind::Inside);
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        ui.painter().circle(pos2(x, rect.center().y), 0.75 * radius, Color32::from_gray(240), Stroke::NONE);
    }
    response
}

/// The part of a picture of `image`'s size that covers `area` (its middle, cut to the area's
/// proportions), as texture coordinates.
fn cover_uv(image: Vec2, area: Vec2) -> Rect {
    let (picture, room) = (image.x / image.y.max(1.0), area.x / area.y.max(1.0));
    if room > picture {
        let h = picture / room;
        Rect::from_min_max(pos2(0.0, (1.0 - h) / 2.0), pos2(1.0, (1.0 + h) / 2.0))
    } else {
        let w = room / picture;
        Rect::from_min_max(pos2((1.0 - w) / 2.0, 0.0), pos2((1.0 + w) / 2.0, 1.0))
    }
}

impl eframe::App for Launcher {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let full = ui.max_rect();
        let ctx = ui.ctx().clone();
        let launch = self.launching.as_ref().map(|(at, _)| at.elapsed().as_secs_f32());
        // The picture, pushing in slowly while the game starts.
        match &self.background {
            Some(tex) => {
                let zoom = launch.map_or(1.0, |t| 1.0 + 0.08 * easing::cubic_in_out(motion::span(t, 0.0, motion::LAUNCH)));
                let uv = cover_uv(tex.size_vec2(), full.size());
                egui::Image::from_texture((tex.id(), tex.size_vec2())).uv(Rect::from_center_size(uv.center(), uv.size() / zoom)).paint_at(ui, full);
            }
            None => {
                ui.painter().rect_filled(full, 0, Color32::from_rgb(18, 20, 24));
            }
        }
        shade(ui.painter(), full);
        self.poll_friends(&ctx);
        self.poll_download();
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.settings {
                self.close_settings();
            }
            self.menu = false;
        }
        let intro = self.opened.elapsed().as_secs_f32();
        if intro < motion::INTRO {
            ctx.request_repaint();
        }
        let settings = ctx.animate_bool_with_time(Id::new("settings shown"), self.settings, motion::PAGE);
        let blocked = self.setup || self.settings;
        ui.scope(|ui| {
            // Everything fades away as the game starts, and no longer answers.
            if let Some(t) = launch {
                ui.disable();
                ui.multiply_opacity(1.0 - motion::span(t, 0.0, 0.35));
            }
            // The window's own parts come first; the page's after: the game from the left, the
            // panel up, Start Game from the right.
            ui.scope(|ui| {
                ui.multiply_opacity(easing::cubic_out(motion::span(intro, 0.0, 0.5)));
                self.sidebar(ui, full);
                self.window_bar(ui, full);
                self.friends_rail(ui, full);
            });
            // While the games' folders are asked for, or the settings are open, the page under
            // them is still.
            if blocked {
                ui.disable();
            }
            let hero = easing::cubic_out(motion::span(intro, 0.1, 0.7));
            ui.scope(|ui| {
                ui.multiply_opacity(hero);
                self.hero(ui, full.translate(vec2(-32.0 * (1.0 - hero), 0.0)));
            });
            let panel = easing::cubic_out(motion::span(intro, 0.2, 0.8));
            ui.scope(|ui| {
                ui.multiply_opacity(panel);
                self.panel(ui, full.translate(vec2(0.0, 24.0 * (1.0 - panel))));
            });
            let corner = easing::cubic_out(motion::span(intro, 0.3, motion::INTRO));
            ui.scope(|ui| {
                ui.multiply_opacity(corner);
                self.corner(ui, full.translate(vec2(32.0 * (1.0 - corner), 0.0)));
            });
        });
        if launch.is_none() && !blocked {
            self.menu_popup(ui, full);
        } else {
            self.menu = false;
        }
        if settings > 0.0 && !self.setup && launch.is_none() {
            self.settings_window(ui, full, frame, settings);
        }
        if self.setup && launch.is_none() {
            self.setup_panel(ui, full, frame);
        }
        // The game after CS2's shaders, once they are ready.
        let ready = self.shaders.as_ref().is_some_and(|p| shaders::lock(p).finished);
        if ready && let Some(server) = self.after_shaders.take() {
            self.launch(server.as_deref());
        }
        // Out of black as the window opens.
        let dark = 1.0 - motion::span(intro, 0.0, 0.45);
        if dark > 0.0 {
            ui.painter().rect_filled(full, 0, Color32::from_black_alpha((dark * 255.0) as u8));
        }
        if let (Some(t), Some((_, what))) = (launch, &self.launching) {
            motion::launch(ui.painter(), full, t, what, ACCENT, MUTED);
            ctx.request_repaint();
            if t >= motion::LAUNCH {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}
