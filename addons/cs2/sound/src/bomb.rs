//! The planted bomb's beep as CS2's client beeps it (`C_PlantedC4`'s think, client.dll
//! `sub_180CA61D0`): by itself, each beep the sooner after the last and heard from the further
//! off the less of the timer is left, a second sample on top of it in the last ten seconds, a
//! click a second before the end. The original's client only plays what the server sends it:
//! every 1.4 s one of five samples (`CGrenade::C4Think`: `c4_beep1` to `c4_beep5`, of one, two,
//! three, five and eight beeps), going over to the next as the timer runs. Here those tell that
//! the bomb still ticks and how far it is.

use cs2_audio::player::Source;

/// When the server goes over to each of its samples, in its first interval (a quarter of
/// `mp_c4timer` in whole seconds): each interval is nine tenths of the one before.
const STAGES: [f32; 5] = [0.0, 1.0, 1.9, 2.71, 3.439];
/// The server's first beep comes this long after the plant, the others at most this far apart
/// (1.4 s, seen to every 0.12 s).
const FIRST: f32 = 0.5;
const APART: f32 = 1.52;
/// None of the server's for this long (two of them lost in a row): the bomb is gone, or out of
/// hearing.
const GONE: f32 = 3.2;
/// `mp_c4timer`'s default, for a server that does not tell its own, and the range the server
/// holds it in.
const TIMER: f32 = 45.0;
const TIMERS: (f32, f32) = (10.0, 90.0);

/// The beep, what goes on top of it with at most this much left, and the click, this long before
/// the end, after which it beeps no more. CS2 has a second pair of beeps for bomb site B; the
/// original does not tell the site [INFERENCE: A's for both].
pub(crate) const BEEP: &str = "C4.PlantSound";
const LAST: (f32, &str) = (11.0, "C4.PlantSound_10sec");
const CLICK: (f32, &str) = (1.0, "C4.ExplodeTriggerTrip");
/// The bomb's events, to be loaded ahead.
pub(crate) const EVENTS: [&str; 3] = [BEEP, LAST.1, CLICK.1];

/// A bomb ticking.
pub(crate) struct Bomb {
    /// Where it beeps: the ground it lies on, which CS2's events have their own offset from.
    pub(crate) at: Source,
    /// The server's sample heard last, and the seconds since.
    stage: usize,
    silent: f32,
    /// The seconds since the plant, as far as the samples tell, and to the next beep.
    elapsed: f32,
    next: f32,
    clicked: bool,
}

/// What a bomb plays at once, heard as from this share of its distance.
pub(crate) struct Beep {
    pub(crate) events: &'static [&'static str],
    pub(crate) nearer: f32,
}

impl Bomb {
    /// The server's sample `stage` (0 to 4) played at `at`: the bomb ticking there goes on, or
    /// another one starts, its plant `planted` seconds ago when the server told of it.
    pub(crate) fn hear(bomb: &mut Option<Bomb>, stage: usize, at: Source, planted: Option<f32>) {
        match bomb {
            Some(b) if b.at.entity == at.entity && b.stage <= stage => {
                b.at = at;
                b.stage = stage;
                b.silent = 0.0;
            }
            _ => *bomb = Some(Bomb { at, stage, silent: 0.0, elapsed: planted.unwrap_or(FIRST), next: 0.0, clicked: false }),
        }
    }

    /// `dt` seconds on, the server's timer `timer` when it told it: what the bomb plays now, if
    /// anything.
    pub(crate) fn tick(&mut self, dt: f32, timer: Option<f32>) -> Option<Beep> {
        self.silent += dt;
        self.next -= dt;
        let length = timer.unwrap_or(TIMER).clamp(TIMERS.0, TIMERS.1);
        let interval = (length / 4.0).floor();
        // The sample heard last says between when and when it is: a bomb whose plant or timer is
        // not known comes right with the next one.
        let from = STAGES[self.stage] * interval;
        let to = STAGES.get(self.stage + 1).map_or(length, |s| s * interval + APART);
        self.elapsed = (self.elapsed + dt).clamp(from, to);
        let left = length - self.elapsed;
        // (By the server's own timer only: a guessed one would quiet the bomb too soon.)
        if timer.is_some() && left <= CLICK.0 {
            return (!std::mem::replace(&mut self.clicked, true)).then_some(Beep { events: &[CLICK.1], nearer: 1.0 });
        }
        if self.next > 0.0 {
            return None;
        }
        let share = (left / length).clamp(0.0, 1.0);
        self.next = (0.1 + 0.9 * share).max(0.15);
        Some(Beep { events: if left <= LAST.0 { &[BEEP, LAST.1] } else { &[BEEP] }, nearer: (0.2 + 0.8 * share).min(1.0) })
    }

    /// The server's beeps stopped: no bomb there any more.
    pub(crate) fn gone(&self) -> bool {
        self.silent > GONE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 0.01;

    fn at(entity: i32) -> Source {
        Source { entity, origin: [0.0; 3], eye: false, feet: true }
    }

    /// A bomb of `timer` seconds from its plant to its end, the server's samples as `C4Think`
    /// plays them, the client told the timer or not: when it played what, from how near.
    fn heard(timer: f32, told: bool) -> Vec<(f32, Beep)> {
        let (mut bomb, mut out) = (None, Vec::new());
        let (mut stage, mut next_stage, mut interval, mut next_beep) = (0, 0.0, (timer / 4.0).floor(), FIRST);
        for frame in 0.. {
            let t = frame as f32 * FRAME;
            if t >= timer {
                break;
            }
            if t >= next_stage {
                (stage, next_stage, interval) = (stage + 1, t + interval, interval * 0.9);
            }
            if t >= next_beep {
                next_beep = t + 1.4;
                Bomb::hear(&mut bomb, stage.min(5) - 1, at(100), None);
            }
            if let Some(beep) = bomb.as_mut().and_then(|b: &mut Bomb| b.tick(FRAME, told.then_some(timer))) {
                out.push((t, beep));
            }
        }
        out
    }

    fn gaps(heard: &[(f32, Beep)]) -> Vec<f32> {
        heard.windows(2).map(|w| w[1].0 - w[0].0).collect()
    }

    #[test]
    fn a_bomb_beeps_faster_and_from_nearer_to_its_end() {
        let mut heard = heard(45.0, true);
        let (end, click) = heard.pop().map(|(t, b)| (t, b.events)).unwrap_or_default();
        assert_eq!(click, [CLICK.1], "the last thing heard");
        assert!((43.5..44.6).contains(&end), "a second before the end, not at {end}");
        let gaps = gaps(&heard);
        assert!((0.95..1.0).contains(&gaps[0]) && gaps.last().is_some_and(|&g| g < 0.17), "{gaps:?}");
        assert!(gaps.windows(2).all(|w| w[1] <= w[0] + 1.5 * FRAME), "never slower: {gaps:?}");
        assert!(heard[0].1.nearer > 0.98 && heard.last().is_some_and(|(_, b)| b.nearer < 0.24));
        let ten = |b: &Beep| b.events.len() == 2;
        assert!(heard.iter().all(|(t, b)| if *t < 33.0 { !ten(b) } else { *t < 35.0 || ten(b) }), "the last ten seconds' sample on top");
    }

    #[test]
    fn a_timer_not_told_shows_in_the_servers_samples() {
        for timer in [20.0, 35.0, 60.0, 90.0] {
            let heard = heard(timer, false);
            assert!(heard.last().is_some_and(|(t, _)| timer - t < 0.3), "{timer} s: beeps to its end");
            assert!(gaps(&heard).last().is_some_and(|&g| g < 0.25), "{timer} s: fast at its end");
            assert!(gaps(&heard)[0] > 0.9, "{timer} s: slow at first");
        }
    }

    #[test]
    fn a_bomb_first_heard_halfway_beeps_as_fast_as_it_would_by_then() {
        // Nine seconds after its plant, still the server's first sample; four into its last.
        for (stage, planted, gap) in [(0, 9.0, 0.82), (4, 41.8, 0.164)] {
            let mut bomb = None;
            Bomb::hear(&mut bomb, stage, at(100), Some(planted));
            let beeps: Vec<f32> = (0..200).filter_map(|n| bomb.as_mut()?.tick(FRAME, Some(45.0)).map(|_| n as f32 * FRAME)).collect();
            assert!((beeps[1] - beeps[0] - gap).abs() < 0.02, "{beeps:?}");
        }
    }

    #[test]
    fn a_bomb_the_server_no_longer_beeps_is_gone_and_the_next_starts_slow() {
        let mut bomb = None;
        Bomb::hear(&mut bomb, 4, at(100), None);
        let mut ticking = |seconds: f32| {
            let b = bomb.as_mut().map(|b| ((0..(seconds / FRAME) as u32).filter(|_| b.tick(FRAME, None).is_some()).count(), b.gone()));
            b.unwrap_or_default()
        };
        assert!(!ticking(2.9).1, "one lost beep of the server's is not the end");
        assert!(ticking(0.5).1);
        Bomb::hear(&mut bomb, 0, at(100), None);
        let beeps = bomb.as_mut().map(|b| (0..500).filter(|_| b.tick(FRAME, Some(45.0)).is_some()).count());
        assert!(beeps.is_some_and(|n| (5..=6).contains(&n)), "{beeps:?} in five seconds");
    }
}
