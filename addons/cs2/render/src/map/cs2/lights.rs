//! CS2's lights drawn per pixel (`light_barn`, `light_omni2`, `light_rect` with `directlight` 2
//! or 3, the others baked) as its client builds their descriptions and its scene system their
//! shader constants (`C_BarnLight`, `C_OmniLight` and `C_RectLight` in client.dll, the light
//! binner in scenesystem.dll).

use cs2_assets::kv3::Value;
use glam::{Mat4, Vec2, Vec3};

use super::super::Light;
use super::super::scene::Scene;
use super::{number, rotation, srgb_to_linear, vec3_of};

/// How far off a light its colour is the light it gives.
const REFERENCE: f32 = 100.0;
/// The largest window extent short of 1 (`0x3F7FFFFE`).
const UNDER_ONE: f32 = 0.999_999_9;

/// Each light with its entity's name and `brightness`.
pub(super) fn lights(scene: &Scene) -> Vec<(String, f32, Light)> {
    scene
        .entities
        .iter()
        .filter_map(|e| {
            let name = e.str("targetname").map_or("", |n| n.strip_prefix("[PR#]").unwrap_or(n)).to_owned();
            Some((name, number(e, "brightness").unwrap_or(0.0), light(e)?))
        })
        .collect()
}

fn light(e: &Value) -> Option<Light> {
    let class = e.str("classname")?;
    if !matches!(class, "light_barn" | "light_omni2" | "light_rect") || e.get("enabled").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    if !matches!(number(e, "directlight").map(|d| d as i32), Some(2 | 3)) {
        return None;
    }
    let n = |key: &str, default: f32| number(e, key).unwrap_or(default);
    let origin = vec3_of(e, "origin")?;
    let turn = rotation(vec3_of(e, "angles").unwrap_or(Vec3::ZERO));
    let to_world = Mat4::from_translation(origin) * Mat4::from_mat3(turn);
    let color = color(e) * n("brightness", 0.0).exp2() * n("brightnessscale", 1.0);
    let light = Light {
        to_light: Mat4::IDENTITY,
        origin,
        bounds: bounds(e),
        position: origin,
        start2: 1.0,
        distance_fade: [1.0, 0.0],
        skirts: [0.0, 0.0],
        color,
        axis: turn * Vec3::X,
        line: 0.0,
        line_axis: turn * Vec3::Y,
        angle_fade: [1.0, 0.0],
        window: [UNDER_ONE, UNDER_ONE, 0.0],
        min_roughness: n("minroughness", 0.0),
        shadow_channel: number(e, "bakedshadowindex").filter(|c| *c >= 0.0).map(|c| c as u32),
        extent: [origin, origin],
        fade_sizes: [n("fade_size_start", 0.05), n("fade_size_end", 0.025)],
        shadow_fade_sizes: [n("shadowfade_size_start", 0.1), n("shadowfade_size_end", 0.05)],
        casts_shadows: number(e, "castshadows").map_or(1, |c| c as i32) == 1,
        shadow_map_size: number(e, "shadowmapsize").filter(|s| *s > 0.0),
    };
    // Missing keys default as the entities' definitions (core/lights2.fgd) have them.
    let range = n("range", 256.0).max(1e-3);
    let mut light = match class {
        "light_barn" => barn(e, light, range, to_world),
        "light_rect" => spot(light, range, n("skirt", 0.1), [90.0, 0.0], 0.0, to_world),
        _ => {
            let outer = n("outer_angle", 180.0).clamp(1.0, 180.0);
            let inner = n("inner_angle", 180.0).clamp(0.0, outer);
            // A tube's luminaire lights from the line along its own Y.
            let line = if matches!(n("shape", 3.0) as i32, 1 | 2) { vec3_of(e, "size_params").map_or(24.0, |s| s.y) } else { 0.0 };
            spot(light, range, n("skirt", 0.1), [outer, inner], line, to_world)
        }
    };
    light.extent = precomputed_box(e).unwrap_or_else(|| super::super::box_of_light(light.to_light));
    Some(light)
}

/// The world box its compile measured (`precomputedbounds…`).
fn precomputed_box(e: &Value) -> Option<[Vec3; 2]> {
    if number(e, "precomputedfieldsvalid").map(|v| v as i32) != Some(1) {
        return None;
    }
    Some([vec3_of(e, "precomputedboundsmins")?, vec3_of(e, "precomputedboundsmaxs")?])
}

/// Its colour (linear; `colormode` 1: of its colour temperature) as `C_BarnLight` gives it.
fn color(e: &Value) -> Vec3 {
    let srgb = if number(e, "colormode").map(|m| m as i32) == Some(1) {
        temperature(number(e, "colortemperature").unwrap_or(6600.0))
    } else {
        vec3_of(e, "color").unwrap_or(Vec3::splat(255.0)) / 255.0
    };
    Vec3::new(srgb_to_linear(srgb.x), srgb_to_linear(srgb.y), srgb_to_linear(srgb.z))
}

/// A colour temperature (kelvins) as sRGB (Tanner Helland's fit, as CS2 has it).
fn temperature(kelvins: f32) -> Vec3 {
    let t = kelvins / 100.0;
    let red = if t > 66.0 { 329.698_73 * (t - 60.0).powf(-0.133_204_76) } else { 255.0 };
    let green = if t > 66.0 { 288.122_16 * (t - 60.0).powf(-0.075_514_846) } else { 99.470_8 * t.ln() - 161.119_57 };
    let blue = if t < 66.0 { 138.517_73 * (t - 10.0).ln() - 305.044_8 } else { 255.0 };
    Vec3::new(red, green, blue).clamp(Vec3::ZERO, Vec3::splat(255.0)) / 255.0
}

/// World → its precomputed oriented box (`precomputedobb…`, half extents) as the unit box, a
/// hair larger.
fn bounds(e: &Value) -> Option<Mat4> {
    if number(e, "precomputedfieldsvalid").map(|v| v as i32) != Some(1) {
        return None;
    }
    let origin = vec3_of(e, "precomputedobborigin")?;
    let turn = rotation(vec3_of(e, "precomputedobbangles").unwrap_or(Vec3::ZERO));
    let extent = vec3_of(e, "precomputedobbextent")?.max(Vec3::splat(1e-3));
    Some(Mat4::from_scale(Vec3::splat(0.999) / extent) * (Mat4::from_translation(origin) * Mat4::from_mat3(turn)).inverse())
}

/// A matrix from its rows.
fn rows(r: [[f32; 4]; 4]) -> Mat4 {
    Mat4::from_cols_array_2d(&r).transpose()
}

/// A barn light: a window `size_params` x, y (half extents) across, shining from an apex 1 /
/// `size_params` z behind it (parallel at 0), sheared by `shear`, out to `range`; its colour the
/// light 100 units past the apex's distance.
fn barn(e: &Value, mut light: Light, range: f32, to_world: Mat4) -> Light {
    let n = |key: &str, default: f32| number(e, key).unwrap_or(default);
    let size = vec3_of(e, "size_params").unwrap_or(Vec3::new(16.0, 16.0, 0.0625));
    let shear = e.floats("shear");
    let shear = Vec2::new(shear.first().copied().unwrap_or(0.0), shear.get(1).copied().unwrap_or(0.0));
    let apex = size.z;
    // Its space (x along it, y left, z up) as the box's (−y, z, x), sheared, the window scaled to
    // ±1, and the depth projected from the apex: `range` deep at 1.
    let k = (1.0 / range).max(apex.abs() * f32::EPSILON);
    let basis = rows([[0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]]);
    let sheared = rows([[1.0, 0.0, k * shear.x, 0.0], [0.0, 1.0, -k * shear.y, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]);
    let projected = rows([[1.0 / size.x, 0.0, 0.0, 0.0], [0.0, 1.0 / size.y, 0.0, 0.0], [0.0, 0.0, apex + k, 0.0], [0.0, 0.0, apex, 1.0]]);
    light.to_light = projected * sheared * basis * to_world.inverse();
    let lean = Vec3::new(1.0, shear.x / range, shear.y / range);
    if apex > 0.0 {
        let local = -lean / apex;
        light.position = to_world.transform_point3(local);
        light.start2 = local.length_squared();
        let start = light.start2.sqrt();
        light.color *= ((start + REFERENCE) / start).powi(2);
    } else {
        light.position = to_world.transform_vector3(-lean.normalize());
        light.start2 = 0.0;
    }
    light.window = [
        (1.0 - n("soft_x", 0.25)).clamp(0.0, UNDER_ONE),
        (1.0 - n("soft_y", 0.25)).clamp(0.0, UNDER_ONE),
        match n("shape", 1.0) {
            s if s > 0.0 => s.clamp(0.0, 1.0) * 0.875 + 0.125,
            _ => 0.0,
        },
    ];
    // The skirts as fractions of the range, in the box's projected depth.
    let depth = |d: f32| d * (1.0 / range + apex) / (d * apex + 1.0);
    let near = depth(n("skirt_near", 0.05).clamp(0.0, 1.0) * range).clamp(0.0, 1.0);
    let far = (1.0 - depth((1.0 - n("skirt", 0.1)).clamp(0.0, 1.0) * range)).clamp(0.0, 1.0);
    light.skirts = [if near > 0.0 { 1.0 / near } else { 0.0 }, if far > 0.0 { 1.0 / far } else { 0.0 }];
    light
}

/// An omni light (`light_omni2`, cones `[outer, inner]` degrees) or a rect light (a
/// hemisphere): from its origin, `range` far with its last `skirt` faded, its colour the light
/// 100 units off.
fn spot(mut light: Light, range: f32, skirt: f32, [outer, inner]: [f32; 2], line: f32, to_world: Mat4) -> Light {
    light.color *= REFERENCE * REFERENCE;
    let start = (1.0 - skirt) * range;
    let end = range.max(next_up(start));
    light.distance_fade = [end / (end - start), 1.0 / (start - end)];
    if inner < 180.0 {
        let cos_inner = if inner > 0.0 { inner.to_radians().cos() } else { 1.0 };
        let cos_outer = if outer < 180.0 { outer.to_radians().cos() } else { -1.0 };
        let cos_outer = cos_outer.min(next_down(cos_inner));
        light.angle_fade = [cos_outer / (cos_outer - cos_inner), 1.0 / (cos_outer - cos_inner)];
    }
    light.line = line;
    // Its box: the cube about its reach (its falloffs end it).
    light.to_light = Mat4::from_translation(Vec3::new(0.0, 0.0, 0.5)) * Mat4::from_scale(Vec3::new(1.0, 1.0, 0.5) / range) * to_world.inverse();
    light
}

fn next_up(x: f32) -> f32 {
    if x.is_nan() || x == f32::INFINITY {
        return x;
    }
    if x == 0.0 {
        return f32::from_bits(1);
    }
    f32::from_bits(if x > 0.0 { x.to_bits() + 1 } else { x.to_bits() - 1 })
}

fn next_down(x: f32) -> f32 {
    -next_up(-x)
}
