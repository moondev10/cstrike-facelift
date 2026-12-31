//! The CS2 layer's menus: CS2's main and pause menu in place of GameUI's game menu ([`game`]),
//! with its settings ([`settings`]), and the loadout menu, on its tab (Esc closes it): CS2's own
//! loadout screen as a Panorama document ([`view`]) — both teams' grids of slots with their
//! agents, knives and gloves, the inventory of item tiles under them for the slot picked (its
//! finishes with their wear and pattern, its stickers by collection and name with how scraped,
//! its charm, searched by name). It is laid out and drawn on a thread of its own; a choice
//! takes effect at once and the game saves the loadout. Nothing here reaches the server.

pub mod code_popup;
pub mod crosshair_code;
pub mod game;
pub mod legacy;
pub mod loading;
pub mod panels;
pub mod settings;
pub mod spray;
pub mod view;

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cs2_panorama::ui::Key;
use cs2_panorama::{Drawn, Panorama};
use cs2_items::stattrak::Counts;
use cs2_items::{Catalog, Loadout};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{KeyCode, ModifiersState, NamedKey, PhysicalKey};

pub use view::{Change, ELEMENTS, Input};

/// The most frames a second drawn while something moves.
const FRAME_RATE: u32 = 60;
/// Item icons decode no larger than this (tiles are 192 units wide).
const ICON_SIZE: u32 = 256;

/// What the game tells the menu's thread.
enum ToMenu {
    Open { catalog: Arc<Catalog>, loadout: Loadout, team: Option<usize>, vanity: VanityChoice, size: (u32, u32) },
    State { loadout: Loadout, vanity: VanityChoice, size: (u32, u32) },
    /// The StatTrak™ kills, after the first `Open` and as they change.
    Counts(Arc<Counts>),
    Input(Input),
    Close,
}

enum FromMenu {
    Drawn(Drawn),
    Change(Change),
}

pub struct Menu {
    open: bool,
    language: String,
    thread: Option<(Sender<ToMenu>, Receiver<FromMenu>, JoinHandle<()>)>,
    /// What the thread was last told of the game.
    sent: Option<(Loadout, VanityChoice, (u32, u32))>,
    sent_counts: Option<Arc<Counts>>,
    /// Asked to open: told at the next [`Menu::sync`], which has the loadout.
    opening: bool,
    /// What was drawn since the plugin last took it (merged: the newest canvas per element,
    /// every texture change).
    drawn: Option<Drawn>,
}

/// What the menu reads of the game each frame: the item schema when it is about to open
/// ([`Menu::opening`]; `None` then: it stays shut), the loadout worn, the StatTrak™ kills, the
/// local player's team.
pub struct Worn<'a> {
    pub catalog: Option<std::sync::Arc<Catalog>>,
    pub loadout: &'a Loadout,
    pub counts: &'a Arc<Counts>,
    pub team: Option<usize>,
    pub vanity: &'a VanityChoice,
}

/// The main menu's agent as its settings choose it (`ui_vanitysetting_team`, `…_loadoutslot_…`):
/// its team, and for each team the weapons its agent may hold and the one held.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VanityChoice {
    pub team: usize,
    pub teams: [game::Vanity; 2],
}

impl Menu {
    /// The menu, with text in `language` (`russian`); its thread starts at the first opening.
    pub fn new(language: &str) -> Menu {
        Menu { open: false, language: language.to_owned(), thread: None, sent: None, sent_counts: None, opening: false, drawn: None }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens or closes the menu (the game menu's loadout tab, `cs2_menu`).
    pub fn toggle(&mut self) {
        self.set_open(!self.open);
    }

    fn set_open(&mut self, open: bool) {
        if open == self.open {
            return;
        }
        self.open = open;
        self.opening = open;
        if !open {
            self.send(ToMenu::Close);
        }
    }

    /// A window event, before the game sees it, `cursor` where it leaves the pointer on the
    /// screen (the video mode's pixels, which it is laid out in: the window's are another size in
    /// a stretched or letterboxed fullscreen mode), `modifiers` the modifier keys held (Ctrl+V
    /// pastes): while the menu is open it takes the keyboard and mouse (Esc closes it unless a
    /// text field or list has the keyboard). Returns whether the game must skip the event.
    pub fn on_event(&self, event: &WindowEvent, cursor: (i32, i32), modifiers: ModifiersState) -> bool {
        if !self.open {
            return false;
        }
        if let Some(input) = input_of(event, cursor, modifiers) {
            self.send(ToMenu::Input(input));
        }
        matches!(
            event,
            WindowEvent::KeyboardInput { .. } | WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } | WindowEvent::CursorMoved { .. } | WindowEvent::Ime(_) | WindowEvent::ModifiersChanged(_)
        )
    }

    /// It is about to open: the next [`Menu::sync`] needs the item schema ([`Worn::catalog`]).
    pub fn opening(&self) -> bool {
        self.opening
    }

    /// Once a frame: tells the menu the game's state (`worn`: the loadout and the local
    /// player's team; the screen's `size`), and takes what it drew and what it changed.
    pub fn sync(&mut self, worn: Worn, size: (u32, u32)) -> Vec<Change> {
        if std::mem::take(&mut self.opening) {
            match worn.catalog {
                Some(catalog) => {
                    if self.thread.is_none() {
                        self.thread = spawn(&self.language);
                    }
                    let loadout = worn.loadout.clone();
                    self.sent = Some((loadout.clone(), worn.vanity.clone(), size));
                    self.send(ToMenu::Open { catalog, loadout, team: worn.team, vanity: worn.vanity.clone(), size });
                    self.send_counts(worn.counts);
                }
                None => {
                    log::warn!("CS2 menu: no item schema");
                    self.open = false;
                }
            }
            return Vec::new();
        }
        let mut changes = Vec::new();
        if self.open && self.sent_counts.as_ref().is_none_or(|c| !Arc::ptr_eq(c, worn.counts)) {
            self.send_counts(worn.counts);
        }
        if self.open && self.sent.as_ref().is_none_or(|(l, v, s)| l != worn.loadout || v != worn.vanity || *s != size) {
            self.sent = Some((worn.loadout.clone(), worn.vanity.clone(), size));
            self.send(ToMenu::State { loadout: worn.loadout.clone(), vanity: worn.vanity.clone(), size });
        }
        let received: Vec<FromMenu> = self.thread.as_ref().map(|(_, rx, _)| rx.try_iter().collect()).unwrap_or_default();
        for m in received {
            match m {
                FromMenu::Drawn(drawn) => match self.drawn.as_mut() {
                    Some(have) => have.merge(drawn),
                    None => self.drawn = Some(drawn),
                },
                FromMenu::Change(Change::Close) => self.set_open(false),
                FromMenu::Change(c) => {
                    if let (Change::Loadout(l) | Change::Preview(l), Some(sent)) = (&c, self.sent.as_mut()) {
                        sent.0 = (**l).clone();
                    }
                    changes.push(c);
                }
            }
        }
        changes
    }

    /// What was drawn since the last call.
    pub fn take_drawn(&mut self) -> Option<Drawn> {
        self.drawn.take()
    }

    fn send_counts(&mut self, counts: &Arc<Counts>) {
        self.sent_counts = Some(Arc::clone(counts));
        self.send(ToMenu::Counts(Arc::clone(counts)));
    }

    fn send(&self, m: ToMenu) {
        if let Some((tx, _, _)) = &self.thread {
            // A thread that ended (no Panorama) takes nothing more.
            let _ = tx.send(m);
        }
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        if let Some((tx, rx, thread)) = self.thread.take() {
            // Closing the channel ends the thread's loop.
            drop(tx);
            drop(rx);
            let _ = thread.join();
        }
    }
}

/// The clipboard's text set.
pub fn set_clipboard(text: &str) {
    if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_text(text)) {
        log::warn!("CS2 menu: clipboard: {e}");
    }
}

/// The most letters pasted into a text entry: what the longest of them holds.
const PASTED_MOST: usize = 128;

/// The clipboard's text as a text entry takes it, when it holds text.
fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().and_then(|mut c| c.get_text()).map(|t| pasted(&t)).map_err(|e| log::debug!("CS2 menu: clipboard: {e}")).ok()
}

/// `text` for a text entry's line: without its line breaks and other control characters, no
/// longer than [`PASTED_MOST`] (a whole document may be in the clipboard).
fn pasted(text: &str) -> String {
    text.trim_start().chars().filter(|c| !c.is_control()).take(PASTED_MOST).collect()
}

/// A window event as a menu takes it: the pointer (at `cursor` on the screen), the left button,
/// the wheel, typed text, the clipboard's (Ctrl+V by `modifiers`) and the keys a text entry or
/// the menu reads.
pub(crate) fn input_of(event: &WindowEvent, cursor: (i32, i32), modifiers: ModifiersState) -> Option<Input> {
    match event {
        WindowEvent::CursorMoved { .. } => Some(Input::Pointer(cursor.0 as f32, cursor.1 as f32)),
        WindowEvent::MouseInput { button: MouseButton::Left, state, .. } => Some(Input::Button(*state == ElementState::Pressed)),
        WindowEvent::MouseInput { button: MouseButton::Right, state, .. } => Some(Input::Context(*state == ElementState::Pressed)),
        WindowEvent::MouseInput { button: MouseButton::Middle, state, .. } => Some(Input::Middle(*state == ElementState::Pressed)),
        WindowEvent::MouseWheel { delta, .. } => Some(Input::Wheel(match delta {
            MouseScrollDelta::LineDelta(_, y) => *y,
            MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
        })),
        WindowEvent::Ime(Ime::Commit(text)) => Some(Input::Text(text.clone())),
        WindowEvent::KeyboardInput { event: key, .. } if key.state == ElementState::Pressed => {
            // (Ctrl+Alt is AltGr, which types.)
            if key.physical_key == PhysicalKey::Code(KeyCode::KeyV) && modifiers.control_key() && !modifiers.alt_key() {
                return clipboard_text().map(Input::Paste);
            }
            let named = match &key.logical_key {
                winit::keyboard::Key::Named(n) => match n {
                    NamedKey::Backspace => Some(Key::Backspace),
                    NamedKey::Delete => Some(Key::Delete),
                    NamedKey::ArrowLeft => Some(Key::Left),
                    NamedKey::ArrowRight => Some(Key::Right),
                    NamedKey::Home => Some(Key::Home),
                    NamedKey::End => Some(Key::End),
                    NamedKey::Enter => Some(Key::Enter),
                    NamedKey::Escape => Some(Key::Escape),
                    _ => None,
                },
                _ => None,
            };
            named.map(Input::Key).or_else(|| key.text.as_ref().filter(|t| t.chars().all(|c| !c.is_control())).map(|t| Input::Text(t.to_string())))
        }
        _ => None,
    }
}

fn spawn(language: &str) -> Option<(Sender<ToMenu>, Receiver<FromMenu>, JoinHandle<()>)> {
    let (tx, to_menu) = mpsc::channel();
    let (from_menu, rx) = mpsc::channel();
    let language = language.to_owned();
    let thread = std::thread::Builder::new().name("cs2-menu".to_owned()).spawn(move || run(&language, &to_menu, &from_menu)).map_err(|e| log::warn!("CS2 menu thread: {e}")).ok()?;
    Some((tx, rx, thread))
}

/// The menu's thread: Panorama loaded once, the document built at the first opening, input
/// applied, the elements that changed drawn at most [`FRAME_RATE`] times a second while open.
fn run(language: &str, rx: &Receiver<ToMenu>, tx: &Sender<FromMenu>) {
    let started = Instant::now();
    let mut pano = match Panorama::load(language) {
        Ok(p) => p,
        Err(e) => return log::warn!("CS2 menu: {e}"),
    };
    pano.set_image_limit(ICON_SIZE);
    let mut view: Option<view::MenuView> = None;
    let (mut open, mut size) = (false, (0u32, 0u32));
    let frame = Duration::from_secs(1) / FRAME_RATE;
    let mut last_draw: Option<Instant> = None;
    loop {
        let busy = open && view.as_ref().is_some_and(|v| v.doc.busy());
        let due = last_draw.map_or_else(Instant::now, |t| t + frame);
        let first = if busy {
            match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            }
        };
        let mut messages: Vec<ToMenu> = first.into_iter().collect();
        loop {
            match rx.try_recv() {
                Ok(m) => messages.push(m),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        for m in messages {
            match m {
                ToMenu::Open { catalog, loadout, team, vanity, size: s } => {
                    size = s;
                    open = true;
                    match view.as_mut() {
                        Some(v) => {
                            v.set_state(loadout);
                            v.reopen(team);
                        }
                        None => {
                            let built = Instant::now();
                            view = Some(view::MenuView::new(&pano, catalog, loadout, team));
                            log::info!("CS2 menu built in {} ms", built.elapsed().as_millis());
                        }
                    }
                    if let Some(v) = view.as_mut() {
                        v.set_vanity(vanity);
                    }
                    if let Some(v) = view.as_mut() {
                        v.ui.set_screen(size);
                        for k in 0..ELEMENTS.len() {
                            v.doc.changed(k);
                        }
                    }
                }
                ToMenu::State { loadout, vanity, size: s } => {
                    if let Some(v) = view.as_mut() {
                        v.set_state(loadout);
                        v.set_vanity(vanity);
                        v.ui.set_screen(s);
                    }
                    size = s;
                }
                ToMenu::Counts(counts) => {
                    if let Some(v) = view.as_mut() {
                        v.set_counts(counts);
                    }
                }
                ToMenu::Input(input) => {
                    if let Some(v) = view.as_mut().filter(|_| open) {
                        for c in v.input(input) {
                            if c == Change::Close {
                                open = false;
                            }
                            if tx.send(FromMenu::Change(c)).is_err() {
                                return;
                            }
                        }
                    }
                }
                ToMenu::Close => {
                    open = false;
                    for c in view.as_mut().map(view::MenuView::shut).unwrap_or_default() {
                        if tx.send(FromMenu::Change(c)).is_err() {
                            return;
                        }
                    }
                }
            }
        }
        if !open || Instant::now() < due {
            continue;
        }
        if let Some(v) = view.as_mut()
            && let Some(drawn) = pano.render(&mut v.doc, size.0, size.1, started.elapsed().as_secs_f64())
        {
            last_draw = Some(Instant::now());
            if tx.send(FromMenu::Drawn(drawn)).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_pasted_document_is_one_short_line() {
        assert_eq!(super::pasted("\r\n  CSabc\u{0}\r\n"), "CSabc");
        assert_eq!(super::pasted(&"line\n".repeat(100_000)).chars().count(), super::PASTED_MOST);
    }
}
