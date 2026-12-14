//! CS2's particle systems in the game's world (muzzle flashes, shells, weather): a system
//! (`.vpcf`) and its children run on control points the game places — where the system's own
//! control point configuration says (an attachment's place and axes, a fixed place) — and are
//! drawn by CS2's own `spritecard` shaders into the game's frame, seen through its camera; the
//! models some draw at their particles are for the game to draw ([`Effect::models`]).

use std::collections::HashMap;
use std::sync::Arc;

use cs2_assets::Vpk;
use cs2_render::mboit::{self, Mboit};

use crate::cards::{Cards, Inputs, Mode, Output, Prepared};
use crate::textures::TexId;
use crate::textures::{create_texture, write_texture};
use crate::cards::Particles;
use crate::system::{self as particles, Camera, Def, Texels, WorldSystem};

pub use crate::system::{Collide, Driver, ModelDraw, ProjectedDraw};

/// A particle system and its children as loaded, for every effect of it.
#[derive(Debug, Clone)]
pub struct Definition(Arc<Def>);

impl Definition {
    pub fn load(vpk: &Arc<Vpk>, path: &str) -> Result<Definition, String> {
        particles::load_def(vpk, path).map(Definition)
    }

    /// It has control point configuration `name` (`m_controlPointConfigurations`).
    pub fn has_config(&self, name: &str) -> bool {
        self.0.has_config(name)
    }
}

/// A run of a system in the world.
pub struct Effect(WorldSystem);

impl Effect {
    /// A run of `definition`, placed by its control point configuration `config` (else its
    /// first but the editor's preview), its draws from `seed`.
    pub fn new(definition: &Definition, config: &str, seed: u32) -> Effect {
        Effect(WorldSystem::new(&definition.0, config, seed))
    }

    /// What places its control points.
    pub fn drivers(&self) -> &[Driver] {
        self.0.drivers()
    }

    /// Control point `cp` at `pos`, turned to `axes` (forward, left, up).
    pub fn place(&mut self, cp: usize, pos: [f32; 3], axes: [[f32; 3]; 3]) {
        self.0.place(cp, pos, axes);
    }

    /// A step of `dt` seconds in `world`.
    /// The game's view at `pos`, turned to `axes` (forward, left, up): where the systems that
    /// go by the player take them to be.
    pub fn view(&mut self, pos: [f32; 3], axes: [[f32; 3]; 3]) {
        self.0.view(pos, axes);
    }

    pub fn step(&mut self, dt: f32, world: Option<&dyn Collide>) {
        self.0.step(dt, world);
    }

    /// It is over: nothing more to show.
    pub fn finished(&self) -> bool {
        self.0.finished()
    }

    /// The particles of its systems (parents before their children), each's.
    pub fn counts(&self) -> Vec<usize> {
        self.0.counts()
    }

    /// The materials its systems throw onto the world at their particles
    /// (`C_OP_RenderProjected`).
    pub fn projected(&self) -> Vec<ProjectedDraw> {
        self.0.projected()
    }

    /// The models its systems draw at their particles (`C_OP_RenderModels`).
    pub fn models(&self) -> Vec<ModelDraw> {
        self.0.models()
    }
}

/// The game's view of its world: the eye and its axes, the field of view across (degrees), the
/// projection (world to wgpu's clip space, by columns) and the view's size in pixels.
#[derive(Debug, Clone, Copy)]
pub struct View {
    pub origin: [f32; 3],
    pub forward: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub fov: f32,
    pub world_to_clip: [f32; 16],
    pub size: (u32, u32),
}

/// A texture a renderer reads, uploaded: its id among the painter's, its texels (kept, so their
/// address stays its key), its views as stored and as sRGB.
struct Uploaded {
    id: TexId,
    _texels: Arc<Texels>,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    srgb: Option<wgpu::TextureView>,
}

/// Draws effects into the game's frame pass (its format, depth and samples), their textures
/// uploaded once.
pub struct Painter {
    cards: Cards,
    textures: HashMap<usize, Uploaded>,
    next: u32,
    /// MBOIT for the frame, built the first time a scene is given (`None` inside: it could not).
    mboit: Option<Option<Arc<Mboit>>>,
    /// MBOIT runs even without particles (smokes are to be drawn in it).
    pub mboit_always: bool,
}

/// A frame's effects ready to record into the frame's pass, in its viewport and depth range:
/// those drawn into it, and those through MBOIT (its passes recorded before the pass reading
/// the frame's depth, its light laid over the frame in it).
pub struct Drawn {
    plain: Vec<Prepared>,
    mboit: Option<MboitDrawn>,
}

/// The MBOIT passes' draws of a frame (at its size and at the mixed resolution), its targets,
/// the smokes drawn with them ("Smoke Full": in the full-resolution passes, their light pass
/// first), and `mboitfinal`'s draw of them.
struct MboitDrawn {
    mboit: Arc<Mboit>,
    frame: Arc<mboit::Frame>,
    moments: Vec<Prepared>,
    light: Vec<Prepared>,
    mixed_moments: Vec<Prepared>,
    mixed_light: Vec<Prepared>,
    smokes: Option<cs2_render::smoke_render::Prepared>,
    composite: mboit::Composite,
}

impl Drawn {
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        for p in &self.plain {
            p.draw(pass);
        }
        if let Some(m) = &self.mboit {
            m.composite.draw(pass);
        }
    }

    /// Whether it reads the frame's depth (MBOIT's passes test against it).
    pub fn reads_depth(&self) -> bool {
        self.mboit.is_some()
    }

    /// The MBOIT targets it draws into, if it goes through MBOIT.
    pub fn mboit_frame(&self) -> Option<&Arc<mboit::Frame>> {
        self.mboit.as_ref().map(|m| &m.frame)
    }

    /// The frame's smokes, drawn in its full-resolution MBOIT passes.
    pub fn set_smokes(&mut self, smokes: cs2_render::smoke_render::Prepared) {
        if let Some(m) = self.mboit.as_mut() {
            m.smokes = Some(smokes);
        }
    }

    /// MBOIT's passes, against the frame's depth `depth` as drawn so far; the smokes' light
    /// pass first ("SmokeLPVSetup").
    pub fn passes(&self, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView) {
        if let Some(m) = &self.mboit {
            if let Some(s) = &m.smokes {
                s.light_pass(encoder);
            }
            let mixed = !m.mixed_light.is_empty();
            m.mboit.passes(encoder, &m.frame, depth, mixed, m.smokes.as_ref().map(|s| (s.view(), s.six())), |step, pass| {
                let draws = match step {
                    mboit::Step::Moments => &m.moments,
                    mboit::Step::Light => &m.light,
                    mboit::Step::MixedMoments => &m.mixed_moments,
                    mboit::Step::MixedLight => &m.mixed_light,
                    mboit::Step::SmokeMaskQuarter | mboit::Step::SmokeMomentsQuarter | mboit::Step::SmokeLightQuarter | mboit::Step::SmokeMaskHalf | mboit::Step::SmokeMomentsHalf | mboit::Step::SmokeLightHalf | mboit::Step::SmokeMask | mboit::Step::SmokeMoments | mboit::Step::SmokeLight => {
                        if let Some(s) = &m.smokes {
                            s.draw(pass, step);
                        }
                        return;
                    }
                };
                draws.iter().for_each(|p| p.draw(pass));
            });
        }
    }

    pub fn is_empty(&self) -> bool {
        self.plain.is_empty() && self.mboit.is_none()
    }
}

impl std::fmt::Debug for Drawn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Drawn({} batches, MBOIT {} + {} mixed)", self.plain.len(), self.mboit.as_ref().map_or(0, |m| m.light.len()), self.mboit.as_ref().map_or(0, |m| m.mixed_light.len()))
    }
}

impl Painter {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat, depth: Option<wgpu::TextureFormat>, samples: u32) -> Painter {
        Painter { cards: Cards::new(device, queue, Output { format, depth, samples, encode: true }), textures: HashMap::new(), next: 0, mboit: None, mboit_always: false }
    }

    /// A new frame: what the last frame's draws gave the GPU is let go. Once a frame, before its
    /// first [`Painter::draw`] (a frame's draws keep each other's bytes).
    pub fn begin_frame(&mut self) {
        self.cards.begin_frame();
    }

    /// `effects` as `view` sees them: with `scene`, drawn by CS2's world programs reading it (its
    /// lights, fog) through MBOIT (`r_csgo_mboit` 1: the moments and light passes into its
    /// targets, at the frame's size or, a mixed resolution renderer's near systems, at the
    /// mixed resolution; `mboitfinal` over the frame); else by Panorama's into the frame. In the
    /// frame [`Painter::begin_frame`] began.
    pub fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, effects: &[&Effect], view: &View, scene: Option<&cs2_render::particle_scene::ParticleScene>) -> Drawn {
        // The projection's Y down: CS2's shaders flip their output's.
        let mut clip = view.world_to_clip;
        for c in 0..4 {
            clip[c * 4 + 1] = -clip[c * 4 + 1];
        }
        let focal = 1.0 / (view.fov.to_radians() / 2.0).tan().max(1e-3);
        let camera = Camera { origin: view.origin, forward: view.forward, right: view.right, up: view.up, focal, clip: Some(clip) };
        let (w, h) = (view.size.0 as f32, view.size.1 as f32);
        if scene.is_some() && self.mboit.is_none() {
            self.mboit = Some(self.cards.mboit(device).map(Arc::new));
        }
        let mboit = scene.and(self.mboit.clone().flatten());
        let frame = mboit.as_ref().map(|m| m.frame(view.size));
        // The mixed resolution's view (`sub_1811DE800`: its size over the scale) and its
        // `PerViewConstantBufferCsgo_t` (+588 the scale, +600 one over it).
        let scale = mboit::MIXED_SCALE;
        let (mw, mh) = ((view.size.0 / scale) as f32, (view.size.1 / scale) as f32);
        let mixed_csgo = scene.map(|s| cs2_render::particle_scene::mixed_csgo(&s.csgo, scale as f32));
        let (mut plain, mut moments, mut light, mut mixed_moments, mut mixed_light) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for effect in effects {
            for batch in effect.0.draws(&camera, w, h) {
                let textures = batch.textures.iter().map(|(name, t)| (*name, self.texture(device, queue, t))).collect();
                let (batch_view, size, mixed) = match (batch.mixed, &frame) {
                    (Some(v), Some(_)) => (v, [mw, mh], true),
                    _ => (batch.view, [w, h], false),
                };
                let particles = Particles {
                    features: batch.features,
                    view: batch_view,
                    vertex: batch.vertex,
                    pixel: batch.pixel,
                    textures,
                    instances: batch.instances,
                    count: batch.count,
                    trail: batch.trail,
                    viewport: [0.0, 0.0, size[0], size[1]],
                    scissor: [0.0, 0.0, size[0], size[1]],
                };
                let Painter { cards, textures, .. } = self;
                let by_id = |id: TexId, srgb: bool| textures.values().find(|u| u.id == id).map(|u| if srgb { u.srgb.as_ref().unwrap_or(&u.view).clone() } else { u.view.clone() });
                match &frame {
                    Some(f) if mixed => {
                        let csgo = mixed_csgo.as_deref();
                        mixed_moments.extend(cards.prepare(device, &by_id, &particles, None, Mode::Moments, Inputs { scene, moments: None, csgo }));
                        mixed_light.extend(cards.prepare(device, &by_id, &particles, None, Mode::Light, Inputs { scene, moments: Some(&f.mixed), csgo }));
                    }
                    Some(f) => {
                        moments.extend(cards.prepare(device, &by_id, &particles, None, Mode::Moments, Inputs { scene, moments: None, csgo: None }));
                        light.extend(cards.prepare(device, &by_id, &particles, None, Mode::Light, Inputs { scene, moments: Some(&f.full), csgo: None }));
                    }
                    None => plain.extend(cards.prepare(device, &by_id, &particles, None, if scene.is_some() { Mode::World } else { Mode::Panorama }, Inputs { scene, moments: None, csgo: None })),
                }
            }
        }
        self.cards.upload(queue);
        // MBOIT runs for the particles, or for smokes the caller is about to give
        // ([`Painter::mboit_always`]).
        let always = self.mboit_always;
        let mboit = mboit.zip(frame).filter(|_| always || !light.is_empty() || !mixed_light.is_empty()).map(|(mboit, frame)| {
            let composite = mboit.composite(&frame);
            MboitDrawn { mboit, frame, moments, light, mixed_moments, mixed_light, smokes: None, composite }
        });
        Drawn { plain, mboit }
    }

    /// What `definition` draws with is put on the GPU now (read and decoded here: where it
    /// is loaded, not in the frame its first particle shows in).
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, definition: &Definition) {
        let mut textures = Vec::new();
        definition.0.textures(&mut textures);
        for texels in &textures {
            self.texture(device, queue, texels);
        }
    }

    /// `texels`' texture, uploaded the first time.
    fn texture(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, texels: &Arc<Texels>) -> TexId {
        let key = Arc::as_ptr(texels) as usize;
        if let Some(u) = self.textures.get(&key) {
            return u.id;
        }
        let (texture, view, srgb) = create_texture(device, texels.format, (texels.width, texels.height));
        match texels.data() {
            Ok(data) => write_texture(device, queue, (&texture, texels.format), [0, 0, texels.width, texels.height], &data),
            Err(e) => log::warn!("CS2 particles: {e}"),
        }
        let id = TexId(self.next);
        self.next += 1;
        self.textures.insert(key, Uploaded { id, _texels: Arc::clone(texels), _texture: texture, view, srgb });
        id
    }
}
