//! Charms (CS2's keychains): a keychain model hung from the gun's `keychain` attachment
//! (`keychain_legacy` on the legacy mesh), turned as the attachment's bone (the attachment's
//! own rotation, which only the Deagle's and the C4's turn, is left out), and moved by its
//! cloth, CS2's FeModel, in the charm's own space: its static nodes (the ring) held to the
//! attachment, its other nodes falling under the cloth's gravity and kept in shape by its
//! quads, rods, hinge limits and rigid node groups, the nodes with a collision radius kept out
//! of the boxes the gun's cloth gives (`m_BoxRigids`), and its bones turned by their node bases
//! and placed by their reverse offsets. The quad frames, hinge angles, node bases and offsets
//! reproduce the model's own rest data. The attachment's acceleration swings it by CS2's
//! shares: `keychain_reactivity` of its move through the world, `keychain_animation_reactivity`
//! of the view model's animation (turning the view does not fling it; a steady move leaves it
//! hanging). A charm without a cloth stays as posed on the attachment.
use std::sync::Arc;

use cs2_assets::cloth::{FeModel, Hinge, Quad, RigidGroup, Rod};
use cs2_render::models::{Collider, GpuModel, bind_pose};
use glam::{Mat3, Mat4, Quat, Vec3};

use crate::modules::hung;

/// The share of its swing a node keeps after a second.
const DAMPING_PER_SECOND: f32 = 0.08;
/// The share of the attachment's acceleration through the world that swings it (CS2's
/// `keychain_reactivity`), and of its acceleration by the view model's animation, relative to
/// the view (`keychain_animation_reactivity`).
const WORLD_REACTIVITY: f32 = 0.05;
const ANIMATION_REACTIVITY: f32 = 0.25;
/// Simulation step, seconds.
const STEP: f64 = 1.0 / 240.0;
/// A longer gap between frames (a hitch, a new gun) starts again from rest.
const MAX_GAP: f64 = 0.25;
/// So does a farther jump of the attachment between frames (a respawn, a teleport).
const MAX_JUMP: f32 = 64.0;
/// Steps run when starting from rest, so it starts hanging.
const SETTLE_STEPS: usize = 240;
/// Rotation fitting passes for a rigid node group.
const FIT_PASSES: usize = 4;

pub(crate) struct Charm {
    pub(crate) model: Arc<GpuModel>,
    /// The attachment it hangs from.
    pub(crate) attachment: &'static str,
    /// Each bone's bind pose in model space and its inverse, and the node that moves it.
    bind: Vec<Mat4>,
    inverse_bind: Vec<Mat4>,
    bone_nodes: Vec<Option<usize>>,
    state: Option<State>,
}

/// The cloth's nodes in the charm's space now and a step ago, each rigid group's fitted
/// rotation, where the attachment was last stepped to (in the world, and in the view model's
/// space), and when.
struct State {
    nodes: Vec<Vec3>,
    previous: Vec<Vec3>,
    turns: Vec<Quat>,
    pivot: Track,
    held: Track,
    time: f64,
}

/// A point stepped along: where it is and its last step's move (`None` until it has moved
/// once).
struct Track {
    at: Vec3,
    step: Option<Vec3>,
}

impl Track {
    fn new(at: Vec3) -> Self {
        Self { at, step: None }
    }

    /// Steps it to `to`: its acceleration (the change of its move, per step²).
    fn advance(&mut self, to: Vec3) -> Vec3 {
        let moved = to - self.at;
        let accel = self.step.map_or(Vec3::ZERO, |last| moved - last);
        (self.at, self.step) = (to, Some(moved));
        accel
    }
}

/// A step's surroundings in the charm's space: gravity and the share of the attachment's
/// acceleration (per step²), and the colliders (frame, its inverse, half size).
struct World<'a> {
    pull: Vec3,
    colliders: &'a [(Mat4, Mat4, Vec3)],
}

impl Charm {
    pub(crate) fn new(model: GpuModel, attachment: &'static str) -> Self {
        let bind = bind_pose(&model.bones);
        let inverse_bind = bind.iter().map(Mat4::inverse).collect();
        let bone_nodes = model.bones.iter().map(|b| model.cloth.sim.as_ref().and_then(|fe| fe.nodes.iter().position(|n| n.name == b.name))).collect();
        Self { model: Arc::new(model), attachment, bind, inverse_bind, bone_nodes, state: None }
    }

    /// The charm's skinning matrices, into the world, for the attachment's frame `frame` in
    /// the view model `root` (into the world) at `time` (seconds), kept out of `colliders`. On a
    /// mirrored gun it is [`hung`] unmirrored, as CS2's is [INFERENCE: the side it shows, CS2
    /// turning its bones once more with its cloth].
    pub(crate) fn palette(&mut self, root: Mat4, frame: Mat4, time: f64, colliders: &[Collider]) -> Vec<Mat4> {
        let anchor = hung(root * frame);
        let Some(fe) = self.model.cloth.sim.as_ref() else {
            return self.bind.iter().zip(&self.inverse_bind).map(|(b, i)| anchor * *b * *i).collect();
        };
        let to_local = anchor.inverse();
        let (pivot, held) = (anchor.w_axis.truncate(), frame.w_axis.truncate());
        let colliders: Vec<(Mat4, Mat4, Vec3)> = colliders
            .iter()
            .map(|c| {
                let frame = to_local * c.frame;
                (frame, frame.inverse(), c.half_size)
            })
            .collect();
        let gravity = to_local.transform_vector3(Vec3::new(0.0, 0.0, -fe.gravity)) * (STEP * STEP) as f32;
        let damping = DAMPING_PER_SECOND.powf(STEP as f32);
        if self.state.as_ref().is_none_or(|s| !(0.0..MAX_GAP).contains(&(time - s.time)) || s.pivot.at.distance(pivot) > MAX_JUMP) {
            let mut state = State::at_rest(fe, pivot, held, time);
            let world = World { pull: gravity, colliders: &colliders };
            for _ in 0..SETTLE_STEPS {
                step(fe, &mut state, &world, damping);
            }
            self.state = Some(state);
        }
        let Some(state) = self.state.as_mut() else { return Vec::new() };
        let steps = ((time - state.time) / STEP).floor();
        if steps >= 1.0 {
            // The attachment's move this frame, spread over its steps: through the world (the
            // view's move and the animation's), and by the animation alone.
            let (from, held_from) = (state.pivot.at, state.held.at);
            for k in 1..=steps as usize {
                let t = k as f32 / steps as f32;
                let through_world = state.pivot.advance(from.lerp(pivot, t));
                let animated = root.transform_vector3(state.held.advance(held_from.lerp(held, t)));
                let accel = through_world * WORLD_REACTIVITY + animated * (ANIMATION_REACTIVITY - WORLD_REACTIVITY);
                let world = World { pull: gravity - to_local.transform_vector3(accel), colliders: &colliders };
                step(fe, state, &world, damping);
            }
            state.time += steps * STEP;
        }
        let poses = bone_poses(fe, &state.nodes);
        self.bind
            .iter()
            .zip(&self.inverse_bind)
            .zip(&self.bone_nodes)
            .map(|((b, i), node)| anchor * node.and_then(|n| poses.get(n).copied().flatten()).unwrap_or(*b) * *i)
            .collect()
    }
}

impl State {
    fn at_rest(fe: &FeModel, pivot: Vec3, held: Vec3, time: f64) -> Self {
        let nodes: Vec<Vec3> = fe.nodes.iter().map(|n| Vec3::from(n.position)).collect();
        Self { previous: nodes.clone(), nodes, turns: vec![Quat::IDENTITY; fe.rigid_groups.len()], pivot: Track::new(pivot), held: Track::new(held), time }
    }
}

/// One step: the moving nodes carried on by their damped motion and pulled by `world.pull`,
/// then the constraint passes.
fn step(fe: &FeModel, state: &mut State, world: &World, damping: f32) {
    for i in moving(fe) {
        let (p, q) = (state.nodes[i], state.previous[i]);
        state.previous[i] = p;
        state.nodes[i] = p + (p - q) * damping + world.pull;
    }
    for _ in 0..fe.iterations {
        for quad in &fe.quads {
            solve_quad(fe, quad, &mut state.nodes);
        }
        for rod in &fe.rods {
            solve_rod(fe, rod, &mut state.nodes);
        }
        for hinge in &fe.hinges {
            solve_hinge(fe, hinge, &mut state.nodes);
        }
        for (group, turn) in fe.rigid_groups.iter().zip(&mut state.turns) {
            solve_rigid(fe, group, turn, &mut state.nodes);
        }
        for i in moving(fe) {
            let radius = fe.nodes[i].radius;
            if radius > 0.0 {
                for (frame, inverse, half) in world.colliders {
                    if let Some(out) = push_out(frame, inverse, *half, state.nodes[i], radius) {
                        state.nodes[i] = out;
                    }
                }
            }
        }
    }
}

/// The simulated nodes: past the static ones, short of the placed ones, with mass to move.
fn moving(fe: &FeModel) -> impl Iterator<Item = usize> + '_ {
    (fe.static_nodes..fe.position_driven).filter(|&i| fe.nodes[i].inv_mass > 0.0)
}

fn moves(fe: &FeModel, node: usize) -> bool {
    (fe.static_nodes..fe.position_driven).contains(&node) && fe.nodes[node].inv_mass > 0.0
}

/// Puts a quad's nodes back in its shape, in the frame its nodes make now: a quad on two held
/// nodes (no mass share on its first two) about their midpoint, its X axis from the first to
/// the second and its Y axis toward the fourth from the third; any other about its centre of
/// mass, X along its first diagonal and Z across both diagonals.
fn solve_quad(fe: &FeModel, quad: &Quad, nodes: &mut [Vec3]) {
    let p = quad.nodes.map(|n| nodes[n]);
    let w = quad.shape.map(|s| s[3]);
    let (origin, x, y) = if w[0] == 0.0 && w[1] == 0.0 {
        let x = (p[1] - p[0]).normalize_or_zero();
        let y = (p[3] - p[2]).reject_from_normalized(x).normalize_or_zero();
        ((p[0] + p[1]) * 0.5, x, y)
    } else {
        let total: f32 = w.iter().sum();
        if total <= 0.0 {
            return;
        }
        let origin = p.iter().zip(w).fold(Vec3::ZERO, |sum, (&p, w)| sum + p * w) / total;
        let x = (p[2] - p[0]).normalize_or_zero();
        let z = (p[2] - p[0]).cross(p[3] - p[1]).normalize_or_zero();
        (origin, x, z.cross(x))
    };
    if x == Vec3::ZERO || y == Vec3::ZERO {
        return;
    }
    let frame = Mat3::from_cols(x, y, x.cross(y));
    for (k, &n) in quad.nodes.iter().enumerate() {
        if w[k] > 0.0 && moves(fe, n) {
            let [sx, sy, sz, _] = quad.shape[k];
            nodes[n] = origin + frame * Vec3::new(sx, sy, sz);
        }
    }
}

/// Keeps a rod's two nodes between its least and most length, `weight0` of the correction
/// moving the first.
fn solve_rod(fe: &FeModel, rod: &Rod, nodes: &mut [Vec3]) {
    let [a, b] = rod.nodes;
    let along = nodes[b] - nodes[a];
    let length = along.length();
    if length <= f32::EPSILON {
        return;
    }
    let error = if length < rod.min {
        length - rod.min
    } else if length > rod.max {
        length - rod.max
    } else {
        return;
    };
    let correction = along / length * error * rod.relaxation;
    if moves(fe, a) {
        nodes[a] += correction * rod.weight0;
    }
    if moves(fe, b) {
        nodes[b] -= correction * (1.0 - rod.weight0);
    }
}

/// A hinge's angle: about the axis from its node 0 to node 1, from the reference point to the
/// target point.
fn hinge_angle(hinge: &Hinge, nodes: &[Vec3]) -> Option<(Vec3, f32)> {
    let [a, b, r0, t0, r1, t1] = hinge.nodes;
    let axis = (nodes[b] - nodes[a]).try_normalize()?;
    let reference = nodes[r0].lerp(nodes[r1], hinge.weight4) - nodes[a];
    let target = nodes[t0].lerp(nodes[t1], hinge.weight5) - nodes[a];
    let (reference, target) = (reference.reject_from_normalized(axis), target.reject_from_normalized(axis));
    Some((axis, axis.dot(reference.cross(target)).atan2(reference.dot(target))))
}

/// Turns a hinge's target nodes about its axis back within its limits.
fn solve_hinge(fe: &FeModel, hinge: &Hinge, nodes: &mut [Vec3]) {
    let Some((axis, angle)) = hinge_angle(hinge, nodes) else { return };
    let off = wrap(angle - hinge.center);
    let excess = if off > hinge.extents {
        off - hinge.extents
    } else if off < -hinge.extents {
        off + hinge.extents
    } else {
        return;
    };
    let origin = nodes[hinge.nodes[0]];
    let back = Quat::from_axis_angle(axis, -excess);
    let [_, _, _, t0, _, t1] = hinge.nodes;
    for (k, n) in [t0, t1].into_iter().enumerate() {
        if (k == 0 || t1 != t0) && moves(fe, n) {
            nodes[n] = origin + back * (nodes[n] - origin);
        }
    }
}

/// An angle in -π..π.
fn wrap(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

/// Moves a rigid group's nodes toward their rest shape, fitted (centre and rotation) to where
/// they are; `turn` is the rotation fitted last, refined from there.
fn solve_rigid(fe: &FeModel, group: &RigidGroup, turn: &mut Quat, nodes: &mut [Vec3]) {
    let members = || group.nodes.iter().copied().filter(|&(n, w)| w > 0.0 && moves(fe, n));
    let total: f32 = members().map(|(_, w)| w).sum();
    if members().nth(1).is_none() || total <= 0.0 {
        return;
    }
    let rest = |n: usize| Vec3::from(fe.nodes[n].position);
    let centre = members().fold(Vec3::ZERO, |s, (n, w)| s + nodes[n] * w) / total;
    let rest_centre = members().fold(Vec3::ZERO, |s, (n, w)| s + rest(n) * w) / total;
    // The cross-covariance of where the nodes are against their rest, its rotation fitted by
    // turning toward the columns' torque.
    let mut cov = Mat3::ZERO;
    for (n, w) in members() {
        let (p, r) = ((nodes[n] - centre) * w, rest(n) - rest_centre);
        cov += Mat3::from_cols(p * r.x, p * r.y, p * r.z);
    }
    for _ in 0..FIT_PASSES {
        let m = Mat3::from_quat(*turn);
        let torque = m.x_axis.cross(cov.x_axis) + m.y_axis.cross(cov.y_axis) + m.z_axis.cross(cov.z_axis);
        let scale = (m.x_axis.dot(cov.x_axis) + m.y_axis.dot(cov.y_axis) + m.z_axis.dot(cov.z_axis)).abs() + 1e-9;
        let omega = torque / scale;
        let angle = omega.length();
        if angle < 1e-9 {
            break;
        }
        *turn = (Quat::from_axis_angle(omega / angle, angle) * *turn).normalize();
    }
    for (n, _) in members() {
        let goal = centre + *turn * (rest(n) - rest_centre);
        nodes[n] += (goal - nodes[n]) * group.strength.min(1.0);
    }
}

/// Where a sphere at `centre` must go to be out of a box (`frame`, its inverse and half size),
/// if it is in it: away from the box's nearest point, or (its centre inside) off the nearest
/// face.
fn push_out(frame: &Mat4, inverse: &Mat4, half: Vec3, centre: Vec3, radius: f32) -> Option<Vec3> {
    let local = inverse.transform_point3(centre);
    let closest = local.clamp(-half, half);
    let away = local - closest;
    let distance = away.length();
    if distance >= radius {
        return None;
    }
    let out = if distance > 0.0 {
        closest + away / distance * radius
    } else {
        let depth = half - local.abs();
        let axis = if depth.x <= depth.y && depth.x <= depth.z { 0 } else if depth.y <= depth.z { 1 } else { 2 };
        let mut out = local;
        out[axis] = (half[axis] + radius).copysign(if local[axis] == 0.0 { 1.0 } else { local[axis] });
        out
    };
    Some(frame.transform_point3(out))
}

/// Each node's bone pose in the charm's space, for the nodes that have one: turned by its node
/// base, placed by its reverse offset (else where the node is).
fn bone_poses(fe: &FeModel, nodes: &[Vec3]) -> Vec<Option<Mat4>> {
    let mut turns: Vec<Option<Quat>> = vec![None; nodes.len()];
    for base in &fe.bases {
        let y = (nodes[base.y[1]] - nodes[base.y[0]]).try_normalize();
        let x = y.and_then(|y| (nodes[base.x[1]] - nodes[base.x[0]]).reject_from_normalized(y).try_normalize());
        if let (Some(x), Some(y)) = (x, y) {
            let [ax, ay, az, aw] = base.adjust;
            turns[base.node] = Some((Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y))) * Quat::from_xyzw(ax, ay, az, aw)).normalize());
        }
    }
    let mut places: Vec<Vec3> = nodes.to_vec();
    for r in &fe.reverse_offsets {
        if let Some(turn) = turns[r.bone] {
            places[r.bone] = nodes[r.target] - turn * Vec3::from(r.offset);
        }
    }
    turns.iter().zip(&places).map(|(turn, &place)| turn.map(|t| Mat4::from_rotation_translation(t, place))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cs2_assets::cloth::{Hinge, Node};

    fn node(name: &str, position: Vec3, inv_mass: f32) -> Node {
        Node { name: name.into(), position: position.to_array(), rotation: [0.0, 0.0, 0.0, 1.0], inv_mass, radius: 0.0 }
    }

    /// Two held nodes on the Y axis, a held reference below them and one free node.
    fn hinged(target: Vec3) -> FeModel {
        FeModel {
            nodes: vec![node("a", Vec3::ZERO, 0.0), node("b", Vec3::Y, 0.0), node("ref", Vec3::NEG_Z, 0.0), node("tip", target, 1.0)],
            static_nodes: 3,
            position_driven: 4,
            quads: Vec::new(),
            rods: Vec::new(),
            hinges: vec![Hinge { nodes: [0, 1, 2, 3, 2, 3], weight4: 0.0, weight5: 0.0, center: 0.0, extents: 0.5 }],
            rigid_groups: Vec::new(),
            bases: Vec::new(),
            reverse_offsets: Vec::new(),
            gravity: 360.0,
            iterations: 1,
        }
    }

    #[test]
    fn a_hinge_past_its_limit_turns_its_target_back_to_the_limit() {
        // 1.2 radians about +Y from straight down; the limit is 0.5 either way.
        let target = Quat::from_rotation_y(1.2) * Vec3::NEG_Z;
        let fe = hinged(target);
        let mut nodes: Vec<Vec3> = fe.nodes.iter().map(|n| Vec3::from(n.position)).collect();
        solve_hinge(&fe, &fe.hinges[0], &mut nodes);
        let (_, angle) = hinge_angle(&fe.hinges[0], &nodes).unwrap();
        assert!((angle - 0.5).abs() < 1e-4, "at the limit: {angle}");
        assert!((nodes[3].length() - 1.0).abs() < 1e-4, "turned, not moved closer: {:?}", nodes[3]);
        // Within the limit it is left alone.
        let inside = Quat::from_rotation_y(-0.3) * Vec3::NEG_Z;
        let mut nodes = vec![Vec3::ZERO, Vec3::Y, Vec3::NEG_Z, inside];
        solve_hinge(&fe, &fe.hinges[0], &mut nodes);
        assert_eq!(nodes[3], inside);
    }

    #[test]
    fn a_hinged_node_falls_to_its_limit_and_stays_out_of_a_box() {
        // A pull along +X swings the free node toward the hinge's -0.5 limit (about +Y, +X is
        // the negative way from straight down); a box in its way stops it short (at x 0.3,
        // -0.29 radians), the node's radius clear of the box.
        let mut fe = hinged(Vec3::NEG_Z);
        fe.nodes[3].radius = 0.1;
        let frame = Mat4::from_translation(Vec3::new(0.6, 0.0, -1.0));
        let colliders = [(frame, frame.inverse(), Vec3::new(0.2, 1.0, 0.5))];
        let mut state = State::at_rest(&fe, Vec3::ZERO, Vec3::ZERO, 0.0);
        let world = World { pull: Vec3::X * 0.001, colliders: &colliders };
        for _ in 0..2000 {
            step(&fe, &mut state, &world, 0.99);
        }
        let tip = state.nodes[3];
        assert!(push_out(&colliders[0].0, &colliders[0].1, colliders[0].2, tip, 0.1 - 1e-3).is_none(), "out of the box: {tip:?}");
        let (_, angle) = hinge_angle(&fe.hinges[0], &state.nodes).unwrap();
        assert!((-0.4..-0.2).contains(&angle), "swung toward the pull, short of its limit: {angle}");
    }
}
