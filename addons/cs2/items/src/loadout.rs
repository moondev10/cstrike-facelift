//! What the player wears and carries, per team: the agent whose sleeves show, the knife, the
//! gloves, the skins, stickers and charms, the StatTrak™ counters and name tags. Kept in a text
//! file:
//!
//! ```text
//! [ct]
//! agent customplayer_ctm_st6_variante
//! knife knife_karambit
//! gloves studded_bloodhound_gloves
//! skin weapon_ak47 cu_ak47_bloodsport 0.01 0
//! sticker weapon_ak47 0 dh_gologo1 0.2
//! sticker weapon_ak47 2 dh_gologo1 0 0.012 -0.004 30
//! keychain weapon_ak47 kc_missinglink_banana
//! stattrak weapon_ak47
//! nametag weapon_ak47 Old Faithful
//! ```
//!
//! Items go by their schema names. An item's skin is its paint kit's name, the wear (the
//! float: 0 factory new … 1 battle-scarred) and the pattern seed; a sticker is the slot (0 …
//! [`STICKER_SLOTS`] − 1), the sticker kit's name, how scraped it is (0 new … 1 gone) and, when
//! it is not where the slot has it, how far it is moved and turned ([`StickerPlace`]); a name
//! tag's text goes to the line's end. Unknown lines are skipped.

use std::collections::{BTreeMap, BTreeSet};

/// Team index of [`Loadout::teams`]: terrorists, counter-terrorists.
pub const T: usize = 0;
pub const CT: usize = 1;

#[derive(Debug, Clone, PartialEq)]
pub struct Skin {
    pub paint: String,
    pub wear: f32,
    pub seed: u32,
}

/// The most characters of a name tag (`popup_capability_nameable.ts`'s `SetMaxChars`).
pub const NAME_TAG_CHARS: usize = 20;

/// `text` as a name tag holds it: one line of [`NAME_TAG_CHARS`] at most, no spaces around it;
/// none when nothing is left.
pub fn name_tag(text: &str) -> Option<String> {
    let line: String = text.chars().filter(|c| !c.is_control()).collect();
    let tag: String = line.trim().chars().take(NAME_TAG_CHARS).collect();
    Some(tag.trim_end().to_owned()).filter(|t| !t.is_empty())
}

/// Name tag `tag` as CS2 names its item by it (`''Old Faithful''`, which
/// `popup_capability_nameable.ts` takes the quotes off).
pub fn quoted(tag: &str) -> String {
    format!("''{tag}''")
}

/// Sticker slots a gun has at most (`csgo_weapon`'s `g_tSticker0` … `g_tSticker4`).
pub const STICKER_SLOTS: u8 = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct Sticker {
    /// A sticker kit (`dh_gologo1`).
    pub kit: String,
    pub wear: f32,
    pub place: StickerPlace,
}

/// How far a sticker is from its slot's place on the gun (CS2's `sticker slot N offset x`,
/// `… offset y`, `… rotation`): along the two axes of the gun's sticker coordinates, and
/// turned, in degrees either way.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StickerPlace {
    pub x: f32,
    pub y: f32,
    pub rotation: f32,
}

impl StickerPlace {
    /// The place in the last three of a line's words; the slot's own unless all are numbers.
    fn parse<'a>(mut words: impl Iterator<Item = &'a str>) -> Self {
        let mut number = |most: f32| words.next()?.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(-most, most));
        match (number(1.0), number(1.0), number(180.0)) {
            (Some(x), Some(y), Some(rotation)) => Self { x, y, rotation },
            _ => Self::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TeamLoadout {
    /// The agent item (`customplayer_ct_map_based`, the team's default agent).
    pub agent: String,
    /// One of [`crate::KNIVES`].
    pub knife: String,
    /// A glove item (`studded_bloodhound_gloves`); `None` keeps the agent's own.
    pub gloves: Option<String>,
    /// Skins by item name (`weapon_ak47`, `weapon_knife_karambit`, `sporty_gloves`).
    pub skins: BTreeMap<String, Skin>,
    /// Stickers by item, then by slot.
    pub stickers: BTreeMap<String, BTreeMap<u8, Sticker>>,
    /// Charms (`kc_missinglink_banana`) by item.
    pub keychains: BTreeMap<String, String>,
    /// The items with a StatTrak™ counter ([`crate::stattrak`]).
    pub stat_trak: BTreeSet<String>,
    /// Name tags by item ([`name_tag`]).
    pub name_tags: BTreeMap<String, String>,
}

impl TeamLoadout {
    /// Its weapons are named as `other`'s are ([`crate::Catalog::tagged_name`]).
    pub fn same_names(&self, other: &TeamLoadout) -> bool {
        self.knife == other.knife && self.skins == other.skins && self.stat_trak == other.stat_trak && self.name_tags == other.name_tags
    }

    /// The same things as `other`, whatever became of their stickers' places and scrapes: what
    /// is loaded for one shows the other once its stickers are moved.
    pub fn same_things(&self, other: &TeamLoadout) -> bool {
        let TeamLoadout { agent, knife, gloves, skins, stickers, keychains, stat_trak, name_tags } = self;
        let kits = |all: &BTreeMap<String, BTreeMap<u8, Sticker>>| -> Vec<(String, u8, String)> { all.iter().flat_map(|(item, slots)| slots.iter().map(move |(slot, s)| (item.clone(), *slot, s.kit.clone()))).collect() };
        *agent == other.agent
            && *knife == other.knife
            && *gloves == other.gloves
            && *skins == other.skins
            && *keychains == other.keychains
            && *stat_trak == other.stat_trak
            && *name_tags == other.name_tags
            && kits(stickers) == kits(&other.stickers)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Loadout {
    pub teams: [TeamLoadout; 2],
}

impl Default for Loadout {
    fn default() -> Self {
        let team = |agent: &str, knife: &str| TeamLoadout {
            agent: agent.to_owned(),
            knife: knife.to_owned(),
            gloves: None,
            skins: BTreeMap::new(),
            stickers: BTreeMap::new(),
            keychains: BTreeMap::new(),
            stat_trak: BTreeSet::new(),
            name_tags: BTreeMap::new(),
        };
        Self { teams: [team(DEFAULT_AGENTS[T], "knife_default_t"), team(DEFAULT_AGENTS[CT], "knife_default_ct")] }
    }
}

/// Each team's default agent.
pub const DEFAULT_AGENTS: [&str; 2] = ["customplayer_t_map_based", "customplayer_ct_map_based"];

impl Loadout {
    pub fn parse(text: &str) -> Self {
        let mut out = Self::default();
        let mut team = None;
        for line in text.lines().map(str::trim) {
            match line {
                "[t]" => team = Some(T),
                "[ct]" => team = Some(CT),
                _ => {}
            }
            let Some(t) = team.and_then(|t| out.teams.get_mut(t)) else { continue };
            let mut words = line.split_whitespace();
            match (words.next(), words.next()) {
                (Some("agent"), Some(a)) => t.agent = a.to_owned(),
                (Some("knife"), Some(k)) => t.knife = k.to_owned(),
                (Some("gloves"), Some(g)) => t.gloves = Some(g.to_owned()),
                (Some("skin"), Some(item)) => {
                    let (paint, wear, seed) = (words.next(), words.next().and_then(|w| w.parse().ok()), words.next().and_then(|s| s.parse().ok()));
                    if let Some(paint) = paint {
                        t.skins.insert(item.to_owned(), Skin { paint: paint.to_owned(), wear: wear.unwrap_or(0.0f32).clamp(0.0, 1.0), seed: seed.unwrap_or(0) });
                    }
                }
                (Some("sticker"), Some(item)) => {
                    let slot = words.next().and_then(|s| s.parse::<u8>().ok()).filter(|&s| s < STICKER_SLOTS);
                    let (kit, wear) = (words.next(), words.next().and_then(|w| w.parse().ok()));
                    if let (Some(slot), Some(kit)) = (slot, kit) {
                        t.stickers.entry(item.to_owned()).or_default().insert(slot, Sticker { kit: kit.to_owned(), wear: wear.unwrap_or(0.0f32).clamp(0.0, 1.0), place: StickerPlace::parse(words) });
                    }
                }
                (Some("keychain"), Some(item)) => {
                    if let Some(k) = words.next() {
                        t.keychains.insert(item.to_owned(), k.to_owned());
                    }
                }
                (Some("stattrak"), Some(item)) => {
                    t.stat_trak.insert(item.to_owned());
                }
                (Some("nametag"), Some(item)) => {
                    // The text as it is, its own spaces with it.
                    if let Some(tag) = line.split_once(item).and_then(|(_, text)| name_tag(text)) {
                        t.name_tags.insert(item.to_owned(), tag);
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for (name, t) in ["[t]", "[ct]"].iter().zip(&self.teams) {
            out.push_str(&format!("{name}\nagent {}\nknife {}\n", t.agent, t.knife));
            if let Some(g) = &t.gloves {
                out.push_str(&format!("gloves {g}\n"));
            }
            for (item, s) in &t.skins {
                out.push_str(&format!("skin {item} {} {} {}\n", s.paint, s.wear, s.seed));
            }
            for (item, slots) in &t.stickers {
                for (slot, s) in slots {
                    out.push_str(&format!("sticker {item} {slot} {} {}", s.kit, s.wear));
                    // Where the slot has it: the line as it was before stickers could move.
                    if s.place != StickerPlace::default() {
                        out.push_str(&format!(" {} {} {}", s.place.x, s.place.y, s.place.rotation));
                    }
                    out.push('\n');
                }
            }
            for (item, k) in &t.keychains {
                out.push_str(&format!("keychain {item} {k}\n"));
            }
            for item in &t.stat_trak {
                out.push_str(&format!("stattrak {item}\n"));
            }
            for (item, tag) in &t.name_tags {
                out.push_str(&format!("nametag {item} {tag}\n"));
            }
        }
        out
    }

    /// The loadout of team `teamnumber` (1 T, 2 CT; others count as CT).
    pub fn team(&self, teamnumber: i32) -> &TeamLoadout {
        &self.teams[if teamnumber == 1 { T } else { CT }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loadouts_survive_their_text_and_skip_junk() {
        let mut l = Loadout::default();
        l.teams[CT].knife = "knife_karambit".into();
        l.teams[CT].gloves = Some("sporty_gloves".into());
        l.teams[CT].skins.insert("weapon_knife_karambit".into(), Skin { paint: "aa_fade".into(), wear: 0.03, seed: 412 });
        l.teams[T].skins.insert("weapon_ak47".into(), Skin { paint: "cu_ak47_bloodsport".into(), wear: 0.5, seed: 0 });
        l.teams[T].stickers.entry("weapon_ak47".into()).or_default().insert(3, Sticker { kit: "dh_gologo1".into(), wear: 0.25, place: StickerPlace::default() });
        l.teams[T].keychains.insert("weapon_ak47".into(), "kc_missinglink_banana".into());
        l.teams[T].stat_trak.insert("weapon_ak47".into());
        l.teams[CT].name_tags.insert("weapon_knife_karambit".into(), "Not  a\u{2605} [t] skin".into());
        let text = l.to_text();
        assert_eq!(Loadout::parse(&text), l);
        let junk = Loadout::parse("agent x\n[ct]\nbogus line\nskin weapon_awp\nskin weapon_awp cu_awp_asimov 7 -1\nsticker weapon_awp 5 dh_bears\nsticker weapon_awp 1\nsticker weapon_awp 2 dh_bears 3\nkeychain weapon_awp\n");
        assert_eq!(junk.teams[T], Loadout::default().teams[T]);
        assert_eq!(junk.teams[CT].skins["weapon_awp"], Skin { paint: "cu_awp_asimov".into(), wear: 1.0, seed: 0 });
        assert_eq!(junk.teams[CT].stickers["weapon_awp"].len(), 1, "slot 5 and a slot without a sticker are skipped");
        assert_eq!(junk.teams[CT].stickers["weapon_awp"][&2], Sticker { kit: "dh_bears".into(), wear: 1.0, place: StickerPlace::default() });
        assert!(junk.teams[CT].keychains.is_empty());
        let tags = Loadout::parse("[t]\nstattrak\nnametag weapon_awp\nnametag weapon_awp   \nnametag weapon_ak47 0123456789 0123456789 cut\nnametag weapon_m249 [ct]\n");
        assert!(tags.teams[T].stat_trak.is_empty());
        assert_eq!(tags.teams[T].name_tags.iter().map(|(i, t)| (i.as_str(), t.as_str())).collect::<Vec<_>>(), [("weapon_ak47", "0123456789 012345678"), ("weapon_m249", "[ct]")]);
        assert_eq!(junk.team(1).agent, DEFAULT_AGENTS[T]);
        assert_eq!(junk.team(0).agent, DEFAULT_AGENTS[CT]);
    }

    #[test]
    fn a_sticker_s_place_ends_its_line_and_old_lines_leave_it_where_the_slot_has_it() {
        let of = |line: &str| Loadout::parse(&format!("[t]\n{line}\n")).teams[T].stickers["weapon_ak47"][&1].clone();
        let old = "sticker weapon_ak47 1 dh_bears 0.25";
        let mut l = Loadout::parse(&format!("[t]\n{old}\n"));
        assert_eq!(of(old).place, StickerPlace::default());
        assert!(l.to_text().lines().any(|line| line == old), "unmoved, the line of old");
        let place = StickerPlace { x: 0.0125, y: -0.004, rotation: -33.5 };
        if let Some(s) = l.teams[T].stickers.get_mut("weapon_ak47").and_then(|m| m.get_mut(&1)) {
            s.place = place;
        }
        let text = l.to_text();
        assert!(text.lines().any(|line| line == format!("{old} 0.0125 -0.004 -33.5")), "{text}");
        assert_eq!(Loadout::parse(&text), l);
        for junk in ["0.1", "0.1 0.2", "0.1 NaN 3", "a b c"] {
            assert_eq!(of(&format!("{old} {junk}")), Sticker { kit: "dh_bears".into(), wear: 0.25, place: StickerPlace::default() }, "{junk}");
        }
        assert_eq!(of(&format!("{old} 7 -7 900")).place, StickerPlace { x: 1.0, y: -1.0, rotation: 180.0 });
    }

    #[test]
    fn a_moved_sticker_is_the_same_thing_and_another_one_is_not() {
        let team = |stickers: &str| Loadout::parse(&format!("[t]\nskin weapon_ak47 aa_fade 0 0\n{stickers}")).teams[T].clone();
        let worn = team("sticker weapon_ak47 1 dh_bears 0\n");
        assert!(worn.same_things(&team("sticker weapon_ak47 1 dh_bears 0.5 0.1 0 90\n")));
        assert!(!worn.same_things(&team("sticker weapon_ak47 2 dh_bears 0\n")), "in another slot");
        assert!(!worn.same_things(&team("sticker weapon_ak47 1 dh_gologo1 0\n")) && !worn.same_things(&team("")));
        assert!(!worn.same_things(&team("sticker weapon_ak47 1 dh_bears 0\nstattrak weapon_ak47\n")));
    }
}
