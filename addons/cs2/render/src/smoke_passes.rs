//! The smokes' passes of a frame (client `sub_1811D55A0`: `r_csgo_smoke_fullres_pass` 1,
//! `r_csgo_volume_mboit_optimization` 1): the smokes that look big drawn at a quarter of the
//! frame's size, the others at half, all of them once more at its size where the depth behind
//! them breaks. At each size the smokes' mask ("Smoke Mask Scale:k"), then their moments with
//! the light and depth they leave ("MBOIT(1) Smoke 1/4", "… 1/2", "… Full"), then their light
//! ("MBOIT(2) Smoke …"); the smaller laid into the larger by `mboit_mixed_combine` ("MBOIT(k)
//! Upscale (4)", "… (2)", the first keeping what the frame's size drew: `D_KEEP_FULL_RES`),
//! their smoke depths together at half ("Upscale Smoke Depth"); `mboitfinal` over the frame.
//!
//! What is not CS2's, the picture the same to a few levels of 255:
//! - every pass draws in the part of the screen the smokes are in, no more;
//! - a size with no smokes of its own has no passes;
//! - in these targets there is nothing but smokes, so their moments do not go up to the
//!   frame's size and back down to half ("MBOIT(1) Downsample (2)"): half's light reads what its
//!   own smokes left there with a quarter's brought up, a quarter's light that brought back down
//!   ("… (4)": it evens out the march's noise, dark specks inside a smoke without it); the
//!   frame's size takes the zeroth alone, all that `mboitfinal` reads;
//! - what the passes bind stays from frame to frame, as long as the same sizes draw: their
//!   constant blocks alone change, all in one buffer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use cs2_assets::spirv::Member;

use crate::mboit::{self, ADD, Depths, EXTRA, MOMENTS, OUTPUT, REPLACE, Screen, VIEW_BLOCK, ZEROTH, screen_target};
use crate::particle_scene::ParticleScene;
use crate::smoke_render::{Kind, SmokeRender};
use crate::vfx::bind::{Bind, block_name};
use crate::vfx::{Library, Pipe, Samplers, Shader, align_block};

/// The sizes drawn at, and the frame's size over each.
pub(crate) const FULL: usize = 0;
pub(crate) const HALF: usize = 1;
pub(crate) const QUARTER: usize = 2;
pub(crate) const SCALES: [u32; 3] = [1, 2, 4];

/// The smokes' targets' formats (rendersystem's 39, 15, 33, 67: Vulkan's R16_SFLOAT,
/// R16G16B16A16_SFLOAT, R16G16_SFLOAT, R8_UNORM), the depth's cleared to 2 ("ClearSmokeTargets":
/// `dword_181ABFEB8`; below 1 where a smoke is).
pub(crate) const MASK: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
pub(crate) const COLOUR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub(crate) const REACH: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
pub(crate) const OPACITY: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const NO_REACH: wgpu::Color = wgpu::Color { r: 2.0, g: 2.0, b: 2.0, a: 2.0 };
const NOTHING: wgpu::Color = wgpu::Color::TRANSPARENT;

/// Six smokes' first pass writes no extra moments (CS2's six-instance programs).
pub(crate) const SIX: usize = 6;

/// The smoke programs' full-screen square: clip corners (Y up; the vertex program flips its
/// output), UVs (V down: its ray through the clip point (2u − 1, 1 − 2v)).
const SMOKE_QUAD: [[f32; 4]; 4] = [[-1.0, -1.0, 0.0, 1.0], [1.0, -1.0, 1.0, 1.0], [-1.0, 1.0, 0.0, 0.0], [1.0, 1.0, 1.0, 0.0]];

/// One size's targets ("SmokeVolumeMaskTex_k" and the rest of `sub_1811F8420`'s): the moments,
/// the light and the depth behind; the mask (each pixel the sum of `1 << k` of the smokes `k`
/// it is to draw), the light and depth the first pass leaves ("SmokeVolumeOptimTex_Color_k",
/// "…_Depth_k").
pub(crate) struct Level {
    pub t: mboit::Targets,
    pub mask: wgpu::TextureView,
    pub colour: wgpu::TextureView,
    pub reach: wgpu::TextureView,
}

/// The targets of a frame, by size; the smaller sizes' opacity ("SmokeVolumeOppacityTex_k":
/// half's, a quarter's), and both smaller sizes' smoke depths together, at half
/// ("SmokeVolumeOptimTex_DepthCombined_k").
pub(crate) struct Levels {
    pub at: [Level; 3],
    pub opacity: [wgpu::TextureView; 2],
    together: wgpu::TextureView,
}

impl Levels {
    pub fn new(device: &wgpu::Device, size: (u32, u32)) -> Levels {
        let sized = |k: usize| (size.0 / SCALES[k], size.1 / SCALES[k]);
        let view = |k: usize, name: &str, format: wgpu::TextureFormat| mboit::target(device, sized(k), &format!("{name}_{}", SCALES[k]), format).create_view(&Default::default());
        let level = |k: usize| Level {
            t: mboit::Targets::new(device, sized(k), &format!("_smoke_{}", SCALES[k])),
            mask: view(k, "SmokeVolumeMaskTex", MASK),
            colour: view(k, "SmokeVolumeOptimTex_Color", COLOUR),
            reach: view(k, "SmokeVolumeOptimTex_Depth", REACH),
        };
        Levels {
            at: [level(FULL), level(HALF), level(QUARTER)],
            opacity: [HALF, QUARTER].map(|k| view(k, "SmokeVolumeOppacityTex", OPACITY)),
            together: view(HALF, "SmokeVolumeOptimTex_DepthCombined", REACH),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.at[FULL].t.size
    }
}

/// The programs that bring the sizes together and lay them over the frame.
pub(crate) struct Screens {
    device: wgpu::Device,
    depths: Depths,
    quarter_half: Screen,
    together: Screen,
    half_full: Screen,
    half_quarter: Screen,
    quarter_half_light: Screen,
    half_full_light: Screen,
    composite: Screen,
    /// The square they are drawn over, and the smoke programs'.
    quad: wgpu::Buffer,
    smoke_quad: wgpu::Buffer,
}

impl Screens {
    /// Laying the smokes over a frame of `output`.
    pub fn new(device: &wgpu::Device, library: &mut Library, output: crate::Targets) -> Result<Screens, String> {
        // The smokes' upscales (`sub_1811DCD80`) follow the smokes' depth (`bIgnoreSmokeDepth`
        // unset) and keep what is behind them (`r_csgo_smoke_upscale_discard_pixels_behind` 0:
        // `bDiscardSmokeBehind`).
        let layer = [("g_bIgnoreSmokeDepth".to_owned(), [0.0; 4]), ("g_bDiscardSmokeBehind".to_owned(), [0.0; 4])];
        let mut combine = |combo: &[(&str, i64)], formats: &[wgpu::TextureFormat], blend| Screen::build(device, library, "mboit_mixed_combine", combo, &layer, &screen_target(formats, blend));
        let moments = [ZEROTH, MOMENTS, EXTRA];
        Ok(Screens {
            quarter_half: combine(&[("D_LOW_HI", 1)], &moments, ADD)?,
            together: combine(&[("D_LOW_HI", 1), ("D_UPSCALE_SMOKE_DEPTH", 1)], &[REACH], REPLACE)?,
            half_full: combine(&[("D_LOW_HI", 1), ("D_KEEP_FULL_RES", 1)], &moments[..1], ADD)?,
            half_quarter: combine(&[("D_HI_LOW", 1)], &moments, REPLACE)?,
            quarter_half_light: combine(&[("D_LOW_HI_OUTPUT", 1)], &[OUTPUT], ADD)?,
            half_full_light: combine(&[("D_LOW_HI_OUTPUT", 1), ("D_KEEP_FULL_RES", 1)], &[OUTPUT], ADD)?,
            composite: mboit::composite(device, library, output)?,
            depths: Depths::new(device, library, output.samples, &SCALES)?,
            quad: mboit::quad(device, &mboit::QUAD),
            smoke_quad: mboit::quad(device, &SMOKE_QUAD),
            device: device.clone(),
        })
    }
}

/// What fills a constant block of the passes: the view at a size, the view as the upscales read
/// it, the view's `PerViewConstantBufferCsgo_t` at a size, the scene's light, a size's smokes,
/// its mask's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fill {
    View(usize),
    Upscale,
    Csgo(usize),
    Lighting,
    Smokes(usize),
    Mask(usize),
}

/// The passes' constant blocks side by side in one buffer, all their bytes written at once, a
/// frame's.
pub(crate) struct Blocks {
    buffer: wgpu::Buffer,
    bytes: Vec<u8>,
    align: usize,
    placed: Vec<Placed>,
}

/// A block in [`Blocks`]: what fills it, where it lies, its members.
struct Placed {
    fill: Fill,
    at: usize,
    size: usize,
    members: Vec<Member>,
}

/// As much as all the blocks may take.
const ROOM: usize = 1 << 18;

/// What a program's blocks are bound to, by set and binding.
type Bound = Vec<((u32, u32), Bind)>;

impl Blocks {
    fn new(device: &wgpu::Device) -> Blocks {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("cs2 smoke blocks"), size: ROOM as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        Blocks { buffer, bytes: Vec::new(), align: device.limits().min_uniform_buffer_offset_alignment as usize, placed: Vec::new() }
    }

    /// The blocks of `pipe` that `fill` has a filling for (by name) given places: what each is
    /// bound to, by set and binding.
    pub fn place(&mut self, pipe: &Pipe, shader: &Shader, fill: impl Fn(&str) -> Option<Fill>) -> Result<Bound, String> {
        let stages = [(&pipe.vs, &shader.vs), (&pipe.ps, &shader.ps)];
        let mut out = Vec::new();
        for (set, binding) in pipe.uniform_blocks() {
            let (Some(fill), Some((size, members))) = (block_name(&stages, set, binding).and_then(&fill), pipe.block(set, binding)) else { continue };
            let (at, size) = (self.bytes.len().next_multiple_of(self.align), size as usize);
            if at + size > ROOM {
                return Err(format!("their constant blocks take more than {ROOM} bytes"));
            }
            self.bytes.resize(at + size, 0);
            self.placed.push(Placed { fill, at, size, members: members.to_vec() });
            out.push(((set, binding), Bind { buffer: self.buffer.clone(), part: Some((at as u64, size as u64)) }));
        }
        Ok(out)
    }

    /// Every block filled anew with what `bytes` gives for it, for the frame about to be
    /// submitted.
    pub fn write<'a>(&mut self, queue: &wgpu::Queue, bytes: impl Fn(Fill) -> &'a [u8]) {
        for p in &self.placed {
            align_block(&mut self.bytes[p.at..p.at + p.size], &p.members, bytes(p.fill));
        }
        queue.write_buffer(&self.buffer, 0, &self.bytes);
    }
}

/// A pass over a size: its targets, each cleared or kept, and what it draws (`None`: the targets
/// are cleared, no more).
struct Pass {
    label: &'static str,
    level: usize,
    colour: Vec<(wgpu::TextureView, Option<wgpu::Color>)>,
    draw: Option<Square>,
}

/// A full-screen square to draw: its program, what that reads, its corners.
struct Square {
    pipeline: wgpu::RenderPipeline,
    groups: Vec<wgpu::BindGroup>,
    corners: wgpu::Buffer,
}

/// The passes of the frames in which the same sizes draw the same smokes' programs into the same
/// targets.
pub(crate) struct Passes {
    screens: Arc<Screens>,
    levels: Arc<Levels>,
    list: Vec<Pass>,
    composite: Vec<wgpu::BindGroup>,
    /// Half has no smokes, but its smoke depth is read: it holds none once cleared.
    cleared: Option<AtomicBool>,
    /// The frame's depth (as last given) bound for `downsample_depth`, by size.
    depths: Mutex<Option<(wgpu::TextureView, Vec<Vec<wgpu::BindGroup>>)>>,
}

impl Passes {
    /// The passes of `counts` smokes (at the frame's size, at half, at a quarter: six at the
    /// most, more drawn as six are) of `render`'s in `scene`, and the blocks they read;
    /// `Ok(None)` while a program of theirs is not built.
    pub fn new(render: &SmokeRender, screens: &Arc<Screens>, levels: &Arc<Levels>, scene: &ParticleScene, counts: [usize; 3]) -> Result<Option<(Passes, Blocks)>, String> {
        let device = &screens.device;
        let mut blocks = Blocks::new(device);
        let mut samplers = Samplers::default();
        let [full, half, quarter] = &levels.at;
        let draws = counts.map(|n| n > 0);
        let mut list = Vec::new();
        // The smokes' own programs, bound at each size.
        let smoke = |blocks: &mut Blocks, kind: Kind, k: usize| -> Result<Option<Square>, String> {
            let Some(draw) = render.pipe(kind, k, counts[k]) else { return Ok(None) };
            let groups = render.bind(&draw, scene, levels, draws, blocks, kind, k)?;
            Ok(Some(Square { pipeline: draw.pipe.pipeline.clone(), groups, corners: screens.smoke_quad.clone() }))
        };
        // The smaller sizes first: half's mask leaves out what a quarter's smokes hide, the
        // frame's what either drew well enough.
        for k in [QUARTER, HALF, FULL].into_iter().filter(|&k| draws[k]) {
            let level = &levels.at[k];
            let clear = |view: &wgpu::TextureView| (view.clone(), Some(NOTHING));
            let Some(mask) = smoke(&mut blocks, Kind::Mask, k)? else { return Ok(None) };
            list.push(Pass { label: "Smoke Mask", level: k, colour: vec![clear(&level.mask)], draw: Some(mask) });
            let six = counts[k] >= SIX;
            if six {
                list.push(Pass { label: "MBOIT(1) Smoke Extra", level: k, colour: vec![clear(&level.t.extra)], draw: None });
            }
            let mut colour = vec![clear(&level.t.zeroth), clear(&level.t.moments)];
            if !six {
                colour.push(clear(&level.t.extra));
            }
            colour.extend([clear(&level.colour), (level.reach.clone(), Some(NO_REACH))]);
            if k != FULL {
                colour.push(clear(&levels.opacity[k - 1]));
            }
            let Some(moments) = smoke(&mut blocks, Kind::Moments, k)? else { return Ok(None) };
            list.push(Pass { label: "MBOIT(1) Smoke", level: k, colour, draw: Some(moments) });
        }
        let blank = render.blank();
        // What an upscale reads: the low size's moments (the zeroth, or all) and light, both
        // sizes' depths, the smoke depth given ([`Screens`]), the frame's size's mask.
        fn reads<'a>(low: &'a Level, high: &'a Level, reach: &'a wgpu::TextureView, full: &'a Level, rest: Option<&'a wgpu::TextureView>) -> [(&'static str, &'a wgpu::TextureView); 8] {
            [
                ("g_tZeroth_Moment", &low.t.zeroth),
                ("g_tMoments", rest.unwrap_or(&low.t.moments)),
                ("g_tMoments_Extra", rest.unwrap_or(&low.t.extra)),
                ("g_tOutput", &low.t.output),
                ("g_tlowResDepth", &low.t.depth_read),
                ("g_thiResDepth", &high.t.depth_read),
                ("g_tMboitOptimDepthTexture", reach),
                ("g_tSmokeFullResMask", &full.mask),
            ]
        }
        let square = |screen: &Screen, groups: Vec<wgpu::BindGroup>| Square { pipeline: screen.pipe.pipeline.clone(), groups, corners: screens.quad.clone() };
        let mut lay = |blocks: &mut Blocks, screen: &Screen, textures: &[(&str, &wgpu::TextureView)], low: (u32, u32)| -> Result<Square, String> {
            let placed = blocks.place(&screen.pipe, &screen.shader, |name| (name == VIEW_BLOCK).then_some(Fill::Upscale))?;
            let view = |set: u32, binding: u32| placed.iter().find(|(at, _)| *at == (set, binding)).map(|(_, b)| b.clone());
            Ok(square(screen, screen.bind(device, &mut samplers, textures, &view, low)))
        };
        // Half's targets hold its smokes', if it has any.
        let into_half = (!draws[HALF]).then_some(NOTHING);
        if draws[QUARTER] {
            let colour = [&half.t.zeroth, &half.t.moments, &half.t.extra].map(|v| (v.clone(), into_half)).to_vec();
            let draw = lay(&mut blocks, &screens.quarter_half, &reads(quarter, half, &quarter.reach, full, None), quarter.t.size)?;
            list.push(Pass { label: "MBOIT(1) Upscale (4)", level: HALF, colour, draw: Some(draw) });
            let depths = [("g_tMboitOptimDepthHalfTexture", &half.reach), ("g_tMboitOptimDepthQuarterTexture", &quarter.reach)];
            let draw = lay(&mut blocks, &screens.together, &depths, quarter.t.size)?;
            list.push(Pass { label: "Upscale Smoke Depth", level: HALF, colour: vec![(levels.together.clone(), Some(NO_REACH))], draw: Some(draw) });
        }
        let reach = if draws[QUARTER] { &levels.together } else { &half.reach };
        let draw = lay(&mut blocks, &screens.half_full, &reads(half, full, reach, full, Some(blank)), half.t.size)?;
        list.push(Pass { label: "MBOIT(1) Upscale (2)", level: FULL, colour: vec![(full.t.zeroth.clone(), None)], draw: Some(draw) });
        if draws[QUARTER] {
            let high = [("g_tZeroth_Moment", &half.t.zeroth), ("g_tMoments", &half.t.moments), ("g_tMoments_Extra", &half.t.extra)];
            let groups = screens.half_quarter.bind_neutral(device, &mut Samplers::default(), &high, quarter.t.size, quarter.t.size);
            let colour = [&quarter.t.zeroth, &quarter.t.moments, &quarter.t.extra].map(|v| (v.clone(), Some(NOTHING))).to_vec();
            list.push(Pass { label: "MBOIT(1) Downsample (4)", level: QUARTER, colour, draw: Some(square(&screens.half_quarter, groups)) });
        }
        for k in [QUARTER, HALF, FULL].into_iter().filter(|&k| draws[k]) {
            let Some(light) = smoke(&mut blocks, Kind::Light, k)? else { return Ok(None) };
            list.push(Pass { label: "MBOIT(2) Smoke", level: k, colour: vec![(levels.at[k].t.output.clone(), Some(NOTHING))], draw: Some(light) });
        }
        if draws[QUARTER] {
            let draw = lay(&mut blocks, &screens.quarter_half_light, &reads(quarter, half, &quarter.reach, full, None), quarter.t.size)?;
            list.push(Pass { label: "MBOIT(2) Upscale (4)", level: HALF, colour: vec![(half.t.output.clone(), into_half)], draw: Some(draw) });
        }
        let draw = lay(&mut blocks, &screens.half_full_light, &reads(half, full, reach, full, None), half.t.size)?;
        list.push(Pass { label: "MBOIT(2) Upscale (2)", level: FULL, colour: vec![(full.t.output.clone(), None)], draw: Some(draw) });
        let light = [("g_tMoitFinal", &full.t.output), ("g_tZeroth_Moment", &full.t.zeroth)];
        let composite = screens.composite.bind_neutral(device, &mut Samplers::default(), &light, full.t.size, half.t.size);
        let cleared = (draws[QUARTER] && !draws[HALF]).then(|| AtomicBool::new(false));
        Ok(Some((Passes { screens: Arc::clone(screens), levels: Arc::clone(levels), list, composite, cleared, depths: Mutex::new(None) }, blocks)))
    }

    /// Records them against the frame's depth `depth` as drawn so far, over `area` of the frame
    /// (its corners, in pixels).
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView, area: [u32; 4]) {
        let within = |k: usize| {
            let (scale, (w, h)) = (SCALES[k], self.levels.at[k].t.size);
            let (x, y) = ((area[0] / scale).min(w), (area[1] / scale).min(h));
            [x, y, area[2].div_ceil(scale).min(w) - x, area[3].div_ceil(scale).min(h) - y]
        };
        {
            let mut bound = self.depths.lock().unwrap_or_else(PoisonError::into_inner);
            if bound.as_ref().is_none_or(|(of, _)| of != depth) {
                let sizes = self.levels.at.iter().map(|l| l.t.size);
                *bound = Some((depth.clone(), self.screens.depths.bind(&self.screens.device, &mut Samplers::default(), depth, sizes)));
            }
            for (k, groups) in bound.iter().flat_map(|(_, groups)| groups).enumerate() {
                self.screens.depths.record(encoder, k, groups, &self.levels.at[k].t.depth, Some(within(k)));
            }
        }
        let begin = |encoder: &mut wgpu::CommandEncoder, label: &str, colour: &[Option<wgpu::RenderPassColorAttachment<'_>>]| {
            let of = wgpu::RenderPassDescriptor { label: Some(label), color_attachments: colour, depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None };
            encoder.begin_render_pass(&of).forget_lifetime()
        };
        if self.cleared.as_ref().is_some_and(|done| !done.swap(true, Ordering::Relaxed)) {
            drop(begin(encoder, "ClearSmokeTargets", &[mboit::attached(&self.levels.at[HALF].reach, Some(NO_REACH))]));
        }
        for p in &self.list {
            let colour: Vec<_> = p.colour.iter().map(|(view, colour)| mboit::attached(view, *colour)).collect();
            let mut pass = begin(encoder, p.label, &colour);
            let [x, y, w, h] = within(p.level);
            let Some(square) = p.draw.as_ref().filter(|_| w > 0 && h > 0) else { continue };
            pass.set_scissor_rect(x, y, w, h);
            pass.set_pipeline(&square.pipeline);
            for (i, g) in square.groups.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            pass.set_vertex_buffer(0, square.corners.slice(..));
            pass.draw(0..4, 0..1);
        }
    }

    /// `mboitfinal`'s draw of their light over the frame, into the frame's pass (its scissor
    /// left open).
    pub fn lay(&self, pass: &mut wgpu::RenderPass<'_>, area: [u32; 4]) {
        let (w, h) = self.levels.size();
        pass.set_scissor_rect(area[0], area[1], area[2] - area[0], area[3] - area[1]);
        self.screens.composite.draw(pass, &self.composite, &self.screens.quad);
        pass.set_scissor_rect(0, 0, w, h);
    }
}
