//! CS2's smoke grenades: each smoke standing ([`RenderFrame::smokes`]) is CS2's voxel smoke
//! ([`cs2_render::smoke`]: its server's fill and its client's fluid, ten steps a second as the
//! server's `sub_1809CFDC0` runs them) grown in the GoldSrc world's solid on a thread of its
//! own, drawn by CS2's programs ([`cs2_render::smoke_render`]) over all that stands in the frame
//! before it, lit where it stands by the CS2 scene, or by the engine where its own world is
//! drawn. The engine's cloud of a smoke shows in every frame CS2's does not: where nothing is
//! open for it to grow in, past the sixteen CS2 has slots for, while its programs are being
//! built.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;

use cs2_level::{Moment, Scene, SceneLight, SolidBrush, Solids};
use cs2_render::map::ProbeVolume;
use cs2_render::particle_scene::{self, ParticleScene, Probes, ViewFog};
use cs2_render::smoke::{self, Grid, Volume, World};
use cs2_render::smoke_render::{self, Instance, SmokeRender, Visible};
use cs2_render::vfx::Library;
use cs2_render::vfx::textures::Textures;
use cs_plugin::{RenderFrame, Smoke, Stage};
use glam::{Mat3, Vec3};
use gs_render::{LayerDraw, Renderer, StudioLight};

/// The simulation's step (`sub_1807C8270`), and how many of them a smoke is grown after: it
/// holds then, and one seen first (or again) at a later age is run no more of them.
const STEP: f32 = 0.1;
const GROWN: u32 = 60;
/// With less than this left a smoke stops emitting and fades twice as fast (the server's late
/// flag: 19 s after the detonation, of the 17 to 22 s it thins in).
const LATE: f32 = 0.6;
/// Steps a new smoke is run before its first: CS2's shows nothing for its first two tenths of a
/// second (the first step's density comes in over the second), the original's cloud is whole.
const BURST: u32 = 2;
/// How long the smokes' targets are kept after the last smoke (seconds): another is likely, and
/// they are some hundreds of megabytes to make again.
const KEPT: f64 = 60.0;
/// While its volume is built a smoke this young shows nothing, not even the engine's cloud for
/// a frame or two.
const UNSEEN: f32 = 0.1;
/// The light a smoke's light pass reads around it: a probe volume over its grid, probes this
/// many a side [INFERENCE: the GoldSrc world has no baked CS2 probes; the scene's own probes
/// stand in], as CS2's atlases keep them (six slices deep: +X, +Y, +Z, −X, −Y, −Z).
const PROBES: u32 = 8;
const SLICES: [usize; 6] = [0, 2, 4, 1, 3, 5];
/// How many probes that is.
const PROBE_COUNT: usize = (PROBES * PROBES * PROBES) as usize;
/// How far from its grenade the engine's cloud of a smoke may hide something (units).
const CLOUD: f32 = 200.0;
/// Half the grid's span (units).
const HALF: f32 = smoke::VOXEL_SIZE * smoke::DIM as f32 * 0.5;

/// What is solid in the GoldSrc world as the smoke's fill meets it (its point hull).
struct Solid<'a> {
    scene: Solids<'a>,
    /// Points asked already (a voxel's corners are its neighbours' too), by place in half
    /// voxels.
    points: std::cell::RefCell<std::collections::HashMap<[i32; 3], bool>>,
}

impl Solid<'_> {
    fn point(&self, p: Vec3) -> bool {
        let key = (p * 2.0 / smoke::VOXEL_SIZE).round().as_ivec3().to_array();
        *self.points.borrow_mut().entry(key).or_insert_with(|| self.scene.in_solid(p.to_array()))
    }
}

impl World for Solid<'_> {
    /// The cube overlaps the solid where its centre or a corner is in it, or a line across it
    /// (its three axes, its four diagonals) meets it [INFERENCE: the server's box trace, which
    /// the GoldSrc hulls cannot take]. A GoldSrc trace starting in the solid sees no face, so
    /// the points come first: a floor through the cube puts its lower corners in.
    fn overlaps(&self, centre: Vec3, half: f32) -> bool {
        let h = half;
        if self.point(centre) {
            return true;
        }
        let corners = (0..8).map(|i| centre + Vec3::new(if i & 1 == 0 { -h } else { h }, if i & 2 == 0 { -h } else { h }, if i & 4 == 0 { -h } else { h }));
        if corners.into_iter().any(|c| self.point(c)) {
            return true;
        }
        let across = [Vec3::X, Vec3::Y, Vec3::Z, Vec3::new(1.0, 1.0, 1.0), Vec3::new(1.0, -1.0, 1.0), Vec3::new(-1.0, 1.0, 1.0), Vec3::new(-1.0, -1.0, 1.0)];
        across.iter().any(|&d| self.scene.trace((centre - d * h).to_array(), (centre + d * h).to_array()).is_some())
    }

    fn solid(&self, p: Vec3) -> bool {
        self.scene.in_solid(p.to_array())
    }

    fn trace(&self, from: Vec3, to: Vec3) -> Option<f32> {
        self.scene.trace(from.to_array(), to.to_array())
    }
}

/// Every voxel's solidity about `centre`, by Morton index ([`Volume::new`]'s), the grid's
/// parts asked on the machine's threads: tens of milliseconds on one.
fn solids(scene: Solids, centre: Vec3) -> Vec<bool> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    let part = smoke::VOXELS.div_ceil(threads);
    let mut solid = vec![false; smoke::VOXELS];
    std::thread::scope(|scope| {
        for (n, out) in solid.chunks_mut(part).enumerate() {
            scope.spawn(move || {
                let world = Solid { scene, points: Default::default() };
                let mut grid = Grid::new(&world, centre);
                for (i, s) in out.iter_mut().enumerate() {
                    *s = grid.solid(smoke::Voxel::from_morton(n * part + i));
                }
            });
        }
    });
    solid
}

/// Where probe `p` of a smoke whose grid is about `centre` stands.
fn probe_place(centre: Vec3, p: usize) -> Vec3 {
    let n = PROBES as usize;
    centre + (Vec3::new((p % n) as f32, (p / n % n) as f32, (p / (n * n)) as f32) + 0.5) / n as f32 * 2.0 * HALF - Vec3::splat(HALF)
}

/// Probes in the dark, as a slot's texels in the atlas (six slices of the grid, RGBA32F).
fn dark_probes() -> Vec<u8> {
    vec![0; PROBE_COUNT * 6 * 16]
}

/// Probe `p`'s six slices of `texels`: the light `around` it (+X, −X, +Y, −Y, +Z, −Z).
fn set_probe(texels: &mut [u8], p: usize, around: &[[f32; 3]; 6]) {
    for (slice, &axis) in SLICES.iter().enumerate() {
        let c = around[axis];
        let o = (slice * PROBE_COUNT + p) * 16;
        for (ch, v) in [c[0], c[1], c[2], 1.0].iter().enumerate() {
            texels[o + 4 * ch..o + 4 * ch + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
}

/// The probes of a smoke about `centre` in the engine's light, `light` a model's at a place: a
/// probe in something `solid` (the floor, a wall) has that of the place over or under it that is
/// level with the middle, or of the first open one from there to the middle; all `contrast` of
/// the way to a full light, as [`crate::flashes::stood_in`].
fn engine_probes(centre: Vec3, contrast: f32, light: &dyn Fn([f32; 3]) -> StudioLight, solid: &dyn Fn(Vec3) -> bool) -> Vec<u8> {
    const STEPS: usize = 4;
    let mut texels = dark_probes();
    for p in 0..PROBE_COUNT {
        let at = probe_place(centre, p);
        let level = at.with_z(centre.z);
        let open = std::iter::once(at).chain((0..STEPS).map(|k| level.lerp(centre, k as f32 / STEPS as f32))).find(|&q| !solid(q)).unwrap_or(centre);
        let sides = cs2_goldsrc::sides_light(&light(open.to_array()));
        set_probe(&mut texels, p, &sides.map(|side| side.map(|c| c.powf(1.0 - contrast))));
    }
    texels
}

/// What lights a smoke: the CS2 scene that is drawn, or the engine, whose world is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    Scene,
    Engine,
}

/// Whose light a smoke's probes in the atlas have, and the scene's on them as its thread told it
/// so far (nothing before it was asked), all of it or not yet.
#[derive(Default)]
struct Lit {
    by: Option<By>,
    asked: bool,
    scene: Vec<u8>,
    whole: bool,
}

impl Lit {
    /// The scene's light on the probes, `whole` or as the thread begins it.
    fn told(&mut self, texels: Vec<u8>, whole: bool) {
        (self.scene, self.whole) = (texels, whole);
        // (The atlas has what was told before.)
        self.by = self.by.filter(|&by| by != By::Scene);
    }

    /// The smoke is lit `by` that from now on: what the atlas is to have for it, if it has
    /// another's. The engine's light is taken at once (`engine`); the scene's is asked for once
    /// (`ask`), and the engine's stays until it is told.
    fn turn(&mut self, by: By, engine: impl FnOnce() -> Vec<u8>, ask: impl FnOnce()) -> Option<Cow<'_, [u8]>> {
        if self.by == Some(by) {
            return None;
        }
        let texels = match by {
            By::Engine => Cow::Owned(engine()),
            By::Scene => {
                if !std::mem::replace(&mut self.asked, true) {
                    ask();
                }
                if self.scene.is_empty() {
                    return None;
                }
                Cow::Borrowed(self.scene.as_slice())
            }
        };
        self.by = Some(by);
        Some(texels)
    }
}

/// A smoke's probes as they are taken: the scene's light on a grid over the smoke's, all the
/// light at its grenade to begin with, then each probe its own, the nearest the grenade first
/// (where the smoke is first): the scene bakes its light where it is first asked, a quarter of a
/// second for a smoke's whole grid.
struct Lighting {
    /// The slot's texels in the atlas ([`dark_probes`]).
    texels: Vec<u8>,
    /// The probes by their distance from the middle, and how many are taken.
    order: Vec<u16>,
    next: usize,
    /// The light styles they are all taken under: those as the smoke went off (a lamp flickering
    /// since would leave some lit and some dark).
    moment: Moment,
    /// How far it is raised to a model's light ([`SceneLight::air_light_at`]).
    raised: f32,
}

impl Lighting {
    fn new(world: &SceneLight, centre: Vec3, raised: f32) -> Lighting {
        let mut lighting = Lighting { texels: dark_probes(), order: (0..PROBE_COUNT as u16).collect(), next: 0, moment: world.now(), raised };
        let far = |p: u16| probe_place(Vec3::ZERO, usize::from(p)).length_squared();
        lighting.order.sort_by(|a, b| far(*a).total_cmp(&far(*b)));
        // (Without the frame's dynamic lights, a flash's: the smoke outlasts them.)
        let around = world.air_light_at(centre.to_array(), &lighting.moment, raised).around;
        for p in 0..PROBE_COUNT {
            set_probe(&mut lighting.texels, p, &around);
        }
        lighting
    }

    /// The next probe in the order takes the scene's light where it stands; whether that was the
    /// last.
    fn take(&mut self, world: &SceneLight, centre: Vec3) -> bool {
        let p = usize::from(self.order[self.next]);
        self.next += 1;
        let around = world.air_light_at(probe_place(centre, p).to_array(), &self.moment, self.raised).around;
        set_probe(&mut self.texels, p, &around);
        self.next == self.order.len()
    }
}

/// The steps of its simulation a smoke is old.
fn steps(s: &Smoke) -> u32 {
    (s.age.max(0.0) / STEP) as u32
}

/// The line from `from` to `to` meets the box from `lo` to `hi`, or ends in it.
fn crosses(from: Vec3, to: Vec3, lo: Vec3, hi: Vec3) -> bool {
    let along = to - from;
    let (mut enter, mut leave) = (0.0f32, 1.0f32);
    for k in 0..3 {
        if along[k].abs() < 1e-6 {
            if from[k] < lo[k] || from[k] > hi[k] {
                return false;
            }
            continue;
        }
        let (a, b) = ((lo[k] - from[k]) / along[k], (hi[k] - from[k]) / along[k]);
        enter = enter.max(a.min(b));
        leave = leave.min(a.max(b));
    }
    enter <= leave
}

/// Whether something of the triangle `eye`, `a`, `b` lies in the box `lo` to `hi` (they are apart
/// if they are along one of the box's axes, the triangle's normal or a cross of an edge of each).
fn meets(eye: Vec3, a: Vec3, b: Vec3, lo: Vec3, hi: Vec3) -> bool {
    let (centre, half) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
    let corners = [eye - centre, a - centre, b - centre];
    let edges = [a - eye, b - a, eye - b];
    let apart = |axis: Vec3| {
        let along = corners.map(|c| c.dot(axis));
        let reach = half.dot(axis.abs());
        along.iter().all(|&d| d > reach) || along.iter().all(|&d| d < -reach)
    };
    !Vec3::AXES.into_iter().chain([edges[0].cross(edges[1])]).chain(edges.into_iter().flat_map(|e| Vec3::AXES.map(|x| e.cross(x)))).any(apart)
}

/// Whether one of the frame's smokes stands between the view and any of the line from `a` to `b`
/// (a point: both), or about it: one of `smokes` by its bounds, the engine's cloud by its reach.
pub(crate) fn hides(smokes: Option<&Smokes>, frame: &RenderFrame, a: Vec3, b: Vec3) -> bool {
    frame.smokes.iter().filter(|s| s.left > 0.0).any(|s| {
        let grown = smokes.and_then(|all| all.active.iter().find(|a| a.id == s.id)).and_then(|a| a.bounds);
        let origin = Vec3::from(s.origin);
        let (lo, hi) = grown.unwrap_or((origin - Vec3::splat(CLOUD), origin + Vec3::splat(CLOUD)));
        if a == b { crosses(frame.view.origin, a, lo, hi) } else { meets(frame.view.origin, a, b, lo, hi) }
    })
}

/// Slot `slot`'s probes in the irradiance atlas.
fn write_probes(queue: &wgpu::Queue, irradiance: &wgpu::Texture, slot: usize, texels: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: irradiance, mip_level: 0, origin: wgpu::Origin3d { x: slot as u32 * PROBES, y: 0, z: 0 }, aspect: wgpu::TextureAspect::All },
        texels,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PROBES * 16), rows_per_image: Some(PROBES) },
        wgpu::Extent3d { width: PROBES, height: PROBES, depth_or_array_layers: PROBES * 6 },
    );
}

/// A smoke as it stands after a step: its brick of texels, its box in the world.
struct Grown {
    texels: Vec<u8>,
    bounds: Option<(Vec3, Vec3)>,
}

impl Grown {
    fn new(volume: &Volume) -> Grown {
        Grown { texels: volume.texels().to_vec(), bounds: bounds(volume) }
    }
}

/// What a smoke's thread tells of it.
enum Built {
    /// Nothing is open for it.
    Nowhere,
    /// Its grid's centre, and the smoke grown to its age.
    Volume(Vec3, Grown),
    /// The scene's light on its probes, once it is asked for: at first the light at its grenade
    /// on all of them, then each its own (true).
    Light(Vec<u8>, bool),
    /// The steps last asked for, run.
    Stepped(Grown),
}

/// What is asked of a smoke's thread.
enum Ask {
    /// Steps: how many, and whether the smoke is going ([`LATE`]).
    Steps(u32, bool),
    /// The scene's light on its probes, raised so far ([`SceneLight::air_light_at`]).
    Light(f32),
}

/// The smoke of a grenade that went off at `at`, `steps` old, built in `world` among `brushes`
/// and run on and lit by its light as `asked`, for as long as it is: off the frame, which takes
/// what it tells as it comes. The light is told before the volume where it is asked for from the
/// start (`raised`). (A door opened since lets none of it through, one closed stops none.)
fn run((world, raised): (&SceneLight, Option<f32>), brushes: &[SolidBrush], at: Vec3, steps: u32, asked: &Receiver<Ask>, tell: &Sender<Built>) {
    // (The grid stands about the grenade, moved a little out of the solid.)
    let reach = Vec3::splat(2.0 * HALF);
    let brushes: Vec<SolidBrush> = brushes.iter().filter(|b| b.meets(at - reach, at + reach)).cloned().collect();
    let scene = world.solids(&brushes);
    let ask = Solid { scene, points: Default::default() };
    let volume = smoke::stand(&ask, at).and_then(|centre| {
        let solid = solids(scene, centre);
        let emitters = smoke::emitters(&mut Grid::known(&ask, centre, &solid));
        (!emitters.is_empty()).then(|| Volume::new(solid, centre, emitters))
    });
    // (Nobody to tell: the smoke is gone, and so is this at its next wait.)
    let tell = |built: Built| drop(tell.send(built));
    let Some(mut volume) = volume else { return tell(Built::Nowhere) };
    for _ in 0..steps {
        volume.step();
    }
    let centre = volume.centre;
    let light = |raised: f32| {
        let lighting = Lighting::new(world, centre, raised);
        tell(Built::Light(lighting.texels.clone(), false));
        lighting
    };
    // Its light while there are probes to take.
    let mut lighting = raised.map(light);
    tell(Built::Volume(centre, Grown::new(&volume)));
    loop {
        let ask = match lighting.as_mut() {
            None => asked.recv().map_err(|_| TryRecvError::Disconnected),
            Some(_) => asked.try_recv(),
        };
        match (ask, lighting.as_mut()) {
            (Ok(Ask::Steps(steps, late)), _) => {
                volume.late = late;
                for _ in 0..steps {
                    volume.step();
                }
                tell(Built::Stepped(Grown::new(&volume)));
            }
            (Ok(Ask::Light(raised)), _) => lighting = Some(light(raised)),
            (Err(TryRecvError::Empty), Some(taken)) => {
                if taken.take(world, centre) {
                    tell(Built::Light(std::mem::take(&mut taken.texels), true));
                    lighting = None;
                }
            }
            // The smoke is gone.
            (Err(_), _) => return,
        }
    }
}

/// A smoke standing: which ([`Smoke::id`]), its slot in the atlases, its grid's centre once its
/// thread built it, its box in the world, what lights it, the steps of its age that are shown,
/// those its thread was asked for past them and, once it has run them, the smoke then; and the
/// thread.
struct Active {
    id: u32,
    slot: usize,
    centre: Option<Vec3>,
    bounds: Option<(Vec3, Vec3)>,
    lit: Lit,
    stepped: u32,
    ahead: u32,
    next: Option<Grown>,
    ask: Sender<Ask>,
    built: Receiver<Built>,
}

/// `volume`'s bounds in the world, once something of it is there.
fn bounds(volume: &Volume) -> Option<(Vec3, Vec3)> {
    let (lo, hi) = volume.bounds()?;
    let to_world = |v: Vec3| (v - Vec3::splat(smoke::DIM as f32 * 0.5)) * smoke::VOXEL_SIZE + volume.centre;
    Some((to_world(lo), to_world(hi + Vec3::ONE)))
}

pub struct Smokes {
    queue: wgpu::Queue,
    render: Arc<SmokeRender>,
    /// Builds the programs' pipelines, until it has.
    warming: Option<JoinHandle<()>>,
    /// When a smoke last stood (the frames' own clock), while the targets are kept for one.
    stood: Option<f64>,
    active: Vec<Active>,
    /// The scene as the programs read it, for a view reaching that far, with the smokes' probes.
    scene: Option<(f32, ParticleScene)>,
    /// The smokes, or their probes, changed since: the scene, and the light in them, are to be
    /// made anew.
    unlit: bool,
    /// The smokes standing that nothing is open for (the engine's clouds stay theirs).
    nowhere: Vec<u32>,
    /// The smokes drawn to their end, their volumes let go: the last puffs of the engine's
    /// clouds of them stay out.
    gone: Vec<u32>,
    contrast: f32,
    /// The probes' irradiance and shadows atlases (a volume a slot).
    irradiance: wgpu::Texture,
    irradiance_view: wgpu::TextureView,
    shadows_view: wgpu::TextureView,
    cull_bits: wgpu::Buffer,
    barn_lights: wgpu::Buffer,
    cookies: wgpu::TextureView,
    fog_cube: wgpu::TextureView,
}

impl Smokes {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, renderer: &Renderer, vpk: &cs2_assets::Vpk) -> Option<Smokes> {
        let mut library = Library::new();
        let output = cs2_render::Targets { color: cs2_render::post::FORMAT, depth: renderer.depth_format(), samples: cs2_render::post::samples() };
        let render = Arc::new(SmokeRender::new(device, queue, vpk, &mut library, output).map_err(|e| log::warn!("CS2 smokes: {e}")).ok()?);
        // The smokes' pipelines built ahead of the first smoke, beside the game.
        let warmed = Arc::clone(&render);
        let warming = std::thread::Builder::new().name("cs2 smoke pipelines".to_owned()).spawn(move || warmed.warm(&mut Library::new())).map_err(|e| log::warn!("CS2 smokes: no thread to build their pipelines on: {e}")).ok()?;
        let atlas = |label: &str, format: wgpu::TextureFormat| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: PROBES * smoke_render::SLOTS as u32, height: PROBES, depth_or_array_layers: PROBES * 6 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let irradiance = atlas("cs2 smoke probes", wgpu::TextureFormat::Rgba32Float);
        let shadows = atlas("cs2 smoke probe shadows", wgpu::TextureFormat::Rgba8Unorm);
        // No lights of their own: zeroed, as long as the programs' records (a barn light 480 bytes).
        let buffer = |label: &str| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: 4096, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        let cookies = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cs2 smoke cookies"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let fog_cube = Textures::new(device).solid_cube(device, queue, [0; 4]);
        Some(Smokes {
            queue: queue.clone(),
            render,
            warming: Some(warming),
            stood: None,
            active: Vec::new(),
            scene: None,
            unlit: false,
            nowhere: Vec::new(),
            gone: Vec::new(),
            contrast: 0.0,
            irradiance_view: irradiance.create_view(&Default::default()),
            irradiance,
            shadows_view: shadows.create_view(&Default::default()),
            cull_bits: buffer("cs2 smoke cull bits"),
            barn_lights: buffer("cs2 smoke barn lights"),
            cookies: cookies.create_view(&Default::default()),
            fog_cube,
        })
    }

    /// The smokes that come to be lit from now on are lit `contrast` of the way (0–1) as a model
    /// in the scene there is, or in the engine's world as in a full light ([`crate::CONTRAST`]).
    pub fn set_contrast(&mut self, contrast: f32) {
        self.contrast = contrast;
    }

    /// The smokes no longer in the frame let go, and some time after the last the room they are
    /// drawn in: all there is to do in a frame that shows none ([`Smokes::follow`] else).
    pub fn let_go(&mut self, frame: &RenderFrame) {
        let standing = self.active.len();
        self.active.retain(|a| frame.smokes.iter().any(|s| s.id == a.id));
        self.unlit |= self.active.len() < standing;
        if !self.active.is_empty() {
            self.stood = Some(frame.realtime);
        } else if self.stood.is_some_and(|at| !(0.0..KEPT).contains(&(frame.realtime - at))) {
            self.stood = None;
            self.render.clear_room();
        }
    }

    /// The frame's smokes followed in `world`, which is drawn (`lit`) or the engine's is: a new
    /// one's volume asked for, each grown to its age and lit by the world drawn, those gone let
    /// go.
    pub fn follow(&mut self, world: &Scene, lit: bool, frame: &RenderFrame) {
        let by = if lit { By::Scene } else { By::Engine };
        self.let_go(frame);
        self.nowhere.retain(|id| frame.smokes.iter().any(|s| s.id == *id));
        self.gone.retain(|id| frame.smokes.iter().any(|s| s.id == *id));
        for s in frame.smokes {
            if s.left <= 0.0 {
                if let Some(k) = self.active.iter().position(|a| a.id == s.id) {
                    self.active.swap_remove(k);
                    self.unlit = true;
                    self.gone.push(s.id);
                }
                continue;
            }
            if self.nowhere.contains(&s.id) {
                continue;
            }
            let k = match self.active.iter().position(|a| a.id == s.id) {
                Some(k) => k,
                None => match self.start(world, by, s) {
                    Some(a) => {
                        self.render.make_room(frame.layers_size());
                        self.active.push(a);
                        self.active.len() - 1
                    }
                    None => continue,
                },
            };
            if self.grow(k, s) {
                self.light(k, by, world, frame);
            } else {
                self.nowhere.push(s.id);
                self.active.swap_remove(k);
            }
        }
    }

    /// The `k`th smoke lit `by` that, once it is built.
    fn light(&mut self, k: usize, by: By, world: &Scene, frame: &RenderFrame) {
        let Some(a) = self.active.get_mut(k) else { return };
        let Some(centre) = a.centre else { return };
        let solids = world.solids();
        let engine = || engine_probes(centre, self.contrast, frame.still_light_at, &|p| solids.in_solid(p.to_array()));
        // (Its thread gone, it stays as it is lit.)
        let ask = || drop(a.ask.send(Ask::Light(self.contrast)));
        if let Some(texels) = a.lit.turn(by, engine, ask) {
            write_probes(&self.queue, &self.irradiance, a.slot, &texels);
            self.unlit = true;
        }
    }

    /// Smoke `s`'s volume asked for on a thread, in a free slot, if there is one (else the frame
    /// after one is), and the scene's light with it where that lights it (`by`).
    fn start(&self, world: &Scene, by: By, s: &Smoke) -> Option<Active> {
        let slot = (0..smoke_render::SLOTS).find(|k| self.active.iter().all(|a| a.slot != *k))?;
        let stepped = steps(s);
        let (tell, built) = std::sync::mpsc::channel();
        let (ask, asked) = std::sync::mpsc::channel();
        let (world, brushes, at) = (world.light(), world.brushes(), Vec3::from(s.origin));
        let raised = (by == By::Scene).then_some(self.contrast);
        std::thread::Builder::new()
            .name("cs2 smoke".to_owned())
            .spawn(move || run((&world, raised), &brushes, at, (stepped + BURST).min(GROWN), &asked, &tell))
            .map_err(|e| log::warn!("CS2 smokes: no thread to grow a smoke on: {e}"))
            .ok()?;
        let lit = Lit { asked: raised.is_some(), ..Lit::default() };
        Some(Active { id: s.id, slot, centre: None, bounds: None, lit, stepped, ahead: 0, next: None, ask, built })
    }

    /// What the thread of the `k`th smoke told since taken, the smoke shown as it is at `s`'s
    /// age, and its next step asked for ahead of its time; false: nothing is open for it.
    fn grow(&mut self, k: usize, s: &Smoke) -> bool {
        let Some(a) = self.active.get_mut(k) else { return false };
        loop {
            match a.built.try_recv() {
                Ok(Built::Volume(centre, grown)) => {
                    self.render.upload(&self.queue, a.slot, &grown.texels);
                    (a.centre, a.bounds) = (Some(centre), grown.bounds);
                    self.unlit = true;
                }
                Ok(Built::Light(texels, whole)) => a.lit.told(texels, whole),
                Ok(Built::Stepped(grown)) => a.next = Some(grown),
                Ok(Built::Nowhere) => return false,
                Err(TryRecvError::Empty) => break,
                // Its thread is gone (a panic): nothing to show, or no more to wait for.
                Err(TryRecvError::Disconnected) if a.centre.is_none() => return false,
                Err(TryRecvError::Disconnected) => {
                    a.lit.whole = true;
                    break;
                }
            }
        }
        if a.centre.is_none() {
            return true;
        }
        let due = steps(s);
        if let Some(grown) = a.next.take_if(|_| due >= a.stepped + a.ahead) {
            self.render.upload(&self.queue, a.slot, &grown.texels);
            a.bounds = grown.bounds;
            a.stepped += std::mem::take(&mut a.ahead);
        }
        if a.ahead == 0 {
            // The step after this one; more where its age has run ahead of it (not drawn a
            // while), as many as it grows by at the most.
            a.stepped = a.stepped.max(due.saturating_sub(GROWN));
            a.ahead = due.saturating_sub(a.stepped).max(1);
            // (Its thread gone, it stands as it is.)
            drop(a.ask.send(Ask::Steps(a.ahead, s.left < LATE)));
        }
        true
    }

    /// The frame's smokes followed in the scene drawn, and what they wait for awaited: their
    /// programs and targets, their volumes and light (for one picture made off the game's
    /// clock).
    pub fn settle(&mut self, world: &Scene, frame: &RenderFrame) {
        self.follow(world, true, frame);
        if let Some(warming) = self.warming.take() {
            drop(warming.join());
        }
        if !self.active.is_empty() {
            self.render.make_targets(frame.layers_size());
        }
        for s in frame.smokes {
            while self.active.iter().any(|a| a.id == s.id && !a.lit.whole) {
                self.follow(world, true, frame);
                std::thread::yield_now();
            }
        }
    }

    /// The smokes drawn over all the frame has drawn by then, each in place of the engine's
    /// cloud of it: all of them, or in a frame that cannot (their programs not built yet), none.
    pub fn draw(&mut self, world: &Scene, frame: &mut RenderFrame) {
        for (i, s) in frame.smokes.iter().enumerate() {
            if self.gone.contains(&s.id) {
                frame.take_smoke(i);
            }
        }
        if self.active.is_empty() {
            return;
        }
        let visible: Vec<Visible> = frame
            .smokes
            .iter()
            .filter(|s| s.left > 0.0)
            .filter_map(|s| {
                let a = self.active.iter().find(|a| a.id == s.id && a.lit.by.is_some())?;
                let (mins, maxs) = a.bounds?;
                Some(Visible {
                    instance: Instance { slot: a.slot, centre: a.centre? },
                    mins,
                    maxs,
                    age: s.age,
                    left: s.left,
                    // (Its next step late, it holds the last.)
                    between: (s.age / STEP - a.stepped as f32).clamp(0.0, 1.0),
                    // [INFERENCE] GoldSrc's detonation names no thrower: no team's colour.
                    colour: Vec3::ONE,
                })
            })
            .collect();
        let (view, size) = (frame.view, (frame.width, frame.height));
        let view_proj = gs_render::camera::view_projection(view, size.0, size.1);
        let (fov_x, _) = gs_render::camera::field_of_view(view.fov, size.0, size.1);
        let eye = smoke_render::Eye { origin: view.origin, cot: 1.0 / (fov_x.to_radians() * 0.5).tan(), world_to_clip: view_proj };
        let seen = smoke_render::in_view(&visible, &eye);
        if !seen.is_empty() {
            let Some(layer) = self.layer(world, frame, &eye, &seen) else { return };
            frame.draw(Stage::Translucent, layer);
        }
        for (i, s) in frame.smokes.iter().enumerate() {
            if self.active.iter().any(|a| a.id == s.id && (a.lit.by.is_some() || s.age < UNSEEN)) {
                frame.take_smoke(i);
            }
        }
    }

    /// The draw of the smokes `seen` through `eye`; `None` while it cannot be made.
    fn layer(&mut self, world: &Scene, frame: &RenderFrame, eye: &smoke_render::Eye, seen: &[(Visible, bool)]) -> Option<Arc<dyn LayerDraw>> {
        let (view, size, now) = (frame.view, frame.layers_size(), frame.realtime as f32);
        let shadows = world.shadows().atlas();
        if self.unlit || self.scene.as_ref().is_none_or(|(far, s)| *far != view.zfar || s.shadow_depth != shadows) {
            let scene = self.scene(shadows, view.zfar);
            let smokes: Vec<Instance> = self.active.iter().filter_map(|a| Some(Instance { slot: a.slot, centre: a.centre? })).collect();
            self.render.light(&self.queue, &scene, &smokes);
            self.scene = Some((view.zfar, scene));
            self.unlit = false;
        }
        let (_, scene) = self.scene.as_ref()?;
        let (forward, _, up) = gs_render::camera::angle_vectors(view.angles);
        let views = [1, 2, 4].map(|scale| smoke_render::view_constants(eye.world_to_clip, view.origin, forward, up, (size.0 / scale, size.1 / scale), now));
        let over = smoke_render::Over { eye, size, views: views.each_ref().map(Vec::as_slice), now };
        let prepared = self.render.prepare(&self.queue, scene, &over, seen)?;
        Some(Arc::new(SmokeDraw(prepared)))
    }

    /// What CS2's programs read of the scene: the depth range of a view reaching `far`, no fog,
    /// no lights of their own (the probes carry the scene's), its shadows' atlas `shadows`, a
    /// probe volume a smoke.
    fn scene(&self, shadows: wgpu::TextureView, far: f32) -> ParticleScene {
        let volumes: Vec<ProbeVolume> = self
            .active
            .iter()
            .filter_map(|a| Some((a, a.centre?)))
            .map(|(a, centre)| ProbeVolume {
                origin: centre,
                rotation: Mat3::IDENTITY,
                mins: Vec3::splat(-HALF),
                maxs: Vec3::splat(HALF),
                fade: Vec3::ZERO,
                size: Vec3::splat(PROBES as f32),
                atlas: Vec3::new((a.slot as u32 * PROBES) as f32, 0.0, 0.0),
            })
            .collect();
        let atlas = (PROBES * smoke_render::SLOTS as u32, PROBES, PROBES * 6);
        ParticleScene {
            csgo: particle_scene::csgo_constants(gs_render::camera::Z_NEAR, far, ViewFog::default()),
            lighting: particle_scene::lighting_constants([[0.0; 4]; 3], Vec3::ZERO, 0),
            cull_bits: self.cull_bits.clone(),
            barn_lights: self.barn_lights.clone(),
            shadow_depth: shadows,
            cookies: self.cookies.clone(),
            fog_cube: self.fog_cube.clone(),
            probes: Probes::new(&volumes, atlas, self.irradiance_view.clone(), self.shadows_view.clone()),
        }
    }
}

/// The smokes' passes and their light laid over the frame.
#[derive(Debug)]
struct SmokeDraw(smoke_render::Prepared);

impl LayerDraw for SmokeDraw {
    fn upload(&self, _write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {}

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.0.draw(pass);
    }

    fn reads_depth(&self) -> bool {
        true
    }

    fn passes(&self, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView) {
        self.0.passes(encoder, depth);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The light on side `side` (+X, −X, +Y, −Y, +Z, −Z) of probe `p` of `texels`.
    fn side(texels: &[u8], p: usize, side: usize) -> f32 {
        let slice = SLICES.iter().position(|&s| s == side).unwrap();
        let o = (slice * PROBE_COUNT + p) * 16;
        f32::from_le_bytes(texels[o..o + 4].try_into().unwrap())
    }

    #[test]
    fn over_the_engines_world_a_smoke_has_the_light_of_a_model_where_each_part_of_it_is() {
        // It lies on a floor by a wall, which would both be in the dark; lit from above, brighter
        // past x = 0.
        let solid = |p: Vec3| p.z < -30.0 || p.x > 250.0;
        let light = |at: [f32; 3]| {
            let (ambient, shade) = if solid(at.into()) { (0, 0) } else if at[0] > 0.0 { (20, 180) } else { (10, 90) };
            StudioLight { ambient, shade, color: [1.0; 3], dir: [0.0, 0.0, -1.0] }
        };
        assert!((0..PROBE_COUNT).map(|p| probe_place(Vec3::ZERO, p)).any(|p| p.x > 250.0 && p.z > -30.0), "a probe is in the wall");
        let lit = |contrast: f32| engine_probes(Vec3::ZERO, contrast, &light, &solid);
        let (as_it_is, paler, full) = (lit(0.0), lit(0.5), lit(1.0));
        for p in 0..PROBE_COUNT {
            let of = if probe_place(Vec3::ZERO, p).x > 0.0 { 2.0 } else { 1.0 };
            let [east, up, down] = [0, 4, 5].map(|s| side(&as_it_is, p, s) * 255.0 / of);
            assert!((up - 100.0).abs() < 0.01 && (down - 10.0).abs() < 0.01, "probe {p}: {up} from above, {down} from below");
            assert!(east > 60.0 && east < 80.0, "probe {p}: {east} from the side, as a model's side");
            for s in 0..6 {
                assert!(side(&as_it_is, p, s) < side(&paler, p, s) && side(&paler, p, s) < 1.0, "probe {p}: the contrast makes it paler");
                assert_eq!(side(&full, p, s), 1.0);
            }
        }
    }

    #[test]
    fn a_standing_smoke_changes_its_light_with_the_world_drawn() {
        let mut lit = Lit::default();
        let mut asked = 0;
        let mut turn = |lit: &mut Lit, by: By| lit.turn(by, || vec![1], || asked += 1).map(Cow::into_owned);
        assert_eq!(turn(&mut lit, By::Engine), Some(vec![1]));
        assert_eq!(turn(&mut lit, By::Engine), None, "it stays");
        // The CS2 world switched on: the engine's light until the thread tells, asked once.
        assert_eq!((turn(&mut lit, By::Scene), turn(&mut lit, By::Scene)), (None, None));
        lit.told(vec![2], false);
        assert_eq!((turn(&mut lit, By::Scene), turn(&mut lit, By::Scene)), (Some(vec![2]), None));
        // Off before the thread has all of it: that comes in the engine's time, and shows once
        // the CS2 world is on again.
        assert_eq!(turn(&mut lit, By::Engine), Some(vec![1]));
        lit.told(vec![3], true);
        assert_eq!(turn(&mut lit, By::Engine), None);
        assert_eq!(turn(&mut lit, By::Scene), Some(vec![3]));
        assert_eq!(asked, 1);
    }

    #[test]
    fn a_smoke_hides_what_is_behind_it_or_in_it_not_what_is_before_it() {
        let (eye, lo, hi) = (Vec3::new(0.0, 0.0, 64.0), Vec3::new(400.0, -200.0, 0.0), Vec3::new(800.0, 200.0, 170.0));
        let hidden = |at: [f32; 3]| crosses(eye, Vec3::from(at), lo, hi);
        assert!(hidden([1500.0, 100.0, 64.0]) && hidden([600.0, 0.0, 40.0]));
        assert!(!hidden([300.0, 50.0, 64.0]), "nearer than it");
        assert!(!hidden([1500.0, 900.0, 64.0]) && !hidden([1500.0, 0.0, 600.0]), "beside it, over it");
        assert!(!hidden([-900.0, 0.0, 64.0]), "behind the view");
        assert!(crosses(Vec3::new(600.0, 0.0, 64.0), Vec3::new(1500.0, 900.0, 64.0), lo, hi), "from within it");
    }

    #[test]
    fn a_tracer_is_hidden_as_any_of_it_goes_behind_a_smoke() {
        let (eye, lo, hi) = (Vec3::new(0.0, 0.0, 64.0), Vec3::new(500.0, -144.0, 0.0), Vec3::new(800.0, 144.0, 200.0));
        let hidden = |a: [f32; 3], b: [f32; 3]| meets(eye, a.into(), b.into(), lo, hi);
        // Shot across behind it, both ends beside it to the eye.
        assert!(hidden([1500.0, -1500.0, 64.0], [1500.0, 1500.0, 64.0]));
        // Out of it towards the view, and into it from the view.
        assert!(hidden([600.0, 0.0, 64.0], [100.0, 200.0, 64.0]) && hidden([10.0, 5.0, 60.0], [600.0, 0.0, 64.0]));
        // Before it all along, however near its line; and over it.
        assert!(!hidden([400.0, -1500.0, 64.0], [400.0, 1500.0, 64.0]));
        assert!(!hidden([1500.0, -1500.0, 700.0], [1500.0, 1500.0, 700.0]));
    }
}
