//! What a change of the loadout shows on: of all that is loaded as the loadout wears it, only
//! what is drawn otherwise since is loaded again. Where the stickers are and how scraped is no
//! such change: they are moved on what is loaded.

use cs2_items::{Loadout, Skin, TeamLoadout, knife_model, loadout, weapons};

use crate::inspect::InspectItem;
use crate::loader::Want;

/// The loadout as it was and as it is.
pub(crate) struct Change<'a> {
    old: &'a Loadout,
    new: &'a Loadout,
    /// The teams whose loadout has the same things in both.
    same: [bool; 2],
    /// The schema's item of a CS2 model.
    item: &'a dyn Fn(&str) -> Option<String>,
}

impl<'a> Change<'a> {
    pub(crate) fn new(old: &'a Loadout, new: &'a Loadout, item: &'a dyn Fn(&str) -> Option<String>) -> Self {
        Self { old, new, same: [loadout::T, loadout::CT].map(|t| new.teams[t].same_things(&old.teams[t])), item }
    }

    /// Nothing is drawn otherwise.
    pub(crate) fn is_none(&self) -> bool {
        self.same == [true; 2]
    }

    /// Whether `want` is another thing now. Of what other players wear (from the third wearer
    /// on, [`crate::Layer::worn`]) the loadout has the agent alone.
    pub(crate) fn of(&self, want: &Want) -> bool {
        match want {
            Want::Agent(t) => self.agent(*t),
            Want::Arms(w) => self.agent(w % 2) || (*w < 2 && self.gloves(*w)),
            Want::ViewModel(w, key) => *w < 2 && self.gun(*w, key, true),
            // (No charm hangs from a gun in the world.)
            Want::World(w, key) => *w < 2 && self.gun(*w, key, false),
            Want::Hostage(_) | Want::Prop(_) | Want::Chicken(_) => false,
        }
    }

    /// Whether `item` of team `t`'s loadout is inspected as another thing now.
    pub(crate) fn of_inspected(&self, t: usize, item: &InspectItem) -> bool {
        match item {
            InspectItem::Gun(name) => self.thing(t, name, true),
            InspectItem::Knife => self.gun(t, weapons::KNIFE, true),
            InspectItem::Gloves => self.gloves(t),
        }
    }

    fn teams(&self, t: usize) -> (&TeamLoadout, &TeamLoadout) {
        (&self.old.teams[t], &self.new.teams[t])
    }

    fn agent(&self, t: usize) -> bool {
        let (old, new) = self.teams(t);
        old.agent != new.agent
    }

    fn gloves(&self, t: usize) -> bool {
        fn worn(team: &TeamLoadout) -> Option<(&str, Option<&Skin>)> {
            team.gloves.as_deref().map(|gloves| (gloves, team.skins.get(gloves)))
        }
        let (old, new) = self.teams(t);
        worn(old) != worn(new)
    }

    /// The gun engine view model `key` names, or team `t`'s knife.
    fn gun(&self, t: usize, key: &str, charm: bool) -> bool {
        // (Before the gun is looked up in the schema, which is long.)
        if self.same[t] {
            return false;
        }
        let (old, new) = self.teams(t);
        let item = if key == weapons::KNIFE {
            if old.knife != new.knife {
                return true;
            }
            (self.item)(&knife_model(&new.knife))
        } else {
            weapons::weapon(key).and_then(|w| (self.item)(w.model))
        };
        item.is_some_and(|item| self.thing(t, &item, charm))
    }

    /// What is on `item` of team `t`'s: its finish, its stickers, its counter, its name tag and
    /// (`charm`) its charm.
    fn thing(&self, t: usize, item: &str, charm: bool) -> bool {
        fn kits<'a>(team: &'a TeamLoadout, item: &str) -> impl Iterator<Item = (u8, &'a str)> {
            team.stickers.get(item).into_iter().flatten().map(|(slot, s)| (*slot, s.kit.as_str()))
        }
        let (old, new) = self.teams(t);
        old.skins.get(item) != new.skins.get(item)
            || !kits(old, item).eq(kits(new, item))
            || old.stat_trak.contains(item) != new.stat_trak.contains(item)
            || old.name_tags.get(item) != new.name_tags.get(item)
            || (charm && old.keychains.get(item) != new.keychains.get(item))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cs2_items::loadout::{CT, T};

    const AK: &str = "v_ak47.mdl";

    /// The wants another thing after the Terrorists' loadout, `worn` before, has `line` too: their
    /// agent, the arms, the AK, the knife and the pistol, and the CTs' knife.
    fn changed(worn: &str, line: &str) -> Vec<Want> {
        let of = |text: &str| Loadout::parse(&format!("[t]\n{text}\n"));
        let item = |model: &str| match model {
            "weapons/models/ak47/weapon_rif_ak47.vmdl" => Some("weapon_ak47".to_owned()),
            "weapons/models/glock18/weapon_pist_glock18.vmdl" => Some("weapon_glock".to_owned()),
            "weapons/models/knife/knife_default_t/weapon_knife_default_t.vmdl" => Some("weapon_knife_t".to_owned()),
            _ => None,
        };
        let (old, new) = (of(worn), of(&format!("{worn}\n{line}")));
        let change = Change::new(&old, &new, &item);
        all().into_iter().filter(|want| change.of(want)).collect()
    }

    fn all() -> Vec<Want> {
        let mut all = vec![Want::Agent(T), Want::Agent(CT), Want::Prop("shell.vmdl".to_owned())];
        all.extend((0..4).map(Want::Arms));
        for w in 0..4 {
            for key in [AK, "v_glock18.mdl", weapons::KNIFE] {
                all.extend([Want::ViewModel(w, key.to_owned()), Want::World(w, key)]);
            }
        }
        all
    }

    #[test]
    fn a_change_shows_on_what_wears_it_alone() {
        let gun = |key: &'static str| vec![Want::ViewModel(T, key.to_owned()), Want::World(T, key)];
        for line in ["skin weapon_ak47 aa_fade 0.1 3", "sticker weapon_ak47 1 dh_bears 0", "stattrak weapon_ak47", "nametag weapon_ak47 Old Faithful"] {
            assert_eq!(changed("", line), gun(AK), "{line}");
        }
        assert_eq!(changed("", "stattrak weapon_knife_t"), gun(weapons::KNIFE));
        assert_eq!(changed("skin weapon_ak47 aa_fade 0.1 3", "skin weapon_ak47 aa_fade 0.1 4"), gun(AK), "another seed");
        assert_eq!(changed("", "knife knife_karambit"), gun(weapons::KNIFE));
        assert_eq!(changed("", "keychain weapon_ak47 kc_missinglink_banana"), [Want::ViewModel(T, AK.to_owned())]);
        // The agent is the other players' of the team too; the gloves are the local player's.
        assert_eq!(changed("", "agent customplayer_tm_leet_varianta"), [Want::Agent(T), Want::Arms(T), Want::Arms(T + 2)]);
        assert_eq!(changed("", "gloves sporty_gloves"), [Want::Arms(T)]);
        assert_eq!(changed("gloves sporty_gloves", "skin sporty_gloves sporty_green 0.1 0"), [Want::Arms(T)]);
    }

    #[test]
    fn what_nothing_loaded_shows_is_no_change() {
        // A sticker moved and scraped, a finish of gloves and of a knife not worn.
        let worn = "sticker weapon_ak47 1 dh_bears 0";
        for line in ["sticker weapon_ak47 1 dh_bears 0.5 0.1 0 90", "skin sporty_gloves sporty_green 0.1 0", "skin weapon_knife_karambit aa_fade 0.1 0"] {
            assert!(changed(worn, line).is_empty(), "{line}");
        }
    }
}
