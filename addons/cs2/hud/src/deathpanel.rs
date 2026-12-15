//! CS2's death panel (`CSGOHudDeathPanel`, `huddeathpanel.vxml`): who killed the local player,
//! their avatar (Steam's, else their agent's portrait), health and what with, faded in with
//! `DeathPanel--FadeIn`, at the bottom of the screen where CS2 shows it (the game's code
//! places it) [INFERENCE: its height there]. The damage given and taken, flair, skill group,
//! domination marks, replay and screenshot parts are left out (the original has none of them).

use crate::avatar::SteamAvatar;
use crate::controllers::Team;
use crate::econ::Econ;
use cs2_panorama::tree::Tree;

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
    /// Its finish (a paint kit, `aa_fade`), whose name follows its own.
    pub finish: Option<String>,
    /// The killer's health, when the server tells it.
    pub health: Option<i32>,
    /// The local player killed themself.
    pub suicide: bool,
}

/// `killer` (`None` hides the panel) into the panel under `root`, the avatar from `econ`;
/// whether anything changed.
pub fn apply(tree: &mut Tree, root: usize, killer: Option<&Killer>, econ: &Econ, localize: &dyn Fn(&str) -> Option<String>) -> bool {
    let mut changed = false;
    for id in ["DeathPanelSS", "DeathCancel", "NavigationContainer", "DamageTaken", "DamageGiven", "MedalText", "PlayerAvatarSkillGroup", "AvatarFlair"] {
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
    if let Some(i) = tree.find(root, "Avatar") {
        let steam = k.avatar.as_ref().map(SteamAvatar::path);
        changed |= tree.set_src(i, steam.as_deref().or_else(|| econ.avatar(k.agent.as_deref(), Some(k.team))));
    }
    if let Some(i) = tree.find(root, "AvatarHealthBar") {
        changed |= tree.set_hidden(i, k.health.is_none());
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
            let weapon = if token.strip_prefix('#').and_then(localize).is_some() { econ.item_name(&token, k.finish.as_deref(), localize) } else { k.item.to_uppercase() };
            localize("DeathPanel_Killer1_Weapon").unwrap_or_default().replace("%s1", &weapon)
        };
        changed |= tree.set_literal(i, &text);
    }
    if let Some(i) = tree.find(root, "WeaponImage") {
        changed |= tree.set_src(i, Some(&format!("panorama/images/icons/equipment/{}.vsvg", k.item)));
    }
    changed
}
