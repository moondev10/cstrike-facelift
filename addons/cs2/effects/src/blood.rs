//! CS2's blood of a hit, in place of the engine's blood sprites and decals:
//!
//! - the spray where the bullet hit (client.dll's `csblood` effect, `fx_cs_blood.cpp`,
//!   `sub_180D1A300`): a system by the damage, its control points about the hit; its trails
//!   leave blood on the ground where they fall (their systems' own projected decals);
//! - the blood the hit throws onto what is behind the player (server.dll's `TraceBleed`,
//!   `sub_1803EB9E0`): decals of the `Blood` groups by the damage, along the bullet's way.
//!
//! The engine tells the hit as 1.6's server does (`cs_plugin::Bleed`): the damage only to
//! within `UTIL_BloodDrips`' scale, before armour.

use cs_plugin::Bleed;
use glam::Vec3;

/// `damage_impact_heavy`, `damage_impact_medium` (client.dll): the damage over which a hit's
/// spray is heavy, from which it is medium.
const IMPACT_HEAVY: f32 = 40.0;
const IMPACT_MEDIUM: f32 = 20.0;
const HIGH: &str = "particles/blood_impact/blood_impact_high.vpcf";
const MEDIUM: &str = "particles/blood_impact/blood_impact_med.vpcf";
const LOW: &str = "particles/blood_impact/blood_impact_low.vpcf";
/// A hit of 1 or less (a helmet's headshot: server.dll sends 1).
const FRIENDLY: &str = "particles/blood_impact/blood_impact_friendly.vpcf";
/// Every system a hit may start, for what loads them ahead.
pub const SPRAYS: [&str; 4] = [HIGH, MEDIUM, LOW, FRIENDLY];

/// `TraceBleed`: how far behind the hit its traces go, and after one that met nothing, how far
/// and how much downward the next go (to the floor).
const BLEED_REACH: f32 = 172.0;
const FLOOR_REACH: f32 = 200.0;
const FLOOR_BIAS: f32 = -0.35;
/// The blood level the floor's decals take after a trace met nothing (`Bloodlvl2`).
const FLOOR_LEVEL: u8 = 3;

/// The damage a hit did, as near as 1.6's server tells it: `UTIL_BloodDrips` sends
/// `clamp(2 × damage / 10, 3, 16)` in multiplayer, so a scale of 4 to 15 is 5 × scale up to
/// 5 more, 3 anything under 20, 16 anything from 80 [INFERENCE: the middle of each range; the
/// damage before armour, CS2's after it].
pub(crate) fn damage(b: &Bleed) -> f32 {
    match b.scale {
        0..=3 => 10.0,
        s @ 4..=15 => 5.0 * f32::from(s) + 2.5,
        _ => 85.0,
    }
}

/// The spray of a hit of `damage` (`sub_180D1A300`: over `damage_impact_heavy` the heavy one,
/// from `damage_impact_medium` the medium, over 1 the light one).
pub(crate) fn spray(damage: f32) -> &'static str {
    if damage > IMPACT_HEAVY {
        HIGH
    } else if damage >= IMPACT_MEDIUM {
        MEDIUM
    } else if damage > 1.0 {
        LOW
    } else {
        FRIENDLY
    }
}

/// `VectorVectors`: the right and up of `forward`.
pub(crate) fn vectors(forward: Vec3) -> (Vec3, Vec3) {
    if forward.x.abs() < 1e-6 && forward.y.abs() < 1e-6 {
        return (Vec3::new(0.0, -1.0, 0.0), Vec3::new(-forward.z, 0.0, 0.0));
    }
    let right = forward.cross(Vec3::Z).normalize_or_zero();
    (right, right.cross(forward).normalize_or_zero())
}

/// `v` without its part along `n` (`sub_1802193B0`).
fn reject(v: Vec3, n: Vec3) -> Vec3 {
    let n = n.normalize_or_zero();
    v - n * v.dot(n)
}

/// The spray's control points (`sub_180D1A300`, a hit on another player): 0 at the hit, turned
/// out of the body across the bullet's way (the way from the player's feet to the hit, less
/// its part along the bullet, pulled toward the world's up by the bullet's way as the hit is
/// high on them: `pow(z, 10)`); 1 where the shot came from; 2 at the hit facing back along
/// the bullet; 3 (1, 1, 0) (its last the low-violence flag).
pub(crate) fn control_points(hit: Vec3, from: Vec3, feet: Vec3) -> [crate::flashes::Placed; 4] {
    let way = (hit - from).normalize_or_zero();
    let out = (hit - feet).normalize_or_zero();
    let across = reject(out, way).normalize_or_zero();
    let up = reject(Vec3::Z, way).normalize_or_zero();
    let k = up.dot(across) / up.dot(up).max(1e-12);
    let w = out.z.powf(10.0).clamp(0.0, 1.0) * 0.5 + 0.5;
    let forward = (across - up * k * w).normalize_or_zero();
    let (right, up0) = vectors(forward);
    let back = -way;
    let (back_right, back_up) = vectors(back);
    let axes = |f: Vec3, r: Vec3, u: Vec3| [f.to_array(), (-r).to_array(), u.to_array()];
    let still = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    [(0, hit.to_array(), axes(forward, right, up0)), (1, from.to_array(), still), (2, hit.to_array(), axes(back, back_right, back_up)), (3, [1.0, 1.0, 0.0], still)]
}

/// The blood level of a hit (server.dll's hurt, before `TraceBleed`): none under 1, then by
/// the damage; a kill's the highest [INFERENCE: 1.6 does not tell the kill with the hit].
fn level(damage: f32) -> Option<u8> {
    Some(match damage {
        d if d < 1.0 => return None,
        d if d < 12.0 => 0,
        d if d < 16.0 => 3,
        d if d < 22.0 => 4,
        d if d < 31.0 => 5,
        d if d < 75.0 => 6,
        _ => 7,
    })
}

/// A blood level's decal group (server.dll `sub_180CAF0D0`).
fn group(level: u8) -> &'static str {
    match level {
        0 => "Blood",
        3 => "Bloodlvl2",
        4 => "Bloodlvl3",
        5 => "Bloodlvl4",
        6 => "Bloodlvl5",
        _ => "Bloodlvl6",
    }
}

/// `TraceBleed`'s traces for a hit of `damage` at `hit`, the bullet going `way`: each from the
/// hit along the way turned by a draw within its noise (its count and noise by the level),
/// `reach` long; where one meets something, a decal of the level's group there; after one that
/// met nothing, the next go further and toward the floor, and their decals are `Bloodlvl2`'s.
/// `trace` gives the fraction and the face's normal of what a line meets; `place` puts a
/// decal (group, point, normal, seed).
pub(crate) fn bleed(hit: Vec3, way: Vec3, damage: f32, seed: u32, trace: &dyn Fn(Vec3, Vec3) -> Option<(f32, Vec3)>, place: &mut dyn FnMut(&str, Vec3, Vec3, i32)) {
    let Some(level) = level(damage) else { return };
    let (noise, count) = match level {
        0 => (0.185, 3),
        3 | 4 => (0.3, 3),
        7 => (0.15, 2),
        _ => (0.2, 2),
    };
    let mut rng = seed.max(1);
    let mut draw = |range: f32| {
        // xorshift: the traces' own draws [INFERENCE: the game's random stream].
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        (rng as f32 / u32::MAX as f32) * 2.0 * range - range
    };
    let (mut bias, mut kept_bias, mut reach, mut floor) = (0.0, 0.0, BLEED_REACH, false);
    for n in 0..count {
        let x = draw(noise);
        let y = draw(noise);
        let z = draw(noise);
        let dir = (way + Vec3::new(x, y, z + bias)).normalize_or_zero();
        match trace(hit, hit + dir * reach) {
            Some((f, normal)) => {
                let at = hit + dir * reach * f;
                place(group(if floor { FLOOR_LEVEL } else { level }), at, normal, seed.wrapping_add(n) as i32);
                bias = kept_bias;
                reach = BLEED_REACH;
            }
            None => {
                (bias, kept_bias, reach, floor) = (FLOOR_BIAS, FLOOR_BIAS, FLOOR_REACH, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spray_and_the_blood_level_go_by_the_damage() {
        assert_eq!(spray(41.0), HIGH);
        assert_eq!(spray(40.0), MEDIUM);
        assert_eq!(spray(20.0), MEDIUM);
        assert_eq!(spray(19.0), LOW);
        assert_eq!(spray(1.0), FRIENDLY);
        // 1.6's scale: 3 is under 20 (a light spray), 8 is 40 to 45 (heavy).
        let at = |scale| damage(&Bleed { origin: [0.0; 3], from: None, feet: None, viewed: false, scale, headshot: false });
        assert_eq!(spray(at(3)), LOW);
        assert_eq!(spray(at(5)), MEDIUM);
        assert_eq!(spray(at(8)), HIGH);
        assert_eq!(level(0.5), None);
        assert_eq!(level(11.0).map(group), Some("Blood"));
        assert_eq!(level(30.0).map(group), Some("Bloodlvl4"));
        assert_eq!(level(80.0).map(group), Some("Bloodlvl6"));
    }

    #[test]
    fn blood_goes_on_behind_the_player_and_to_the_floor_once_a_trace_meets_nothing() {
        // A wall 100 units on along the bullet's way (+X), up to 40 units up or down off the hit
        // (the traces' noise turns them at most 0.2 off the way).
        let wall = |from: Vec3, to: Vec3| {
            let d = to - from;
            (d.x > 0.0 && from.x + d.x >= 100.0).then(|| (100.0 - from.x) / d.x).filter(|&f| (from + d * f).z.abs() <= 40.0).map(|f| (f, Vec3::NEG_X))
        };
        let mut placed = Vec::new();
        bleed(Vec3::ZERO, Vec3::X, 30.0, 7, &wall, &mut |g, at, _, _| placed.push((g.to_owned(), at)));
        assert_eq!(placed.len(), 2);
        assert!(placed.iter().all(|(g, at)| g == "Bloodlvl4" && (at.x - 100.0).abs() < 1e-3), "{placed:?}");
        // Nothing in reach: the next traces bend down for the floor (none here either).
        let mut placed = Vec::new();
        bleed(Vec3::ZERO, Vec3::NEG_X, 30.0, 7, &wall, &mut |g, at, _, _| placed.push((g.to_owned(), at)));
        assert!(placed.is_empty());
    }
}
