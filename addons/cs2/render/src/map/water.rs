//! csgo_water_fancy (`water.wgsl`): a material's constants as the shader's own programs give
//! them ([`Values`]), and its textures.

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk};

use super::Texture;
use super::environment::{Values, feature};
use crate::vfx::Shader;

/// `water.wgsl`'s material flags (`Params::modes`'s first).
const BACKFACE_NORMALS: i32 = 1;
const DONT_FLIP: i32 = 2;
const FOG: i32 = 4;
const TRIPLANAR_CAUSTICS: i32 = 8;

/// The blue noise its pixel program reads per pixel (`g_tBlueNoise`, client.dll's
/// `sub_1811C72A0` list).
const BLUE_NOISE: &str = "textures/dev/blue_noise_256.vtex";

/// `water.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    surface: [f32; 4],
    map_uv: [f32; 4],
    reflect: [f32; 4],
    rough: [f32; 4],
    foam: [f32; 4],
    foam_color: [f32; 4],
    debris: [f32; 4],
    debris_tint: [f32; 4],
    debris_misc: [f32; 4],
    waves: [f32; 4],
    wave_shape: [f32; 4],
    wave_weights: [f32; 4],
    fog: [f32; 4],
    decay: [f32; 4],
    depth: [f32; 4],
    specular: [f32; 4],
    boost: [f32; 4],
    caustics_tint: [f32; 4],
    caustics: [f32; 4],
    ssr: [f32; 4],
    misc: [f32; 4],
    modes: [i32; 4],
}

/// A csgo_water_fancy material: its constants, whether its back faces are drawn
/// (`F_RENDER_BACKFACES`), and its waves' normal and height, foam, debris colour and normal, and
/// blue noise textures.
pub struct Material {
    pub params: Params,
    pub two_sided: bool,
    pub textures: [Texture; 5],
}

impl Material {
    /// Material `m` of csgo_water_fancy (`shader`), lit by the lightmaps (else the light around
    /// the map); `None` when its programs have no static combo for its features or it takes
    /// other than the ported ones (the screen's reflections, refraction, caustics, interaction
    /// effects, no blurred refraction).
    pub fn new(shader: &Shader, m: &Vmat, lightmapped: bool, vpk: &Vpk) -> Option<Self> {
        let int = |name: &str| feature(m, name);
        let ported = [("F_REFLECTION_TYPE", 2), ("F_REFRACTION", 1), ("F_CAUSTICS", 1), ("F_INTERACTION_EFFECTS", 1), ("F_BLUR_REFRACTION", 0), ("F_TOOLS", 0)];
        if ported.iter().any(|(f, value)| int(f) != *value) {
            return None;
        }
        let v = Values::new(shader, m, vpk)?;
        let (one, on, four) = (|name: &str| v.one(name), |name: &str| v.on(name), |name: &str| v.four(name));
        let mut flags = 0;
        for (set, flag) in [(on("g_bRenderBackfaceNormals"), BACKFACE_NORMALS), (on("g_bDontFlipBackfaceNormals"), DONT_FLIP), (on("g_bFogEnabled"), FOG), (on("g_bUseTriplanarCaustics"), TRIPLANAR_CAUSTICS)] {
            if set {
                flags |= flag;
            }
        }
        let (uv_min, uv_max, roughness, scale) = (four("g_vMapUVMin"), four("g_vMapUVMax"), four("g_vRoughness"), four("g_vWaveScale"));
        let (foam, debris, fog, decay, tint) = (four("g_vFoamColor"), four("g_vDebrisTint"), four("g_vWaterFogColor"), four("g_vWaterDecayColor"), four("g_vCausticsTint"));
        let params = Params {
            surface: [one("g_flWaterPlaneOffset"), one("g_flRainStrength"), one("g_flEdgeHardness"), one("g_flEdgeShapeEffect")],
            map_uv: [uv_min[0], uv_min[1], uv_max[0], uv_max[1]],
            reflect: [one("g_flSkyBoxFadeRange"), one("g_flReflectionDistanceEffect"), one("g_flEnvironmentMapBrightness"), one("g_flReflectance")],
            rough: [roughness[0], roughness[1], one("g_flWaterRoughnessMin"), one("g_flWaterRoughnessMax")],
            foam: [one("g_flFoamMin"), one("g_flFoamMax"), one("g_flFoamScale"), one("g_flFoamWobble")],
            foam_color: [foam[0], foam[1], foam[2], 0.0],
            debris: [one("g_flDebrisMin"), one("g_flDebrisMax"), one("g_flDebrisScale"), one("g_flDebrisWobble")],
            debris_tint: [debris[0], debris[1], debris[2], one("g_flDebrisReflectance")],
            debris_misc: [one("g_flDebrisOilyness"), one("g_flDebrisNormalStrength"), one("g_flDebrisEdgeSharpness"), 0.0],
            waves: [scale[0], scale[1], one("g_flWaterInitialDirection"), one("g_flWavesSpeed")],
            wave_shape: [one("g_flWavesHeightOffset"), one("g_flWavesSharpness"), one("g_flWavesNormalStrength"), one("g_flWavesNormalJitter")],
            wave_weights: [one("g_flLowFreqWeight"), one("g_flMedFreqWeight"), one("g_flHighFreqWeight"), one("g_flWavesPhaseOffset")],
            fog: [fog[0], fog[1], fog[2], one("g_flWaterFogStrength")],
            decay: [decay[0], decay[1], decay[2], one("g_flWaterDecayStrength")],
            depth: [one("g_flWaterMaxDepth"), one("g_flWaterFogShadowStrength"), one("g_flUnderwaterDarkening"), one("g_flRefractionLimit")],
            specular: [one("g_flFresnelExponent"), one("g_flSpecularPower"), one("g_flSpecularNormalMultiple"), 0.0],
            boost: [one("g_flSpecularBloomBoostStrength"), one("g_flSpecularBloomBoostThreshold"), one("g_flSSRBoostThreshold"), one("g_flSSRBoost")],
            caustics_tint: [tint[0], tint[1], tint[2], one("g_flCausticsStrength")],
            caustics: [one("g_flCausticUVScaleMultiple"), one("g_flCausticDistortion"), one("g_flCausticSharpness"), one("g_flCausticDepthFallOffDistance")],
            ssr: [one("g_flSSRStepSize"), one("g_flSSRSampleJitter"), one("g_flSSRMaxThickness"), one("g_flSSRBrightness")],
            misc: [one("g_flCausticShadowCutOff"), 0.0, 0.0, 0.0],
            modes: [flags, one("g_nWaveIterations") as i32, one("g_nSSRMaxForwardSteps") as i32, i32::from(lightmapped)],
        };
        let tex = |name: &str, srgb: bool, fallback: [u8; 4]| m.textures.iter().find(|(k, _)| k == name).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
        Some(Self {
            params,
            two_sided: int("F_RENDER_BACKFACES") != 0,
            textures: [
                tex("g_tWavesNormalHeight", false, [128, 128, 128, 255]),
                tex("g_tFoam", false, [128, 128, 0, 255]),
                tex("g_tDebris", true, [255, 255, 255, 0]),
                tex("g_tDebrisNormal", false, [128, 128, 255, 255]),
                Texture::Resource { path: BLUE_NOISE.to_owned(), srgb: false },
            ],
        })
    }
}
