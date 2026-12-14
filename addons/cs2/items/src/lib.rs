//! What a player wears and carries in the CS2 layer, read from the installed CS2: the items
//! and their finishes, stickers and charms from CS2's item schema ([`Catalog`]), a player's
//! pick of them per team ([`loadout`]), and which CS2 weapon stands in for each of the
//! original's ([`weapons`]).

mod catalog;
pub mod loadout;
pub mod weapons;

pub use catalog::{Catalog, sticker_material};
pub use loadout::{Loadout, STICKER_SLOTS, Skin, Sticker, TeamLoadout};
pub use weapons::{stand_in_item, stand_in_model};

/// The CS2 knives, by the short name used to pick one (`knife_karambit` → its model).
pub const KNIVES: &[&str] = &[
    "knife_bayonet",
    "knife_bowie",
    "knife_butterfly",
    "knife_canis",
    "knife_cord",
    "knife_css",
    "knife_falchion",
    "knife_flip",
    "knife_gut",
    "knife_karambit",
    "knife_kukri",
    "knife_m9",
    "knife_navaja",
    "knife_outdoor",
    "knife_push",
    "knife_skeleton",
    "knife_stiletto",
    "knife_tactical",
    "knife_talon",
    "knife_ursus",
    "knife_default_ct",
    "knife_default_t",
];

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
    for (team, default) in loadout.teams.iter_mut().zip(["knife_default_t", "knife_default_ct"]) {
        if !KNIVES.contains(&team.knife.as_str()) {
            log::warn!("CS2 loadout: no knife {} (one of {}); {default} instead", team.knife, KNIVES.join(", "));
            team.knife = default.to_owned();
        }
    }
    loadout
}
