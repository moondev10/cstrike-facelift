//! The painter: CS2's flat rounded controls under or in place of the VGUI controls' own 3D
//! look. Buttons, fields, lists, menus, tabs and column headers get a rounded face of their
//! state (Panorama's `btnBorderRadius` 3 px, its colours; hover fades in over CS2's 0.15 s);
//! their scheme borders are left out. Text, images, check marks and layout stay the controls'.
//! The main menu (the taskbar's game menu) keeps its own look.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use gs_vgui::skin::{Skin, SkinPanel, Step};
use gs_vgui::{Color, PanelId, Surface};

use crate::shapes::{self, Round};

/// `btnBorderRadius`.
const RADIUS: i32 = 3;
/// Panorama's button transitions (`transition-duration: 0.15s`).
const FADE_SECS: f32 = 0.15;
/// How long a panel unseen keeps its fade state.
const FORGET_SECS: f32 = 5.0;

/// `blueColor`.
const BLUE: Color = Color([50, 129, 172, 255]);
/// `blueColorDark`.
const BLUE_DARK: Color = Color([13, 53, 74, 255]);
/// A button's face over a popup, plain and hovered (`.PopupButton:hover`'s white wash, raised
/// so a face shows without the hover).
const FACE: Color = Color([255, 255, 255, 20]);
const FACE_HOVER: Color = Color([255, 255, 255, 46]);
const FACE_DISABLED: Color = Color([255, 255, 255, 8]);
const EDGE: Color = Color([255, 255, 255, 26]);
const EDGE_HOVER: Color = Color([255, 255, 255, 56]);
/// Fields and lists: `.PopupPanel.Dark`'s `#1b1b1b` in `TextEntry`'s `rgb(75, 75, 75)` outline.
const WELL: Color = Color([27, 27, 27, 255]);
const WELL_EDGE: Color = Color([75, 75, 75, 255]);
const WELL_EDGE_HOVER: Color = Color([100, 100, 100, 255]);
/// `.PopupPanel`'s border.
const POPUP_EDGE: Color = Color([65, 65, 65, 255]);
/// `contextMenuBackground`.
const MENU: Color = Color([38, 38, 38, 255]);
/// Tabs as CS2's navigation bar's (`mainmenu.css` `.content-navbar__tabs__btn`): selected
/// `#82d7ff1a` (its label `selectedNavColor`, the scheme's `BrightControlText`), hovered
/// `rgba(255, 255, 255, 0.025)`.
const TAB_ACTIVE: Color = Color([130, 215, 255, 26]);
const TAB_HOVER: Color = Color([255, 255, 255, 6]);
/// Column headers.
const HEADER: Color = Color([255, 255, 255, 10]);
const HEADER_HOVER: Color = Color([255, 255, 255, 24]);
const HEADER_RULE: Color = Color([255, 255, 255, 20]);
/// A frame button's hover and press.
const TITLE_HOVER: Color = Color([255, 255, 255, 28]);
const TITLE_PRESSED: Color = Color([255, 255, 255, 48]);

/// What a panel is to the skin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A button: a rounded face of its state.
    Button,
    /// A text entry, rich text or combo box: a rounded well under its own (clear) background.
    Field,
    /// A list: a rounded well.
    List,
    /// A drop-down or context menu: CS2's context menu.
    Menu,
    /// A row of a menu the skin draws.
    MenuItem,
    /// A property sheet's tab: CS2's navigation tab.
    Tab,
    /// A property sheet's page: its frame whole (the original's breaks under the active tab).
    Page,
    /// A list's column header.
    Header,
    /// A frame's title-bar button: a highlight while hovered.
    TitleButton,
    /// Scroll bars and their arrows, the combo box arrow, the title-bar menu button: their
    /// glyph and nob alone.
    Bare,
}

/// The kind of panel `p`; `None` for one the skin leaves as it is. `menus`: the menus it draws.
pub(crate) fn kind(p: &SkinPanel, menus: &HashSet<PanelId>) -> Option<Kind> {
    Some(match p.class {
        "Button" | "MenuButton" | "ToggleButton" => Kind::Button,
        "TextEntry" | "TabCatchingTextEntry" | "ComboBox" | "RichText" | "CNoKeyboardInputRichText" => Kind::Field,
        "ListPanel" | "SectionedListPanel" => Kind::List,
        // The main menu is the taskbar's.
        "Menu" if p.parent_class != Some("CTaskbar") => Kind::Menu,
        "MenuItem" if p.parent.is_some_and(|m| menus.contains(&m)) => Kind::MenuItem,
        "PageTab" => Kind::Tab,
        "PropertyPage" => Kind::Page,
        "ColumnButton" => Kind::Header,
        "FrameButton" => Kind::TitleButton,
        "ScrollBar" | "ScrollBarSlider" | "ScrollBarButton" | "ComboBoxButton" | "FrameSystemButton" => Kind::Bare,
        _ => return None,
    })
}

/// `a` to `b` by `t` (0–1), each channel.
fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color(std::array::from_fn(|i| (f32::from(a.0[i]) + (f32::from(b.0[i]) - f32::from(a.0[i])) * t).round() as u8))
}

fn round(rect: [i32; 4], radius: i32, fill: Color, stroke: Color) -> Round {
    Round { rect, radius, fill, stroke }
}

/// What the skin draws for a panel's background (`hover`: its hover fade, 0–1), and whether
/// the control's own background is left out.
pub(crate) fn background(kind: Kind, p: &SkinPanel, hover: f32) -> (Vec<Round>, bool) {
    let (w, h) = p.size;
    let all = [0, 0, w, h];
    let clear = Color::TRANSPARENT;
    match kind {
        Kind::Button => {
            let st = p.state;
            let (fill, edge) = if !p.enabled {
                (FACE_DISABLED, clear)
            } else if st.depressed {
                (BLUE_DARK, BLUE)
            } else if st.selected {
                (BLUE, BLUE)
            } else {
                (mix(FACE, FACE_HOVER, hover), mix(EDGE, EDGE_HOVER, hover))
            };
            let edge = if p.focused && p.enabled { BLUE } else { edge };
            (vec![round(all, RADIUS, fill, edge)], true)
        }
        Kind::Field => {
            let edge = if p.focused { BLUE } else { mix(WELL_EDGE, WELL_EDGE_HOVER, hover) };
            (vec![round(all, RADIUS, WELL, edge)], false)
        }
        Kind::List => (vec![round(all, RADIUS, WELL, POPUP_EDGE)], true),
        Kind::Menu => (vec![round(all, RADIUS, MENU, POPUP_EDGE)], true),
        Kind::MenuItem => {
            let rows = if p.state.armed && p.enabled { vec![round([2, 0, w - 2, h], 2, BLUE, clear)] } else { Vec::new() };
            (rows, true)
        }
        Kind::Tab => {
            // The active tab stands 2 px taller on the sheet; both end on the page's frame.
            let v = if p.state.selected {
                vec![round([1, 2, w - 1, h - 1], RADIUS, TAB_ACTIVE, clear)]
            } else if hover > 0.0 {
                vec![round([1, 0, w - 1, h - 1], RADIUS, mix(clear, TAB_HOVER, hover), clear)]
            } else {
                Vec::new()
            };
            (v, true)
        }
        Kind::Page => (Vec::new(), false),
        Kind::Header => (vec![round(all, 0, mix(HEADER, HEADER_HOVER, hover), clear), round([w - 1, 3, w, h - 3], 0, HEADER_RULE, clear)], true),
        Kind::TitleButton => {
            let fill = if p.state.depressed { TITLE_PRESSED } else { mix(clear, TITLE_HOVER, hover) };
            (vec![round(all, RADIUS, fill, clear)], true)
        }
        Kind::Bare => (Vec::new(), true),
    }
}

/// What the skin draws in place of a panel's border.
pub(crate) fn border(kind: Kind, p: &SkinPanel) -> Vec<Round> {
    let (w, h) = p.size;
    match kind {
        Kind::Page => vec![round([0, 0, w, h], 0, Color::TRANSPARENT, POPUP_EDGE)],
        _ => Vec::new(),
    }
}

/// A panel's hover fade.
struct Fade {
    amount: f32,
    at: Instant,
}

/// The CS2 skin.
#[derive(Default)]
pub struct Cs2Skin {
    fades: HashMap<PanelId, Fade>,
    /// The menus drawn this run (their rows are drawn too).
    menus: HashSet<PanelId>,
    calls: u32,
}

impl Cs2Skin {
    /// Panel `id`'s hover fade toward `hovered`, stepped by the time since it was last drawn.
    fn fade(&mut self, id: PanelId, hovered: bool, now: Instant) -> f32 {
        let goal = if hovered { 1.0 } else { 0.0 };
        let f = self.fades.entry(id).or_insert(Fade { amount: goal, at: now });
        let step = now.duration_since(f.at).as_secs_f32().min(FADE_SECS) / FADE_SECS;
        f.at = now;
        f.amount = if f.amount < goal { (f.amount + step).min(goal) } else { (f.amount - step).max(goal) };
        f.amount
    }

    /// Drops the state of panels not drawn for a while (deleted or hidden ones).
    fn forget(&mut self, now: Instant) {
        self.calls = self.calls.wrapping_add(1);
        if self.calls.is_multiple_of(1024) {
            self.fades.retain(|_, f| now.duration_since(f.at).as_secs_f32() < FORGET_SECS);
            let fades = &self.fades;
            self.menus.retain(|m| fades.contains_key(m));
        }
    }
}

impl Skin for Cs2Skin {
    fn before(&mut self, step: Step, p: &SkinPanel, s: &mut dyn Surface) -> bool {
        let Some(kind) = kind(p, &self.menus) else { return false };
        match step {
            Step::Background => {
                let now = Instant::now();
                self.forget(now);
                let hovered = p.enabled && (p.hovered || p.state.armed);
                let hover = self.fade(p.id, hovered, now);
                if kind == Kind::Menu {
                    self.menus.insert(p.id);
                }
                let (shapes, replace) = background(kind, p, hover);
                for shape in &shapes {
                    shapes::draw(s, shape);
                }
                replace
            }
            // The 3D frames give way to the faces.
            Step::Border => {
                for shape in &border(kind, p) {
                    shapes::draw(s, shape);
                }
                true
            }
            Step::Paint | Step::PostChild => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gs_vgui::skin::ControlState;

    fn id(n: u32) -> PanelId {
        let mut ui = gs_vgui::Ui::new();
        let mut last = ui.embedded();
        for _ in 0..n {
            last = ui.create(None, "", Box::new(gs_vgui::PlainPanel));
        }
        last
    }

    fn panel(class: &'static str) -> SkinPanel<'static> {
        SkinPanel {
            id: id(1),
            class,
            name: "",
            parent: None,
            parent_class: Some("Frame"),
            size: (80, 24),
            fg: Color::WHITE,
            bg: Color::TRANSPARENT,
            border: None,
            frame: false,
            enabled: true,
            focused: false,
            hovered: false,
            state: ControlState::default(),
        }
    }

    #[test]
    fn the_main_menu_and_unknown_panels_keep_their_look() {
        let none = HashSet::new();
        let mut game_menu = panel("Menu");
        game_menu.parent_class = Some("CTaskbar");
        assert_eq!(kind(&game_menu, &none), None);
        assert_eq!(kind(&panel("Menu"), &none), Some(Kind::Menu));
        assert_eq!(kind(&panel("CheckButton"), &none), None);
        assert_eq!(kind(&panel("CCvarSlider"), &none), None);
        // A row is drawn only in a menu the skin drew.
        let mut item = panel("MenuItem");
        let menu = id(2);
        item.parent = Some(menu);
        assert_eq!(kind(&item, &none), None);
        assert_eq!(kind(&item, &HashSet::from([menu])), Some(Kind::MenuItem));
    }

    #[test]
    fn a_button_face_follows_its_state() {
        let mut b = panel("Button");
        let face = |b: &SkinPanel, hover| background(Kind::Button, b, hover);
        let (v, replace) = face(&b, 0.0);
        assert!(replace);
        assert_eq!(v, vec![round([0, 0, 80, 24], RADIUS, FACE, EDGE)]);
        assert_eq!(face(&b, 1.0).0[0].fill, FACE_HOVER);
        assert_eq!(face(&b, 0.5).0[0].fill, mix(FACE, FACE_HOVER, 0.5));
        b.state.depressed = true;
        assert_eq!(face(&b, 1.0).0[0].fill, BLUE_DARK);
        b.state = ControlState { selected: true, ..ControlState::default() };
        assert_eq!(face(&b, 0.0).0[0].fill, BLUE);
        // Disabled wins over the rest; focus outlines in blue.
        b.enabled = false;
        assert_eq!(face(&b, 1.0).0[0], round([0, 0, 80, 24], RADIUS, FACE_DISABLED, Color::TRANSPARENT));
        b.enabled = true;
        b.state = ControlState::default();
        b.focused = true;
        assert_eq!(face(&b, 0.0).0[0].stroke, BLUE);
    }

    #[test]
    fn a_field_draws_its_well_under_its_own_background() {
        let mut f = panel("TextEntry");
        let (v, replace) = background(Kind::Field, &f, 0.0);
        assert!(!replace);
        assert_eq!(v[0].fill, WELL);
        assert_eq!(v[0].stroke, WELL_EDGE);
        f.focused = true;
        assert_eq!(background(Kind::Field, &f, 0.0).0[0].stroke, BLUE);
    }

    #[test]
    fn a_tab_marks_the_active_one_and_a_row_only_when_armed() {
        let mut t = panel("PageTab");
        assert!(background(Kind::Tab, &t, 0.0).0.is_empty());
        // The active tab (2 px taller) and a hovered one cover the same rows on the sheet.
        assert_eq!(background(Kind::Tab, &t, 1.0).0, vec![round([1, 0, 79, 23], RADIUS, TAB_HOVER, Color::TRANSPARENT)]);
        t.state.selected = true;
        let (v, replace) = background(Kind::Tab, &t, 0.0);
        assert!(replace);
        assert_eq!(v, vec![round([1, 2, 79, 23], RADIUS, TAB_ACTIVE, Color::TRANSPARENT)]);
        // The page's frame runs whole under the tabs.
        let page = panel("PropertyPage");
        assert_eq!(border(Kind::Page, &page), vec![round([0, 0, 80, 24], 0, Color::TRANSPARENT, POPUP_EDGE)]);
        assert!(border(Kind::Tab, &t).is_empty());
        let mut row = panel("MenuItem");
        assert!(background(Kind::MenuItem, &row, 1.0).0.is_empty());
        row.state.armed = true;
        assert_eq!(background(Kind::MenuItem, &row, 1.0).0[0].fill, BLUE);
    }

    #[test]
    fn the_hover_fades_in_and_out_over_the_transition() {
        let mut skin = Cs2Skin::default();
        let p = id(1);
        let t0 = Instant::now();
        assert_eq!(skin.fade(p, false, t0), 0.0);
        let half = t0 + std::time::Duration::from_secs_f32(FADE_SECS / 2.0);
        assert!((skin.fade(p, true, half) - 0.5).abs() < 0.01);
        let later = half + std::time::Duration::from_secs(1);
        assert_eq!(skin.fade(p, true, later), 1.0);
        let out = later + std::time::Duration::from_secs_f32(FADE_SECS / 4.0);
        assert!((skin.fade(p, false, out) - 0.75).abs() < 0.01);
    }
}
