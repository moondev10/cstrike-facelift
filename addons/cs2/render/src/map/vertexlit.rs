//! csgo_vertexlitgeneric (`vertexlit.wgsl`): a material's constants as the shader's own programs
//! give them ([`Values`]), and its textures.

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk};

use super::Texture;
use super::environment::{Values, feature};
use crate::vfx::Shader;

/// `vertexlit.wgsl`'s material flags (`Params::modes`'s second).
const ALPHA_TEST: i32 = 1;
const TRANSLUCENT: i32 = 2;
const TINT_MASK: i32 = 4;
const SELF_ILLUM: i32 = 8;
const DECAL: i32 = 16;
const DETAIL: i32 = 32;
const SPECULAR_DIRECT: i32 = 64;
const SPECULAR_INDIRECT: i32 = 128;
const UV2: i32 = 256;
const BACKFACE_NORMALS: i32 = 512;
const DONT_FLIP: i32 = 1024;
const FOG: i32 = 2048;
const UV2_SELF_ILLUM: i32 = 4096;
const UV2_TINT_MASK: i32 = 8192;
const UV2_DETAIL_MASK: i32 = 16384;
const UV2_DECAL: i32 = 32768;
const UV2_DETAIL: i32 = 65536;

/// `vertexlit.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    color_tint: [f32; 4],
    xform0: [f32; 4],
    xform1: [f32; 4],
    normal_xform0: [f32; 4],
    normal_xform1: [f32; 4],
    scroll: [f32; 4],
    detail_xform: [f32; 4],
    detail: [f32; 4],
    self_illum: [f32; 4],
    surface: [f32; 4],
    misc: [f32; 4],
    modes: [i32; 4],
}

/// A csgo_vertexlitgeneric material: its constants, whether its back faces are drawn
/// (`F_RENDER_BACKFACES`), and its colour, normal, occlusion, metalness, tint mask,
/// self-illumination mask, decal, detail and detail mask textures (white, flat or black where
/// its features leave them out).
pub struct Material {
    pub params: Params,
    pub two_sided: bool,
    pub textures: [Texture; 9],
}

impl Material {
    /// Material `m` of csgo_vertexlitgeneric (`shader`), lit by the lightmaps (else the probe
    /// volumes); `None` when its programs have no static combo for its features or it is
    /// additive (not ported).
    pub fn new(shader: &Shader, m: &Vmat, lightmapped: bool, vpk: &Vpk) -> Option<Self> {
        let int = |name: &str| feature(m, name);
        if int("F_ADDITIVE_BLEND") != 0 {
            return None;
        }
        // Its decal reads the second UV itself: S_FORCE_UV2 off with S_DECAL_TEXTURE (the
        // programs' `VFX_RULE_ALLOW_NUM` lets one of them be on).
        let decal_on = int("F_DECAL_TEXTURE") != 0;
        let v = Values::with_features(shader, m, vpk, |name, value| if name == "F_FORCE_UV2" && decal_on { 0 } else { value })?;
        let (one, on, four, vs) = (|name: &str| v.one(name), |name: &str| v.on(name), |name: &str| v.four(name), |name: &str| v.vs4(name));
        let (decal, detail, self_illum, tint_mask) = (int("F_DECAL_TEXTURE") != 0, int("F_DETAIL_TEXTURE") != 0, int("F_SELF_ILLUM") != 0, int("F_TINT_MASK") != 0);
        // csgo_vertexlitgeneric's rule: the direct specular requires the indirect.
        let indirect = int("F_SPECULAR_INDIRECT") != 0;
        let mut flags = 0;
        for (set, flag) in [
            (int("F_ALPHA_TEST") != 0, ALPHA_TEST),
            (int("F_TRANSLUCENT") != 0, TRANSLUCENT),
            (tint_mask, TINT_MASK),
            (self_illum, SELF_ILLUM),
            (decal, DECAL),
            (detail, DETAIL),
            (indirect && int("F_SPECULAR_DIRECT") != 0, SPECULAR_DIRECT),
            (indirect, SPECULAR_INDIRECT),
            (decal || int("F_FORCE_UV2") != 0, UV2),
            (on("g_bRenderBackfaceNormals"), BACKFACE_NORMALS),
            (on("g_bDontFlipBackfaceNormals"), DONT_FLIP),
            (on("g_bFogEnabled"), FOG),
            (self_illum && on("g_bUseSecondaryUvForSelfIllum"), UV2_SELF_ILLUM),
            (tint_mask && on("g_bUseSecondaryUvForTintMask"), UV2_TINT_MASK),
            (detail && on("g_bUseSecondaryUvForDetailMask"), UV2_DETAIL_MASK),
            (decal && on("g_bUseSecondaryUvForDecal"), UV2_DECAL),
            (detail && vs("g_bUseSecondaryUvForDetailTexture")[0] != 0.0, UV2_DETAIL),
        ] {
            if set {
                flags |= flag;
            }
        }
        let with = |v: [f32; 4], w: f32| [v[0], v[1], v[2], w];
        let (scroll, offset, si_scroll) = (vs("g_vTexCoordScrollSpeed"), vs("g_vDetailTexCoordOffset"), four("g_vSelfIllumScrollSpeed"));
        let params = Params {
            color_tint: with(vs("g_vColorTint"), vs("g_flModelTintAmount")[0]),
            xform0: vs("g_vTexCoordXform0"),
            xform1: vs("g_vTexCoordXform1"),
            normal_xform0: vs("g_vNormalTexCoordXform0"),
            normal_xform1: vs("g_vNormalTexCoordXform1"),
            scroll: [scroll[0], scroll[1], one("g_flAmbientOcclusionScale"), one("g_flInverseBlendTint")],
            detail_xform: vs("g_vDetailTexCoordXform"),
            detail: [offset[0], offset[1], one("g_flDetailBlendFactor"), one("g_flDetailBlendToFull")],
            self_illum: with(four("g_vSelfIllumTintScaled"), one("g_flSelfIllumAlbedoFactor")),
            surface: [si_scroll[0], si_scroll[1], one("g_flReflectance"), one("g_flOpacityScale")],
            misc: [one("g_flAlphaTestReference"), 0.0, 0.0, 0.0],
            modes: [one("g_nDecalBlendMode") as i32, flags, i32::from(lightmapped), 0],
        };
        let tex = |name: &str, read: bool, srgb: bool, fallback: [u8; 4]| m.textures.iter().find(|(k, _)| k == name).filter(|_| read).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
        let (white, flat) = ([255; 4], [128, 128, 255, 255]);
        Some(Self {
            params,
            two_sided: int("F_RENDER_BACKFACES") != 0,
            textures: [
                tex("g_tColor", true, true, white),
                tex("g_tNormal", true, false, flat),
                tex("g_tAmbientOcclusion", true, false, white),
                tex("g_tMetalness", true, false, [0; 4]),
                tex("g_tTintMask", tint_mask, false, white),
                tex("g_tSelfIllumMask", self_illum, false, [0; 4]),
                tex("g_tDecal", decal, true, [0; 4]),
                tex("g_tDetail", detail, true, [128; 4]),
                tex("g_tDetailMask", detail, false, white),
            ],
        })
    }
}
