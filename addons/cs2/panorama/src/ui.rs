//! Input on a document, as Panorama's controls take it: the pointer hovers panels (`:hover`
//! up the tree), presses them (`:active`), and a press let go over the same control activates
//! it — a button's click, a toggle's switch, a radio button's choice in its group, a drop-down
//! opening its menu (`DropDownMenu`, its options, picked by a click); a slider follows the
//! pointer while held; the wheel and a held thumb scroll a scrolling panel; a text entry
//! clicked takes the keyboard (`:focus`, a caret) and is typed in. What happens is reported as
//! [`Event`]s, for code to act on.
//!
//! A panel with a tooltip shows it while hovered, as client.dll's do: a `TooltipPanel` its
//! `tooltip` text (`CCSGO_TooltipPanel` makes `UIShowTextTooltip` its mouse-over event and the
//! hiding its mouse-out, `0x180DEC240`), a panel whose `onmouseover` script calls
//! `UiToolkitAPI.ShowTextTooltip( id, text )` that on the panel named. The tooltip is the game's
//! `TooltipText` (`tooltip_base.xml` with `tooltip_text.xml` in its `Contents`), under the
//! document's tooltip manager, placed by [`fit_tooltips`].

use std::collections::HashMap;

use tiny_skia::{Point, Transform};

use crate::css::PanelState;
use crate::layout::Node;
use crate::style::Len;
use crate::tree::{DROPDOWN_LABEL, Rect, STYLES_ATTR, Tree};
use crate::{Document, REFERENCE_HEIGHT};

/// The style sheets a document that shows tooltips needs among its own: those the tooltip's
/// layouts include (`panorama_stripped/panorama/layout/tooltips/tooltip_base.xml`,
/// `tooltip_text.xml`: the game's styles — `gamestyles.css` only imports `csgostyles` — and
/// each one's own).
pub const TOOLTIP_STYLES: [&str; 3] = ["panorama/styles/csgostyles.vcss", "panorama/styles/tooltips/tooltip_base.vcss", "panorama/styles/tooltips/tooltip_text.vcss"];

/// How far a wheel notch scrolls, in layout units.
const WHEEL_STEP: f32 = 100.0;

/// A key a focused text entry takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    Enter,
    Escape,
}

/// What input did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// A button clicked (a `Button`, `TextButton`, or a panel with `onactivate`).
    Activated(usize),
    /// A toggle or radio button switched: whether it is selected now.
    Toggled(usize, bool),
    /// A slider moved by the pointer: its value (0–1).
    Slid(usize, f32),
    /// A slider let go at its value.
    SlideEnded(usize, f32),
    /// A text entry's text changed.
    Typed(usize),
    /// Enter in a text entry.
    Submitted(usize),
    /// A drop-down's choice changed: the option's index among its options.
    Chose(usize, usize),
}

/// What the pointer holds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    Slider(usize),
    /// A scroll bar's thumb, of a scrolling panel, grabbed this far down it.
    Thumb { owner: usize, thumb: usize, grab: f32 },
}

/// An open drop-down's menu: the drop-down, the menu panel and its option labels.
#[derive(Debug, Clone)]
struct Open {
    dropdown: usize,
    menu: usize,
    options: Vec<usize>,
}

#[derive(Debug, Default)]
pub struct Ui {
    /// Layout units per pixel, and the layout's height in units.
    units: f32,
    height: f32,
    pointer: (f32, f32),
    /// The panels hovered, the deepest first.
    hovered: Vec<usize>,
    pressed: Option<usize>,
    focus: Option<usize>,
    drag: Option<Drag>,
    open: Option<Open>,
    /// The menus made for drop-downs, kept hidden between openings.
    menus: HashMap<usize, (usize, Vec<usize>)>,
    /// Where drop-down menus go: panels over the rest, the first for drop-downs none holds
    /// (none: the root).
    popups: Vec<usize>,
    /// The document's tooltip manager (`None`: no tooltips), and the tooltip made under it.
    tooltips: Option<usize>,
    tip: Option<Tip>,
}

/// The text tooltip, and the panel whose hovering shows it now.
#[derive(Debug, Clone, Copy)]
struct Tip {
    text: TextTooltip,
    owner: Option<usize>,
}

/// The game's text tooltip, made once under a tooltip manager and shown on one panel at a time:
/// a [`Ui`]'s, or that of code which hovers its panels itself (the HUD's).
#[derive(Debug, Clone, Copy)]
pub struct TextTooltip {
    root: usize,
    label: usize,
}

impl TextTooltip {
    /// The tooltip made under panel `manager`, not shown yet, in a tree built with
    /// [`TOOLTIP_STYLES`].
    pub fn new(tree: &mut Tree, manager: usize) -> Option<TextTooltip> {
        let root = tree.insert(manager, &tooltip_node());
        let label = tree.find(root, "TextLabel")?;
        Some(TextTooltip { root, label })
    }

    /// Shows it on the panel given with its text (a `#token` or the text), or hides it; whether
    /// that changed it. The next drawing places it ([`fit_tooltips`]).
    pub fn show(self, tree: &mut Tree, on: Option<(usize, &str)>) -> bool {
        let Some((target, text)) = on else { return tree.set_class(self.root, "TooltipVisible", false) };
        let target = target.to_string();
        let mut changed = tree.set_text(self.label, text);
        changed |= tree.set_class(self.root, "TooltipVisible", true);
        if changed || tree.attr(self.root, TOOLTIP_OF) != Some(target.as_str()) {
            set_attr(tree, self.root, TOOLTIP_OF, &target);
            set_attr(tree, self.root, TOOLTIP_TRY, "0");
            changed = true;
        }
        changed
    }
}

impl Ui {
    pub fn new() -> Ui {
        Ui { units: 1.0, height: REFERENCE_HEIGHT, ..Ui::default() }
    }

    /// The screen is `size` pixels ([`crate::layout_size`]).
    pub fn set_screen(&mut self, size: (u32, u32)) {
        (self.units, self.height) = crate::layout_size(size).map_or((1.0, REFERENCE_HEIGHT), |(_, height, scale)| (1.0 / scale, height));
    }

    /// Drop-down menus open under panel `p` (drawn over the others): those of the drop-downs it
    /// holds (the innermost such panel's), and, the first added, the others'.
    pub fn add_popups(&mut self, p: usize) {
        self.popups.push(p);
    }

    /// Tooltips show under panel `p` (the layout's `CSGOTooltipManager`), in a document built
    /// with [`TOOLTIP_STYLES`].
    pub fn set_tooltips(&mut self, p: usize) {
        self.tooltips = Some(p);
    }

    /// The text entry with the keyboard.
    pub fn focus(&self) -> Option<usize> {
        self.focus
    }

    /// Whether a drop-down's menu is open.
    pub fn menu_open(&self) -> bool {
        self.open.is_some()
    }

    /// The pointer, in the layout's units.
    pub fn pointer(&self) -> (f32, f32) {
        self.pointer
    }

    /// The panels under the pointer, the deepest first.
    pub fn hovered(&self) -> &[usize] {
        &self.hovered
    }

    /// The pointer moved to `(x, y)` (pixels).
    pub fn pointer_move(&mut self, doc: &mut Document, x: f32, y: f32) -> Vec<Event> {
        self.pointer = (x * self.units, y * self.units);
        let mut events = Vec::new();
        self.hover(doc);
        match self.drag {
            Some(Drag::Slider(s)) => {
                if let Some(v) = self.slide(doc, s) {
                    events.push(Event::Slid(s, v));
                }
            }
            Some(Drag::Thumb { owner, thumb, grab }) => self.drag_thumb(doc, owner, thumb, grab),
            None => {}
        }
        events
    }

    /// The left button went down (`down`) or up.
    pub fn pointer_button(&mut self, doc: &mut Document, down: bool) -> Vec<Event> {
        self.hover(doc);
        let hit = self.hovered.first().copied();
        let mut events = Vec::new();
        if down {
            // An open menu takes the click: an option picks it, anything else closes it.
            if let Some(open) = self.open.clone() {
                if let Some(k) = hit.and_then(|h| open.options.iter().position(|&o| ancestor_or_self(&doc.tree, h, o)))
                    && choose(doc, open.dropdown, k)
                {
                    events.push(Event::Chose(open.dropdown, k));
                }
                self.close_menu(doc);
                return events;
            }
            let Some(hit) = hit else {
                self.blur(doc);
                return events;
            };
            if let Some(entry) = up_to(&doc.tree, hit, |p| p.kind == "TextEntry").filter(|&e| enabled(&doc.tree, e)) {
                self.focus_entry(doc, entry);
            } else {
                self.blur(doc);
            }
            if let Some(thumb) = up_to(&doc.tree, hit, |p| p.classes.iter().any(|c| c == "ScrollThumb"))
                && let Some(owner) = doc.tree.panels[thumb].parent.and_then(|bar| doc.tree.panels[bar].parent)
            {
                let grab = self.pointer.1 - doc.tree.panels[thumb].rect.y;
                self.drag = Some(Drag::Thumb { owner, thumb, grab });
                return events;
            }
            if let Some(slider) = up_to(&doc.tree, hit, |p| p.kind == "Slider").filter(|&s| enabled(&doc.tree, s)) {
                self.drag = Some(Drag::Slider(slider));
                if let Some(v) = self.slide(doc, slider) {
                    events.push(Event::Slid(slider, v));
                }
                return events;
            }
            if let Some(target) = up_to(&doc.tree, hit, activatable).filter(|&t| enabled(&doc.tree, t)) {
                self.pressed = Some(target);
                set_state(doc, target, PanelState::Active, true);
            }
            return events;
        }
        let pressed = self.pressed;
        events.extend(self.let_go(doc));
        if let Some(target) = pressed.filter(|&t| hit.is_some_and(|h| ancestor_or_self(&doc.tree, h, t))) {
            self.activate(doc, target, &mut events);
        }
        events
    }

    /// Lets go of what the left button holds: a slider ends where it is, a panel pressed is not
    /// activated. For the button's release, and for a document going from the screen, which that
    /// release will not reach.
    pub fn let_go(&mut self, doc: &mut Document) -> Option<Event> {
        if let Some(target) = self.pressed.take() {
            set_state(doc, target, PanelState::Active, false);
        }
        match self.drag.take()? {
            Drag::Slider(s) => Some(Event::SlideEnded(s, doc.tree.panels[s].value)),
            Drag::Thumb { .. } => None,
        }
    }

    /// The wheel turned `notches` (up positive): the scrolling panel under the pointer scrolls,
    /// or a drop-down's open menu, wherever the pointer is (over the drop-down as it opens).
    pub fn wheel(&mut self, doc: &mut Document, notches: f32) {
        self.hover(doc);
        let under = self.open.as_ref().map(|o| o.menu).or_else(|| self.hovered.first().copied());
        let Some(owner) = under.and_then(|p| up_to(&doc.tree, p, |p| p.style.scroll_y)) else { return };
        if scroll(&mut doc.tree, owner, notches) {
            doc.touch(owner);
        }
    }

    /// Text typed into the focused entry.
    pub fn text(&mut self, doc: &mut Document, text: &str) -> Vec<Event> {
        let Some(e) = self.focus else { return Vec::new() };
        let p = &doc.tree.panels[e];
        let numeric = doc.tree.attr(e, "textmode") == Some("numeric");
        let max = doc.tree.attr(e, "maxchars").and_then(|m| m.parse::<usize>().ok()).unwrap_or(usize::MAX);
        let mut current = p.text.clone().unwrap_or_default();
        let mut at = p.caret.unwrap_or(current.len()).min(current.len());
        let mut changed = false;
        for c in text.chars().filter(|c| !c.is_control()) {
            // (The decimal point where a keyboard has a comma.)
            let c = if numeric && c == ',' { '.' } else { c };
            if numeric && !(c.is_ascii_digit() || c == '.' || c == '-') {
                continue;
            }
            if current.chars().count() >= max {
                break;
            }
            current.insert(at, c);
            at += c.len_utf8();
            changed = true;
        }
        if !changed {
            return Vec::new();
        }
        set_entry(doc, e, current, at);
        vec![Event::Typed(e)]
    }

    /// A key for the focused entry; whether it took it.
    pub fn key(&mut self, doc: &mut Document, key: Key) -> (bool, Vec<Event>) {
        if self.open.is_some() && key == Key::Escape {
            self.close_menu(doc);
            return (true, Vec::new());
        }
        let Some(e) = self.focus else { return (false, Vec::new()) };
        let text = doc.tree.panels[e].text.clone().unwrap_or_default();
        let at = doc.tree.panels[e].caret.unwrap_or(text.len()).min(text.len());
        let prev = text[..at].char_indices().next_back().map_or(0, |(i, _)| i);
        let next = text[at..].chars().next().map_or(at, |c| at + c.len_utf8());
        let mut events = Vec::new();
        match key {
            Key::Backspace if at > 0 => {
                let mut t = text.clone();
                t.replace_range(prev..at, "");
                set_entry(doc, e, t, prev);
                events.push(Event::Typed(e));
            }
            Key::Delete if at < text.len() => {
                let mut t = text.clone();
                t.replace_range(at..next, "");
                set_entry(doc, e, t, at);
                events.push(Event::Typed(e));
            }
            Key::Left => set_entry(doc, e, text, prev),
            Key::Right => set_entry(doc, e, text, next),
            Key::Home => set_entry(doc, e, text, 0),
            Key::End => {
                let end = text.len();
                set_entry(doc, e, text, end);
            }
            Key::Enter => {
                events.push(Event::Submitted(e));
                self.blur(doc);
            }
            Key::Escape => self.blur(doc),
            Key::Backspace | Key::Delete => {}
        }
        (true, events)
    }

    /// Takes the keyboard from the focused entry.
    pub fn blur(&mut self, doc: &mut Document) {
        if let Some(e) = self.focus.take() {
            set_state(doc, e, PanelState::Focus, false);
            doc.tree.panels[e].caret = None;
            doc.touch(e);
        }
    }

    /// Gives text entry `e` the keyboard, its caret at the end of its text.
    pub fn focus_entry(&mut self, doc: &mut Document, e: usize) {
        if self.focus != Some(e) {
            self.blur(doc);
            self.focus = Some(e);
            set_state(doc, e, PanelState::Focus, true);
        }
        let end = doc.tree.panels[e].text.as_deref().map_or(0, str::len);
        doc.tree.panels[e].caret = Some(end);
        doc.touch(e);
    }

    /// The hovered panels as the pointer is now: `:hover` on the one under it and those above.
    fn hover(&mut self, doc: &mut Document) {
        let root = Rect { x: f32::MIN / 4.0, y: f32::MIN / 4.0, w: f32::MAX / 2.0, h: f32::MAX / 2.0 };
        let hit = hit(&doc.tree, 0, self.pointer, root, Transform::identity());
        let mut chain = Vec::new();
        let mut at = hit;
        while let Some(p) = at {
            chain.push(p);
            at = doc.tree.panels[p].parent;
        }
        if chain == self.hovered {
            return;
        }
        for &p in self.hovered.iter().filter(|p| !chain.contains(p)) {
            set_state(doc, p, PanelState::Hover, false);
        }
        for &p in chain.iter().filter(|p| !self.hovered.contains(p)) {
            set_state(doc, p, PanelState::Hover, true);
            script_sounds(doc, p, "onmouseover");
        }
        self.hovered = chain;
        self.tooltip(doc);
    }

    /// The tooltip of the deepest hovered panel that has one shows, on its target; none while
    /// no such panel is hovered.
    fn tooltip(&mut self, doc: &mut Document) {
        let Some(manager) = self.tooltips else { return };
        let wanted = self.hovered.iter().find_map(|&p| tooltip_of(&doc.tree, p).map(|(target, text)| (p, target, text)));
        if wanted.as_ref().map(|w| w.0) == self.tip.and_then(|t| t.owner) {
            return;
        }
        let text = match self.tip {
            Some(tip) => tip.text,
            None => {
                let Some(text) = TextTooltip::new(&mut doc.tree, manager) else { return };
                text
            }
        };
        text.show(&mut doc.tree, wanted.as_ref().map(|(_, target, text)| (*target, text.as_str())));
        doc.touch(text.root);
        doc.dirty = true;
        self.tip = Some(Tip { text, owner: wanted.map(|w| w.0) });
    }

    /// The hovered panel's tooltip read anew (code gave it another text).
    pub fn show_tooltip_again(&mut self, doc: &mut Document) {
        if let Some(tip) = self.tip.as_mut() {
            tip.owner = None;
        }
        self.tooltip(doc);
    }

    fn activate(&mut self, doc: &mut Document, target: usize, events: &mut Vec<Event>) {
        script_sounds(doc, target, "onactivate");
        match doc.tree.panels[target].kind.as_str() {
            "ToggleButton" => {
                let on = !doc.tree.has_state(target, PanelState::Selected);
                set_state(doc, target, PanelState::Selected, on);
                events.push(Event::Toggled(target, on));
            }
            "RadioButton" => {
                if !doc.tree.has_state(target, PanelState::Selected) {
                    select_radio(doc, target);
                    events.push(Event::Toggled(target, true));
                }
            }
            "DropDown" => self.open_menu(doc, target),
            _ => events.push(Event::Activated(target)),
        }
    }

    /// Opens drop-down `d`'s menu: a `DropDownMenu` (its `menuclass` classes) with a label per
    /// option, under it at first with room for its whole height, until the next layout puts it
    /// where it fits ([`fit_drop_down_menus`]).
    fn open_menu(&mut self, doc: &mut Document, d: usize) {
        let options = options(&doc.tree, d);
        let place = menu_style(doc.tree.panels[d].rect, None, self.height);
        let (menu, labels) = match self.menus.get(&d).cloned() {
            // Its options as they are now (code may have changed them since).
            Some((menu, mut labels)) => {
                doc.tree.set_hidden(menu, false);
                doc.tree.set_style(menu, &place);
                for (k, &o) in options.iter().enumerate() {
                    let label = match labels.get(k) {
                        Some(&l) => l,
                        None => {
                            let id = doc.tree.panels[o].id.clone();
                            let l = doc.tree.create(menu, "Label", id.as_deref(), &[], "");
                            labels.push(l);
                            l
                        }
                    };
                    doc.tree.set_hidden(label, false);
                    doc.tree.copy_text(o, label);
                }
                // Labels past the options stay made, hidden, for when there are more again.
                for &l in labels.iter().skip(options.len()) {
                    doc.tree.set_hidden(l, true);
                }
                self.menus.insert(d, (menu, labels.clone()));
                labels.truncate(options.len());
                (menu, labels)
            }
            None => {
                let holds = |p: usize| {
                    let mut i = d;
                    loop {
                        match doc.tree.panels[i].parent {
                            Some(up) if up == p => break true,
                            Some(up) => i = up,
                            None => break false,
                        }
                    }
                };
                let depth = |mut i: usize| {
                    let mut n = 0;
                    while let Some(up) = doc.tree.panels[i].parent {
                        (i, n) = (up, n + 1);
                    }
                    n
                };
                let parent = self.popups.iter().copied().filter(|&p| holds(p)).max_by_key(|&p| depth(p)).or_else(|| self.popups.first().copied()).unwrap_or(0);
                let classes: Vec<String> = doc.tree.attr(d, "menuclass").unwrap_or("DropDownMenu").split_whitespace().map(str::to_owned).collect();
                let class_refs: Vec<&str> = classes.iter().map(String::as_str).collect();
                let menu = doc.tree.create(parent, "DropDownMenu", None, &class_refs, &place);
                doc.tree.panels[menu].attrs.push((MENU_OF.to_owned(), d.to_string()));
                // A long menu scrolls.
                let bar = doc.tree.create(menu, "VerticalScrollBar", None, &[], "");
                doc.tree.create(bar, "Panel", Some("ScrollThumb"), &["ScrollThumb"], "");
                let labels: Vec<usize> = options
                    .iter()
                    .map(|&o| {
                        let id = doc.tree.panels[o].id.clone();
                        let l = doc.tree.create(menu, "Label", id.as_deref(), &[], "");
                        doc.tree.copy_text(o, l);
                        l
                    })
                    .collect();
                self.menus.insert(d, (menu, labels.clone()));
                (menu, labels)
            }
        };
        set_state(doc, d, PanelState::Focus, true);
        // Both the drop-down and its menu (`DropDownMenu.DropDownMenuVisible` shows it).
        doc.tree.set_class(d, "DropDownMenuVisible", true);
        doc.tree.set_class(menu, "DropDownMenuVisible", true);
        doc.touch(menu);
        doc.touch(d);
        self.open = Some(Open { dropdown: d, menu, options: labels });
    }

    fn close_menu(&mut self, doc: &mut Document) {
        if let Some(open) = self.open.take() {
            doc.tree.set_hidden(open.menu, true);
            set_state(doc, open.dropdown, PanelState::Focus, false);
            doc.tree.set_class(open.dropdown, "DropDownMenuVisible", false);
            doc.tree.set_class(open.menu, "DropDownMenuVisible", false);
            doc.touch(open.menu);
            doc.touch(open.dropdown);
        }
    }

    /// Slider `s`'s value at the pointer, set; `None` when it did not change.
    fn slide(&mut self, doc: &mut Document, s: usize) -> Option<f32> {
        let track = doc.tree.panels[s].children.iter().copied().find(|&c| doc.tree.panels[c].id.as_deref() == Some("SliderTrack"))?;
        let t = doc.tree.panels[track].rect;
        if t.w <= 0.0 {
            return None;
        }
        let v = ((self.pointer.0 - t.x) / t.w).clamp(0.0, 1.0);
        doc.tree.set_value(s, v).then(|| {
            doc.touch(s);
            v
        })
    }

    fn drag_thumb(&mut self, doc: &mut Document, owner: usize, thumb: usize, grab: f32) {
        let Some(bar) = doc.tree.panels[thumb].parent else { return };
        let (b, t) = (doc.tree.panels[bar].rect, doc.tree.panels[thumb].rect);
        let room = (doc.tree.panels[owner].content - view_height(&doc.tree, owner)).max(0.0);
        let travel = (b.h - t.h).max(1.0);
        let scroll = ((self.pointer.1 - grab - b.y) / travel * room).clamp(0.0, room);
        if scroll != doc.tree.panels[owner].scroll {
            doc.tree.panels[owner].scroll = scroll;
            doc.touch(owner);
        }
    }
}

/// The attributes of a tooltip's root: the panel it is on, and which of that panel's sides
/// ([`crate::style::Style::tooltip_sides`]) it is tried at.
const TOOLTIP_OF: &str = "tooltip-of";
const TOOLTIP_TRY: &str = "tooltip-try";

fn set_attr(tree: &mut Tree, i: usize, name: &str, value: &str) {
    let attrs = &mut tree.panels[i].attrs;
    match attrs.iter_mut().find(|(n, _)| n == name) {
        Some((_, v)) => value.clone_into(v),
        None => attrs.push((name.to_owned(), value.to_owned())),
    }
}

/// The tooltip panel `p` shows while hovered: the panel it is on and its text.
fn tooltip_of(tree: &Tree, p: usize) -> Option<(usize, String)> {
    if tree.panels[p].kind == "TooltipPanel"
        && let Some(text) = tree.attr(p, "tooltip").filter(|t| !t.is_empty())
    {
        return Some((p, text.to_owned()));
    }
    // `UiToolkitAPI.ShowTextTooltip( 'id', '#text' );`
    let script = tree.attr(p, "onmouseover")?;
    // Each argument quoted (the text may hold commas and parentheses, not its own quote).
    let quoted = |s: &str| -> Option<(String, usize)> {
        let s_trim = s.trim_start();
        let skipped = s.len() - s_trim.len();
        let q = s_trim.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        let end = s_trim[1..].find(q)?;
        Some((s_trim[1..1 + end].to_owned(), skipped + end + 2))
    };
    let after = script.split_once("UiToolkitAPI.ShowTextTooltip(")?.1;
    let (id, used) = quoted(after)?;
    let (text, _) = quoted(after[used..].trim_start().strip_prefix(',')?)?;
    Some((tree.find(0, &id).unwrap_or(p), text))
}

/// The game's text tooltip (client.dll `CUI_Tooltip_Text`, `0x1811BFD10`): a `TooltipText`
/// named `TextTooltip` of `tooltip_base.xml`'s panels, `tooltip_text.xml`'s in its `Contents`,
/// each styled by the sheets its layout includes.
fn tooltip_node() -> Node {
    let panel = |kind: &str, attrs: &[(&str, &str)], children: Vec<Node>| Node { kind: kind.to_owned(), attrs: attrs.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect(), children };
    let base = [TOOLTIP_STYLES[0], TOOLTIP_STYLES[1]].join("|");
    let text = [TOOLTIP_STYLES[0], TOOLTIP_STYLES[2]].join("|");
    let arrow = |id: &str, origin: &str| panel("Panel", &[("id", id), ("arroworigin", origin), ("hittest", "false")], Vec::new());
    let label = panel("Label", &[("id", "TextLabel"), ("html", "true")], Vec::new());
    let contents = panel("TooltipContents", &[("id", "Contents"), ("class", "TextContents"), ("hittest", "false"), (STYLES_ATTR, &text)], vec![label]);
    let row = panel("Panel", &[("class", "TooltipRow"), ("hittest", "false")], vec![arrow("LeftArrow", "0% 50%"), contents, arrow("RightArrow", "100% 50%")]);
    panel(
        "TooltipText",
        &[("id", "TextTooltip"), ("class", "TooltipContainer"), ("hittest", "false"), ("hittestchildren", "false"), (STYLES_ATTR, &base)],
        vec![arrow("TopArrow", "50% 0%"), row, arrow("BottomArrow", "50% 100%")],
    )
}

/// Every showing tooltip put by its panel as client.dll puts one (`sub_18187C040`), a step a
/// call: at the side being tried the tooltip takes that side's classes (its arrow shows, its
/// contents' margin there goes), is laid out, and stays if it fits between the panel and the
/// screen's edge (`width` × `height`), else the next side is tried (none fitting, it goes to the
/// corner). Its body goes along the panel by `tooltip-body-position`, held on the screen; its
/// arrow points at `tooltip-arrow-position`. Whether anything changed (the tree then wants
/// styling and laying out again, and another call).
/// A context menu's attribute (`ContextMenuBase`, which covers the screen): where it was opened
/// (`x,y`, layout units).
pub const CONTEXT_MENU_AT: &str = "context-menu-at";

/// Context menu `menu` opened at `(x, y)` (layout units): its body (`ContextMenuBody`) there
/// until a layout keeps it on the screen ([`fit_context_menus`]), the menu shown.
pub fn open_context_menu(doc: &mut Document, menu: usize, (x, y): (f32, f32)) {
    set_attr(&mut doc.tree, menu, CONTEXT_MENU_AT, &format!("{x},{y}"));
    if let Some(body) = doc.tree.find(menu, "ContextMenuBody") {
        doc.tree.set_style(body, &format!("x: {x}px; y: {y}px;"));
    }
    doc.tree.set_hidden(menu, false);
    doc.touch(menu);
}

/// Each context menu showing, its body where it was opened, moved back onto the screen
/// (`width` × `height`) where it would run off it (`UiToolkitAPI.ShowCustomLayoutContextMenu…`'s
/// placement by the cursor [INFERENCE: kept on the screen by sliding, not flipping]). Whether
/// one moved (the tree then wants laying out again).
pub(crate) fn fit_context_menus(tree: &mut Tree, width: f32, height: f32) -> bool {
    let mut changed = false;
    for root in 0..tree.panels.len() {
        if tree.panels[root].kind != "ContextMenuBase" || tree.panels[root].hidden {
            continue;
        }
        let at = tree.attr(root, CONTEXT_MENU_AT).and_then(|v| v.split_once(',')).and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?)));
        let (Some((x, y)), Some(body)) = (at, tree.find(root, "ContextMenuBody")) else { continue };
        let r = tree.panels[body].rect;
        let (x, y) = (x.min(width - r.w).max(0.0), y.min(height - r.h).max(0.0));
        changed |= tree.set_style(body, &format!("x: {x}px; y: {y}px;"));
    }
    changed
}

pub(crate) fn fit_tooltips(tree: &mut Tree, width: f32, height: f32) -> bool {
    let mut changed = false;
    for root in 0..tree.panels.len() {
        let Some(target) = tree.attr(root, TOOLTIP_OF).and_then(|v| v.parse::<usize>().ok()).filter(|&t| t < tree.panels.len()) else { continue };
        if !tree.panels[root].classes.iter().any(|c| c == "TooltipVisible") {
            continue;
        }
        let tried = tree.attr(root, TOOLTIP_TRY).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
        let side = tree.panels[target].style.tooltip_sides().get(tried).copied().unwrap_or(0);
        // The side's classes: where it is, and the arrow on the tooltip's side towards the panel.
        let mut restyled = false;
        for (k, (place, arrow)) in [("TooltipPositionLeft", "RightArrowVisible"), ("TooltipPositionTop", "BottomArrowVisible"), ("TooltipPositionRight", "LeftArrowVisible"), ("TooltipPositionBottom", "TopArrowVisible")].into_iter().enumerate() {
            let on = usize::from(side) == k + 1;
            restyled |= tree.set_class(root, place, on);
            restyled |= tree.set_class(root, arrow, on);
        }
        if restyled {
            changed = true;
            continue;
        }
        let part = |id: &str| tree.find(root, id);
        let placed = part("Contents").and_then(|contents| {
            let arrow = part(["RightArrow", "BottomArrow", "LeftArrow", "TopArrow"].get(usize::from(side).wrapping_sub(1))?);
            place_tooltip(tree, root, contents, arrow, tree.panels[target].rect, side, (width, height))
        });
        let moves: Vec<(usize, (f32, f32))> = match placed {
            Some(Placed { root: at, contents: (contents, by), arrow }) => [(root, at), (contents, by)].into_iter().chain(arrow).collect(),
            // It does not fit at this side: the next; at none, the corner.
            None if tried < 4 => {
                set_attr(tree, root, TOOLTIP_TRY, &(tried + 1).to_string());
                changed = true;
                continue;
            }
            None => vec![(root, (0.0, 0.0))],
        };
        for (panel, (x, y)) in moves {
            changed |= tree.set_style(panel, &format!("transform: translate3d( {}px, {}px, 0px );", x.trunc(), y.trunc()));
        }
    }
    changed
}

/// Where a tooltip's parts go: how far each is moved from where the layout puts it.
struct Placed {
    root: (f32, f32),
    contents: (usize, (f32, f32)),
    arrow: Option<(usize, (f32, f32))>,
}

/// Tooltip `root` (laid out with `side`'s classes) at `side` of the panel at `t`, or `None`
/// where it does not fit there — client.dll `sub_18187C040`'s arithmetic.
fn place_tooltip(tree: &Tree, root: usize, contents: usize, arrow: Option<usize>, t: Rect, side: u8, screen: (f32, f32)) -> Option<Placed> {
    let target = &tree.panels[tree.attr(root, TOOLTIP_OF)?.parse::<usize>().ok()?].style;
    let rect = |i: usize| tree.panels[i].rect;
    // Margins: top, right, bottom, left.
    let margins = |i: usize| {
        let parent = tree.panels[i].parent.map_or(Rect::default(), rect);
        tree.panels[i].style.margins(parent.w, parent.h)
    };
    let [mt, mr, mb, ml] = margins(root);
    let (w, h) = (ml + rect(root).w + mr, mt + rect(root).h + mb);
    // The body is the contents' own panel where it has one.
    let body = tree.find(contents, "ContentsBody").unwrap_or(contents);
    let (cw, ch) = (rect(body).w, rect(body).h);
    let [ct, _, _, cl] = margins(body);
    let across = side == 2 || side == 4;
    // Where the tooltip must be for its arrow's point (`arroworigin`) to meet the panel's, and
    // how much room the arrow takes.
    let pointing = arrow.map(|a| {
        let (r, [at, ar, ab, al]) = (rect(a), margins(a));
        let origin = tree.attr(a, "arroworigin").and_then(|v| {
            let (x, rest) = crate::style::ui_length(v)?;
            Some([x, crate::style::ui_length(rest)?.0])
        });
        let [ox, oy] = origin.unwrap_or([Len::Percent(50.0); 2]);
        if across { (target.tooltip_arrow[0].of(t.w) + t.x - (ox.of(r.w) + al), al + r.w + ar) } else { (target.tooltip_arrow[1].of(t.h) + t.y - (oy.of(r.h) + at), at + r.h + ab) }
    });
    // The range the body's place is taken from, along the panel; fixed the other way.
    let ((mut x0, mut x1), (mut y0, mut y1)) = match side {
        1 => ((t.x - w, t.x - w), (t.y - ct, t.y + t.h - ct - ch)),
        3 => ((t.x + t.w, t.x + t.w), (t.y - ct, t.y + t.h - ct - ch)),
        2 => ((t.x - cl, t.x + t.w - cl - cw), (t.y - h, t.y - h)),
        4 => ((t.x - cl, t.x + t.w - cl - cw), (t.y + t.h, t.y + t.h)),
        _ => return None,
    };
    if let Some((at, room)) = pointing.filter(|p| p.1 > 0.0) {
        if across {
            (x0, x1) = (x0.min(at), x1.max(at + room - cl - cw));
        } else {
            (y0, y1) = (y0.min(at), y1.max(at + room - ct - ch));
        }
    }
    // It fits where the room at that side (none measured: all) holds it.
    let room = match side {
        1 => t.x,
        3 => screen.0 - x0,
        2 => t.y,
        _ => screen.1 - y0,
    };
    if room >= 0.0 && (if across { h } else { w }) > room {
        return None;
    }
    // Along the panel by `tooltip-body-position` (a range that runs backwards counts from its
    // other end), held on the screen.
    let along = |a: f32, b: f32, at: Len| {
        let (a, b, at) = match (a > b, at) {
            (true, Len::Percent(p)) => (b, a, Len::Percent(100.0 - p)),
            (true, at) => (b, a, at),
            (false, at) => (a, b, at),
        };
        a + match at {
            Len::Percent(p) => (b - a) * p / 100.0,
            Len::Px(px) => px,
        }
    };
    let x = along(x0, x1, target.tooltip_body[0]).max(0.0).min(screen.0 - w);
    let y = along(y0, y1, target.tooltip_body[1]).max(0.0).min(screen.1 - h);
    // The arrow keeps pointing: the tooltip goes no further than it, the contents moved back
    // to their place.
    let (fx, fy, arrow_by) = match (arrow, pointing) {
        (Some(a), Some((at, _))) if across => (x.min(at), y, Some((a, (at - x.min(at), 0.0)))),
        (Some(a), Some((at, _))) => (x, y.min(at), Some((a, (0.0, at - y.min(at))))),
        _ => (x, y, None),
    };
    // From where the layout has its margin box.
    let laid = (rect(root).x - ml, rect(root).y - mt);
    Some(Placed { root: (fx - laid.0, fy - laid.1), contents: (contents, (x - fx, y - fy)), arrow: arrow_by })
}

/// The attribute naming the drop-down a menu opened from.
const MENU_OF: &str = "dropdownmenu-of";
/// The menu's least height, and the screen's edge it keeps off.
const MENU_MIN_HEIGHT: f32 = 120.0;
const MENU_MARGIN: f32 = 16.0;

/// The place of the menu of a drop-down at `r`, as tall as `height` laid out, on a layout
/// `screen_h` units high: under it when it fits there or there is no more room above, else
/// above it, held to the room; with no height yet, under it with room for the most it can take.
fn menu_style(r: Rect, height: Option<f32>, screen_h: f32) -> String {
    let below = screen_h - (r.y + r.h) - MENU_MARGIN;
    let above = r.y - MENU_MARGIN;
    let (y, room) = match height {
        None => (r.y + r.h, below.max(above)),
        Some(h) if h <= below || below >= above => (r.y + r.h, below),
        Some(h) => (r.y - h.min(above), above),
    };
    format!("x: {}px; y: {}px; min-width: {}px; max-height: {}px; flow-children: down; overflow: squish scroll;", r.x, y, r.w, room.max(MENU_MIN_HEIGHT))
}

/// Every open drop-down menu put where it fits by its laid-out height on a layout `screen_h`
/// units high ([`menu_style`]); whether one moved (the tree then wants styling and laying out
/// again).
pub(crate) fn fit_drop_down_menus(tree: &mut Tree, screen_h: f32) -> bool {
    let mut moved = false;
    for m in 0..tree.panels.len() {
        if tree.panels[m].kind != "DropDownMenu" || tree.panels[m].hidden {
            continue;
        }
        let Some(d) = tree.attr(m, MENU_OF).and_then(|v| v.parse::<usize>().ok()).filter(|&d| d < tree.panels.len()) else { continue };
        let style = menu_style(tree.panels[d].rect, Some(tree.panels[m].rect.h), screen_h);
        moved |= tree.set_style(m, &style);
    }
    moved
}

/// The wheel turned `notches` (up positive) over scrolling panel `owner`: it scrolls by
/// [`WHEEL_STEP`] a notch within its content; whether it moved.
pub fn scroll(tree: &mut Tree, owner: usize, notches: f32) -> bool {
    let room = (tree.panels[owner].content - view_height(tree, owner)).max(0.0);
    let p = &mut tree.panels[owner];
    let to = (p.scroll - notches * WHEEL_STEP).clamp(0.0, room);
    let moved = to != p.scroll;
    p.scroll = to;
    moved
}

/// How much of scrolling panel `i`'s content box shows ([`crate::flow::scroll_view`]).
fn view_height(tree: &Tree, i: usize) -> f32 {
    let p = &tree.panels[i];
    let b = p.style.border_widths();
    let top = p.rect.y + p.style.padding[0] + b[0];
    crate::flow::scroll_view(tree, top, (p.rect.h - p.style.padding[0] - p.style.padding[2] - b[0] - b[2]).max(0.0))
}

/// A state changes the panel's style (and its children's) at the next drawing, which draws
/// what that changes.
fn set_state(doc: &mut Document, i: usize, state: PanelState, on: bool) {
    if doc.tree.set_state(i, state, on) {
        doc.dirty = true;
    }
}

/// Sets a text entry's text and caret; `HasInput` while it has text.
fn set_entry(doc: &mut Document, e: usize, text: String, caret: usize) {
    let has = !text.is_empty();
    doc.tree.set_literal(e, &text);
    doc.tree.panels[e].caret = Some(caret.min(text.len()));
    doc.tree.set_class(e, "HasInput", has);
    doc.touch(e);
}

/// Drop-down `d` shows option `k` (its options are its children after the label it shows the
/// choice in); whether that changed it.
/// The sounds panel `p`'s `event` script plays (`$.DispatchEvent( 'CSGOPlaySoundEffect',
/// 'mainmenu_press_home', 'MOUSE' )`), queued in order.
fn script_sounds(doc: &mut Document, p: usize, event: &str) {
    let Some(script) = doc.tree.attr(p, event) else { return };
    let sounds = sounds_in(script);
    doc.tree.sounds.extend(sounds);
}

/// The sound named after each `PlaySoundEffect` in `script`.
pub fn sounds_in(script: &str) -> Vec<String> {
    script
        .match_indices("PlaySoundEffect")
        .filter_map(|(at, word)| {
            // The name is the next quoted text: past the separators, up to the quote it opens with.
            let after = &script[at + word.len()..];
            let name = after.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | ',' | '('));
            let open = after[..after.len() - name.len()].chars().rev().find(|c| matches!(c, '\'' | '"'))?;
            let name = name.split(open).next()?;
            (!name.is_empty()).then(|| name.to_owned())
        })
        .collect()
}

pub fn choose(doc: &mut Document, d: usize, k: usize) -> bool {
    let tree = &mut doc.tree;
    let options = options(tree, d);
    let (Some(&option), Some(label)) = (options.get(k), tree.panels[d].children.iter().copied().find(|&c| tree.panels[c].id.as_deref() == Some(DROPDOWN_LABEL))) else { return false };
    if tree.panels[d].value as usize == k && tree.panels[label].text == tree.panels[option].text {
        return false;
    }
    tree.panels[d].value = k as f32;
    tree.copy_text(option, label);
    doc.touch(d);
    true
}

/// Drop-down `d`'s options: its children after the label it shows the choice in, but those code
/// emptied (an empty text) for a shorter list.
pub fn options(tree: &Tree, d: usize) -> Vec<usize> {
    tree.panels[d].children.iter().copied().filter(|&c| tree.panels[c].id.as_deref() != Some(DROPDOWN_LABEL) && tree.panels[c].text.as_deref() != Some("")).collect()
}

/// Panel `p` enabled (`.enabled`) or `:disabled`.
pub fn set_enabled(doc: &mut Document, p: usize, on: bool) {
    set_state(doc, p, PanelState::Disabled, !on);
}

/// Puts panel `p` (a toggle) in or out of `:selected`.
pub fn set_selected(doc: &mut Document, p: usize, on: bool) {
    set_state(doc, p, PanelState::Selected, on);
}

/// Selects radio button `r` and unselects the others of its `group` in the document.
pub fn select_radio(doc: &mut Document, r: usize) {
    let group = doc.tree.attr(r, "group").map(str::to_owned);
    let others: Vec<usize> = (0..doc.tree.panels.len()).filter(|&i| i != r && doc.tree.panels[i].kind == "RadioButton" && doc.tree.attr(i, "group").map(str::to_owned) == group).collect();
    for o in others {
        set_state(doc, o, PanelState::Selected, false);
    }
    set_state(doc, r, PanelState::Selected, true);
}

/// Whether panel `p` takes clicks itself.
fn activatable(p: &crate::tree::Panel) -> bool {
    matches!(p.kind.as_str(), "Button" | "TextButton" | "ToggleButton" | "RadioButton" | "DropDown") || p.attrs.iter().any(|(n, _)| n == "onactivate")
}

/// Whether panel `i` and those above it are enabled.
fn enabled(tree: &Tree, i: usize) -> bool {
    let mut at = Some(i);
    while let Some(p) = at {
        if tree.has_state(p, PanelState::Disabled) || tree.attr(p, "disabled") == Some("true") {
            return false;
        }
        at = tree.panels[p].parent;
    }
    true
}

/// The nearest of panel `i` and those above it that `test` takes.
fn up_to(tree: &Tree, i: usize, test: impl Fn(&crate::tree::Panel) -> bool) -> Option<usize> {
    let mut at = Some(i);
    while let Some(p) = at {
        if test(&tree.panels[p]) {
            return Some(p);
        }
        at = tree.panels[p].parent;
    }
    None
}

/// Whether `a` is `i` or above it.
fn ancestor_or_self(tree: &Tree, i: usize, a: usize) -> bool {
    let mut at = Some(i);
    while let Some(p) = at {
        if p == a {
            return true;
        }
        at = tree.panels[p].parent;
    }
    false
}

/// The topmost panel under `at` in panel `i`'s subtree, its transforms (`parent`'s and its own)
/// applied as they are drawn, seen through `clip` (what clipping panels above leave of the
/// screen).
fn hit(tree: &Tree, i: usize, at: (f32, f32), clip: Rect, parent: Transform) -> Option<usize> {
    let p = &tree.panels[i];
    let s = &p.style;
    if !s.visible || s.opacity <= 0.0 || p.hidden {
        return None;
    }
    let r = p.rect;
    let abs = crate::paint::panel_transform(parent, s, r);
    // The pointer in the panel's own units, before its transforms.
    let local = abs.invert().map(|inv| {
        let mut q = [Point::from_xy(at.0, at.1)];
        inv.map_points(&mut q);
        (q[0].x, q[0].y)
    });
    let within = |r: Rect, q: (f32, f32)| q.0 >= r.x && q.0 < r.x + r.w && q.1 >= r.y && q.1 < r.y + r.h;
    let inner = if let Some(cut) = s.cut(r) {
        let mut corners = [(cut.x, cut.y), (cut.x + cut.w, cut.y), (cut.x, cut.y + cut.h), (cut.x + cut.w, cut.y + cut.h)].map(|(x, y)| Point::from_xy(x, y));
        abs.map_points(&mut corners);
        let (x0, y0) = corners.iter().fold((f32::MAX, f32::MAX), |(x, y), c| (x.min(c.x), y.min(c.y)));
        let (x1, y1) = corners.iter().fold((f32::MIN, f32::MIN), |(x, y), c| (x.max(c.x), y.max(c.y)));
        intersect(clip, Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
    } else {
        clip
    };
    if tree.attr(i, "hittestchildren") != Some("false") {
        let mut children = p.children.clone();
        children.sort_by(|a, b| tree.panels[*a].style.z_index.total_cmp(&tree.panels[*b].style.z_index));
        for &c in children.iter().rev() {
            if let Some(h) = hit(tree, c, at, inner, abs) {
                return Some(h);
            }
        }
    }
    (tree.attr(i, "hittest") != Some("false") && local.is_some_and(|q| within(r, q)) && within(clip, at)).then_some(i)
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = ((a.x + a.w).min(b.x + b.w), (a.y + a.h).min(b.y + b.h));
    Rect { x: x0, y: y0, w: (x1 - x0).max(0.0), h: (y1 - y0).max(0.0) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{Measure, layout};
    use crate::layout::Node;

    struct Fixed;
    impl Measure for Fixed {
        fn text(&mut self, _: &Tree, _: usize, _: Option<f32>) -> (f32, f32) {
            (30.0, 10.0)
        }
        fn image(&mut self, _: &Tree, _: usize) -> Option<(f32, f32)> {
            None
        }
        fn caret(&mut self, _: &Tree, _: usize, at: usize) -> f32 {
            at as f32 * 8.0
        }
    }

    fn node(kind: &str, attrs: &[(&str, &str)], children: Vec<Node>) -> Node {
        Node { kind: kind.into(), attrs: attrs.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(), children }
    }

    /// `root` styled by `css`, laid out on a 1080-unit-tall screen of 1920 pixels' width.
    fn doc(css: &str, root: Node) -> (Document, Ui) {
        let sheet = crate::css::parse(css, &mut Default::default());
        let tree = Tree::new(&root, &[sheet], Default::default());
        let mut d = Document::new(tree, vec![Some(0)]);
        relayout(&mut d);
        let mut ui = Ui::new();
        ui.set_screen((1920, 1080));
        (d, ui)
    }

    fn relayout(d: &mut Document) {
        d.tree.restyle(0.0);
        d.tree.animate(0.0);
        layout(&mut d.tree, &mut Fixed, 1920.0, 1080.0);
    }

    fn find(d: &Document, id: &str) -> usize {
        d.tree.find(0, id).unwrap()
    }

    const CSS: &str = ".screen { width: 100%; height: 100%; } Button { width: 50px; height: 20px; } RadioButton, ToggleButton { width: 50px; height: 20px; }";

    #[test]
    fn a_click_hovers_up_the_tree_and_activates_only_when_let_go_over_the_button() {
        let root = node("Panel", &[("class", "screen")], vec![node("Button", &[("id", "b"), ("style", "x: 10px; y: 10px;")], vec![node("Label", &[("id", "l"), ("text", "OK")], vec![])])]);
        let (mut d, mut ui) = doc(CSS, root);
        let (b, l) = (find(&d, "b"), find(&d, "l"));
        ui.pointer_move(&mut d, 20.0, 15.0);
        assert!(d.tree.has_state(l, PanelState::Hover) && d.tree.has_state(b, PanelState::Hover) && d.tree.has_state(0, PanelState::Hover));
        assert!(ui.pointer_button(&mut d, true).is_empty());
        assert!(d.tree.has_state(b, PanelState::Active));
        assert_eq!(ui.pointer_button(&mut d, false), [Event::Activated(b)]);
        assert!(!d.tree.has_state(b, PanelState::Active));
        // Pressed, then let go off it: nothing.
        ui.pointer_button(&mut d, true);
        ui.pointer_move(&mut d, 500.0, 500.0);
        assert!(!d.tree.has_state(b, PanelState::Hover));
        assert!(ui.pointer_button(&mut d, false).is_empty());
    }

    #[test]
    fn a_tooltip_goes_at_the_first_side_of_its_panel_it_fits_at_its_arrow_on_the_panel() {
        use crate::style::Op;
        // A 100 × 30 body with 5 of margin, none on the side its 10 × 8 arrow shows at.
        let css = "#Root, #Tips { width: 100%; height: 100%; }\
                   #Target { x: 500px; width: 200px; height: 40px; tooltip-position: bottom; tooltip-body-position: 0% 0%; }\
                   .TooltipContainer { flow-children: down; } #Contents { width: 100px; height: 30px; margin: 5px; }\
                   #TopArrow, #BottomArrow { width: 10px; height: 8px; visibility: collapse; }\
                   .TopArrowVisible #TopArrow, .BottomArrowVisible #BottomArrow { visibility: visible; }\
                   .TopArrowVisible #Contents { margin-top: 0px; } .BottomArrowVisible #Contents { margin-bottom: 0px; }";
        let shown = |y: f32| {
            let target = node("TooltipPanel", &[("id", "Target"), ("tooltip", "#tip"), ("style", &format!("y: {y}px;"))], vec![]);
            let root = node("Panel", &[("id", "Root")], vec![target, node("CSGOTooltipManager", &[("id", "Tips"), ("hittest", "false")], vec![])]);
            let sheet = crate::css::StyleSheet { name: TOOLTIP_STYLES[1].to_owned(), ..crate::css::parse(css, &mut Default::default()) };
            let mut d = Document::new(Tree::new(&root, &[sheet], Default::default()), vec![Some(0)]);
            relayout(&mut d);
            let mut ui = Ui::new();
            ui.set_screen((1920, 1080));
            ui.set_tooltips(find(&d, "Tips"));
            ui.pointer_move(&mut d, 600.0, y + 20.0);
            relayout(&mut d);
            let mut passes = 0;
            while fit_tooltips(&mut d.tree, 1920.0, 1080.0) {
                relayout(&mut d);
                passes += 1;
                assert!(passes < 12, "it settles");
            }
            let moved = |id: &str| match d.tree.panels[find(&d, id)].style.transform.as_slice() {
                [Op::Translate(x, y)] => (x.of(0.0), y.of(0.0)),
                _ => (0.0, 0.0),
            };
            let root = find(&d, "TextTooltip");
            (d.tree.panels[root].classes.clone(), moved("TextTooltip"), moved("TopArrow"), moved("BottomArrow"), d.tree.panels[find(&d, "TextLabel")].text.clone())
        };
        // Under the panel: its body's left edge on the panel's (5 of margin), its arrow's
        // middle under the panel's (600).
        let (classes, tip, arrow, _, text) = shown(300.0);
        assert!(classes.iter().any(|c| c == "TooltipPositionBottom") && classes.iter().any(|c| c == "TopArrowVisible") && classes.iter().any(|c| c == "TooltipVisible"));
        assert_eq!((tip, arrow, text.as_deref()), ((495.0, 340.0), (100.0, 0.0), Some("#tip")));
        // No room under it (10 units for 43): above, the side across.
        let (classes, tip, _, arrow, _) = shown(1030.0);
        assert!(classes.iter().any(|c| c == "TooltipPositionTop") && classes.iter().any(|c| c == "BottomArrowVisible") && !classes.iter().any(|c| c == "TopArrowVisible"));
        assert_eq!((tip, arrow), ((495.0, 987.0), (100.0, 0.0)));
    }

    #[test]
    fn a_tooltip_shows_while_its_panel_is_hovered_a_scripts_on_the_panel_it_names() {
        let script = "UiToolkitAPI.ShowTextTooltip( 'Named', '#tooltip_navbar_settings' );";
        let root = node(
            "Panel",
            &[("class", "screen")],
            vec![node("Button", &[("id", "b"), ("style", "x: 10px; y: 10px;"), ("onmouseover", script)], vec![]), node("Panel", &[("id", "Named")], vec![]), node("CSGOTooltipManager", &[("id", "Tips"), ("hittest", "false")], vec![])],
        );
        let (mut d, mut ui) = doc(CSS, root);
        ui.set_tooltips(find(&d, "Tips"));
        ui.pointer_move(&mut d, 20.0, 15.0);
        let tip = find(&d, "TextTooltip");
        let visible = |d: &Document| d.tree.panels[tip].classes.iter().any(|c| c == "TooltipVisible");
        assert!(visible(&d));
        assert_eq!(d.tree.attr(tip, TOOLTIP_OF), Some(find(&d, "Named").to_string().as_str()));
        ui.pointer_move(&mut d, 500.0, 500.0);
        assert!(!visible(&d));
    }

    #[test]
    fn a_rule_sounds_as_it_comes_its_out_sound_as_it_goes_and_a_script_sounds_on_activation() {
        let css = ".screen { width: 100%; height: 100%; } Button { width: 50px; height: 20px; }\
                   Button:hover { sound: \"UIPanorama.generic_button_rollover\"; }\
                   Button:active { sound: \"UIPanorama.submenu_select\"; sound-out: \"release\"; }\
                   .screen { sound: \"never\"; }";
        let script = "Go(); $.DispatchEvent( 'CSGOPlaySoundEffect', 'mainmenu_press_home', 'MOUSE' );";
        let root = node("Panel", &[("class", "screen")], vec![node("Button", &[("id", "b"), ("style", "x: 10px; y: 10px;"), ("onactivate", script)], vec![])]);
        let (mut d, mut ui) = doc(css, root);
        assert!(d.tree.sounds.is_empty(), "styling the new panels plays nothing");
        ui.pointer_move(&mut d, 20.0, 15.0);
        d.tree.restyle(0.0);
        ui.pointer_button(&mut d, true);
        d.tree.restyle(0.0);
        ui.pointer_button(&mut d, false);
        d.tree.restyle(0.0);
        // Still hovered: the rollover rule never went, so it does not sound again.
        assert_eq!(d.tree.sounds, ["UIPanorama.generic_button_rollover", "UIPanorama.submenu_select", "mainmenu_press_home", "release"]);
        assert_eq!(sounds_in("$.PlaySoundEffect(\"a.b\"); x('PlaySoundEffect', 'c')"), ["a.b", "c"]);
    }

    #[test]
    fn a_moved_panel_is_hit_where_it_is_drawn() {
        let root = node("Panel", &[("class", "screen")], vec![node("Button", &[("id", "b"), ("style", "x: 100px; transform: translateX( -90px );")], vec![])]);
        let (mut d, mut ui) = doc(CSS, root);
        let b = find(&d, "b");
        ui.pointer_move(&mut d, 105.0, 5.0);
        assert!(!d.tree.has_state(b, PanelState::Hover), "where its box is, not where it is drawn");
        ui.pointer_move(&mut d, 15.0, 5.0);
        assert!(d.tree.has_state(b, PanelState::Hover));
    }

    #[test]
    fn radio_buttons_of_a_group_take_turns_and_a_toggle_switches() {
        let root = node(
            "Panel",
            &[("class", "screen")],
            vec![
                node("RadioButton", &[("id", "a"), ("group", "g"), ("style", "x: 0px;")], vec![]),
                node("RadioButton", &[("id", "b"), ("group", "g"), ("style", "x: 100px;")], vec![]),
                node("RadioButton", &[("id", "c"), ("group", "other"), ("style", "x: 200px;")], vec![]),
                node("ToggleButton", &[("id", "t"), ("style", "x: 300px;")], vec![]),
            ],
        );
        let (mut d, mut ui) = doc(CSS, root);
        let (a, b, c, t) = (find(&d, "a"), find(&d, "b"), find(&d, "c"), find(&d, "t"));
        // The toggle and the radio buttons made their boxes.
        assert!(d.tree.panels[t].children.iter().any(|&k| d.tree.panels[k].classes.iter().any(|x| x == "TickBox")));
        let click = |ui: &mut Ui, d: &mut Document, x: f32| {
            ui.pointer_move(d, x, 5.0);
            ui.pointer_button(d, true);
            ui.pointer_button(d, false)
        };
        for (x, p) in [(5.0, a), (205.0, c)] {
            assert_eq!(click(&mut ui, &mut d, x), [Event::Toggled(p, true)]);
        }
        assert_eq!(click(&mut ui, &mut d, 105.0), [Event::Toggled(b, true)]);
        let selected = |d: &Document, p| d.tree.has_state(p, PanelState::Selected);
        assert!(!selected(&d, a) && selected(&d, b) && selected(&d, c), "another group stays");
        assert!(click(&mut ui, &mut d, 105.0).is_empty(), "already chosen");
        assert_eq!(click(&mut ui, &mut d, 305.0), [Event::Toggled(t, true)]);
        assert_eq!(click(&mut ui, &mut d, 305.0), [Event::Toggled(t, false)]);
    }

    #[test]
    fn a_slider_follows_the_held_pointer_along_its_track() {
        let css = ".screen { width: 100%; height: 100%; } Slider { width: 200px; height: 20px; x: 100px; } #SliderTrack { width: 100%; height: 8px; vertical-align: center; } #SliderThumb { width: 10px; height: 12px; }";
        let root = node("Panel", &[("class", "screen")], vec![node("Slider", &[("id", "s")], vec![])]);
        let (mut d, mut ui) = doc(css, root);
        let s = find(&d, "s");
        ui.pointer_move(&mut d, 150.0, 10.0);
        assert_eq!(ui.pointer_button(&mut d, true), [Event::Slid(s, 0.25)]);
        assert_eq!(ui.pointer_move(&mut d, 250.0, 300.0), [Event::Slid(s, 0.75)], "held: followed off the slider too");
        assert_eq!(ui.pointer_button(&mut d, false), [Event::SlideEnded(s, 0.75)]);
        relayout(&mut d);
        let part = |id: &str| d.tree.panels[d.tree.find(s, id).unwrap()].rect;
        assert_eq!((part("SliderTrackProgress").x, part("SliderTrackProgress").w), (100.0, 150.0));
        assert_eq!(part("SliderThumb").x, 245.0, "centred on the value");
    }

    #[test]
    fn what_is_held_as_the_document_goes_is_let_go_and_a_button_pressed_does_nothing() {
        let css = ".screen { width: 100%; height: 100%; } Slider { width: 200px; height: 20px; x: 100px; } #SliderTrack { width: 100%; height: 8px; } #SliderThumb { width: 10px; height: 12px; } Button { width: 50px; height: 20px; y: 100px; }";
        let root = node("Panel", &[("class", "screen")], vec![node("Slider", &[("id", "s")], vec![]), node("Button", &[("id", "b")], vec![])]);
        let (mut d, mut ui) = doc(css, root);
        let (s, b) = (find(&d, "s"), find(&d, "b"));
        ui.pointer_move(&mut d, 150.0, 10.0);
        ui.pointer_button(&mut d, true);
        assert_eq!(ui.let_go(&mut d), Some(Event::SlideEnded(s, 0.25)));
        assert!(ui.pointer_move(&mut d, 250.0, 10.0).is_empty(), "it follows the pointer no more");
        assert!(ui.pointer_button(&mut d, false).is_empty());
        ui.pointer_move(&mut d, 10.0, 110.0);
        ui.pointer_button(&mut d, true);
        assert!(d.tree.has_state(b, PanelState::Active));
        assert_eq!(ui.let_go(&mut d), None);
        assert!(!d.tree.has_state(b, PanelState::Active));
        assert!(ui.pointer_button(&mut d, false).is_empty(), "the next release is no click on it");
    }

    #[test]
    fn a_text_entry_takes_the_keyboard_on_a_click_and_numbers_only_when_numeric() {
        let css = ".screen { width: 100%; height: 100%; } TextEntry { width: 100px; height: 20px; }";
        let root = node("Panel", &[("class", "screen")], vec![node("TextEntry", &[("id", "e"), ("textmode", "numeric"), ("maxchars", "3"), ("placeholder", "seed")], vec![])]);
        let (mut d, mut ui) = doc(css, root);
        let e = find(&d, "e");
        assert!(d.tree.find(e, "PlaceholderText").is_some());
        assert!(ui.text(&mut d, "1").is_empty(), "not focused");
        ui.pointer_move(&mut d, 10.0, 10.0);
        ui.pointer_button(&mut d, true);
        ui.pointer_button(&mut d, false);
        assert_eq!(ui.focus(), Some(e));
        assert!(d.tree.has_state(e, PanelState::Focus));
        assert_eq!(ui.text(&mut d, "4a25"), [Event::Typed(e)]);
        assert_eq!(d.tree.panels[e].text.as_deref(), Some("425"), "digits, three at most");
        assert!(d.tree.panels[e].classes.iter().any(|c| c == "HasInput"));
        ui.key(&mut d, Key::Left);
        assert_eq!(ui.key(&mut d, Key::Backspace).1, [Event::Typed(e)]);
        assert_eq!(d.tree.panels[e].text.as_deref(), Some("45"));
        relayout(&mut d);
        let caret = d.tree.panels[d.tree.find(e, crate::tree::CARET).unwrap()].rect;
        assert_eq!(caret.x, 8.0, "after the first character");
        assert_eq!(ui.text(&mut d, ","), [Event::Typed(e)]);
        assert_eq!(d.tree.panels[e].text.as_deref(), Some("4.5"), "a decimal comma is a point");
        assert_eq!(ui.key(&mut d, Key::Enter).1, [Event::Submitted(e)]);
        assert_eq!(ui.focus(), None);
        assert!(!ui.key(&mut d, Key::Backspace).0, "nothing focused takes keys");
    }

    #[test]
    fn the_wheel_scrolls_within_the_content_and_the_thumb_shows_where() {
        let css = ".screen { width: 100%; height: 100%; } .list { width: 100px; height: 200px; flow-children: down; overflow: squish scroll; } .row { width: 100%; height: 100px; } VerticalScrollBar { width: 6px; height: 100%; horizontal-align: right; } .ScrollThumb { width: 6px; min-height: 32px; }";
        let mut children = vec![node("VerticalScrollBar", &[], vec![node("Panel", &[("class", "ScrollThumb")], vec![])])];
        children.extend((0..5).map(|_| node("Panel", &[("class", "row")], vec![])));
        let root = node("Panel", &[("class", "screen")], vec![node("Panel", &[("id", "list"), ("class", "list")], children)]);
        let (mut d, mut ui) = doc(css, root);
        let list = find(&d, "list");
        assert_eq!(d.tree.panels[list].content, 500.0);
        ui.pointer_move(&mut d, 50.0, 50.0);
        ui.wheel(&mut d, -1.0);
        assert_eq!(d.tree.panels[list].scroll, 100.0);
        ui.wheel(&mut d, -10.0);
        assert_eq!(d.tree.panels[list].scroll, 300.0, "no further than the end");
        relayout(&mut d);
        let first = d.tree.panels[list].children[1];
        assert_eq!(d.tree.panels[first].rect.y, -300.0, "the content moved up");
        let bar = d.tree.panels[list].children[0];
        let thumb = d.tree.panels[d.tree.panels[bar].children[0]].rect;
        // 200 of 500 shown: 80 tall, at the end of its 200-unit track.
        assert_eq!((thumb.y, thumb.h), (120.0, 80.0));
    }

    #[test]
    fn a_drop_down_opens_its_menu_and_a_click_on_an_option_picks_it() {
        let css = ".screen { width: 100%; height: 100%; } DropDown { width: 100px; height: 20px; } DropDownMenu { flow-children: down; } DropDownMenu Label { width: 100px; height: 20px; }";
        let root = node("Panel", &[("class", "screen")], vec![node("DropDown", &[("id", "d")], vec![node("Label", &[("id", "o0"), ("text", "One")], vec![]), node("Label", &[("id", "o1"), ("text", "Two")], vec![])])]);
        let (mut d, mut ui) = doc(css, root);
        let dd = find(&d, "d");
        let shown = d.tree.panels[dd].children[0];
        assert_eq!(d.tree.panels[shown].text.as_deref(), Some("One"));
        ui.pointer_move(&mut d, 10.0, 10.0);
        ui.pointer_button(&mut d, true);
        assert!(ui.pointer_button(&mut d, false).is_empty());
        assert!(ui.menu_open());
        relayout(&mut d);
        // The menu's second option, under the drop-down: 20..40, then 40..60.
        ui.pointer_move(&mut d, 10.0, 50.0);
        assert_eq!(ui.pointer_button(&mut d, true), [Event::Chose(dd, 1)]);
        assert!(!ui.menu_open());
        assert_eq!(d.tree.panels[shown].text.as_deref(), Some("Two"));
    }

    #[test]
    fn a_drop_down_near_the_bottom_opens_its_menu_above_it_and_one_with_room_under_it() {
        let css = ".screen { width: 100%; height: 100%; } DropDown { width: 100px; height: 20px; } DropDownMenu { flow-children: down; } DropDownMenu Label { width: 100px; height: 40px; }";
        let options = || (0..4).map(|k| node("Label", &[("text", &format!("{k}"))], vec![])).collect();
        let root = node(
            "Panel",
            &[("class", "screen")],
            vec![node("DropDown", &[("id", "low"), ("style", "y: 1000px;")], options()), node("DropDown", &[("id", "high"), ("style", "x: 200px; y: 100px;")], options())],
        );
        let (mut d, mut ui) = doc(css, root);
        let open = |d: &mut Document, ui: &mut Ui, x: f32, y: f32| {
            ui.pointer_move(d, x, y);
            ui.pointer_button(d, true);
            ui.pointer_button(d, false);
            relayout(d);
            if fit_drop_down_menus(&mut d.tree, REFERENCE_HEIGHT) {
                relayout(d);
            }
            assert!(!fit_drop_down_menus(&mut d.tree, REFERENCE_HEIGHT), "placed once");
            ui.open.as_ref().map(|o| d.tree.panels[o.menu].rect).unwrap()
        };
        // Four 40-unit options (160) do not fit in the 44 under y 1020: above, ending at 1000.
        let m = open(&mut d, &mut ui, 10.0, 1010.0);
        assert_eq!((m.y, m.y + m.h), (840.0, 1000.0));
        ui.key(&mut d, Key::Escape);
        let m = open(&mut d, &mut ui, 210.0, 110.0);
        assert_eq!((m.y, m.h), (120.0, 160.0));
    }
}
