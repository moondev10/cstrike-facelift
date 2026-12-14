//! csgo_environment_blend (`environment_blend.wgsl`): a material's constants as the shader's own
//! programs give them ([`Values`]), per layer and shared, and its textures.

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk};

use super::Texture;
use super::environment::{BACKFACE_NORMALS, DONT_FLIP, FOG, PUDDLES_ON_VERTICAL, Values, WET_HEIGHT_ADJUST, WETNESS, Wetness, feature};
use crate::vfx::Shader;

/// `environment_blend.wgsl`'s own material flags (`Params::sets`'s third, after the shared).
const DETAIL: i32 = 128;
const LAYER_3: i32 = 256;
const EFFECTS_2: i32 = 512;
const EFFECTS_3: i32 = 1024;
const SHARED_OVERLAY: i32 = 2048;
const ALPHA_TEST: i32 = 4096;
const BIPLANAR_ANY: i32 = 8192;

/// `environment_blend.wgsl`'s layer flags, by the variables that set them.
const LAYER_FLAGS: [(&str, i32); 15] = [
    ("g_bSnowLayer", 1),
    ("g_bAdjustBaseColor", 2),
    ("g_bMetalness", 4),
    ("g_bModelTint", 8),
    ("g_bVertexColorEnabled", 16),
    ("g_bMaskVertexColor", 32),
    ("g_bBorderTintMask", 64),
    ("g_bBorderRoughness", 128),
    ("g_bBorderBlendColorize", 256),
    ("g_bBorderBlendReplace", 512),
    ("g_bBorderBlendMod2x", 1024),
    ("g_bBorderBlendMultiply", 2048),
    ("bBlendByFacingDirection", 4096),
    ("g_bColorOverlayLayer", 8192),
    ("g_bColorOverlayMaskLayer", 16384),
];

/// `environment_blend.wgsl`'s `Layer` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Layer {
    xform0: [f32; 4],
    xform1: [f32; 4],
    detail_xform0: [f32; 4],
    detail_xform1: [f32; 4],
    sets: [i32; 4],
    scales: [f32; 4],
    normal_xform: [f32; 4],
    detail_normal_xform: [f32; 4],
    contrast: [f32; 4],
    normals: [f32; 4],
    ao_levels: [f32; 4],
    color_adjust: [[f32; 4]; 4],
    texture_adjust: [[f32; 4]; 4],
    blend: [f32; 4],
    facing: [f32; 4],
    facing2: [f32; 4],
    border: [f32; 4],
    border_tint: [f32; 4],
    amounts: [f32; 4],
    bevel: [f32; 4],
    combine: [f32; 4],
    combine2: [f32; 4],
    combine3: [f32; 4],
}

/// `environment_blend.wgsl`'s `Material`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    color_tint: [f32; 4],
    overlay_xform0: [f32; 4],
    overlay_xform1: [f32; 4],
    overlay: [f32; 4],
    sets: [i32; 4],
    biplanar: [f32; 4],
    misc: [f32; 4],
    wetness: Wetness,
    layers: [Layer; 3],
}

/// A csgo_environment_blend material: its constants, whether its back faces are drawn
/// (`F_RENDER_BACKFACES`), and its textures: each layer's colour, normal, height and detail
/// normal, the shared colour overlay.
pub struct Material {
    pub params: Params,
    pub two_sided: bool,
    pub textures: [Texture; 13],
}

impl Material {
    /// Material `m` of csgo_environment_blend (`shader`), lit by the lightmaps (else the probe
    /// volumes), its textures' averages read from `vpk`; `None` when its programs have no static
    /// combo for its features.
    pub fn new(shader: &Shader, m: &Vmat, lightmapped: bool, vpk: &Vpk) -> Option<Self> {
        let v = Values::new(shader, m, vpk)?;
        let int = |name: &str| feature(m, name);
        let one = |name: &str| v.one(name);
        let mut flags = 0;
        for (set, flag) in [
            (v.on("g_bWetness"), WETNESS),
            (v.on("g_bPuddlesOnVerticalSurfaces"), PUDDLES_ON_VERTICAL),
            (v.on("g_bWetnessUseHeightmapAdjustments"), WET_HEIGHT_ADJUST),
            (v.on("g_bFogEnabled"), FOG),
            (v.on("g_bDontFlipBackfaceNormals"), DONT_FLIP),
            (v.on("g_bRenderBackfaceNormals"), BACKFACE_NORMALS),
            (int("F_DETAIL_NORMAL") != 0, DETAIL),
            (int("F_ENABLE_LAYER_3") != 0, LAYER_3),
            (int("F_BLEND_EFFECTS_2") != 0, EFFECTS_2),
            (int("F_BLEND_EFFECTS_3") != 0, EFFECTS_3),
            (int("F_SHARED_COLOR_OVERLAY") != 0, SHARED_OVERLAY),
            (int("F_ALPHA_TEST") != 0, ALPHA_TEST),
            (v.on("bBiplanarUsedAny"), BIPLANAR_ANY),
        ] {
            if set {
                flags |= flag;
            }
        }
        let layer = |k: usize| {
            let n = |name: &str| format!("{name}{k}");
            let f = |name: &str| one(&n(name));
            let four = |name: &str| v.four(&n(name));
            let mut layer_flags = 0;
            for (name, flag) in LAYER_FLAGS {
                if v.on(&n(name)) {
                    layer_flags |= flag;
                }
            }
            let (scale, detail_scale) = (four("g_vTexCoordScale"), four("g_vDetailTexCoordScale"));
            let ao = four("g_vAmbientOcclusionLevels");
            let facing = four("g_vFacingDirection");
            let tint = four("g_vBorderTint");
            let (border, bevel) = (four("g_vBorderLayerAmount"), four("g_vBevelLayerAmount"));
            Layer {
                xform0: v.vs4(&format!("g_vTexCoordXform0_{k}")),
                xform1: v.vs4(&format!("g_vTexCoordXform1_{k}")),
                detail_xform0: v.vs4(&format!("g_vDetailTexCoordXform0_{k}")),
                detail_xform1: v.vs4(&format!("g_vDetailTexCoordXform1_{k}")),
                sets: [f("g_nUVSet") as i32, f("g_nDetailUVSet") as i32, layer_flags, 0],
                scales: [scale[0], scale[1], detail_scale[0], detail_scale[1]],
                normal_xform: v.four(&format!("g_vNormalXform_{k}")),
                detail_normal_xform: v.four(&format!("g_vDetailNormalXform_{k}")),
                contrast: [f("g_fTintMaskContrast"), f("g_fTintMaskBrightness"), f("g_fTextureRoughnessContrast"), f("g_fTextureRoughnessBrightness")],
                normals: [f("g_fTextureNormalContrast"), if flags & DETAIL != 0 { f("g_fDetailTextureNormalContrast") } else { 0.0 }, f("g_flHeightMapScale"), f("g_flHeightMapZeroPoint")],
                ao_levels: [ao[0], ao[1], ao[2], f("g_flWetnessDarkeningStrength")],
                color_adjust: v.matrix(&n("g_mTextureColorAdjust")),
                texture_adjust: v.matrix(&n("g_mTextureAdjust")),
                blend: [f("g_flBlendSoftness"), f("g_flMaskWithHeight"), f("g_flSnowGlintStrength"), 0.0],
                facing: [facing[0], facing[1], facing[2], f("g_flFacingDirectionMaskSpread")],
                facing2: [f("g_vFacingDirectionMaskNormalMapStrength"), f("g_vFacingDirectionMaskSoftness"), f("g_fBorderRoughness"), 0.0],
                border: [f("g_flBorderSpread"), f("g_flBorderSoftness"), f("g_flBorderOffset"), 0.0],
                border_tint: [tint[0], tint[1], tint[2], 0.0],
                amounts: [border[0], border[1], bevel[0], bevel[1]],
                bevel: [f("g_flBevelSpread"), f("g_flBevelSoftness"), f("g_flBevelStrength"), f("g_flBevelCurve")],
                combine: [f("g_flColorReplace"), f("g_flColorOverlay"), f("g_flNormalReplace"), f("g_flNormalCombine")],
                combine2: [f("g_flRoughnessReplace"), f("g_flRoughnessCombine"), f("g_flMetalnessReplace"), f("g_flMetalnessCombine")],
                combine3: [f("g_flAOReplace"), f("g_flAOCombine"), 0.0, 0.0],
            }
        };
        let biplanar = v.four("g_vBiplanarTexCoordScale");
        let overlay_scale = v.four("g_vOverlayTexCoordScale");
        let color_tint = v.vs4("g_vColorTint");
        let params = Params {
            color_tint: [color_tint[0], color_tint[1], color_tint[2], v.vs4("g_flModelTintAmount")[0]],
            overlay_xform0: v.vs4("g_vOverlayTexCoordXform0"),
            overlay_xform1: v.vs4("g_vOverlayTexCoordXform1"),
            overlay: [overlay_scale[0], overlay_scale[1], one("g_flOverlayDarknessContrast"), one("g_flOverlayBrightnessContrast")],
            sets: [one("g_nColorOverlayUVSet") as i32, 0, flags, i32::from(lightmapped)],
            biplanar: [biplanar[0], biplanar[1], biplanar[2], one("g_flReflectance")],
            misc: [one("g_flBlendSoftnessDistanceModifierStrength"), one("g_flAlphaTestReference"), one("g_flAntiAliasedEdgeStrength"), 0.0],
            wetness: Wetness::from(&v),
            layers: [layer(1), layer(2), layer(3)],
        };
        let srgb = |name: &str| shader.ps.variables.iter().find(|var| var.name == name).is_some_and(|var| var.srgb_read);
        let tex = |name: &str, fallback: [u8; 4]| {
            let srgb = srgb(name);
            m.textures.iter().find(|(k, _)| k == name).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb })
        };
        let flat = [128, 128, 255, 255];
        let textures = [1, 2, 3].map(|k| [tex(&format!("g_tColor{k}"), [255; 4]), tex(&format!("g_tNormal{k}"), flat), tex(&format!("g_tHeight{k}"), [128, 255, 255, 0]), tex(&format!("g_tNormalDetail{k}"), flat)]);
        let [l1, l2, l3] = textures;
        let [c1, n1, h1, d1] = l1;
        let [c2, n2, h2, d2] = l2;
        let [c3, n3, h3, d3] = l3;
        Some(Self { params, two_sided: int("F_RENDER_BACKFACES") != 0, textures: [c1, n1, h1, d1, c2, n2, h2, d2, c3, n3, h3, d3, tex("g_tSharedColorOverlay", [128; 4])] })
    }
}
