//! cables (`cables.wgsl`): a rope's material's constants as the shader's own programs give them
//! ([`Values`]), and its textures.

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, Vpk};

use super::Texture;
use super::environment::{Values, feature};
use crate::vfx::Shader;

/// `cables.wgsl`'s material flags (`Params::modes`'s first).
const CLAMP_MIN_RADIUS: i32 = 1;
const FOG: i32 = 2;

/// `cables.wgsl`'s `Material` (each field's variables there).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Params {
    surface: [f32; 4],
    modes: [i32; 4],
}

/// A cables material: its constants and its colour, normal and occlusion textures.
pub struct Material {
    pub params: Params,
    pub textures: [Texture; 3],
}

impl Material {
    /// Material `m` of cables (`shader`); `None` when its programs have no static combo for
    /// its features or it takes one not ported (self-illumination, the tint mask, the alpha
    /// test, translucency, additive blending).
    pub fn new(shader: &Shader, m: &Vmat, vpk: &Vpk) -> Option<Self> {
        let int = |name: &str| feature(m, name);
        if ["F_SELF_ILLUM", "F_TINT_MASK", "F_ALPHA_TEST", "F_TRANSLUCENT", "F_ADDITIVE_BLEND"].iter().any(|f| int(f) != 0) {
            return None;
        }
        let v = Values::new(shader, m, vpk)?;
        let mut flags = 0;
        if int("F_CLAMP_MIN_RADIUS") != 0 {
            flags |= CLAMP_MIN_RADIUS;
        }
        if v.on("g_bFogEnabled") {
            flags |= FOG;
        }
        let params = Params { surface: [v.one("g_flReflectance"), 0.0, 0.0, 0.0], modes: [flags, 0, 0, 0] };
        let tex = |name: &str, srgb: bool, fallback: [u8; 4]| m.textures.iter().find(|(k, _)| k == name).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
        Some(Self { params, textures: [tex("g_tColor", true, [128, 128, 128, 0]), tex("g_tNormal", false, [128, 128, 255, 255]), tex("g_tAmbientOcclusion", false, [255; 4])] })
    }
}
