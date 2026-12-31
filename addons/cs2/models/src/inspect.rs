//! An item inspected (CS2's inspect popup, its `MapItemPreviewPanel`): the gun or the knife a
//! team's loadout paints — its finish, its stickers, its charm — posed as its model's
//! `inventory_inspect` sequence (the scene's preview entity plays it: `weapon_state inspect`),
//! or the gloves it wears playing their model's `inspect_loop` (the gloves' preview entity's
//! `DefaultAnim`), where the scene puts it.

use std::sync::Arc;

use cs2_assets::anim::Transform;
use cs2_assets::embedded::Animation;
use cs2_anim::twist::{self, TiltTwist};
use cs2_assets::read_resource;
use cs2_items::TeamLoadout;
use cs2_render::models::{GpuModel, Instance, Light, Placement, Weather, bind_pose};
use glam::{Mat4, Vec3};
use gs_render::LayerDraw;

use crate::loader::{Loader, locked};
use crate::modules::{self, Modules};
use crate::{Layer, Shown, charm, weapons, world};

/// The model's sequence the preview entity plays for a gun or knife inspected, and the
/// gloves' loop.
const POSE: &str = "inventory_inspect";
const GLOVES_LOOP: &str = "inspect_loop";

/// What a slot of the loadout holds to inspect: a gun (its item name, `weapon_ak47`), the
/// team's knife, or its gloves (those chosen, else the team's default ones: `t_gloves`,
/// `ct_gloves`, as the loadout's hands slot holds them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectItem {
    Gun(String),
    Knife,
    Gloves,
}

/// The frame an inspected item is drawn in: the view and its viewport, where the item goes
/// (the scene's place for it, turned as the panel turns it), the light there, the time
/// (seconds, running: the charm swings by it).
pub struct InspectFrame<'a> {
    pub view: &'a gs_render::View,
    pub width: u32,
    pub height: u32,
    pub transform: Mat4,
    pub light: Light,
    pub time: f64,
}

/// An item loaded to inspect: its model, its bones as posed (model space) and their skinning
/// matrices, its twist constraints (gloves' wrists follow their hands), the animation posing it
/// each frame (from the time of its first frame, into its pose), its charm, its counter and
/// name tag, and a uniform each for it, the charm and those.
pub(crate) struct Inspected {
    pub(crate) model: Arc<GpuModel>,
    /// Its bones' bind poses' inverses.
    inverse_bind: Vec<Mat4>,
    posed: Vec<Mat4>,
    twists: Vec<TiltTwist>,
    palette: Vec<Mat4>,
    playing: Option<(Animation, Option<f64>, Vec<Transform>)>,
    charm: Option<charm::Charm>,
    pub(crate) modules: Modules,
    instances: [Arc<Instance>; 2 + modules::MOST],
}

impl Layer {
    /// `item` of team `team`'s loadout ([`crate::loadout::T`], `CT`) drawn where `f` puts it
    /// (loaded at its first frame: seconds of work); `None` when it cannot be loaded.
    pub fn inspected(&mut self, device: &wgpu::Device, team: usize, item: &InspectItem, f: &InspectFrame) -> Option<Arc<dyn LayerDraw>> {
        let key = (team.min(1), item.clone());
        if self.inspected.as_ref().is_none_or(|shown| shown.outdated || shown.key != key) {
            let it = self.load_inspected(device, &key).map_err(|e| log::warn!("CS2 inspect {item:?}: {e}")).ok();
            self.inspected = Some(Shown { key, it, outdated: false });
        }
        let it = self.inspected.as_mut()?.it.as_mut()?;
        if let Some((anim, started, pose)) = &mut it.playing {
            let t = (f.time - *started.get_or_insert(f.time)) as f32;
            anim.sample(t, true, pose);
            posed(&it.model, &anim.bones, pose, &mut it.posed);
            for t in &mut it.twists {
                t.evaluate(&mut it.posed);
            }
            skinned(&it.inverse_bind, &it.posed, &mut it.palette);
        }
        let at = Placement {
            view_proj: gs_render::camera::view_projection(f.view, f.width, f.height),
            transform: f.transform,
            eye: f.view.origin,
            light: f.light,
            weather: Weather::default(),
            view_model: false,
            legs: None,
            opacity: 1.0,
        };
        let mut posed = vec![(Arc::clone(&it.instances[0]), Arc::clone(&it.model), it.model.pose(&at, &it.palette))];
        if let Some(charm) = &mut it.charm
            && let Some(frame) = it.model.attachment_on_bone(&it.posed, charm.attachment)
        {
            let palette = charm.palette(f.transform, frame, f.time, &it.model.colliders(&it.posed, f.transform));
            let world = Placement { transform: Mat4::IDENTITY, ..at };
            posed.push((Arc::clone(&it.instances[1]), Arc::clone(&charm.model), charm.model.pose(&world, &palette)));
        }
        let modules = it.modules.pose(&it.model, &it.posed, &at, self.counter.counts());
        posed.extend(it.instances[2..].iter().zip(modules).map(|(instance, (model, bytes))| (Arc::clone(instance), model, bytes)));
        Some(cs2_goldsrc::layer(Arc::new(self.pipeline.draw_instances(posed))))
    }

    fn load_inspected(&mut self, device: &wgpu::Device, (team, item): &(usize, InspectItem)) -> cs2_assets::Result<Inspected> {
        let missing = |what: String| cs2_assets::Error::NotFound(what);
        let instances = ["cs2 inspected item", "cs2 inspected charm", "cs2 inspected module", "cs2 inspected module"].map(|label| Arc::new(self.pipeline.instance(device, label)));
        let worn = self.loadout.teams[*team].clone();
        let key = match item {
            InspectItem::Gloves => {
                let default = if *team == crate::loadout::T { "t_gloves" } else { "ct_gloves" };
                let (model, path) = locked(&self.loader).inspected_gloves(&worn, default)?;
                let anim = cs2_assets::embedded::read(&read_resource(&self.vpk, &path)?, GLOVES_LOOP)?;
                log::info!("CS2 inspect: {path} as team {team} wears them");
                let inverse_bind = bind_pose(&model.bones).iter().map(Mat4::inverse).collect();
                let twists = twist::resolve(&model.bones, &model.constraints);
                return Ok(Inspected { model, inverse_bind, posed: Vec::new(), twists, palette: Vec::new(), playing: Some((anim, None, Vec::new())), charm: None, modules: Modules::default(), instances });
            }
            InspectItem::Knife => weapons::KNIFE,
            InspectItem::Gun(name) => {
                let catalog = self.catalog();
                weapons::WEAPONS
                    .iter()
                    .find(|w| catalog.as_ref().and_then(|c| c.item_by_model(w.model)).is_some_and(|i| i.name == *name))
                    .map(|w| w.engine)
                    .ok_or_else(|| missing(format!("a CS2 weapon for {name}")))?
            }
        };
        let (weapon, charm) = locked(&self.loader).inspected(&worn, *team, key)?;
        let world::WorldWeapon { path, model, modules, .. } = weapon;
        let anim = cs2_assets::embedded::read(&read_resource(&self.vpk, &path)?, POSE)?;
        let inverse_bind: Vec<Mat4> = bind_pose(&model.bones).iter().map(Mat4::inverse).collect();
        let (mut posed_bones, mut palette) = (Vec::new(), Vec::new());
        posed(&model, &anim.bones, anim.frames.first().map_or(&[][..], Vec::as_slice), &mut posed_bones);
        let mut twists = twist::resolve(&model.bones, &model.constraints);
        for t in &mut twists {
            t.evaluate(&mut posed_bones);
        }
        skinned(&inverse_bind, &posed_bones, &mut palette);
        let posed = posed_bones;
        log::info!("CS2 inspect: {path} as team {team} wears it");
        Ok(Inspected { model, inverse_bind, posed, twists, palette, playing: None, charm, modules, instances })
    }
}

impl Loader {
    /// The CS2 weapon engine view model `key` names, as [`Loader::world`] skins it, and the
    /// charm the loadout of the team (`t`) hangs on it.
    pub(crate) fn inspected(&mut self, team: &TeamLoadout, t: usize, key: &str) -> cs2_assets::Result<(world::WorldWeapon, Option<charm::Charm>)> {
        let weapon = self.world(team, t, key)?;
        let charm = self.charm(self.catalog().as_deref(), team, weapon.modules.item(), weapon.legacy);
        Ok((weapon, charm))
    }

    /// The gloves the team's loadout chose (else item `default`), skinned as it says, and their
    /// model's path.
    pub(crate) fn inspected_gloves(&mut self, team: &TeamLoadout, default: &str) -> cs2_assets::Result<(Arc<GpuModel>, String)> {
        let catalog = self.catalog();
        let gloves = team.gloves.as_deref().unwrap_or(default);
        let path = catalog.as_ref().and_then(|c| c.item(gloves)?.model_player.clone()).ok_or_else(|| cs2_assets::Error::NotFound(format!("a model of {gloves}")))?;
        let skin = self.skin_plan(catalog.as_deref(), team, gloves);
        let model = self.upload(&path, "", &[], crate::Finish { skin: skin.as_ref(), stickers: &[], material: None })?;
        Ok((Arc::new(model), path))
    }
}

/// `model`'s bones in model space as `pose` (the animation's `bones`' parent-space transforms)
/// places them (by name; the bind pose for a bone it lacks), into `out`.
fn posed(model: &GpuModel, bones: &[(String, Option<usize>)], pose: &[Transform], out: &mut Vec<Mat4>) {
    out.clear();
    for b in &model.bones {
        let local = match bones.iter().position(|(name, _)| *name == b.name).and_then(|k| pose.get(k)) {
            Some(t) => Mat4::from_scale_rotation_translation(Vec3::splat(t.scale), t.rotation, t.translation),
            None => {
                let [x, y, z, w] = b.rotation;
                Mat4::from_rotation_translation(glam::Quat::from_xyzw(x, y, z, w).normalize(), Vec3::from(b.position))
            }
        };
        let parent = b.parent.and_then(|p| out.get(p)).copied().unwrap_or(Mat4::IDENTITY);
        out.push(parent * local);
    }
}

/// The skinning matrices of bones posed in model space as `posed`, their bind poses' inverses
/// `inverse_bind`, into `out`.
fn skinned(inverse_bind: &[Mat4], posed: &[Mat4], out: &mut Vec<Mat4>) {
    out.clear();
    out.extend(posed.iter().zip(inverse_bind).map(|(g, inverse)| *g * *inverse));
}
