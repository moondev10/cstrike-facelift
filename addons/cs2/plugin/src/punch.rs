//! The view's recoil eased in, as CS2 shows it: 1.6's client never predicts `KickBack` (it is
//! empty there), so each shot's kick reaches the view whole, a server frame later, and the view
//! jumps by it. A jump past what `PM_DropPunchAngle` can take off in the frame is turned in over
//! [`TAU`]; the punch's own decay passes as the engine has it. Pitch and yaw only (a landing's
//! roll stays the engine's), and only the view: the server's shots, the predicted weapons and
//! what demos record keep the engine's punch. Switched in settings ([`SWITCH`], on by default).
//!
//! While CS2's crosshair shows where the shots go (`cl_crosshair_recoil`), the view takes CS2's
//! share of the recoil ([`VIEW_RECOIL_TRACKING`]) and the crosshair climbs with the spray by the
//! rest; otherwise the view takes it all, as 1.6's does, and the shots go to its centre.

/// The switch (an archived, hidden cvar) and its label's token.
pub const SWITCH: (&str, &str) = ("cs2_punch_smooth", "#CS2Port_PunchSmooth");
/// The easing's time constant in seconds: a kick is 98% in by an AK's next shot (0.0955 s), so
/// the crosshair is where the shot goes.
const TAU: f32 = 0.025;
/// CS2's `view_recoil_tracking`: the share of the recoil the view takes.
pub const VIEW_RECOIL_TRACKING: f32 = 0.45;
/// The time constant in seconds of the view's share changing as the crosshair starts or stops
/// following the recoil (a weapon switched, the scope up).
const TRACKING_TAU: f32 = 0.1;

#[derive(Default)]
pub struct Ease {
    /// The engine's punch last frame.
    last: Option<[f32; 3]>,
    /// How far the view is behind it (pitch, yaw).
    lag: [f32; 2],
}

impl Ease {
    /// The punch to show for the engine's `punch` after `dt` seconds (`on`: eased).
    pub fn view(&mut self, on: bool, punch: [f32; 3], dt: f32) -> [f32; 3] {
        let Some(last) = self.last.replace(punch).filter(|_| on) else {
            self.lag = [0.0; 2];
            return punch;
        };
        let step = [punch[0] - last[0], punch[1] - last[1]];
        // `PM_DropPunchAngle` takes (10 + len / 2) degrees a second off the whole punch; twice
        // that for a frame whose commands bunch up.
        let len = (last[0] * last[0] + last[1] * last[1] + last[2] * last[2]).sqrt();
        let decay = (10.0 + 0.5 * len) * dt * 2.0 + 1e-3;
        if (step[0] * step[0] + step[1] * step[1]).sqrt() > decay {
            self.lag = [self.lag[0] - step[0], self.lag[1] - step[1]];
        }
        let keep = (-dt / TAU).exp();
        self.lag = self.lag.map(|l| l * keep);
        [punch[0] + self.lag[0], punch[1] + self.lag[1], punch[2]]
    }
}

/// The view's share of the recoil.
pub struct Tracking {
    share: f32,
}

impl Default for Tracking {
    fn default() -> Self {
        Tracking { share: 1.0 }
    }
}

impl Tracking {
    /// `punch` (the view's) with the view's share of its pitch and yaw after `dt` seconds:
    /// CS2's while the crosshair is `following` the recoil, all of it otherwise.
    pub fn view(&mut self, following: bool, punch: [f32; 3], dt: f32) -> [f32; 3] {
        let target = if following { VIEW_RECOIL_TRACKING } else { 1.0 };
        self.share += (target - self.share) * (1.0 - (-dt / TRACKING_TAU).exp());
        [punch[0] * self.share, punch[1] * self.share, punch[2]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kick_eases_in_while_the_decay_and_the_roll_pass_as_they_are() {
        let dt = 0.01;
        let mut e = Ease::default();
        assert_eq!(e.view(true, [-1.0, 0.0, 0.0], dt), [-1.0, 0.0, 0.0]);
        // Decaying 0.1 degree in the frame: shown as it is.
        assert_eq!(e.view(true, [-0.9, 0.0, 0.0], dt), [-0.9, 0.0, 0.0]);
        // A 2-degree kick with a landing's roll: the view starts from where it was.
        let v = e.view(true, [-2.9, 0.5, 3.0], dt);
        assert!((v[0] - (-0.9 - 2.0 * (1.0 - (-0.4f32).exp()))).abs() < 1e-4 && v[2] == 3.0, "{v:?}");
        // By an AK's next shot it is all but in.
        let mut v = v;
        for _ in 0..9 {
            v = e.view(true, [-2.9, 0.5, 3.0], dt);
        }
        assert!((v[0] + 2.9).abs() < 0.05 && (v[1] - 0.5).abs() < 0.02, "{v:?}");
        // Off: the engine's punch, and nothing left over.
        assert_eq!(e.view(false, [-5.0, 1.0, 0.0], dt), [-5.0, 1.0, 0.0]);
        assert_eq!(e.view(true, [-5.0, 1.0, 0.0], dt), [-5.0, 1.0, 0.0]);
    }

    #[test]
    fn the_view_takes_cs2_s_share_while_the_crosshair_follows_and_all_of_it_after() {
        let mut t = Tracking::default();
        assert_eq!(t.view(false, [-4.0, 2.0, 3.0], 0.01), [-4.0, 2.0, 3.0], "all of it, as 1.6's view");
        let mut v = [0.0; 3];
        for _ in 0..100 {
            v = t.view(true, [-4.0, 2.0, 3.0], 0.01);
        }
        assert!((v[0] + 4.0 * VIEW_RECOIL_TRACKING).abs() < 1e-3 && (v[1] - 2.0 * VIEW_RECOIL_TRACKING).abs() < 1e-3 && v[2] == 3.0, "CS2's share, the roll whole: {v:?}");
        let first = t.view(false, [-4.0, 2.0, 3.0], 0.01);
        assert!(first[0] > -4.0 && first[0] < -4.0 * VIEW_RECOIL_TRACKING, "no jump back: {first:?}");
        for _ in 0..100 {
            v = t.view(false, [-4.0, 2.0, 3.0], 0.01);
        }
        assert!((v[0] + 4.0).abs() < 1e-3, "{v:?}");
    }
}
