//! A CS2 agent posed from a 1.6 player model's bones: each CS2 bone named for a 1.6 one turns
//! with it and the main joints sit where the 1.6 joints are (so the body is where the 1.6
//! hitboxes are), the agent scaled down to the 1.6 model's height. The two skeletons rest in
//! different poses (1.6: a T-pose facing -Y; CS2: an A-pose facing +X), so each pair of bones is
//! matched through a frame both build alike in their own rest pose: along the bone toward the
//! next joint of its chain, turned to the body's front. The feet are matched as they stand:
//! both rest with their soles flat on the ground, whatever the slope from ankle to toes (1.6:
//! 54° down; an agent: 29°), so their frames go by where the toes head along the ground, and
//! the agent's ankle sits as far over the 1.6 sole as it is over its own (not at the 1.6 ankle,
//! which is higher), its toes where its own foot puts them; the shin over it is turned to that
//! ankle and drawn out along its length to end at it, so the trouser leg (the shin's) comes
//! down to the shoe (the foot's). The other CS2 bones (twists, finger tips and roots, gear)
//! follow their parent as they rest on it.

use cs2_assets::mesh::Bone;
use glam::{Mat3, Mat4, Quat, Vec3};
use gs_studio::anim::{Mat3x4, angle_quaternion, concat, quaternion_matrix};
use gs_studio::model::StudioModel;

/// A CS2 bone, the 1.6 bone it turns with, the CS2 and 1.6 joints its frame points at (`None`:
/// along its parent's), whether it sits at the 1.6 joint, and whether it is of a foot (its
/// frame along the ground and turned to the body's up; placed, it stands on the 1.6 sole).
struct Pair {
    cs2: &'static str,
    gs: &'static str,
    toward: Option<(&'static str, &'static str)>,
    placed: bool,
    foot: bool,
}

const fn pair(cs2: &'static str, gs: &'static str, toward: Option<(&'static str, &'static str)>, placed: bool) -> Pair {
    Pair { cs2, gs, toward, placed, foot: false }
}

const PAIRS: &[Pair] = &[
    pair("pelvis", "Bip01 Pelvis", Some(("spine_0", "Bip01 Spine")), true),
    pair("spine_0", "Bip01 Spine", Some(("spine_1", "Bip01 Spine1")), true),
    pair("spine_1", "Bip01 Spine1", Some(("spine_2", "Bip01 Spine2")), true),
    pair("spine_2", "Bip01 Spine2", Some(("spine_3", "Bip01 Spine3")), true),
    pair("spine_3", "Bip01 Spine3", Some(("neck_0", "Bip01 Neck")), true),
    pair("neck_0", "Bip01 Neck", Some(("head_0", "Bip01 Head")), true),
    pair("head_0", "Bip01 Head", None, true),
    pair("clavicle_L", "Bip01 L Clavicle", Some(("arm_upper_L", "Bip01 L UpperArm")), true),
    pair("arm_upper_L", "Bip01 L UpperArm", Some(("arm_lower_L", "Bip01 L Forearm")), true),
    pair("arm_lower_L", "Bip01 L Forearm", Some(("hand_L", "Bip01 L Hand")), true),
    pair("hand_L", "Bip01 L Hand", Some(("finger_middle_0_L", "Bip01 L Finger1")), true),
    pair("finger_thumb_0_L", "Bip01 L Finger0", Some(("finger_thumb_1_L", "Bip01 L Finger01")), false),
    pair("finger_thumb_1_L", "Bip01 L Finger01", None, false),
    pair("finger_index_0_L", "Bip01 L Finger1", Some(("finger_index_1_L", "Bip01 L Finger11")), false),
    pair("finger_index_1_L", "Bip01 L Finger11", None, false),
    pair("finger_middle_0_L", "Bip01 L Finger1", Some(("finger_middle_1_L", "Bip01 L Finger11")), false),
    pair("finger_middle_1_L", "Bip01 L Finger11", None, false),
    pair("finger_ring_0_L", "Bip01 L Finger1", Some(("finger_ring_1_L", "Bip01 L Finger11")), false),
    pair("finger_ring_1_L", "Bip01 L Finger11", None, false),
    pair("finger_pinky_0_L", "Bip01 L Finger1", Some(("finger_pinky_1_L", "Bip01 L Finger11")), false),
    pair("finger_pinky_1_L", "Bip01 L Finger11", None, false),
    pair("clavicle_R", "Bip01 R Clavicle", Some(("arm_upper_R", "Bip01 R UpperArm")), true),
    pair("arm_upper_R", "Bip01 R UpperArm", Some(("arm_lower_R", "Bip01 R Forearm")), true),
    pair("arm_lower_R", "Bip01 R Forearm", Some(("hand_R", "Bip01 R Hand")), true),
    pair("hand_R", "Bip01 R Hand", Some(("finger_middle_0_R", "Bip01 R Finger1")), true),
    pair("finger_thumb_0_R", "Bip01 R Finger0", Some(("finger_thumb_1_R", "Bip01 R Finger01")), false),
    pair("finger_thumb_1_R", "Bip01 R Finger01", None, false),
    pair("finger_index_0_R", "Bip01 R Finger1", Some(("finger_index_1_R", "Bip01 R Finger11")), false),
    pair("finger_index_1_R", "Bip01 R Finger11", None, false),
    pair("finger_middle_0_R", "Bip01 R Finger1", Some(("finger_middle_1_R", "Bip01 R Finger11")), false),
    pair("finger_middle_1_R", "Bip01 R Finger11", None, false),
    pair("finger_ring_0_R", "Bip01 R Finger1", Some(("finger_ring_1_R", "Bip01 R Finger11")), false),
    pair("finger_ring_1_R", "Bip01 R Finger11", None, false),
    pair("finger_pinky_0_R", "Bip01 R Finger1", Some(("finger_pinky_1_R", "Bip01 R Finger11")), false),
    pair("finger_pinky_1_R", "Bip01 R Finger11", None, false),
    pair("leg_upper_L", "Bip01 L Thigh", Some(("leg_lower_L", "Bip01 L Calf")), true),
    pair("leg_lower_L", "Bip01 L Calf", Some(("ankle_L", "Bip01 L Foot")), true),
    Pair { cs2: "ankle_L", gs: "Bip01 L Foot", toward: Some(("ball_L", "Bip01 L Toe0")), placed: true, foot: true },
    Pair { cs2: "ball_L", gs: "Bip01 L Toe0", toward: None, placed: false, foot: true },
    pair("leg_upper_R", "Bip01 R Thigh", Some(("leg_lower_R", "Bip01 R Calf")), true),
    pair("leg_lower_R", "Bip01 R Calf", Some(("ankle_R", "Bip01 R Foot")), true),
    Pair { cs2: "ankle_R", gs: "Bip01 R Foot", toward: Some(("ball_R", "Bip01 R Toe0")), placed: true, foot: true },
    Pair { cs2: "ball_R", gs: "Bip01 R Toe0", toward: None, placed: false, foot: true },
];

/// The bones whose rest height (head over foot) scales the agent to the 1.6 model.
const HEIGHT: [(&str, &str); 2] = [("head_0", "Bip01 Head"), ("ankle_L", "Bip01 L Foot")];

/// How a CS2 bone is posed.
#[derive(Debug, Clone, Copy)]
enum Drive {
    /// Turned as 1.6 bone `source` by `offset` (in that bone's space), at its joint moved by
    /// `shift` (in that bone's space) or (`placed` false) where its parent puts it; with
    /// `reach`, turned on and drawn out along its length to end where that joint is.
    Mapped { source: usize, offset: Quat, placed: bool, shift: Vec3, local: Vec3, reach: Option<Reach> },
    /// On its parent as it rests there (its offset scaled).
    Follow { local: Mat4 },
}

/// The joint a bone ends at, where that is not where its own length ends: the 1.6 bone the
/// joint sits by and its shift (in that bone's space), and the bone's length to it at rest
/// and its way there (in the bone's own space).
#[derive(Debug, Clone, Copy)]
struct Reach {
    source: usize,
    shift: Vec3,
    length: f32,
    along: Vec3,
}

/// A CS2 skeleton posed from one 1.6 player model's.
#[derive(Debug, Clone)]
pub(crate) struct Retarget {
    drives: Vec<Drive>,
    parents: Vec<Option<usize>>,
    inverse_bind: Vec<Mat4>,
    scale: f32,
    /// The 1.6 head's bone and how high over the ground it rests.
    head: (usize, f32),
}

impl Retarget {
    /// Matches `bones` (a CS2 agent's, parents first) to `model`'s; `None` when either lacks
    /// the bones that measure their heights (pairs missing a bone are left to follow).
    pub(crate) fn new(bones: &[Bone], model: &StudioModel) -> Option<Self> {
        let cs2_rest = cs2_render::models::bind_pose(bones);
        let gs_rest = gs_rest(model);
        let cs2 = |name: &str| bones.iter().position(|b| b.name == name);
        let gs = |name: &str| model.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
        let cs2_at = |name: &str| cs2(name).map(|i| cs2_rest[i].w_axis.truncate());
        let gs_at = |name: &str| gs(name).map(|i| column(&gs_rest[i], 3));
        let [(cs2_head, gs_head), (cs2_foot, gs_foot)] = HEIGHT;
        let scale = (gs_at(gs_head)?.z - gs_at(gs_foot)?.z) / (cs2_at(cs2_head)?.z - cs2_at(cs2_foot)?.z);
        let head = (gs(gs_head)?, gs_at(gs_head)?.z);
        // The bodies' fronts in their rest poses: CS2 faces +X; the 1.6 model faces where its
        // toes point (-Y), its left (+X) square to it.
        let (cs2_front, gs_front, up) = (Vec3::X, Vec3::NEG_Y, Vec3::Z);
        let mut drives: Vec<Drive> = bones
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let parent = b.parent.and_then(|p| cs2_rest.get(p)).copied().unwrap_or(Mat4::IDENTITY);
                let local = parent.inverse() * cs2_rest[i];
                Drive::Follow { local: scaled(local, scale) }
            })
            .collect();
        for p in PAIRS {
            let (Some(c), Some(g)) = (cs2(p.cs2), gs(p.gs)) else { continue };
            let along = |toward: Option<(&str, &str)>, cs2_parent: Option<usize>, gs_parent: Option<usize>| -> Option<(Vec3, Vec3)> {
                match toward {
                    Some((ct, gt)) => Some((cs2_at(ct)? - cs2_rest[c].w_axis.truncate(), gs_at(gt)? - column(&gs_rest[g], 3))),
                    None => Some((cs2_rest[c].w_axis.truncate() - cs2_rest[cs2_parent?].w_axis.truncate(), column(&gs_rest[g], 3) - column(&gs_rest[gs_parent?], 3))),
                }
            };
            let gs_parent = usize::try_from(model.bones[g].parent).ok();
            let Some((cs2_dir, gs_dir)) = along(p.toward, bones[c].parent, gs_parent) else { continue };
            // A foot's frame lies on the ground both rest on.
            let (cs2_dir, gs_dir, cs2_side, gs_side) =
                if p.foot { (cs2_dir.reject_from_normalized(up), gs_dir.reject_from_normalized(up), up, up) } else { (cs2_dir, gs_dir, cs2_front, gs_front) };
            let (Some(cs2_frame), Some(gs_frame)) = (frame(cs2_dir, cs2_side), frame(gs_dir, gs_side)) else { continue };
            let cs2_turn = Quat::from_mat4(&cs2_rest[c]).normalize();
            let gs_turn = Quat::from_mat3(&rotation(&gs_rest[g])).normalize();
            let offset = (gs_turn.inverse() * gs_frame * cs2_frame.inverse() * cs2_turn).normalize();
            let parent = bones[c].parent.and_then(|p| cs2_rest.get(p)).copied().unwrap_or(Mat4::IDENTITY);
            let local = (parent.inverse() * cs2_rest[c]).w_axis.truncate() * scale;
            // A foot's joint as high over the ground (Z 0 in both rests) as its own, scaled.
            let lift = if p.foot { cs2_rest[c].w_axis.z * scale - column(&gs_rest[g], 3).z } else { 0.0 };
            let shift = gs_turn.inverse() * Vec3::new(0.0, 0.0, lift);
            drives[c] = Drive::Mapped { source: g, offset, placed: p.placed, shift, local, reach: None };
        }
        // A bone whose chain goes on to a joint moved off the 1.6 one's place ends there.
        for p in PAIRS {
            let Some((next, _)) = p.toward else { continue };
            let (Some(c), Some(n)) = (cs2(p.cs2), cs2(next)) else { continue };
            let Drive::Mapped { source, shift, placed: true, .. } = drives[n] else { continue };
            let to_next = cs2_rest[c].inverse().transform_point3(cs2_rest[n].w_axis.truncate());
            if shift == Vec3::ZERO || to_next.length() < 1e-4 {
                continue;
            }
            if let Drive::Mapped { reach, .. } = &mut drives[c] {
                *reach = Some(Reach { source, shift, length: to_next.length() * scale, along: to_next.normalize() });
            }
        }
        let inverse_bind = cs2_rest.iter().map(Mat4::inverse).collect();
        Some(Self { drives, parents: bones.iter().map(|b| b.parent).collect(), inverse_bind, scale, head })
    }

    /// Where the eyes of the 1.6 model posed as `posed` are, were they as high over its
    /// resting head's joint as `height` (over the ground) is.
    pub(crate) fn eyes(&self, posed: &[Mat3x4], height: f32) -> Option<Vec3> {
        let (bone, rest) = self.head;
        Some(column(posed.get(bone)?, 3) + Vec3::new(0.0, 0.0, height - rest))
    }

    /// The agent's skinning matrices (bind pose into the world) for the 1.6 model's bones
    /// `posed` (in the world, as the engine set them up).
    pub(crate) fn palette(&self, posed: &[Mat3x4]) -> Vec<Mat4> {
        let mut world: Vec<Mat4> = Vec::with_capacity(self.drives.len());
        for (i, drive) in self.drives.iter().enumerate() {
            let parent = self.parents[i].and_then(|p| world.get(p)).copied().unwrap_or(Mat4::IDENTITY);
            let m = match *drive {
                Drive::Follow { local } => parent * local,
                Drive::Mapped { source, offset, placed, shift, local, reach } => match posed.get(source) {
                    Some(bone) => {
                        let turn = Quat::from_mat3(&rotation(bone)).normalize() * offset;
                        let at = if placed { column(bone, 3) + rotation(bone) * shift } else { parent.transform_point3(local) };
                        match reach.and_then(|r| Some((r, posed.get(r.source)?))) {
                            Some((r, end)) => {
                                let to = column(end, 3) + rotation(end) * r.shift - at;
                                let turn = (Quat::from_rotation_arc(turn * r.along, to.normalize_or(turn * r.along)) * turn).normalize();
                                // Longer along its own length alone.
                                let k = to.length() / r.length - 1.0;
                                let longer = Mat3::IDENTITY + Mat3::from_cols(r.along * (r.along.x * k), r.along * (r.along.y * k), r.along * (r.along.z * k));
                                Mat4::from_rotation_translation(turn, at) * Mat4::from_mat3(longer)
                            }
                            None => Mat4::from_rotation_translation(turn, at),
                        }
                    }
                    None => parent,
                },
            };
            world.push(m);
        }
        let scale = Mat4::from_scale(Vec3::splat(self.scale));
        world.iter().zip(&self.inverse_bind).map(|(w, inv)| *w * scale * *inv).collect()
    }
}

/// `local` with its offset scaled.
fn scaled(local: Mat4, scale: f32) -> Mat4 {
    let mut m = local;
    m.w_axis = (local.w_axis.truncate() * scale).extend(1.0);
    m
}

/// The frame along `along`, its second axis toward `side` (square to it).
fn frame(along: Vec3, side: Vec3) -> Option<Quat> {
    let x = along.try_normalize()?;
    let y = side.reject_from_normalized(x).try_normalize()?;
    Some(Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y))).normalize())
}

/// Each 1.6 bone's reference pose (its default position and angles) in model space.
pub(crate) fn gs_rest(model: &StudioModel) -> Vec<Mat3x4> {
    let mut out: Vec<Mat3x4> = Vec::with_capacity(model.bones.len());
    for b in &model.bones {
        let v = b.value;
        let local = quaternion_matrix(angle_quaternion([v[3], v[4], v[5]]), [v[0], v[1], v[2]]);
        let parent = usize::try_from(b.parent).ok().and_then(|p| out.get(p)).copied();
        out.push(parent.map_or(local, |p| concat(&p, &local)));
    }
    out
}

fn rotation(m: &Mat3x4) -> Mat3 {
    Mat3::from_cols(column(m, 0), column(m, 1), column(m, 2))
}

fn column(m: &Mat3x4, j: usize) -> Vec3 {
    Vec3::new(m[0][j], m[1][j], m[2][j])
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use gs_studio::model::Bone as GsBone;

    fn gs_bone(name: &str, parent: i32, at: [f32; 3]) -> GsBone {
        GsBone { name: name.into(), parent, controller: [-1; 6], value: [at[0], at[1], at[2], 0.0, 0.0, 0.0], scale: [1.0; 6] }
    }

    fn cs2_bone(name: &str, parent: Option<usize>, at: [f32; 3]) -> Bone {
        Bone { name: name.into(), parent, position: at, rotation: [0.0, 0.0, 0.0, 1.0] }
    }

    /// A 1.6 model's skeleton: the pelvis, head and left leg, resting straight (facing -Y).
    fn gs_model() -> StudioModel {
        StudioModel {
            name: "test.mdl".into(),
            eyeposition: [0.0; 3],
            min: [0.0; 3],
            max: [0.0; 3],
            bbmin: [0.0; 3],
            bbmax: [0.0; 3],
            flags: 0,
            bones: vec![
                gs_bone("Bip01 Pelvis", -1, [0.0, 0.0, 36.0]),
                gs_bone("Bip01 Head", 0, [0.0, 0.0, 24.0]),
                gs_bone("Bip01 L Thigh", 0, [4.0, 0.0, 0.0]),
                gs_bone("Bip01 L Calf", 2, [0.0, 0.0, -16.0]),
                gs_bone("Bip01 L Foot", 3, [0.0, 0.0, -15.0]),
                gs_bone("Bip01 L Toe0", 4, [0.0, -4.0, -5.0]),
            ],
            controllers: Vec::new(),
            hitboxes: Vec::new(),
            sequences: Vec::new(),
            seqgroups: Vec::new(),
            bodyparts: Vec::new(),
            attachments: Vec::new(),
            textures: Vec::new(),
            skins: Vec::new(),
            data: Arc::from([]),
            group_data: Vec::new(),
        }
    }

    /// An agent's: taller, facing +X, its leg on +Y.
    fn cs2_bones() -> Vec<Bone> {
        vec![
            cs2_bone("pelvis", None, [0.0, 0.0, 42.0]),
            cs2_bone("head_0", Some(0), [0.0, 0.0, 28.0]),
            cs2_bone("leg_upper_L", Some(0), [0.0, 4.0, -3.0]),
            cs2_bone("leg_lower_L", Some(2), [0.0, 0.0, -18.0]),
            cs2_bone("ankle_L", Some(3), [0.0, 0.0, -17.0]),
            cs2_bone("ball_L", Some(4), [5.0, 0.0, -3.0]),
        ]
    }

    fn mat(turn: Quat, at: Vec3) -> Mat3x4 {
        let m = Mat4::from_rotation_translation(turn, at);
        [0, 1, 2].map(|i| [m.x_axis[i], m.y_axis[i], m.z_axis[i], m.w_axis[i]])
    }

    #[test]
    fn the_agents_leg_follows_a_raised_1_6_leg_to_its_joints() {
        let model = gs_model();
        let retarget = Retarget::new(&cs2_bones(), &model).unwrap();
        // The thigh raised straight ahead (-Y in the 1.6 model's rest): the knee 16 ahead of
        // the hip, the foot 31 ahead.
        let raise = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        let posed = [
            mat(Quat::IDENTITY, Vec3::new(0.0, 0.0, 36.0)),
            mat(Quat::IDENTITY, Vec3::new(0.0, 0.0, 60.0)),
            mat(raise, Vec3::new(4.0, 0.0, 36.0)),
            mat(raise, Vec3::new(4.0, -16.0, 36.0)),
            mat(raise, Vec3::new(4.0, -31.0, 36.0)),
            mat(raise, Vec3::new(4.0, -36.0, 40.0)),
        ];
        let palette = retarget.palette(&posed);
        // A point halfway down its shin goes halfway from the knee to its ankle, ahead along
        // the raised shin (the ankle 5 scaled over the sole the 1.6 foot's joint is 5 over).
        let shin = palette[3].transform_point3(Vec3::new(0.0, 4.0, 12.5));
        let ankle = Vec3::new(4.0, -36.0 + 4.0 * 55.0 / 66.0, 36.0);
        let expected = Vec3::new(4.0, -16.0, 36.0).lerp(ankle, 0.5);
        assert!(shin.distance(expected) < 1e-3, "on the raised shin: {shin:?}, not {expected:?}");
        // Its sole (the ground under its ankle and under its toes, as bound) faces ahead as
        // the 1.6 sole does, 5 off the 1.6 foot's joint: the toes straight over the heel.
        let heel = palette[4].transform_point3(Vec3::new(0.0, 4.0, 0.0));
        let toes = palette[5].transform_point3(Vec3::new(5.0, 4.0, 0.0));
        assert!(heel.distance(Vec3::new(4.0, -36.0, 36.0)) < 1e-3, "the heel on the raised sole: {heel:?}");
        assert!(toes.distance(Vec3::new(4.0, -36.0, 36.0 + 5.0 * 55.0 / 66.0)) < 1e-3, "the toes on the raised sole: {toes:?}");
    }

    #[test]
    fn the_agent_stands_on_the_ground_the_1_6_model_rests_on() {
        let model = gs_model();
        let retarget = Retarget::new(&cs2_bones(), &model).unwrap();
        let palette = retarget.palette(&gs_rest(&model));
        // The 1.6 ankle is 5 over the ground and its toes slope steeply down to it; the
        // agent's, 4 over it (scaled: 3.33), with a longer, flatter foot. Its sole stays down.
        let heel = palette[4].transform_point3(Vec3::new(0.0, 4.0, 0.0));
        let toes = palette[5].transform_point3(Vec3::new(5.0, 4.0, 0.0));
        assert!(heel.z.abs() < 1e-3 && toes.z.abs() < 1e-3, "the sole on the ground: {heel:?}, {toes:?}");
        assert!((toes - heel).normalize().distance(Vec3::NEG_Y) < 1e-3, "the toes ahead: {heel:?}, {toes:?}");
        // The shin comes down to that ankle: what is bound at the ankle goes to one place by
        // the shin and by the foot (a trouser leg's hem meets the shoe).
        let (by_shin, by_foot) = (palette[3].transform_point3(Vec3::new(0.0, 4.0, 4.0)), palette[4].transform_point3(Vec3::new(0.0, 4.0, 4.0)));
        assert!(by_shin.distance(by_foot) < 1e-3, "the shin ends at the ankle: {by_shin:?}, {by_foot:?}");
    }

    #[test]
    fn a_skeleton_without_the_height_bones_is_not_matched() {
        let mut bones = cs2_bones();
        bones.retain(|b| b.name != "head_0");
        assert!(Retarget::new(&bones, &gs_model()).is_none());
    }
}
