//! CS2's buy menu with the CS2 layer, in place of the original's (VGUI menus 28 and 34, which
//! the client skips through `HudEngine::replaces`): its columns hold the original's buy pages
//! for the local team (`resource/UI/Buy*_TER.res` / `_CT.res`: commands, costs, map
//! restrictions) — equipment, pistols, the submachine guns, shotguns and machine guns (CS2's mid
//! tier), rifles, grenades — each shown as the CS2 item standing in for it (icon and name, the
//! models' replacements: P228 → P250, TMP → MP9, …). A click, or an item's key after its
//! category's, sends the item's command as the original's buttons do; the menu stays open, as
//! CS2's does, until its back button, `buy` again or slot 10. The original's main menu's
//! ammunition (`primammo`, `secammo`: its keys 6 and 7) is two buttons of the bar beside
//! autobuy, keys 6 and 7, and the keys bound to `buyammo1` / `buyammo2` while it is open.

use cs_client::hud::MenuInput;
use cs_client::weapons::id;
use cs2_assets::keyvalues;
use cs2_panorama::Button;
use cs2_hud::buymenu::{AUTOBUY, BACK, BuyItem, BuyMenu, ItemState, PRIMARY_AMMO, REBUY, SECONDARY_AMMO, action_item};
use gs_fs::FileSystem;

/// An item of the original's buy pages.
#[derive(Debug, Clone, PartialEq)]
struct Item {
    command: String,
    cost: i32,
    /// Its button's text (`#Cstrike_NightVision_Button_CT`).
    label: String,
    /// `de_useonly`: only on `de_` maps.
    de_only: bool,
    /// `as_restrict`: not on `as_` maps.
    as_restrict: bool,
}

/// What the local player has, for the cards CS2 outlines.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Owned {
    /// The client data's weapon bits.
    pub weapons: u32,
    pub armor: bool,
    pub helmet: bool,
    pub defuser: bool,
}

/// What the buy menu shows and what its input does.
#[derive(Default)]
pub(crate) struct Cs2Buy {
    /// The local team's pages, as columns.
    pages: Option<(i32, [Vec<Item>; 5])>,
    /// The category picked by its key.
    selected: Option<usize>,
    /// The clickable panels as last drawn.
    buttons: Vec<Button>,
    /// The item last hovered, and the sounds `CSGOBuyMenu` plays since they were last taken.
    hovered: Option<u32>,
    sounds: Vec<&'static str>,
}

/// What the original's pages leave to the menu's state.
pub(crate) struct Context<'a> {
    pub team: i32,
    pub money: i32,
    pub owned: Owned,
    /// `maps/<name>.bsp`.
    pub level: &'a str,
    pub cursor: (i32, i32),
    pub rebuy_key: String,
    pub autobuy_key: String,
    /// The keys bound to `buyammo1` and `buyammo2`.
    pub ammo_keys: [String; 2],
    /// The seconds left to buy in, when known.
    pub time_left: Option<u32>,
}

impl Cs2Buy {
    /// The menu while it is `open`, its pages read from `fs` for the team, the original's
    /// labels through `localize`.
    pub(crate) fn state(&mut self, open: bool, cx: &Context, fs: &FileSystem, localize: &dyn Fn(&str) -> String) -> BuyMenu {
        if !open {
            self.selected = None;
            self.hovered = None;
            return BuyMenu::default();
        }
        if self.pages.as_ref().is_none_or(|(team, _)| *team != cx.team) {
            self.pages = Some((cx.team, pages(fs, cx.team)));
            self.selected = None;
        }
        let level = cx.level.to_ascii_lowercase();
        let (de_map, as_map) = (level.starts_with("maps/de_"), level.starts_with("maps/as_"));
        let mut categories: [Vec<BuyItem>; 5] = Default::default();
        if let Some((_, columns)) = &self.pages {
            for (k, column) in columns.iter().enumerate() {
                categories[k] = column
                    .iter()
                    .map(|item| {
                        let cs2 = cs2_item(&item.command);
                        let state = if (item.de_only && !de_map) || (item.as_restrict && as_map) {
                            ItemState::CantBuy
                        } else if owns(&item.command, cx.owned) {
                            ItemState::Owned
                        } else if item.cost > cx.money {
                            ItemState::CantAfford
                        } else {
                            ItemState::Buyable
                        };
                        BuyItem {
                            name: cs2.map_or_else(|| strip_hotkey(&localize(&item.label)), |c| c.token.to_owned()),
                            icon: cs2.filter(|c| !c.icon.is_empty()).map(|c| format!("panorama/images/icons/equipment/{}.vsvg", c.icon)),
                            description: cs2.map(|c| format!("#BuyMenu_InfoDescription_{}", c.icon)),
                            price: item.cost,
                            state,
                        }
                    })
                    .collect();
            }
        }
        let hover = self.buttons.iter().find(|b| b.contains(cx.cursor.0, cx.cursor.1)).map(|b| b.action);
        // Another item hovered (client `0xda18d0`).
        let item = hover.filter(|&a| action_item(a).is_some());
        if item.is_some() && item != self.hovered {
            self.sounds.push("buymenu_mouseover");
        }
        self.hovered = item;
        // The ammunition's words, the original's (`&6 PRIMARY AMMO`), after their keys (the
        // menu's 6 and 7 without bound ones), as CS2's bar writes its own.
        let ammo = [("#Cstrike_Prim_Ammo", 0), ("#Cstrike_Sec_Ammo", 1)].map(|(token, n)| {
            let key = Some(cx.ammo_keys[n].as_str()).filter(|k| !k.is_empty()).map_or_else(|| (n + 6).to_string(), str::to_uppercase);
            format!("[{key}] {}", strip_hotkey(&localize(token)))
        });
        BuyMenu {
            visible: true,
            money: cx.money,
            categories,
            selected: self.selected,
            hover,
            rebuy_key: cx.rebuy_key.clone(),
            autobuy_key: cx.autobuy_key.clone(),
            time_left: cx.time_left,
            ammo,
        }
    }

    /// The sounds played since the last call: another item hovered, a category picked, an
    /// item bought (`buymenu_mouseover`, `buymenu_select`, `buymenu_purchase`, as
    /// `CSGOBuyMenu` plays them).
    pub(crate) fn take_sounds(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.sounds)
    }

    /// Where the clickable panels are now.
    pub(crate) fn set_buttons(&mut self, buttons: Vec<Button>) {
        self.buttons = buttons;
    }

    /// `input` on the menu: the commands it sends go to `send`; whether the menu closes.
    pub(crate) fn input(&mut self, input: &MenuInput, send: &mut dyn FnMut(&str)) -> bool {
        let slot = match input {
            MenuInput::Click(x, y) => {
                match self.buttons.iter().find(|b| b.contains(*x, *y)).map(|b| b.action) {
                    Some(BACK) => return self.back(),
                    Some(REBUY) => send("rebuy"),
                    Some(AUTOBUY) => send("autobuy"),
                    Some(PRIMARY_AMMO) => self.ammo(true, send),
                    Some(SECONDARY_AMMO) => self.ammo(false, send),
                    Some(action) => {
                        if let Some(command) = action_item(action).and_then(|(k, n)| self.command(k, n)) {
                            self.sounds.push("buymenu_purchase");
                            send(&command);
                        }
                    }
                    None => {}
                }
                return false;
            }
            MenuInput::Slot(n) => *n,
            // The menu has the keyboard: digits are its keys (their `slotN` binds or the digits
            // themselves), `buy` closes it, `cancelselect` (escape) goes back.
            MenuInput::Key(key, binding) => {
                let binding = binding.to_ascii_lowercase();
                if binding == "buy" {
                    return true;
                }
                if binding == "cancelselect" {
                    return self.back();
                }
                if matches!(binding.as_str(), "buyammo1" | "primammo" | "buyammo2" | "secammo") {
                    self.ammo(matches!(binding.as_str(), "buyammo1" | "primammo"), send);
                    return false;
                }
                match binding.strip_prefix("slot").and_then(|n| n.parse::<usize>().ok()).filter(|&n| n >= 1) {
                    Some(n) => n - 1,
                    None if key.is_ascii_digit() => (usize::from(key - b'0') + 9) % 10,
                    None => return false,
                }
            }
        };
        // CS2's keys: a category's, then an item's; the original's 6 and 7 the ammunition;
        // slot 10 (0) closes.
        match (slot, self.selected.take()) {
            (9, _) => return true,
            (n, None) if n < 5 => {
                self.selected = Some(n);
                self.sounds.push("buymenu_select");
            }
            (5, None) => self.ammo(true, send),
            (6, None) => self.ammo(false, send),
            (_, None) => {}
            (n, Some(k)) => {
                if let Some(command) = self.command(k, n) {
                    self.sounds.push("buymenu_purchase");
                    send(&command);
                }
            }
        }
        false
    }

    /// Back: out of the picked category, else closed.
    fn back(&mut self) -> bool {
        self.selected.take().is_none()
    }

    /// The primary weapon's ammunition bought (else the secondary's), as the original's main
    /// menu's buttons buy it.
    fn ammo(&mut self, primary: bool, send: &mut dyn FnMut(&str)) {
        self.sounds.push("buymenu_purchase");
        send(if primary { "primammo" } else { "secammo" });
    }

    /// Item `n` of column `k`'s command.
    fn command(&self, k: usize, n: usize) -> Option<String> {
        self.pages.as_ref()?.1.get(k)?.get(n).map(|i| i.command.clone())
    }
}

/// The original's buy pages for `team` (1 T, else CT) as CS2's columns: equipment without the
/// grenades, pistols, submachine guns + shotguns + machine guns, rifles, the grenades.
fn pages(fs: &FileSystem, team: i32) -> [Vec<Item>; 5] {
    let suffix = if team == 1 { "TER" } else { "CT" };
    let page = |name: &str| read_page(fs, &format!("resource/UI/Buy{name}_{suffix}.res"));
    let grenade = |i: &Item| matches!(i.command.as_str(), "flash" | "hegren" | "sgren");
    let (grenades, equipment): (Vec<Item>, Vec<Item>) = page("Equipment").into_iter().partition(grenade);
    let mut mid = page("SubMachineguns");
    mid.extend(page("Shotguns"));
    mid.extend(page("Machineguns"));
    [equipment, page("Pistols"), mid, page("Rifles"), grenades]
}

/// A page's buttons that buy (a visible control with a command and a cost), in order.
fn read_page(fs: &FileSystem, path: &str) -> Vec<Item> {
    let Ok(data) = fs.read(path) else {
        log::warn!("CS2 buy menu: {path} missing");
        return Vec::new();
    };
    let Ok(doc) = keyvalues::parse(&data) else {
        log::warn!("CS2 buy menu: {path} does not parse");
        return Vec::new();
    };
    let flag = |c: &keyvalues::Value, key: &str| c.str(key).is_some_and(|v| v.trim() == "1");
    doc.members()
        .iter()
        .flat_map(|(_, file)| file.members())
        .filter_map(|(_, c)| {
            let command = c.str("command")?.trim().to_ascii_lowercase();
            let cost = c.str("cost")?.trim().parse().ok()?;
            flag(c, "visible").then(|| Item { command, cost, label: c.str("labelText").unwrap_or_default().to_owned(), de_only: flag(c, "de_useonly"), as_restrict: flag(c, "as_restrict") })
        })
        .collect()
}

/// The CS2 item standing in for an original buy command: its weapon (for ownership), its icon
/// (`icons/equipment/<icon>.vsvg`, empty for none) and its name.
#[derive(Debug, Clone, Copy)]
struct Cs2Item {
    weapon: i32,
    icon: &'static str,
    token: &'static str,
}

/// The original's buy commands and the CS2 items standing in for them.
const ITEMS: [(&str, Cs2Item); 30] = {
    const fn item(weapon: i32, icon: &'static str, token: &'static str) -> Cs2Item {
        Cs2Item { weapon, icon, token }
    }
    [
        ("glock", item(id::GLOCK18, "glock", "#SFUI_WPNHUD_Glock18")),
        ("usp", item(id::USP, "usp_silencer", "#SFUI_WPNHUD_USP_Silencer")),
        ("p228", item(id::P228, "p250", "#SFUI_WPNHUD_P250")),
        ("deagle", item(id::DEAGLE, "deagle", "#SFUI_WPNHUD_DesertEagle")),
        ("elites", item(id::ELITE, "elite", "#SFUI_WPNHUD_Elites")),
        ("fn57", item(id::FIVESEVEN, "fiveseven", "#SFUI_WPNHUD_FiveSeven")),
        ("m3", item(id::M3, "nova", "#SFUI_WPNHUD_Nova")),
        ("xm1014", item(id::XM1014, "xm1014", "#SFUI_WPNHUD_xm1014")),
        ("mac10", item(id::MAC10, "mac10", "#SFUI_WPNHUD_MAC10")),
        ("tmp", item(id::TMP, "mp9", "#SFUI_WPNHUD_MP9")),
        ("mp5", item(id::MP5N, "mp5sd", "#SFUI_WPNHUD_MP5SD")),
        ("ump45", item(id::UMP45, "ump45", "#SFUI_WPNHUD_UMP45")),
        ("p90", item(id::P90, "p90", "#SFUI_WPNHUD_P90")),
        ("m249", item(id::M249, "m249", "#SFUI_WPNHUD_M249")),
        ("galil", item(id::GALIL, "galilar", "#SFUI_WPNHUD_GalilAR")),
        ("famas", item(id::FAMAS, "famas", "#SFUI_WPNHUD_Famas")),
        ("ak47", item(id::AK47, "ak47", "#SFUI_WPNHUD_AK47")),
        ("m4a1", item(id::M4A1, "m4a1_silencer", "#SFUI_WPNHUD_M4_SILENCER")),
        ("sg552", item(id::SG552, "sg556", "#SFUI_WPNHUD_SG556")),
        ("aug", item(id::AUG, "aug", "#SFUI_WPNHUD_Aug")),
        ("scout", item(id::SCOUT, "ssg08", "#SFUI_WPNHUD_SSG08")),
        ("awp", item(id::AWP, "awp", "#SFUI_WPNHUD_AWP")),
        ("g3sg1", item(id::G3SG1, "g3sg1", "#SFUI_WPNHUD_G3SG1")),
        ("sg550", item(id::SG550, "scar20", "#SFUI_WPNHUD_SCAR20")),
        ("vest", item(0, "kevlar", "#SFUI_WPNHUD_KEVLAR")),
        ("vesthelm", item(0, "assaultsuit", "#SFUI_WPNHUD_ASSAULTSUIT")),
        ("defuser", item(0, "defuser", "#SFUI_WPNHUD_DEFUSER")),
        ("flash", item(id::FLASHBANG, "flashbang", "#SFUI_WPNHUD_FLASHBANG")),
        ("hegren", item(id::HEGRENADE, "hegrenade", "#SFUI_WPNHUD_HE_Grenade")),
        ("sgren", item(id::SMOKEGRENADE, "smokegrenade", "#SFUI_WPNHUD_Smoke_Grenade")),
    ]
};

fn cs2_item(command: &str) -> Option<Cs2Item> {
    match command {
        // CS2 has no icon for the shield (nor an item for the goggles).
        "shield" => Some(Cs2Item { weapon: 0, icon: "", token: "#SFUI_WPNHUD_Shield" }),
        _ => ITEMS.iter().find(|(c, _)| *c == command).map(|(_, item)| *item),
    }
}

/// The CS2 item standing in for weapon `id` (`m_iId`): its icon (`icons/equipment/<icon>.vsvg`)
/// and name; the knife a team's own (the terrorists' with `terrorist`), the bomb CS2's.
pub(crate) fn cs2_weapon(weapon: i32, terrorist: bool) -> Option<(&'static str, &'static str)> {
    match weapon {
        id::KNIFE if terrorist => Some(("knife_t", "#SFUI_WPNHUD_Knife_T")),
        id::KNIFE => Some(("knife", "#SFUI_WPNHUD_Knife")),
        id::C4 => Some(("c4", "#SFUI_WPNHUD_C4")),
        0 => None,
        _ => ITEMS.iter().find(|(_, item)| item.weapon == weapon).map(|(_, item)| (item.icon, item.token)),
    }
}

/// Whether the local player already has what `command` buys.
fn owns(command: &str, owned: Owned) -> bool {
    match command {
        "vest" => owned.armor,
        "vesthelm" => owned.armor && owned.helmet,
        "defuser" => owned.defuser,
        // Grenades stack; a second can be bought.
        "flash" | "hegren" | "sgren" => false,
        _ => cs2_item(command).is_some_and(|c| c.weapon > 0 && owned.weapons & (1 << c.weapon) != 0),
    }
}

/// A button text without its hotkey (`&7 NIGHTVISION` → `NIGHTVISION`).
fn strip_hotkey(text: &str) -> String {
    match text.strip_prefix('&') {
        Some(rest) => rest.chars().skip(1).collect::<String>().trim().to_owned(),
        None => text.trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Cs2Buy {
        let item = |command: &str| Item { command: command.to_owned(), cost: 100, label: String::new(), de_only: false, as_restrict: false };
        Cs2Buy { pages: Some((2, [vec![item("vest")], vec![item("usp"), item("deagle")], vec![], vec![item("m4a1")], vec![item("flash")]])), ..Cs2Buy::default() }
    }

    #[test]
    fn a_category_key_then_an_item_key_buys_it() {
        let mut m = menu();
        let mut sent = Vec::new();
        assert!(!m.input(&MenuInput::Slot(1), &mut |c| sent.push(c.to_owned())));
        assert!(sent.is_empty(), "the first key picks the pistols");
        assert!(!m.input(&MenuInput::Slot(1), &mut |c| sent.push(c.to_owned())));
        assert_eq!(sent, ["deagle"]);
        // The pick is spent: the next key picks a category again. With the keyboard the menu's,
        // digits come as their `slotN` binds.
        assert!(!m.input(&MenuInput::Key(b'4', "slot4".to_owned()), &mut |c| sent.push(c.to_owned())));
        assert!(!m.input(&MenuInput::Key(b'1', "slot1".to_owned()), &mut |c| sent.push(c.to_owned())));
        assert_eq!(sent, ["deagle", "m4a1"]);
        assert_eq!(m.take_sounds(), ["buymenu_select", "buymenu_purchase", "buymenu_select", "buymenu_purchase"], "as CSGOBuyMenu sounds them");
    }

    #[test]
    fn back_leaves_the_category_then_closes() {
        let mut m = menu();
        m.set_buttons(vec![Button { x: 0, y: 0, w: 10, h: 10, action: BACK }]);
        assert!(!m.input(&MenuInput::Slot(3), &mut |_| {}));
        assert!(!m.input(&MenuInput::Key(27, "cancelselect".to_owned()), &mut |_| {}), "out of the rifles first");
        assert!(m.input(&MenuInput::Click(5, 5), &mut |_| {}));
        assert!(m.input(&MenuInput::Slot(9), &mut |_| {}));
        assert!(m.input(&MenuInput::Key(b'b', "buy".to_owned()), &mut |_| {}));
        assert!(!m.input(&MenuInput::Key(b'w', "+forward".to_owned()), &mut |_| {}));
    }

    #[test]
    fn ammunition_is_bought_by_the_main_menus_keys_its_binds_and_its_buttons() {
        let mut m = menu();
        m.set_buttons(vec![Button { x: 0, y: 0, w: 10, h: 10, action: PRIMARY_AMMO }, Button { x: 20, y: 0, w: 10, h: 10, action: SECONDARY_AMMO }]);
        let mut sent = Vec::new();
        let mut send = |c: &str| sent.push(c.to_owned());
        assert!(!m.input(&MenuInput::Key(b'6', "slot6".to_owned()), &mut send));
        assert!(!m.input(&MenuInput::Slot(6), &mut send));
        assert!(!m.input(&MenuInput::Key(b',', "buyammo1".to_owned()), &mut send));
        assert!(!m.input(&MenuInput::Key(b'.', "buyammo2".to_owned()), &mut send));
        assert!(!m.input(&MenuInput::Click(25, 5), &mut send));
        // In a category, 6 is its sixth item (the pistols have two): nothing.
        assert!(!m.input(&MenuInput::Slot(1), &mut send));
        assert!(!m.input(&MenuInput::Slot(5), &mut send));
        assert_eq!(sent, ["primammo", "secammo", "primammo", "secammo", "secammo"]);
    }

    #[test]
    fn owned_weapons_come_from_the_weapon_bits() {
        let owned = Owned { weapons: 1 << id::M4A1, armor: true, helmet: false, defuser: false };
        assert!(owns("m4a1", owned) && !owns("ak47", owned));
        assert!(owns("vest", owned) && !owns("vesthelm", owned));
        assert_eq!(strip_hotkey("&7 NIGHTVISION"), "NIGHTVISION");
    }
}
