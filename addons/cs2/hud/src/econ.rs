//! What CS2's items schema (`scripts/items/items_game.txt`) gives the HUD: the agents' portraits
//! (the scoreboard's avatars), each team's default agent (`flexible_loadout_default`, the
//! `*_map_based` one), the music kits (`music_definitions`; 1 is the default one, which every
//! player without one of their own has), and the finishes' names (`paint_kits`' `description_tag`).

use std::collections::HashMap;

use cs2_assets::Vpk;
use cs2_assets::keyvalues::{self, Value};

use crate::controllers::Team;

/// What a player's item is besides its kind, which its name tells.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dress {
    /// Its finish (a paint kit, `aa_fade`).
    pub finish: Option<String>,
    /// It is a StatTrak™ one, and a knife (whose quality is another).
    pub stat_trak: bool,
    pub knife: bool,
    /// Its name tag.
    pub name_tag: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Econ {
    /// Agent portraits by item name (`customplayer_ctm_sas`).
    portraits: HashMap<String, String>,
    /// The default agents' portraits: Terrorist, CT.
    defaults: [Option<String>; 2],
    /// The music kits' name tokens and images by name, and the default one's name.
    music_kits: HashMap<String, (String, String)>,
    default_kit: Option<String>,
    /// The finishes' name tokens by paint kit (`aa_fade` → `#PaintKit_aa_fade_Tag`).
    kit_tags: HashMap<String, String>,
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

    /// The schema's agents, music kit and finishes; `exists` tells which images the package has.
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
        for (id, kit) in game.all("music_definitions") {
            let (Some(name), Some(token), Some(image)) = (kit.str("name"), kit.str("loc_name"), kit.str("image_inventory")) else { continue };
            if id == "1" {
                econ.default_kit = Some(name.to_owned());
            }
            econ.music_kits.insert(name.to_owned(), (token.to_owned(), format!("panorama/images/{image}_png.vtex")));
        }
        for (_, kit) in game.all("paint_kits") {
            if let (Some(name), Some(tag)) = (kit.str("name"), kit.str("description_tag")) {
                econ.kit_tags.insert(name.to_owned(), tag.to_owned());
            }
        }
        econ
    }

    /// An item's name as shown: its name tag's in quotes (`''Old Faithful''`), else its own (a
    /// token, `#SFUI_WPNHUD_AK47`, or the text itself), then its finish's after a bar, as CS2
    /// names a painted item (`AK-47 | Fade`), and a StatTrak™ one.
    pub fn item_name(&self, name: &str, dress: &Dress, localize: &dyn Fn(&str) -> Option<String>) -> String {
        if let Some(tag) = &dress.name_tag {
            return cs2_items::loadout::quoted(tag);
        }
        let text = |token: &str| token.strip_prefix('#').and_then(localize);
        let or_itself = |token: &str| text(token).unwrap_or_else(|| token.to_owned());
        let own = or_itself(name);
        let name = match &dress.finish {
            Some(kit) => format!("{own} | {}", self.kit_tags.get(kit).map_or_else(|| kit.clone(), |tag| or_itself(tag))),
            None => own,
        };
        if dress.stat_trak { cs2_items::stattrak::stat_trak_name(&name, dress.knife, &text) } else { name }
    }

    /// The name token and image of the music kit `chosen` (its name), else of the default one.
    pub fn music_kit(&self, chosen: Option<&str>) -> Option<(&str, &str)> {
        let kit = chosen.and_then(|name| self.music_kits.get(name)).or_else(|| self.music_kits.get(self.default_kit.as_ref()?))?;
        Some((&kit.0, &kit.1))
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
            "music_definitions" {
                "1" { "name" "valve_cs2_01" "loc_name" "#musickit_valve_cs2_01" "image_inventory" "econ/music_kits/valve_cs2_01" }
                "11" { "name" "skog_01" "loc_name" "#musickit_skog_01" "image_inventory" "econ/music_kits/skog_01" }
            }
        }"##;
        let doc = keyvalues::parse(text.as_bytes()).unwrap_or(Value::Block(Vec::new()));
        let econ = Econ::from_schema(&doc, &|p| p.contains("ctm_sas_square"));
        assert_eq!(econ.avatar(None, Some(Team::Ct)), Some("panorama/images/econ/characters/customplayer_ctm_sas_square_png.vtex"), "the square crop where there is one");
        assert_eq!(econ.avatar(None, Some(Team::Terrorist)), Some("panorama/images/econ/characters/customplayer_tm_phoenix_png.vtex"));
        assert_eq!(econ.avatar(Some("customplayer_ctm_st6_variante"), Some(Team::Ct)), Some("panorama/images/econ/characters/customplayer_ctm_st6_variante_png.vtex"), "a chosen agent over the default");
        assert_eq!(econ.avatar(Some("weapon_deagle"), Some(Team::Ct)), Some("panorama/images/econ/characters/customplayer_ctm_sas_square_png.vtex"), "only agents");
        let own = Some(("#musickit_valve_cs2_01", "panorama/images/econ/music_kits/valve_cs2_01_png.vtex"));
        assert_eq!((econ.music_kit(None), econ.music_kit(Some("gone_01"))), (own, own));
        assert_eq!(econ.music_kit(Some("skog_01")).map(|(token, _)| token), Some("#musickit_skog_01"), "the one chosen");
    }

    #[test]
    fn a_painted_item_is_named_by_its_kit_s_own_tag() {
        let text = r##""items_game" { "paint_kits" { "44" { "name" "aq_oiled_knife" "description_tag" "#PaintKit_aq_oiled_Tag" } } }"##;
        let doc = keyvalues::parse(text.as_bytes()).unwrap_or(Value::Block(Vec::new()));
        let econ = Econ::from_schema(&doc, &|_| false);
        let localize = |t: &str| match t {
            "SFUI_WPNHUD_KnifeKaram" => Some("Karambit".to_owned()),
            "PaintKit_aq_oiled_Tag" => Some("Case Hardened".to_owned()),
            _ => None,
        };
        let mut dress = Dress { finish: Some("aq_oiled_knife".to_owned()), ..Default::default() };
        assert_eq!(econ.item_name("#SFUI_WPNHUD_KnifeKaram", &dress, &localize), "Karambit | Case Hardened", "the tag the kit names, not one made from its name");
        assert_eq!(econ.item_name("#SFUI_WPNHUD_KnifeKaram", &Dress::default(), &localize), "Karambit");
        // A language may put the quality after the name.
        let german = |t: &str| if t == "ItemNameWithQualityFormat" { Some("%s2 (%s1)%s3".to_owned()) } else { localize(t) };
        (dress.stat_trak, dress.knife) = (true, true);
        assert_eq!(econ.item_name("#SFUI_WPNHUD_KnifeKaram", &dress, &localize), "\u{2605} StatTrak\u{2122} Karambit | Case Hardened");
        assert_eq!(econ.item_name("#SFUI_WPNHUD_KnifeKaram", &dress, &german), "Karambit | Case Hardened (\u{2605} StatTrak\u{2122})");
        dress.name_tag = Some("Claw".to_owned());
        assert_eq!(econ.item_name("#SFUI_WPNHUD_KnifeKaram", &dress, &localize), "''Claw''", "a name tag's in place of all of it");
    }
}
