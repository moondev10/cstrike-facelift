//! CS2's smoke volumes on the GPU (client.dll cs_smoke_volume_visual.cpp): the atlases every
//! smoke's brick goes into at its slot (`SmokeFluidA` 542×32×32 RGBA8, a slot every 34 texels
//! along X; `SmokeLPV` the same in RGBA16F, `sub_1807CECB0`), the light each voxel gets
//! (`smoke_volume_lpv`, dispatched by `sub_180D145A0` for two smokes at a time: 32×32 threads a
//! smoke, each walking its column of 32 voxels), from the light probe volumes around it
//! (`SmokeLightProbeVolumeData_t`, `sub_180D2A040`), the lights and their shadows, and their
//! draw in a frame's passes ([`crate::smoke_passes`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use cs2_assets::vfxeval::Value;
use glam::{BVec3, Mat4, Vec2, Vec3, Vec4, Vec4Swizzles};
use wgpu::util::DeviceExt;

use crate::mboit::{self, VIEW_BLOCK, screen_target};
use crate::particle_scene::{PROBE_ENTRY, PROBE_VOLUMES, ParticleScene, mixed_csgo};
use crate::smoke::{DIM, VOXEL_SIZE};
use crate::smoke_passes::{self, Blocks, FULL, Fill, HALF, Levels, Passes, QUARTER, SCALES, SIX, Screens};
use crate::vfx::bind::{Bind, ComputeSources, Sources, block_name};
use crate::vfx::{Combos, Compute, ComputePipe, Library, Pipe, Samplers, Shader, Target, aligned_block};

/// Smokes drawn at most, and the atlases' size (a slot every 34 texels: 32 and a gap).
pub const SLOTS: usize = 16;
const SLOT_STRIDE: u32 = 34;
const ATLAS: wgpu::Extent3d = wgpu::Extent3d { width: (SLOTS as u32) * SLOT_STRIDE - 2, height: DIM as u32, depth_or_array_layers: DIM as u32 };
/// Smokes a light pass takes (`SmokeLightProbeVolumeData_t`: four counts, 64 volumes of 32 a
/// smoke) and the probe volumes each may have.
const PER_PASS: usize = 2;
const VOLUMES_PER_SMOKE: usize = 32;
/// `SmokeLightProbeVolumeData_t`: the counts, then 96-byte records.
const PROBE_DATA: usize = 16 + 64 * 96;
/// `SmokeConstantBuffer_t`'s size.
pub const CONSTANTS: usize = 2496;
/// Where the light pass reads its smokes' centres and slots in `SmokeConstantBuffer_t`.
const LPV_CENTRES: usize = 512;
/// `PerViewConstantBuffer_t` as the smoke programs read it (byte offsets): world to clip
/// (columns), clip to world, world to view, one over the linear depth from the stored depth `d`
/// as `z·d + w` (+256's z, w), the time, the depth's scale into 0..1, the viewport's size and its
/// inverse, the target's inverse size, `g_flViewportMinZ`/`MaxZ`, near and far planes, the
/// camera, its up and forward axes, the linear depth as `x / (y·d + z)`.
pub const VIEW: usize = 0x1e0;
const WORLD_TO_CLIP: usize = 0;
const CLIP_TO_WORLD: usize = 64;
const WORLD_TO_VIEW: usize = 128;
const INV_DEPTH: usize = 256;
const TIME: usize = 300;
const DEPTH_SCALE: usize = 312;
const VIEWPORT_SIZE: usize = 328;
const INV_VIEWPORT: usize = 336;
const INV_TARGET: usize = 352;
const MAX_Z: usize = 372;
const NEAR: usize = 376;
const FAR: usize = 380;
const CAMERA: usize = 416;
const UP: usize = 432;
const FORWARD: usize = 448;
const LINEAR_DEPTH: usize = 464;

/// A smoke as the light and draw passes take it: its slot in the atlases, its grid's centre.
#[derive(Debug, Clone, Copy)]
pub struct Instance {
    pub slot: usize,
    pub centre: Vec3,
}

/// A smoke this frame as the draw takes it besides [`Instance`]: its bounds (world), seconds
/// since its detonation, how much of it is left (1 until it begins to thin, 0 gone), how far
/// between its last two simulation frames it is (0..1), its colour (`m_vSmokeColor` over 255:
/// [`T_COLOUR`], [`CT_COLOUR`]).
#[derive(Debug, Clone, Copy)]
pub struct Visible {
    pub instance: Instance,
    pub mins: Vec3,
    pub maxs: Vec3,
    pub age: f32,
    pub left: f32,
    pub between: f32,
    pub colour: Vec3,
}

/// The smokes' colours by the thrower's team (`smoke_grenade_t_color` 180 129 50,
/// `smoke_grenade_ct_color` 75 127 155: server `sub_1809B1210`), over 255 as the client keeps
/// them (`vol+208`).
pub const T_COLOUR: Vec3 = Vec3::new(180.0 / 255.0, 129.0 / 255.0, 50.0 / 255.0);
pub const CT_COLOUR: Vec3 = Vec3::new(75.0 / 255.0, 127.0 / 255.0, 155.0 / 255.0);

/// A smoke program's pipeline for a pass and a smoke count, the program, its material values.
pub(crate) struct Draw {
    shader: Arc<Shader>,
    pub pipe: Pipe,
    values: [Vec<Value>; 2],
}

/// What a smoke program draws: the moments (with the light and depth they leave), the light,
/// the mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Moments,
    Light,
    Mask,
}

/// What the smokes' list (`sub_180D1C300`) takes of the view: the camera, one over the tangent
/// of half its horizontal field of view (the frustum's +1040, `sub_181748CF0`), and world to
/// clip (its frustum, wgpu's depth 0..1).
#[derive(Debug, Clone, Copy)]
pub struct Eye {
    pub origin: Vec3,
    pub cot: f32,
    pub world_to_clip: Mat4,
}

/// `smoke_volume_lod_ratio_change`: a smoke whose bounds look bigger than this (their half
/// diagonal over its distance, by [`Eye::cot`]) is drawn at a quarter of the size, else at half.
const LOD_RATIO_CHANGE: f32 = 0.6;

/// The atlases, the light pass and the draws.
pub struct SmokeRender {
    device: wgpu::Device,
    /// What the smokes are laid over.
    output: crate::Targets,
    fluid: wgpu::Texture,
    fluid_view: wgpu::TextureView,
    lpv_view: wgpu::TextureView,
    lpv_shader: Arc<Compute>,
    lpv: ComputePipe,
    lpv_values: Vec<Value>,
    samplers: Mutex<Samplers>,
    shader: Arc<Shader>,
    params: Vec<(String, [f32; 4])>,
    noise: wgpu::TextureView,
    blue_noise: wgpu::TextureView,
    blank: wgpu::TextureView,
    mask_shader: Arc<Shader>,
    draws: Mutex<Draws>,
    /// The programs bringing the sizes together, once built (`None` inside: they could not be).
    screens: OnceLock<Option<Arc<Screens>>>,
    room: Mutex<Option<Room>>,
    kept: Mutex<Option<Kept>>,
}

/// The targets last asked for: the frame's size, and they, once made.
struct Room {
    size: (u32, u32),
    levels: Option<Arc<Levels>>,
}

/// The frame the smokes are drawn over: the camera, its size, the view's
/// `PerViewConstantBuffer_t` ([`view_constants`]) at that size, at half and at a quarter of it,
/// the seconds into the game.
pub struct Over<'a> {
    pub eye: &'a Eye,
    pub size: (u32, u32),
    pub views: [&'a [u8]; 3],
    pub now: f32,
}

/// The passes of the last frame drawn, for the next that draws the same programs into the same
/// targets.
struct Kept {
    key: Key,
    passes: Arc<Passes>,
    blocks: Blocks,
}

/// What [`Kept`]'s passes were made of: the frame's size, how many smokes each size draws (as
/// its programs go: six at the most), the scene's shadows.
#[derive(PartialEq)]
struct Key {
    size: (u32, u32),
    counts: [usize; 3],
    shadows: wgpu::TextureView,
}

/// A lock taken whatever a panicked holder left.
fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A draw's key in [`Draws`]: six smokes' program takes more.
fn draw_key(kind: Kind, level: usize, smokes: usize) -> (Kind, usize, usize) {
    (kind, level, if kind == Kind::Mask { 0 } else { smokes.min(SIX) })
}

/// Each pipeline built (`None`: it could not be), by what it draws, the size it draws at and the
/// smoke count.
type Draws = HashMap<(Kind, usize, usize), Option<Arc<Draw>>>;

impl std::fmt::Debug for SmokeRender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmokeRender").finish_non_exhaustive()
    }
}

/// `PerViewConstantBuffer_t` for the smoke programs of a camera at `eye` (its `forward` and `up`
/// axes) seeing through `world_to_clip` (wgpu's clip space; the programs' Vulkan output flips
/// Y) over a `size` target, `time` seconds into the game. The view space [INFERENCE: right,
/// up, back]; the planes from the projection along the middle ray (clip w its depth).
pub fn view_constants(world_to_clip: Mat4, eye: Vec3, forward: Vec3, up: Vec3, size: (u32, u32), time: f32) -> Vec<u8> {
    let flipped = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0)) * world_to_clip;
    let mut b = vec![0u8; VIEW];
    let mut put = |at: usize, values: &[f32]| {
        for (k, v) in values.iter().enumerate() {
            b[at + 4 * k..at + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
        }
    };
    let z = world_to_clip.row(2);
    let a = z.truncate().dot(forward);
    let bias = z.truncate().dot(eye) + z.w;
    let (near, far) = (-bias / a, bias / (1.0 - a));
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    put(WORLD_TO_CLIP, &flipped.to_cols_array());
    put(CLIP_TO_WORLD, &flipped.inverse().to_cols_array());
    let right = forward.cross(up);
    let row = |axis: Vec3| axis.extend(-axis.dot(eye));
    put(WORLD_TO_VIEW, &Mat4::from_cols(row(right), row(up), row(-forward), glam::Vec4::W).transpose().to_cols_array());
    put(INV_DEPTH + 8, &[-(far - near) / (near * far), 1.0 / near]);
    put(TIME, &[time]);
    put(DEPTH_SCALE, &[1.0]);
    put(VIEWPORT_SIZE, &[w, h]);
    put(INV_VIEWPORT, &[1.0 / w, 1.0 / h]);
    put(INV_TARGET, &[1.0 / w, 1.0 / h]);
    put(MAX_Z, &[1.0]);
    put(NEAR, &[near]);
    put(FAR, &[far]);
    put(CAMERA, &eye.to_array());
    put(UP, &up.to_array());
    put(FORWARD, &forward.to_array());
    put(LINEAR_DEPTH, &[near * far, -(far - near), far]);
    b
}

/// [`view_constants`] `view` as the upscales (`mboit_mixed_combine`) read it: their square's
/// V runs down (it samples the targets), so their rays from (2u − 1, 1 − 2v) take clip space
/// unflipped (`world_to_clip`'s inverse).
pub fn upscale_view(view: &[u8], world_to_clip: Mat4) -> Vec<u8> {
    let mut b = view.to_vec();
    for (k, v) in world_to_clip.inverse().to_cols_array().iter().enumerate() {
        b[CLIP_TO_WORLD + 4 * k..CLIP_TO_WORLD + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
    }
    b
}

impl SmokeRender {
    /// Drawing the smokes over a frame of `output`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, vpk: &cs2_assets::Vpk, library: &mut Library, output: crate::Targets) -> Result<SmokeRender, String> {
        let texture = |label: &str, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
            device.create_texture(&wgpu::TextureDescriptor { label: Some(label), size: ATLAS, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D3, format, usage, view_formats: &[] })
        };
        // [INFERENCE] the fluid atlas linear: rendersystem's format 0 maps to an sRGB format, but
        // the texels are densities the programs read as numbers.
        let fluid = texture("SmokeFluidA", wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        let lpv = texture("SmokeLPV", wgpu::TextureFormat::Rgba16Float, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING);
        let lpv_shader = library.compute("smoke_volume_lpv").ok_or("no smoke_volume_lpv")?;
        // The light atlas the program writes is RGBA16F (SPIR-V `ImageFormat` 2).
        let lpv_pipe = ComputePipe::build(device, library, "smoke_volume_lpv", &lpv_shader, (0, 0), &[], 2)?;
        let lpv_values = lpv_shader.cs.values(&[], &[]);
        let shader = library.shader("smoke_volume").ok_or("no smoke_volume")?;
        let mask_shader = library.shader("smoke_volume_mask").ok_or("no smoke_volume_mask")?;
        // `materials/dev/smoke_volume.vmat`'s parameters and noise; the blue noise the frame binds
        // (`textures/dev/blue_noise_256.vtex`, client `sub_1811C72A0`).
        let material = cs2_assets::read_resource(vpk, MATERIAL).and_then(|r| cs2_assets::Material::parse(&r)).map_err(|e| format!("{MATERIAL}: {e}"))?;
        let mut params: Vec<(String, [f32; 4])> = material.floats.iter().map(|(k, v)| (k.clone(), [*v, 0.0, 0.0, 0.0])).collect();
        params.extend(material.vectors.iter().map(|(k, v)| (k.clone(), *v)));
        let mut textures = crate::vfx::textures::Textures::new(device);
        let noise_path = material.texture("g_tSmokeNoiseTex").unwrap_or_default().to_owned();
        let noise = textures.get(device, queue, vpk, &noise_path, false).ok_or_else(|| format!("smoke noise {noise_path}"))?;
        let blue_noise = textures.get(device, queue, vpk, BLUE_NOISE, false).ok_or("no blue noise")?;
        let blank = textures.solid(device, queue, [0; 4], false);
        Ok(SmokeRender {
            device: device.clone(),
            output,
            fluid_view: fluid.create_view(&Default::default()),
            fluid,
            lpv_view: lpv.create_view(&Default::default()),
            lpv_shader,
            lpv: lpv_pipe,
            lpv_values,
            samplers: Mutex::new(Samplers::default()),
            shader,
            params,
            noise,
            blue_noise,
            blank,
            mask_shader,
            draws: Mutex::new(HashMap::new()),
            screens: OnceLock::new(),
            room: Mutex::new(None),
            kept: Mutex::new(None),
        })
    }

    /// Every pipeline a frame's smokes may ask for built (each pass at each size, for one smoke
    /// up to six in a list): seconds of work the first time a machine does it, so on a thread
    /// of its own; no frame builds any, and until this has none is drawn
    /// ([`SmokeRender::prepare`]).
    pub fn warm(&self, library: &mut Library) {
        for level in [QUARTER, HALF, FULL] {
            self.build(library, Kind::Mask, level, 1);
            for smokes in 1..=SIX {
                self.build(library, Kind::Moments, level, smokes);
                self.build(library, Kind::Light, level, smokes);
            }
        }
        self.screens.get_or_init(|| Screens::new(&self.device, library, self.output).map_err(|e| log::warn!("CS2 smokes: {e}")).ok().map(Arc::new));
    }

    /// The pipeline built for a draw ([`SmokeRender::warm`]), if it is by now.
    pub(crate) fn pipe(&self, kind: Kind, level: usize, smokes: usize) -> Option<Arc<Draw>> {
        locked(&self.draws).get(&draw_key(kind, level, smokes))?.clone()
    }

    /// Nothing, for a texture there is none of.
    pub(crate) fn blank(&self) -> &wgpu::TextureView {
        &self.blank
    }

    /// The targets for a frame of `size` made, if they are not: beside the game (some hundreds
    /// of megabytes at a big frame), as a smoke goes off, some frames ahead of the first it is
    /// drawn in.
    pub fn make_room(self: &Arc<Self>, size: (u32, u32)) {
        {
            let mut room = locked(&self.room);
            if room.as_ref().is_some_and(|r| r.size == size) {
                return;
            }
            *room = Some(Room { size, levels: None });
        }
        let render = Arc::clone(self);
        if let Err(e) = std::thread::Builder::new().name("cs2 smoke targets".to_owned()).spawn(move || render.make_targets(size)) {
            log::warn!("CS2 smokes: no thread to make their targets on: {e}");
            self.make_targets(size);
        }
    }

    /// The same here and now (a picture off the game's clock).
    pub fn make_targets(&self, size: (u32, u32)) {
        if locked(&self.room).as_ref().is_some_and(|r| r.size == size && r.levels.is_some()) {
            return;
        }
        let made = Arc::new(Levels::new(&self.device, size));
        let mut room = locked(&self.room);
        // (Another size may have been asked for since.)
        if room.as_ref().is_none_or(|r| r.size == size) {
            *room = Some(Room { size, levels: Some(made) });
        }
    }

    /// No smoke stands, nor has for a while: the targets are let go.
    pub fn clear_room(&self) {
        *locked(&self.kept) = None;
        *locked(&self.room) = None;
    }

    /// A smoke program's pipeline for `kind` at the size `level` over `smokes` smokes.
    /// `smoke_volume` (client `sub_180D18140`, the layers `sub_1811E0400` makes):
    /// `D_MBOIT_PASS1`/`2`, `D_MBOIT_OPTIM` 1 (`r_csgo_volume_mboit_optimization` 1: the first
    /// pass marches and leaves its light and depth, the second lays them in),
    /// `D_SMOKE_INSTANCES` the count up to 6, `D_SMOKE_NEW_VISUALS` 1,
    /// `D_SMOKE_USE_NOISE_TEXTURE` 1, `D_SMOKE_FULLRES` 1 at the frame's size ("Smoke Full"),
    /// `D_SMOKE_QUALITY` the render quality (1 [INFERENCE: the high level]),
    /// `g_MixedResolutionScale` the scale (`MixedResolutionScale`: where it reads the frame's
    /// depth); its blend the program's (the moments and the light ONE, ONE, what the first pass
    /// leaves ONE, ZERO), a full-screen square. Six smokes' first pass writes no extra moments
    /// (CS2's six-instance programs: their light and depth right after the first two moments),
    /// so its targets leave them out [INFERENCE: as the layer binds them for six].
    /// `smoke_volume_mask` ("Smoke Mask Scale:k", `sub_180D19580`): `D_DDA_MASK` 1
    /// (`r_csgo_smoke_fullres_pass` 1), at half the size `D_MBOIT_PASS2` 1, at the size
    /// `D_SMOKE_FULLRES_PASS` 1 (`r_csgo_smoke_fullres_enhance` 0, plus one); ONE, ONE into the
    /// mask, one square over the smokes [INFERENCE: the screen; the program marks only the
    /// pixels whose rays meet them].
    ///
    /// The march leaves the pixels with no smoke in their mask before its first step, and the
    /// light those the march left nothing at (CS2's go through all their steps for them, the
    /// march's at the frame's size the most of the smokes' time: only the breaks in the depth
    /// have a mask there).
    fn build(&self, library: &mut Library, kind: Kind, level: usize, smokes: usize) {
        let key = draw_key(kind, level, smokes);
        let built = (|| -> Result<Draw, String> {
            let (name, shader) = if kind == Kind::Mask { ("smoke_volume_mask", self.mask_shader.clone()) } else { ("smoke_volume", self.shader.clone()) };
            let full = level == FULL;
            let ps = match kind {
                Kind::Mask => vec![("D_DDA_MASK", 1), ("D_MBOIT_PASS2", i64::from(level == HALF)), ("D_SMOKE_FULLRES_PASS", i64::from(full))],
                _ => vec![
                    if kind == Kind::Light { ("D_MBOIT_PASS2", 1) } else { ("D_MBOIT_PASS1", 1) },
                    ("D_MBOIT_OPTIM", 1),
                    ("D_SMOKE_INSTANCES", key.2 as i64),
                    ("D_SMOKE_QUALITY", 1),
                    ("D_SMOKE_USE_NOISE_TEXTURE", 1),
                    ("D_SMOKE_NEW_VISUALS", 1),
                    ("D_SMOKE_FULLRES", i64::from(full)),
                ],
            };
            let ps_combo = shader.ps.dynamic_combo(0, &ps).ok_or_else(|| format!("{name}: no combo {ps:?}"))?;
            let vs_combo: &[(&str, i64)] = if kind == Kind::Mask { &[("D_DDA_MASK", 1)] } else { &[] };
            let vs = shader.vs.dynamic_combo(0, vs_combo).ok_or_else(|| format!("{name}: no vertex combo {vs_combo:?}"))?;
            // What the first pass leaves replaces, after the moments, which are added. (No
            // depth: the program reads the scene's itself, its `depthStencilStateDesc` tests
            // none.)
            let mut target = Target { unfilterable: &["g_tDepthTexture", "g_tDepthNoCharacters", "g_tSceneDepthHalf", "g_tSceneDepthQuarter"], ..screen_target(&[], mboit::ADD) };
            target.format = Some(match kind {
                Kind::Moments => mboit::ZEROTH,
                Kind::Light => mboit::OUTPUT,
                Kind::Mask => smoke_passes::MASK,
            });
            if kind == Kind::Moments {
                let left = [smoke_passes::COLOUR, smoke_passes::REACH, smoke_passes::OPACITY];
                let colour = |format: wgpu::TextureFormat, blend: wgpu::BlendState| wgpu::ColorTargetState { format, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL };
                target.extra = [mboit::MOMENTS, mboit::EXTRA][..if key.2 < SIX { 2 } else { 1 }].iter().map(|&f| colour(f, mboit::ADD)).collect();
                target.extra.extend(left[..if full { 2 } else { 3 }].iter().map(|&f| colour(f, mboit::REPLACE)));
            }
            let vertex = |_: &[cs2_assets::spirv::Input]| vec![(16, wgpu::VertexStepMode::Vertex, vec![wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 0, shader_location: 0 }, wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 8, shader_location: 1 }])];
            let combos = Combos { vs: (0, vs), ps: (0, ps_combo) };
            let pipe = match kind {
                Kind::Mask => Pipe::build(&self.device, library, name, &shader, combos, vertex, &target)?,
                Kind::Moments => Pipe::build_masked(&self.device, library, name, &shader, combos, vertex, &target, ("g_tMaskTexture", 0))?,
                Kind::Light => Pipe::build_masked(&self.device, library, name, &shader, combos, vertex, &target, ("g_tMboitOptimColorTexture", 3))?,
            };
            // The layer's `MixedResolutionScale` over what `g_MixedResolutionScale` derives.
            let mut values = [shader.vs.values(&self.params, &[]), shader.ps.values(&self.params, &[])];
            for (program, values) in [&shader.vs, &shader.ps].into_iter().zip(values.iter_mut()) {
                if let Some(v) = program.variables.iter().position(|v| v.name == "g_MixedResolutionScale").and_then(|k| values.get_mut(k)) {
                    v[0] = SCALES[level] as f32;
                }
            }
            Ok(Draw { shader, pipe, values })
        })()
        .map_err(|e| log::warn!("CS2 smoke draw {key:?}: {e}"))
        .ok()
        .map(Arc::new);
        locked(&self.draws).insert(key, built);
    }

    /// This frame's smokes (`ordered`: [`in_view`]'s) ready to draw `over` it, in `scene`. `None`
    /// while what they need (their pipelines, the targets of its size) is not made, or where
    /// the view sees nothing of them.
    pub fn prepare(self: &Arc<Self>, queue: &wgpu::Queue, scene: &ParticleScene, over: &Over, ordered: &[(Visible, bool)]) -> Option<Prepared> {
        let &Over { eye, size, views, now } = over;
        let screens = self.screens.get()?.as_ref()?;
        let levels = locked(&self.room).as_ref().filter(|r| r.size == size).and_then(|r| r.levels.clone());
        let Some(levels) = levels else {
            self.make_room(size);
            return None;
        };
        let area = area(ordered.iter().map(|(s, _)| s), eye, size)?;
        // Those of each size, all of them at the frame's.
        let list = |half: Option<bool>| ordered.iter().filter(|(_, h)| half.is_none_or(|want| *h == want)).map(|(s, _)| *s).take(SLOTS).collect::<Vec<Visible>>();
        let lists = [list(None), list(Some(true)), list(Some(false))];
        let key = Key { size, counts: lists.each_ref().map(|l| l.len().min(SIX)), shadows: scene.shadow_depth.clone() };
        let mut kept = locked(&self.kept);
        if kept.as_ref().is_none_or(|k| k.key != key) {
            *kept = None;
            let (passes, blocks) = Passes::new(self, screens, &levels, scene, key.counts).map_err(|e| log::warn!("CS2 smokes: {e}")).ok()??;
            *kept = Some(Kept { key, passes: Arc::new(passes), blocks });
        }
        let kept = kept.as_mut()?;
        let upscale = upscale_view(views[0], eye.world_to_clip);
        let csgo = [HALF, QUARTER].map(|k| mixed_csgo(&scene.csgo, SCALES[k] as f32));
        let smokes = lists.each_ref().map(|l| constants(l, now));
        let masks = lists.each_ref().map(|l| mask_constants(l));
        kept.blocks.write(queue, |fill| match fill {
            Fill::View(k) => views[k],
            Fill::Upscale => &upscale,
            Fill::Csgo(FULL) => &scene.csgo,
            Fill::Csgo(k) => &csgo[k - 1],
            Fill::Lighting => &scene.lighting,
            Fill::Smokes(k) => &smokes[k],
            Fill::Mask(k) => &masks[k],
        });
        Some(Prepared { passes: Arc::clone(&kept.passes), area })
    }

    /// Program `d`'s bind groups at the size `k` of `levels`, its constant blocks placed in
    /// `blocks`: that size's scene depth, smoke mask, light and depth from the first pass, view
    /// and `PerViewConstantBufferCsgo_t` (the scale in it), the frame's depth
    /// (`DepthNoCharacters`, read at the pixel times the scale); the moments the light reads
    /// (that size's); the masks': half the size's the quarter's moments ([INFERENCE]
    /// `sub_181212BC0`'s: the quarter's as "Smoke 1/4" leaves them), the frame's size's both
    /// smaller sizes' opacity and depth. A size that draws no smokes (`draws`) has nothing.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind(&self, d: &Draw, scene: &ParticleScene, levels: &Levels, draws: [bool; 3], blocks: &mut Blocks, kind: Kind, k: usize) -> Result<Vec<wgpu::BindGroup>, String> {
        let placed = blocks.place(&d.pipe, &d.shader, |name| match name {
            VIEW_BLOCK => Some(Fill::View(k)),
            "PerViewConstantBufferCsgo_t" => Some(Fill::Csgo(k)),
            "PerViewLightingConstantBufferGpu_t" => Some(Fill::Lighting),
            "SmokeConstantBuffer_t" | "SmokeConstantBaseBuffer_t" => Some(if kind == Kind::Mask { Fill::Mask(k) } else { Fill::Smokes(k) }),
            _ => None,
        })?;
        let stages = [(&d.pipe.vs, &d.shader.vs), (&d.pipe.ps, &d.shader.ps)];
        let blocks = |set: u32, binding: u32| -> Option<Bind> {
            if let Some((_, bind)) = placed.iter().find(|(at, _)| *at == (set, binding)) {
                return Some(bind.clone());
            }
            match block_name(&stages, set, binding)? {
                "g_CullBits" => Some(scene.cull_bits.clone().into()),
                "g_BarnLights" => Some(scene.barn_lights.clone().into()),
                _ => None,
            }
        };
        let own = &levels.at[k];
        let moments = match kind {
            Kind::Moments => None,
            Kind::Light => Some(&own.t),
            Kind::Mask => draws[QUARTER].then_some(&levels.at[QUARTER].t),
        };
        let opacity = |k: usize| draws[k].then(|| levels.opacity[k - 1].clone());
        let mut texture = |v: &cs2_assets::vcs::Variable, _cube: bool| match v.name.as_str() {
            "g_tSmokeVolumeTexA_Atlas" => Some(self.fluid_view.clone()),
            "g_tSmokeVolumeLPV_Atlas" => Some(self.lpv_view.clone()),
            "g_tSmokeNoiseTex" => Some(self.noise.clone()),
            "g_tBlueNoise" => Some(self.blue_noise.clone()),
            "g_tShadowDepthBufferDepth" => Some(scene.shadow_depth.clone()),
            "g_tFogCubeTexture" => Some(scene.fog_cube.clone()),
            "g_tDepthTexture" => Some(own.t.depth_read.clone()),
            "g_tDepthNoCharacters" => Some(levels.at[FULL].t.depth_read.clone()),
            "g_tMaskTexture" => Some(own.mask.clone()),
            "g_tMboitOptimColorTexture" => Some(own.colour.clone()),
            "g_tMboitOptimDepthTexture" => Some(own.reach.clone()),
            "g_tSmokeOppacityHalf" => opacity(HALF),
            "g_tSmokeOppacityQuarter" => opacity(QUARTER),
            "g_tSceneDepthHalf" => Some(levels.at[HALF].t.depth_read.clone()),
            "g_tSceneDepthQuarter" => Some(levels.at[QUARTER].t.depth_read.clone()),
            "g_tZeroth_Moment" => moments.map(|t| t.zeroth.clone()),
            "g_tMoments" => moments.map(|t| t.moments.clone()),
            "g_tExtra_Moment" => moments.map(|t| t.extra.clone()),
            _ => None,
        };
        let mut solid = |_: [u8; 4], _: bool| self.blank.clone();
        Ok(d.pipe.bind_groups(&self.device, &mut locked(&self.samplers), Sources { programs: [(&d.shader.vs, &d.values[0]), (&d.shader.ps, &d.values[1])], blocks: &blocks, texture: &mut texture, solid: &mut solid }))
    }

    /// A smoke's brick (`crate::smoke::Volume::texels`) into its slot.
    pub fn upload(&self, queue: &wgpu::Queue, slot: usize, texels: &[u8]) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &self.fluid, mip_level: 0, origin: wgpu::Origin3d { x: slot as u32 * SLOT_STRIDE, y: 0, z: 0 }, aspect: wgpu::TextureAspect::All },
            texels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(DIM as u32 * 4), rows_per_image: Some(DIM as u32) },
            wgpu::Extent3d { width: DIM as u32, height: DIM as u32, depth_or_array_layers: DIM as u32 },
        );
    }

    /// The light pass (`SmokeLPVSetup`) for `smokes` in `scene`, submitted at once: 32×32
    /// threads a smoke (`sub_180D145A0`'s dispatch [INFERENCE: of threads], the program's groups
    /// 8×8), two smokes at a time. CS2 runs it every frame, for its lights and their shadows;
    /// `scene` has none of its own, so the light in the smokes stays what its probes give, until
    /// they or the smokes change.
    pub fn light(&self, queue: &wgpu::Queue, scene: &ParticleScene, smokes: &[Instance]) {
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("SmokeLPV") });
        for (groups, n) in self.light_batches(scene, smokes) {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("SmokeLPV"), timestamp_writes: None });
            pass.set_pipeline(&self.lpv.pipeline);
            for (i, g) in groups.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            pass.dispatch_workgroups(DIM as u32 / 8, DIM as u32 / 8, n);
        }
        queue.submit([encoder.finish()]);
    }

    /// The light pass's work for `smokes` (two at a time) in `scene`: each batch's groups and
    /// its smokes.
    fn light_batches(&self, scene: &ParticleScene, smokes: &[Instance]) -> Vec<(Vec<wgpu::BindGroup>, u32)> {
        let mut out = Vec::new();
        for batch in smokes.chunks(PER_PASS) {
            // `SmokeConstantBuffer_t` as the light pass reads it (`sub_180D2A040`): +512 + 16k
            // each smoke's centre, its slot in w (the program's only member, at 512).
            let mut constants = vec![0u8; CONSTANTS];
            let mut data = vec![0u8; PROBE_DATA];
            for (k, s) in batch.iter().enumerate() {
                for (c, v) in [s.centre.x, s.centre.y, s.centre.z, s.slot as f32].iter().enumerate() {
                    let at = LPV_CENTRES + 16 * k + 4 * c;
                    constants[at..at + 4].copy_from_slice(&v.to_le_bytes());
                }
                // The probe volumes overlapping the smoke's grid (`sub_180D2A040`), each with its
                // box, world to it, its table index.
                let half = Vec3::splat(VOXEL_SIZE * DIM as f32 * 0.5);
                let (lo, hi) = (s.centre - half, s.centre + half);
                let mut n = 0usize;
                for p in scene.probes.volumes.iter() {
                    if n == VOLUMES_PER_SMOKE {
                        break;
                    }
                    let corners = (0..8).map(|i| Vec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z }));
                    let local = |q: Vec3| Vec3::new(p.to_local[0][0] * q.x + p.to_local[0][1] * q.y + p.to_local[0][2] * q.z + p.to_local[0][3], p.to_local[1][0] * q.x + p.to_local[1][1] * q.y + p.to_local[1][2] * q.z + p.to_local[1][3], p.to_local[2][0] * q.x + p.to_local[2][1] * q.y + p.to_local[2][2] * q.z + p.to_local[2][3]);
                    let (mut a, mut b) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                    for c in corners {
                        let l = local(c);
                        a = a.min(l);
                        b = b.max(l);
                    }
                    if a.cmpgt(p.maxs).any() || b.cmplt(p.mins).any() {
                        continue;
                    }
                    let at = 16 + 96 * (VOLUMES_PER_SMOKE * k + n);
                    let mut put = |o: usize, values: &[f32]| {
                        for (c, v) in values.iter().enumerate() {
                            data[at + o + 4 * c..at + o + 4 * c + 4].copy_from_slice(&v.to_le_bytes());
                        }
                    };
                    // `VolumeMins` +0, `VolumeMaxs` +16 (client): the program's distance outside
                    // the box, |max(+0 − local, 0) + max(local − +16, 0)|.
                    put(0, &p.mins.extend(0.0).to_array());
                    put(16, &p.maxs.extend(0.0).to_array());
                    for (r, row) in p.to_local.iter().enumerate() {
                        put(32 + 16 * r, row);
                    }
                    data[at + 84..at + 88].copy_from_slice(&0i32.to_le_bytes());
                    data[at + 88..at + 92].copy_from_slice(&p.index.to_le_bytes());
                    n += 1;
                }
                data[4 * k..4 * k + 4].copy_from_slice(&(n as u32).to_le_bytes());
            }
            out.push((self.groups(scene, &constants, &data), batch.len() as u32));
        }
        out
    }

    /// The light pass's bind groups. (Of the view it takes the camera, for the lights' places
    /// from it: there are none.)
    fn groups(&self, scene: &ParticleScene, constants: &[u8], data: &[u8]) -> Vec<wgpu::BindGroup> {
        let device = &self.device;
        let program = &self.lpv_shader.cs;
        let blocks = |set: u32, binding: u32| -> Option<Bind> {
            let make = |bytes: &[u8]| {
                let (size, members) = self.lpv.block(set, binding)?;
                Some(device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("smoke_volume_lpv"), contents: &aligned_block(size, members, bytes), usage: wgpu::BufferUsages::UNIFORM }).into())
            };
            match block_name(&[(&self.lpv.cs, program)], set, binding)? {
                VIEW_BLOCK => make(&[]),
                "PerViewConstantBufferCsgo_t" => make(&scene.csgo),
                "PerViewLightingConstantBufferGpu_t" => make(&scene.lighting),
                "SmokeConstantBuffer_t" => make(constants),
                "LightProbeVolumeData_t" => make(data),
                "PerViewLightProbeVolumeConstantBuffer_t" => {
                    debug_assert_eq!(scene.probes.table.len(), PROBE_VOLUMES * PROBE_ENTRY);
                    make(&scene.probes.table)
                }
                "g_BarnLights" => Some(scene.barn_lights.clone().into()),
                _ => None,
            }
        };
        let mut texture = |v: &cs2_assets::vcs::Variable, _cube: bool| match v.name.as_str() {
            "g_SmokeVolumeLPV" => Some(self.lpv_view.clone()),
            "g_tLPV_Irradiance" => Some(scene.probes.irradiance.clone()),
            "g_tLPV_Shadows" => Some(scene.probes.shadows.clone()),
            "g_tLightCookieTexture" => Some(scene.cookies.clone()),
            "g_tShadowDepthBufferDepth" => Some(scene.shadow_depth.clone()),
            _ => None,
        };
        let mut solid = |_: [u8; 4], _: bool| scene.cookies.clone();
        self.lpv.bind_groups(device, &mut locked(&self.samplers), ComputeSources { program: (program, &self.lpv_values), blocks: &blocks, texture: &mut texture, solid: &mut solid })
    }
}

/// A frame's smokes ready to record: their passes, and the part of the frame they are in (its
/// corners, in pixels).
pub struct Prepared {
    passes: Arc<Passes>,
    area: [u32; 4],
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("smoke::Prepared").finish_non_exhaustive()
    }
}

impl Prepared {
    /// Their passes, against the frame's depth `depth` as drawn so far.
    pub fn passes(&self, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView) {
        self.passes.record(encoder, depth, self.area);
    }

    /// Their light over the frame, into the frame's pass.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.passes.lay(pass, self.area);
    }
}

/// The pixels about the smokes' part of the frame their passes still draw: two of a quarter's,
/// which its upscale reads around each.
const MARGIN: f32 = 8.0;
/// Nearer the eye than this (along its look) no smoke is drawn: its march starts 4 units off.
const NEAREST: f32 = 1.0;

/// The part of a frame of `size` that the bounds of `smokes` take up seen through `eye`, and
/// [`MARGIN`] about it: its corners, in pixels (left, top, right, bottom). `None`: none of it.
fn area<'a>(smokes: impl Iterator<Item = &'a Visible>, eye: &Eye, size: (u32, u32)) -> Option<[u32; 4]> {
    let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
    let mut put = |c: Vec4| {
        let p = c.xy() / c.w;
        (lo, hi) = (lo.min(p), hi.max(p));
    };
    for s in smokes {
        let corners: [Vec4; 8] = std::array::from_fn(|i| eye.world_to_clip * Vec3::select(BVec3::new(i & 1 != 0, i & 2 != 0, i & 4 != 0), s.maxs, s.mins).extend(1.0));
        for (i, &a) in corners.iter().enumerate() {
            if a.w >= NEAREST {
                put(a);
            }
            // An edge out of what is before the eye is seen up to where it leaves.
            for b in [1, 2, 4].into_iter().filter(|bit| i & bit == 0).map(|bit| corners[i | bit]) {
                if (a.w < NEAREST) != (b.w < NEAREST) {
                    put(a.lerp(b, (NEAREST - a.w) / (b.w - a.w)));
                }
            }
        }
    }
    let (w, h) = (size.0 as f32, size.1 as f32);
    // (Clip space's Y runs up, the frame's rows down. A saturating cast holds them over 0.)
    let left = (lo.x * 0.5 + 0.5) * w - MARGIN;
    let top = (0.5 - hi.y * 0.5) * h - MARGIN;
    let right = ((hi.x * 0.5 + 0.5) * w + MARGIN).min(w);
    let bottom = ((0.5 - lo.y * 0.5) * h + MARGIN).min(h);
    let area = [left as u32, top as u32, right.ceil() as u32, bottom.ceil() as u32];
    (area[0] < area[2] && area[1] < area[3]).then_some(area)
}

/// The smokes `sub_180D1C300` lists for `eye`: those whose bounds meet its frustum, nearest
/// first (by the distance to their bounds: `sub_180D11640`), each flagged for half the size
/// (`sub_180D27410`: its look, the bounds' half diagonal by [`Eye::cot`] over the distance to
/// their centre, 1 inside that diagonal, at most [`LOD_RATIO_CHANGE`]), but not when a nearer
/// one at a quarter overlaps it; one at a quarter puts every nearer one at a quarter too.
pub fn in_view(smokes: &[Visible], eye: &Eye) -> Vec<(Visible, bool)> {
    let mut out: Vec<(Visible, f32, f32)> = smokes
        .iter()
        .filter(|s| crate::in_view(eye.world_to_clip, [s.mins, s.maxs]))
        .map(|s| {
            let outside = (s.mins - eye.origin).max(Vec3::ZERO) + (eye.origin - s.maxs).max(Vec3::ZERO);
            let half = (s.maxs - s.mins).length() * 0.5;
            let to_centre = ((s.mins + s.maxs) * 0.5 - eye.origin).length_squared();
            let look = if half * half > to_centre { 1.0 } else { (half * eye.cot / to_centre.sqrt()).clamp(0.0, 1.0) };
            (*s, outside.length_squared(), look)
        })
        .collect();
    out.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut half: Vec<bool> = Vec::with_capacity(out.len());
    for (k, (s, _, look)) in out.iter().enumerate() {
        let small = *look <= LOD_RATIO_CHANGE;
        if small {
            let overlaps = |o: &Visible| o.mins.cmple(s.maxs).all() && s.mins.cmple(o.maxs).all();
            let behind_quarter = out[..k].iter().zip(&half).any(|((o, _, _), &h)| !h && overlaps(o));
            half.push(!behind_quarter);
        } else {
            half.iter_mut().for_each(|h| *h = false);
            half.push(false);
        }
    }
    out.into_iter().zip(half).map(|((s, _, _), h)| (s, h)).collect()
}

/// The smoke material and the frame's blue noise.
const MATERIAL: &str = "materials/dev/smoke_volume.vmat";
const BLUE_NOISE: &str = "textures/dev/blue_noise_256.vtex";

/// `SmokeConstantBaseBuffer_t` as the masks' draw fills it (`sub_180D19580`, the `k`th of each
/// array): +0 the bounds' mins (w the count), +256 their maxs (w 1), +512 the grid's centre (w
/// the slot), +768 (seconds since the detonation, how far between simulation frames, its fade
/// in and out: `s3((t − 0.1)/1.4)` ([`bloom`]) times `s3((t − 22)/(17 − 22))` (by
/// [`Visible::left`]), the slot).
fn mask_constants(smokes: &[Visible]) -> Vec<u8> {
    let mut b = vec![0u8; MASK_CONSTANTS];
    let mut put = |at: usize, values: &[f32]| {
        for (c, v) in values.iter().enumerate() {
            b[at + 4 * c..at + 4 * c + 4].copy_from_slice(&v.to_le_bytes());
        }
    };
    let s3 = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        (3.0 - 2.0 * x) * x * x
    };
    let count = smokes.len() as f32;
    for (k, s) in smokes.iter().enumerate() {
        let (o, t, c, slot) = (16 * k, s.age, s.instance.centre, s.instance.slot as f32);
        put(o, &[s.mins.x, s.mins.y, s.mins.z, count]);
        put(256 + o, &[s.maxs.x, s.maxs.y, s.maxs.z, 1.0]);
        put(512 + o, &[c.x, c.y, c.z, slot]);
        put(768 + o, &[t, s.between.clamp(0.0, 1.0), bloom(t, 1.4) * s3(s.left), slot]);
    }
    b
}

/// How far a smoke `t` seconds old has bloomed, over CS2's `seconds`: CS2's is
/// `s3((t − 0.1)/seconds)`, which leaves it seen through for its first second. Here a burst
/// first opens it over what the original's cloud hides from its first frames on, and the rest
/// comes as CS2's does (not CS2's).
fn bloom(t: f32, seconds: f32) -> f32 {
    let s3 = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        (3.0 - 2.0 * x) * x * x
    };
    BURST * s3(t / BURST_SECONDS) + (1.0 - BURST) * s3((t - 0.1) / seconds)
}
const BURST: f32 = 0.42;
const BURST_SECONDS: f32 = 0.15;

/// `SmokeConstantBaseBuffer_t`'s size: four arrays of 16.
const MASK_CONSTANTS: usize = 1024;

/// `SmokeConstantBuffer_t` for `smokes` `now` seconds into the game (client `sub_180D18140`,
/// the `k`th of each array; the pixel program's members): +0 the bounds' mins, +256 their maxs,
/// +512 the grid's centre, +768 (seconds since the detonation, how far between simulation
/// frames, the slot, the early thinning), +1024 (the colour, 0: no colour change), +1280 (the
/// density left, CS2's `s3((t − 22)/(17 − 22))` (`sub_1807C8250`, `sub_1807C8260`) by
/// [`Visible::left`], then three growth phases, the first and last [`bloom`]'s), +1536 and
/// +1552 the bounds of them all; the explosions and tracers through them (+1568, +1584.., +2352.., +2464, their counts +2484 and
/// +2492) none; +2480 the count, +2488 the time.
fn constants(smokes: &[Visible], now: f32) -> Vec<u8> {
    let mut b = vec![0u8; CONSTANTS];
    let mut put = |at: usize, values: &[f32]| {
        for (c, v) in values.iter().enumerate() {
            b[at + 4 * c..at + 4 * c + 4].copy_from_slice(&v.to_le_bytes());
        }
    };
    let s3 = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        (3.0 - 2.0 * x) * x * x
    };
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for (k, s) in smokes.iter().enumerate() {
        let o = 16 * k;
        let (t, c) = (s.age, s.instance.centre);
        put(o, &[s.mins.x, s.mins.y, s.mins.z, 1.0]);
        put(256 + o, &[s.maxs.x, s.maxs.y, s.maxs.z, 1.0]);
        put(512 + o, &[c.x, c.y, c.z, 1.0]);
        put(768 + o, &[t, s.between.clamp(0.0, 1.0), s.instance.slot as f32, s3((t - 6.0) / -11.0) * 0.25]);
        put(1024 + o, &[s.colour.x, s.colour.y, s.colour.z, 0.0]);
        put(1280 + o, &[s3(s.left), bloom(t, 1.4), s3((t - 4.0) / 14.0), bloom(t, 1.9)]);
        lo = lo.min(s.mins);
        hi = hi.max(s.maxs);
    }
    put(1536, &lo.to_array());
    put(1552, &hi.to_array());
    put(2488, &[now]);
    b[2480..2484].copy_from_slice(&(smokes.len() as u32).to_le_bytes());
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A smoke of half-size `r` around `c`.
    fn smoke(slot: usize, c: Vec3, r: f32) -> Visible {
        Visible { instance: Instance { slot, centre: c }, mins: c - Vec3::splat(r), maxs: c + Vec3::splat(r), age: 5.0, left: 1.0, between: 0.0, colour: Vec3::ONE }
    }

    /// A camera at the origin looking along +X, 90° across (the engine's projection).
    fn eye() -> Eye {
        use glam::camera::rh::{proj::directx, view};
        let proj = directx::perspective(90f32.to_radians(), 1.0, 4.0, 8192.0);
        Eye { origin: Vec3::ZERO, cot: 1.0, world_to_clip: proj * view::look_to_mat4(Vec3::ZERO, Vec3::X, Vec3::Z) }
    }

    fn order(smokes: &[Visible]) -> Vec<(usize, bool)> {
        in_view(smokes, &eye()).into_iter().map(|(s, half)| (s.instance.slot, half)).collect()
    }

    #[test]
    fn small_smokes_go_to_half_and_big_ones_to_a_quarter_nearest_first() {
        // Half diagonals √3·r over the distance: 0.17 (half), 0.87 (a quarter).
        let far = smoke(0, Vec3::new(2000.0, 0.0, 0.0), 200.0);
        let near = smoke(1, Vec3::new(400.0, 0.0, 200.0), 200.0);
        assert_eq!(order(&[far, near]), vec![(1, false), (0, true)]);
    }

    #[test]
    fn a_quarter_smoke_takes_the_nearer_ones_and_the_ones_behind_it_it_overlaps() {
        // The big one looks 0.69 across (a quarter); the others 0.07 or less.
        let nearest = smoke(0, Vec3::new(1000.0, -600.0, 0.0), 50.0);
        let big = smoke(1, Vec3::new(2500.0, 0.0, 0.0), 1000.0);
        let behind = smoke(2, Vec3::new(3400.0, 0.0, 0.0), 100.0);
        let apart = smoke(3, Vec3::new(6000.0, 0.0, 0.0), 100.0);
        assert_eq!(order(&[apart, behind, big, nearest]), vec![(0, false), (1, false), (2, false), (3, true)]);
    }

    #[test]
    fn smokes_outside_the_view_are_left_out() {
        let behind_camera = smoke(0, Vec3::new(-1000.0, 0.0, 0.0), 100.0);
        let seen = smoke(1, Vec3::new(3000.0, 0.0, 0.0), 100.0);
        assert_eq!(order(&[behind_camera, seen]), vec![(1, true)]);
    }
}
