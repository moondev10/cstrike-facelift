//! The live panel tree: a layout's panels with their classes, the cascade of the layout's
//! style sheets, dialog variables, the panels Panorama's own types add (a progress bar's left
//! and right parts), and the layouts' snippets loaded into panels.

use std::collections::HashMap;

use crate::anim::{self, Keyframes};
use crate::css::{Combinator, Compound, Decl, PanelState, Rule, Selector, StyleSheet};
use crate::layout::Node;
use crate::style::{Flow, Len, Size, Style, Timing};

/// A panel's slide to its new place in a flow: from its offset there, at `start`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Slide {
    from: (f32, f32),
    start: f64,
    duration: f32,
    delay: f32,
    timing: Timing,
}

impl Slide {
    /// The offset left at `now`; `None` once there.
    fn at(&self, now: f64) -> Option<(f32, f32)> {
        let t = ((now - self.start) as f32 - self.delay) / self.duration;
        if t >= 1.0 {
            return None;
        }
        let k = 1.0 - self.timing.at(t.clamp(0.0, 1.0));
        Some((self.from.0 * k, self.from.1 * k))
    }
}

/// A panel's laid out border box, in the HUD's 1080-line units.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub kind: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
    /// The layout's attributes (`data-stat`, `snippet`, …).
    pub attrs: Vec<(String, String)>,
    /// The [`PanelState`]s it is in, as bits.
    states: u8,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// A label's text attribute (`{d:health}`, `#SFUI_…`).
    pub text: Option<String>,
    /// The text is shown as it is (a player's name): no token, variables or tags.
    pub literal: bool,
    /// Coloured runs code gave a label in place of its text (a chat line), drawn as they are.
    pub runs: Option<Vec<(String, crate::style::Color)>>,
    /// Its own dialog variables (`SetDialogVariable` on the panel), seen by its subtree over
    /// those above it and the tree's.
    pub vars: Vec<(String, String)>,
    /// An image's source (`panorama/images/hud/armor.vsvg`).
    pub src: Option<String>,
    /// An image's `texturewidth` / `textureheight`.
    pub texture_size: (Option<f32>, Option<f32>),
    /// An image's `scaling` (`none`, `stretch-to-fit-preserve-aspect`, …).
    pub scaling: String,
    /// A progress bar's value in 0..1.
    pub value: f32,
    /// Hidden by code (`visible = false` in Panorama), whatever its style says.
    pub hidden: bool,
    /// Its own declarations (the `style` attribute, or set by code), over the sheets'.
    pub inline: Vec<Decl>,
    /// How far its children are scrolled up (`overflow: … scroll`), and how tall they are, as
    /// last laid out.
    pub scroll: f32,
    pub content: f32,
    /// A text entry's caret (a byte index in its text) while it has the keyboard.
    pub caret: Option<usize>,
    /// The cascaded style.
    pub base: Style,
    /// The style shown: `base` with the running animation and transitions.
    pub style: Style,
    pub rect: Rect,
    /// The running animations' names and starts.
    anims: Vec<(String, f64)>,
    /// Triggered again: the animation restarts at the next cascade.
    restart: bool,
    /// The transitions' runs.
    running: Vec<anim::Running>,
    /// The rules with a sound that style it (none until first styled: building plays none).
    sounding: Option<Vec<usize>>,
    /// Where it last lay in its parent's flow (off the parent's box), and its slide from
    /// there ([`Tree::slide`]).
    placed: Option<(f32, f32)>,
    slide: Option<Slide>,
    /// The sheets (bits by index) whose rules style it, and those of the panels added under
    /// it: a layout's own, the root of one loaded into it taking both.
    scope: u128,
    child_scope: u128,
}

/// The attribute marking a layout's or snippet's root with its style sheets (resources joined
/// by `|`): they style that panel (with those over it) and the panels under it only.
pub const STYLES_ATTR: &str = "__styles";

/// The id of a text entry's caret (not in Panorama, which draws it itself).
pub const CARET: &str = "TextEntryCaret";
/// The id of the label a drop-down shows its chosen option in.
pub const DROPDOWN_LABEL: &str = "DropDownChoice";

/// A part a control makes for itself: a panel of `kind` with `id`, `class` and `text`.
fn part_node(kind: &str, id: Option<&str>, class: &str, text: Option<&str>) -> Node {
    let mut attrs = vec![("class".to_owned(), class.to_owned())];
    if let Some(id) = id {
        attrs.push(("id".to_owned(), id.to_owned()));
    }
    if let Some(text) = text {
        attrs.push(("text".to_owned(), text.to_owned()));
    }
    Node { kind: kind.to_owned(), attrs, children: Vec::new() }
}

pub struct Tree {
    pub panels: Vec<Panel>,
    rules: Vec<Rule>,
    /// Each rule's sheet, by index.
    rule_sheets: Vec<usize>,
    /// The sheets' resources, by index.
    sheet_names: Vec<String>,
    index: RuleIndex,
    keyframes: HashMap<String, Keyframes>,
    /// The layouts' snippets by name.
    snippets: HashMap<String, Node>,
    /// Dialog variables (`health` → `100`).
    pub vars: HashMap<String, String>,
    /// The language's plural forms, for `{n, plural, …}` texts.
    pub plural: Plural,
    /// Every panel's style is out of date (a new tree).
    restyle_all: bool,
    /// The panels whose subtrees' styles are out of date.
    restyle_roots: Vec<usize>,
    /// Each rule's `sound` and `sound-out` (the sound events it plays as it comes to style a
    /// panel, and as it stops).
    rule_sounds: Vec<(Option<String>, Option<String>)>,
    /// The sound events to play, in order, for whoever shows the tree to take.
    pub sounds: Vec<String>,
    /// What code asked of `ParticleScenePanel`s, in order, for whoever runs their scenes to
    /// take: a system to start over with (`SetParticleName`, `StartParticles`), or `None` to
    /// stop (`StopParticlesImmediately`).
    pub particle_calls: Vec<(usize, Option<String>)>,
    /// The crosshair a `CSGOCrosshairPreview` panel shows: the panel, and the shapes about its
    /// centre.
    pub crosshair: Option<(usize, std::sync::Arc<crate::display::CrosshairParams>)>,
}

/// Rules by what their rightmost compound needs (an id, else a class, else a type), so a panel
/// is matched only against the rules that can apply to it.
#[derive(Default)]
struct RuleIndex {
    by_id: HashMap<String, Vec<usize>>,
    by_class: HashMap<String, Vec<usize>>,
    by_tag: HashMap<String, Vec<usize>>,
    any: Vec<usize>,
}

impl RuleIndex {
    fn new(rules: &[Rule]) -> RuleIndex {
        let mut index = RuleIndex::default();
        for (r, rule) in rules.iter().enumerate() {
            let Some(last) = rule.selector.compounds.last() else { continue };
            if let Some(id) = &last.id {
                index.by_id.entry(id.clone()).or_default().push(r);
            } else if let Some(class) = last.classes.first() {
                index.by_class.entry(class.clone()).or_default().push(r);
            } else if let Some(tag) = last.tag.as_ref().filter(|t| *t != "*") {
                index.by_tag.entry(tag.clone()).or_default().push(r);
            } else {
                index.any.push(r);
            }
        }
        index
    }
}

impl Tree {
    /// The panels of `root` (a layout's, with the layouts its panels load grafted in), styled by
    /// `sheets` in order, with `snippets` for its `Frame`s and code to load.
    pub fn new(root: &Node, sheets: &[StyleSheet], snippets: HashMap<String, Node>) -> Tree {
        let rules: Vec<Rule> = sheets.iter().flat_map(|s| s.rules.iter().cloned()).collect();
        let rule_sheets = sheets.iter().enumerate().flat_map(|(k, s)| std::iter::repeat_n(k, s.rules.len())).collect();
        let keyframes = sheets.iter().flat_map(|s| s.keyframes.iter().map(|(k, v)| (k.clone(), v.clone()))).collect();
        let sound = |rule: &Rule, name: &str| rule.decls.iter().rev().find(|d| d.name == name).map(|d| d.value.trim().trim_matches(|c| c == '"' || c == '\'').to_owned()).filter(|v| !v.is_empty());
        let rule_sounds = rules.iter().map(|r| (sound(r, "sound"), sound(r, "sound-out"))).collect();
        let mut tree = Tree {
            panels: Vec::new(),
            index: RuleIndex::new(&rules),
            rules,
            rule_sheets,
            sheet_names: sheets.iter().map(|s| s.name.clone()).collect(),
            keyframes,
            snippets,
            vars: HashMap::new(),
            plural: Plural::English,
            restyle_all: true,
            restyle_roots: Vec::new(),
            rule_sounds,
            sounds: Vec::new(),
            particle_calls: Vec::new(),
            crosshair: None,
        };
        tree.add(root, None);
        tree
    }

    /// The sheets named in a [`STYLES_ATTR`] value, as bits.
    fn scope_of(&self, list: &str) -> u128 {
        list.split('|').filter_map(|name| self.sheet_names.iter().position(|s| s == name)).filter(|&k| k < 128).fold(0, |m, k| m | 1 << k)
    }

    fn add(&mut self, node: &Node, parent: Option<usize>) -> usize {
        // A `Frame` with a `snippet` loads it.
        if let Some(snippet) = node.attr("snippet").and_then(|s| self.snippets.get(s)).cloned() {
            let mut frame = node.clone();
            frame.attrs.retain(|(n, _)| n != "snippet");
            frame.load(snippet);
            return self.add(&frame, parent);
        }
        let i = self.panels.len();
        let mut panel = new_panel(&node.kind, parent, node);
        // A panel code makes in a styled tree sounds its rules as they first style it (a
        // drop-down's menu as it first opens); those of the tree being built do not.
        if !self.restyle_all {
            panel.sounding = Some(Vec::new());
        }
        // Without a scope anywhere above, every sheet applies.
        let inherited = parent.map_or(if node.attr(STYLES_ATTR).is_some() { 0 } else { u128::MAX }, |p| self.panels[p].child_scope);
        (panel.scope, panel.child_scope) = match node.attr(STYLES_ATTR) {
            Some(list) => {
                let own = self.scope_of(list);
                (inherited | own, own)
            }
            None => (inherited, inherited),
        };
        self.panels.push(panel);
        if let Some(parent) = parent {
            self.panels[parent].children.push(i);
        }
        self.mark(i);
        match node.kind.as_str() {
            "ProgressBar" | "ProgressBarWithMiddle" => {
                let parts: &[&str] = if node.kind == "ProgressBar" { &["ProgressBarLeft", "ProgressBarRight"] } else { &["ProgressBarLeft", "ProgressBarMiddle", "ProgressBarRight"] };
                for part in parts {
                    self.add(&part_node("Panel", None, part, None), Some(i));
                }
            }
            // The parts Panorama's controls make for themselves (panoramauiclient.dll: CSlider's
            // constructor makes `SliderTrack`, `SliderTrackProgress` and `SliderThumb` under
            // the slider; a text entry's `PlaceholderText` label; a toggle's `TickBox`, a radio
            // button's `RadioBox`, each followed by the label of its text).
            "ToggleButton" | "RadioButton" | "TextButton" => {
                let boxed = match node.kind.as_str() {
                    "ToggleButton" => Some("TickBox"),
                    "RadioButton" => Some("RadioBox"),
                    _ => None,
                };
                if let Some(class) = boxed {
                    self.add(&part_node("Panel", None, class, None), Some(i));
                }
                if let Some(text) = node.attr("text") {
                    self.add(&part_node("Label", None, "", Some(text)), Some(i));
                }
                for child in &node.children {
                    self.add(child, Some(i));
                }
            }
            "Slider" => {
                for id in ["SliderTrack", "SliderTrackProgress", "SliderThumb"] {
                    self.add(&part_node("Panel", Some(id), "", None), Some(i));
                }
            }
            "TextEntry" => {
                self.panels[i].literal = true;
                if node.attr("text").is_none() {
                    self.panels[i].text = Some(String::new());
                }
                if let Some(text) = node.attr("placeholder") {
                    self.add(&part_node("Label", Some("PlaceholderText"), "", Some(text)), Some(i));
                }
                self.add(&part_node("Panel", Some(CARET), "", None), Some(i));
            }
            // A drop-down shows its chosen option in a label of its own; the options (its
            // labels) wait hidden for its menu.
            "DropDown" => {
                self.add(&part_node("Label", Some(DROPDOWN_LABEL), "", None), Some(i));
                for child in &node.children {
                    let c = self.add(child, Some(i));
                    self.panels[c].hidden = true;
                }
                if let Some(first) = self.panels[i].children.get(1).copied() {
                    let text = self.panels[first].text.clone();
                    let label = self.panels[i].children[0];
                    self.panels[label].text = text;
                    self.panels[i].value = 0.0;
                }
            }
            _ => {
                for child in &node.children {
                    self.add(child, Some(i));
                }
            }
        }
        i
    }

    /// `BLoadLayoutSnippet`: snippet `name`'s root attributes join panel `i`'s (classes added),
    /// its children are added under it; whether the snippet exists.
    pub fn load_snippet(&mut self, i: usize, name: &str) -> bool {
        let Some(snippet) = self.snippets.get(name).cloned() else { return false };
        // The snippet's layout styles the panel too, and what it adds under it.
        let own = snippet.attr(STYLES_ATTR).map(|list| self.scope_of(list));
        let Some(p) = self.panels.get_mut(i) else { return false };
        if let Some(own) = own {
            p.scope |= own;
            p.child_scope = own;
        }
        for (attr, value) in &snippet.attrs {
            match attr.as_str() {
                "class" => p.classes.extend(value.split_whitespace().map(str::to_owned)),
                "id" if p.id.is_none() => p.id = Some(value.clone()),
                "style" => p.inline.extend(crate::css::declarations(value, &HashMap::new())),
                "text" if p.text.is_none() => p.text = Some(value.clone()),
                _ if !p.attrs.iter().any(|(n, _)| n == attr) => p.attrs.push((attr.clone(), value.clone())),
                _ => {}
            }
        }
        for child in &snippet.children {
            self.add(child, Some(i));
        }
        self.mark(i);
        true
    }

    /// Panel `i`'s subtree needs its style computed again.
    fn mark(&mut self, i: usize) {
        if !self.restyle_all {
            self.restyle_roots.push(i);
        }
    }

    /// The first panel with `id` in the subtree of `under`, depth first.
    pub fn find(&self, under: usize, id: &str) -> Option<usize> {
        let p = self.panels.get(under)?;
        if p.id.as_deref() == Some(id) {
            return Some(under);
        }
        p.children.iter().find_map(|&c| self.find(c, id))
    }

    /// The first panel with `class` in the subtree of `under`, depth first.
    pub fn find_class(&self, under: usize, class: &str) -> Option<usize> {
        let p = self.panels.get(under)?;
        if p.classes.iter().any(|c| c == class) {
            return Some(under);
        }
        p.children.iter().find_map(|&c| self.find_class(c, class))
    }

    /// Hides or shows panel `i`; whether that changed it.
    pub fn set_hidden(&mut self, i: usize, hidden: bool) -> bool {
        let Some(p) = self.panels.get_mut(i) else { return false };
        if p.hidden == hidden {
            return false;
        }
        p.hidden = hidden;
        self.mark(i);
        true
    }

    /// Adds or removes `class` on panel `i`; whether that changed it.
    pub fn set_class(&mut self, i: usize, class: &str, on: bool) -> bool {
        let Some(p) = self.panels.get_mut(i) else { return false };
        let has = p.classes.iter().position(|c| c == class);
        match (has, on) {
            (None, true) => p.classes.push(class.to_owned()),
            (Some(at), false) => {
                p.classes.remove(at);
            }
            _ => return false,
        }
        self.mark(i);
        true
    }

    /// Whether panel `i` is in `state`.
    pub fn has_state(&self, i: usize, state: PanelState) -> bool {
        self.panels.get(i).is_some_and(|p| p.states & state_bit(state) != 0)
    }

    /// Puts panel `i` in or out of `state` (`:hover`, …); whether that changed it.
    pub fn set_state(&mut self, i: usize, state: PanelState, on: bool) -> bool {
        let Some(p) = self.panels.get_mut(i) else { return false };
        let bit = state_bit(state);
        if (p.states & bit != 0) == on {
            return false;
        }
        p.states ^= bit;
        self.mark(i);
        true
    }

    /// Replaces panel `i`'s own declarations (`x: 10px; transform: rotateZ( 30deg );`);
    /// whether they changed.
    pub fn set_style(&mut self, i: usize, style: &str) -> bool {
        let decls = crate::css::declarations(style, &HashMap::new());
        let Some(p) = self.panels.get_mut(i) else { return false };
        if p.inline == decls {
            return false;
        }
        p.inline = decls;
        self.mark(i);
        true
    }

    /// Sets an image's source; whether it changed.
    pub fn set_src(&mut self, i: usize, src: Option<&str>) -> bool {
        let Some(p) = self.panels.get_mut(i) else { return false };
        if p.src.as_deref() == src {
            return false;
        }
        p.src = src.map(str::to_owned);
        true
    }

    /// Sets dialog variable `name`; whether it changed.
    pub fn set_var(&mut self, name: &str, value: impl Into<String>) -> bool {
        let value = value.into();
        if self.vars.get(name) == Some(&value) {
            return false;
        }
        self.vars.insert(name.to_owned(), value);
        true
    }

    /// Sets dialog variable `name` on panel `i`, for its subtree; whether it changed.
    pub fn set_panel_var(&mut self, i: usize, name: &str, value: impl Into<String>) -> bool {
        let value = value.into();
        let Some(p) = self.panels.get_mut(i) else { return false };
        match p.vars.iter_mut().find(|(n, _)| n == name) {
            Some((_, v)) if *v == value => return false,
            Some((_, v)) => *v = value,
            None => p.vars.push((name.to_owned(), value)),
        }
        true
    }

    /// Dialog variable `name` as panel `at` sees it: its own or the nearest panel's above it,
    /// else the tree's (only the tree's without a panel); empty when unset.
    fn var(&self, at: Option<usize>, name: &str) -> &str {
        let mut p = at;
        while let Some(panel) = p.and_then(|i| self.panels.get(i)) {
            if let Some((_, v)) = panel.vars.iter().find(|(n, _)| n == name) {
                return v;
            }
            p = panel.parent;
        }
        self.vars.get(name).map_or("", String::as_str)
    }

    /// Sets a progress bar's value (0..1); whether it changed.
    pub fn set_value(&mut self, i: usize, value: f32) -> bool {
        let Some(p) = self.panels.get_mut(i) else { return false };
        let value = value.clamp(0.0, 1.0);
        if p.value == value {
            return false;
        }
        p.value = value;
        self.mark(i);
        true
    }

    /// Sets a label's text; whether it changed.
    pub fn set_text(&mut self, i: usize, text: &str) -> bool {
        let Some(p) = self.panels.get_mut(i) else { return false };
        if p.text.as_deref() == Some(text) && !p.literal {
            return false;
        }
        p.text = Some(text.to_owned());
        p.literal = false;
        true
    }

    /// Sets a label's text to show as it is (a player's name); whether it changed.
    pub fn set_literal(&mut self, i: usize, text: &str) -> bool {
        let Some(p) = self.panels.get_mut(i) else { return false };
        if p.text.as_deref() == Some(text) && p.literal {
            return false;
        }
        p.text = Some(text.to_owned());
        p.literal = true;
        true
    }

    /// Gives label `to` the text of label `from`, shown as that one shows it; whether it changed.
    pub fn copy_text(&mut self, from: usize, to: usize) -> bool {
        let Some(p) = self.panels.get(from) else { return false };
        let (text, literal) = (p.text.clone().unwrap_or_default(), p.literal);
        if literal { self.set_literal(to, &text) } else { self.set_text(to, &text) }
    }

    /// Gives a label coloured `runs` of text, shown as they are and wrapped as one text;
    /// whether they changed.
    pub fn set_runs(&mut self, i: usize, runs: Vec<(String, crate::style::Color)>) -> bool {
        let Some(p) = self.panels.get_mut(i) else { return false };
        if p.runs.as_ref() == Some(&runs) {
            return false;
        }
        p.runs = Some(runs);
        true
    }

    /// Panel `i`'s layout attribute `name` (`data-stat`).
    pub fn attr(&self, i: usize, name: &str) -> Option<&str> {
        self.panels.get(i)?.attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// `SetParent` (and `MoveChildAfter`): moves panel `i` under `parent`, right after its
    /// child `after`, or last; whether it moved.
    pub fn reparent(&mut self, i: usize, parent: usize, after: Option<usize>) -> bool {
        if i >= self.panels.len() || parent >= self.panels.len() || i == parent {
            return false;
        }
        let before = self.panels[i].parent.map(|old| (old, self.panels[old].children.iter().position(|&c| c == i)));
        if let Some(old) = self.panels[i].parent {
            self.panels[old].children.retain(|&c| c != i);
        }
        let siblings = &mut self.panels[parent].children;
        let at = after.and_then(|a| siblings.iter().position(|&c| c == a)).map_or(siblings.len(), |p| p + 1);
        siblings.insert(at, i);
        self.panels[i].parent = Some(parent);
        let moved = before != Some((parent, Some(at)));
        if moved {
            self.mark(i);
        }
        moved
    }

    /// Moves `panels` to the end of `parent`'s children, in their order; whether they were not
    /// there already.
    pub fn place_last(&mut self, parent: usize, panels: impl DoubleEndedIterator<Item = usize> + Clone) -> bool {
        let Some(p) = self.panels.get(parent) else { return false };
        let mut children = p.children.iter().rev();
        if panels.clone().rev().all(|i| children.next() == Some(&i)) {
            return false;
        }
        for i in panels {
            self.reparent(i, parent, None);
        }
        true
    }

    /// Panel `node` (with the panels under it) added under `parent`, last.
    pub fn insert(&mut self, parent: usize, node: &Node) -> usize {
        self.add(node, Some(parent))
    }

    /// A new panel under `parent`, last, with `classes` and inline `style` (declarations).
    pub fn create(&mut self, parent: usize, kind: &str, id: Option<&str>, classes: &[&str], style: &str) -> usize {
        let mut node = Node { kind: kind.to_owned(), attrs: vec![("class".to_owned(), classes.join(" ")), ("style".to_owned(), style.to_owned())], children: Vec::new() };
        if let Some(id) = id {
            node.attrs.push(("id".to_owned(), id.to_owned()));
        }
        self.add(&node, Some(parent))
    }

    /// Recomputes the cascaded style of the panels changed since the last call (every panel's
    /// the first time), parents first, at `now` (seconds): animations whose name changed (or
    /// were triggered again) start, and transitioned properties whose value changed start
    /// moving from where they are. The panels whose style changed.
    pub fn restyle(&mut self, now: f64) -> Vec<usize> {
        let mut candidates = Vec::new();
        let mut changed = Vec::new();
        if std::mem::take(&mut self.restyle_all) {
            self.restyle_roots.clear();
            for i in 0..self.panels.len() {
                if self.restyle_panel(i, now, &mut candidates) {
                    changed.push(i);
                }
            }
            return changed;
        }
        let mut roots = std::mem::take(&mut self.restyle_roots);
        // Ancestors come first (lower indices), so a subtree is done once.
        roots.sort_unstable();
        roots.dedup();
        let mut done = vec![false; self.panels.len()];
        let mut stack = Vec::new();
        for root in roots {
            stack.push(root);
            while let Some(i) = stack.pop() {
                if std::mem::replace(&mut done[i], true) {
                    continue;
                }
                if self.restyle_panel(i, now, &mut candidates) {
                    changed.push(i);
                }
                stack.extend(self.panels[i].children.iter().rev());
            }
        }
        changed
    }

    /// Panel `i`'s cascaded style; whether it changed.
    fn restyle_panel(&mut self, i: usize, now: f64, candidates: &mut Vec<usize>) -> bool {
        {
            candidates.clear();
            let p = &self.panels[i];
            candidates.extend_from_slice(&self.index.any);
            let mut add = |map: &HashMap<String, Vec<usize>>, key: &str| candidates.extend_from_slice(map.get(key).map_or(&[][..], Vec::as_slice));
            add(&self.index.by_tag, &p.kind);
            if let Some(id) = &p.id {
                add(&self.index.by_id, id);
            }
            for c in &p.classes {
                add(&self.index.by_class, c);
            }
            candidates.sort_unstable();
            candidates.dedup();
            let mut matched: Vec<(u32, usize)> = candidates
                .iter()
                .copied()
                .filter(|&r| p.scope >> self.rule_sheets[r].min(127) & 1 == 1 && self.matches(&self.rules[r].selector, i))
                .map(|r| (self.rules[r].selector.specificity, r))
                .collect();
            matched.sort_unstable();
            // A rule with a sound coming to style the panel plays it (the most specific one's),
            // one going plays its `sound-out` (none as the panel is first styled).
            let sounding: Vec<usize> = matched.iter().map(|&(_, r)| r).filter(|&r| self.rule_sounds[r] != (None, None)).collect();
            if let Some(before) = &p.sounding {
                let coming = sounding.iter().rev().filter(|r| !before.contains(r)).find_map(|&r| self.rule_sounds[r].0.clone());
                let going = before.iter().filter(|r| !sounding.contains(r)).filter_map(|&r| self.rule_sounds[r].1.clone());
                let played: Vec<String> = going.chain(coming).collect();
                self.sounds.extend(played);
            }
            let p = &self.panels[i];
            let decls = matched.iter().flat_map(|&(_, r)| self.rules[r].decls.iter()).chain(&p.inline);
            let parent = p.parent.map(|p| &self.panels[p].base);
            let mut style = Style::compute(decls, parent);
            // What the panel types set themselves.
            let p = &self.panels[i];
            match (p.kind.as_str(), p.classes.first().map(String::as_str)) {
                ("ProgressBar" | "ProgressBarWithMiddle", _) => style.flow = crate::style::Flow::Right,
                (_, Some("ProgressBarLeft")) => {
                    let value = p.parent.map_or(0.0, |b| self.panels[b].value);
                    (style.width, style.height) = (Size::Len(Len::Percent(value * 100.0)), Size::Len(Len::Percent(100.0)));
                }
                (_, Some("ProgressBarMiddle")) => (style.width, style.height) = (Size::Len(Len::Px(0.0)), Size::Len(Len::Percent(100.0))),
                (_, Some("ProgressBarRight")) => (style.width, style.height) = (Size::Fill(1.0), Size::Len(Len::Percent(100.0))),
                _ => {}
            }
            style.visible &= !p.hidden;
            let p = &mut self.panels[i];
            // Each animation starts when it is newly named, or triggered again.
            let before = std::mem::take(&mut p.anims);
            p.anims = style
                .animations
                .iter()
                .map(|a| match before.iter().find(|(name, _)| *name == a.name) {
                    Some(&(_, start)) if !p.restart => (a.name.clone(), start),
                    _ => (a.name.clone(), now),
                })
                .collect();
            p.restart = false;
            p.sounding = Some(sounding);
            // Transitions: a property whose value changes moves there from where it shows by the
            // transition of the style it had until now — Panorama's property setter looks the
            // transition up in the panel's style before the change (panorama.dll 0x194d10 →
            // 0x193280): the win panel's white frame fades only after it has opened, as its
            // closed style says. One that style has no transition for jumps, its run stopped.
            let mut moved: Vec<&'static str> = Vec::new();
            for spec in &p.base.transitions {
                for &prop in anim::transitions(&spec.property) {
                    let (Some(from), Some(to)) = (anim::read(&p.base, prop), anim::read(&style, prop)) else { continue };
                    if from == to || moved.contains(&prop) {
                        continue;
                    }
                    let from = p.running.iter().find(|r| r.prop == prop).and_then(|r| r.at(now)).unwrap_or(from);
                    p.running.retain(|r| r.prop != prop);
                    p.running.push(anim::Running { prop, from, to, start: now, spec: spec.clone() });
                    moved.push(prop);
                }
            }
            let base = &p.base;
            p.running.retain(|r| moved.contains(&r.prop) || anim::read(base, r.prop) == anim::read(&style, r.prop));
            let changed = p.base != style;
            p.base = style;
            changed
        }
    }

    /// Every panel's shown style at `now`: its cascaded one with its animation and transitions
    /// applied. The shown panels still moving (more frames to draw).
    pub fn animate(&mut self, now: f64) -> Vec<usize> {
        let mut moving = Vec::new();
        let mut shown = vec![false; self.panels.len()];
        for i in 0..self.panels.len() {
            let p = &self.panels[i];
            let mut style = p.base.clone();
            p.running.iter().filter_map(|r| Some((r.prop, r.at(now)?))).for_each(|(prop, v)| anim::write(&mut style, prop, &v));
            let mut animating = p.running.iter().any(|r| r.at(now).is_some());
            for a in &p.base.animations {
                let (Some(&(_, start)), Some(frames)) = (p.anims.iter().find(|(name, _)| *name == a.name), self.keyframes.get(&a.name)) else { continue };
                let end = start + f64::from(a.delay) + f64::from(a.duration) * f64::from(a.iterations);
                if let Some(progress) = anim::progress(a, start, now) {
                    for prop in anim::animated(frames) {
                        if let Some(v) = anim::keyframe_value(frames, &p.base, prop, progress, a.timing) {
                            anim::write(&mut style, prop, &v);
                        }
                    }
                }
                animating |= now < end;
            }
            shown[i] = style.visible && p.parent.is_none_or(|q| shown[q]);
            if animating && shown[i] {
                moving.push(i);
            }
            self.panels[i].style = style;
        }
        moving
    }

    /// Panorama's `position` transition on a panel a flow places (a kill feed notice moving up
    /// as an older one goes): after layout, one whose place in its parent's flow (its margin
    /// box's) changed slides there from where it was, its panels moved with it; the panels
    /// sliding.
    pub fn slide(&mut self, now: f64) -> Vec<usize> {
        let mut moving = Vec::new();
        let mut shown = vec![false; self.panels.len()];
        for i in 0..self.panels.len() {
            let p = &self.panels[i];
            shown[i] = p.style.visible && p.parent.is_none_or(|q| shown.get(q).copied().unwrap_or(false));
            let flowing = p.parent.map(|q| &self.panels[q]).filter(|q| !matches!(q.style.flow, Flow::None) && !q.style.scroll_y && !p.style.ignore_flow);
            let spec = p.style.transitions.iter().find(|t| matches!(t.property.as_str(), "position" | "all") && t.duration > 0.0);
            let (Some(parent), Some(spec), true) = (flowing, spec, shown[i]) else {
                let p = &mut self.panels[i];
                (p.placed, p.slide) = (None, None);
                continue;
            };
            // Its place in the flow is its margin box's: a box grown by padding over a negative
            // margin (a selected weapon's wide hit area) has not moved.
            let m = p.style.margin;
            let at = (p.rect.x - m[3] - parent.rect.x, p.rect.y - m[0] - parent.rect.y);
            let left = p.slide.and_then(|s| s.at(now)).unwrap_or((0.0, 0.0));
            let slide = match p.placed {
                Some(was) if was != at => Some(Slide { from: (was.0 + left.0 - at.0, was.1 + left.1 - at.1), start: now, duration: spec.duration, delay: spec.delay, timing: spec.timing }),
                _ => p.slide,
            };
            let p = &mut self.panels[i];
            p.placed = Some(at);
            p.slide = slide.filter(|s| s.at(now).is_some());
            if let Some((dx, dy)) = p.slide.and_then(|s| s.at(now)) {
                self.shift(i, dx, dy);
                moving.push(i);
            }
        }
        moving
    }

    /// Moves panel `i` and the panels under it by `dx`, `dy`.
    fn shift(&mut self, i: usize, dx: f32, dy: f32) {
        let p = &mut self.panels[i];
        p.rect.x += dx;
        p.rect.y += dy;
        for c in p.children.clone() {
            self.shift(c, dx, dy);
        }
    }

    /// `TriggerClass`: adds `class` to panel `i`, restarting the animation it brings even when
    /// the panel had it already.
    pub fn trigger(&mut self, i: usize, class: &str) {
        self.set_class(i, class, true);
        if let Some(p) = self.panels.get_mut(i) {
            p.restart = true;
            self.mark(i);
        }
    }

    /// `SetParticleName(name)` then `StartParticles()` on `ParticleScenePanel` `i`: its scene
    /// starts over running `name`.
    pub fn start_particles(&mut self, i: usize, name: &str) {
        self.particle_calls.push((i, Some(name.to_owned())));
    }

    /// `StopParticlesImmediately()` on `ParticleScenePanel` `i`: its particles go.
    pub fn stop_particles(&mut self, i: usize) {
        self.particle_calls.push((i, None));
    }

    /// Every panel whose classes include `listener` (`HUD--health--on-damage--listener`).
    pub fn listeners(&self, under: usize, listener: &str) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack = vec![under];
        while let Some(i) = stack.pop() {
            if self.panels[i].classes.iter().any(|c| c == listener) {
                out.push(i);
            }
            stack.extend(self.panels[i].children.iter().rev());
        }
        out
    }

    fn matches(&self, sel: &Selector, i: usize) -> bool {
        self.matches_from(sel, sel.compounds.len() - 1, i)
    }

    fn matches_from(&self, sel: &Selector, k: usize, i: usize) -> bool {
        if !self.compound(&sel.compounds[k], i) {
            return false;
        }
        if k == 0 {
            return true;
        }
        let mut up = self.panels[i].parent;
        match sel.combinators[k - 1] {
            Combinator::Child => up.is_some_and(|p| self.matches_from(sel, k - 1, p)),
            Combinator::Descendant => {
                while let Some(p) = up {
                    if self.matches_from(sel, k - 1, p) {
                        return true;
                    }
                    up = self.panels[p].parent;
                }
                false
            }
        }
    }

    fn compound(&self, c: &Compound, i: usize) -> bool {
        let p = &self.panels[i];
        !c.never
            && c.tag.as_deref().is_none_or(|t| t == "*" || t == p.kind)
            && c.id.as_deref().is_none_or(|id| p.id.as_deref() == Some(id))
            && c.classes.iter().all(|cl| p.classes.iter().any(|pc| pc == cl))
            && c.states.iter().all(|&s| match s {
                PanelState::Enabled => p.states & state_bit(PanelState::Disabled) == 0,
                PanelState::ParentDisabled => std::iter::successors(p.parent, |&a| self.panels[a].parent).any(|a| self.panels[a].states & state_bit(PanelState::Disabled) != 0),
                s => p.states & state_bit(s) != 0,
            })
            && !c.not.iter().any(|n| self.compound(n, i))
    }

    /// A label's text with its dialog variables, or its localized token (`localize`).
    pub fn label_text(&self, i: usize, localize: &dyn Fn(&str) -> Option<String>) -> String {
        let p = &self.panels[i];
        let Some(raw) = p.text.as_deref() else { return String::new() };
        if p.literal {
            return raw.to_owned();
        }
        // `#SFUI_PlayerCount_Alive_Left:f`: the token comes before a format suffix.
        let text = match raw.strip_prefix('#') {
            Some(token) => localize(token).or_else(|| token.split_once(':').and_then(|(t, _)| localize(t))).unwrap_or_default(),
            None => raw.to_owned(),
        };
        // (Its variables show whole: a name may hold a `<`.)
        self.substitute_at(Some(i), &strip_tags(&text))
    }

    /// `text` with its dialog variables (`{d:money}`, `{s:name}`) replaced, and ICU plurals
    /// (`{n, plural, one{…} few{…} other{…}}`, `#` the number) resolved by [`Tree::plural`].
    pub fn substitute(&self, text: &str) -> String {
        self.substitute_at(None, text)
    }

    /// [`Tree::substitute`] with the variables panel `at` sees ([`Tree::set_panel_var`]).
    fn substitute_at(&self, at: Option<usize>, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let Some(close) = matching(rest, open) else {
                rest = &rest[open..];
                break;
            };
            let field = &rest[open + 1..close];
            match field.split_once(',').filter(|(_, r)| r.trim_start().starts_with("plural")) {
                Some((name, forms)) => {
                    let value = self.var(at, name.trim());
                    let n = value.trim().parse::<i64>().unwrap_or(0);
                    let forms = forms.trim_start().trim_start_matches("plural").trim_start().trim_start_matches(',');
                    let chosen = plural_form(forms, &format!("={n}")).or_else(|| plural_form(forms, self.plural.category(n))).or_else(|| plural_form(forms, "other")).unwrap_or("");
                    out.push_str(&self.substitute_at(at, &numbered(chosen, value)));
                }
                None => {
                    // `{d:money}`, `{d:r:money}`: the name comes last; `{t:d:duration}` shows
                    // its seconds as a duration (`00:31`).
                    let name = field.rsplit(':').next().unwrap_or(field);
                    let value = self.var(at, name);
                    match value.trim().parse::<u64>().ok().filter(|_| field.starts_with("t:d:")) {
                        Some(s) => out.push_str(&format!("{:02}:{:02}", s / 60, s % 60)),
                        None => out.push_str(value),
                    }
                }
            }
            rest = &rest[close + 1..];
        }
        out.push_str(rest);
        out
    }
}

/// The plural rules of a language (CLDR's categories for whole numbers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Plural {
    /// `one` for 1, else `other`.
    #[default]
    English,
    /// Russian, Ukrainian: `one` (1, 21, …), `few` (2–4, 22–24, …), `many` (the rest).
    EastSlavic,
    /// Polish: `one` for 1, `few` (2–4, 22–24, …), `many` (the rest).
    Polish,
    /// No forms: always `other` (Chinese, Japanese, Korean, …).
    None,
}

impl Plural {
    /// The rules of a game language (`russian`, `schinese`, …).
    pub fn of(language: &str) -> Plural {
        match language {
            "russian" | "ukrainian" => Plural::EastSlavic,
            "polish" => Plural::Polish,
            "schinese" | "tchinese" | "japanese" | "koreana" | "korean" | "thai" | "vietnamese" | "indonesian" => Plural::None,
            _ => Plural::English,
        }
    }

    pub fn category(self, n: i64) -> &'static str {
        let (n10, n100) = (n.abs() % 10, n.abs() % 100);
        match self {
            Plural::English => if n == 1 { "one" } else { "other" },
            Plural::EastSlavic if n10 == 1 && n100 != 11 => "one",
            Plural::Polish if n == 1 => "one",
            Plural::EastSlavic | Plural::Polish if (2..=4).contains(&n10) && !(12..=14).contains(&n100) => "few",
            Plural::EastSlavic | Plural::Polish => "many",
            Plural::None => "other",
        }
    }
}

/// The index of the `}` closing the `{` at `open`.
fn matching(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in text[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(open + i);
                }
            }
            _ => {}
        }
    }
    None
}

/// ICU plural form `form` with the number `value` for its `#`s (not a tag's: a colour's).
fn numbered(form: &str, value: &str) -> String {
    let mut out = String::with_capacity(form.len());
    let mut in_tag = false;
    for c in form.chars() {
        in_tag = c == '<' || in_tag && c != '>';
        match c {
            '#' if !in_tag => out.push_str(value),
            c => out.push(c),
        }
    }
    out
}

/// In ICU plural `forms` (`one{…} few{…} other{…}`), the text of `category`.
fn plural_form<'a>(forms: &'a str, category: &str) -> Option<&'a str> {
    let mut rest = forms;
    while let Some(open) = rest.find('{') {
        let close = matching(rest, open)?;
        if rest[..open].trim() == category {
            return Some(&rest[open + 1..close]);
        }
        rest = &rest[close + 1..];
    }
    None
}

fn state_bit(state: PanelState) -> u8 {
    match state {
        PanelState::Hover => 1,
        PanelState::Active => 2,
        PanelState::Selected => 4,
        PanelState::Disabled => 8,
        PanelState::Enabled | PanelState::ParentDisabled => 0,
        PanelState::Focus => 16,
    }
}

/// Whether panels of `kind` show text: `Label` and its kinds (`CSGOGameTimeLabel`).
pub fn is_label(kind: &str) -> bool {
    kind.ends_with("Label") || kind == "TextEntry"
}

/// Whether panels of `kind` show their `src` image.
pub fn is_image(kind: &str) -> bool {
    matches!(kind, "Image" | "ItemImage" | "CSGOAvatarImage")
}

fn new_panel(kind: &str, parent: Option<usize>, node: &Node) -> Panel {
    let px = |name: &str| node.attr(name).and_then(|v| v.trim_end_matches("px").trim().parse::<f32>().ok());
    Panel {
        kind: kind.to_owned(),
        id: node.attr("id").map(str::to_owned),
        classes: node.attr("class").map(|c| c.split_whitespace().map(str::to_owned).collect()).unwrap_or_default(),
        attrs: node.attrs.clone(),
        states: 0,
        parent,
        children: Vec::new(),
        text: node.attr("text").map(str::to_owned),
        literal: false,
        vars: Vec::new(),
        runs: None,
        src: node.attr("src").map(|s| s.trim_end_matches("_c").to_owned()).filter(|s| !s.is_empty() && s != "None"),
        texture_size: (px("texturewidth"), px("textureheight")),
        scaling: node.attr("scaling").unwrap_or("stretch-to-fit-preserve-aspect").to_owned(),
        value: node.attr("value").and_then(|v| v.parse().ok()).unwrap_or(0.0),
        hidden: false,
        inline: node.attr("style").map(|s| crate::css::declarations(s, &HashMap::new())).unwrap_or_default(),
        scroll: 0.0,
        content: 0.0,
        caret: None,
        base: Style::compute(std::iter::empty(), None),
        style: Style::compute(std::iter::empty(), None),
        rect: Rect::default(),
        anims: Vec::new(),
        restart: false,
        running: Vec::new(),
        sounding: None,
        placed: None,
        slide: None,
        scope: u128::MAX,
        child_scope: u128::MAX,
    }
}

/// `text` in the colours of the `<font color='…'>` tags its parts stand in (`default` outside
/// them), the other tags left out as [`strip_tags`] does: a label's runs ([`Tree::set_runs`]).
pub fn tagged_runs(text: &str, default: crate::style::Color) -> Vec<(String, crate::style::Color)> {
    let mut runs: Vec<(String, crate::style::Color)> = Vec::new();
    let mut open = Vec::new();
    // Each piece but the first starts with a tag's inside.
    for (k, piece) in text.split('<').enumerate() {
        let (tag, shown) = if k == 0 { ("", piece) } else { piece.split_once('>').unwrap_or(("", "")) };
        if tag.eq_ignore_ascii_case("/font") {
            open.pop();
        } else if tag.get(..4).is_some_and(|t| t.eq_ignore_ascii_case("font")) {
            let value = tag.split_once("color=").and_then(|(_, v)| v.split(['\'', '"']).find(|v| !v.is_empty()));
            let outer = open.last().copied().unwrap_or(default);
            open.push(value.and_then(crate::style::color).unwrap_or(outer));
        }
        let shown = if tag.trim_end_matches('/').trim().eq_ignore_ascii_case("br") { format!("\n{shown}") } else { shown.to_owned() };
        if shown.is_empty() {
            continue;
        }
        let color = open.last().copied().unwrap_or(default);
        match runs.last_mut().filter(|(_, c)| *c == color) {
            Some((run, _)) => run.push_str(&shown),
            None => runs.push((shown, color)),
        }
    }
    runs
}

/// `text` without HTML tags (labels with `html="true"`), its line breaks new lines: a label's
/// own text loses them as it shows, a localized one set as a variable before it is.
pub fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('>') else {
            rest = "";
            break;
        };
        // A line break (`<br>`, `<br/>`) starts a new line.
        let tag = rest[open + 1..open + close].trim_end_matches('/').trim();
        if tag.eq_ignore_ascii_case("br") {
            out.push('\n');
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(kind: &str, class: &str, children: Vec<Node>) -> Node {
        Node { kind: kind.into(), attrs: vec![("class".into(), class.into())], children }
    }

    #[test]
    fn a_text_shows_in_the_colours_of_its_tags() {
        use crate::style::Color;
        let (white, grey) = (Color::WHITE, Color([160.0 / 255.0, 160.0 / 255.0, 160.0 / 255.0, 1.0]));
        let runs = tagged_runs("<font color='#A0A0A0'>Damage given:  </font><font color='#FFFFFF'><b>84</b></font> in <b>4</b> hits<br>", grey);
        let expected = [("Damage given:  ", grey), ("84", white), (" in 4 hits\n", grey)];
        assert_eq!(runs, expected.map(|(t, c)| (t.to_owned(), c)));
        assert_eq!(tagged_runs("a <font size='3'>b</font", white), [("a b".to_owned(), white)]);
        // In a plural's form the number's `#` is no colour's.
        let mut tree = Tree::new(&node("Label", "", vec![]), &[], Default::default());
        tree.set_var("hits", "3");
        assert_eq!(tree.substitute("{hits, plural, one{# hit} other{<font color='#A0A0A0'># hits</font>}}"), "<font color='#A0A0A0'>3 hits</font>");
    }

    #[test]
    fn rules_cascade_by_specificity_then_order_and_follow_class_changes() {
        let mut defines = HashMap::new();
        let sheet = crate::css::parse(
            ".main .text Label { color: red; } Label { color: blue; } .main:not(.armor) Label { opacity: 0.5; } CSGOHudX.active { visibility: collapse; }",
            &mut defines,
        );
        let root = node("CSGOHudX", "main", vec![node("Panel", "text", vec![node("Label", "", vec![])])]);
        let mut tree = Tree::new(&root, &[sheet], Default::default());
        tree.restyle(0.0);
        tree.animate(0.0);
        let label = tree.panels.iter().position(|p| p.kind == "Label").expect("label");
        assert_eq!(tree.panels[label].style.color.0[0], 1.0, "the more specific rule wins over the later one");
        assert_eq!(tree.panels[label].style.opacity, 0.5);
        assert!(tree.panels[0].style.visible);
        tree.set_class(0, "armor", true);
        tree.set_class(0, "active", true);
        tree.restyle(0.0);
        tree.animate(0.0);
        assert_eq!(tree.panels[label].style.opacity, 1.0);
        assert!(!tree.panels[0].style.visible);
    }

    /// The win panel's white frame: shown, it holds through its closed style's delay and then
    /// fades by that style's transition; closed again, it is back at once (the shown style's
    /// transition takes no time).
    #[test]
    fn a_change_moves_by_the_transition_of_the_style_it_leaves() {
        let css = ".white { opacity: 1; transition-property: opacity; transition-delay: 0.25s; transition-duration: 0.2s; transition-timing-function: linear; } \
                   .shown .white { opacity: 0; transition-property: opacity; transition-delay: 0s; transition-duration: 0s; }";
        let sheet = crate::css::parse(css, &mut HashMap::new());
        let mut tree = Tree::new(&node("Panel", "", vec![node("Panel", "white", vec![])]), &[sheet], Default::default());
        tree.restyle(0.0);
        tree.animate(0.0);
        tree.set_class(0, "shown", true);
        tree.restyle(10.0);
        let opacity = |tree: &mut Tree, at: f64| {
            tree.animate(at);
            tree.panels[1].style.opacity
        };
        assert_eq!(opacity(&mut tree, 10.2), 1.0, "still in its delay");
        assert!((opacity(&mut tree, 10.35) - 0.5).abs() < 1e-3, "halfway");
        assert_eq!(opacity(&mut tree, 10.5), 0.0);
        tree.set_class(0, "shown", false);
        tree.restyle(20.0);
        assert_eq!(opacity(&mut tree, 20.0), 1.0, "back at once");
    }

    /// A layout's sheet styles its own panels, not those of a layout loaded into one of them;
    /// the loaded layout's root takes both, a snippet's panels its layout's.
    #[test]
    fn sheets_style_their_own_layouts_panels() {
        let mut defines = HashMap::new();
        let outer = StyleSheet { name: "outer".into(), ..crate::css::parse(".menu Label { margin-left: 10px; } #money { width: 50px; }", &mut defines) };
        let inner = StyleSheet { name: "inner".into(), ..crate::css::parse("Label { font-size: 30px; } .row { height: 7px; }", &mut defines) };
        let scoped = |mut n: Node, styles: &str| {
            n.attrs.push((STYLES_ATTR.into(), styles.into()));
            n
        };
        let money = scoped(node("CSGOMoneyPanel", "", vec![node("Label", "", vec![])]), "inner");
        let mut money_panel = node("CSGOMoneyPanel", "", vec![]);
        money_panel.attrs.push(("id".into(), "money".into()));
        money_panel.load(money);
        let root = scoped(node("Panel", "menu", vec![node("Label", "", vec![]), money_panel]), "outer");
        let mut snippets = HashMap::new();
        snippets.insert("row".to_owned(), scoped(node("Panel", "row", vec![node("Label", "", vec![])]), "inner"));
        let mut tree = Tree::new(&root, &[outer, inner], snippets);
        let host = tree.create(0, "Panel", None, &[], "");
        tree.load_snippet(host, "row");
        tree.restyle(0.0);
        tree.animate(0.0);
        let labels: Vec<usize> = (0..tree.panels.len()).filter(|&i| tree.panels[i].kind == "Label").collect();
        let [own, in_money, in_snippet] = labels[..] else { panic!("three labels") };
        assert_eq!((tree.panels[own].style.margin[3], tree.panels[own].style.font_size == 30.0), (10.0, false), "the menu's label: the menu's sheet only");
        assert_eq!((tree.panels[in_money].style.margin[3], tree.panels[in_money].style.font_size), (0.0, 30.0), "the money's label: the money layout's sheet only");
        let money = tree.find(0, "money").unwrap_or(0);
        assert_eq!(tree.panels[money].style.width, crate::style::Size::Len(crate::style::Len::Px(50.0)), "the loaded layout's root keeps its own layout's rules");
        assert_eq!(tree.panels[host].style.height, crate::style::Size::Len(crate::style::Len::Px(7.0)), "a snippet's root takes its layout's");
        assert_eq!(tree.panels[in_snippet].style.font_size, 30.0);
    }

    #[test]
    fn labels_take_dialog_variables_and_tokens() {
        let root = Node { kind: "Panel".into(), attrs: vec![], children: vec![Node { kind: "Label".into(), attrs: vec![("text".into(), "{d:health} <b>hp</b>".into())], children: vec![] }] };
        let mut tree = Tree::new(&root, &[], Default::default());
        tree.set_var("health", "87");
        assert_eq!(tree.label_text(1, &|_| None), "87 hp");
        tree.panels[1].text = Some("#Money".into());
        assert_eq!(tree.label_text(1, &|t| (t == "Money").then(|| "$".to_owned())), "$");
        // Line breaks break the line; other tags go.
        tree.panels[1].text = Some("<b>Wear</b>: 0.1<br><br><b>Pattern</b>: 7<BR/>".into());
        assert_eq!(tree.label_text(1, &|_| None), "Wear: 0.1\n\nPattern: 7\n");
        // A variable's text is no markup: a name shows whole.
        tree.panels[1].text = Some("<b>{s:name}</b>".into());
        tree.set_var("name", "<3 {s:health} >");
        assert_eq!(tree.label_text(1, &|_| None), "<3 {s:health} >");
    }

    #[test]
    fn panel_variables_hold_for_their_subtree_over_the_trees() {
        let label = || Node { kind: "Label".into(), attrs: vec![("text".into(), "{s:name} x{d:r:count}".into())], children: vec![] };
        let row = |inner| Node { kind: "Panel".into(), attrs: vec![], children: vec![inner] };
        let root = Node { kind: "Panel".into(), attrs: vec![], children: vec![row(row(label())), row(label())] };
        let mut tree = Tree::new(&root, &[], Default::default());
        let (outer, inner, nested, plain) = (1, 2, 3, 5);
        tree.set_var("name", "tree");
        tree.set_var("count", "0");
        assert!(tree.set_panel_var(outer, "name", "outer") && tree.set_panel_var(inner, "name", "inner"));
        tree.set_panel_var(outer, "count", "2");
        assert!(!tree.set_panel_var(outer, "count", "2"), "unchanged");
        assert_eq!(tree.label_text(nested, &|_| None), "inner x2", "the nearest panel's, then those above");
        assert_eq!(tree.label_text(plain, &|_| None), "tree x0", "another subtree sees the tree's");
    }

    #[test]
    fn plurals_pick_the_language_form() {
        let mut tree = Tree::new(&Node::default(), &[], Default::default());
        tree.plural = Plural::of("russian");
        // Russian's "player" (one, few, many) and "alive".
        let (one, few, many, alive) = ("\u{438}\u{433}\u{440}\u{43E}\u{43A}", "\u{438}\u{433}\u{440}\u{43E}\u{43A}\u{430}", "\u{438}\u{433}\u{440}\u{43E}\u{43A}\u{43E}\u{432}", "\u{436}\u{438}\u{432}");
        let text = format!("{{n, plural, one{{# {one}}} few{{# {few}}} many{{# {many}}} other{{# {few}}}}} {{who}}");
        tree.set_var("who", alive);
        for (n, form) in [("1", one), ("3", few), ("11", many), ("22", few), ("25", many)] {
            tree.set_var("n", n);
            assert_eq!(tree.substitute(&text), format!("{n} {form} {alive}"));
        }
        tree.plural = Plural::English;
        tree.set_var("n", "2");
        assert_eq!(tree.substitute("{n, plural, =2{a pair} one{one} other{#}}"), "a pair", "exact matches first");
    }
}
