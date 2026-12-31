//! What deafens the local player: a flashbang that blinded them, by how far from their eye it
//! went off, and a HE grenade's or the bomb's blast that hurt them enough. The original's server
//! tells neither: the blinding is a `ScreenFade` without a place, the harm a `Damage` without
//! its kind (only what the HUD shows of it, `DMG_SHOWNHUD`: not a blast), so both are matched to
//! the explosions heard.

use super::{length, sub};

/// A deafening: the main graph's `control.deafen…` and the ringing's sound event.
pub(super) type Deafened = (&'static str, &'static str);

/// A flashbang's (server `0x201a70`): within these distances of the eye.
const FLASHBANG: [(f32, Deafened); 3] =
    [(100.0, ("control.deafenLong", "Flashbang.Ring.Long")), (500.0, ("control.deafenMedium", "Flashbang.Ring.Medium")), (1000.0, ("control.deafenShort", "Flashbang.Ring.Short"))];
/// A blast's (server `0x22d200`): at least this much damage.
const BLAST: (i32, Deafened) = (30, ("control.deafenHE", "Flashbang.Ring.Long"));

/// The explosion and what tells of its harm arrive within this of each other: the message waits
/// for the one before it to be acknowledged, the sound does not.
const WINDOW: f64 = 0.3;
/// The harm's place (its grenade's) is this near the blast shown: `CGrenade::Explode3` moves it
/// 45.6 out of the surface first, and its second sprite is up to 64 off across and 35 above.
const NEAR: f32 = 160.0;

/// A `ScreenFade` is a flashbang's: plain white, as strong as `RadiusFlash` sends it to one
/// facing it or with their back to it.
pub(super) fn blinds(fade: &[u8]) -> bool {
    matches!(fade, [_, _, _, _, 0, 0, 255, 255, 255, 200 | 255, ..])
}

/// The explosions of one kind heard of late: where and when.
#[derive(Debug, Default)]
struct Heard(Vec<([f32; 3], f64)>);

impl Heard {
    fn add(&mut self, origin: [f32; 3], now: f64) {
        self.0.retain(|(_, at)| now - at <= WINDOW);
        self.0.push((origin, now));
    }
}

/// The explosions of late, and the harm not matched to one yet.
#[derive(Debug, Default)]
pub(super) struct Deafening {
    flashbangs: Heard,
    blinded: Option<f64>,
    blasts: Heard,
}

impl Deafening {
    /// A flashbang was heard going off.
    pub fn flashbang(&mut self, origin: [f32; 3], now: f64) {
        self.flashbangs.add(origin, now);
    }

    /// A HE grenade or the bomb was heard going off.
    pub fn blast(&mut self, origin: [f32; 3], now: f64) {
        self.blasts.add(origin, now);
    }

    /// The messages since the last update: a blinding came (`flashed`), and `damage`, each how
    /// much and from where. What deafens one whose eye is at `eye`, the stronger first; of
    /// flashbangs that went off together, the nearest.
    pub fn update(&mut self, flashed: bool, damage: &[(i32, [f32; 3])], eye: [f32; 3], now: f64) -> Option<Deafened> {
        if flashed {
            self.blinded = Some(now);
        }
        let mut deafened = None;
        let nearest = self.blinded.and_then(|blinded| self.flashbangs.0.iter().filter(|(_, at)| (blinded - at).abs() <= WINDOW).map(|&(origin, _)| length(sub(origin, eye))).min_by(f32::total_cmp));
        if let Some(distance) = nearest {
            self.blinded = None;
            self.flashbangs.0.clear();
            deafened = FLASHBANG.iter().find(|(within, _)| distance < *within).map(|&(_, d)| d);
        }
        if self.blinded.is_some_and(|b| now - b > WINDOW || now < b) {
            self.blinded = None;
        }
        let (least, blast) = BLAST;
        let hurt = |&(harm, from): &(i32, [f32; 3])| harm >= least && self.blasts.0.iter().any(|&(at, when)| (0.0..=WINDOW).contains(&(now - when)) && length(sub(at, from)) <= NEAR);
        if damage.iter().any(hurt) { Some(blast) } else { deafened }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EYE: [f32; 3] = [0.0, 0.0, 17.0];

    #[test]
    fn a_blinding_deafens_by_how_far_off_its_flashbang_was() {
        let at = |distance: f32, later: f64| {
            let mut d = Deafening::default();
            d.flashbang([distance, 0.0, 17.0], 10.0);
            d.update(true, &[], EYE, 10.0 + later)
        };
        assert_eq!(at(60.0, 0.0), Some(("control.deafenLong", "Flashbang.Ring.Long")));
        assert_eq!(at(400.0, 0.1), Some(("control.deafenMedium", "Flashbang.Ring.Medium")));
        assert_eq!(at(900.0, 0.1), Some(("control.deafenShort", "Flashbang.Ring.Short")));
        assert_eq!(at(1200.0, 0.0), None);
        // One heard well before is not the one that blinds.
        assert_eq!(at(60.0, 0.6), None);
        // Heard without a blinding, it does not deafen.
        let mut d = Deafening::default();
        d.flashbang(EYE, 10.0);
        assert_eq!(d.update(false, &[], EYE, 10.0), None);
        // A blinding deafens once.
        d.flashbang(EYE, 11.0);
        assert!(d.update(true, &[], EYE, 11.0).is_some());
        assert_eq!(d.update(false, &[], EYE, 11.01), None);
    }

    #[test]
    fn of_two_flashbangs_the_nearest_deafens() {
        for distances in [[60.0, 1200.0], [1200.0, 60.0]] {
            let mut d = Deafening::default();
            d.flashbang([distances[0], 0.0, 17.0], 10.0);
            d.flashbang([distances[1], 0.0, 17.0], 10.1);
            assert_eq!(d.update(true, &[], EYE, 10.2), Some(("control.deafenLong", "Flashbang.Ring.Long")), "{distances:?}");
            // The other one's blinding, told after it, is no deafening more.
            assert_eq!(d.update(true, &[], EYE, 10.25), None);
        }
    }

    #[test]
    fn a_blast_that_hurts_enough_deafens() {
        let hurt = |harm: i32, from: [f32; 3], later: f64| {
            let mut d = Deafening::default();
            d.blast([200.0, 0.0, 20.0], 10.0);
            d.update(false, &[(harm, from)], EYE, 10.0 + later)
        };
        let he = Some(("control.deafenHE", "Flashbang.Ring.Long"));
        assert_eq!(hurt(45, [200.0, 0.0, 0.0], 0.0), he);
        assert_eq!(hurt(30, [160.0, 10.0, 0.0], 0.1), he);
        assert_eq!(hurt(29, [200.0, 0.0, 0.0], 0.0), None);
        // A bullet's harm (from its shooter) as a grenade goes off elsewhere, and one's after.
        assert_eq!(hurt(80, [900.0, 0.0, 0.0], 0.0), None);
        assert_eq!(hurt(80, [200.0, 0.0, 0.0], 1.0), None);
    }

    #[test]
    fn only_a_flashbangs_fade_blinds() {
        let fade = |flags: u8, color: [u8; 3], alpha: u8| [&[0, 32, 0, 16, flags, 0][..], &color, &[alpha]].concat();
        assert!(blinds(&fade(0, [255; 3], 255)) && blinds(&fade(0, [255; 3], 200)));
        assert!(!blinds(&fade(0, [255; 3], 60)) && !blinds(&fade(0, [0, 0, 255], 200)) && !blinds(&fade(1, [255; 3], 255)));
        assert!(!blinds(&[]));
    }
}
