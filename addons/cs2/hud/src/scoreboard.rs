//! CS2's scoreboard (`CSGOScoreboard`, `scoreboard.vxml`) as its script (`scoreboard.js`)
//! builds it for a team game played in rounds: the timeline template without halves
//! (`snippet_scoreboard-classic--with-timeline--no-half-times`, `_LoadScoreboardTemplate`; the
//! original's teams never swap sides), a row per player in its team's table (the competitive
//! row the script picks without a casual one, `_NewPlayerPanel`) with the stat cells' classes
//! and sets (`_InitStatCell`), the column labels (`_CreateLabelForStat`), the teams' names,
//! logos, scores and counts (`_UpdateTeamInfo`), the title and the local player's music kit
//! (`_UpdateMatchInfo`, the `musickit` stat), filled from the original's scoreboard.

use crate::avatar::SteamAvatar;
use crate::controllers::Team;
use crate::econ::Econ;
use cs2_panorama::Button;
use cs2_panorama::css::PanelState;
use cs2_panorama::tree::Tree;
use cs2_panorama::ui::TextTooltip;

/// The row snippet `_GetPlayerRowForGameMode` picks (its casual row is not in the layout).
const ROW: &str = "snippet_scoreboard-classic__row--comp";
const TEMPLATE: &str = "snippet_scoreboard-classic--with-timeline--no-half-times";
/// `_m_dataSetCurrent`: the stat set shown first.
const SET: &str = "0";
/// `dictPlayerStatusImage` (`gamerules_constants.js`): dead, the bomb, a defuse kit.
const DEAD_IMAGE: &str = "panorama/images/icons/ui/elimination.vsvg";
const BOMB_IMAGE: &str = "panorama/images/icons/ui/bomb_c4.vsvg";
const DEFUSER_IMAGE: &str = "panorama/images/icons/equipment/defuser.vsvg";
/// How the game's own bots' rows are marked.
const OURS_ROW: &str = "background-color: #52b4ff2e;";
const OURS_NAME: &str = "color: #7fd0ff;";
/// Click actions while the mouse is on the board: a row of a player who can be muted (`MUTE |
/// table << 8 | player`), and the tables the rows are seen in (`TABLE | table`; a scrolled one
/// cuts its rows).
const MUTE: u32 = 0x5400_0000;
const TABLE: u32 = 0x5410_0000;
/// What a click on a row does, in CS2's words (the player card's), by whether its player is
/// muted.
const MUTE_TEXT: [&str; 2] = ["#SFUI_PlayerDetails_Mute", "#SFUI_PlayerDetails_Unmute"];

/// The teams' logos without a clan's (client.dll's `/icons/ct_logo.svg`, `/icons/t_logo.svg`).
const TEAM_LOGOS: [(&str, &str); 2] = [("CT", "panorama/images/icons/ct_logo.vsvg"), ("TERRORIST", "panorama/images/icons/t_logo.vsvg")];

/// What the scoreboard shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scoreboard {
    /// The scoreboard key is held.
    pub visible: bool,
    pub players: Vec<ScorePlayer>,
    /// Scores and players (alive, total) of CT and T.
    pub ct: TeamScore,
    pub t: TeamScore,
    pub server: String,
    pub map: String,
    /// The time on the server since the level started (`s_gametime_time`, `M:SS`).
    pub game_time: String,
    pub timeline: Timeline,
    /// The music kit the local player chose (its name); none for the default one.
    pub music_kit: Option<String>,
    /// The cursor (layout units) while the mouse is on the scoreboard (CS2's
    /// `cl_scoreboard_mouse_enable_binding`, `+attack2`), and the wheel's notches turned (up
    /// positive) since it showed: the players' table under the cursor scrolls.
    pub mouse: Option<(f32, f32)>,
    pub wheel: i64,
    /// The player whose row the cursor is on ([`row_at`]).
    pub hover: Option<u8>,
}

/// Whether clickable panel `b` is the scoreboard's.
pub fn is_row(b: &Button) -> bool {
    (MUTE..TABLE + 3).contains(&b.action)
}

/// The player whose row is at `(x, y)` (screen pixels) among the clickable panels as last drawn:
/// one who can be muted, seen in their table.
pub fn row_at(buttons: &[Button], (x, y): (i32, i32)) -> Option<u8> {
    let under = |b: &&Button| b.contains(x, y);
    let table = buttons.iter().filter(under).find_map(|b| b.action.checked_sub(TABLE).filter(|&t| t < 3))?;
    buttons.iter().filter(under).find_map(|b| u8::try_from(b.action.checked_sub(MUTE | table << 8)?).ok())
}

/// The rounds of the match (`GetTimeDataJSO`, `GetScoreDataJSO().rounddata`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Timeline {
    /// The rounds the match is played over (`maxrounds_this_period`); none without a limit.
    pub max_rounds: u32,
    /// The wins that end it early (`num_wins_to_clinch`, `can_clinch`); 0 for none.
    pub wins_to_clinch: u32,
    /// The rounds played, the first first.
    pub rounds: Vec<RoundResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundResult {
    /// The winner; `None` for a draw.
    pub winner: Option<Team>,
    pub end: RoundEnd,
    /// The players alive at its end: CT, T.
    pub alive: (u8, u8),
}

/// How a round was won (`dictRoundResultImage`'s keys).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoundEnd {
    Elimination,
    Bomb,
    Defuse,
    Time,
    Rescue,
}

impl RoundEnd {
    /// `dictRoundResultImage` (`gamerules_constants.js`).
    fn image(self) -> &'static str {
        match self {
            RoundEnd::Elimination => "panorama/images/icons/ui/kill.vsvg",
            RoundEnd::Rescue => "panorama/images/icons/ui/rescue.vsvg",
            RoundEnd::Defuse => "panorama/images/icons/equipment/defuser.vsvg",
            RoundEnd::Time => "panorama/images/icons/ui/timer.vsvg",
            RoundEnd::Bomb => "panorama/images/icons/ui/bomb.vsvg",
        }
    }
}

/// `dictRoundResultImage['win']`: where a team can clinch the match.
const TROPHY_IMAGE: &str = "panorama/images/icons/ui/trophy.vsvg";

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TeamScore {
    pub score: i32,
    pub alive: i32,
    pub total: i32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScorePlayer {
    pub name: String,
    /// `None` for a spectator.
    pub team: Option<Team>,
    pub kills: i32,
    pub deaths: i32,
    pub ping: i32,
    pub bot: bool,
    pub status: Status,
    /// When the server gives it.
    pub money: Option<i32>,
    pub local: bool,
    /// One of the game's own bots (a plugin's): its row marked.
    pub ours: bool,
    /// The agent chosen for the player (an item name), whose portrait is its avatar without a
    /// Steam one.
    pub agent: Option<String>,
    /// The player's Steam avatar, once Steam has it.
    pub avatar: Option<SteamAvatar>,
    /// The share of the player's kills made with a headshot, in percent.
    pub headshots: Option<i32>,
    /// A player whose voice can be muted (not the local one, not a bot).
    pub voice: Option<Voice>,
}

/// The voice of a player: their number, and whether the local player muted it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Voice {
    pub player: u8,
    pub muted: bool,
}

/// The status cell's image (`GetGameStat('status')`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    None,
    Dead,
    Bomb,
    Defuser,
}

/// The scoreboard's panels: the players' tables and a pool of rows.
pub struct ScoreboardView {
    /// The board (`CSGOScoreboard`: `mouse-active` while the mouse is on it), the wheel's
    /// notches it has scrolled by.
    board: usize,
    wheeled: i64,
    tables: [Option<usize>; 3],
    rows: Vec<Row>,
    title: Option<usize>,
    /// The local player's music kit: its panel, image and name.
    music_kit: [Option<usize>; 3],
    econ: Econ,
    /// `id-sb-timeline__segments`, and the rounds made in it for the match's round count.
    segments: Option<usize>,
    rounds: Option<(u32, Vec<RoundPanels>)>,
    /// What a click on the row under the mouse does.
    tooltip: Option<TextTooltip>,
}

/// A round on the timeline (`m_elRounds`): its panel, the CT (top) and T (bottom) halves with
/// their result image and casualty pips, the tick and its label.
struct RoundPanels {
    panel: usize,
    halves: [(usize, Option<usize>, Vec<usize>); 2],
    tick: Option<usize>,
    tick_label: Option<usize>,
}

/// A player's row and its stat cells (`m_oElStats`) with their label or image.
struct Row {
    panel: usize,
    /// `highlight-row`, which lights up under the mouse.
    highlight: usize,
    cells: Vec<Cell>,
}

struct Cell {
    stat: String,
    label: Option<usize>,
    image: Option<usize>,
}

impl ScoreboardView {
    /// Loads the template into a `CSGOScoreboard` panel under `root` (the HUD's
    /// `CSGOScoreboardContainer`) and creates the column labels; `None` when the layout lacks it.
    /// The avatars and the music kit are `econ`'s.
    pub fn new(tree: &mut Tree, root: usize, econ: Econ) -> Option<ScoreboardView> {
        // The container covers the screen; the board (`.sb-main`) centres itself in it.
        tree.set_style(root, "width: 100%; height: 100%;");
        let board = tree.create(root, "CSGOScoreboard", Some("ScoreboardPanel"), &[], "");
        if !tree.load_snippet(board, TEMPLATE) {
            return None;
        }
        let tables = ["players-table-CT", "players-table-TERRORIST", "players-table-Spectator"].map(|id| tree.find(board, id));
        // `_Initialize`: a row loaded aside makes the column labels.
        let temp = tree.create(board, "Panel", None, &[], "");
        tree.load_snippet(temp, ROW);
        tree.set_hidden(temp, true);
        create_labels(tree, board, temp);
        // `_UpdateSpectatorButtons`: the caster's buttons are for an HLTV cameraman only.
        if let Some(casters) = tree.find(board, "spec-button-group") {
            tree.set_hidden(casters, true);
        }
        // The board's buttons the mouse brings up (all voices off, other players' content off)
        // have nothing to do here.
        if let Some(buttons) = tree.find(board, "id-sb-meta__button-panel") {
            tree.set_hidden(buttons, true);
        }
        // `_UpdateTeamInfo`: the team's logo behind its panels (`sb-team-logo-background--CT`).
        for (team, logo) in TEAM_LOGOS {
            for panel in with_class(tree, board, &format!("sb-team-logo-background--{team}")) {
                tree.set_style(panel, &format!("background-image: url(\"{logo}\");"));
                tree.set_class(panel, "sb-team-logo-bg", true);
            }
        }
        tree.set_hidden(root, true);
        let title = tree.find(board, "id-sb-meta__labels__mode-map");
        let music_kit = ["id-sb-meta__musickit", "id-sb-meta__musickit-image", "id-sb-meta__musickit-name"].map(|id| tree.find(board, id));
        let segments = tree.find(board, "id-sb-timeline__segments");
        let tooltips = tree.create(root, "CSGOTooltipManager", None, &[], "width: 100%; height: 100%;");
        let tooltip = TextTooltip::new(tree, tooltips);
        Some(ScoreboardView { board, wheeled: 0, tables, rows: Vec::new(), title, music_kit, econ, segments, rounds: None, tooltip })
    }

    /// `board` into the panels under `root`, with text from `localize`; whether anything
    /// changed. While the mouse is on it, its clickable rows go in `buttons` ([`row_at`]).
    pub fn apply(&mut self, tree: &mut Tree, root: usize, board: &Scoreboard, localize: &dyn Fn(&str) -> Option<String>, buttons: &mut Vec<(usize, u32)>) -> bool {
        let mut changed = tree.set_hidden(root, !board.visible);
        if !board.visible {
            self.wheeled = 0;
            return changed;
        }
        // The mouse on it: the table under the cursor scrolls with the wheel.
        changed |= tree.set_class(self.board, "mouse-active", board.mouse.is_some());
        let notches = board.wheel - self.wheeled;
        self.wheeled = board.wheel;
        if let Some((x, y)) = board.mouse.filter(|_| notches != 0)
            && let Some(table) = self.tables.iter().flatten().copied().find(|&t| {
                let r = tree.panels[t].rect;
                !tree.panels[t].hidden && x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
            })
        {
            changed |= cs2_panorama::ui::scroll(tree, table, notches as f32);
        }
        // _UpdateTeamInfo / _UpdateTeams: a team without a clan is named as CS2 names it.
        for (name, team) in [("CT", &board.ct), ("TERRORIST", &board.t)] {
            changed |= tree.set_var(&format!("sb_team_score--{name}"), team.score.to_string());
            changed |= tree.set_var(&format!("sb_team_name--{name}"), localize(&format!("teamname_{name}")).unwrap_or_default());
            changed |= tree.set_var(&format!("{name}_alive"), team.alive.to_string());
            changed |= tree.set_var(&format!("{name}_total"), team.total.to_string());
        }
        // _UpdateMatchInfo: '{s:gamemode_name} | {s:map_name}' (CS2's name for a map it has),
        // the server, the game time.
        if let Some(title) = self.title {
            let mode = localize("SFUI_GameModeCasual").unwrap_or_default();
            let map = localize(&format!("SFUI_Map_{}", board.map)).unwrap_or_else(|| board.map.clone());
            changed |= tree.set_literal(title, &format!("{mode} | {map}"));
        }
        changed |= tree.set_var("server_name", board.server.as_str());
        changed |= tree.set_var("hltv_viewers", "");
        changed |= tree.set_var("s_gametime_time", board.game_time.as_str());
        changed |= self.apply_timeline(tree, &board.timeline);
        // The `musickit` stat of the local player (none for a bot): the kit chosen, else the
        // default one.
        let kit = self.econ.music_kit(board.music_kit.as_deref()).filter(|_| board.players.iter().any(|p| p.local && !p.bot));
        if let [Some(panel), image, name] = self.music_kit {
            changed |= tree.set_class(panel, "hidden", kit.is_none());
            if let Some((token, src)) = kit {
                if let Some(image) = image {
                    changed |= tree.set_src(image, Some(src));
                }
                if let Some(name) = name {
                    // (One kit's own token has no text in any language.)
                    let own = board.music_kit.as_ref().filter(|_| localize(token.trim_start_matches('#')).is_none());
                    changed |= match own {
                        Some(own) => tree.set_literal(name, own),
                        None => tree.set_text(name, token),
                    };
                }
            }
        }
        // Players by team, sorted as `sortOrder_default` sorts the original's numbers (kills
        // down, deaths up).
        let mut order: Vec<&ScorePlayer> = board.players.iter().collect();
        order.sort_by(|a, b| b.kills.cmp(&a.kills).then(a.deaths.cmp(&b.deaths)));
        while self.rows.len() < order.len() {
            let Some(row) = self.new_row(tree, root) else { break };
            self.rows.push(row);
        }
        if board.mouse.is_some() {
            buttons.extend(self.tables.iter().zip(TABLE..).filter_map(|(t, action)| Some(((*t)?, action))));
        }
        // Each table's rows in the players' order, after the unused ones it holds.
        let slot_of = |player: &ScorePlayer| match player.team {
            Some(Team::Ct) => 0,
            Some(Team::Terrorist) => 1,
            _ => 2,
        };
        for (slot, table) in self.tables.iter().enumerate() {
            if let Some(table) = *table {
                changed |= tree.place_last(table, self.rows.iter().zip(&order).filter(|(_, p)| slot_of(p) == slot).map(|(row, _)| row.panel));
            }
        }
        let mut hovered = None;
        for (k, row) in self.rows.iter().enumerate() {
            let Some(player) = order.get(k) else {
                changed |= tree.set_hidden(row.panel, true);
                continue;
            };
            let slot = slot_of(player);
            changed |= tree.set_hidden(row.panel, self.tables[slot].is_none());
            if self.tables[slot].is_none() {
                continue;
            }
            let steam = player.avatar.as_ref().map(SteamAvatar::path);
            let avatar = steam.as_deref().or_else(|| self.econ.avatar(player.agent.as_deref(), player.team));
            changed |= fill_row(tree, row, player, ["CT", "TERRORIST", "Spectator"][slot], localize, avatar);
            // A row a click mutes lights up under the mouse and says what the click does.
            let voice = player.voice.filter(|_| board.mouse.is_some());
            let hover = voice.filter(|v| board.hover == Some(v.player));
            changed |= tree.set_state(row.highlight, PanelState::Hover, hover.is_some());
            if let Some(v) = voice {
                buttons.push((row.highlight, MUTE | (slot as u32) << 8 | u32::from(v.player)));
            }
            if let Some(v) = hover {
                hovered = Some((row.highlight, MUTE_TEXT[usize::from(v.muted)]));
            }
        }
        if let Some(tooltip) = self.tooltip {
            changed |= tooltip.show(tree, hovered);
        }
        changed
    }

    /// `_UpdateScore_Classic`'s timeline: `_ResetTimeline` when the round count changes (one
    /// segment without halves, every fifth tick numbered; none past 30 rounds,
    /// `_SupportsTimeline`), then `_UpdateRound` for every round.
    fn apply_timeline(&mut self, tree: &mut Tree, t: &Timeline) -> bool {
        let Some(segments) = self.segments else { return false };
        let count = if t.max_rounds <= 30 { t.max_rounds } else { 0 };
        let mut changed = false;
        if self.rounds.as_ref().map(|(n, _)| *n) != Some(count) {
            changed = true;
            for child in tree.panels[segments].children.clone() {
                tree.set_hidden(child, true);
            }
            tree.set_class(segments, "sb-team-tint", true);
            let segment = tree.create(segments, "Panel", Some("id-sb-timeline__segment--no-halves"), &[], "");
            let mut rounds = Vec::new();
            if tree.load_snippet(segment, "snippet_scoreboard-classic__timeline__segment")
                && let Some(container) = tree.find(segment, "id-sb-timeline__round-container")
            {
                for rnd in 1..=count {
                    let panel = tree.create(container, "Panel", Some(&rnd.to_string()), &[], "");
                    tree.load_snippet(panel, "snippet_scoreboard-classic__timeline__segment__round");
                    let mut half = |id: &str| {
                        let h = tree.find(panel, id)?;
                        tree.load_snippet(h, "snippet_scoreboard-classic__timeline__segment__round__data");
                        let casualties = (1..=5).filter_map(|i| tree.find(h, &format!("casualty-{i}"))).collect();
                        Some((h, tree.find(h, "result"), casualties))
                    };
                    let (Some(top), Some(bot)) = (half("id-sb-timeline__segment__round--top"), half("id-sb-timeline__segment__round--bot")) else { continue };
                    let tick_label = tree.find(panel, "id-sb-timeline__segment__round__tick__label");
                    if let Some(label) = tick_label.filter(|_| rnd % 5 == 0) {
                        tree.set_literal(label, &rnd.to_string());
                    }
                    rounds.push(RoundPanels { panel, halves: [top, bot], tick: tree.find(panel, "id-sb-timeline__segment__round__tick"), tick_label });
                }
            }
            tree.set_var("sb_clinch", "");
            self.rounds = Some((count, rounds));
        }
        let Some((_, rounds)) = &self.rounds else { return changed };
        let played = t.rounds.len() as u32;
        // `m_topScore` / `m_botScore`: CT's and T's wins up to the round updated.
        let mut wins = [0u32; 2];
        for (k, r) in rounds.iter().enumerate() {
            let rnd = k as u32 + 1;
            if let Some(tick) = r.tick {
                changed |= tree.set_class(tick, "hilite", rnd <= played + 1);
            }
            let marks = [r.tick, r.tick_label];
            let Some(result) = t.rounds.get(k) else {
                // A round to come: where each team can clinch the match first.
                let clinch = |w: u32| (played + t.wins_to_clinch).saturating_sub(w);
                let (top, bot) = (clinch(wins[0]), clinch(wins[1]));
                let can = t.wins_to_clinch > 0;
                let shows = [can && rnd == top && top <= bot, can && rnd == bot && bot <= top];
                for (half, show) in r.halves.iter().zip(shows) {
                    if let Some(image) = half.1 {
                        changed |= tree.set_src(image, show.then_some(TROPHY_IMAGE));
                    }
                    for &c in &half.2 {
                        changed |= tree.set_class(c, "hidden", true);
                    }
                }
                changed |= tree.set_class(r.panel, "past-clinch", can && (rnd > top || rnd > bot));
                changed |= tree.set_class(r.panel, "clinch-round", shows[0] || shows[1]);
                for mark in marks.into_iter().flatten() {
                    changed |= tree.set_class(mark, "sb-team--CT", false);
                    changed |= tree.set_class(mark, "sb-team--TERRORIST", false);
                }
                continue;
            };
            changed |= tree.set_class(r.halves[0].0, "sb-team--CT", true);
            changed |= tree.set_class(r.halves[1].0, "sb-team--TERRORIST", true);
            let winner = match result.winner {
                Some(Team::Ct) => Some(0),
                Some(Team::Terrorist) => Some(1),
                _ => None,
            };
            if let Some(w) = winner {
                wins[w] += 1;
            }
            for (h, half) in r.halves.iter().enumerate() {
                if let Some(image) = half.1 {
                    changed |= tree.set_src(image, (winner == Some(h)).then(|| result.end.image()));
                    changed |= tree.set_class(image, "sb-timeline__segment__round--active", winner == Some(h));
                }
                // `_UpdateCasualties`: five pips, those past the living count dead.
                let living = if h == 0 { result.alive.0 } else { result.alive.1 };
                for (i, &c) in half.2.iter().enumerate() {
                    changed |= tree.set_class(c, "hidden", false);
                    changed |= tree.set_class(c, "dead-casualty", i + 1 > usize::from(living));
                }
            }
            for mark in marks.into_iter().flatten() {
                changed |= tree.set_class(mark, "sb-team--CT", winner == Some(0));
                changed |= tree.set_class(mark, "sb-team--TERRORIST", winner == Some(1));
            }
        }
        changed
    }

    /// `_NewPlayerPanel`: a row snippet loaded into a new panel, its stat cells set up.
    fn new_row(&self, tree: &mut Tree, root: usize) -> Option<Row> {
        let parent = self.tables.iter().flatten().next().copied().unwrap_or(root);
        let panel = tree.create(parent, "Panel", None, &[], "");
        if !tree.load_snippet(panel, ROW) {
            tree.set_hidden(panel, true);
            return None;
        }
        let mut cells = Vec::new();
        let mut idx = 0;
        for child in tree.panels[panel].children.clone() {
            init_cell(tree, panel, child, &mut idx, &mut cells);
        }
        // `PopulateFromPlayerSlot`: the avatar panel shows the player's portrait.
        for cell in cells.iter_mut().filter(|c| c.stat == "avatar") {
            cell.image = cell.image.map(|avatar| tree.create(avatar, "Image", None, &["AvatarImage"], ""));
        }
        // The honor icon shows a service level the original's players have none of.
        if let Some(honor) = tree.find(panel, "jsHonorIcon") {
            tree.set_hidden(honor, true);
        }
        let highlight = tree.find_class(panel, "highlight-row").unwrap_or(panel);
        Some(Row { panel, highlight, cells })
    }
}

/// `_InitStatCell`: a cell's children first, then the cell: `sb-row__cell sb-row__cell--<stat>`
/// (and `--dark` every other one), moved into its `data-set` panel (the sets' container placed
/// where the first set cell was; a set other than the current one hidden).
fn init_cell(tree: &mut Tree, row: usize, cell: usize, idx: &mut usize, out: &mut Vec<Cell>) {
    for child in tree.panels[cell].children.clone() {
        init_cell(tree, row, child, idx, out);
    }
    let Some(stat) = tree.attr(cell, "data-stat").filter(|s| !s.is_empty()).map(str::to_owned) else { return };
    out.push(Cell { label: tree.find(cell, "label").or_else(|| tree.find(cell, "name")), image: tree.find(cell, "image"), stat: stat.clone() });
    if let Some(set) = tree.attr(cell, "data-set").filter(|s| !s.is_empty()).map(str::to_owned)
        && let Some(parent) = tree.panels[cell].parent
    {
        let container = match tree.find(row, "id-sb-row__set-container") {
            Some(c) => c,
            None => {
                let c = tree.create(parent, "Panel", Some("id-sb-row__set-container"), &[], "");
                tree.reparent(c, parent, Some(cell));
                c
            }
        };
        let set_id = format!("id-sb-set-{set}");
        let set_panel = match tree.find(container, &set_id) {
            Some(s) => s,
            None => {
                let mut classes = vec!["sb-row__set", "no-hover"];
                if set != SET {
                    classes.push("hidden");
                }
                *idx = 0;
                tree.create(container, "Panel", Some(&set_id), &classes, "")
            }
        };
        tree.reparent(cell, set_panel, None);
    }
    if *idx % 2 == 1 {
        tree.set_class(cell, "sb-row__cell--dark", true);
    }
    *idx += 1;
    tree.set_class(cell, "sb-row__cell", true);
    tree.set_class(cell, &format!("sb-row__cell--{stat}"), true);
}

/// `_CreateLabelsForRow` / `_CreateLabelForStat`: a label button per stat of `row` (but those
/// with `no-label`) in the labels row, the set stats' in their label sets.
fn create_labels(tree: &mut Tree, root: usize, row: usize) {
    let Some(labels) = tree.find(root, "id-sb-players-table__labels-row__inner") else { return };
    let mut stats = Vec::new();
    let mut stack = vec![row];
    while let Some(i) = stack.pop() {
        if let Some(stat) = tree.attr(i, "data-stat").filter(|s| !s.is_empty()) {
            let set = tree.attr(i, "data-set").unwrap_or_default().to_owned();
            let hidden = tree.attr(i, "data-hidden") == Some("1");
            if tree.attr(i, "no-label") != Some("true") {
                stats.push((stat.to_owned(), set, hidden));
            }
        }
        stack.extend(tree.panels[i].children.iter().rev());
    }
    for (stat, set, hidden) in stats {
        let mut parent = labels;
        if !set.is_empty() {
            let container = match tree.find(labels, "id-sb-row__set-container") {
                Some(c) => c,
                None => {
                    let c = tree.create(labels, "Panel", Some("id-sb-row__set-container"), &[], "");
                    tree.load_snippet(c, "snippet_sb-label-set-container");
                    c
                }
            };
            let Some(sets) = tree.find(container, "id-sb-row__sets") else { continue };
            let set_id = format!("id-sb-labels-set-{set}");
            parent = match tree.find(sets, &set_id) {
                Some(s) => s,
                None => {
                    let mut classes = vec!["sb-row__set", "no-hover"];
                    if set != SET {
                        classes.push("hidden");
                    }
                    tree.create(sets, "Panel", Some(&set_id), &classes, "")
                }
            };
        }
        let id = format!("id-sb-{stat}");
        if tree.find(parent, &id).is_some() {
            continue;
        }
        let class = format!("sb-row__cell--{stat}");
        let button = tree.create(parent, "Button", Some(&id), &["sb-row__cell", &class, "sb-row__cell--label"], "");
        if stat == "ping" {
            let image = tree.create(button, "Image", Some(&format!("label-{id}")), &[], "");
            tree.set_src(image, Some("panorama/images/icons/ui/ping_4.vsvg"));
        } else {
            let label = tree.create(button, "Label", Some(&format!("label-{id}")), &[], "");
            let text = if hidden { String::new() } else { format!("#Scoreboard_{stat}") };
            tree.set_text(label, &text);
        }
    }
}

/// `_UpdatePlayer`'s stats into `row`: the team (`_ChangeTeams`), the status image, the ping or
/// the bot icon, the avatar (`avatar`: Steam's, else the agent's portrait), the name (a bot's
/// after CS2's `[BOT]` clan tag), money, kills, deaths and the headshot share; the match stats
/// the original does not keep show CS2's `-`.
fn fill_row(tree: &mut Tree, row: &Row, p: &ScorePlayer, team: &str, localize: &dyn Fn(&str) -> Option<String>, avatar: Option<&str>) -> bool {
    let mut changed = false;
    for other in ["CT", "TERRORIST", "Spectator"] {
        changed |= tree.set_class(row.panel, &format!("sb-team--{other}"), other == team);
    }
    changed |= tree.set_class(row.panel, "sb-row--localplayer", p.local);
    changed |= tree.set_class(row.panel, "sb-player-status-dead", p.status == Status::Dead);
    changed |= tree.set_class(row.panel, "bot", p.bot);
    // `m_isMuted`: CS2's mark over the avatar, the cells washed red.
    changed |= tree.set_class(row.panel, "muted", p.voice.is_some_and(|v| v.muted));
    // Ours: the row tinted, the name coloured [INFERENCE: CS2 marks no such players].
    changed |= tree.set_style(row.panel, if p.ours { OURS_ROW } else { "" });
    for cell in &row.cells {
        let text = match cell.stat.as_str() {
            "status" => {
                if let Some(image) = cell.image {
                    let src = match p.status {
                        Status::None => None,
                        Status::Dead => Some(DEAD_IMAGE),
                        Status::Bomb => Some(BOMB_IMAGE),
                        Status::Defuser => Some(DEFUSER_IMAGE),
                    };
                    changed |= tree.set_src(image, src);
                    changed |= tree.set_hidden(image, src.is_none());
                }
                continue;
            }
            "ping" => p.ping.to_string(),
            "avatar" => {
                if let Some(image) = cell.image {
                    changed |= tree.set_src(image, avatar);
                    // `SwitchClass('teamstyle', 'team--' + team)`: the team's backdrop.
                    if let Some(panel) = tree.panels[image].parent {
                        for other in ["CT", "TERRORIST", "Spectator"] {
                            changed |= tree.set_class(panel, &format!("team--{other}"), other == team);
                        }
                    }
                }
                continue;
            }
            "name" => {
                if let Some(label) = cell.label {
                    // The clan tag client.dll gives a bot (`#SFUI_scoreboard_lbl_bot`).
                    let name = match localize("SFUI_scoreboard_lbl_bot").filter(|_| p.bot) {
                        Some(tag) => format!("[{tag}] {}", p.name),
                        None => p.name.clone(),
                    };
                    changed |= tree.set_literal(label, &name);
                    changed |= tree.set_style(label, if p.ours { OURS_NAME } else { "" });
                }
                continue;
            }
            "money" => {
                if let Some(label) = cell.label {
                    changed |= tree.set_class(label, "hidden", p.money.is_none());
                    let format = localize("Scoreboard_money_val").unwrap_or_else(|| "${d:r:stat_d_money}".to_owned());
                    let money = p.money.unwrap_or(0).to_string();
                    changed |= tree.set_literal(label, &format.replace("{d:r:stat_d_money}", &money).replace("{d:stat_d_money}", &money));
                }
                continue;
            }
            "kills" => p.kills.to_string(),
            "deaths" => p.deaths.to_string(),
            "hsp" => p.headshots.map_or_else(|| "-".to_owned(), |h| h.to_string()),
            "assists" | "damage" | "adr" | "kdr" | "utilitydamage" | "enemiesflashed" => "-".to_owned(),
            _ => continue,
        };
        if let Some(label) = cell.label {
            changed |= tree.set_literal(label, &text);
        }
    }
    changed
}

/// The panels under `root` (itself included) with class `class`.
fn with_class(tree: &Tree, root: usize, class: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(i) = stack.pop() {
        if tree.panels[i].classes.iter().any(|c| c == class) {
            out.push(i);
        }
        stack.extend(tree.panels[i].children.iter().rev());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_scrolled_out_of_its_table_is_not_under_the_mouse() {
        let button = |y, h, action| Button { x: 0, y, w: 100, h, action };
        // The first table cuts its second row, which the layout puts over the second table's.
        let drawn = [button(0, 20, TABLE), button(20, 40, TABLE | 1), button(0, 20, MUTE | 7), button(20, 20, MUTE | 8), button(20, 20, MUTE | 1 << 8 | 9)];
        assert_eq!(row_at(&drawn, (5, 5)), Some(7));
        assert_eq!(row_at(&drawn, (5, 25)), Some(9), "the row seen there");
        assert_eq!(row_at(&drawn, (5, 45)), None, "no row in the table");
        assert_eq!(row_at(&drawn[2..], (5, 5)), None, "no table");
    }
}
