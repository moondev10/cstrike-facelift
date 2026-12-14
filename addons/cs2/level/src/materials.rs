//! What a world texture's surface is: the relief its brightness suggests (a tangent-space
//! normal), a roughness and a metalness by what its name says it is.

/// The roughness and metalness of the textures whose names hold one of the words, first match
/// wins; others are [`DEFAULT`].
const KINDS: &[(&[&str], f32, f32)] = &[
    (&["glass", "window", "mirror"], 0.1, 0.0),
    (&["metal", "steel", "iron", "pipe", "grate", "vent", "duct", "rail", "chrome", "alum"], 0.4, 0.6),
    (&["tile", "marble", "granite"], 0.32, 0.0),
    (&["wood", "crate", "box", "plank"], 0.65, 0.0),
    (&["sand", "dirt", "dust", "rock", "stone", "brick", "plaster", "concrete", "cmnt", "cement", "wall", "grass", "ground"], 0.9, 0.0),
];
const DEFAULT: (f32, f32) = (0.75, 0.0);

/// A texture's roughness and metalness by its name.
fn kind(name: &str) -> (f32, f32) {
    let name = name.to_ascii_lowercase();
    KINDS.iter().find(|(words, ..)| words.iter().any(|w| name.contains(w))).map_or(DEFAULT, |&(_, r, m)| (r, m))
}

/// The surface of a `width` × `height` texture named `name` with colours `rgba`: per texel the
/// normal of the relief its brightness makes (`relief` its steepness, the texture tiles), the
/// roughness (rougher in its darker texels) and the metalness.
pub(crate) fn surface(name: &str, width: u32, height: u32, rgba: &[u8], relief: f32) -> Vec<u8> {
    let (rough, metal) = kind(name);
    let (w, h) = (width as i64, height as i64);
    let luma: Vec<f32> = rgba.chunks_exact(4).map(|p| (0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])) / 255.0).collect();
    let at = |x: i64, y: i64| luma.get((y.rem_euclid(h) * w + x.rem_euclid(w)) as usize).copied().unwrap_or(0.0);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut out = Vec::with_capacity(rgba.len());
    for y in 0..h {
        for x in 0..w {
            // Sobel: the brightness' slope along the texture's axes, per texel.
            let dx = (at(x + 1, y - 1) + 2.0 * at(x + 1, y) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2.0 * at(x - 1, y) - at(x - 1, y + 1)) / 8.0;
            let dy = (at(x - 1, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2.0 * at(x, y - 1) - at(x + 1, y - 1)) / 8.0;
            let (nx, ny) = (-dx * relief, -dy * relief);
            let len = (nx * nx + ny * ny + 1.0).sqrt();
            let r = rough + (0.5 - at(x, y)) * 0.25;
            out.extend_from_slice(&[byte(nx / len * 0.5 + 0.5), byte(ny / len * 0.5 + 0.5), byte(r), byte(metal)]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_texture_has_no_relief_and_a_step_tilts_away_from_the_bright_side() {
        let flat = surface("plain", 4, 4, &[100; 64], 2.0);
        assert!(flat.chunks_exact(4).all(|p| p[0] == 128 && p[1] == 128));
        // Dark left half, bright right half: going right climbs, so the normal leans left (−x).
        let step: Vec<u8> = (0..16).flat_map(|i| if i % 4 < 2 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let n = surface("plain", 4, 4, &step, 2.0);
        assert!(n[4] < 128, "at x = 1 the slope goes up to the right: {}", n[4]);
        assert!(n[0] > 128, "at x = 0 (wrapping to the bright x = 3) it goes down: {}", n[0]);
    }

    #[test]
    fn the_name_says_the_material() {
        assert_eq!(kind("DUSTWALL01"), (0.9, 0.0));
        assert_eq!(kind("+0metalpipe"), (0.4, 0.6));
        assert_eq!(kind("GLASS_BRIGHT"), (0.1, 0.0));
        assert_eq!(kind("c1a0_lab"), DEFAULT);
    }
}
