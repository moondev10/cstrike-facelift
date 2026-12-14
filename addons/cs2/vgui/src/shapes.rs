//! Anti-aliased rounded rectangles on a VGUI surface: a white quarter-disc (or quarter-ring)
//! coverage mask per radius, tinted by the draw colour, at the four corners (mirrored through
//! their texture coordinates) with plain rects between them.

use gs_vgui::{Color, Surface};

/// Subsamples per pixel side of the masks' coverage.
const SAMPLES: u32 = 4;

/// A rounded rectangle: `rect` (`x0 y0 x1 y1`, panel coordinates), corner `radius`, a fill and
/// a one-pixel outline (either clear for none).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Round {
    pub rect: [i32; 4],
    pub radius: i32,
    pub fill: Color,
    pub stroke: Color,
}

/// The coverage (`0..=255`) of a quarter disc of `radius` (centre at the mask's bottom-right
/// corner) over its `radius`² pixels, row-major as RGBA white; `ring` keeps only its outer
/// pixel-wide band.
pub fn corner_mask(radius: u32, ring: bool) -> Vec<u8> {
    let r = radius as f32;
    let inner = (r - 1.0).max(0.0);
    let mut out = Vec::with_capacity((radius * radius * 4) as usize);
    for y in 0..radius {
        for x in 0..radius {
            let mut hits = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let px = x as f32 + (sx as f32 + 0.5) / SAMPLES as f32 - r;
                    let py = y as f32 + (sy as f32 + 0.5) / SAMPLES as f32 - r;
                    let d = (px * px + py * py).sqrt();
                    if d <= r && (!ring || d >= inner) {
                        hits += 1;
                    }
                }
            }
            let a = (hits * 255 + SAMPLES * SAMPLES / 2) / (SAMPLES * SAMPLES);
            out.extend_from_slice(&[255, 255, 255, a as u8]);
        }
    }
    out
}

/// The corners' texture coordinates (`u0 v0 u1 v1`): top-left as the mask, the others mirrored.
const CORNER_UV: [[f32; 4]; 4] = [[0.0, 0.0, 1.0, 1.0], [1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 1.0, 0.0], [1.0, 1.0, 0.0, 0.0]];

/// The four corner squares of `rect` with side `r`: top-left, top-right, bottom-left,
/// bottom-right.
fn corners([x0, y0, x1, y1]: [i32; 4], r: i32) -> [[i32; 4]; 4] {
    [[x0, y0, x0 + r, y0 + r], [x1 - r, y0, x1, y0 + r], [x0, y1 - r, x0 + r, y1], [x1 - r, y1 - r, x1, y1]]
}

/// The corner radius that fits `rect`.
fn fit(rect: [i32; 4], radius: i32) -> i32 {
    let [x0, y0, x1, y1] = rect;
    radius.min((x1 - x0) / 2).min((y1 - y0) / 2).max(0)
}

/// Draws `shape`; without the surface's pixel textures, square corners.
pub fn draw(s: &mut dyn Surface, shape: &Round) {
    let [x0, y0, x1, y1] = shape.rect;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let r = fit(shape.rect, shape.radius);
    if shape.fill.a() > 0 {
        fill(s, shape.rect, r, shape.fill);
    }
    if shape.stroke.a() > 0 {
        stroke(s, shape.rect, r, shape.stroke);
    }
}

fn mask(s: &mut dyn Surface, r: i32, ring: bool) -> Option<gs_vgui::surface::Texture> {
    let side = u32::try_from(r).ok().filter(|&r| r > 0)?;
    let key = format!("cs2-vgui/{}{side}", if ring { "ring" } else { "disc" });
    s.rgba_texture(&key, side, side, &corner_mask(side, ring))
}

fn fill(s: &mut dyn Surface, rect: [i32; 4], r: i32, c: Color) {
    let [x0, y0, x1, y1] = rect;
    s.draw_set_color(c);
    let Some(tex) = mask(s, r, false) else {
        s.draw_filled_rect(x0, y0, x1, y1);
        return;
    };
    for ([a, b, c, d], uv) in corners(rect, r).into_iter().zip(CORNER_UV) {
        s.draw_textured_sub_rect(tex, a, b, c, d, uv);
    }
    s.draw_filled_rect(x0 + r, y0, x1 - r, y0 + r);
    s.draw_filled_rect(x0, y0 + r, x1, y1 - r);
    s.draw_filled_rect(x0 + r, y1 - r, x1 - r, y1);
}

fn stroke(s: &mut dyn Surface, rect: [i32; 4], r: i32, c: Color) {
    let [x0, y0, x1, y1] = rect;
    s.draw_set_color(c);
    let Some(tex) = mask(s, r, true) else {
        s.draw_outlined_rect(x0, y0, x1, y1);
        return;
    };
    for ([a, b, c, d], uv) in corners(rect, r).into_iter().zip(CORNER_UV) {
        s.draw_textured_sub_rect(tex, a, b, c, d, uv);
    }
    s.draw_filled_rect(x0 + r, y0, x1 - r, y0 + 1);
    s.draw_filled_rect(x0 + r, y1 - 1, x1 - r, y1);
    s.draw_filled_rect(x0, y0 + r, x0 + 1, y1 - r);
    s.draw_filled_rect(x1 - 1, y0 + r, x1, y1 - r);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(mask: &[u8], side: usize, x: usize, y: usize) -> u8 {
        mask[(y * side + x) * 4 + 3]
    }

    #[test]
    fn a_disc_corner_is_clear_outside_and_full_inside() {
        let m = corner_mask(4, false);
        assert_eq!(m.len(), 4 * 4 * 4);
        // The outer corner pixel lies outside the arc, the inner one inside.
        assert_eq!(alpha(&m, 4, 0, 0), 0);
        assert_eq!(alpha(&m, 4, 3, 3), 255);
        // Symmetric about the diagonal, partial on the arc.
        assert_eq!(alpha(&m, 4, 1, 2), alpha(&m, 4, 2, 1));
        assert!((1..255).contains(&alpha(&m, 4, 1, 1)));
    }

    #[test]
    fn a_ring_corner_keeps_only_the_arc() {
        let m = corner_mask(4, true);
        assert_eq!(alpha(&m, 4, 3, 3), 0);
        assert_eq!(alpha(&m, 4, 0, 0), 0);
        // The pixels along the edges continue the straight one-pixel lines.
        assert!(alpha(&m, 4, 0, 3) > 200);
        assert!(alpha(&m, 4, 3, 0) > 200);
    }

    #[test]
    fn the_radius_fits_the_rect() {
        assert_eq!(fit([0, 0, 40, 6], 4), 3);
        assert_eq!(fit([0, 0, 40, 20], 4), 4);
        assert_eq!(fit([0, 0, 1, 20], 4), 0);
    }
}
