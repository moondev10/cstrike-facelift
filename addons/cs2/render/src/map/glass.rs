//! csgo_glass (`glass.wgsl`): a material's constants as the shader's own programs give them
//! ([`Values`]), and its textures.

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk};

use super::Texture;
use super::environment::{Values, feature};
use crate::vfx::Shader;

/// `glass.wgsl`'s material flags (`Params::modes`'s first).
const BACKFACE_NORMALS: i32 = 1;
const DONT_FLIP: i32 = 2;
const FOG: i32 = 4;

/// `glass.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    remap: [f32; 4],
    modes: [i32; 4],
}

/// A csgo_glass material: its constants, whether its back faces are drawn
/// (`F_RENDER_BACKFACES`), and its tint colour, normal and dust textures.
pub struct Material {
    pub params: Params,
    pub two_sided: bool,
    pub textures: [Texture; 3],
}

impl Material {
    /// Material `m` of csgo_glass (`shader`), lit by the lightmaps (else the probe volumes);
    /// `None` when its programs have no static combo for its features or it takes one not
    /// ported (the opaque cubemap refraction, the vertex break animation, painted vertex
    /// colours).
    pub fn new(shader: &Shader, m: &Vmat, lightmapped: bool, vpk: &Vpk) -> Option<Self> {
        let int = |name: &str| feature(m, name);
        if ["F_OPAQUE_CUBEMAP_REFRACTION", "F_VERTEX_BREAK_ANIMATION", "F_PAINT_VERTEX_COLORS"].iter().any(|f| int(f) != 0) {
            return None;
        }
        let v = Values::new(shader, m, vpk)?;
        let (one, on, four) = (|name: &str| v.one(name), |name: &str| v.on(name), |name: &str| v.four(name));
        let mut flags = 0;
        for (set, flag) in [(on("g_bRenderBackfaceNormals"), BACKFACE_NORMALS), (on("g_bDontFlipBackfaceNormals"), DONT_FLIP), (on("g_bFogEnabled"), FOG)] {
            if set {
                flags |= flag;
            }
        }
        let remap = four("g_flTranslucencyRemap");
        let params = Params { remap: [remap[0], remap[1], one("g_flModelTintAmount"), one("g_flReflectance")], modes: [flags, i32::from(lightmapped), 0, 0] };
        let tex = |name: &str, srgb: bool, fallback: [u8; 4]| m.textures.iter().find(|(k, _)| k == name).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
        Some(Self {
            params,
            two_sided: int("F_RENDER_BACKFACES") != 0,
            textures: [tex("g_tGlassTintColor", true, [255; 4]), tex("g_tNormal", false, [128, 128, 255, 255]), tex("g_tGlassDust", true, [0; 4])],
        })
    }
}
