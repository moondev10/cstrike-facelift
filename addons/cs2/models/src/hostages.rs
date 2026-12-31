//! CS2's hostage (`models/hostage/hostage.vmdl`) in place of the engine's (`hostage.mdl`, on old
//! maps `scientist.mdl`), posed by the engine's 1.6 animation as the agents are
//! ([`crate::retarget::HOSTAGE`]): it stands, walks, crouches and lies where the server's
//! hitboxes are. The model has four looks (its body group `hostage`), which a level's hostages
//! take in turn, as they are first seen, so that they can be told apart (how CS2 deals them out
//! was not found in its server's `CHostage` spawn, which names the one model).

use std::collections::HashMap;
use std::sync::Arc;

use cs2_assets::mesh::Model;
use cs2_assets::{Skeleton, read_resource};
use cs2_render::models::{GpuModel, Placement, Posed, Weather, bind_pose};
use glam::{Mat4, Vec3, Vec4};
use gs_render::{LayerDraw, Stage};
use gs_studio::anim::Mat3x4;
use gs_studio::model::StudioModel;

use crate::loader::{Loader, Want};
use crate::retarget::{HOSTAGE, Retarget};
use crate::standing::stand;
use crate::{Finish, Layer, vanity};

const MODEL: &str = "models/hostage/hostage.vmdl";
/// How many looks the hostage has: the choices of its body group (`hostage_@0`…`hostage_@3`).
pub const HOSTAGE_LOOKS: usize = 4;
/// The broken lenses of the second look's spectacles: seen through (csgo_glass), which these
/// models' programs do not draw; opaque they would be white discs over the eyes.
const GLASSES: &str = "characters/models/hostage/materials/hostage_head_glasses_variantb.vmat";
/// The overalls' material and a spot of plain cloth on its texture, the same for every look: no
/// seam, crease, button or stain, and no shade baked in.
const PLAIN: (&str, [f32; 2]) = ("characters/models/hostage/materials/hostage_body_varianta.vmat", [0.244, 0.635]);
/// The bone of the rope that ties the hostage's wrists together behind its back in CS2; the 1.6
/// hostages' hands are free.
const ROPE: &str = "rope_joint";

/// A hostage's model the engine is about to draw.
pub struct HostageModel<'a> {
    /// The hostage's entity: it keeps its look for the level.
    pub entity: usize,
    /// The engine's model and its bones as the engine posed them, in the world.
    pub model: &'a StudioModel,
    pub bones: &'a [Mat3x4],
    pub light: cs2_render::models::Light,
    /// How opaque the engine draws it.
    pub opacity: f32,
}

/// The frame's hostages.
pub struct HostagesFrame<'a> {
    /// The rendered view and its viewport: the world's projection.
    pub view: &'a gs_render::View,
    pub width: u32,
    pub height: u32,
    pub models: &'a [HostageModel<'a>],
}

/// CS2's hostage in one of its looks, bound standing ([`crate::standing`]), and how it follows each
/// 1.6 skeleton met so far (`None`: not a stock hostage's).
pub(crate) struct Hostage {
    model: Arc<GpuModel>,
    retargets: HashMap<u64, Option<Retarget>>,
    /// The rope's bone and where it is bound (model space).
    rope: Option<(usize, Vec3)>,
}

impl Layer {
    /// CS2's hostages drawn in place of the frame's, marking those it draws in `taken`, each with
    /// the stage it is drawn at (a faded one with the translucent, as the agents:
    /// [`Layer::players`]). A model of another skeleton than the stock hostages' keeps the
    /// engine's.
    pub fn hostages(&mut self, device: &wgpu::Device, f: &HostagesFrame, taken: &mut [bool]) -> Vec<(Stage, Arc<dyn LayerDraw>)> {
        self.collect();
        let view_proj = gs_render::camera::view_projection(f.view, f.width, f.height);
        let mut draws = Vec::new();
        // The faded ones, with how far off the view they are.
        let mut faded: Vec<(f32, Posed)> = Vec::new();
        let mut ao = Vec::new();
        for (m, taken) in f.models.iter().zip(taken.iter_mut()) {
            let nth = match self.hostage_entities.iter().position(|&e| e == m.entity) {
                Some(nth) => nth,
                // (One on another skeleton takes no look, nor has one loaded.)
                None if HOSTAGE.fits(m.model) => {
                    self.hostage_entities.push(m.entity);
                    self.hostage_entities.len() - 1
                }
                None => continue,
            };
            let look = nth % HOSTAGE_LOOKS;
            if self.hostages[look].is_none() {
                self.ask(Want::Hostage(look));
            }
            // Still loading: the engine's is drawn meanwhile.
            let Some(Some(hostage)) = self.hostages[look].as_mut() else { continue };
            let Hostage { model, retargets, rope } = hostage;
            let retarget = retargets.entry(m.model.skeleton).or_insert_with(|| {
                let r = Retarget::new(&model.bones, m.model, &HOSTAGE);
                if r.is_none() {
                    log::info!("CS2 hostages: {} is not on the stock hostages' skeleton and stays the engine's", m.model.name);
                }
                r
            });
            let Some(retarget) = retarget else { continue };
            *taken = true;
            // Faded out of sight, as the engine would draw it.
            if m.opacity <= 0.0 {
                continue;
            }
            let mut palette = retarget.palette(m.bones);
            // The rope drawn into a point inside the wrist it is on.
            if let Some((bone, bound)) = *rope {
                let at = palette[bone].transform_point3(bound);
                palette[bone] = Mat4::from_cols(Vec4::ZERO, Vec4::ZERO, Vec4::ZERO, at.extend(1.0));
            }
            let at = Placement { view_proj, transform: Mat4::IDENTITY, eye: f.view.origin, light: m.light, weather: Weather::default(), view_model: false, legs: None, opacity: m.opacity };
            let used = draws.len() + faded.len();
            if self.hostage_instances.len() <= used {
                self.hostage_instances.push(Arc::new(self.pipeline.instance(device, "cs2 hostage")));
            }
            let posed = (Arc::clone(&self.hostage_instances[used]), Arc::clone(model), model.pose(&at, &palette));
            if m.opacity < 1.0 {
                let root = m.bones.first().map_or(f.view.origin, |b| Vec3::new(b[0][3], b[1][3], b[2][3]));
                faded.push((root.distance(f.view.origin), posed));
            } else {
                // The model's own place: its first bone's skinning (the engine hands no root over).
                ao.extend(model.ao_object(&palette, palette.first().copied().unwrap_or(Mat4::IDENTITY)));
                draws.push(posed);
            }
        }
        let mut out: Vec<(Stage, Arc<dyn LayerDraw>)> = Vec::new();
        if !draws.is_empty() {
            out.push((Stage::Opaque, cs2_goldsrc::layer(Arc::new(self.pipeline.draw_instances(draws).with_ao(ao)))));
        }
        if !faded.is_empty() {
            faded.sort_by(|a, b| b.0.total_cmp(&a.0));
            let draw = self.pipeline.draw_instances(faded.into_iter().map(|(_, posed)| posed).collect());
            out.push((Stage::Translucent, cs2_goldsrc::layer(Arc::new(self.pipeline.faded(draw)))));
        }
        out
    }

    /// Another level: its hostages take their looks anew.
    pub fn forget_hostages(&mut self) {
        self.hostage_entities.clear();
    }
}

impl Loader {
    /// CS2's hostage in look `look`.
    pub(crate) fn hostage(&mut self, look: usize) -> cs2_assets::Result<Hostage> {
        let choice = format!("hostage_@{look}");
        let mut source = Model::parse(&read_resource(&self.vpk, MODEL)?)?;
        if let Some(bone) = HOSTAGE.lacks(&source.bones) {
            return Err(cs2_assets::Error::Unsupported(format!("{MODEL} has no bone {bone} to pose it by")));
        }
        source.meshes.iter_mut().for_each(|m| m.draws.retain(|d| d.material != GLASSES));
        let groups = source.mesh_mask(&choice);
        stand(&mut source, groups, &Skeleton::parse(&read_resource(&self.vpk, vanity::SKELETON)?)?, PLAIN);
        let rope = source.bones.iter().position(|b| b.name == ROPE).map(|b| (b, bind_pose(&source.bones)[b].w_axis.truncate()));
        let model = self.upload_model(source, &choice, &[], Finish { skin: None, stickers: &[], material: None });
        log::info!("CS2 hostages: {MODEL} ({choice})");
        Ok(Hostage { model: Arc::new(model), retargets: HashMap::new(), rope })
    }
}
