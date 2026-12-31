//! The HUD drawn on a thread of its own: the game sends the elements' state when it changes;
//! the thread loads the HUD, applies the state (its events included), animates and draws the
//! elements that changed at most [`FRAME_RATE`] times a second, on the GPU too (dozens of small
//! passes), each drawing once the game took the one before, and sends them back.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::buymenu::{BuyMenu, BuyMenuView};
use crate::chat::{Chat, ChatView};
use crate::controllers::{HealthAmmo, Money, TeamCounter};
use crate::deathnotice::{DeathNoticeView, DeathNotices};
use crate::radar::{Radar, RadarView};
use crate::scoreboard::{Scoreboard, ScoreboardView};
use crate::targetid::{TargetId, TargetIdView};
use crate::teamselect::{TeamSelect, TeamSelectView};
use crate::weaponselection::{WeaponSelection, WeaponSelectionView};
use cs2_panorama::gpu::{POOL_KEPT, Painted, Renderer};
use cs2_panorama::{Document, Drawn, Panorama, unit_scale};

use crate::classselect::{ClassSelect, ClassSelectView};
use crate::motd::{TextWindow, TextWindowView};
use crate::{ALERTS, BUY_MENU, CLASS_SELECT, CSS, DAMAGE_INDICATOR, DEATH_PANEL, HINT, MOTD, PROGRESS_BAR, RADIO, VOICE, WIN_PANEL, CHAT, DEATH_NOTICE, HEALTH_AMMO, HUD_LAYOUT, MONEY, RADAR, RETICLE, SCOREBOARD, SNIPPET_LAYOUTS, TEAM_COUNTER, TEAM_SELECT, WEAPON_SELECTION};

/// The elements, in the order their frames come back.
pub const ELEMENTS: [(&str, &str); 21] = [HEALTH_AMMO, MONEY, TEAM_COUNTER, RADAR, SCOREBOARD, BUY_MENU, CHAT, DEATH_NOTICE, WEAPON_SELECTION, RETICLE, TEAM_SELECT, ALERTS, PROGRESS_BAR, DAMAGE_INDICATOR, HINT, RADIO, VOICE, WIN_PANEL, DEATH_PANEL, CLASS_SELECT, MOTD];

/// The most frames a second drawn while something moves.
pub const FRAME_RATE: u32 = 120;

/// Everything the HUD shows, for a `width` × `height` screen.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct State {
    pub width: u32,
    pub height: u32,
    pub health_ammo: HealthAmmo,
    pub money: Money,
    pub team_counter: TeamCounter,
    pub radar: Radar,
    pub scoreboard: Scoreboard,
    pub buy_menu: BuyMenu,
    pub chat: Chat,
    pub death_notices: DeathNotices,
    pub weapon_selection: WeaponSelection,
    pub target_id: TargetId,
    pub team_select: TeamSelect,
    pub class_select: ClassSelect,
    /// The MOTD, the map briefing or the spectator help, while one shows.
    pub text_window: Option<TextWindow>,
    pub alert: Option<crate::alerts::Alert>,
    pub hint: Option<crate::alerts::Alert>,
    /// The text menu's lines, its title first.
    pub menu: Option<Vec<String>>,
    /// The names of the players speaking.
    pub speakers: Vec<String>,
    pub win: Option<crate::winpanel::Win>,
    pub killer: Option<crate::deathpanel::Killer>,
    /// The spectator bar DUCK opens, while it shows.
    pub spec_bar: Option<crate::specbar::Bar>,
    pub progress: Option<crate::progress::Progress>,
    /// The damage arcs (front, right, back, left).
    pub pain: [f32; 4],
    /// `cl_hud_color` (0 the team's).
    pub hud_color: u8,
}

/// The elements whose panels code keeps track of (made from snippets).
pub struct Views {
    pub radar: Option<RadarView>,
    pub scoreboard: Option<ScoreboardView>,
    pub buy_menu: Option<BuyMenuView>,
    pub chat: Option<ChatView>,
    pub death_notices: Option<DeathNoticeView>,
    pub weapon_selection: Option<WeaponSelectionView>,
    /// The buy menu's own (`EmbeddedHudWeaponSelection`).
    pub buy_menu_weapons: Option<WeaponSelectionView>,
    pub target_id: Option<TargetIdView>,
    pub team_select: Option<TeamSelectView>,
    pub class_select: Option<ClassSelectView>,
    pub text_window: Option<TextWindowView>,
    /// The avatars of panels without a view of their own (the death panel's).
    pub econ: crate::econ::Econ,
    /// The spectator bar, over the health and ammo element.
    pub spec_bar: Option<crate::specbar::BarView>,
    /// The players' Steam avatars among the document's images.
    pub avatars: crate::avatar::Avatars,
}

impl Views {
    /// The elements' views over `screen`; the scoreboard's avatars and music kit from `econ`.
    pub fn new(screen: &mut Document, econ: crate::econ::Econ) -> Views {
        let view = |k: usize| screen.elements.get(k).copied().flatten();
        let (radar_root, board_root, buy_root, chat_root, feed_root, weapons_root) = (view(3), view(4), view(5), view(6), view(7), view(8));
        let tree = &mut screen.tree;
        let radar = radar_root.and_then(|root| RadarView::new(tree, root));
        let team_select = view(10).and_then(|root| TeamSelectView::new(tree, root, econ.clone()));
        let econ_kept = econ.clone();
        let scoreboard = board_root.and_then(|root| ScoreboardView::new(tree, root, econ));
        let buy_menu = buy_root.and_then(|root| BuyMenuView::new(tree, root));
        let chat = chat_root.and_then(|root| ChatView::new(tree, root));
        let death_notices = feed_root.and_then(|root| DeathNoticeView::new(tree, root));
        let weapon_selection = weapons_root.and_then(|root| WeaponSelectionView::new(tree, root, false));
        let buy_menu_weapons = buy_root.and_then(|root| tree.find(root, "EmbeddedHudWeaponSelection")).and_then(|root| WeaponSelectionView::new(tree, root, true));
        let target_id = view(9).and_then(|root| TargetIdView::new(tree, root));
        let spec_bar = view(0).map(|root| crate::specbar::BarView::new(tree, root));
        let class_select = view(19).and_then(|root| ClassSelectView::new(tree, root));
        let text_window = view(20).map(|root| TextWindowView::new(tree, root));
        Views { radar, scoreboard, buy_menu, chat, death_notices, weapon_selection, buy_menu_weapons, target_id, team_select, class_select, text_window, econ: econ_kept, spec_bar, avatars: Default::default() }
    }
}

/// What the game tells the HUD's thread.
enum ToHud {
    State(Arc<State>),
    /// The drawing sent was taken: the next may be. (A HUD not shown, under the pause menu or
    /// with the window minimised, takes none, and an animation without an end would fill the
    /// channel.)
    Taken,
}

pub struct Worker {
    to_hud: Option<Sender<ToHud>>,
    drawn: Receiver<(Drawn, Painted)>,
    /// The last state sent.
    last: Option<Arc<State>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// Starts the thread, which loads the HUD with text in `language` (`russian`) and draws it
    /// with `device`; a HUD that does not load is logged and draws nothing.
    pub fn spawn(language: &str, device: &wgpu::Device, queue: &wgpu::Queue) -> Worker {
        let (to_hud, from_game) = mpsc::channel();
        let (to_game, drawn) = mpsc::channel();
        let (language, device, queue) = (language.to_owned(), device.clone(), queue.clone());
        let hud = move || run(&language, (&device, &queue), &from_game, &to_game);
        let thread = std::thread::Builder::new().name("cs2-hud".to_owned()).spawn(hud).map_err(|e| log::warn!("CS2 HUD thread: {e}")).ok();
        Worker { to_hud: Some(to_hud), drawn, last: None, thread }
    }

    /// Sends `state` when it differs from the last one sent.
    pub fn update(&mut self, state: State) {
        if self.last.as_deref() == Some(&state) {
            return;
        }
        let state = Arc::new(state);
        self.send(ToHud::State(Arc::clone(&state)));
        self.last = Some(state);
    }

    /// What was drawn since the last call, the elements on the GPU; the thread then draws what
    /// changed since.
    pub fn take_drawn(&self) -> Option<(Drawn, Painted)> {
        let drawn = self.drawn.try_recv().ok()?;
        self.send(ToHud::Taken);
        Some(drawn)
    }

    fn send(&self, m: ToHud) {
        if let Some(tx) = &self.to_hud {
            // A thread that ended (no HUD) takes nothing more.
            let _ = tx.send(m);
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Closing the channel ends the thread's loop.
        self.to_hud = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(language: &str, (device, queue): (&wgpu::Device, &wgpu::Queue), rx: &Receiver<ToHud>, tx: &Sender<(Drawn, Painted)>) {
    let started = Instant::now();
    let mut hud = match Panorama::load(language) {
        Ok(hud) => hud,
        Err(e) => return log::warn!("CS2 HUD: {e}"),
    };
    let mut screen = match hud.document(HUD_LAYOUT, &ELEMENTS, &SNIPPET_LAYOUTS, CSS) {
        Ok(screen) => screen,
        Err(e) => return log::warn!("CS2 HUD: {e}"),
    };
    for ((kind, _), el) in ELEMENTS.iter().zip(&screen.elements) {
        if el.is_none() {
            log::warn!("CS2 HUD: the HUD layout has no {kind} panel");
        }
    }
    let mut views = Views::new(&mut screen, crate::econ::Econ::load(hud.vpk()));
    let mut gpu = Renderer::new(device, queue);
    // A particle panel's first particles a moment later, not a drawing held for its pipeline.
    gpu.build_off_frame();
    log::info!("CS2 HUD loaded in {} ms", started.elapsed().as_millis());
    let frame = Duration::from_secs(1) / FRAME_RATE;
    let mut current: Arc<State> = Arc::default();
    let mut last_draw: Option<Instant> = None;
    // The last drawing was not taken yet.
    let mut untaken = false;
    loop {
        // Wait for a message; with something to draw, only until the next frame is due.
        let due = last_draw.map_or_else(Instant::now, |t| t + frame);
        let mut message = if !untaken && screen.busy() {
            match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            // (What only drawing takes goes once nothing was drawn for a while.)
            let message = if gpu.trim() { rx.recv_timeout(POOL_KEPT) } else { rx.recv().map_err(|_| RecvTimeoutError::Disconnected) };
            match message {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        // Of the states waiting, the newest.
        let mut latest = None;
        while let Some(m) = message {
            match m {
                ToHud::State(s) => latest = Some(s),
                ToHud::Taken => untaken = false,
            }
            message = match rx.try_recv() {
                Ok(m) => Some(m),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            };
        }
        if let Some(state) = latest {
            apply(&mut hud, &mut screen, &mut views, &state, &current);
            current = state;
        }
        if untaken || Instant::now() < due {
            continue;
        }
        if let Some(mut drawn) = hud.render(&mut screen, current.width, current.height, started.elapsed().as_secs_f64()) {
            last_draw = Some(Instant::now());
            let painted = gpu.paint(device, queue, &mut drawn);
            if tx.send((drawn, painted)).is_err() {
                return;
            }
            untaken = true;
        }
    }
}

/// `state` into the elements, with the events since `before`.
pub fn apply(hud: &mut Panorama, screen: &mut Document, views: &mut Views, state: &State, before: &State) {
    let choosing = state.team_select.visible || state.class_select.visible;
    if crate::controllers::hud_root(&mut screen.tree, state.health_ammo.team, state.hud_color, choosing) {
        for k in 0..screen.elements.len() {
            screen.changed(k);
        }
    }
    let elements = screen.elements.clone();
    // The players' Steam avatars among the images before the panels name them.
    let players = state.scoreboard.players.iter().filter_map(|p| p.avatar.as_ref());
    let teammates = state.team_select.teams.iter().flatten().filter_map(|p| p.avatar.as_ref());
    let counter = state.team_counter.players.iter().filter_map(|p| p.avatar.as_ref());
    views.avatars.upload(hud, players.chain(teammates).chain(counter).chain(state.killer.iter().filter_map(|k| k.avatar.as_ref())));
    let mut changed = vec![false; elements.len()];
    if let (Some(Some(root)), Some(view)) = (elements.get(3), views.radar.as_mut()) {
        changed[3] = view.apply(&mut screen.tree, *root, &state.radar, hud, unit_scale((state.width, state.height)));
    }
    // The clickable panels: the class select's, the text window's, the scoreboard's, the buy
    // menu's, the team select's, the spectator bar's.
    screen.buttons.clear();
    if let (Some(Some(root)), Some(view)) = (elements.get(19), views.class_select.as_mut()) {
        changed[19] = view.apply(hud, &mut screen.tree, *root, &state.class_select, &mut screen.buttons);
    }
    if let (Some(Some(root)), Some(view)) = (elements.get(20), views.text_window.as_ref()) {
        changed[20] = view.apply(&mut screen.tree, *root, state.text_window.as_ref(), &mut screen.buttons);
    }
    let hud = &*hud;
    let localize = |token: &str| hud.text(token);
    let tree = &mut screen.tree;
    if let Some(Some(root)) = elements.first() {
        changed[0] = state.health_ammo.apply(tree, *root, &before.health_ammo);
    }
    if let Some(Some(root)) = elements.get(1) {
        changed[1] = state.money.apply(tree, *root, &localize);
    }
    if let Some(Some(root)) = elements.get(2) {
        changed[2] = state.team_counter.apply(tree, *root, &views.econ);
    }
    if let (Some(Some(root)), Some(view)) = (elements.get(4), views.scoreboard.as_mut()) {
        changed[4] = view.apply(tree, *root, &state.scoreboard, &localize, &mut screen.buttons);
    }
    if let (Some(Some(root)), Some(view)) = (elements.get(5), views.buy_menu.as_mut()) {
        changed[5] = view.apply(tree, *root, &state.buy_menu, &localize, &mut screen.buttons);
    }
    if let (Some(Some(root)), Some(view)) = (elements.get(10), views.team_select.as_mut()) {
        changed[10] = view.apply(tree, *root, &state.team_select, &localize, &mut screen.buttons);
    }
    if let Some(view) = views.spec_bar.as_ref() {
        changed[0] |= view.apply(tree, state.spec_bar.as_ref(), &mut screen.buttons);
    }
    if let Some(view) = views.buy_menu_weapons.as_mut() {
        changed[5] |= view.apply(tree, &state.weapon_selection, &views.econ, &localize);
    }
    if let (Some(Some(root)), Some(view)) = (elements.get(6), views.chat.as_mut()) {
        let caret_x = |tree: &cs2_panorama::tree::Tree, label: usize, text: &str| hud.caret_x(tree, label, text);
        changed[6] = view.apply(tree, *root, &state.chat, &localize, &caret_x, crate::chat::Places { entry: &mut screen.text_entry, history: &mut screen.text_labels });
    }
    if let Some(view) = views.death_notices.as_mut() {
        changed[7] = view.apply(tree, &state.death_notices, &localize);
    }
    if let Some(view) = views.weapon_selection.as_mut() {
        changed[8] = view.apply(tree, &state.weapon_selection, &views.econ, &localize);
    }
    if let Some(view) = views.target_id.as_mut() {
        changed[9] = view.apply(tree, &state.target_id);
    }
    if let Some(Some(root)) = elements.get(11) {
        changed[11] = crate::alerts::apply(tree, *root, state.alert.as_ref(), &localize);
    }
    if let Some(Some(root)) = elements.get(12) {
        changed[12] = crate::progress::apply(tree, *root, state.progress.as_ref(), &localize);
    }
    if let Some(Some(root)) = elements.get(13) {
        changed[13] = crate::progress::apply_damage(tree, *root, state.pain);
    }
    if let Some(Some(root)) = elements.get(14) {
        changed[14] = crate::alerts::apply_hint(tree, *root, state.hint.as_ref(), &localize);
    }
    if let Some(Some(root)) = elements.get(15) {
        changed[15] = crate::radio::apply(tree, *root, state.menu.as_deref());
    }
    if let Some(Some(root)) = elements.get(16) {
        changed[16] = crate::radio::apply_voice(tree, *root, &state.speakers);
    }
    if let Some(Some(root)) = elements.get(17) {
        changed[17] = crate::winpanel::apply(tree, *root, state.win.as_ref(), &localize);
    }
    if let Some(Some(root)) = elements.get(18) {
        changed[18] = crate::deathpanel::apply(tree, *root, state.killer.as_ref(), &views.econ, &localize);
    }
    for (k, c) in changed.into_iter().enumerate() {
        if c {
            screen.changed(k);
        }
    }
}
