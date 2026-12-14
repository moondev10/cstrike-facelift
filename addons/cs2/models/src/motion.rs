//! CS2's own view model motion (`C_CSGOViewModel`'s, client.dll `0x10c2ea0`, run on the eye's
//! place and angles before the view model offsets): the gun lowered in the air, the burst
//! switch's twist and burst mode's drop, the walk bob from the smoothed velocity, the lag behind
//! the look and the ladder's sway. It stands in for 1.6's gun bob; only the gun moves by it.
//! Not reproduced: the iron sights' pull to the eye (1.6 has none), the gun lowered while
//! defusing (1.6's client is not told), the aim punch's share of the gun and the client mode's
//! override (`0x10c3856`).
//!
//! CS2 runs it every frame, the gun drawn or not; here it runs in the frames the gun is drawn
//! in, and 1.6 draws none through a sniper's scope. Back from one (after [`GAP`]) the motion is
//! where it would have come to rest for the player as they are now: the turn made in the
//! scope is not a turn of that one frame.

use std::f32::consts::PI;

/// What the motion goes by this frame (Source's angles: pitch down, yaw left).
#[derive(Debug, Clone, Copy, Default)]
pub struct MotionInput {
    /// The eye's place and angles (the view's), and the angles aimed (the eye's without punch).
    pub eye: [f32; 3],
    pub eye_angles: [f32; 3],
    pub aim: [f32; 3],
    /// The player's place and velocity, on the ground, on a ladder, and top speed.
    pub origin: [f32; 3],
    pub velocity: [f32; 3],
    pub onground: bool,
    pub ladder: bool,
    pub maxspeed: f32,
    /// Zoomed in (`m_zoomLevel` above 0 on a gun with zoom levels).
    pub zoomed: bool,
    /// The weapon held, and its burst mode when it has one.
    pub weapon: i32,
    pub burst: Option<bool>,
    /// The frames' clock (their steps added up, not the game's `cl.time`) and the frame's
    /// step.
    pub time: f64,
    pub frametime: f32,
}

/// The motion's state between frames (the view model's fields at `0x1350`–`0x13a0`).
#[derive(Debug, Default)]
pub struct Motion {
    /// `0x1398`: how far lowered for the air (to 2 off the ground).
    air: f32,
    /// The weapon and burst mode last seen, and when the mode last changed
    /// (`m_flLastBurstModeChangeTime`).
    burst: Option<(i32, bool, f64)>,
    /// `0x1378`: burst mode's drop (to 1 in burst mode).
    burst_drop: f32,
    /// `0x1350`: the bob's phase.
    phase: f32,
    /// `0x1354`: the velocity's direction (the player's own axes) times the share of top speed,
    /// smoothed; `0x1360`: that share, smoothed.
    heading: [f32; 3],
    speed: f32,
    /// `0x1364`: the bob (forward, right, up), smoothed.
    bob: [f32; 3],
    /// `0x1388`: the eye angles' velocity, smoothed; `0x1394`: when last.
    look: [f32; 3],
    look_time: f64,
    /// The angles aimed last frame (the eye angles' velocity comes of them).
    aim: Option<[f32; 3]>,
    /// `0x13a0`: how far on a ladder.
    ladder: f32,
}

/// The longest time between two frames of one motion, in seconds: past it the gun was not
/// drawn in between.
const GAP: f64 = 0.1;

/// `Approach(target, value, speed)`.
fn approach(target: f32, value: f32, speed: f32) -> f32 {
    let d = target - value;
    if d > speed {
        value + speed
    } else if d < -speed {
        value - speed
    } else {
        target
    }
}

/// `0x173c720`: 0 to 1 eased in and out.
fn ease(x: f32) -> f32 {
    (1.0 - (x * PI).cos()) * 0.5
}

/// `AngleVectors`: forward, right, up.
fn angle_vectors(a: [f32; 3]) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let [p, y, r] = a.map(f32::to_radians);
    let (sp, cp) = p.sin_cos();
    let (sy, cy) = y.sin_cos();
    let (sr, cr) = r.sin_cos();
    let forward = [cp * cy, cp * sy, -sp];
    let right = [-sr * sp * cy + cr * sy, -sr * sp * sy - cr * cy, -sr * cp];
    let up = [cr * sp * cy + sr * sy, cr * sp * sy - sr * cy, cr * cp];
    (forward, right, up)
}

fn add_scaled(v: &mut [f32; 3], d: [f32; 3], s: f32) {
    for (x, d) in v.iter_mut().zip(d) {
        *x += d * s;
    }
}

/// `v` moved `k` of the way to `target`.
fn lerp_to(v: &mut [f32; 3], target: [f32; 3], k: f32) {
    for (x, t) in v.iter_mut().zip(target) {
        *x += (t - *x) * k;
    }
}

/// An angle difference wrapped into ±180 degrees.
fn wrap(d: f32) -> f32 {
    (d + 180.0).rem_euclid(360.0) - 180.0
}

impl Motion {
    /// The gun's place and angles for `i`; `left_handed` turns the burst switch's twist.
    pub fn place(&mut self, i: &MotionInput, left_handed: bool) -> ([f32; 3], [f32; 3]) {
        let (mut origin, mut angles) = (i.eye, i.eye_angles);
        let ft = i.frametime.max(0.0);
        // Back after frames it was not run in (or in another game's time): at rest.
        let rested = self.look_time > 0.0 && !(0.0..=GAP).contains(&(i.time - self.look_time));

        // Lowered in the air, 0.1 a frame.
        let air = if i.onground { 0.0 } else { 2.0 };
        self.air = if rested { air } else { approach(air, self.air, 0.1) };
        angles[0] -= self.air * 0.2;
        origin[2] -= self.air * 0.4;

        // The burst switch's twist (0.3 s), and burst mode's drop.
        match (i.burst, self.burst) {
            (Some(on), Some((w, was, _))) if w == i.weapon && was != on => self.burst = Some((i.weapon, on, i.time)),
            (Some(_), Some((w, ..))) if w == i.weapon => {}
            (Some(on), _) => self.burst = Some((i.weapon, on, f64::NEG_INFINITY)),
            (None, _) => self.burst = None,
        }
        if let (Some(on), Some((_, _, since))) = (i.burst, self.burst) {
            let d = (i.time - since) as f32;
            if d > 0.0 && d < 0.3 {
                let e = ease(1.0 - (d - 0.15).abs() / 0.15);
                angles[2] += if left_handed { e } else { -e };
                angles[0] += e;
            }
            let drop = if on { 1.0 } else { 0.0 };
            self.burst_drop = if rested { drop } else { approach(drop, self.burst_drop, ft * 4.0) };
            origin[2] -= ease(self.burst_drop) * 0.2;
        }

        // The walk bob: the velocity in the player's own axes (forward, left, up) against the
        // top speed, smoothed at a rate of the frame's step over 0.03 s (0.8 past it).
        let mut k = ft / 0.03;
        if k > 1.0 {
            k = 0.8;
        }
        if rested {
            k = 1.0;
        }
        let (sy, cy) = i.aim[1].to_radians().sin_cos();
        let v = i.velocity;
        let local = [v[0] * cy + v[1] * sy, -v[0] * sy + v[1] * cy, v[2]];
        let speed = local[0].hypot(local[1]);
        // A top speed of 0 (1.6's frozen player) stands for none.
        let share = if i.maxspeed > 0.0 { (speed / i.maxspeed).min(1.0) } else { 0.0 };
        let len = (local[0] * local[0] + local[1] * local[1] + local[2] * local[2]).sqrt();
        let dir = if len > 0.0 { local.map(|c| c / len) } else { [0.0; 3] };
        lerp_to(&mut self.heading, dir.map(|c| c * share), k);
        self.speed += (share - self.speed) * k;
        let (period, amount) = if i.zoomed { (0.65, 0.8) } else { (0.32, 1.0) };
        self.phase += ft / period * self.speed * PI;
        let (s, c) = self.phase.sin_cos();
        let a = self.speed * amount * s;
        let ground = if i.onground { 1.0 } else { 0.0 };
        let target = [0.1 * a * ground - 2.0 * self.heading[0].abs(), 0.4 * self.heading[1] + 0.15 * a * ground, -0.5 * self.speed + 0.12 * a * c];
        lerp_to(&mut self.bob, target, k);
        let (forward, right, up) = angle_vectors(angles);
        add_scaled(&mut origin, forward, self.bob[0]);
        add_scaled(&mut origin, right, self.bob[1]);
        add_scaled(&mut origin, up, self.bob[2]);
        angles[2] += self.bob[2] * 0.5;
        angles[0] -= self.bob[2] * 0.4;
        angles[1] -= self.bob[1] * 0.3;
        angles[0] = if angles[0] < -89.999 { -89.999 } else { angles[0].min(89.999) };
        angles[1] = (angles[1] + 540.0) % 360.0 - 180.0;

        // The lag behind the look: the eye angles' velocity smoothed at 15 a second, the gun
        // swung by 0.075 of it.
        let rate = match self.aim.replace(i.aim) {
            Some(last) if ft > 0.0 && !rested => [0, 1, 2].map(|c| wrap(i.aim[c] - last[c]) / ft),
            _ => [0.0; 3],
        };
        if rested {
            self.look = [0.0; 3];
        } else if self.look_time > 0.0 {
            let w = (((i.time - self.look_time) * 15.0) as f32).clamp(0.0, 1.0);
            lerp_to(&mut self.look, rate, w);
        }
        self.look_time = i.time;
        let lagged = [0, 1, 2].map(|c| angles[c] - self.look[c] * 0.075);
        let (swung, _, _) = angle_vectors(lagged);
        let (forward, _, _) = angle_vectors(angles);
        add_scaled(&mut origin, swung, 1.0);
        add_scaled(&mut origin, forward, -1.0);

        // The ladder's sway with height.
        let ladder = if i.ladder { 1.0 } else { 0.0 };
        self.ladder = if rested { ladder } else { approach(ladder, self.ladder, ft * 2.0) };
        origin[2] += (i.origin[2] * 0.08).sin() * self.ladder * 0.25;
        (origin, angles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn standing() -> MotionInput {
        MotionInput { eye: [0.0, 0.0, 64.0], maxspeed: 250.0, onground: true, frametime: 0.01, ..Default::default() }
    }

    #[test]
    fn standing_still_the_gun_stays_at_the_eye() {
        let mut m = Motion::default();
        let mut i = standing();
        for n in 0..50 {
            i.time = f64::from(n) * 0.01;
            let (o, a) = m.place(&i, false);
            assert!(o.iter().zip(i.eye).all(|(x, y)| (x - y).abs() < 1e-5) && a == [0.0; 3], "{o:?} {a:?}");
        }
    }

    #[test]
    fn a_turn_made_while_the_gun_was_not_drawn_does_not_swing_it() {
        let mut m = Motion::default();
        let mut i = MotionInput { frametime: 0.001, ..standing() };
        for n in 0..20 {
            i.time = 1.0 + f64::from(n) * 0.001;
            m.place(&i, false);
        }
        // Two seconds in a scope, turned 60 degrees and looking up: back at the eye, as turned.
        i.time += 2.0;
        (i.aim, i.eye_angles) = ([-10.0, 60.0, 0.0], [-10.0, 60.0, 0.0]);
        let (o, a) = m.place(&i, false);
        assert!(o.iter().zip(i.eye).all(|(x, y)| (x - y).abs() < 1e-4) && a == i.eye_angles, "{o:?} {a:?}");
        // And the turns after it lag as ever.
        i.time += 0.001;
        i.aim[1] += 0.3;
        i.eye_angles[1] += 0.3;
        let (o, _) = m.place(&i, false);
        assert!(o.iter().zip(i.eye).any(|(x, y)| (x - y).abs() > 1e-3), "{o:?}");
    }

    #[test]
    fn walking_forward_pulls_the_gun_back_and_down_and_bobs_it_on_the_ground_only() {
        let run = |onground: bool| {
            let mut m = Motion::default();
            let mut i = MotionInput { velocity: [250.0, 0.0, 0.0], onground, ..standing() };
            let mut lows = (f32::MAX, f32::MIN);
            let mut place = ([0.0; 3], [0.0; 3]);
            for n in 0..200 {
                i.time = f64::from(n) * 0.01;
                place = m.place(&i, false);
                lows = (lows.0.min(place.0[1]), lows.1.max(place.0[1]));
            }
            (place, lows, m)
        };
        let ((o, _), sideways, m) = run(true);
        // At full speed the smoothed share is 1: back 2 units, down 0.5.
        assert!((m.speed - 1.0).abs() < 1e-3 && o[0] < -1.0 && o[2] < 64.0 - 0.3, "{o:?}");
        assert!(sideways.1 - sideways.0 > 0.1, "the bob swings it sideways: {sideways:?}");
        let ((_, _), sideways, _) = run(false);
        assert!(sideways.1 - sideways.0 < 0.01, "no bob in the air: {sideways:?}");
    }

    #[test]
    fn the_burst_switch_twists_the_gun_for_a_third_of_a_second_and_burst_mode_drops_it() {
        let mut m = Motion::default();
        let mut i = MotionInput { weapon: 17, burst: Some(false), ..standing() };
        m.place(&i, false);
        i.burst = Some(true);
        i.time = 1.0;
        m.place(&i, false);
        i.time = 1.15;
        let (_, a) = m.place(&i, false);
        assert!((a[0] - 1.0).abs() < 1e-4 && (a[2] + 1.0).abs() < 1e-4, "{a:?}");
        i.time = 1.31;
        let (o, a) = m.place(&i, false);
        assert!(a[0].abs() < 1e-5 && o[2] < 64.0, "{a:?} {o:?}");
        // Another weapon in burst mode at once: no twist.
        i.weapon = 15;
        i.time = 1.4;
        let (_, a) = m.place(&i, false);
        assert!(a[0].abs() < 1e-5, "{a:?}");
    }
}
