//! What can be worn, from CS2's item schema: the guns, knives, gloves and agents, the paint kits
//! with their Russian names, each kit's composite material, and which kits each item comes in
//! (CS2 ships an icon per item and kit: `panorama/images/econ/default_generated/
//! <item>_<kit>_light_png.vtex_c`); the stickers and charms whose material and model it ships; the
//! music kits.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use cs2_assets::Vpk;
use cs2_assets::items::{Item, ItemsGame, Keychain, Localization, MusicKit, PaintKit, StickerKit};

use crate::loadout::quoted;
use crate::{TeamLoadout, stattrak};

const ICONS: &str = "panorama/images/econ/default_generated/";
const ICON_END: &str = "_light_png.vtex_c";

pub struct Catalog {
    pub items: Vec<Item>,
    pub kits: Vec<PaintKit>,
    pub stickers: Vec<StickerKit>,
    /// Sticker collections: each sticker material folder (`dreamhack`, `cologne2026`) with its
    /// stickers (indices into `stickers`), newest first; the newest collection first.
    pub sticker_collections: Vec<(String, Vec<usize>)>,
    pub keychains: Vec<Keychain>,
    /// The graffiti of no tournament (`spray_…` among the sticker kits) whose picture it ships
    /// ([`Catalog::graffiti_texture`]), and the colours they come in: id and `#874444`.
    pub graffiti: Vec<StickerKit>,
    pub graffiti_tints: Vec<(String, String)>,
    music_kits: Vec<MusicKit>,
    names: Arc<Localization>,
    /// Composite material (`….vcompmat`) by paint kit.
    composites: HashMap<String, String>,
    /// Kits with an icon, by item.
    finishes: BTreeMap<String, Vec<String>>,
    /// Rarities: of finishes as they drop (by `[<kit>]<item>`), of paint kits, and their
    /// colours (`#d32ce6`).
    finish_rarities: HashMap<String, String>,
    kit_rarities: HashMap<String, String>,
    rarity_colors: HashMap<String, String>,
}

/// CS2's rarities, lowest first.
const RARITIES: [&str; 8] = ["default", "common", "uncommon", "rare", "mythical", "legendary", "ancient", "immortal"];

impl Catalog {
    /// CS2's items with their names in `language` (`russian`), read once for the whole game
    /// and shared by what wears them, lists them and names them; `None` (logged once) when
    /// the schema cannot be read. An asker waits for the one reading it.
    pub fn shared(language: &str) -> Option<Arc<Catalog>> {
        static READ: Mutex<Vec<(String, Option<Arc<Catalog>>)>> = Mutex::new(Vec::new());
        let mut read = READ.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, catalog)) = read.iter().find(|(l, _)| l == language) {
            return catalog.clone();
        }
        let catalog = cs2_assets::package().and_then(|vpk| Catalog::load(&vpk, language)).map(Arc::new).map_err(|e| log::warn!("CS2 item schema: {e}")).ok();
        read.push((language.to_owned(), catalog.clone()));
        catalog
    }

    /// CS2's items as `vpk` has them, their names in `language`.
    fn load(vpk: &Vpk, language: &str) -> cs2_assets::Result<Self> {
        let schema = ItemsGame::load(vpk)?;
        let items = schema.items();
        let kits = schema.paint_kits();
        let shipped = |path: String| vpk.contains(&path);
        let kits_of_stickers = schema.sticker_kits();
        let graffiti: Vec<StickerKit> = kits_of_stickers.iter().filter(|s| s.name.starts_with("spray_") && shipped(format!("{}_c", Catalog::graffiti_texture(s)))).cloned().collect();
        let stickers: Vec<StickerKit> = kits_of_stickers.into_iter().filter(|s| shipped(sticker_material(&s.material))).collect();
        let keychains: Vec<Keychain> = schema.keychains().into_iter().filter(|k| shipped(format!("{}_c", k.model))).collect();
        let sticker_collections = collections(&stickers);
        let music_kits = schema.music_kits();
        let names = cs2_assets::store::localization(language)?;
        let mut composites = HashMap::new();
        let mut icons = Vec::new();
        for path in vpk.paths() {
            if let Some(rest) = path.strip_suffix(".vcompmat_c").filter(|_| path.starts_with("weapons/paints/") || path.starts_with("gloves/paints/")) {
                let kit = rest.rsplit('/').next().unwrap_or(rest);
                composites.entry(kit.to_owned()).or_insert_with(|| format!("{rest}.vcompmat"));
            } else if let Some(name) = path.strip_prefix(ICONS).and_then(|p| p.strip_suffix(ICON_END)) {
                icons.push(name.to_owned());
            }
        }
        let mut finishes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let item_names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        for icon in &icons {
            // The longest item name the icon starts with, then `_` and a known kit.
            let item = item_names.iter().filter(|n| icon.len() > n.len() + 1 && icon.starts_with(**n) && icon.as_bytes()[n.len()] == b'_').max_by_key(|n| n.len());
            if let Some(item) = item {
                let kit = &icon[item.len() + 1..];
                if composites.contains_key(kit) {
                    finishes.entry((*item).to_owned()).or_default().push(kit.to_owned());
                }
            }
        }
        // The package goes over its files in no order. By name, the finishes that show one name
        // stand the same on every knife: a Doppler's phases as they are numbered, its gems.
        finishes.values_mut().for_each(|kits| kits.sort_unstable());
        log::info!(
            "CS2 catalog: {} items, {} paint kits, {} composite materials, {} items with finishes, {} stickers, {} charms, {} graffiti",
            items.len(),
            kits.len(),
            composites.len(),
            finishes.len(),
            stickers.len(),
            keychains.len(),
            graffiti.len()
        );
        let (finish_rarities, kit_rarities, rarity_colors) = (schema.finish_rarities(), schema.paint_kit_rarities(), schema.rarity_colors());
        Ok(Self { items, kits, stickers, sticker_collections, keychains, graffiti, graffiti_tints: schema.graffiti_tints(), music_kits, names, composites, finishes, finish_rarities, kit_rarities, rarity_colors })
    }

    /// The rarity of `item` with finish `kit` (none: as it comes): a knife's or gloves' own
    /// (`ancient`); a finish's as it drops on the item, else its paint kit's a tier up
    /// [INFERENCE: a gun's finish drops a tier over its kit's `paint_kits_rarity`, as the loot
    /// lists show for those that drop]; a stock gun's `default`.
    pub fn rarity(&self, item: &str, kit: Option<&str>) -> &str {
        if let Some(own) = self.item(item).and_then(|i| i.rarity.as_deref()).filter(|r| *r == "ancient") {
            return RARITIES.iter().find(|r| **r == own).copied().unwrap_or("default");
        }
        let Some(kit) = kit else { return "default" };
        if let Some(r) = self.finish_rarities.get(&format!("[{kit}]{item}")) {
            return r;
        }
        self.kit_rarities.get(kit).and_then(|r| RARITIES.iter().position(|q| q == r)).map_or("default", |k| RARITIES[(k + 1).min(RARITIES.len() - 1)])
    }

    /// Where `rarity` stands among CS2's rarities, the lowest (`default`) first.
    pub fn rarity_rank(rarity: &str) -> usize {
        RARITIES.iter().position(|r| *r == rarity).unwrap_or(0)
    }

    /// A rarity's colour (`#d32ce6`).
    pub fn rarity_color(&self, rarity: &str) -> Option<&str> {
        self.rarity_colors.get(rarity).map(String::as_str)
    }

    /// The localized text of a token (`#PaintKit_aa_fade_Tag`).
    pub fn text<'a>(&'a self, token: &'a str) -> &'a str {
        self.names.text(token)
    }

    pub fn item(&self, name: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.name == name)
    }

    /// The item whose model is `model` (`weapons/models/ak47/weapon_rif_ak47.vmdl`).
    pub fn item_by_model(&self, model: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.model_player.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(model)))
    }

    /// `item`'s name as `worn` has it: its own, its finish's after a bar (`AK-47 | Redline`),
    /// as CS2 names a StatTrak™ one when it is ([`stattrak::stat_trak_name`]).
    pub fn worn_name(&self, worn: &TeamLoadout, item: &str) -> String {
        let schema = self.item(item);
        let own = schema.map_or(item, |i| self.text(&i.item_name));
        let name = match worn.skins.get(item) {
            Some(s) => format!("{own} | {}", self.kit(&s.paint).map_or(s.paint.as_str(), |k| self.text(&k.tag))),
            None => own.to_owned(),
        };
        if !worn.stat_trak.contains(item) {
            return name;
        }
        let knife = schema.is_some_and(|i| i.prefabs.iter().any(|p| p == "melee_unusual"));
        stattrak::stat_trak_name(&name, knife, &|token| Some(self.text(token)).filter(|t| *t != token).map(str::to_owned))
    }

    /// `item`'s name as CS2 lists it among `worn`'s (`GetItemName`): its name tag's in quotes,
    /// else [`Catalog::worn_name`].
    pub fn tagged_name(&self, worn: &TeamLoadout, item: &str) -> String {
        worn.name_tags.get(item).map_or_else(|| self.worn_name(worn, item), |tag| quoted(tag))
    }

    pub fn kit(&self, name: &str) -> Option<&PaintKit> {
        self.kits.iter().find(|k| k.name == name)
    }

    /// The composite material of paint kit `kit`.
    pub fn composite(&self, kit: &str) -> Option<&str> {
        self.composites.get(kit).map(String::as_str)
    }

    pub fn sticker(&self, name: &str) -> Option<&StickerKit> {
        self.stickers.iter().find(|s| s.name == name)
    }

    /// The music kits: each one's name and its name as shown (its own where the language has
    /// none for it), by the latter.
    pub fn music_kits(&self) -> Vec<(String, String)> {
        let shown = |k: &MusicKit| Some(self.text(&k.loc_name)).filter(|t| !t.is_empty() && !t.starts_with('#')).unwrap_or(&k.name).to_owned();
        let mut kits: Vec<(String, String)> = self.music_kits.iter().map(|k| (k.name.clone(), shown(k))).collect();
        kits.sort_by_cached_key(|(_, shown)| shown.to_lowercase());
        kits
    }

    pub fn keychain(&self, name: &str) -> Option<&Keychain> {
        self.keychains.iter().find(|k| k.name == name)
    }

    /// A sticker's icon.
    pub fn sticker_icon(sticker: &StickerKit) -> String {
        format!("panorama/images/econ/stickers/{}_png.vtex_c", sticker.material)
    }

    /// A graffiti's picture, as the client paints it on a wall (`materials/decals/sprays/%s.vtex`).
    pub fn graffiti_texture(graffiti: &StickerKit) -> String {
        format!("materials/decals/sprays/{}.vtex", graffiti.material)
    }

    /// A charm's icon.
    pub fn keychain_icon(keychain: &Keychain) -> String {
        format!("panorama/images/{}_png.vtex_c", keychain.image)
    }

    /// The kits item `item` comes in, by their names.
    pub fn finishes(&self, item: &str) -> &[String] {
        self.finishes.get(item).map_or(&[], Vec::as_slice)
    }

    /// The icon of `item` in `kit` (`light` wear).
    pub fn icon(item: &str, kit: &str) -> String {
        format!("{ICONS}{item}_{kit}{ICON_END}")
    }

    /// The icon of `item` as it comes: an agent's portrait, a weapon's or default gloves' base
    /// icon (other gloves have none: their first finish's).
    pub fn base_icon(&self, item: &Item) -> Option<String> {
        if item.prefabs.iter().any(|p| p == "customplayer") {
            return Some(format!("panorama/images/econ/characters/{}_png.vtex_c", item.name));
        }
        if item.prefabs.iter().any(|p| p == "hands_paintable") {
            return self.finishes(&item.name).first().map(|kit| Self::icon(&item.name, kit));
        }
        Some(format!("panorama/images/econ/weapons/base_weapons/{}_png.vtex_c", item.name))
    }

    /// Items of a prefab (`customplayer`, `hands_paintable`, `melee_unusual`).
    pub fn with_prefab<'a>(&'a self, prefab: &'a str) -> impl Iterator<Item = &'a Item> + 'a {
        self.items.iter().filter(move |i| i.prefabs.iter().any(|p| p == prefab))
    }
}

/// The material resource of a sticker's `sticker_material`.
pub fn sticker_material(material: &str) -> String {
    format!("stickers/{material}.vmat_c")
}

/// The stickers by the folder of their material, newest first, the newest folder first.
fn collections(stickers: &[StickerKit]) -> Vec<(String, Vec<usize>)> {
    let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, s) in stickers.iter().enumerate() {
        groups.entry(s.material.split('/').next().unwrap_or_default()).or_default().push(i);
    }
    let newest = |i: &usize| std::cmp::Reverse(stickers.get(*i).map_or(0, |s| s.index));
    let mut out: Vec<(String, Vec<usize>)> = groups
        .into_iter()
        .map(|(folder, mut members)| {
            members.sort_by_key(newest);
            (folder.to_owned(), members)
        })
        .collect();
    out.sort_by_key(|(_, members)| members.first().map(newest));
    out
}
