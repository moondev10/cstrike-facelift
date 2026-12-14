//! csgo_effects (`effects.wgsl`) and csgo_unlitgeneric (`unlit.wgsl`): their materials'
//! constants as the shaders' own programs give them ([`Values`]), and their textures.

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk};

use super::Texture;
use super::environment::{Values, feature};
use crate::vfx::Shader;

/// `effects.wgsl`'s material flags (`Params::flags`'s first).
const FEATHER: u32 = 1;
const ADDITIVE: u32 = 2;
const FLIP: u32 = 4;
const FOG: u32 = 8;

/// `effects.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    xform0: [f32; 4],
    xform1: [f32; 4],
    scroll: [f32; 4],
    color_tint: [f32; 4],
    opacity: [f32; 4],
    fresnel: [f32; 4],
    fade: [f32; 4],
    masks: [[f32; 4]; 3],
    flags: [u32; 4],
}

/// A csgo_effects material: its constants, whether it is added over the frame
/// (`F_ADDITIVE_BLEND`) and whether its back faces are drawn (`F_RENDER_BACKFACES`), and its
/// colour and three masks.
pub struct Material {
    pub params: Params,
    pub additive: bool,
    pub two_sided: bool,
    pub textures: [Texture; 4],
}

impl Material {
    /// Material `m` of csgo_effects (`shader`); `None` when its programs have no static combo
    /// for its features.
    pub fn new(shader: &Shader, m: &Vmat, vpk: &Vpk) -> Option<Self> {
        let v = Values::new(shader, m, vpk)?;
        let (one, vs) = (|name: &str| v.one(name), |name: &str| v.vs4(name));
        let int = |name: &str| feature(m, name);
        let additive = int("F_ADDITIVE_BLEND") != 0;
        let mut flags = 0;
        for (set, flag) in [
            (int("F_DEPTH_FEATHER") != 0, FEATHER),
            (additive, ADDITIVE),
            (v.on("g_bRenderBackfaceNormals") && !v.on("g_bDontFlipBackfaceNormals"), FLIP),
            (v.on("g_bFogEnabled"), FOG),
        ] {
            if set {
                flags |= flag;
            }
        }
        let (tint, scroll) = (vs("g_vColorTint"), vs("g_vTexCoordScrollSpeed"));
        let mask = |k: u32| {
            let (scale, pan) = (v.four(&format!("g_vMask{k}Scale")), v.four(&format!("g_vMask{k}PanSpeed")));
            [scale[0], scale[1], pan[0], pan[1]]
        };
        let params = Params {
            xform0: vs("g_vTexCoordXform0"),
            xform1: vs("g_vTexCoordXform1"),
            scroll: [scroll[0], scroll[1], 0.0, 0.0],
            color_tint: [tint[0], tint[1], tint[2], one("g_flColorBoost")],
            opacity: [one("g_flOpacityScale"), one("g_flFresnelExponent"), one("g_flFresnelFalloff"), one("g_flFresnelMin")],
            fresnel: [one("g_flFresnelMax"), one("g_flFeatherDistance"), one("g_flFeatherFalloff"), one("g_flFadeDistance")],
            fade: [one("g_flFadeFalloff"), one("g_flFadeMin"), one("g_flFadeMax"), 0.0],
            masks: [mask(1), mask(2), mask(3)],
            flags: [flags, 0, 0, 0],
        };
        let tex = |name: &str, srgb: bool| m.textures.iter().find(|(k, _)| k == name).map_or(Texture::Solid { rgba: [255; 4], srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
        Some(Self {
            params,
            additive,
            two_sided: int("F_RENDER_BACKFACES") != 0,
            textures: [tex("g_tColor", true), tex("g_tMask1", false), tex("g_tMask2", false), tex("g_tMask3", false)],
        })
    }
}

/// `unlit.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct UnlitParams {
    xform0: [f32; 4],
    xform1: [f32; 4],
    xform2_0: [f32; 4],
    xform2_1: [f32; 4],
    scroll: [f32; 4],
    color_tint: [f32; 4],
}

/// A csgo_unlitgeneric material: its constants, whether its back faces are drawn, its two
/// colour textures.
pub struct Unlit {
    pub params: UnlitParams,
    pub two_sided: bool,
    pub textures: [Texture; 2],
}

impl Unlit {
    /// Material `m` of csgo_unlitgeneric (`shader`); `None` for one not drawn as the stock maps'
    /// are (`F_BLEND_MODE` 4 with `F_TWOTEXTURE`), or without a static combo for its features.
    pub fn new(shader: &Shader, m: &Vmat, vpk: &Vpk) -> Option<Self> {
        if feature(m, "F_BLEND_MODE") != 4 || feature(m, "F_TWOTEXTURE") == 0 {
            return None;
        }
        let v = Values::new(shader, m, vpk)?;
        let vs = |name: &str| v.vs4(name);
        let (tint, scroll) = (vs("g_vColorTint"), vs("g_vTexCoordScrollSpeed"));
        let params = UnlitParams {
            xform0: vs("g_vTexCoordXform0"),
            xform1: vs("g_vTexCoordXform1"),
            xform2_0: vs("g_vTex2CoordXform0"),
            xform2_1: vs("g_vTex2CoordXform1"),
            scroll: [scroll[0], scroll[1], if v.on("g_bFogEnabled") { 1.0 } else { 0.0 }, 0.0],
            color_tint: [tint[0], tint[1], tint[2], vs("g_flModelTintAmount")[0]],
        };
        let tex = |name: &str| m.textures.iter().find(|(k, _)| k == name).map_or(Texture::Solid { rgba: [255; 4], srgb: true }, |(_, path)| Texture::Resource { path: path.clone(), srgb: true });
        Some(Self { params, two_sided: feature(m, "F_RENDER_BACKFACES") != 0, textures: [tex("g_tColor"), tex("g_tColor2")] })
    }
}
