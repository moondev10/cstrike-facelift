//! csgo_foliage (`foliage.wgsl`): a material's constants as the shader's own programs give them
//! ([`Values`]: its vertex animation's, its colour adjustments, transmission and alpha test's),
//! and its textures.

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk};

use super::Texture;
use super::environment::{Values, feature};
use crate::vfx::Shader;

/// `foliage.wgsl`'s material flags (`Params::modes`'s second).
const ENV_WIND: i32 = 1;
const ALPHA_TEST: i32 = 2;
const BACKFACE_NORMALS: i32 = 4;
const DONT_FLIP: i32 = 8;
const FOG: i32 = 16;
const TRANSMISSIVE: i32 = 32;
const TRANSMISSIVE_SHADOWS: i32 = 64;
const ALBEDO_TRANSMITTED: i32 = 128;
const ADJUST_TRANSMISSIVE: i32 = 256;

/// `foliage.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    color_tint: [f32; 4],
    xform0: [f32; 4],
    xform1: [f32; 4],
    scroll: [f32; 4],
    sway: [f32; 4],
    flutter: [f32; 4],
    noise1: [f32; 4],
    noise1_scale: [f32; 4],
    noise2: [f32; 4],
    noise2_scale: [f32; 4],
    color_adjust: [[f32; 4]; 4],
    transmissive_adjust: [[f32; 4]; 4],
    surface: [f32; 4],
    occlusion: [f32; 4],
    alpha: [f32; 4],
    modes: [i32; 4],
}

/// A csgo_foliage material: its constants, whether its back faces are drawn
/// (`F_RENDER_BACKFACES`), and its colour, normal, occlusion, transmissive colour and tint mask
/// textures.
pub struct Material {
    pub params: Params,
    pub two_sided: bool,
    pub textures: [Texture; 5],
}

impl Material {
    /// Material `m` of csgo_foliage (`shader`), lit by the lightmaps (else the probe volumes);
    /// `None` when its programs have no static combo for its features.
    pub fn new(shader: &Shader, m: &Vmat, lightmapped: bool, vpk: &Vpk) -> Option<Self> {
        let v = Values::new(shader, m, vpk)?;
        let (one, on, vs) = (|name: &str| v.one(name), |name: &str| v.on(name), |name: &str| v.vs4(name));
        let mut flags = 0;
        for (set, flag) in [
            (vs("g_bUseEnvWind")[0] != 0.0, ENV_WIND),
            (feature(m, "F_ALPHA_TEST") != 0, ALPHA_TEST),
            (on("g_bRenderBackfaceNormals"), BACKFACE_NORMALS),
            (on("g_bDontFlipBackfaceNormals"), DONT_FLIP),
            (on("g_bFogEnabled"), FOG),
            (feature(m, "F_TRANSMISSIVE_BACKFACE_NDOTL") != 0, TRANSMISSIVE),
            (on("g_bTransmissiveShadows"), TRANSMISSIVE_SHADOWS),
            (on("g_bUseAlbedoForTransmissive"), ALBEDO_TRANSMITTED),
            (on("g_bApplyColorCorrectionToTransmissiveColor"), ADJUST_TRANSMISSIVE),
        ] {
            if set {
                flags |= flag;
            }
        }
        let with = |v: [f32; 4], w: f32| [v[0], v[1], v[2], w];
        let tint = vs("g_vColorTint");
        let scroll = vs("g_vTexCoordScrollSpeed");
        let params = Params {
            color_tint: with(tint, vs("g_flModelTintAmount")[0]),
            xform0: vs("g_vTexCoordXform0"),
            xform1: vs("g_vTexCoordXform1"),
            scroll: [scroll[0], scroll[1], 0.0, 0.0],
            sway: [vs("g_flSwayAmount")[0], vs("g_flSwayFalloff")[0], vs("g_flSwaySpeed")[0], vs("g_flSwayNoiseScale")[0]],
            flutter: [vs("g_flFlutterAmount")[0], vs("g_flFlutterFalloff")[0], vs("g_flFlutterSpeed")[0], vs("g_flFlutterNoiseScale")[0]],
            noise1: with(vs("g_vNoise1Speed"), vs("g_flNoise1Strength")[0]),
            noise1_scale: with(vs("g_vNoise1Scale"), vs("g_flNoise1MaskFalloff")[0]),
            noise2: with(vs("g_vNoise2Speed"), vs("g_flNoise2Strength")[0]),
            noise2_scale: with(vs("g_vNoise2Scale"), vs("g_flNoise2MaskFalloff")[0]),
            color_adjust: v.matrix("g_mTextureColorAdjust"),
            transmissive_adjust: v.matrix("g_mTransmissiveTextureColorAdjust"),
            surface: [one("g_fTextureRoughnessContrast"), one("g_fTextureRoughnessBrightness"), one("g_fTextureNormalContrast"), one("g_flReflectance")],
            occlusion: [one("g_flVertexAmbientOcclusionAmount"), one("g_flVertexAmbientOcclusionPower"), one("g_flHeightGradientAmount"), one("g_flHeightGradientPower")],
            alpha: [one("g_flAlphaTestReference"), one("g_flGrazingAngleMask"), one("g_flAlphaBoostStrength"), one("g_flAlphaBoostDistance")],
            modes: [feature(m, "F_VERTEX_ANIMATION").clamp(0, 2) as i32, flags, i32::from(lightmapped), 0],
        };
        let tex = |name: &str, srgb: bool, fallback: [u8; 4]| m.textures.iter().find(|(k, _)| k == name).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
        Some(Self {
            params,
            two_sided: feature(m, "F_RENDER_BACKFACES") != 0,
            textures: [
                tex("g_tColor", true, [255; 4]),
                tex("g_tNormal", false, [128, 128, 255, 255]),
                tex("g_tAmbientOcclusion", false, [255; 4]),
                tex("g_tTransmissiveColor", true, [255; 4]),
                tex("g_tTintMask", false, [255; 4]),
            ],
        })
    }
}
