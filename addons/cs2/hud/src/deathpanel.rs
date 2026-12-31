//! CS2's death panel (`CSGOHudDeathPanel`, `huddeathpanel.vxml`): who killed the local player,
//! their avatar (Steam's, else their agent's portrait), health and what with, and the damage
//! each did the other, faded in with `DeathPanel--FadeIn`, at the bottom of the screen where
//! CS2 shows it (the game's code places it) [INFERENCE: its height there]. The flair, skill
//! group, domination marks, replay and screenshot parts are left out (the original has none of
//! them).

use crate::avatar::SteamAvatar;
use crate::controllers::Team;
use crate::econ::{Dress, Econ};
use cs2_panorama::style::Color;
use cs2_panorama::tree::{Tree, tagged_runs};

#[derive(Debug, Clone, PartialEq)]
pub struct Killer {
    pub name: String,
    pub team: Team,
    /// The agent chosen (an item name), whose portrait is the avatar without a Steam one.
    pub agent: Option<String>,
    /// The killer's Steam avatar, once Steam has it.
    pub avatar: Option<SteamAvatar>,
    /// The CS2 item killed with (`ak47`; `world` for none).
    pub item: String,
    /// Its name token where `SFUI_WPNHUD_<item>` is not it (a knife's, `#SFUI_WPNHUD_KnifeKaram`).
    pub weapon: Option<String>,
    /// Its finish, counter and name tag, which its name tells.
    pub dress: Dress,
    /// The killer's health, when the server tells it.
    pub health: Option<i32>,
    /// The damage they did the local player, and the damage the local player did them.
    pub taken: Damage,
    pub given: Damage,
    /// The local player killed themself.
    pub suicide: bool,
}

/// The damage one did the other: in all, what of it took health, and in how many hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Damage {
    pub total: i32,
    pub health: i32,
    pub hits: u32,
}

/// A damage row (`DamageTaken`, `DamageGiven`) as client.dll's `0xe8b9b0` fills it: not there
/// without damage, its text's numbers, its bar what of 100 health the damage took.
fn damage_row(tree: &mut Tree, root: usize, row: &str, [total, hits]: [&str; 2], damage: Damage, localize: &dyn Fn(&str) -> Option<String>) -> bool {
    let Some(panel) = tree.find(root, row) else { return false };
    let mut changed = tree.set_class(panel, "DeathPanel__Damage--Hidden", damage.total <= 0);
    if damage.total <= 0 {
        return changed;
    }
    changed |= tree.set_var(total, damage.total.to_string());
    changed |= tree.set_var(hits, damage.hits.to_string());
    if let Some(bar) = tree.find(panel, &format!("Progress{row}")) {
        changed |= tree.set_class(bar, "ProgressBarVisible", damage.health > 0);
        changed |= tree.set_value(bar, damage.health as f32 / 100.0);
    }
    // The text's colours, which a label's own text loses.
    let label = tree.panels[panel].children.iter().copied().find(|&c| tree.panels[c].kind == "Label");
    if let (Some(label), Some(text)) = (label, localize(&format!("Panorama_DeathPanel_{row}:f"))) {
        let runs = tagged_runs(&tree.substitute(&text), Color::WHITE);
        changed |= tree.set_runs(label, runs);
    }
    changed
}

/// `killer` (`None` hides the panel) into the panel under `root`, the avatar from `econ`;
/// whether anything changed.
pub fn apply(tree: &mut Tree, root: usize, killer: Option<&Killer>, econ: &Econ, localize: &dyn Fn(&str) -> Option<String>) -> bool {
    let mut changed = false;
    for id in ["DeathPanelSS", "DeathCancel", "NavigationContainer", "MedalText", "PlayerAvatarSkillGroup", "AvatarFlair"] {
        if let Some(i) = tree.find(root, id) {
            changed |= tree.set_hidden(i, true);
        }
    }
    while let Some(i) = tree.find_class(root, "DeathPanel__DominationIcon").filter(|&i| !tree.panels[i].hidden) {
        changed |= tree.set_hidden(i, true);
    }
    let Some(panel) = tree.find(root, "DeathPanel") else { return changed };
    changed |= tree.set_style(panel, "vertical-align: bottom; margin-bottom: 140px;");
    changed |= tree.set_class(panel, "DeathPanel--FadeIn", killer.is_some());
    changed |= tree.set_hidden(panel, killer.is_none());
    let Some(k) = killer else { return changed };
    changed |= damage_row(tree, root, "DamageTaken", ["damage_taken", "hits_taken"], k.taken, localize);
    changed |= damage_row(tree, root, "DamageGiven", ["damage_given", "hits_given"], k.given, localize);
    if let Some(i) = tree.find(root, "Avatar") {
        let steam = k.avatar.as_ref().map(SteamAvatar::path);
        changed |= tree.set_src(i, steam.as_deref().or_else(|| econ.avatar(k.agent.as_deref(), Some(k.team))));
    }
    if let Some(i) = tree.find(root, "AvatarHealthBar") {
        // (Its style keeps it away: CS2's server does not tell a killer's health.)
        changed |= tree.set_style(i, if k.health.is_some() { "visibility: visible;" } else { "" });
        changed |= tree.set_value(i, k.health.unwrap_or(0) as f32 / 100.0);
    }
    if let Some(i) = tree.find_class(root, "DeathPanel__Name") {
        changed |= tree.set_literal(i, &k.name);
    }
    if let Some(i) = tree.find(root, "DescriptionText") {
        let text = if k.suicide {
            localize("DeathPanel_KilledSelf").unwrap_or_default()
        } else {
            let token = k.weapon.clone().unwrap_or_else(|| format!("#SFUI_WPNHUD_{}", k.item));
            let weapon = if token.strip_prefix('#').and_then(localize).is_some() { econ.item_name(&token, &k.dress, localize) } else { k.item.to_uppercase() };
            localize("DeathPanel_Killer1_Weapon").unwrap_or_default().replace("%s1", &weapon)
        };
        changed |= tree.set_literal(i, &text);
    }
    if let Some(i) = tree.find(root, "WeaponImage") {
        changed |= tree.set_src(i, Some(&format!("panorama/images/icons/equipment/{}.vsvg", k.item)));
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use cs2_panorama::layout::Node;

    #[test]
    fn a_damage_row_shows_what_was_done_and_goes_without_damage() {
        let node = |kind: &str, id: &str, children| Node { kind: kind.into(), attrs: vec![("id".into(), id.into())], children };
        let row = |name: &str| node("Panel", name, vec![node("ProgressBar", &format!("Progress{name}"), vec![]), node("Label", "", vec![])]);
        let mut tree = Tree::new(&node("CSGOHudDeathPanel", "", vec![node("Panel", "DeathPanel", vec![row("DamageTaken"), row("DamageGiven")])]), &[], Default::default());
        let localize = |token: &str| match token {
            "Panorama_DeathPanel_DamageTaken:f" => Some("<font color='#808080'>from them</font> {d:damage_taken} in {d:hits_taken} {hits_taken, plural, one{hit} other{hits}}".to_owned()),
            "Panorama_DeathPanel_DamageGiven:f" => Some("to them {d:damage_given} in {d:hits_given} {hits_given, plural, one{hit} other{hits}}".to_owned()),
            _ => None,
        };
        let damage = |total: i32, hits: u32| Damage { total, health: total.min(100), hits };
        let killer = |given: Damage| Killer {
            name: "Leet".into(),
            team: Team::Terrorist,
            agent: None,
            avatar: None,
            item: "ak47".into(),
            weapon: None,
            dress: Dress::default(),
            health: None,
            taken: damage(135, 2),
            given,
            suicide: false,
        };
        let econ = Econ::default();
        let shown = |tree: &Tree, row: &str| {
            let panel = tree.find(0, row).expect("row");
            if tree.panels[panel].classes.iter().any(|c| c == "DeathPanel__Damage--Hidden") {
                return None;
            }
            let bar = tree.find(panel, &format!("Progress{row}")).expect("bar");
            let text: String = tree.panels[tree.panels[panel].children[1]].runs.iter().flatten().map(|(t, _)| t.as_str()).collect();
            Some((text, tree.panels[bar].value))
        };
        assert!(apply(&mut tree, 0, Some(&killer(damage(84, 1))), &econ, &localize));
        assert_eq!(shown(&tree, "DamageTaken"), Some(("from them 135 in 2 hits".to_owned(), 1.0)));
        assert_eq!(shown(&tree, "DamageGiven"), Some(("to them 84 in 1 hit".to_owned(), 0.84)));
        assert!(!apply(&mut tree, 0, Some(&killer(damage(84, 1))), &econ, &localize), "nothing changed");
        assert!(apply(&mut tree, 0, Some(&killer(Damage::default())), &econ, &localize));
        assert_eq!(shown(&tree, "DamageGiven"), None);
    }
}
