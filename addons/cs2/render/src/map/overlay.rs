//! csgo_static_overlay (`overlay.wgsl`): a material's constants as the shader's own programs
//! give them ([`Values`]), its blend mode, and its textures.

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk};

use super::Texture;
use super::environment::{Values, feature};
use crate::vfx::Shader;

/// `overlay.wgsl`'s material flags (`Params::modes`'s second).
const LIT: i32 = 1;
const TINT_MASK: i32 = 2;
const MASK_ROUGHNESS: i32 = 4;
const PBR_FITTING: i32 = 8;
const SNOW: i32 = 16;
const FOG: i32 = 32;
const PAINT_VERTEX_COLORS: i32 = 64;
const TEXTURE_ANIMATION: i32 = 128;

/// `F_BLEND_MODE`'s mod2x (`Opaque`, `Translucent`, `Alpha Test`, `Mod2x`, `Additive`,
/// `Multiply`, `ModThenAdd`).
pub const MOD2X: i64 = 3;

/// `overlay.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    color_tint: [f32; 4],
    xform0: [f32; 4],
    xform1: [f32; 4],
    scroll: [f32; 4],
    animation: [f32; 4],
    timing: [f32; 4],
    color_adjust: [[f32; 4]; 4],
    self_illum: [f32; 4],
    self_illum_scroll: [f32; 4],
    albedo_levels: [f32; 4],
    metallic_levels: [f32; 4],
    dark_metallic_levels: [f32; 4],
    surface: [f32; 4],
    modes: [i32; 4],
}

/// A csgo_static_overlay material: its constants, its blend mode (`F_BLEND_MODE`), and its
/// colour, normal, occlusion, metalness, self-illumination mask and tint mask textures.
pub struct Material {
    pub params: Params,
    pub blend_mode: i64,
    pub textures: [Texture; 6],
}

impl Material {
    /// Material `m` of csgo_static_overlay (`shader`), lit by the lightmaps (else the probe
    /// volumes); `None` when its programs have no static combo for its features or it takes a
    /// feature not ported (the material reference, the blend effects, the additive and multiply
    /// blend modes).
    pub fn new(shader: &Shader, m: &Vmat, lightmapped: bool, vpk: &Vpk) -> Option<Self> {
        let int = |name: &str| feature(m, name);
        let blend_mode = int("F_BLEND_MODE");
        if int("F_MATERIAL_REFERENCE") != 0 || int("F_BLEND_EFFECTS") != 0 || matches!(blend_mode, 4 | 5) {
            return None;
        }
        let v = Values::new(shader, m, vpk)?;
        let (one, on, four, vs) = (|name: &str| v.one(name), |name: &str| v.on(name), |name: &str| v.four(name), |name: &str| v.vs4(name));
        let mut flags = 0;
        for (set, flag) in [
            (int("F_LIT") != 0, LIT),
            (int("F_TINT_MASK") != 0, TINT_MASK),
            (int("F_TINT_MASK") != 0 && on("g_bMaskRoughnessAdjustmentsByTintMask"), MASK_ROUGHNESS),
            (on("bAutomaticPBRColorFitting"), PBR_FITTING),
            (on("g_bSnow"), SNOW),
            (on("g_bFogEnabled"), FOG),
            (int("F_PAINT_VERTEX_COLORS") != 0, PAINT_VERTEX_COLORS),
            (int("F_TEXTURE_ANIMATION") != 0, TEXTURE_ANIMATION),
        ] {
            if set {
                flags |= flag;
            }
        }
        let with = |v: [f32; 4], w: f32| [v[0], v[1], v[2], w];
        let (scroll, inv, scroll_si) = (vs("g_vTexCoordScrollSpeed"), vs("g_vAnimationInvGrid"), four("g_vSelfIllumScrollSpeed"));
        let params = Params {
            color_tint: with(vs("g_vColorTint"), vs("g_flModelTintAmount")[0]),
            xform0: vs("g_vTexCoordXform0"),
            xform1: vs("g_vTexCoordXform1"),
            scroll: [scroll[0], scroll[1], inv[0], inv[1]],
            animation: [vs("g_vAnimationGrid")[0], vs("g_nNumAnimationCells")[0], vs("g_flAnimationFrame")[0], vs("g_nTextureAnimationMode")[0]],
            timing: [vs("g_flAnimationTimePerFrame")[0], vs("g_flAnimationTimeOffset")[0], vs("g_flOverlayLift")[0], 0.0],
            color_adjust: v.matrix("g_mTextureColorAdjust"),
            self_illum: with(four("g_vSelfIllumTintScaled"), one("g_flSelfIllumAlbedoFactor")),
            self_illum_scroll: [scroll_si[0], scroll_si[1], 0.0, 0.0],
            albedo_levels: with(four("g_vAlbedoLevels"), one("g_flReflectance")),
            metallic_levels: with(four("g_vMetallicAlbedoLevels"), one("g_flOpacityScale")),
            dark_metallic_levels: with(four("g_vDarkMetallicAlbedoLevels"), one("g_flAlphaTestReference")),
            surface: [one("g_fTextureRoughnessContrast"), one("g_fTextureRoughnessBrightness"), one("g_fTextureNormalContrast"), 0.0],
            modes: [blend_mode as i32, flags, i32::from(lightmapped), 0],
        };
        let tex = |name: &str, read: bool, srgb: bool, fallback: [u8; 4]| m.textures.iter().find(|(k, _)| k == name).filter(|_| read).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
        Some(Self {
            params,
            blend_mode,
            textures: [
                tex("g_tColor", true, true, [255; 4]),
                tex("g_tNormal", true, false, [128, 128, 255, 255]),
                tex("g_tAmbientOcclusion", true, false, [255; 4]),
                tex("g_tMetalness", true, false, [0; 4]),
                tex("g_tSelfIllumMask", true, false, [0; 4]),
                tex("g_tTintMask", flags & TINT_MASK != 0, false, [255; 4]),
            ],
        })
    }
}
