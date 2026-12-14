//! CS2's sniper scope: client.dll's "Legacy Sniper Scope" layer (`sub_1811E80E0`), which
//! `CRenderingPipelineCsgo` (`sub_1811E4110`) adds after "PostProcessing" while the local pawn
//! is scoped with a sniper rifle. It draws `materials/effects/legacy_sniper_scope.vmat`
//! (`legacy_sniper_scope.vfx`, the installed CS2's own program) over the whole frame: the
//! post-processed frame (`FramebufferInput`, the "postprocess_target" the post-processing is
//! redirected into) seen through the lens, its black surround and the cross lines.
//!
//! What the layer is given each frame is the pawn's (`sub_1808DCE70`), see [`Params::of`]. Its
//! `LegacySniperScopeBob` is the weapon's two floats at `0x1a18` times 540/7, which nothing in
//! client.dll writes after the constructor's zeroes: the scope does not bob, and none is given
//! here. `r_csgo_stencil_sniper_zoom`'s stencil (`CSniperZoomStencilRenderer`: the frame's
//! sides, each half of width less height, left undrawn under the surround) saves work and
//! shows nothing; it is not reproduced.

use crate::vfx::bind::Sources;
use crate::vfx::textures::Textures;
use crate::vfx::{Combos, Library, Pipe, Samplers, Target};

/// The program and its only combos (no static or dynamic ones).
const SHADER: &str = "legacy_sniper_scope";
const COMBOS: Combos = Combos { vs: (0, 0), ps: (0, 0) };
/// The frame the program reads.
const FRAME: &str = "g_tFramebuffer";
/// `PerViewConstantBuffer_t` as far as the program reads it (byte offsets, scenesystem
/// `sub_1800E8E40`): the viewport's share of its target, its corner, its size, one over it.
const VIEW: usize = 0x1e0;
mod view {
    pub const VIEWPORT_OF_TARGET: usize = 304;
    pub const VIEWPORT_CORNER: usize = 320;
    pub const VIEWPORT_SIZE: usize = 328;
    pub const INV_VIEWPORT_SIZE: usize = 336;
}
/// The variables the layer sets, by its attributes: `LegacySniperScopeInaccuracy`,
/// `LegacySniperScopeLineWidth`, `LegacySniperScopeSpreadGap` (`LegacySniperScopeBob`'s stays
/// zero).
const VARIABLES: [&str; 3] = ["g_flSniperScopeInaccuracy", "g_nSniperScopeLineWidth", "g_nSpreadGap"];
/// The most the material constants take here.
const GLOBALS: usize = 64;
/// A triangle over the whole frame (`vPositionSs`: clip space).
const TRIANGLE: [[f32; 3]; 3] = [[-1.0, -1.0, 0.5], [3.0, -1.0, 0.5], [-1.0, 3.0, 0.5]];

/// What the scoped player's rifle and state are, as the pawn reads them for the layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scoped {
    /// The rifle's inaccuracy now with its spread (`GetInaccuracy() + GetSpread()`), and
    /// standing still (`m_flInaccuracyStand` of the zoomed mode).
    pub spread: f32,
    pub steady: f32,
    /// `m_zoomLevel` is 2.
    pub second_zoom: bool,
    /// The field of view zoomed to (degrees).
    pub fov: f32,
    /// Seconds since `m_flTimeOfLastInjury`, if hurt before.
    pub hurt_for: Option<f32>,
    /// `cl_crosshair_sniper_width` and `cl_sniper_show_inaccuracy`.
    pub line_width: i32,
    pub show_inaccuracy: bool,
}

/// The layer's attributes for a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    pub inaccuracy: f32,
    pub line_width: i32,
    pub spread_gap: i32,
}

impl Params {
    /// `sub_1808DCE70` for a frame `height` pixels high, from `m_vClientScopeInaccuracy` as
    /// `sub_180C907C0` sets it: x the inaccuracy over the standing one, half as much again at
    /// the second zoom; y the inaccuracy and spread. The layer's inaccuracy is x and 0.05
    /// fading over the half second after an injury, within 0..1; its gap is the spread's reach
    /// in pixels of a frame 480 high (`320 y / tan(fov / 2)`), rounded as `cvtss2si` does,
    /// when shown.
    pub fn of(s: &Scoped, height: u32) -> Params {
        let x = (s.spread - s.steady) * if s.second_zoom { 1.5 } else { 1.0 };
        let hurt = s.hurt_for.map_or(0.0, |t| 0.05 - (t + t).clamp(0.0, 1.0) * 0.05);
        let gap = (height as f32 / 480.0) * (s.spread * 320.0 / (s.fov * 0.017_453_292 * 0.5).tan());
        Params { inaccuracy: (hurt + x).clamp(0.0, 1.0), line_width: s.line_width, spread_gap: if s.show_inaccuracy { gap.round_ties_even() as i32 } else { 0 } }
    }
}

/// The frame the post-processing is redirected into for the layer to read, and the groups
/// binding it.
struct Input {
    size: (u32, u32),
    view: wgpu::TextureView,
    groups: Vec<wgpu::BindGroup>,
}

/// The layer, built for a target's format and samples.
pub struct Pass {
    format: wgpu::TextureFormat,
    samples: u32,
    pipe: Pipe,
    shader: std::sync::Arc<crate::vfx::Shader>,
    values: [Vec<cs2_assets::vfxeval::Value>; 2],
    /// The view block, where it is bound (set, binding) and how it is laid out.
    view: wgpu::Buffer,
    view_at: (u32, u32),
    view_layout: (u32, Vec<cs2_assets::spirv::Member>),
    /// The material constants, where they are bound, their size, and where [`VARIABLES`] sit in
    /// them.
    globals: wgpu::Buffer,
    globals_at: (u32, u32),
    globals_size: usize,
    offsets: [usize; 3],
    triangle: wgpu::Buffer,
    samplers: Samplers,
    solid: Textures,
    input: Option<Input>,
}

impl std::fmt::Debug for Pass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "scope::Pass({:?} x{})", self.format, self.samples)
    }
}

impl Pass {
    /// The layer into a target of `format` and `samples`; `None` (logged) when the installed
    /// CS2's program cannot be built.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Option<Pass> {
        use wgpu::util::DeviceExt;
        let mut library = Library::new();
        let shader = library.shader(SHADER)?;
        let target = Target {
            format: Some(format),
            blend: None,
            write: wgpu::ColorWrites::ALL,
            extra: Vec::new(),
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull: None,
            depth: None,
            samples,
            encode: false,
            unfilterable: &[],
        };
        let vertex = |_: &[cs2_assets::spirv::Input]| vec![(12, wgpu::VertexStepMode::Vertex, vec![wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 }])];
        let pipe = Pipe::build(device, &library, SHADER, &shader, COMBOS, vertex, &target).map_err(|e| log::warn!("CS2 sniper scope shader: {e}")).ok()?;
        // Its two blocks (unnamed as compiled): the view's holds the viewport's size, the
        // other is the material constants.
        let block = |view: bool| {
            pipe.ps.reflection.bindings.iter().find_map(|b| match &b.kind {
                cs2_assets::spirv::BindingKind::Uniform { members, .. } if members.iter().any(|m| m.offset as usize == view::VIEWPORT_SIZE) == view => Some((b.set, b.binding)),
                _ => None,
            })
        };
        let (Some(view_at), Some(globals_at)) = (block(true), block(false)) else {
            log::warn!("CS2 sniper scope shader: its blocks are not as expected");
            return None;
        };
        let (view_size, view_members) = pipe.block(view_at.0, view_at.1).map(|(s, m)| (s, m.to_vec()))?;
        let (globals_size, globals_members) = pipe.block(globals_at.0, globals_at.1)?;
        // Where each variable the layer sets sits in the material constants.
        let offset = |name: &str| {
            let variable = shader.ps.variables.iter().position(|v| v.name == name)?;
            let (_, at) = pipe.ps.layout.constants.iter().find(|(v, _)| *v == variable)?;
            globals_members.iter().find(|m| m.offset == at * 4).map(|m| m.aligned as usize)
        };
        let offsets = [offset(VARIABLES[0])?, offset(VARIABLES[1])?, offset(VARIABLES[2])?];
        let globals_size = globals_size as usize;
        if globals_size > GLOBALS || offsets.iter().any(|o| o + 4 > globals_size) {
            log::warn!("CS2 sniper scope shader: its constants are not as expected");
            return None;
        }
        let buffer = |label: &str, size: usize| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: size as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let view = buffer("cs2 sniper scope view", view_size as usize);
        let globals = buffer("cs2 sniper scope constants", globals_size);
        let triangle = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 sniper scope triangle"), contents: bytemuck::cast_slice(&TRIANGLE), usage: wgpu::BufferUsages::VERTEX });
        let values = [shader.vs.values(&[], &[]), shader.ps.values(&[], &[])];
        Some(Pass {
            format,
            samples,
            pipe,
            shader,
            values,
            view,
            view_at,
            view_layout: (view_size, view_members),
            globals,
            globals_at,
            globals_size,
            offsets,
            triangle,
            samplers: Samplers::default(),
            solid: Textures::new(device),
            input: None,
        })
    }

    /// Makes the frame of `size` the post-processing goes into for the layer to read
    /// ([`Pass::input`]: the target's format, one sample), anew when the size changes.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, size: (u32, u32)) {
        if self.input.as_ref().is_none_or(|i| i.size != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("cs2 postprocess target"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let frame = texture.create_view(&wgpu::TextureViewDescriptor::default());
            // The viewport is the whole target.
            let mut block = vec![0u8; VIEW];
            let mut put = |at: usize, values: [f32; 2]| {
                for (k, v) in values.iter().enumerate() {
                    block[at + 4 * k..at + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
                }
            };
            let (w, h) = (size.0 as f32, size.1 as f32);
            put(view::VIEWPORT_OF_TARGET, [1.0, 1.0]);
            put(view::VIEWPORT_CORNER, [0.0, 0.0]);
            put(view::VIEWPORT_SIZE, [w, h]);
            put(view::INV_VIEWPORT_SIZE, [1.0 / w, 1.0 / h]);
            queue.write_buffer(&self.view, 0, &crate::vfx::aligned_block(self.view_layout.0, &self.view_layout.1, &block));
            let (view, view_at, globals, globals_at) = (&self.view, self.view_at, &self.globals, self.globals_at);
            let blocks = |set: u32, binding: u32| if (set, binding) == view_at { Some(view.clone()) } else { ((set, binding) == globals_at).then(|| globals.clone()) };
            let mut texture = |v: &cs2_assets::vcs::Variable, _cube: bool| (v.name == FRAME).then(|| frame.clone());
            let solid_textures = &mut self.solid;
            let mut solid = |rgba: [u8; 4], _cube: bool| solid_textures.solid(device, queue, rgba, false);
            let groups = self.pipe.bind_groups(device, &mut self.samplers, Sources { programs: [(&self.shader.vs, &self.values[0]), (&self.shader.ps, &self.values[1])], blocks: &blocks, texture: &mut texture, solid: &mut solid });
            self.input = Some(Input { size, view: frame, groups });
        }
    }

    /// The frame the layer reads, once [`Pass::prepare`] made it.
    pub fn input(&self) -> Option<&wgpu::TextureView> {
        self.input.as_ref().map(|i| &i.view)
    }

    /// Records the layer with `params` over [`Pass::input`]'s frame into `target`.
    pub fn draw(&self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, params: &Params) {
        let Some(input) = &self.input else { return };
        let mut constants = [0u8; GLOBALS];
        constants[self.offsets[0]..self.offsets[0] + 4].copy_from_slice(&params.inaccuracy.to_le_bytes());
        constants[self.offsets[1]..self.offsets[1] + 4].copy_from_slice(&params.line_width.to_le_bytes());
        constants[self.offsets[2]..self.offsets[2] + 4].copy_from_slice(&params.spread_gap.to_le_bytes());
        queue.write_buffer(&self.globals, 0, &constants[..self.globals_size]);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cs2 legacy sniper scope"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipe.pipeline);
        for (i, g) in input.groups.iter().enumerate() {
            pass.set_bind_group(i as u32, g, &[]);
        }
        pass.set_vertex_buffer(0, self.triangle.slice(..));
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STILL: Scoped = Scoped { spread: 0.002, steady: 0.002, second_zoom: false, fov: 40.0, hurt_for: None, line_width: 1, show_inaccuracy: true };

    #[test]
    fn the_inaccuracy_is_what_the_rifle_has_over_standing_still() {
        assert_eq!(Params::of(&STILL, 1080).inaccuracy, 0.0);
        let moving = Scoped { spread: 0.102, ..STILL };
        assert!((Params::of(&moving, 1080).inaccuracy - 0.1).abs() < 1e-6);
        // Half as much again at the second zoom, and never over 1.
        assert!((Params::of(&Scoped { second_zoom: true, ..moving }, 1080).inaccuracy - 0.15).abs() < 1e-6);
        assert_eq!(Params::of(&Scoped { spread: 1.2, ..STILL }, 1080).inaccuracy, 1.0);
    }

    #[test]
    fn an_injury_adds_a_twentieth_fading_over_half_a_second() {
        let hurt = |t: f32| Params::of(&Scoped { hurt_for: Some(t), ..STILL }, 1080).inaccuracy;
        assert!((hurt(0.0) - 0.05).abs() < 1e-6);
        assert!((hurt(0.25) - 0.025).abs() < 1e-6);
        assert_eq!(hurt(0.5), 0.0);
        assert_eq!(hurt(30.0), 0.0);
    }

    #[test]
    fn the_gap_is_the_spreads_reach_in_the_frames_pixels() {
        // 320 · 0.002 / tan 20° = 1.758 pixels of a frame 480 high.
        assert_eq!(Params::of(&STILL, 480).spread_gap, 2);
        assert_eq!(Params::of(&STILL, 1080).spread_gap, 4);
        // Zoomed in further the same spread reaches further across the frame.
        assert_eq!(Params::of(&Scoped { fov: 10.0, ..STILL }, 480).spread_gap, 7);
        assert_eq!(Params::of(&Scoped { show_inaccuracy: false, ..STILL }, 1080).spread_gap, 0);
    }
}
