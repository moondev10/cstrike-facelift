//! What CS2's items schema (`scripts/items/items_game.txt`) gives the HUD: the agents' portraits
//! (the scoreboard's avatars), each team's default agent (`flexible_loadout_default`, the
//! `*_map_based` one), and the default music kit (`music_definitions` 1, which every player
//! without one of their own has).

use std::collections::HashMap;

use cs2_assets::Vpk;
use cs2_assets::keyvalues::{self, Value};

use crate::controllers::Team;

#[derive(Debug, Clone, Default)]
pub struct Econ {
    /// Agent portraits by item name (`customplayer_ctm_sas`).
    portraits: HashMap<String, String>,
    /// The default agents' portraits: Terrorist, CT.
    defaults: [Option<String>; 2],
    /// The default music kit's name token and image.
    pub music_kit: Option<(String, String)>,
}

impl Econ {
    /// Reads the schema from `vpk`; empty (logged) when it does not read.
    pub fn load(vpk: &Vpk) -> Econ {
        let schema = vpk.read("scripts/items/items_game.txt").map_err(|e| e.to_string()).and_then(|b| keyvalues::parse(&b).map_err(|e| e.to_string()));
        match schema {
            Ok(doc) => Econ::from_schema(&doc, &|path| vpk.contains(&format!("{path}_c"))),
            Err(e) => {
                log::warn!("CS2 HUD: items_game: {e}");
                Econ::default()
            }
        }
    }

    /// The schema's agents and music kit; `exists` tells which images the package has.
    fn from_schema(doc: &Value, exists: &dyn Fn(&str) -> bool) -> Econ {
        let game = doc.get("items_game").unwrap_or(doc);
        let mut econ = Econ::default();
        for (_, item) in game.all("items") {
            let (Some(name), Some(image)) = (item.str("name"), item.str("image_inventory")) else { continue };
            // Agents (`customplayer`, `customplayertradable`).
            if !item.str("prefab").is_some_and(|p| p.starts_with("customplayer")) {
                continue;
            }
            let square = format!("panorama/images/{image}_square_png.vtex");
            let portrait = if exists(&square) { square } else { format!("panorama/images/{image}_png.vtex") };
            if item.str("flexible_loadout_default") == Some("1") {
                let classes = item.get("used_by_classes");
                for (slot, class) in ["terrorists", "counter-terrorists"].iter().enumerate() {
                    if classes.and_then(|c| c.get(class)).is_some() {
                        econ.defaults[slot] = Some(portrait.clone());
                    }
                }
            }
            econ.portraits.insert(name.to_owned(), portrait);
        }
        econ.music_kit = game.all("music_definitions").find(|(id, _)| id == "1").and_then(|(_, kit)| {
            let image = kit.str("image_inventory")?;
            Some((kit.str("loc_name")?.to_owned(), format!("panorama/images/{image}_png.vtex")))
        });
        econ
    }

    /// The avatar of a player with agent `agent` (an item name), else their team's default.
    pub fn avatar(&self, agent: Option<&str>, team: Option<Team>) -> Option<&str> {
        agent.and_then(|a| self.portraits.get(a)).or_else(|| match team? {
            Team::Terrorist => self.defaults[0].as_ref(),
            Team::Ct => self.defaults[1].as_ref(),
            Team::None => None,
        })
        .map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_agents_and_music_kit_come_from_the_schema() {
        let text = r##""items_game" {
            "items" {
                "5036" { "name" "customplayer_t_map_based" "prefab" "customplayer" "image_inventory" "econ/characters/customplayer_tm_phoenix" "used_by_classes" { "terrorists" "1" } "flexible_loadout_default" "1" }
                "5037" { "name" "customplayer_ct_map_based" "prefab" "customplayer" "image_inventory" "econ/characters/customplayer_ctm_sas" "used_by_classes" { "counter-terrorists" "1" } "flexible_loadout_default" "1" }
                "4619" { "name" "customplayer_ctm_st6_variante" "prefab" "customplayer" "image_inventory" "econ/characters/customplayer_ctm_st6_variante" }
                "7" { "name" "weapon_deagle" "prefab" "secondary" "image_inventory" "econ/weapons/base_weapons/weapon_deagle" }
            }
            "music_definitions" { "1" { "loc_name" "#musickit_valve_cs2_01" "image_inventory" "econ/music_kits/valve_cs2_01" } }
        }"##;
        let doc = keyvalues::parse(text.as_bytes()).unwrap_or(Value::Block(Vec::new()));
        let econ = Econ::from_schema(&doc, &|p| p.contains("ctm_sas_square"));
        assert_eq!(econ.avatar(None, Some(Team::Ct)), Some("panorama/images/econ/characters/customplayer_ctm_sas_square_png.vtex"), "the square crop where there is one");
        assert_eq!(econ.avatar(None, Some(Team::Terrorist)), Some("panorama/images/econ/characters/customplayer_tm_phoenix_png.vtex"));
        assert_eq!(econ.avatar(Some("customplayer_ctm_st6_variante"), Some(Team::Ct)), Some("panorama/images/econ/characters/customplayer_ctm_st6_variante_png.vtex"), "a chosen agent over the default");
        assert_eq!(econ.avatar(Some("weapon_deagle"), Some(Team::Ct)), Some("panorama/images/econ/characters/customplayer_ctm_sas_square_png.vtex"), "only agents");
        assert_eq!(econ.music_kit, Some(("#musickit_valve_cs2_01".to_owned(), "panorama/images/econ/music_kits/valve_cs2_01_png.vtex".to_owned())));
    }
}
