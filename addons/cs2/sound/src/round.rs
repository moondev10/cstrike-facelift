//! The round as the music and the planted bomb follow it: what the HUD shows and the server's
//! messages tell, turned into the moments CS2's client starts its music at (client.dll
//! `0x180c6c9c0`, `0x180ce19d0`, `0x180c5e550`, `0x180ca61d0`; [`cs2_audio::music`] plays it).

use std::time::{Duration, Instant};

/// The seconds left, of the round and of the bomb, at which their last stretch's cue starts.
const ROUND_LEFT: f32 = 10.0;
const BOMB_LEFT: f32 = 11.0;
/// The round's action music starts as the player moves faster than this (as one does not live, at
/// once), at the soonest this long after the round's start: the freeze time's flag may come after
/// the messages of it.
const MOVING: f32 = 10.0;
const SETTLED: f32 = 0.5;
/// A round's start shows in the freeze time and in the round's timer, within this of each other.
const SAME_START: f32 = 1.0;
/// What the HUD shows is compared with what it showed at most this long ago.
const LOOK: f32 = 1.0;
/// A game that starts restarts this long after `#Game_Commencing`, one the server restarts as
/// many seconds after `#Game_will_restart_in` as that says (cs.so's `m_fTeamCount`); a round's
/// timer sent more than [`EARLY`] before that is another's.
const COMMENCING: Duration = Duration::from_secs(3);
const EARLY: Duration = Duration::from_millis(500);

/// What the server told of the round.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct News {
    /// The bomb was planted, a round started: since the last look.
    planted: bool,
    started: bool,
    /// From when on the round's timer is a restarted game's.
    restart: Option<Instant>,
    /// The last round's winner (1 T, 2 CT, 0 a draw) and when it ended, and whether the next has
    /// not started since.
    pub ended: Option<(i32, Instant)>,
    pub over: bool,
}

impl News {
    /// User message `name` came `now`. `RestartRound` sends `ShowTimer` on a map with a bomb site,
    /// and nothing else does; elsewhere a restarted game (no round's end comes before it) shows in
    /// the round's timer its players get as they spawn, which also comes at the freeze time's end
    /// and to who joins.
    pub(crate) fn message(&mut self, name: &str, data: &[u8], now: Instant) {
        match name {
            "ShowTimer" => (self.started, self.restart) = (true, None),
            "RoundTime" if self.restart.is_some_and(|at| now >= at) => (self.started, self.restart) = (true, None),
            "TextMsg" => {
                // (Where it prints, then the text and what goes into it.)
                let mut texts = data.get(1..).unwrap_or_default().split(|&b| b == 0);
                let wait = match texts.next() {
                    Some(b"#Bomb_Planted") => {
                        self.planted = true;
                        return;
                    }
                    Some(b"#Game_Commencing") => Some(COMMENCING),
                    Some(b"#Game_will_restart_in") => texts.next().and_then(|n| std::str::from_utf8(n).ok()?.trim().parse::<u8>().ok()).map(|n| Duration::from_secs(n.into())),
                    _ => return,
                };
                self.restart = wait.map(|w| now + w.saturating_sub(EARLY));
            }
            _ => {}
        }
    }

    /// What is told, the moments since the last look only once.
    pub(crate) fn take(&mut self) -> News {
        let news = *self;
        (self.planted, self.started) = (false, false);
        news
    }
}

/// What the HUD shows of the round.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Seen {
    /// The team whose wins are the player's own (1 T, 2 CT, 0 none): theirs, or that of the
    /// player they watch.
    pub side: i32,
    /// The local player lives; is dead (neither: no team yet, a spectator).
    pub alive: bool,
    pub dead: bool,
    /// The freeze time.
    pub freeze: bool,
    /// The seconds left on the round's timer, while it shows.
    pub left: Option<f32>,
    /// How fast the local player goes.
    pub speed: f32,
}

/// The round so far.
#[derive(Debug, Default)]
pub(crate) struct Round {
    /// As last seen, and the seconds since; none before the first look at a level.
    seen: Option<Seen>,
    unseen: f32,
    /// As last told: the round's end, and that no other has started since.
    ended: Option<(i32, Instant)>,
    over: bool,
    /// The cue the music is at, and the seconds since the round started.
    at: Option<&'static str>,
    age: f32,
    /// The seconds since the bomb was planted.
    pub(crate) planted: Option<f32>,
    /// The round's last stretch was told, and the bomb's.
    warned: bool,
    bomb_warned: bool,
    /// A round started at the last look: a planted bomb is gone.
    pub(crate) began: bool,
}

impl Round {
    /// `dt` seconds on: what the server told, what the HUD shows now if it is drawn, the bomb's
    /// timer when the server told it; the cue CS2 starts now.
    pub(crate) fn update(&mut self, dt: f32, news: News, seen: Option<Seen>, timer: Option<f32>) -> Option<&'static str> {
        self.began = false;
        self.age += dt;
        self.unseen += dt;
        self.planted = if news.planted { Some(0.0) } else { self.planted.map(|p| p + dt) };
        let was_over = std::mem::replace(&mut self.over, news.over);
        let was_ended = std::mem::replace(&mut self.ended, news.ended);
        // The first look at a level: whatever goes on there, it started before.
        let Some(was) = self.seen else {
            (self.seen, self.unseen) = (seen, 0.0);
            return None;
        };
        // What the HUD shows after a while undrawn (the pause menu open) did not happen now.
        let looks = seen.is_some();
        let follows = looks && self.unseen <= LOOK;
        let seen = seen.unwrap_or(was);
        if looks {
            (self.seen, self.unseen) = (Some(seen), 0.0);
        }
        let mut cue = None;
        // (A round over without its end told any more: the scores were reset, not a new round.)
        let starts = news.started || (was_over && !news.over && news.ended.is_some()) || (follows && seen.freeze && !was.freeze);
        if starts && (self.at != Some("StartRound") || self.age > SAME_START) {
            *self = Round { seen: self.seen, unseen: self.unseen, ended: news.ended, over: news.over, began: true, ..Round::default() };
            cue = Some("StartRound");
        }
        if self.at == Some("StartRound") && looks && !seen.freeze && self.age > SETTLED && (!seen.alive || seen.speed > MOVING) {
            cue = Some("StartAction");
        }
        // Once a round: the timer runs by the server's clock, which goes back at times.
        if follows
            && !self.over
            && !seen.freeze
            && self.planted.is_none()
            && was.left.is_some_and(|l| l > ROUND_LEFT)
            && seen.left.is_some_and(|l| l > 0.0 && l <= ROUND_LEFT)
            && !std::mem::replace(&mut self.warned, true)
        {
            cue = Some("TenSecCount");
        }
        if news.planted && !self.over {
            self.bomb_warned = false;
            cue = Some("BombPlanted");
        }
        if let (Some(since), Some(timer)) = (self.planted, timer)
            && (0.0..=BOMB_LEFT).contains(&(timer - since))
            && !self.over
            && !std::mem::replace(&mut self.bomb_warned, true)
        {
            cue = Some("BombTenSecCount");
        }
        // The death camera's plays over the state the music is at, which goes on.
        let died = follows && was.alive && seen.dead;
        self.at = cue.or(self.at);
        if died {
            cue = Some("DeathCam");
        }
        if let Some((winner, _)) = news.ended.filter(|_| news.over && news.ended != was_ended) {
            cue = Some(if winner != 0 && winner == seen.side { "WonRound" } else { "LostRound" });
            self.at = cue;
        }
        cue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game looked at every tenth of a second: the cues with when they came.
    struct Game {
        round: Round,
        news: News,
        seen: Seen,
        /// The pause menu is open: the HUD is not drawn.
        menu: bool,
        time: f32,
        cues: Vec<(&'static str, f32)>,
    }

    impl Game {
        fn new(seen: Seen) -> Game {
            Game { round: Round::default(), news: News::default(), seen, menu: false, time: 0.0, cues: Vec::new() }
        }

        fn step(&mut self) {
            self.time += 0.1;
            self.seen.left = self.seen.left.map(|l| l - 0.1);
            if let Some(cue) = self.round.update(0.1, self.news.take(), (!self.menu).then_some(self.seen), Some(35.0)) {
                self.cues.push((cue, (self.time * 10.0).round() / 10.0));
            }
        }

        /// The server sends `name`, `at` seconds into the test's game.
        fn told(&mut self, start: Instant, at: f32, name: &str, data: &[u8]) {
            self.news.message(name, data, start + Duration::from_secs_f32(at));
        }

        fn plant(&mut self) {
            self.news.planted = true;
            self.step();
        }

        /// The round ends, `winner`'s; the next starts.
        fn end(&mut self, winner: i32) {
            (self.news.ended, self.news.over) = (Some((winner, Instant::now())), true);
        }

        fn run(&mut self, seconds: f32) {
            for _ in 0..(seconds * 10.0).round() as i32 {
                self.step();
            }
        }

        fn named(&self) -> Vec<&'static str> {
            self.cues.iter().map(|(c, _)| *c).collect()
        }
    }

    const ALIVE: Seen = Seen { side: 2, alive: true, dead: false, freeze: false, left: Some(60.0), speed: 0.0 };

    #[test]
    fn a_round_from_its_freeze_time_to_its_end() {
        let mut g = Game::new(ALIVE);
        g.run(1.0);
        // The freeze time: its timer counts through ten seconds, which warns of nothing.
        (g.seen.freeze, g.seen.left) = (true, Some(15.0));
        g.run(14.0);
        assert_eq!(g.cues, [("StartRound", 1.1)]);
        // Live, but the player stands till they run.
        (g.seen.freeze, g.seen.left) = (false, Some(60.0));
        g.run(3.0);
        assert_eq!(g.cues.len(), 1);
        g.seen.speed = 250.0;
        g.run(2.0);
        assert_eq!(g.cues[1], ("StartAction", 18.1));
        // The bomb: its timer takes the round's place, its last stretch comes eleven seconds
        // before its end.
        g.plant();
        g.seen.left = None;
        g.run(30.0);
        assert_eq!(g.named()[2..], ["BombPlanted", "BombTenSecCount"]);
        assert!((g.cues[3].1 - g.cues[2].1 - 24.0).abs() < 0.15, "{:?}", g.cues);
        // Defused: won, and nothing warns after the end.
        g.end(2);
        g.run(5.0);
        assert_eq!(g.named()[4..], ["WonRound"]);
        // The next round, its freeze time seen a look before its timer.
        g.seen.freeze = true;
        g.run(0.1);
        g.news.over = false;
        g.run(2.0);
        assert_eq!(g.named()[5..], ["StartRound"], "once");
        assert!(g.round.planted.is_none());
    }

    #[test]
    fn the_last_ten_seconds_a_death_and_a_loss() {
        let mut g = Game::new(ALIVE);
        g.seen.left = Some(12.05);
        g.run(5.0);
        assert_eq!(g.cues, [("TenSecCount", 2.1)]);
        (g.seen.alive, g.seen.dead) = (false, true);
        g.run(1.0);
        g.end(1);
        g.run(5.0);
        assert_eq!(g.named(), ["TenSecCount", "DeathCam", "LostRound"]);
        // Without a freeze time the next round shows in its timer alone; the action music comes
        // to one who only watches at once.
        (g.news.over, g.seen.left, g.seen.dead) = (false, Some(60.0), false);
        g.run(1.0);
        assert_eq!(g.named()[3..], ["StartRound", "StartAction"]);
    }

    #[test]
    fn joining_and_leaving_in_the_middle_starts_nothing() {
        // The first look finds a round's last seconds and an older round's end: nothing of what
        // came before is told.
        let mut g = Game::new(Seen { left: Some(6.0), dead: true, alive: false, ..ALIVE });
        g.news.ended = Some((1, Instant::now()));
        g.run(4.0);
        assert!(g.cues.is_empty(), "{:?}", g.cues);
        // The server gone with a bomb ticking: nothing goes on.
        g.plant();
        assert_eq!(g.named(), ["BombPlanted"]);
        (g.round, g.news, g.menu) = (Round::default(), News::default(), true);
        g.run(40.0);
        assert_eq!(g.named(), ["BombPlanted"]);
        g.menu = false;
        // The next level, in its freeze time.
        g.seen = Seen { freeze: true, ..ALIVE };
        g.run(5.0);
        assert_eq!(g.named(), ["BombPlanted"]);
    }

    #[test]
    fn the_pause_menu_open_over_a_rounds_end_and_the_next_ones_start() {
        let mut g = Game::new(ALIVE);
        g.run(1.0);
        g.menu = true;
        g.end(2);
        g.run(5.0);
        assert_eq!(g.named(), ["WonRound"], "as it ends, menu or not");
        // The next round starts and its freeze time goes by under the menu.
        (g.news.over, g.seen.left) = (false, Some(100.0));
        g.run(20.0);
        assert_eq!(g.named()[1..], ["StartRound"]);
        // Closed in the middle of it: no old news, and the round's own cues go on.
        g.menu = false;
        g.run(1.0);
        assert_eq!(g.cues.len(), 2, "{:?}", g.cues);
        g.plant();
        g.run(1.0);
        assert_eq!(g.named()[2..], ["BombPlanted"]);
        assert!(g.round.planted.is_some());
        // Open as the round's last ten seconds begin and the player dies, closed in the next
        // freeze time: nothing of it is told late.
        let mut g = Game::new(Seen { left: Some(15.0), ..ALIVE });
        g.run(1.0);
        g.menu = true;
        g.run(8.0);
        (g.menu, g.seen.freeze, g.seen.dead, g.seen.alive) = (false, true, true, false);
        g.run(2.0);
        assert!(g.cues.is_empty(), "{:?}", g.cues);
    }

    #[test]
    fn the_last_ten_seconds_are_told_once_a_round() {
        let mut g = Game::new(Seen { left: Some(10.15), ..ALIVE });
        g.run(0.3);
        assert_eq!(g.named(), ["TenSecCount"]);
        // The server's clock pulls the client's back over the mark.
        g.seen.left = g.seen.left.map(|l| l + 0.3);
        g.run(2.0);
        assert_eq!(g.named(), ["TenSecCount"]);
        // The next round's are its own.
        g.end(1);
        g.run(1.0);
        (g.news.over, g.seen.left) = (false, Some(12.0));
        g.run(4.0);
        assert_eq!(g.named()[1..], ["LostRound", "StartRound", "TenSecCount"]);
    }

    #[test]
    fn a_restarted_game_without_a_freeze_time() {
        let start = Instant::now();
        // A map with a bomb site, a bomb ticking.
        let mut g = Game::new(ALIVE);
        g.run(1.0);
        g.plant();
        g.told(start, 0.0, "TextMsg", b"\x04#Game_will_restart_in\x001\0SECOND\0");
        g.run(1.0);
        assert!(g.round.planted.is_some(), "not yet");
        g.told(start, 1.0, "ShowTimer", b"");
        g.told(start, 1.0, "RoundTime", &[60, 0]);
        g.step();
        assert!(g.round.began && g.round.planted.is_none());
        g.run(3.0);
        assert_eq!(g.named(), ["BombPlanted", "StartRound"], "once");
        // One without: the round's timer after the restart's time, not one before (a freeze time
        // ending), nor the next one.
        let mut g = Game::new(ALIVE);
        g.run(1.0);
        g.told(start, 0.0, "TextMsg", b"\x04#Game_will_restart_in\x0010\0SECONDS\0");
        g.told(start, 3.0, "RoundTime", &[60, 0]);
        g.run(9.0);
        assert!(g.cues.is_empty());
        g.told(start, 10.0, "RoundTime", &[60, 0]);
        g.run(5.0);
        g.told(start, 15.0, "RoundTime", &[55, 0]);
        g.run(5.0);
        assert_eq!(g.named(), ["StartRound"]);
        // Restarted between two rounds: the scores' reset is no start.
        let mut g = Game::new(ALIVE);
        g.run(1.0);
        g.end(1);
        g.run(2.0);
        (g.news.ended, g.news.over) = (None, false);
        g.run(2.0);
        assert_eq!(g.named(), ["LostRound"]);
    }
}
