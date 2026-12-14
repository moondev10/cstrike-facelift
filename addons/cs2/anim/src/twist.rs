//! `CTiltTwistConstraint` on a posed model (model-space bone matrices), as Source 2 evaluates it:
//! the arms' twist bones take a share of the hand's (or upper arm's) twist so the skin around
//! the wrist and shoulder does not wring.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use cs2_assets::constraint::{Constraint, bone_hash};
use cs2_assets::mesh::Bone;
use glam::{Mat4, Quat, Vec3};

#[derive(Debug)]
pub struct TiltTwist {
    slave: usize,
    slave_parent: Option<usize>,
    /// Bones below the slave, carried along when it moves.
    descendants: Vec<usize>,
    weight: f32,
    target: usize,
    target_parent: Option<usize>,
    inverse_offset: Quat,
    target_axis: usize,
    slave_axis: usize,
    /// The last angle, which the next one is unwrapped against.
    previous: Option<f32>,
}

/// The model's tilt-twist constraints whose bones it has; the rest are skipped.
pub fn resolve(bones: &[Bone], constraints: &[Constraint]) -> Vec<TiltTwist> {
    let hashes: Vec<u32> = bones.iter().map(|b| bone_hash(&b.name)).collect();
    let find = |h: u32| hashes.iter().position(|&x| x == h);
    let parent = |i: usize| bones.get(i).and_then(|b| b.parent);
    constraints
        .iter()
        .filter_map(|c| match *c {
            Constraint::TiltTwist { slave, weight, target, offset, target_axis, slave_axis } => {
                let (slave, target) = (find(slave)?, find(target)?);
                Some(TiltTwist {
                    slave,
                    slave_parent: parent(slave),
                    descendants: descendants(bones, slave),
                    weight,
                    target,
                    target_parent: parent(target),
                    inverse_offset: offset.inverse(),
                    target_axis,
                    slave_axis,
                    previous: None,
                })
            }
            Constraint::Other(_) => None,
        })
        .collect()
}

fn descendants(bones: &[Bone], bone: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut stack = vec![bone];
    while let Some(b) = stack.pop() {
        for (i, child) in bones.iter().enumerate() {
            if child.parent == Some(b) {
                out.push(i);
                stack.push(i);
            }
        }
    }
    out.sort_unstable();
    out
}

fn rotation(m: &Mat4) -> Quat {
    m.to_scale_rotation_translation().1
}

impl TiltTwist {
    pub fn evaluate(&mut self, posed: &mut [Mat4]) {
        let (Some(&target), Some(&current)) = (posed.get(self.target), posed.get(self.slave)) else { return };
        let mut r = rotation(&target);
        if let Some(&p) = self.target_parent.and_then(|p| posed.get(p)) {
            r = rotation(&p).inverse() * r;
        }
        let mut angle = twist_angle(self.inverse_offset * r, self.target_axis) * self.weight;
        // Unwrapped against the last frame so the bone does not flip as the angle crosses ±π.
        if let Some(previous) = self.previous.filter(|&p| p != angle) {
            let (pw, w) = (wrap(previous), wrap(angle));
            let mut delta = w - pw;
            if delta.abs() >= PI {
                delta += if w > pw { -TAU } else { TAU };
            }
            angle = previous + delta;
        }
        self.previous = Some(angle);
        let local_rotation = Quat::from_axis_angle([Vec3::X, Vec3::Y, Vec3::Z][self.slave_axis], angle);
        let next = match self.slave_parent.and_then(|p| posed.get(p)) {
            Some(&parent) => {
                let (scale, _, translation) = (parent.inverse() * current).to_scale_rotation_translation();
                parent * Mat4::from_scale_rotation_translation(scale, local_rotation, translation)
            }
            None => {
                let (scale, _, translation) = current.to_scale_rotation_translation();
                Mat4::from_scale_rotation_translation(scale, local_rotation, translation)
            }
        };
        posed[self.slave] = next;
        // Source 2 leaves the descendants in place when the change is close to identity.
        let delta = next * current.inverse();
        if self.descendants.is_empty() || approx_identity(&delta) {
            return;
        }
        for &d in &self.descendants {
            if let Some(m) = posed.get_mut(d) {
                *m = delta * *m;
            }
        }
    }
}

/// `x` into [-2π, 2π).
fn wrap(x: f32) -> f32 {
    (x + TAU).rem_euclid(2.0 * TAU) - TAU
}

/// Source 2's `CTransform` identity test: 1e-4 on position and scale, 0.1 on each quaternion
/// component.
fn approx_identity(m: &Mat4) -> bool {
    let (scale, q, t) = m.to_scale_rotation_translation();
    let near = |a: f32, b: f32, e: f32| (a - b).abs() <= e;
    t.abs().max_element() <= 1e-4 && near(scale.x, 1.0, 1e-4) && q.x.abs() <= 0.1 && q.y.abs() <= 0.1 && q.z.abs() <= 0.1 && (near(q.w, 1.0, 0.1) || near(q.w, -1.0, 0.1))
}

/// The twist of `rotation` about `axis`, leaving out the tilt of the axis itself.
fn twist_angle(rotation: Quat, axis: usize) -> f32 {
    const EPSILON: f32 = 0.0001;
    let r = if rotation.length_squared() > 0.0 { rotation.normalize() } else { Quat::IDENTITY };
    let basis = [r * Vec3::X, r * Vec3::Y, r * Vec3::Z];
    let (a1, a2) = ((axis + 1) % 3, (axis + 2) % 3);
    let diagonal = ((basis[axis][axis] * 1e7 + 0.5).floor() / 1e7).clamp(-1.0, 1.0);
    let tilt = if diagonal < 0.0 { (diagonal + 1.0).acos() } else { (1.0 - diagonal).acos() };
    if (tilt - FRAC_PI_2).abs() > EPSILON {
        let (a, b) = (basis[axis][a1], basis[axis][a2]);
        let inv = 1.0 / (a * a + b * b).sqrt().max(f32::MIN_POSITIVE);
        let (a, b) = (a * inv, b * inv);
        let (m1, m2) = (basis[a1][axis], basis[a2][axis]);
        return (m2 * a - m1 * b).atan2(-m1 * a - m2 * b);
    }
    let d1 = basis[a1][a1];
    if (d1 - 1.0).abs() <= EPSILON {
        return 0.0;
    }
    basis[a1][a2].atan2(d1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bone(name: &str, parent: Option<usize>, x: f32) -> Bone {
        Bone { name: name.to_owned(), parent, position: [x, 0.0, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] }
    }

    #[test]
    fn twist_bones_take_their_share_of_the_hand_twist() {
        let bones = [bone("arm_lower_R", None, 0.0), bone("hand_R", Some(0), 10.0), bone("arm_lower_R_TWIST", Some(0), 5.0)];
        let constraints = [Constraint::TiltTwist {
            slave: bone_hash("arm_lower_R_TWIST"),
            weight: 0.5,
            target: bone_hash("hand_R"),
            offset: Quat::IDENTITY,
            target_axis: 0,
            slave_axis: 0,
        }];
        let mut twists = resolve(&bones, &constraints);
        assert_eq!(twists.len(), 1);
        // The hand twisted 80° about the forearm (X); a tilt about Z on top is not twist.
        let hand = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0)) * Mat4::from_quat(Quat::from_rotation_z(0.3) * Quat::from_rotation_x(80f32.to_radians()));
        let mut posed = [Mat4::IDENTITY, hand, Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0))];
        twists[0].evaluate(&mut posed);
        let (_, q, t) = posed[2].to_scale_rotation_translation();
        assert!(t.abs_diff_eq(Vec3::new(5.0, 0.0, 0.0), 1e-4), "{t}");
        assert!(q.abs_diff_eq(Quat::from_rotation_x(40f32.to_radians()), 1e-3), "{q}");
    }

    #[test]
    fn constraints_on_missing_bones_are_skipped() {
        let bones = [bone("hand_R", None, 0.0)];
        let missing = Constraint::TiltTwist { slave: bone_hash("thigh_L_TWIST"), weight: 1.0, target: bone_hash("hand_R"), offset: Quat::IDENTITY, target_axis: 0, slave_axis: 0 };
        assert!(resolve(&bones, &[missing, Constraint::Other("CAimConstraint".to_owned())]).is_empty());
    }
}
