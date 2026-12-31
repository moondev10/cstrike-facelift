//! CS2's settings (`settings/settings.vxml` and its tabs' layouts) in the main menu's content
//! panel, as `settingsmenu.ts` shows them: the tabs, and on each its sections of rows — the
//! sliders (`CSGOSettingsSlider`, `settings_slider.vxml`) and drop-downs
//! (`CSGOSettingsEnumDropDown`) of console variables, and the key bindings
//! (`CSGOSettingsKeyBinder`, `settings_keybinder.vxml`) of the commands the game has. A row
//! shows when the game has its variable or command (the rest, CS2's own, are left out with the
//! sections they empty); moving a slider, typing its value or picking an option sets the
//! variable; a binding clicked waits for a key (Esc gives up) and binds it in place of the
//! command's keys, its cross unbinds them.

use cs2_panorama::Document;
use cs2_panorama::css::PanelState;
use cs2_panorama::layout::Node;
use cs2_panorama::tree::{DROPDOWN_LABEL, Tree};
use cs2_panorama::ui::Event;
use gs_fs::FileSystem;

use crate::crosshair_code::{self, Crosshair};
use crate::spray::Spray;

pub const LAYOUT: &str = "panorama/layout/settings/settings.vxml";
const SLIDER: &str = "panorama/layout/settings/settings_slider.vxml";
const KEY_BINDER: &str = "panorama/layout/settings/settings_keybinder.vxml";

/// CS2's bound commands the game has, and the game's for them (`+left` strafes in CS2; its
/// inspect is on the flashlight's command, F's in both games, which with the layer on inspects
/// the gun as `+lookatweapon` does).
const BINDS: &[(&str, &str)] = &[
    ("+forward", "+forward"),
    ("+back", "+back"),
    ("+left", "+moveleft"),
    ("+right", "+moveright"),
    ("+sprint", "+speed"),
    ("+duck", "+duck"),
    ("+jump", "+jump"),
    ("+use", "+use"),
    ("+attack", "+attack"),
    ("+attack2", "+attack2"),
    ("+reload", "+reload"),
    ("invprev", "invprev"),
    ("invnext", "invnext"),
    ("lastinv", "lastinv"),
    ("drop", "drop"),
    ("+lookatweapon", "impulse 100"),
    ("switchhands", "switchhands"),
    ("buymenu", "buy"),
    ("autobuy", "autobuy"),
    ("rebuy", "rebuy"),
    ("slot1", "slot1"),
    ("slot2", "slot2"),
    ("slot3", "slot3"),
    ("slot4", "slot4"),
    ("slot5", "slot5"),
    ("+spray_menu", "impulse 201"),
    ("+showscores", "+showscores"),
    ("teammenu", "chooseteam"),
    ("toggleconsole", "toggleconsole"),
    ("radio1", "radio1"),
    ("radio2", "radio2"),
    ("radio3", "radio3"),
    ("messagemode", "messagemode"),
    ("messagemode2", "messagemode2"),
    ("+voicerecord", "+voicerecord"),
];

/// The bound commands (of the game's) that another does the same as: its keys are theirs too.
const SAME: &[(&str, &str)] = &[("impulse 100", "+lookatweapon")];

/// The keys bound to `command` and to what does the same, by the keys bound to a command.
pub(crate) fn keys_of(command: &str, keys: &dyn Fn(&str) -> Vec<String>) -> Vec<String> {
    let same = SAME.iter().filter(|(own, _)| *own == command).flat_map(|(_, same)| keys(same));
    keys(command).into_iter().chain(same).collect()
}

/// The tabs: their radio button and layout.
pub const TABS: [(&str, &str); 5] = [
    ("VideoRadio", "panorama/layout/settings/settings_video.vxml"),
    ("AudioRadio", "panorama/layout/settings/settings_audio.vxml"),
    ("GameRadio", "panorama/layout/settings/settings_game.vxml"),
    ("KBMouseRadio", "panorama/layout/settings/settings_kbmouse.vxml"),
    ("CrosshairRadio", "panorama/layout/settings/settings_crosshair.vxml"),
];
/// The tab shown first.
const FIRST_TAB: usize = 3;

/// The tokens settings adds of the original's.
pub fn tokens() -> Vec<&'static str> {
    let mut out = crate::legacy::tokens();
    out.push(RENDERER_LABEL);
    out.sort_unstable();
    out.dedup();
    out
}

/// The crosshair preview's backgrounds (`SettingsMenuShared.ChangeBackground`'s classes).
const BACKDROPS: &[&str] = &["bkg-dust2", "bkg-nuke", "bkg-mirage", "bkg-ancient", "bkg-anubis", "bkg-cache", "bkg-inferno"];

/// The variable of the music kit chosen (its name, `valve_cs2_01`; empty for none), a drop-down
/// at the head of CS2's music section, its options filled by [`Settings::set_music_kits`]
/// [not CS2's: its kit is the inventory's]; and the interface's sound its choice plays: the
/// kit's preview.
pub const MUSIC_KIT: &str = "cs2_music_kit";
const MUSIC_SECTION: &str = "SettingsMusicSettings";
const NO_KIT: &str = "#CS2Port_MusicKit_Off";
const KIT_PREVIEW: &str = "Music.MVPPreview.";

/// The video backend's row label (the original's video page's).
pub const RENDERER_LABEL: &str = "#GameUI_Renderer";

/// The video setup the video tab offers and changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Video {
    /// The modes (width, height) and the one running.
    pub modes: Vec<(i32, i32)>,
    pub mode: (i32, i32),
    pub windowed: bool,
    /// The running backend, and every one with its label.
    pub renderer: String,
    pub renderers: Vec<(String, String)>,
}

/// The video tab's own rows: the mode, the window, the backend, and the apply button.
#[derive(Default)]
struct VideoRows {
    resolution: Option<usize>,
    display: Option<usize>,
    renderer: Option<usize>,
    apply: Option<usize>,
    bar: Option<usize>,
    /// The setup running, and the one picked.
    running: Video,
    picked: Video,
}

/// What settings shows that the game has nothing for: the search, the new settings, the video
/// page's map preview, the reset and apply bars.
const LEFT_OUT: &[&str] = &["SearchRadio", "PromotedSettingsRadio", "advanced_video", "AdvancedVideoSettingsRadio"];
const LEFT_OUT_CLASSES: &[&str] = &["content-controls-actions-bar"];

/// A section of the plugin's own switches (variables on at 1, off at 0), choices and sliders in
/// a tab, after one of CS2's sections, with a jump to it after that one's.
#[derive(Debug)]
pub struct Switches {
    /// The CS2 section (its panel's id) it follows, and its own panel's id.
    pub after: &'static str,
    pub id: &'static str,
    pub title: &'static str,
    /// A line under the title.
    pub note: &'static str,
    /// The variables and their labels.
    pub rows: &'static [(&'static str, &'static str)],
    /// The variables picked from options, after the switches.
    pub choices: &'static [Choice],
    /// The variables on sliders, after those.
    pub sliders: &'static [Slider],
}

/// A variable on a slider: its label, its range and the decimals shown.
#[derive(Debug)]
pub struct Slider {
    pub cvar: &'static str,
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    pub decimals: usize,
}

/// A variable picked from options: its label, and the options' text and value.
#[derive(Debug)]
pub struct Choice {
    pub cvar: &'static str,
    pub label: &'static str,
    pub options: &'static [(&'static str, &'static str)],
}

/// The class of a [`Switches`]' note (kept, though no row).
pub(crate) const NOTE: &str = "switches-note";

/// The id of tab `n`'s panel.
fn tab_id(n: usize) -> String {
    format!("SettingsTab{n}")
}

/// Settings' layout, its tabs' in `SettingsMenuContent` and its controls' own (`slider`)
/// loaded into them, the plugin's `switches` added, the drop-downs made Panorama's `DropDown`s.
pub fn node(settings: Node, tabs: Vec<Node>, slider: &Node, key_binder: &Node, preview_controls: &Node, switches: &[Switches]) -> Node {
    let mut root = settings;
    if let Some(content) = find(&mut root, "SettingsMenuContent") {
        for (n, mut tab) in tabs.into_iter().enumerate() {
            tab.attrs.retain(|(k, _)| k != "id");
            tab.attrs.push(("id".to_owned(), tab_id(n)));
            content.children.push(tab);
        }
    }
    if let Some(list) = find(&mut root, MUSIC_SECTION).and_then(|s| s.children.iter_mut().find(|c| c.attr("class").is_some_and(|k| k.contains("top-bottom-flow")))) {
        let row = crate::legacy::Row { section: MUSIC_SECTION, label: "#LoadoutSlot_MusicKit", kind: crate::legacy::Kind::Choice(MUSIC_KIT, &[(NO_KIT, "")]) };
        list.children.splice(0..0, crate::legacy::nodes(&row));
    }
    // The original's options CS2's lack, at the end of their sections; the video backend
    // beside the display mode, which offers no borderless window.
    for row in crate::legacy::ROWS {
        if let Some(section) = find(&mut root, row.section) {
            let list = match section.children.iter().position(|c| c.attr("class").is_some_and(|k| k.split_whitespace().any(|k| k == "top-bottom-flow"))) {
                Some(k) => &mut section.children[k],
                None => section,
            };
            list.children.extend(crate::legacy::nodes(row));
        }
    }
    for s in switches {
        let mut rows = vec![crate::legacy::node("Label", &[("text", s.note), ("class", NOTE), ("style", "width: 100%; padding-bottom: 16px;")], Vec::new())];
        for &(cvar, label) in s.rows {
            rows.extend(crate::legacy::nodes(&crate::legacy::Row { section: s.id, label, kind: crate::legacy::Kind::Choice(cvar, crate::legacy::YES_NO) }));
        }
        for c in s.choices {
            rows.extend(crate::legacy::nodes(&crate::legacy::Row { section: s.id, label: c.label, kind: crate::legacy::Kind::Choice(c.cvar, c.options) }));
        }
        for v in s.sliders {
            rows.extend(crate::legacy::nodes(&crate::legacy::Row { section: s.id, label: v.label, kind: crate::legacy::Kind::Slider(v.cvar, v.min, v.max, v.decimals) }));
        }
        let title = crate::legacy::node("Panel", &[("class", "SettingsSectionTitleContianer")], vec![crate::legacy::node("Label", &[("class", "SettingsSectionTitleLabel"), ("text", s.title)], Vec::new())]);
        let section = crate::legacy::node("Panel", &[("id", s.id), ("class", "SettingsBackground")], vec![title, crate::legacy::node("Panel", &[("class", "top-bottom-flow full-width")], rows)]);
        insert_after(&mut root, &|c| c.attr("id") == Some(s.after), &|_| section.clone());
        let call = format!("ScrollToId('{}')", s.after);
        insert_after(&mut root, &|c| c.attr("onactivate").is_some_and(|a| a.contains(&call)), &|jump| {
            let mut jump = jump.clone();
            for (k, v) in &mut jump.attrs {
                if k == "onactivate" {
                    *v = format!("SettingsMenuShared.ScrollToId('{}')", s.id);
                }
            }
            for label in jump.children.iter_mut().filter(|c| c.kind == "Label") {
                label.attrs.retain(|(k, _)| k != "text");
                label.attrs.push(("text".to_owned(), s.title.to_owned()));
            }
            jump
        });
    }
    if let Some(bkg) = find(&mut root, "XhairBkg") {
        bkg.attrs.retain(|(k, _)| k != "class");
        bkg.attrs.push(("class".to_owned(), format!("map-background {}", BACKDROPS[0])));
    }
    if let Some(mode) = find(&mut root, "DisplayModeEnum") {
        mode.children.retain(|o| o.attr("value") != Some("2"));
    }
    if let Some(section) = find(&mut root, "SettingsVideo")
        && let Some(list) = section.children.iter_mut().find(|c| c.attr("class").is_some_and(|k| k.contains("top-bottom-flow")))
    {
        let renderer = Node {
            kind: "Panel".to_owned(),
            attrs: vec![("class".to_owned(), "SettingsMenuDropdownContainer".to_owned())],
            children: vec![
                Node { kind: "Label".to_owned(), attrs: vec![("text".to_owned(), RENDERER_LABEL.to_owned()), ("class".to_owned(), "half-width".to_owned())], children: Vec::new() },
                Node { kind: "CSGOSettingsEnumDropDown".to_owned(), attrs: vec![("class".to_owned(), "PopupButton White".to_owned()), ("id".to_owned(), "RendererEnum".to_owned())], children: Vec::new() },
            ],
        };
        list.children.insert(0, renderer);
        list.children.insert(1, Node { kind: "Panel".to_owned(), attrs: vec![("class".to_owned(), "horizontal-separator".to_owned())], children: Vec::new() });
    }
    walk(&mut root, &mut |n| match n.kind.as_str() {
        "CSGOSettingsSlider" => n.load(slider.clone()),
        // A binding is clicked as a whole.
        "CSGOSettingsKeyBinder" => {
            n.load(key_binder.clone());
            n.attrs.push(("onactivate".to_owned(), String::new()));
        }
        "CSGOSettingsEnumDropDown" | "CCSGOSettingsEnumDropDownBind" => n.kind = "DropDown".to_owned(),
        "CrosshairPreviewControls" => n.load(preview_controls.clone()),
        _ => {}
    });
    root
}

/// The layouts settings needs, besides its own and its tabs': the slider's, the key binder's,
/// the crosshair preview's controls'.
pub const CONTROLS: [&str; 3] = [SLIDER, KEY_BINDER, PREVIEW_CONTROLS];
const PREVIEW_CONTROLS: &str = "panorama/layout/crosshairpreview.vxml";

fn find<'a>(n: &'a mut Node, id: &str) -> Option<&'a mut Node> {
    if n.attr("id") == Some(id) {
        return Some(n);
    }
    n.children.iter_mut().find_map(|c| find(c, id))
}

/// Puts `make(panel)` after the first panel under `n` that `is` picks; whether there was one.
fn insert_after(n: &mut Node, is: &dyn Fn(&Node) -> bool, make: &dyn Fn(&Node) -> Node) -> bool {
    if let Some(k) = n.children.iter().position(is) {
        let new = make(&n.children[k]);
        n.children.insert(k + 1, new);
        return true;
    }
    n.children.iter_mut().any(|c| insert_after(c, is, make))
}

fn walk(n: &mut Node, f: &mut impl FnMut(&mut Node)) {
    f(n);
    for c in &mut n.children {
        walk(c, f);
    }
}

/// A row's control.
enum Control {
    /// (`gain`: an `audiogain` one, whose place is the square root of the volume it sets.)
    Slider { slider: usize, value: usize, min: f32, max: f32, invert: bool, percent: bool, gain: bool, precision: usize },
    Enum { dropdown: usize, values: Vec<String> },
    /// A key binding: the binder, its key's label and box, its cross; index in
    /// [`Settings::binds`].
    Bind { binder: usize, label: usize, container: usize, clear: Option<usize>, bind: usize },
    /// A variable typed in.
    Text { entry: usize },
    /// The mouse's reversal (`bindkey="mouse_y"`: `pitch` or `!pitch`): `m_pitch`'s sign.
    Pitch { dropdown: usize },
}

struct Row {
    /// Index in [`Settings::cvars`] (a binding's row has none: the game has its command).
    cvar: Option<usize>,
    control: Control,
    /// The panels it takes: the row and the separator after it.
    panels: Vec<usize>,
    /// Its section.
    section: Option<usize>,
}

/// A tab's button scrolling to a section (`SettingsMenuShared.ScrollToId`).
struct Jump {
    button: usize,
    section: usize,
}

/// Settings in a document.
pub struct Settings {
    /// The content panel it slides into.
    content: usize,
    tabs: Vec<(usize, usize)>,
    rows: Vec<Row>,
    /// Every section, and the jumps to them.
    sections: Vec<usize>,
    jumps: Vec<Jump>,
    /// The variables its rows set, and their values as last told.
    pub cvars: Vec<String>,
    values: Vec<Option<String>>,
    /// The commands its bindings bind, and the keys bound to each.
    pub binds: Vec<String>,
    keys: Vec<Vec<String>>,
    /// The binding waiting for a key.
    waiting: Option<usize>,
    video: VideoRows,
    spray: Spray,
    /// The crosshair preview and its tab's own; the preview's background and the one shown.
    preview: Option<usize>,
    xhair: Xhair,
    backdrop: Option<usize>,
    backdrop_at: usize,
    open: bool,
}

/// The crosshair tab's rows only some styles show (`SettingsMenuCrosshairSettings
/// .OnCrosshairStyleChange`), by id (their separators' ids end in `Separator`).
const STYLE_ROWS: [&str; 12] = [
    "XhairCenterDot",
    "XhairGap",
    "XhairClassicGap",
    "XhairLength",
    "XhairTStyle",
    "XhairDynamicSpreadDist",
    "XhairClassicSplitDist",
    "XhairClassicSplitInnerAlpha",
    "XhairClassicSplitOuterAlpha",
    "XhairClassicSplitRatio",
    "XhairOutlineColorPicker",
    "XhairStaticQuadSplitRatio",
];

/// The rows style `style` shows, of [`STYLE_ROWS`].
fn style_rows(style: i32) -> &'static [&'static str] {
    match style {
        0 => &["XhairCenterDot", "XhairGap", "XhairLength", "XhairTStyle", "XhairDynamicSpreadDist"],
        1 => &["XhairCenterDot", "XhairDynamicSpreadDist"],
        2 => &["XhairCenterDot", "XhairClassicGap", "XhairLength", "XhairTStyle", "XhairClassicSplitRatio", "XhairClassicSplitDist", "XhairClassicSplitInnerAlpha", "XhairClassicSplitOuterAlpha"],
        3 | 8 => &["XhairCenterDot", "XhairGap"],
        4 | 5 => &["XhairCenterDot", "XhairGap", "XhairLength", "XhairTStyle"],
        7 => &["XhairCenterDot", "XhairGap", "XhairLength", "XhairTStyle", "XhairDynamicSpreadDist"],
        9 => &["XhairCenterDot", "XhairGap", "XhairStaticQuadSplitRatio"],
        _ => &[],
    }
}

/// The variables of the crosshair's and its outline's colour boxes.
const COLOR_CVARS: [[&str; 3]; 2] = [["cl_crosshaircolor_r", "cl_crosshaircolor_g", "cl_crosshaircolor_b"], ["cl_crosshairoutline_r", "cl_crosshairoutline_g", "cl_crosshairoutline_b"]];

/// The dynamic preview button's label, on and off.
const DYNAMIC_PREVIEW: [&str; 2] = ["#GameUI_Xhair_DynamicPreview_Enabled", "#GameUI_Xhair_DynamicPreview_Disabled"];

/// The crosshair tab's own panels and state.
#[derive(Default)]
struct Xhair {
    /// [`STYLE_ROWS`] and their separators found: each panel and the row it is or follows.
    rows: Vec<(usize, &'static str)>,
    /// The colour boxes: the crosshair's, its outline's.
    boxes: [Option<usize>; 2],
    /// The dynamic preview's button and label, and whether it is on (`CCSGO_CrosshairPreview`
    /// starts it on).
    dynamic: Option<(usize, usize)>,
    animate: bool,
    /// The shapes the preview draws.
    params: Option<std::sync::Arc<cs2_panorama::display::CrosshairParams>>,
}

impl Settings {
    /// Settings as built in `doc` (under content panel `content`); the original's files in `fs`,
    /// CS2's names in `language`.
    pub fn new(doc: &mut Document, content: usize, fs: Option<FileSystem>, language: &str) -> Settings {
        let tree = &mut doc.tree;
        for id in LEFT_OUT {
            if let Some(p) = tree.find(content, id) {
                tree.set_hidden(p, true);
            }
        }
        for class in LEFT_OUT_CLASSES {
            for p in tree.listeners(content, class) {
                tree.set_hidden(p, true);
            }
        }
        // Panorama squishes what overflows its parent; here the settings' content (100% tall
        // under the tabs) and the video tab's column (fitting a scroll that fills it) would run
        // past the screen's bottom, the apply bar with them: they fill what is left instead.
        if let Some(p) = tree.find(0, "SettingsMenuContent") {
            tree.set_style(p, "height: fill-parent-flow( 1.0 );");
        }
        if let Some(p) = tree.find(content, "video_settings") {
            tree.set_style(p, "height: fill-parent-flow( 1.0 );");
        }
        // The video tab's mode, window and backend rows and its apply button; its other rows of
        // no variable (the display, the aspect ratio, the refresh rate) are left out.
        let video = VideoRows {
            resolution: tree.find(content, "ResolutionEnum"),
            display: tree.find(content, "DisplayModeEnum"),
            renderer: tree.find(content, "RendererEnum"),
            apply: tree.find(content, "BtnApplyVideoSettings"),
            bar: tree.find(content, "BtnApplyVideoSettings").and_then(|b| ancestor_with_class(tree, b, "content-controls-actions-bar")),
            ..VideoRows::default()
        };
        for id in ["SettingsRestoreKbMouse", "BtnDiscardVideoSettingChanges"] {
            if let Some(p) = tree.find(content, id) {
                tree.set_hidden(p, true);
            }
        }
        if let Some(apply) = video.apply {
            tree.panels[apply].attrs.retain(|(k, _)| k != "disabled");
        }
        let spray = Spray::new(tree, content, fs, language);
        // The rows filled here, of no variable of their own.
        let video_rows = [video.resolution, video.display, video.renderer, spray.list()];
        let mut cvars: Vec<String> = Vec::new();
        let mut rows = Vec::new();
        // Drop-downs of no variable (a key's binding) are left out, but the video tab's, the
        // spray's and the mouse's reversal.
        for i in 0..tree.panels.len() {
            if tree.panels[i].kind == "DropDown" && tree.attr(i, "convar").is_none() && is_under(tree, i, content) && !video_rows.contains(&Some(i)) {
                let row = tree.panels[i].parent.unwrap_or(i);
                if tree.attr(i, "bindkey") == Some("mouse_y") {
                    let k = cvar_index(&mut cvars, "m_pitch");
                    rows.push(Row { cvar: Some(k), control: Control::Pitch { dropdown: i }, panels: row_panels(tree, row), section: ancestor_with_class(tree, row, "SettingsBackground") });
                } else {
                    tree.set_hidden(row, true);
                }
            }
        }

        let tabs: Vec<(usize, usize)> = TABS.iter().enumerate().filter_map(|(n, (radio, _))| Some((tree.find(content, radio)?, tree.find(content, &tab_id(n))?))).collect();
        let mut binds: Vec<String> = Vec::new();
        for i in 0..tree.panels.len() {
            if !is_under(tree, i, content) {
                continue;
            }
            if tree.panels[i].kind == "CSGOSettingsKeyBinder" {
                // CS2's commands as the game's; the original's own as they are.
                let legacy = tree.attr(i, "legacy").is_some();
                let command = tree.attr(i, "bind").and_then(|b| if legacy { Some(b) } else { BINDS.iter().find(|(cs2, _)| *cs2 == b).map(|(_, own)| *own) }).map(str::to_owned);
                let (Some(command), Some(label), Some(container)) = (command, tree.find(i, "value"), tree.find(i, "BindingLabelContainer")) else { continue };
                if let (Some(title), Some(text)) = (tree.find(i, "title"), tree.attr(i, "text").map(str::to_owned)) {
                    tree.set_text(title, &text);
                }
                binds.push(command);
                let control = Control::Bind { binder: i, label, container, clear: tree.find(i, "clearkeybinding"), bind: binds.len() - 1 };
                rows.push(Row { cvar: None, control, panels: row_panels(tree, i), section: ancestor_with_class(tree, i, "SettingsBackground") });
                continue;
            }
            let Some(cvar) = tree.attr(i, "convar").map(str::to_owned) else { continue };
            let control = match tree.panels[i].kind.as_str() {
                "CSGOSettingsSlider" => {
                    let (Some(slider), Some(value)) = (tree.find(i, "Slider"), tree.find(i, "Value")) else { continue };
                    for id in ["Toggle", "MusicPreviewBtn"] {
                        if let Some(p) = tree.find(i, id) {
                            tree.set_hidden(p, true);
                        }
                    }
                    if let (Some(title), Some(text)) = (tree.find(i, "Title"), tree.attr(i, "text").map(str::to_owned)) {
                        tree.set_text(title, &text);
                    }
                    let num = |k: &str, d: f32| tree.attr(i, k).and_then(|v| v.parse().ok()).unwrap_or(d);
                    let percent = tree.attr(i, "percentage") == Some("true");
                    Control::Slider { slider, value, min: num("min", 0.0), max: num("max", 1.0), invert: tree.attr(i, "invert") == Some("true"), percent, gain: is_gain(&cvar, tree.attr(i, "audiogain")), precision: num("displayprecision", 2.0) as usize }
                }
                "DropDown" => {
                    let values = tree.panels[i].children.iter().filter_map(|&c| tree.attr(c, "value").map(str::to_owned)).collect();
                    Control::Enum { dropdown: i, values }
                }
                "TextEntry" => Control::Text { entry: i },
                _ => continue,
            };
            // A drop-down's row is its container (the title beside it); a slider is its row, or
            // the container it is alone in.
            let parent = tree.panels[i].parent.unwrap_or(i);
            let alone = tree.panels[parent].classes.iter().any(|c| c == "SettingsMenuDropdownContainer") && tree.panels[parent].children.len() == 1;
            let row = if matches!(control, Control::Enum { .. } | Control::Text { .. }) || alone { parent } else { i };
            let section = ancestor_with_class(tree, row, "SettingsBackground");
            let k = cvar_index(&mut cvars, &cvar);
            rows.push(Row { cvar: Some(k), control, panels: row_panels(tree, row), section });
        }
        // CS2's HUD edge placement has no counterpart.
        for i in 0..tree.panels.len() {
            if tree.attr(i, "onactivate").is_some_and(|a| a.contains("ShowHudEdgePositions")) {
                tree.set_hidden(i, true);
            }
        }
        let sections = tree.listeners(content, "SettingsBackground");
        // A section's rows of controls the game has nothing for (key bindings, colours, CS2's
        // own panels) are left out.
        let mut kept: Vec<usize> = rows.iter().flat_map(|r: &Row| r.panels.iter().copied()).collect();
        for d in video_rows.into_iter().flatten() {
            if let Some(row) = tree.panels[d].parent {
                kept.extend(row_panels(tree, row));
            }
        }
        // The crosshair's colour rows: their buttons show the colours.
        for id in ["XhairColorPicker", "XhairOutlineColorPicker"] {
            if let Some(row) = tree.find(content, id) {
                kept.extend(row_panels(tree, row));
            }
        }
        for name in COLOR_CVARS.iter().flatten().chain(&Spray::CVARS).chain(&crosshair_code::CVARS) {
            cvar_index(&mut cvars, name);
        }
        for &s in &sections {
            for list in std::iter::once(s).chain(tree.listeners(s, "top-bottom-flow")) {
                for c in tree.panels[list].children.clone() {
                    let keep = |k: &String| k == "SettingsSectionTitleContianer" || k == "top-bottom-flow" || k == "crosshair-editor" || k == NOTE;
                    if !kept.contains(&c) && !tree.panels[c].classes.iter().any(keep) {
                        tree.set_hidden(c, true);
                    }
                }
            }
        }
        let jumps = (0..tree.panels.len())
            .filter_map(|button| {
                let call = tree.attr(button, "onactivate")?;
                let id = call.split_once("ScrollToId('")?.1.split_once('\'')?.0;
                Some(Jump { button, section: tree.find(content, id)? })
            })
            .collect();
        let keys = vec![Vec::new(); binds.len()];
        // The crosshair preview fills its editor; CS2 draws it in the middle.
        let preview = tree.find(content, "CrosshairEditorPreview");
        if let Some(p) = preview {
            tree.set_style(p, "width: 100%; height: 100%;");
        }
        let backdrop = tree.find(content, "XhairBkg");
        let xhair = Xhair {
            rows: STYLE_ROWS.iter().flat_map(|&id| [tree.find(content, id), tree.find(content, &format!("{id}Separator"))].into_iter().flatten().map(move |p| (p, id))).collect(),
            boxes: ["XhairColorDisplayBox", "XhairOutlineColorDisplayBox"].map(|id| tree.find(content, id)),
            dynamic: tree.find(content, "DynamicPreview").zip(tree.find(content, "DynamicPreviewLabel")),
            animate: true,
            params: None,
        };
        let mut s = Settings { content, tabs, rows, sections, jumps, cvars, values: Vec::new(), binds, keys, waiting: None, video, spray, preview, xhair, backdrop, backdrop_at: 0, open: false };
        s.show_tab(doc, FIRST_TAB);
        s.set_values(doc, vec![None; s.cvars.len()]);
        s
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Slides settings in or out (`mainmenu.ts`'s classes: the pause bar goes while it shows).
    pub fn set_open(&mut self, doc: &mut Document, open: bool) {
        self.open = open;
        doc.tree.set_class(self.content, "mainmenu-content--animate", true);
        doc.tree.set_class(self.content, "mainmenu-content--offscreen", !open);
        doc.tree.set_class(0, "mainmenu-content--open", open);
        doc.touch(self.content);
        doc.touch(0);
    }

    fn show_tab(&mut self, doc: &mut Document, n: usize) {
        for (k, &(radio, tab)) in self.tabs.iter().enumerate() {
            doc.tree.set_hidden(tab, k != n);
            doc.tree.set_class(tab, "Active", k == n);
            if k == n {
                cs2_panorama::ui::select_radio(doc, radio);
            }
        }
        doc.touch(self.content);
    }

    /// The game's values of [`Settings::cvars`]: rows without one are left out, the others show
    /// theirs.
    pub fn set_values(&mut self, doc: &mut Document, values: Vec<Option<String>>) {
        for row in &self.rows {
            let Some(cvar) = row.cvar else { continue };
            let value = values.get(cvar).cloned().flatten();
            for &p in &row.panels {
                doc.tree.set_hidden(p, value.is_none());
            }
            let Some(v) = value else { continue };
            match &row.control {
                Control::Slider { slider, value, min, max, invert, percent, gain, precision } => {
                    let x: f32 = v.trim().parse().unwrap_or(*min);
                    let x = if *gain { x.max(0.0).sqrt() } else { x };
                    let mut t = if max > min { (x - min) / (max - min) } else { 0.0 };
                    if *invert {
                        t = 1.0 - t;
                    }
                    doc.tree.set_value(*slider, t);
                    doc.tree.set_literal(*value, &shown(x, *percent, *precision));
                }
                Control::Enum { dropdown, values: options } => {
                    let x: Option<f32> = v.trim().parse().ok();
                    let k = options.iter().position(|o| *o == v.trim() || (x.is_some() && o.parse::<f32>().ok() == x));
                    if let Some(k) = k {
                        cs2_panorama::ui::choose(doc, *dropdown, k);
                    }
                }
                Control::Text { entry } => {
                    // Not while it is typed in.
                    if !doc.tree.has_state(*entry, PanelState::Focus) {
                        doc.tree.set_literal(*entry, &v);
                    }
                }
                Control::Pitch { dropdown } => {
                    let reversed = v.trim().parse::<f32>().is_ok_and(|p| p < 0.0);
                    cs2_panorama::ui::choose(doc, *dropdown, usize::from(reversed));
                }
                Control::Bind { .. } => {}
            }
        }
        self.crosshair_rows(doc, &values);
        self.spray.set_values(doc, &|name| self.cvars.iter().position(|c| c == name).and_then(|k| values.get(k).cloned().flatten()));
        // Sections with no rows left go too, with their jumps (the video tab's own rows stay).
        let video: Vec<usize> = [self.video.resolution, self.video.display, self.video.renderer, self.preview].into_iter().flatten().filter_map(|d| ancestor_with_class(&doc.tree, d, "SettingsBackground")).collect();
        for &s in &self.sections {
            let shown = video.contains(&s) || self.rows.iter().any(|r| r.section == Some(s) && r.cvar.is_none_or(|c| values.get(c).is_some_and(Option::is_some)));
            doc.tree.set_hidden(s, !shown);
        }
        for j in &self.jumps {
            let hidden = doc.tree.panels[j.section].hidden;
            doc.tree.set_hidden(j.button, hidden);
        }
        self.values = values;
        doc.touch(self.content);
    }

    /// The music kits offered (each one's name and its name as shown), after none.
    pub fn set_music_kits(&mut self, doc: &mut Document, kits: &[(String, String)]) {
        let at = self.cvars.iter().position(|c| c == MUSIC_KIT);
        let Some((d, options)) = self.rows.iter_mut().filter(|r| at.is_some() && r.cvar == at).find_map(|r| if let Control::Enum { dropdown, values } = &mut r.control { Some((*dropdown, values)) } else { None }) else { return };
        // Texts that show as they are, but the first's.
        let texts: Vec<String> = std::iter::once(NO_KIT.to_owned()).chain(kits.iter().map(|(_, shown)| shown.clone())).collect();
        fill_options(doc, d, &texts);
        if let Some(&none) = cs2_panorama::ui::options(&doc.tree, d).first() {
            doc.tree.set_text(none, NO_KIT);
        }
        *options = std::iter::once(String::new()).chain(kits.iter().map(|(name, _)| name.clone())).collect();
        let values = std::mem::take(&mut self.values);
        self.set_values(doc, values);
    }

    /// The code of the crosshair as the game has it.
    pub fn crosshair_code(&self) -> String {
        Crosshair::from_cvars(&|name| self.value(name)?.trim().parse().ok()).encode()
    }

    /// The variables making the game's crosshair `crosshair`, with their values: those of its
    /// variables the game has.
    pub fn import(&self, crosshair: &Crosshair) -> Vec<(&'static str, String)> {
        crosshair_code::CVARS.into_iter().zip(crosshair.values()).filter(|(name, _)| self.value(name).is_some()).collect()
    }

    /// Variable `name`'s value, when the game has it.
    fn value(&self, name: &str) -> Option<&str> {
        self.values.get(self.cvars.iter().position(|c| c == name)?)?.as_deref()
    }

    /// While they are open: the spray's row brought to the spray picked; its file when it was
    /// picked just now, to be written.
    pub fn refresh(&mut self, doc: &mut Document, pano: &mut cs2_panorama::Panorama) -> Option<Vec<u8>> {
        if self.open { self.spray.refresh(doc, pano) } else { None }
    }

    /// The video setup: the modes, windows and backends offered, the running one shown; the
    /// apply button shows once another is picked.
    pub fn set_video(&mut self, doc: &mut Document, video: Video) {
        let v = &mut self.video;
        if v.running == video {
            return;
        }
        let modes: Vec<String> = video.modes.iter().map(|(w, h)| format!("{w} x {h}")).collect();
        let backends: Vec<String> = video.renderers.iter().map(|(_, label)| label.clone()).collect();
        for (dropdown, texts) in [(v.resolution, &modes), (v.renderer, &backends)] {
            if let Some(d) = dropdown {
                fill_options(doc, d, texts);
            }
        }
        if let Some(d) = v.resolution
            && let Some(k) = video.modes.iter().position(|&m| m == video.mode)
        {
            cs2_panorama::ui::choose(doc, d, k);
        }
        if let Some(d) = v.display {
            cs2_panorama::ui::choose(doc, d, usize::from(!video.windowed));
        }
        if let Some(d) = v.renderer
            && let Some(k) = video.renderers.iter().position(|(name, _)| name.eq_ignore_ascii_case(&video.renderer))
        {
            cs2_panorama::ui::choose(doc, d, k);
        }
        v.picked = video.clone();
        v.running = video;
        self.show_apply(doc);
    }

    /// The crosshair tab as `OnCrosshairStyleChange` leaves it for `values`: the rows of the
    /// style shown (of those with a variable), the outline's colour with an outline, the
    /// observed bot's crosshair with everyone's shown, the colour boxes in the colours, and the
    /// preview's `dynamic-crosshair` class (styles 0, 1, 2, 6).
    fn crosshair_rows(&self, doc: &mut Document, values: &[Option<String>]) {
        let value = |name: &str| self.cvars.iter().position(|c| c == name).and_then(|k| values.get(k).cloned().flatten()).and_then(|v| v.trim().parse::<f32>().ok());
        let style = value("cl_crosshairstyle").map_or(-1, |v| v as i32);
        let outline = value("cl_crosshair_drawoutline").is_some_and(|v| v as i32 != 0);
        let shown = style_rows(style);
        for &(p, id) in &self.xhair.rows {
            if id == "XhairOutlineColorPicker" {
                doc.tree.set_hidden(p, !outline);
            } else if !shown.contains(&id) {
                doc.tree.set_hidden(p, true);
            }
        }
        if value("cl_show_observer_crosshair").is_some_and(|v| v as i32 != 2) {
            for id in ["XhairObservedBotCrosshair", "XhairObservedBotCrosshairSeparator"] {
                if let Some(p) = doc.tree.find(self.content, id) {
                    doc.tree.set_hidden(p, true);
                }
            }
        }
        for (b, names) in self.xhair.boxes.iter().zip(COLOR_CVARS) {
            if let Some(b) = *b {
                let [r, g, bl] = names.map(|n| value(n).map_or(0, |v| v as i32));
                doc.tree.set_style(b, &format!("background-color: rgb({r}, {g}, {bl});"));
            }
        }
        if let Some(p) = self.preview {
            doc.tree.set_class(p, "dynamic-crosshair", matches!(style, 0 | 1 | 2 | 6));
        }
    }

    /// The shapes the crosshair preview draws (about its centre).
    pub fn set_crosshair(&mut self, doc: &mut Document, params: std::sync::Arc<cs2_panorama::display::CrosshairParams>) {
        let Some(preview) = self.preview else { return };
        if self.xhair.params.as_ref() == Some(&params) {
            return;
        }
        doc.tree.crosshair = Some((preview, std::sync::Arc::clone(&params)));
        self.xhair.params = Some(params);
        doc.touch(preview);
    }

    /// The crosshair preview's dynamic preview is on (`CCSGO_CrosshairPreview`: the dynamic
    /// styles open and close, the shot feedback shoots).
    pub fn dynamic_preview(&self) -> bool {
        self.xhair.animate
    }

    fn show_apply(&self, doc: &mut Document) {
        let pending = self.video.picked != self.video.running;
        if let Some(bar) = self.video.bar {
            doc.tree.set_hidden(bar, !pending);
        }
        doc.touch(self.content);
    }

    /// A pick on the video tab's own rows (`out`: the apply's console text); whether it was one.
    fn video_event(&mut self, doc: &mut Document, e: Event, out: &mut Vec<String>) -> bool {
        let v = &mut self.video;
        match e {
            Event::Chose(p, k) if Some(p) == v.resolution => {
                if let Some(&m) = v.running.modes.get(k) {
                    v.picked.mode = m;
                }
            }
            Event::Chose(p, k) if Some(p) == v.display => v.picked.windowed = k == 0,
            Event::Chose(p, k) if Some(p) == v.renderer => {
                if let Some((name, _)) = v.running.renderers.get(k) {
                    v.picked.renderer.clone_from(name);
                }
            }
            // As the original's video page applies: the mode, the backend and window, a restart.
            Event::Activated(p) if Some(p) == v.apply => {
                let c = &v.picked;
                out.push(format!("_setvideomode {} {} 32", c.mode.0, c.mode.1));
                out.push(format!("_setrenderer {} {}", c.renderer, if c.windowed { "windowed" } else { "fullscreen" }));
                out.push("_restart".to_owned());
            }
            _ => return false,
        }
        self.show_apply(doc);
        true
    }

    /// The keys bound to each of [`Settings::binds`] (as `bind` names them).
    pub fn set_keys(&mut self, doc: &mut Document, keys: Vec<Vec<String>>) {
        for row in &self.rows {
            if let Control::Bind { label, bind, .. } = row.control
                && Some(bind) != self.waiting
            {
                let shown = keys.get(bind).and_then(|k| k.first()).map_or_else(String::new, |k| k.to_uppercase());
                doc.tree.set_literal(label, &shown);
                doc.touch(label);
            }
        }
        self.keys = keys;
    }

    /// Whether a binding waits for a key.
    pub fn waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// The key pressed while a binding waits (`ESCAPE` gives up): what to unbind and bind.
    pub fn key(&mut self, doc: &mut Document, key: &str, out: &mut Vec<String>) {
        let Some(bind) = self.waiting.take() else { return };
        self.mark_waiting(doc, bind, false);
        if key.eq_ignore_ascii_case("ESCAPE") {
            self.set_keys(doc, self.keys.clone());
            return;
        }
        for old in self.keys.get(bind).into_iter().flatten() {
            out.push(format!("unbind \"{old}\""));
        }
        out.push(format!("bind \"{key}\" \"{}\"", self.binds[bind]));
    }

    fn mark_waiting(&self, doc: &mut Document, bind: usize, on: bool) {
        for row in &self.rows {
            if let Control::Bind { binder, container, bind: b, .. } = row.control
                && b == bind
            {
                cs2_panorama::ui::set_selected(doc, binder, on);
                doc.tree.set_class(container, "ActiveBindButton", on);
                doc.touch(binder);
            }
        }
    }

    /// An input event: the console text it runs (a variable set, keys bound), if any; whether
    /// settings took it.
    pub fn event(&mut self, doc: &mut Document, e: Event, out: &mut Vec<String>) -> bool {
        if let Event::Toggled(p, true) = e
            && let Some(n) = self.tabs.iter().position(|&(radio, _)| radio == p)
        {
            self.show_tab(doc, n);
            return true;
        }
        if self.video_event(doc, e, out) || self.spray.event(e, out) {
            return true;
        }
        // The dynamic preview turned on or off, its label telling which.
        if let (Event::Activated(p), Some((button, label))) = (e, self.xhair.dynamic)
            && p == button
        {
            self.xhair.animate = !self.xhair.animate;
            doc.tree.set_text(label, DYNAMIC_PREVIEW[usize::from(!self.xhair.animate)]);
            doc.touch(label);
            return true;
        }
        // The preview's arrows step through its backgrounds.
        if let (Event::Activated(p), Some(bkg)) = (e, self.backdrop)
            && let Some(step) = doc.tree.attr(p, "onactivate").and_then(|a| a.split_once("ChangeBackground(")).and_then(|(_, r)| r.split_once(')')).and_then(|(n, _)| n.trim().parse::<isize>().ok())
        {
            let n = BACKDROPS.len();
            let next = (self.backdrop_at as isize + step).rem_euclid(n as isize) as usize;
            doc.tree.set_class(bkg, BACKDROPS[self.backdrop_at], false);
            doc.tree.set_class(bkg, BACKDROPS[next], true);
            self.backdrop_at = next;
            doc.touch(bkg);
            return true;
        }
        // A jump scrolls its tab's scrolling panel to the section's top.
        if let Event::Toggled(p, true) | Event::Activated(p) = e
            && let Some(j) = self.jumps.iter().find(|j| j.button == p)
        {
            if let Some(scroller) = ancestor_with_class(&doc.tree, j.section, "vscroll") {
                let top = doc.tree.panels[j.section].rect.y - doc.tree.panels[scroller].rect.y + doc.tree.panels[scroller].scroll;
                doc.tree.panels[scroller].scroll = top.max(0.0);
                doc.touch(scroller);
            }
            return true;
        }
        let mut wait = None;
        for row in &self.rows {
            if let (Control::Bind { binder, clear, bind, .. }, Event::Activated(p)) = (&row.control, e) {
                if Some(p) == *clear {
                    out.extend(self.keys.get(*bind).into_iter().flatten().map(|k| format!("unbind \"{k}\"")));
                    return true;
                }
                if p == *binder {
                    wait = Some(*bind);
                    break;
                }
            }
        }
        if let Some(bind) = wait {
            if let Some(old) = self.waiting.replace(bind) {
                self.mark_waiting(doc, old, false);
            }
            self.mark_waiting(doc, bind, true);
            return true;
        }
        for row in &self.rows {
            let Some(name) = row.cvar.map(|c| &self.cvars[c]) else { continue };
            match (&row.control, e) {
                (Control::Slider { slider, value, min, max, invert, percent, gain, precision }, Event::Slid(p, t) | Event::SlideEnded(p, t)) if p == *slider => {
                    let t = if *invert { 1.0 - t } else { t };
                    let x = min + t * (max - min);
                    doc.tree.set_literal(*value, &shown(x, *percent, *precision));
                    doc.touch(*value);
                    if matches!(e, Event::SlideEnded(..)) {
                        out.push(if *gain { set(name, &format!("{:.4}", x * x)) } else { set(name, &format!("{x:.prec$}", prec = (*precision).max(2))) });
                    }
                    return true;
                }
                (Control::Slider { value, min, max, percent, gain, .. }, Event::Submitted(p)) if p == *value => {
                    let typed = doc.tree.panels[*value].text.clone().unwrap_or_default();
                    if let Ok(x) = typed.trim().trim_end_matches('%').parse::<f32>() {
                        let x = if *percent { x / 100.0 } else { x };
                        let x = x.clamp(min.min(*max), max.max(*min));
                        out.push(set(name, &if *gain { format!("{:.4}", x * x) } else { x.to_string() }));
                    }
                    return true;
                }
                (Control::Enum { dropdown, values }, Event::Chose(p, k)) if p == *dropdown => {
                    if let Some(v) = values.get(k) {
                        out.push(set(name, v));
                        if name == MUSIC_KIT && !v.is_empty() {
                            doc.tree.sounds.push(format!("{KIT_PREVIEW}{v}"));
                        }
                    }
                    return true;
                }
                (Control::Text { entry }, Event::Submitted(p)) if p == *entry => {
                    let typed = doc.tree.panels[*entry].text.clone().unwrap_or_default();
                    out.push(set(name, typed.trim()));
                    return true;
                }
                // Reversed: `m_pitch` negative, as the original's check box sets it.
                (Control::Pitch { dropdown }, Event::Chose(p, k)) if p == *dropdown => {
                    out.push(format!("m_pitch {}", if k == 1 { "-0.022" } else { "0.022" }));
                    return true;
                }
                _ => {}
            }
        }
        false
    }
}

/// Drop-down `d`'s options made `texts` (its first option's panel reused, more added).
pub(crate) fn fill_options(doc: &mut Document, d: usize, texts: &[String]) {
    let tree = &mut doc.tree;
    let mut options: Vec<usize> = tree.panels[d].children.iter().copied().filter(|&c| tree.panels[c].id.as_deref() != Some(DROPDOWN_LABEL)).collect();
    while options.len() < texts.len() {
        options.push(tree.create(d, "Label", None, &[], ""));
    }
    // Options wait hidden for the menu.
    for (k, &o) in options.iter().enumerate() {
        tree.set_hidden(o, true);
        tree.set_literal(o, texts.get(k).map_or("", String::as_str));
    }
    doc.touch(d);
}

/// `cvar`'s index in `cvars`, added at the end when new.
fn cvar_index(cvars: &mut Vec<String>, cvar: &str) -> usize {
    cvars.iter().position(|c| c == cvar).unwrap_or_else(|| {
        cvars.push(cvar.to_owned());
        cvars.len() - 1
    })
}

/// Slider of variable `cvar` sets a gain (CS2's `audiogain`: the variable is the square of the
/// slider's place [INFERENCE: its defaults are squares of whole tenths and twentieths, 0.04,
/// 0.16, 0.0225]); not the original's own `volume`, which its slider sets as it is.
fn is_gain(cvar: &str, attr: Option<&str>) -> bool {
    attr == Some("true") && cvar != "volume"
}

/// The console text setting variable `name` to `value`.
pub(crate) fn set(name: &str, value: &str) -> String {
    format!("{name} \"{value}\"")
}

/// The panels a row takes: it, and the separator after it.
pub(crate) fn row_panels(tree: &Tree, row: usize) -> Vec<usize> {
    let mut panels = vec![row];
    if let Some(parent) = tree.panels[row].parent {
        let siblings = &tree.panels[parent].children;
        if let Some(k) = siblings.iter().position(|&c| c == row)
            && let Some(&next) = siblings.get(k + 1)
            && tree.panels[next].classes.iter().any(|c| c == "horizontal-separator")
        {
            panels.push(next);
        }
    }
    panels
}

/// A slider's value as its box shows it: a percentage, or the number to its precision.
fn shown(x: f32, percent: bool, precision: usize) -> String {
    if percent { format!("{:.0}%", x * 100.0) } else { format!("{x:.precision$}") }
}

fn is_under(tree: &Tree, mut i: usize, above: usize) -> bool {
    loop {
        if i == above {
            return true;
        }
        match tree.panels[i].parent {
            Some(p) => i = p,
            None => return false,
        }
    }
}

fn ancestor_with_class(tree: &Tree, mut i: usize, class: &str) -> Option<usize> {
    loop {
        if tree.panels[i].classes.iter().any(|c| c == class) {
            return Some(i);
        }
        i = tree.panels[i].parent?;
    }
}
