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
//! - `mboitfinal` (`MboitFinalPass`, `sub_1811DD3F0`) laying the light over the frame.
//!
//! The smokes, which CS2 draws through it as well, have passes of their own
//! ([`crate::smoke_passes`]), of the same programs.

use std::sync::{Arc, Mutex, PoisonError};

use cs2_assets::vfxeval::Value;
use wgpu::util::DeviceExt;

use crate::vfx::bind::{Bind, Sources, block_name};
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

/// The view's block as these programs name it.
pub(crate) const VIEW_BLOCK: &str = "PerViewConstantBuffer_t";
/// `PerViewConstantBuffer_t` as these programs read it: its size, one over the target's size,
/// `g_flViewportMinZ` (0) and `g_flViewportMaxZ`.
const VIEW: usize = 0x1e0;
const INV_TARGET: usize = 352;
const MAX_Z: usize = 372;

/// The depths `mboit_mixed_combine` and `downsample_depth` read as numbers.
const DEPTH_TEXTURES: &[&str] = &["g_tlowResDepth", "g_thiResDepth", "g_tMboitOptimDepthTexture", "g_tDepth"];

/// One resolution's targets: the moments, the light, the depth they test against.
pub struct Targets {
    pub size: (u32, u32),
    pub zeroth: wgpu::TextureView,
    pub moments: wgpu::TextureView,
    pub extra: wgpu::TextureView,
    pub output: wgpu::TextureView,
    pub depth: wgpu::TextureView,
    /// The depth's depth aspect, read.
    pub depth_read: wgpu::TextureView,
}

impl Targets {
    pub(crate) fn new(device: &wgpu::Device, size: (u32, u32), label: &str) -> Targets {
        let view = |name: &str, format: wgpu::TextureFormat| target(device, size, &format!("{name}{label}"), format).create_view(&Default::default());
        let depth = target(device, size, &format!("MBOIT depth{label}"), DEPTH);
        Targets {
            size,
            zeroth: view("MBOIT_B0", ZEROTH),
            moments: view("MBOIT_B", MOMENTS),
            extra: view("MBOIT_B_EXTRA", EXTRA),
            output: view("MBOIT_OUTPUT", OUTPUT),
            depth: depth.create_view(&Default::default()),
            depth_read: depth.create_view(&wgpu::TextureViewDescriptor { aspect: wgpu::TextureAspect::DepthOnly, ..Default::default() }),
        }
    }
}

/// A texture of `size` drawn into and read.
pub(crate) fn target(device: &wgpu::Device, size: (u32, u32), label: &str, format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size.0.max(1), height: size.1.max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

/// A frame's targets: at its size and at the mixed resolution (half of it).
pub struct Frame {
    pub full: Targets,
    pub mixed: Targets,
}

/// What a pass draws: the moments or the light, at the frame's size or the mixed resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Moments,
    Light,
    MixedMoments,
    MixedLight,
}

/// A full-screen program of `mboit_mixed_combine`, `downsample_depth` or `mboitfinal`.
pub(crate) struct Screen {
    pub shader: Arc<Shader>,
    pub pipe: Pipe,
    values: [Vec<Value>; 2],
    /// The square's corners, or the triangle's.
    corners: u32,
}

impl Screen {
    /// Program `name`'s dynamic combo `combo`, its layer's attributes `params`, into `target`
    /// (a square's strip: [`QUAD`]; else a triangle: [`TRIANGLE`]).
    pub fn build(device: &wgpu::Device, library: &mut Library, name: &str, combo: &[(&str, i64)], params: &[(String, [f32; 4])], target: &Target) -> Result<Screen, String> {
        let shader = library.shader(name).ok_or_else(|| format!("no {name}"))?;
        let ps = shader.ps.dynamic_combo(0, combo).ok_or_else(|| format!("{name}: no combo {combo:?}"))?;
        let at = |format, offset, shader_location| wgpu::VertexAttribute { format, offset, shader_location };
        let square = target.topology == wgpu::PrimitiveTopology::TriangleStrip;
        let inputs = |_: &[cs2_assets::spirv::Input]| {
            if square {
                vec![(16, wgpu::VertexStepMode::Vertex, vec![at(wgpu::VertexFormat::Float32x2, 0, 0), at(wgpu::VertexFormat::Float32x2, 8, 1)])]
            } else {
                vec![(12, wgpu::VertexStepMode::Vertex, vec![at(wgpu::VertexFormat::Float32x3, 0, 0)])]
            }
        };
        let pipe = Pipe::build(device, library, name, &shader, Combos { vs: (0, 0), ps: (0, ps) }, inputs, target)?;
        let values = [crate::vfx::layer_values(&shader.vs, params), crate::vfx::layer_values(&shader.ps, params)];
        Ok(Screen { shader, pipe, values, corners: if square { QUAD.len() } else { TRIANGLE.len() } as u32 })
    }

    /// Its bind groups reading `textures` (by variable; the first for any other), its
    /// [`VIEW_BLOCK`]s (each stage its own) what `view` gives by set and binding, its other
    /// blocks the material's constants, `LowResTexelSize` that of a low resolution of `low`.
    pub fn bind(&self, device: &wgpu::Device, samplers: &mut Samplers, textures: &[(&str, &wgpu::TextureView)], view: &dyn Fn(u32, u32) -> Option<Bind>, low: (u32, u32)) -> Vec<wgpu::BindGroup> {
        let Some(&(_, first)) = textures.first() else { return Vec::new() };
        let stages = [(&self.pipe.vs, &self.shader.vs), (&self.pipe.ps, &self.shader.ps)];
        let blocks = |set: u32, binding: u32| if block_name(&stages, set, binding) == Some(VIEW_BLOCK) { view(set, binding) } else { None };
        // `LowResTexelSize`: one over the low resolution's size, and the size.
        let (w, h) = (low.0.max(1) as f32, low.1.max(1) as f32);
        let mut values = self.values.clone();
        for (program, values) in [&self.shader.vs, &self.shader.ps].into_iter().zip(values.iter_mut()) {
            if let Some(v) = program.variables.iter().position(|v| v.name == "g_vlowResTexelSize").and_then(|k| values.get_mut(k)) {
                v[..4].copy_from_slice(&[1.0 / w, 1.0 / h, w, h]);
            }
        }
        let mut texture = |v: &cs2_assets::vcs::Variable, _cube: bool| textures.iter().find(|(name, _)| *name == v.name).map(|(_, view)| (*view).clone());
        let mut solid = |_: [u8; 4], _: bool| first.clone();
        self.pipe.bind_groups(device, samplers, Sources { programs: [(&self.shader.vs, &values[0]), (&self.shader.ps, &values[1])], blocks: &blocks, texture: &mut texture, solid: &mut solid })
    }

    /// The same for a program reading of the view only its target's size (one over it) and
    /// depth range (`g_flViewportMaxZ` 1), a target of `size`.
    pub fn bind_neutral(&self, device: &wgpu::Device, samplers: &mut Samplers, textures: &[(&str, &wgpu::TextureView)], size: (u32, u32), low: (u32, u32)) -> Vec<wgpu::BindGroup> {
        let mut bytes = vec![0u8; VIEW];
        let mut put = |at: usize, v: f32| bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(INV_TARGET, 1.0 / size.0.max(1) as f32);
        put(INV_TARGET + 4, 1.0 / size.1.max(1) as f32);
        put(MAX_Z, 1.0);
        let view = |set: u32, binding: u32| {
            let (size, members) = self.pipe.block(set, binding)?;
            Some(device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 mboit view"), contents: &aligned_block(size, members, &bytes), usage: wgpu::BufferUsages::UNIFORM }).into())
        };
        self.bind(device, samplers, textures, &view, low)
    }

    /// Its draw, bound to `groups`, of the square's or the triangle's `corners`.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, groups: &[wgpu::BindGroup], corners: &wgpu::Buffer) {
        pass.set_pipeline(&self.pipe.pipeline);
        for (i, g) in groups.iter().enumerate() {
            pass.set_bind_group(i as u32, g, &[]);
        }
        pass.set_vertex_buffer(0, corners.slice(..));
        pass.draw(0..self.corners, 0..1);
    }
}

/// The square `mboitfinal`'s and `mboit_mixed_combine`'s vertex programs take: its corners in
/// clip space (their Y flipped by the programs) and their UVs (V down).
pub(crate) const QUAD: [[f32; 4]; 4] = [[-1.0, -1.0, 0.0, 0.0], [1.0, -1.0, 1.0, 0.0], [-1.0, 1.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]];
/// A triangle over the screen for `downsample_depth`'s vertex program (positions of three).
const TRIANGLE: [[f32; 3]; 3] = [[-1.0, -1.0, 0.0], [3.0, -1.0, 0.0], [-1.0, 3.0, 0.0]];

/// A square's `corners` in a buffer.
pub(crate) fn quad(device: &wgpu::Device, corners: &[[f32; 4]; 4]) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 mboit quad"), contents: bytemuck::cast_slice(corners), usage: wgpu::BufferUsages::VERTEX })
}

/// `formats`' targets blended by `blend`, a full-screen square into them.
pub(crate) fn screen_target(formats: &[wgpu::TextureFormat], blend: wgpu::BlendState) -> Target {
    let mut colours = formats.iter().map(|&format| wgpu::ColorTargetState { format, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL });
    Target {
        format: colours.next().map(|c| c.format),
        blend: Some(blend),
        write: wgpu::ColorWrites::ALL,
        extra: colours.collect(),
        topology: wgpu::PrimitiveTopology::TriangleStrip,
        cull: None,
        depth: None,
        samples: 1,
        unfilterable: DEPTH_TEXTURES,
    }
}

/// `mboitfinal`, laying the light over a frame of `output` (its depth read, not written).
pub(crate) fn composite(device: &wgpu::Device, library: &mut Library, output: crate::Targets) -> Result<Screen, String> {
    let depth = wgpu::DepthStencilState { format: output.depth, depth_write_enabled: Some(false), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() };
    let target = Target { depth: Some(depth), samples: output.samples, unfilterable: &[], ..screen_target(&[output.color], FINAL_BLEND) };
    Screen::build(device, library, "mboitfinal", &[], &[], &target)
}

/// `downsample_depth`: the frame's depth brought to the targets' sizes, the farthest of what a
/// texel stands for.
pub(crate) struct Depths {
    /// By the frame's size over the target's: 1 "Depth Resolve", the farthest of a pixel's
    /// samples; else "DownsampleDepth", of so many pixels each way.
    screens: Vec<Screen>,
    triangle: wgpu::Buffer,
}

impl Depths {
    /// For a frame of `samples`, to its size over each of `scales`.
    pub fn new(device: &wgpu::Device, library: &mut Library, samples: u32, scales: &[u32]) -> Result<Depths, String> {
        let depth = wgpu::DepthStencilState { format: DEPTH, depth_write_enabled: Some(true), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() };
        let target = Target { format: None, blend: None, topology: wgpu::PrimitiveTopology::TriangleList, depth: Some(depth), ..screen_target(&[], REPLACE) };
        // The frame's depth by its samples: `D_MSAA_SAMPLES` of them, else one
        // (`D_NON_MSAA_DEPTH`).
        let msaa = msaa_type(samples);
        let frame: (&str, i64) = if msaa > 0 { ("D_MSAA_SAMPLES", msaa) } else { ("D_NON_MSAA_DEPTH", 1) };
        let mut screen = |scale: u32| {
            let ratio = [scale as f32, 0.0, 0.0, 0.0];
            let params = [("g_nDownsampleRatioW".to_owned(), ratio), ("g_nDownsampleRatioH".to_owned(), ratio)];
            let combo = [("D_MAX", 1), frame, ("D_RESOLVE", 1)];
            Screen::build(device, library, "downsample_depth", if scale == 1 { &combo } else { &combo[..2] }, &params, &target)
        };
        let screens = scales.iter().map(|&s| screen(s)).collect::<Result<_, _>>()?;
        Ok(Depths { screens, triangle: device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 mboit triangle"), contents: bytemuck::cast_slice(&TRIANGLE), usage: wgpu::BufferUsages::VERTEX }) })
    }

    /// Each size's groups reading the frame's depth `depth`, into targets of `sizes`.
    pub fn bind(&self, device: &wgpu::Device, samplers: &mut Samplers, depth: &wgpu::TextureView, sizes: impl IntoIterator<Item = (u32, u32)>) -> Vec<Vec<wgpu::BindGroup>> {
        self.screens.iter().zip(sizes).map(|(s, size)| s.bind_neutral(device, samplers, &[("g_tDepth", depth)], size, size)).collect()
    }

    /// Records the pass of size `k` into `into`, bound to `groups`, over `area` of it (x, y, how
    /// wide, how high) or all.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder, k: usize, groups: &[wgpu::BindGroup], into: &wgpu::TextureView, area: Option<[u32; 4]>) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("DownsampleDepth"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: into, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some([x, y, w, h]) = area {
            pass.set_scissor_rect(x, y, w, h);
        }
        if let Some(screen) = self.screens.get(k) {
            screen.draw(&mut pass, groups, &self.triangle);
        }
    }
}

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

/// The frame's MBOIT: its programs, its targets (kept while the frame's size stays).
pub struct Mboit {
    device: wgpu::Device,
    composite: Screen,
    depths: Depths,
    low_hi: Screen,
    low_hi_output: Screen,
    hi_low: Screen,
    samplers: Mutex<Samplers>,
    quad: wgpu::Buffer,
    frame: Mutex<Option<(Arc<Frame>, Arc<Groups>)>>,
}

impl std::fmt::Debug for Mboit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mboit").finish_non_exhaustive()
    }
}

impl Mboit {
    /// Built for a frame of `output` (its depth read, not written, as `mboitfinal` lays the
    /// light over it).
    pub fn new(device: &wgpu::Device, library: &mut Library, output: crate::Targets) -> Result<Mboit, String> {
        // The translucents' upscale ignores the smokes' depth (`bIgnoreSmokeDepth` 1, set on
        // "Translucent 1/2"'s) and keeps what is behind them
        // (`r_csgo_smoke_upscale_discard_pixels_behind` 0: `bDiscardSmokeBehind`).
        let upscale = [("g_bIgnoreSmokeDepth".to_owned(), [1.0, 0.0, 0.0, 0.0]), ("g_bDiscardSmokeBehind".to_owned(), [0.0; 4])];
        const COMBINE: &str = "mboit_mixed_combine";
        let moments = [ZEROTH, MOMENTS, EXTRA];
        Ok(Mboit {
            composite: composite(device, library, output)?,
            depths: Depths::new(device, library, output.samples, &[1, MIXED_SCALE])?,
            low_hi: Screen::build(device, library, COMBINE, &[("D_LOW_HI", 1)], &upscale, &screen_target(&moments, ADD))?,
            low_hi_output: Screen::build(device, library, COMBINE, &[("D_LOW_HI_OUTPUT", 1)], &upscale, &screen_target(&[OUTPUT], ADD))?,
            hi_low: Screen::build(device, library, COMBINE, &[("D_HI_LOW", 1)], &[], &screen_target(&moments, REPLACE))?,
            samplers: Mutex::new(Samplers::default()),
            quad: quad(device, &QUAD),
            frame: Mutex::new(None),
            device: device.clone(),
        })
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
        let frame = Arc::new(Frame { full: Targets::new(&self.device, size, ""), mixed: Targets::new(&self.device, mixed, "_MR") });
        let groups = Arc::new(self.groups(&frame));
        *kept = Some((Arc::clone(&frame), Arc::clone(&groups)));
        (frame, groups)
    }

    /// The bind groups of a frame's targets: the translucents' upscales', the downsample's,
    /// `mboitfinal`'s.
    fn groups(&self, frame: &Frame) -> Groups {
        let (full, mixed) = (&frame.full, &frame.mixed);
        let low = [
            ("g_tZeroth_Moment", &mixed.zeroth),
            ("g_tMoments", &mixed.moments),
            ("g_tMoments_Extra", &mixed.extra),
            ("g_tOutput", &mixed.output),
            ("g_tlowResDepth", &mixed.depth_read),
            ("g_thiResDepth", &full.depth_read),
        ];
        let high = [("g_tZeroth_Moment", &full.zeroth), ("g_tMoments", &full.moments), ("g_tMoments_Extra", &full.extra)];
        let mut samplers = self.samplers.lock().unwrap_or_else(PoisonError::into_inner);
        let mut bind = |screen: &Screen, textures: &[(&str, &wgpu::TextureView)], size: (u32, u32)| screen.bind_neutral(&self.device, &mut samplers, textures, size, mixed.size);
        Groups {
            low_hi: bind(&self.low_hi, &low, full.size),
            low_hi_output: bind(&self.low_hi_output, &low, full.size),
            hi_low: bind(&self.hi_low, &high, mixed.size),
            composite: bind(&self.composite, &[("g_tMoitFinal", &full.output), ("g_tZeroth_Moment", &full.zeroth)], full.size),
        }
    }

    /// Records the passes for `frame`: the frame's depth (`frame_depth`) resolved and brought
    /// down to the mixed resolution, then the moments and the light at both resolutions as
    /// `draw` draws each step (`mixed`: anything at the mixed resolution), the mixed
    /// resolution's laid into the frame's size.
    pub fn passes(&self, encoder: &mut wgpu::CommandEncoder, frame: &Frame, frame_depth: &wgpu::TextureView, mixed: bool, draw: impl Fn(Step, &mut wgpu::RenderPass<'_>)) {
        let (_, groups) = self.kept(frame.full.size);
        let (full, low) = (&frame.full, &frame.mixed);
        let depths = self.depths.bind(&self.device, &mut self.samplers.lock().unwrap_or_else(PoisonError::into_inner), frame_depth, [full.size, low.size]);
        for (k, (t, groups)) in [full, low].into_iter().zip(&depths).enumerate().take(if mixed { 2 } else { 1 }) {
            self.depths.record(encoder, k, groups, &t.depth, None);
        }
        let tested = |view| Some(wgpu::RenderPassDepthStencilAttachment { view, depth_ops: None, stencil_ops: None });
        let pass = |encoder: &mut wgpu::CommandEncoder, name: &str, colour: &[Option<wgpu::RenderPassColorAttachment<'_>>], depth: Option<wgpu::RenderPassDepthStencilAttachment<'_>>, step: Option<Step>, screen: Option<(&Screen, &[wgpu::BindGroup])>| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some(name), color_attachments: colour, depth_stencil_attachment: depth, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None });
            if let Some(step) = step {
                draw(step, &mut pass);
            }
            if let Some((screen, groups)) = screen {
                screen.draw(&mut pass, groups, &self.quad);
            }
        };
        pass(encoder, "Dynamic - MBOIT Pass 1", &moments_cleared(full), tested(&full.depth), Some(Step::Moments), None);
        if mixed {
            pass(encoder, "MBOIT(1) Translucent 1/2", &moments_cleared(low), tested(&low.depth), Some(Step::MixedMoments), None);
            pass(encoder, "MBOIT(1) Upscale (2)", &moments_kept(full), None, None, Some((&self.low_hi, &groups.low_hi)));
            pass(encoder, "MBOIT(1) Downsample (2)", &moments_cleared(low), None, None, Some((&self.hi_low, &groups.hi_low)));
        }
        pass(encoder, "Dynamic - MBOIT Pass 2", &[clear(&full.output)], tested(&full.depth), Some(Step::Light), None);
        if mixed {
            pass(encoder, "MBOIT(2) Translucent 1/2", &[clear(&low.output)], tested(&low.depth), Some(Step::MixedLight), None);
            pass(encoder, "MBOIT(2) Upscale (2)", &[keep(&full.output)], None, None, Some((&self.low_hi_output, &groups.low_hi_output)));
        }
    }

    /// `mboitfinal`'s draw of `frame`'s light over the frame, into the frame's pass.
    pub fn composite(&self, frame: &Frame, pass: &mut wgpu::RenderPass<'_>) {
        let (_, groups) = self.kept(frame.full.size);
        self.composite.draw(pass, &groups.composite, &self.quad);
    }
}

/// `view` as a pass's colour target, cleared to `colour` or kept.
pub(crate) fn attached(view: &wgpu::TextureView, colour: Option<wgpu::Color>) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    let load = colour.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear);
    Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })
}

fn clear(view: &wgpu::TextureView) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    attached(view, Some(wgpu::Color::TRANSPARENT))
}

fn keep(view: &wgpu::TextureView) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    attached(view, None)
}

fn moments_kept(t: &Targets) -> [Option<wgpu::RenderPassColorAttachment<'_>>; 3] {
    [keep(&t.zeroth), keep(&t.moments), keep(&t.extra)]
}

fn moments_cleared(t: &Targets) -> [Option<wgpu::RenderPassColorAttachment<'_>>; 3] {
    [clear(&t.zeroth), clear(&t.moments), clear(&t.extra)]
}

/// The bind groups of a frame's targets.
struct Groups {
    low_hi: Vec<wgpu::BindGroup>,
    low_hi_output: Vec<wgpu::BindGroup>,
    hi_low: Vec<wgpu::BindGroup>,
    composite: Vec<wgpu::BindGroup>,
}
