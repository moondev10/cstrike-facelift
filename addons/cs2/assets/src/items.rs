//! CS2's item schema (`scripts/items/items_game.txt`): items with their prefab inheritance,
//! paint kits, and the localization tables (`resource/csgo_<language>.txt`) their names point
//! into.

use std::collections::HashMap;

use crate::error::{Result, malformed};
use crate::keyvalues::{self, Value};
use crate::vpk::Vpk;

/// An item definition (`items` section), its fields resolved through its prefabs.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub index: u32,
    /// `weapon_ak47`, `studded_bloodhound_gloves`, `customplayer_tm_leet_varianta`.
    pub name: String,
    /// Every prefab it inherits from, nearest first.
    pub prefabs: Vec<String>,
    /// The localization token of its name (`#SFUI_WPNHUD_AK47`).
    pub item_name: String,
    pub model_player: Option<String>,
    /// An agent's voice (`vo_prefix`: `leet_epic`), when it has its own.
    pub vo_prefix: Option<String>,
    /// An agent's cheer and defeat (`default_cheer`, `default_defeat`), when it has them.
    pub default_cheer: Option<String>,
    pub default_defeat: Option<String>,
    /// Usable by the terrorists / the counter-terrorists.
    pub terrorists: bool,
    pub counter_terrorists: bool,
    /// Its rarity (`item_rarity`: `ancient` for knives and gloves), when it has its own.
    pub rarity: Option<String>,
}

/// A finish (`paint_kits` section).
#[derive(Debug, Clone, PartialEq)]
pub struct PaintKit {
    pub index: u32,
    /// `aa_fade`.
    pub name: String,
    /// The localization token of its name (`#PaintKit_aa_fade_Tag`).
    pub tag: String,
    /// Wear allowed, as `wear_remap_min` … `wear_remap_max`.
    pub wear_min: f32,
    pub wear_max: f32,
    /// Painted on the legacy (CS:GO) model rather than the CS2 one.
    pub legacy: bool,
    /// Every field as written.
    pub fields: Vec<(String, String)>,
}

/// A sticker (`sticker_kits` section, those with a sticker material).
#[derive(Debug, Clone, PartialEq)]
pub struct StickerKit {
    pub index: u32,
    /// `dh_gologo1`.
    pub name: String,
    /// The localization token of its name (`#StickerKit_dh_gologo1`).
    pub item_name: String,
    /// `dreamhack/dh_gologo1`: the material `stickers/<material>.vmat`, the icon
    /// `panorama/images/econ/stickers/<material>_png.vtex`.
    pub material: String,
}

/// A charm (`keychain_definitions` section).
#[derive(Debug, Clone, PartialEq)]
pub struct Keychain {
    pub index: u32,
    /// `kc_missinglink_ava`.
    pub name: String,
    /// The localization token of its name (`#keychain_kc_missinglink_ava`).
    pub loc_name: String,
    /// `weapons/keychains/missinglink/vmdl/kc_missinglink_ava.vmdl`.
    pub model: String,
    /// `econ/keychains/missinglink/kc_missinglink_ava`: the icon `panorama/images/<image>_png.vtex`.
    pub image: String,
    /// The material standing in for the model's own (`keychain_material`): a community charm is a
    /// workshop blank (`workshop_blanks/kc_missinglink_default.vmdl`) painted by its material.
    pub material: Option<String>,
}

/// A music kit (`music_definitions` section).
#[derive(Debug, Clone, PartialEq)]
pub struct MusicKit {
    /// `valve_cs2_01`: its events' last part and their file's folder.
    pub name: String,
    /// The localization token of its name (`#musickit_valve_cs2_01`).
    pub loc_name: String,
}

pub struct ItemsGame {
    root: Value,
}

impl ItemsGame {
    pub fn load(vpk: &Vpk) -> Result<Self> {
        let doc = keyvalues::parse(&vpk.read("scripts/items/items_game.txt")?)?;
        let root = doc.get("items_game").cloned().ok_or_else(|| malformed("items_game", "no items_game block"))?;
        Ok(Self { root })
    }

    fn prefab(&self, name: &str) -> Option<&Value> {
        self.root.all("prefabs").find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v)
    }

    /// `key` of an item or the nearest prefab defining it.
    fn field<'a>(&'a self, item: &'a Value, key: &str, depth: usize) -> Option<&'a Value> {
        if let Some(v) = item.get(key) {
            return Some(v);
        }
        if depth > 16 {
            return None;
        }
        item.str("prefab")?.split_whitespace().find_map(|p| self.field(self.prefab(p)?, key, depth + 1))
    }

    fn prefab_chain(&self, item: &Value, out: &mut Vec<String>, depth: usize) {
        if depth > 16 {
            return;
        }
        for p in item.str("prefab").unwrap_or_default().split_whitespace() {
            out.push(p.to_owned());
            if let Some(v) = self.prefab(p) {
                self.prefab_chain(v, out, depth + 1);
            }
        }
    }

    pub fn items(&self) -> Vec<Item> {
        self.root
            .all("items")
            .filter_map(|(k, v)| {
                let index = k.parse().ok()?;
                let mut prefabs = Vec::new();
                self.prefab_chain(v, &mut prefabs, 0);
                let text = |key: &str| match self.field(v, key, 0) {
                    Some(Value::Str(s)) => Some(s.clone()),
                    _ => None,
                };
                let classes = self.field(v, "used_by_classes", 0);
                let class = |c: &str| classes.and_then(|b| b.str(c)).is_some_and(|s| s != "0");
                Some(Item {
                    index,
                    name: v.str("name").unwrap_or_default().to_owned(),
                    prefabs,
                    item_name: text("item_name").unwrap_or_default(),
                    model_player: text("model_player"),
                    vo_prefix: text("vo_prefix"),
                    default_cheer: text("default_cheer"),
                    default_defeat: text("default_defeat"),
                    terrorists: class("terrorists"),
                    counter_terrorists: class("counter-terrorists"),
                    rarity: text("item_rarity"),
                })
            })
            .collect()
    }

    pub fn paint_kits(&self) -> Vec<PaintKit> {
        self.root
            .all("paint_kits")
            .filter_map(|(k, v)| {
                let index = k.parse().ok()?;
                let fields: Vec<(String, String)> = v
                    .members()
                    .iter()
                    .filter_map(|(k, v)| match v {
                        Value::Str(s) => Some((k.clone(), s.clone())),
                        Value::Block(_) => None,
                    })
                    .collect();
                let num = |key: &str, default: f32| v.str(key).and_then(|s| s.parse().ok()).unwrap_or(default);
                Some(PaintKit {
                    index,
                    name: v.str("name").unwrap_or_default().to_owned(),
                    tag: v.str("description_tag").unwrap_or_default().to_owned(),
                    wear_min: num("wear_remap_min", 0.0),
                    wear_max: num("wear_remap_max", 1.0),
                    legacy: v.str("use_legacy_model").is_some_and(|s| s == "1"),
                    fields,
                })
            })
            .collect()
    }

    /// Each finish's rarity by its name (`paint_kits_rarity`: `cu_ak47_cobra` → `legendary`).
    pub fn paint_kit_rarities(&self) -> HashMap<String, String> {
        self.root
            .all("paint_kits_rarity")
            .filter_map(|(k, v)| match v {
                Value::Str(r) => Some((k.clone(), r.clone())),
                Value::Block(_) => None,
            })
            .collect()
    }

    /// The rarity of each finish on each item that drops (`client_loot_lists`: a list named
    /// `…_<rarity>` holding `[<kit>]<item>`), by `[<kit>]<item>`.
    pub fn finish_rarities(&self) -> HashMap<String, String> {
        let rarities: Vec<&str> = self.root.all("rarities").map(|(k, _)| k.as_str()).collect();
        let mut out = HashMap::new();
        for (list, members) in self.root.all("client_loot_lists") {
            let Some(rarity) = list.rsplit('_').next().filter(|r| rarities.contains(r)) else { continue };
            for (key, _) in members.members().iter().filter(|(k, _)| k.starts_with('[')) {
                out.entry(key.clone()).or_insert_with(|| rarity.to_owned());
            }
        }
        out
    }

    /// Each rarity's colour (`rarities`' `color`, a `colors` entry's `hex_color`: `legendary` →
    /// `#d32ce6`).
    pub fn rarity_colors(&self) -> HashMap<String, String> {
        let colors: HashMap<&str, &str> = self.root.all("colors").filter_map(|(k, v)| Some((k.as_str(), v.str("hex_color")?))).collect();
        self.root.all("rarities").filter_map(|(k, v)| Some((k.clone(), (*colors.get(v.str("color")?)?).to_owned()))).collect()
    }

    pub fn sticker_kits(&self) -> Vec<StickerKit> {
        self.root
            .all("sticker_kits")
            .filter_map(|(k, v)| {
                Some(StickerKit {
                    index: k.parse().ok()?,
                    name: v.str("name")?.to_owned(),
                    item_name: v.str("item_name").unwrap_or_default().to_owned(),
                    material: v.str("sticker_material").filter(|m| !m.is_empty())?.to_owned(),
                })
            })
            .collect()
    }

    /// The colours graffiti come in: each one's id and colour (`#874444`).
    pub fn graffiti_tints(&self) -> Vec<(String, String)> {
        self.root.all("graffiti_tints").filter_map(|(_, v)| Some((v.str("id")?.to_owned(), v.str("hex_color")?.to_owned()))).collect()
    }

    pub fn music_kits(&self) -> Vec<MusicKit> {
        self.root.all("music_definitions").filter_map(|(_, v)| Some(MusicKit { name: v.str("name")?.to_owned(), loc_name: v.str("loc_name").unwrap_or_default().to_owned() })).collect()
    }

    pub fn keychains(&self) -> Vec<Keychain> {
        self.root
            .all("keychain_definitions")
            .filter_map(|(k, v)| {
                Some(Keychain {
                    index: k.parse().ok()?,
                    name: v.str("name")?.to_owned(),
                    loc_name: v.str("loc_name").unwrap_or_default().to_owned(),
                    model: v.str("pedestal_display_model").filter(|m| !m.is_empty())?.to_owned(),
                    image: v.str("image_inventory").unwrap_or_default().to_owned(),
                    material: v.str("keychain_material").filter(|m| !m.is_empty()).map(str::to_owned),
                })
            })
            .collect()
    }
}

/// A localization table: tokens (without `#`, lowercased) to text.
pub struct Localization {
    tokens: HashMap<String, String>,
}

/// The port's own texts (`#CS2Port_…`: what it adds to CS2's menus), by language.
const PORT_TEXTS: [(&str, &[u8]); 2] = [("english", include_bytes!("../resource/cs2port_english.txt")), ("russian", include_bytes!("../resource/cs2port_russian.txt"))];

impl Localization {
    /// `language`'s table (`russian`) with the port's own texts, falling back to English for
    /// tokens it lacks.
    pub fn load(vpk: &Vpk, language: &str) -> Result<Self> {
        let mut tokens = HashMap::new();
        for lang in ["english", language] {
            let game = vpk.read(&format!("resource/csgo_{lang}.txt")).ok();
            let port = PORT_TEXTS.iter().find(|(l, _)| *l == lang).map(|(_, text)| text.to_vec());
            for bytes in game.into_iter().chain(port) {
                let doc = keyvalues::parse(&bytes)?;
                for (k, v) in doc.get("lang").map(|l| l.all("Tokens")).into_iter().flatten() {
                    if let Value::Str(s) = v {
                        tokens.insert(k.to_ascii_lowercase(), s.clone());
                    }
                }
            }
        }
        Ok(Self { tokens })
    }

    /// The text of `token` (`#PaintKit_aa_fade_Tag`), or the token itself.
    pub fn text<'a>(&'a self, token: &'a str) -> &'a str {
        self.tokens.get(&token.trim_start_matches('#').to_ascii_lowercase()).map_or(token, String::as_str)
    }
}
