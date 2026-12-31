//! CS2's particle systems in the game's world (muzzle flashes, shells, weather): a system
//! (`.vpcf`) and its children run on control points the game places — where the system's own
//! control point configuration says (an attachment's place and axes, a fixed place) — and are
//! drawn by CS2's own `spritecard` shaders into the game's frame, seen through its camera; the
//! models some draw at their particles are for the game to draw ([`Effect::models`]).

use std::collections::HashMap;
use std::sync::Arc;

use cs2_assets::Vpk;
use cs2_render::mboit::{self, Mboit};
use cs2_render::vfx::textures::upload_both;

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

    /// The system at `path`, its own particles drawn by the renderers of the system at
    /// `drawn_by`.
    pub fn load_drawn_by(vpk: &Arc<Vpk>, path: &str, drawn_by: &str) -> Result<Definition, String> {
        particles::load_def_drawn_by(vpk, path, drawn_by).map(Definition)
    }

    /// The system that runs in its place once as many of it run as the second says
    /// (`m_hFallback`, `m_nFallbackMaxCount`).
    pub fn fallback(&self) -> Option<(&str, usize)> {
        self.0.fallback()
    }

    /// It is the same system as `other`, loaded once for both.
    pub fn same(&self, other: &Definition) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// How far from the eye it is still drawn (`m_flMaxDrawDistance`).
    pub fn max_draw(&self) -> f32 {
        self.0.max_draw()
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

    /// The game's view at `pos`, turned to `axes` (forward, left, up): where the systems that
    /// go by the player take them to be.
    pub fn view(&mut self, pos: [f32; 3], axes: [[f32; 3]; 3]) {
        self.0.view(pos, axes);
    }

    /// The light where it is, linear (the sun's, what comes from around): its particles take as
    /// much of it as their renderers say, and glow by themselves as much as those say; a full
    /// light without it being told.
    pub fn light(&mut self, light: [f32; 3]) {
        self.0.light(light);
    }

    /// A step of `dt` seconds in `world`.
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

    /// Where its particles are.
    pub fn places(&self) -> impl Iterator<Item = [f32; 3]> + '_ {
        self.0.places()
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

/// How the world's effects show, drawn by Panorama's combos: as CS2 shows them, or, not CS2's,
/// paler and brighter ([`Look::of`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// The power their light is raised to.
    power: f32,
    /// How much of what CS2 draws into the frame's bloom alone goes into the frame, the rest into
    /// the bloom.
    bare: f32,
}

impl Look {
    pub const CS2: Look = Look { power: 1.0, bare: 0.0 };

    /// `contrast` of the way (0–1) from CS2's look to the far one: their light as if encoded for
    /// the display once more (a faint smoke shows white), what is there for the bloom drawn as it
    /// is (an explosion white through). The frame's share of that grows slowly at first: it is
    /// up to hundreds of times as bright as white.
    pub fn of(contrast: f32) -> Look {
        /// The display's gamma.
        const GAMMA: f32 = 2.2;
        Look { power: 1.0 - contrast * (1.0 - 1.0 / GAMMA), bare: contrast.powi(3) }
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

/// A texture a renderer reads, uploaded: its texels (kept, so their address stays its key), its
/// views as stored and as sRGB.
struct Uploaded {
    _texels: Arc<Texels>,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    srgb: Option<wgpu::TextureView>,
}

/// Draws effects into the game's frame pass (its format, depth and samples), their textures
/// uploaded once.
pub struct Painter {
    cards: Cards,
    /// By their ids, and the id of the one with the texels at an address.
    textures: Vec<Uploaded>,
    ids: HashMap<usize, TexId>,
    /// MBOIT for the frame, built the first time a scene is given (`None` inside: it could not).
    mboit: Option<Option<Arc<Mboit>>>,
}

/// A frame's effects ready to record into the frame's pass, in its viewport and depth range:
/// those drawn into it, and those through MBOIT (its passes recorded before the pass reading
/// the frame's depth, its light laid over the frame in it); and what they draw into the frame's
/// bloom alone, for whoever resolves the frame ([`Drawn::take_glow`]).
pub struct Drawn {
    plain: Vec<Prepared>,
    glow: Vec<Prepared>,
    mboit: Option<MboitDrawn>,
}

/// What a frame's effects draw into its bloom alone ([`cs2_render::post::Glow`]).
struct Glowing(Vec<Prepared>);

impl std::fmt::Debug for Glowing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Glowing({} batches)", self.0.len())
    }
}

impl cs2_render::Draw for Glowing {
    fn upload(&self, _write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {}

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.0.iter().for_each(|p| p.draw(pass));
    }
}

/// The MBOIT passes' draws of a frame (at its size and at the mixed resolution) and its targets.
struct MboitDrawn {
    mboit: Arc<Mboit>,
    frame: Arc<mboit::Frame>,
    moments: Vec<Prepared>,
    light: Vec<Prepared>,
    mixed_moments: Vec<Prepared>,
    mixed_light: Vec<Prepared>,
}

impl Drawn {
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        for p in &self.plain {
            p.draw(pass);
        }
        if let Some(m) = &self.mboit {
            m.mboit.composite(&m.frame, pass);
        }
    }

    /// Whether it reads the frame's depth (MBOIT's passes test against it).
    pub fn reads_depth(&self) -> bool {
        self.mboit.is_some()
    }

    /// MBOIT's passes, against the frame's depth `depth` as drawn so far.
    pub fn passes(&self, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView) {
        if let Some(m) = &self.mboit {
            let mixed = !m.mixed_light.is_empty();
            m.mboit.passes(encoder, &m.frame, depth, mixed, |step, pass| {
                let draws = match step {
                    mboit::Step::Moments => &m.moments,
                    mboit::Step::Light => &m.light,
                    mboit::Step::MixedMoments => &m.mixed_moments,
                    mboit::Step::MixedLight => &m.mixed_light,
                };
                draws.iter().for_each(|p| p.draw(pass));
            });
        }
    }

    /// Nothing to record into the frame's pass.
    pub fn is_empty(&self) -> bool {
        self.plain.is_empty() && self.mboit.is_none()
    }

    /// What they draw into the frame's bloom alone, if anything.
    pub fn take_glow(&mut self) -> Option<Arc<dyn cs2_render::Draw>> {
        let glow = std::mem::take(&mut self.glow);
        (!glow.is_empty()).then(|| Arc::new(Glowing(glow)) as Arc<dyn cs2_render::Draw>)
    }
}

impl std::fmt::Debug for Drawn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Drawn({} batches, MBOIT {} + {} mixed)", self.plain.len(), self.mboit.as_ref().map_or(0, |m| m.light.len()), self.mboit.as_ref().map_or(0, |m| m.mixed_light.len()))
    }
}

impl Painter {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat, depth: Option<wgpu::TextureFormat>, samples: u32) -> Painter {
        Painter { cards: Cards::new(device, queue, Output { format, depth, samples }), textures: Vec::new(), ids: HashMap::new(), mboit: None }
    }

    /// A new frame: what the last frame's draws gave the GPU is let go. Once a frame, before its
    /// first [`Painter::draw`] (a frame's draws keep each other's bytes).
    pub fn begin_frame(&mut self) {
        self.cards.begin_frame();
    }

    /// `effects` as `view` sees them: with `scene`, drawn by CS2's world programs reading it (its
    /// lights, fog) through MBOIT (`r_csgo_mboit` 1: the moments and light passes into its
    /// targets, at the frame's size or, a mixed resolution renderer's near systems, at the
    /// mixed resolution; `mboitfinal` over the frame); else by Panorama's into the frame, as
    /// `look` has them. In the frame [`Painter::begin_frame`] began.
    pub fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, effects: &[&Effect], view: &View, scene: Option<&cs2_render::particle_scene::ParticleScene>, look: Look) -> Drawn {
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
        let scale = mboit::MIXED_SCALE as f32;
        let mixed_csgo = scene.map(|s| cs2_render::particle_scene::mixed_csgo(&s.csgo, scale));
        // The view over the frame, its bloom (of a size of its own) and the mixed resolution.
        let quarter = cs2_render::post::QUARTER as f32;
        let [full, blooming, mixed] = [1.0, quarter, scale].map(|k| particles::view_constants(&camera, w / k, h / k));
        let (mut plain, mut glow, mut moments, mut light, mut mixed_moments, mut mixed_light) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for batches in crate::threads::map(effects, |effect| effect.0.draws(&camera)) {
            for batch in batches {
                let textures = batch.textures.iter().map(|(name, t)| (*name, self.texture(device, queue, t))).collect();
                let mut particles = Particles {
                    features: batch.features,
                    view: Arc::clone(&full),
                    vertex: batch.vertex,
                    pixel: batch.pixel,
                    textures,
                    instances: batch.instances,
                    count: batch.count,
                    viewport: [0.0, 0.0, w, h],
                    scissor: [0.0, 0.0, w, h],
                };
                let Painter { cards, textures, .. } = self;
                let by_id = |id: TexId, srgb: bool| textures.get(id.0 as usize).map(|u| if srgb { u.srgb.as_ref().unwrap_or(&u.view).clone() } else { u.view.clone() });
                match &frame {
                    _ if batch.bloom => {
                        if look.bare > 0.0 && scene.is_none() {
                            plain.extend(cards.prepare(device, &by_id, &particles, None, Mode::Panorama, Inputs { tone: Some([look.power, look.bare]), ..Default::default() }));
                        }
                        if look.bare < 1.0 {
                            particles.view = Arc::clone(&blooming);
                            glow.extend(cards.prepare(device, &by_id, &particles, None, Mode::Glow, Inputs { tone: Some([1.0, 1.0 - look.bare]), ..Default::default() }));
                        }
                    }
                    Some(f) if batch.mixed => {
                        particles.view = Arc::clone(&mixed);
                        let csgo = mixed_csgo.as_deref();
                        mixed_moments.extend(cards.prepare(device, &by_id, &particles, None, Mode::Moments, Inputs { scene, csgo, ..Default::default() }));
                        mixed_light.extend(cards.prepare(device, &by_id, &particles, None, Mode::Light, Inputs { scene, moments: Some(&f.mixed), csgo, tone: None }));
                    }
                    Some(f) => {
                        moments.extend(cards.prepare(device, &by_id, &particles, None, Mode::Moments, Inputs { scene, ..Default::default() }));
                        light.extend(cards.prepare(device, &by_id, &particles, None, Mode::Light, Inputs { scene, moments: Some(&f.full), ..Default::default() }));
                    }
                    None => plain.extend(cards.prepare(device, &by_id, &particles, None, if scene.is_some() { Mode::World } else { Mode::Panorama }, Inputs { scene, tone: Some([look.power, 1.0]), ..Default::default() })),
                }
            }
        }
        self.cards.upload(queue);
        let mboit = mboit.zip(frame).filter(|_| !light.is_empty() || !mixed_light.is_empty()).map(|(mboit, frame)| MboitDrawn { mboit, frame, moments, light, mixed_moments, mixed_light });
        Drawn { plain, glow, mboit }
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
        if let Some(id) = self.ids.get(&key) {
            return *id;
        }
        // As CS2 keeps it where the device takes that: an explosion's sheet alone, decoded, was
        // 64 megabytes.
        let bc = device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        let stored = texels.stored().filter(|_| bc).and_then(|m| upload_both(device, queue, "cs2 particle texture", &m, bc).map_err(|e| log::warn!("CS2 particles: {texels:?}: {e}")).ok());
        let (texture, view, srgb) = stored.unwrap_or_else(|| {
            let made = create_texture(device, texels.format, (texels.width, texels.height));
            match texels.data() {
                Ok(data) => write_texture(device, queue, (&made.0, texels.format), [0, 0, texels.width, texels.height], &data),
                Err(e) => log::warn!("CS2 particles: {e}"),
            }
            made
        });
        let id = TexId(self.textures.len() as u32);
        self.textures.push(Uploaded { _texels: Arc::clone(texels), _texture: texture, view, srgb });
        self.ids.insert(key, id);
        id
    }
}
