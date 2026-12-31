//! A map drawn as CS2 draws its maps, in a pass of the caller's: its geometry uploaded once and
//! placed per instance, its materials as CS2's shaders take them (`map.wgsl`:
//! csgo_lightmappedgeneric's layers, the props' shaders), lit by its baked lighting (lightmaps,
//! light probe volumes) and the sun under its baked shadow channel, the sky drawn by CS2's sky
//! shader behind it, fogged as CS2's cubemap fog, and finished by CS2's post-processing curve
//! and colour correction. What it draws is a [`Desc`]: read from a CS2 map's own files
//! ([`Map::load`]) or made by the caller ([`Map::new`]).

pub mod cables;
pub mod complex;
mod cs2;
mod decals;
mod dlights;
pub mod effects;
pub mod environment;
pub mod environment_blend;
pub mod foliage;
pub mod glass;
pub mod overlay;
pub mod parallax;
pub mod simple;
pub mod vertexlit;
pub mod water;
pub mod wind;
pub mod scene;
mod styles;
mod desc;
mod resources;

pub use self::cs2::{Baking, lighting_of};
pub use self::decals::{Impact, Projected};
pub use self::desc::*;
pub use self::dlights::{DynamicLight, LightCurve};
pub use self::resources::frame_post;
use self::resources::*;
pub use self::styles::{NO_STYLE, STYLES, Styled, StyledFace, Values, relit};
use self::styles::{Relight, luminance};

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock, Weak};

use bytemuck::{Pod, Zeroable};
use cs2_assets::texture::{Format, Mips};
use cs2_assets::{Vpk, read_resource, texture};
use glam::{Mat3, Mat4, Vec2, Vec3, Vec4};
use wgpu::util::DeviceExt;

use crate::shadows::{self, Cascades, LightRow, Shadows, Tile};
use crate::sky::{self, Skybox};
use crate::vfx::textures::{Textures, upload};
use crate::{Camera, Draw, Targets};

/// The largest texture a map's baked lighting is read at.
const LIGHTMAP_SIZE: u32 = 8192;
/// gameinfo's `ResourceCompiler/BakedLighting/MinSpecLightmapSize`: lightmaps larger than it
/// have their baked shadows read bicubically (csgo's per-view constants).
const MIN_SPEC_LIGHTMAP_SIZE: f32 = 4096.0;
/// The environment BRDF lookup (its layer 1 read) the shaders take.
const BRDF_LUT: &str = "textures/dev/brdf_lut.vtex";
/// The per-view water waves (client.dll's `materials/dev/water_waves.vtex`, the csgo per-view
/// constants' texture at +116): wet surfaces' ripples and rain.
const WATER_WAVES: &str = "materials/dev/water_waves.vtex";
/// client.dll's per-view wet surface constants when no weather sets their view attributes
/// (`sub_1811FA820`: rain, ripples 1 (`xmmword_181AD4100`), their turn 0, wetness 1), and the
/// view's [drying 0, `r_csgo_microshadowing` 1].
const WEATHER: [f32; 4] = [1.0, 1.0, 0.0, 1.0];
const VIEW: [f32; 4] = [0.0, 1.0, 0.0, 0.0];
/// The world's wind as client.dll hands it to each view (`sub_181213070`: the per-view csgo
/// constants' +272 towards, +288 strength) from worldrenderer's `CWorldRendererMgr` (slot 51,
/// `sub_180028660`) when no world wind is set (no `env_wind`, [`wind`]): `r_world_wind_dir`
/// (0.707, 0.707, 0) and `r_world_wind_strength` 40 / 100.
const WIND: [f32; 4] = [0.707, 0.707, 0.0, 0.4];
/// csgo_foliage's wind noise (`g_tNoiseMap`; every stock material's is the shader's default,
/// `materials/default/effects/noise/perlin_a_z000.tga`).
const FOLIAGE_NOISE: &str = "materials/default/effects/noise/perlin_a_z000_tga_8c53a467.vtex";
/// The light binner's environment map normalization: at most `lb_cubemap_normalization_max`
/// (32) of the baked light over the cube's, from 1 at `lb_cubemap_normalization_roughness_begin`
/// (0.1) up to it at roughness 1: `max(roughness × slope + max − slope, 1)`.
const NORMALIZATION_MAX: f32 = 32.0;
const NORMALIZATION_SLOPE: f32 = (NORMALIZATION_MAX - 1.0) / (1.0 - 0.1);
/// The cubes' mip at roughness 1 (`log2(EnvironmentMapFaceSize 256) − 3`), the mip read at the
/// roughness's root times it.
const ENV_MAP_LOD: f32 = 5.0;
/// How far past its box an environment map reaches (the light binner's margin).
const ENV_MAP_MARGIN: f32 = 0.1;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct InstanceRow {
    rows: [[f32; 4]; 3],
    tint: [f32; 4],
    /// Its environment map ([`NO_ENV`]: its pixels blend those they are in).
    env: u32,
    /// [`Placed::scroll`].
    scroll: f32,
    /// [`Placed::lift`].
    lift: f32,
}

/// An instance's environment map when none is bound to it.
const NO_ENV: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ParamsUniform {
    kind: u32,
    flags: u32,
    fancy: i32,
    pad: u32,
    tint1: [f32; 4],
    tint2: [f32; 4],
    color_tint: [f32; 4],
    border_tint: [f32; 4],
    blend: [f32; 4],
    bevel: [f32; 4],
    misc: [f32; 4],
    xforms: [[f32; 4]; 10],
    detail: [f32; 4],
    detail_scale: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FrameUniform {
    view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    ambient: [[f32; 4]; 3],
    counts: [f32; 4],
    fog: [[f32; 4]; 4],
    mirror: [f32; 4],
    screen: [f32; 4],
    lighting: [f32; 4],
    env: [f32; 4],
    gradient_fog: [[f32; 4]; 4],
    weather: [f32; 4],
    view: [f32; 4],
    wind: [f32; 4],
    to_world: [[f32; 4]; 4],
    forward: [f32; 4],
    up: [f32; 4],
    cables: [f32; 4],
}

/// The water's reflection: the map mirrored in the water's plane, drawn at this size (sampled
/// across the screen whatever its size) in linear light; the farthest (units) water whose plane
/// the map is mirrored in.
const REFLECTION: (u32, u32) = (1024, 576);
const REFLECTION_COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const REFLECTION_DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const REFLECTION_REACH: f32 = 3072.0;

/// A level water surface facing up: the instance it is of, its height and where it lies (in
/// the instance's own place).
#[derive(Debug, Clone, Copy)]
struct WaterPlane {
    instance: u32,
    z: f32,
    centre: Vec2,
    radius: f32,
}

/// What draws the water's reflection: the mirrored frame's group and uniform buffer, its
/// targets, the pipelines (the mirror turns the faces round) and the sky's light for it, and
/// the water planes.
struct Mirror {
    group: wgpu::BindGroup,
    frame: wgpu::Buffer,
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    sky_pipeline: wgpu::RenderPipeline,
    sky_target: SkyTarget,
    planes: Vec<WaterPlane>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct VolumeRow {
    to_local: [[f32; 4]; 3],
    mins: [f32; 4],
    maxs: [f32; 4],
    fade: [f32; 4],
    to_box: [[f32; 4]; 3],
    scale: [f32; 4],
    offset: [f32; 4],
    inset: [f32; 4],
}

/// An environment map as the light binner hands it to the shaders (`sub_1801B0FB0`'s 144
/// bytes, `map.wgsl`'s `EnvMap`): world → its space (rows), its box (mins − margin, w the cube's
/// slice; maxs + margin), its fades (a box's 1 / fade per axis; a sphere's 1 / fade,
/// −(radius − fade) / fade, radius, fade), its origin (w: 1 a sphere, + 2 turned), its tint, its
/// normalization.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct EnvMapRow {
    to_local: [[f32; 4]; 3],
    mins: [f32; 4],
    maxs: [f32; 4],
    fade: [f32; 4],
    origin: [f32; 4],
    tint: [f32; 4],
    normalization: [f32; 4],
}

/// Which pipeline a material draws with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Pass {
    Opaque,
    TwoSided,
    Blended,
    /// Added over what is behind it by its alpha (CS2's `S_ADDITIVE_BLEND`: source alpha, one).
    Additive,
    /// Multiplying what is behind it by twice its colour (csgo_static_overlay's `Mod2x`: its
    /// grey leaves it as it is) [INFERENCE: the features program's `DstBlend` reads one for it;
    /// the pixel program's output is a mod2x blend's].
    Mod2x,
    /// What is behind it let through by its alpha, its light added (csgo_glass's output: one,
    /// source alpha) [INFERENCE: its programs' render state reads the default blend; the pixel
    /// program's alpha is the transmittance].
    Glass,
    /// csgo_water_fancy: after the opaque frame is copied ([`crate::refraction`]), replacing
    /// what is behind it, its depth written.
    Water,
    /// A rope (cables.vfx's render state: in the depth prepass, then over the frame by its
    /// alpha — source alpha, inverse source alpha — no depth written).
    Cable,
    /// csgo_effects' with `F_RENDER_BACKFACES`: blended or added as [`Pass::Blended`],
    /// [`Pass::Additive`], with no faces culled.
    BlendedTwoSided,
    AdditiveTwoSided,
}

impl Pass {
    /// Whether it is drawn after the opaque surfaces, none of the depth prepass (blended over
    /// what is behind it, no depth written; but the water).
    fn see_through(self) -> bool {
        matches!(self, Pass::Blended | Pass::Additive | Pass::Mod2x | Pass::Glass | Pass::Water | Pass::BlendedTwoSided | Pass::AdditiveTwoSided)
    }
}

struct GpuMaterial {
    /// Its constants and textures; another's put in by [`Replacer::replace`].
    group: RwLock<wgpu::BindGroup>,
    pass: Pass,
    /// Its shader's index in [`Gpu::programs`].
    program: usize,
}

/// What puts other materials into a map that is drawn, from any thread: making one, its textures'
/// mips above all, takes tens of milliseconds. It keeps nothing of the map alive.
#[derive(Clone)]
pub struct Replacer(Weak<Gpu>);

impl Replacer {
    /// The map is gone.
    pub fn over(&self) -> bool {
        self.0.strong_count() == 0
    }

    /// Material `index` drawn as `material` from now on: its constants and textures (read from
    /// `vpk`); its shader and pass must stay the described one's, another's is refused.
    pub fn replace(&self, queue: &wgpu::Queue, vpk: &Vpk, index: usize, material: &Material) {
        let Some(gpu) = self.0.upgrade() else { return };
        let Some(old) = gpu.materials.get(index) else { return };
        let new = material_group(&mut Uploader::new(&gpu.device, queue, vpk), &gpu.layouts, &mut HashMap::new(), material);
        if (new.pass, new.program) != (old.pass, old.program) {
            log::warn!("CS2 map material {index}: another shader or pass refused");
            return;
        }
        *old.group.write().unwrap_or_else(PoisonError::into_inner) = new.group.into_inner().unwrap_or_else(PoisonError::into_inner);
    }
}

/// A map shader's pipelines: the frame's (opaque, blended, two-sided opaque, additive, mod2x,
/// glass, water, cable), the depth prepass's (one-sided, two-sided), the 3D skybox's and the
/// mirrored map's (which turns the faces round); csgo_effects' blended and added with no faces
/// culled.
struct Program {
    frame: [wgpu::RenderPipeline; 8],
    depth: [wgpu::RenderPipeline; 2],
    skybox: wgpu::RenderPipeline,
    mirrored: wgpu::RenderPipeline,
    blends_two_sided: Option<[wgpu::RenderPipeline; 2]>,
}

struct Gpu {
    device: wgpu::Device,
    /// The frame's and each shader's material group's layouts ([`Replacer::replace`]).
    layouts: Layouts,
    /// Each shader's pipelines ([`Shader::program`]).
    programs: Vec<Program>,
    frame: wgpu::Buffer,
    frame_group: wgpu::BindGroup,
    /// The engine's dynamic lights and its light curve ([`dlights`]).
    dynamic: wgpu::Buffer,
    curve: wgpu::Buffer,
    mirror: Mirror,
    /// The frame's post-processing constants ([`frame_post`]).
    post: shadows::FramePost,
    /// The auto exposure's settings ([`Post::auto`]).
    auto: shadows::AutoExposure,
    /// The colour correction volume the constants read (a white one where the map has none).
    lut: wgpu::TextureView,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    instances: wgpu::Buffer,
    materials: Vec<GpuMaterial>,
    /// Opaque draws first, then the blended ones.
    draws: Vec<DrawCall>,
    /// The sky behind: its pipeline, what it reads the sky's light with, and the empty group
    /// standing in for a material.
    sky_pipeline: wgpu::RenderPipeline,
    sky_layout: wgpu::BindGroupLayout,
    empty_group: wgpu::BindGroup,
    /// Each instance's row as described and whether it moves.
    rows: Vec<(InstanceRow, bool)>,
    /// Whether each instance is of the 3D skybox.
    skybox: Vec<bool>,
    /// Whether each instance is drawn into the shadow maps.
    casters: Vec<bool>,
    /// The sun's shadow maps and the lights' atlas, and the pipeline drawing the map's surfaces
    /// into them.
    shadows: Arc<Shadows>,
    caster: wgpu::RenderPipeline,
    /// The draws in the order of their instance, base vertex and indices: those next to each
    /// other in the index buffer cast as one draw.
    cast_order: Vec<u32>,
    /// Each draw's world box (mins, maxs), for the lights' shadows it falls in.
    draw_boxes: Vec<[Vec3; 2]>,
    /// What the water reads the frame behind it with ([`WaterView`]); whether any material is
    /// water.
    water_layout: wgpu::BindGroupLayout,
    has_water: bool,
}

pub struct Map {
    gpu: Arc<Gpu>,
    /// The frame's constants but the camera's.
    frame: FrameUniform,
    /// The sky (drawn by CS2's sky shader), and the texture of its light as last made for a
    /// screen.
    sky: Option<Arc<Skybox>>,
    sky_target: RefCell<Option<Arc<SkyTarget>>>,
    /// The water's view of the frame as last made for a screen.
    water_view: RefCell<Option<Arc<WaterView>>>,
    effects: Vec<Effect>,
    spawns: Vec<(Vec3, Vec3)>,
    points: Vec<Point>,
    /// Towards the sun, which casts the shadows of what the frame draws.
    sun: Option<Vec3>,
    /// The lights drawn per pixel, each one's entity name and `brightness`, and each one's
    /// light as entity inputs have it now (a share of its own; `None` switched off).
    lights: Vec<Light>,
    light_names: Vec<(String, f32)>,
    light_scales: RefCell<Vec<Option<f32>>>,
    /// The sun's `brightness` as the map has it, and its colour's share as an entity input set
    /// it.
    sun_brightness: f32,
    sun_scale: std::cell::Cell<f32>,
    /// The map's `env_wind` as run up to the last frame.
    wind: RefCell<Option<wind::Wind>>,
    /// The light a model in the map is drawn in ([`Map::model_light`]).
    model_light: crate::models::Light,
    /// The engine's dynamic lights from the next frame, as the shaders read them, and what
    /// makes them so (`None`: a map with none; [`Map::set_dynamic_lights`]).
    dynamic: RefCell<Vec<[f32; 4]>>,
    curve: Option<LightCurve>,
    /// The baked light the shaders read, what draws it under its light styles (`None`: it has
    /// none but style 0), and what style 0's value makes of the rest.
    irradiance: wgpu::TextureView,
    relight: Option<Arc<Relight>>,
    plain: std::cell::Cell<Plain>,
    /// CS2's projected decals placed in it ([`decals`]).
    decals: Arc<decals::Decals>,
    /// What its world particles read besides the frame's lights ([`Map::draw`]'s
    /// [`Draws::particles`]).
    particles: ParticleInputs,
}

/// A map's lasting inputs to CS2's world particles: the barn lights' and cull bits' buffers
/// (written each frame), the cookies (none), the fog's sky and constants, the ambient rows and
/// the sun's light.
struct ParticleInputs {
    cull_bits: wgpu::Buffer,
    barn_lights: wgpu::Buffer,
    cookies: wgpu::TextureView,
    fog_sky: wgpu::TextureView,
    fog: crate::particle_scene::ViewFog,
    ambient: [[f32; 4]; 3],
    sun_color: Vec3,
    probes: crate::particle_scene::Probes,
}

/// The frame behind the water ([`crate::refraction`]) as it reads it, through `group`.
struct WaterView {
    refraction: Arc<crate::refraction::Refraction>,
    group: wgpu::BindGroup,
}

impl WaterView {
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, refraction: Arc<crate::refraction::Refraction>) -> WaterView {
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 map water view"),
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&refraction.color) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&refraction.depth) }],
        });
        WaterView { refraction, group }
    }
}

/// The sky's light as a frame sees it: drawn into `view`, read through `group`.
struct SkyTarget {
    size: (u32, u32),
    view: wgpu::TextureView,
    group: wgpu::BindGroup,
}

impl SkyTarget {
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, size: (u32, u32)) -> SkyTarget {
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("cs2 map sky light"),
                size: wgpu::Extent3d { width: size.0.max(1), height: size.1.max(1), depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: sky::FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("cs2 map sky light"), layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }] });
        SkyTarget { size, view, group }
    }
}

/// What a frame's draws of the map share.
struct FrameData {
    gpu: Arc<Gpu>,
    frame: FrameUniform,
    /// The mirrored frame's constants when the water reflects this frame.
    mirrored: Option<FrameUniform>,
    /// The sun's shadow cascades this frame.
    cascades: Cascades,
    sky: Option<(Arc<Skybox>, sky::Frame, Arc<SkyTarget>)>,
    /// The moving instances' rows this frame, and every instance's opacity (0 hidden).
    moved: Vec<(u32, InstanceRow)>,
    opacity: Vec<f32>,
    /// The materials the turning draws have this frame, and the instances placed alternate
    /// ([`DrawCall::turns`]).
    shown: Vec<usize>,
    alternate: Vec<u32>,
    /// The lights lighting the view this frame, the atlas squares of those shadowing, and per
    /// square the draws standing in its light's box.
    lights: Vec<LightRow>,
    tiles: Vec<Tile>,
    tile_draws: Vec<Vec<u32>>,
    /// The water's view of the frame behind it, where the map has water.
    water: Option<Arc<WaterView>>,
    /// Per draw, the views this frame whose frustum it is in ([`SEEN_VIEW`], [`SEEN_MIRROR`],
    /// [`SEEN_CASCADE`] shifted by the cascade; [`Map::seen`]).
    seen: Vec<u8>,
    /// The world particles' cull bits and barn lights this frame, into their buffers.
    particle_upload: ParticleUpload,
    /// The engine's dynamic lights this frame ([`dlights::dynamic_rows`]), into theirs.
    dynamic: Vec<[f32; 4]>,
    /// What draws the baked light under changed light styles.
    relight: Option<Arc<Relight>>,
}

/// What a GoldSrc map's light style 0 makes of the light that is not drawn anew under it.
#[derive(Debug, Clone, Copy)]
struct Plain {
    /// The baked light's (`shading.wgsl`'s `Frame::counts`' w), 1 where [`Relight`] draws it.
    baked: f32,
    /// The light around where no probe volume reaches.
    ambient: f32,
    /// The fogs' colours, the light in the air between.
    fog: f32,
}

impl Plain {
    const NORMAL: Plain = Plain { baked: 1.0, ambient: 1.0, fog: 1.0 };
}

/// [`FrameData::particle_upload`]: the buffers and what goes into them.
struct ParticleUpload {
    cull_bits: wgpu::Buffer,
    barn_lights: wgpu::Buffer,
    cull: Vec<u32>,
    barn: Vec<u8>,
}

/// [`FrameData::seen`]'s bits: the frame's view, the water's mirrored view, the first shadow
/// cascade (the next ones shifted up from it).
const SEEN_VIEW: u8 = 1;
const SEEN_MIRROR: u8 = 2;
const SEEN_CASCADE: u8 = 4;

impl FrameData {
    fn opacity(&self, d: &DrawCall) -> f32 {
        self.opacity.get(d.instance as usize).copied().unwrap_or(0.0)
    }

    /// The material `d` is drawn with this frame.
    fn shown(&self, d: &DrawCall) -> usize {
        let Some(turns) = d.turns else { return d.material };
        let turn = turns[usize::from(self.alternate.contains(&d.instance))];
        self.shown.get(turn as usize).copied().unwrap_or(d.material)
    }

    /// The sky's light (`target`, made for the view the frame's group sets) drawn behind.
    fn sky(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline, target: &SkyTarget) {
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, &self.gpu.empty_group, &[]);
        pass.set_bind_group(2, &self.gpu.shadows.group(), &[]);
        pass.set_bind_group(3, &target.group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The draws `keep` keeps of those in `view`'s frustum ([`FrameData::seen`]'s bit), each
    /// with its shader's pipeline `pipeline` picks.
    fn surfaces(&self, pass: &mut wgpu::RenderPass<'_>, view: u8, pipeline: impl Fn(&Program, Pass) -> &wgpu::RenderPipeline, keep: impl Fn(&DrawCall) -> bool) {
        let gpu = &self.gpu;
        let mut bound = false;
        let (mut program, mut material) = (None, None);
        for (d, _) in gpu.draws.iter().zip(&self.seen).filter(|(d, seen)| **seen & view != 0 && keep(d)) {
            if !bound {
                pass.set_vertex_buffer(0, gpu.vertices.slice(..));
                pass.set_vertex_buffer(1, gpu.instances.slice(..));
                pass.set_index_buffer(gpu.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.set_bind_group(2, &gpu.shadows.group(), &[]);
                bound = true;
            }
            let shown = self.shown(d);
            let m = &gpu.materials[shown];
            if program != Some((m.program, m.pass)) {
                let Some(p) = gpu.programs.get(m.program) else { continue };
                pass.set_pipeline(pipeline(p, m.pass));
                program = Some((m.program, m.pass));
            }
            if material != Some(shown) {
                pass.set_bind_group(1, &*m.group.read().unwrap_or_else(PoisonError::into_inner), &[]);
                material = Some(shown);
            }
            pass.draw_indexed(d.first_index..d.first_index + d.count, d.base_vertex, d.instance..d.instance + 1);
        }
    }

    fn skybox(&self, d: &DrawCall) -> bool {
        self.gpu.skybox.get(d.instance as usize).copied().unwrap_or(false)
    }

    /// Whether `d` is drawn into the shadow maps this frame (opaque, of the map, its object
    /// casting shadows).
    fn casts(&self, d: &DrawCall) -> bool {
        self.opaque(d) && !self.skybox(d) && self.gpu.casters.get(d.instance as usize).copied().unwrap_or(false)
    }

    fn opaque(&self, d: &DrawCall) -> bool {
        !self.gpu.materials[d.material].pass.see_through() && self.opacity(d) >= 1.0
    }

    fn two_sided(&self, d: &DrawCall) -> bool {
        self.gpu.materials[d.material].pass == Pass::TwoSided
    }

    /// Whether `d` is in the depth prepass: opaque, but not of a program whose coverage its
    /// alpha decides ([`RenderState::coverage`]: what its uncovered samples let through must not
    /// be hidden by its own depth).
    fn prepassed(&self, d: &DrawCall) -> bool {
        self.opaque(d) && self.gpu.materials[d.material].program != UNLIT
    }

    fn blended(&self, d: &DrawCall) -> bool {
        let m = &self.gpu.materials[d.material];
        self.opacity(d) > 0.0 && m.pass != Pass::Water && m.program != EFFECTS && (m.pass.see_through() || self.opacity(d) < 1.0)
    }

    fn water(&self, d: &DrawCall) -> bool {
        self.opacity(d) > 0.0 && self.gpu.materials[d.material].pass == Pass::Water
    }

    /// csgo_effects' draws: after the water, over the same copy of the frame.
    fn effect(&self, d: &DrawCall) -> bool {
        self.opacity(d) > 0.0 && self.gpu.materials[d.material].program == EFFECTS
    }
}

/// csgo_effects' index in [`Gpu::programs`] ([`Shader::program`]).
const EFFECTS: usize = 12;
/// csgo_unlitgeneric's index in [`Gpu::programs`].
const UNLIT: usize = 13;
/// The generic shader's pipelines for overlays ([`OVERLAY`]) in [`Gpu::programs`].
const GENERIC_OVERLAY: usize = 14;

impl Shader {
    /// Its module's index in [`Gpu::programs`] (and its material layout's in `Layouts`).
    fn program(&self) -> usize {
        match self {
            Shader::Generic { .. } => 0,
            Shader::Environment(_) => 1,
            Shader::EnvironmentBlend(_) => 2,
            Shader::Foliage(_) => 3,
            Shader::Complex(_) => 4,
            Shader::Overlay(_) => 5,
            Shader::VertexLit(_) => 6,
            Shader::Simple(_) => 7,
            Shader::Parallax(_) => 8,
            Shader::Glass(_) => 9,
            Shader::Water(_) => 10,
            Shader::Cables(_) => 11,
            Shader::Effects(_) => 12,
            Shader::Unlit(_) => 13,
        }
    }

    /// The index in [`Gpu::programs`] of the pipelines it is drawn with: an overlay's
    /// ([`OVERLAY`]) its depth biased, else its module's.
    fn pipelines(&self) -> usize {
        match self {
            Shader::Generic { params, .. } if params.flags & OVERLAY != 0 => GENERIC_OVERLAY,
            _ => self.program(),
        }
    }

    /// Whether it is drawn over a copy of the frame (its depth read): the water's and
    /// csgo_effects' (its depth feather).
    fn reads_frame(&self) -> bool {
        matches!(self, Shader::Water(_) | Shader::Effects(_))
    }
}

/// A program's render state from its features: its depth bias, and whether its output alpha
/// is its coverage of the samples (`AlphaToCoverageEnable`).
#[derive(Debug, Clone, Copy, Default)]
struct RenderState {
    bias: wgpu::DepthBiasState,
    coverage: bool,
}

/// The overlays' render state: csgo_static_overlay's and csgo_lightmappedgeneric's features'
/// `DepthBias` −64, `SlopeScaleDepthBias` −2, `DepthBiasClamp` −0.0005 (toward the eye).
const OVERLAY_STATE: RenderState = RenderState { bias: wgpu::DepthBiasState { constant: -64, slope_scale: -2.0, clamp: -0.0005 }, coverage: false };
/// csgo_unlitgeneric's stock materials' (`F_BLEND_MODE` 4): blending off, depth written, its
/// features' `AlphaToCoverageEnable` 1 [INFERENCE: of that blend mode; its pixel program puts
/// its textures' alpha out, which only the coverage reads, and the skies' cloud domes it draws
/// (white textures, the clouds in their alpha) let the sky through].
const UNLIT_STATE: RenderState = RenderState { bias: wgpu::DepthBiasState { constant: 0, slope_scale: 0.0, clamp: 0.0 }, coverage: true };

/// Which of a frame's draws of the map: its sky and opaque surfaces; those blended over what is
/// behind them (the blended materials' and the instances drawn see-through this frame); its
/// water, over a copy of the frame drawn before it ([`crate::refraction`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    Opaque,
    Blended,
    Water,
}

/// A frame's draw of the map, one of its [`Layer`]s. The opaque one sets the frame up, and
/// draws the water's reflection before the frame's pass.
struct MapDraw {
    data: Arc<FrameData>,
    layer: Layer,
}

impl std::fmt::Debug for MapDraw {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapDraw").field("draws", &self.data.gpu.draws.len()).field("layer", &self.layer).finish()
    }
}

impl Draw for MapDraw {
    fn upload(&self, write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {
        if self.layer == Layer::Water {
            if let Some(view) = &self.data.water {
                self.data.gpu.shadows.refract_frame(&view.refraction);
            }
            return;
        }
        if self.layer == Layer::Blended {
            return;
        }
        let data = &*self.data;
        data.gpu.shadows.add_to_frame(Some(Arc::new(MapDepth(Arc::clone(&self.data)))), &[]);
        write(&data.gpu.frame, 0, bytemuck::bytes_of(&data.frame));
        if let Some(mirrored) = &data.mirrored {
            write(&data.gpu.mirror.frame, 0, bytemuck::bytes_of(mirrored));
        }
        data.gpu.shadows.upload(&data.cascades, write);
        data.gpu.shadows.upload_lights(&data.lights, &data.tiles, write);
        data.gpu.shadows.set_post(&data.gpu.post, data.gpu.auto, Some(&data.gpu.lut));
        if let Some((sky, frame, _)) = &data.sky {
            sky.upload(frame, write);
        }
        let up = &data.particle_upload;
        write(&up.cull_bits, 0, bytemuck::cast_slice(&up.cull));
        if !up.barn.is_empty() {
            write(&up.barn_lights, 0, &up.barn);
        }
        if !data.dynamic.is_empty() {
            write(&data.gpu.dynamic, 0, bytemuck::cast_slice(&data.dynamic));
        }
        if let Some(relight) = &data.relight {
            relight.upload(write);
        }
        for (i, row) in &data.moved {
            write(&data.gpu.instances, u64::from(*i) * size_of::<InstanceRow>() as u64, bytemuck::bytes_of(row));
        }
    }

    fn prepare(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.layer != Layer::Opaque {
            return;
        }
        let data = &*self.data;
        let gpu = &data.gpu;
        if let Some(relight) = &data.relight {
            relight.record(encoder);
        }
        // The draws in cast order ([`Gpu::cast_order`]): a run next to each other in the index
        // buffer, of one instance and base vertex, goes as one draw.
        let cast = |pass: &mut wgpu::RenderPass<'_>, draws: &mut dyn Iterator<Item = &DrawCall>| {
            pass.set_pipeline(&gpu.caster);
            pass.set_vertex_buffer(0, gpu.vertices.slice(..));
            pass.set_vertex_buffer(1, gpu.instances.slice(..));
            pass.set_index_buffer(gpu.indices.slice(..), wgpu::IndexFormat::Uint32);
            let mut run: Option<(u32, u32, i32, u32)> = None;
            for d in draws {
                match &mut run {
                    Some((first, count, base, instance)) if *instance == d.instance && *base == d.base_vertex && *first + *count == d.first_index => *count += d.count,
                    _ => {
                        if let Some((first, count, base, instance)) = run.replace((d.first_index, d.count, d.base_vertex, d.instance)) {
                            pass.draw_indexed(first..first + count, base, instance..instance + 1);
                        }
                    }
                }
            }
            if let Some((first, count, base, instance)) = run {
                pass.draw_indexed(first..first + count, base, instance..instance + 1);
            }
        };
        // The sun's shadow maps and the lights' atlas: the map's opaque surfaces first (clearing
        // them), the frame's other casters (the models, [`shadows::Caster`]) after, in the same
        // passes.
        if data.cascades.params[3] > 0.0 {
            for k in 0..shadows::LAYERS {
                let Some(mut pass) = gpu.shadows.pass(encoder, k, true, 0) else { continue };
                let seen = |i: usize| data.seen.get(i).is_some_and(|s| s & (SEEN_CASCADE << k) != 0);
                cast(&mut pass, &mut gpu.cast_order.iter().map(|&i| i as usize).filter(|&i| seen(i)).filter_map(|i| gpu.draws.get(i)).filter(|d| data.casts(d)));
                gpu.shadows.cast_others(k, &mut pass);
            }
        }
        if !data.tiles.is_empty() {
            let mut pass = gpu.shadows.atlas_pass(encoder, true);
            for (k, (tile, draws)) in data.tiles.iter().zip(&data.tile_draws).enumerate() {
                if gpu.shadows.tile(&mut pass, tile, k, 0) {
                    cast(&mut pass, &mut draws.iter().filter_map(|&i| gpu.draws.get(i as usize)).filter(|d| data.casts(d)));
                    gpu.shadows.cast_others_into_square(k, &mut pass);
                }
            }
        }
        gpu.shadows.casters_taken();
        let mirror = &data.gpu.mirror;
        if let Some((sky, _, target)) = &data.sky {
            sky.draw(encoder, 0, &target.view);
            if data.mirrored.is_some() {
                sky.draw(encoder, 1, &mirror.sky_target.view);
            }
        }
        if data.mirrored.is_some() {
            let mut pass = target_pass(encoder, "cs2 map reflection", &mirror.color, Some(&mirror.depth));
            pass.set_bind_group(0, &mirror.group, &[]);
            if data.sky.is_some() {
                data.sky(&mut pass, &mirror.sky_pipeline, &mirror.sky_target);
            }
            data.surfaces(&mut pass, SEEN_MIRROR, |p, _| &p.mirrored, |d| data.opaque(d) && !data.skybox(d));
        }
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let data = &*self.data;
        pass.set_bind_group(0, &data.gpu.frame_group, &[]);
        match self.layer {
            Layer::Blended => {
                data.surfaces(pass, SEEN_VIEW, |p, pass| &p.frame[match pass { Pass::Additive => 3, Pass::Mod2x => 4, Pass::Glass => 5, _ => 1 }], |d| data.blended(d));
                return;
            }
            Layer::Water => {
                if let Some(view) = &data.water {
                    pass.set_bind_group(3, &view.group, &[]);
                    data.surfaces(pass, SEEN_VIEW, |p, _| &p.frame[6], |d| data.water(d));
                    data.surfaces(
                        pass,
                        SEEN_VIEW,
                        |p, pass| match (pass, &p.blends_two_sided) {
                            (Pass::BlendedTwoSided, Some([blended, _])) => blended,
                            (Pass::AdditiveTwoSided, Some([_, added])) => added,
                            (Pass::Additive | Pass::AdditiveTwoSided, _) => &p.frame[3],
                            _ => &p.frame[1],
                        },
                        |d| data.effect(d),
                    );
                }
                return;
            }
            Layer::Opaque => {}
        }
        if let Some((_, _, target)) = &data.sky {
            data.sky(pass, &data.gpu.sky_pipeline, target);
        }
        data.surfaces(pass, SEEN_VIEW, |p, _| &p.skybox, |d| data.opaque(d) && data.skybox(d));
        data.surfaces(pass, SEEN_VIEW, |p, pass| &p.frame[if pass == Pass::Cable { 7 } else { 0 }], |d| data.opaque(d) && !data.two_sided(d) && !data.skybox(d));
        data.surfaces(pass, SEEN_VIEW, |p, _| &p.frame[2], |d| data.opaque(d) && data.two_sided(d) && !data.skybox(d));
    }

    fn reads_frame(&self) -> bool {
        self.layer == Layer::Water && self.data.water.is_some()
    }
}

/// The map's part of the frame's depth prepass: its opaque surfaces but the 3D skybox's.
struct MapDepth(Arc<FrameData>);

impl std::fmt::Debug for MapDepth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapDepth").field("draws", &self.0.gpu.draws.len()).finish()
    }
}

impl crate::DepthDraw for MapDepth {
    fn draw_depth(&self, pass: &mut wgpu::RenderPass<'_>) {
        let data = &*self.0;
        pass.set_bind_group(0, &data.gpu.frame_group, &[]);
        data.surfaces(pass, SEEN_VIEW, |p, _| &p.depth[0], |d| data.prepassed(d) && !data.two_sided(d) && !data.skybox(d));
        data.surfaces(pass, SEEN_VIEW, |p, _| &p.depth[1], |d| data.prepassed(d) && data.two_sided(d) && !data.skybox(d));
    }
}

/// A pass of the map's own into `color` (cleared black) and `depth` (cleared far, not kept).
fn target_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, label: &str, color: &wgpu::TextureView, depth: Option<&wgpu::TextureView>) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: color, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
        depth_stencil_attachment: depth.map(|view| wgpu::RenderPassDepthStencilAttachment { view, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }), stencil_ops: None }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// A frame's draws of the map, all into the same frame: its sky and opaque surfaces, then
/// (after what else is opaque, which shows through it) what is blended over them; and its
/// water, which reads the frame drawn before it (drawn after all else opaque, before what else
/// is translucent).
pub struct Draws {
    pub opaque: Arc<dyn Draw>,
    pub blended: Arc<dyn Draw>,
    pub water: Arc<dyn Draw>,
    /// The projected decals, over the frame's depth of the map (after its opaque surfaces,
    /// before what else is opaque: CS2's decals before its dynamic objects).
    pub decals: Arc<dyn Draw>,
    /// The frame's scene as CS2's world particles read it.
    pub particles: Arc<crate::particle_scene::ParticleScene>,
}

impl Map {
    /// The map `desc` describes, drawn into `targets`; its resources (textures, the sky) read
    /// from `vpk`; the sun's shadows of the frame drawn into and read from `shadows`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, targets: Targets, vpk: &Vpk, desc: Desc, shadows: Arc<Shadows>) -> Self {
        let mut uploader = Uploader::new(device, queue, vpk);
        let layouts = Layouts::new(device);
        let mut samplers = HashMap::new();
        let materials: Vec<GpuMaterial> = desc.materials.iter().map(|m| material_group(&mut uploader, &layouts, &mut samplers, m)).collect();
        let mut draws: Vec<DrawCall> = desc.draws.into_iter().filter(|d| d.material < materials.len() && (d.instance as usize) < desc.instances.len()).collect();
        draws.sort_by_key(|d| (materials[d.material].pass, materials[d.material].program, d.material));
        let mut cast_order: Vec<u32> = (0..draws.len() as u32).collect();
        cast_order.sort_by_key(|&i| draws.get(i as usize).map(|d| (d.instance, d.base_vertex, d.first_index)));
        let groups = frame_group(&mut uploader, &layouts, &desc.lighting);
        let caster = caster_pipeline(device, &shadows);
        let reflection = Targets { color: REFLECTION_COLOR, depth: REFLECTION_DEPTH, samples: 1 };
        let module = |label: &str, own: &str| {
            let source = format!("{}{}{own}{}", shader!("map/shading.wgsl"), shader!("map/curve.wgsl"), crate::shadows::receiver(2));
            device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) })
        };
        let shader = module("cs2 map", shader!("map/map.wgsl"));
        // What the water reads the frame behind it with: its light and its depth.
        let water_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 map water view"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
            ],
        });
        // A shader's pipelines; with `two_sided_blends`, csgo_effects' blended and added ones with
        // no faces culled.
        let program = |shader: &wgpu::ShaderModule, material: &wgpu::BindGroupLayout, state: RenderState, view: Option<&wgpu::BindGroupLayout>, two_sided_blends: bool| {
            let mut groups = vec![Some(&layouts.frame), Some(material), Some(&shadows.layout)];
            groups.extend(view.map(Some));
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 map"), bind_group_layouts: &groups, immediate_size: 0 });
            let make = |targets: Targets, pass: Pass, variant: Variant| pipeline(device, &layout, shader, targets, pass, variant, state);
            Program {
                frame: [
                    make(targets, Pass::Opaque, Variant::Plain),
                    make(targets, Pass::Blended, Variant::Plain),
                    make(targets, Pass::TwoSided, Variant::Plain),
                    make(targets, Pass::Additive, Variant::Plain),
                    make(targets, Pass::Mod2x, Variant::Plain),
                    make(targets, Pass::Glass, Variant::Plain),
                    make(targets, Pass::Water, Variant::Plain),
                    make(targets, Pass::Cable, Variant::Plain),
                ],
                depth: [make(targets, Pass::Opaque, Variant::Depth), make(targets, Pass::TwoSided, Variant::Depth)],
                skybox: make(targets, Pass::Opaque, Variant::Skybox),
                mirrored: make(reflection, Pass::Opaque, Variant::Mirrored),
                blends_two_sided: two_sided_blends.then(|| [make(targets, Pass::BlendedTwoSided, Variant::Plain), make(targets, Pass::AdditiveTwoSided, Variant::Plain)]),
            }
        };
        let environment = |label: &str, own: &str| module(label, &format!("{}{own}", shader!("map/environment_lit.wgsl")));
        let programs = vec![
            program(&shader, &layouts.materials[0], Default::default(), None, false),
            program(&environment("cs2 map environment", shader!("map/environment.wgsl")), &layouts.materials[1], Default::default(), None, false),
            program(&environment("cs2 map environment blend", shader!("map/environment_blend.wgsl")), &layouts.materials[2], Default::default(), None, false),
            program(&module("cs2 map foliage", shader!("map/foliage.wgsl")), &layouts.materials[3], Default::default(), None, false),
            program(&module("cs2 map complex", shader!("map/complex.wgsl")), &layouts.materials[4], Default::default(), None, false),
            program(&module("cs2 map overlay", shader!("map/overlay.wgsl")), &layouts.materials[5], OVERLAY_STATE, None, false),
            program(&module("cs2 map vertexlit", shader!("map/vertexlit.wgsl")), &layouts.materials[6], Default::default(), None, false),
            program(&module("cs2 map simple", shader!("map/simple.wgsl")), &layouts.materials[7], Default::default(), None, false),
            program(&module("cs2 map parallax", shader!("map/parallax.wgsl")), &layouts.materials[8], Default::default(), None, false),
            program(&module("cs2 map glass", shader!("map/glass.wgsl")), &layouts.materials[9], Default::default(), None, false),
            program(&module("cs2 map water", shader!("map/water.wgsl")), &layouts.materials[10], Default::default(), Some(&water_layout), false),
            program(&module("cs2 map cables", shader!("map/cables.wgsl")), &layouts.materials[11], Default::default(), None, false),
            program(&module("cs2 map effects", shader!("map/effects.wgsl")), &layouts.materials[EFFECTS], Default::default(), Some(&water_layout), true),
            program(&module("cs2 map unlit", shader!("map/unlit.wgsl")), &layouts.materials[UNLIT], UNLIT_STATE, None, false),
            program(&shader, &layouts.materials[0], OVERLAY_STATE, None, false),
        ];
        let empty_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 map empty"), entries: &[] });
        let empty_group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("cs2 map empty"), layout: &empty_layout, entries: &[] });
        let sky_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 map sky"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                count: None,
            }],
        });
        let sky_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 map sky"), bind_group_layouts: &[Some(&layouts.frame), Some(&empty_layout), Some(&shadows.layout), Some(&sky_layout)], immediate_size: 0 });
        let sky_pipeline = sky_pipeline(device, &sky_pipeline_layout, &shader, targets);
        let (mirror_group, mirror_frame) = groups.mirror;
        let mirror = Mirror {
            group: mirror_group,
            frame: mirror_frame,
            color: groups.reflection.0,
            depth: groups.reflection.1,
            sky_pipeline: self::sky_pipeline(device, &sky_pipeline_layout, &shader, reflection),
            sky_target: SkyTarget::new(device, &sky_layout, REFLECTION),
            planes: water_planes(&desc.materials, &draws, &desc.vertices, &desc.indices),
        };
        // Buffers may not be empty.
        let bytes = |b: &[u8]| if b.is_empty() { vec![0u8; 4] } else { b.to_vec() };
        let buffer = |label: &str, contents: &[u8], usage: wgpu::BufferUsages| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: &bytes(contents), usage });
        let instances: Vec<InstanceRow> = desc
            .instances
            .iter()
            .map(|i| {
                let rows = i.transform.transpose().to_cols_array_2d();
                InstanceRow { rows: [rows[0], rows[1], rows[2]], tint: i.tint, env: i.env.unwrap_or(NO_ENV), scroll: 0.0, lift: 0.0 }
            })
            .collect();
        log::info!("CS2 map: {} draws, {} materials, {} vertices, {} instances, {} water planes", draws.len(), materials.len(), desc.vertices.len(), instances.len(), mirror.planes.len());
        let draw_boxes = draws.iter().map(|d| draw_box(d, &desc.vertices, &desc.indices, desc.instances[d.instance as usize].transform)).collect();
        log::debug!("CS2 map water planes: {:?}", mirror.planes);
        let gpu = Gpu {
            device: device.clone(),
            layouts,
            programs,
            frame: groups.main.1,
            frame_group: groups.main.0,
            dynamic: groups.dynamic,
            curve: groups.curve,
            mirror,
            post: frame_post(&desc.lighting.post),
            auto: desc.lighting.post.auto,
            lut: groups.lut,
            vertices: buffer("cs2 map vertices", bytemuck::cast_slice(&desc.vertices), wgpu::BufferUsages::VERTEX),
            indices: buffer("cs2 map indices", bytemuck::cast_slice(&desc.indices), wgpu::BufferUsages::INDEX),
            instances: buffer("cs2 map instances", bytemuck::cast_slice(&instances), wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST),
            materials,
            draws,
            cast_order,
            sky_pipeline,
            sky_layout,
            empty_group,
            rows: instances.iter().zip(&desc.instances).map(|(r, i)| (*r, i.moving)).collect(),
            skybox: desc.instances.iter().map(|i| i.sky).collect(),
            casters: desc.instances.iter().map(|i| i.casts_shadows).collect(),
            shadows,
            caster,
            draw_boxes,
            water_layout,
            has_water: desc.materials.iter().any(|m| m.shader.reads_frame()),
        };
        let decals = Arc::new(decals::Decals::new(device, &gpu.layouts.frame, &gpu.shadows.layout, targets));
        let sun = desc.lighting.sun.map(|s| s.towards);
        // [INFERENCE] CS2 lights its models by the probes; short of them, the sky's light around
        // where no probe reaches, the sun's light along it.
        let a = desc.lighting.ambient;
        let model_light = crate::models::Light {
            around: [[a[0][3], a[1][3], a[2][3]]; 6],
            sun: desc.lighting.sun.map_or([0.0; 3], |s| s.color.to_array()),
            dir: desc.lighting.sun.map_or([0.0, 0.0, -1.0], |s| (-s.towards).to_array()),
        };
        let storage = |label: &str, size: usize| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: size as u64, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let cookies = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cs2 particle light cookies"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let particles = ParticleInputs {
            cull_bits: storage("cs2 particle cull bits", 4 * crate::particle_scene::words(shadows::MAX_LIGHTS)),
            barn_lights: storage("cs2 particle barn lights", crate::particle_scene::BARN_LIGHT * shadows::MAX_LIGHTS),
            cookies: cookies.create_view(&Default::default()),
            fog_sky: groups.fog_sky,
            fog: groups.particle_fog,
            probes: groups.probes,
            ambient: desc.lighting.ambient,
            sun_color: desc.lighting.sun.map_or(Vec3::ZERO, |s| s.color),
        };
        Self {
            gpu: Arc::new(gpu),
            frame: groups.uniform,
            sky: skybox(device, queue, desc.lighting.sky.as_deref(), None),
            sky_target: RefCell::new(None),
            water_view: RefCell::new(None),
            effects: desc.effects,
            spawns: desc.spawns,
            points: desc.points,
            sun,
            light_scales: RefCell::new(vec![Some(1.0); desc.lighting.lights.len()]),
            lights: desc.lighting.lights,
            light_names: desc.lighting.light_names,
            sun_brightness: desc.lighting.sun_brightness,
            sun_scale: std::cell::Cell::new(1.0),
            wind: RefCell::new(desc.lighting.wind.map(wind::Wind::new)),
            model_light,
            dynamic: RefCell::new(Vec::new()),
            curve: None,
            irradiance: groups.irradiance,
            relight: None,
            plain: std::cell::Cell::new(Plain::NORMAL),
            decals,
            particles,
        }
    }

    /// What the map's engine shows for the light summed on a luxel, which its dynamic lights are
    /// added by.
    pub fn set_light_curve(&mut self, queue: &wgpu::Queue, curve: LightCurve) {
        queue.write_buffer(&self.gpu.curve, 0, bytemuck::bytes_of(&curve.constants()));
        // (The white also without dynamic lights: the baked light brightens up to it.)
        queue.write_buffer(&self.gpu.dynamic, 0, bytemuck::bytes_of(&curve.white.extend(0.0).to_array()));
        self.curve = Some(curve);
    }

    /// The baked light (an [`ImageFormat::Rgba16Float`] image) split by its light styles, for
    /// [`Map::set_light_styles`]; not needed where all of it is style 0's. Its [`LightCurve`]
    /// set first.
    pub fn set_styled(&mut self, queue: &wgpu::Queue, styled: &Styled) {
        self.relight = self.curve.as_ref().map(|curve| Arc::new(Relight::new(&self.gpu.device, queue, self.irradiance.clone(), styled, curve)));
    }

    /// The light styles' values from the next frame on: the baked light under them, the sun, the
    /// lights drawn per pixel, the light around and the fogs by style 0's. (The sky stays as it
    /// is, as the engine's does; the fogs' colours, light in the map's air, do not [INFERENCE].)
    pub fn set_light_styles(&self, values: &Values) {
        // Past white from any level, for a value under none.
        const WHITE: f32 = 1e6;
        let Some(curve) = &self.curve else { return };
        let value = values.levels[0];
        let ambient = Vec3::from(self.frame.ambient.map(|row| row[3]));
        let left = luminance(curve.under(ambient, value)) / luminance(ambient).max(1e-6);
        let baked = match value {
            _ if self.relight.is_some() => 1.0,
            v if v < 0.0 => WHITE,
            v if v > 1.0 => v,
            _ => values.around,
        };
        self.plain.set(Plain { baked, ambient: left, fog: values.around });
        if let Some(relight) = &self.relight {
            relight.set(values);
        }
        self.sun_scale.set(values.sun);
        self.light_scales.borrow_mut().iter_mut().flatten().for_each(|s| *s = values.around);
    }

    /// The engine's dynamic lights from the next frame on (the first 32), once the map has its
    /// [`LightCurve`].
    pub fn set_dynamic_lights(&self, lights: &[DynamicLight]) {
        *self.dynamic.borrow_mut() = self.curve.as_ref().map(|curve| dlights::dynamic_rows(lights, curve)).unwrap_or_default();
    }

    /// What puts other materials in while it is drawn, from any thread.
    pub fn replacer(&self) -> Replacer {
        Replacer(Arc::downgrade(&self.gpu))
    }

    /// The sky drawn behind the map from now on: CS2's sky material `material` (none without),
    /// with `cube` (six square sRGB faces: +X, −X, +Y, −Y, +Z, −Z) as its sky in place of its
    /// own when given.
    pub fn set_sky(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, material: Option<&str>, cube: Option<&Image>) {
        let view = cube.filter(|c| c.depth == 6 && c.width == c.height).map(|c| {
            let size = wgpu::Extent3d { width: c.width, height: c.height, depth_or_array_layers: 6 };
            let texture = device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor { label: Some("cs2 map sky cube"), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8UnormSrgb, usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] },
                wgpu::util::TextureDataOrder::LayerMajor,
                &c.data,
            );
            texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::Cube), ..Default::default() })
        });
        self.sky = skybox(device, queue, material, view.as_ref());
    }

    /// The particle effects the map places, for the caller to run.
    pub fn effects(&self) -> &[Effect] {
        &self.effects
    }

    /// Where players start (places and angles).
    pub fn spawns(&self) -> &[(Vec3, Vec3)] {
        &self.spawns
    }

    /// The camera or preview model named `name` (as the map names it, without the `[PR#]` a
    /// prefab's instancing puts before it).
    pub fn point(&self, name: &str) -> Option<&Point> {
        self.points.iter().find(|p| p.name == name)
    }

    /// The frame's shadows, lights and post-processing constants the map fills.
    pub fn shadows(&self) -> Arc<Shadows> {
        Arc::clone(&self.gpu.shadows)
    }

    /// The light a CS2 model placed in the map is drawn in (`models::Light`).
    pub fn model_light(&self) -> crate::models::Light {
        let scale = self.sun_scale.get();
        crate::models::Light { sun: self.model_light.sun.map(|c| c * scale), ..self.model_light }
    }

    /// Its named lights' light from the next frame (the entity inputs `Disable` and
    /// `SetBrightness`): `scale` takes a light's name and `brightness` (stops) and gives the
    /// share of its own light it gives (`None`: off); unnamed lights stay as they are.
    pub fn set_lights(&self, scale: &dyn Fn(&str, f32) -> Option<f32>) {
        let mut scales = self.light_scales.borrow_mut();
        for (k, (name, brightness)) in self.light_names.iter().enumerate().filter(|(_, (n, _))| !n.is_empty()) {
            if let Some(s) = scales.get_mut(k) {
                *s = scale(name, *brightness);
            }
        }
    }

    /// The sun's `brightness` from the next frame (`light_environment`'s `SetLightBrightness`;
    /// `None`: the map's own).
    pub fn set_sun_brightness(&self, brightness: Option<f32>) {
        self.sun_scale.set(brightness.map_or(1.0, |b| b / self.sun_brightness.max(1e-6)));
    }

    /// Loads CS2's decal groups and their materials (from `vpk`) for [`Map::place_decal`].
    pub fn load_decals(&self, queue: &wgpu::Queue, vpk: &Vpk) {
        self.decals.load(&mut Uploader::new(&self.gpu.device, queue, vpk));
    }

    /// A decal of `impact`'s group placed where it says (CS2's client's placement); false
    /// without that group loaded ([`Map::load_decals`]).
    pub fn place_decal(&self, impact: &Impact) -> bool {
        self.decals.place(impact)
    }

    /// The materials particles throw onto the map from the next frame on (till the next call):
    /// a material is read from `vpk` at its first use.
    pub fn project(&self, queue: &wgpu::Queue, vpk: &Vpk, list: &[Projected]) {
        self.decals.project(list, &mut || Uploader::new(&self.gpu.device, queue, vpk));
    }

    /// Every decal placed gone.
    pub fn clear_decals(&self) {
        self.decals.clear();
    }

    /// The map seen by `camera`, its moving instances where `placed` puts them (the others of
    /// them hidden), the draws whose material changes ([`DrawCall::turns`]) with those of
    /// `shown` (indices into the materials described).
    pub fn draw(&self, camera: &Camera, placed: &[Placed], shown: Vec<usize>) -> Draws {
        let mut opacity: Vec<f32> = self.gpu.rows.iter().map(|(_, moving)| if *moving { 0.0 } else { 1.0 }).collect();
        let mut moved = Vec::new();
        for p in placed {
            let Some((row, _)) = self.gpu.rows.get(p.instance as usize) else { continue };
            let o = p.opacity.clamp(0.0, 1.0);
            opacity[p.instance as usize] = o;
            let rows = p.transform.transpose().to_cols_array_2d();
            moved.push((p.instance, InstanceRow { rows: [rows[0], rows[1], rows[2]], tint: [row.tint[0], row.tint[1], row.tint[2], row.tint[3] * o], env: row.env, scroll: p.scroll, lift: p.lift }));
        }
        let alternate = placed.iter().filter(|p| p.alternate).map(|p| p.instance).collect();
        // The water mirrored in: of the water planes drawn, the nearest within reach that the
        // eye is above (each where its instance is this frame).
        let row_of = |i: u32| moved.iter().rev().find(|(m, _)| *m == i).map(|(_, r)| *r).or_else(|| self.gpu.rows.get(i as usize).map(|(r, _)| *r));
        let water = self
            .gpu
            .mirror
            .planes
            .iter()
            .filter(|w| opacity.get(w.instance as usize).is_some_and(|o| *o > 0.0))
            .filter_map(|w| {
                let r = row_of(w.instance)?;
                let at = Vec3::new(r.rows[0][3], r.rows[1][3], r.rows[2][3]);
                let z = w.z + at.z;
                let off = (camera.eye.truncate() - (w.centre + at.truncate())).length() - w.radius;
                (camera.eye.z > z && off < REFLECTION_REACH).then_some(z)
            })
            .min_by(|a, b| (camera.eye.z - a).total_cmp(&(camera.eye.z - b)));
        let eye = |e: Vec3| [e.x, e.y, e.z, camera.time as f32];
        let (width, height) = (camera.size.0.max(1) as f32, camera.size.1.max(1) as f32);
        // The view's axes: from the eye through the screen's middle, and up it.
        let to_world = camera.view_proj.inverse();
        let at = |x: f32, y: f32, z: f32| to_world.project_point3(Vec3::new(x, y, z));
        let forward = (at(0.0, 0.0, 1.0) - at(0.0, 0.0, 0.0)).normalize_or_zero();
        let up = at(0.0, 1.0, 0.0) - at(0.0, 0.0, 0.0);
        let up = (up - forward * up.dot(forward)).normalize_or_zero();
        let wind = self.wind.borrow_mut().as_mut().map_or(WIND, |w| w.at(camera.time as f32));
        // (Their white, then two rows a light.)
        let dynamic = self.dynamic.borrow().clone();
        let view = [VIEW[0], VIEW[1], (dynamic.len() / 2) as f32, VIEW[3]];
        let [u, v, volumes, _] = self.frame.counts;
        let plain = self.plain.get();
        let counts = [u, v, volumes, plain.baked];
        let ambient = self.frame.ambient.map(|row| row.map(|c| c * plain.ambient));
        // (The sky mirrored in water by its own brightness.)
        let fog = fog_under(self.frame.fog, plain.fog);
        let fog = [fog[0], fog[1], fog[2], [fog[3][0], fog[3][1], self.frame.fog[3][0], fog[3][3]]];
        let gradient_fog = gradient_fog_under(self.frame.gradient_fog, plain.fog);
        let frame = FrameUniform {
            view_proj: camera.view_proj.to_cols_array_2d(),
            eye: eye(camera.eye),
            mirror: [water.unwrap_or(0.0), 0.0, if water.is_some() { 1.0 } else { 0.0 }, 0.0],
            screen: [1.0 / width, 1.0 / height, 0.0, 0.0],
            to_world: to_world.to_cols_array_2d(),
            forward: forward.extend(0.0).to_array(),
            up: up.extend(0.0).to_array(),
            cables: [cable_pixel_radius(camera), 0.0, 0.0, 0.0],
            counts,
            ambient,
            fog,
            gradient_fog,
            view,
            wind,
            sun_color: self.frame.sun_color.map(|c| c * self.sun_scale.get()),
            ..self.frame
        };
        let mirrored_view = water.map(|h| (camera.view_proj * Mat4::from_cols(Vec4::X, Vec4::Y, -Vec4::Z, Vec4::new(0.0, 0.0, 2.0 * h, 1.0)), Vec3::new(camera.eye.x, camera.eye.y, 2.0 * h - camera.eye.z), h));
        let mirrored = mirrored_view.map(|(view_proj, e, h)| FrameUniform {
            view_proj: view_proj.to_cols_array_2d(),
            eye: eye(e),
            mirror: [h, 1.0, 0.0, 0.0],
            screen: [1.0 / REFLECTION.0 as f32, 1.0 / REFLECTION.1 as f32, 0.0, 0.0],
            counts,
            ambient,
            fog,
            gradient_fog,
            view,
            wind,
            sun_color: self.frame.sun_color.map(|c| c * self.sun_scale.get()),
            ..self.frame
        });
        let sky = self.sky.as_ref().map(|sky| {
            let mut kept = self.sky_target.borrow_mut();
            let target = match kept.as_ref().filter(|t| t.size == camera.size) {
                Some(t) => Arc::clone(t),
                None => {
                    let t = Arc::new(SkyTarget::new(&self.gpu.device, &self.gpu.sky_layout, camera.size));
                    *kept = Some(Arc::clone(&t));
                    t
                }
            };
            let main = (camera.view_proj, camera.eye);
            (Arc::clone(sky), sky.frame([main, mirrored_view.map_or(main, |(v, e, _)| (v, e))]), target)
        });
        let cascades = self.sun.map_or_else(Cascades::off, |towards| Cascades::new(camera.view_proj, camera.eye, towards));
        let (lights, tiles, tile_draws, barn) = self.frame_lights(camera);
        if !tiles.is_empty() {
            self.gpu.shadows.make_atlas(&self.gpu.device);
        }
        let water = self.gpu.has_water.then(|| {
            let refraction = self.gpu.shadows.refraction(&self.gpu.device, camera.size);
            let mut kept = self.water_view.borrow_mut();
            match kept.as_ref().filter(|v| Arc::ptr_eq(&v.refraction, &refraction)) {
                Some(v) => Arc::clone(v),
                None => {
                    let v = Arc::new(WaterView::new(&self.gpu.device, &self.gpu.water_layout, refraction));
                    *kept = Some(Arc::clone(&v));
                    v
                }
            }
        });
        let seen = self.seen(camera.view_proj, mirrored_view.map(|(view_proj, ..)| view_proj), &cascades);
        let cull = crate::particle_scene::cull_bits(lights.len());
        let p = &self.particles;
        // The view's near and far planes, along its middle ray.
        let to_world = camera.view_proj.inverse();
        let (near, far) = ((to_world.project_point3(Vec3::ZERO) - camera.eye).length(), (to_world.project_point3(Vec3::Z) - camera.eye).length());
        let particle_fog = crate::particle_scene::ViewFog { gradient: p.fog.gradient.map(|f| gradient_fog_under(f, plain.fog)), cube: p.fog.cube.map(|f| fog_under(f, plain.fog)) };
        let particles = Arc::new(crate::particle_scene::ParticleScene {
            csgo: crate::particle_scene::csgo_constants(near, far, particle_fog),
            lighting: crate::particle_scene::lighting_constants(p.ambient.map(|row| row.map(|c| c * plain.ambient)), p.sun_color * self.sun_scale.get(), lights.len()),
            cull_bits: p.cull_bits.clone(),
            barn_lights: p.barn_lights.clone(),
            shadow_depth: self.gpu.shadows.atlas(),
            cookies: p.cookies.clone(),
            fog_cube: p.fog_sky.clone(),
            probes: p.probes.clone(),
        });
        let particle_upload = ParticleUpload { cull_bits: p.cull_bits.clone(), barn_lights: p.barn_lights.clone(), cull, barn };
        let data = Arc::new(FrameData { gpu: Arc::clone(&self.gpu), frame, mirrored, cascades, sky, moved, opacity, shown, alternate, lights, tiles, tile_draws, water, seen, particle_upload, dynamic, relight: self.relight.clone() });
        self.decals.frame(camera);
        Draws {
            opaque: Arc::new(MapDraw { data: Arc::clone(&data), layer: Layer::Opaque }),
            blended: Arc::new(MapDraw { data: Arc::clone(&data), layer: Layer::Blended }),
            water: Arc::new(MapDraw { data, layer: Layer::Water }),
            decals: Arc::new(decals::DecalDraw { gpu: Arc::clone(&self.gpu), decals: Arc::clone(&self.decals) }),
            particles,
        }
    }

    /// Per draw, the views of the frame whose frustum it is in ([`FrameData::seen`]): the
    /// view `view`, the water's mirrored view `mirrored`, the sun's `cascades`; as scenesystem
    /// culls each view's objects by their boxes ([`Frustum::holds`]). The moving instances' and
    /// the 3D skybox's draws are in all (their boxes are not where they are drawn).
    fn seen(&self, view: Mat4, mirrored: Option<Mat4>, cascades: &Cascades) -> Vec<u8> {
        let view = Frustum::new(view);
        let mirrored = mirrored.map(Frustum::new);
        let lit = cascades.params[3] > 0.0;
        let cascades: [Frustum; shadows::LAYERS] = std::array::from_fn(|k| Frustum::new(Mat4::from_cols_array_2d(&cascades.view_proj[k])));
        self.gpu
            .draws
            .iter()
            .zip(&self.gpu.draw_boxes)
            .map(|(d, b)| {
                let i = d.instance as usize;
                if self.gpu.rows.get(i).is_some_and(|(_, moving)| *moving) || self.gpu.skybox.get(i).copied().unwrap_or(false) {
                    return u8::MAX;
                }
                let mut seen = if view.holds(*b) { SEEN_VIEW } else { 0 };
                if mirrored.as_ref().is_some_and(|m| m.holds(*b)) {
                    seen |= SEEN_MIRROR;
                }
                if lit {
                    for (k, c) in cascades.iter().enumerate() {
                        if c.holds(*b) {
                            seen |= SEEN_CASCADE << k;
                        }
                    }
                }
                seen
            })
            .collect()
    }

    /// The lights lighting what `camera` sees, as CS2's light binner takes them each view: each
    /// faded by the screen it covers (its box's diagonal over the distance to its middle, times
    /// the projection's scale; all of it within its box) between its fade sizes; those
    /// shadowing given a square of the atlas sized by that screen as scenesystem sizes it
    /// (sub_1801A1030: from 64 to its base, `lb_dynamic_shadow_resolution_base` 2048 at the
    /// highest preset or, with `lb_dynamic_shadow_resolution_base_cmp_shadowmapsize`, its own
    /// `shadowmapsize` times `lb_barnlight_shadowmap_scale` 1 where smaller, in steps of
    /// `lb_dynamic_shadow_resolution_quantization` 64), their shadow faded between their shadow
    /// fade sizes; and per square the draws in its light's box.
    fn frame_lights(&self, camera: &Camera) -> (Vec<LightRow>, Vec<Tile>, Vec<Vec<u32>>, Vec<u8>) {
        const BASE: f32 = 2048.0;
        const BARN_SCALE: f32 = 1.0;
        const STEP: u32 = 64;
        let scale = camera.view_proj.row(1).truncate().length();
        let fade = |[start, end]: [f32; 2], size: f32| 1.0 - ((start - size) / (start - end).max(1e-4)).clamp(0.0, 1.0);
        let mut rows = Vec::new();
        let mut lit: Vec<&Light> = Vec::new();
        let mut wanted: Vec<(usize, u32, f32)> = Vec::new();
        let view = Frustum::new(camera.view_proj);
        let scales = self.light_scales.borrow();
        let switched = self.lights.iter().enumerate().filter_map(|(k, l)| match scales.get(k).copied().flatten() {
            Some(s) if (s - 1.0).abs() < f32::EPSILON => Some(std::borrow::Cow::Borrowed(l)),
            Some(s) => Some(std::borrow::Cow::Owned(Light { color: l.color * s, ..*l })),
            None => None,
        });
        let switched: Vec<std::borrow::Cow<Light>> = switched.collect();
        for l in switched.iter().map(|l| l.as_ref()).filter(|l| view.holds(l.extent)) {
            let [lo, hi] = l.extent;
            let diagonal = (hi - lo).length();
            let distance = ((lo + hi) * 0.5 - camera.eye).length();
            let size = if diagonal >= distance { 1.0 } else { (diagonal * scale / distance).clamp(0.0, 1.0) };
            let shown = fade(l.fade_sizes, size);
            if shown <= 0.0 || rows.len() >= shadows::MAX_LIGHTS {
                continue;
            }
            let strength = fade(l.shadow_fade_sizes, size);
            if l.casts_shadows && strength > 0.0 {
                let base = l.shadow_map_size.map_or(BASE, |s| (s * BARN_SCALE).min(BASE));
                let side = ((size * (base - STEP as f32) + STEP as f32) as u32 / STEP * STEP).max(STEP);
                wanted.push((rows.len(), side, strength));
            }
            rows.push(light_row(l, shown, [0.0; 4], 0.0));
            lit.push(l);
        }
        // The squares packed in rows of the atlas, the largest first.
        wanted.sort_by_key(|&(_, side, _)| std::cmp::Reverse(side));
        let (mut x, mut y, mut shelf) = (0, 0, 0);
        let mut tiles = Vec::new();
        let mut tile_draws = Vec::new();
        for (row, side, strength) in wanted.into_iter().take(shadows::MAX_SHADOWED) {
            if x + side > shadows::ATLAS {
                (x, y, shelf) = (0, y + shelf, 0);
            }
            if y + side > shadows::ATLAS {
                break;
            }
            let Some(light) = rows.get_mut(row) else { continue };
            let to_light = Mat4::from_cols_array_2d(&light.to_light).transpose();
            let tile = Tile { to_light, square: [x, y, side] };
            light.shadow_rect = tile.rect();
            light.shadow = [strength, 0.0, 0.0, 0.0];
            let reach = box_of_light(to_light);
            // In cast order ([`Gpu::cast_order`]), its runs drawn as one.
            let near = |i: &u32| self.gpu.draw_boxes.get(*i as usize).is_some_and(|b| overlap(*b, reach));
            tile_draws.push(self.gpu.cast_order.iter().copied().filter(near).collect());
            tiles.push(tile);
            x += side;
            shelf = shelf.max(side);
        }
        // The lights as CS2's world particles read them (`g_BarnLights`).
        let barn = rows.iter().zip(&lit).flat_map(|(row, l)| crate::particle_scene::barn_light(row, l.axis, l.line_axis, l.line)).collect();
        (rows, tiles, tile_draws, barn)
    }
}

/// A view's planes from its clip space (x and y within ±w, z within 0..w), each `n·p + d` at
/// least 0 inside it.
struct Frustum([Vec4; 6]);

impl Frustum {
    fn new(view_proj: Mat4) -> Frustum {
        let (x, y, z, w) = (view_proj.row(0), view_proj.row(1), view_proj.row(2), view_proj.row(3));
        Frustum([w + x, w - x, w + y, w - y, z, w - z])
    }

    /// Whether world box `[lo, hi]` is at least partly in it: as scenesystem tests a view's
    /// boxes (sub_18003C5A0's box tree, sub_18003D380's fragments), not wholly behind any
    /// plane, its corner farthest along each plane's normal tried.
    fn holds(&self, [lo, hi]: [Vec3; 2]) -> bool {
        self.0.iter().all(|p| {
            let n = p.truncate();
            n.dot(Vec3::select(n.cmpge(Vec3::ZERO), hi, lo)) + p.w >= 0.0
        })
    }
}

/// The world box about a light's box (`to_light` from the world).
fn box_of_light(to_light: Mat4) -> [Vec3; 2] {
    let back = to_light.inverse();
    (0..8)
        .map(|k| back.project_point3(Vec3::new(if k & 1 == 0 { -1.0 } else { 1.0 }, if k & 2 == 0 { -1.0 } else { 1.0 }, if k & 4 == 0 { 0.0 } else { 1.0 })))
        .fold([Vec3::INFINITY, Vec3::NEG_INFINITY], |[lo, hi], c| [lo.min(c), hi.max(c)])
}

fn overlap([a0, a1]: [Vec3; 2], [b0, b1]: [Vec3; 2]) -> bool {
    a0.cmple(b1).all() && b0.cmple(a1).all()
}

/// Draw `d`'s world box (mins, maxs) in the place `transform` puts it.
fn draw_box(d: &DrawCall, vertices: &[Vertex], indices: &[u32], transform: Mat4) -> [Vec3; 2] {
    let start = d.first_index as usize;
    let end = (start + d.count as usize).min(indices.len());
    indices
        .get(start..end)
        .unwrap_or_default()
        .iter()
        .filter_map(|&i| vertices.get((i as i64 + i64::from(d.base_vertex)) as usize))
        .map(|v| transform.transform_point3(Vec3::from(v.position)))
        .fold([Vec3::INFINITY, Vec3::NEG_INFINITY], |[lo, hi], p| [lo.min(p), hi.max(p)])
}

/// The pipeline drawing the map's opaque surfaces into a cascade of the sun's shadow maps.
fn caster_pipeline(device: &wgpu::Device, shadows: &Shadows) -> wgpu::RenderPipeline {
    const VERTEX: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];
    const INSTANCE: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![6 => Float32x4, 7 => Float32x4, 8 => Float32x4];
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 map shadow"), source: wgpu::ShaderSource::Wgsl(shader!("map/map_shadow.wgsl").into()) });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 map shadow"), bind_group_layouts: &[Some(&shadows.caster_layout)], immediate_size: 0 });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("cs2 map shadow"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_shadow"),
            compilation_options: Default::default(),
            buffers: &[
                Some(wgpu::VertexBufferLayout { array_stride: size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &VERTEX }),
                Some(wgpu::VertexBufferLayout { array_stride: size_of::<InstanceRow>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &INSTANCE }),
            ],
        },
        fragment: None,
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(shadows::caster_depth()),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// CS2's sky material `material` drawn (`None` without one, or one that cannot be), its sky
/// cube `cube` when given.
fn skybox(device: &wgpu::Device, queue: &wgpu::Queue, material: Option<&str>, cube: Option<&wgpu::TextureView>) -> Option<Arc<Skybox>> {
    let mut cs2 = sky::Cs2::open(device)?;
    Skybox::new(device, queue, &mut cs2, material?, cube).map(Arc::new)
}

/// The level water surfaces facing up of the draws of water materials: their vertices grouped
/// by instance and height, a draw's triangles all at one height.
fn water_planes(materials: &[Material], draws: &[DrawCall], vertices: &[Vertex], indices: &[u32]) -> Vec<WaterPlane> {
    let mut groups: Vec<(u32, f32, Vec<Vec2>)> = Vec::new();
    for d in draws.iter().filter(|d| materials.get(d.material).is_some_and(|m| m.kind == Kind::Water)) {
        let Some(corners) = indices.get(d.first_index as usize..(d.first_index + d.count) as usize) else { continue };
        let points: Vec<Vec3> = corners.iter().filter_map(|&i| vertices.get((i as i64 + i64::from(d.base_vertex)) as usize)).map(|v| Vec3::from(v.position)).collect();
        let Some(z) = points.first().map(|p| p.z) else { continue };
        if points.iter().any(|p| (p.z - z).abs() > 0.5) {
            continue;
        }
        match groups.iter_mut().find(|(i, h, _)| *i == d.instance && (h - z).abs() < 0.5) {
            Some((.., all)) => all.extend(points.iter().map(|p| p.truncate())),
            None => groups.push((d.instance, z, points.iter().map(|p| p.truncate()).collect())),
        }
    }
    groups
        .into_iter()
        .map(|(instance, z, points)| {
            let centre = points.iter().copied().sum::<Vec2>() / points.len().max(1) as f32;
            let radius = points.iter().map(|p| p.distance(centre)).fold(0.0, f32::max);
            WaterPlane { instance, z, centre, radius }
        })
        .collect()
}
