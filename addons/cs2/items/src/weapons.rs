//! Which CS2 weapon stands in for each engine view model.
//!
//! Counter-Strike 1.6's guns map to their CS2 models; the ones CS2 replaced map to the
//! replacement (P228 → P250, TMP → MP9, M3 → Nova, MP5 → MP5-SD, SG550 → SCAR-20,
//! SG552 → SG 553, Scout → SSG 08, USP → USP-S, M4A1 → M4A1-S). Shield models keep the original.

/// A gun: the engine's view model, the CS2 model, its view model clips (under
/// `animation/anims/viewmodel/`, whose skeleton moves it), the meshes left out in first person,
/// the CS2 attachment standing in for each of the engine model's four (muzzle flashes and smoke
/// come from them), its CS2 weapon category (the animation graph's `weapon_category`) and the
/// engine weapon's clip size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Weapon {
    pub engine: &'static str,
    pub model: &'static str,
    pub clips: &'static str,
    pub hidden: &'static [&'static str],
    pub attachments: [&'static str; 4],
    pub category: &'static str,
    pub clip: i32,
}

/// Every engine attachment at CS2's muzzle.
pub const MUZZLE: [&str; 4] = ["muzzle_flash"; 4];
/// `v_usp.mdl` and `v_m4a1.mdl` flash at attachment 0 with the silencer on (CS2's
/// `muzzle_flash2`, at its end) and at 2 without (`muzzle_flash`, the barrel's end).
const SILENCED: [&str; 4] = ["muzzle_flash2", "muzzle_flash2", "muzzle_flash", "muzzle_flash"];

pub const PISTOL: &str = "weapon_category_pistol";
pub const RIFLE: &str = "weapon_category_rifle";
pub const SNIPER: &str = "weapon_category_sniper";
pub const SMG: &str = "weapon_category_smg";
pub const SHOTGUN: &str = "weapon_category_shotgun";
pub const MACHINEGUN: &str = "weapon_category_machinegun";
pub const GRENADE: &str = "weapon_category_grenade";
pub const EQUIPMENT: &str = "weapon_category_equipment";
pub const KNIFE_CATEGORY: &str = "weapon_category_knife";

const fn gun(engine: &'static str, model: &'static str, clips: &'static str, category: &'static str, clip: i32) -> Weapon {
    Weapon { engine, model, clips, hidden: &[], attachments: MUZZLE, category, clip }
}

pub const WEAPONS: &[Weapon] = &[
    gun("v_ak47.mdl", "weapons/models/ak47/weapon_rif_ak47.vmdl", "rifle/rifle_ak", RIFLE, 30),
    gun("v_aug.mdl", "weapons/models/aug/weapon_rif_aug.vmdl", "rifle/rifle_aug", RIFLE, 30),
    gun("v_awp.mdl", "weapons/models/awp/weapon_snip_awp.vmdl", "rifle/rifle_awp", SNIPER, 10),
    gun("v_c4.mdl", "weapons/models/c4/weapon_c4.vmdl", "equipment/c4", EQUIPMENT, 0),
    gun("v_deagle.mdl", "weapons/models/deagle/weapon_pist_deagle.vmdl", "pistol/pistol_deagle", PISTOL, 7),
    // The Dual Berettas' default mesh groups include the holster the player model wears; the
    // left gun's shots flash at attachment 0 (CS2's `muzzle_flash2`, on `weapon_l`), the right
    // gun's at 1.
    Weapon {
        hidden: &["eholster"],
        attachments: ["muzzle_flash2", "muzzle_flash", "muzzle_flash", "muzzle_flash"],
        ..gun("v_elite.mdl", "weapons/models/elite/weapon_pist_elite.vmdl", "pistol/pistol_elite", PISTOL, 30)
    },
    gun("v_famas.mdl", "weapons/models/famas/weapon_rif_famas.vmdl", "rifle/rifle_famas", RIFLE, 25),
    gun("v_fiveseven.mdl", "weapons/models/fiveseven/weapon_pist_fiveseven.vmdl", "pistol/pistol_fiveseven", PISTOL, 20),
    gun("v_flashbang.mdl", "weapons/models/grenade/flashbang/weapon_flashbang.vmdl", "grenade/grenade_flashbang", GRENADE, 0),
    gun("v_g3sg1.mdl", "weapons/models/g3sg1/weapon_snip_g3sg1.vmdl", "rifle/rifle_g3sg1", SNIPER, 20),
    gun("v_galil.mdl", "weapons/models/galilar/weapon_rif_galilar.vmdl", "rifle/rifle_galilar", RIFLE, 35),
    gun("v_glock18.mdl", "weapons/models/glock18/weapon_pist_glock18.vmdl", "pistol/pistol_glock18", PISTOL, 20),
    gun("v_hegrenade.mdl", "weapons/models/grenade/hegrenade/weapon_hegrenade.vmdl", "grenade/grenade_hegrenade", GRENADE, 0),
    gun("v_m249.mdl", "weapons/models/m249/weapon_mach_m249.vmdl", "rifle/rifle_m249", MACHINEGUN, 100),
    gun("v_m3.mdl", "weapons/models/nova/weapon_shot_nova.vmdl", "rifle/rifle_nova", SHOTGUN, 8),
    Weapon { attachments: SILENCED, ..gun("v_m4a1.mdl", "weapons/models/m4a1_silencer/weapon_rif_m4a1_silencer.vmdl", "rifle/_default_rifle", RIFLE, 30) },
    gun("v_mac10.mdl", "weapons/models/mac10/weapon_smg_mac10.vmdl", "rifle/rifle_mac10", SMG, 30),
    gun("v_mp5.mdl", "weapons/models/mp5sd/weapon_smg_mp5sd.vmdl", "rifle/rifle_mp5sd", SMG, 30),
    gun("v_p228.mdl", "weapons/models/p250/weapon_pist_p250.vmdl", "pistol/pistol_p250", PISTOL, 13),
    gun("v_p90.mdl", "weapons/models/p90/weapon_smg_p90.vmdl", "rifle/rifle_p90", SMG, 50),
    gun("v_scout.mdl", "weapons/models/ssg08/weapon_snip_ssg08.vmdl", "rifle/rifle_ssg08", SNIPER, 10),
    gun("v_sg550.mdl", "weapons/models/scar20/weapon_snip_scar20.vmdl", "rifle/rifle_scar20", SNIPER, 30),
    gun("v_sg552.mdl", "weapons/models/sg556/weapon_rif_sg556.vmdl", "rifle/rifle_sg556", RIFLE, 30),
    gun("v_smokegrenade.mdl", "weapons/models/grenade/smokegrenade/weapon_smokegrenade.vmdl", "grenade/grenade_smokegrenade", GRENADE, 0),
    gun("v_tmp.mdl", "weapons/models/mp9/weapon_smg_mp9.vmdl", "rifle/rifle_mp9", SMG, 30),
    gun("v_ump45.mdl", "weapons/models/ump45/weapon_smg_ump45.vmdl", "rifle/rifle_ump45", SMG, 25),
    Weapon { attachments: SILENCED, ..gun("v_usp.mdl", "weapons/models/usp_silencer/weapon_pist_usp_silencer.vmdl", "pistol/_default_pistol", PISTOL, 12) },
    gun("v_xm1014.mdl", "weapons/models/xm1014/weapon_shot_xm1014.vmdl", "rifle/rifle_xm1014", SHOTGUN, 7),
];

/// The engine's knife view model, which the chosen CS2 knife stands in for.
pub const KNIFE: &str = "v_knife.mdl";

/// The gun standing in for an engine view model (its file name, any directory).
pub fn weapon(engine_model: &str) -> Option<&'static Weapon> {
    let name = file_name(engine_model);
    WEAPONS.iter().find(|w| w.engine.eq_ignore_ascii_case(name))
}

/// The engine view model of CS weapon `id` (`m_iId`).
pub fn engine_model(id: i32) -> Option<&'static str> {
    Some(match id {
        1 => "v_p228.mdl",
        3 => "v_scout.mdl",
        4 => "v_hegrenade.mdl",
        5 => "v_xm1014.mdl",
        6 => "v_c4.mdl",
        7 => "v_mac10.mdl",
        8 => "v_aug.mdl",
        9 => "v_smokegrenade.mdl",
        10 => "v_elite.mdl",
        11 => "v_fiveseven.mdl",
        12 => "v_ump45.mdl",
        13 => "v_sg550.mdl",
        14 => "v_galil.mdl",
        15 => "v_famas.mdl",
        16 => "v_usp.mdl",
        17 => "v_glock18.mdl",
        18 => "v_awp.mdl",
        19 => "v_mp5.mdl",
        20 => "v_m249.mdl",
        21 => "v_m3.mdl",
        22 => "v_m4a1.mdl",
        23 => "v_tmp.mdl",
        24 => "v_g3sg1.mdl",
        25 => "v_flashbang.mdl",
        26 => "v_deagle.mdl",
        27 => "v_sg552.mdl",
        28 => "v_ak47.mdl",
        29 => KNIFE,
        30 => "v_p90.mdl",
        _ => return None,
    })
}

/// The CS2 item standing in for weapon `name` as the original names it in a death message
/// (`ak47`, `mp5navy`, `grenade`): its name without `weapon_`, which is the folder of its model
/// and its equipment icon (`m4a1_silencer`, `p250`, `hegrenade`), but for the Glock's
/// (`weapon_glock`, its model in `glock18/`); `None` for what is no gun.
pub fn stand_in_item(name: &str) -> Option<&'static str> {
    item_of_model(stand_in_model(name)?)
}

/// The item (its name without `weapon_`) whose model is `model`, one of [`WEAPONS`]'.
pub(crate) fn item_of_model(model: &'static str) -> Option<&'static str> {
    let folder = model.rsplit('/').nth(1)?;
    Some(if folder == "glock18" { "glock" } else { folder })
}

/// The CS2 model standing in for weapon `name` as the original names it (`ak47`, `mp5navy`,
/// `grenade`): `weapons/models/ak47/weapon_rif_ak47.vmdl`, which CS2's weapon data names as the
/// weapon's `m_szWorldModel`.
pub fn stand_in_model(name: &str) -> Option<&'static str> {
    let engine = match name {
        "mp5navy" => "v_mp5.mdl".to_owned(),
        "grenade" => "v_hegrenade.mdl".to_owned(),
        _ => format!("v_{name}.mdl"),
    };
    Some(weapon(&engine)?.model)
}

pub fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_view_models_find_their_cs2_weapon() {
        let ak = weapon("models/V_AK47.mdl").expect("ak");
        assert_eq!((ak.clips, ak.category, ak.clip), ("rifle/rifle_ak", RIFLE, 30));
        assert_eq!(weapon("v_m3.mdl").map(|w| w.category), Some(SHOTGUN));
        assert_eq!(weapon("models/shield/v_shield_usp.mdl"), None);
        // Every id names a gun of the table or the knife.
        assert!((1..=30).filter_map(engine_model).all(|m| weapon(m).is_some() || m == KNIFE));
        assert_eq!(["mp5navy", "grenade", "m4a1", "p228", "glock18", "knife"].map(stand_in_item), [Some("mp5sd"), Some("hegrenade"), Some("m4a1_silencer"), Some("p250"), Some("glock"), None]);
    }
}
