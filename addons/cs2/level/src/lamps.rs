//! The map's lamps, as CS2 lights its world and models with its own lights: its light entities
//! (`light`, `light_spot`: where, their colour and brightness, a spot's aim and cone) and its
//! light-emitting textures' faces (`~` in the name: `~light3a`, `+0~fifties_lgt2`), those of a
//! texture near each other one lamp facing out of them, its colour the texture's own.

use gs_assets::map::MapAssets;
use gs_render::camera::NUM_LIGHTSTYLES;

/// A lamp: where; its light (linear RGB) up to `size` units away, falling off by the square of
/// the distance past it to none at `reach` (CS2's lights' falloff); a spot's direction and the
/// cosines of its cone's inner and outer edges (a lamp lighting all round: an outer cosine of
/// -1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lamp {
    pub pos: [f32; 3],
    pub color: [f32; 3],
    pub size: f32,
    pub reach: f32,
    pub dir: [f32; 3],
    pub cone: [f32; 2],
    /// Its light style (its entity's `style`, which the map's compiler gives each lamp that is
    /// switched): 0 it always shines.
    pub style: u8,
}

/// A light entity's brightness when its `_light` gives none, and a light texture's (the map's
/// `lights.rad` is not shipped) [INFERENCE].
const DEFAULT_BRIGHTNESS: f32 = 200.0;
const TEXTURE_BRIGHTNESS: f32 = 300.0;
/// The brightness whose light is 1 at the lamp's size [INFERENCE].
const UNIT_BRIGHTNESS: f32 = 200.0;
/// A light entity's size, and how far each unit of the root of its brightness reaches
/// [INFERENCE: 200 reaches ~340 units].
const ENTITY_SIZE: f32 = 24.0;
const REACH_PER_ROOT: f32 = 24.0;
/// Light texture faces this near (and of one texture) make one lamp.
const MERGE: f32 = 64.0;

/// A light entity's `style` (one under 0 is that style, as hlrad takes it).
fn style_key(v: Option<&str>) -> u8 {
    v.and_then(|v| v.trim().parse::<i32>().ok()).map_or(0, |s| (s.unsigned_abs() % NUM_LIGHTSTYLES as u32) as u8)
}

/// `"r g b"` or `"r g b brightness"` (`_light`): the colour (0–1) and the brightness.
fn light_key(v: &str) -> Option<([f32; 3], f32)> {
    let n: Vec<f32> = v.split_whitespace().filter_map(|s| s.parse().ok()).collect();
    match n[..] {
        [r, g, b, i] => Some(([r / 255.0, g / 255.0, b / 255.0], i)),
        [r, g, b] => Some(([r / 255.0, g / 255.0, b / 255.0], DEFAULT_BRIGHTNESS)),
        _ => None,
    }
}

fn vec3(v: &str) -> Option<[f32; 3]> {
    let n: Vec<f32> = v.split_whitespace().filter_map(|s| s.parse().ok()).collect();
    match n[..] {
        [x, y, z] => Some([x, y, z]),
        _ => None,
    }
}

fn normalized(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 0.0 { v.map(|c| c / l) } else { [0.0, 0.0, -1.0] }
}

/// A lamp of `color` (0–1) at `brightness`.
fn lamp(pos: [f32; 3], color: [f32; 3], brightness: f32, size: f32, dir: [f32; 3], cone: [f32; 2]) -> Lamp {
    let k = brightness / UNIT_BRIGHTNESS;
    let color = color.map(|c| (c * c) * k); // the colour taken to linear light (gamma 2)
    Lamp { pos, color, size, reach: brightness.max(1.0).sqrt() * REACH_PER_ROOT, dir, cone, style: 0 }
}

/// The map's lamps.
pub fn lamps(map: &MapAssets) -> Vec<Lamp> {
    let mut out = Vec::new();
    let by_name = |name: &str| map.entities.iter().find(|e| e.get("targetname") == Some(name)).and_then(|e| e.get("origin")).and_then(vec3);
    for e in &map.entities {
        let spot = match e.classname() {
            "light" => false,
            "light_spot" => true,
            _ => continue,
        };
        let (Some(pos), Some((color, brightness))) = (e.get("origin").and_then(vec3), e.get("_light").and_then(light_key)) else { continue };
        let (dir, cone) = if spot {
            let dir = match e.get("target").and_then(by_name) {
                Some(t) => normalized([t[0] - pos[0], t[1] - pos[1], t[2] - pos[2]]),
                None => {
                    // As qrad aims them: `pitch` (else `angles`' pitch) up from the horizon,
                    // `angle` (else `angles`' yaw) round it; -1 straight up, -2 down.
                    let angles = e.get("angles").and_then(vec3).unwrap_or([0.0; 3]);
                    let number = |key: &str| e.get(key).and_then(|v| v.trim().parse::<f32>().ok());
                    let yaw = number("angle").unwrap_or(angles[1]);
                    let pitch = number("pitch").filter(|&p| p != 0.0).unwrap_or(angles[0]).to_radians();
                    match yaw {
                        -1.0 => [0.0, 0.0, 1.0],
                        -2.0 => [0.0, 0.0, -1.0],
                        _ => [pitch.cos() * yaw.to_radians().cos(), pitch.cos() * yaw.to_radians().sin(), pitch.sin()],
                    }
                }
            };
            let inner = e.get("_cone").and_then(|c| c.trim().parse::<f32>().ok()).unwrap_or(30.0);
            let outer = e.get("_cone2").and_then(|c| c.trim().parse::<f32>().ok()).unwrap_or(45.0).max(inner);
            (dir, [inner.to_radians().cos(), outer.to_radians().cos()])
        } else {
            ([0.0, 0.0, -1.0], [-1.0, -2.0])
        };
        out.push(Lamp { style: style_key(e.get("style")), ..lamp(pos, color, brightness, ENTITY_SIZE, dir, cone) });
    }
    out.extend(texture_lamps(map));
    out
}

/// The lamps of the light textures' faces: each texture's faces gathered where they are near,
/// at their area's centre, facing out of them, as big as they are.
fn texture_lamps(map: &MapAssets) -> Vec<Lamp> {
    let bsp = &map.bsp;
    // (texture, area-weighted centre sum, normal sum, area)
    let mut groups: Vec<(usize, [f32; 3], [f32; 3], f32)> = Vec::new();
    for face in &bsp.faces {
        let Some(info) = bsp.texinfo.get(usize::from(face.texinfo)) else { continue };
        let tex = info.miptex as usize;
        let Some(Some(mip)) = bsp.textures.get(tex) else { continue };
        if !mip.name.contains('~') {
            continue;
        }
        let points: Vec<[f32; 3]> = (0..usize::from(face.num_edges))
            .filter_map(|i| {
                let se = *bsp.surfedges.get(face.first_edge as usize + i)?;
                let edge = bsp.edges.get(se.unsigned_abs() as usize)?;
                bsp.vertices.get(usize::from(if se >= 0 { edge[0] } else { edge[1] })).copied()
            })
            .collect();
        let Some(&first) = points.first() else { continue };
        // The polygon's area and centre, fanned from its first corner.
        let (mut area, mut centre) = (0.0, [0.0; 3]);
        for w in points.windows(2).skip(1) {
            let (a, b) = (sub(w[0], first), sub(w[1], first));
            let c = cross(a, b);
            let t = 0.5 * (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
            area += t;
            for k in 0..3 {
                centre[k] += t * (first[k] + w[0][k] + w[1][k]) / 3.0;
            }
        }
        let Some(plane) = bsp.planes.get(usize::from(face.plane)) else { continue };
        let normal = if face.side != 0 { plane.normal.map(|c| -c) } else { plane.normal };
        if area <= 0.0 {
            continue;
        }
        let at = centre.map(|c| c / area);
        match groups.iter_mut().find(|g| g.0 == tex && dist(g.1.map(|c| c / g.3), at) < MERGE) {
            Some(g) => {
                for k in 0..3 {
                    g.1[k] += centre[k];
                    g.2[k] += normal[k] * area;
                }
                g.3 += area;
            }
            None => groups.push((tex, centre, normal.map(|c| c * area), area)),
        }
    }
    groups
        .into_iter()
        .map(|(tex, centre, normal, area)| {
            let color = map.textures.get(tex).and_then(Option::as_ref).and_then(average).unwrap_or([1.0; 3]);
            let dir = normalized(normal);
            let pos = centre.map(|c| c / area);
            // Out of the face a little, lighting the half space it faces.
            let pos = [pos[0] + dir[0] * 2.0, pos[1] + dir[1] * 2.0, pos[2] + dir[2] * 2.0];
            lamp(pos, color, TEXTURE_BRIGHTNESS, area.sqrt().max(8.0) * 0.5, dir, [0.5, 0.0])
        })
        .collect()
}

/// A texture's average colour, its brightest channel at 1.
fn average(mip: &gs_formats::miptex::MipTex) -> Option<[f32; 3]> {
    let data = mip.data.as_ref()?;
    let pixels = data.mips.first()?;
    let mut sum = [0.0f64; 3];
    for &i in pixels {
        let c = data.palette.get(usize::from(i))?;
        for k in 0..3 {
            sum[k] += f64::from(c[k]);
        }
    }
    let peak = sum.iter().copied().fold(0.0, f64::max);
    (peak > 0.0).then(|| sum.map(|c| (c / peak) as f32))
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = sub(a, b);
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_keys_give_colour_and_brightness() {
        assert_eq!(light_key("255 128 0 300"), Some(([1.0, 128.0 / 255.0, 0.0], 300.0)));
        assert_eq!(light_key("255 255 255"), Some(([1.0; 3], DEFAULT_BRIGHTNESS)), "no brightness: the default");
        assert_eq!(light_key("bright"), None);
    }

    #[test]
    fn a_brighter_lamp_reaches_further() {
        let (dim, bright) = (lamp([0.0; 3], [1.0; 3], 100.0, 24.0, [0.0, 0.0, -1.0], [1.0, -1.0]), lamp([0.0; 3], [1.0; 3], 400.0, 24.0, [0.0, 0.0, -1.0], [1.0, -1.0]));
        assert!(bright.reach > dim.reach && bright.color[0] > dim.color[0]);
        assert_eq!(lamp([0.0; 3], [1.0; 3], UNIT_BRIGHTNESS, 24.0, [0.0, 0.0, -1.0], [1.0, -1.0]).color, [1.0; 3], "the unit brightness: light 1 at its size");
    }
}
