//! CS2's team select menu with the CS2 layer, in place of the original's team menu (VGUI menu 2,
//! which the client skips through `HudEngine::replaces`): the teams' players as the client knows
//! them, the spectate button where the original's shows (`AllowSpec`, no team yet, the freeze
//! time or dead), cancel once on a team. Its buttons press the original's: `jointeam 1` and `2`
//! for the teams, `5` random, `6` spectate (with the spectator GUI); the current team's button
//! only closes it (`_SelectTeam`). CS2's keys (1 and 2 the teams, escape cancels once on a team)
//! and the original's (5 random, 6 spectate, enter or jump random) both work. A join the server
//! refuses (its `TextMsg`: `#Terrorists_Full`, …) shows CS2's text for it in the menu
//! (`#Cstrike_TitlesTXT_…`, as `TeamJoinFailed` shows it) for five seconds.

use std::time::Instant;

use cs_client::hud::{MenuAction, MenuInput, MsgReader};
use cs2_hud::teamselect::{AUTO, CANCEL, ERROR_SECONDS, JOIN_CT, JOIN_T, SPECTATE, TeamSelect, Teammate, WASH_SECONDS};
use cs2_panorama::Button;
use gs_console::keys::K_KP_ENTER;

/// The original's refusals of a join that CS2's `TeamJoinFailed` shows (as
/// `#Cstrike_TitlesTXT_<token>`).
const REFUSALS: [&str; 9] = ["Only_1_Team_Change", "All_Teams_Full", "Terrorists_Full", "CTs_Full", "Cannot_Be_Spectator", "Humans_Join_Team_T", "Humans_Join_Team_CT", "Too_Many_Terrorists", "Too_Many_CTs"];

/// What the menu shows and what its input does.
#[derive(Default)]
pub(crate) struct Cs2Team {
    /// When the menu showed (its wash's start); `None` while it is closed.
    shown: Option<Instant>,
    /// The last refusal (CS2's token) and when it came.
    refusal: Option<(String, Instant)>,
    /// The local player's team as last shown (1 Terrorist, 2 CT, else none).
    team: i32,
    /// The spectate button showed.
    spectate: bool,
    /// The clickable panels as last drawn.
    buttons: Vec<Button>,
}

/// What the menu shows besides its own state.
pub(crate) struct Context {
    /// The local player's team (1 Terrorist, 2 CT, else none).
    pub team: i32,
    /// The players of the Terrorists, then of the CTs.
    pub teams: [Vec<Teammate>; 2],
    pub spectate: bool,
    pub cursor: (i32, i32),
}

impl Cs2Team {
    /// A user message: a refused join's `TextMsg`.
    pub(crate) fn message(&mut self, name: &str, data: &[u8]) {
        if name != "TextMsg" {
            return;
        }
        let mut r = MsgReader::new(data);
        let _destination = r.byte();
        let token = r.string();
        if let Some(refusal) = token.strip_prefix('#').filter(|t| REFUSALS.contains(t)) {
            self.refusal = Some((format!("#Cstrike_TitlesTXT_{refusal}"), Instant::now()));
        }
    }

    /// The menu while it is `open`, drawn (from what `context` gives) unless `covered` (the
    /// scoreboard in its place, which does not show it anew).
    pub(crate) fn state(&mut self, open: bool, covered: bool, context: impl FnOnce() -> Context) -> TeamSelect {
        if !open {
            self.shown = None;
        }
        if !open || covered {
            return TeamSelect::default();
        }
        let cx = context();
        let now = Instant::now();
        let shown = *self.shown.get_or_insert(now);
        self.team = cx.team;
        self.spectate = cx.spectate;
        let error = self.refusal.as_ref().filter(|(_, at)| now.duration_since(*at).as_secs_f32() < ERROR_SECONDS).map(|(token, _)| token.clone());
        TeamSelect {
            visible: true,
            wash: now.duration_since(shown).as_secs_f32() < WASH_SECONDS,
            teams: cx.teams,
            cancel: matches!(cx.team, 1 | 2),
            spectate: cx.spectate,
            error,
            hover: self.buttons.iter().find(|b| b.contains(cx.cursor.0, cx.cursor.1)).map(|b| b.action),
        }
    }

    /// Where the clickable panels are now.
    pub(crate) fn set_buttons(&mut self, buttons: &[Button]) {
        self.buttons = buttons.iter().filter(|b| (JOIN_T..=AUTO).contains(&b.action)).copied().collect();
    }

    /// `input` on the menu: what it does.
    pub(crate) fn input(&self, input: &MenuInput) -> MenuAction {
        let action = match input {
            MenuInput::Click(x, y) => self.buttons.iter().find(|b| b.contains(*x, *y)).map(|b| b.action),
            MenuInput::Slot(n) => slot_action(*n),
            MenuInput::Key(key, binding) => {
                let binding = binding.to_ascii_lowercase();
                if binding == "cancelselect" {
                    Some(CANCEL)
                } else if *key == K_KP_ENTER || binding == "+jump" {
                    Some(AUTO)
                } else {
                    // The digits are its keys: their `slotN` binds, or the digits themselves.
                    match binding.strip_prefix("slot").and_then(|n| n.parse::<usize>().ok()).filter(|&n| n >= 1) {
                        Some(n) => slot_action(n - 1),
                        None if key.is_ascii_digit() => slot_action((usize::from(key - b'0') + 9) % 10),
                        None => None,
                    }
                }
            }
        };
        match action {
            // `_SelectTeam`: the current team's button only closes it.
            Some(JOIN_T) if self.team == 1 => MenuAction::Close,
            Some(JOIN_CT) if self.team == 2 => MenuAction::Close,
            Some(JOIN_T) => MenuAction::Press("jointeam 1".to_owned()),
            Some(JOIN_CT) => MenuAction::Press("jointeam 2".to_owned()),
            Some(AUTO) => MenuAction::Press("jointeam 5".to_owned()),
            Some(SPECTATE) if self.spectate => MenuAction::Press("jointeam 6".to_owned()),
            Some(CANCEL) if matches!(self.team, 1 | 2) => MenuAction::Close,
            _ => MenuAction::Stay,
        }
    }
}

/// Slot `n`'s (0-based) button: 1 and 2 the teams (CS2's `key_1`, `key_2`), 5 random and 6
/// spectate (the original's).
fn slot_action(n: usize) -> Option<u32> {
    match n {
        0 => Some(JOIN_T),
        1 => Some(JOIN_CT),
        4 => Some(AUTO),
        5 => Some(SPECTATE),
        _ => None,
    }
}
