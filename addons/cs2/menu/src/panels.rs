//! The plugins' panels on the pause menu (not CS2's: [`cs_plugin::PausePanel`]), where CS2's
//! pause menu has its scoreboard (left out here): a box each, its title and sections, a
//! section's title, its fields (CS2's text entries and drop-downs) and its buttons, which run
//! their console text with the fields' values; a plugin's settings a row each, set at once.

use crate::legacy::node;
use cs_plugin::{PanelField, PausePanel, Setting, SettingKind};
use cs2_panorama::Document;
use cs2_panorama::layout::Node;
use cs2_panorama::ui::Event;

/// The most fields side by side.
const FIELDS_A_ROW: usize = 2;

/// What a slider's number's id ends with.
const NUMBER: &str = "-number";

/// The panels' container (under `MainMenuInput`, shown in the pause menu only).
pub const ROOT: &str = "PluginPanels";

/// Their look [INFERENCE: CS2 has no such panel; its dark boxes and text sizes]: compact, under
/// the pause bar (which a 4:3 screen has over them), and the column scrolls (the wheel over it,
/// or its bar's thumb) where it is taller than the screen below its top.
pub const CSS: &str = "
#PluginPanels { flow-children: down; horizontal-align: left; vertical-align: top; margin-left: 48px; margin-top: 176px; width: 440px; max-height: 79%; overflow: squish scroll; }
#PluginPanels > .full-width { flow-children: down; }
#PluginPanels > VerticalScrollBar { width: 6px; height: 100%; horizontal-align: right; }
#PluginPanels > VerticalScrollBar > .ScrollThumb { width: 6px; min-height: 32px; background-color: #ffffff50; border-radius: 3px; }
.plugin-panel { flow-children: down; width: 100%; padding: 10px 18px 12px 14px; margin-bottom: 8px; background-color: #0d1015e8; border-radius: 4px; }
.plugin-panel__title { font-size: 18px; font-weight: bold; color: #ffffff; text-transform: uppercase; letter-spacing: 1px; }
.plugin-panel__section { flow-children: down; width: 100%; margin-top: 8px; }
.plugin-panel__section-title { font-size: 12px; color: #ffffff88; text-transform: uppercase; letter-spacing: 1px; margin-bottom: 2px; }
.plugin-panel__row { flow-children: right; width: 100%; margin-top: 4px; }
.plugin-panel__row TextEntry { width: fill-parent-flow( 1 ); height: 28px; padding: 3px 8px 3px 6px; margin-right: 6px; font-size: 13px; }
.plugin-panel__row TextEntry #PlaceholderText { font-size: 13px; }
.plugin-panel__row TextEntry.HasInput #PlaceholderText { visibility: collapse; }
.plugin-panel__row DropDown { width: fill-parent-flow( 1 ); margin: 0px 6px 0px 0px; }
.plugin-panel__row ToggleButton { vertical-align: center; margin-right: 10px; height: 28px; }
.plugin-panel__row ToggleButton Label { font-size: 13px; color: #ffffffcc; }
.plugin-panel__row DropDown.PopupButton Label, .plugin-panel__row DropDown.PopupButton:focus Label { font-size: 17px; margin: 4px 40px 2px 8px; }
.plugin-panel__row DropDown.PopupButton Image { height: 16px; }
.plugin-panel__button { height: 28px; padding-left: 12px; padding-right: 12px; margin-right: 6px; background-color: #ffffff18; border-radius: 2px; }
.plugin-panel__button:hover { background-color: #ffffff38; }
.plugin-panel__button:active { background-color: #ffffff10; }
.plugin-panel__button:disabled { background-color: #ffffff0c; }
.plugin-panel__button:disabled > Label { color: #ffffff40; }
.plugin-panel__button > Label { vertical-align: center; font-size: 13px; color: #ffffff; text-transform: uppercase; }
.plugin-panel__setting { height: 30px; }
.plugin-panel__label { width: 38%; vertical-align: center; font-size: 13px; color: #ffffffcc; text-overflow: ellipsis; white-space: nowrap; }
.plugin-panel__setting Slider { width: fill-parent-flow( 1 ); height: 22px; vertical-align: center; }
.plugin-panel__value { width: 52px; vertical-align: center; font-size: 13px; color: #ffffff; text-align: right; }
.plugin-panel__list-row { margin-top: 2px; }
.plugin-panel__list-row > .plugin-panel__button { width: 100%; height: 24px; margin-right: 0px; }
.plugin-panel__list-row > .plugin-panel__button > Label { text-transform: none; font-size: 13px; }
";

/// The panels as last built and their sections' controls.
pub struct Panels {
    root: usize,
    built: Vec<PausePanel>,
    /// The built panels' box (hidden once built again), and how many were built before.
    shown: Option<usize>,
    builds: usize,
    sections: Vec<Section>,
}

/// A section's controls: which panel and section it is, its fields, its buttons.
struct Section {
    at: (usize, usize),
    fields: Vec<Field>,
    buttons: Vec<usize>,
}

enum Field {
    Text(usize),
    /// A drop-down and its option picked.
    Choice { dropdown: usize, picked: usize },
    Toggle(usize),
    /// A setting's control; the label a slider's number is in.
    Setting { control: usize, number: Option<usize> },
}

impl Panels {
    pub fn new(root: usize) -> Panels {
        Panels { root, built: Vec::new(), shown: None, builds: 0, sections: Vec::new() }
    }

    /// The node of the container, with its scroll bar.
    pub fn node() -> Node {
        let bar = node("VerticalScrollBar", &[], vec![node("Panel", &[("class", "ScrollThumb")], Vec::new())]);
        node("Panel", &[("id", ROOT), ("class", "PauseMenuModeOnly")], vec![bar])
    }

    /// Shows `panels`: built again when their sections change, else their options filled.
    pub fn set(&mut self, doc: &mut Document, panels: Vec<PausePanel>) {
        if panels == self.built {
            return;
        }
        if !cs_plugin::panels_same_shape(&panels, &self.built) {
            self.build(doc, &panels);
        }
        for section in &mut self.sections {
            let (p, s) = section.at;
            let Some(fields) = panels.get(p).and_then(|p| p.sections.get(s)).map(|s| &s.fields) else { continue };
            let was = self.built.get(p).and_then(|p| p.sections.get(s)).map(|s| &s.fields);
            for (k, field) in section.fields.iter_mut().enumerate() {
                if let (Field::Setting { control, number }, Some(PanelField::Setting { setting, value })) = (&*field, fields.get(k)) {
                    let same = matches!(was.and_then(|f| f.get(k)), Some(PanelField::Setting { value: old, .. }) if old == value);
                    if !same && stand(doc, *control, setting) != *value {
                        put(doc, (*control, *number), setting, value);
                    }
                    continue;
                }
                let (Field::Choice { dropdown, picked }, Some(PanelField::Choice { options })) = (field, fields.get(k)) else { continue };
                let old = was.and_then(|f| f.get(k)).and_then(|f| match f {
                    PanelField::Choice { options } => Some(options),
                    PanelField::Text { .. } | PanelField::Toggle { .. } | PanelField::Setting { .. } => None,
                });
                if old == Some(options) {
                    continue;
                }
                // The pick kept by its text where it is still there.
                let name = old.and_then(|o| o.get(*picked));
                *picked = name.and_then(|n| options.iter().position(|o| o == n)).unwrap_or(0);
                crate::settings::fill_options(doc, *dropdown, options);
                cs2_panorama::ui::choose(doc, *dropdown, *picked);
            }
        }
        self.built = panels;
        self.refresh(doc);
        doc.touch(self.root);
        doc.changed(0);
    }

    /// Each button enabled while every value it takes is there.
    fn refresh(&self, doc: &mut Document) {
        for section in &self.sections {
            let (p, s) = section.at;
            let Some(spec) = self.built.get(p).and_then(|p| p.sections.get(s)) else { continue };
            let values = values(doc, section, spec);
            for (&b, button) in section.buttons.iter().zip(&spec.buttons) {
                let on = cs_plugin::panel_command(&button.command, &values).is_some();
                if doc.tree.has_state(b, cs2_panorama::css::PanelState::Disabled) == on {
                    cs2_panorama::ui::set_enabled(doc, b, on);
                    doc.touch(b);
                }
            }
        }
    }

    /// Hidden (a page over the menu) or not.
    pub fn set_hidden(&mut self, doc: &mut Document, hidden: bool) {
        if doc.tree.set_hidden(self.root, hidden) {
            doc.changed(0);
        }
    }

    /// The panels' panels for `panels`, in place of those built before.
    fn build(&mut self, doc: &mut Document, panels: &[PausePanel]) {
        if let Some(old) = self.shown.take() {
            doc.tree.set_hidden(old, true);
        }
        self.builds += 1;
        let id = |p: usize, s: usize, what: &str| format!("PluginPanel{}-{p}-{s}-{what}", self.builds);
        let label = |class: &str, text: &str| node("Label", &[("class", class), ("text", text)], Vec::new());
        let boxes = panels
            .iter()
            .enumerate()
            .map(|(p, panel)| {
                let mut children = vec![label("plugin-panel__title", &panel.title)];
                for (s, section) in panel.sections.iter().enumerate() {
                    let settings: Vec<Node> = section.fields.iter().enumerate().filter_map(|(k, f)| if let PanelField::Setting { setting, .. } = f { Some(setting_node(&id(p, s, &format!("f{k}")), setting)) } else { None }).collect();
                    let fields: Vec<Node> = section
                        .fields
                        .iter()
                        .enumerate()
                        .filter(|(_, f)| !matches!(f, PanelField::Setting { .. }))
                        .map(|(k, f)| match f {
                            PanelField::Text { placeholder } => node("TextEntry", &[("id", &id(p, s, &format!("f{k}"))), ("class", "SettingsTextEntry"), ("placeholder", placeholder), ("maxchars", "127")], Vec::new()),
                            PanelField::Choice { .. } => node("DropDown", &[("id", &id(p, s, &format!("f{k}"))), ("class", "PopupButton White")], Vec::new()),
                            PanelField::Setting { setting, .. } => setting_node("", setting),
                            PanelField::Toggle { label } => node("ToggleButton", &[("id", &id(p, s, &format!("f{k}"))), ("class", crate::view::TOGGLE), ("text", label)], Vec::new()),
                        })
                        .collect();
                    let buttons: Vec<Node> = section.buttons.iter().enumerate().map(|(k, b)| node("Button", &[("id", &id(p, s, &format!("b{k}"))), ("class", "plugin-panel__button")], vec![label("", &b.label)])).collect();
                    let mut rows = Vec::new();
                    if !section.title.is_empty() {
                        rows.push(label("plugin-panel__section-title", &section.title));
                    }
                    // Two fields a row.
                    let mut fields = fields.into_iter().peekable();
                    while fields.peek().is_some() {
                        rows.push(node("Panel", &[("class", "plugin-panel__row")], fields.by_ref().take(FIELDS_A_ROW).collect()));
                    }
                    rows.extend(settings);
                    // A list: one button a row, the row's width.
                    if section.list {
                        rows.extend(buttons.into_iter().map(|b: Node| node("Panel", &[("class", "plugin-panel__row plugin-panel__list-row")], vec![b])));
                    } else {
                        rows.push(node("Panel", &[("class", "plugin-panel__row")], buttons));
                    }
                    children.push(node("Panel", &[("class", "plugin-panel__section")], rows));
                }
                node("Panel", &[("class", "plugin-panel")], children)
            })
            .collect();
        let shown = doc.tree.insert(self.root, &node("Panel", &[("class", "full-width")], boxes));
        self.shown = Some(shown);
        self.sections.clear();
        for (p, panel) in panels.iter().enumerate() {
            for (s, section) in panel.sections.iter().enumerate() {
                let fields = (0..section.fields.len())
                    .filter_map(|k| {
                        let f = doc.tree.find(shown, &id(p, s, &format!("f{k}")))?;
                        Some(match &section.fields[k] {
                            PanelField::Text { .. } => Field::Text(f),
                            PanelField::Choice { .. } => Field::Choice { dropdown: f, picked: 0 },
                            PanelField::Toggle { .. } => Field::Toggle(f),
                            PanelField::Setting { setting, value } => {
                                let number = doc.tree.find(shown, &id(p, s, &format!("f{k}{NUMBER}")));
                                if let SettingKind::Choice(options) = &setting.kind {
                                    crate::settings::fill_options(doc, f, options);
                                }
                                put(doc, (f, number), setting, value);
                                Field::Setting { control: f, number }
                            }
                        })
                    })
                    .collect();
                let buttons = (0..section.buttons.len()).filter_map(|k| doc.tree.find(shown, &id(p, s, &format!("b{k}")))).collect();
                self.sections.push(Section { at: (p, s), fields, buttons });
            }
        }
        // Built empty: the options go in as they change.
        self.built = panels
            .iter()
            .map(|p| PausePanel {
                title: p.title.clone(),
                sections: p
                    .sections
                    .iter()
                    .map(|s| cs_plugin::PanelSection {
                        title: s.title.clone(),
                        fields: s.fields.iter().map(|f| if let PanelField::Choice { .. } = f { PanelField::Choice { options: Vec::new() } } else { f.clone() }).collect(),
                        buttons: s.buttons.clone(),
                        list: s.list,
                    })
                    .collect(),
            })
            .collect();
    }

    /// An event of input: the console text it runs; whether it was the panels'.
    pub fn event(&mut self, doc: &mut Document, e: Event, out: &mut Vec<String>) -> bool {
        let took = self.take(doc, e, out);
        if took {
            self.refresh(doc);
        }
        took
    }

    fn take(&mut self, doc: &mut Document, e: Event, out: &mut Vec<String>) -> bool {
        for section in &mut self.sections {
            let (p, s) = section.at;
            let Some(spec) = self.built.get(p).and_then(|p| p.sections.get(s)) else { continue };
            if let Event::Toggled(c, _) | Event::Slid(c, _) | Event::SlideEnded(c, _) | Event::Chose(c, _) | Event::Typed(c) | Event::Submitted(c) = e
                && let Some((number, PanelField::Setting { setting, value })) = section.fields.iter().zip(&spec.fields).find_map(|(f, field)| match f {
                    Field::Setting { control, number } if *control == c => Some((*number, field)),
                    _ => None,
                })
            {
                let now = stand(doc, c, setting);
                if let Some(number) = number {
                    doc.tree.set_literal(number, &now);
                    doc.touch(number);
                }
                if now != *value {
                    out.push(format!("{} \"{now}\"", setting.cvar));
                }
                return true;
            }
            // Enter in a typed field presses the first button.
            let pressed = match e {
                Event::Activated(b) => section.buttons.iter().position(|&x| x == b),
                Event::Submitted(entry) if section.fields.iter().any(|f| matches!(f, Field::Text(t) if *t == entry)) => Some(0),
                Event::Chose(d, k) => {
                    let Some(Field::Choice { picked, .. }) = section.fields.iter_mut().find(|f| matches!(f, Field::Choice { dropdown, .. } if *dropdown == d)) else { continue };
                    *picked = k;
                    return true;
                }
                Event::Typed(entry) if section.fields.iter().any(|f| matches!(f, Field::Text(t) if *t == entry)) => return true,
                Event::Toggled(t, _) if section.fields.iter().any(|f| matches!(f, Field::Toggle(x) if *x == t)) => return true,
                _ => None,
            };
            let Some(button) = pressed.and_then(|k| spec.buttons.get(k)) else { continue };
            if let Some(text) = cs_plugin::panel_command(&button.command, &values(doc, section, spec)) {
                out.push(text);
                if button.clears {
                    for f in &section.fields {
                        if let Field::Text(t) = f {
                            // Empty: its placeholder shows again.
                            doc.tree.set_literal(*t, "");
                            doc.tree.set_class(*t, "HasInput", false);
                            doc.touch(*t);
                        }
                    }
                }
            }
            return true;
        }
        false
    }
}

/// The values of `section`'s fields (`spec` its own): a typed field's text, a drop-down's
/// option picked.
fn values(doc: &Document, section: &Section, spec: &cs_plugin::PanelSection) -> Vec<String> {
    section
        .fields
        .iter()
        .zip(&spec.fields)
        .map(|(f, field)| match (f, field) {
            (Field::Text(t), _) => doc.tree.panels[*t].text.clone().unwrap_or_default(),
            (Field::Choice { picked, .. }, PanelField::Choice { options }) => options.get(*picked).cloned().unwrap_or_default(),
            (Field::Toggle(t), _) => if doc.tree.has_state(*t, cs2_panorama::css::PanelState::Selected) { "1" } else { "0" }.to_owned(),
            (Field::Choice { .. } | Field::Setting { .. }, _) => String::new(),
        })
        .collect()
}

/// A setting's row: its label, and beside it its control (a switch is both).
fn setting_node(id: &str, setting: &Setting) -> Node {
    let label = node("Label", &[("class", "plugin-panel__label"), ("text", &setting.label)], Vec::new());
    let children = match setting.kind {
        SettingKind::Switch => vec![node("ToggleButton", &[("id", id), ("class", crate::view::TOGGLE), ("text", &setting.label)], Vec::new())],
        SettingKind::Slider { .. } => {
            let number = node("Label", &[("id", &format!("{id}{NUMBER}")), ("class", "plugin-panel__value"), ("text", " ")], Vec::new());
            vec![label, node("Slider", &[("id", id), ("class", "HorizontalSlider")], Vec::new()), number]
        }
        SettingKind::Choice(_) => vec![label, node("DropDown", &[("id", id), ("class", "PopupButton White")], Vec::new())],
        SettingKind::Text => vec![label, node("TextEntry", &[("id", id), ("class", "SettingsTextEntry"), ("maxchars", "127")], Vec::new())],
    };
    node("Panel", &[("class", "plugin-panel__row plugin-panel__setting")], children)
}

/// What the control of `setting` stands at, as its cvar's value.
fn stand(doc: &Document, control: usize, setting: &Setting) -> String {
    let panel = &doc.tree.panels[control];
    match setting.kind {
        SettingKind::Switch => u8::from(doc.tree.has_state(control, cs2_panorama::css::PanelState::Selected)).to_string(),
        SettingKind::Slider { from, to, .. } => setting.slid(from + panel.value * (to - from)),
        SettingKind::Choice(_) => (panel.value as usize).to_string(),
        SettingKind::Text => panel.text.as_deref().unwrap_or_default().replace('"', "'"),
    }
}

/// Puts the control of `setting`, and its number, at its cvar's `value`.
fn put(doc: &mut Document, (control, label): (usize, Option<usize>), setting: &Setting, value: &str) {
    let number = value.trim().parse::<f32>().unwrap_or(0.0);
    match setting.kind {
        SettingKind::Switch => cs2_panorama::ui::set_selected(doc, control, number != 0.0),
        SettingKind::Slider { from, to, .. } => {
            doc.tree.set_value(control, ((number - from) / (to - from)).clamp(0.0, 1.0));
        }
        SettingKind::Choice(_) => {
            cs2_panorama::ui::choose(doc, control, number as usize);
        }
        SettingKind::Text => {
            doc.tree.set_literal(control, value);
            doc.tree.set_class(control, "HasInput", !value.is_empty());
        }
    }
    if let Some(label) = label {
        doc.tree.set_literal(label, value);
        doc.touch(label);
    }
    doc.touch(control);
}
