//! The CS2 view model rig: the first-person arms skeleton with a weapon's skeleton hanging from
//! its `wpn` bone, and the binding of a model's bones (its bind pose) to a skeleton's animated
//! bones for skinning.

use cs2_assets::constraint::Constraint;
use cs2_assets::mesh::Bone;
use cs2_assets::{Clip, Skeleton, Transform, Vpk, read_resource};
use glam::{Mat4, Quat, Vec3};

use crate::twist::{self, TiltTwist};

/// The first-person arms' animation skeleton.
pub const ARMS_SKELETON: &str = "animation/skeletons/characters/viewmodel.vnmskel";

/// Parent-space bone transforms of the arms and the weapon skeletons.
#[derive(Debug, Clone, Default)]
pub struct Locals {
    pub arms: Vec<Transform>,
    pub weapon: Vec<Transform>,
}

/// Model-space bone matrices of both skeletons.
pub struct Globals {
    pub arms: Vec<Mat4>,
    pub weapon: Vec<Mat4>,
}

pub struct Rig {
    pub arms: Skeleton,
    pub weapon: Skeleton,
    /// The arms bone the weapon skeleton's roots hang from; `None`: from the model's root.
    attach: Option<usize>,
}

impl Rig {
    /// The skeleton a weapon's view model clips (`folder` under `animation/anims/viewmodel/`)
    /// move it by, hung from the `arms` skeleton.
    pub fn load(vpk: &Vpk, arms: &Skeleton, folder: &str) -> cs2_assets::Result<Self> {
        let weapon = Self::weapon_skeleton(vpk, folder)?;
        // Every weapon the arms skeleton lists hangs from `wpn`; knives are not listed.
        let attach_bone = arms.secondary.iter().find(|s| s.skeleton == weapon.id).map_or("wpn", |s| s.attach_bone.as_str());
        let attach = arms.bone(attach_bone).ok_or_else(|| cs2_assets::Error::NotFound(format!("bone {attach_bone} of {}", arms.id)))?;
        Ok(Self { arms: arms.clone(), weapon, attach: Some(attach) })
    }

    /// A character's skeleton (`body`, in the `arms`' place) holding `weapon`'s: hung from its
    /// `wpn` bone, or where the skeleton lists it (the Dual Berettas' two guns, each in a
    /// hand, from the model's root).
    pub fn held(body: &Skeleton, weapon: Skeleton) -> Self {
        let attach_bone = body.secondary.iter().find(|s| s.skeleton == weapon.id).map_or("wpn", |s| s.attach_bone.as_str());
        Self { attach: body.bone(attach_bone), arms: body.clone(), weapon }
    }

    /// A skeleton by itself (`body`, in the `arms`' place), holding nothing.
    pub fn alone(body: Skeleton) -> Self {
        let nothing = Skeleton { id: String::new(), bones: Vec::new(), parents: Vec::new(), reference: Vec::new(), secondary: Vec::new(), masks: Vec::new() };
        Self { arms: body, weapon: nothing, attach: None }
    }

    /// The skeleton a weapon's view model clips (`folder` under `animation/anims/viewmodel/`)
    /// move it by, which its clips for a character move it by too.
    pub fn weapon_skeleton(vpk: &Vpk, folder: &str) -> cs2_assets::Result<Skeleton> {
        let dir = format!("animation/anims/viewmodel/{folder}/");
        let mut stems: Vec<&str> = vpk.paths().filter_map(|p| p.strip_prefix(dir.as_str())?.strip_suffix(".vnmclip_c")).filter(|s| !s.contains('/')).collect();
        // An idle first: every clip moves the same weapon skeleton.
        stems.sort_by_key(|s| (!s.starts_with("idle"), s.len()));
        let weapon_id = stems
            .iter()
            .find_map(|stem| {
                let clip = read_resource(vpk, &format!("{dir}{stem}.vnmclip")).and_then(|r| Clip::parse(&r)).map_err(|e| log::warn!("CS2 {stem}: {e}")).ok()?;
                clip.secondary.into_iter().map(|c| c.skeleton).find(|s| s.starts_with("animation/skeletons/weapons/"))
            })
            .ok_or_else(|| cs2_assets::Error::NotFound(format!("a weapon skeleton for {dir}")))?;
        Skeleton::parse(&read_resource(vpk, &weapon_id)?)
    }

    /// Both skeletons' reference poses.
    pub fn reference(&self) -> Locals {
        Locals { arms: self.arms.reference.clone(), weapon: self.weapon.reference.clone() }
    }

    /// Both skeletons' bones `time` seconds into `clip`; bones it does not cover keep the
    /// reference pose (an additive clip's: no offset).
    pub fn sample(&self, clip: &Clip, time: f32) -> Locals {
        let mut out = Locals::default();
        sample_into(clip, &self.arms, clip.additive, time, &mut out.arms);
        match clip.secondary.iter().find(|c| c.skeleton == self.weapon.id) {
            Some(weapon) => sample_into(weapon, &self.weapon, clip.additive, time, &mut out.weapon),
            None if clip.additive => out.weapon = vec![ZERO_OFFSET; self.weapon.bones.len()],
            None => out.weapon.clone_from(&self.weapon.reference),
        }
        out
    }

    /// Model-space matrices: the arms from their root, the weapon from the attach bone.
    pub fn globals(&self, locals: &Locals) -> Globals {
        let arms = chain(&self.arms, &locals.arms, Mat4::IDENTITY);
        let base = self.attach.and_then(|a| arms.get(a)).copied().unwrap_or(Mat4::IDENTITY);
        Globals { weapon: chain(&self.weapon, &locals.weapon, base), arms }
    }

    /// Where the character's bone `i` is in the model: one bone's of [`Self::globals`].
    pub fn position(&self, locals: &Locals, i: usize) -> Vec3 {
        model_frame(&self.arms, &locals.arms, i).position
    }
}

/// An additive bone that moves nothing.
const ZERO_OFFSET: Transform = Transform { translation: Vec3::ZERO, scale: 0.0, rotation: Quat::IDENTITY };

fn sample_into(clip: &Clip, skeleton: &Skeleton, additive: bool, time: f32, out: &mut Vec<Transform>) {
    if let Err(e) = clip.sample(time, out) {
        log::warn!("CS2 clip on {}: {e}", skeleton.id);
        out.clear();
    }
    out.truncate(skeleton.bones.len());
    if additive {
        out.resize(skeleton.bones.len(), ZERO_OFFSET);
    } else {
        out.extend_from_slice(skeleton.reference.get(out.len()..).unwrap_or_default());
    }
}

fn matrix(t: &Transform) -> Mat4 {
    Mat4::from_scale_rotation_translation(Vec3::splat(t.scale), t.rotation, t.translation)
}

/// Each bone's parent-space transform chained down from `root` (parents come first).
fn chain(skeleton: &Skeleton, locals: &[Transform], root: Mat4) -> Vec<Mat4> {
    let mut out: Vec<Mat4> = Vec::with_capacity(locals.len());
    for (i, local) in locals.iter().enumerate() {
        let parent = skeleton.parents.get(i).copied().flatten().and_then(|p| out.get(p)).copied().unwrap_or(root);
        out.push(parent * matrix(local));
    }
    out
}

/// A bone's model-space rotation, position and (uniform) scale.
#[derive(Debug, Clone, Copy)]
struct Frame {
    rotation: Quat,
    position: Vec3,
    scale: f32,
}

impl Frame {
    const IDENTITY: Self = Self { rotation: Quat::IDENTITY, position: Vec3::ZERO, scale: 1.0 };

    /// A bone `local` to this one.
    fn then(self, local: Frame) -> Frame {
        Frame { rotation: self.rotation * local.rotation, position: self.position + self.rotation * (local.position * self.scale), scale: self.scale * local.scale }
    }

    /// `child` relative to this one.
    fn local(self, child: Frame) -> Frame {
        let inverse = self.rotation.inverse();
        let scale = if self.scale.abs() > f32::EPSILON { self.scale } else { 1.0 };
        Frame { rotation: inverse * child.rotation, position: inverse * (child.position - self.position) / scale, scale: child.scale / scale }
    }

    fn of(t: &Transform) -> Frame {
        Frame { rotation: t.rotation, position: t.translation, scale: t.scale }
    }

    fn transform(self) -> Transform {
        Transform { translation: self.position, scale: self.scale, rotation: self.rotation }
    }
}

/// Bone `i`'s model frame under `locals`.
fn model_frame(skeleton: &Skeleton, locals: &[Transform], i: usize) -> Frame {
    let local = locals.get(i).map_or(Frame::IDENTITY, Frame::of);
    match skeleton.parents.get(i).copied().flatten() {
        Some(p) => model_frame(skeleton, locals, p).then(local),
        None => local,
    }
}

/// Esoterica's `TwoBoneSolver::Solve` (no chain twist): the effector's parent bends at its
/// hinge and its grandparent turns so the effector reaches `target`'s model transform, `weight`
/// of the way (the target blended from the effector's own), and takes its rotation.
pub fn two_bone_ik(skeleton: &Skeleton, locals: &mut [Transform], effector: usize, target: usize, weight: f32) {
    let parent = |i: usize| skeleton.parents.get(i).copied().flatten();
    let (Some(mid), true) = (parent(effector), target < locals.len() && effector < locals.len()) else { return };
    let Some(top) = parent(mid) else { return };
    let base = parent(top).map_or(Frame::IDENTITY, |p| model_frame(skeleton, locals, p));
    let mut upper = base.then(Frame::of(&locals[top]));
    let mut lower = upper.then(Frame::of(&locals[mid]));
    let mut end = lower.then(Frame::of(&locals[effector]));
    let mut goal = model_frame(skeleton, locals, target);
    if weight < 1.0 {
        goal = Frame { rotation: end.rotation.slerp(goal.rotation, weight), position: end.position.lerp(goal.position, weight), scale: end.scale };
    }
    let (v1, v2, wanted) = (lower.position - upper.position, end.position - lower.position, goal.position - upper.position);
    let (l1, l2, lw) = (v1.length(), v2.length(), wanted.length());
    if l1 < 1.0e-5 || l2 < 1.0e-5 {
        return;
    }
    let (n1, n2) = (v1 / l1, v2 / l2);
    let theta = (-n1.dot(n2)).clamp(-1.0, 1.0).acos();
    let desired = ((l1 * l1 + l2 * l2 - lw * lw) / (2.0 * l1 * l2)).clamp(-1.0, 1.0).acos();
    // The hinge: the plane the two bones bend in (a straight chain bends about its own left).
    let axis = n2.cross(n1);
    let axis = if axis.length_squared() > 1.0e-10 { axis.normalize() } else { lower.rotation * Vec3::Y };
    let end_in_lower = lower.local(end);
    lower.rotation = Quat::from_axis_angle(axis, desired - theta) * lower.rotation;
    end = lower.then(end_in_lower);
    let lower_in_upper = upper.local(lower);
    let reach = end.position - upper.position;
    if reach.length_squared() > 1.0e-10 && lw > 1.0e-5 {
        upper.rotation = Quat::from_rotation_arc(reach.normalize(), wanted / lw) * upper.rotation;
    }
    lower = upper.then(lower_in_upper);
    end = lower.then(end_in_lower);
    end.rotation = goal.rotation;
    locals[effector] = lower.local(end).transform();
    locals[mid] = upper.local(lower).transform();
    locals[top] = base.local(upper).transform();
}

/// `CNmChainLookatNode`'s: the chain of `shares.len()` bones down to `effector` turned so that the
/// effector's `forward` axis (in its own space) looks at `target` (model space), `weight` of the
/// way: from the chain's root down each bone takes its share of the turn still left
/// [INFERENCE: how CS2 shares it is not decompiled].
pub fn chain_lookat(skeleton: &Skeleton, locals: &mut [Transform], effector: usize, forward: Vec3, target: Vec3, shares: &[f32], weight: f32) {
    let parent = |i: usize| skeleton.parents.get(i).copied().flatten();
    if effector >= locals.len() {
        return;
    }
    let mut chain: Vec<usize> = std::iter::successors(Some(effector), |&b| parent(b)).take(shares.len()).collect();
    chain.reverse();
    let mut left: f32 = shares.iter().sum();
    for (&bone, &share) in chain.iter().zip(shares) {
        let end = model_frame(skeleton, locals, effector);
        let (Some(looks), Some(wanted), true) = ((end.rotation * forward).try_normalize(), (target - end.position).try_normalize(), left > 0.0) else { return };
        let turn = Quat::IDENTITY.slerp(Quat::from_rotation_arc(looks, wanted), (share / left).clamp(0.0, 1.0) * weight);
        left -= share;
        let base = parent(bone).map_or(Frame::IDENTITY, |p| model_frame(skeleton, locals, p));
        let own = base.then(Frame::of(&locals[bone]));
        locals[bone] = base.local(Frame { rotation: turn * own.rotation, ..own }).transform();
    }
}

/// `CNmSnapWeaponTask` (client.dll `sub_180703B50`): the weapon's root bone (`wpn`) moved under
/// its parent so the weapon's right-hand bone (`wpnHand_R`, below it) sits on the right hand
/// (`hand_R`); with `left_hand`, the left hand's two-bone chain then reaching the weapon's
/// left-hand bone (`hand_L` to `wpnHand_L`) fully. A skeleton without those bones is left as
/// it is.
pub fn snap_weapon(skeleton: &Skeleton, locals: &mut [Transform], left_hand: bool) {
    let (Some(wpn), Some(grip), Some(hand)) = (skeleton.bone("wpn"), skeleton.bone("wpnHand_R"), skeleton.bone("hand_R")) else { return };
    let is_below = |mut b: usize| loop {
        match skeleton.parents.get(b).copied().flatten() {
            Some(p) if p == wpn => break true,
            Some(p) => b = p,
            None => break false,
        }
    };
    if wpn >= locals.len() || !is_below(grip) {
        return;
    }
    // The weapon kept as it is relative to its grip, the grip put on the hand.
    let held = model_frame(skeleton, locals, grip).local(model_frame(skeleton, locals, wpn));
    let snapped = model_frame(skeleton, locals, hand).then(held);
    let parent = skeleton.parents.get(wpn).copied().flatten().map_or(Frame::IDENTITY, |p| model_frame(skeleton, locals, p));
    locals[wpn] = parent.local(snapped).transform();
    if left_hand && let (Some(left), Some(left_grip)) = (skeleton.bone("hand_L"), skeleton.bone("wpnHand_L")) {
        two_bone_ik(skeleton, locals, left, left_grip, 1.0);
    }
}

/// A model's bones bound to a skeleton by name: bones the skeleton animates follow it, the rest
/// keep their bind pose under their parent until the model's twist constraints turn them.
#[derive(Debug)]
pub struct Binding {
    bones: Vec<BoundBone>,
    twists: Vec<TiltTwist>,
}

#[derive(Debug)]
struct BoundBone {
    source: Option<usize>,
    parent: Option<usize>,
    bind_local: Mat4,
    inverse_bind: Mat4,
}

impl Binding {
    pub fn new(model_bones: &[Bone], constraints: &[Constraint], skeleton: &Skeleton) -> Self {
        let mut bind: Vec<Mat4> = Vec::with_capacity(model_bones.len());
        let mut bones = Vec::with_capacity(model_bones.len());
        for b in model_bones {
            let [x, y, z, w] = b.rotation;
            let local = Mat4::from_rotation_translation(Quat::from_xyzw(x, y, z, w).normalize(), Vec3::from(b.position));
            let global = b.parent.and_then(|p| bind.get(p)).copied().unwrap_or(Mat4::IDENTITY) * local;
            bind.push(global);
            bones.push(BoundBone { source: skeleton.bone(&b.name), parent: b.parent, bind_local: local, inverse_bind: global.inverse() });
        }
        Self { bones, twists: twist::resolve(model_bones, constraints) }
    }

    /// Every model bone in model space for skeleton matrices `globals`, twist constraints
    /// applied.
    pub fn pose(&mut self, globals: &[Mat4]) -> Vec<Mat4> {
        let mut posed: Vec<Mat4> = Vec::with_capacity(self.bones.len());
        for b in &self.bones {
            let g = match b.source.and_then(|s| globals.get(s)) {
                Some(&g) => g,
                None => b.parent.and_then(|p| posed.get(p)).copied().unwrap_or(Mat4::IDENTITY) * b.bind_local,
            };
            posed.push(g);
        }
        for t in &mut self.twists {
            t.evaluate(&mut posed);
        }
        posed
    }

    /// The skinning matrices (bind pose to `posed`).
    pub fn skin(&self, posed: &[Mat4]) -> Vec<Mat4> {
        posed.iter().zip(&self.bones).map(|(g, b)| *g * b.inverse_bind).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skeleton(bones: &[(&str, Option<usize>, Vec3)]) -> Skeleton {
        Skeleton {
            id: "s".to_owned(),
            bones: bones.iter().map(|b| b.0.to_owned()).collect(),
            parents: bones.iter().map(|b| b.1).collect(),
            reference: bones.iter().map(|b| Transform { translation: b.2, ..Transform::IDENTITY }).collect(),
            secondary: Vec::new(),
            masks: Vec::new(),
        }
    }

    #[test]
    fn unanimated_model_bones_follow_their_animated_parent() {
        let skel = skeleton(&[("root", None, Vec3::ZERO), ("hand", Some(0), Vec3::X)]);
        let bone = |name: &str, parent, x: f32| Bone { name: name.to_owned(), parent, position: [x, 0.0, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] };
        // The model's "tip" is not in the skeleton: it rides on "hand".
        let model = [bone("root", None, 0.0), bone("hand", Some(0), 1.0), bone("tip", Some(1), 2.0)];
        let mut binding = Binding::new(&model, &[], &skel);
        let mut locals = skel.reference.clone();
        locals[1].translation = Vec3::new(1.0, 5.0, 0.0);
        let globals = chain(&skel, &locals, Mat4::IDENTITY);
        let posed = binding.pose(&globals);
        let palette = binding.skin(&posed);
        // A vertex at the tip's bind position (x = 3) moves with the hand: up by 5.
        let moved = palette[2].transform_point3(Vec3::new(3.0, 0.0, 0.0));
        assert!(moved.abs_diff_eq(Vec3::new(3.0, 5.0, 0.0), 1e-5), "{moved}");
        // In the bind pose every bone's matrix is the identity.
        let rest_posed = binding.pose(&chain(&skel, &skel.reference, Mat4::IDENTITY));
        let rest = binding.skin(&rest_posed);
        assert!(rest.iter().all(|m| m.abs_diff_eq(Mat4::IDENTITY, 1e-5)));
    }

    #[test]
    fn two_bone_ik_puts_the_hand_on_its_target() {
        // Shoulder at the origin, elbow 1 along X, hand 1 further; the target bone hangs off the
        // root beside the arm (as the weapon's hand bones do), within reach of the hand.
        let skel = skeleton(&[
            ("root", None, Vec3::ZERO),
            ("shoulder", Some(0), Vec3::ZERO),
            ("elbow", Some(1), Vec3::X),
            ("hand", Some(2), Vec3::X),
            ("grip", Some(0), Vec3::new(1.0, 1.0, 0.0)),
        ]);
        let mut locals = skel.reference.clone();
        locals[4].rotation = Quat::from_rotation_z(0.5);
        two_bone_ik(&skel, &mut locals, 3, 4, 1.0);
        let hand = model_frame(&skel, &locals, 3);
        let grip = model_frame(&skel, &locals, 4);
        assert!(hand.position.abs_diff_eq(grip.position, 1e-4), "{} vs {}", hand.position, grip.position);
        assert!(hand.rotation.abs_diff_eq(grip.rotation, 1e-4));
        // The bones keep their lengths.
        assert!((locals[2].translation.length() - 1.0).abs() < 1e-4 && (locals[3].translation.length() - 1.0).abs() < 1e-4);
        // At no weight nothing moves.
        let mut still = skel.reference.clone();
        two_bone_ik(&skel, &mut still, 3, 4, 0.0);
        assert!(model_frame(&skel, &still, 3).position.abs_diff_eq(Vec3::new(2.0, 0.0, 0.0), 1e-4));
    }

    #[test]
    fn a_neck_turns_the_head_to_what_it_looks_at_each_bone_a_share() {
        // Three bones up a neck, the head's forward along its own X.
        let skel = skeleton(&[("root", None, Vec3::ZERO), ("low", Some(0), Vec3::Z * 5.0), ("high", Some(1), Vec3::Z * 2.0), ("head", Some(2), Vec3::Z * 2.0)]);
        let target = Vec3::new(3.0, 40.0, 20.0);
        let looks = |locals: &[Transform]| {
            let head = model_frame(&skel, locals, 3);
            (head.rotation * Vec3::X).dot((target - head.position).normalize())
        };
        let mut locals = skel.reference.clone();
        chain_lookat(&skel, &mut locals, 3, Vec3::X, target, &[1.0 / 3.0; 3], 1.0);
        assert!(looks(&locals) > 0.9999, "{}", looks(&locals));
        let turned: Vec<f32> = locals.iter().zip(&skel.reference).map(|(a, b)| a.rotation.angle_between(b.rotation).to_degrees()).collect();
        assert!(turned[0] < 0.1 && turned[1..].iter().all(|t| (15.0..45.0).contains(t)), "{turned:?}");
        // Half of the way, and none of it.
        let mut half = skel.reference.clone();
        chain_lookat(&skel, &mut half, 3, Vec3::X, target, &[1.0 / 3.0; 3], 0.5);
        assert!(looks(&half) > looks(&skel.reference) + 0.1 && looks(&half) < 0.99);
        let mut still = skel.reference.clone();
        chain_lookat(&skel, &mut still, 3, Vec3::X, target, &[1.0 / 3.0; 3], 0.0);
        assert!(still.iter().zip(&skel.reference).all(|(a, b)| a.rotation.angle_between(b.rotation) < 1e-3));
    }

    #[test]
    fn a_snapped_weapon_lies_in_the_right_hand_and_keeps_its_shape() {
        // The weapon's grips hang off `wpn` (under the pivot) away from the turned right hand.
        let skel = skeleton(&[
            ("root_motion", None, Vec3::ZERO),
            ("hand_R", Some(0), Vec3::new(10.0, -3.0, 40.0)),
            ("wpnPivot", Some(0), Vec3::new(0.0, 0.0, 30.0)),
            ("wpn", Some(2), Vec3::new(5.0, 0.0, 0.0)),
            ("wpnHand_R", Some(3), Vec3::new(1.0, 2.0, 0.0)),
            ("wpnHand_L", Some(3), Vec3::new(8.0, 0.0, 1.0)),
        ]);
        let mut locals = skel.reference.clone();
        locals[1].rotation = Quat::from_rotation_y(0.7) * Quat::from_rotation_z(-0.4);
        locals[3].rotation = Quat::from_rotation_x(0.3);
        let grips_apart = |l: &[Transform]| model_frame(&skel, l, 4).local(model_frame(&skel, l, 5));
        let before = grips_apart(&locals);
        snap_weapon(&skel, &mut locals, false);
        let (hand, grip) = (model_frame(&skel, &locals, 1), model_frame(&skel, &locals, 4));
        assert!(grip.position.abs_diff_eq(hand.position, 1e-4), "{} vs {}", grip.position, hand.position);
        assert!(grip.rotation.abs_diff_eq(hand.rotation, 1e-4));
        let after = grips_apart(&locals);
        assert!(after.position.abs_diff_eq(before.position, 1e-4) && after.rotation.abs_diff_eq(before.rotation, 1e-4), "the weapon moves whole");
        // Only `wpn` moves: the pivot keeps its place.
        assert_eq!(locals[2], skel.reference[2]);
    }
}
