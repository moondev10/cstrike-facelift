//! CS2's chat (`CSGOHudChat`, `hudchat.vxml`): open (the message mode), its box with the
//! history, the entry with what is typed, its selection and caret (else its placeholder,
//! the localization's "message all" / "message team") and the send button; closed, the lines
//! the original shows alone over the world. A line is CS2's text for it (`Cstrike_Chat_All`:
//! ` \x01[ALL] \x03%s1\x01: %s2`), its colour codes turned into colours as CS2's client turns
//! them, else the original's line.

use cs2_panorama::{EntryStops, LabelStops};
use crate::controllers::Team;
use cs2_panorama::style::Color;
use cs2_panorama::tree::Tree;

/// The most lines the history shows.
pub const HISTORY: usize = 12;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Chat {
    /// The message mode is on.
    pub open: bool,
    /// To the team (`say_team`).
    pub team: bool,
    pub typed: String,
    /// The caret's place in `typed` (a byte index at a character).
    pub caret_at: usize,
    /// The selected bytes of `typed` (start, end); none when they are equal.
    pub selection: (usize, usize),
    /// The caret shows (it blinks).
    pub caret: bool,
    /// The newest lines, oldest first: shown while open.
    pub history: Vec<ChatLine>,
    /// The lines the original shows, oldest first: shown while closed.
    pub shown: Vec<ChatLine>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatLine {
    /// Its number in the chat (lines are numbered as they come), which a selection of the
    /// history goes by.
    pub id: u64,
    /// CS2's formats for the line, the first CS2 has text for taken (`#Cstrike_Chat_All`), its
    /// arguments (localization tokens localized too) and the sender's team.
    pub formats: Vec<String>,
    pub args: Vec<String>,
    pub team: Team,
    /// The original's line in its colours, without a CS2 text.
    pub original: Vec<(String, Color)>,
}

impl ChatLine {
    /// The coloured runs shown: CS2's text localized by `localize` (`default` where no code
    /// colours it), else the original's.
    fn runs(&self, localize: &dyn Fn(&str) -> Option<String>, default: Color) -> Vec<(String, Color)> {
        let Some(format) = self.formats.iter().find_map(|f| localize(f.trim_start_matches('#'))) else { return self.original.clone() };
        let args: Vec<String> = self.args.iter().map(|a| a.strip_prefix('#').and_then(|t| localize(t).or_else(|| localize(&format!("Cstrike_TitlesTXT_{t}")))).unwrap_or_else(|| a.clone())).collect();
        format_runs(&format, &args, self.team, default)
    }
}

/// What chat colour code `code` sets (CS2 client.dll's code → `<font color>` function): a
/// colour, `Some(None)` for none (10 to 16, the item rarities' colours, show none in CS2's
/// own lines), `None` for no code.
fn code_color(code: u32, team: Team) -> Option<Option<Color>> {
    let rgb = |v: u32| Some(Color([((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0, 1.0]));
    Some(match code {
        1 => rgb(0xFFFFFF),
        2 => rgb(0xFF0000),
        3 => match team {
            Team::Ct => rgb(0xA2C6FF),
            Team::Terrorist => rgb(0xFFDF93),
            Team::None => rgb(0xBA81F0),
        },
        4 => rgb(0x40FF40),
        5 => rgb(0xBFFF90),
        6 => rgb(0xA2FF47),
        7 => rgb(0xFF4040),
        8 => rgb(0xC5CAD0),
        9 => rgb(0xEDE47A),
        10..=16 => None,
        _ => return None,
    })
}

/// `format` with `%s1`…`%s4` from `args` (their own codes dropped), split at its colour codes,
/// in `default` until one colours it.
fn format_runs(format: &str, args: &[String], team: Team, default: Color) -> Vec<(String, Color)> {
    let mut text = format.trim_end_matches(['\n', '\r']).to_owned();
    for (k, arg) in args.iter().enumerate().take(4) {
        let clean: String = arg.chars().filter(|&c| c as u32 >= 32).collect();
        text = text.replace(&format!("%s{}", k + 1), &clean);
    }
    let mut runs: Vec<(String, Color)> = Vec::new();
    let mut color = default;
    for c in text.trim_start().chars() {
        if let Some(code) = code_color(c as u32, team) {
            color = code.unwrap_or(color);
            continue;
        }
        if (c as u32) < 32 {
            continue;
        }
        match runs.last_mut() {
            Some((run, last)) if *last == color => run.push(c),
            _ => runs.push((c.to_string(), color)),
        }
    }
    runs
}

/// The chat's panels and the history's line labels.
pub struct ChatView {
    /// The box, the history's background and the entry: shown while open. Closed, the entry
    /// keeps its place (unseen), so the lines stand where the open chat has them, over the
    /// voice status under it.
    open_parts: Vec<usize>,
    /// The history's view (its box cuts the lines) and its line labels.
    view: usize,
    lines: Vec<usize>,
    entry: Option<Entry>,
}

/// The entry's panels: its box (`ChatTextEntryBox`, a `TextEntry`), the run its text, selection
/// and caret stand in, the placeholder, and how far the run is scrolled left.
struct Entry {
    entry: usize,
    run: usize,
    typed: usize,
    selection: usize,
    caret: usize,
    placeholder: usize,
    scroll: f32,
}

/// The run: as wide as the box (which cuts it), moved left by the scroll.
const RUN_STYLE: &str = "width: 100%; height: 100%; overflow: noclip;";
/// `CTextEntry`'s caret is a rectangle one unit wide.
const CARET_WIDTH: f32 = 1.0;
/// `CTextEntry`'s selection, painted over the text: its `selectedTextBackgroundColor`
/// attribute, else `0x9f00ffff` (the chat's entry sets none).
const SELECTION: &str = "#ffff009f";

impl Entry {
    /// `chat`'s line into the entry, `caret_x` placing a caret after a text in the line's
    /// label; the caret places laid out go to `stops`. Whether anything changed.
    fn apply(&mut self, tree: &mut Tree, chat: &Chat, caret_x: &dyn Fn(&Tree, usize, &str) -> f32, stops: &mut Option<EntryStops>) -> bool {
        let text = chat.typed.as_str();
        let places: Vec<(usize, f32)> = text.char_indices().map(|(i, _)| i).chain([text.len()]).map(|i| (i, caret_x(tree, self.typed, text.get(..i).unwrap_or("")))).collect();
        let x_of = |at: usize| places.iter().find(|(i, _)| *i == at).map_or(0.0, |&(_, x)| x);
        let (at, end) = (x_of(chat.caret_at), x_of(text.len()));
        // As a `TextEntry` scrolls to its cursor: the caret kept within the box, and no room
        // left after the text that more of it could fill.
        let view = tree.panels[self.run].rect.w;
        if view > 0.0 {
            if at + CARET_WIDTH - self.scroll > view {
                self.scroll = at + CARET_WIDTH - view;
            }
            if at < self.scroll {
                self.scroll = at;
            }
            self.scroll = self.scroll.min(end + CARET_WIDTH - view).max(0.0);
        }
        let line = tree.panels[self.typed].rect.h;
        let mut changed = tree.set_style(self.run, &format!("{RUN_STYLE} x: {:.1}px;", -self.scroll));
        changed |= tree.set_literal(self.typed, text);
        let (from, to) = chat.selection;
        changed |= tree.set_hidden(self.selection, from >= to);
        if from < to {
            let (x0, x1) = (x_of(from), x_of(to));
            changed |= tree.set_style(self.selection, &format!("x: {x0:.1}px; width: {:.1}px; height: {line:.1}px; vertical-align: middle; background-color: {SELECTION};", x1 - x0));
        }
        changed |= tree.set_hidden(self.caret, !chat.caret);
        changed |= tree.set_style(self.caret, &format!("x: {at:.1}px; width: {CARET_WIDTH}px; height: {line:.1}px; vertical-align: middle; background-color: white;"));
        *stops = chat.open.then_some(EntryStops { entry: self.entry, run: self.run, stops: places });
        changed |= tree.set_class(self.entry, "HasInput", !text.is_empty());
        changed |= tree.set_text(self.placeholder, if chat.team { "#SFUI_Settings_Chat_SayTeam" } else { "#SFUI_Settings_Chat_Say" });
        changed
    }
}

impl ChatView {
    /// The history's lines and the entry's text set up under `root` (the `CSGOHudChat` panel);
    /// `None` when the layout lacks them.
    pub fn new(tree: &mut Tree, root: usize) -> Option<ChatView> {
        let history = tree.find(root, "ChatHistory")?;
        let open_parts = ["ChatBGPanel", "ChatHistoryBG", "ChatHistoryText", "ChatTextEntry"].iter().filter_map(|id| tree.find(root, id)).collect();
        // The history's lines, as `#ChatHistoryText` lays its text out (`vertical-align:
        // bottom`): 18 px, 10 px in, the newest at the bottom of the box and the older above it,
        // the oldest cut at its top when too many.
        let view = tree.create(history, "Panel", Some("ChatLinesView"), &[], "width: 100%; height: 100%; overflow: squish clip;");
        let lines_panel = tree.create(view, "Panel", Some("ChatLines"), &[], "width: 100%; padding: 10px; vertical-align: bottom; flow-children: up;");
        let lines = (0..HISTORY).map(|_| tree.create(lines_panel, "Label", None, &["stratum-bold"], LINE_STYLE)).collect();
        // The text, then its selection over it and the caret, in a run the box cuts.
        let entry = tree.find(root, "ChatTextEntryBox").map(|entry| {
            tree.set_style(entry, "overflow: squish clip;");
            let run = tree.create(entry, "Panel", Some("ChatTypedRun"), &[], RUN_STYLE);
            let typed = tree.create(run, "Label", Some("ChatTyped"), &[], "vertical-align: middle;");
            let selection = tree.create(run, "Panel", Some("ChatSelection"), &[], "");
            let caret = tree.create(run, "Panel", Some("ChatCaret"), &[], "");
            // The `placeholder` attribute's label the layout already made (the team's text set
            // on it in turn); a second one would draw over it.
            let placeholder = tree.find(entry, "PlaceholderText").unwrap_or_else(|| tree.create(entry, "Label", Some("PlaceholderText"), &[], "vertical-align: middle;"));
            Entry { entry, run, typed, selection, caret, placeholder, scroll: 0.0 }
        });
        // The send button's label (a `TextButton`'s own), its text shrunk to the button where it
        // is wider (a long localization's, as Russian's).
        if let Some(button) = tree.find(root, "ChatSendButton")
            && let Some(label) = tree.panels[button].children.iter().copied().find(|&c| tree.panels[c].kind == "Label")
        {
            tree.set_style(label, "width: 100%; text-overflow: shrink;");
        }
        Some(ChatView { open_parts, view, lines, entry })
    }

    /// `chat` into the panels under `root`, CS2's texts localized by `localize`, `caret_x`
    /// placing a caret after a text in a label; where its text lies goes to `places` while it
    /// is open. Whether anything changed.
    pub fn apply(&mut self, tree: &mut Tree, root: usize, chat: &Chat, localize: &dyn Fn(&str) -> Option<String>, caret_x: &dyn Fn(&Tree, usize, &str) -> f32, places: Places) -> bool {
        let Places { entry: stops, history: labels } = places;
        let lines = if chat.open { &chat.history } else { &chat.shown };
        let shown = chat.open || !lines.is_empty();
        // `CSGOHudChat` is collapsed until its code shows it.
        let mut changed = tree.set_style(root, if shown { "visibility: visible;" } else { "" });
        labels.clear();
        if !shown {
            *stops = None;
            return changed;
        }
        for &part in &self.open_parts {
            if tree.panels[part].id.as_deref() == Some("ChatTextEntry") {
                changed |= tree.set_style(part, if chat.open { "" } else { "opacity: 0;" });
            } else {
                changed |= tree.set_hidden(part, !chat.open);
            }
        }
        // Label 0 is the newest line. Closed, the lines over the world are shadowed with CS2's
        // `text-shadow-basic`, the box's backgrounds being hidden.
        for (k, &label) in self.lines.iter().enumerate() {
            let line = lines.len().checked_sub(k + 1).and_then(|n| lines.get(n));
            changed |= tree.set_hidden(label, line.is_none());
            changed |= tree.set_class(label, "text-shadow-basic", !chat.open);
            if let Some(line) = line {
                // Uncoloured text is the label's colour (`Label`'s `baseText`).
                let default = tree.panels[label].style.color;
                changed |= tree.set_runs(label, line.runs(localize, default));
                if chat.open {
                    labels.insert(0, LabelStops { label, tag: line.id, clip: self.view });
                }
            }
        }
        match &mut self.entry {
            Some(entry) => changed |= entry.apply(tree, chat, caret_x, stops),
            None => *stops = None,
        }
        changed
    }
}

/// Where the open chat's text lies, for the mouse: the entry's caret places, and the history's
/// lines (top first, tagged with their numbers).
pub struct Places<'a> {
    pub entry: &'a mut Option<EntryStops>,
    pub history: &'a mut Vec<LabelStops>,
}

/// A history line's own style: `#ChatHistoryText`'s text.
const LINE_STYLE: &str = "width: 100%; font-size: 18px; letter-spacing: 0px;";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_codes_split_a_format_into_runs() {
        let grey = Color([0.8, 0.8, 0.8, 1.0]);
        let runs = format_runs(" \u{1}[ALL] \u{3}%s1 \u{8}[DEAD]\u{1}: %s2", &["Gordon".into(), "nt\u{3}".into()], Team::Ct, grey);
        let text: Vec<&str> = runs.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(text, ["[ALL] ", "Gordon ", "[DEAD]", ": nt"], "the arguments' own codes dropped");
        assert_eq!(runs[1].1, Color([0xA2 as f32 / 255.0, 0xC6 as f32 / 255.0, 1.0, 1.0]), "code 3 is the sender's team");
        assert_eq!(runs[3].1, Color::WHITE);
    }

    #[test]
    fn rarity_codes_and_no_code_leave_the_label_colour() {
        let grey = Color([0.8, 0.8, 0.8, 1.0]);
        let runs = format_runs(" \u{10}Player %s1 joined the Counter-Terrorists\n", &["Gordon".into()], Team::None, grey);
        assert_eq!(runs, [("Player Gordon joined the Counter-Terrorists".to_owned(), grey)]);
    }
}
