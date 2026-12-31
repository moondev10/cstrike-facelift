//! What a player wears and carries in the CS2 layer, read from the installed CS2: the items
//! and their finishes, stickers and charms from CS2's item schema ([`Catalog`]), a player's
//! pick of them per team ([`loadout`]), the kills their StatTrak™ counters show ([`stattrak`]),
//! and which CS2 weapon stands in for each of the original's ([`weapons`]).

mod catalog;
pub mod loadout;
pub mod stattrak;
pub mod weapons;

pub use catalog::{Catalog, sticker_material};
pub use loadout::{Loadout, STICKER_SLOTS, Skin, Sticker, StickerPlace, TeamLoadout};
pub use weapons::{stand_in_item, stand_in_model};

/// A CS2 knife: the short name that picks it (its model's folder, `knife_m9`) and its item in
/// CS2's schema (`weapon_knife_m9_bayonet`) with the item's name token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Knife {
    pub name: &'static str,
    pub item: &'static str,
    pub token: &'static str,
}

impl Knife {
    /// Its equipment icon (`panorama/images/icons/equipment/<icon>.vsvg`): the item's name
    /// without `weapon_`.
    pub fn icon(&self) -> &'static str {
        self.item.strip_prefix("weapon_").unwrap_or(self.item)
    }
}

const fn knife_of(name: &'static str, item: &'static str, token: &'static str) -> Knife {
    Knife { name, item, token }
}

/// Each team's own knife (terrorists, counter-terrorists).
pub const DEFAULT_KNIVES: [Knife; 2] = [knife_of("knife_default_t", "weapon_knife_t", "#SFUI_WPNHUD_Knife_T"), knife_of("knife_default_ct", "weapon_knife", "#SFUI_WPNHUD_Knife")];

/// The CS2 knives (`items_game.txt`'s items for their models).
pub const KNIVES: &[Knife] = &[
    knife_of("knife_bayonet", "weapon_bayonet", "#SFUI_WPNHUD_KnifeBayonet"),
    knife_of("knife_bowie", "weapon_knife_survival_bowie", "#SFUI_WPNHUD_knife_survival_bowie"),
    knife_of("knife_butterfly", "weapon_knife_butterfly", "#SFUI_WPNHUD_Knife_Butterfly"),
    knife_of("knife_canis", "weapon_knife_canis", "#SFUI_WPNHUD_knife_canis"),
    knife_of("knife_cord", "weapon_knife_cord", "#SFUI_WPNHUD_knife_cord"),
    knife_of("knife_css", "weapon_knife_css", "#SFUI_WPNHUD_KnifeCSS"),
    knife_of("knife_falchion", "weapon_knife_falchion", "#SFUI_WPNHUD_knife_falchion_advanced"),
    knife_of("knife_flip", "weapon_knife_flip", "#SFUI_WPNHUD_KnifeFlip"),
    knife_of("knife_gut", "weapon_knife_gut", "#SFUI_WPNHUD_KnifeGut"),
    knife_of("knife_karambit", "weapon_knife_karambit", "#SFUI_WPNHUD_KnifeKaram"),
    knife_of("knife_kukri", "weapon_knife_kukri", "#SFUI_WPNHUD_knife_kukri"),
    knife_of("knife_m9", "weapon_knife_m9_bayonet", "#SFUI_WPNHUD_KnifeM9"),
    knife_of("knife_navaja", "weapon_knife_gypsy_jackknife", "#SFUI_WPNHUD_knife_gypsy_jackknife"),
    knife_of("knife_outdoor", "weapon_knife_outdoor", "#SFUI_WPNHUD_knife_outdoor"),
    knife_of("knife_push", "weapon_knife_push", "#SFUI_WPNHUD_knife_push"),
    knife_of("knife_skeleton", "weapon_knife_skeleton", "#SFUI_WPNHUD_knife_skeleton"),
    knife_of("knife_stiletto", "weapon_knife_stiletto", "#SFUI_WPNHUD_knife_stiletto"),
    knife_of("knife_tactical", "weapon_knife_tactical", "#SFUI_WPNHUD_KnifeTactical"),
    knife_of("knife_talon", "weapon_knife_widowmaker", "#SFUI_WPNHUD_knife_widowmaker"),
    knife_of("knife_ursus", "weapon_knife_ursus", "#SFUI_WPNHUD_knife_ursus"),
    DEFAULT_KNIVES[1],
    DEFAULT_KNIVES[0],
];

/// The knife a short name picks (`knife_karambit`).
pub fn knife(name: &str) -> Option<&'static Knife> {
    KNIVES.iter().find(|k| k.name == name)
}

/// The knife team `team` ([`loadout::T`], [`loadout::CT`]) carries as `loadout` has it, else
/// the team's own.
pub fn team_knife(loadout: Option<&Loadout>, team: usize) -> &'static Knife {
    loadout.and_then(|l| l.teams.get(team)).and_then(|t| knife(&t.knife)).unwrap_or(&DEFAULT_KNIVES[team.min(1)])
}

/// A knife's model (a [`KNIVES`] name).
pub fn knife_model(knife: &str) -> String {
    format!("weapons/models/knife/{knife}/weapon_{knife}.vmdl")
}

/// The CS2 guns, grenades and C4 standing in for the engine's view models, by model.
pub fn gun_models() -> impl Iterator<Item = &'static str> {
    weapons::WEAPONS.iter().map(|w| w.model)
}


/// `loadout` with unknown knives replaced by the team's default.
pub fn valid(mut loadout: Loadout) -> Loadout {
    for (team, default) in loadout.teams.iter_mut().zip(DEFAULT_KNIVES) {
        if knife(&team.knife).is_none() {
            let names: Vec<&str> = KNIVES.iter().map(|k| k.name).collect();
            log::warn!("CS2 loadout: no knife {} (one of {}); {} instead", team.knife, names.join(", "), default.name);
            team.knife = default.name.to_owned();
        }
    }
    loadout
}
