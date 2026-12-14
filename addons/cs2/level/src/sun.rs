//! The map's sun: where `light_environment` puts it, and how much of the lightmaps' light is
//! its (what tells its brightness against CS2's).

use glam::Vec3;
use gs_assets::MapAssets;
use gs_formats::entities::Entity;
use gs_render::lightmap::{Lightmaps, face_is_lit};

/// The sun's colour's scale (the brightest channel this).
const SUN_STRENGTH: f32 = 2.5;
/// The gamma the lightmaps are decoded with.
const GAMMA: f32 = 2.2;
/// The fewest sunlit and shaded samples that tell the sun's share of the lightmaps.
const MIN_SAMPLES: usize = 8;

/// The map's sun.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sun {
    /// Towards it.
    pub(crate) towards: Vec3,
    /// Its light in its highlights.
    pub(crate) color: Vec3,
    /// What it adds to the lightmaps (decoded) of a surface facing it, `None` when the map does
    /// not tell.
    pub(crate) in_lightmaps: Option<Vec3>,
}

/// `light_environment`'s sun as the map compiler reads it (hlrad's `ParseLightEntities`): its
/// yaw from `angle` (−1 straight up, −2 straight down) or else `angles`' second, its pitch
/// from `pitch` or else `angles`' first, the way its light goes; its colour from `_light`.
pub(crate) fn place(entities: &[Entity]) -> Option<(Vec3, Vec3)> {
    let e = entities.iter().find(|e| e.classname() == "light_environment")?;
    let number = |key: &str| e.get(key).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| *v != 0.0);
    let numbers = |key: &str| e.get(key).map(|v| v.split_whitespace().filter_map(|t| t.parse::<f32>().ok()).collect::<Vec<_>>()).unwrap_or_default();
    let angles = numbers("angles");
    let yaw = number("angle").or_else(|| angles.get(1).copied()).unwrap_or(0.0);
    let pitch = number("pitch").or_else(|| angles.first().copied()).unwrap_or(0.0).to_radians();
    let goes = match yaw {
        -1.0 => Vec3::Z,
        -2.0 => -Vec3::Z,
        y => Vec3::new(y.to_radians().cos() * pitch.cos(), y.to_radians().sin() * pitch.cos(), pitch.sin()),
    };
    let light = numbers("_light");
    let rgb = Vec3::new(light.first().copied().unwrap_or(255.0), light.get(1).copied().unwrap_or(255.0), light.get(2).copied().unwrap_or(255.0));
    let top = rgb.max_element();
    (top > 0.0 && goes != Vec3::ZERO).then(|| (-goes.normalize(), rgb / top * SUN_STRENGTH))
}

/// The map's sun, its share of `lightmaps` (the map's, as the engine builds them) measured
/// ([`in_lightmaps`]).
pub(crate) fn sun(map: &MapAssets, lightmaps: &Lightmaps) -> Option<Sun> {
    let (towards, color) = place(&map.entities)?;
    Some(Sun { towards, color, in_lightmaps: in_lightmaps(map, lightmaps, towards) })
}

/// What the sun adds to the lightmaps of a surface facing it (decoded as the shader decodes
/// them): the floors under the open sky, those it reaches against those in shade, their light
/// apart over how squarely it reaches them. A segment from a point reaches the sky when the
/// first face it crosses is sky (as the map compiler's sun does).
fn in_lightmaps(map: &MapAssets, lightmaps: &Lightmaps, towards: Vec3) -> Option<Vec3> {
    let bsp = &map.bsp;
    let world = gs_world::World::from_bsp(bsp);
    let head = bsp.models.first()?.head_nodes[0];
    let model = bsp.models.first()?;
    let sky = |from: Vec3, dir: Vec3| world.surface_at(head, from.to_array(), (from + dir * 16384.0).to_array()).is_some_and(|f| world.face_is_sky(f));
    let (mut lit, mut lit_facing, mut lit_n, mut shade, mut shade_n) = (Vec3::ZERO, 0.0f32, 0usize, Vec3::ZERO, 0usize);
    let first = usize::try_from(model.first_face).ok()?;
    for fi in first..first + usize::try_from(model.num_faces).ok()? {
        let Some(face) = bsp.faces.get(fi) else { continue };
        let (Some(plane), Some(tex)) = (bsp.planes.get(usize::from(face.plane)), bsp.texinfo.get(usize::from(face.texinfo))) else { continue };
        if !face_is_lit(bsp, face) {
            continue;
        }
        let n = Vec3::from(plane.normal) * if face.side != 0 { -1.0 } else { 1.0 };
        if n.z < 0.7 {
            continue;
        }
        let corners: Vec<Vec3> = bsp.face_vertices(face).map(Vec3::from).collect();
        // A point inside each triangle of the fan, and the polygon's middle.
        let middle = corners.iter().copied().sum::<Vec3>() / corners.len().max(1) as f32;
        let points = (1..corners.len().saturating_sub(1)).map(|k| (corners[0] + corners[k] + corners[k + 1]) / 3.0).chain(std::iter::once(middle));
        for p in points {
            let from = p + n * 2.0;
            if !sky(from, Vec3::Z) {
                continue;
            }
            let st = [p.dot(Vec3::new(tex.vecs[0][0], tex.vecs[0][1], tex.vecs[0][2])) + tex.vecs[0][3], p.dot(Vec3::new(tex.vecs[1][0], tex.vecs[1][1], tex.vecs[1][2])) + tex.vecs[1][3]];
            let Some([u, v]) = lightmaps.coords(fi, st) else { continue };
            let (x, y) = ((u * lightmaps.width as f32) as u32, (v * lightmaps.height as f32) as u32);
            let at = ((y * lightmaps.width + x) * 4) as usize;
            let Some(texel) = lightmaps.pixels.get(at..at + 3) else { continue };
            let light = Vec3::new(f32::from(texel[0]), f32::from(texel[1]), f32::from(texel[2])) / 255.0;
            let light = light.powf(GAMMA);
            let facing = n.dot(towards);
            if facing > 0.1 && sky(from, towards) {
                lit += light;
                lit_facing += facing;
                lit_n += 1;
            } else {
                shade += light;
                shade_n += 1;
            }
        }
    }
    if lit_n < MIN_SAMPLES || shade_n < MIN_SAMPLES {
        return None;
    }
    let share = (lit / lit_n as f32 - shade / shade_n as f32) / (lit_facing / lit_n as f32);
    log::info!("CS2 scene: the sun adds {share} to the lightmaps ({lit_n} sunlit, {shade_n} shaded samples)");
    (share.min_element() > 0.0).then_some(share)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sun_shines_down_its_pitch_from_its_yaw() {
        let at = |pairs: &[(&str, &str)]| place(&[Entity { pairs: pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }]).map(|(towards, _)| towards);
        let towards = at(&[("classname", "light_environment"), ("angles", "0 90 0"), ("pitch", "-45"), ("_light", "255 255 128 200")]).unwrap_or_default();
        // The light goes along +y and down at 45°: the sun is towards −y and up.
        assert!((towards - Vec3::new(0.0, -1.0, 1.0).normalize()).length() < 1e-5, "{towards}");
        let straight_down = at(&[("classname", "light_environment"), ("angle", "-2")]).unwrap_or_default();
        assert!((straight_down - Vec3::Z).length() < 1e-6, "{straight_down}");
        assert!(at(&[("classname", "light")]).is_none());
    }
}
