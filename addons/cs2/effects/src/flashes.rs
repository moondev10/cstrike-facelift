//! CS2's muzzle flashes in place of the engine's sprites. As the engine's view model fires a
//! muzzle flash at one of its attachments, the CS2 gun's own particle system for its shots (its
//! model's shot event's) starts at the CS2 attachment standing in for it, placed as the system's
//! control point configuration says (following the gun), and is drawn by CS2's own `spritecard`
//! shaders after the gun, through its projection. As a player's gun fires one, CS2's same gun's
//! system starts there in its third-person configuration, turned the way the player faces, and
//! is drawn with the world's translucent things.

use std::collections::HashMap;
use std::sync::Arc;

use cs_plugin::WorldFlash;
use cs2_particles::world::{Definition, Drawn, Effect, Painter, View};
use cs2_models::{Layer, Muzzle};
use glam::{Mat4, Vec3};
use gs_render::{LayerDraw, Renderer};

/// The configuration a first-person flash is placed by when its system has one, and a
/// third-person flash's.
const FIRST_PERSON: &str = "fps_view";
const THIRD_PERSON: &str = "thirdperson";
/// The longest step an effect runs at once (a frame missed runs as this).
const MAX_STEP: f64 = 0.1;

/// The flashes running (the view model's and the world's) and what draws them.
pub(crate) struct Flashes {
    definitions: HashMap<String, Option<Definition>>,
    /// The materials the systems warmed throw onto the world (an explosion's scorch): each
    /// level's world reads them as it loads ([`Flashes::thrown`]).
    thrown: Vec<String>,
    view_model: Vec<Effect>,
    world: Vec<Effect>,
    painter: Painter,
    /// The frame's time last run at.
    last: Option<f64>,
    /// The next flash's draws.
    seed: u32,
}

/// A control point placed: which, where, and its axes (forward, left, up).
pub(crate) type Placed = (usize, [f32; 3], [[f32; 3]; 3]);

/// Flashes' draw at a stage of the frame.
#[derive(Debug)]
struct FlashDraw(Drawn);

impl LayerDraw for FlashDraw {
    fn upload(&self, _write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {}

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.0.record(pass);
    }
}

/// The frame's draws of the flashes: the view model's, the world's, and the models the
/// world's systems draw at their particles (an explosion's debris).
pub(crate) struct Draws {
    pub view_model: Option<Arc<dyn LayerDraw>>,
    pub world: Option<Arc<dyn LayerDraw>>,
    pub models: Vec<cs2_particles::world::ModelDraw>,
    /// The materials the world's effects throw onto it (an explosion's scorch).
    pub projected: Vec<cs2_particles::world::ProjectedDraw>,
}

/// The scale across a projection gives (its first row's): 1 / tan of half its field of view.
pub(crate) fn focal(view_proj: Mat4) -> f32 {
    Vec3::new(view_proj.x_axis.x, view_proj.y_axis.x, view_proj.z_axis.x).length().max(1e-3)
}

/// `m`'s axes (forward, left, up).
pub(crate) fn axes_of(m: Mat4) -> [[f32; 3]; 3] {
    let axis = |v: glam::Vec4| v.truncate().normalize_or_zero().to_array();
    [axis(m.x_axis), axis(m.y_axis), axis(m.z_axis)]
}

/// What CS2's particle shaders take of the frame's `view` seen through `view_proj` over `size`.
pub(crate) fn seen(view: &gs_render::View, view_proj: Mat4, size: (u32, u32)) -> View {
    let (forward, right, up) = gs_render::camera::angle_vectors(view.angles);
    View {
        origin: view.origin.to_array(),
        forward: forward.to_array(),
        right: right.to_array(),
        up: up.to_array(),
        fov: 2.0 * (1.0 / focal(view_proj)).atan().to_degrees(),
        world_to_clip: view_proj.to_cols_array(),
        size,
    }
}

impl Flashes {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue, renderer: &Renderer) -> Flashes {
        Flashes {
            definitions: HashMap::new(),
            thrown: Vec::new(),
            view_model: Vec::new(),
            world: Vec::new(),
            painter: Painter::new(device, queue, cs2_render::post::FORMAT, Some(renderer.depth_format()), cs2_render::post::samples()),
            last: None,
            seed: 1,
        }
    }

    /// The flash of `muzzle`: of the gun's shot systems, the one for its attachment (a silenced
    /// one at the silencer's end, `muzzle_flash2`, where the gun has both kinds) whose
    /// configuration places it there.
    pub(crate) fn fire(&mut self, layer: &Layer, muzzle: &Muzzle) {
        let silencer = muzzle.attachment == "muzzle_flash2";
        let silenced = |name: &str| name.contains("silenced");
        let both = muzzle.effects.iter().any(|(n, _)| silenced(n)) && muzzle.effects.iter().any(|(n, _)| !silenced(n));
        let candidates: Vec<&(String, String)> = muzzle.effects.iter().filter(|(n, _)| !both || silenced(n) == silencer).collect();
        let mut chosen = None;
        for (name, config) in candidates {
            let Some(definition) = self.definition(layer, name) else { continue };
            let effect = [FIRST_PERSON, config.as_str()].into_iter().map(|c| Effect::new(&definition, c, self.seed)).find(|e| e.drivers().iter().any(|d| d.cp == 0 && d.attachment.as_ref().and_then(Option::as_deref) == Some(muzzle.attachment)));
            match effect {
                Some(e) => {
                    chosen = Some(e);
                    break;
                }
                None => chosen = chosen.or_else(|| Some(Effect::new(&definition, config, self.seed))),
            }
        }
        self.seed = self.seed.wrapping_add(0x9e37_79b9);
        if let Some(mut effect) = chosen {
            Self::place(&mut effect, layer, muzzle.attachment);
            self.view_model.push(effect);
        }
    }

    /// The flash of a player's gun (`flash`): CS2's same gun's shot system (an unsilenced one
    /// where it has both) in its third-person configuration (else its event's), at the muzzle,
    /// turned the way the player faces [INFERENCE: level; the entity's pitch is the model's],
    /// its fixed points where the configuration puts them. Nothing for a gun CS2 has not.
    pub(crate) fn fire_world(&mut self, layer: &mut Layer, flash: &WorldFlash) {
        let effects = layer.shot_effects(&flash.weapon);
        let silenced = |name: &str| name.contains("silenced");
        let Some((name, config)) = effects.iter().find(|(n, _)| !silenced(n)).or_else(|| effects.first()) else { return };
        let Some(definition) = self.definition(layer, name) else { return };
        let config = if definition.has_config(THIRD_PERSON) { THIRD_PERSON } else { config.as_str() };
        let mut effect = Effect::new(&definition, config, self.seed);
        self.seed = self.seed.wrapping_add(0x9e37_79b9);
        let (forward, left) = {
            let (s, c) = flash.angles[1].to_radians().sin_cos();
            ([c, s, 0.0], [-s, c, 0.0])
        };
        let at = Mat4::from_cols(Vec3::from(forward).extend(0.0), Vec3::from(left).extend(0.0), Vec3::Z.extend(0.0), Vec3::from(flash.origin).extend(1.0));
        let drivers: Vec<_> = effect.drivers().to_vec();
        for d in drivers {
            let m = if d.attachment.is_some() { at } else { Mat4::IDENTITY };
            effect.place(d.cp, m.transform_point3(Vec3::from(d.offset)).to_array(), axes_of(m));
        }
        self.world.push(effect);
    }

    /// System `name` started in the world at `origin`, its control points all there, turned as
    /// the world is (as client.dll starts a grenade's explosion effect, `sub_1807D3280`: the
    /// system with its first control point at `m_vecExplodeEffectOrigin`).
    pub(crate) fn burst(&mut self, layer: &Layer, name: &str, origin: [f32; 3]) {
        let Some(definition) = self.definition(layer, name) else { return };
        let mut effect = Effect::new(&definition, "", self.seed);
        self.seed = self.seed.wrapping_add(0x9e37_79b9);
        let drivers: Vec<_> = effect.drivers().to_vec();
        for d in drivers {
            effect.place(d.cp, origin, axes_of(Mat4::IDENTITY));
        }
        effect.place(0, origin, axes_of(Mat4::IDENTITY));
        self.world.push(effect);
    }

    /// Every one of the systems `names` loads (what an effect's stand-in is taken on); and
    /// what they draw is loaded now, not as the first of them starts in a game (an HE
    /// explosion's nineteen systems' textures and its debris' models): each is run `seconds`
    /// on and drawn as it goes, to nowhere.
    pub(crate) fn warm(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, layer: &mut Layer, names: &[&str], seconds: f32) -> bool {
        const STEP: f32 = 0.05;
        if !names.iter().all(|name| self.definition(layer, name).is_some()) {
            return false;
        }
        let (eye, view_proj) = (Vec3::new(-200.0, 0.0, 60.0), Mat4::IDENTITY);
        let view = View { origin: eye.to_array(), forward: [1.0, 0.0, 0.0], right: [0.0, -1.0, 0.0], up: [0.0, 0.0, 1.0], fov: 90.0, world_to_clip: view_proj.to_cols_array(), size: (16, 16) };
        for name in names {
            let Some(definition) = self.definition(layer, name) else { continue };
            self.painter.prepare(device, queue, &definition);
            let mut effect = Effect::new(&definition, "", 1);
            effect.place(0, [0.0; 3], axes_of(Mat4::IDENTITY));
            let mut models: Vec<String> = Vec::new();
            for k in 0..(seconds / STEP).ceil() as u32 {
                effect.step(STEP, None);
                if k % 4 == 0 {
                    // Drawn to warm its pipelines, not shown: a frame of its own.
                    self.painter.begin_frame();
                    drop(self.painter.draw(device, queue, &[&effect], &view, None));
                    for m in effect.models() {
                        if !models.iter().any(|known| *known == *m.model) {
                            models.push(m.model.to_string());
                        }
                    }
                    for p in effect.projected() {
                        if !self.thrown.iter().any(|known| *known == *p.material) {
                            self.thrown.push(p.material.to_string());
                        }
                    }
                }
            }
            let props: Vec<cs2_models::Prop> = models.iter().map(|m| cs2_models::Prop { model: m, transform: Mat4::IDENTITY }).collect();
            let light = cs2_goldsrc::model_light(&gs_render::StudioLight::FULLBRIGHT);
            drop(layer.props(device, &cs2_models::PropsFrame { props: &props, view_proj, eye, light }));
        }
        true
    }

    /// The materials the warmed systems throw are read into `world` now (a level's world keeps
    /// its own), not in the frame of the level's first explosion.
    pub(crate) fn thrown(&self, queue: &wgpu::Queue, layer: &Layer, world: &cs2_level::Scene) {
        let list: Vec<cs2_render::map::Projected> =
            self.thrown.iter().map(|material| cs2_render::map::Projected { material, at: Vec3::ZERO, normal: Vec3::Z, radius: 1.0, roll: 0.0, tint: [0.0; 4], depths: [0.0, 1.0], age: None }).collect();
        world.project(queue, layer.vpk(), &list);
        world.project(queue, layer.vpk(), &[]);
    }

    /// System `name` started in the world, its control points `cps` placed (each's place and
    /// axes: forward, left, up).
    pub(crate) fn start(&mut self, layer: &Layer, name: &str, cps: &[Placed]) {
        let Some(definition) = self.definition(layer, name) else { return };
        let mut effect = Effect::new(&definition, "", self.seed);
        self.seed = self.seed.wrapping_add(0x9e37_79b9);
        for &(cp, pos, axes) in cps {
            effect.place(cp, pos, axes);
        }
        self.world.push(effect);
    }

    /// Every one of the systems `names` is loaded.
    pub(crate) fn loaded(&self, names: &[&str]) -> bool {
        names.iter().all(|name| self.definitions.get(*name).is_some_and(Option::is_some))
    }

    /// `name`'s definition, loaded the first time.
    fn definition(&mut self, layer: &Layer, name: &str) -> Option<Definition> {
        self.definitions
            .entry(name.to_owned())
            .or_insert_with(|| Definition::load(layer.vpk(), name).map_err(|e| log::warn!("CS2 muzzle flash {name}: {e}")).ok())
            .clone()
    }

    /// `effect`'s control points where its configuration places them on the gun drawn last
    /// (an attachment's frame, the muzzle's for the gun itself), or in the world.
    fn place(effect: &mut Effect, layer: &Layer, muzzle: &str) {
        let drivers: Vec<_> = effect.drivers().to_vec();
        for d in drivers {
            let at = match &d.attachment {
                Some(name) => layer.attachment_frame(name.as_deref().unwrap_or(muzzle)),
                None => Some(Mat4::IDENTITY),
            };
            if let Some(m) = at {
                effect.place(d.cp, m.transform_point3(Vec3::from(d.offset)).to_array(), axes_of(m));
            }
        }
    }

    /// The frame at `time`: the flashes run on, the view model's following the gun, and are
    /// drawn as `view` sees them: the view model's through the gun's projection, the world's
    /// through the world's. The world's run in `ground` (what their particles land on), told
    /// where the view is.
    pub(crate) fn frame(&mut self, host: &cs_plugin::Host, layer: &Layer, view: &gs_render::View, size: (u32, u32), time: f64, ground: Option<&cs2_level::Scene>) -> Draws {
        let dt = self.last.map_or(0.0, |last| (time - last).clamp(0.0, MAX_STEP)) as f32;
        self.last = Some(time);
        let muzzle = layer.muzzle(0).map(|m| m.attachment).unwrap_or("muzzle_flash");
        for effect in &mut self.view_model {
            Self::place(effect, layer, muzzle);
            effect.step(dt, None);
        }
        let ground = ground.map(crate::weather::Ground);
        let (forward, right, up) = gs_render::camera::angle_vectors(view.angles);
        for effect in &mut self.world {
            effect.view(view.origin.to_array(), [forward.to_array(), (-right).to_array(), up.to_array()]);
            effect.step(dt, ground.as_ref().map(|g| g as &dyn cs2_particles::world::Collide));
        }
        self.view_model.retain(|e| !e.finished());
        self.world.retain(|e| !e.finished());
        // One frame for both draws: the view model's bytes are not the world's to write over.
        self.painter.begin_frame();
        let mut draw = |effects: &[Effect], view_proj: Mat4| {
            let effects: Vec<&Effect> = effects.iter().collect();
            let drawn = self.painter.draw(host.device, host.queue, &effects, &seen(view, view_proj, size), None);
            (!drawn.is_empty()).then(|| Arc::new(FlashDraw(drawn)) as Arc<dyn LayerDraw>)
        };
        let view_model = layer.view_proj().filter(|_| !self.view_model.is_empty()).and_then(|p| draw(&self.view_model, p));
        let world = (!self.world.is_empty()).then(|| draw(&self.world, gs_render::camera::view_projection(view, size.0, size.1))).flatten();
        Draws { view_model, world, models: self.world.iter().flat_map(Effect::models).collect(), projected: self.world.iter().flat_map(Effect::projected).collect() }
    }
}
