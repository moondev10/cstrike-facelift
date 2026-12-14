//! CS2's weapons in the world in place of the engine's models of them: the gun in a player's
//! hands (`p_ak47.mdl`), the gun on the ground, the grenade in flight and the planted bomb
//! (`w_ak47.mdl`, `w_hegrenade.mdl`, `w_c4.mdl`). They are CS2's weapon models themselves
//! (`weapons.vdata`'s `m_szWorldModel` names each weapon's one model), skinned as the holder's
//! loadout says when the holder is the local player, else as they come.
//!
//! CS2 hangs a held gun on its agent's `weapon_hand_r` attachment (the Dual Berettas' second
//! gun on `weapon_hand_l`, client.dll `sub_180703B50`) and rests a dropped one by its physics;
//! here the players move by the engine's 1.6 animation, whose hands hold the engine's gun where
//! that animation puts it, and nothing rests a gun but the engine's own model of it. So each
//! CS2 weapon is laid over the engine's model of it ([`fit`]): along it, the same way up, where
//! the two shapes overlap best — in the hands that hold the engine's, on the ground where the
//! engine's lies. A grenade on its own grows to the engine's size while it flies (CS2's is a
//! third of the engine's length, 5 units to 17.6, too small to follow in the air) and comes
//! back to its own as it settles ([`GrenadeTrack`]).

use std::collections::HashMap;
use std::sync::Arc;

use cs2_assets::mesh::Model;
use cs2_assets::read_resource;
use cs2_render::models::{GpuModel, Placement, Posed, Weather};
use glam::{Mat3, Mat4, Vec3};
use gs_render::{LayerDraw, Stage};
use gs_studio::anim::Mat3x4;
use gs_studio::model::StudioModel;

use cs2_items::{TeamLoadout, knife_model};

use crate::loader::{Loader, Want};
use crate::{Finish, Layer, loadout, weapons};

/// CS2's defuse kit, standing in for the engine's dropped one.
const DEFUSER: &str = "weapons/models/defuser/defuser.vmdl";
/// The engine's models of the dropped bomb (its backpack) and the dropped defuse kit.
const BACKPACK: &str = "w_backpack.mdl";
const THIGHPACK: &str = "w_thighpack.mdl";
/// The engine's view model of the bomb.
const C4: &str = "v_c4.mdl";
/// The bone of a CS2 model a second hand holds (the Dual Berettas' left gun's).
const LEFT_BONE: &str = "weapon_hand_l";
/// CS2's muzzle, and the bomb's attachment on its upper side.
const MUZZLE: &str = "muzzle_flash";
const TOP: &str = "led";
/// The most points of a shape the fit goes by (evenly taken of its vertices).
const POINTS: usize = 600;
/// The share of an engine model's vertices a second hand's gun has at least.
const SECOND_SHARE: f32 = 0.2;
/// The engine's grenades' view models: a grenade of theirs on its own is CS2's at its size.
const GRENADES: [&str; 3] = ["v_hegrenade.mdl", "v_flashbang.mdl", "v_smokegrenade.mdl"];
/// How much thinner than its other end a shape's thin end is at least ([`thin_end`]).
const THIN: f32 = 1.5;
/// How far along its length the fit slides a shape for the best overlap, and by what steps.
const SLIDE: (f32, f32) = (8.0, 0.5);

/// A studio model the engine is about to draw.
pub struct WorldModel<'a> {
    /// The engine's model and its bones as the engine posed them, in the world.
    pub model: &'a StudioModel,
    pub bones: &'a [Mat3x4],
    pub light: cs2_render::models::Light,
    /// The player holding it, for a gun in a player's hands.
    pub holder: Option<Holder>,
    /// In the hands of the player the view looks out of, whom the engine does not draw.
    pub unseen: bool,
    /// How opaque the engine draws it: 1, less in the hands of a player the server fades.
    pub opacity: f32,
}

/// The player holding a gun: their team (`TeamInfo`: 1 T, 2 CT, else none), and whether they
/// are the local player.
#[derive(Debug, Clone, Copy)]
pub struct Holder {
    pub team: i32,
    pub own: bool,
}

/// The frame's studio models.
pub struct WorldFrame<'a> {
    /// The rendered view and its viewport: the world's projection.
    pub view: &'a gs_render::View,
    pub width: u32,
    pub height: u32,
    pub models: &'a [WorldModel<'a>],
    /// CS2's weapons stand in for the models the engine draws.
    pub seen: bool,
    /// What the player the view looks out of holds casts its shadow.
    pub own_shadow: bool,
    /// The game's clock (`cl.time`): how fast a grenade on its own moves.
    pub time: f64,
}

/// A grenade on its own (thrown, dropped) as drawn last frame: its engine view model, where it
/// was, and how far it is grown toward the engine's size (0 its own, 1 the engine's).
pub(crate) struct GrenadeTrack {
    key: &'static str,
    at: Vec3,
    growth: f32,
}

/// A grenade counts as flying above this speed (units a second)…
const FLYING: f32 = 120.0;
/// …grows or shrinks fully in this time (seconds)…
const GROW_TIME: f32 = 0.25;
/// …and is the same one as last frame's within this distance.
const SAME_GRENADE: f32 = 128.0;

/// Where a CS2 weapon goes on an engine model: the engine bone its (first) gun rides and its
/// place on that bone, and the same for the gun a second hand holds.
#[derive(Debug, Clone, Copy)]
struct Place {
    bone: usize,
    on_bone: Mat4,
    second: Option<(usize, Mat4)>,
    /// A grenade's: the engine model's length over CS2's, and CS2's middle (in its own space)
    /// it grows about; 1 and none for the rest.
    grow: f32,
    middle: Vec3,
}

/// A CS2 weapon as drawn in the world.
pub(crate) struct WorldWeapon {
    pub(crate) path: String,
    pub(crate) model: Arc<GpuModel>,
    /// The bones a second hand holds (the Dual Berettas' left gun).
    left: Vec<usize>,
    /// Its guns as they rest, for placing it (`None`: it has no vertices to go by).
    shape: Option<Shape>,
    /// Its place on each engine model met so far (by name; `None` when it cannot be told).
    places: HashMap<String, Option<Place>>,
}

/// What stands in for engine model `name` (its file name): whether it is held, and the engine
/// view model naming the CS2 weapon ([`weapons::weapon`]), or the defuse kit's model.
fn stand_in(name: &str) -> Option<(bool, &'static str)> {
    let name = weapons::file_name(name);
    let (kind, rest) = (name.get(..2)?, name.get(2..)?);
    let held = if kind.eq_ignore_ascii_case("p_") {
        true
    } else if kind.eq_ignore_ascii_case("w_") {
        false
    } else {
        return None;
    };
    if name.eq_ignore_ascii_case(BACKPACK) {
        return Some((held, C4));
    }
    if name.eq_ignore_ascii_case(THIGHPACK) {
        return Some((held, DEFUSER));
    }
    // `v_ak47.mdl` for `p_ak47.mdl` and `w_ak47.mdl`.
    let named = |engine: &str| engine.get(2..).is_some_and(|e| e.eq_ignore_ascii_case(rest));
    if named(weapons::KNIFE) {
        return Some((held, weapons::KNIFE));
    }
    weapons::WEAPONS.iter().find(|w| named(w.engine)).map(|w| (held, w.engine))
}

impl Layer {
    /// CS2's weapons drawn in place of the frame's models that are a weapon's, marking those it
    /// draws in `taken`, each with the stage it is drawn at (faded with a player the server
    /// fades, as the agent: [`cs2_render::models::Pipeline::faded`]); a model that is no
    /// weapon's, or whose CS2 model cannot be loaded or placed, keeps the engine's. What the
    /// player the view looks out of holds is not seen: its shadow alone, when the frame asks for
    /// it.
    pub fn world_weapons(&mut self, device: &wgpu::Device, f: &WorldFrame, taken: &mut [bool]) -> Vec<(Stage, Arc<dyn LayerDraw>)> {
        self.collect();
        let view_proj = gs_render::camera::view_projection(f.view, f.width, f.height);
        let mut draws = Vec::new();
        let mut casting = Vec::new();
        let mut faded: Vec<(f32, Posed)> = Vec::new();
        let mut last = std::mem::take(&mut self.grenades);
        let dt = (f.time - std::mem::replace(&mut self.grenades_at, f.time)) as f32;
        for (m, taken) in f.models.iter().zip(taken.iter_mut()) {
            if *taken || !(if m.unseen { f.own_shadow } else { f.seen }) {
                continue;
            }
            // Faded out of sight, as the engine would draw it.
            if !m.unseen && m.opacity <= 0.0 {
                *taken = true;
                continue;
            }
            let Some((held, key)) = stand_in(&m.model.name) else { continue };
            // A gun in hand is its holder's; one on its own is as it comes.
            let (t, own) = match m.holder {
                Some(h) if held => (if h.team == 1 { loadout::T } else { loadout::CT }, h.own),
                None if !held => (loadout::CT, false),
                _ => continue,
            };
            let wearer = (crate::wearer(t, own), key);
            if !self.world.contains_key(&wearer) {
                self.ask(Want::World(wearer.0, wearer.1));
            }
            // Still loading: neither it nor the engine's is drawn meanwhile.
            if !self.world.contains_key(&wearer) {
                *taken = true;
                continue;
            }
            let Some(Some(weapon)) = self.world.get_mut(&wearer) else { continue };
            let name = m.model.name.as_str();
            if !weapon.places.contains_key(name) {
                let grenade = !held && GRENADES.iter().any(|g| g.eq_ignore_ascii_case(key));
                let place = weapon.shape.as_ref().and_then(|shape| place(shape, m.model, !held, grenade));
                if place.is_none() {
                    log::warn!("CS2 world model {}: cannot be laid over {name}", weapon.path);
                }
                weapon.places.insert(name.to_owned(), place);
            }
            let Some(Some(place)) = weapon.places.get(name) else { continue };
            let Some(mut transform) = m.bones.get(place.bone).map(|b| mat4(b) * place.on_bone) else { continue };
            if place.grow != 1.0 {
                let growth = grow_grenade(&mut last, &mut self.grenades, key, transform.w_axis.truncate(), dt);
                let scale = 1.0 + (place.grow - 1.0) * growth;
                transform = transform * Mat4::from_translation(place.middle) * Mat4::from_scale(Vec3::splat(scale)) * Mat4::from_translation(-place.middle);
            }
            // Its bones rest as bound, but those a second hand holds, which ride that hand.
            let mut palette = vec![Mat4::IDENTITY; weapon.model.bones.len().max(1)];
            if let Some(second) = place.second.and_then(|(bone, on_bone)| Some(mat4(m.bones.get(bone)?) * on_bone)) {
                let skin = transform.inverse() * second;
                for &b in &weapon.left {
                    palette[b] = skin;
                }
            }
            let opacity = if m.unseen { 1.0 } else { m.opacity };
            let at = Placement { view_proj, transform, eye: f.view.origin, light: m.light, weather: Weather::default(), view_model: false, legs: None, opacity };
            let bytes = weapon.model.pose(&at, &palette);
            let used = draws.len() + casting.len() + faded.len();
            if self.world_instances.len() <= used {
                self.world_instances.push(Arc::new(self.pipeline.instance(device, "cs2 world weapon")));
            }
            let draw = (Arc::clone(&self.world_instances[used]), Arc::clone(&weapon.model), bytes);
            if m.unseen {
                casting.push(draw);
            } else if opacity < 1.0 {
                faded.push((transform.w_axis.truncate().distance(f.view.origin), draw));
            } else {
                draws.push(draw);
            }
            *taken = true;
        }
        let mut out: Vec<(Stage, Arc<dyn LayerDraw>)> = Vec::new();
        if !draws.is_empty() {
            out.push((Stage::Opaque, cs2_goldsrc::layer(Arc::new(self.pipeline.draw_instances(draws)))));
        }
        if !casting.is_empty() {
            out.push((Stage::Opaque, cs2_goldsrc::layer(Arc::new(cs2_render::models::Pipeline::shadows_only(self.pipeline.draw_instances(casting))))));
        }
        if !faded.is_empty() {
            faded.sort_by(|a, b| b.0.total_cmp(&a.0));
            let draw = self.pipeline.draw_instances(faded.into_iter().map(|(_, posed)| posed).collect());
            out.push((Stage::Translucent, cs2_goldsrc::layer(Arc::new(self.pipeline.faded(draw)))));
        }
        out
    }
}

impl Loader {
    /// The CS2 weapon named by engine view model `key` (the knife `team` carries for the knife,
    /// or the defuse kit's model itself), skinned as what `team` wears says.
    pub(crate) fn world(&mut self, team: &TeamLoadout, key: &str) -> cs2_assets::Result<WorldWeapon> {
        let (path, hidden) = if key == DEFUSER {
            (DEFUSER.to_owned(), &[][..])
        } else if key == weapons::KNIFE {
            (knife_model(&team.knife), &[][..])
        } else {
            let weapon = weapons::weapon(key).ok_or_else(|| cs2_assets::Error::NotFound(format!("a CS2 weapon for {key}")))?;
            (weapon.model.to_owned(), weapon.hidden)
        };
        let catalog = self.catalog();
        let item = catalog.as_ref().and_then(|c| c.item_by_model(&path)).map(|i| i.name.clone());
        let skin = item.as_deref().and_then(|i| self.skin_plan(catalog.as_deref(), team, i));
        let stickers = item.as_deref().map(|i| self.stickers(catalog.as_deref(), team, i)).unwrap_or_default();
        let choice = if skin.as_ref().is_some_and(|s| s.legacy) { "body_legacy" } else { "" };
        let model = self.upload(&path, choice, hidden, Finish { skin: skin.as_ref(), stickers: &stickers, material: None })?;
        let left = under(&model.bones, LEFT_BONE);
        log::info!("CS2 world model for {key}: {path} ({})", team.skins.get(item.as_deref().unwrap_or_default()).map_or("no skin", |s| s.paint.as_str()));
        let shape = shape(&self.vpk, &path);
        Ok(WorldWeapon { path, model: Arc::new(model), left, shape, places: HashMap::new() })
    }
}

/// The bones at and under the bone named `root`.
pub(crate) fn under(bones: &[cs2_assets::mesh::Bone], root: &str) -> Vec<usize> {
    let Some(root) = bones.iter().position(|b| b.name == root) else { return Vec::new() };
    let is_under = |mut b: usize| loop {
        if b == root {
            break true;
        }
        match bones.get(b).and_then(|bone| bone.parent) {
            Some(p) => b = p,
            None => break false,
        }
    };
    (0..bones.len()).filter(|&b| is_under(b)).collect()
}

fn mat4(m: &Mat3x4) -> Mat4 {
    Mat4::from_cols_array_2d(&[[m[0][0], m[1][0], m[2][0], 0.0], [m[0][1], m[1][1], m[2][1], 0.0], [m[0][2], m[1][2], m[2][2], 0.0], [m[0][3], m[1][3], m[2][3], 1.0]])
}

/// At most [`POINTS`] of `points`, evenly taken.
fn sample(points: Vec<Vec3>) -> Vec<Vec3> {
    let step = points.len().div_ceil(POINTS).max(1);
    points.into_iter().step_by(step).collect()
}

/// A CS2 weapon's guns as they rest (the second its bones under [`LEFT_BONE`]), each by a
/// sample of its vertices and by where its muzzle and its top attachments are; read with the
/// model, off the frame.
pub(crate) struct Shape {
    parts: [Vec<Vec3>; 2],
    muzzles: [Option<Vec3>; 2],
    tops: [Option<Vec3>; 2],
    /// It has a second gun.
    paired: bool,
}

/// The shape of the CS2 model at `path`.
fn shape(vpk: &cs2_assets::Vpk, path: &str) -> Option<Shape> {
    let model = read_resource(vpk, path).and_then(|r| Model::parse(&r)).map_err(|e| log::warn!("CS2 world model {path}: {e}")).ok()?;
    let groups = model.mesh_mask("");
    let bind = cs2_render::models::bind_pose(&model.bones);
    let left = under(&model.bones, LEFT_BONE);
    // Each vertex with the bone it follows most.
    let vertices: Vec<(Vec3, usize)> = model
        .meshes
        .iter()
        .filter(|m| m.lod_mask & 1 != 0 && m.group_mask & groups != 0)
        .flat_map(|m| &m.vertex_buffers)
        .flatten()
        .map(|v| {
            let most = (0..4).fold(0, |best, k| if v.weights[k] > v.weights[best] { k } else { best });
            (Vec3::from(v.position), usize::from(v.bones[most]))
        })
        .collect();
    let part = |second: bool| sample(vertices.iter().filter(|(_, bone)| left.contains(bone) == second).map(|(p, _)| *p).collect());
    let attachment = |name: &str, second: bool| {
        model.meshes.iter().flat_map(|m| &m.attachments).filter(|a| a.name.starts_with(name)).find_map(|a| {
            let influence = a.influences.first()?;
            let bone = model.bones.iter().position(|b| b.name == influence.bone)?;
            (left.contains(&bone) == second).then(|| bind[bone].transform_point3(Vec3::from(influence.offset)))
        })
    };
    Some(Shape {
        parts: [part(false), part(true)],
        muzzles: [attachment(MUZZLE, false), attachment(MUZZLE, true)],
        tops: [attachment(TOP, false), attachment(TOP, true)],
        paired: !left.is_empty(),
    })
}

/// Where the CS2 model of `shape` goes on engine model `gs` ([`fit`]), from both models'
/// vertices as they rest: each gun of the engine model (the vertices of one bone: its own, or
/// a hand's; a second gun has at least [`SECOND_SHARE`] of them) and the CS2 model's.
/// `lying`: the engine model lies on the ground (its own up is the ground's); `grenade`: how
/// much longer the engine's is goes with it ([`Place::grow`]). `None` when either has no
/// vertices.
fn place(shape: &Shape, gs: &StudioModel, lying: bool, grenade: bool) -> Option<Place> {
    // The engine model's guns: its bones by their share of its vertices.
    let submodels = || gs.bodyparts.iter().filter_map(|p| p.models.first());
    let mut shares = vec![0usize; gs.bones.len()];
    for &bone in submodels().flat_map(|m| &m.vert_bones) {
        if let Some(n) = shares.get_mut(usize::from(bone)) {
            *n += 1;
        }
    }
    let total: usize = shares.iter().sum();
    let mut by_share: Vec<usize> = (0..shares.len()).collect();
    by_share.sort_by_key(|&b| std::cmp::Reverse(shares[b]));
    let first = *by_share.first().filter(|&&b| shares[b] > 0)?;
    let second = by_share.get(1).copied().filter(|&b| shares[b] as f32 >= total as f32 * SECOND_SHARE && shape.paired);
    // An engine gun's vertices in its bone's space; with no second gun the whole model is one,
    // its other bones' vertices as they rest by its bone.
    let rest = crate::retarget::gs_rest(gs);
    let to_first = mat4(rest.get(first)?).inverse();
    let engine = |bone: usize, alone: bool| {
        sample(
            submodels()
                .flat_map(|m| m.verts.iter().zip(&m.vert_bones))
                .filter_map(|(v, &b)| {
                    let b = usize::from(b);
                    if b == bone {
                        Some(Vec3::from(*v))
                    } else if alone {
                        Some((to_first * mat4(rest.get(b)?)).transform_point3(Vec3::from(*v)))
                    } else {
                        None
                    }
                })
                .collect(),
        )
    };
    // The engine's muzzle of a gun: the model's attachment (where its shots flash) nearest the
    // gun, in its bone's space as the model rests.
    let engine_muzzle = |bone: usize, gun: &[Vec3]| {
        let middle = axes(gun)?.middle;
        let to_bone = mat4(rest.get(bone)?).inverse();
        let at = |a: &gs_studio::model::Attachment| Some((to_bone * mat4(rest.get(usize::try_from(a.bone).ok()?)?)).transform_point3(Vec3::from(a.org)));
        gs.attachments.iter().filter_map(at).min_by(|a, b| a.distance_squared(middle).total_cmp(&b.distance_squared(middle)))
    };
    // The ground's up in the bone's space, for a model lying on it.
    let up = |bone: usize| lying.then(|| mat4(&rest[bone]).inverse().transform_vector3(Vec3::Z));
    // A gun's muzzle end, each model's in its own space: where its shots flash, else its thin
    // end when it has one.
    let fitted = |bone: usize, gun: &[Vec3], second_gun: bool| {
        let ours = &shape.parts[usize::from(second_gun)];
        let muzzles = engine_muzzle(bone, gun).or_else(|| thin_end(gun)).zip(shape.muzzles[usize::from(second_gun)].or_else(|| thin_end(ours)));
        let top = up(bone).map(|up| (up, shape.tops[usize::from(second_gun)]));
        fit(gun, ours, muzzles, top)
    };
    if let Some(second) = second {
        let on_bone = fitted(first, &engine(first, false), false)?;
        return Some(Place { bone: first, on_bone, second: fitted(second, &engine(second, false), true).map(|at| (second, at)), grow: 1.0, middle: Vec3::ZERO });
    }
    let whole = engine(first, true);
    if !shape.paired {
        let ours = &shape.parts[0];
        let grow = if grenade { length(&whole)? / length(ours)? } else { 1.0 };
        let middle = if grenade { axes(ours)?.middle } else { Vec3::ZERO };
        return Some(Place { bone: first, on_bone: fitted(first, &whole, false)?, second: None, grow, middle });
    }
    // Two guns of CS2's on one bone of the engine's (a pair lying on the ground): each over
    // one half of the engine's vertices.
    let [one, other] = halves(&whole);
    Some(Place { bone: first, on_bone: fitted(first, &one, false)?, second: fitted(first, &other, true).map(|at| (first, at)), grow: 1.0, middle: Vec3::ZERO })
}

/// How far grenade `key` drawn at `at` is grown ([`GrenadeTrack`]): last frame's nearest of its
/// kind (taken out of `last`) moved toward 1 when it went faster than [`FLYING`] since, toward 0
/// when slower, by `dt` over [`GROW_TIME`]; a new one starts at its own size. It goes into
/// `now` for the next frame.
fn grow_grenade(last: &mut Vec<GrenadeTrack>, now: &mut Vec<GrenadeTrack>, key: &'static str, at: Vec3, dt: f32) -> f32 {
    let nearest = last
        .iter()
        .enumerate()
        .filter(|(_, t)| t.key == key && t.at.distance(at) < SAME_GRENADE)
        .min_by(|(_, a), (_, b)| a.at.distance_squared(at).total_cmp(&b.at.distance_squared(at)))
        .map(|(i, _)| i);
    let growth = match nearest.map(|i| last.swap_remove(i)) {
        // The clock stood still or jumped: as it was.
        Some(t) if !(dt > 0.0 && dt < 0.5) => t.growth,
        Some(t) => {
            let step = dt / GROW_TIME;
            if t.at.distance(at) / dt > FLYING { (t.growth + step).min(1.0) } else { (t.growth - step).max(0.0) }
        }
        None => 0.0,
    };
    now.push(GrenadeTrack { key, at, growth });
    growth
}

/// `points` in two groups, each nearer its own group's middle than the other's (from the two
/// ends of the points' longest direction).
fn halves(points: &[Vec3]) -> [Vec<Vec3>; 2] {
    let Some(axes) = axes(points) else { return [points.to_vec(), Vec::new()] };
    let along = |p: &Vec3| (*p - axes.middle).dot(axes.frame.x_axis);
    let (lo, hi) = points.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(along(p)), hi.max(along(p))));
    let mut middles = [axes.middle + axes.frame.x_axis * lo, axes.middle + axes.frame.x_axis * hi];
    let mut groups = [Vec::new(), Vec::new()];
    for _ in 0..8 {
        groups = [Vec::new(), Vec::new()];
        for p in points {
            groups[usize::from(p.distance_squared(middles[1]) < p.distance_squared(middles[0]))].push(*p);
        }
        for (middle, group) in middles.iter_mut().zip(&groups) {
            if !group.is_empty() {
                *middle = group.iter().fold(Vec3::ZERO, |s, p| s + *p) / group.len() as f32;
            }
        }
    }
    groups
}

/// A point at the thin end of a shape that has one: of the fifths at the two ends of its
/// length, the one whose points lie nearer its long axis by half again or more.
fn thin_end(points: &[Vec3]) -> Option<Vec3> {
    let axes = axes(points)?;
    let local = |p: &Vec3| axes.frame.transpose() * (*p - axes.middle);
    let half = points.iter().fold(0.0f32, |h, p| h.max(local(p).x.abs()));
    let girth = |end: f32| {
        let (sum, n) = points.iter().map(local).filter(|p| p.x * end > half * 0.6).fold((0.0, 0), |(s, n), p| (s + p.y.hypot(p.z), n + 1));
        (n > 0).then(|| sum / n as f32)
    };
    let (fore, aft) = (girth(1.0)?, girth(-1.0)?);
    if fore * THIN <= aft {
        Some(axes.middle + axes.frame.x_axis * half)
    } else if aft * THIN <= fore {
        Some(axes.middle - axes.frame.x_axis * half)
    } else {
        None
    }
}

/// How long a shape is along its own length.
fn length(points: &[Vec3]) -> Option<f32> {
    let axes = axes(points)?;
    let (lo, hi) = points.iter().map(|p| p.dot(axes.frame.x_axis)).fold((f32::MAX, f32::MIN), |(lo, hi), d| (lo.min(d), hi.max(d)));
    (hi > lo).then_some(hi - lo)
}

/// A shape's own axes: its length, height and width directions (the directions it spreads
/// most, then next, then least along; the frame's columns) and its middle (of its extent along
/// each).
struct Axes {
    middle: Vec3,
    frame: Mat3,
}

/// The eigenvectors of the symmetric `m`, by falling eigenvalue (Jacobi's rotations).
fn eigenvectors(mut m: Mat3) -> Mat3 {
    let mut v = Mat3::IDENTITY;
    for _ in 0..24 {
        // The largest off-diagonal element, rotated away.
        let (p, q) = [(0, 1), (0, 2), (1, 2)].into_iter().fold((0, 1), |best, at| if m.col(at.1)[at.0].abs() > m.col(best.1)[best.0].abs() { at } else { best });
        let off = m.col(q)[p];
        if off.abs() < 1e-9 {
            break;
        }
        let theta = 0.5 * (2.0 * off).atan2(m.col(q)[q] - m.col(p)[p]);
        let (s, c) = theta.sin_cos();
        let mut j = Mat3::IDENTITY;
        j.col_mut(p)[p] = c;
        j.col_mut(q)[q] = c;
        j.col_mut(q)[p] = s;
        j.col_mut(p)[q] = -s;
        m = j.transpose() * m * j;
        v *= j;
    }
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| m.col(b)[b].total_cmp(&m.col(a)[a]));
    Mat3::from_cols(v.col(order[0]), v.col(order[1]), v.col(order[2]))
}

fn axes(points: &[Vec3]) -> Option<Axes> {
    if points.is_empty() {
        return None;
    }
    let n = points.len() as f32;
    let mean = points.iter().fold(Vec3::ZERO, |s, p| s + *p) / n;
    let mut spread = Mat3::ZERO;
    for p in points {
        let d = *p - mean;
        spread += Mat3::from_cols(d * d.x, d * d.y, d * d.z);
    }
    let e = eigenvectors(spread);
    // Square to each other, right-handed.
    let length = e.x_axis.normalize_or_zero();
    let height = e.y_axis.reject_from_normalized(length).normalize_or_zero();
    let frame = Mat3::from_cols(length, height, length.cross(height));
    let (lo, hi) = points.iter().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| {
        let local = frame.transpose() * *p;
        (lo.min(local), hi.max(local))
    });
    Some(Axes { middle: frame * ((lo + hi) * 0.5), frame })
}

/// How far apart two shapes are: the mean distance from each point of either to the other's
/// nearest.
fn apart(a: &[Vec3], b: &[Vec3]) -> f32 {
    let one_way = |from: &[Vec3], to: &[Vec3]| from.iter().map(|p| to.iter().fold(f32::MAX, |d, q| d.min(p.distance_squared(*q))).sqrt()).sum::<f32>() / from.len().max(1) as f32;
    one_way(a, b) + one_way(b, a)
}

/// Where a CS2 shape (its points `cs2`, in its model's space) goes in an engine shape's space
/// to lie over it (its points `engine`): its length, height and width along the engine's,
/// their middles together, turned end for end and upside down whichever way the shapes overlap
/// best ([`apart`]), then slid along its length to where they overlap best. `muzzles` (the
/// engine's and CS2's, each in its own space) say which end is which; `top` (the up of the
/// ground the engine shape lies on, and the point of CS2's on its upper side, when it has one)
/// keeps that side up and rests it at the engine shape's lowest point.
fn fit(engine: &[Vec3], cs2: &[Vec3], muzzles: Option<(Vec3, Vec3)>, top: Option<(Vec3, Option<Vec3>)>) -> Option<Mat4> {
    let (theirs, ours) = (axes(engine)?, axes(cs2)?);
    let placed = |ends: f32, side: f32| {
        let length = theirs.frame.x_axis * ends;
        let height = theirs.frame.y_axis * side;
        let turn = Mat3::from_cols(length, height, length.cross(height)) * ours.frame.transpose();
        Mat4::from_translation(theirs.middle - turn * ours.middle) * Mat4::from_mat3(turn)
    };
    let moved = |at: &Mat4| -> Vec<Vec3> { cs2.iter().map(|p| at.transform_point3(*p)).collect() };
    let mut best: Option<(f32, Mat4)> = None;
    for (ends, side) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
        let at = placed(ends, side);
        // The muzzles at the same end, the upper side up.
        if muzzles.is_some_and(|(theirs_at, ours_at)| (theirs_at - theirs.middle).dot(theirs.frame.x_axis) * (at.transform_point3(ours_at) - theirs.middle).dot(theirs.frame.x_axis) < 0.0) {
            continue;
        }
        if let Some((up, Some(top))) = top
            && (at.transform_point3(top) - theirs.middle).dot(up) < 0.0
        {
            continue;
        }
        let d = apart(engine, &moved(&at));
        if best.as_ref().is_none_or(|(least, _)| d < *least) {
            best = Some((d, at));
        }
    }
    let (mut least, at) = best?;
    let along = at.transform_vector3(ours.frame.x_axis);
    let mut slid = at;
    let steps = (SLIDE.0 / SLIDE.1) as i32;
    for k in -steps..=steps {
        let candidate = Mat4::from_translation(along * k as f32 * SLIDE.1) * at;
        let d = apart(engine, &moved(&candidate));
        if d < least {
            (least, slid) = (d, candidate);
        }
    }
    // On the ground: its lowest point level with the engine shape's.
    if let Some((up, _)) = top {
        let floor = |points: &mut dyn Iterator<Item = Vec3>| points.fold(f32::MAX, |z, p| z.min(p.dot(up)));
        let lift = floor(&mut engine.iter().copied()) - floor(&mut moved(&slid).into_iter());
        slid = Mat4::from_translation(up * lift) * slid;
    }
    Some(slid)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gun's shape: a barrel (long and thin), a stock block at its back end and a grip under
    /// it, from `at` along `length`, `height` its up.
    fn gun(at: Vec3, length: Vec3, height: Vec3) -> Vec<Vec3> {
        let width = length.cross(height);
        let mut points = Vec::new();
        // (from, to) along the length, (from, to) up, half the width.
        for (l, h, w) in [((0.0, 30.0), (0.0, 1.0), 0.5), ((0.0, 8.0), (-1.0, 2.0), 1.0), ((6.0, 8.0), (-6.0, 0.0), 0.5)] {
            for i in 0..=6 {
                for j in 0..=3 {
                    for s in [-w, w] {
                        let (a, b) = (l.0 + (l.1 - l.0) * i as f32 / 6.0, h.0 + (h.1 - h.0) * j as f32 / 3.0);
                        points.push(at + length * a + height * b + width * s);
                    }
                }
            }
        }
        points
    }

    #[test]
    fn engine_models_name_their_cs2_weapon() {
        assert_eq!(stand_in("models/p_ak47.mdl"), Some((true, "v_ak47.mdl")));
        assert_eq!(stand_in("models/W_HEGRENADE.mdl"), Some((false, "v_hegrenade.mdl")));
        assert_eq!(stand_in("models/w_backpack.mdl"), Some((false, C4)));
        assert_eq!(stand_in("models/w_thighpack.mdl"), Some((false, DEFUSER)));
        assert_eq!(stand_in("models/p_knife.mdl"), Some((true, weapons::KNIFE)));
        // A shield, a shell and a player are no weapon.
        assert_eq!(stand_in("models/shield/p_shield_usp.mdl"), None);
        assert_eq!(stand_in("models/rshell.mdl"), None);
        assert_eq!(stand_in("models/player/gign/gign.mdl"), None);
    }

    #[test]
    fn a_gun_goes_over_the_engines_end_for_end_and_the_right_way_up() {
        // The engine's points along +Y with its grip toward -X; CS2's along -X, upright.
        let engine = gun(Vec3::new(5.0, 2.0, 1.0), Vec3::Y, Vec3::X);
        let cs2 = gun(Vec3::new(3.0, 0.0, 4.0), Vec3::NEG_X, Vec3::Z);
        let at = fit(&engine, &cs2, None, None).expect("fitted");
        for (ours, theirs) in cs2.iter().zip(&engine) {
            let moved = at.transform_point3(*ours);
            assert!(moved.distance(*theirs) < 1e-2, "{ours:?} at {moved:?}, not {theirs:?}");
        }
    }

    #[test]
    fn a_shorter_gun_keeps_its_grip_at_the_engines() {
        // CS2's barrel is a third shorter: the stocks and grips still meet.
        let engine = gun(Vec3::ZERO, Vec3::X, Vec3::Z);
        let mut cs2 = gun(Vec3::ZERO, Vec3::X, Vec3::Z);
        for p in cs2.iter_mut().filter(|p| p.x > 8.0) {
            p.x = 8.0 + (p.x - 8.0) * 2.0 / 3.0;
        }
        let at = fit(&engine, &cs2, None, None).expect("fitted");
        let grip = at.transform_point3(Vec3::new(7.0, 0.0, -6.0));
        assert!(grip.distance(Vec3::new(7.0, 0.0, -6.0)) < 1.0, "grip at {grip:?}");
    }

    #[test]
    fn a_gun_on_the_ground_rests_level_with_the_engines_its_top_up() {
        // A flat box (the bomb): thin along Z on the ground; CS2's thin along Y, its top at +Y
        // or -Y.
        let slab = |thin: Vec3, long: Vec3| -> Vec<Vec3> {
            let wide = thin.cross(long);
            let mut points = Vec::new();
            for l in [-6.0, 0.0, 6.0] {
                for w in [-3.0, 0.0, 3.0] {
                    for t in [-1.0, 1.0] {
                        points.push(long * l + wide * w + thin * t);
                    }
                }
            }
            points
        };
        let engine: Vec<Vec3> = slab(Vec3::Z, Vec3::X).into_iter().map(|p| p + Vec3::new(0.0, 0.0, 1.5)).collect();
        let cs2 = slab(Vec3::Y, Vec3::X);
        for top in [Vec3::new(2.0, 1.0, 0.0), Vec3::new(2.0, -1.0, 0.0)] {
            let at = fit(&engine, &cs2, None, Some((Vec3::Z, Some(top)))).expect("fitted");
            assert!(at.transform_point3(top).z > at.transform_point3(Vec3::new(2.0, 0.0, 0.0)).z, "{top:?} is up");
            let floor = cs2.iter().map(|p| at.transform_point3(*p).z).fold(f32::MAX, f32::min);
            assert!((floor - 0.5).abs() < 1e-3, "floor at {floor}");
        }
    }

    /// A thrown grenade grows over [`GROW_TIME`] while it flies and goes back as it lies still;
    /// two at once keep their own growth, and one newly seen starts at CS2's size.
    #[test]
    fn grenades_grow_while_they_fly() {
        const HE: &str = "v_hegrenade.mdl";
        let mut tracks = Vec::new();
        let mut frame = |at: &[Vec3], dt: f32| {
            let mut last = std::mem::take(&mut tracks);
            let grown: Vec<f32> = at.iter().map(|p| grow_grenade(&mut last, &mut tracks, HE, *p, dt)).collect();
            grown
        };
        assert_eq!(frame(&[Vec3::ZERO, Vec3::new(0.0, 500.0, 0.0)], 0.01), [0.0, 0.0]);
        // The first flies 10 units a frame (1000 a second), the second lies still.
        let mut grown = Vec::new();
        for k in 1..=30 {
            grown = frame(&[Vec3::new(10.0 * k as f32, 0.0, 0.0), Vec3::new(0.0, 500.0, 0.0)], 0.01);
        }
        assert_eq!(grown, [1.0, 0.0]);
        // Landed: back to its size in GROW_TIME.
        let landed = Vec3::new(300.0, 0.0, 0.0);
        let half = (0..12).map(|_| frame(&[landed], 0.01)[0]).last().unwrap_or_default();
        assert!((0.4..0.6).contains(&half), "{half}");
        let rest = (0..20).map(|_| frame(&[landed], 0.01)[0]).last().unwrap_or_default();
        assert_eq!(rest, 0.0);
    }
}
