//! The original's class menu (`CClassMenu`, VGUI menus 26 and 27), which CS2 lacks, made of
//! CS2's team select menu (`teamselectmenu.vxml`, its own element): the map blurred behind and
//! its dark fade, a column per class in the team's gradient (`#BtnSelectTeam-TERRORIST` /
//! `#BtnSelectTeam-CT`'s, brighter hovered) with the class's portrait (the original's
//! `gfx/vgui/<class>.tga`, dimmed but for the hovered one, as the team logos are), its name in
//! the team list's title style, its key and its description; the bottom bar's random pick
//! (`#SFUI_TeamButtonAuto`) for the original's auto-select.

use std::sync::Arc;

use cs2_panorama::Panorama;
use cs2_panorama::css::PanelState;
use cs2_panorama::images::Image;
use cs2_panorama::layout::Node;
use cs2_panorama::tree::Tree;

use crate::controllers::Team;

/// A class's action: `CLASS + n` for the `n`th, `AUTO` the random pick.
pub const CLASS: u32 = 3000;
pub const AUTO: u32 = 3100;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClassSelect {
    pub visible: bool,
    pub team: Team,
    pub classes: Vec<Class>,
    /// The random pick shows.
    pub auto: bool,
    /// The hovered button's action.
    pub hover: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Class {
    /// The button's text (`PHOENIX CONNEXION`) and key.
    pub name: String,
    pub key: Option<char>,
    /// The class's description (its info pane's).
    pub info: String,
    pub portrait: Option<Arc<Portrait>>,
}

/// A class's portrait, straight RGBA, under its image name.
pub struct Portrait {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl PartialEq for Portrait {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.width == other.width && self.height == other.height
    }
}

impl std::fmt::Debug for Portrait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Portrait({} {}x{})", self.name, self.width, self.height)
    }
}

/// The menu's panels: the columns, made as needed in the team buttons' row; the random pick.
pub struct ClassSelectView {
    row: usize,
    columns: Vec<Column>,
    auto: Option<usize>,
    /// The portraits Panorama has.
    uploaded: Vec<String>,
}

struct Column {
    button: usize,
    /// The team whose gradient it has (its button's id's).
    terrorist: bool,
    portrait: Option<usize>,
    name: Option<usize>,
    key: Option<usize>,
    info: Option<usize>,
}

impl ClassSelectView {
    /// The menu under `root` (its team select tree) out of fallback mode, without the team
    /// buttons, the forced pick's timer, the error, cancel and spectate. `None` when the layout
    /// lacks it.
    pub fn new(tree: &mut Tree, root: usize) -> Option<ClassSelectView> {
        let teams = ["BtnSelectTeam-TERRORIST", "BtnSelectTeam-CT"].map(|id| tree.find(root, id));
        let row = teams.iter().flatten().next().and_then(|&b| tree.panels[b].parent)?;
        for b in teams.into_iter().flatten() {
            tree.set_hidden(b, true);
        }
        for id in ["AutojoinTimer", "TeamJoinError", "TeamSelectCancel", "TeamSelectSpectate", "TeamSelectFade"] {
            if let Some(p) = tree.find(root, id) {
                tree.set_hidden(p, true);
            }
        }
        if let Some(fallback) = tree.find_class(root, "team-select-fallback") {
            tree.set_class(fallback, "team-select-fallback-hidden", true);
        }
        Some(ClassSelectView { row, columns: Vec::new(), auto: tree.find(root, "TeamSelectAuto"), uploaded: Vec::new() })
    }

    /// `menu` into the panels under `root`, its portraits into `hud`; whether anything changed.
    /// `buttons` gets the clickable panels with their actions.
    pub fn apply(&mut self, hud: &mut Panorama, tree: &mut Tree, root: usize, menu: &ClassSelect, buttons: &mut Vec<(usize, u32)>) -> bool {
        // `.team-select` is collapsed until the panel shows.
        let mut changed = tree.set_style(root, if menu.visible { "visibility: visible;" } else { "" });
        if !menu.visible {
            return changed;
        }
        if let Some(auto) = self.auto {
            changed |= tree.set_hidden(auto, !menu.auto);
            changed |= tree.set_state(auto, PanelState::Hover, menu.hover == Some(AUTO));
            if menu.auto {
                buttons.push((auto, AUTO));
            }
        }
        for p in menu.classes.iter().filter_map(|c| c.portrait.as_ref()) {
            if !self.uploaded.contains(&p.name)
                && let Some(pixmap) = crate::avatar::premultiplied(&p.rgba, p.width, p.height)
            {
                hud.set_image(&p.name, Image::Raster(Arc::new(pixmap)));
                self.uploaded.push(p.name.clone());
            }
        }
        let terrorist = menu.team == Team::Terrorist;
        while self.columns.iter().filter(|c| c.terrorist == terrorist).count() < menu.classes.len() {
            let Some(column) = new_column(tree, self.row, terrorist) else { break };
            self.columns.push(column);
            changed = true;
        }
        let mut n = 0;
        for column in &self.columns {
            let class = if column.terrorist == terrorist { menu.classes.get(n) } else { None };
            let Some(class) = class else {
                changed |= tree.set_hidden(column.button, true);
                continue;
            };
            changed |= tree.set_hidden(column.button, false);
            let action = CLASS + n as u32;
            n += 1;
            changed |= tree.set_state(column.button, PanelState::Hover, menu.hover == Some(action));
            buttons.push((column.button, action));
            if let Some(image) = column.portrait {
                changed |= tree.set_src(image, class.portrait.as_ref().map(|p| p.name.as_str()));
            }
            if let Some(name) = column.name {
                changed |= tree.set_literal(name, &class.name);
            }
            if let Some(key) = column.key {
                changed |= tree.set_literal(key, &class.key.map(String::from).unwrap_or_default());
            }
            if let Some(info) = column.info {
                changed |= tree.set_literal(info, &class.info);
            }
        }
        changed
    }
}

fn node(kind: &str, id: Option<&str>, class: &str, style: &str, children: Vec<Node>) -> Node {
    let mut attrs = vec![("class".to_owned(), class.to_owned()), ("style".to_owned(), style.to_owned())];
    if let Some(id) = id {
        attrs.push(("id".to_owned(), id.to_owned()));
    }
    Node { kind: kind.to_owned(), attrs, children }
}

/// A class's column in `row` for the Terrorists or the CTs: a team button sharing the row, its
/// portrait where the team's logo is (as dim, brightened hovered), the name in the team list's
/// title style, the key and the description under it.
fn new_column(tree: &mut Tree, row: usize, terrorist: bool) -> Option<Column> {
    let portrait = node("Image", Some("ClassPortrait"), "team-select-icon", "width: 256px; height: 196px; margin-top: 60px; padding: 0px;", Vec::new());
    let labels = node(
        "Panel",
        None,
        "team-select-icon-title__labels",
        "width: 100%;",
        vec![
            node("Label", Some("ClassName"), if terrorist { "team-select-list__title fontSize-l team-select-list__title--t" } else { "team-select-list__title fontSize-l team-select-list__title--ct" }, "font-size: 34px; text-align: center; width: 100%;", Vec::new()),
            node("Label", Some("ClassKey"), "team-select-list__subtitle fontSize-m", "", Vec::new()),
        ],
    );
    let info = node("Label", Some("ClassInfo"), "team-select-list__subtitle", "width: 80%; horizontal-align: center; text-align: center; margin-top: 16px; font-size: 16px; opacity: 0.8;", Vec::new());
    let title = node("Panel", None, "team-select-icon-title", "width: 100%; vertical-align: top;", vec![portrait, labels, info]);
    let id = if terrorist { "BtnSelectTeam-TERRORIST" } else { "BtnSelectTeam-CT" };
    let button = tree.insert(row, &node("Button", Some(id), "team-select-button", "width: fill-parent-flow(1);", vec![title]));
    Some(Column {
        button,
        terrorist,
        portrait: tree.find(button, "ClassPortrait"),
        name: tree.find(button, "ClassName"),
        key: tree.find(button, "ClassKey"),
        info: tree.find(button, "ClassInfo"),
    })
}
