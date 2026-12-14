//! The spectator bar DUCK opens, in CS2's own controls over the spectator panel: the settings,
//! player and camera choices as CS2's drop-downs (`DropDown.PopupButton`), the players between
//! CS2's pagination arrows (`PaginationArrow`), an open choice's menu as CS2's `DropDownMenu`
//! (a toggle ticked with `check.vsvg`). What a click picks the original's bar does.

use cs2_panorama::tree::{DROPDOWN_LABEL, Tree};

/// Click actions: the arrows, a choice opened, an item picked (`PICK | combo << 16 | menu << 8 |
/// item`), the open menu's back row.
pub const PREV: u32 = 0x5300_0000;
pub const NEXT: u32 = PREV + 1;
pub const OPEN: u32 = 0x5310_0000;
pub const PICK: u32 = 0x5320_0000;

/// Rows a menu shows at most.
const ROWS: usize = 40;

/// A choice: the text it shows, its menus (the root first).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Choice {
    pub text: String,
    pub menus: Vec<Vec<Item>>,
}

/// A menu's item: its text, a toggle's check, the menu it opens.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Item {
    pub text: String,
    pub checked: Option<bool>,
    pub cascade: Option<usize>,
}

/// The bar: settings, player, camera; the menu open (its choice and menu).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Bar {
    pub choices: [Choice; 3],
    pub open: Option<(usize, usize)>,
}

/// Its panels, made under the health and ammo element.
pub struct BarView {
    bar: usize,
    choices: [usize; 3],
    arrows: [usize; 2],
    menu: usize,
    rows: Vec<(usize, usize, usize)>,
}

const BAR_STYLE: &str = "horizontal-align: center; vertical-align: top; flow-children: right; y: 16px;";
/// The menu over the bar, rising from its top.
const MENUS_STYLE: &str = "width: 100%; height: 16px; flow-children: up; overflow: noclip;";

impl BarView {
    pub fn new(tree: &mut Tree, root: usize) -> BarView {
        let menus = tree.create(root, "Panel", Some("SpecBarMenus"), &[], MENUS_STYLE);
        let menu = tree.create(menus, "DropDownMenu", Some("SpecBarMenu"), &["DropDownMenuVisible"], "horizontal-align: center;");
        let rows = (0..ROWS)
            .map(|_| {
                let row = tree.create(menu, "Panel", None, &[], "flow-children: right;");
                let tick = tree.create(row, "Image", None, &[], "width: 16px; height: 16px; vertical-align: center; margin-left: 12px;");
                tree.set_src(tick, Some("panorama/images/icons/ui/check.vsvg"));
                let label = tree.create(row, "Label", None, &[], "");
                (row, tick, label)
            })
            .collect();
        let bar = tree.create(root, "Panel", Some("SpecBar"), &[], BAR_STYLE);
        // A choice's text clear of its arrow, as in settings.
        let choice = |tree: &mut Tree| {
            let c = tree.create(bar, "DropDown", None, &["PopupButton", "White"], "");
            if let Some(label) = tree.panels[c].children.iter().copied().find(|&l| tree.panels[l].id.as_deref() == Some(DROPDOWN_LABEL)) {
                tree.set_style(label, "margin-right: 60px;");
            }
            c
        };
        let settings = choice(tree);
        let prev = tree.create(bar, "Button", None, &["PaginationArrow", "Left"], "vertical-align: center;");
        let player = choice(tree);
        let next = tree.create(bar, "Button", None, &["PaginationArrow", "Right"], "vertical-align: center;");
        let camera = choice(tree);
        BarView { bar, choices: [settings, player, camera], arrows: [prev, next], menu, rows }
    }

    /// `bar` into the panels (hidden without one), its clickable panels into `buttons`; whether
    /// it changed.
    pub fn apply(&self, tree: &mut Tree, bar: Option<&Bar>, buttons: &mut Vec<(usize, u32)>) -> bool {
        let mut changed = tree.set_hidden(self.bar, bar.is_none());
        let open = bar.and_then(|b| b.open.and_then(|(c, m)| Some((c, m, b.choices.get(c)?.menus.get(m)?))));
        changed |= tree.set_hidden(self.menu, open.is_none());
        let Some(bar) = bar else { return changed };
        for (k, (&panel, choice)) in self.choices.iter().zip(&bar.choices).enumerate() {
            if let Some(label) = tree.panels[panel].children.iter().copied().find(|&c| tree.panels[c].id.as_deref() == Some(DROPDOWN_LABEL)) {
                changed |= tree.set_literal(label, &choice.text);
            }
            changed |= tree.set_class(panel, "DropDownMenuVisible", bar.open.is_some_and(|(c, _)| c == k));
            buttons.push((panel, OPEN | k as u32));
        }
        buttons.push((self.arrows[0], PREV));
        buttons.push((self.arrows[1], NEXT));
        for (n, &(row, tick, label)) in self.rows.iter().enumerate() {
            let item = open.and_then(|(_, _, items)| items.get(n));
            changed |= tree.set_hidden(row, item.is_none());
            let Some(item) = item else { continue };
            changed |= tree.set_hidden(tick, item.checked != Some(true));
            changed |= tree.set_literal(label, &item.text);
            if let Some((c, m, _)) = open {
                buttons.push((row, PICK | (c as u32) << 16 | (m as u32) << 8 | n as u32));
            }
        }
        changed
    }
}
