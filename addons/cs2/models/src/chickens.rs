//! CS2's pet chickens (`models/chicken/`): its hens in their coats and its chick, built and hatted
//! as the settings say ([`look`]), each animated by CS2's own graph. What a chicken does and where
//! is its caller's: a [`Chicken`] is told an [`Act`] and drawn where it is.

mod look;

use std::sync::Arc;

use cs2_assets::nmgraph::Id;
use cs2_assets::{Skeleton, Transform, Vpk, embedded, read_resource};
use cs2_render::models::{GpuModel, Light, Placement, Weather};
use glam::{Mat4, Quat, Vec3};
use gs_render::LayerDraw;

pub(crate) use look::Plumage;
pub use look::{AGE, AGES_OFFERED, Age, BUILD, COAT, COATS_OFFERED, COUNT, CVARS, ChickenLook, HAT, HATS_OFFERED, MOST, SIZE, SIZES, count};

use crate::animgraph::{Library, Params, Player, Val};
use crate::loader::{Loader, Want};
use crate::rig::{Binding, Locals, Rig};
use crate::{Finish, Layer};

/// The graph of all of them, the skeleton its clips move, and the model with the sequences of
/// their builds.
const GRAPH: &str = "animation/graphs/chicken/chicken.vnmgraph";
const SKELETON: &str = "animation/skeletons/characters/chicken/chicken.vnmskel";
const SEQUENCES: &str = "models/chicken/chicken_animset.vmdl";
/// How fast its walking and its running clip go over the ground, a model of scale 1 (their root
/// motion, units a second).
const WALK: f32 = 7.7;
const RUN: f32 = 87.0;
/// How long the graph takes from one action to the next: an act this near its end is over. (What is
/// left of a clip grows by a hair meanwhile, by more than this only where another plays.)
const BLEND: f32 = 0.2;
/// The graph of one out of the view is stepped this long at a time, for its sounds; and the most a
/// frame steps any.
const UNSEEN_STEP: f32 = 0.05;
const MOST_STEP: f32 = 0.25;
/// How far past the model as it is bound its wings and its neck go.
const REACH: f32 = 1.4;
/// How far off straight ahead a chicken looks (degrees).
pub const TURNS_HEAD: f32 = 70.0;

/// What a chicken does: an action of its graph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    /// Stands: looking about (0, 1), or its head after what it watches (2; [`Chicken::watch`]).
    Stand(u8),
    Walk,
    /// Runs, its wings helping when it `flaps`.
    Run { flaps: bool },
    /// Is in the air: flies up, glides down.
    Fly,
    Land,
    /// Turns this many degrees to its left on the spot (to its right negative, to 180), which its
    /// caller turns it by.
    Turn(f32),
    /// Sits down for a while, in one of four ways, and gets up.
    Sit(u8),
    Sleep,
    /// One of its age's tricks ([`Chicken::idles`]).
    Trick(u8),
}

impl Act {
    /// The graph's `action` and `action_variation`.
    fn action(self) -> (&'static str, u8) {
        match self {
            Act::Stand(way) => ("action_idle", way),
            Act::Walk => ("action_walk", 0),
            Act::Run { flaps } => ("action_run", u8::from(flaps)),
            Act::Fly => ("action_glide", 0),
            Act::Land => ("action_land", 0),
            Act::Turn(_) => ("action_turn", 0),
            Act::Sit(way) => ("action_squat", way),
            Act::Sleep => ("action_sleep", 0),
            Act::Trick(way) => ("action_trick", way),
        }
    }

    /// How many clips it plays one after another: down, a while there, and up again.
    fn clips(self) -> u8 {
        if matches!(self, Act::Sit(_) | Act::Sleep) { 3 } else { 1 }
    }
}

/// A chicken: its looks, what it does and how far into it it is.
pub struct Chicken {
    look: ChickenLook,
    act: Act,
    /// The graph playing, from its first step on, and what drives it.
    player: Option<Player>,
    params: Params,
    /// What it does starts, over again if it is what it did, with the graph's next step.
    starts: bool,
    /// How fast it does it, and the time at that pace the graph is yet to be stepped by.
    pace: f32,
    owed: f32,
    /// The clips of its act still to come after the one playing, and what that one had left at the
    /// last step.
    clips: u8,
    left: f32,
    /// The plumage it was drawn in last, which it keeps till the one it is to have is loaded.
    shown: Option<Plumage>,
    /// What its build changes of the graph's pose, by bone; `None` till it is worked out.
    build: Option<Vec<(usize, Transform)>>,
    sounds: Vec<String>,
}

impl Chicken {
    pub fn new(look: ChickenLook) -> Chicken {
        let mut params = Params::default();
        params.id("mode", &Id::from("mode_in_game"));
        let mut chicken = Chicken { look, act: Act::Stand(0), player: None, params, starts: true, pace: 1.0, owed: 0.0, clips: 0, left: f32::INFINITY, shown: None, build: None, sounds: Vec::new() };
        chicken.params.id("life_stage", &Id::from(look.age.stage()));
        chicken.start(Act::Stand(0));
        chicken
    }

    pub fn look(&self) -> &ChickenLook {
        &self.look
    }

    /// Looks like `look` from the next frame on.
    pub fn dress(&mut self, look: ChickenLook) {
        if look == self.look {
            return;
        }
        if look.age != self.look.age {
            self.params.id("life_stage", &Id::from(look.age.stage()));
        }
        (self.look, self.build) = (look, None);
    }

    pub fn act(&self) -> Act {
        self.act
    }

    /// Starts `act`, over again if it is at it.
    pub fn start(&mut self, act: Act) {
        let (action, way) = act.action();
        self.params.id("action", &Id::from(action));
        self.params.set("action_variation", Val::Float(f32::from(way)));
        if let Act::Turn(degrees) = act {
            self.params.set("turn_angle", Val::Float(degrees));
        }
        (self.act, self.starts, self.pace) = (act, true, 1.0);
        (self.clips, self.left) = (act.clips() - 1, f32::INFINITY);
    }

    /// Goes on with `act`, or starts it.
    pub fn keep(&mut self, act: Act) {
        if self.act != act {
            self.start(act);
        }
    }

    /// Moves at `speed` (units a second) as it walks or runs: its legs keep up with the ground.
    pub fn moves(&mut self, speed: f32) {
        let own = self.look.scale() * if matches!(self.act, Act::Walk) { WALK } else { RUN };
        self.pace = (speed / own).clamp(0.6, 3.5);
    }

    /// What it does is over but for the blend into what it does next; what goes on till told
    /// otherwise (walking, running, flying) is so once a lap.
    pub fn over(&self) -> bool {
        self.clips == 0 && self.left - self.owed <= BLEND
    }

    /// Whether it is in water, which it floats on.
    pub fn floats(&mut self, in_water: bool) {
        self.params.set("in_water", Val::Bool(in_water));
    }

    /// Its head follows what is at `target` as it stands `at` a place turned `yaw` degrees, if it
    /// can turn its neck so far.
    pub fn watch(&mut self, target: Option<Vec3>, at: Vec3, yaw: f32) {
        let ahead = |target: Vec3| Quat::from_rotation_z(-yaw.to_radians()) * (target - at);
        let seen = target.map(ahead).filter(|to| to.y.atan2(to.x).to_degrees().abs() < TURNS_HEAD);
        self.params.set("has_lookat_target", Val::Bool(seen.is_some()));
        if let Some(to) = seen {
            self.params.set("lookat_target", Val::Vector(to / self.look.scale()));
        }
    }

    /// What it does next as it stands about, by the dice `roll` (0 to 1 each): mostly it looks
    /// about, now and then it sits down, does a trick or, `sleepy`, sleeps.
    pub fn idles(&self, roll: [f32; 2], sleepy: bool) -> Act {
        let of = |n: usize| ((roll[1] * n as f32) as usize).min(n - 1);
        let tricks = self.look.age.tricks();
        match roll[0] {
            // (It gets up from where it sat first.)
            _ if matches!(self.act, Act::Sit(_) | Act::Sleep) => Act::Stand(0),
            r if r < 0.66 => Act::Stand(of(3) as u8),
            r if r < 0.82 => Act::Trick(tricks[of(tricks.len())]),
            r if r < 0.94 || !sleepy => Act::Sit(of(4) as u8),
            _ => Act::Sleep,
        }
    }

    /// The sound events its clips started since the last call.
    pub fn take_sounds(&mut self) -> Vec<String> {
        std::mem::take(&mut self.sounds)
    }

    /// The graph stepped by the time it is owed, and its pose then.
    fn play(&mut self, graphs: &mut Library, vpk: &Vpk, rig: &Rig) -> Option<Locals> {
        if self.player.is_none() {
            self.player = Some(Player::new(graphs.graph(vpk, GRAPH)?));
        }
        let player = self.player.as_mut()?;
        let starts = std::mem::take(&mut self.starts);
        self.params.set("action_reset", Val::Bool(starts));
        let step = std::mem::take(&mut self.owed).min(MOST_STEP);
        let pose = player.update(step, &self.params, graphs, vpk, rig);
        let left = player.left();
        // The next of its clips plays.
        if left > self.left + BLEND {
            self.clips = self.clips.saturating_sub(1);
        }
        self.left = left;
        self.sounds.extend(player.sounds().map(str::to_owned));
        pose
    }
}

/// What the chickens have in common: the skeleton, its feet, and the poses their builds go to, by
/// bone: of each of [`BUILD`]'s sequences, in their order, the least and the most.
pub(crate) struct Body {
    rig: Rig,
    feet: [Option<usize>; 2],
    builds: Vec<[Vec<Transform>; 2]>,
}

impl Body {
    fn load(vpk: &Vpk) -> cs2_assets::Result<Body> {
        let skeleton = Skeleton::parse(&read_resource(vpk, SKELETON)?)?;
        let builds = Body::builds(vpk, &skeleton).map_err(|e| log::warn!("CS2 chickens' builds: {e}; they are all of the model's own")).unwrap_or_default();
        Ok(Body { feet: ["foot_L", "foot_R"].map(|foot| skeleton.bone(foot)), rig: Rig::alone(skeleton), builds })
    }

    fn builds(vpk: &Vpk, skeleton: &Skeleton) -> cs2_assets::Result<Vec<[Vec<Transform>; 2]>> {
        let model = read_resource(vpk, SEQUENCES)?;
        let pose = |name: String| {
            let sequence = embedded::read(&model, &name)?;
            let mut by_bone = vec![Transform::IDENTITY; skeleton.bones.len()];
            for ((bone, _), moved) in sequence.bones.iter().zip(sequence.frames.first().into_iter().flatten()) {
                if let Some(i) = skeleton.bone(bone) {
                    by_bone[i] = *moved;
                }
            }
            Ok(by_bone)
        };
        BUILD.iter().flat_map(|part| part.sequences).map(|name| Ok([pose(format!("chicken_{name}_min"))?, pose(format!("chicken_{name}_max"))?])).collect()
    }

    /// What `look`'s build changes, by bone: how far each of its bones is moved, turned and grown
    /// from where it is played (client.dll `sub_180D40860`, `sub_180D43C40`): half way along a part
    /// is the model as it is, from there on it goes to that part's least or to its most.
    fn built(&self, look: &ChickenLook) -> Vec<(usize, Transform)> {
        let Some(built) = look.built() else { return Vec::new() };
        let shares = BUILD.iter().zip(built).flat_map(|(part, share)| part.sequences.iter().map(move |_| share));
        let mut all = vec![Transform::IDENTITY; self.rig.arms.bones.len()];
        for (ends, share) in self.builds.iter().zip(shares) {
            for (bone, end) in all.iter_mut().zip(&ends[usize::from(share > 0.5)]) {
                *bone = over(bone, &Transform::IDENTITY.blend(end, (2.0 * share - 1.0).abs()));
            }
        }
        // (The sequences hold every bone, the most of them where they are.)
        let moves = |by: &Transform| by.translation.length() > 0.01 || (by.scale - 1.0).abs() > 0.005 || by.rotation.angle_between(Quat::IDENTITY) > 0.005;
        all.into_iter().enumerate().filter(|(_, by)| moves(by)).collect()
    }

    /// Puts `build` on the pose played, the whole of it moved for the feet to stay as high as they
    /// are played: longer legs lift the chicken. (Nothing in CS2's client does it, so there they go
    /// into the floor [INFERENCE].)
    fn build(&self, build: &[(usize, Transform)], pose: &mut Locals) {
        if build.is_empty() {
            return;
        }
        let height = |pose: &Locals| self.feet.iter().flatten().map(|&foot| self.rig.position(pose, foot).z * 0.5).sum::<f32>();
        let played = height(pose);
        for (bone, by) in build {
            if let Some(bone) = pose.arms.get_mut(*bone) {
                *bone = over(bone, by);
            }
        }
        let lift = played - height(pose);
        if let Some(root) = pose.arms.first_mut() {
            root.translation.z += lift;
        }
    }
}

/// `by`, given in `bone`'s own space, on top of it.
fn over(bone: &Transform, by: &Transform) -> Transform {
    Transform { translation: bone.translation + bone.rotation * (by.translation * bone.scale), scale: bone.scale * by.scale, rotation: bone.rotation * by.rotation }
}

/// A chicken's model in one plumage, bound to the skeleton they share.
pub(crate) struct Bird {
    model: Arc<GpuModel>,
    binding: Binding,
    body: Arc<Body>,
}

impl Loader {
    /// The chicken in `plumage`.
    pub(crate) fn chicken(&mut self, plumage: Plumage) -> cs2_assets::Result<Bird> {
        let body = match &self.chickens {
            Some(body) => Arc::clone(body),
            None => Arc::clone(self.chickens.insert(Arc::new(Body::load(&self.vpk)?))),
        };
        let (path, material) = plumage.model();
        let mut source = cs2_assets::mesh::Model::parse(&read_resource(&self.vpk, path)?)?;
        if let Some(material) = material {
            source.meshes.iter_mut().flat_map(|m| &mut m.draws).for_each(|d| material.clone_into(&mut d.material));
        }
        let model = self.upload_model(source, "", &[], Finish { skin: None, stickers: &[], material: None });
        log::info!("CS2 chicken: {path} ({})", material.unwrap_or("its own coat"));
        Ok(Bird { binding: Binding::new(&model.bones, &model.constraints, &body.rig.arms), model: Arc::new(model), body })
    }

    /// The chickens' graph and its clips.
    pub(crate) fn chicken_graph(&self) -> Library {
        let mut graphs = Library::default();
        if let Some(graph) = graphs.graph(&self.vpk, GRAPH) {
            Player::new(graph).read_ahead(&mut graphs, &self.vpk);
        }
        graphs
    }
}

/// The frame the chickens are drawn in.
pub struct ChickensFrame<'a> {
    /// The rendered view and its viewport: the world's projection.
    pub view: &'a gs_render::View,
    pub width: u32,
    pub height: u32,
    /// The seconds since the last.
    pub step: f32,
    /// The light where one stands, asked for those seen.
    pub light: &'a dyn Fn(Vec3) -> Light,
}

impl Layer {
    /// The flock drawn, each chicken where its feet are and turned `yaw` degrees, what it does
    /// played on; one still loading in its looks is seen as it was, one not seen yet not at all.
    pub fn chickens<'c>(&mut self, device: &wgpu::Device, f: &ChickensFrame, flock: impl Iterator<Item = (&'c mut Chicken, Vec3, f32)>) -> Option<Arc<dyn LayerDraw>> {
        self.collect();
        let view_proj = gs_render::camera::view_projection(f.view, f.width, f.height);
        let (mut draws, mut ao, mut worn) = (Vec::new(), Vec::new(), Vec::new());
        for (chicken, at, yaw) in flock {
            let wanted = chicken.look.plumage();
            if !self.chickens.contains_key(&wanted) {
                self.ask(Want::Chicken(wanted));
            }
            if matches!(self.chickens.get(&wanted), Some(Some(_))) {
                chicken.shown = Some(wanted);
            }
            worn.push(wanted);
            worn.extend(chicken.shown);
            let hat = chicken.look.hat();
            if let Some((hat, _)) = hat
                && !self.props.contains_key(hat.model)
            {
                self.ask(Want::Prop(hat.model.to_owned()));
            }
            chicken.owed += f.step * chicken.pace;
            let Some(Some(bird)) = chicken.shown.and_then(|plumage| self.chickens.get_mut(&plumage)) else { continue };
            let root = Mat4::from_scale_rotation_translation(Vec3::splat(chicken.look.scale()), Quat::from_rotation_z(yaw.to_radians()), at);
            let seen = bird.model.in_view(view_proj, root * Mat4::from_scale(Vec3::splat(REACH)));
            if !seen && !chicken.starts && chicken.owed < UNSEEN_STEP {
                continue;
            }
            let locals = chicken.play(&mut self.graphs, &self.vpk, &bird.body.rig);
            if !seen {
                continue;
            }
            let mut locals = locals.unwrap_or_else(|| bird.body.rig.reference());
            let look = chicken.look;
            bird.body.build(chicken.build.get_or_insert_with(|| bird.body.built(&look)), &mut locals);
            let posed = bird.binding.pose(&bird.body.rig.globals(&locals).arms);
            let palette = bird.binding.skin(&posed);
            let world: Vec<Mat4> = palette.iter().map(|m| root * *m).collect();
            ao.extend(bird.model.ao_object(&world, root));
            let place = Placement { view_proj, transform: root, eye: f.view.origin, light: (f.light)(at), weather: Weather::default(), view_model: false, legs: None, opacity: 1.0 };
            let mut add = |model: &Arc<GpuModel>, bytes: Vec<u8>| {
                if self.chicken_instances.len() <= draws.len() {
                    self.chicken_instances.push(Arc::new(self.pipeline.instance(device, "cs2 chicken")));
                }
                draws.push((Arc::clone(&self.chicken_instances[draws.len()]), Arc::clone(model), bytes));
            };
            add(&bird.model, bird.model.pose(&place, &palette));
            if let Some((hat, scale)) = hat
                && let Some(Some(model)) = self.props.get(hat.model)
                && let Some(on) = bird.model.attachment_frame(&posed, hat.on)
            {
                let place = Placement { transform: root * on * Mat4::from_scale(Vec3::splat(scale)), ..place };
                add(model, model.pose(&place, &vec![Mat4::IDENTITY; model.bones.len().max(1)]));
            }
        }
        self.chickens.retain(|plumage, _| worn.contains(plumage));
        (!draws.is_empty()).then(|| cs2_goldsrc::layer(Arc::new(self.pipeline.draw_instances(draws).with_ao(ao))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hen() -> Chicken {
        Chicken::new(ChickenLook::read(|name| CVARS.iter().find(|(cvar, _)| *cvar == name).map_or("", |(_, value)| value), 0))
    }

    #[test]
    fn her_legs_keep_up_with_the_ground_within_reason() {
        let mut hen = hen();
        hen.start(Act::Run { flaps: false });
        hen.moves(RUN * 1.4 * 2.0);
        assert_eq!(hen.pace, 2.0);
        hen.moves(5000.0);
        assert_eq!(hen.pace, 3.5);
        // What she starts next is at its own pace again.
        hen.start(Act::Stand(1));
        assert_eq!(hen.pace, 1.0);
        hen.start(Act::Walk);
        hen.moves(WALK * 1.4);
        assert!((hen.pace - 1.0).abs() < 1e-6);
    }

    #[test]
    fn she_gets_up_before_anything_else_and_does_only_what_her_age_can() {
        let mut hen = hen();
        hen.start(Act::Sleep);
        assert_eq!(hen.idles([0.7, 0.9], true), Act::Stand(0));
        hen.start(Act::Stand(0));
        for roll in 0..=100 {
            let act = hen.idles([0.75, roll as f32 / 100.0], true);
            assert!(matches!(act, Act::Trick(way) if Age::Hen.tricks().contains(&way)), "{act:?}");
        }
        // Not sleepy, she sits down instead.
        assert_eq!([true, false].map(|sleepy| hen.idles([0.99, 0.0], sleepy)), [Act::Sleep, Act::Sit(0)]);
    }

    /// A body on two legs, `foot`s 5 under it: long legs are twice as long, a fat one twice as wide,
    /// its legs as they were.
    fn body() -> Body {
        let bone = |z: f32| Transform { translation: Vec3::new(0.0, 0.0, z), ..Transform::IDENTITY };
        let skeleton = Skeleton {
            id: String::new(),
            bones: ["root", "leg", "foot_L", "foot_R"].map(str::to_owned).to_vec(),
            parents: vec![None, Some(0), Some(1), Some(1)],
            reference: vec![bone(7.0), bone(-2.0), bone(-5.0), bone(-5.0)],
            secondary: Vec::new(),
            masks: Vec::new(),
        };
        let grown = |bone: usize, scale: f32| {
            let mut pose = vec![Transform::IDENTITY; 4];
            pose[bone].scale = scale;
            pose
        };
        let mut fat = grown(0, 2.0);
        fat[1].scale = 0.5;
        let same = || [vec![Transform::IDENTITY; 4], vec![Transform::IDENTITY; 4]];
        let mut builds: Vec<_> = BUILD.iter().flat_map(|part| part.sequences).map(|_| same()).collect();
        builds[0][1] = fat;
        builds[2] = [grown(1, 0.5), grown(1, 2.0)];
        Body { feet: [Some(2), Some(3)], rig: Rig::alone(skeleton), builds }
    }

    #[test]
    fn a_build_is_the_models_own_half_way_and_keeps_the_feet_on_the_floor() {
        let body = body();
        let look = |fatness: &'static str, legs: &'static str| {
            let set = [("cs2_chicken_fatness", fatness), ("cs2_chicken_legs", legs)];
            ChickenLook::read(|name| set.iter().chain(&CVARS).find(|(cvar, _)| *cvar == name).map_or("", |(_, value)| value), 0)
        };
        assert!(body.built(&look("0.5", "0.5")).is_empty());
        assert_eq!(body.built(&look("0.5", "0.75")), [(1, Transform { scale: 1.5, ..Transform::IDENTITY })]);
        assert_eq!(body.built(&look("0.5", "0")), [(1, Transform { scale: 0.5, ..Transform::IDENTITY })]);
        // How high the root and the feet are: her legs twice as long, she stands 5 higher.
        let stands = |look: ChickenLook| {
            let mut pose = body.rig.reference();
            body.build(&body.built(&look), &mut pose);
            let bones = body.rig.globals(&pose).arms;
            [bones[0], bones[2], bones[3]].map(|bone| bone.w_axis.z)
        };
        assert_eq!(stands(look("0.5", "0.5")), [7.0, 0.0, 0.0]);
        assert_eq!(stands(look("0.5", "1")), [12.0, 0.0, 0.0]);
        // Fat, her legs start lower and are as long as they were.
        assert_eq!(stands(look("1", "0.5")), [9.0, 0.0, 0.0]);
    }
}
