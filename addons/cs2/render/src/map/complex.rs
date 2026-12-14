//! csgo_complex (`complex.wgsl`): a material's constants as the shader's own programs give them
//! ([`Values`]), its blending, and its textures.

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk};

use super::Texture;
use super::environment::{Values, feature};
use crate::vfx::Shader;

/// `complex.wgsl`'s material flags (`Params::modes`'s second).
const ALPHA_TEST: i32 = 1;
const TRANSLUCENT: i32 = 2;
const ADDITIVE: i32 = 4;
const SELF_ILLUM: i32 = 8;
const METALNESS_TEXTURE: i32 = 16;
const TRANSMISSIVE: i32 = 32;
const TRANSMISSIVE_SHADOWS: i32 = 64;
const ALBEDO_TRANSMITTED: i32 = 128;
const BACKFACE_NORMALS: i32 = 256;
const DONT_FLIP: i32 = 512;
const FOG: i32 = 1024;
const PAINT_VERTEX_COLORS: i32 = 2048;
const SECONDARY_UV_AO: i32 = 4096;
const SECONDARY_UV_DETAIL: i32 = 8192;
const TEXTURE_ANIMATION: i32 = 16384;
const SECONDARY_UV_TINT_MASK: i32 = 32768;
const SECONDARY_UV_SELF_ILLUM: i32 = 65536;

/// `complex.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    color_tint: [f32; 4],
    xform0: [f32; 4],
    xform1: [f32; 4],
    scroll: [f32; 4],
    detail_xform: [f32; 4],
    detail_offset: [f32; 4],
    animation: [f32; 4],
    self_illum: [f32; 4],
    self_illum_scroll: [f32; 4],
    detail_normal: [f32; 4],
    surface: [f32; 4],
    modes: [i32; 4],
}

/// A csgo_complex material: its constants, whether its back faces are drawn
/// (`F_RENDER_BACKFACES`), whether it is added over what is behind it (`F_ADDITIVE_BLEND`), and
/// its colour, normal, occlusion, tint mask, metalness, self-illumination mask, detail, detail
/// mask, detail normal and transmissive colour textures (white, flat or black where its
/// features leave them out).
pub struct Material {
    pub params: Params,
    pub two_sided: bool,
    pub additive: bool,
    pub textures: [Texture; 10],
}

impl Material {
    /// Material `m` of csgo_complex (`shader`), lit by the lightmaps (else the probe volumes);
    /// `None` when its programs have no static combo for its features.
    pub fn new(shader: &Shader, m: &Vmat, lightmapped: bool, vpk: &Vpk) -> Option<Self> {
        let v = Values::new(shader, m, vpk)?;
        let (one, on, four, vs) = (|name: &str| v.one(name), |name: &str| v.on(name), |name: &str| v.four(name), |name: &str| v.vs4(name));
        let int = |name: &str| feature(m, name);
        let detail = int("F_DETAIL_TEXTURE").clamp(0, 4) as i32;
        let translucent = int("F_TRANSLUCENT") != 0;
        let additive = int("F_ADDITIVE_BLEND") != 0;
        let mut flags = 0;
        for (set, flag) in [
            (int("F_ALPHA_TEST") != 0, ALPHA_TEST),
            (translucent, TRANSLUCENT),
            (additive, ADDITIVE),
            (int("F_SELF_ILLUM") != 0, SELF_ILLUM),
            (int("F_METALNESS_TEXTURE") != 0, METALNESS_TEXTURE),
            (int("F_TRANSMISSIVE_BACKFACE_NDOTL") != 0, TRANSMISSIVE),
            (on("g_bTransmissiveShadows"), TRANSMISSIVE_SHADOWS),
            (on("g_bUseAlbedoForTransmissive"), ALBEDO_TRANSMITTED),
            (on("g_bRenderBackfaceNormals"), BACKFACE_NORMALS),
            (on("g_bDontFlipBackfaceNormals"), DONT_FLIP),
            (on("g_bFogEnabled"), FOG),
            (int("F_PAINT_VERTEX_COLORS") != 0, PAINT_VERTEX_COLORS),
            (int("F_SECONDARY_UV") != 0 && on("g_bUseSecondaryUvForAmbientOcclusion"), SECONDARY_UV_AO),
            (detail != 0 && vs("g_bUseSecondaryUvForDetailTexture")[0] != 0.0, SECONDARY_UV_DETAIL),
            (int("F_TEXTURE_ANIMATION") != 0, TEXTURE_ANIMATION),
            (int("F_SECONDARY_UV") != 0 && on("g_bUseSecondaryUvForTintMask"), SECONDARY_UV_TINT_MASK),
            (int("F_SECONDARY_UV") != 0 && on("g_bUseSecondaryUvForSelfIllum"), SECONDARY_UV_SELF_ILLUM),
        ] {
            if set {
                flags |= flag;
            }
        }
        let (tint, scroll, inv) = (vs("g_vColorTint"), vs("g_vTexCoordScrollSpeed"), vs("g_vAnimationInvGrid"));
        let (detail_offset, self_illum, self_illum_scroll) = (vs("g_vDetailTexCoordOffset"), four("g_vSelfIllumTintScaled"), four("g_vSelfIllumScrollSpeed"));
        let params = Params {
            color_tint: [tint[0], tint[1], tint[2], vs("g_flModelTintAmount")[0]],
            xform0: vs("g_vTexCoordXform0"),
            xform1: vs("g_vTexCoordXform1"),
            scroll: [scroll[0], scroll[1], inv[0], inv[1]],
            detail_xform: vs("g_vDetailTexCoordXform"),
            detail_offset: [detail_offset[0], detail_offset[1], vs("g_flAnimationTimePerFrame")[0], vs("g_flAnimationTimeOffset")[0]],
            animation: [vs("g_vAnimationGrid")[0], vs("g_nNumAnimationCells")[0], vs("g_flAnimationFrame")[0], vs("g_nTextureAnimationMode")[0]],
            self_illum: [self_illum[0], self_illum[1], self_illum[2], one("g_flSelfIllumAlbedoFactor")],
            self_illum_scroll: [self_illum_scroll[0], self_illum_scroll[1], one("g_flDetailBlendFactor"), one("g_flDetailBlendToFull")],
            detail_normal: four("g_vDetailNormalStrengthOffsetScale"),
            surface: [one("g_flReflectance"), one("g_flMetalness"), one("g_flOpacityScale"), one("g_flAlphaTestReference")],
            modes: [detail, flags, i32::from(lightmapped), 0],
        };
        // A texture its features read, else the colour standing in for it.
        let tex = |name: &str, read: bool, srgb: bool, fallback: [u8; 4]| m.textures.iter().find(|(k, _)| k == name).filter(|_| read).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
        let (white, flat) = ([255; 4], [128, 128, 255, 255]);
        Some(Self {
            params,
            two_sided: int("F_RENDER_BACKFACES") != 0,
            additive,
            textures: [
                tex("g_tColor", true, true, white),
                tex("g_tNormal", true, false, flat),
                tex("g_tAmbientOcclusion", true, false, white),
                tex("g_tTintMask", int("F_TINT_MASK") != 0, false, white),
                tex("g_tMetalness", flags & METALNESS_TEXTURE != 0, false, [0; 4]),
                tex("g_tSelfIllumMask", flags & SELF_ILLUM != 0, false, [0; 4]),
                tex("g_tDetail", matches!(detail, 1 | 2 | 4), true, [128; 4]),
                tex("g_tDetailMask", detail != 0, false, white),
                tex("g_tNormalDetail", detail >= 3, false, flat),
                tex("g_tTransmissiveColor", flags & TRANSMISSIVE != 0, true, white),
            ],
        })
    }
}
