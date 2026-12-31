//! What a hit on a player sounds like, chosen as CS2's server chooses it (server.dll
//! `0x180a92760`, a death's `0x180abe870`): one they live on is `Player.Damage…`, the one that
//! kills them `Player.Death…` in its place, and killed by one to the head they do not cry out.
//! Each has a sound for who was hit, one for who dealt it (whatever is between them, a death from
//! any distance) and one for the others, which fades out within a thousand units.
//!
//! The original's server sends the hit's sound and then, in the same packet, the cry of who died
//! of it. Who killed whom it tells with that packet or a moment after it (`DeathMsg`, which waits
//! for the message before it to be acknowledged).

use cs2_audio::player::Source;

use crate::cues;

/// The cry of who died.
pub(crate) const CRY: &str = "Player.Death";
/// The news of a kill comes within this of its sound (0.22 s at the latest in the matches looked
/// at, more on a worse connection).
const NEWS: f64 = 1.0;
/// What a kill nobody sent the sound of is taken for: a hit to a helmet, or to the body.
const UNHEARD: [&str; 2] = ["Body", "HeadShotArmor"];

/// Who an event is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ear {
    Victim,
    Attacker,
    Onlooker,
}

impl Ear {
    const ALL: [Ear; 3] = [Ear::Victim, Ear::Attacker, Ear::Onlooker];
}

fn event(kind: &str, part: &str, ear: Ear) -> String {
    let ear = match ear {
        Ear::Victim => "Victim",
        Ear::Attacker => "AttackerFeedback",
        Ear::Onlooker => "Onlooker",
    };
    format!("Player.{kind}{part}.{ear}")
}

/// Every event a hit may be, to be loaded ahead.
pub(crate) fn events() -> impl Iterator<Item = String> {
    let parts = cues::HITS.iter().flat_map(|&(_, part)| ["Damage", "Death"].map(|kind| (kind, part)));
    parts.flat_map(|(kind, part)| Ear::ALL.map(|ear| event(kind, part, ear)))
}

/// A hit heard: where it struck ([`cues::HITS`]), on whom, and what the listener is to it.
#[derive(Debug, Clone, Copy)]
struct Hit {
    part: &'static str,
    at: Source,
    ear: Ear,
}

impl Hit {
    fn head(&self) -> bool {
        self.part.starts_with("HeadShot")
    }
}

/// A hit that killed, and when; whether the news of it came, and whether it is still to play.
#[derive(Debug)]
struct Death {
    hit: Hit,
    time: f64,
    told: bool,
    due: bool,
}

/// The hits of a frame, and the deaths of late.
#[derive(Debug, Default)]
pub(crate) struct Hits {
    hits: Vec<Hit>,
    deaths: Vec<Death>,
}

impl Hits {
    /// A hit, which waits for the end of the frame: it may turn out to have killed.
    pub(crate) fn hit(&mut self, part: &'static str, at: Source, ear: Ear) {
        self.hits.push(Hit { part, at, ear });
    }

    /// The cry of the player on `entity`, who died of the last hit on them: whether it is heard.
    pub(crate) fn cry(&mut self, entity: i32, now: f64) -> bool {
        let Some(last) = self.hits.iter().rposition(|hit| hit.at.entity == entity) else { return true };
        let hit = self.hits.remove(last);
        self.deaths.push(Death { hit, time: now, told: false, due: true });
        !hit.head()
    }

    /// The news that the listener killed the player at `victim`, with a hit to the `head` or not:
    /// one of the deaths of late, theirs to hear if it was taken for another's; or one whose
    /// sound never came.
    pub(crate) fn killed(&mut self, victim: Source, head: bool, now: f64) {
        let deaths = self.deaths.iter_mut().filter(|death| !death.told && (death.hit.head() || !head));
        let theirs = deaths.min_by_key(|death| (death.hit.ear != Ear::Attacker, death.hit.at.entity != victim.entity, death.hit.head() != head));
        let Some(death) = theirs else {
            let hit = Hit { part: UNHEARD[usize::from(head)], at: victim, ear: Ear::Attacker };
            self.deaths.push(Death { hit, time: now, told: true, due: true });
            return;
        };
        death.told = true;
        if death.hit.ear != Ear::Attacker {
            (death.hit.ear, death.due) = (Ear::Attacker, true);
        }
    }

    /// The events to start and where, the frame's packets gone through.
    pub(crate) fn take(&mut self, now: f64) -> Vec<(String, Source)> {
        let mut due: Vec<_> = self.hits.drain(..).map(|hit| (event("Damage", hit.part, hit.ear), hit.at)).collect();
        for death in self.deaths.iter_mut().filter(|death| death.due) {
            death.due = false;
            due.push((event("Death", death.hit.part, death.hit.ear), death.hit.at));
        }
        self.deaths.retain(|death| now - death.time < NEWS);
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(entity: i32) -> Source {
        Source { entity, origin: [0.0; 3], eye: false, feet: true }
    }

    /// The events due and the entities they play on.
    fn due(hits: &mut Hits, now: f64) -> Vec<(String, i32)> {
        hits.take(now).into_iter().map(|(event, at)| (event, at.entity)).collect()
    }

    fn told(event: &str, entity: i32) -> Vec<(String, i32)> {
        vec![(event.to_owned(), entity)]
    }

    #[test]
    fn a_hit_that_kills_sounds_as_the_death_and_one_to_the_head_takes_the_cry() {
        let mut hits = Hits::default();
        hits.hit("HeadShotArmor", on(5), Ear::Attacker);
        assert_eq!(due(&mut hits, 1.0), told("Player.DamageHeadShotArmor.AttackerFeedback", 5));
        // The next bullet, too soon after the first for the same event to sound again.
        hits.hit("HeadShotArmor", on(5), Ear::Attacker);
        assert!(!hits.cry(5, 1.09));
        assert_eq!(due(&mut hits, 1.09), told("Player.DeathHeadShotArmor.AttackerFeedback", 5));
        assert_eq!(due(&mut hits, 1.1), []);
        // To the body they cry, and another's hit in the packet is no death.
        hits.hit("Body", on(6), Ear::Onlooker);
        hits.hit("BodyArmor", on(7), Ear::Victim);
        assert!(hits.cry(6, 2.0));
        assert_eq!(due(&mut hits, 2.0), [told("Player.DamageBodyArmor.Victim", 7), told("Player.DeathBody.Onlooker", 6)].concat());
        // A fall's.
        assert!(hits.cry(8, 3.0));
        assert_eq!(due(&mut hits, 3.0), []);
    }

    #[test]
    fn the_news_of_a_kill_is_no_second_sound_unless_it_was_taken_for_anothers() {
        let mut hits = Hits::default();
        // Some servers hide the players' numbers: the sound is on another entity.
        hits.hit("HeadShot", on(100), Ear::Attacker);
        hits.cry(100, 1.0);
        hits.killed(on(1), true, 1.0);
        assert_eq!(due(&mut hits, 1.0), told("Player.DeathHeadShot.AttackerFeedback", 100));
        assert_eq!(due(&mut hits, 1.1), []);
        // Taken for another's, and told a moment later.
        hits.hit("HeadShotArmor", on(100), Ear::Onlooker);
        hits.cry(100, 2.0);
        assert_eq!(due(&mut hits, 2.0), told("Player.DeathHeadShotArmor.Onlooker", 100));
        hits.killed(on(1), true, 2.1);
        assert_eq!(due(&mut hits, 2.1), told("Player.DeathHeadShotArmor.AttackerFeedback", 100));
    }

    #[test]
    fn a_kill_the_server_sent_no_sound_of_is_heard() {
        let mut hits = Hits::default();
        // Somebody else died of a hit to the body, and one's own kill was too long ago.
        hits.hit("HeadShot", on(3), Ear::Attacker);
        hits.cry(3, 0.5);
        hits.hit("Body", on(4), Ear::Onlooker);
        hits.cry(4, 1.8);
        hits.take(1.8);
        hits.killed(on(9), true, 1.9);
        assert_eq!(due(&mut hits, 1.9), told("Player.DeathHeadShotArmor.AttackerFeedback", 9));
    }
}
