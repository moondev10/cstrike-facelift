//! The view's recoil eased in, as CS2 shows it: 1.6's client never predicts `KickBack` (it is
//! empty there), so each shot's kick reaches the view whole, a server frame later, and the view
//! jumps by it. A jump past what `PM_DropPunchAngle` can take off in the frame is turned in over
//! [`TAU`]; the punch's own decay passes as the engine has it. Pitch and yaw only (a landing's
//! roll stays the engine's), and only the view: the server's shots, the predicted weapons and
//! what demos record keep the engine's punch. Switched in settings ([`SWITCH`], on by default).

/// The switch (an archived, hidden cvar) and its label's token.
pub const SWITCH: (&str, &str) = ("cs2_punch_smooth", "#CS2Port_PunchSmooth");
/// The easing's time constant in seconds: a kick is 98% in by an AK's next shot (0.0955 s), so
/// the crosshair is where the shot goes.
const TAU: f32 = 0.025;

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
}
