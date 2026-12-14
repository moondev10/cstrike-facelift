//! csgo_environment (`environment.wgsl`): a material's constants as the shader's own programs
//! give them (each variable's compiled expression evaluated for the material, read by the static
//! combo the highest preset draws it with), and its textures.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk, texture, vcs};

use super::Texture;
use crate::vfx::Shader;

/// `environment.wgsl`'s material flags ([`Params::sets`]'s third): `environment_lit.wgsl`'s
/// (shared with csgo_environment_blend), then its own.
pub(super) const WETNESS: i32 = 2;
pub(super) const PUDDLES_ON_VERTICAL: i32 = 4;
pub(super) const WET_HEIGHT_ADJUST: i32 = 8;
pub(super) const FOG: i32 = 16;
pub(super) const DONT_FLIP: i32 = 32;
pub(super) const BACKFACE_NORMALS: i32 = 64;
const SNOW: i32 = 1;
const ADJUST_BASE_COLOR: i32 = 128;
const DETAIL: i32 = 256;
const ALPHA_LAYER: i32 = 512;
const ALPHA_TEST: i32 = 1024;
const METALNESS: i32 = 2048;
const MODEL_TINT: i32 = 4096;

/// `environment.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    color_tint: [f32; 4],
    xform0: [f32; 4],
    xform1: [f32; 4],
    detail_xform0: [f32; 4],
    detail_xform1: [f32; 4],
    sets: [i32; 4],
    biplanar: [f32; 4],
    scales: [f32; 4],
    normal_xform: [f32; 4],
    detail_normal_xform: [f32; 4],
    contrast: [f32; 4],
    normals: [f32; 4],
    ao_levels: [f32; 4],
    color_adjust: [[f32; 4]; 4],
    texture_adjust: [[f32; 4]; 4],
    glint: [f32; 4],
    misc: [f32; 4],
    wetness: Wetness,
}

/// `environment_lit.wgsl`'s `Wetness`: the wetness and snow constants csgo_environment and
/// csgo_environment_blend share.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Wetness {
    puddle: [f32; 4],
    wet: [f32; 4],
    sediment: [f32; 4],
    ripple: [f32; 4],
    glint: [f32; 4],
}

impl Wetness {
    /// From a material's evaluated variables.
    pub(super) fn from(v: &Values) -> Self {
        let one = |name: &str| v.one(name);
        let sediment = v.four("g_vPuddleSedimentColor");
        Self {
            puddle: [one("g_fPuddleStrength"), one("g_fPuddleSedimentHeight"), one("g_fPuddleSedimentOpacity"), one("g_fPuddleRoughness")],
            wet: [one("g_fPuddleBlendSoftness"), one("g_fWetEdgeStrength"), one("g_fWetEdgeSpread"), one("g_fWetnessStrength")],
            sediment: [sediment[0], sediment[1], sediment[2], one("g_fRainStrength")],
            ripple: [one("g_fRippleStrength"), one("g_flSnowGlintIntensity"), one("g_flSnowGlintSparkle"), one("g_flSnowGlintTwinkleAmount")],
            glint: [one("g_flSnowGlintTwinkleSpeed"), 0.0, 0.0, 0.0],
        }
    }
}

/// A csgo_environment material: its constants, whether its back faces are drawn
/// (`F_RENDER_BACKFACES`), and its colour, normal, height (height, tint mask, occlusion,
/// metalness) and detail normal textures.
pub struct Material {
    pub params: Params,
    pub two_sided: bool,
    pub textures: [Texture; 4],
}

impl Material {
    /// Material `m` of csgo_environment (`shader`), lit by the lightmaps (else the probe
    /// volumes), its textures' average colours read from `vpk` (`TextureAverageColor`); `None`
    /// when its programs have no static combo for its features.
    pub fn new(shader: &Shader, m: &Vmat, lightmapped: bool, vpk: &Vpk) -> Option<Self> {
        let v = Values::new(shader, m, vpk)?;
        let int = |name: &str| feature(m, name);
        let (one, on, four) = (|name: &str| v.one(name), |name: &str| v.on(name), |name: &str| v.four(name));
        // The static combos the material's features pick.
        let detail = int("F_DETAIL_NORMAL") != 0;
        let reference = int("F_MATERIAL_REFERENCE") != 0;
        let alpha_layer = int("F_ALPHA_TEST") != 0;
        let mut flags = 0;
        for (set, flag) in [
            (on("g_bSnowLayer1"), SNOW),
            (on("g_bWetness"), WETNESS),
            (on("g_bPuddlesOnVerticalSurfaces"), PUDDLES_ON_VERTICAL),
            (on("g_bWetnessUseHeightmapAdjustments"), WET_HEIGHT_ADJUST),
            (on("g_bFogEnabled"), FOG),
            (on("g_bDontFlipBackfaceNormals"), DONT_FLIP),
            (on("g_bRenderBackfaceNormals"), BACKFACE_NORMALS),
            (reference && on("g_bAdjustBaseColor1"), ADJUST_BASE_COLOR),
            (detail, DETAIL),
            (alpha_layer, ALPHA_LAYER),
            (alpha_layer, ALPHA_TEST),
            (!reference || on("g_bMetalness1"), METALNESS),
            (!reference || on("g_bModelTint1"), MODEL_TINT),
        ] {
            if set {
                flags |= flag;
            }
        }
        // Without S_MATERIAL_REFERENCE its adjustments are not in the program: neutral.
        let refd = |name: &str, neutral: f32| if reference { one(name) } else { neutral };
        let biplanar = four("g_vBiplanarTexCoordScale");
        let scale = four("g_vTexCoordScale1");
        let detail_scale = four("g_vDetailTexCoordScale1");
        let ao_levels = if reference { four("g_vAmbientOcclusionLevels1") } else { [0.0, 1.0, 1.0, 0.0] };
        let color_tint = v.vs4("g_vColorTint");
        let params = Params {
            color_tint: [color_tint[0], color_tint[1], color_tint[2], v.vs4("g_flModelTintAmount")[0]],
            xform0: v.vs4("g_vTexCoordXform0_1"),
            xform1: v.vs4("g_vTexCoordXform1_1"),
            detail_xform0: v.vs4("g_vDetailTexCoordXform0_1"),
            detail_xform1: v.vs4("g_vDetailTexCoordXform1_1"),
            sets: [one("g_nUVSet1") as i32, one("g_nDetailUVSet1") as i32, flags, i32::from(lightmapped)],
            biplanar: [biplanar[0], biplanar[1], biplanar[2], one("g_flReflectance")],
            scales: [scale[0], scale[1], detail_scale[0], detail_scale[1]],
            normal_xform: four("g_vNormalXform_1"),
            detail_normal_xform: four("g_vDetailNormalXform_1"),
            contrast: [refd("g_fTintMaskContrast1", 1.0), refd("g_fTintMaskBrightness1", 1.0), refd("g_fTextureRoughnessContrast1", 1.0), refd("g_fTextureRoughnessBrightness1", 1.0)],
            normals: [refd("g_fTextureNormalContrast1", 1.0), if detail { one("g_fDetailTextureNormalContrast1") } else { 0.0 }, refd("g_flHeightMapScale1", 1.0), refd("g_flHeightMapZeroPoint1", 0.5)],
            ao_levels: [ao_levels[0], ao_levels[1], ao_levels[2], one("g_flWetnessDarkeningStrength1")],
            color_adjust: v.matrix("g_mTextureColorAdjust1"),
            texture_adjust: v.matrix("g_mTextureAdjust1"),
            glint: [one("g_flSnowGlintStrength1"), 0.0, 0.0, 0.0],
            misc: [0.0, one("g_flAlphaTestReference"), one("g_flAntiAliasedEdgeStrength"), 0.0],
            wetness: Wetness::from(&v),
        };
        let tex = |name: &str, srgb: bool, fallback: [u8; 4]| m.textures.iter().find(|(k, _)| k == name).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
        let flat = [128, 128, 255, 255];
        Some(Self {
            params,
            two_sided: int("F_RENDER_BACKFACES") != 0,
            textures: [tex("g_tColor1", true, [255; 4]), tex("g_tNormal1", false, flat), tex("g_tHeight1", false, [128, 255, 255, 0]), tex("g_tNormalDetail1", false, flat)],
        })
    }
}

/// A material's variables as its shader's programs give them: each one's compiled expression
/// evaluated for the material's parameters (its textures by their average colours,
/// `TextureAverageColor`), read by the static combos the highest preset draws it with.
pub(crate) struct Values {
    ps: HashMap<String, [f32; 16]>,
    vs: HashMap<String, [f32; 16]>,
}

impl Values {
    /// `m`'s variables of `shader` (its textures' averages read from `vpk`); `None` when its
    /// programs have no static combo for its features.
    pub(crate) fn new(shader: &Shader, m: &Vmat, vpk: &Vpk) -> Option<Self> {
        Self::with_features(shader, m, vpk, |_, value| value)
    }

    /// As [`Values::new`], each feature's value (by name) as `feature` gives it from the
    /// material's (a shader's combo rules the plain mapping misses).
    pub(super) fn with_features(shader: &Shader, m: &Vmat, vpk: &Vpk, feature_of: impl Fn(&str, i64) -> i64) -> Option<Self> {
        let features: Vec<i64> = shader.features.combos.iter().map(|f| feature_of(&f.name, feature(m, &f.name))).collect();
        let params: Vec<(String, [f32; 4])> = m
            .ints
            .iter()
            .map(|(k, v)| (k.clone(), [*v as f32; 4]))
            .chain(m.floats.iter().map(|(k, v)| (k.clone(), [*v; 4])))
            .chain(m.vectors.iter().map(|(k, v)| (k.clone(), *v)))
            .chain(m.textures.iter().filter_map(|(k, path)| Some((k.clone(), texture::average(vpk, path).ok()?))))
            .collect();
        let ps_combo = shader.ps.combo_with(&features, &[("S_SHADER_QUALITY", 1)])?;
        let vs_combo = shader.vs.combo(&features)?;
        Some(Self { ps: values(&shader.ps, ps_combo, &params, &features), vs: values(&shader.vs, vs_combo, &params, &features) })
    }

    fn ps(&self, name: &str) -> [f32; 16] {
        self.ps.get(name).copied().unwrap_or([0.0; 16])
    }

    /// A pixel program variable's first value, its vector, whether it is on; its matrix as
    /// WGSL's columns ([`columns`]).
    pub(crate) fn one(&self, name: &str) -> f32 {
        self.ps(name)[0]
    }

    pub(crate) fn four(&self, name: &str) -> [f32; 4] {
        let v = self.ps(name);
        [v[0], v[1], v[2], v[3]]
    }

    pub(crate) fn on(&self, name: &str) -> bool {
        self.one(name) != 0.0
    }

    pub(super) fn matrix(&self, name: &str) -> [[f32; 4]; 4] {
        columns(self.ps(name))
    }

    /// A vertex program variable's vector.
    pub(crate) fn vs4(&self, name: &str) -> [f32; 4] {
        let v = self.vs.get(name).copied().unwrap_or([0.0; 16]);
        [v[0], v[1], v[2], v[3]]
    }
}

/// Material `m`'s feature (`F_…`) value, 0 without it.
pub(super) fn feature(m: &Vmat, name: &str) -> i64 {
    m.ints.iter().find(|(k, _)| k == name).map_or(0, |(_, v)| *v)
}

/// Each of `program`'s variables' value for the material, by name: those static combo `combo`
/// lays out first (a name may be declared once per combo variant), then the others.
fn values(program: &vcs::Program, combo: usize, params: &[(String, [f32; 4])], features: &[i64]) -> HashMap<String, [f32; 16]> {
    let values = program.values(params, features);
    let mut out = HashMap::new();
    for (v, _) in program.layout(combo, 0).constants {
        if let (Some(var), Some(value)) = (program.variables.get(v), values.get(v)) {
            out.insert(var.name.clone(), *value);
        }
    }
    for (var, value) in program.variables.iter().zip(&values) {
        out.entry(var.name.clone()).or_insert(*value);
    }
    out
}

/// A shader matrix variable's value (its rows, for a row vector times the matrix: the constant
/// buffer's layout) as WGSL's columns of the matrix applied to a column vector (the same rows).
fn columns(v: [f32; 16]) -> [[f32; 4]; 4] {
    std::array::from_fn(|r| [v[r * 4], v[r * 4 + 1], v[r * 4 + 2], v[r * 4 + 3]])
}
