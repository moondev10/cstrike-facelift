//! A small launcher beside the game (`cstrike-game.exe`): a home page (the game, Play, the
//! servers last played on and how they are now, the Steam profile) and a settings page (where
//! Half-Life and Counter-Strike 2 are, the CS2 look and the texture upscaler, the upscaler's
//! files downloaded, more launch options). Play in the CS2 look first translates CS2's shaders
//! this PC has not yet, behind a progress window ([`shaders`]). The game runs without it as well;
//! the launcher only fills in its command line and environment. A newer release on GitHub is
//! shown under the title, a link to its page ([`update`]); nothing updates by itself.

#![windows_subsystem = "windows"]

mod config;
mod download;
mod friends;
mod motion;
mod servers;
mod shaders;
mod update;

use std::collections::HashMap;
use std::net::SocketAddrV4;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use config::Config;
use eframe::egui::{self, Align2, Color32, FontFamily, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Vec2, emath::easing, pos2, vec2};

const SIZE: Vec2 = vec2(1120.0, 700.0);
/// The text, muted text, accent (what is on, what to press), found and not found, and the
/// smoked glass the panels are.
const TEXT: Color32 = Color32::from_rgb(242, 242, 245);
const MUTED: Color32 = Color32::from_rgb(170, 174, 184);
const ACCENT: Color32 = Color32::from_rgb(232, 160, 48);
const GOOD: Color32 = Color32::from_rgb(110, 210, 120);
const BAD: Color32 = Color32::from_rgb(235, 100, 90);
const GLASS: Color32 = Color32::from_rgba_premultiplied(10, 11, 14, 170);
const GLASS_LINE: Color32 = Color32::from_rgba_premultiplied(30, 30, 32, 40);
/// The picture behind it all.
const BACKGROUND: &[u8] = include_bytes!("../assets/background.jpg");
/// The servers last played on that are asked about.
const RECENT: usize = 6;
/// How often Steam is asked who is online and what they play.
const FRIENDS_EVERY: Duration = Duration::from_secs(5);
/// The friends' avatars down the right edge.
const RAIL: usize = 10;
/// The right column's width, a row of its lists and their title's height.
const CARD: Vec2 = vec2(300.0, 64.0);
const ROW: f32 = 46.0;
const LIST_TITLE: f32 = 34.0;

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
            let update = update::check(env!("CARGO_PKG_VERSION"), move || repaint.request_repaint());
            let profile = profile();
            // Steam's library beside the launcher (where `gs-steam` found it), for the friends.
            let dll = std::env::var_os("CSTRIKE_GAME_STEAM_API").map_or_else(|| dir.join("steam_api64.dll"), PathBuf::from);
            let steam_friends = profile.as_ref().and_then(|_| friends::Friends::new(&dll));
            let config_name = config::game_name(&config.half_life).unwrap_or_default();
            Ok(Box::new(Launcher {
                dir,
                config,
                missing,
                download: None,
                error: None,
                page: Page::Home,
                background,
                servers,
                profile,
                steam_friends,
                online: Vec::new(),
                polled: None,
                friend_servers: (Vec::new(), Arc::default()),
                avatars: HashMap::new(),
                opened: Instant::now(),
                page_shown: Instant::now(),
                launching: None,
                player_name: config_name.clone(),
                config_name,
                setup,
                setup_error: None,
                shaders: None,
                after_shaders: None,
                repaint: ctx.clone(),
                update,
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
        v.selection.bg_fill = ACCENT.linear_multiply(0.6);
        v.override_text_color = Some(TEXT);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.noninteractive] {
            w.corner_radius = 8.into();
        }
    });
}

/// The logged-on Steam user: the name and avatar on the top bar.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Settings,
}

struct Launcher {
    /// The launcher's folder, which the game is in.
    dir: PathBuf,
    config: Config,
    /// The upscaler's downloads not in place and their sizes in megabytes (each file checked
    /// against its digest: at start and after a download).
    missing: Vec<(&'static str, u64)>,
    download: Option<download::Shared>,
    error: Option<String>,
    page: Page,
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
    /// When the window opened (its intro), and when the page now shown came.
    opened: Instant,
    page_shown: Instant,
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
    /// A newer release on GitHub, once asked.
    update: update::Shared,
}

impl Launcher {
    /// Play: in CS2 mode CS2's shaders first ([`shaders`]: those not translated yet on this PC,
    /// behind a progress window; at once when they all are), then [`Self::launch`].
    fn play(&mut self, server: Option<&str>) {
        if self.launching.is_some() || self.after_shaders.is_some() {
            return;
        }
        if self.config.cs2_look && config::cs2_found(&self.config.cs2) {
            let repaint = self.repaint.clone();
            self.shaders = Some(shaders::start(self.dir.clone(), self.config.environment(), move || repaint.request_repaint()));
            self.after_shaders = Some(server.map(str::to_owned));
            return;
        }
        self.launch(server);
    }

    /// The settings saved, the game started (straight to `server` when given); the launch
    /// plays out and the launcher closes.
    fn launch(&mut self, server: Option<&str>) {
        if self.launching.is_some() {
            return;
        }
        if let Err(e) = std::fs::write(self.dir.join(config::FILE), self.config.text()) {
            self.error = Some(format!("{}: {e}", config::FILE));
        }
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

    /// To `page`, which fades in.
    fn go(&mut self, page: Page) {
        if self.page != page {
            self.page = page;
            self.page_shown = Instant::now();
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

    /// The window CS2's shaders are translated behind: how many of how many.
    fn shaders_panel(&mut self, ui: &mut egui::Ui, full: Rect) {
        let Some((done, todo)) = self.translating() else { return };
        ui.painter().rect_filled(full, 0, Color32::from_black_alpha(150));
        let card = Rect::from_center_size(full.center(), vec2(460.0, 168.0));
        ui.painter().rect(card, 18, Color32::from_rgba_premultiplied(12, 13, 16, 240), Stroke::new(1.0, GLASS_LINE), StrokeKind::Inside);
        ui.scope_builder(egui::UiBuilder::new().max_rect(card.shrink(26.0)), |ui| {
            ui.label(RichText::new("Preparing CS2 shaders").font(font("semibold", 24.0)).color(TEXT));
            ui.label(RichText::new("Translated once on this PC from your Counter-Strike 2.").color(MUTED));
            ui.add_space(16.0);
            ui.add(egui::ProgressBar::new(done as f32 / todo.max(1) as f32).text(format!("{done} / {todo}")).fill(ACCENT.linear_multiply(0.85)));
        });
    }

    /// Where the window is dragged, and its minimise and close buttons.
    fn window_bar(&mut self, ui: &mut egui::Ui, full: Rect) {
        let drag = Rect::from_min_max(full.min, pos2(full.right() - 330.0, full.top() + 64.0));
        if ui.interact(drag, egui::Id::new("drag"), Sense::click_and_drag()).drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        let close = Rect::from_min_size(pos2(full.right() - 16.0 - 40.0, full.top() + 14.0), vec2(40.0, 32.0));
        let minimise = close.translate(vec2(-44.0, 0.0));
        if window_button(ui, close, true).clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if window_button(ui, minimise, false).clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
    }

    /// The Steam user, left of the window's buttons: their avatar, their name before it.
    fn profile_pill(&mut self, ui: &mut egui::Ui, full: Rect) {
        let avatar = Rect::from_min_size(pos2(full.right() - 16.0 - 84.0 - 14.0 - 28.0, full.top() + 16.0), vec2(28.0, 28.0));
        let Some(p) = &mut self.profile else {
            ui.painter().text(pos2(avatar.right(), avatar.center().y), Align2::RIGHT_CENTER, "Steam is not running", FontId::proportional(13.0), MUTED);
            return;
        };
        if p.avatar.is_none() {
            match p.friends.avatar(p.id) {
                Some(a) => p.avatar = Some(ui.ctx().load_texture("avatar", egui::ColorImage::from_rgba_unmultiplied([a.width as usize, a.height as usize], &a.rgba), egui::TextureOptions::LINEAR)),
                None => ui.ctx().request_repaint_after(std::time::Duration::from_millis(300)),
            }
        }
        match &p.avatar {
            Some(tex) => egui::Image::from_texture((tex.id(), tex.size_vec2())).corner_radius(6).paint_at(ui, avatar),
            None => {
                ui.painter().rect_filled(avatar, 6, Color32::from_gray(60));
            }
        }
        let painter = ui.painter();
        let name = elided(painter, &p.name, font("semibold", 14.0), TEXT, 220.0);
        painter.galley(pos2(avatar.left() - 10.0 - name.size().x, avatar.center().y - name.size().y / 2.0), name, TEXT);
    }

    /// The left rail: the home page and the settings. The white disc slides to the page shown;
    /// a hover lights one up.
    fn rail(&mut self, ui: &mut egui::Ui, full: Rect) {
        let rect = Rect::from_min_size(pos2(full.left() + 24.0, full.top() + 120.0), vec2(52.0, 108.0));
        ui.painter().rect(rect, 26, GLASS, Stroke::new(1.0, GLASS_LINE), StrokeKind::Inside);
        let items = [(Page::Home, "▶"), (Page::Settings, "⚙")];
        let spot = |i: usize| pos2(rect.center().x, rect.top() + 30.0 + i as f32 * 48.0);
        let shown = items.iter().position(|(page, _)| *page == self.page).unwrap_or(0);
        let disc_y = ui.ctx().animate_value_with_time(egui::Id::new("rail disc"), spot(shown).y, 0.22);
        for (i, (page, _)) in items.into_iter().enumerate() {
            let r = Rect::from_center_size(spot(i), vec2(40.0, 40.0));
            let id = egui::Id::new(("rail", i));
            let response = ui.interact(r, id, Sense::click());
            let h = motion::hover(ui.ctx(), id, response.hovered() && self.page != page);
            if h > 0.0 {
                ui.painter().circle_filled(r.center(), 13.0 + 6.0 * h, Color32::from_rgba_unmultiplied(80, 80, 86, (120.0 * h) as u8));
            }
            if response.clicked() {
                self.go(page);
            }
        }
        ui.painter().circle_filled(pos2(rect.center().x, disc_y), 19.0, Color32::from_rgba_unmultiplied(255, 255, 255, 235));
        for (i, (_, icon)) in items.into_iter().enumerate() {
            // Dark where the disc is under it, as it slides.
            let under = 1.0 - ((spot(i).y - disc_y).abs() / 24.0).min(1.0);
            ui.painter().text(spot(i), Align2::CENTER_CENTER, icon, FontId::proportional(17.0), motion::mix(TEXT, Color32::from_rgb(16, 16, 18), under));
        }
    }

    /// The game: its name, the player's name, Play and the settings, the Steam switch, the AI
    /// files.
    fn hero(&mut self, ui: &mut egui::Ui, full: Rect) {
        let x = full.left() + 120.0;
        let mut y = full.top() + 180.0;
        let painter = ui.painter().clone();
        let title = painter.text(pos2(x - 2.0, y), Align2::LEFT_TOP, "Counter-Strike", font("semibold", 58.0), TEXT);
        painter.text(pos2(title.right() + 12.0, title.bottom() - 13.0), Align2::LEFT_BOTTOM, "1.6", font("semibold", 26.0), MUTED);
        // A newer release: a link to its page.
        let release = update::lock(&self.update).clone();
        if let Some(release) = release {
            let text = painter.layout_no_wrap(format!("New version {} available ↗", release.tag), font("semibold", 15.0), ACCENT);
            let at = Rect::from_min_size(pos2(x, title.bottom() + 2.0), text.size());
            let link = ui.interact(at, egui::Id::new("update"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            painter.galley(at.min, text, ACCENT);
            if link.hovered() {
                painter.hline(at.x_range(), at.bottom(), Stroke::new(1.0, ACCENT));
            }
            if link.clicked() {
                open_in_browser(&release.page);
            }
        }
        y += 100.0;
        // The name the game plays under: its config's, changed here for the next start.
        let name = Rect::from_min_size(pos2(x, y), vec2(328.0, 36.0));
        ui.put(name, egui::TextEdit::singleline(&mut self.player_name).hint_text("Player name").char_limit(31).margin(vec2(12.0, 8.0)).font(FontId::proportional(15.0)));
        y += 46.0;
        // How the game proves who it is to servers: Steam's ticket, or its own non-Steam one.
        let steam = self.profile.is_some();
        let label = if steam { "Log in with Steam" } else { "Log in with Steam (Steam is not running)" };
        let auth = Rect::from_min_size(pos2(x + 2.0, y), vec2(460.0, 26.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(auth), |ui| {
            ui.add_enabled_ui(steam, |ui| {
                ui.horizontal(|ui| {
                    toggle(ui, &mut self.config.steam_auth);
                    ui.label(label);
                });
            });
        });
        y += 42.0;

        let play = Rect::from_min_size(pos2(x, y), vec2(160.0, 50.0));
        if play_button(ui, play, self.can_play()).clicked() {
            self.play(None);
        }
        let settings = Rect::from_min_size(pos2(play.right() + 18.0, y), vec2(150.0, 50.0));
        if text_button(ui, settings, "⚙", "SETTINGS").clicked() {
            self.go(Page::Settings);
        }
        y += 70.0;
        let files = Rect::from_min_size(pos2(x, y), vec2(460.0, 60.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(files), |ui| self.upscaler_files(ui));
        if let Some(e) = &self.error {
            painter.text(pos2(x, files.bottom() + 4.0), Align2::LEFT_TOP, e, FontId::proportional(13.0), BAD);
        }
        if !self.can_play() && !self.preparing() {
            painter.text(pos2(x, files.bottom() + 24.0), Align2::LEFT_TOP, "Set the Half-Life folder in the settings to play.", FontId::proportional(13.0), BAD);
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
    /// edged in green while in Counter-Strike, dimmed while in no game; a hover tells what each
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
        let rect = Rect::from_min_size(pos2(full.right() - 24.0 - 52.0, full.top() + 104.0), vec2(52.0, 44.0 * shown.len().max(1) as f32 + 8.0));
        ui.painter().rect(rect, 14, GLASS, Stroke::new(1.0, GLASS_LINE), StrokeKind::Inside);
        if shown.is_empty() {
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "–", FontId::proportional(14.0), MUTED);
            return;
        }
        let mut join = None;
        for (i, f) in shown.iter().enumerate() {
            let spot = Rect::from_center_size(pos2(rect.center().x, rect.top() + 26.0 + i as f32 * 44.0), vec2(34.0, 34.0));
            let id = egui::Id::new(("friend", f.id));
            let response = ui.interact(spot, id, Sense::click());
            let h = motion::hover(&ctx, id, response.hovered());
            let in_cs = matches!(f.playing, friends::Playing::CounterStrike(_));
            let tint = if f.playing == friends::Playing::Nothing { Color32::from_gray(140) } else { Color32::WHITE };
            match self.avatar(&ctx, f.id) {
                Some(t) => egui::Image::from_texture((t.id(), t.size_vec2())).corner_radius(8).tint(tint).paint_at(ui, spot),
                None => {
                    ui.painter().rect_filled(spot, 8, Color32::from_gray(70));
                    ui.painter().text(spot.center(), Align2::CENTER_CENTER, f.name.chars().next().unwrap_or('?').to_uppercase().to_string(), font("semibold", 15.0), TEXT);
                }
            }
            let edge = if in_cs { GOOD } else { Color32::TRANSPARENT };
            let edge = motion::mix(edge, ACCENT, h);
            if edge.a() > 0 {
                ui.painter().rect_stroke(spot.expand(2.0), 10, Stroke::new(1.5, edge), StrokeKind::Outside);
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

    /// The right column: the friends in Counter-Strike (each a row that joins its server), then
    /// the servers last played on, as many as there is room for: each a list in a panel, as a
    /// server browser shows them.
    fn right_column(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        let rail = if self.steam_friends.is_some() { 52.0 + 14.0 } else { 0.0 };
        let x = full.right() - 24.0 - rail - CARD.x;
        let mut y = full.top() + 104.0;
        let mut join = None;
        let playing: Vec<friends::Friend> = self.online.iter().filter(|f| matches!(f.playing, friends::Playing::CounterStrike(_))).cloned().collect();
        if !playing.is_empty() {
            let shown = playing.len().min(3);
            let (_, mut row_y) = list_panel(ui.painter(), pos2(x, y), "Friends in Counter-Strike", shown);
            let servers = servers::lock(&self.friend_servers.1).clone();
            for (k, f) in playing.iter().take(shown).enumerate() {
                let row = Rect::from_min_size(pos2(x, row_y), vec2(CARD.x, ROW));
                row_y += ROW;
                let server = match f.playing {
                    friends::Playing::CounterStrike(Some((game, query))) => Some((game, servers.iter().find(|s| s.address == query).map(|s| s.state.clone()))),
                    _ => None,
                };
                let response = list_row(ui, egui::Id::new(("friend row", f.id)), row, server.is_some(), k == 0);
                let spot = Rect::from_min_size(pos2(row.left() + 14.0, row.center().y - 14.0), vec2(28.0, 28.0));
                match self.avatar(&ctx, f.id) {
                    Some(t) => egui::Image::from_texture((t.id(), t.size_vec2())).corner_radius(6).paint_at(ui, spot),
                    None => {
                        ui.painter().rect_filled(spot, 6, Color32::from_gray(70));
                    }
                }
                let painter = ui.painter();
                let text_x = spot.right() + 10.0;
                let width = row.right() - text_x - 14.0;
                painter.galley(pos2(text_x, row.top() + 6.0), elided(painter, &f.name, font("semibold", 14.0), TEXT, width), TEXT);
                let (line, color) = match &server {
                    Some((_, Some(servers::State::Up { name, map, players, max_players }))) => (format!("{map} · {players}/{max_players} · {name}"), GOOD),
                    Some((game, _)) => (game.to_string(), GOOD),
                    None => ("In the menus".to_owned(), MUTED),
                };
                painter.galley(pos2(text_x, row.top() + 25.0), elided(painter, &line, FontId::proportional(12.0), color, width), color);
                if response.clicked()
                    && let Some((game, _)) = server
                {
                    join = Some(game.to_string());
                }
            }
            y = row_y + 18.0;
        }
        let list = servers::lock(&self.servers).clone();
        // As many rows as there is room for under the title.
        let room = ((full.bottom() - 24.0 - y - LIST_TITLE) / ROW).floor().max(1.0) as usize;
        let shown = list.len().min(room);
        let (_, mut row_y) = list_panel(ui.painter(), pos2(x, y), "Recent servers", shown.max(1));
        if list.is_empty() {
            ui.painter().text(pos2(x + 14.0, row_y + ROW / 2.0), Align2::LEFT_CENTER, "The servers you play on show up here.", FontId::proportional(13.0), MUTED);
        }
        for (i, s) in list.iter().take(shown).enumerate() {
            let row = Rect::from_min_size(pos2(x, row_y), vec2(CARD.x, ROW));
            row_y += ROW;
            let response = list_row(ui, egui::Id::new(("server", i)), row, true, i == 0);
            let painter = ui.painter();
            let (left, right) = (row.left() + 14.0, row.right() - 14.0);
            match &s.state {
                servers::State::Up { name, map, players, max_players } => {
                    let count = painter.text(pos2(right, row.top() + 7.0), Align2::RIGHT_TOP, format!("{players}/{max_players}"), font("semibold", 13.5), if *players > 0 { TEXT } else { MUTED });
                    painter.galley(pos2(left, row.top() + 6.0), elided(painter, name, font("semibold", 14.0), TEXT, count.left() - left - 10.0), TEXT);
                    painter.galley(pos2(left, row.top() + 25.0), elided(painter, &format!("{map} · {}", s.address), FontId::proportional(12.0), MUTED, right - left), MUTED);
                }
                servers::State::Asking | servers::State::Silent => {
                    let state = if s.state == servers::State::Asking { "…" } else { "offline" };
                    painter.text(pos2(right, row.center().y), Align2::RIGHT_CENTER, state, FontId::proportional(12.5), MUTED);
                    painter.text(pos2(left, row.center().y), Align2::LEFT_CENTER, s.address.to_string(), FontId::proportional(13.5), MUTED);
                }
            }
            if response.clicked() {
                join = Some(s.address.to_string());
            }
            response.on_hover_text("Join");
        }
        if let Some(address) = join
            && self.can_play()
        {
            self.play(Some(&address));
        }
    }

    /// The settings: the folders, the switches, the AI files, more launch options.
    fn settings(&mut self, ui: &mut egui::Ui, full: Rect) {
        let rect = Rect::from_min_max(pos2(full.left() + 110.0, full.top() + 90.0), pos2(full.left() + 110.0 + 640.0, full.bottom() - 30.0));
        ui.painter().rect(rect, 18, Color32::from_rgba_premultiplied(8, 9, 12, 200), Stroke::new(1.0, GLASS_LINE), StrokeKind::Inside);
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(20.0)), |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("SETTINGS").font(font("black", 26.0)).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if pill_button(ui, "Done").clicked() {
                        self.go(Page::Home);
                    }
                });
            });
            ui.add_space(6.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                card(ui, "Folders", |ui| {
                    folder(ui, "Half-Life", &mut self.config.half_life, config::half_life_found);
                    ui.add_space(4.0);
                    folder(ui, "Counter-Strike 2", &mut self.config.cs2, config::cs2_found);
                });
                let cs2 = config::cs2_found(&self.config.cs2);
                card(ui, "Graphics", |ui| {
                    switch(ui, &mut self.config.cs2_look, cs2, "CS2 look", "Models, HUD, menus and world from Counter-Strike 2");
                    switch(ui, &mut self.config.upscale, true, "AI textures", "The map's textures redrawn four times sharper by a neural network");
                    switch(ui, &mut self.config.relief, self.config.upscale, "AI relief", "Depth on the walls, seen by another network (CS2 look)");
                    ui.separator();
                    self.upscaler_files(ui);
                });
                card(ui, "Launch options", |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.config.extra).hint_text("-windowed -w 1920 -h 1080").desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)));
                });
            });
        });
    }

    /// The question at the first start (or while Half-Life is not found): where Half-Life is
    /// (needed to play) and where Counter-Strike 2 is (for the CS2 look), each picked in the
    /// system's folder dialog, a folder in or under the game's taken as the game's.
    fn setup_panel(&mut self, ui: &mut egui::Ui, full: Rect, window: &eframe::Frame) {
        ui.painter().rect_filled(full, 0, Color32::from_black_alpha(150));
        let card = Rect::from_center_size(full.center(), vec2(560.0, 336.0));
        ui.painter().rect(card, 18, Color32::from_rgba_premultiplied(12, 13, 16, 240), Stroke::new(1.0, GLASS_LINE), StrokeKind::Inside);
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
            if let Err(e) = std::fs::write(self.dir.join(config::FILE), self.config.text()) {
                self.error = Some(format!("{}: {e}", config::FILE));
            }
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

    /// The upscaler's files: there, being fetched, or a button to fetch them.
    fn upscaler_files(&mut self, ui: &mut egui::Ui) {
        let finished = self.download.as_ref().map(|progress| {
            let p = download::lock(progress);
            if p.finished.is_none() {
                ui.label(RichText::new(format!("Downloading {}…", p.what)).color(MUTED));
                ui.add(egui::ProgressBar::new(p.done as f32 / p.total.max(1) as f32).show_percentage().fill(ACCENT.linear_multiply(0.85)));
            }
            p.finished.clone()
        });
        match finished {
            Some(None) => return,
            Some(Some(result)) => {
                self.download = None;
                self.missing = download::missing(&self.dir);
                self.error = result.err();
            }
            None => {}
        }
        ui.horizontal(|ui| {
            if self.missing.is_empty() {
                ui.label(RichText::new("AI files ready").color(GOOD));
                return;
            }
            let mb: u64 = self.missing.iter().map(|(_, mb)| mb).sum();
            ui.label(RichText::new("AI files are missing").color(MUTED));
            if pill_button(ui, &format!("Download {mb} MB")).on_hover_text(self.missing.iter().map(|(n, _)| *n).collect::<Vec<_>>().join("\n")).clicked() {
                let ctx = ui.ctx().clone();
                self.error = None;
                self.download = Some(download::start(self.dir.clone(), move || ctx.request_repaint()));
            }
        });
    }
}

/// `url` in the default browser.
fn open_in_browser(url: &str) {
    #[cfg(windows)]
    let opener = "explorer";
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(not(any(windows, target_os = "macos")))]
    let opener = "xdg-open";
    let _ = Command::new(opener).arg(url).spawn();
}

/// A window button in the corner, as the system's: a cross for `danger` (the close button, red
/// under a hover), else a dash; a hover fills it in.
fn window_button(ui: &mut egui::Ui, rect: Rect, danger: bool) -> egui::Response {
    let id = egui::Id::new(("window button", danger));
    let response = ui.interact(rect, id, Sense::click());
    let h = motion::hover(ui.ctx(), id, response.hovered());
    let hot = if danger { Color32::from_rgb(196, 43, 28) } else { Color32::from_rgba_premultiplied(56, 58, 64, 220) };
    let painter = ui.painter();
    painter.rect_filled(rect, 6, motion::mix(Color32::TRANSPARENT, hot, h));
    let (c, s, ink) = (rect.center(), 5.0, Stroke::new(1.3, TEXT));
    if danger {
        painter.line_segment([c + vec2(-s, -s), c + vec2(s, s)], ink);
        painter.line_segment([c + vec2(-s, s), c + vec2(s, -s)], ink);
    } else {
        painter.line_segment([c + vec2(-s, 0.0), c + vec2(s, 0.0)], ink);
    }
    response
}

/// Play: white, a shade greyer under a hover and more pressed; grey while the game cannot
/// start.
fn play_button(ui: &mut egui::Ui, rect: Rect, enabled: bool) -> egui::Response {
    let id = egui::Id::new("play");
    let mut response = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    let h = motion::hover(ui.ctx(), id, enabled && response.hovered());
    let p = motion::press(ui.ctx(), id, enabled && response.is_pointer_button_down_on());
    let painter = ui.painter();
    let fill = if enabled { motion::mix(motion::mix(Color32::WHITE, Color32::from_gray(226), h), Color32::from_gray(200), p) } else { Color32::from_gray(130) };
    painter.rect_filled(rect, rect.height() / 2.0, fill);
    let ink = Color32::from_rgb(14, 14, 16);
    let word = painter.layout_no_wrap("PLAY".to_owned(), font("semibold", 17.0), ink);
    let start = rect.center().x - (word.size().x + 26.0) / 2.0;
    let arrow = pos2(start, rect.center().y);
    painter.add(Shape::convex_polygon(vec![arrow + vec2(0.0, -7.0), arrow + vec2(11.0, 0.0), arrow + vec2(0.0, 7.0)], ink, Stroke::NONE));
    painter.galley(pos2(start + 26.0, rect.center().y - word.size().y / 2.0), word, ink);
    if !enabled {
        response = response.on_hover_text("Set the Half-Life folder in the settings");
    }
    response
}

/// A frameless button, a glyph and a word: a hover brightens it and turns the glyph; a press
/// sinks it.
fn text_button(ui: &mut egui::Ui, rect: Rect, glyph: &str, word: &str) -> egui::Response {
    let id = egui::Id::new(("text button", word));
    let response = ui.interact(rect, id, Sense::click());
    let h = motion::hover(ui.ctx(), id, response.hovered());
    let p = motion::press(ui.ctx(), id, response.is_pointer_button_down_on());
    let painter = ui.painter();
    let color = motion::mix(Color32::from_gray(205), Color32::WHITE, h);
    let icon = painter.layout_no_wrap(glyph.to_owned(), FontId::proportional(17.0), color);
    let label = painter.layout_no_wrap(word.to_owned(), font("semibold", 14.0), color);
    let gap = 9.0;
    let left = rect.center().x - (icon.size().x + gap + label.size().x) / 2.0;
    let mid = rect.center().y + 1.5 * p;
    let icon_at = pos2(left, mid - icon.size().y / 2.0);
    painter.add(egui::epaint::TextShape::new(icon_at, icon.clone(), color).with_angle_and_anchor(h * std::f32::consts::FRAC_PI_2, Align2::CENTER_CENTER));
    painter.galley(pos2(left + icon.size().x + gap, mid - label.size().y / 2.0), label, color);
    response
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
    ui.painter().galley(r.center() - galley.size() / 2.0, galley, motion::mix(TEXT, Color32::from_rgb(14, 14, 16), h));
    response
}

/// A list on glass: its title, then `rows` rows under it; the panel and where the first row
/// starts.
fn list_panel(painter: &egui::Painter, at: Pos2, title: &str, rows: usize) -> (Rect, f32) {
    let panel = Rect::from_min_size(at, vec2(CARD.x, LIST_TITLE + ROW * rows as f32 + 6.0));
    painter.rect(panel, 14, GLASS, Stroke::new(1.0, GLASS_LINE), StrokeKind::Inside);
    painter.text(at + vec2(14.0, 11.0), Align2::LEFT_TOP, title, font("semibold", 12.5), MUTED);
    (panel, at.y + LIST_TITLE)
}

/// A row of a list, answering the pointer when `live`: a hover lights it; a thin line over it
/// unless `first`.
fn list_row(ui: &mut egui::Ui, id: egui::Id, row: Rect, live: bool, first: bool) -> egui::Response {
    let response = ui.interact(row, id, if live { Sense::click() } else { Sense::hover() });
    let h = motion::hover(ui.ctx(), id, live && response.hovered());
    let painter = ui.painter();
    if h > 0.0 {
        painter.rect_filled(row.shrink2(vec2(6.0, 1.0)), 8, Color32::from_white_alpha((14.0 * h) as u8));
    }
    if !first {
        painter.line_segment([pos2(row.left() + 14.0, row.top()), pos2(row.right() - 14.0, row.top())], Stroke::new(1.0, Color32::from_white_alpha(14)));
    }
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

/// A folder: its name and whether it is the folder looked for, then the path to edit.
fn folder(ui: &mut egui::Ui, name: &str, path: &mut String, found: fn(&str) -> bool) {
    ui.horizontal(|ui| {
        ui.label(name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if found(path) {
                ui.label(RichText::new("found").color(GOOD));
            } else {
                ui.label(RichText::new("not found").color(BAD));
            }
        });
    });
    ui.add(egui::TextEdit::singleline(path).desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)));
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
        self.poll_friends(&ctx);
        let intro = self.opened.elapsed().as_secs_f32();
        let page = easing::cubic_out(motion::span(self.page_shown.elapsed().as_secs_f32(), 0.0, motion::PAGE));
        if intro < motion::INTRO || page < 1.0 {
            ctx.request_repaint();
        }
        ui.scope(|ui| {
            // Everything fades away as the game starts, and no longer answers.
            if let Some(t) = launch {
                ui.disable();
                ui.multiply_opacity(1.0 - motion::span(t, 0.0, 0.35));
            }
            // The window's own parts come first; the page's slide in after (the game from the
            // left, the servers from the right, the settings up), and again on a page change.
            ui.scope(|ui| {
                ui.multiply_opacity(easing::cubic_out(motion::span(intro, 0.0, 0.5)));
                self.window_bar(ui, full);
                self.profile_pill(ui, full);
                self.rail(ui, full);
                self.friends_rail(ui, full);
            });
            // While the games' folders are asked for, or CS2's shaders translated, the page
            // under the question is still.
            if self.setup || self.translating().is_some() {
                ui.disable();
            }
            match self.page {
                Page::Home => {
                    let hero = easing::cubic_out(motion::span(intro, 0.1, 0.7)).min(page);
                    ui.scope(|ui| {
                        ui.multiply_opacity(hero);
                        self.hero(ui, full.translate(vec2(-32.0 * (1.0 - hero), 0.0)));
                    });
                    let column = easing::cubic_out(motion::span(intro, 0.25, motion::INTRO)).min(page);
                    ui.scope(|ui| {
                        ui.multiply_opacity(column);
                        self.right_column(ui, full.translate(vec2(32.0 * (1.0 - column), 0.0)));
                    });
                }
                Page::Settings => {
                    ui.scope(|ui| {
                        ui.multiply_opacity(page);
                        self.settings(ui, full.translate(vec2(0.0, 18.0 * (1.0 - page))));
                    });
                }
            }
        });
        if self.setup && self.launching.is_none() {
            self.setup_panel(ui, full, frame);
        }
        // The game after CS2's shaders, once they are ready.
        let ready = self.shaders.as_ref().is_some_and(|p| shaders::lock(p).finished);
        if ready && let Some(server) = self.after_shaders.take() {
            self.launch(server.as_deref());
        }
        self.shaders_panel(ui, full);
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
