//! CS2's post-processing of a frame drawn in high range (its map, models and effects), as
//! client.dll's pipeline (`CRenderingPipelineCsgo`, `sub_1811E4110`) runs it at the highest
//! preset, with the constants the map gives each frame ([`crate::shadows::FramePost`]):
//! 1. "Resolve + Build Luminance Histogram" (`CHistogramRenderer`): the 8× light resolved in the
//!    colour buffer's tonemap space, exposed, dithered, into R11G11B10; the auto exposure's
//!    histogram counted alongside ([`crate::exposure`]).
//! 2. "Downsample and BloomThreshold" (`sub_1811FD680`): the quarter-size bright light (and,
//!    with the local contrast, the quarter-size light), what the effects draw into the bloom
//!    alone ("Effects Bloom", [`Glow`]) added to it.
//! 3. "Gaussian Bloom" (`CGaussianBloomBlurRenderer`, its first level skipped): four levels
//!    blurred and combined, each weighted and tinted, into the bloom buffer; the same for the
//!    local contrast's quarter-size light.
//! 4. "PostProcessing" (`CCsgoPostProcessRenderer`): the bloom, local contrast, filmic curve,
//!    screened bloom, colour correction, vignette, fade and gamma into the frame.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::exposure::{Exposure, MIN_LOG, RANGE};
use crate::shadows::{AutoExposure, FramePost, Shadows};

/// The format the frame's light is drawn in.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The samples the frame's light is drawn with: CS2's `msaa_samples` 4 (its High preset's, and
/// the player's own `cs2_video.txt`'s), which every device takes, or 1 as the player sets it
/// ([`set_samples`]).
static SAMPLES: AtomicU32 = AtomicU32::new(4);

/// The samples the frame's light is drawn with ([`SAMPLES`]).
pub fn samples() -> u32 {
    SAMPLES.load(Ordering::Relaxed)
}

/// Sets the samples the frame's light is drawn with: 4 or 1 (any other count is 4). Only before
/// the layer, the effects and [`Post`] are made: every pipeline drawing the light is made for it.
pub fn set_samples(samples: u32) {
    SAMPLES.store(if samples == 1 { 1 } else { 4 }, Ordering::Relaxed);
}

/// The bloom's and local contrast's textures' fraction of the frame (`sub_1811FD680`'s 4,
/// `CCsgoPostProcessRenderer`'s 4), and the effects' bloom's (`sub_1811CD6F0`'s 4).
pub const QUARTER: u32 = 4;
/// The blur's levels: five, less the first `CGaussianBloomBlurRenderer` skips (its quarter-size
/// source is its first level).
const LEVELS: u32 = 4;
/// `r_bloom_tent_filter_radius`.
const TENT_RADIUS: f32 = 3.1;
/// `r_csgo_resolve_dither_bluenoise_amount` (4) / 255.
const DITHER: f32 = 4.0 / 255.0;
/// The dither's noise (`sub_1811C72A0`'s list).
const BLUE_NOISE: &str = "textures/dev/blue_noise_256.vtex";
/// `r_fullscreen_gamma` (rendersystemvulkan's default).
const FULLSCREEN_GAMMA: f32 = 2.2;
/// The most light [`FORMAT`] holds.
const BRIGHTEST: f32 = 65504.0;

/// The light `post.wgsl` shows as each display level under a tonemap
/// ([`FramePost::tonemap`]) and a fullscreen gamma: back through the gamma, the sRGB encoding
/// and Hable's curve (`y (x (A x + B) + D F) = x (A x + C B) + D E` for `x`, the root that is no
/// less than 0), and then through the frame's exposure ([`Levels::exposed`]). The bloom, the
/// local contrast, the colour correction and the vignette are the frame's own look and stay on
/// top.
#[derive(Debug)]
struct Levels {
    tonemap: [[f32; 4]; 3],
    light: [f32; 256],
}

impl Levels {
    fn new(tonemap: [[f32; 4]; 3], gamma: f32) -> Levels {
        let [[_, a, b, c], [d, e, f, white], [to_white, ..]] = tonemap;
        let light = std::array::from_fn(|i| {
            let shown = (i as f32 / 255.0).powf(1.0 / (gamma * 0.454_545_44));
            let linear = if shown <= 0.040_45 { shown / 12.92 } else { ((shown + 0.055) / 1.055).powf(2.4) };
            let y = linear / to_white + e / f;
            let (qa, qb, qc) = (a * (y - 1.0), b * (y - c), d * (f * y - e));
            let x = if qa.abs() < 1e-9 {
                -qc / qb
            } else {
                let root = (qb * qb - 4.0 * qa * qc).max(0.0).sqrt();
                ((-qb + root) / (2.0 * qa)).max((-qb - root) / (2.0 * qa))
            };
            x.clamp(0.0, white) / 2.8
        });
        Levels { tonemap, light }
    }

    /// The levels' light in a frame exposed by the tonemap's bias and the auto exposure's `scale`.
    fn exposed(&self, scale: f32) -> [f32; 256] {
        let exposure = scale * self.tonemap[0][0];
        self.light.map(|light| {
            let light = light / exposure;
            if light.is_finite() { light } else { 0.0 }
        })
    }
}

/// The resolved light's and the bloom's format: CS2's R11G11B10 where the device renders it.
fn resolved_format(device: &wgpu::Device) -> wgpu::TextureFormat {
    if device.features().contains(wgpu::Features::RG11B10UFLOAT_RENDERABLE) { wgpu::TextureFormat::Rg11b10Ufloat } else { wgpu::TextureFormat::Rgba16Float }
}

/// The format the resolve stores the light in: `format` where the device stores it from a
/// compute shader (R11G11B10 is the adapter's own feature), else the high-range format.
fn stored_format(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::TextureFormat {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let _probe = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("cs2 storage probe"),
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::STORAGE_BINDING,
        view_formats: &[],
    });
    if pollster::block_on(scope.pop()).is_none() { format } else { wgpu::TextureFormat::Rgba16Float }
}

/// WGSL's name of a storage format the resolve stores in.
fn storage_name(format: wgpu::TextureFormat) -> &'static str {
    if format == wgpu::TextureFormat::Rg11b10Ufloat { "rg11b10ufloat" } else { "rgba16float" }
}

/// What a frame's effects draw into its bloom alone (CS2's "EffectsBloom" layer,
/// `sub_1811CD6F0`), into [`glow_targets`]: the glow of the shot of the gun in hand, which
/// nothing stands before, and the world's.
#[derive(Debug, Default)]
pub struct Glow {
    pub held: Option<Arc<dyn crate::Draw>>,
    pub world: Option<Arc<dyn crate::Draw>>,
}

/// What [`Glow`] is drawn into: "QuarterResEffectsColor" against "QuarterResDepth", each a
/// [`QUARTER`] of the frame's size.
pub fn glow_targets(device: &wgpu::Device) -> crate::Targets {
    crate::Targets { color: resolved_format(device), depth: crate::mboit::DEPTH, samples: 1 }
}

/// "QuarterResDepth"'s program (`sub_1811D1B10`): the frame's depth prepass brought to the
/// glow's size, the farthest of what a texel stands for.
struct GlowDepth {
    depths: crate::mboit::Depths,
    samplers: crate::vfx::Samplers,
}

impl std::fmt::Debug for GlowDepth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlowDepth").finish_non_exhaustive()
    }
}

/// `post.wgsl`'s view constants.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct View {
    screen: [f32; 4],
    dither: [f32; 4],
    histogram: [f32; 4],
    quarter: [f32; 4],
    fade: [f32; 4],
    misc: [f32; 4],
    /// [`Grade`]: [saturation, black point, 1 / (1 − black point), 0].
    grade: [f32; 4],
    /// Not CS2's: [1 / the frame's width, 1 / its height, 0, 0], the final pass's (the light
    /// drawn at a share of the frame: the render scale).
    frame: [f32; 4],
}

/// Not CS2's: the player's grade of the post-processed frame, before the view's fade: its
/// saturation scaled about each pixel's luminance, then its black point pulled down to black
/// (the CS2 world's colours less faded than CS2 shows them).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grade {
    pub saturation: f32,
    pub black: f32,
}

impl Grade {
    /// CS2's own colours.
    pub const NONE: Grade = Grade { saturation: 1.0, black: 0.0 };
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Constants {
    post: FramePost,
    view: View,
}

/// `bloom.wgsl`'s constants.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Blur {
    texel: [f32; 4],
    combine: [f32; 4],
    combine2: [f32; 4],
    prev_tint: [f32; 4],
    curr_tint: [f32; 4],
    radius: [f32; 4],
    /// The pass's viewport: [width, height, 0, 0].
    extent: [u32; 4],
}

/// A blur pass's tint (`sub_1811F88A0`): none, level `k`'s weight × tint, or the first two's
/// summed (the skipped first level's merged into the first drawn).
#[derive(Clone, Copy)]
enum Tint {
    One,
    Level(usize),
    First,
}

impl Tint {
    fn of(self, post: &FramePost) -> [f32; 4] {
        match self {
            Tint::One => [1.0, 1.0, 1.0, 0.0],
            Tint::Level(k) => post.tints.get(k).copied().unwrap_or_default(),
            Tint::First => std::array::from_fn(|i| post.tints[0][i] + post.tints[1][i]),
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Down,
    Horizontal,
    Vertical,
    Combine,
    Final,
}

/// One of a blur's passes (a dispatch of the bloom's compute pass): its shader, viewport, what
/// it reads and writes, and its constants but the tints.
struct BlurPass {
    kind: Kind,
    viewport: (u32, u32),
    group: wgpu::BindGroup,
    blur: Blur,
    prev: Tint,
    curr: Tint,
}

/// The size-bound textures of a frame: the resolved light, the quarter-size light and effects,
/// the two blurs and the groups reading them.
struct Frame {
    size: (u32, u32),
    resolved: wgpu::TextureView,
    quarter: (u32, u32),
    bright: wgpu::TextureView,
    unthresholded: wgpu::TextureView,
    /// `g_tQuarterResEffectsColor`, the depth its draws are tested against, and whether there is
    /// anything but black in it.
    effects: wgpu::TextureView,
    effects_depth: wgpu::TextureView,
    glowing: Cell<bool>,
    threshold_group: wgpu::BindGroup,
    /// The blurred bright light, and whether there may be anything but black in it.
    bloom: wgpu::TextureView,
    blooming: Cell<bool>,
    blurred: wgpu::TextureView,
    bloom_passes: Vec<BlurPass>,
    contrast_passes: Vec<BlurPass>,
    /// What the blurs' constants were last written for: the levels' tints
    /// ([`FramePost::tints`]), and whether the local contrast's were too.
    blurs: Cell<Option<([[f32; 4]; 5], bool)>>,
}

#[derive(Debug)]
pub struct Post {
    device: wgpu::Device,
    queue: wgpu::Queue,
    shadows: Arc<Shadows>,
    resolved_format: wgpu::TextureFormat,
    /// The resolved light's format ([`stored_format`]).
    stored_format: wgpu::TextureFormat,
    constants: wgpu::Buffer,
    constants_group: wgpu::BindGroup,
    blur_group: wgpu::BindGroup,
    blur_stride: u64,
    resolve_layout: wgpu::BindGroupLayout,
    threshold_layout: wgpu::BindGroupLayout,
    final_layout: wgpu::BindGroupLayout,
    source_layout: wgpu::BindGroupLayout,
    final_pipeline_layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    resolve: wgpu::ComputePipeline,
    threshold: wgpu::RenderPipeline,
    threshold_contrast: wgpu::RenderPipeline,
    blur: [wgpu::ComputePipeline; 5],
    clamp_linear: wgpu::Sampler,
    wrap_point: wgpu::Sampler,
    blue_noise: wgpu::TextureView,
    frame: Mutex<Option<FrameState>>,
    /// The final pass by target format and samples.
    finals: Mutex<HashMap<(wgpu::TextureFormat, u32), wgpu::RenderPipeline>>,
    /// The sniper scope drawn over the post-processed frame ([`Post::set_scope`]).
    scope: Mutex<Scope>,
    /// The flashbang's blinding drawn over that ([`Post::set_flash`]).
    flash: Mutex<Flash>,
    /// The view's depth of field over the resolved light ([`Post::set_dof`]), and the frame's
    /// view ([`Post::prepare`]'s camera: its projection and eye).
    dof: Mutex<Dof>,
    /// What shines into the next frame's bloom ([`Post::set_glow`]), and what it is hidden by
    /// (`None`: it cannot be built, and nothing hides it).
    glow: Mutex<Glow>,
    glow_depth: Mutex<Option<GlowDepth>>,
    camera: Mutex<Option<(glam::Mat4, glam::Vec3)>>,
    exposure: Exposure,
    /// The auto exposure's scale this frame, once asked for ([`Post::display_levels`]): the
    /// resolve's too.
    scale: Mutex<Option<f32>>,
    /// The last tonemap's display levels ([`Post::display_levels`]).
    levels: Mutex<Option<Levels>>,
    /// The scale stays as it is ([`Post::hold_exposure`]).
    exposure_held: AtomicBool,
    /// The frame's passes before its own pass (the depth prepass, the AO proxies).
    passes: crate::aoproxy::Passes,
    /// This frame's water's view of the frame, when water is drawn: its light copied in the
    /// frame's pass ([`Post::copy_frame`]).
    refraction: Mutex<Option<Arc<crate::refraction::Refraction>>>,
    /// `RandomFloat`'s state for the dither's offsets.
    random: AtomicU32,
    /// The player's grade of the frames resolved from now on ([`Post::set_grade`]).
    grade: Mutex<Grade>,
    /// The share of the frame's width and height the light is drawn at ([`Post::set_render_scale`];
    /// an `f32`'s bits).
    render_scale: AtomicU32,
}

/// The sniper scope's layer by the format and samples it draws into (`None` when it cannot be
/// built: not retried) and what it is drawn with, while the player is scoped.
#[derive(Debug, Default)]
struct Scope {
    params: Option<crate::scope::Params>,
    passes: HashMap<(wgpu::TextureFormat, u32), Option<crate::scope::Pass>>,
}

/// The flashbang's layer and what it is drawn with, while the player is flashed.
#[derive(Debug, Default)]
struct Flash {
    params: Option<crate::flash::Params>,
    pass: Option<crate::flash::Pass>,
}

/// The depth of field's passes (built with its first frame) and the lens, while a view has one.
#[derive(Debug, Default)]
struct Dof {
    lens: Option<crate::dof::Lens>,
    pass: Option<crate::dof::Pass>,
}

/// [`Frame`] behind a debug-printable wrapper.
struct FrameState(Frame);

impl std::fmt::Debug for FrameState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({:?})", self.0.size)
    }
}

/// The blur passes most frames record (two blurs of [`LEVELS`] levels: a downsample and two
/// blurs per level, a combine per level but the last).
const MAX_BLURS: u64 = 2 * (LEVELS as u64 * 4);

impl Post {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, shadows: Arc<Shadows>) -> Post {
        let samples = samples();
        let glow_depth = crate::mboit::Depths::new(device, &mut crate::vfx::Library::new(), samples, &[QUARTER]).map(|depths| GlowDepth { depths, samplers: Default::default() });
        let resolved_format = resolved_format(device);
        let stored_format = stored_format(device, resolved_format);
        let (source_type, load) = if samples > 1 { ("texture_multisampled_2d<f32>", "textureLoad(source, p, s)") } else { ("texture_2d<f32>", "textureLoad(source, p, 0)") };
        let code = shader!("post.wgsl")
            .replace("SOURCE_TYPE", source_type)
            .replace("SOURCE_LOAD", load)
            .replace("SAMPLES", &format!("{samples}"))
            .replace("RESOLVED_FORMAT", storage_name(stored_format));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 post"), source: wgpu::ShaderSource::Wgsl(code.into()) });
        let bloom_code = shader!("bloom.wgsl").replace("BLOOM_FORMAT", storage_name(stored_format));
        let bloom_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 bloom"), source: wgpu::ShaderSource::Wgsl(bloom_code.into()) });
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let texture = |binding: u32, view_dimension: wgpu::TextureViewDimension, multisampled: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: !multisampled }, view_dimension, multisampled },
            count: None,
        };
        let d2 = wgpu::TextureViewDimension::D2;
        let sampler = |binding: u32| wgpu::BindGroupLayoutEntry { binding, visibility: fragment, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None };
        let uniform = |dynamic: bool, size: usize| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: fragment | wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: dynamic, min_binding_size: wgpu::BufferSize::new(size as u64) },
            count: None,
        };
        let layout = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries });
        let constants_layout = layout("cs2 post constants", &[uniform(false, size_of::<Constants>())]);
        let blur_layout = layout("cs2 bloom constants", &[uniform(true, size_of::<Blur>())]);
        let compute = |entry: wgpu::BindGroupLayoutEntry| wgpu::BindGroupLayoutEntry { visibility: wgpu::ShaderStages::COMPUTE, ..entry };
        let resolve_layout = layout(
            "cs2 resolve",
            &[
                compute(texture(0, d2, samples > 1)),
                compute(texture(1, d2, false)),
                compute(sampler(2)),
                compute(wgpu::BindGroupLayoutEntry { binding: 3, visibility: fragment, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None }, count: None }),
                compute(wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: fragment,
                    ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: stored_format, view_dimension: d2 },
                    count: None,
                }),
            ],
        );
        let threshold_layout = layout("cs2 bloom threshold", &[texture(0, d2, false), texture(1, d2, false), sampler(2)]);
        let final_layout = layout("cs2 post process", &[texture(0, d2, false), texture(1, d2, false), texture(2, d2, false), texture(3, wgpu::TextureViewDimension::D3, false), sampler(4)]);
        let source_layout = layout(
            "cs2 bloom source",
            &[
                compute(texture(0, d2, false)),
                compute(texture(1, d2, false)),
                compute(wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: fragment,
                    ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: stored_format, view_dimension: d2 },
                    count: None,
                }),
            ],
        );
        let pipeline_layout = |label: &str, groups: &[&wgpu::BindGroupLayout]| {
            let groups: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().map(|g| Some(*g)).collect();
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &groups, immediate_size: 0 })
        };
        let resolve_pipeline_layout = pipeline_layout("cs2 resolve", &[&constants_layout, &resolve_layout]);
        let threshold_pipeline_layout = pipeline_layout("cs2 bloom threshold", &[&constants_layout, &threshold_layout]);
        let final_pipeline_layout = pipeline_layout("cs2 post process", &[&constants_layout, &final_layout]);
        let blur_pipeline_layout = pipeline_layout("cs2 bloom", &[&blur_layout, &source_layout]);
        let target = |format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>| Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL });
        let one = [target(resolved_format, None)];
        let resolve = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("cs2 resolve + luminance histogram"),
            layout: Some(&resolve_pipeline_layout),
            module: &shader,
            entry_point: Some("cs_resolve"),
            compilation_options: Default::default(),
            cache: None,
        });
        let threshold = full_pipeline(device, (&threshold_pipeline_layout, &shader), "fs_threshold", &one, 1);
        let threshold_contrast = full_pipeline(device, (&threshold_pipeline_layout, &shader), "fs_threshold_contrast", &[target(resolved_format, None), target(resolved_format, None)], 1);
        let blur = ["cs_down", "cs_blur_h", "cs_blur_v", "cs_combine", "cs_final"].map(|entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&blur_pipeline_layout),
                module: &bloom_shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let blur_stride = (size_of::<Blur>() as u64).div_ceil(alignment) * alignment;
        let constants = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cs2 post constants"),
            size: blur_stride * MAX_BLURS + size_of::<Constants>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let constants_offset = blur_stride * MAX_BLURS;
        let constants_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 post constants"),
            layout: &constants_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &constants, offset: constants_offset, size: wgpu::BufferSize::new(size_of::<Constants>() as u64) }) }],
        });
        let blur_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 bloom constants"),
            layout: &blur_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &constants, offset: 0, size: wgpu::BufferSize::new(size_of::<Blur>() as u64) }) }],
        });
        let clamp_linear = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("cs2 post"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, mipmap_filter: wgpu::MipmapFilterMode::Linear, ..Default::default() });
        let wrap_point = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cs2 blue noise"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            ..Default::default()
        });
        let mut textures = crate::vfx::textures::Textures::new(device);
        let blue_noise = match cs2_assets::package() {
            Ok(vpk) => textures.get(device, queue, &vpk, BLUE_NOISE, false),
            Err(e) => {
                log::warn!("CS2 post-processing: {BLUE_NOISE}: {e}");
                None
            }
        };
        // Without the noise, its middle grey: no dither.
        let blue_noise = blue_noise.unwrap_or_else(|| textures.solid(device, queue, [128, 128, 128, 255], false));
        let passes = crate::aoproxy::Passes::new(device, queue, Arc::clone(&shadows), samples);
        Post {
            device: device.clone(),
            queue: queue.clone(),
            shadows,
            resolved_format,
            stored_format,
            constants,
            constants_group,
            blur_group,
            blur_stride,
            resolve_layout,
            threshold_layout,
            final_layout,
            source_layout,
            final_pipeline_layout,
            shader,
            resolve,
            threshold,
            threshold_contrast,
            blur,
            clamp_linear,
            wrap_point,
            blue_noise,
            frame: Mutex::new(None),
            finals: Mutex::new(HashMap::new()),
            scope: Mutex::new(Scope::default()),
            flash: Mutex::new(Flash::default()),
            dof: Mutex::new(Dof::default()),
            glow: Mutex::new(Glow::default()),
            glow_depth: Mutex::new(glow_depth.map_err(|e| log::warn!("CS2 effects' bloom: {e}")).ok()),
            camera: Mutex::new(None),
            exposure: Exposure::new(device),
            scale: Mutex::new(None),
            levels: Mutex::new(None),
            exposure_held: AtomicBool::new(false),
            passes,
            refraction: Mutex::new(None),
            random: AtomicU32::new(0x9E37_79B9),
            grade: Mutex::new(Grade::NONE),
            render_scale: AtomicU32::new(1.0f32.to_bits()),
        }
    }

    /// Records the frame's passes before its own pass (the frame seen by `camera`): the depth
    /// prepass and the AO proxies ([`crate::aoproxy`]), the water's depth where it is drawn.
    pub fn prepare(&self, encoder: &mut wgpu::CommandEncoder, camera: &crate::Camera) {
        *self.camera.lock().unwrap_or_else(PoisonError::into_inner) = Some((camera.view_proj, camera.eye));
        let refraction = self.passes.record(encoder, camera, (camera.size.0.max(1), camera.size.1.max(1)));
        *self.refraction.lock().unwrap_or_else(PoisonError::into_inner) = refraction;
    }

    /// The frame's depth prepass [`Post::prepare`] drew ([`crate::aoproxy::Passes::prepass`]),
    /// for the frame's pass to test against.
    pub fn prepass(&self) -> Option<wgpu::TextureView> {
        self.passes.prepass()
    }

    /// Records the copy of the frame's light drawn so far (`light`, [`samples`] samples)
    /// into the water's view of the frame, when water is drawn this frame.
    pub fn copy_frame(&self, encoder: &mut wgpu::CommandEncoder, light: &wgpu::TextureView) {
        if let Some(r) = self.refraction.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            r.copy(encoder, light, samples());
        }
    }

    /// Records the post-processing of `light` (the frame's light, [`samples`] samples) into
    /// `target` (`format`, `samples` samples).
    pub fn resolve(&self, encoder: &mut wgpu::CommandEncoder, light: &wgpu::TextureView, target: &wgpu::TextureView, format: wgpu::TextureFormat, samples: u32) {
        let size = light.texture().size();
        let size = (size.width.max(1), size.height.max(1));
        let (post, auto, lut) = self.shadows.post();
        let mut frame = self.frame.lock().unwrap_or_else(PoisonError::into_inner);
        if frame.as_ref().is_none_or(|f| f.0.size != size) {
            *frame = Some(FrameState(self.frame(size)));
        }
        let Some(FrameState(f)) = frame.as_ref() else { return };
        let contrast = post.contrast[1][1] > 0.5;
        // This frame's constants: the auto exposure's scale from the averages read back so far
        // (the one the display levels' light was given by, where it was asked for).
        let scale = self.scale.lock().unwrap_or_else(PoisonError::into_inner).take().unwrap_or_else(|| self.exposure.scale(auto, self.exposure_held.load(Ordering::Relaxed)));
        let (qw, qh) = (f.quarter.0 as f32, f.quarter.1 as f32);
        let noise = self.blue_noise.texture().width().max(1) as f32;
        let view = View {
            screen: [scale, 1.0 / size.0 as f32, 1.0 / size.1 as f32, 0.0],
            dither: [self.random(), self.random(), 1.0 / noise, DITHER],
            histogram: [MIN_LOG, 1.0 / RANGE, 0.0, 0.0],
            quarter: [1.0, 1.0, (qw - 0.5) / qw, (qh - 0.5) / qh],
            // No view fade (the view's `g_vViewFadeColor`).
            fade: [0.0; 4],
            misc: [0.0, FULLSCREEN_GAMMA, 1.0, 1.0],
            grade: {
                let g = *self.grade.lock().unwrap_or_else(PoisonError::into_inner);
                let black = g.black.clamp(0.0, 0.9);
                [g.saturation.max(0.0), black, 1.0 / (1.0 - black), 0.0]
            },
            frame: {
                let t = target.texture().size();
                [1.0 / t.width.max(1) as f32, 1.0 / t.height.max(1) as f32, 0.0, 0.0]
            },
        };
        self.queue.write_buffer(&self.constants, self.blur_stride * MAX_BLURS, bytemuck::bytes_of(&Constants { post, view }));
        let passes: Vec<&BlurPass> = f.bloom_passes.iter().chain(f.contrast_passes.iter().filter(|_| contrast)).collect();
        if f.blurs.replace(Some((post.tints, contrast))) != Some((post.tints, contrast)) {
            for (k, pass) in passes.iter().enumerate() {
                let blur = Blur { prev_tint: pass.prev.of(&post), curr_tint: pass.curr.of(&post), ..pass.blur };
                self.queue.write_buffer(&self.constants, self.blur_stride * k as u64, bytemuck::bytes_of(&blur));
            }
        }
        // 1. The resolve and the histogram (whose average nothing asks for where the exposure has
        // one scale alone).
        let adapts = auto.min != auto.max || auto.compensation > 0.0;
        if adapts {
            self.exposure.clear(encoder);
        }
        let resolve_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 resolve"),
            layout: &self.resolve_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(light) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.blue_noise) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.wrap_point) },
                wgpu::BindGroupEntry { binding: 3, resource: self.exposure.bins().as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&f.resolved) },
            ],
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("cs2 resolve + luminance histogram"), timestamp_writes: None });
            pass.set_pipeline(&self.resolve);
            pass.set_bind_group(0, &self.constants_group, &[]);
            pass.set_bind_group(1, &resolve_group, &[]);
            pass.dispatch_workgroups(size.0.div_ceil(16), size.1.div_ceil(16), 1);
        }
        if adapts {
            self.exposure.average(encoder, size);
        }
        // The view's depth of field over the resolved light: what follows reads the blurred.
        let blurred = {
            let mut dof = self.dof.lock().unwrap_or_else(PoisonError::into_inner);
            let camera = *self.camera.lock().unwrap_or_else(PoisonError::into_inner);
            match (dof.lens, self.passes.prepass(), camera) {
                (Some(lens), Some(depth), Some(camera)) => {
                    let depth = depth.texture().create_view(&wgpu::TextureViewDescriptor { aspect: wgpu::TextureAspect::DepthOnly, ..Default::default() });
                    let pass = dof.pass.get_or_insert_with(|| crate::dof::Pass::new(&self.device, self.resolved_format, crate::post::samples()));
                    Some(pass.draw(&self.device, &self.queue, encoder, &f.resolved, &depth, camera, &lens, size))
                }
                _ => None,
            }
        };
        let light = blurred.as_ref().unwrap_or(&f.resolved);
        let blurred_threshold = blurred.as_ref().map(|light| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cs2 bloom threshold"),
                layout: &self.threshold_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(light) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&f.effects) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.clamp_linear) },
                ],
            })
        });
        // 2. The quarter-size bright light (and light, for the local contrast), with what the
        // effects draw into it. (Over the engine's world no light of the frame's own is past the
        // threshold: with nothing drawn into it either the bloom is black, and stays so.)
        let glows = self.draw_glow(encoder, f);
        let blooms = glows || BRIGHTEST * scale * post.threshold[1] + post.threshold[0] > 0.0;
        let blurs = f.blooming.replace(blooms) || blooms || contrast;
        if blurs {
            let targets: &[&wgpu::TextureView] = if contrast { &[&f.bright, &f.unthresholded] } else { &[&f.bright] };
            let mut pass = begin(encoder, "cs2 downsample and bloom threshold", targets, false);
            pass.set_pipeline(if contrast { &self.threshold_contrast } else { &self.threshold });
            pass.set_bind_group(0, &self.constants_group, &[]);
            pass.set_bind_group(1, blurred_threshold.as_ref().unwrap_or(&f.threshold_group), &[]);
            pass.draw(0..3, 0..1);
        }
        // 3. The bloom's blur, and the local contrast's: one compute pass, a dispatch each.
        if blurs && !passes.is_empty() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("cs2 gaussian bloom"), timestamp_writes: None });
            for (k, p) in passes.iter().enumerate() {
                pass.set_pipeline(&self.blur[p.kind as usize]);
                pass.set_bind_group(0, &self.blur_group, &[(self.blur_stride * k as u64) as u32]);
                pass.set_bind_group(1, &p.group, &[]);
                pass.dispatch_workgroups(p.viewport.0.div_ceil(8), p.viewport.1.div_ceil(8), 1);
            }
        }
        // 4. The post-processing into the frame.
        let final_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 post process"),
            layout: &self.final_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(light) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&f.bloom) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&f.blurred) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&lut) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.clamp_linear) },
            ],
        });
        // While flashed, what the frame would be goes into the frame the flash's layer reads,
        // which then draws the target.
        let mut flash = self.flash.lock().unwrap_or_else(PoisonError::into_inner);
        let Flash { params: flash_params, pass: flash_pass } = &mut *flash;
        if flash_pass.as_ref().is_none_or(|p| !p.fits(format, samples)) {
            *flash_pass = Some(crate::flash::Pass::new(&self.device, format, samples));
        }
        let flashed = flash_params.as_ref().zip(flash_pass.as_mut()).and_then(|(params, layer)| {
            let fresh = layer.prepare(&self.device, size);
            let layer = &*layer;
            layer.input().map(|input| (params, layer, input, fresh))
        });
        let (target, samples, last) = match flashed {
            Some((.., input, _)) => (input, 1, target),
            None => (target, samples, target),
        };
        // While scoped, the post-processing goes into the frame the scope's layer reads
        // ("postprocess_target"), which then draws that target. The layer is built with the
        // first frame, not the first zoom (one for each count of samples it draws into).
        let mut scope = self.scope.lock().unwrap_or_else(PoisonError::into_inner);
        let Scope { params, passes: scope_passes } = &mut *scope;
        let scope_pass = scope_passes.entry((format, samples)).or_insert_with(|| crate::scope::Pass::new(&self.device, format, samples));
        let scoped = params.as_ref().zip(scope_pass.as_mut()).and_then(|(params, layer)| {
            layer.prepare(&self.device, &self.queue, size);
            let layer = &*layer;
            layer.input().map(|input| (params, layer, input))
        });
        let (into, into_samples) = scoped.map_or((target, samples), |(.., input)| (input, 1));
        let mut finals = self.finals.lock().unwrap_or_else(PoisonError::into_inner);
        let pipeline = finals.entry((format, into_samples)).or_insert_with(|| {
            full_pipeline(&self.device, (&self.final_pipeline_layout, &self.shader), "fs_post", &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })], into_samples)
        });
        {
            let mut pass = begin(encoder, "cs2 post processing", &[into], false);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.constants_group, &[]);
            pass.set_bind_group(1, &final_group, &[]);
            pass.draw(0..3, 0..1);
        }
        if let Some((params, layer, _)) = scoped {
            layer.draw(&self.queue, encoder, target, params);
        }
        if let Some((params, layer, _, fresh)) = flashed {
            layer.draw(&self.queue, encoder, last, params, fresh);
        }
    }

    /// Records what the effects draw into the frame's bloom, over black ("EffectsBloom"), hidden
    /// by what the frame's depth holds; whether there is any.
    fn draw_glow(&self, encoder: &mut wgpu::CommandEncoder, f: &Frame) -> bool {
        let Glow { held, world } = std::mem::take(&mut *self.glow.lock().unwrap_or_else(PoisonError::into_inner));
        if held.is_none() && world.is_none() {
            // (What the last frame drew, away.)
            if f.glowing.replace(false) {
                drop(begin(encoder, "EffectsBloom", &[&f.effects], false));
            }
            return false;
        }
        f.glowing.set(true);
        let mut hidden = false;
        if world.is_some()
            && let (Some(depth), Some(GlowDepth { depths, samplers })) = (self.passes.prepass(), self.glow_depth.lock().unwrap_or_else(PoisonError::into_inner).as_mut())
        {
            for groups in depths.bind(&self.device, samplers, &depth, [f.quarter]) {
                depths.record(encoder, 0, &groups, &f.effects_depth, None);
                hidden = true;
            }
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("EffectsBloom"),
            color_attachments: &[crate::mboit::attached(&f.effects, Some(wgpu::Color::BLACK))],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &f.effects_depth,
                depth_ops: Some(wgpu::Operations { load: if hidden { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(1.0) }, store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let (w, h) = (f.quarter.0 as f32, f.quarter.1 as f32);
        // The gun in hand's at the near plane: before all the world.
        for (draw, far) in [(world, 1.0), (held, 0.0)] {
            if let Some(draw) = draw {
                pass.set_viewport(0.0, 0.0, w, h, 0.0, far);
                draw.draw(&mut pass);
            }
        }
        true
    }

    /// What shines into the bloom of the next frame resolved alone.
    pub fn set_glow(&self, glow: Glow) {
        *self.glow.lock().unwrap_or_else(PoisonError::into_inner) = glow;
    }

    /// The view's depth of field over the frames resolved from now on ([`crate::dof`]), or none.
    pub fn set_dof(&self, lens: Option<crate::dof::Lens>) {
        self.dof.lock().unwrap_or_else(PoisonError::into_inner).lens = lens;
    }

    /// The flashbang's blinding over the frames resolved from now on ([`crate::flash`]), or
    /// none.
    pub fn set_flash(&self, params: Option<crate::flash::Params>) {
        self.flash.lock().unwrap_or_else(PoisonError::into_inner).params = params;
    }

    /// The sniper scope over the frames resolved from now on ([`crate::scope`]), or none.
    pub fn set_scope(&self, params: Option<crate::scope::Params>) {
        self.scope.lock().unwrap_or_else(PoisonError::into_inner).params = params;
    }

    /// The player's grade of the frames resolved from now on ([`Grade::NONE`]: CS2's colours).
    pub fn set_grade(&self, grade: Grade) {
        *self.grade.lock().unwrap_or_else(PoisonError::into_inner) = grade;
    }

    /// Holds the auto exposure's scale as it is from now on, or lets it adapt again: a light the
    /// player turns on to see by (the night vision's) would be adapted away.
    pub fn hold_exposure(&self, held: bool) {
        self.exposure_held.store(held, Ordering::Relaxed);
    }

    /// The share of the frame's width and height the light is drawn at from now on (the
    /// player's render scale, a quarter to all of it); the resolve brings it to the frame's.
    pub fn set_render_scale(&self, scale: f32) {
        let scale = if scale.is_finite() { scale.clamp(0.25, 1.0) } else { 1.0 };
        self.render_scale.store(scale.to_bits(), Ordering::Relaxed);
    }

    /// [`Post::set_render_scale`]'s share.
    pub fn render_scale(&self) -> f32 {
        f32::from_bits(self.render_scale.load(Ordering::Relaxed))
    }

    /// The light this frame's post-processing shows as each display level (0, 1/255 … 1 of a
    /// channel): its exposure, filmic curve and gamma undone ([`Levels`]), for what is
    /// drawn into the frame in display colours (the engine's own draws) to come out as drawn.
    /// Asked after the frame's draws were uploaded (their constants are this frame's).
    pub fn display_levels(&self) -> [f32; 256] {
        let (post, auto, _) = self.shadows.post();
        let scale = self.exposure.scale(auto, self.exposure_held.load(Ordering::Relaxed));
        *self.scale.lock().unwrap_or_else(PoisonError::into_inner) = Some(scale);
        let mut levels = self.levels.lock().unwrap_or_else(PoisonError::into_inner);
        match levels.as_ref().filter(|l| l.tonemap == post.tonemap) {
            Some(levels) => levels.exposed(scale),
            None => levels.insert(Levels::new(post.tonemap, FULLSCREEN_GAMMA)).exposed(scale),
        }
    }

    /// A frame's draw for a frame no map's post-processing volume reaches: CS2's
    /// post-processing without a volume.
    pub fn without_volume(&self) -> Arc<dyn crate::Draw> {
        Arc::new(NoVolume(Arc::clone(&self.shadows)))
    }

    /// `RandomFloat` in [0, 1) (xorshift).
    fn random(&self) -> f32 {
        let mut x = self.random.load(Ordering::Relaxed);
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.random.store(x, Ordering::Relaxed);
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    /// The textures and passes of a frame of `size`.
    fn frame(&self, size: (u32, u32)) -> Frame {
        let device = &self.device;
        let format = self.resolved_format;
        let resolved = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("cs2 resolved light"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.stored_format,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let quarter = ((size.0 / QUARTER).max(1), (size.1 / QUARTER).max(1));
        let bright = quarter_texture(device, "cs2 quarter-size bright light", quarter, format, 1);
        let unthresholded = quarter_texture(device, "cs2 quarter-size light", quarter, format, 1);
        // `g_tQuarterResEffectsColor`: what the effects drawn at a quarter of the size add to the
        // bright light ([`Post::draw_glow`]).
        let effects = quarter_texture(device, "cs2 quarter-size effects", quarter, format, 1);
        let effects_depth = crate::mboit::target(device, quarter, "cs2 quarter-size effects' depth", glow_targets(device).depth).create_view(&Default::default());
        let threshold_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 bloom threshold"),
            layout: &self.threshold_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&resolved) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&effects) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.clamp_linear) },
            ],
        });
        let (bloom, bloom_passes) = self.blur_passes(&bright, quarter, "cs2 bloom");
        let (blurred, contrast_passes) = self.blur_passes(&unthresholded, quarter, "cs2 local contrast blur");
        Frame { size, resolved, quarter, bright, unthresholded, effects, effects_depth, glowing: Cell::new(false), threshold_group, bloom, blooming: Cell::new(true), blurred, bloom_passes, contrast_passes, blurs: Cell::new(None) }
    }

    /// `CGaussianBloomBlurRenderer`'s passes over `source` (`quarter` in size) into a new output
    /// of its size: per level, its first level copied from the source and each next one taken
    /// down from the one above, blurred across into the output and back down into the level;
    /// then each level from the second smallest up blended with the tented smaller one (into a
    /// second chain: a dispatch reads what it does not write), the output the first level plus
    /// the second box filtered.
    fn blur_passes(&self, source: &wgpu::TextureView, quarter: (u32, u32), label: &str) -> (wgpu::TextureView, Vec<BlurPass>) {
        let device = &self.device;
        let stored = |mips: u32| storage_texture(device, label, quarter, self.stored_format, mips);
        let output = stored(1);
        let possible = 32 - quarter.0.max(quarter.1).leading_zeros();
        let levels = LEVELS.min(possible);
        if levels < 2 {
            return (output, Vec::new());
        }
        let mips = |view: &wgpu::TextureView| {
            let texture = view.texture().clone();
            move |k: u32| texture.create_view(&wgpu::TextureViewDescriptor { base_mip_level: k, mip_level_count: Some(1), ..Default::default() })
        };
        let (chain, combined) = (stored(levels), stored(levels));
        let (mip, combined) = (mips(&chain), mips(&combined));
        let dims = |k: u32| (((quarter.0 >> k).max(1)) as f32, ((quarter.1 >> k).max(1)) as f32);
        let group = |a: &wgpu::TextureView, b: &wgpu::TextureView, target: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.source_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(a) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(b) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(target) },
                ],
            })
        };
        let (ow, oh) = (quarter.0 as f32, quarter.1 as f32);
        let mut passes = Vec::new();
        let pass = |kind: Kind, viewport: (u32, u32), group: wgpu::BindGroup, blur: Blur, prev: Tint, curr: Tint| BlurPass {
            kind,
            viewport,
            group,
            blur: Blur { extent: [viewport.0, viewport.1, 0, 0], ..blur },
            prev,
            curr,
        };
        for k in 0..levels {
            let level = mip(k);
            let (w, h) = dims(k);
            let viewport = (quarter.0 >> k, quarter.1 >> k);
            let (vw, vh) = (viewport.0 as f32, viewport.1 as f32);
            if k == 0 {
                // The quarter-size source as the first level, read at its texel halved.
                let texel = [1.0 / (2.0 * ow), 1.0 / (2.0 * oh), vw - 0.5, vh - 0.5];
                passes.push(pass(Kind::Down, viewport, group(source, source, &level), Blur { texel, ..Blur::default() }, Tint::One, Tint::One));
            } else {
                let (pw, ph) = dims(k - 1);
                let above = mip(k - 1);
                passes.push(pass(Kind::Down, viewport, group(&above, &above, &level), Blur { texel: [1.0 / pw, 1.0 / ph, w, h], ..Blur::default() }, Tint::One, Tint::One));
            }
            passes.push(pass(Kind::Horizontal, viewport, group(&level, &level, &output), Blur { texel: [1.0 / w, 1.0 / h, vw - 0.5, vh - 0.5], ..Blur::default() }, Tint::One, Tint::One));
            passes.push(pass(Kind::Vertical, viewport, group(&output, &output, &level), Blur { texel: [1.0 / ow, 1.0 / oh, vw - 0.5, vh - 0.5], ..Blur::default() }, Tint::One, Tint::One));
        }
        let top = levels as usize - 2;
        let radius = [TENT_RADIUS, 0.0, 0.0, 0.0];
        for j in (0..=top).rev() {
            let (w, h) = dims(j as u32);
            let (sw, sh) = dims(j as u32 + 1);
            let viewport = (quarter.0 >> j, quarter.1 >> j);
            let combine = [1.0 / w, 1.0 / h, ((viewport.0 >> 1) as f32 - 0.5) / sw, ((viewport.1 >> 1) as f32 - 0.5) / sh];
            // The smallest level as it is, the others as combined.
            let smaller = if j == top { mip(j as u32 + 1) } else { combined(j as u32 + 1) };
            if j > 0 {
                let prev = if j == top { Tint::Level(j + 2) } else { Tint::One };
                passes.push(pass(Kind::Combine, viewport, group(&smaller, &mip(j as u32), &combined(j as u32)), Blur { combine, radius, ..Blur::default() }, prev, Tint::Level(j + 1)));
            } else {
                let combine2 = [1.0 / w, 1.0 / h, (viewport.0 as f32 - 0.5) / w, (viewport.1 as f32 - 0.5) / h];
                passes.push(pass(Kind::Final, viewport, group(&smaller, &mip(0), &output), Blur { combine, combine2, radius, ..Blur::default() }, Tint::One, Tint::First));
            }
        }
        (output, passes)
    }
}

/// A frame without a map: CS2's post-processing without a volume, but for the bloom of what the
/// effects draw into it alone ([`Glow`]), and none of a map's sun cascades or per-pixel lights
/// (else the last map frame's stay bound, cast from where the eye was then).
#[derive(Debug)]
struct NoVolume(Arc<Shadows>);

impl crate::Draw for NoVolume {
    fn upload(&self, write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {
        self.0.set_post(&crate::map::frame_post(&crate::map::Post { bloom: crate::map::Bloom::OF_EFFECTS, ..Default::default() }), AutoExposure::default(), None);
        self.0.upload(&crate::shadows::Cascades::off(), write);
        self.0.upload_lights(&[], &[], write);
    }

    fn draw(&self, _pass: &mut wgpu::RenderPass<'_>) {}
}

/// A texture of `size` (its view), `mips` levels, written by compute and read.
fn storage_texture(device: &wgpu::Device, label: &str, (width, height): (u32, u32), format: wgpu::TextureFormat, mips: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// A texture of `size` (its view), `mips` levels, drawn into and read.
fn quarter_texture(device: &wgpu::Device, label: &str, (width, height): (u32, u32), format: wgpu::TextureFormat, mips: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn full_pipeline(device: &wgpu::Device, (layout, shader): (&wgpu::PipelineLayout, &wgpu::ShaderModule), entry: &str, targets: &[Option<wgpu::ColorTargetState>], samples: u32) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(layout),
        vertex: wgpu::VertexState { module: shader, entry_point: Some("vs_full"), compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState { module: shader, entry_point: Some(entry), compilation_options: Default::default(), targets }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
        multiview_mask: None,
        cache: None,
    })
}

/// A pass drawing into `targets`, cleared to black or (`load`) kept.
fn begin<'a>(encoder: &'a mut wgpu::CommandEncoder, label: &str, targets: &[&wgpu::TextureView], load: bool) -> wgpu::RenderPass<'a> {
    let load = if load { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(wgpu::Color::BLACK) };
    let attachments: Vec<Option<wgpu::RenderPassColorAttachment<'_>>> =
        targets.iter().map(|view| Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })).collect();
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some(label), color_attachments: &attachments, depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `post.wgsl`'s exposure, curve, sRGB and gamma on a channel of light (no bloom, local
    /// contrast, colour correction or vignette).
    fn shown(tonemap: &[[f32; 4]; 3], scale: f32, gamma: f32, light: f32) -> f32 {
        let [[bias, a, b, c], [d, e, f, white], [to_white, ..]] = *tonemap;
        let x = (light * scale * bias * 2.8).min(white);
        let curve = ((x * (x * a + c * b) + d * e) / (x * (x * a + b) + d * f) - e / f) * to_white;
        let srgb = if curve <= 0.003_130_8 { curve * 12.92 } else { curve.powf(0.416_666_66) * 1.055 - 0.055 };
        srgb.powf(gamma * 0.454_545_44)
    }

    #[test]
    fn over_the_engines_world_only_what_the_effects_draw_blooms_and_as_in_cs2s() {
        let of = |bloom| crate::map::frame_post(&crate::map::Post { bloom, ..Default::default() });
        let (engine, cs2) = (of(crate::map::Bloom::OF_EFFECTS), of(crate::map::Bloom::USUAL));
        let past = |post: &FramePost, light: f32| light * post.threshold[1] + post.threshold[0] > 0.0;
        assert!(!past(&engine, BRIGHTEST) && past(&cs2, 2.0), "no light of the frame's own is bright enough");
        assert_eq!((engine.bloom, engine.tints), (cs2.bloom, cs2.tints), "the effects' glow is as strong");
        assert_ne!(engine.tints[0], [0.0; 4], "and there is some");
    }

    #[test]
    fn the_display_levels_light_is_shown_as_those_levels() {
        // Hable's own constants to a white point of 11.2, half a stop of bias.
        let curve = |x: f32| (x * (x * 0.15 + 0.1 * 0.5) + 0.2 * 0.02) / (x * (x * 0.15 + 0.5) + 0.2 * 0.3) - 0.02 / 0.3;
        let tonemap = [[1.414, 0.15, 0.5, 0.1], [0.2, 0.02, 0.3, 11.2], [1.0 / curve(11.2), 0.0, 0.0, 0.0]];
        for (scale, gamma) in [(1.0, 2.2), (0.37, 2.2), (4.0, 2.4)] {
            let levels = Levels::new(tonemap, gamma).exposed(scale);
            assert_eq!(levels[0], 0.0, "black is no light");
            for (i, light) in levels.iter().enumerate() {
                let back = shown(&tonemap, scale, gamma, *light) * 255.0;
                assert!((back - i as f32).abs() < 0.05, "level {i} at scale {scale}: light {light} shows as {back}");
            }
            assert!(levels.windows(2).all(|w| w[1] > w[0]), "brighter levels are more light");
        }
    }
}
