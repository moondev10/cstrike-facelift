//! The loadout menu as a Panorama document of CS2's own loadout screen: its style sheets
//! (`loadout_grid.css`, `itemtile.css`, `inventory_item_list.css`, `csgostyles.css`), its panels
//! as the screen's code builds them — both teams' grids of slots (`loadout-grid__slots__ct` /
//! `__t`, the team's agent and its knife and gloves beside), the inventory under them
//! (`loadout-grid__inv`: its bar, then the item tiles of `itemtile.vxml` in an
//! `InventoryItemList`). Code fills it from the catalog and the loadout, as the screen's scripts
//! do, and turns clicks, typing and drags into loadout changes. A slot's right click inspects
//! its item in CS2's inspect popup (`popup_inventory_inspect.vxml`, its header and action bar
//! as `inspect_only` shows them): the game draws the item's scene under it, the popup's drags
//! turn the item (`Change::Turn`). Over a gun inspected with stickers on it, sliders move, turn
//! and scrape the sticker picked, on the gun as they go ([`Placer`]).

use std::collections::HashMap;
use std::sync::Arc;

use cs2_assets::mesh::StickerSlot;
use cs2_panorama::css::PanelState;
use cs2_panorama::layout::Node;
use cs2_panorama::ui::{Event, Key, Ui};
use cs2_panorama::{Document, Panorama};
use cs2_items::stattrak::{Counts, has_stat_trak};
use cs2_items::{Catalog, KNIVES, Loadout, STICKER_SLOTS, Skin, Sticker, StickerPlace, TeamLoadout, loadout};

mod skin_bar;

use skin_bar::{SkinBar, button, skin_bar_node, wear_name};

/// The loadout screen's style sheets, in its layouts' order, and the sliders'.
const STYLES: &[&str] = &[
    "panorama/styles/csgostyles.vcss",
    "panorama/styles/mainmenu.vcss",
    "panorama/styles/loadout_grid.vcss",
    "panorama/styles/itemtile.vcss",
    "panorama/styles/inventory_item_list.vcss",
    "panorama/styles/settings/settings_slider.vcss",
];

const ITEM_TILE: &str = "panorama/layout/itemtile.vxml";
/// CS2's inspect popup and the layouts its frames load (the model's, the header's, the action
/// bar's), by the frame's id.
const INSPECT: &str = "panorama/layout/popups/popup_inventory_inspect.vxml";
const INSPECT_FRAMES: [(&str, &str); 3] = [
    ("PopUpInspectModelOrImage", "panorama/layout/inspect.vxml"),
    ("PopUpInspectHeader", "panorama/layout/popups/popup_inspect_header.vxml"),
    ("PopUpInspectActionBar", "panorama/layout/popups/popup_inspect_action-bar.vxml"),
];
/// The character buttons' layout (the action bar's `id-character-buttons` frame), CS2's context
/// menu and the background maps' one in it (`ShowCustomLayoutContextMenu…`).
const CHARACTER_BUTTONS: &str = "panorama/layout/characterbuttons.vxml";
const CONTEXT_MENU: &str = "panorama/layout/context_menus/context_menu_base.vxml";
const MAPS_MENU: &str = "panorama/layout/context_menus/context_menu_mainmenu_vanity.vxml";
/// The background maps the inspect scene may be on (`ui_inspect_bkgnd_map`'s values, client.dll
/// `off_181CF3660`), the main menu's too.
pub const INSPECT_MAPS: [&str; 15] = [
    "de_ancient",
    "de_ancient_night",
    "de_anubis",
    "ar_baggage",
    "de_cache",
    "de_dust2",
    "de_inferno",
    "cs_italy",
    "de_mirage",
    "de_nuke",
    "cs_office",
    "de_overpass",
    "de_train",
    "de_vertigo",
    "warehouse",
];
/// The popup's parts the game has nothing for (the loot list, the capability header, the async
/// and purchase bars, the description, the header's collection, original owner and rental, its
/// collection's image, the action bar's equip actions: the item is equipped).
const INSPECT_LEFT_OUT: &[&str] = &[
    "id-lootlist-title-container",
    "id-lootlist-btns-container",
    "PopUpCapabilityHeader",
    "PopUpInspectAsyncBar",
    "PopUpInspectPurchaseBar",
    "InspectItemDesc",
    "InspectSetImage",
    "InspectCollection",
    "InspectOriginalOwner",
    "ItemRentalTime",
    "AddToCartContainer",
    "SingleAction",
    "InspectActionsButton",
    "id-sticker-bookmark",
];

/// The class of the switches here that are not CS2's own: its outlined box, ticked when on. A
/// plain one's, a dark blue square, is lost on the menus' dark.
pub(crate) const TOGGLE: &str = "small-toggle-btn";

/// The panels drawn apart (each a frame of its own), bottom first.
pub const ELEMENTS: [&str; 5] = ["Backdrop", "Navbar", "Loadout", "Inventory", "Popups"];

/// Tiles shown at most: a search narrows a longer list.
const MAX_TILES: usize = 150;

/// What the screen's sheets leave to the screen's code (places, sizes), the marks of the slot
/// being edited, and the world blurred under the backdrop (its dot grid over it), as CS2's pause
/// menu blurs it under its content. CS2's grid is five columns of which two are narrow; the five
/// wide ones here are narrower on a 4:3 screen, for both teams' knives and gloves to be on it.
const CSS: &str = "
.cs2menu { width: 100%; height: 100%; }
#Backdrop { width: 100%; height: 100%; padding: 0px; world-blur: mipmapgaussian( 4, 4, 4 ); }
#Navbar { width: 100%; }
#NavbarHint { horizontal-align: right; vertical-align: center; margin-right: 72px; color: #ffffff66; font-size: 14px; }
#Close { horizontal-align: right; vertical-align: center; margin-right: 16px; }
#Page { width: 100%; height: 100%; flow-children: down; }
#Loadout { width: 100%; height: fill-parent-flow( 1 ); flow-children: down; margin-right: 0px; }
#Inventory { height: fill-parent-flow( 1 ); }
#Popups { width: 100%; height: 100%; }
#TooltipManager { width: 100%; height: 100%; }
.cs2menu .loadout-column .loadout-slot { height: 78px; }
.cs2menu .loadout-column { height: 528px; }
.cs2menu .loadout-column__title Label { width: fill-parent-flow( 1 ); white-space: nowrap; text-overflow: shrink; }
.AspectRatio4x3 .loadout-column { margin: 0px 5px; }
.AspectRatio4x3 .loadout-column .loadout-slot { width: 136px; }
.cs2menu .loadout-slot__image { width: 100%; height: 100%; }
.cs2menu .loadout-slot.cs2menu-current, .cs2menu .loadout-model-panel__slot.cs2menu-current { border: 2px solid white; background-color: rgba(143, 143, 143, 0.25); }
.cs2menu .loadout-grid__slots__ct .loadout-slot__name { opacity: 0.7; }
.cs2menu .loadout-grid__slots__t .loadout-slot__name { opacity: 0.7; }
#InvHead .loadout-grid__inv__navbar { height: 56px; margin: 0px 48px; width: fill-parent-flow( 1 ); }
#InvTitle { vertical-align: center; font-size: 22px; font-weight: bold; text-transform: uppercase; margin-right: 24px; }
#InvModes { vertical-align: center; flow-children: right; }
#InvSearch { width: 220px; margin-left: 16px; }
#InvSearchIcon { vertical-align: center; margin-left: 24px; }
#StickerBar { flow-children: right; height: 54px; margin: 0px 48px 10px 48px; width: fill-parent-flow( 1 ); }
.cs2menu-sticker-slot { width: 72px; height: 54px; margin-right: 6px; background-color: rgba(0, 0, 0, 0.25); border: 1px solid rgba(255, 255, 255, 0.1); }
.cs2menu-sticker-slot:hover { background-color: rgba(143, 143, 143, 0.144); }
.cs2menu-sticker-slot:selected { border: 2px solid white; }
.cs2menu-sticker-slot .RadioBox { visibility: collapse; }
.cs2menu-sticker-slot Image { width: 100%; height: 100%; }
#StickerTools { flow-children: right; vertical-align: center; horizontal-align: right; }
#StickerTools Label { vertical-align: center; margin: 0px 8px; color: #cccccc; }
#StickerWear { width: 160px; height: 24px; vertical-align: center; }
#StickerCollection { width: 260px; }
#StickerPlacer { horizontal-align: center; vertical-align: bottom; margin-bottom: 88px; padding: 8px 16px; flow-children: right; background-color: rgba(0, 0, 0, 0.5); }
#PlacerSlots { flow-children: right; vertical-align: center; }
.cs2menu-placer-column { flow-children: down; vertical-align: center; }
.cs2menu-placer-row { flow-children: right; height: 32px; }
.cs2menu-placer-row Label { vertical-align: center; color: #cccccc; font-size: 16px; }
.cs2menu-placer-row .cs2menu-placer-name { width: 150px; text-align: right; margin-right: 8px; }
.cs2menu-placer-row Slider { width: 200px; height: 24px; vertical-align: center; }
.cs2menu-placer-row .cs2menu-placer-value { width: 60px; margin-left: 8px; }
#PlacerReset, #StickerOnGun { vertical-align: center; }
#PlacerReset Label { font-size: 20px; }
.cs2menu InventoryItemList { padding: 8px 48px; height: fill-parent-flow( 1 ); }
#ListNote { vertical-align: center; margin: 0px 16px; color: #ffffffb0; font-size: 16px; width: fill-parent-flow( 1 ); white-space: nowrap; text-overflow: ellipsis; }
#InvHead #InvInspect { horizontal-align: right; }
#InspectPopup .popup-inspect-background { background-color: none; }
#InspectPopup .mainmenu-content__container--inspect { background-color: none; background-image: none; }
.cs2menu .item-tile__name { height: 40px; }
";

/// What the right-hand side picks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Slot {
    Agent,
    Knife,
    Gloves,
    /// A gun, by item name.
    Gun(String),
}

/// What the inventory shows for the slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Knives and gloves: which one.
    Model,
    Finish,
    Stickers,
    Charm,
}

/// The inventory's modes and CS2's names for them.
const MODES: [(Mode, &str); 4] = [(Mode::Model, "#Button_Model"), (Mode::Finish, "#Button_Weapon_Finish"), (Mode::Stickers, "#inv_nav_stickers"), (Mode::Charm, "#CSGO_Tool_Keychain")];

/// A tile's meaning.
#[derive(Debug, Clone, PartialEq)]
enum Choice {
    Agent(String),
    Knife(&'static str),
    AgentGloves,
    Gloves(String),
    NoFinish,
    Finish(String),
    Sticker(String),
    NoCharm,
    Charm(String),
}

/// A slot in a team's grid: its button, the item's image, rarity strip and name.
#[derive(Debug, Clone, Copy)]
struct SlotPanels {
    button: usize,
    image: usize,
    rarity: usize,
    name: Option<usize>,
}

struct TeamPanels {
    team_button: usize,
    agent: usize,
    knife: SlotPanels,
    gloves: SlotPanels,
    guns: Vec<(String, SlotPanels)>,
}

/// An item tile of the pool.
#[derive(Debug, Clone, Copy)]
struct Tile {
    root: usize,
    image: usize,
    name: usize,
    rarity: usize,
    /// The team's equipped mark (`ItemEquipped-ct` / `-t`).
    equipped: [usize; 2],
    button: usize,
}

/// A gun column: its title (a token, or text) and guns (item names).
struct Column {
    title: &'static str,
    guns: Vec<String>,
}

/// What changed for the game.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Loadout(Box<Loadout>),
    /// The loadout while a slider is dragged: shown, not saved yet.
    Preview(Box<Loadout>),
    Close,
    /// The item of a team's slot inspected, or the inspect popup closed (`None`).
    Inspect(Option<(usize, Slot)>),
    /// A drag over the inspected item: degrees across and up (the pointer's move over the
    /// panel's width, times a turn).
    Turn(f32, f32),
    /// The pointer pressed on the inspected item, or let go.
    Hold(bool),
    /// The wheel over the inspected item: notches, towards it positive.
    Zoom(i32),
    /// The action bar's view: the item, on an agent, or in first person.
    InspectView(InspectView),
    /// The agent the item is shown on (its item name and team).
    InspectAgent(String, usize),
    /// The weapon the inspected agent holds (its item name).
    AgentWeapon(String),
    /// The inspected agent's camera close up or not.
    CharZoom(bool),
    /// The agent's cheer or defeat played.
    Cheer(bool),
    /// The background map chosen (`ui_inspect_bkgnd_map`).
    Scenery(&'static str),
    /// The StatTrak™ kills made with an item in a finish back to zero.
    ResetCount(String, Option<String>),
    /// A drag over the inspected item with the right or middle button: across and down, in
    /// shares of the panel's width and height.
    Pan(f32, f32),
}

/// What the inspect popup shows the item as (`popup-inspect-view`'s radio buttons).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectView {
    Item,
    Character,
    Lookat,
}

/// The inspect popup's panels: the popup, its model panel (a drag's width), its header (the
/// item's name) with its name tag and rarity bar, its close button and its action bar with its
/// views' radio buttons (the item, on an agent, in first person), the scenery's button, the
/// agents' drop-down and its panel, the character buttons (cheer, defeat, voice, zoom, scenery,
/// the weapon's drop-down) and their panel, the certificate; the maps' menu and its buttons.
#[derive(Debug, Clone)]
struct InspectPanels {
    root: usize,
    model: usize,
    header: usize,
    custom_name: usize,
    bar: usize,
    close: usize,
    actions: usize,
    views: [usize; 3],
    scenery: usize,
    char_models: usize,
    char_dropdown: usize,
    char_buttons: usize,
    cheer: usize,
    defeat: usize,
    voice: usize,
    zoom: usize,
    scenery_char: usize,
    agent_weapons: usize,
    cert: usize,
    maps_menu: usize,
    maps_body: usize,
    maps: Vec<(usize, &'static str)>,
}

/// The inspected gun's stickers' controls (not CS2's own, whose inventory places a sticker as
/// it is put on): each slot's button and image, the sliders of the picked one's place — along
/// the gun's sticker coordinates' two axes, turned — and scrape with their values, and the
/// button putting it back where the slot has it.
struct Placer {
    root: usize,
    slots: Vec<(usize, usize)>,
    sliders: [usize; 4],
    values: [usize; 4],
    reset: usize,
}

/// The placer's sliders' names.
const PLACER: [&str; 4] = ["#Workshop_Preview_X_Offset", "#Workshop_Preview_Y_Offset", "#Workshop_Preview_Rotation", "#CS2Port_Loadout_Scrape"];

pub struct MenuView {
    pub doc: Document,
    pub ui: Ui,
    catalog: Arc<Catalog>,
    loadout: Loadout,
    team: usize,
    slot: Slot,
    mode: Mode,
    sticker_slot: u8,
    sticker_collection: Option<usize>,
    // Panels.
    loadout_root: usize,
    close: usize,
    teams: [TeamPanels; 2],
    inv_title: usize,
    modes: [usize; 4],
    search: usize,
    search_clear: usize,
    /// The button inspecting the slot's item.
    inspect_button: usize,
    list: usize,
    list_note: usize,
    /// The finish's and the item's settings.
    skin: SkinBar,
    sticker_bar: usize,
    sticker_slots: Vec<(usize, usize)>,
    sticker_wear: usize,
    sticker_remove: usize,
    sticker_on_gun: usize,
    /// The inspected gun's sticker placer, the slot it is at, and where the sticker was when
    /// the slider held was taken.
    placer: Placer,
    placer_slot: u8,
    placing: Option<StickerPlace>,
    /// The guns' sticker slots read so far, by item.
    markup: HashMap<String, Arc<[StickerSlot]>>,
    collection: usize,
    tile_node: Node,
    tiles: Vec<Tile>,
    choices: Vec<Choice>,
    /// What the list shows (its slot, mode, collection and search), to scroll it back up when
    /// that changes.
    shown: Option<(Slot, Mode, Option<usize>, String)>,
    /// The inspect popup, the slot it inspects, and where the pointer holding the item was
    /// last (layout units).
    inspect: Option<InspectPanels>,
    inspecting: Option<(usize, Slot)>,
    holding: Option<(f32, f32)>,
    /// Where the pointer panning the view was last (layout units).
    panning: Option<(f32, f32)>,
    /// The agents' drop-down's agents (item name, team) and the agent weapons' drop-down's
    /// weapons (their settings' values, `ak47`).
    char_models: Vec<(String, usize)>,
    agent_weapons: Vec<String>,
    /// The main menu's agent as its settings choose it: the inspect popup's agents begin so.
    vanity: crate::VanityChoice,
    /// The StatTrak™ kills.
    counts: Arc<Counts>,
}

fn node(kind: &str, id: &str, class: &str) -> Node {
    let mut attrs = vec![("class".to_owned(), class.to_owned())];
    if !id.is_empty() {
        attrs.push(("id".to_owned(), id.to_owned()));
    }
    Node { kind: kind.to_owned(), attrs, children: Vec::new() }
}

fn attr(mut n: Node, name: &str, value: &str) -> Node {
    n.attrs.push((name.to_owned(), value.to_owned()));
    n
}

fn kids(mut n: Node, children: Vec<Node>) -> Node {
    n.children = children;
    n
}

/// An icon path as panels take it (`…_png.vtex`).
fn src(path: &str) -> String {
    path.strip_suffix("_c").unwrap_or(path).to_owned()
}

/// The guns in finishes, in CS2's columns: pistols, mid-tier (SMGs), heavy, rifles, snipers.
fn columns(catalog: &Catalog) -> Vec<Column> {
    let groups: [(&str, &[&str]); 5] = [
        ("#LoadoutSlot_Secondary", &["weapon_glock", "weapon_usp_silencer", "weapon_hkp2000", "weapon_p250", "weapon_deagle", "weapon_elite", "weapon_fiveseven"]),
        ("#LoadoutSlot_SMG", &["weapon_mac10", "weapon_mp9", "weapon_mp5sd", "weapon_ump45", "weapon_p90"]),
        ("#LoadoutSlot_Heavy", &["weapon_nova", "weapon_xm1014", "weapon_m249"]),
        ("#LoadoutSlot_Rifle", &["weapon_galilar", "weapon_famas", "weapon_ak47", "weapon_m4a1_silencer", "weapon_m4a1", "weapon_sg556", "weapon_aug"]),
        ("#SFUI_WPNHUD_SNIPER", &["weapon_ssg08", "weapon_awp", "weapon_g3sg1", "weapon_scar20"]),
    ];
    let have: Vec<String> = cs2_items::gun_models().filter_map(|m| catalog.item_by_model(m)).filter(|i| !catalog.finishes(&i.name).is_empty()).map(|i| i.name.clone()).collect();
    groups.iter().map(|(title, names)| Column { title, guns: names.iter().filter(|n| have.iter().any(|h| h == *n)).map(|n| (*n).to_owned()).collect() }).filter(|c| !c.guns.is_empty()).collect()
}

/// A knife's item (a [`KNIVES`] name).
fn knife_item<'a>(catalog: &'a Catalog, knife: &str) -> Option<&'a cs2_assets::items::Item> {
    catalog.item_by_model(&cs2_items::knife_model(knife))
}

/// A slot's panels: a button with the item's image, its rarity strip and (in the columns) its
/// name.
fn slot_node(class: &str, id: &str, named: bool) -> Node {
    let mut children = vec![node("ItemImage", "", "loadout-slot__image"), node("Panel", "", "loadout-slot-rarity")];
    if named {
        children.push(node("Label", "", "loadout-slot__name"));
    }
    kids(attr(node("Button", id, class), "scaling", "stretch-to-fit-preserve-aspect"), children)
}

/// A team's half of the grid, as the screen's layout has it (CT: team button, then grid; T: grid,
/// then team button).
fn team_node(team: usize, columns: &[Column]) -> Node {
    let tag = if team == loadout::CT { "ct" } else { "t" };
    let row_slots = kids(node("Panel", "", "loadout-grid__row-slots"), vec![slot_node("loadout-model-panel__slot", &format!("Knife-{tag}"), false), slot_node("loadout-model-panel__slot", &format!("Gloves-{tag}"), false)]);
    let agent = kids(attr(node("Image", &format!("Agent-{tag}"), "loadout-grid__agent"), "scaling", "stretch-to-fit-preserve-aspect"), vec![attr(node("Label", "", "loadout-grid-team_title stratum-bold-italic"), "text", if team == loadout::CT { "#loadout_equip_ct" } else { "#loadout_equip_t" })]);
    let mut button = attr(attr(node("ToggleButton", &format!("Team-{tag}"), "loadout-team-select-btn"), "data-team", tag), "group", "loudout-team-btns");
    button.children = vec![agent, row_slots];
    let cols: Vec<Node> = columns
        .iter()
        .enumerate()
        .map(|(k, c)| {
            // The columns' titles filter CS2's inventory; here they only name the columns.
            let mut col = vec![attr(attr(attr(node("RadioButton", "", "loadout-column__title"), "text", c.title), "group", &format!("cols-{tag}")), "disabled", "true")];
            col.extend(c.guns.iter().enumerate().map(|(n, g)| slot_node(if n + 1 < c.guns.len() { "loadout-slot loadout-slot--margin-bottom" } else { "loadout-slot" }, &format!("Gun-{tag}-{g}"), true)));
            kids(attr(node("Panel", &format!("Column-{tag}-{k}"), "loadout-column"), "data-slot", c.title), col)
        })
        .collect();
    let grid = kids(node("Panel", "", "loadout-grid__slots__container"), cols);
    let section = node("Panel", &format!("Section-{tag}"), &format!("loadout-grid__slots__{tag}"));
    if team == loadout::CT { kids(section, vec![button, grid]) } else { kids(section, vec![grid, button]) }
}

impl MenuView {
    /// The menu over `catalog`'s items for `loadout`, on the team `team` (the local player's).
    pub fn new(pano: &Panorama, catalog: Arc<Catalog>, loadout: Loadout, team: Option<usize>) -> MenuView {
        let columns = columns(&catalog);
        let tile_node = pano.layout(ITEM_TILE).map(|l| l.root).map_err(|e| log::warn!("CS2 menu: {ITEM_TILE}: {e}")).unwrap_or_else(|_| node("Panel", "", "item-tile"));
        let navbar = kids(
            node("Panel", "Navbar", "content-navbar__tabs content-navbar__tabs--noflow"),
            vec![
                kids(
                    node("Panel", "", "content-navbar__tabs__center-container"),
                    vec![kids(attr(node("RadioButton", "TabLoadout", "content-navbar__tabs__btn"), "group", "menutabs"), vec![attr(node("Label", "", ""), "text", "#inv_nav_loadout")])],
                ),
                attr(node("Label", "NavbarHint", ""), "text", "#CS2Port_Loadout_Hint"),
                kids(node("Button", "Close", "IconButton"), vec![attr(attr(attr(node("Image", "", ""), "src", "panorama/images/icons/ui/cancel.vsvg"), "texturewidth", "28"), "textureheight", "28")]),
            ],
        );
        let modes: Vec<Node> = MODES.iter().map(|(m, text)| kids(attr(node("RadioButton", &format!("Mode-{m:?}"), "content-navbar__tabs__btn"), "group", "invmodes"), vec![attr(node("Label", "", ""), "text", text)])).collect();
        let inv_bar = kids(
            node("Panel", "", "loadout-grid__inv__navbar"),
            vec![
                node("Label", "InvTitle", ""),
                kids(node("Panel", "InvModes", ""), modes),
                attr(attr(attr(node("Image", "InvSearchIcon", ""), "src", "panorama/images/icons/ui/search.vsvg"), "texturewidth", "24"), "textureheight", "24"),
                attr(node("TextEntry", "InvSearch", "search-textentry"), "placeholder", "#inv_search_default"),
                kids(node("Button", "InvSearchClear", ""), vec![attr(attr(attr(node("Image", "", ""), "src", "panorama/images/icons/ui/cancel.vsvg"), "texturewidth", "20"), "textureheight", "20")]),
                attr(node("Label", "ListNote", ""), "text", ""),
                button("InvInspect", "#inv_context_preview"),
            ],
        );
        let sticker_slots: Vec<Node> = (0..STICKER_SLOTS)
            .map(|k| kids(attr(node("RadioButton", &format!("StickerSlot{k}"), "cs2menu-sticker-slot"), "group", "stickerslots"), vec![attr(node("Image", &format!("StickerSlotImage{k}"), ""), "scaling", "stretch-to-fit-preserve-aspect")]))
            .collect();
        let sticker_bar = kids(
            node("Panel", "StickerBar", ""),
            vec![
                kids(node("Panel", "", "left-right-flow"), sticker_slots),
                kids(
                    node("Panel", "StickerTools", ""),
                    vec![
                        attr(node("Label", "", ""), "text", "#CS2Port_Loadout_Scrape"),
                        node("Slider", "StickerWear", "HorizontalSlider"),
                        kids(node("Button", "StickerOnGun", "PopupButton"), vec![attr(node("Label", "", ""), "text", "#CS2Port_Loadout_PlaceSticker")]),
                        kids(node("Button", "StickerRemove", "PopupButton"), vec![attr(node("Label", "", ""), "text", "#inv_context_unequip")]),
                        kids(attr(node("DropDown", "StickerCollection", "content-navbar__tabs__dropdown"), "menuclass", "DropDownMenu Width-300"), vec![attr(node("Label", "", ""), "text", "#CS2Port_Loadout_AllCollections")]),
                    ],
                ),
            ],
        );
        let list = kids(
            attr(node("InventoryItemList", "ItemList", "loadout-item-list"), "hittest", "true"),
            vec![kids(node("VerticalScrollBar", "", ""), vec![node("Panel", "ScrollThumb", "ScrollThumb")])],
        );
        let head = kids(node("Panel", "InvHead", ""), vec![inv_bar, skin_bar_node(), sticker_bar]);
        let inventory = kids(node("Panel", "Inventory", "loadout-grid__inv"), vec![head, list]);
        let slots = kids(
            node("Panel", "", "loadout-grid__slots"),
            vec![kids(node("Panel", "", "full-width full-height"), vec![team_node(loadout::CT, &columns), node("Panel", "", "loudout-grid-clip-line"), team_node(loadout::T, &columns)])],
        );
        let loadout_panel = kids(node("Panel", "Loadout", "loadout-grid-container"), vec![slots, inventory]);
        let (mut inspect_nodes, inspect_styles) = inspect_popup(pano).map_or((Vec::new(), Vec::new()), |(n, s)| (n, s));
        // Over the popup, under its maps' menu.
        inspect_nodes.insert(inspect_nodes.len().min(1), placer_node());
        let root = kids(
            node("Panel", "", "cs2menu"),
            vec![
                node("Panel", "Backdrop", "mainmenu-content__container"),
                kids(attr(node("Panel", "Page", ""), "hittest", "false"), vec![navbar, loadout_panel]),
                kids(attr(node("Panel", "Popups", ""), "hittest", "false"), inspect_nodes),
            ],
        );
        // The text tooltips (the inspect popup's buttons') over the popups.
        let mut root = root;
        if let Some(popups) = root.children.last_mut() {
            popups.children.push(attr(node("CSGOTooltipManager", "TooltipManager", ""), "hittest", "false"));
        }
        let mut styles: Vec<&str> = STYLES.to_vec();
        for sheet in inspect_styles.iter().map(String::as_str).chain(cs2_panorama::ui::TOOLTIP_STYLES) {
            if !styles.contains(&sheet) {
                styles.push(sheet);
            }
        }
        let mut doc = pano.build(&root, &styles, &[CSS, skin_bar::CSS].concat(), &ELEMENTS);
        let tree = &doc.tree;
        let find = |id: &str| tree.find(0, id).unwrap_or(0);
        let slot_panels = |id: &str| {
            let button = find(id);
            let kid = |class: &str| tree.panels[button].children.iter().copied().find(|&c| tree.panels[c].classes.iter().any(|k| k == class)).unwrap_or(button);
            SlotPanels { button, image: kid("loadout-slot__image"), rarity: kid("loadout-slot-rarity"), name: tree.panels[button].children.iter().copied().find(|&c| tree.panels[c].classes.iter().any(|k| k == "loadout-slot__name")) }
        };
        let team_panels = |team: usize| {
            let tag = if team == loadout::CT { "ct" } else { "t" };
            TeamPanels {
                team_button: find(&format!("Team-{tag}")),
                agent: find(&format!("Agent-{tag}")),
                knife: slot_panels(&format!("Knife-{tag}")),
                gloves: slot_panels(&format!("Gloves-{tag}")),
                guns: columns.iter().flat_map(|c| c.guns.iter()).map(|g| (g.clone(), slot_panels(&format!("Gun-{tag}-{g}")))).collect(),
            }
        };
        let teams = [team_panels(loadout::T), team_panels(loadout::CT)];
        let ids = (
            find("Loadout"),
            find("TabLoadout"),
            find("Close"),
            find("InvTitle"),
            [find("Mode-Model"), find("Mode-Finish"), find("Mode-Stickers"), find("Mode-Charm")],
            find("InvSearch"),
            find("ItemList"),
            find("ListNote"),
        );
        let (search_clear, inspect_button, skin) = (find("InvSearchClear"), find("InvInspect"), SkinBar::find(tree));
        let stickers = (find("StickerBar"), (0..STICKER_SLOTS).map(|k| (find(&format!("StickerSlot{k}")), find(&format!("StickerSlotImage{k}")))).collect::<Vec<_>>(), find("StickerWear"), find("StickerRemove"), find("StickerCollection"));
        let sticker_on_gun = find("StickerOnGun");
        let placer = Placer {
            root: find("StickerPlacer"),
            slots: (0..STICKER_SLOTS).map(|k| (find(&format!("PlacerSlot{k}")), find(&format!("PlacerSlotImage{k}")))).collect(),
            sliders: std::array::from_fn(|k| find(&format!("Placer{k}"))),
            values: std::array::from_fn(|k| find(&format!("PlacerValue{k}"))),
            reset: find("PlacerReset"),
        };
        let inspect = (|| {
            let root = tree.find(0, "InspectPopup")?;
            let maps_menu = tree.find(0, "InspectMapsMenu")?;
            let at = |id: &str| tree.find(root, id);
            Some(InspectPanels {
                root,
                model: at("PopUpInspectModelOrImage")?,
                header: at("PopUpInspectHeader")?,
                custom_name: at("InspectCustomName")?,
                bar: at("InspectBar")?,
                close: at("InspectCloseBtn")?,
                actions: at("PopUpInspectActionBar")?,
                views: [at("InspectWeaponBtn")?, at("InspectCharBtn")?, at("LookatWeaponBtn")?],
                scenery: at("ChangeScenery")?,
                char_models: at("InspectCharModelsControls")?,
                char_dropdown: at("InspectDropdownCharModels")?,
                char_buttons: at("id-character-button-container")?,
                cheer: at("PlayCheer")?,
                defeat: at("PlayDefeat")?,
                voice: at("PreviewModelVoice")?,
                zoom: at("LoadoutSingleItemModelZoom")?,
                scenery_char: at("ChangeSceneryChar")?,
                agent_weapons: at("LoadoutSingleItemModelWeaponChoice")?,
                cert: at("InspectItemCert")?,
                maps: INSPECT_MAPS.iter().filter_map(|m| Some((tree.find(maps_menu, &format!("InspectMap-{m}"))?, *m))).collect(),
                maps_body: tree.find(maps_menu, "ContextMenuBody")?,
                maps_menu,
            })
        })();
        let mut ui = Ui::new();
        ui.add_popups(find("Popups"));
        ui.set_tooltips(find("TooltipManager"));
        // The drop-down's options: every collection.
        let collection = stickers.4;
        for (name, members) in &catalog.sticker_collections {
            let l = doc.tree.create(collection, "Label", None, &[], "");
            doc.tree.set_literal(l, &format!("{name} ({})", members.len()));
            doc.tree.set_hidden(l, true);
        }
        if let Some(&first) = doc.tree.panels[collection].children.get(1) {
            let all = format!("{} ({})", catalog.text("#Inv_Category_any"), catalog.stickers.len());
            doc.tree.set_literal(first, &all);
            let shown = doc.tree.panels[collection].children[0];
            doc.tree.set_literal(shown, &all);
        }
        let mut view = MenuView {
            doc,
            ui,
            catalog,
            loadout,
            team: team.unwrap_or(loadout::CT),
            slot: Slot::Knife,
            mode: Mode::Model,
            sticker_slot: 0,
            sticker_collection: None,
            loadout_root: ids.0,
            close: ids.2,
            teams,
            inv_title: ids.3,
            modes: ids.4,
            search: ids.5,
            search_clear,
            inspect_button,
            list: ids.6,
            list_note: ids.7,
            skin,
            sticker_bar: stickers.0,
            sticker_slots: stickers.1,
            sticker_wear: stickers.2,
            sticker_remove: stickers.3,
            sticker_on_gun,
            placer,
            placer_slot: 0,
            placing: None,
            markup: HashMap::new(),
            collection,
            tile_node,
            tiles: Vec::new(),
            choices: Vec::new(),
            shown: None,
            inspect: inspect.clone(),
            inspecting: None,
            holding: None,
            panning: None,
            char_models: Vec::new(),
            agent_weapons: Vec::new(),
            vanity: crate::VanityChoice::default(),
            counts: Arc::default(),
        };
        if let Some(i) = inspect {
            for id in INSPECT_LEFT_OUT {
                if let Some(p) = view.doc.tree.find(i.root, id) {
                    view.doc.tree.set_hidden(p, true);
                }
            }
            view.doc.tree.set_hidden(i.root, true);
            view.doc.tree.set_hidden(i.maps_menu, true);
        }
        set_hidden(&mut view.doc, view.placer.root, true);
        cs2_panorama::ui::select_radio(&mut view.doc, ids.1);
        view.refresh();
        view
    }

    /// The game's loadout (as saved).
    pub fn set_state(&mut self, loadout: Loadout) {
        if loadout != self.loadout {
            self.loadout = loadout;
            self.refresh();
        }
    }

    /// The main menu's agent as its settings choose it.
    pub fn set_vanity(&mut self, vanity: crate::VanityChoice) {
        self.vanity = vanity;
    }

    /// The StatTrak™ kills.
    pub fn set_counts(&mut self, counts: Arc<Counts>) {
        self.counts = counts;
        self.fill_inventory_bar();
    }

    /// Opening again: the local player's team, no popup.
    pub fn reopen(&mut self, team: Option<usize>) {
        if self.inspecting.is_some() {
            self.close_inspect();
        }
        if let Some(t) = team.filter(|&t| t != self.team) {
            self.team = t;
            self.refresh();
        }
        self.doc.dirty = true;
    }

    /// The menu is shutting: what is being typed for the item is taken, a slider held is as let
    /// go (the button's release goes to the game), and no entry keeps the keyboard. What that
    /// changed for the game.
    pub fn shut(&mut self) -> Vec<Change> {
        let mut out = Vec::new();
        if let Some(entry) = self.ui.focus().filter(|e| self.skin.entries().contains(e)) {
            self.event(Event::Submitted(entry), &mut out);
        }
        self.ui.blur(&mut self.doc);
        if let Some(e) = self.ui.let_go(&mut self.doc) {
            self.event(e, &mut out);
        }
        self.fill_inventory_bar();
        out
    }

    /// Input; what it changed for the game.
    pub fn input(&mut self, input: Input) -> Vec<Change> {
        if self.inspecting.is_some() {
            return self.inspect_input(input);
        }
        let typing = self.ui.focus();
        let pressed = input == Input::Button(true);
        let events = match input {
            Input::Pointer(x, y) => self.ui.pointer_move(&mut self.doc, x, y),
            Input::Button(down) => self.ui.pointer_button(&mut self.doc, down),
            Input::Middle(_) => Vec::new(),
            Input::Context(down) => {
                return match self.slot_under_pointer().filter(|_| down) {
                    Some(at) => self.open_inspect(at),
                    None => Vec::new(),
                };
            }
            Input::Wheel(n) => {
                if let Some(changes) = self.wheel_skin(n) {
                    return changes;
                }
                self.ui.wheel(&mut self.doc, n);
                Vec::new()
            }
            Input::Text(t) | Input::Paste(t) => self.ui.text(&mut self.doc, &t),
            Input::Key(Key::Escape) if self.ui.focus().is_none() && !self.ui.menu_open() => return vec![Change::Close],
            Input::Key(k) => self.ui.key(&mut self.doc, k).1,
        };
        let mut out = Vec::new();
        for e in events {
            self.event(e, &mut out);
        }
        let focus = self.ui.focus();
        // What is typed for the item is taken when a press elsewhere ends it, Esc leaves the old.
        if let Some(entry) = typing.filter(|e| focus != Some(*e) && self.skin.entries().contains(e)) {
            if pressed {
                self.event(Event::Submitted(entry), &mut out);
            }
            self.fill_inventory_bar();
        }
        // A number's entry taken is empty for a new one, the old showing through.
        if let Some(entry) = focus.filter(|e| typing != Some(*e) && self.skin.numbers().contains(e)) {
            set_entry(&mut self.doc, entry, "");
        }
        out
    }

    /// The slot whose button is under the pointer: its team and slot.
    fn slot_under_pointer(&self) -> Option<(usize, Slot)> {
        let hovered = self.ui.hovered();
        let on = |p: usize| hovered.contains(&p);
        for team in [loadout::T, loadout::CT] {
            let t = &self.teams[team];
            if on(t.agent) {
                return Some((team, Slot::Agent));
            }
            if on(t.knife.button) {
                return Some((team, Slot::Knife));
            }
            if on(t.gloves.button) {
                return Some((team, Slot::Gloves));
            }
            if let Some((g, _)) = t.guns.iter().find(|(_, s)| on(s.button)) {
                return Some((team, Slot::Gun(g.clone())));
            }
        }
        None
    }

    /// The inspect popup over the menu for team `team`'s `slot`: its header naming the item as
    /// the slot shows it, its bar in the item's rarity's colour (`_SetName`, `_SetRarity`).
    fn open_inspect(&mut self, (team, slot): (usize, Slot)) -> Vec<Change> {
        let Some(i) = self.inspect.clone() else { return Vec::new() };
        let catalog = Arc::clone(&self.catalog);
        let tl = self.loadout.teams[team].clone();
        let item = match &slot {
            Slot::Agent => Some(tl.agent.clone()),
            Slot::Knife => knife_item(&catalog, &tl.knife).map(|i| i.name.clone()),
            Slot::Gloves => tl.gloves.clone(),
            Slot::Gun(g) => Some(g.clone()),
        };
        let (name, color) = match item.as_deref() {
            Some(item) => {
                let l = look(&catalog, &tl, item);
                (l.name, l.color)
            }
            None => (agent_gloves_name(&catalog, team), None),
        };
        self.doc.tree.set_panel_var(i.header, "item_name", name);
        // `InspectCustomName`: the name tag's under the item's own.
        let tag = item.as_deref().and_then(|item| tl.name_tags.get(item)).filter(|_| slot != Slot::Gloves && slot != Slot::Agent);
        self.doc.tree.set_panel_var(i.header, "item_custom_name", tag.cloned().unwrap_or_default());
        self.set_class(i.custom_name, "hidden", tag.is_none());
        set_hidden(&mut self.doc, i.custom_name, tag.is_none());
        self.doc.touch(i.header);
        set_style(&mut self.doc, i.bar, &color.map_or_else(String::new, |c| format!("wash-color: {c};")));
        // The action bar as `_ShowButtonsForWeaponInspect` and `_ShowButtonsForCharacterInspect`
        // set it: a gun's or a knife's views and the agents to show it on, the scenery but for an
        // agent, an agent's own buttons.
        let weapon = matches!(slot, Slot::Gun(_) | Slot::Knife);
        for &v in &i.views {
            self.set_class(v, "hidden", !weapon);
        }
        cs2_panorama::ui::select_radio(&mut self.doc, i.views[0]);
        self.set_class(i.scenery, "hidden", slot == Slot::Agent);
        self.set_class(i.char_models, "hidden", true);
        self.set_class(i.char_buttons, "hidden", slot != Slot::Agent);
        self.hide_maps();
        if weapon {
            // `_SetDropdown`: the agents of the teams the item is for, the main menu's agent
            // chosen (an item of both teams: the main menu's team's).
            let it = item.as_deref().and_then(|n| catalog.item(n));
            let (t_item, ct_item) = it.map_or((true, true), |i| (i.terrorists, i.counter_terrorists));
            self.char_models = valid_agents(&catalog, &self.loadout).into_iter().filter(|(_, t)| (*t == loadout::T && t_item) || (*t == loadout::CT && ct_item)).collect();
            let names: Vec<String> = self.char_models.iter().map(|(a, _)| format!("• {}", catalog.item(a).map_or(a.as_str(), |i| catalog.text(&i.item_name)))).collect();
            crate::settings::fill_options(&mut self.doc, i.char_dropdown, &names);
            let of = if t_item && ct_item { self.vanity.team } else { team };
            let main = &self.loadout.teams[of].agent;
            let own = self.char_models.iter().position(|(a, t)| *t == of && a == main).unwrap_or(0);
            cs2_panorama::ui::choose(&mut self.doc, i.char_dropdown, own);
        }
        if slot == Slot::Agent {
            // The weapons the team's agent may hold, the main menu's chosen.
            let held = &self.vanity.teams[team];
            self.agent_weapons = held.weapons.iter().map(|(value, _)| value.clone()).collect();
            let names: Vec<String> = held.weapons.iter().map(|(_, name)| name.clone()).collect();
            let chosen = held.weapon;
            crate::settings::fill_options(&mut self.doc, i.agent_weapons, &names);
            cs2_panorama::ui::choose(&mut self.doc, i.agent_weapons, chosen);
            cs2_panorama::ui::set_selected(&mut self.doc, i.zoom, false);
            // Cheer and defeat where the agent has them (`GetDefaultCheer`, `GetDefaultDefeat`).
            let agent = catalog.item(&tl.agent);
            self.set_enabled(i.cheer, agent.is_some_and(|a| a.default_cheer.is_some()));
            self.set_enabled(i.defeat, agent.is_some_and(|a| a.default_defeat.is_some()));
        }
        // The certificate (`GetItemCertificateInfo`): a painted item's.
        let painted = match &slot {
            Slot::Gloves => Some(tl.gloves.clone().unwrap_or_else(|| (if team == loadout::T { "t_gloves" } else { "ct_gloves" }).to_owned())),
            Slot::Agent => None,
            _ => item.clone(),
        };
        let cert = painted.as_deref().and_then(|it| certificate(&catalog, &tl, it, slot == Slot::Gloves));
        self.set_class(i.cert, "hidden", cert.is_none());
        set_hidden(&mut self.doc, i.cert, cert.is_none());
        if let Some(text) = cert {
            let p = &mut self.doc.tree.panels[i.cert].attrs;
            p.retain(|(k, _)| k != "onmouseover");
            p.push(("onmouseover".to_owned(), format!("UiToolkitAPI.ShowTextTooltip( 'InspectItemCert', '{text}' );")));
        }
        self.show_inspect(true);
        self.inspecting = Some((team, slot.clone()));
        self.placer_slot = self.sticker_slot;
        self.fill_placer();
        vec![Change::Inspect(Some((team, slot)))]
    }

    /// The inspected gun and its team when it has stickers to place.
    fn stickered(&self) -> Option<(usize, String)> {
        match &self.inspecting {
            Some((team, Slot::Gun(gun))) if self.loadout.teams[*team].stickers.get(gun).is_some_and(|s| !s.is_empty()) => Some((*team, gun.clone())),
            _ => None,
        }
    }

    /// The slot `slot` of `gun` as team `team` has it painted (on the mesh its finish is for),
    /// from its model, read at the gun's first.
    fn slot_markup(&mut self, team: usize, gun: &str, slot: u8) -> Option<StickerSlot> {
        let catalog = Arc::clone(&self.catalog);
        let slots = self.markup.entry(gun.to_owned()).or_insert_with(|| {
            let model = cs2_items::gun_models().find(|m| catalog.item_by_model(m).is_some_and(|i| i.name == gun));
            let read = |path: &str| cs2_assets::package().and_then(|vpk| cs2_assets::read_resource(&vpk, path)).and_then(|r| cs2_assets::mesh::sticker_slots(&r));
            model.and_then(|m| read(m).map_err(|e| log::warn!("CS2 menu: {m}: {e}")).ok()).unwrap_or_default().into()
        });
        let legacy = self.loadout.teams[team].skins.get(gun).and_then(|s| catalog.kit(&s.paint)).is_some_and(|k| k.legacy);
        let of = |any: bool| slots.iter().find(|s| s.index == u32::from(slot) && (any || s.legacy == legacy));
        of(false).or_else(|| of(true)).cloned()
    }

    /// The placer as the inspected gun's stickers are; out without any.
    fn fill_placer(&mut self) {
        let worn = self.stickered();
        set_hidden(&mut self.doc, self.placer.root, worn.is_none());
        let Some((team, gun)) = worn else { return };
        let on = self.loadout.teams[team].stickers.get(&gun).cloned().unwrap_or_default();
        if !on.contains_key(&self.placer_slot) {
            self.placer_slot = on.keys().next().copied().unwrap_or(0);
        }
        let catalog = Arc::clone(&self.catalog);
        for (k, (button, image)) in self.placer.slots.clone().into_iter().enumerate() {
            let sticker = on.get(&(k as u8));
            let icon = sticker.and_then(|s| catalog.sticker(&s.kit)).map(Catalog::sticker_icon);
            set_src(&mut self.doc, image, icon.as_deref());
            set_hidden(&mut self.doc, button, sticker.is_none());
            if k as u8 == self.placer_slot {
                cs2_panorama::ui::select_radio(&mut self.doc, button);
            }
        }
        let Some(s) = on.get(&self.placer_slot) else { return };
        let [least, greatest] = self.slot_markup(team, &gun, self.placer_slot).map_or([[0.0; 2]; 2], |m| m.reach());
        for (axis, at) in [s.place.x, s.place.y].into_iter().enumerate() {
            let room = greatest[axis] - least[axis];
            self.set_enabled(self.placer.sliders[axis], room > 0.0);
            self.set_slider(self.placer.sliders[axis], if room > 0.0 { (at - least[axis]) / room } else { 0.5 });
        }
        self.set_slider(self.placer.sliders[2], s.place.rotation / 360.0 + 0.5);
        self.set_slider(self.placer.sliders[3], s.wear);
        self.show_place(s);
    }

    fn set_slider(&mut self, slider: usize, value: f32) {
        if self.doc.tree.set_value(slider, value.clamp(0.0, 1.0)) {
            self.doc.touch(slider);
        }
    }

    /// The placer's values as sticker `s` has them.
    fn show_place(&mut self, s: &Sticker) {
        let texts = [format!("{:+.3}", s.place.x), format!("{:+.3}", s.place.y), format!("{:.0}°", s.place.rotation), format!("{:.0}%", s.wear * 100.0)];
        for (label, text) in self.placer.values.into_iter().zip(texts) {
            set_text(&mut self.doc, label, &text);
        }
    }

    /// Slider `k` of the placer at `value`, held or let go (`ended`): the sticker there on the
    /// gun, saved once the slider is let go. Moved, it stays on the slot's area
    /// ([`StickerSlot::held`]), from where it was as the slider was taken.
    fn slide_sticker(&mut self, k: usize, value: f32, ended: bool) -> Option<Change> {
        let (team, gun) = self.stickered()?;
        let slot = self.placer_slot;
        let markup = self.slot_markup(team, &gun, slot);
        let s = self.loadout.teams[team].stickers.get_mut(&gun)?.get_mut(&slot)?;
        let mut place = *self.placing.get_or_insert(s.place);
        match k {
            0 | 1 => {
                let markup = markup?;
                let [least, greatest] = markup.reach();
                let mut moved = [place.x, place.y];
                moved[k] = least[k] + (greatest[k] - least[k]) * value;
                [place.x, place.y] = markup.held(moved);
            }
            // (Whole degrees.)
            2 => place.rotation = (value * 360.0 - 180.0).round(),
            _ => s.wear = value,
        }
        s.place = place;
        let s = s.clone();
        let loadout = Box::new(self.loadout.clone());
        if ended {
            self.placing = None;
            self.fill_placer();
            return Some(Change::Loadout(loadout));
        }
        self.show_place(&s);
        Some(Change::Preview(loadout))
    }

    /// The picked sticker back where its slot has it.
    fn reset_place(&mut self) -> Option<Change> {
        let (team, gun) = self.stickered()?;
        self.loadout.teams[team].stickers.get_mut(&gun)?.get_mut(&self.placer_slot)?.place = StickerPlace::default();
        self.fill_placer();
        Some(Change::Loadout(Box::new(self.loadout.clone())))
    }

    fn set_class(&mut self, p: usize, class: &str, on: bool) {
        if self.doc.tree.set_class(p, class, on) {
            self.doc.touch(p);
        }
    }

    fn set_enabled(&mut self, p: usize, on: bool) {
        cs2_panorama::ui::set_enabled(&mut self.doc, p, on);
        self.doc.touch(p);
    }

    /// The background maps' menu at the pointer.
    fn show_maps(&mut self) {
        let Some(menu) = self.inspect.as_ref().map(|i| i.maps_menu) else { return };
        let at = self.ui.pointer();
        cs2_panorama::ui::open_context_menu(&mut self.doc, menu, at);
        self.doc.dirty = true;
    }

    fn hide_maps(&mut self) {
        if let Some(i) = &self.inspect {
            let menu = i.maps_menu;
            set_hidden(&mut self.doc, menu, true);
        }
    }

    /// The popup in place of the menu's own panels, or out.
    fn show_inspect(&mut self, on: bool) {
        let Some(root) = self.inspect.as_ref().map(|i| i.root) else { return };
        set_hidden(&mut self.doc, root, !on);
        for id in ["Backdrop", "Navbar", "Loadout", "Inventory"] {
            if let Some(p) = self.doc.tree.find(0, id) {
                set_hidden(&mut self.doc, p, on);
            }
        }
        self.doc.dirty = true;
    }

    /// Input while the popup shows: Esc and its close button close it; a press over the item
    /// (not on the action bar or the placer) holds it, moving then turns it.
    fn inspect_input(&mut self, input: Input) -> Vec<Change> {
        let Some(i) = self.inspect.clone() else { return Vec::new() };
        let mut out = Vec::new();
        match input {
            Input::Pointer(x, y) => {
                for e in self.ui.pointer_move(&mut self.doc, x, y) {
                    if let Event::Slid(p, v) = e
                        && let Some(k) = self.placer.sliders.iter().position(|&s| s == p)
                    {
                        out.extend(self.slide_sticker(k, v, false));
                    }
                }
                let (px, py) = self.ui.pointer();
                let r = self.doc.tree.panels[i.model].rect;
                if let Some((hx, hy)) = self.holding {
                    self.holding = Some((px, py));
                    if (px, py) != (hx, hy) {
                        out.push(Change::Turn((px - hx) / r.w.max(1.0) * 360.0, (py - hy) / r.w.max(1.0) * 360.0));
                    }
                }
                if let Some((hx, hy)) = self.panning {
                    self.panning = Some((px, py));
                    if (px, py) != (hx, hy) {
                        out.push(Change::Pan((px - hx) / r.w.max(1.0), (py - hy) / r.h.max(1.0)));
                    }
                }
            }
            Input::Wheel(n) if n != 0.0 => out.push(Change::Zoom(if n > 0.0 { 1 } else { -1 })),
            Input::Context(down) | Input::Middle(down) => self.panning = down.then(|| self.ui.pointer()),
            Input::Button(down) => {
                let hovered = self.ui.hovered();
                let on_bar = hovered.contains(&i.actions) || hovered.contains(&self.placer.root);
                let on_maps = !self.doc.tree.panels[i.maps_menu].hidden && hovered.contains(&i.maps_body);
                let menu_open = self.ui.menu_open();
                let events = self.ui.pointer_button(&mut self.doc, down);
                // A press off the maps' menu closes it (`ContextMenuEvent`).
                if down && !on_maps {
                    self.hide_maps();
                }
                for e in events {
                    match e {
                        Event::Activated(p) if p == i.close => return self.close_inspect(),
                        Event::Activated(p) if p == i.scenery || p == i.scenery_char => self.show_maps(),
                        Event::Activated(p) if p == i.voice => self.voice(),
                        Event::Activated(p) if p == self.placer.reset => out.extend(self.reset_place()),
                        Event::Slid(p, v) | Event::SlideEnded(p, v) if self.placer.sliders.contains(&p) => {
                            let k = self.placer.sliders.iter().position(|&s| s == p).unwrap_or(0);
                            out.extend(self.slide_sticker(k, v, matches!(e, Event::SlideEnded(..))));
                        }
                        Event::Toggled(p, _) if self.placer.slots.iter().any(|&(b, _)| b == p) => {
                            self.placer_slot = self.placer.slots.iter().position(|&(b, _)| b == p).unwrap_or(0) as u8;
                            self.fill_placer();
                        }
                        Event::Activated(p) if p == i.cheer || p == i.defeat => {
                            cs2_panorama::ui::set_selected(&mut self.doc, i.zoom, false);
                            out.push(Change::Cheer(p == i.cheer));
                        }
                        Event::Activated(p) => {
                            if let Some(&(_, map)) = i.maps.iter().find(|(b, _)| *b == p) {
                                self.hide_maps();
                                out.push(Change::Scenery(map));
                            }
                        }
                        Event::Toggled(p, true) if i.views.contains(&p) => {
                            // `NavigateModelPanel`: the item's panel or the agent's shown, each
                            // with its sound.
                            let view = [InspectView::Item, InspectView::Character, InspectView::Lookat][i.views.iter().position(|&v| v == p).unwrap_or(0)];
                            self.set_class(i.char_models, "hidden", view != InspectView::Character);
                            self.doc.tree.sounds.push((if view == InspectView::Character { "weapon_showOnChar" } else { "weapon_showSolo" }).to_owned());
                            out.push(Change::InspectView(view));
                        }
                        Event::Toggled(p, on) if p == i.zoom => out.push(Change::CharZoom(on)),
                        Event::Chose(d, k) if d == i.char_dropdown => {
                            if let Some((a, t)) = self.char_models.get(k) {
                                out.push(Change::InspectAgent(a.clone(), *t));
                            }
                        }
                        Event::Chose(d, k) if d == i.agent_weapons => {
                            if let Some(w) = self.agent_weapons.get(k) {
                                out.push(Change::AgentWeapon(w.clone()));
                            }
                        }
                        _ => {}
                    }
                }
                if down && !on_bar && !on_maps && !menu_open {
                    self.holding = Some(self.ui.pointer());
                    out.push(Change::Hold(true));
                } else if !down && self.holding.take().is_some() {
                    out.push(Change::Hold(false));
                }
            }
            Input::Key(Key::Escape) if !self.doc.tree.panels[i.maps_menu].hidden => self.hide_maps(),
            Input::Key(Key::Escape) => return self.close_inspect(),
            Input::Wheel(_) | Input::Text(_) | Input::Paste(_) | Input::Key(_) => {}
        }
        out
    }

    /// The agent's voice line (`PreviewModelVoice`: its `vo_prefix`, else its name's,
    /// `.vo_preview`; client.dll `sub_180FE14E0`).
    fn voice(&mut self) {
        let Some((team, Slot::Agent)) = &self.inspecting else { return };
        let agent = self.loadout.teams[*team].agent.clone();
        let Some(item) = self.catalog.item(&agent) else { return };
        let prefix = item.vo_prefix.clone().or_else(|| {
            let name = item.name.split("_var").next().unwrap_or(&item.name);
            let rest = name.strip_prefix("customplayer_tm_").or_else(|| name.strip_prefix("customplayer_ctm_"))?;
            Some(if rest.eq_ignore_ascii_case("fbi") { "swat".to_owned() } else { rest.to_owned() })
        });
        if let Some(prefix) = prefix {
            self.doc.tree.sounds.push(format!("{prefix}.vo_preview"));
        }
    }

    fn close_inspect(&mut self) -> Vec<Change> {
        self.hide_maps();
        self.show_inspect(false);
        self.inspecting = None;
        self.panning = None;
        self.placing = None;
        self.fill_placer();
        self.fill_inventory_bar();
        let mut out = Vec::new();
        if self.holding.take().is_some() {
            out.push(Change::Hold(false));
        }
        out.push(Change::Inspect(None));
        out
    }

    fn event(&mut self, e: Event, out: &mut Vec<Change>) {
        let before = self.loadout.clone();
        // The kills go back to zero at the second press in a row.
        let asked = self.skin.asked_reset;
        self.skin.asked_reset = !asked && e == Event::Activated(self.skin.reset);
        if self.skin.asked_reset != asked {
            self.fill_inventory_bar();
        }
        match self.skin_event(e, asked) {
            Some(changes) => out.extend(changes),
            None => self.other_event(e, out),
        }
        if self.loadout != before {
            self.refresh();
            out.push(Change::Loadout(Box::new(self.loadout.clone())));
        }
    }

    /// Event `e` of anything but the finish's settings.
    fn other_event(&mut self, e: Event, out: &mut Vec<Change>) {
        match e {
            Event::Activated(p) if p == self.close => out.push(Change::Close),
            Event::Activated(p) if p == self.search_clear => {
                set_entry(&mut self.doc, self.search, "");
                self.refresh_list();
            }
            Event::Activated(p) if p == self.sticker_remove => {
                if let Some(item) = self.gun()
                    && let Some(slots) = self.loadout.teams[self.team].stickers.get_mut(&item)
                {
                    slots.remove(&self.sticker_slot);
                    if slots.is_empty() {
                        self.loadout.teams[self.team].stickers.remove(&item);
                    }
                }
            }
            Event::Activated(p) if p == self.inspect_button => out.extend(self.open_inspect((self.team, self.slot.clone()))),
            Event::Activated(p) if p == self.sticker_on_gun => {
                if let Some(gun) = self.gun() {
                    out.extend(self.open_inspect((self.team, Slot::Gun(gun))));
                }
            }
            Event::Activated(p) => self.activated(p),
            Event::Toggled(p, _) => self.toggled(p),
            Event::SlideEnded(p, v) if p == self.sticker_wear => {
                if let Some(item) = self.gun()
                    && let Some(s) = self.loadout.teams[self.team].stickers.get_mut(&item).and_then(|m| m.get_mut(&self.sticker_slot))
                {
                    s.wear = v;
                }
            }
            Event::Typed(p) if p == self.search => self.refresh_list(),
            Event::Chose(p, k) if p == self.collection => {
                self.sticker_collection = k.checked_sub(1);
                self.refresh_list();
            }
            _ => {}
        }
    }

    fn activated(&mut self, p: usize) {
        // A tile's button.
        if let Some(k) = self.tiles.iter().position(|t| t.button == p || t.root == p) {
            if let Some(choice) = self.choices.get(k).cloned() {
                self.pick(choice);
            }
            return;
        }
        for team in [loadout::T, loadout::CT] {
            let t = &self.teams[team];
            let slot = if p == t.knife.button {
                Some(Slot::Knife)
            } else if p == t.gloves.button {
                Some(Slot::Gloves)
            } else {
                t.guns.iter().find(|(_, s)| s.button == p).map(|(g, _)| Slot::Gun(g.clone()))
            };
            if let Some(slot) = slot {
                self.team = team;
                self.mode = match slot {
                    Slot::Knife | Slot::Gloves => Mode::Model,
                    _ => Mode::Finish,
                };
                self.slot = slot;
                self.refresh();
                return;
            }
        }
    }

    fn toggled(&mut self, p: usize) {
        if let Some(team) = (0..2).find(|&t| self.teams[t].team_button == p) {
            // A team button picks the team (and its agent); it stays a button.
            cs2_panorama::ui::set_selected(&mut self.doc, p, false);
            if self.team != team || self.slot != Slot::Agent {
                self.team = team;
                self.slot = Slot::Agent;
                self.mode = Mode::Model;
                self.refresh();
            }
            return;
        }
        if let Some(k) = self.modes.iter().position(|&m| m == p) {
            self.mode = MODES[k].0;
            self.refresh();
            return;
        }
        if let Some(k) = self.sticker_slots.iter().position(|&(b, _)| b == p) {
            self.sticker_slot = k as u8;
            self.refresh();
        }
    }

    /// A tile clicked: its choice into the loadout.
    fn pick(&mut self, choice: Choice) {
        let catalog = Arc::clone(&self.catalog);
        let team = &mut self.loadout.teams[self.team];
        match choice {
            Choice::Agent(a) => team.agent = a,
            Choice::Knife(k) => {
                team.knife = k.to_owned();
                self.mode = Mode::Finish;
            }
            Choice::AgentGloves => team.gloves = None,
            Choice::Gloves(g) => {
                // Gloves only come painted: the first finish until another is picked.
                if let Some(kit) = catalog.finishes(&g).first().filter(|_| !team.skins.contains_key(&g)) {
                    team.skins.insert(g.clone(), new_skin(&catalog, kit));
                }
                team.gloves = Some(g);
                self.mode = Mode::Finish;
            }
            Choice::NoFinish => {
                if let Some(item) = self.item() {
                    self.loadout.teams[self.team].skins.remove(&item);
                }
            }
            Choice::Finish(kit) => {
                if let Some(item) = self.item() {
                    self.loadout.teams[self.team].skins.insert(item, new_skin(&catalog, &kit));
                }
            }
            Choice::Sticker(kit) => {
                if let Some(item) = self.gun() {
                    let slot = self.sticker_slot;
                    self.loadout.teams[self.team].stickers.entry(item).or_default().insert(slot, Sticker { kit, wear: 0.0, place: StickerPlace::default() });
                }
            }
            Choice::NoCharm => {
                if let Some(item) = self.gun() {
                    self.loadout.teams[self.team].keychains.remove(&item);
                }
            }
            Choice::Charm(c) => {
                if let Some(item) = self.gun() {
                    self.loadout.teams[self.team].keychains.insert(item, c);
                }
            }
        }
        self.refresh();
    }

    /// The item the slot paints: the knife's or gloves' item, or the gun.
    fn item(&self) -> Option<String> {
        let team = &self.loadout.teams[self.team];
        match &self.slot {
            Slot::Agent => None,
            Slot::Knife => knife_item(&self.catalog, &team.knife).map(|i| i.name.clone()),
            Slot::Gloves => team.gloves.clone(),
            Slot::Gun(g) => Some(g.clone()),
        }
    }

    fn gun(&self) -> Option<String> {
        match &self.slot {
            Slot::Gun(g) => Some(g.clone()),
            _ => None,
        }
    }

    /// Everything shown from the state.
    fn refresh(&mut self) {
        let t_selected = self.team == loadout::T;
        if self.doc.tree.set_class(self.loadout_root, "loadout_t_selected", t_selected) {
            self.doc.touch(self.loadout_root);
        }
        for team in [loadout::T, loadout::CT] {
            self.fill_team(team);
        }
        self.fill_inventory_bar();
        self.refresh_list();
    }

    /// Team `team`'s agent and slots.
    fn fill_team(&mut self, team: usize) {
        let catalog = Arc::clone(&self.catalog);
        let tl = self.loadout.teams[team].clone();
        let agent_icon = catalog.item(&tl.agent).and_then(|i| catalog.base_icon(i));
        let agent = self.teams[team].agent;
        set_src(&mut self.doc, agent, agent_icon.as_deref());
        let current = |s: &Slot| self.team == team && self.slot == *s;
        let knife = knife_item(&catalog, &tl.knife).map(|i| i.name.clone());
        let mut fills = vec![(self.teams[team].knife, knife.clone(), current(&Slot::Knife)), (self.teams[team].gloves, tl.gloves.clone(), current(&Slot::Gloves))];
        fills.extend(self.teams[team].guns.iter().map(|(g, p)| (*p, Some(g.clone()), current(&Slot::Gun(g.clone())))));
        for (panels, item, on) in fills {
            let (icon, name, rarity) = match item.as_deref().map(|i| (look(&catalog, &tl, i), i)) {
                Some((l, i)) => (l.icon, catalog.tagged_name(&tl, i), l.color),
                // The agent's own gloves: the team's default ones.
                None => (Some(agent_gloves(team)), agent_gloves_name(&catalog, team), None),
            };
            set_src(&mut self.doc, panels.image, icon.as_deref());
            set_style(&mut self.doc, panels.rarity, &rarity.map_or_else(String::new, |c| format!("background-color: {c};")));
            if let Some(n) = panels.name {
                set_text(&mut self.doc, n, &name);
            }
            if self.doc.tree.set_class(panels.button, "cs2menu-current", on) {
                self.doc.touch(panels.button);
            }
        }
    }

    /// The inventory's head: the slot's name, its modes, the settings of the finish and the item,
    /// or the stickers.
    fn fill_inventory_bar(&mut self) {
        let catalog = Arc::clone(&self.catalog);
        let tl = self.loadout.teams[self.team].clone();
        let title = match &self.slot {
            Slot::Agent => "#LoadoutSlot_customplayer".to_owned(),
            Slot::Knife => "#LoadoutSlot_Melee".to_owned(),
            Slot::Gloves => "#LoadoutSlot_clothing".to_owned(),
            Slot::Gun(g) => catalog.item(g).map_or(g.clone(), |i| catalog.text(&i.item_name).to_owned()),
        };
        let inv_title = self.inv_title;
        if title.starts_with('#') { set_token(&mut self.doc, inv_title, &title) } else { set_text(&mut self.doc, inv_title, &title) }
        let modes: &[Mode] = match self.slot {
            Slot::Agent => &[],
            Slot::Knife | Slot::Gloves if self.slot == Slot::Gloves && tl.gloves.is_none() => &[Mode::Model],
            Slot::Knife | Slot::Gloves => &[Mode::Model, Mode::Finish],
            Slot::Gun(_) => &[Mode::Finish, Mode::Stickers, Mode::Charm],
        };
        if !modes.contains(&self.mode) {
            self.mode = modes.first().copied().unwrap_or(Mode::Model);
        }
        for (k, (m, _)) in MODES.iter().enumerate() {
            let b = self.modes[k];
            set_hidden(&mut self.doc, b, !modes.contains(m) || modes.len() < 2);
            if *m == self.mode && !self.doc.tree.has_state(b, PanelState::Selected) {
                cs2_panorama::ui::select_radio(&mut self.doc, b);
            }
        }
        self.fill_skin_bar();
        // Stickers: the slots with what is on them.
        let stickers_mode = self.mode == Mode::Stickers;
        set_hidden(&mut self.doc, self.sticker_bar, !stickers_mode);
        if stickers_mode && let Some(gun) = self.gun() {
            let on = tl.stickers.get(&gun).cloned().unwrap_or_default();
            for (k, &(button, image)) in self.sticker_slots.clone().iter().enumerate() {
                let icon = on.get(&(k as u8)).and_then(|s| catalog.sticker(&s.kit)).map(Catalog::sticker_icon);
                set_src(&mut self.doc, image, icon.as_deref());
                if k as u8 == self.sticker_slot && !self.doc.tree.has_state(button, PanelState::Selected) {
                    cs2_panorama::ui::select_radio(&mut self.doc, button);
                }
            }
            let current = on.get(&self.sticker_slot).cloned();
            set_hidden(&mut self.doc, self.sticker_remove, current.is_none());
            set_hidden(&mut self.doc, self.sticker_on_gun, current.is_none());
            set_hidden(&mut self.doc, self.sticker_wear, current.is_none());
            if let Some(s) = current
                && self.doc.tree.set_value(self.sticker_wear, s.wear)
            {
                self.doc.touch(self.sticker_wear);
            }
        }
    }

    /// The list of choices for the slot and mode, searched.
    fn refresh_list(&mut self) {
        let catalog = Arc::clone(&self.catalog);
        let tl = self.loadout.teams[self.team].clone();
        // What was searched for in a list of other things is not in this one.
        if self.shown.as_ref().is_some_and(|(slot, mode, ..)| *mode != self.mode || *mode == Mode::Model && *slot != self.slot) {
            set_entry(&mut self.doc, self.search, "");
        }
        let query = self.doc.tree.panels[self.search].text.clone().unwrap_or_default().trim().to_lowercase();
        set_hidden(&mut self.doc, self.search_clear, query.is_empty());
        let mut all: Vec<(Choice, Look, bool)> = Vec::new();
        let item = self.item();
        match (&self.slot, self.mode) {
            (Slot::Agent, _) => {
                let side = |i: &&cs2_assets::items::Item| if self.team == loadout::T { i.terrorists } else { i.counter_terrorists };
                for a in catalog.with_prefab("customplayer").filter(side).filter(|i| i.model_player.is_some()) {
                    let name = catalog.text(&a.item_name).to_owned();
                    // The map's own agents share one name: the first of them stands for them.
                    if all.iter().any(|(_, l, _): &(Choice, Look, bool)| l.name == name) && tl.agent != a.name {
                        continue;
                    }
                    let l = Look { icon: catalog.base_icon(a), name, color: catalog.rarity_color(a.rarity.as_deref().unwrap_or("default")).map(str::to_owned) };
                    all.push((Choice::Agent(a.name.clone()), l, tl.agent == a.name));
                }
            }
            (Slot::Knife, Mode::Model) => {
                for k in KNIVES.iter().map(|k| k.name) {
                    if let Some(i) = knife_item(&catalog, k) {
                        all.push((Choice::Knife(k), look(&catalog, &TeamLoadout { skins: Default::default(), ..tl.clone() }, &i.name), tl.knife == k));
                    }
                }
            }
            (Slot::Gloves, Mode::Model) => {
                all.push((Choice::AgentGloves, Look { icon: Some(agent_gloves(self.team)), name: agent_gloves_name(&catalog, self.team), color: None }, tl.gloves.is_none()));
                for g in catalog.with_prefab("hands_paintable") {
                    let l = Look { icon: catalog.base_icon(g), name: catalog.text(&g.item_name).to_owned(), color: catalog.rarity_color(catalog.rarity(&g.name, None)).map(str::to_owned) };
                    all.push((Choice::Gloves(g.name.clone()), l, tl.gloves.as_deref() == Some(&g.name)));
                }
            }
            (_, Mode::Finish) => {
                if let Some(item) = &item {
                    let current = tl.skins.get(item).map(|s| s.paint.clone());
                    if !matches!(self.slot, Slot::Gloves) {
                        let base = catalog.item(item);
                        // The weapon as it comes, by its own name, as CS2's inventory names it.
                        let name = base.map_or_else(|| item.clone(), |i| catalog.text(&i.item_name).to_owned());
                        all.push((Choice::NoFinish, Look { icon: base.and_then(|i| catalog.base_icon(i)), name, color: catalog.rarity_color(catalog.rarity(item, None)).map(str::to_owned) }, current.is_none()));
                    }
                    // The rarest first, then by name, as CS2 sorts an inventory by rarity.
                    let mut kits: Vec<(usize, String, &String)> = catalog
                        .finishes(item)
                        .iter()
                        .map(|kit| (Catalog::rarity_rank(catalog.rarity(item, Some(kit))), catalog.kit(kit).map_or(kit.clone(), |k| catalog.text(&k.tag).to_owned()), kit))
                        .collect();
                    kits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                    for (_, name, kit) in kits {
                        let l = Look { icon: Some(Catalog::icon(item, kit)), name, color: catalog.rarity_color(catalog.rarity(item, Some(kit))).map(str::to_owned) };
                        all.push((Choice::Finish(kit.clone()), l, current.as_deref() == Some(kit.as_str())));
                    }
                }
            }
            (_, Mode::Stickers) => {
                let chosen = item.as_ref().and_then(|g| tl.stickers.get(g)).and_then(|m| m.get(&self.sticker_slot)).map(|s| s.kit.clone());
                let pool: Vec<usize> = match self.sticker_collection.and_then(|i| catalog.sticker_collections.get(i)) {
                    Some((_, members)) => members.clone(),
                    None => (0..catalog.stickers.len()).rev().collect(),
                };
                for s in pool.iter().filter_map(|&i| catalog.stickers.get(i)) {
                    let l = Look { icon: Some(Catalog::sticker_icon(s)), name: catalog.text(&s.item_name).to_owned(), color: None };
                    all.push((Choice::Sticker(s.name.clone()), l, chosen.as_deref() == Some(s.name.as_str())));
                }
            }
            (_, Mode::Charm) => {
                let current = item.as_ref().and_then(|g| tl.keychains.get(g)).cloned();
                all.push((Choice::NoCharm, Look { icon: None, name: catalog.text("#CSGOEcon_SelectNoItemSlot").to_owned(), color: None }, current.is_none()));
                for k in &catalog.keychains {
                    let l = Look { icon: Some(Catalog::keychain_icon(k)), name: catalog.text(&k.loc_name).to_owned(), color: None };
                    all.push((Choice::Charm(k.name.clone()), l, current.as_deref() == Some(k.name.as_str())));
                }
            }
            (_, Mode::Model) => {}
        }
        if !query.is_empty() {
            all.retain(|(_, l, _)| l.name.to_lowercase().contains(&query));
        }
        let total = all.len();
        all.truncate(MAX_TILES);
        let note = if total > MAX_TILES {
            catalog.text("#CS2Port_Loadout_Shown").replace("%s1", &MAX_TILES.to_string()).replace("%s2", &total.to_string())
        } else if total == 0 {
            catalog.text("#CS2Port_Loadout_NothingFound").to_owned()
        } else {
            String::new()
        };
        let list_note = self.list_note;
        set_text(&mut self.doc, list_note, &note);
        set_hidden(&mut self.doc, list_note, note.is_empty());
        while self.tiles.len() < all.len() {
            let tile = self.new_tile();
            self.tiles.push(tile);
        }
        let team_dot = if self.team == loadout::CT { 0 } else { 1 };
        for (k, tile) in self.tiles.clone().iter().enumerate() {
            match all.get(k) {
                Some((_, l, chosen)) => {
                    set_hidden(&mut self.doc, tile.root, false);
                    set_src(&mut self.doc, tile.image, l.icon.as_deref());
                    set_text(&mut self.doc, tile.name, &l.name);
                    set_style(&mut self.doc, tile.rarity, &l.color.as_ref().map_or_else(|| "opacity: 0;".to_owned(), |c| format!("background-color: {c};")));
                    for (n, &dot) in tile.equipped.iter().enumerate() {
                        let on = *chosen && n == team_dot;
                        if self.doc.tree.set_class(dot, "hidden", !on) | self.doc.tree.set_class(dot, "item-tile__equipped__radiodot--filled", on) {
                            self.doc.touch(dot);
                        }
                    }
                }
                None => set_hidden(&mut self.doc, tile.root, true),
            }
        }
        self.choices = all.into_iter().map(|(c, _, _)| c).collect();
        let shown = (self.slot.clone(), self.mode, self.sticker_collection, query);
        if self.shown.as_ref() != Some(&shown) {
            self.doc.tree.panels[self.list].scroll = 0.0;
            self.doc.touch(self.list);
            self.shown = Some(shown);
        }
    }

    /// A new item tile in the list, from CS2's `itemtile.vxml`.
    fn new_tile(&mut self) -> Tile {
        let root = self.doc.tree.insert(self.list, &self.tile_node.clone());
        let tree = &mut self.doc.tree;
        let by_id = |tree: &cs2_panorama::tree::Tree, id: &str| tree.find(root, id).unwrap_or(root);
        // The parts code shows only for items it does not have here.
        for id in ["JsItemRental", "JsCanRentItem", "VideoClipMovieContainer"] {
            if let Some(p) = tree.find(root, id) {
                tree.set_hidden(p, true);
            }
        }
        let button = tree.panels[root].children.iter().copied().find(|&c| tree.panels[c].kind == "Button" && tree.panels[c].classes.iter().any(|k| k == "full-width")).unwrap_or(root);
        let tile = Tile {
            root,
            image: by_id(tree, "ItemImage"),
            name: by_id(tree, "JsItemName"),
            rarity: by_id(tree, "JsRarity"),
            equipped: [by_id(tree, "ItemEquipped-ct"), by_id(tree, "ItemEquipped-t")],
            button,
        };
        self.doc.touch(root);
        tile
    }
}

/// The [`Placer`]'s panels.
fn placer_node() -> Node {
    let slots = (0..STICKER_SLOTS)
        .map(|k| kids(attr(node("RadioButton", &format!("PlacerSlot{k}"), "cs2menu-sticker-slot"), "group", "placerslots"), vec![attr(node("Image", &format!("PlacerSlotImage{k}"), ""), "scaling", "stretch-to-fit-preserve-aspect")]))
        .collect();
    let row = |k: usize| {
        kids(
            node("Panel", "", "cs2menu-placer-row"),
            vec![attr(node("Label", "", "cs2menu-placer-name"), "text", PLACER[k]), node("Slider", &format!("Placer{k}"), "HorizontalSlider"), node("Label", &format!("PlacerValue{k}"), "cs2menu-placer-value")],
        )
    };
    let column = |a: usize, b: usize| kids(node("Panel", "", "cs2menu-placer-column"), vec![row(a), row(b)]);
    let reset = kids(node("Button", "PlacerReset", "PopupButton"), vec![attr(node("Label", "", ""), "text", "#CS2Port_Loadout_ResetPlace")]);
    kids(node("Panel", "StickerPlacer", ""), vec![kids(node("Panel", "PlacerSlots", ""), slots), column(0, 1), column(2, 3), reset])
}

/// What a tile or slot shows of an item.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    icon: Option<String>,
    name: String,
    color: Option<String>,
}

/// `item` as team loadout `tl` has it: its finish's icon, name and rarity colour.
fn look(catalog: &Catalog, tl: &TeamLoadout, item: &str) -> Look {
    let paint = tl.skins.get(item).map(|s| s.paint.as_str());
    Look {
        icon: paint.map_or_else(|| catalog.item(item).and_then(|i| catalog.base_icon(i)), |p| Some(Catalog::icon(item, p))),
        name: catalog.worn_name(tl, item),
        color: catalog.rarity_color(catalog.rarity(item, paint)).map(str::to_owned),
    }
}

/// The icon of team `team`'s default gloves (the agents' own).
fn agent_gloves(team: usize) -> String {
    format!("panorama/images/econ/weapons/base_weapons/{}_gloves_png.vtex_c", if team == loadout::CT { "ct" } else { "t" })
}

/// CS2's name of team `team`'s default gloves.
fn agent_gloves_name(catalog: &Catalog, team: usize) -> String {
    catalog.text(if team == loadout::CT { "#CSGO_Wearable_ct_defaultgloves" } else { "#CSGO_Wearable_t_defaultgloves" }).to_owned()
}

/// A newly picked finish: its least wear, the first pattern.
fn new_skin(catalog: &Catalog, kit: &str) -> Skin {
    Skin { paint: kit.to_owned(), wear: catalog.kit(kit).map_or(0.0, |p| p.wear_min), seed: 0 }
}

/// Input for the menu, in the screen's pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Pointer(f32, f32),
    Button(bool),
    /// The right button: a slot's inspects its item.
    Context(bool),
    /// The middle button.
    Middle(bool),
    Wheel(f32),
    Text(String),
    /// Text from the clipboard.
    Paste(String),
    Key(Key),
}

/// CS2's inspect popup with its frames' layouts loaded (`InspectPopup`), the background maps'
/// context menu (`InspectMapsMenu`: `context_menu_base` with the vanity menu's `type=maps`
/// buttons, each `InspectMap-<map>` named `#VanityMapName_<map>`, else `#SFUI_Map_<map>`), and
/// the style sheets they include.
fn inspect_popup(pano: &Panorama) -> Option<(Vec<Node>, Vec<String>)> {
    let load = |path: &str| pano.layout(path).map_err(|e| log::warn!("CS2 menu: {path}: {e}")).ok();
    let popup = load(INSPECT)?;
    let mut root = popup.root;
    let mut styles = popup.styles;
    // As `inspect_only` shows it: its header and action bar out of `hidden`.
    for (id, path) in INSPECT_FRAMES {
        let layout = load(path)?;
        styles.extend(layout.styles);
        let frame = find_node(&mut root, id)?;
        frame.load(layout.root);
        if let Some((_, class)) = frame.attrs.iter_mut().find(|(k, _)| k == "class") {
            *class = class.split_whitespace().filter(|c| *c != "hidden").collect::<Vec<_>>().join(" ");
        }
    }
    let buttons = load(CHARACTER_BUTTONS)?;
    styles.extend(buttons.styles);
    find_node(&mut root, "id-character-buttons")?.load(buttons.root);
    // Shown as it is made (`PopupPanel`'s `Hidden` is its own showing's).
    if let Some((_, class)) = root.attrs.iter_mut().find(|(k, _)| k == "class") {
        *class = class.split_whitespace().filter(|c| *c != "Hidden").collect::<Vec<_>>().join(" ");
    }
    root.attrs.push(("id".to_owned(), "InspectPopup".to_owned()));
    let base = load(CONTEXT_MENU)?;
    let maps = load(MAPS_MENU)?;
    styles.extend(base.styles);
    styles.extend(maps.styles.iter().cloned());
    let mut menu = base.root;
    menu.attrs.push(("id".to_owned(), "InspectMapsMenu".to_owned()));
    if let Some((_, class)) = menu.attrs.iter_mut().find(|(k, _)| k == "class") {
        class.push_str(" ContextMenu_NoArrow");
    }
    let mut body = maps.root;
    let item = maps.snippets.iter().find(|(n, _)| n == "snippet-vanity-item").map(|(_, n)| n.clone())?;
    if let Some(list) = find_node(&mut body, "ContextMenuBodyNoScroll") {
        for map in INSPECT_MAPS {
            let token = format!("#VanityMapName_{map}");
            let token = if pano.text(&token).is_some() { token } else { format!("#SFUI_Map_{map}") };
            let mut b = item.clone();
            b.attrs.push(("id".to_owned(), format!("InspectMap-{map}")));
            if let Some(label) = find_node(&mut b, "id-vanity-item__label") {
                label.attrs.retain(|(k, _)| k != "text");
                label.attrs.push(("text".to_owned(), token));
            }
            list.children.push(b);
        }
    }
    // `BLoadLayout` into the menu's contents: the panel takes the layout's root (its class,
    // `ContextMenuItem`, under `.ContextMenuBodyRow #Contents`'s dark background).
    find_node(&mut menu, "Contents")?.load(body);
    Some((vec![root, menu], styles))
}

/// The agents the item's agent drop-down may list (`GetValidCharacterModels(true)`): the T's
/// and the CT's loadout agents, then every agent by rarity, highest first (the inventory sorted
/// `inv_sort_rarity` [INFERENCE: highest first]); one per team and model, and, as the loadout
/// lists them, one of the map's own agents sharing a name. Item names, teams.
fn valid_agents(catalog: &Catalog, worn: &Loadout) -> Vec<(String, usize)> {
    let mut all: Vec<&cs2_assets::items::Item> = catalog.with_prefab("customplayer").collect();
    all.sort_by_key(|i| std::cmp::Reverse(Catalog::rarity_rank(catalog.rarity(&i.name, None))));
    let loadout_agents = [loadout::T, loadout::CT].into_iter().filter_map(|t| catalog.item(&worn.teams[t].agent));
    let mut seen: Vec<(usize, &str, &str)> = Vec::new();
    let mut out = Vec::new();
    for a in loadout_agents.chain(all) {
        let Some(model) = a.model_player.as_deref() else { continue };
        let team = if a.terrorists { loadout::T } else { loadout::CT };
        let name = catalog.text(&a.item_name);
        if !seen.iter().any(|&(t, m, n)| t == team && (m == model || n == name)) {
            seen.push((team, model, name));
            out.push((a.name.clone(), team));
        }
    }
    out
}

/// Item `item`'s certificate as `GetItemCertificateInfo` makes it (client.dll
/// `sub_180F9DB80`) for the inspect popup's tooltip: a painted gun's, knife's or gloves' finish
/// style (gloves: the finish's name), catalog number, pattern, wear and wear's name, each its
/// label and value; none unpainted.
fn certificate(catalog: &Catalog, tl: &TeamLoadout, item: &str, clothing: bool) -> Option<String> {
    let skin = tl.skins.get(item)?;
    let kit = catalog.kit(&skin.paint)?;
    let style = if clothing {
        catalog.text(&kit.tag).to_owned()
    } else {
        let n = kit.fields.iter().find(|(k, _)| k == "style").map_or("0", |(_, v)| v.as_str());
        let token = format!("#SFUI_ItemInfo_FinishStyle_{n}");
        let text = catalog.text(&token);
        if text == token { catalog.text("#SFUI_ItemInfo_FinishStyle_Unknown").to_owned() } else { text.to_owned() }
    };
    let wear = match skin.wear {
        0.0 => catalog.text("#SFUI_ItemInfo_WearAmount_None").to_owned(),
        1.0 => catalog.text("#SFUI_ItemInfo_WearAmount_Full").to_owned(),
        w => {
            let near = if w <= 0.5 { w } else { 1.0 - w };
            match near {
                n if n < 1e-28 => format!("{w:.47}"),
                n if n < 1e-18 => format!("{w:.35}"),
                n if n < 1e-12 => format!("{w:.21}"),
                n if n < 0.000_01 => format!("{w:.15}"),
                _ => format!("{w:.9}"),
            }
        }
    };
    let lines = [
        ("#SFUI_ItemInfo_FinishStyle", style),
        ("#SFUI_ItemInfo_FinishCatalog", kit.index.to_string()),
        ("#SFUI_ItemInfo_PatternTemplate", skin.seed.to_string()),
        ("#SFUI_ItemInfo_WearAmount", wear),
        ("#SFUI_InvTooltip_WearTag", catalog.text(wear_name(skin.wear)).to_owned()),
    ];
    // `_SetUpItemCertificate`: `<b>label</b>: value`, a blank line between.
    Some(lines.iter().map(|(label, value)| format!("<b>{}</b>: {value}<br><br>", catalog.text(label))).collect::<String>().replace('\'', "’"))
}

fn find_node<'a>(n: &'a mut Node, id: &str) -> Option<&'a mut Node> {
    if n.attr("id") == Some(id) {
        return Some(n);
    }
    n.children.iter_mut().find_map(|c| find_node(c, id))
}

fn set_hidden(doc: &mut Document, i: usize, hidden: bool) {
    if doc.tree.set_hidden(i, hidden) {
        doc.touch(i);
    }
}

fn set_src(doc: &mut Document, i: usize, path: Option<&str>) {
    if doc.tree.set_src(i, path.map(src).as_deref()) {
        doc.touch(i);
    }
}

fn set_text(doc: &mut Document, i: usize, text: &str) {
    if doc.tree.set_literal(i, text) {
        doc.touch(i);
    }
}

fn set_token(doc: &mut Document, i: usize, token: &str) {
    if doc.tree.set_text(i, token) {
        doc.touch(i);
    }
}

fn set_style(doc: &mut Document, i: usize, style: &str) {
    if doc.tree.set_style(i, style) {
        doc.touch(i);
    }
}

/// A text entry's text, its caret kept where it can be, `HasInput` as it has text.
fn set_entry(doc: &mut Document, e: usize, text: &str) {
    let changed = doc.tree.set_literal(e, text);
    let has = !text.is_empty();
    if doc.tree.set_class(e, "HasInput", has) || changed {
        doc.touch(e);
    }
}
