//! Counter-Strike 2's rendering, read from the installed CS2: what CS2 draws, as CS2 draws it,
//! into a render pass of the caller's ([`Draw`], into [`Targets`], seen by a [`Camera`]).
//!
//! - [`vfx`]: CS2's own compiled shaders as wgpu pipelines, and its textures on the GPU;
//! - [`models`]: CS2 models with their materials (`csgo_weapon`'s shading) and the skins CS2
//!   generates for them ([`compress`]ed as CS2 compresses them);
//! - [`map`]: a CS2 map, drawn from its compiled world and baked lighting;
//! - [`sky`]: CS2's skies, drawn by CS2's sky shader;
//! - [`post`]: CS2's post-processing of the frame's high-range light, and the frame's passes
//!   before its own pass (the depth prepass and the AO proxies, [`aoproxy`]);
//! - [`exposure`]: CS2's auto exposure from the frame's luminance histogram;
//! - [`ssao`]: CS2's SSAO of the view model;
//! - [`refraction`]: the frame behind the water, as the water reads it;
//! - [`scope`]: CS2's sniper scope over the post-processed frame;
//! - [`flash`]: CS2's flashbang blinding over it.

/// The WGSL of `path` in `cs2/shaders/`.
macro_rules! shader {
    ($path:literal) => {
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../shaders/", $path))
    };
}

pub mod aoproxy;
pub mod compress;
pub mod crosshair;
pub mod dof;
pub mod exposure;
pub mod flash;
pub mod map;
pub mod mboit;
pub mod models;
pub mod particle_scene;
pub mod post;
pub mod refraction;
pub mod scope;
pub mod shadows;
pub mod sky;
pub mod smoke;
mod smoke_passes;
pub mod smoke_render;
pub mod ssao;
pub mod vfx;

use glam::{Mat4, Vec3};

/// What a frame's draws go into: the pass's colour and depth formats and its samples. The
/// colour holds the light (high range, [`post::FORMAT`]), post-processed after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Targets {
    pub color: wgpu::TextureFormat,
    pub depth: wgpu::TextureFormat,
    pub samples: u32,
}

/// Where a frame is seen from: the world (Z up) to clip space (depth 0 near, 1 far), the eye,
/// the frame's size in pixels, and the time (s).
#[derive(Debug, Clone, Copy)]
pub struct Camera {
    pub view_proj: Mat4,
    pub eye: Vec3,
    pub size: (u32, u32),
    pub time: f64,
}

/// Whether box `[lo, hi]` is at least partly in the view `clip` takes its space into the clip
/// space of (x and y within ±w, z within 0..w): not wholly behind any of the view's planes, its
/// corner farthest along each plane's normal tried.
pub fn in_view(clip: Mat4, [lo, hi]: [Vec3; 2]) -> bool {
    let (x, y, z, w) = (clip.row(0), clip.row(1), clip.row(2), clip.row(3));
    [w + x, w - x, w + y, w - y, z, w - z].into_iter().all(|plane| {
        let n = plane.truncate();
        n.dot(Vec3::select(n.cmpge(Vec3::ZERO), hi, lo)) + plane.w >= 0.0
    })
}

/// One of a frame's draws: its buffer writes (staged by the caller and copied before anything
/// is drawn), work of its own before the pass (passes into its own textures), and its draws
/// in the frame's pass.
pub trait Draw: std::fmt::Debug + Send + Sync {
    fn upload(&self, write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8]));
    fn prepare(&self, _encoder: &mut wgpu::CommandEncoder) {}
    fn draw(&self, pass: &mut wgpu::RenderPass<'_>);
    /// Whether it reads the frame's light drawn before it (copied into [`refraction`]'s target
    /// before it is drawn). None by default.
    fn reads_frame(&self) -> bool {
        false
    }
    /// Whether it reads the frame's depth drawn before it, drawn in a pass of its own with that
    /// depth read-only and handed to it first ([`Draw::depth`]). None by default.
    fn reads_depth(&self) -> bool {
        false
    }
    /// The frame's depth ([`Targets`]' format and samples) for a draw that reads it.
    fn depth(&self, _depth: &wgpu::TextureView) {}
    /// Passes of its own a draw reading the frame's depth records once the frame's pass is ended
    /// for it, that depth as drawn so far in hand, before it is drawn. None by default.
    fn passes(&self, _encoder: &mut wgpu::CommandEncoder, _depth: &wgpu::TextureView) {}
}

/// A draw's part of the frame's depth prepass (CS2's "Depth Prepass": its opaque geometry's
/// depth alone, into [`Targets`]' depth format and samples), recorded by the frame's passes
/// before the frame's pass.
pub trait DepthDraw: std::fmt::Debug + Send + Sync {
    fn draw_depth(&self, pass: &mut wgpu::RenderPass<'_>);
}
