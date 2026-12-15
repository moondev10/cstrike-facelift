//! CS2's weapon selection (`CSGOHudWeaponSelection`, `hudweaponselection.vxml`) as its panel
//! code (client.dll) fills it: a `WeaponRow` snippet per slot with a `WeaponIcon` snippet per
//! weapon in it (`WeaponIcon--Bomb` for the bomb), the slot's key as the row's number. The
//! primary weapons, pistols and knife are listed above the always-on container (the first slot
//! on top), faded out (`weapon-selection--fade`, those rows `--fade-ok`) but while the list shows;
//! the grenades and the bomb sit on the always-on container's pips, always shown, a pip hidden
//! per grenade icon (`HUD--nades-N`). A weapon picked up comes in `weapon-selection-item--active`
//! (sliding in and blinking, `weapon-selection--animation-enable`), as does one more of a
//! grenade; those handed out at once (a spawn) come in still (`--active-pop`), as client.dll's
//! `AddItem` makes them while it builds the list. The held weapon is selected, the original
//! menu's pick while it is open. The one embedded in the buy menu (`neverfade`) shows everything.

use cs2_panorama::tree::Tree;

/// The slots: the primary weapons, the pistols, the knife, the grenades, the bomb.
pub const SLOTS: usize = 5;
/// The slot of the grenades; it and the bomb's sit on the always-on container.
const GRENADES: usize = 3;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WeaponSelection {
    /// The weapons owned, by slot then position.
    pub weapons: Vec<Weapon>,
    /// The list shows: the original's weapon menu is open, or what is owned or held changed a
    /// moment ago.
    pub open: bool,
    /// Each slot's key (`1`), the row's number.
    pub bindings: [String; SLOTS],
    /// The most grenades one can carry (`HUD--max-nades-N`: as many pips).
    pub max_grenades: u32,
    /// A defuse kit is carried (`HUD--has-kit`).
    pub kit: bool,
    /// The bomb is carried in a bomb zone: its arrow shows (`weapon-selection--bomb-zone`).
    pub bomb_zone: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Weapon {
    pub slot: usize,
    /// Its icon (`panorama/images/icons/equipment/usp_silencer.vsvg`).
    pub icon: Option<String>,
    /// Its name as shown (a token, `#SFUI_WPNHUD_AK47`, or the text itself).
    pub name: String,
    /// Its finish (a paint kit, `aa_fade`), whose name follows its own.
    pub finish: Option<String>,
    /// How many (grenades of a kind).
    pub count: i32,
    /// Picked in the open list.
    pub picked: bool,
    /// In hand.
    pub held: bool,
}

/// The panels of one `CSGOHudWeaponSelection`, made as needed and reused.
pub struct WeaponSelectionView {
    root: usize,
    /// `neverfade`: everything always shows (the buy menu's).
    embedded: bool,
    /// Each slot's row and its items, made when first needed.
    rows: [Option<Row>; SLOTS],
    /// Something was owned at the last update: what comes now is picked up, not handed out.
    owned: bool,
}

struct Row {
    panel: usize,
    icons: usize,
    items: Vec<Item>,
}

struct Item {
    panel: usize,
    icon: Option<usize>,
    /// The weapon it shows (its name) and how many, as last applied.
    shows: Option<(String, i32)>,
}

/// An item's class while it is there, picked up (slid in, blinking); and handed out at once.
const ACTIVE: &str = "weapon-selection-item--active";
const ACTIVE_POP: &str = "weapon-selection-item--active-pop";

impl WeaponSelectionView {
    /// The view of `CSGOHudWeaponSelection` panel `root` (`embedded` for the buy menu's); `None`
    /// when its layout lacks the list.
    pub fn new(tree: &mut Tree, root: usize, embedded: bool) -> Option<WeaponSelectionView> {
        let list = tree.find(root, "weapon-selection-list")?;
        let always_on = tree.find(root, "id-weapon-selection-list__always-on-container")?;
        let mut rows: [Option<Row>; SLOTS] = Default::default();
        // The list flows up: the knife's row first puts the primary weapons' on top.
        for slot in (0..SLOTS).rev() {
            let parent = if slot >= GRENADES { always_on } else { list };
            let panel = tree.create(parent, "Panel", None, &[], "");
            if !tree.load_snippet(panel, "WeaponRow") {
                return None;
            }
            tree.set_class(panel, &format!("gear-slot--{slot}"), true);
            let icons = tree.find(panel, "icon-container")?;
            rows[slot] = Some(Row { panel, icons, items: Vec::new() });
        }
        // On once client.dll's panel has built its items (off only while it builds them, when
        // what it adds comes in `--active-pop`, matching none of the animations).
        tree.set_class(root, "weapon-selection--animation-enable", true);
        Some(WeaponSelectionView { root, embedded, rows, owned: false })
    }

    /// `state` into the panels, names localized by `localize` with their finishes' from `econ`;
    /// whether anything changed.
    pub fn apply(&mut self, tree: &mut Tree, state: &WeaponSelection, econ: &crate::econ::Econ, localize: &dyn Fn(&str) -> Option<String>) -> bool {
        let mut changed = false;
        let grenades = state.weapons.iter().filter(|w| w.slot == GRENADES).count();
        for n in 1..=5 {
            changed |= tree.set_class(self.root, &format!("HUD--nades-{n}"), grenades == n);
            changed |= tree.set_class(self.root, &format!("HUD--max-nades-{n}"), state.max_grenades == n as u32);
        }
        changed |= tree.set_class(self.root, "HUD--has-kit", state.kit);
        changed |= tree.set_class(self.root, "weapon-selection--bomb-zone", state.bomb_zone);
        let embedded = self.embedded;
        changed |= tree.set_class(self.root, "weapon-selection--fade", !embedded && !state.open);
        // Nothing owned (dead, spectating): the pips go too.
        changed |= tree.set_class(self.root, "weapon-selection--hidden", !embedded && state.weapons.is_empty());
        // Handed out at once (nothing owned before: a spawn), the weapons come in still; one more
        // of a grenade blinks again (client.dll's `TriggerClass` on a count that grew).
        let batch = !self.owned;
        let picking = state.weapons.iter().any(|w| w.picked);
        let selected = |w: &Weapon| if embedded || !picking { w.held } else { w.picked };
        let mut added = false;
        for (slot, row) in self.rows.iter_mut().enumerate() {
            let Some(row) = row else { continue };
            let weapons: Vec<&Weapon> = state.weapons.iter().filter(|w| w.slot == slot).collect();
            let before: Vec<(String, i32)> = row.items.iter().filter_map(|i| i.shows.clone()).collect();
            while row.items.len() < weapons.len() {
                let panel = tree.create(row.icons, "Panel", None, &[], "");
                let snippet = if slot == SLOTS - 1 { "WeaponIcon--Bomb" } else { "WeaponIcon" };
                if !tree.load_snippet(panel, snippet) {
                    return changed;
                }
                let icon = tree.find_class(panel, "weapon-selection-item-icon-main");
                row.items.push(Item { panel, icon, shows: None });
                changed = true;
            }
            changed |= tree.set_hidden(row.panel, weapons.is_empty());
            // A row filled by a pickup flashes its background (client.dll's new row).
            if before.is_empty() && !weapons.is_empty() && !batch {
                tree.trigger(row.panel, "weapon-row--active");
                changed = true;
            }
            if weapons.is_empty() {
                changed |= tree.set_class(row.panel, "weapon-row--active", false);
            }
            changed |= tree.set_class(row.panel, "weapon-selection-item--fade-ok", !embedded && slot < GRENADES);
            changed |= tree.set_class(row.panel, "weapon-row--selected", weapons.iter().any(|w| selected(w)));
            changed |= tree.set_panel_var(row.panel, "WeaponRow--binding", state.bindings[slot].as_str());
            for (k, item) in row.items.iter_mut().enumerate() {
                let Some(w) = weapons.get(k) else {
                    changed |= tree.set_hidden(item.panel, true);
                    item.shows = None;
                    continue;
                };
                changed |= tree.set_hidden(item.panel, false);
                match before.iter().find(|(name, _)| *name == w.name).map(|&(_, count)| count) {
                    None if batch => changed |= tree.set_class(item.panel, ACTIVE_POP, true),
                    None => {
                        tree.trigger(item.panel, ACTIVE);
                        (changed, added) = (true, true);
                    }
                    Some(count) if w.count > count && w.count > 1 => {
                        tree.trigger(item.panel, ACTIVE);
                        changed = true;
                    }
                    // One already there, in another panel since the list moved.
                    Some(_) if !tree.panels[item.panel].classes.iter().any(|c| c == ACTIVE) => changed |= tree.set_class(item.panel, ACTIVE_POP, true),
                    Some(_) => {}
                }
                item.shows = Some((w.name.clone(), w.count));
                changed |= tree.set_class(item.panel, "weapon-selection-item--selected", selected(w));
                changed |= tree.set_class(item.panel, "weapon-selection-item--has-multiple", w.count > 1);
                changed |= tree.set_panel_var(item.panel, "WeaponIcon--name", econ.item_name(&w.name, w.finish.as_deref(), localize));
                changed |= tree.set_panel_var(item.panel, "WeaponIcon--itemcount", w.count.to_string());
                if let Some(icon) = item.icon {
                    changed |= tree.set_src(icon, w.icon.as_deref());
                }
            }
        }
        // An item added outside a build sets every row's transitions on (`weapon-row--anim`).
        if added {
            for row in self.rows.iter().flatten() {
                changed |= tree.set_class(row.panel, "weapon-row--anim", true);
            }
        }
        self.owned = !state.weapons.is_empty();
        changed
    }
}
