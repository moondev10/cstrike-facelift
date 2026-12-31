//! The light a GoldSrc map gets after its bake, in the map's own: what its engine shows for a
//! sum of light on a luxel ([`LightCurve`]), and its dynamic lights ([`DynamicLight`]:
//! explosions, flashlights, the night vision's) as the map's shaders add them to a surface
//! (`shading.wgsl`'s `dynamic_light`) and [`LightCurve::lit`] to a model.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;

use super::styles::luminance;

/// The most dynamic lights at once (the engine's `cl_dlights`).
pub const MAX_DYNAMIC: usize = 32;
/// [`LightCurve`]'s places. Between them the curve is a line: its light is kept to the power
/// one over [`POWER`], which the engine's own curve nearly is.
const PLACES: usize = 256;
const POWER: f32 = 2.5;
/// The level one share of a light style's light is told at under its normal ([`LightCurve::share`])
/// [INFERENCE: the middle of the curve, which is nearly a power: much the same at any level].
const MIDDLE: f32 = 0.5;

/// What the engine shows for the light summed on a luxel. It sums the light styles' samples and
/// the dynamic lights as they are and puts the sum through its gamma tables, so that a light
/// brightens a lit surface more than a dark one, up to white. Here a level is that sum as a share
/// of the table's last entry, and its light is linear, 1 the lightmap's white.
#[derive(Debug, Clone)]
pub struct LightCurve {
    /// The light of each level, and the level of each light (both by the light to the power 1 /
    /// [`POWER`]).
    light: [f32; PLACES],
    level: [f32; PLACES],
    /// The map's light for the lightmap's white: as bright as the map is lit for it, and of the
    /// colour that shows as white on the map's surfaces.
    pub white: Vec3,
    /// The level each unit of a dynamic light's reach gives per step of its colour's byte.
    pub step: f32,
}

/// `values`' line between its places at `t` (0..1 over them all, held to its ends).
fn between(values: &[f32; PLACES], t: f32) -> f32 {
    let at = t.clamp(0.0, 1.0) * (PLACES - 1) as f32;
    let i = (at as usize).min(PLACES - 2);
    values[i] + (values[i + 1] - values[i]) * (at - i as f32)
}

impl LightCurve {
    /// The curve of `shown`: the light (linear) the engine shows at each level, evenly from none
    /// to the table's last, never falling.
    pub fn new(shown: &[f32], white: Vec3, step: f32) -> LightCurve {
        let last = shown.len().saturating_sub(1);
        let root = |l: f32| l.max(0.0).powf(1.0 / POWER);
        let light = std::array::from_fn(|k| {
            let at = k as f32 / (PLACES - 1) as f32 * last as f32;
            let i = at as usize;
            let (a, b) = (shown.get(i).copied().map_or(0.0, root), shown.get((i + 1).min(last)).copied().map_or(0.0, root));
            a + (b - a) * (at - i as f32)
        });
        let level = std::array::from_fn(|k| {
            let t = k as f32 / (PLACES - 1) as f32;
            let i = shown.partition_point(|&l| root(l) < t).min(last);
            let (a, b) = (shown.get(i.saturating_sub(1)).copied().map_or(0.0, root), shown.get(i).copied().map_or(0.0, root));
            let part = if b > a { (t - a) / (b - a) } else { 1.0 };
            (i.saturating_sub(1) as f32 + part.clamp(0.0, 1.0)) / last.max(1) as f32
        });
        LightCurve { light, level, white, step }
    }

    /// The light of `level` (past the last, white).
    pub fn light(&self, level: Vec3) -> Vec3 {
        level.map(|v| between(&self.light, v).powf(POWER))
    }

    /// The level that shows `light`.
    pub fn level(&self, light: Vec3) -> Vec3 {
        light.map(|l| between(&self.level, l.max(0.0).powf(1.0 / POWER)))
    }

    /// How much brighter or darker the light the engine shows at `level` is under its light
    /// style's value `value` (1 its normal; under none it is white, as the engine's sum wraps).
    pub fn gain(&self, level: Vec3, value: f32) -> f32 {
        const LEAST: f32 = 1e-6;
        let at = |v: f32| luminance(self.light(if v < 0.0 { Vec3::ONE } else { level * v })) + LEAST;
        at(value) / at(1.0)
    }

    /// What is left of a light under its style's value `value`, whatever its level: all of it
    /// from the normal on, where each brightens by its own level ([`LightCurve::under`]).
    pub fn share(&self, value: f32) -> f32 {
        self.gain(Vec3::splat(MIDDLE), value).min(1.0)
    }

    /// The map's light `light`, all of one style, under that style's value `value`: brighter only
    /// up to white.
    pub fn under(&self, light: Vec3, value: f32) -> Vec3 {
        light * if (0.0..=1.0).contains(&value) { self.share(value) } else { self.gain(self.level(light / self.white), value) }
    }

    /// What dynamic lights of `level` together add where the map's light is `there`.
    pub fn added(&self, there: Vec3, level: Vec3) -> Vec3 {
        (self.light(self.level(there / self.white) + level) * self.white - there).max(Vec3::ZERO)
    }

    /// The light `at` around a model (`around`, per axis direction) and the sun on it (`sun`,
    /// going `dir`) with what `lights` add to them, as the engine's studio models take them: a
    /// light's radius less its distance, nine tenths of it from where the light is (wrapped
    /// round the model as the engine wraps its shading [INFERENCE: put on the ambient cube's
    /// sides, where the engine has it per vertex]), the rest, and all of a light it stands in,
    /// from all round.
    pub fn lit(&self, light: &crate::models::Light, at: Vec3, lights: &[DynamicLight]) -> crate::models::Light {
        const DIRECT: f32 = 0.9;
        const WRAP: f32 = 1.495_324_1;
        const AXES: [Vec3; 6] = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z];
        let mut level = [Vec3::ZERO; 6];
        for l in lights {
            let to = l.origin - at;
            let d = to.length();
            if l.radius <= d {
                continue;
            }
            let towards = to / d.max(1.0);
            let direct = DIRECT * towards.length();
            for (sum, axis) in level.iter_mut().zip(AXES) {
                let facing = ((axis.dot(towards) + WRAP - 1.0) / WRAP).max(0.0);
                *sum += l.color * ((l.radius - d) * self.step * (1.0 - direct + direct * facing));
            }
        }
        if level[0] == Vec3::ZERO && level == [Vec3::ZERO; 6] {
            return *light;
        }
        let (sun, towards_sun) = (Vec3::from(light.sun), -Vec3::from(light.dir));
        let around = std::array::from_fn(|k| {
            let here = Vec3::from(light.around[k]);
            (here + self.added(here + sun * AXES[k].dot(towards_sun).max(0.0), level[k])).to_array()
        });
        crate::models::Light { around, ..*light }
    }

    /// The curve as `curve.wgsl` reads it.
    pub(super) fn constants(&self) -> CurveUniform {
        CurveUniform { light: self.light, level: self.level }
    }
}

/// A light of the engine's alive this frame: where, how far it reaches, its colour (its bytes),
/// and the least of its light it shows (`minlight`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicLight {
    pub origin: Vec3,
    pub radius: f32,
    pub color: Vec3,
    pub least: f32,
}

/// `curve.wgsl`'s `Curve`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct CurveUniform {
    light: [f32; PLACES],
    level: [f32; PLACES],
}

/// The size of `shading.wgsl`'s `DynamicLights`: the white, then two rows a light.
pub(super) const DYNAMIC_SIZE: u64 = (16 + MAX_DYNAMIC * 32) as u64;

/// The frame's `lights` as `shading.wgsl`'s `DynamicLights` has them, by `curve`; nothing
/// without any.
pub(super) fn dynamic_rows(lights: &[DynamicLight], curve: &LightCurve) -> Vec<[f32; 4]> {
    if lights.is_empty() {
        return Vec::new();
    }
    let lights = lights.iter().take(MAX_DYNAMIC).flat_map(|l| [l.origin.extend(l.radius).to_array(), (l.color * curve.step).extend(l.least).to_array()]);
    std::iter::once(curve.white.extend(0.0).to_array()).chain(lights).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A curve of the engine's shape: the level's light its power.
    fn curve() -> LightCurve {
        let shown: Vec<f32> = (0..1024).map(|i| (i as f32 / 1023.0).powf(2.4)).collect();
        LightCurve::new(&shown, grey(3.0), 0.0001)
    }

    fn grey(v: f32) -> Vec3 {
        Vec3::splat(v)
    }

    #[test]
    fn a_light_adds_to_a_lit_place_as_the_engine_sums_them() {
        let c = curve();
        let dark = c.added(Vec3::ZERO, grey(0.4));
        assert!((dark.x - 0.4f32.powf(2.4) * 3.0).abs() < 1e-2, "in the dark its own light: {dark}");
        let there = c.light(grey(0.5)) * c.white;
        let lit = c.added(there, grey(0.4));
        assert!((lit.x - (0.9f32.powf(2.4) - 0.5f32.powf(2.4)) * 3.0).abs() < 2e-2, "the levels summed, not their light: {lit}");
        assert_eq!(c.added(grey(3.0), grey(0.4)), Vec3::ZERO, "white is as bright as it gets");
        assert!(c.added(there, Vec3::X * 0.4).yz() == glam::Vec2::ZERO, "a red light adds red alone");
    }

    #[test]
    fn a_light_past_its_styles_normal_brightens_up_to_white() {
        let c = curve();
        let bright = c.light(grey(0.9)) * c.white;
        assert!((c.under(bright, 2.0).x - 3.0).abs() < 2e-2, "white and no more");
        let dim = c.light(grey(0.3)) * c.white;
        assert!((c.under(dim, 2.0).x / dim.x - 2f32.powf(2.4)).abs() < 5e-2, "a dim one all the way");
        assert_eq!(c.under(grey(5.0), 2.0), grey(5.0), "one brighter than white stays");
        assert!((c.under(bright, 0.5).x / bright.x - 0.5f32.powf(2.4)).abs() < 1e-2);
        assert!((c.under(bright, -1.0).x - 3.0).abs() < 2e-2, "under none, white");
    }

    #[test]
    fn a_model_is_lit_from_where_the_light_is_and_only_in_its_reach() {
        let c = curve();
        let dark = crate::models::Light::even([0.0; 3], [0.0; 3], [0.0, 0.0, -1.0]);
        let light = |x: f32, radius: f32| DynamicLight { origin: Vec3::new(x, 0.0, 0.0), radius, color: grey(25.0), least: 0.0 };
        let lit = c.lit(&dark, Vec3::ZERO, &[light(50.0, 200.0)]).around;
        assert!(lit[0][0] > lit[2][0] && lit[2][0] > lit[1][0] && lit[1][0] > 0.0, "towards it, aside, away: {lit:?}");
        let faint = c.lit(&dark, Vec3::ZERO, &[light(50.0, 52.0)]).around[0][0];
        assert!(faint > 0.0 && faint < lit[0][0] * 1e-3, "it fades to nothing at its edge: {faint}");
        assert_eq!(c.lit(&dark, Vec3::ZERO, &[light(50.0, 50.0)]), dark, "and gives none from there on");
        let inside = c.lit(&dark, Vec3::ZERO, &[light(0.0, 200.0)]).around;
        assert_eq!(inside[0], inside[1], "a light it stands in, from all round");
    }

    use glam::Vec3Swizzles;
}
