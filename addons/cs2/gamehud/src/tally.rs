//! What the CS2 layer keeps from the server's user messages ([`HudEngine::user_message`]): each
//! player's kills and headshot kills (`DeathMsg`), for the scoreboard's headshot share, and the
//! rounds' results (the round's end `TextMsg`), for its timeline.
//!
//! [`HudEngine::user_message`]: cs_client::hud::HudEngine::user_message

use cs_client::hud::MsgReader;
use cs2_hud::controllers::{Kill, Team};
use cs2_hud::scoreboard::{RoundEnd, RoundResult};

/// Player numbers 1 to 32.
const SLOTS: usize = 33;

#[derive(Debug, Clone)]
pub(crate) struct Match {
    /// Kills of another player and those of them with a headshot, by player number, since the
    /// level, the game or the player started.
    kills: [(u32, u32); SLOTS],
    /// The rounds played since the level or the game started.
    rounds: Vec<RoundResult>,
    /// The last round's living counts are still to be read.
    count_living: bool,
    /// The deaths the kill feed still shows, oldest first.
    deaths: Vec<Death>,
    /// The last round's winner and when it ended.
    ended: Option<(Option<Team>, std::time::Instant)>,
    /// Kills of another player this round, by player number (CS2's `m_iNumRoundKills`, the
    /// team counter's kill flags), and the round over till the next starts
    /// (`m_eRoundWinReason` set): both until the next `RoundTime`.
    round_kills: [u32; SLOTS],
    round_over: bool,
    /// The next death's number (kept when the scores start over).
    next_death: u64,
}

/// A `DeathMsg`: who killed whom (player numbers; 0 the world), with a headshot or not, with
/// what (`ak47`, `grenade`, `worldspawn`), and when it came.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Death {
    pub(crate) id: u64,
    pub(crate) killer: i32,
    pub(crate) victim: i32,
    pub(crate) headshot: bool,
    pub(crate) weapon: String,
    pub(crate) at: std::time::Instant,
}

impl Default for Match {
    fn default() -> Self {
        Match { kills: [(0, 0); SLOTS], rounds: Vec::new(), count_living: false, deaths: Vec::new(), ended: None, next_death: 0, round_kills: [0; SLOTS], round_over: false }
    }
}

/// What CS2's HUD keeps of the local player's life: the kills since the last spawn (CS2's kill
/// flags) and a bomb defused this round.
#[derive(Debug, Clone, Default)]
pub(crate) struct Life {
    pub(crate) kills: Vec<Kill>,
    pub(crate) bomb_defused: bool,
}

impl Life {
    /// A user message the server sent; `local` is the local player's number.
    pub(crate) fn message(&mut self, name: &str, data: &[u8], local: Option<usize>) {
        let mut r = MsgReader::new(data);
        match name {
            "DeathMsg" => {
                let (killer, victim, headshot) = (r.byte(), r.byte(), r.byte() != 0);
                let weapon = r.string();
                if killer > 0 && killer != victim && local == usize::try_from(killer).ok() {
                    self.kills.push(match () {
                        _ if headshot => Kill::Headshot,
                        _ if weapon == "knife" => Kill::Slash,
                        _ if weapon.contains("grenade") => Kill::Blast,
                        _ => Kill::Default,
                    });
                }
            }
            "ResetHUD" => *self = Life::default(),
            "RoundTime" => self.bomb_defused = false,
            "TextMsg" => {
                let _destination = r.byte();
                if r.string() == "#Bomb_Defused" {
                    self.bomb_defused = true;
                }
            }
            _ => {}
        }
    }
}

/// The round end the original announces (`TerminateRound`'s centre messages), as CS2 tells it:
/// the winner (none for a draw) and how.
pub(crate) fn round_end(token: &str) -> Option<(Option<Team>, RoundEnd)> {
    Some(match token {
        "#Terrorists_Win" | "#VIP_Assassinated" => (Some(Team::Terrorist), RoundEnd::Elimination),
        "#CTs_Win" | "#Escaping_Terrorists_Neutralized" => (Some(Team::Ct), RoundEnd::Elimination),
        "#Target_Bombed" => (Some(Team::Terrorist), RoundEnd::Bomb),
        "#Bomb_Defused" => (Some(Team::Ct), RoundEnd::Defuse),
        "#Target_Saved" | "#CTs_PreventEscape" | "#Terrorists_Not_Escaped" => (Some(Team::Ct), RoundEnd::Time),
        "#Hostages_Not_Rescued" | "#VIP_Not_Escaped" => (Some(Team::Terrorist), RoundEnd::Time),
        "#All_Hostages_Rescued" | "#VIP_Escaped" => (Some(Team::Ct), RoundEnd::Rescue),
        "#Terrorists_Escaped" => (Some(Team::Terrorist), RoundEnd::Rescue),
        "#Round_Draw" => (None, RoundEnd::Time),
        _ => return None,
    })
}

impl Match {
    /// The scores start over.
    fn reset(&mut self) {
        *self = Match { next_death: self.next_death, ..Match::default() };
    }

    /// A user message the server sent.
    pub(crate) fn message(&mut self, name: &str, data: &[u8]) {
        let mut r = MsgReader::new(data);
        match name {
            "DeathMsg" => {
                let (killer, victim, headshot) = (r.byte(), r.byte(), r.byte() != 0);
                if killer != victim
                    && let Some(k) = usize::try_from(killer).ok().filter(|&k| k > 0 && k < SLOTS)
                {
                    self.kills[k].0 += 1;
                    self.kills[k].1 += u32::from(headshot);
                    self.round_kills[k] += 1;
                }
                self.deaths.push(Death { id: self.next_death, killer, victim, headshot, weapon: r.string(), at: std::time::Instant::now() });
                self.next_death += 1;
            }
            // A new level: the scores start over.
            "InitHUD" => self.reset(),
            "TextMsg" => {
                let _destination = r.byte();
                let token = r.string();
                // A restarted game (`sv_restart`, the first players joining) resets the scores.
                if matches!(token.as_str(), "#Game_Commencing" | "#Game_will_restart_in") {
                    self.reset();
                } else if let Some((winner, end)) = round_end(&token) {
                    self.rounds.push(RoundResult { winner, end, alive: (0, 0) });
                    self.count_living = true;
                    self.ended = Some((winner, std::time::Instant::now()));
                    self.round_over = true;
                }
            }
            // A round starting (and its freeze time ending) sends the round's time.
            "RoundTime" => {
                self.round_kills = [0; SLOTS];
                self.round_over = false;
            }
            _ => {}
        }
    }

    /// The newest death of player `victim` the kill feed still holds.
    pub(crate) fn last_death_of(&self, victim: i32) -> Option<&Death> {
        self.deaths.iter().rev().find(|d| d.victim == victim)
    }

    /// The last round's winner (`None` a draw) and when it ended.
    pub(crate) fn ended(&self) -> Option<(Option<Team>, std::time::Instant)> {
        self.ended
    }

    /// The deaths the kill feed shows: those for which `shown` still holds, oldest first.
    pub(crate) fn deaths(&mut self, shown: impl Fn(&Death) -> bool) -> &[Death] {
        self.deaths.retain(shown);
        &self.deaths
    }

    /// Player `n`'s kills this round.
    pub(crate) fn round_kills(&self, n: usize) -> i32 {
        self.round_kills.get(n).map_or(0, |&k| k as i32)
    }

    /// The round ended and the next has not started.
    pub(crate) fn round_over(&self) -> bool {
        self.round_over
    }

    /// Fills the last round's living counts with `living` (CT, T) when it just ended.
    pub(crate) fn count_living(&mut self, living: impl FnOnce() -> (u8, u8)) {
        if std::mem::take(&mut self.count_living)
            && let Some(last) = self.rounds.last_mut()
        {
            last.alive = living();
        }
    }

    /// The rounds played.
    pub(crate) fn rounds(&self) -> &[RoundResult] {
        &self.rounds
    }

    /// Player `n`'s kills with a headshot, in percent of their kills (0 without any).
    pub(crate) fn headshots(&self, n: usize) -> i32 {
        match self.kills.get(n) {
            Some(&(kills, headshots)) if kills > 0 => (headshots * 100 / kills) as i32,
            _ => 0,
        }
    }

    /// Forgets player `n`'s kills: a player new to the slot, or one whose score was reset.
    pub(crate) fn forget(&mut self, n: usize) {
        if let Some(k) = self.kills.get_mut(n) {
            *k = (0, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn death(killer: u8, victim: u8, headshot: bool) -> Vec<u8> {
        let mut data = vec![killer, victim, u8::from(headshot)];
        data.extend_from_slice(b"ak47\0");
        data
    }

    #[test]
    fn headshot_share_counts_kills_of_others_until_the_game_restarts() {
        let mut m = Match::default();
        for (killer, victim, hs) in [(1, 2, true), (1, 3, false), (1, 4, false), (2, 2, true), (0, 1, true)] {
            m.message("DeathMsg", &death(killer, victim, hs));
        }
        assert_eq!(m.headshots(1), 33, "one of three, rounded down");
        assert_eq!(m.headshots(2), 0, "a suicide is no kill");
        m.message("TextMsg", b"\x04#Game_will_restart_in\0");
        assert_eq!(m.headshots(1), 0);
    }

    #[test]
    fn rounds_record_the_winner_how_and_the_living_at_the_end() {
        let mut m = Match::default();
        m.message("TextMsg", b"\x04#Target_Bombed\0");
        m.count_living(|| (1, 3));
        assert_eq!(m.rounds(), [RoundResult { winner: Some(Team::Terrorist), end: RoundEnd::Bomb, alive: (1, 3) }]);
        m.count_living(|| (5, 5));
        assert_eq!(m.rounds()[0].alive, (1, 3), "counted once, at the end");
        m.message("TextMsg", b"\x04#Round_Draw\0");
        m.message("TextMsg", b"\x04#Game_Commencing\0");
        assert!(m.rounds().is_empty());
    }
}
