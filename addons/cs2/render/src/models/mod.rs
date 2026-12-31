//! CS2 meshes on the GPU: a pipeline per CS2 model shader (csgo_weapon `weapon.wgsl`,
//! csgo_character `character.wgsl`, over the shared `model_core.wgsl`) compatible with the
//! engine's frame pass, models uploaded once (all their vertex / index buffers in one buffer
//! each, a bind group per draw's material: colour, normal, metalness / roughness and occlusion
//! textures with its parameters, a uniform with the frame's skinning matrices), CS2's environment
//! cubemap for reflections, and the per-frame draw handed to the caller as a [`Draw`]; the skins
//! CS2 generates for them ([`composite`], run by its own compiled shaders in [`Compositor`]).

pub mod composite;
pub mod compositor;
mod glow;
mod tint;

pub use glow::{GlowDraw, MAX_GLOWING};
pub use tint::{MAX_TINTED, TintDraw, TintKind, TintLook};

use std::sync::{Arc, Mutex};

use bytemuck::{Pod, Zeroable};
use cs2_assets::cloth::Cloth;
use cs2_assets::constraint::Constraint;
use cs2_assets::mesh::{Attachment, Bone, StickerSlot};
use cs2_assets::{Material, Model, Vpk, read_resource};
use glam::{Mat4, Quat, Vec3};
use wgpu::util::DeviceExt;

use self::composite::{Bag, Prop, Tex};
use self::compositor::Compositor;
use crate::shadows::{self, Shadows};
use crate::vfx::textures::Textures;
use crate::{Draw, in_view};

/// A box something hung from a model stays out of (a charm): its frame in the world and half
/// its size.
#[derive(Debug, Clone, Copy)]
pub struct Collider {
    pub frame: Mat4,
    pub half_size: Vec3,
}

/// A pipeline per program ([`WEAPON`], [`CHARACTER`], [`CUT`]).
type Programs = [wgpu::RenderPipeline; 3];

/// Skinning matrices per model (`model_core.wgsl`'s `bones`).
const MAX_BONES: usize = 128;
/// The environment cubemap's reflections, per unit of the engine's light (ambient plus shade
/// over 255) at the view model.
const ENV_STRENGTH: f32 = 0.6;
/// `weapon.wgsl`'s sticker slots.
const STICKER_SLOTS: usize = 5;
/// Textures per sticker slot: colour, normal and roughness, effect mask, holographic spectrum,
/// glitter normals.
const SLOT_TEXTURES: u32 = 5;
/// The first slot's first texture binding (after the uniform, two samplers, the gun's sticker
/// inputs and the scratches).
const FIRST_SLOT_BINDING: u32 = 5;
/// Textures `fs_main` samples: the material's four (and csgo_character's skin mask, diffuse
/// falloff, anisotropic gloss, iris and eyeball mask), the environment cube, CS2's BRDF lookup, rain ripples and
/// frost, the gun's sticker inputs and scratches, and every sticker slot's.
pub const FRAGMENT_TEXTURES: u32 = 4 + 5 + 4 + (FIRST_SLOT_BINDING - 3) + STICKER_SLOTS as u32 * SLOT_TEXTURES;

/// What every model's shading shares: the environment to reflect (a cube), CS2's BRDF lookup
/// (`textures/dev/brdf_lut`'s layer 1, as csgo_weapon reads it), its rain ripples and frost
/// textures (`materials/dev`).
pub struct Shared<'a> {
    pub env: &'a wgpu::TextureView,
    pub brdf_lut: &'a wgpu::TextureView,
    pub rain: &'a wgpu::TextureView,
    pub frost: &'a wgpu::TextureView,
    /// The sun's shadow maps the models cast into and read.
    pub shadows: &'a Arc<Shadows>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    normal: [f32; 3],
    tangent: [f32; 4],
    uv: [f32; 2],
    bones: [u16; 4],
    weights: [f32; 4],
    uv2: [f32; 2],
}

/// What the depth-only passes (the sun's shadow casters, the view model's depth prepass) read of
/// a [`Vertex`]: its position, bones and weights, where it holds them.
const POSED: [wgpu::VertexAttribute; 3] = [
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: std::mem::offset_of!(Vertex, pos) as u64, shader_location: 0 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint16x4, offset: std::mem::offset_of!(Vertex, bones) as u64, shader_location: 4 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: std::mem::offset_of!(Vertex, weights) as u64, shader_location: 5 },
];

/// The uniform's head (`model_core.wgsl`'s `Frame`); the skinning matrices follow it.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FrameUniform {
    view_proj: [[f32; 4]; 4],
    model: [[f32; 4]; 4],
    light_dir: [f32; 4],
    light_color: [f32; 4],
    params: [f32; 4],
    eye: [f32; 4],
    rain: [f32; 4],
    frost: [f32; 4],
    heat: [f32; 4],
    around: [[f32; 4]; 6],
    eyes: [[f32; 4]; 8],
}

const UNIFORM_SIZE: usize = std::mem::size_of::<FrameUniform>() + MAX_BONES * std::mem::size_of::<[[f32; 4]; 4]>();

/// `weapon.wgsl`'s `Material`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    metal: [f32; 4],
    tint: [f32; 4],
    pearl: [f32; 4],
    iridescence: [f32; 4],
    glow: [f32; 4],
    detail: Detail,
    /// 1 in the first: its glow goes by [`Shown::light`].
    shown: [f32; 4],
}

/// csgo_weapon's detail texture as a material has it: `g_fDetailBlendFactor` (0: none),
/// `g_bMaskDetailTextureByTintMask`, `g_nDetailBlendMode`; `g_vDetailTexCoordXform`;
/// `g_vDetailTexCoordOffset`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Detail {
    blend: [f32; 4],
    xform: [f32; 4],
    offset: [f32; 4],
}

/// `character.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CharacterUniform {
    tint: [f32; 4],
    surface: [f32; 4],
    sheen: [f32; 4],
    skin: [f32; 4],
    aniso: [f32; 4],
    hair: [f32; 4],
    eye: [f32; 4],
    eye_color: [f32; 4],
    contrast: [f32; 4],
    modes: [u32; 4],
}

/// `character.wgsl`'s mode of a draw whose cloth folds into itself ([`cs2_assets::mesh::Draw::folds`]).
const FOLDS: u32 = 2048;

/// The CS2 model shaders drawn, each its own pipeline (`Pipeline::programs`); csgo_weapon with
/// its S_ALPHA_TEST apart, as what may leave a pixel out costs every pixel its early depth
/// test (the knives' StatTrak digits alone: their cut-out quads take no part in the depth
/// prepasses and the shadows).
const WEAPON: usize = 0;
const CHARACTER: usize = 1;
const CUT: usize = 2;

/// CS2's weather on a model, as csgo_weapon takes it: its exposure to the sky's rain
/// (`g_flRainExposureToSkyWetness`, 0–1), its rain timer (`g_flRainExposureLocalTimer`,
/// seconds), the rain's strength; its frost (`g_vFrostState`: the frost now, the most it had,
/// the water melted from it, how wet the frost looks) and its barrel's heat
/// (`g_vFrostHeatPosOsAndAmount`: where in model space, how hot).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Weather {
    pub rain_exposure: f32,
    pub rain_timer: f32,
    pub rain_strength: f32,
    pub frost: [f32; 4],
    pub heat: [f32; 4],
}

/// `weapon.wgsl`'s `StickerSlot`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct StickerSlotUniform {
    place: [f32; 4],
    wear: [f32; 4],
    tint: [f32; 4],
    boost: [f32; 4],
    flags: [u32; 4],
}

/// The sticker shader's `…Sticker0` switches, as `weapon.wgsl`'s `STICKER_*` bits.
const STICKER_FLAGS: [(&str, u32); 9] = [
    ("g_bHolographicSticker0", 1),
    ("g_bGlitterSticker0", 2),
    ("g_bPaperBackingSticker0", 4),
    ("g_bMetallicSticker0", 8),
    ("g_bAutomaticPBRColorFittingSticker0", 16),
    ("g_bLegacyTintMultiplySticker0", 32),
    ("g_bClampSpectrumVSticker0", 64),
    ("g_bSelfIllumSticker0", 128),
    ("g_bPreserveRoughnessSticker0", 256),
];

/// A sticker's constants as its shader (`csgo_weapon_sticker`) gives them: the material's
/// parameters through the shader's own dynamic expressions (`g_flTintSaturateSticker0` is one
/// minus the parameter, `g_vColorTintSticker0` the parameter taken to linear), its defaults
/// where the material has none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StickerConstants {
    tint: [f32; 3],
    saturate: f32,
    /// `g_flColorBoostSticker0`, `g_flSfxColorBoostSticker0`, `g_flGlitterScaleSticker0`.
    boost: [f32; 3],
    wear_scratches: f32,
    wear_bias: [f32; 2],
    flags: u32,
}

impl StickerConstants {
    /// From the shader's variables by name.
    pub fn new(variable: impl Fn(&str) -> Option<[f32; 4]>) -> Self {
        let v = |name: &str| variable(name).unwrap_or_default();
        let flags = STICKER_FLAGS.iter().filter(|(name, _)| v(name)[0] != 0.0).fold(0, |acc, (_, bit)| acc | bit);
        let (tint, bias) = (v("g_vColorTintSticker0"), v("g_vWearBiasSticker0"));
        Self {
            tint: [tint[0], tint[1], tint[2]],
            saturate: v("g_flTintSaturateSticker0")[0],
            boost: [v("g_flColorBoostSticker0")[0], v("g_flSfxColorBoostSticker0")[0], v("g_flGlitterScaleSticker0")[0]],
            wear_scratches: v("g_fWearScratchesSticker0")[0],
            wear_bias: [bias[0], bias[1]],
            flags,
        }
    }
}

/// Where a sticker goes: how far it is moved from its slot's place, on the gun's second UV
/// set, how far it is turned (degrees), and how scraped it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StickerPose {
    pub moved: [f32; 2],
    pub turned: f32,
    pub wear: f32,
}

/// A sticker to put on a gun: its slot, where it goes there, its material and the constants its
/// shader gives it.
pub struct StickerDraw {
    pub slot: usize,
    pub pose: StickerPose,
    pub material: Material,
    pub constants: StickerConstants,
}

/// A sticker in its slot on the gun (the model's sticker markup for the mesh drawn).
struct PlacedSticker<'a> {
    sticker: &'a StickerDraw,
    slot: &'a StickerSlot,
}

/// The stickers on a model: what its draws bind, and the parameters in it, each slot's as last
/// made with the slot's markup, to move the sticker by ([`GpuModel::move_stickers`]).
#[derive(Debug)]
struct Stickers {
    group: wgpu::BindGroup,
    params: wgpu::Buffer,
    slots: Vec<(usize, StickerSlot, StickerSlotUniform)>,
}

/// What loading needs: the device, CS2's archives, the texture cache and the compositor.
pub struct Loader<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub vpk: &'a Vpk,
    pub textures: &'a mut Textures,
    pub compositor: &'a mut Compositor,
}

/// What a material (as loaded) draws as instead: a skin's output material, `None` to draw it as
/// it is.
pub type Replace<'a> = dyn FnMut(&mut Loader, &Material) -> Option<Bag> + 'a;

pub struct Pipeline {
    /// Each CS2 model shader's pipeline.
    programs: Programs,
    /// The same writing depth alone, where it is past what is there ([`Pipeline::legs`]).
    depth_after: Programs,
    /// A faded model's ([`Pipeline::faded`]): its depth alone where it is nearest, then its
    /// colour blended over what is behind it there.
    faded: [Programs; 2],
    /// The CS2 shaders a material's constants are read from.
    shaders: Mutex<crate::vfx::Library>,
    frame_layout: wgpu::BindGroupLayout,
    material_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    env_group: wgpu::BindGroup,
    /// What makes an environment group (the view model's binds its SSAO target).
    env: EnvParts,
    /// The view model's environment group by target size.
    view_env: Mutex<Option<((u32, u32), wgpu::BindGroup)>>,
    device: wgpu::Device,
    /// CS2's view model SSAO and the view model's depth prepass.
    ssao: Arc<crate::ssao::Ssao>,
    prepass: wgpu::RenderPipeline,
    /// The frame's depth prepass (CS2's "Depth Prepass") of the models but the view model.
    scene_prepass: wgpu::RenderPipeline,
    sticker_layout: wgpu::BindGroupLayout,
    point_sampler: wgpu::Sampler,
    clamp_v_sampler: wgpu::Sampler,
    /// The sun's shadow maps, and the pipeline drawing a model into a cascade of them.
    shadows: Arc<Shadows>,
    caster: wgpu::RenderPipeline,
    /// The glows around models ([`Pipeline::glow`]).
    glow: Arc<glow::Glow>,
    /// Models in one colour over their own drawing ([`Pipeline::tint`]).
    tint: Arc<tint::Tint>,
}

fn texture_entry(binding: u32, dimension: wgpu::TextureViewDimension) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: dimension, multisampled: false },
        count: None,
    }
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }
}

impl Pipeline {
    /// The pipeline for the engine's frame targets, with what every model shares.
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat, depth_format: wgpu::TextureFormat, samples: u32, shared: &Shared) -> Self {
        let modules = [("cs2 weapon", shader!("models/weapon.wgsl")), ("cs2 character", shader!("models/character.wgsl"))]
            .map(|(label, program)| device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(format!("{}{}{}", shader!("models/model_core.wgsl"), program, crate::shadows::receiver(4)).into()) }));
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 frame"), entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT)] });
        let d2 = wgpu::TextureViewDimension::D2;
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 material"),
            entries: &[
                texture_entry(0, d2),
                texture_entry(1, d2),
                texture_entry(2, d2),
                texture_entry(3, d2),
                wgpu::BindGroupLayoutEntry { binding: 4, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                uniform_entry(5, wgpu::ShaderStages::FRAGMENT),
                texture_entry(6, d2),
                texture_entry(7, d2),
                texture_entry(8, d2),
                texture_entry(9, d2),
                texture_entry(10, d2),
            ],
        });
        let env_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 environment"),
            entries: &[
                texture_entry(0, wgpu::TextureViewDimension::Cube),
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                texture_entry(2, d2),
                texture_entry(3, d2),
                texture_entry(4, d2),
                wgpu::BindGroupLayoutEntry { binding: 5, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                texture_entry(6, d2),
            ],
        });
        let mut sticker_entries = vec![
            uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
            wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
        ];
        sticker_entries.extend((3..FIRST_SLOT_BINDING + STICKER_SLOTS as u32 * SLOT_TEXTURES).map(|b| texture_entry(b, d2)));
        let sticker_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 stickers"), entries: &sticker_entries });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cs2 model"),
            bind_group_layouts: &[Some(&frame_layout), Some(&material_layout), Some(&env_layout), Some(&sticker_layout), Some(&shared.shadows.layout)],
            immediate_size: 0,
        });
        let program = |p: usize, write_mask: wgpu::ColorWrites, depth_compare: wgpu::CompareFunction, blend: Option<wgpu::BlendState>, depth_write: bool| {
            let shader = if p == CHARACTER { &modules[1] } else { &modules[0] };
            let constants: &[(&str, f64)] = if p == CUT { &[("alpha_test", 1.0)] } else { &[] };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cs2 model"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32x2, 4 => Uint16x4, 5 => Float32x4, 6 => Float32x2],
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions { constants, ..Default::default() },
                    targets: &[Some(wgpu::ColorTargetState { format: color_format, blend, write_mask })],
                }),
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(depth_compare),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                multiview_mask: None,
                cache: None,
            })
        };
        let programs = [WEAPON, CHARACTER, CUT].map(|p| program(p, wgpu::ColorWrites::ALL, wgpu::CompareFunction::LessEqual, None, true));
        // The legs' depth after they are drawn over the world: no colour, past what is there.
        // (The legs have nothing cut out.)
        let [weapon, character] = [WEAPON, CHARACTER].map(|p| program(p, wgpu::ColorWrites::empty(), wgpu::CompareFunction::Greater, None, true));
        let depth_after = [weapon.clone(), character, weapon];
        let faded = [
            [WEAPON, CHARACTER, CUT].map(|p| program(p, wgpu::ColorWrites::empty(), wgpu::CompareFunction::LessEqual, None, true)),
            [WEAPON, CHARACTER, CUT].map(|p| program(p, wgpu::ColorWrites::ALL, wgpu::CompareFunction::LessEqual, Some(wgpu::BlendState::ALPHA_BLENDING), false)),
        ];
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cs2 material"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let env_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cs2 environment"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        // csgo_weapon's g_sBilinearClamp, for the BRDF lookup.
        let clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("cs2 bilinear clamp"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        // The other models' SSAO: none (1×1).
        let none = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cs2 no ssao"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let env = EnvParts { layout: env_layout, env: shared.env.clone(), env_sampler, brdf_lut: shared.brdf_lut.clone(), rain: shared.rain.clone(), frost: shared.frost.clone(), clamp_sampler };
        let env_group = env.group(device, &none.create_view(&Default::default()));
        // csgo_weapon's g_sPoint and g_sAnisoClampV.
        let point_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cs2 sticker point"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            ..Default::default()
        });
        let clamp_v_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cs2 sticker clamp v"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let caster = caster_pipeline(device, &frame_layout, shared.shadows);
        let prepass = prepass_pipeline(device, &frame_layout, crate::ssao::DEPTH_FORMAT, 1);
        let scene_prepass = prepass_pipeline(device, &frame_layout, depth_format, samples);
        let glow = Arc::new(glow::Glow::new(device, &frame_layout, color_format, depth_format, samples));
        let tint = Arc::new(tint::Tint::new(device, &frame_layout, color_format, depth_format, samples));
        Self {
            programs,
            depth_after,
            faded,
            shaders: Mutex::new(crate::vfx::Library::new()),
            frame_layout,
            material_layout,
            sampler,
            env_group,
            env,
            view_env: Mutex::new(None),
            device: device.clone(),
            ssao: Arc::new(crate::ssao::Ssao::new(device)),
            prepass,
            scene_prepass,
            sticker_layout,
            point_sampler,
            clamp_v_sampler,
            shadows: Arc::clone(shared.shadows),
            caster,
            glow,
            tint,
        }
    }

    /// The glows around `objects` this frame (each a model drawn this frame, its uniform as that
    /// draw writes it, and its glow colour: linear, its alpha how much it covers), over a frame
    /// of `size`.
    pub fn glow(&self, device: &wgpu::Device, objects: Vec<(Arc<Instance>, Arc<GpuModel>, [f32; 4])>, size: (u32, u32)) -> GlowDraw {
        GlowDraw::new(device, &self.glow, objects, size)
    }

    /// `objects` in one colour over their drawing this frame (each a model drawn this frame, its
    /// uniform as that draw writes it, and its tint), in the frame's pass after them.
    pub fn tint(&self, device: &wgpu::Device, objects: Vec<(Arc<Instance>, Arc<GpuModel>, TintLook)>) -> TintDraw {
        TintDraw::new(device, &self.tint, objects)
    }

    /// Uploads `model`'s meshes (the highest LOD, in the default mesh groups with the choice
    /// named `choice` where the model has one — `firstperson_default`,
    /// `firstperson_hide_default_gloves` — less those named in `hidden`) and their materials;
    /// `material` may replace a draw's textures (a skin). `stickers` go on the draws of their
    /// mesh whose material takes stickers (csgo_weapon's F_STICKERS).
    pub fn upload(&self, l: &mut Loader, model: Model, choice: &str, hidden: &[&str], material: &mut Replace, stickers: &[StickerDraw]) -> GpuModel {
        let (device, path) = (l.device, model.name.as_str());
        let groups = model.mesh_mask(choice);
        let shown = |m: &&cs2_assets::mesh::Mesh| m.lod_mask & 1 != 0 && m.group_mask & groups != 0 && !hidden.contains(&m.name.as_str());
        let (mut vertices, mut indices, mut draws) = (Vec::new(), Vec::new(), Vec::new());
        // The sticker inputs of the first material taking the stickers.
        let mut sticker_inputs: Option<String> = None;
        let mut walleye: Option<[f32; 2]> = None;
        let drawn: Vec<&str> = model.meshes.iter().filter(shown).map(|m| m.name.as_str()).collect();
        let placed: Vec<PlacedSticker> = stickers
            .iter()
            .filter_map(|sticker| {
                let slot = model.sticker_slots.iter().find(|m| m.index as usize == sticker.slot && drawn.contains(&m.mesh.as_str()))?;
                Some(PlacedSticker { sticker, slot })
            })
            .collect();
        for mesh in model.meshes.iter().filter(shown) {
            let mut vertex_starts = Vec::new();
            for vb in &mesh.vertex_buffers {
                vertex_starts.push(vertices.len() as i32);
                vertices.extend(vb.iter().map(|v| Vertex {
                    pos: v.position,
                    normal: v.normal,
                    tangent: v.tangent,
                    uv: v.uv,
                    bones: v.bones.map(|b| b.min(MAX_BONES as u16 - 1)),
                    weights: v.weights,
                    uv2: v.uv2,
                }));
            }
            let mut index_starts = Vec::new();
            for ib in &mesh.index_buffers {
                index_starts.push(indices.len() as u32);
                indices.extend_from_slice(ib);
            }
            let carries_stickers = placed.iter().any(|s| s.slot.mesh == mesh.name);
            for d in &mesh.draws {
                let (Some(&vb), Some(&ib)) = (vertex_starts.get(d.vertex_buffer), index_starts.get(d.index_buffer)) else { continue };
                let (group, inputs, program, turned) = self.material_group(l, &d.material, d.folds, material);
                walleye = walleye.or(turned);
                let stickered = carries_stickers && inputs.is_some();
                if stickered && sticker_inputs.is_none() {
                    sticker_inputs = inputs;
                }
                draws.push(GpuDraw { group, stickered, program, start: ib + d.start_index, count: d.index_count, base_vertex: vb + d.base_vertex as i32 });
            }
        }
        if model.bones.len() > MAX_BONES {
            log::warn!("CS2 model {path}: {} bones, only {MAX_BONES} skinned", model.bones.len());
        }
        let bounds = vertices.iter().map(|v: &Vertex| Vec3::from(v.pos)).fold([Vec3::INFINITY, Vec3::NEG_INFINITY], |[lo, hi], p| [lo.min(p), hi.max(p)]);
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(path), contents: bytemuck::cast_slice(&vertices), usage: wgpu::BufferUsages::VERTEX });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(path), contents: bytemuck::cast_slice(&indices), usage: wgpu::BufferUsages::INDEX });
        let own = Arc::new(self.instance(device, path));
        let plain_group = self.stickers(l, None, &[]).group;
        let stickers = sticker_inputs.as_deref().map(|inputs| self.stickers(l, Some(inputs), &placed));
        let mut attachments: Vec<Attachment> = Vec::new();
        for a in model.meshes.iter().filter(shown).flat_map(|m| &m.attachments) {
            if !attachments.iter().any(|b| b.name == a.name) {
                attachments.push(a.clone());
            }
        }
        let ao = crate::aoproxy::locals(&model.bones, &model.ao_proxies);
        let bind = bind_pose(&model.bones);
        // Its eyeballs' bones (the render attributes `eyeball_bone_l_index`, `…_r_index` and
        // `eye_target_bone_index` name them to csgo_character).
        let bone = |name: &str| model.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name)).filter(|&b| b < MAX_BONES);
        let eyes = walleye.and_then(|walleye| Some(Eyes { bones: [bone("eyeball_l")?, bone("eyeball_r")?], target: bone("eye_target")?, walleye }));
        GpuModel {
            vertices,
            indices,
            draws,
            own,
            plain_group,
            stickers,
            bounds,
            bones: model.bones,
            bind,
            constraints: model.constraints,
            attachments,
            cloth: model.cloth,
            ao,
            eyes,
            _textures: l.textures.taken(),
            _made: l.compositor.shown(),
        }
    }

    /// The stickers as drawn: the gun's sticker inputs, the slots' parameters and textures
    /// (empty slots, and no inputs, draw nothing).
    fn stickers(&self, l: &mut Loader, inputs: Option<&str>, stickers: &[PlacedSticker]) -> Stickers {
        let (device, queue, vpk) = (l.device, l.queue, l.vpk);
        let mut texture = |path: Option<&str>, srgb: bool, fallback: [u8; 4]| path.and_then(|p| l.textures.get(device, queue, vpk, p, srgb)).unwrap_or_else(|| l.textures.solid(device, queue, fallback, srgb));
        let wep_inputs = texture(inputs, false, [0; 4]);
        let scratches_path = stickers.iter().find_map(|s| sticker_texture(&s.sticker.material, "g_tStickerScratches"));
        let scratches = texture(scratches_path, false, [0, 0, 0, 255]);
        let mut slots = [StickerSlotUniform::default(); STICKER_SLOTS];
        let mut placed = Vec::new();
        let mut views = Vec::with_capacity(STICKER_SLOTS * SLOT_TEXTURES as usize);
        for (slot, uniform) in slots.iter_mut().enumerate() {
            let sticker = stickers.iter().find(|s| s.sticker.slot == slot);
            let tex = |name: &str| sticker.and_then(|s| sticker_texture(&s.sticker.material, name));
            views.push(texture(tex("g_tSticker0"), true, [0; 4]));
            views.push(texture(tex("g_tNormalRoughnessSticker0"), false, [128, 128, 204, 0]));
            views.push(texture(tex("g_tSfxMaskSticker0"), false, [0, 0, 0, 255]));
            views.push(texture(tex("g_tHoloSpectrumSticker0"), true, [128, 128, 128, 255]));
            views.push(texture(tex("g_tGlitterNormalSticker0"), false, [128, 128, 255, 255]));
            if let Some(s) = sticker.filter(|s| s.slot.scale != 0.0) {
                *uniform = slot_uniform(s);
                placed.push((slot, s.slot.clone(), *uniform));
            }
        }
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 stickers"), contents: bytemuck::cast_slice(&slots), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        let view = wgpu::BindingResource::TextureView;
        let mut entries = vec![
            wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.point_sampler) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.clamp_v_sampler) },
            wgpu::BindGroupEntry { binding: 3, resource: view(&wep_inputs) },
            wgpu::BindGroupEntry { binding: 4, resource: view(&scratches) },
        ];
        entries.extend(views.iter().zip(FIRST_SLOT_BINDING..).map(|(v, binding)| wgpu::BindGroupEntry { binding, resource: view(v) }));
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("cs2 stickers"), layout: &self.sticker_layout, entries: &entries });
        Stickers { group, params, slots: placed }
    }

    /// A material's bind group: its textures (CS2's defaults where it names none or they fail
    /// to load) and parameters, as its shader's program takes them; its sticker inputs
    /// (`g_tStickerWepInputs`) when it takes stickers; its program ([`WEAPON`], [`CHARACTER`]);
    /// with eyeballs (`F_EYEBALLS`), how far each turns out (`g_flEyeBallWalleyeL1`, `…R1`,
    /// degrees). `folds`: [`cs2_assets::mesh::Draw::folds`].
    fn material_group(&self, l: &mut Loader, path: &str, folds: bool, replace: &mut Replace) -> (wgpu::BindGroup, Option<String>, usize, Option<[f32; 2]>) {
        let material = read_resource(l.vpk, path).and_then(|r| Material::parse(&r)).map_err(|e| log::warn!("CS2 material {path}: {e}")).ok();
        let bag = material.as_ref().map(|m| replace(l, m).unwrap_or_else(|| Bag::from_material(m))).unwrap_or_default();
        let texture = |l: &mut Loader, param: &str, srgb: bool, fallback: [u8; 4]| {
            let (device, queue, vpk) = (l.device, l.queue, l.vpk);
            match bag.get(param) {
                Some(Prop::Texture(Tex::Resource(p) | Tex::Color(p))) => l.textures.get(device, queue, vpk, p, srgb),
                Some(Prop::Texture(Tex::Generated(id))) => l.compositor.show(*id, srgb),
                _ => None,
            }
            .unwrap_or_else(|| l.textures.solid(device, queue, fallback, srgb))
        };
        // The StatTrak module's digits (S_STATTRAK): lit by themselves, or cut out of theirs.
        let digits = |feature: &str| bag.int("F_STATTRAK").is_some_and(|v| v != 0) && bag.int(feature).is_some_and(|v| v != 0);
        let program = if bag.shader.starts_with("csgo_character") {
            CHARACTER
        } else if digits("F_ALPHA_TEST") {
            CUT
        } else {
            WEAPON
        };
        // A flat normal (hemi-octahedral), mid roughness and no metal, no occlusion (csgo_character:
        // roughness in the normal map's B; no metal, no cloth, a full rim mask).
        let color = texture(l, "g_tColor", true, [255; 4]);
        let normal = texture(l, "g_tNormal", false, if program == CHARACTER { [128, 128, 153, 255] } else { [128, 128, 0, 255] });
        let metal = texture(l, "g_tMetalness", false, if program == CHARACTER { [0, 0, 0, 255] } else { [153, 0, 0, 255] });
        let ao = texture(l, "g_tAmbientOcclusion", false, [255; 4]);
        // csgo_character's skin: no mask, a falloff adding nothing. csgo_weapon has what of it
        // lights itself there, its detail texture and where that shows.
        let detail = material.as_ref().filter(|_| program != CHARACTER).and_then(|m| self.detail(l.vpk, m));
        let sss_mask = if program == CHARACTER { texture(l, "g_tSssMask", false, [0; 4]) } else { texture(l, "g_tSelfIllumMask", true, [0; 4]) };
        let (falloff, aniso) = if detail.is_some() {
            (texture(l, "g_tDetail", true, [255; 4]), texture(l, "g_tTintMask", false, [255; 4]))
        } else {
            (texture(l, "g_tDiffuseFalloff", false, [128, 128, 128, 255]), texture(l, "g_tAnisoGloss", false, [153, 153, 0, 255]))
        };
        // csgo_character's eyeballs: no eyeball without their mask.
        let eye_albedo = texture(l, "g_tEyeAlbedo1", true, [128, 128, 128, 255]);
        let eye_mask = texture(l, "g_tEyeMask1", false, [0; 4]);
        let number = |name: &str| bag.get(name).and_then(Prop::number);
        let tint = number("g_vColorTint").unwrap_or([1.0; 4]);
        let constants = if program == CHARACTER {
            let mut params = self.character_params(l.vpk, material.as_ref(), tint);
            if folds {
                params.modes[0] |= FOLDS;
            }
            bytemuck::bytes_of(&params).to_vec()
        } else {
            let remap = number("g_vMetalnessRemapRange").unwrap_or([0.0, 1.0, 0.0, 0.0]);
            let bias = number("g_flMetalnessTransitionBias").map_or(2.0, |v| v[0]);
            let scalar = |name: &str| number(name).map_or(0.0, |v| v[0]);
            // The bomb's light is as bright as the clip has it: its tint alone here.
            let led = material.as_ref().filter(|m| m.dynamic.iter().any(|p| p == "g_flSelfIllumScale"));
            let glow = match led {
                Some(m) => m.vector("g_vSelfIllumTint").map(|[r, g, b, _]| [r, g, b, scalar("g_flSelfIllumAlbedoFactor")]),
                None => material.as_ref().filter(|_| digits("F_SELF_ILLUM")).and_then(|m| self.self_illum(l.vpk, m)),
            };
            bytemuck::bytes_of(&MaterialUniform {
                metal: [remap[0], remap[1], bias, scalar("g_flAlphaTestReference")],
                tint: [tint[0], tint[1], tint[2], 1.0],
                pearl: [scalar("g_flPearlescentScale"), scalar("bIridescence"), scalar("g_flIridescentScale"), scalar("g_flIridescentStrength")],
                iridescence: [scalar("g_flIridescentHueShift"), 0.0, 0.0, 0.0],
                glow: glow.unwrap_or_default(),
                detail: detail.unwrap_or_default(),
                shown: [if led.is_some() { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
            })
            .to_vec()
        };
        let device = l.device;
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(path), contents: &constants, usage: wgpu::BufferUsages::UNIFORM });
        let view = wgpu::BindingResource::TextureView;
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(path),
            layout: &self.material_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: view(&color) },
                wgpu::BindGroupEntry { binding: 1, resource: view(&normal) },
                wgpu::BindGroupEntry { binding: 2, resource: view(&metal) },
                wgpu::BindGroupEntry { binding: 3, resource: view(&ao) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 5, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: view(&sss_mask) },
                wgpu::BindGroupEntry { binding: 7, resource: view(&falloff) },
                wgpu::BindGroupEntry { binding: 8, resource: view(&aniso) },
                wgpu::BindGroupEntry { binding: 9, resource: view(&eye_albedo) },
                wgpu::BindGroupEntry { binding: 10, resource: view(&eye_mask) },
            ],
        });
        let takes_stickers = material.as_ref().is_some_and(|m| m.ints.iter().any(|(k, v)| k == "F_STICKERS" && *v != 0));
        let inputs = material.as_ref().filter(|_| takes_stickers).and_then(|m| sticker_texture(m, "g_tStickerWepInputs")).map(str::to_owned);
        let walleye = material.as_ref().filter(|m| program == CHARACTER && m.ints.iter().any(|(k, v)| k == "F_EYEBALLS" && *v != 0)).map(|m| {
            let degrees = |name: &str| m.floats.iter().find(|(k, _)| k == name).map_or(0.0, |(_, v)| *v);
            [degrees("g_flEyeBallWalleyeL1"), degrees("g_flEyeBallWalleyeR1")]
        });
        (group, inputs, program, walleye)
    }

    /// csgo_weapon's light of its own (S_SELF_ILLUM) for material `m`: `g_vSelfIllumTintScaled`
    /// and `g_flSelfIllumAlbedoFactor` as its program gives them.
    fn self_illum(&self, vpk: &Vpk, m: &Material) -> Option<[f32; 4]> {
        let shader = self.shaders.lock().unwrap_or_else(std::sync::PoisonError::into_inner).shader("csgo_weapon")?;
        let v = crate::map::environment::Values::new(&shader, m, vpk)?;
        let [r, g, b, _] = v.four("g_vSelfIllumTintScaled");
        Some([r, g, b, v.one("g_flSelfIllumAlbedoFactor")])
    }

    /// The detail texture of csgo_weapon's material `m` (the bomb's code, a charm's print);
    /// `None` for one without, or with the default's grey.
    fn detail(&self, vpk: &Vpk, m: &Material) -> Option<Detail> {
        m.texture("g_tDetail").filter(|t| !t.starts_with("materials/default/"))?;
        let shader = self.shaders.lock().unwrap_or_else(std::sync::PoisonError::into_inner).shader("csgo_weapon")?;
        let v = crate::map::environment::Values::new(&shader, m, vpk)?;
        let [x, y, ..] = v.vs4("g_vDetailTexCoordOffset");
        Some(Detail { blend: [v.one("g_fDetailBlendFactor"), v.one("g_bMaskDetailTextureByTintMask"), v.one("g_nDetailBlendMode"), 0.0], xform: v.vs4("g_vDetailTexCoordXform"), offset: [x, y, 0.0, 0.0] })
    }

    /// csgo_character's constants for material `m` (its variables as the shader's programs give
    /// them; the shader's defaults without them) under the colour tint `tint`.
    fn character_params(&self, vpk: &Vpk, m: Option<&Material>, tint: [f32; 4]) -> CharacterUniform {
        let tint = [tint[0], tint[1], tint[2], 0.0];
        let values = m.and_then(|m| {
            let shader = self.shaders.lock().unwrap_or_else(std::sync::PoisonError::into_inner).shader("csgo_character")?;
            crate::map::environment::Values::new(&shader, m, vpk)
        });
        let Some(v) = values else {
            return CharacterUniform { tint, surface: [0.04, 0.667, 0.4, 0.0], sheen: [1.0, 1.0, 1.0, 0.0], skin: [0.0; 4], aniso: [0.0; 4], hair: [0.0; 4], eye: [0.0; 4], eye_color: [0.0; 4], contrast: [0.0; 4], modes: [0; 4] };
        };
        let sheen = v.four("g_flSheenTintColor");
        let softness = v.four("g_vNormalSoftness");
        let mut modes = [("g_bClothShading", 1), ("g_bRenderBackfaceNormals", 2), ("g_bDontFlipBackfaceNormals", 4), ("g_bDistanceContrastAdjustment", 1024)].iter().filter(|(name, _)| v.on(name)).fold(0, |bits, (_, flag)| bits | flag);
        // Its static combos S_SUBSURFACE_SCATTERING, S_ANISOTROPIC_GLOSS,
        // S_SPHERICAL_PROJECTED_ANISOTROPIC_TANGENTS, S_ANISOTROPIC_HAIR, S_RETRO_REFLECTIVE,
        // S_ALPHA_TEST, S_EYEBALLS.
        let feature = |name: &str| m.is_some_and(|m| m.ints.iter().any(|(k, on)| k == name && *on != 0));
        for (name, flag) in [("F_SUBSURFACE_SCATTERING", 8), ("F_ANISOTROPIC_GLOSS", 16), ("F_SPHERICAL_PROJECTED_ANISOTROPIC_TANGENTS", 32), ("F_ANISOTROPIC_HAIR", 64), ("F_RETRO_REFLECTIVE", 128), ("F_ALPHA_TEST", 256), ("F_EYEBALLS", 512)] {
            if feature(name) {
                modes |= flag;
            }
        }
        let pole = v.vs4("g_vSphericalAnisotropyPole");
        let albedo = v.four("g_vAvgAlbedo");
        CharacterUniform {
            tint,
            surface: [v.one("g_flReflectance"), v.one("g_flSheenScale"), v.one("g_flAmbientOcclusionMasking"), v.one("g_flAlphaTestReference")],
            sheen: [sheen[0], sheen[1], sheen[2], 0.0],
            skin: [softness[0], softness[1], softness[2], 0.0],
            aniso: [pole[0], pole[1], pole[2], v.vs4("g_vSphericalAnisotropyAngle")[0]],
            hair: [v.one("g_flHairGlossShift"), v.one("g_flHairGlossRoughnessScale"), v.one("g_flHairTransmission"), 0.0],
            eye: [v.one("g_flEyeBallRadius1"), v.one("g_flEyeIrisSize1"), v.one("g_flEyePupilSize1"), v.one("g_flEyeHueShift1")],
            eye_color: [v.one("g_flEyeSaturation1"), 0.0, 0.0, 0.0],
            contrast: [albedo[0], albedo[1], albedo[2], v.one("g_fDistanceContrastExposure")],
            modes: [modes, 0, 0, 0],
        }
    }

    /// A uniform (and its bind group) for one more copy of a model drawn in a frame.
    pub fn instance(&self, device: &wgpu::Device, label: &str) -> Instance {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: UNIFORM_SIZE as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let frame_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.frame_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
        });
        Instance { uniform, frame_group }
    }

    /// This frame's draw of the view model's `models` with their [`GpuModel::pose`] uniforms,
    /// each in its own uniform: casting into its own cascade (CS2's `csm_viewmodel_shadows`), its
    /// SSAO first (CS2's view model SSAO: its depth through `proj`, the frame's projection of it,
    /// into a target of `size`, the frame's).
    pub fn draw(&self, models: Vec<(Arc<GpuModel>, Vec<u8>)>, proj: Mat4, size: (u32, u32)) -> ModelDraw {
        let (target, depth) = self.ssao.views(size);
        let env_group = {
            let mut cached = self.view_env.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if cached.as_ref().is_none_or(|(s, _)| *s != size) {
                *cached = Some((size, self.env.group(&self.device, &target)));
            }
            cached.as_ref().map_or_else(|| self.env_group.clone(), |(_, g)| g.clone())
        };
        let ssao = ViewSsao { ssao: Arc::clone(&self.ssao), params: crate::ssao::Params::new(proj, size), depth, prepass: self.prepass.clone() };
        let models = models.into_iter().map(|(m, bytes)| (Arc::clone(&m.own), m, bytes)).collect();
        ModelDraw { programs: self.programs.clone(), env_group, shadows: Arc::clone(&self.shadows), caster: Some(self.caster.clone()), ssao: Some(ssao), scene_prepass: self.scene_prepass.clone(), ao: Vec::new(), seen: true, in_prepass: true, after: None, faded: None, models, taken: Arc::default() }
    }

    /// This frame's draw of models, each with the instance its uniform bytes go into, casting
    /// their shadows into the sun's shadow maps.
    pub fn draw_instances(&self, models: Vec<Posed>) -> ModelDraw {
        ModelDraw {
            programs: self.programs.clone(),
            env_group: self.env_group.clone(),
            shadows: Arc::clone(&self.shadows),
            caster: Some(self.caster.clone()),
            ssao: None,
            scene_prepass: self.scene_prepass.clone(),
            ao: Vec::new(),
            seen: true,
            in_prepass: true,
            after: None,
            faded: None,
            models,
            taken: Arc::default(),
        }
    }

    /// The same draw casting no shadows.
    pub fn no_shadows(mut draw: ModelDraw) -> ModelDraw {
        draw.caster = None;
        draw
    }

    /// The same draw as first-person legs ([`Placement::legs`], posed with [`Legs::over`]):
    /// out of the frame's depth prepass, which knows nothing of where their vertices go, and
    /// over the world whatever its depth. CS2 draws its legs' layers before the world's
    /// ("FirstpersonLegsPass1/2" come first in `CRenderingPipelineCsgo::AddLayersToView`, the
    /// first writing the stencil's low two bits, the second testing them) [INFERENCE: the
    /// world's layers then leave those pixels alone], so the world never cuts them, though
    /// their depth is pushed back past it. Here the world is drawn already: the legs are drawn
    /// over it between depths nothing of it is at, then `after` (the same models posed without
    /// [`Legs::over`]) writes the depth CS2 leaves them for what is drawn later.
    pub fn legs(&self, mut draw: ModelDraw, after: Vec<Posed>) -> ModelDraw {
        draw.in_prepass = false;
        draw.after = Some((self.depth_after.clone(), after));
        draw
    }

    /// The same draw's models seen through, as the engine draws a player its server fades
    /// (`kRenderTransAlpha`, as a semiclip does those near the view) — each by its
    /// [`Placement::opacity`], its nearest surface alone (its depth first, then its colour
    /// blended over what is behind it): out of the frame's depth prepass, casting no shadow.
    /// For [`gs_render::Stage::Translucent`], the models back to front.
    pub fn faded(&self, mut draw: ModelDraw) -> ModelDraw {
        draw.caster = None;
        draw.in_prepass = false;
        draw.faded = Some(self.faded.clone());
        draw
    }

    /// The same draw's shadows alone: models that are not seen but cast (the body the view
    /// looks out of and what it holds).
    pub fn shadows_only(mut draw: ModelDraw) -> ModelDraw {
        draw.seen = false;
        draw.in_prepass = false;
        draw
    }
}

/// A model's uniform: where one copy of it drawn in a frame gets its placement, light and
/// skinning matrices.
#[derive(Debug)]
pub struct Instance {
    uniform: wgpu::Buffer,
    frame_group: wgpu::BindGroup,
}

#[derive(Debug)]
pub struct GpuDraw {
    group: wgpu::BindGroup,
    /// Its material takes the model's stickers.
    stickered: bool,
    /// Its material's program ([`WEAPON`], [`CHARACTER`], [`CUT`]).
    program: usize,
    start: u32,
    count: u32,
    base_vertex: i32,
}

#[derive(Debug)]
pub struct GpuModel {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    draws: Vec<GpuDraw>,
    /// The uniform of the model drawn once.
    own: Arc<Instance>,
    /// The sticker group of draws without stickers, and the stickers of those with them (when
    /// any draw takes stickers).
    plain_group: wgpu::BindGroup,
    stickers: Option<Stickers>,
    /// The box its vertices are in as it is bound (mins, maxs).
    bounds: [Vec3; 2],
    /// The model's skeleton (bind pose), which the skinning matrices are for, its bone
    /// constraints and the attachments of the meshes drawn.
    pub bones: Vec<Bone>,
    /// Each bone's bind pose in model space.
    bind: Vec<Mat4>,
    pub constraints: Vec<Constraint>,
    pub attachments: Vec<Attachment>,
    /// The model's cloth colliders (a gun's) and collision spheres and gravity (a charm's).
    pub cloth: Cloth,
    /// Its AO proxies on its bones.
    ao: Vec<crate::aoproxy::AoLocal>,
    /// Its eyeballs, when a material of it draws them.
    eyes: Option<Eyes>,
    /// The textures its materials read, held for the caches they are shared through.
    _textures: Vec<crate::vfx::textures::Held>,
    _made: Vec<Arc<compositor::Made>>,
}

/// A model's eyeballs as csgo_character draws them (`S_EYEBALLS`): the left and the right
/// eyeball's bones and the bone they look at, and how far each turns out (degrees).
#[derive(Debug, Clone, Copy)]
struct Eyes {
    bones: [usize; 2],
    target: usize,
    walleye: [f32; 2],
}

/// How far off straight up-ahead and down-ahead of its bone an eyeball turns at most
/// (csgo_character's vertex shader: 0.6981317 radians of `(1, 0, ±0.5)`).
const EYE_REACH: f32 = 0.698_131_7;

impl Eyes {
    /// The frame's eyeballs in the world (`Frame::eyes` of the shaders): each where its bone
    /// is, looking at the target bone — turned out by its walleye and kept within reach of its
    /// bone's own forward — with the sideways and the up that go with it.
    fn posed(&self, world: impl Fn(usize) -> Mat4) -> [[f32; 4]; 8] {
        let mut out = [[0.0; 4]; 8];
        let target = world(self.target).w_axis.truncate();
        // The left turns out to its left, the right to its right [INFERENCE: the shader's
        // program for the left eye is the one read].
        for (k, (&bone, turn)) in self.bones.iter().zip([self.walleye[0], -self.walleye[1]]).enumerate() {
            let m = world(bone);
            let centre = m.w_axis.truncate();
            let scale = m.x_axis.truncate().length();
            // The bone's own frame: forward its X, up its Z.
            let frame = glam::Mat3::from_cols(m.x_axis.truncate().normalize_or_zero(), m.y_axis.truncate().normalize_or_zero(), m.z_axis.truncate().normalize_or_zero());
            let mut looks = (frame.transpose() * (target - centre)).try_normalize().unwrap_or(Vec3::X);
            looks = glam::Mat3::from_rotation_z(turn.to_radians()) * looks;
            for ahead in [Vec3::new(1.0, 0.0, 0.5).normalize(), Vec3::new(1.0, 0.0, -0.5).normalize()] {
                if looks.angle_between(ahead) > EYE_REACH {
                    let about = ahead.cross(looks).try_normalize().unwrap_or(Vec3::Z);
                    looks = glam::Quat::from_axis_angle(about, EYE_REACH) * ahead;
                }
            }
            let side = Vec3::Z.cross(looks);
            let up = looks.cross(side);
            out[k * 4] = centre.extend(scale).to_array();
            for (row, axis) in [looks, side, up].into_iter().enumerate() {
                out[k * 4 + 1 + row] = (frame * axis).extend(0.0).to_array();
            }
        }
        out
    }
}

/// The light a model is drawn in, as CS2's probes and sun light its models: the light arriving
/// from around it per direction (an ambient cube: +X, −X, +Y, −Y, +Z, −Z), the direct light and
/// the direction it travels (linear, as drawn: 1 lights white white).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light {
    pub around: [[f32; 3]; 6],
    pub sun: [f32; 3],
    pub dir: [f32; 3],
}

impl Light {
    /// The same light from everywhere around.
    pub fn even(around: [f32; 3], sun: [f32; 3], dir: [f32; 3]) -> Light {
        Light { around: [around; 6], sun, dir }
    }
}

/// Where and how a model is drawn this frame.
pub struct Placement {
    pub view_proj: Mat4,
    /// Model space into the world.
    pub transform: Mat4,
    /// The camera.
    pub eye: Vec3,
    pub light: Light,
    pub weather: Weather,
    /// Part of the view model (shadowed by its own cascade first).
    pub view_model: bool,
    /// The body of the player the view looks out of, drawn as CS2's first-person legs.
    pub legs: Option<Legs>,
    /// How opaque it is drawn: 1, less for a model drawn faded ([`Pipeline::faded`]).
    pub opacity: f32,
}

/// CS2's first-person legs: the body the view looks out of, drawn in its own layers
/// ("FirstpersonLegsPass1/2", client.dll `sub_1811D37E0`) with `FirstpersonLegsFade` set, by
/// which csgo_character's vertex shader moves what is high on it down the screen, away from
/// the middle and back in depth, the more the further down the view looks.
#[derive(Debug, Clone, Copy)]
pub struct Legs {
    /// The layers' near plane.
    pub near: f32,
    /// How far down the view looks: its forward's -Z.
    pub down: f32,
    /// The depths (0 at the near plane, 1 at the far) they are drawn between over the world,
    /// from the first on ([`Pipeline::legs`]); `None` leaves them the depth CS2 gives them.
    pub over: Option<[f32; 2]>,
}

impl Legs {
    /// CS2's near plane for a view `aspect` wide for its height (`fov_cs_near_z`, past 2
    /// `fov_cs_ultrawide_near_z`, past 4.5 `fov_cs_super_ultrawide_near_z`; client.dll
    /// `sub_1808869A0`).
    fn view_near(aspect: f32) -> f32 {
        if aspect > 4.5 {
            1.0
        } else if aspect > 2.0 {
            4.0
        } else {
            6.5
        }
    }

    /// `r_csgo_firstpersonlegs_nearz_offset`: what the legs' layers' near plane is past the
    /// view's.
    const NEAR_OFFSET: f32 = 0.1;

    /// `r_csgo_gpu_opt_firstpersonlegs_visible_angle`.
    const VISIBLE_ANGLE: f32 = 40.0;

    /// The legs for a view looking along `forward`, `aspect` wide for its height; `None` when
    /// CS2 leaves its legs' layers out: with `r_csgo_gpu_optimizations` (on by default), while
    /// the forward's -Z is under the cosine of the visible angle — which the binary takes of
    /// the cvar's 40 as it stands, in radians (`V_cosf` is tier0's jump to `cosf`): -0.667, so
    /// the legs are left out only while looking up past 41.8°.
    pub fn of(forward: Vec3, aspect: f32) -> Option<Legs> {
        let down = -forward.normalize_or_zero().z;
        (down >= Self::VISIBLE_ANGLE.cos()).then_some(Legs { near: Self::view_near(aspect) + Self::NEAR_OFFSET, down, over: None })
    }
}

/// Each bone's bind pose in model space (parents come first).
pub fn bind_pose(bones: &[Bone]) -> Vec<Mat4> {
    let mut out: Vec<Mat4> = Vec::with_capacity(bones.len());
    for b in bones {
        let [x, y, z, w] = b.rotation;
        let local = Mat4::from_rotation_translation(Quat::from_xyzw(x, y, z, w).normalize(), Vec3::from(b.position));
        out.push(b.parent.and_then(|p| out.get(p)).copied().unwrap_or(Mat4::IDENTITY) * local);
    }
    out
}

impl GpuModel {
    /// Whether the model in its bind pose, placed by `transform`, may show in the view
    /// `view_proj`.
    pub fn in_view(&self, view_proj: Mat4, transform: Mat4) -> bool {
        in_view(view_proj * transform, self.bounds)
    }

    /// Its AO proxies placed for skinning matrices `palette` (one per bone, its bind pose into
    /// the world; a bone past them stays at its bind pose under `root`) and the model's own place
    /// `root` (the proxies on no bone); `None` without any.
    pub fn ao_object(&self, palette: &[Mat4], root: Mat4) -> Option<crate::aoproxy::AoObject> {
        let bone = |b: Option<usize>| match b {
            Some(b) => palette.get(b).copied().unwrap_or(root) * self.bind.get(b).copied().unwrap_or(Mat4::IDENTITY),
            None => root,
        };
        crate::aoproxy::place(&self.ao, bone, 1.0)
    }

    /// Attachment `name`'s place (its first influence's bone and offset) for model-space bones
    /// `posed`, turned as that bone (the influence's own rotation left out).
    pub fn attachment_on_bone(&self, posed: &[Mat4], name: &str) -> Option<Mat4> {
        let influence = self.attachments.iter().find(|a| a.name == name)?.influences.first()?;
        let bone = self.bones.iter().position(|b| b.name == influence.bone)?;
        Some(*posed.get(bone)? * Mat4::from_translation(Vec3::from(influence.offset)))
    }

    /// Attachment `name`'s frame (its first influence's bone, offset and rotation) for
    /// model-space bones `posed`.
    pub fn attachment_frame(&self, posed: &[Mat4], name: &str) -> Option<Mat4> {
        let influence = self.attachments.iter().find(|a| a.name == name)?.influences.first()?;
        let bone = self.bones.iter().position(|b| b.name == influence.bone)?;
        let [x, y, z, w] = influence.rotation;
        Some(*posed.get(bone)? * Mat4::from_rotation_translation(Quat::from_xyzw(x, y, z, w).normalize(), Vec3::from(influence.offset)))
    }

    /// The boxes the gun's cloth gives a charm to stay out of, in the world (`to_world` from
    /// model space), for model-space bones `posed`.
    pub fn colliders(&self, posed: &[Mat4], to_world: Mat4) -> Vec<Collider> {
        let bone = |name: &str| self.bones.iter().position(|b| b.name == name).and_then(|i| posed.get(i));
        self.cloth
            .boxes
            .iter()
            .filter_map(|b| {
                let [x, y, z, w] = b.rotation;
                let local = Mat4::from_rotation_translation(Quat::from_xyzw(x, y, z, w).normalize(), Vec3::from(b.position));
                Some(Collider { frame: to_world * *bone(&b.bone)? * local, half_size: Vec3::from(b.half_size) })
            })
            .collect()
    }

    /// This frame's placement, light and skinning matrices (one per model bone): the uniform
    /// bytes the renderer uploads before the frame's pass.
    pub fn pose(&self, at: &Placement, palette: &[Mat4]) -> Vec<u8> {
        let light = at.light;
        let mean = light.around.iter().fold([0.0; 3], |s, c| [s[0] + c[0] / 6.0, s[1] + c[1] / 6.0, s[2] + c[2] / 6.0]);
        let level = (0..3).map(|k| (mean[k] + light.sun[k]) * [0.2126, 0.7152, 0.0722][k]).sum::<f32>();
        let handedness = if at.transform.determinant() < 0.0 { -1.0 } else { 1.0 };
        // (About the camera, as `Frame` says.)
        let head = FrameUniform {
            view_proj: (at.view_proj * Mat4::from_translation(at.eye)).to_cols_array_2d(),
            model: (Mat4::from_translation(-at.eye) * at.transform).to_cols_array_2d(),
            light_dir: [light.dir[0], light.dir[1], light.dir[2], at.legs.and_then(|l| l.over).map_or(0.0, |o| o[0])],
            light_color: [light.sun[0], light.sun[1], light.sun[2], at.opacity],
            params: [if at.view_model { 1.0 } else { 0.0 }, at.legs.map_or(0.0, |l| l.near), level * ENV_STRENGTH, handedness],
            eye: [at.eye.x, at.eye.y, at.eye.z, at.legs.map_or(0.0, |l| l.down)],
            rain: [at.weather.rain_exposure, at.weather.rain_timer, at.weather.rain_strength, at.legs.and_then(|l| l.over).map_or(0.0, |o| o[1] - o[0])],
            frost: at.weather.frost,
            heat: at.weather.heat,
            around: light.around.map(|c| [c[0], c[1], c[2], 0.0]),
            eyes: self.eyes.map_or([[0.0; 4]; 8], |e| e.posed(|b| at.transform * palette.get(b).copied().unwrap_or(Mat4::IDENTITY) * self.bind.get(b).copied().unwrap_or(Mat4::IDENTITY))),
        };
        let palette = &palette[..palette.len().min(MAX_BONES)];
        let mut bytes = Vec::with_capacity(size_of::<FrameUniform>() + size_of_val(palette));
        bytes.extend_from_slice(bytemuck::bytes_of(&head));
        for m in palette {
            bytes.extend_from_slice(bytemuck::bytes_of(&m.to_cols_array_2d()));
        }
        bytes
    }

    /// Its stickers where `pose` has them (by slot; `None`: as they are) from the next frame
    /// drawn on, wherever the model is drawn; nothing is loaded.
    pub fn move_stickers(&self, queue: &wgpu::Queue, pose: impl Fn(usize) -> Option<StickerPose>) {
        let Some(stickers) = &self.stickers else { return };
        for (slot, markup, uniform) in &stickers.slots {
            if let Some(p) = pose(*slot) {
                let mut uniform = *uniform;
                uniform.place = markup.place(p.moved, p.turned);
                uniform.wear[0] = p.wear;
                queue.write_buffer(&stickers.params, (slot * size_of::<StickerSlotUniform>()) as u64, bytemuck::bytes_of(&uniform));
            }
        }
    }

    /// As [`GpuModel::pose`], a StatTrak module's: its digits show `count`
    /// (`g_nStatTrakValue`).
    pub fn pose_counting(&self, at: &Placement, palette: &[Mat4], count: u32) -> Vec<u8> {
        let mut bytes = self.pose(at, palette);
        // (Six digits show, which a float holds.)
        put_beside(&mut bytes, 0, (count % 1_000_000) as f32 + 1.0);
        bytes
    }

    /// As [`GpuModel::pose`], its materials showing `shown`.
    pub fn pose_showing(&self, at: &Placement, palette: &[Mat4], shown: Shown) -> Vec<u8> {
        let mut bytes = self.pose(at, palette);
        // The bomb's materials' own expressions: `g_vDetailTexCoordOffset`'s V, a row of the
        // sixteen in its code's texture; `g_flSelfIllumScale` by 2 to the
        // `g_flSelfIllumBrightness`.
        put_beside(&mut bytes, 1, shown.digits / 16.0);
        put_beside(&mut bytes, 2, shown.light * (12.0 * shown.light * shown.light - 6.0).exp2());
        bytes
    }
}

/// What the clip playing gives the materials of the bomb in hand (CS2's material attributes,
/// `c4_digits` and `c4_light`): how many digits of its code are typed (8: it is whole, 0: none),
/// and how bright its light is (0 to 1).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Shown {
    pub digits: f32,
    pub light: f32,
}

/// `value` in the free place beside the `k`th of the lights around ([`FrameUniform`]) in a
/// model's uniform `bytes`.
fn put_beside(bytes: &mut [u8], k: usize, value: f32) {
    let place = std::mem::offset_of!(FrameUniform, around) + (4 * k + 3) * size_of::<f32>();
    bytes[place..place + size_of::<f32>()].copy_from_slice(&value.to_ne_bytes());
}

/// A model drawn in a frame: the instance its uniform bytes for the frame go into, the model
/// and those bytes ([`GpuModel::pose`]).
pub type Posed = (Arc<Instance>, Arc<GpuModel>, Vec<u8>);

/// Models drawn into the frame's pass, and (with a `caster`) into the sun's shadow maps first;
/// the view model with its SSAO first.
#[derive(Debug)]
pub struct ModelDraw {
    programs: Programs,
    env_group: wgpu::BindGroup,
    shadows: Arc<Shadows>,
    caster: Option<wgpu::RenderPipeline>,
    ssao: Option<ViewSsao>,
    /// The frame's depth prepass, which all but the view model take part in.
    scene_prepass: wgpu::RenderPipeline,
    /// The AO proxies the models place this frame.
    ao: Vec<crate::aoproxy::AoObject>,
    /// Drawn into the frame's pass (else their shadows alone), and into its depth prepass.
    seen: bool,
    in_prepass: bool,
    /// Models drawn after the others for their depth alone, and the pipelines that do.
    after: Option<(Programs, Vec<Posed>)>,
    /// The models are drawn faded ([`Pipeline::faded`]) by these pipelines.
    faded: Option<[Programs; 2]>,
    /// Each model with the instance its uniform bytes for this frame go into.
    models: Vec<Posed>,
    /// Its shadows were cast in the map's passes this frame ([`shadows::Caster`]).
    taken: Arc<std::sync::atomic::AtomicBool>,
}

/// A draw's models casting into the map's shadow passes: the cascades `layers`, and the lights'
/// squares with `squares`.
#[derive(Debug)]
struct ModelCaster {
    pipeline: wgpu::RenderPipeline,
    layers: std::ops::Range<usize>,
    squares: bool,
    models: Vec<(Arc<Instance>, Arc<GpuModel>)>,
}

impl shadows::Caster for ModelCaster {
    fn casts_into(&self, k: usize) -> bool {
        self.layers.contains(&k)
    }

    fn casts_into_squares(&self) -> bool {
        self.squares
    }

    fn cast(&self, pass: &mut wgpu::RenderPass<'_>, caster: &wgpu::BindGroup) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(1, caster, &[]);
        cast_models(pass, self.models.iter().map(|(i, m)| (&**i, &**m)));
    }
}

/// Models' draws into a shadow pass whose pipeline and caster group are set.
fn cast_models<'a>(pass: &mut wgpu::RenderPass<'_>, models: impl Iterator<Item = (&'a Instance, &'a GpuModel)>) {
    for (instance, model) in models {
        pass.set_bind_group(0, &instance.frame_group, &[]);
        pass.set_vertex_buffer(0, model.vertices.slice(..));
        pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
        for d in model.draws.iter().filter(|d| d.program != CUT) {
            pass.draw_indexed(d.start..d.start + d.count, d.base_vertex, 0..1);
        }
    }
}

/// The view model's SSAO this frame: its constants, its depth prepass's buffer and pipeline.
#[derive(Debug)]
struct ViewSsao {
    ssao: Arc<crate::ssao::Ssao>,
    params: crate::ssao::Params,
    depth: wgpu::TextureView,
    prepass: wgpu::RenderPipeline,
}

impl ModelDraw {
    /// The cascades it casts into: the view model its own alone; the other models every layer
    /// but those not seen (the body the view looks out of and what it holds) not the view
    /// model's: CS2 draws no such body in the first person, and nothing of it shades the gun and
    /// the arms. The lights' squares the map drew this frame all but the view model.
    fn cast_layers(&self) -> (std::ops::Range<usize>, bool) {
        match (self.ssao.is_some(), self.seen) {
            (true, _) => (shadows::VIEW_MODEL_CASCADE..shadows::LAYERS, false),
            (false, true) => (0..shadows::LAYERS, true),
            (false, false) => (0..shadows::CASCADES, true),
        }
    }

    fn drawn(&self) -> impl Iterator<Item = &(Arc<Instance>, Arc<GpuModel>, Vec<u8>)> {
        // A model with nothing in the groups asked for (an agent without sleeves under chosen
        // gloves) has empty buffers, which cannot be bound.
        self.models.iter().filter(|(_, m, _)| !m.draws.is_empty())
    }

    /// The same draw placing AO proxies `ao` ([`GpuModel::ao_object`]) this frame.
    pub fn with_ao(mut self, ao: Vec<crate::aoproxy::AoObject>) -> ModelDraw {
        self.ao = ao;
        self
    }
}

/// Models' depth alone into a depth prepass, with `pipeline`.
fn draw_depth<'a>(pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline, models: impl Iterator<Item = (&'a Instance, &'a GpuModel)>) {
    pass.set_pipeline(pipeline);
    for (instance, model) in models {
        pass.set_bind_group(0, &instance.frame_group, &[]);
        pass.set_vertex_buffer(0, model.vertices.slice(..));
        pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
        for d in model.draws.iter().filter(|d| d.program != CUT) {
            pass.draw_indexed(d.start..d.start + d.count, d.base_vertex, 0..1);
        }
    }
}

/// Models' part of the frame's depth prepass.
#[derive(Debug)]
struct ModelDepth {
    pipeline: wgpu::RenderPipeline,
    models: Vec<(Arc<Instance>, Arc<GpuModel>)>,
}

impl crate::DepthDraw for ModelDepth {
    fn draw_depth(&self, pass: &mut wgpu::RenderPass<'_>) {
        draw_depth(pass, &self.pipeline, self.models.iter().map(|(i, m)| (&**i, &**m)));
    }
}

impl Draw for ModelDraw {
    fn upload(&self, write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {
        for (instance, _, uniform) in self.models.iter().chain(self.after.iter().flat_map(|(_, m)| m)) {
            write(&instance.uniform, 0, uniform);
        }
        match &self.ssao {
            Some(s) => s.ssao.upload(&s.params, write),
            None if self.in_prepass => {
                let models = self.drawn().map(|(i, m, _)| (Arc::clone(i), Arc::clone(m))).collect();
                self.shadows.add_to_frame(Some(Arc::new(ModelDepth { pipeline: self.scene_prepass.clone(), models })), &self.ao);
            }
            None => self.shadows.add_to_frame(None, &self.ao),
        }
        if let Some(caster) = &self.caster {
            let (layers, squares) = self.cast_layers();
            let models = self.drawn().map(|(i, m, _)| (Arc::clone(i), Arc::clone(m))).collect();
            self.shadows.add_caster(Arc::new(ModelCaster { pipeline: caster.clone(), layers, squares, models }), &self.taken);
        }
    }

    fn prepare(&self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(s) = &self.ssao {
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("cs2 view model depth prepass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &s.depth, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                draw_depth(&mut pass, &s.prepass, self.drawn().map(|(i, m, _)| (&**i, &**m)));
            }
            s.ssao.record(encoder);
        }
        let Some(caster) = &self.caster else { return };
        // Cast in the map's passes (it drew this frame's shadows), or in passes of its own.
        self.shadows.drop_caster(&self.taken);
        if self.taken.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let cast = |pass: &mut wgpu::RenderPass<'_>| {
            pass.set_pipeline(caster);
            cast_models(pass, self.drawn().map(|(i, m, _)| (&**i, &**m)));
        };
        let (layers, squares) = self.cast_layers();
        for k in layers {
            if let Some(mut pass) = self.shadows.pass(encoder, k, false, 1) {
                cast(&mut pass);
            }
        }
        if !squares {
            return;
        }
        let tiles = self.shadows.tiles();
        if !tiles.is_empty() {
            let mut pass = self.shadows.atlas_pass(encoder, false);
            for (k, tile) in tiles.iter().enumerate() {
                if self.shadows.tile(&mut pass, tile, k, 1) {
                    cast(&mut pass);
                }
            }
        }
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if !self.seen {
            return;
        }
        pass.set_bind_group(2, &self.env_group, &[]);
        pass.set_bind_group(4, &self.shadows.group(), &[]);
        let all = |(_, m, _): &&Posed| !m.draws.is_empty();
        // A faded model's depth, then its colour, before the next model.
        if let Some(faded) = &self.faded {
            for (instance, model, _) in self.models.iter().filter(all) {
                for programs in faded {
                    draw_model(pass, programs, instance, model, &mut None);
                }
            }
            return;
        }
        let passes = [Some((&self.programs, &self.models)), self.after.as_ref().map(|(p, m)| (p, m))];
        for (programs, models) in passes.into_iter().flatten() {
            let mut bound = None;
            for (instance, model, _) in models.iter().filter(all) {
                draw_model(pass, programs, instance, model, &mut bound);
            }
        }
    }
}

/// A model's draws with `programs` (the program last set `bound`, kept from draw to draw).
fn draw_model(pass: &mut wgpu::RenderPass<'_>, programs: &Programs, instance: &Instance, model: &GpuModel, bound: &mut Option<usize>) {
    pass.set_bind_group(0, &instance.frame_group, &[]);
    pass.set_vertex_buffer(0, model.vertices.slice(..));
    pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
    for d in &model.draws {
        if *bound != Some(d.program) {
            pass.set_pipeline(&programs[d.program]);
            *bound = Some(d.program);
        }
        pass.set_bind_group(1, &d.group, &[]);
        let stickers = model.stickers.as_ref().filter(|_| d.stickered).map_or(&model.plain_group, |s| &s.group);
        pass.set_bind_group(3, stickers, &[]);
        pass.draw_indexed(d.start..d.start + d.count, d.base_vertex, 0..1);
    }
}

/// What every model's environment group binds, and the layout it fits.
struct EnvParts {
    layout: wgpu::BindGroupLayout,
    env: wgpu::TextureView,
    env_sampler: wgpu::Sampler,
    brdf_lut: wgpu::TextureView,
    rain: wgpu::TextureView,
    frost: wgpu::TextureView,
    clamp_sampler: wgpu::Sampler,
}

impl EnvParts {
    /// The group with `ssao` as the screen's ambient obscurance.
    fn group(&self, device: &wgpu::Device, ssao: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 environment"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&self.env) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.env_sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.brdf_lut) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.rain) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&self.frost) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(&self.clamp_sampler) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(ssao) },
            ],
        })
    }
}

/// A depth prepass of posed models (`format`, `samples`): the view model's ([`crate::ssao`]), or
/// the frame's of the other models; their depth alone.
fn prepass_pipeline(device: &wgpu::Device, frame_layout: &wgpu::BindGroupLayout, format: wgpu::TextureFormat, samples: u32) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 view model depth"), source: wgpu::ShaderSource::Wgsl(shader!("models/model_shadow.wgsl").into()) });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 view model depth"), bind_group_layouts: &[Some(frame_layout)], immediate_size: 0 });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("cs2 view model depth"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_depth"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &POSED,
            })],
        },
        fragment: None,
        primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
        multiview_mask: None,
        cache: None,
    })
}

/// The pipeline drawing a posed model into a cascade of the sun's shadow maps: its uniform
/// (`frame_layout`, for its placement and bones) and the cascade's transform.
fn caster_pipeline(device: &wgpu::Device, frame_layout: &wgpu::BindGroupLayout, shadows: &Shadows) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 model shadow"), source: wgpu::ShaderSource::Wgsl(shader!("models/model_shadow.wgsl").into()) });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 model shadow"), bind_group_layouts: &[Some(frame_layout), Some(&shadows.caster_layout)], immediate_size: 0 });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("cs2 model shadow"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_shadow"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &POSED,
            })],
        },
        fragment: None,
        primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
        depth_stencil: Some(shadows::caster_depth()),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// The resource of a material's texture parameter `name`.
fn sticker_texture<'a>(material: &'a Material, name: &str) -> Option<&'a str> {
    material.textures.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// A sticker's slot parameters from where it is, its wear and shader constants.
fn slot_uniform(s: &PlacedSticker) -> StickerSlotUniform {
    let c = &s.sticker.constants;
    let pose = &s.sticker.pose;
    StickerSlotUniform {
        place: s.slot.place(pose.moved, pose.turned),
        wear: [pose.wear, c.wear_scratches, c.wear_bias[0], c.wear_bias[1]],
        tint: [c.tint[0], c.tint[1], c.tint[2], c.saturate],
        boost: [c.boost[0], c.boost[1], c.boost[2], 1.0],
        flags: [c.flags, 0, 0, 0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The eyeballs' rows for a head at the origin facing +X: the eyes a unit either side, the
    /// target where `target` is.
    fn eyes(target: Vec3, walleye: [f32; 2]) -> [[f32; 4]; 8] {
        let places = [Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, -1.0, 0.0), target];
        Eyes { bones: [0, 1], target: 2, walleye }.posed(|b| Mat4::from_translation(places[b]))
    }

    /// A chip leaves the view as the whole of it does, not as its middle does; one behind the eye
    /// or turned about it is told right too.
    #[test]
    fn a_model_is_in_view_while_any_of_its_box_is() {
        let looking = glam::camera::rh::view::look_to_mat4(Vec3::ZERO, Vec3::X, Vec3::Z);
        let view = glam::camera::rh::proj::directx::perspective(std::f32::consts::FRAC_PI_2, 1.0, 1.0, 1000.0) * looking;
        let chip = [Vec3::new(0.0, -2.0, -1.0), Vec3::new(8.0, 2.0, 1.0)];
        let seen = |at: Vec3, yaw: f32| in_view(view * Mat4::from_translation(at) * Mat4::from_rotation_z(yaw), chip);
        assert!(seen(Vec3::new(100.0, 0.0, 0.0), 0.0) && !seen(Vec3::new(-100.0, 0.0, 0.0), 0.0) && !seen(Vec3::new(1100.0, 0.0, 0.0), 0.0));
        // The view's edge is at y = x: from 101 out the chip's side reaches into it, from 111 not;
        // from 107 its far end does when it is turned toward it.
        assert!(seen(Vec3::new(100.0, 101.0, 0.0), 0.0) && !seen(Vec3::new(100.0, 111.0, 0.0), 0.0));
        let quarter = std::f32::consts::FRAC_PI_2;
        assert!(seen(Vec3::new(100.0, 107.0, 0.0), -quarter) && !seen(Vec3::new(100.0, 107.0, 0.0), quarter));
    }

    fn row(rows: &[[f32; 4]; 8], k: usize) -> Vec3 {
        Vec3::new(rows[k][0], rows[k][1], rows[k][2])
    }

    #[test]
    fn eyeballs_look_at_their_target_from_where_their_bones_are() {
        let rows = eyes(Vec3::new(100.0, 0.0, 0.0), [0.0; 2]);
        for (eye, side) in [(0, 1.0), (4, -1.0)] {
            assert_eq!(rows[eye], [0.0, side, 0.0, 1.0]);
            let looks = row(&rows, eye + 1);
            assert!(looks.abs_diff_eq(Vec3::new(100.0, -side, 0.0).normalize(), 1e-5), "{looks}");
            // Its sideways and up square with the way it looks.
            let (aside, up) = (row(&rows, eye + 2), row(&rows, eye + 3));
            assert!(aside.dot(looks).abs() < 1e-5 && up.dot(looks).abs() < 1e-5 && up.z > 0.99, "{aside} {up}");
        }
    }

    #[test]
    fn an_eyeball_turns_out_by_its_walleye_and_no_further_than_its_reach() {
        // Each turned out by ten degrees from straight ahead.
        let rows = eyes(Vec3::new(1.0e6, 0.0, 0.0), [10.0, 10.0]);
        let (left, right) = (row(&rows, 1), row(&rows, 5));
        assert!((left.y.atan2(left.x).to_degrees() - 10.0).abs() < 0.01 && (right.y.atan2(right.x).to_degrees() + 10.0).abs() < 0.01, "{left} {right}");
        // A target overhead: within 40 degrees of up-ahead of its bone and of down-ahead of it,
        // the eye stops 40 less half a right slope's angle over straight ahead.
        let rows = eyes(Vec3::new(0.0, 1.0, 100.0), [0.0; 2]);
        let looks = row(&rows, 1);
        let over = looks.z.atan2(looks.x).to_degrees();
        assert!((over - (40.0 - 0.5f32.atan().to_degrees())).abs() < 0.01 && looks.y.abs() < 1e-4, "{looks}: {over}");
    }
}
