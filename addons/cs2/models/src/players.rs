//! The players drawn as their team's CS2 agent (the loadout's, third person, its own gloves)
//! in place of the engine's player models, posed by the engine's 1.6 animation ([`Retarget`]):
//! what the engine animated is what the server's hitboxes follow, so the agent stands where
//! the shots land.

use std::collections::HashMap;
use std::sync::Arc;

use cs2_render::models::{GpuModel, Instance, Legs, Pipeline, Placement, Posed, Weather};
use glam::{Mat4, Vec3, Vec4};
use gs_render::{LayerDraw, Stage};
use gs_studio::anim::Mat3x4;
use gs_studio::model::StudioModel;

use crate::loader::{Loader, Want};
use crate::retarget::{AGENT, Retarget};
use crate::{Layer, loadout};

/// A player model the engine is about to draw.
pub struct PlayerModel<'a> {
    /// The player's team (`TeamInfo`: 1 T, 2 CT, else none).
    pub team: i32,
    /// The engine's model and its bones as the engine posed them, in the world.
    pub model: &'a StudioModel,
    pub bones: &'a [Mat3x4],
    pub light: cs2_render::models::Light,
    /// The player the view looks out of, whom the engine does not draw.
    pub unseen: bool,
    /// How opaque the engine draws it: 1, less for a player the server fades.
    pub opacity: f32,
    /// The colour it glows in (linear, its alpha how much it covers; CS2's glow,
    /// [`cs2_render::models::GlowDraw`]), if it glows.
    pub glow: Option<[f32; 4]>,
    /// The one colour it is drawn over in ([`cs2_render::models::TintDraw`]), if it is.
    pub tint: Option<cs2_render::models::TintLook>,
}

/// The frame's player models.
pub struct PlayersFrame<'a> {
    /// The rendered view and its viewport: the world's projection.
    pub view: &'a gs_render::View,
    pub width: u32,
    pub height: u32,
    pub models: &'a [PlayerModel<'a>],
    /// The agents stand in for the models the engine draws.
    pub agents: bool,
    /// What is drawn of the player the view looks out of: their legs, their shadow.
    pub legs: bool,
    pub own_shadow: bool,
}

/// The frame's draws of the players: the models', each at its stage, and the glows' around
/// them, which go after everything in the world, its smokes too.
pub struct PlayersDraws {
    pub models: Vec<(Stage, Arc<dyn LayerDraw>)>,
    pub glow: Option<Arc<dyn LayerDraw>>,
}

/// A team's agent: its model and how it follows each 1.6 skeleton met so far
/// ([`StudioModel::skeleton`]: a retarget goes by the bones' places and measures how they rest;
/// `None` when they cannot be matched), and a uniform for each copy drawn in a frame.
pub(crate) struct Agent {
    pub(crate) model: Arc<GpuModel>,
    retargets: HashMap<u64, Option<Retarget>>,
    instances: Vec<Arc<Instance>>,
    /// The uniforms of the body the view looks out of: its legs', their depth's, its shadow's.
    body: [Option<Arc<Instance>>; 3],
    /// What the legs are drawn without ([`ABOVE`]): each part's root bone, where it is bound
    /// (model space) and the part's bones.
    above: Vec<(usize, Vec3, Vec<usize>)>,
}

/// What the first-person legs are drawn without: the arms and the head, each drawn into the
/// point it grows from. CS2's view is at its model's eyes, 64 units up, where its arms never
/// come into it and its head is around it; 1.6's is 53 up and over the hull's middle, behind
/// and under the head of its animations, with the arms across it.
const ABOVE: [&str; 3] = ["clavicle_L", "clavicle_R", "neck_0"];

/// The depths the legs are drawn between over the world: past the engine's view model (which
/// it draws up to 0.3 of the depth range), before anything of the world (0.31 is 5.8 units
/// off the eye, within CS2's near plane).
const LEGS_DEPTHS: [f32; 2] = [0.3, 0.31];

/// How high over its player's feet CS2's view is, standing (where its model's eyes are). The
/// legs' body is drawn with its eyes where the view is, in every stance, as CS2's view is at its
/// model's eyes: its eyes reckoned that high over its resting head's joint, from where the 1.6
/// animation puts the head. A fixed drop of the standing views' difference (CS2's 64 against
/// 1.6's 53) left a ducked body's eyes over the ducked view (1.6's 30 over the feet, its head
/// lower by less), the view in the chest, the hips before it strafing ducked. The legs are drawn
/// over the world whatever its depth, so the floor does not cut the feet this puts under it.
const VIEW_HEIGHT: f32 = 64.0;

impl Agent {
    pub(crate) fn new(model: GpuModel) -> Self {
        let bound = cs2_render::models::bind_pose(&model.bones);
        let above = ABOVE
            .iter()
            .filter_map(|root| {
                let part = crate::world::under(&model.bones, root);
                let &first = part.first()?;
                Some((first, bound.get(first)?.w_axis.truncate(), part))
            })
            .collect();
        Self { model: Arc::new(model), retargets: HashMap::new(), instances: Vec::new(), body: [None, None, None], above }
    }
}

impl Layer {
    /// The agents drawn in place of the frame's player models, marking those it draws in
    /// `taken`, each with the stage it is drawn at: a player the server fades drawn as faded
    /// ([`Pipeline::faded`], with the translucent), one it hides not at all. A player in
    /// neither team, or whose agent or model cannot be matched, keeps the engine's model. Of the
    /// player the view looks out of, what the frame asks for: the legs as CS2 draws them in
    /// first person and the body's shadow.
    pub fn players(&mut self, device: &wgpu::Device, f: &PlayersFrame, taken: &mut [bool]) -> PlayersDraws {
        self.collect();
        let view_proj = gs_render::camera::view_projection(f.view, f.width, f.height);
        let (forward, ..) = gs_render::camera::angle_vectors(f.view.angles);
        let mut used = [0usize; 2];
        let mut draws = Vec::new();
        // The faded ones, with how far off the view they are.
        let mut faded: Vec<(f32, Posed)> = Vec::new();
        let mut ao = Vec::new();
        let mut glowing = Vec::new();
        // The tinted ones, opaque and faded: each drawn over after its own drawing.
        let (mut tinted, mut tinted_faded) = (Vec::new(), Vec::new());
        let mut out: Vec<(Stage, Arc<dyn LayerDraw>)> = Vec::new();
        let mut legs_draw = None;
        for (m, taken) in f.models.iter().zip(taken.iter_mut()) {
            let t = match m.team {
                1 => loadout::T,
                2 => loadout::CT,
                _ => continue,
            };
            // The legs go by CS2's own rule of when its layers draw them.
            let legs = if m.unseen && f.legs { Legs::of(forward, f.width as f32 / f.height.max(1) as f32) } else { None };
            let wanted = if m.unseen { legs.is_some() || f.own_shadow } else { f.agents };
            if *taken || !wanted {
                continue;
            }
            // Faded out of sight, as the engine would draw it.
            if !m.unseen && m.opacity <= 0.0 {
                *taken = true;
                continue;
            }
            if self.agents[t].is_none() || !self.outdated.is_empty() {
                self.ask(Want::Agent(t));
            }
            // Still loading: a player is the engine's meanwhile, not one nobody sees; of the body
            // the view looks out of nothing is drawn.
            if self.agents[t].is_none() {
                *taken = m.unseen;
                continue;
            }
            let Some(Some(agent)) = self.agents[t].as_mut() else { continue };
            let bones = &agent.model.bones;
            let retarget = agent.retargets.entry(m.model.skeleton).or_insert_with(|| {
                let r = Retarget::new(bones, m.model, &AGENT);
                if r.is_none() {
                    log::warn!("CS2 players: {} cannot pose the agent (bones missing)", m.model.name);
                }
                r
            });
            let Some(retarget) = retarget else { continue };
            let palette = retarget.palette(m.bones);
            let eyes = retarget.eyes(m.bones, VIEW_HEIGHT);
            let opacity = if m.unseen { 1.0 } else { m.opacity };
            let at = Placement { view_proj, transform: Mat4::IDENTITY, eye: f.view.origin, light: m.light, weather: Weather::default(), view_model: false, legs, opacity };
            // The model's own place: its first bone's skinning (the engine hands no root over).
            let proxy = agent.model.ao_object(&palette, palette.first().copied().unwrap_or(Mat4::IDENTITY));
            *taken = true;
            if m.unseen {
                let [legs_instance, depth_instance, shadow_instance] = &mut agent.body;
                // The shadow is the body's as it stands.
                if f.own_shadow {
                    let instance = Arc::clone(shadow_instance.get_or_insert_with(|| Arc::new(self.pipeline.instance(device, "cs2 own shadow"))));
                    let at = Placement { legs: None, ..at };
                    let draw = self.pipeline.draw_instances(vec![(instance, Arc::clone(&agent.model), agent.model.pose(&at, &palette))]);
                    out.push((Stage::Opaque, cs2_goldsrc::layer(Arc::new(Pipeline::shadows_only(draw)))));
                }
                if let Some(legs) = legs {
                    // The legs' body without its arms and head, its head's place under the view.
                    let mut palette = palette;
                    for (root, bound, part) in &agent.above {
                        let at = palette[*root].transform_point3(*bound);
                        let into = Mat4::from_cols(Vec4::ZERO, Vec4::ZERO, Vec4::ZERO, at.extend(1.0));
                        for &b in part {
                            palette[b] = into;
                        }
                    }
                    let under_view = eyes.map_or(Vec3::ZERO, |e| f.view.origin - e);
                    let at = Placement { transform: Mat4::from_translation(under_view), ..at };
                    let over = Placement { legs: Some(Legs { over: Some(LEGS_DEPTHS), ..legs }), ..at };
                    let posed = |slot: &mut Option<Arc<Instance>>, at: &Placement| {
                        let instance = Arc::clone(slot.get_or_insert_with(|| Arc::new(self.pipeline.instance(device, "cs2 legs"))));
                        vec![(instance, Arc::clone(&agent.model), agent.model.pose(at, &palette))]
                    };
                    let (seen, depth) = (posed(legs_instance, &over), posed(depth_instance, &at));
                    let draw = self.pipeline.legs(self.pipeline.draw_instances(seen), depth);
                    // CS2's legs place their AO proxies (`cl_firstperson_legs_aoproxy`).
                    legs_draw = Some(cs2_goldsrc::layer(Arc::new(Pipeline::no_shadows(draw).with_ao(proxy.into_iter().collect()))));
                }
                continue;
            }
            let bytes = agent.model.pose(&at, &palette);
            if agent.instances.len() <= used[t] {
                agent.instances.push(Arc::new(self.pipeline.instance(device, "cs2 player")));
            }
            let posed = (Arc::clone(&agent.instances[used[t]]), Arc::clone(&agent.model), bytes);
            used[t] += 1;
            if let Some(color) = m.glow {
                glowing.push((Arc::clone(&posed.0), Arc::clone(&posed.1), color));
            }
            if opacity < 1.0 {
                if let Some(tint) = m.tint {
                    tinted_faded.push((Arc::clone(&posed.0), Arc::clone(&posed.1), tint));
                }
                let root = m.bones.first().map_or(f.view.origin, |b| Vec3::new(b[0][3], b[1][3], b[2][3]));
                faded.push((root.distance(f.view.origin), posed));
            } else {
                if let Some(tint) = m.tint {
                    tinted.push((Arc::clone(&posed.0), Arc::clone(&posed.1), tint));
                }
                ao.extend(proxy);
                draws.push(posed);
            }
        }
        if !draws.is_empty() {
            out.push((Stage::Opaque, cs2_goldsrc::layer(Arc::new(self.pipeline.draw_instances(draws).with_ao(ao)))));
        }
        if !tinted.is_empty() {
            out.push((Stage::Opaque, cs2_goldsrc::layer(Arc::new(self.pipeline.tint(device, tinted)))));
        }
        // The legs last of the opaque models: what is drawn after them tests their pushed-back
        // depth and would come through them (CS2's world layers leave their pixels alone).
        if let Some(draw) = legs_draw {
            out.push((Stage::Opaque, draw));
        }
        if !faded.is_empty() {
            faded.sort_by(|a, b| b.0.total_cmp(&a.0));
            let draw = self.pipeline.draw_instances(faded.into_iter().map(|(_, posed)| posed).collect());
            out.push((Stage::Translucent, cs2_goldsrc::layer(Arc::new(self.pipeline.faded(draw)))));
        }
        if !tinted_faded.is_empty() {
            out.push((Stage::Translucent, cs2_goldsrc::layer(Arc::new(self.pipeline.tint(device, tinted_faded)))));
        }
        // CS2's glows, around the agents drawn this frame.
        let glow = (!glowing.is_empty()).then(|| cs2_goldsrc::layer(Arc::new(self.pipeline.glow(device, glowing, (f.width, f.height)))));
        PlayersDraws { models: out, glow }
    }
}

impl Loader {
    /// Agent `agent` of team `t`, third person with its own gloves; `None` when it cannot be
    /// loaded.
    pub(crate) fn agent(&mut self, agent: &str, t: usize) -> Option<Agent> {
        let path = self.agent_model(agent, t);
        match self.upload(&path, "thirdperson_default", &[], crate::Finish { skin: None, stickers: &[], material: None }) {
            Ok(model) => {
                log::info!("CS2 players: {path} for team {t}");
                Some(Agent::new(model))
            }
            Err(e) => {
                log::warn!("CS2 players: {path}: {e}");
                None
            }
        }
    }
}
