//! What the player wears and carries, per team: the agent whose sleeves show, the knife, the
//! gloves, the skins, stickers and charms. Kept in a text file:
//!
//! ```text
//! [ct]
//! agent customplayer_ctm_st6_variante
//! knife knife_karambit
//! gloves studded_bloodhound_gloves
//! skin weapon_ak47 cu_ak47_bloodsport 0.01 0
//! sticker weapon_ak47 0 dh_gologo1 0.2
//! keychain weapon_ak47 kc_missinglink_banana
//! ```
//!
//! Items go by their schema names. An item's skin is its paint kit's name, the wear (the
//! float: 0 factory new … 1 battle-scarred) and the pattern seed; a sticker is the slot (0 …
//! [`STICKER_SLOTS`] − 1), the sticker kit's name and how scraped it is (0 new … 1 gone).
//! Unknown lines are skipped.

use std::collections::BTreeMap;

/// Team index of [`Loadout::teams`]: terrorists, counter-terrorists.
pub const T: usize = 0;
pub const CT: usize = 1;

#[derive(Debug, Clone, PartialEq)]
pub struct Skin {
    pub paint: String,
    pub wear: f32,
    pub seed: u32,
}

/// Sticker slots a gun has at most (`csgo_weapon`'s `g_tSticker0` … `g_tSticker4`).
pub const STICKER_SLOTS: u8 = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct Sticker {
    /// A sticker kit (`dh_gologo1`).
    pub kit: String,
    pub wear: f32,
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
                        t.stickers.entry(item.to_owned()).or_default().insert(slot, Sticker { kit: kit.to_owned(), wear: wear.unwrap_or(0.0f32).clamp(0.0, 1.0) });
                    }
                }
                (Some("keychain"), Some(item)) => {
                    if let Some(k) = words.next() {
                        t.keychains.insert(item.to_owned(), k.to_owned());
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
                    out.push_str(&format!("sticker {item} {slot} {} {}\n", s.kit, s.wear));
                }
            }
            for (item, k) in &t.keychains {
                out.push_str(&format!("keychain {item} {k}\n"));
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
        l.teams[T].stickers.entry("weapon_ak47".into()).or_default().insert(3, Sticker { kit: "dh_gologo1".into(), wear: 0.25 });
        l.teams[T].keychains.insert("weapon_ak47".into(), "kc_missinglink_banana".into());
        let text = l.to_text();
        assert_eq!(Loadout::parse(&text), l);
        let junk = Loadout::parse("agent x\n[ct]\nbogus line\nskin weapon_awp\nskin weapon_awp cu_awp_asimov 7 -1\nsticker weapon_awp 5 dh_bears\nsticker weapon_awp 1\nsticker weapon_awp 2 dh_bears 3\nkeychain weapon_awp\n");
        assert_eq!(junk.teams[T], Loadout::default().teams[T]);
        assert_eq!(junk.teams[CT].skins["weapon_awp"], Skin { paint: "cu_awp_asimov".into(), wear: 1.0, seed: 0 });
        assert_eq!(junk.teams[CT].stickers["weapon_awp"].len(), 1, "slot 5 and a slot without a sticker are skipped");
        assert_eq!(junk.teams[CT].stickers["weapon_awp"][&2], Sticker { kit: "dh_bears".into(), wear: 1.0 });
        assert!(junk.teams[CT].keychains.is_empty());
        assert_eq!(junk.team(1).agent, DEFAULT_AGENTS[T]);
        assert_eq!(junk.team(0).agent, DEFAULT_AGENTS[CT]);
    }
}
