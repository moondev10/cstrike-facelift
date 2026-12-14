//! csgo_simple_3layer_parallax (`parallax.wgsl`): a material's constants as the shader's own
//! programs give them ([`Values`]), and its textures.

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk};

use super::Texture;
use super::environment::{Values, feature};
use crate::vfx::Shader;

/// `parallax.wgsl`'s material flags (`Params::modes`'s first).
const TINT_MASK: i32 = 1;
const BACKFACE_NORMALS: i32 = 2;
const DONT_FLIP: i32 = 4;
const FOG: i32 = 8;

/// `parallax.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    color_tint: [f32; 4],
    xform0: [f32; 4],
    xform1: [f32; 4],
    scroll: [f32; 4],
    layer1: [f32; 4],
    layer1_shift: [f32; 4],
    layer2: [f32; 4],
    layer2_shift: [f32; 4],
    fresnel: [f32; 4],
    modes: [i32; 4],
}

/// A csgo_simple_3layer_parallax material: its constants, whether its back faces are drawn
/// (`F_RENDER_BACKFACES`), and its colour, glass mask, the two layers' colours, normal, tint
/// mask and occlusion textures.
pub struct Material {
    pub params: Params,
    pub two_sided: bool,
    pub textures: [Texture; 7],
}

impl Material {
    /// Material `m` of csgo_simple_3layer_parallax (`shader`), lit by the lightmaps (else the
    /// probe volumes); `None` when its programs have no static combo for its features or it takes
    /// one not ported (the second UV, the metalness texture, transmission, the second layer's
    /// cubemap).
    pub fn new(shader: &Shader, m: &Vmat, lightmapped: bool, vpk: &Vpk) -> Option<Self> {
        let int = |name: &str| feature(m, name);
        if ["F_SECONDARY_UV", "F_METALNESS_TEXTURE", "F_TRANSMISSIVE_BACKFACE_NDOTL", "F_SECOND_LAYER_CUBEMAP"].iter().any(|f| int(f) != 0) {
            return None;
        }
        let v = Values::new(shader, m, vpk)?;
        let (one, on, four, vs) = (|name: &str| v.one(name), |name: &str| v.on(name), |name: &str| v.four(name), |name: &str| v.vs4(name));
        let mut flags = 0;
        for (set, flag) in [(int("F_TINT_MASK") != 0, TINT_MASK), (on("g_bRenderBackfaceNormals"), BACKFACE_NORMALS), (on("g_bDontFlipBackfaceNormals"), DONT_FLIP), (on("g_bFogEnabled"), FOG)] {
            if set {
                flags |= flag;
            }
        }
        let with = |v: [f32; 4], w: f32| [v[0], v[1], v[2], w];
        let scroll = vs("g_vTexCoordScrollSpeed");
        let shift = |n: u32| [one(&format!("g_flLayer{n}RefractionAmount")), one(&format!("g_flLayer{n}RoughnessBlurMin")), one(&format!("g_flLayer{n}RoughnessBlurMax")), one(&format!("g_flLayer{n}Offset"))];
        let params = Params {
            color_tint: with(vs("g_vColorTint"), 0.0),
            xform0: vs("g_vTexCoordXform0"),
            xform1: vs("g_vTexCoordXform1"),
            scroll: [scroll[0], scroll[1], one("g_flMetalness"), one("g_flReflectance")],
            layer1: with(four("g_vLayer1EmissiveTint"), one("g_flLayer1EmissiveLevel")),
            layer1_shift: shift(1),
            layer2: with(four("g_vLayer2EmissiveTint"), one("g_flLayer2EmissiveLevel")),
            layer2_shift: shift(2),
            fresnel: [one("g_flLayer2EmissiveFresnel"), 0.0, 0.0, 0.0],
            modes: [flags, i32::from(lightmapped), 0, 0],
        };
        let tex = |name: &str, srgb: bool, fallback: [u8; 4]| m.textures.iter().find(|(k, _)| k == name).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
        Some(Self {
            params,
            two_sided: int("F_RENDER_BACKFACES") != 0,
            textures: [
                tex("g_tColor", true, [255; 4]),
                tex("g_tLayer0Mask", false, [255; 4]),
                tex("g_tLayer1Color", true, [0; 4]),
                tex("g_tLayer2Color", true, [0; 4]),
                tex("g_tNormal", false, [128, 128, 255, 255]),
                tex("g_tTintMask", false, [255; 4]),
                tex("g_tAmbientOcclusion", false, [255; 4]),
            ],
        })
    }
}
