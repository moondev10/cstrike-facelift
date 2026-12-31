//! A CS2 character bound in another pose, bound anew as CS2's characters are: standing, its arms at
//! its sides. CS2's hostage is bound as it only ever is, kneeling with its hands behind its back:
//! matched to a standing model's rest its bones would mean nothing, and its knees, skinned 130°
//! from where they are bound, would fold up to nothing. Its bones have the names and the axes of
//! CS2's characters' skeleton, so they are turned as that one's reference pose has them; its
//! vertices go with them (blended as dual quaternions, which keep a bent limb's thickness), and its
//! cloth is opened where it lay on itself ([`crate::unfold`]).

use std::collections::HashMap;

use cs2_assets::Skeleton;
use cs2_assets::mesh::{Bone, Mesh, Model, Vertex};
use cs2_render::models::bind_pose;
use glam::{Mat4, Quat, Vec2, Vec3};

use crate::unfold::unfold;

/// A new triangle with its corners on one piece of the texture still goes out over its edge (across
/// an armhole) when it has this many times as much of it for its size as the cloth has on the whole.
const ACROSS: f32 = 4.0;
/// How far out (degrees) the limbs are turned to open the cloth: the arms to level, or the sleeves
/// would be closed to the sides they hang by.
const SPREAD: [(&str, f32); 4] = [("arm_upper_L", 45.0), ("arm_upper_R", -45.0), ("leg_upper_L", 15.0), ("leg_upper_R", -15.0)];

/// Binds `model` anew, standing on the ground (Z 0) as `skeleton`'s reference pose does: its bones,
/// and the highest LOD's meshes in the mesh groups `groups`. `plain` is the material of its clothes
/// and a spot of plain cloth on its texture.
pub(crate) fn stand(model: &mut Model, groups: u64, skeleton: &Skeleton, plain: (&str, [f32; 2])) {
    let mut bones = stood(&model.bones, skeleton);
    let bind = bind_pose(&model.bones);
    let motions = |to: &[Bone]| -> Vec<Motion> { bind_pose(to).iter().zip(&bind).map(|(to, bound)| Motion::of(&(*to * bound.inverse()))).collect() };
    let (motions, spreading) = (motions(&bones), motions(&spread(&bones)));
    let mut meshes: Vec<_> = model.meshes.iter_mut().filter(|m| m.lod_mask & 1 != 0 && m.group_mask & groups != 0).collect();
    let other = other_side(&model.bones);
    let joints: Vec<Vec3> = bind.iter().map(|m| m.w_axis.truncate()).collect();
    let mut ground = f32::INFINITY;
    for mesh in &mut meshes {
        put_right(mesh, &other, &joints);
        let mut bound: Vec<Vec<Vertex>> = mesh.vertex_buffers.clone();
        for v in mesh.vertex_buffers.iter_mut().flatten() {
            *v = moved(v, &motions);
            ground = ground.min(v.position[2]);
        }
        for d in &mut mesh.draws {
            let (Some(vertices), Some(bound), Some(indices)) = (mesh.vertex_buffers.get_mut(d.vertex_buffer), bound.get_mut(d.vertex_buffer), mesh.index_buffers.get_mut(d.index_buffer)) else { continue };
            let base = (d.base_vertex as usize).min(vertices.len());
            let drawn = d.start_index as usize..(d.start_index + d.index_count) as usize;
            let triangles: Vec<[u32; 3]> = indices.get(drawn).unwrap_or_default().chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
            if triangles.iter().flatten().any(|&v| base + v as usize >= vertices.len()) {
                continue;
            }
            let (folded, open): (Vec<_>, Vec<_>) = bound[base..].iter().map(|v| (way(v), way(&moved(v, &spreading)))).unzip();
            let Some(mut opened) = unfold(&folded, &open, &triangles) else { continue };
            // The new vertices face as the new triangles around them.
            let first = folded.len();
            let mut facing = vec![Vec3::ZERO; opened.added.len()];
            for t in opened.triangles.iter().filter(|t| t.iter().all(|&v| v as usize >= first)) {
                let new = t.map(|v| v as usize - first);
                let [a, b, c] = new.map(|v| Vec3::from(vertices[base + opened.added[v] as usize].position));
                new.iter().for_each(|&v| facing[v] += (b - a).cross(c - a));
            }
            for (&v, facing) in opened.added.iter().zip(facing) {
                vertices.push(faced(vertices[base + v as usize], facing));
                bound.push(bound[base + v as usize]);
            }
            // A new triangle from one piece of the texture to another would show all that lies
            // between them there: it is plain cloth (of a corner's colour on the skin).
            let pieces = pieces(&bound[base..], opened.triangles.iter().filter(|t| t.iter().all(|&v| (v as usize) < first)));
            let around = |t: &[u32; 3], vertices: &[Vertex]| {
                let [a, b, c] = t.map(|v| &vertices[base + v as usize]);
                [(a, b), (b, c), (c, a)].iter().fold((0.0, 0.0), |(texture, cloth), (p, q)| (texture + Vec2::from(p.uv).distance(Vec2::from(q.uv)), cloth + Vec3::from(p.position).distance(Vec3::from(q.position))))
            };
            let (texture, cloth) = triangles.iter().map(|t| around(t, vertices)).fold((0.0, 0.0), |(x, y), (texture, cloth)| (x + texture, y + cloth));
            for t in opened.triangles.iter_mut().filter(|t| t.iter().all(|&v| v as usize >= first)) {
                let (own_texture, own_cloth) = around(t, vertices);
                let [a, b, c] = t.map(|v| pieces[v as usize]);
                if a != b || b != c || own_texture * cloth > own_cloth * texture * ACROSS {
                    let uv = if d.material == plain.0 { plain.1 } else { vertices[base + t[0] as usize].uv };
                    for v in t {
                        vertices.push(Vertex { uv, ..vertices[base + *v as usize] });
                        bound.push(bound[base + *v as usize]);
                        *v = (vertices.len() - 1 - base) as u32;
                    }
                }
            }
            // Under a hanging arm the new cloth folds into itself.
            d.folds = true;
            d.start_index = indices.len() as u32;
            d.index_count = opened.triangles.len() as u32 * 3;
            indices.extend(opened.triangles.into_iter().flatten());
        }
    }
    if ground.is_finite() {
        meshes.iter_mut().flat_map(|m| &mut m.vertex_buffers).flatten().for_each(|v| v.position[2] -= ground);
        bones.iter_mut().filter(|b| b.parent.is_none()).for_each(|b| b.position[2] -= ground);
    }
    model.bones = bones;
}

/// Which piece of the texture each of `vertices` lies on: those `triangles` join, vertices at one
/// place both on the model and on the texture being one.
fn pieces<'a>(vertices: &[Vertex], triangles: impl Iterator<Item = &'a [u32; 3]>) -> Vec<usize> {
    fn root(of: &mut [usize], mut v: usize) -> usize {
        while of[v] != v {
            of[v] = of[of[v]];
            v = of[v];
        }
        v
    }
    let mut first: HashMap<([u32; 3], [u32; 2]), usize> = HashMap::new();
    let mut of: Vec<usize> = vertices.iter().enumerate().map(|(i, v)| *first.entry((v.position.map(f32::to_bits), v.uv.map(f32::to_bits))).or_insert(i)).collect();
    for t in triangles {
        let [a, b, c] = t.map(|v| root(&mut of, v as usize));
        of[b] = a;
        // (`c` may have been `b`'s.)
        let c = root(&mut of, c);
        of[c] = a;
    }
    (0..of.len()).map(|v| root(&mut of, v)).collect()
}

/// `bones` (parents first) bound standing as `skeleton` does in its reference pose: a bone the
/// skeleton has turned as it is there, any other as it is bound to its parent, all at their own
/// model's distances.
pub(crate) fn stood(bones: &[Bone], skeleton: &Skeleton) -> Vec<Bone> {
    let mut reference: Vec<Quat> = Vec::with_capacity(skeleton.bones.len());
    for (t, parent) in skeleton.reference.iter().zip(&skeleton.parents) {
        let parent = parent.and_then(|p| reference.get(p)).copied().unwrap_or(Quat::IDENTITY);
        reference.push((parent * t.rotation).normalize());
    }
    let mut turns: Vec<Quat> = Vec::with_capacity(bones.len());
    bones
        .iter()
        .map(|b| {
            let parent = b.parent.and_then(|p| turns.get(p)).copied().unwrap_or(Quat::IDENTITY);
            let own = parent * Quat::from_array(b.rotation).normalize();
            let turn = skeleton.bone(&b.name).and_then(|i| reference.get(i)).copied().unwrap_or(own);
            turns.push(turn);
            Bone { rotation: (parent.inverse() * turn).normalize().to_array(), ..b.clone() }
        })
        .collect()
}

/// `bones` (parents first, standing) with the limbs turned out ([`SPREAD`]).
fn spread(bones: &[Bone]) -> Vec<Bone> {
    let world = bind_pose(bones);
    let turned = |b: &Bone| {
        let &(_, degrees) = SPREAD.iter().find(|(name, _)| *name == b.name)?;
        let parent = Quat::from_mat4(world.get(b.parent?)?);
        // (About the way the model faces.)
        let turn = parent.inverse() * Quat::from_rotation_x(degrees.to_radians()) * parent * Quat::from_array(b.rotation);
        Some(Bone { rotation: turn.normalize().to_array(), ..b.clone() })
    };
    bones.iter().map(|b| turned(b).unwrap_or_else(|| b.clone())).collect()
}

/// Each of `bones`' counterpart on the body's other side (`ankle_L`'s `ankle_R`), if it has one.
fn other_side(bones: &[Bone]) -> Vec<Option<usize>> {
    let find = |name: &str, side: &str, other: &str| {
        let counterpart = name.contains(side).then(|| name.replace(side, other))?;
        bones.iter().position(|b| b.name == counterpart)
    };
    bones.iter().map(|b| find(&b.name, "_L", "_R").or_else(|| find(&b.name, "_R", "_L"))).collect()
}

/// Puts `mesh`'s vertices bound to the wrong side's bones on their own side's: one of the hostage's
/// looks has its feet on each other's bones, which tells only once they move. In each draw a bone
/// whose vertices lie, by most of their weight, nearer its counterpart (`other`, by the joints'
/// places `joints`) is taken for it.
fn put_right(mesh: &mut Mesh, other: &[Option<usize>], joints: &[Vec3]) {
    let mut seen: Vec<Vec<bool>> = mesh.vertex_buffers.iter().map(|vb| vec![false; vb.len()]).collect();
    for d in &mesh.draws {
        let (Some(vertices), Some(seen), Some(indices)) = (mesh.vertex_buffers.get_mut(d.vertex_buffer), seen.get_mut(d.vertex_buffer), mesh.index_buffers.get(d.index_buffer)) else { continue };
        let own: Vec<usize> = indices
            .iter()
            .skip(d.start_index as usize)
            .take(d.index_count as usize)
            .map(|&v| (d.base_vertex + v) as usize)
            .filter(|&v| seen.get_mut(v).is_some_and(|seen| !std::mem::replace(seen, true)))
            .collect();
        // By bone: the weight nearer its counterpart less the weight nearer itself.
        let mut astray = vec![0.0f32; other.len()];
        for v in own.iter().map(|&v| &vertices[v]) {
            let at = Vec3::from(v.position);
            for (&bone, &weight) in v.bones.iter().zip(&v.weights) {
                let bone = usize::from(bone);
                if let Some(Some(counterpart)) = other.get(bone) {
                    let nearer = at.distance_squared(joints[*counterpart]) < at.distance_squared(joints[bone]);
                    astray[bone] += if nearer { weight } else { -weight };
                }
            }
        }
        for v in own {
            for bone in &mut vertices[v].bones {
                let of = usize::from(*bone);
                if let Some(Some(counterpart)) = other.get(of).filter(|_| astray[of] > 0.0) {
                    *bone = *counterpart as u16;
                }
            }
        }
    }
}

/// Where a vertex is and the way it faces.
fn way(v: &Vertex) -> (Vec3, Vec3) {
    (Vec3::from(v.position), Vec3::from(v.normal))
}

/// A turn and a move as a dual quaternion.
#[derive(Clone, Copy)]
struct Motion {
    turn: Quat,
    dual: Quat,
}

impl Motion {
    fn of(m: &Mat4) -> Motion {
        let (turn, by) = (Quat::from_mat4(m).normalize(), m.w_axis.truncate());
        Motion { turn, dual: Quat::from_vec4(by.extend(0.0)) * turn * 0.5 }
    }
}

/// `v` moved with its bones, whose motions are `motions`.
fn moved(v: &Vertex, motions: &[Motion]) -> Vertex {
    let most = (0..4).fold(0, |best, k| if v.weights[k] > v.weights[best] { k } else { best });
    let Some(first) = motions.get(usize::from(v.bones[most])) else { return *v };
    let (mut turn, mut dual) = (Quat::from_xyzw(0.0, 0.0, 0.0, 0.0), Quat::from_xyzw(0.0, 0.0, 0.0, 0.0));
    for (&bone, &weight) in v.bones.iter().zip(&v.weights) {
        let Some(m) = motions.get(usize::from(bone)) else { continue };
        // (Of a turn's two quaternions the one on the heaviest bone's side.)
        let weight = if m.turn.dot(first.turn) < 0.0 { -weight } else { weight };
        turn += m.turn * weight;
        dual += m.dual * weight;
    }
    let length = turn.length();
    let (turn, dual) = (turn / length, dual / length);
    let by = (dual * turn.conjugate() * 2.0).xyz();
    let [x, y, z, sign] = v.tangent;
    Vertex {
        position: (turn * Vec3::from(v.position) + by).to_array(),
        normal: (turn * Vec3::from(v.normal)).to_array(),
        tangent: (turn * Vec3::new(x, y, z)).extend(sign).to_array(),
        ..*v
    }
}

/// `v` facing halfway between its own way and `facing` (`facing` alone where its own is away from
/// it).
fn faced(v: Vertex, facing: Vec3) -> Vertex {
    let (own, facing) = (Vec3::from(v.normal), facing.normalize_or_zero());
    let normal = if own.dot(facing) > 0.0 { own + facing } else { facing }.try_normalize().unwrap_or(own);
    let [x, y, z, sign] = v.tangent;
    let tangent = Vec3::new(x, y, z).reject_from(normal).try_normalize().unwrap_or_else(|| normal.any_orthonormal_vector());
    Vertex { normal: normal.to_array(), tangent: tangent.extend(sign).to_array(), ..v }
}
