//! CS2's buy menu (`CSGOBuyMenu`, `buymenu.vxml`) as its panel code fills it: a column per
//! category (the `ItemCategory` snippet, its key and title) with a card per item (`ItemPanel`:
//! the item's key, name, icon and price), greyed when it cannot be bought
//! (`buywheel-cant-buy`) or afforded (`buywheel-cant-afford`), outlined when owned
//! (`buywheel-already-own`); a category picked by its key dims the others
//! (`CategoryIsSelected`, `Selected`); the hovered card brightens (`:hover`) and shows its
//! description; the money as the HUD's counter shows it. The items, prices and what buying
//! does are the game's, the original's ammunition buttons beside autobuy: CS2's agent preview,
//! ground weapons, promotion, buy timer, sell-back and buying for a teammate have no
//! counterpart and are left out.

use crate::controllers::Money;
use cs2_panorama::css::PanelState;
use cs2_panorama::tree::Tree;

/// The categories' columns (`CategoryContainer1`…`5`) and their titles.
pub const CATEGORIES: [&str; 5] = ["#LoadoutSlot_Equipment", "#LoadoutSlot_Secondary", "#LoadoutSlot_SMG", "#LoadoutSlot_Rifle", "#LoadoutSlot_Grenade"];

/// The navigation bar's buttons (`BuyMenuNavBar`): buy the last purchase again, buy
/// automatically, close; and the original's ammunition (not in CS2: its main menu's `primammo`
/// and `secammo`), after autobuy.
pub const REBUY: u32 = 1000;
pub const AUTOBUY: u32 = 1001;
pub const BACK: u32 = 1002;
pub const PRIMARY_AMMO: u32 = 1003;
pub const SECONDARY_AMMO: u32 = 1004;

/// What a click on item `index` of category `category` does.
pub fn item_action(category: usize, index: usize) -> u32 {
    (category * 32 + index) as u32
}

/// The category and item of a click's action.
pub fn action_item(action: u32) -> Option<(usize, usize)> {
    (action < 5 * 32).then_some((action as usize / 32, action as usize % 32))
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BuyMenu {
    pub visible: bool,
    pub money: i32,
    pub categories: [Vec<BuyItem>; 5],
    /// The category picked by its key, whose items the next key buys.
    pub selected: Option<usize>,
    /// The hovered button's action.
    pub hover: Option<u32>,
    /// The keys bound to `rebuy` and `autobuy`, for the navigation bar.
    pub rebuy_key: String,
    pub autobuy_key: String,
    /// The seconds left to buy in, while the server allows buying (`#Countdown`'s duration).
    pub time_left: Option<u32>,
    /// The ammunition buttons' words: the primary's and the secondary's.
    pub ammo: [String; 2],
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BuyItem {
    /// A CS2 token (`#SFUI_WPNHUD_AK47`), or the text itself.
    pub name: String,
    /// `panorama/images/icons/equipment/<name>.vsvg`.
    pub icon: Option<String>,
    /// A CS2 token describing it (`#BuyMenu_InfoDescription_kevlar`).
    pub description: Option<String>,
    pub price: i32,
    pub state: ItemState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ItemState {
    #[default]
    Buyable,
    CantAfford,
    /// Not on this map or for this team.
    CantBuy,
    Owned,
}

/// The menu's panels: the columns with their cards, the navigation buttons, the description.
pub struct BuyMenuView {
    columns: Vec<Option<Column>>,
    nav: Vec<(usize, u32)>,
    /// The ammunition buttons' labels.
    ammo: Vec<usize>,
    desc: Option<usize>,
    money: Vec<usize>,
    /// `.buymenu-timeleft`: the buy time's title and countdown.
    time_left: Option<usize>,
}

struct Column {
    panel: usize,
    buttons: usize,
    cards: Vec<Card>,
}

struct Card {
    container: usize,
    button: usize,
    key: Option<usize>,
    name: Option<usize>,
    icon: Option<usize>,
    price: Option<usize>,
}

impl BuyMenuView {
    /// The columns created under `root` (the `CSGOBuyMenu` panel), what has no counterpart
    /// hidden; `None` when the layout lacks it.
    pub fn new(tree: &mut Tree, root: usize) -> Option<BuyMenuView> {
        for id in ["id-buymenu-agent", "CategoryContainerPromo", "buymenu-min-money-next-round", "BuyForTeammateLabel"] {
            if let Some(i) = tree.find(root, id) {
                tree.set_hidden(i, true);
            }
        }
        if let Some(i) = tree.find_class(root, "buymenu__purchase-failure-container") {
            tree.set_hidden(i, true);
        }
        let time_left = tree.find_class(root, "buymenu-timeleft");
        // The ground weapons' panel shows, with no weapons listed (the original lists none).
        tree.set_class(root, "show-ground-weapons", true);
        if let Some(list) = tree.find_class(root, "buymenu__ground-weapons__list-container") {
            tree.set_hidden(list, true);
        }
        let mut columns = Vec::new();
        for (k, title) in CATEGORIES.iter().enumerate() {
            let column = tree.find(root, &format!("CategoryContainer{}", k + 1)).and_then(|container| {
                let panel = tree.create(container, "Panel", None, &[], "");
                if !tree.load_snippet(panel, "ItemCategory") {
                    return None;
                }
                if let Some(key) = tree.find_class(panel, "buymenu__category__column__keylabel") {
                    tree.set_literal(key, &(k + 1).to_string());
                }
                if let Some(label) = tree.find_class(panel, "buymenu__category__column__label") {
                    tree.set_text(label, title);
                }
                let buttons = tree.find(panel, "ItemButtons")?;
                Some(Column { panel, buttons, cards: Vec::new() })
            });
            columns.push(column);
        }
        // The navigation bar: rebuy, autobuy, sell back all (none here), back.
        let mut nav = Vec::new();
        if let Some(bar) = tree.find(root, "BuyMenuNavBar") {
            let mut stack = vec![bar];
            let mut buttons = Vec::new();
            while let Some(i) = stack.pop() {
                if tree.panels[i].kind == "Button" {
                    buttons.push(i);
                }
                stack.extend(tree.panels[i].children.iter().rev());
            }
            for b in buttons {
                let label = tree.panels[b].children.first().and_then(|&l| tree.panels[l].text.clone()).unwrap_or_default();
                let action = match label.as_str() {
                    "#BuyMenu_Buyprev" => Some(REBUY),
                    "#BuyMenu_Autobuy" => Some(AUTOBUY),
                    "#BuyMenu_Back" => Some(BACK),
                    _ => None,
                };
                match action {
                    Some(a) => nav.push((b, a)),
                    None => {
                        tree.set_hidden(b, true);
                    }
                }
            }
        }
        // The ammunition's buttons, as the bar's others, after autobuy.
        let mut ammo = Vec::new();
        if let Some(&(autobuy, _)) = nav.iter().find(|(_, a)| *a == AUTOBUY)
            && let Some(row) = tree.panels[autobuy].parent
        {
            let mut after = autobuy;
            for action in [PRIMARY_AMMO, SECONDARY_AMMO] {
                let button = tree.create(row, "Button", None, &["PopupButton"], "");
                tree.reparent(button, row, Some(after));
                ammo.push(tree.create(button, "Label", None, &[], ""));
                nav.push((button, action));
                after = button;
            }
        }
        let desc = tree.find(root, "ItemDesc");
        let money = ["BuyMenuMoney", "buymenu-info-money"].iter().filter_map(|id| tree.find(root, id)).collect();
        Some(BuyMenuView { columns, nav, ammo, desc, money, time_left })
    }

    /// `menu` into the panels under `root`; whether anything changed. `buttons` gets the
    /// clickable panels with their actions.
    pub fn apply(&mut self, tree: &mut Tree, root: usize, menu: &BuyMenu, localize: &dyn Fn(&str) -> Option<String>, buttons: &mut Vec<(usize, u32)>) -> bool {
        // `.buymenu` is collapsed until the panel code shows it.
        let mut changed = tree.set_style(root, if menu.visible { "visibility: visible;" } else { "" });
        if !menu.visible {
            return changed;
        }
        for &panel in &self.money {
            changed |= Money { visible: true, amount: menu.money, in_buy_zone: true }.apply(tree, panel, localize);
        }
        changed |= tree.set_var("bind_rebuy", menu.rebuy_key.as_str());
        changed |= tree.set_var("bind_autobuy", menu.autobuy_key.as_str());
        changed |= tree.set_var("bind_cancelselect", "ESCAPE");
        // `#Countdown`: the buy time left, shown while there is some.
        if let Some(panel) = self.time_left {
            changed |= tree.set_hidden(panel, menu.time_left.is_none());
            changed |= tree.set_var("duration", menu.time_left.unwrap_or(0).to_string());
        }
        changed |= tree.set_class(root, "CategoryIsSelected", menu.selected.is_some());
        let price_format = localize("buymenu_cost_amount").unwrap_or_else(|| "${d:r:item_price}".to_owned());
        let mut hovered: Option<&BuyItem> = None;
        for (k, column) in self.columns.iter_mut().enumerate() {
            let Some(column) = column else { continue };
            changed |= tree.set_class(column.panel, "Selected", menu.selected == Some(k));
            let items = &menu.categories[k];
            while column.cards.len() < items.len() {
                let Some(card) = new_card(tree, column.buttons) else { break };
                column.cards.push(card);
            }
            for (n, card) in column.cards.iter().enumerate() {
                let Some(item) = items.get(n) else {
                    changed |= tree.set_hidden(card.container, true);
                    continue;
                };
                let action = item_action(k, n);
                let hover = menu.hover == Some(action);
                if hover {
                    hovered = Some(item);
                }
                changed |= tree.set_hidden(card.container, false);
                // What cannot be bought (not affordable, owned, not allowed) shows greyed, as
                // CS2's own cards do; what is owned also outlined.
                changed |= tree.set_class(card.container, "buywheel-cant-afford", item.state == ItemState::CantAfford);
                changed |= tree.set_class(card.container, "buywheel-cant-buy", item.state != ItemState::Buyable);
                changed |= tree.set_class(card.container, "buywheel-already-own", item.state == ItemState::Owned);
                changed |= tree.set_state(card.button, PanelState::Hover, hover);
                if let Some(key) = card.key {
                    changed |= tree.set_literal(key, &(n + 1).to_string());
                }
                if let Some(name) = card.name {
                    changed |= if item.name.starts_with('#') { tree.set_text(name, &item.name) } else { tree.set_literal(name, &item.name) };
                }
                if let Some(icon) = card.icon {
                    changed |= tree.set_src(icon, item.icon.as_deref());
                    changed |= tree.set_hidden(icon, item.icon.is_none());
                }
                if let Some(price) = card.price {
                    let text = price_format.replace("{d:r:item_price}", &item.price.to_string());
                    changed |= tree.set_literal(price, &text);
                }
                buttons.push((card.button, action));
            }
        }
        for (&label, text) in self.ammo.iter().zip(&menu.ammo) {
            changed |= tree.set_literal(label, text);
        }
        for &(b, action) in &self.nav {
            changed |= tree.set_state(b, PanelState::Hover, menu.hover == Some(action));
            buttons.push((b, action));
        }
        // The hovered item's name and description.
        if let Some(desc) = self.desc {
            changed |= tree.set_class(desc, "Hidden", hovered.is_none());
            if let Some(item) = hovered {
                let name = match item.name.strip_prefix('#') {
                    Some(token) => localize(token).unwrap_or_default(),
                    None => item.name.clone(),
                };
                let text = item.description.as_deref().and_then(|d| localize(d.trim_start_matches('#'))).unwrap_or_default();
                changed |= tree.set_var("item-name", name);
                changed |= tree.set_var("item-desc", cs2_panorama::tree::strip_tags(&text));
            }
        }
        changed
    }
}

/// An `ItemPanel` card under `parent`, its parts found.
fn new_card(tree: &mut Tree, parent: usize) -> Option<Card> {
    let container = tree.create(parent, "Panel", None, &[], "");
    if !tree.load_snippet(container, "ItemPanel") {
        tree.set_hidden(container, true);
        return None;
    }
    let button = tree.find(container, "BuyButton")?;
    // Selling back and teammates' pips have no counterpart.
    for id in ["SellbackButton", "TeammateInventory"] {
        if let Some(i) = tree.find(container, id) {
            tree.set_hidden(i, true);
        }
    }
    if let Some(value) = tree.find(container, "ItemCurValue") {
        tree.set_hidden(value, true);
    }
    Some(Card {
        container,
        button,
        key: tree.find(container, "WedgeKeybinding"),
        name: tree.find(container, "ItemName"),
        icon: tree.find(container, "ItemIcon"),
        price: tree.find(container, "ItemPrice"),
    })
}
