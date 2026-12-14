//! CS2's team select menu (`CSGOTeamSelectMenu`, `teamselectmenu.vxml`) as its script
//! (`teamselectmenu.vts`) fills it: each team's button with its players (the `Teammate`
//! snippet: the avatar, `avatar.vxml`'s `AvatarParty`, Steam's or else the agent's portrait,
//! and the name; a bot's dark) and their count (`#team_select_bot_player_count`), brightened
//! when hovered; the spectate, random and cancel buttons (cancel only once on a team); a failed
//! join's reason for five seconds (`_ShowError`); the black wash it shows under, fading after
//! half a second (`_ShowPanel`).
//! The world shows behind it, as out of the panel's fallback mode (the map's screenshot is that
//! mode's). The server's forced pick (`#AutojoinTimer`) has no GoldSrc counterpart.

use crate::avatar::SteamAvatar;
use crate::controllers::Team;
use crate::econ::Econ;
use cs2_panorama::css::PanelState;
use cs2_panorama::tree::Tree;

/// The buttons' actions: join the Terrorists, the CTs, cancel, spectate, a random team.
pub const JOIN_T: u32 = 2000;
pub const JOIN_CT: u32 = 2001;
pub const CANCEL: u32 = 2002;
pub const SPECTATE: u32 = 2003;
pub const AUTO: u32 = 2004;

/// Seconds a failed join's reason shows (`_ShowError`).
pub const ERROR_SECONDS: f32 = 5.0;
/// Seconds the black wash covers the menu as it shows before fading (`_ShowPanel`).
pub const WASH_SECONDS: f32 = 0.5;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TeamSelect {
    pub visible: bool,
    /// The black wash covers it (its first [`WASH_SECONDS`]).
    pub wash: bool,
    /// The players of the Terrorists, then of the CTs.
    pub teams: [Vec<Teammate>; 2],
    /// `#TeamSelectCancel` shows: the player is on a team.
    pub cancel: bool,
    /// `#TeamSelectSpectate` shows.
    pub spectate: bool,
    /// A failed join's reason (a token, `#Cstrike_TitlesTXT_CTs_Full`) while it shows.
    pub error: Option<String>,
    /// The hovered button's action.
    pub hover: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Teammate {
    pub name: String,
    pub bot: bool,
    /// The agent chosen for the player (an item name), whose portrait is its avatar without a
    /// Steam one.
    pub agent: Option<String>,
    /// The player's Steam avatar, once Steam has it.
    pub avatar: Option<SteamAvatar>,
}

/// The menu's panels: the team buttons with their counts and lists, the bottom buttons, the
/// error and the wash.
pub struct TeamSelectView {
    econ: Econ,
    teams: [Option<TeamPanels>; 2],
    /// Cancel, spectate, random, with their actions.
    actions: Vec<(usize, u32)>,
    error: Option<usize>,
    error_label: Option<usize>,
    wash: Option<usize>,
}

struct TeamPanels {
    button: usize,
    count: Option<usize>,
    list: Option<usize>,
    rows: Vec<Row>,
}

struct Row {
    panel: usize,
    name: Option<usize>,
    avatar: Option<usize>,
}

impl TeamSelectView {
    /// The menu under `root` (the `CSGOTeamSelectMenu` panel) out of fallback mode, without the
    /// forced pick's timer; the avatars from `econ`. `None` when the layout lacks it.
    pub fn new(tree: &mut Tree, root: usize, econ: Econ) -> Option<TeamSelectView> {
        let buttons = ["BtnSelectTeam-TERRORIST", "BtnSelectTeam-CT"].map(|id| tree.find(root, id));
        if buttons.iter().all(Option::is_none) {
            return None;
        }
        if let Some(timer) = tree.find(root, "AutojoinTimer") {
            tree.set_hidden(timer, true);
        }
        // `_OnUISceneFrameBoundary` out of fallback mode.
        if let Some(fallback) = tree.find_class(root, "team-select-fallback") {
            tree.set_class(fallback, "team-select-fallback-hidden", true);
        }
        let teams = [0, 1].map(|k| {
            let button = buttons[k]?;
            Some(TeamPanels { button, count: tree.find(button, "PlayerBotCount"), list: tree.find(root, &format!("List-{k}")), rows: Vec::new() })
        });
        let actions = [("TeamSelectCancel", CANCEL), ("TeamSelectSpectate", SPECTATE), ("TeamSelectAuto", AUTO)].into_iter().filter_map(|(id, action)| tree.find(root, id).map(|b| (b, action))).collect();
        Some(TeamSelectView { econ, teams, actions, error: tree.find(root, "TeamJoinError"), error_label: tree.find(root, "TeamJoinErrorLabel"), wash: tree.find(root, "TeamSelectFade") })
    }

    /// `menu` into the panels under `root`; whether anything changed. `buttons` gets the
    /// clickable panels with their actions, the bottom bar's over the team buttons.
    pub fn apply(&mut self, tree: &mut Tree, root: usize, menu: &TeamSelect, localize: &dyn Fn(&str) -> Option<String>, buttons: &mut Vec<(usize, u32)>) -> bool {
        // `.team-select` is collapsed until the panel shows.
        let mut changed = tree.set_style(root, if menu.visible { "visibility: visible;" } else { "" });
        if !menu.visible {
            return changed;
        }
        if let Some(wash) = self.wash {
            // Shown at once, faded out over half a second.
            changed |= tree.set_style(wash, if menu.wash { "transition-duration: 0s;" } else { "transition-duration: 0.5s;" });
            changed |= tree.set_class(wash, "hidden", !menu.wash);
        }
        for &(b, action) in &self.actions {
            let shown = match action {
                CANCEL => menu.cancel,
                SPECTATE => menu.spectate,
                _ => true,
            };
            changed |= tree.set_hidden(b, !shown);
            changed |= tree.set_state(b, PanelState::Hover, menu.hover == Some(action));
            buttons.push((b, action));
        }
        if let Some(error) = self.error {
            changed |= tree.set_class(error, "hidden", menu.error.is_none());
            // The reason stays as it fades.
            if let (Some(label), Some(token)) = (self.error_label, &menu.error) {
                changed |= tree.set_text(label, token);
            }
        }
        let player = |n: usize, one: &str, many: &str| localize(if n == 1 { one } else { many }).unwrap_or_default();
        for (k, (team, action)) in self.teams.iter_mut().zip([JOIN_T, JOIN_CT]).enumerate() {
            let Some(team) = team else { continue };
            changed |= tree.set_state(team.button, PanelState::Hover, menu.hover == Some(action));
            buttons.push((team.button, action));
            let players = &menu.teams[k];
            if let Some(list) = team.list {
                while team.rows.len() < players.len() {
                    let Some(row) = new_row(tree, list) else { break };
                    team.rows.push(row);
                }
            }
            for (n, row) in team.rows.iter().enumerate() {
                let Some(p) = players.get(n) else {
                    changed |= tree.set_hidden(row.panel, true);
                    continue;
                };
                changed |= tree.set_hidden(row.panel, false);
                changed |= tree.set_class(row.panel, "bot", p.bot);
                if let Some(name) = row.name {
                    changed |= tree.set_literal(name, &p.name);
                }
                if let Some(avatar) = row.avatar {
                    let side = if k == 0 { Team::Terrorist } else { Team::Ct };
                    let steam = p.avatar.as_ref().map(SteamAvatar::path);
                    changed |= tree.set_src(avatar, steam.as_deref().or_else(|| self.econ.avatar(p.agent.as_deref(), Some(side))));
                }
            }
            // `_UpdateBotPlayerCount`.
            if let Some(count) = team.count {
                let bots = players.iter().filter(|p| p.bot).count();
                let humans = players.len() - bots;
                changed |= tree.set_panel_var(count, "botlabel", player(bots, "team_select_bot", "team_select_bots"));
                changed |= tree.set_panel_var(count, "playerlabel", player(humans, "team_select_player", "team_select_players"));
                changed |= tree.set_panel_var(count, "bots", bots.to_string());
                changed |= tree.set_panel_var(count, "players", humans.to_string());
                changed |= tree.set_text(count, "#team_select_bot_player_count");
            }
        }
        changed
    }
}

/// `_AddToPlayerList`'s panel under `list`: the `Teammate` snippet, an `AvatarParty` avatar
/// showing the portrait, the name after it.
fn new_row(tree: &mut Tree, list: usize) -> Option<Row> {
    let panel = tree.create(list, "Panel", Some("Teammate"), &[], "");
    if !tree.load_snippet(panel, "Teammate") {
        tree.set_hidden(panel, true);
        return None;
    }
    let name = tree.find(panel, "TeamSelectTeammateName");
    let holder = tree.create(panel, "Panel", Some("Avatar"), &[], "");
    let avatar = if tree.load_snippet(holder, "AvatarParty") {
        // `PopulateFromPlayerSlot`: the image fills the avatar's icon.
        tree.find(holder, "JsAvatarImage").map(|icon| tree.create(icon, "Image", None, &[], "width: 100%; height: 100%;"))
    } else {
        tree.set_hidden(holder, true);
        None
    };
    if let Some(name) = name {
        tree.reparent(name, panel, Some(holder));
    }
    Some(Row { panel, name, avatar })
}
