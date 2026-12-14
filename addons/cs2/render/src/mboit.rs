//! CS2's moment-based order-independent transparency (MBOIT) for its world particles
//! (client.dll: `r_csgo_mboit` 1, six moments, `r_csgo_mixed_resolution_particles` 1 at
//! `r_csgo_mixed_resolution_particles_scale` 2):
//!
//! - its targets as `sub_1811EF020` makes them (`MBOIT_B0` R32F, `MBOIT_B` RG32F,
//!   `MBOIT_B_EXTRA` RGBA32F, `MBOIT_OUTPUT` RGBA16F), at the frame's size and at the mixed
//!   resolution;
//! - the depths they test against, by `downsample_depth`: the frame's resolved
//!   (`sub_1811E70E0` "Depth Resolve": the farthest of its samples) and `HalfResDepth`
//!   (`sub_1811E1120` "DownsampleDepth": `r_csgo_mixed_resolution_particles_minmax` 0, the
//!   farthest of each 2×2), both of rendersystem's format 42 (D24S8);
//! - each pass (`sub_181214970`: the moments, then the light, cleared and added) at the frame's
//!   size, then at the mixed resolution ("Translucent 1/2", `sub_1811E0400`), its result added
//!   into the frame's size by `mboit_mixed_combine` (`sub_1811DCD80`: the moments, `D_LOW_HI`,
//!   `sub_1811DEA90`; the light, `D_LOW_HI_OUTPUT`, `sub_1811DBBD0`; both ONE, ONE); after
//!   the moments, the frame's moments brought down to the mixed resolution for its light
//!   ("MBOIT Downsample", `D_HI_LOW`, `sub_1811DCF80`);
//! - the smokes' passes in each (client `sub_1811D55A0`, `r_csgo_smoke_fullres_pass` 1,
//!   `r_csgo_volume_mboit_optimization` 1): at a quarter, at half and at the frame's size
//!   ("MBOIT(k) Smoke 1/4", "… 1/2", "… Full"), each after its mask, the smaller laid into the
//!   larger;
//! - `mboitfinal` (`MboitFinalPass`, `sub_1811DD3F0`) laying the light over the frame.

use std::sync::{Arc, Mutex, PoisonError};

use cs2_assets::vfxeval::Value;
use wgpu::util::DeviceExt;

use crate::vfx::bind::Sources;
use crate::vfx::{Combos, Library, Pipe, Samplers, Shader, Target, aligned_block};

/// The targets' formats (rendersystem's image formats 17, 34, 19, 15).
pub const ZEROTH: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
pub const MOMENTS: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;
pub const EXTRA: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
pub const OUTPUT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The depths the passes test against (rendersystem's format 42, Vulkan's D24_UNORM_S8_UINT).
pub const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
/// `r_csgo_mixed_resolution_particles_scale`: the mixed resolution is the frame's over it.
pub const MIXED_SCALE: u32 = 2;
/// The smokes' smallest resolution: the frame's over it ("MBOIT(k) Smoke 1/4").
pub const QUARTER_SCALE: u32 = 4;

/// `blendStateDesc` of `spritecard`'s MBOIT combos and of `mboit_mixed_combine`'s
/// `D_LOW_HI_OUTPUT` (every target ONE, ONE, added).
pub const ADD: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
    alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
};

/// `mboit_mixed_combine`'s `D_HI_LOW` and `D_UPSCALE_SMOKE_DEPTH` (every target ONE, ZERO:
/// replaced); the smokes' first pass's light, depth and opacity the same.
pub const REPLACE: wgpu::BlendState = wgpu::BlendState::REPLACE;

/// `mboitfinal`'s `blendStateDesc`: the light ONE over the frame by INV_SRC_ALPHA, its alpha
/// SRC_ALPHA over INV_SRC_ALPHA.
const FINAL_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
    alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::SrcAlpha, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
};

/// `PerViewConstantBuffer_t` as these programs read it: its size, one over the target's size,
/// `g_flViewportMinZ` (0) and `g_flViewportMaxZ`.
const VIEW: usize = 0x1e0;
const INV_TARGET: usize = 352;
const MAX_Z: usize = 372;

/// The depths `mboit_mixed_combine` and `downsample_depth` read as numbers.
const DEPTH_TEXTURES: &[&str] = &["g_tlowResDepth", "g_thiResDepth", "g_tMboitOptimDepthTexture", "g_tDepth"];

/// One resolution's targets: the moments, the light, the depth they test against, and the
/// smokes' ("SmokeVolumeMaskTex_k" and the rest of `sub_1811F8420`'s): their mask (each pixel
/// the sum of `1 << k` of the smokes `k` it is to draw), the light and depth their first pass
/// leaves (`r_csgo_volume_mboit_optimization` 1: "SmokeVolumeOptimTex_Color_k", "…_Depth_k"),
/// below the frame's size their opacity ("SmokeVolumeOppacityTex_k") and at half of it both
/// smaller sizes' depths together ("…_DepthCombined_k").
pub struct Targets {
    pub size: (u32, u32),
    pub zeroth: wgpu::TextureView,
    pub moments: wgpu::TextureView,
    pub extra: wgpu::TextureView,
    pub output: wgpu::TextureView,
    pub depth: wgpu::TextureView,
    /// The depth's depth aspect, read (the smoke's `SceneDepth`).
    pub depth_read: wgpu::TextureView,
    pub smoke_mask: wgpu::TextureView,
    pub optim_colour: wgpu::TextureView,
    pub optim_depth: wgpu::TextureView,
    pub opacity: wgpu::TextureView,
    pub depth_combined: wgpu::TextureView,
}

/// The smokes' targets' formats (rendersystem's 39, 15, 33, 67: Vulkan's R16_SFLOAT,
/// R16G16B16A16_SFLOAT, R16G16_SFLOAT, R8_UNORM), the depth's cleared to 2 ("ClearSmokeTargets":
/// `dword_181ABFEB8`; below 1 where a smoke is).
pub const SMOKE_MASK: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
pub const OPTIM_COLOUR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const OPTIM_DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
pub const OPACITY: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
pub const OPTIM_DEPTH_CLEAR: wgpu::Color = wgpu::Color { r: 2.0, g: 2.0, b: 2.0, a: 2.0 };

/// A frame's targets: at its size, at the mixed resolution (half of it) and at a quarter.
pub struct Frame {
    pub full: Targets,
    pub mixed: Targets,
    pub quarter: Targets,
}

/// What a pass draws: the moments or the light, at the frame's size or the mixed resolution;
/// the smokes' mask, moments and light at a quarter of the frame's size ("Smoke Mask Scale:4",
/// "MBOIT(k) Smoke 1/4"), at half ("… Scale:2", "… 1/2") and at its size ("… Scale:1",
/// "… Full").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Moments,
    Light,
    MixedMoments,
    MixedLight,
    SmokeMaskQuarter,
    SmokeMomentsQuarter,
    SmokeLightQuarter,
    SmokeMaskHalf,
    SmokeMomentsHalf,
    SmokeLightHalf,
    SmokeMask,
    SmokeMoments,
    SmokeLight,
}

/// A full-screen program of `mboit_mixed_combine` or `downsample_depth`, its bind groups made
/// for each frame's targets.
struct Screen {
    shader: Arc<Shader>,
    pipe: Pipe,
    values: [Vec<Value>; 2],
}

/// The frame's MBOIT: its programs, its targets (kept while the frame's size stays).
pub struct Mboit {
    device: wgpu::Device,
    composite: Screen,
    resolve: Screen,
    downsample_depth: Screen,
    downsample_depth_quarter: Screen,
    low_hi: Screen,
    low_hi_output: Screen,
    hi_low: Screen,
    smoke_low_hi: Screen,
    smoke_low_hi_output: Screen,
    low_hi_keep: Screen,
    low_hi_output_keep: Screen,
    smoke_depth: Screen,
    samplers: Mutex<Samplers>,
    quad: wgpu::Buffer,
    triangle: wgpu::Buffer,
    frame: Mutex<Option<(Arc<Frame>, Arc<Groups>)>>,
}

impl std::fmt::Debug for Mboit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mboit").finish_non_exhaustive()
    }
}

/// The square `mboitfinal`'s and `mboit_mixed_combine`'s vertex programs take: its corners in
/// clip space (their Y flipped by the programs) and their UVs (V down).
const QUAD: [[f32; 4]; 4] = [[-1.0, -1.0, 0.0, 0.0], [1.0, -1.0, 1.0, 0.0], [-1.0, 1.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]];
/// A triangle over the screen for `downsample_depth`'s vertex program (positions of three).
const TRIANGLE: [[f32; 3]; 3] = [[-1.0, -1.0, 0.0], [3.0, -1.0, 0.0], [-1.0, 3.0, 0.0]];

/// `downsample_depth`'s `D_MSAA_SAMPLES` for a sample count (rendersystem's multisample type:
/// 1 two, 2 four, 3 six, 4 eight); 0 for one sample.
fn msaa_type(samples: u32) -> i64 {
    match samples {
        2 => 1,
        4 => 2,
        6 => 3,
        8 => 4,
        _ => 0,
    }
}

impl Mboit {
    /// Built for a frame of `format` and `samples` whose depth is `depth` (read, not written,
    /// as `mboitfinal` lays the light over it).
    pub fn new(device: &wgpu::Device, library: &mut Library, format: wgpu::TextureFormat, depth: wgpu::TextureFormat, samples: u32) -> Result<Mboit, String> {
        let quad_inputs = |_: &[cs2_assets::spirv::Input]| vec![(16, wgpu::VertexStepMode::Vertex, vec![wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 0, shader_location: 0 }, wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 8, shader_location: 1 }])];
        let triangle_inputs = |_: &[cs2_assets::spirv::Input]| vec![(12, wgpu::VertexStepMode::Vertex, vec![wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 }])];
        let colour = |format: wgpu::TextureFormat, blend: wgpu::BlendState| wgpu::ColorTargetState { format, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL };
        let moments = |blend: wgpu::BlendState| Target {
            format: Some(ZEROTH),
            blend: Some(blend),
            write: wgpu::ColorWrites::ALL,
            extra: vec![colour(MOMENTS, blend), colour(EXTRA, blend)],
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            cull: None,
            depth: None,
            samples: 1,
            encode: false,
            unfilterable: DEPTH_TEXTURES,
        };
        let depth_only = Target {
            format: None,
            blend: None,
            write: wgpu::ColorWrites::ALL,
            extra: Vec::new(),
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull: None,
            depth: Some(wgpu::DepthStencilState { format: DEPTH, depth_write_enabled: Some(true), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() }),
            samples: 1,
            encode: false,
            unfilterable: DEPTH_TEXTURES,
        };
        let final_target = Target {
            format: Some(format),
            blend: Some(FINAL_BLEND),
            write: wgpu::ColorWrites::ALL,
            extra: Vec::new(),
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            cull: None,
            depth: Some(wgpu::DepthStencilState { format: depth, depth_write_enabled: Some(false), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() }),
            samples,
            encode: false,
            unfilterable: &[],
        };
        // The frame's depth by its samples: `D_MSAA_SAMPLES` of them, else one
        // (`D_NON_MSAA_DEPTH`).
        let msaa = msaa_type(samples);
        let depth_combo: (&str, i64) = if msaa > 0 { ("D_MSAA_SAMPLES", msaa) } else { ("D_NON_MSAA_DEPTH", 1) };
        let screen = |library: &mut Library, name: &str, combo: &[(&str, i64)], params: &[(String, [f32; 4])], target: &Target, inputs: &dyn Fn(&[cs2_assets::spirv::Input]) -> Vec<crate::vfx::VertexBuffer>| -> Result<Screen, String> {
            let shader = library.shader(name).ok_or_else(|| format!("no {name}"))?;
            let ps = shader.ps.dynamic_combo(0, combo).ok_or_else(|| format!("{name}: no combo {combo:?}"))?;
            let pipe = Pipe::build(device, library, name, &shader, Combos { vs: (0, 0), ps: (0, ps) }, inputs, target)?;
            let values = [crate::vfx::layer_values(&shader.vs, params), crate::vfx::layer_values(&shader.ps, params)];
            Ok(Screen { shader, pipe, values })
        };
        let ratio = |r: f32| vec![("g_nDownsampleRatioW".to_owned(), [r, 0.0, 0.0, 0.0]), ("g_nDownsampleRatioH".to_owned(), [r, 0.0, 0.0, 0.0])];
        let composite = screen(library, "mboitfinal", &[], &[], &final_target, &quad_inputs)?;
        let resolve = screen(library, "downsample_depth", &[("D_RESOLVE", 1), ("D_MAX", 1), depth_combo], &ratio(1.0), &depth_only, &triangle_inputs)?;
        let downsample_depth = screen(library, "downsample_depth", &[("D_MAX", 1), depth_combo], &ratio(MIXED_SCALE as f32), &depth_only, &triangle_inputs)?;
        // [INFERENCE] The quarter's (`sub_1811EDAB0` at 4) the same program over 4×4.
        let downsample_depth_quarter = screen(library, "downsample_depth", &[("D_MAX", 1), depth_combo], &ratio(QUARTER_SCALE as f32), &depth_only, &triangle_inputs)?;
        // The translucents' upscale ignores the smokes' depth (`bIgnoreSmokeDepth` 1, set on
        // "Translucent 1/2"'s) and keeps what is behind them
        // (`r_csgo_smoke_upscale_discard_pixels_behind` 0: `bDiscardSmokeBehind`).
        let upscale = vec![("g_bIgnoreSmokeDepth".to_owned(), [1.0, 0.0, 0.0, 0.0]), ("g_bDiscardSmokeBehind".to_owned(), [0.0; 4])];
        let low_hi = screen(library, "mboit_mixed_combine", &[("D_LOW_HI", 1)], &upscale, &moments(ADD), &quad_inputs)?;
        let output = Target { format: Some(OUTPUT), blend: Some(ADD), extra: Vec::new(), ..moments(ADD) };
        let low_hi_output = screen(library, "mboit_mixed_combine", &[("D_LOW_HI_OUTPUT", 1)], &upscale, &output, &quad_inputs)?;
        let hi_low = screen(library, "mboit_mixed_combine", &[("D_HI_LOW", 1)], &[], &moments(REPLACE), &quad_inputs)?;
        // The smokes' upscales (`sub_1811DCD80`) follow the smokes' depth (`bIgnoreSmokeDepth`
        // unset); from half the size they keep the pixels the full size drew (`D_KEEP_FULL_RES`,
        // `g_tSmokeFullResMask` its smoke mask).
        let smoke = vec![("g_bIgnoreSmokeDepth".to_owned(), [0.0; 4]), ("g_bDiscardSmokeBehind".to_owned(), [0.0; 4])];
        let smoke_low_hi = screen(library, "mboit_mixed_combine", &[("D_LOW_HI", 1)], &smoke, &moments(ADD), &quad_inputs)?;
        let smoke_low_hi_output = screen(library, "mboit_mixed_combine", &[("D_LOW_HI_OUTPUT", 1)], &smoke, &output, &quad_inputs)?;
        let low_hi_keep = screen(library, "mboit_mixed_combine", &[("D_LOW_HI", 1), ("D_KEEP_FULL_RES", 1)], &smoke, &moments(ADD), &quad_inputs)?;
        let low_hi_output_keep = screen(library, "mboit_mixed_combine", &[("D_LOW_HI_OUTPUT", 1), ("D_KEEP_FULL_RES", 1)], &smoke, &output, &quad_inputs)?;
        // "Upscale Smoke Depth" (`sub_181217F30`): the quarter's smoke depth and the half's
        // together at half the size.
        let depths = Target { format: Some(OPTIM_DEPTH), blend: Some(REPLACE), extra: Vec::new(), ..moments(REPLACE) };
        let smoke_depth = screen(library, "mboit_mixed_combine", &[("D_LOW_HI", 1), ("D_UPSCALE_SMOKE_DEPTH", 1)], &smoke, &depths, &quad_inputs)?;
        let quad = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 mboit quad"), contents: bytemuck::cast_slice(&QUAD), usage: wgpu::BufferUsages::VERTEX });
        let triangle = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 mboit triangle"), contents: bytemuck::cast_slice(&TRIANGLE), usage: wgpu::BufferUsages::VERTEX });
        Ok(Mboit {
            device: device.clone(),
            composite,
            resolve,
            downsample_depth,
            downsample_depth_quarter,
            low_hi,
            low_hi_output,
            hi_low,
            smoke_low_hi,
            smoke_low_hi_output,
            low_hi_keep,
            low_hi_output_keep,
            smoke_depth,
            samplers: Mutex::new(Samplers::default()),
            quad,
            triangle,
            frame: Mutex::new(None),
        })
    }

    /// One resolution's targets of `size`.
    fn targets(&self, size: (u32, u32), label: &str) -> Targets {
        let texture = |name: &str, format: wgpu::TextureFormat| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(&format!("{name}{label}")),
                size: wgpu::Extent3d { width: size.0.max(1), height: size.1.max(1), depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let view = |name: &str, format: wgpu::TextureFormat| texture(name, format).create_view(&Default::default());
        let depth = texture("MBOIT depth", DEPTH);
        Targets {
            size,
            zeroth: view("MBOIT_B0", ZEROTH),
            moments: view("MBOIT_B", MOMENTS),
            extra: view("MBOIT_B_EXTRA", EXTRA),
            output: view("MBOIT_OUTPUT", OUTPUT),
            depth: depth.create_view(&Default::default()),
            depth_read: depth.create_view(&wgpu::TextureViewDescriptor { aspect: wgpu::TextureAspect::DepthOnly, ..Default::default() }),
            smoke_mask: view("SmokeVolumeMaskTex", SMOKE_MASK),
            optim_colour: view("SmokeVolumeOptimTex_Color", OPTIM_COLOUR),
            optim_depth: view("SmokeVolumeOptimTex_Depth", OPTIM_DEPTH),
            opacity: view("SmokeVolumeOppacityTex", OPACITY),
            depth_combined: view("SmokeVolumeOptimTex_DepthCombined", OPTIM_DEPTH),
        }
    }

    /// The targets for a frame of `size`, made anew when the size changes.
    pub fn frame(&self, size: (u32, u32)) -> Arc<Frame> {
        self.kept(size).0
    }

    fn kept(&self, size: (u32, u32)) -> (Arc<Frame>, Arc<Groups>) {
        let mut kept = self.frame.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((f, g)) = kept.as_ref().filter(|(f, _)| f.full.size == size) {
            return (Arc::clone(f), Arc::clone(g));
        }
        let mixed = (size.0 / MIXED_SCALE, size.1 / MIXED_SCALE);
        let quarter = (size.0 / QUARTER_SCALE, size.1 / QUARTER_SCALE);
        let frame = Arc::new(Frame { full: self.targets(size, ""), mixed: self.targets(mixed, "_MR"), quarter: self.targets(quarter, "_QR") });
        let groups = Arc::new(self.groups(&frame));
        *kept = Some((Arc::clone(&frame), Arc::clone(&groups)));
        (frame, groups)
    }

    /// `screen`'s bind groups reading `textures` (by variable), `view` its
    /// `PerViewConstantBuffer_t` (its other blocks the material's constants), the low
    /// resolution's texel size `mixed`.
    fn bind(&self, screen: &Screen, textures: &[(&str, &wgpu::TextureView)], view: &[u8], mixed: (u32, u32)) -> Vec<wgpu::BindGroup> {
        let Some(&(_, first)) = textures.first() else { return Vec::new() };
        let device = &self.device;
        let stages = [(&screen.pipe.vs, &screen.shader.vs), (&screen.pipe.ps, &screen.shader.ps)];
        let per_view = |set: u32, binding: u32| stages.iter().any(|(stage, program)| stage.layout.resources.iter().filter(|r| r.set == set && r.slot & 0xff == binding).filter_map(|r| program.variables.get(r.variable)).any(|v| v.name == "PerViewConstantBuffer_t"));
        let blocks = |set: u32, binding: u32| {
            if !per_view(set, binding) {
                return None;
            }
            let (size, members) = screen.pipe.block(set, binding)?;
            Some(device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 mboit view"), contents: &aligned_block(size, members, view), usage: wgpu::BufferUsages::UNIFORM }))
        };
        // `LowResTexelSize`: one over the mixed resolution's size, and the size.
        let (w, h) = (mixed.0.max(1) as f32, mixed.1.max(1) as f32);
        let texel = [1.0 / w, 1.0 / h, w, h];
        let mut values = screen.values.clone();
        for (program, values) in [&screen.shader.vs, &screen.shader.ps].into_iter().zip(values.iter_mut()) {
            if let Some(v) = program.variables.iter().position(|v| v.name == "g_vlowResTexelSize").and_then(|k| values.get_mut(k)) {
                v[..4].copy_from_slice(&texel);
            }
        }
        let mut texture = |v: &cs2_assets::vcs::Variable, _cube: bool| textures.iter().find(|(name, _)| *name == v.name).map(|(_, view)| (*view).clone());
        let mut solid = |_: [u8; 4], _: bool| first.clone();
        let mut samplers = self.samplers.lock().unwrap_or_else(PoisonError::into_inner);
        screen.pipe.bind_groups(device, &mut samplers, Sources { programs: [(&screen.shader.vs, &values[0]), (&screen.shader.ps, &values[1])], blocks: &blocks, texture: &mut texture, solid: &mut solid })
    }

    /// The bind groups of a frame's targets that read no view: the translucents' upscales,
    /// the downsamples', `mboitfinal`'s.
    fn groups(&self, frame: &Frame) -> Groups {
        let (full, mixed, quarter) = (&frame.full, &frame.mixed, &frame.quarter);
        let half_full = upscale_reads(mixed, full, &mixed.depth_combined, full);
        fn moments(t: &Targets) -> [(&'static str, &wgpu::TextureView); 3] {
            [("g_tZeroth_Moment", &t.zeroth), ("g_tMoments", &t.moments), ("g_tMoments_Extra", &t.extra)]
        }
        let bind = |screen: &Screen, textures: &[(&str, &wgpu::TextureView)], size: (u32, u32), low: (u32, u32)| self.bind(screen, textures, &neutral_view(size), low);
        Groups {
            low_hi: bind(&self.low_hi, &half_full, full.size, mixed.size),
            low_hi_output: bind(&self.low_hi_output, &half_full, full.size, mixed.size),
            hi_low: bind(&self.hi_low, &moments(full), mixed.size, mixed.size),
            hi_low_quarter: bind(&self.hi_low, &moments(mixed), quarter.size, quarter.size),
            composite: bind(&self.composite, &[("g_tMoitFinal", &full.output), ("g_tZeroth_Moment", &full.zeroth)], full.size, mixed.size),
        }
    }

    /// The smokes' upscales' bind groups for a frame seen with `view` (its
    /// `PerViewConstantBuffer_t`: [`crate::smoke_render::upscale_view`]), each with the smoke depth
    /// `sub_1811DCD80` gives it: a quarter's own, half's both together ("Upscale Smoke
    /// Depth"'s).
    fn smoke_groups(&self, frame: &Frame, view: &[u8]) -> SmokeGroups {
        let (full, mixed, quarter) = (&frame.full, &frame.mixed, &frame.quarter);
        let half_full = upscale_reads(mixed, full, &mixed.depth_combined, full);
        let quarter_half = upscale_reads(quarter, mixed, &quarter.optim_depth, full);
        SmokeGroups {
            quarter_half: self.bind(&self.smoke_low_hi, &quarter_half, view, quarter.size),
            quarter_half_output: self.bind(&self.smoke_low_hi_output, &quarter_half, view, quarter.size),
            smoke_depth: self.bind(&self.smoke_depth, &[("g_tMboitOptimDepthHalfTexture", &mixed.optim_depth), ("g_tMboitOptimDepthQuarterTexture", &quarter.optim_depth)], view, quarter.size),
            half_full: self.bind(&self.low_hi_keep, &half_full, view, mixed.size),
            half_full_output: self.bind(&self.low_hi_output_keep, &half_full, view, mixed.size),
        }
    }

    /// Records the passes for `frame`: the frame's depth (`frame_depth`) resolved and brought
    /// down to the mixed resolution, then the moments and the light at both resolutions as
    /// `draw` draws each step (`mixed`: anything at the mixed resolution), the mixed
    /// resolution's laid into the frame's size. With `smokes` (their view and which sizes draw
    /// six: client `sub_1811D55A0`, `r_csgo_smoke_fullres_pass` 1,
    /// `r_csgo_mboit_force_mixed_resolution` 0): the depth also at a quarter of the size; the
    /// quarter's mask once ("Smoke Mask Scale:4"); each pass the smokes at a quarter of the size
    /// ("MBOIT(k) Smoke 1/4"), at half ("… 1/2", after "Smoke Mask Scale:2" in the first) and
    /// at the size ("… Full", after "Smoke Mask Scale:1" in the first), the quarter added into
    /// half ("MBOIT(k) Upscale (4)"), the first's smoke depths combined at half ("Upscale Smoke
    /// Depth"), half added into the size where the size drew none ("MBOIT(k) Upscale (2)",
    /// `D_KEEP_FULL_RES`); then the translucents at the mixed resolution; after the first, its
    /// moments brought down to half and from half to the quarter ("MBOIT(1) Downsample (2)",
    /// "… (4)").
    pub fn passes(&self, encoder: &mut wgpu::CommandEncoder, frame: &Frame, frame_depth: &wgpu::TextureView, mixed: bool, smokes: Option<(&[u8], [bool; 3])>, draw: impl Fn(Step, &mut wgpu::RenderPass<'_>)) {
        let (_, groups) = self.kept(frame.full.size);
        let (full, low, quarter) = (&frame.full, &frame.mixed, &frame.quarter);
        let mut depth_pass = |screen: &Screen, into: &Targets, name: &str| {
            let groups = self.bind(screen, &[("g_tDepth", frame_depth)], &neutral_view(into.size), into.size);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(name),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &into.depth, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&screen.pipe.pipeline);
            for (i, g) in groups.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            pass.set_vertex_buffer(0, self.triangle.slice(..));
            pass.draw(0..3, 0..1);
        };
        depth_pass(&self.resolve, full, "Depth Resolve");
        if mixed || smokes.is_some() {
            depth_pass(&self.downsample_depth, low, "DownsampleDepth");
        }
        let smoke = smokes.map(|(view, six)| (self.smoke_groups(frame, view), six));
        if smoke.is_some() {
            depth_pass(&self.downsample_depth_quarter, quarter, "DownsampleDepth (4)");
        }
        let tested = |view| Some(wgpu::RenderPassDepthStencilAttachment { view, depth_ops: None, stencil_ops: None });
        let pass = |encoder: &mut wgpu::CommandEncoder, name: &str, colour: &[Option<wgpu::RenderPassColorAttachment<'_>>], depth: Option<wgpu::RenderPassDepthStencilAttachment<'_>>, step: Option<Step>, screen: Option<(&Screen, &[wgpu::BindGroup])>| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some(name), color_attachments: colour, depth_stencil_attachment: depth, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None });
            if let Some(step) = step {
                draw(step, &mut pass);
            }
            if let Some((screen, groups)) = screen {
                pass.set_pipeline(&screen.pipe.pipeline);
                for (i, g) in groups.iter().enumerate() {
                    pass.set_bind_group(i as u32, g, &[]);
                }
                pass.set_vertex_buffer(0, self.quad.slice(..));
                pass.draw(0..4, 0..1);
            }
        };
        pass(encoder, "Dynamic - MBOIT Pass 1", &moments_cleared(full), tested(&full.depth), Some(Step::Moments), None);
        if let Some((s, six)) = &smoke {
            pass(encoder, "Smoke Mask Scale:4", &[clear(&quarter.smoke_mask)], None, Some(Step::SmokeMaskQuarter), None);
            if six[0] {
                pass(encoder, "MBOIT(1) Smoke 1/4 Extra", &[clear(&quarter.extra)], None, None, None);
            }
            pass(encoder, "MBOIT(1) Smoke 1/4", &smoke_moments(quarter, false, six[0]), tested(&quarter.depth), Some(Step::SmokeMomentsQuarter), None);
            pass(encoder, "Smoke Mask Scale:2", &[clear(&low.smoke_mask)], None, Some(Step::SmokeMaskHalf), None);
            if six[1] {
                pass(encoder, "MBOIT(1) Smoke 1/2 Extra", &[clear(&low.extra)], None, None, None);
            }
            pass(encoder, "MBOIT(1) Smoke 1/2", &smoke_moments(low, false, six[1]), tested(&low.depth), Some(Step::SmokeMomentsHalf), None);
            pass(encoder, "Smoke Mask Scale:1", &[clear(&full.smoke_mask)], None, Some(Step::SmokeMask), None);
            pass(encoder, "MBOIT(1) Smoke Full", &smoke_moments(full, true, six[2]), tested(&full.depth), Some(Step::SmokeMoments), None);
            pass(encoder, "MBOIT(1) Upscale (4)", &moments_kept(low), None, None, Some((&self.smoke_low_hi, &s.quarter_half)));
            pass(encoder, "Upscale Smoke Depth", &[cleared(&low.depth_combined, OPTIM_DEPTH_CLEAR)], None, None, Some((&self.smoke_depth, &s.smoke_depth)));
            pass(encoder, "MBOIT(1) Upscale (2)", &moments_kept(full), None, None, Some((&self.low_hi_keep, &s.half_full)));
        }
        if mixed {
            pass(encoder, "MBOIT(1) Translucent 1/2", &moments_cleared(low), tested(&low.depth), Some(Step::MixedMoments), None);
            pass(encoder, "MBOIT(1) Upscale (2)", &moments_kept(full), None, None, Some((&self.low_hi, &groups.low_hi)));
        }
        if mixed || smoke.is_some() {
            pass(encoder, "MBOIT(1) Downsample (2)", &moments_cleared(low), None, None, Some((&self.hi_low, &groups.hi_low)));
        }
        if smoke.is_some() {
            pass(encoder, "MBOIT(1) Downsample (4)", &moments_cleared(quarter), None, None, Some((&self.hi_low, &groups.hi_low_quarter)));
        }
        pass(encoder, "Dynamic - MBOIT Pass 2", &[clear(&full.output)], tested(&full.depth), Some(Step::Light), None);
        if let Some((s, _)) = &smoke {
            pass(encoder, "MBOIT(2) Smoke 1/4", &[clear(&quarter.output)], tested(&quarter.depth), Some(Step::SmokeLightQuarter), None);
            pass(encoder, "MBOIT(2) Smoke 1/2", &[clear(&low.output)], tested(&low.depth), Some(Step::SmokeLightHalf), None);
            pass(encoder, "MBOIT(2) Smoke Full", &[keep(&full.output)], tested(&full.depth), Some(Step::SmokeLight), None);
            pass(encoder, "MBOIT(2) Upscale (4)", &[keep(&low.output)], None, None, Some((&self.smoke_low_hi_output, &s.quarter_half_output)));
            pass(encoder, "MBOIT(2) Upscale (2)", &[keep(&full.output)], None, None, Some((&self.low_hi_output_keep, &s.half_full_output)));
        }
        if mixed {
            pass(encoder, "MBOIT(2) Translucent 1/2", &[clear(&low.output)], tested(&low.depth), Some(Step::MixedLight), None);
            pass(encoder, "MBOIT(2) Upscale (2)", &[keep(&full.output)], None, None, Some((&self.low_hi_output, &groups.low_hi_output)));
        }
    }

    /// `mboitfinal`'s draw of `frame`'s light over the frame, ready for the frame's pass.
    pub fn composite(&self, frame: &Frame) -> Composite {
        let (_, groups) = self.kept(frame.full.size);
        Composite { pipeline: self.composite.pipe.pipeline.clone(), groups: groups.composite.clone(), quad: self.quad.clone() }
    }
}

/// `view` as a pass's colour target, cleared to `colour`.
fn cleared(view: &wgpu::TextureView, colour: wgpu::Color) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(colour), store: wgpu::StoreOp::Store } })
}

fn clear(view: &wgpu::TextureView) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    cleared(view, wgpu::Color::TRANSPARENT)
}

/// `view` as a pass's colour target, what it holds kept.
fn keep(view: &wgpu::TextureView) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })
}

fn moments_kept(t: &Targets) -> [Option<wgpu::RenderPassColorAttachment<'_>>; 3] {
    [keep(&t.zeroth), keep(&t.moments), keep(&t.extra)]
}

fn moments_cleared(t: &Targets) -> [Option<wgpu::RenderPassColorAttachment<'_>>; 3] {
    [clear(&t.zeroth), clear(&t.moments), clear(&t.extra)]
}

/// A smoke size's first pass's targets: its moments (`own`: the frame's size's, kept; `six`:
/// without the extra moments, cleared by a pass of their own below the frame's size), its
/// light and depth ("ClearSmokeTargets": 0 and 2), its opacity (below the frame's size).
fn smoke_moments(t: &Targets, own: bool, six: bool) -> Vec<Option<wgpu::RenderPassColorAttachment<'_>>> {
    let [z, m, e] = if own { moments_kept(t) } else { moments_cleared(t) };
    let mut targets = vec![z, m];
    if !six {
        targets.push(e);
    }
    targets.extend([clear(&t.optim_colour), cleared(&t.optim_depth, OPTIM_DEPTH_CLEAR)]);
    if !own {
        targets.push(clear(&t.opacity));
    }
    targets
}

/// What an upscale (`mboit_mixed_combine`'s `D_LOW_HI`, `D_LOW_HI_OUTPUT`) reads: the low
/// resolution's moments and light, both resolutions' depths, the smoke depth `smoke_depth`, the
/// frame's size's smoke mask (`D_KEEP_FULL_RES`).
fn upscale_reads<'a>(low: &'a Targets, high: &'a Targets, smoke_depth: &'a wgpu::TextureView, full: &'a Targets) -> [(&'static str, &'a wgpu::TextureView); 8] {
    [
        ("g_tZeroth_Moment", &low.zeroth),
        ("g_tMoments", &low.moments),
        ("g_tMoments_Extra", &low.extra),
        ("g_tOutput", &low.output),
        ("g_tlowResDepth", &low.depth_read),
        ("g_thiResDepth", &high.depth_read),
        ("g_tMboitOptimDepthTexture", smoke_depth),
        ("g_tSmokeFullResMask", &full.smoke_mask),
    ]
}

/// `PerViewConstantBuffer_t` for a program reading of the view only its target's size (one
/// over it) and depth range (`g_flViewportMaxZ` 1).
fn neutral_view(size: (u32, u32)) -> Vec<u8> {
    let mut bytes = vec![0u8; VIEW];
    let mut put = |at: usize, v: f32| bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(INV_TARGET, 1.0 / size.0.max(1) as f32);
    put(INV_TARGET + 4, 1.0 / size.1.max(1) as f32);
    put(MAX_Z, 1.0);
    bytes
}

/// The bind groups of a frame's targets that read no view.
struct Groups {
    low_hi: Vec<wgpu::BindGroup>,
    low_hi_output: Vec<wgpu::BindGroup>,
    hi_low: Vec<wgpu::BindGroup>,
    hi_low_quarter: Vec<wgpu::BindGroup>,
    composite: Vec<wgpu::BindGroup>,
}

/// The smokes' upscales' bind groups for a frame's view: a quarter into half (moments,
/// light), the smoke depths together, half into the frame's size (moments, light).
struct SmokeGroups {
    quarter_half: Vec<wgpu::BindGroup>,
    quarter_half_output: Vec<wgpu::BindGroup>,
    smoke_depth: Vec<wgpu::BindGroup>,
    half_full: Vec<wgpu::BindGroup>,
    half_full_output: Vec<wgpu::BindGroup>,
}

/// `mboitfinal`'s draw of a frame's targets.
pub struct Composite {
    pipeline: wgpu::RenderPipeline,
    groups: Vec<wgpu::BindGroup>,
    quad: wgpu::Buffer,
}

impl Composite {
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        for (i, g) in self.groups.iter().enumerate() {
            pass.set_bind_group(i as u32, g, &[]);
        }
        pass.set_vertex_buffer(0, self.quad.slice(..));
        pass.draw(0..4, 0..1);
    }
}
