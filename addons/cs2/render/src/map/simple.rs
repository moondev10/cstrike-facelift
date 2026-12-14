//! csgo_simple (`simple.wgsl`): a material's constants as the shader's own programs give them
//! ([`Values`]), and its textures.

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk};

use super::Texture;
use super::environment::{Values, feature};
use crate::vfx::Shader;

/// `simple.wgsl`'s material flags (`Params::modes`'s first).
const METALNESS_TEXTURE: i32 = 1;
const PAINT_VERTEX_COLORS: i32 = 2;
const SCALE_BY_MODEL: i32 = 4;
const BACKFACE_NORMALS: i32 = 8;
const DONT_FLIP: i32 = 16;
const FOG: i32 = 32;

/// `simple.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    color_tint: [f32; 4],
    xform0: [f32; 4],
    xform1: [f32; 4],
    scroll: [f32; 4],
    scale_u: [f32; 4],
    scale_v: [f32; 4],
    modes: [i32; 4],
}

/// A csgo_simple material: its constants, whether its back faces are drawn
/// (`F_RENDER_BACKFACES`), and its colour, normal and occlusion textures.
pub struct Material {
    pub params: Params,
    pub two_sided: bool,
    pub textures: [Texture; 3],
}

impl Material {
    /// Material `m` of csgo_simple (`shader`), lit by the lightmaps (else the probe volumes);
    /// `None` when its programs have no static combo for its features.
    pub fn new(shader: &Shader, m: &Vmat, lightmapped: bool, vpk: &Vpk) -> Option<Self> {
        let v = Values::new(shader, m, vpk)?;
        let (one, on, vs) = (|name: &str| v.one(name), |name: &str| v.on(name), |name: &str| v.vs4(name));
        let int = |name: &str| feature(m, name);
        let mut flags = 0;
        for (set, flag) in [
            (int("F_METALNESS_TEXTURE") != 0, METALNESS_TEXTURE),
            (int("F_PAINT_VERTEX_COLORS") != 0, PAINT_VERTEX_COLORS),
            (vs("g_bTexCoordScaleByModel")[0] != 0.0, SCALE_BY_MODEL),
            (on("g_bRenderBackfaceNormals"), BACKFACE_NORMALS),
            (on("g_bDontFlipBackfaceNormals"), DONT_FLIP),
            (on("g_bFogEnabled"), FOG),
        ] {
            if set {
                flags |= flag;
            }
        }
        let (tint, scroll) = (vs("g_vColorTint"), vs("g_vTexCoordScrollSpeed"));
        let params = Params {
            color_tint: [tint[0], tint[1], tint[2], vs("g_flModelTintAmount")[0]],
            xform0: vs("g_vTexCoordXform0"),
            xform1: vs("g_vTexCoordXform1"),
            scroll: [scroll[0], scroll[1], one("g_flMetalness"), one("g_flReflectance")],
            scale_u: vs("g_vTexCoordScaleByModelU"),
            scale_v: vs("g_vTexCoordScaleByModelV"),
            modes: [flags, i32::from(lightmapped), 0, 0],
        };
        let tex = |name: &str, srgb: bool, fallback: [u8; 4]| m.textures.iter().find(|(k, _)| k == name).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
        Some(Self {
            params,
            two_sided: int("F_RENDER_BACKFACES") != 0,
            textures: [tex("g_tColor", true, [255; 4]), tex("g_tNormal", false, [128, 128, 255, 255]), tex("g_tAmbientOcclusion", false, [255; 4])],
        })
    }
}
