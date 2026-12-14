//! What the CPU still rasterizes, as Panorama's text and SVGs are rasterized (Pango, cairo)
//! before the GPU draws them: vector images (their fills, strokes, gradients and clip paths),
//! images at a size, and the gaussian blur of a shadow's coverage.

use tiny_skia::{FillRule, FilterQuality, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, SpreadMode, Stroke, Transform};

use crate::images::Image;
use crate::style::Color;
use crate::svg::Ink;
use crate::tree::Rect;

/// A rectangle with corners of radius `r` (none when 0).
pub(crate) fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    if r <= 0.0 {
        return tiny_skia::Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect);
    }
    // Quarter circles as cubics.
    let k = r * 0.552_284_8;
    let mut b = PathBuilder::new();
    b.move_to(x + r, y);
    b.line_to(x + w - r, y);
    b.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    b.line_to(x + w, y + h - r);
    b.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    b.line_to(x + r, y + h);
    b.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    b.line_to(x, y + r);
    b.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    b.close();
    b.finish()
}

fn skia_color(c: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba(c.0[0].clamp(0.0, 1.0), c.0[1].clamp(0.0, 1.0), c.0[2].clamp(0.0, 1.0), c.0[3].clamp(0.0, 1.0)).unwrap_or(tiny_skia::Color::TRANSPARENT)
}

fn solid(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(skia_color(c));
    p.anti_alias = true;
    p
}

/// `stops` for tiny-skia, which mixes colours unpremultiplied: a transparent stop takes its
/// neighbours' colour (two stops where they differ), so it fades them out the way CSS and
/// Panorama mix (premultiplied) instead of tinting towards its own colour.
fn gradient_stops(stops: &[(f32, Color)]) -> Vec<GradientStop> {
    let mut out = Vec::with_capacity(stops.len() + 2);
    for (i, (t, c)) in stops.iter().enumerate() {
        if c.0[3] > 0.0 {
            out.push(GradientStop::new(*t, skia_color(*c)));
            continue;
        }
        let clear = |n: &Color| GradientStop::new(*t, skia_color(Color([n.0[0], n.0[1], n.0[2], 0.0])));
        let before = i.checked_sub(1).and_then(|k| stops.get(k)).map(|(_, n)| n);
        let after = stops.get(i + 1).map(|(_, n)| n);
        match (before, after) {
            (Some(b), Some(a)) if b != a => out.extend([clear(b), clear(a)]),
            (Some(n), _) | (None, Some(n)) => out.push(clear(n)),
            (None, None) => out.push(GradientStop::new(*t, skia_color(*c))),
        }
    }
    out
}

/// The paint of an SVG `ink` over `path` (whose bounds bounding-box gradients span).
fn ink_paint(ink: &Ink, path: &Path) -> Option<Paint<'static>> {
    let b = path.bounds();
    let at = |(x, y): (f32, f32), bbox: bool| if bbox { Point::from_xy(b.x() + x * b.width(), b.y() + y * b.height()) } else { Point::from_xy(x, y) };
    let stops = gradient_stops;
    let shader = match ink {
        Ink::Color(c) => return Some(solid(*c)),
        Ink::Linear { stops: s, .. } | Ink::Radial { stops: s, .. } if s.len() == 1 => return Some(solid(s[0].1)),
        Ink::Linear { from, to, stops: s, bbox, transform } => LinearGradient::new(at(*from, *bbox), at(*to, *bbox), stops(s), SpreadMode::Pad, *transform)?,
        Ink::Radial { center, radius, stops: s, bbox, transform } => {
            let c = at(*center, *bbox);
            let r = if *bbox { radius * b.width().max(b.height()) } else { *radius };
            RadialGradient::new(c, c, r.max(0.001), stops(s), SpreadMode::Pad, *transform)?
        }
    };
    Some(Paint { shader, anti_alias: true, ..Paint::default() })
}

/// `image` drawn whole into a new `width`×`height` pixmap, scaled to fit and centred (its aspect
/// kept): an icon for another surface.
pub fn rasterize(image: &Image, width: u32, height: u32) -> Option<Pixmap> {
    let mut canvas = Pixmap::new(width, height)?;
    let (nw, nh) = image.natural();
    if nw <= 0.0 || nh <= 0.0 {
        return None;
    }
    let k = (width as f32 / nw).min(height as f32 / nh);
    let (w, h) = (nw * k, nh * k);
    let dest = Rect { x: (width as f32 - w) / 2.0, y: (height as f32 - h) / 2.0, w, h };
    draw_image(&mut canvas, image, dest, Transform::identity(), 1.0);
    Some(canvas)
}

/// `image` into `dest` (in the units `local` maps) at `opacity`.
pub(crate) fn draw_image(canvas: &mut Pixmap, image: &Image, dest: Rect, local: Transform, opacity: f32) {
    match image {
        Image::Vector(svg) => {
            let [vx, vy, vw, vh] = svg.view;
            if vw <= 0.0 || vh <= 0.0 {
                return;
            }
            let t = local.pre_translate(dest.x, dest.y).pre_scale(dest.w / vw, dest.h / vh).pre_translate(-vx, -vy);
            for shape in &svg.shapes {
                let st = t.pre_concat(shape.transform);
                // A clip path cuts the shape in its own units.
                let mask = shape.clip.as_ref().and_then(|clip| {
                    let mut mask = Mask::new(canvas.width(), canvas.height())?;
                    mask.fill_path(clip, FillRule::Winding, true, st);
                    Some(mask)
                });
                // A line has nothing to fill (tiny-skia would warn).
                let flat = shape.path.bounds().width() <= 0.0 || shape.path.bounds().height() <= 0.0;
                if let Some((ink, rule)) = shape.fill.as_ref().filter(|_| !flat)
                    && let Some(paint) = ink_paint(&ink.faded(opacity), &shape.path)
                {
                    canvas.fill_path(&shape.path, &paint, *rule, st, mask.as_ref());
                }
                if let Some((ink, width)) = &shape.stroke
                    && let Some(paint) = ink_paint(&ink.faded(opacity), &shape.path)
                {
                    canvas.stroke_path(&shape.path, &paint, &Stroke { width: *width, ..Stroke::default() }, st, mask.as_ref());
                }
            }
        }
        Image::Raster(pixmap) => {
            let (pw, ph) = (pixmap.width() as f32, pixmap.height() as f32);
            let t = local.pre_translate(dest.x, dest.y).pre_scale(dest.w / pw, dest.h / ph);
            let paint = PixmapPaint { quality: FilterQuality::Bilinear, opacity, ..PixmapPaint::default() };
            canvas.draw_pixmap(0, 0, Pixmap::as_ref(pixmap), &paint, t, None);
        }
    }
}

pub(crate) fn premultiplied(c: Color) -> [f32; 4] {
    let a = c.0[3].clamp(0.0, 1.0);
    [c.0[0] * a, c.0[1] * a, c.0[2] * a, a]
}


/// Three box blurs approximating a gaussian of deviation `sigma` over one channel.
pub(crate) fn blur_channel(values: &mut [u8], w: usize, h: usize, sigma: f32) {
    if sigma < 0.5 || w == 0 || h == 0 {
        return;
    }
    // Three boxes of width 2r+1 give a variance of (w² - 1) / 4.
    let r = ((((4.0 * sigma * sigma + 1.0).sqrt() - 1.0) / 2.0).round() as usize).max(1);
    let mut line = Vec::new();
    for _ in 0..3 {
        for y in 0..h {
            line.clear();
            line.extend((0..w).map(|x| values[y * w + x]));
            box_line(&line, r, |x, v| values[y * w + x] = v);
        }
        for x in 0..w {
            line.clear();
            line.extend((0..h).map(|y| values[y * w + x]));
            box_line(&line, r, |y, v| values[y * w + x] = v);
        }
    }
}

/// `line` averaged over a window of `2r + 1` (zero outside), each result handed to `out`.
fn box_line(line: &[u8], r: usize, mut out: impl FnMut(usize, u8)) {
    let n = line.len();
    let width = (2 * r + 1) as u32;
    let mut sum: u32 = line.iter().take(r + 1).map(|&v| u32::from(v)).sum();
    for i in 0..n {
        out(i, ((sum + width / 2) / width) as u8);
        if i + r + 1 < n {
            sum += u32::from(line[i + r + 1]);
        }
        if i >= r {
            sum -= u32::from(line[i - r]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vector_shape_is_cut_to_its_clip_path() {
        // A white square cut to a diamond (a `use` of a polygon defined by id): its corners are
        // left empty, its middle drawn.
        let svg = crate::svg::parse(
            r##"<svg width="20" height="20" viewBox="0 0 20 20"><defs><polygon id="d" points="10,0 20,10 10,20 0,10"/></defs>
               <clipPath id="c"><use xlink:href="#d" overflow="visible"/></clipPath>
               <rect clip-path="url(#c)" fill="#FFFFFF" width="20" height="20"/></svg>"##,
        )
        .expect("svg");
        let mut canvas = Pixmap::new(20, 20).expect("pixmap");
        draw_image(&mut canvas, &Image::Vector(std::sync::Arc::new(svg)), Rect { x: 0.0, y: 0.0, w: 20.0, h: 20.0 }, Transform::identity(), 1.0);
        let alpha = |x: u32, y: u32| canvas.pixel(x, y).map_or(0, |p| p.alpha());
        assert_eq!(alpha(10, 10), 255, "the middle is drawn");
        assert_eq!(alpha(1, 1), 0, "a corner is cut away");
    }

    #[test]
    fn a_rasterized_image_fits_its_box_centred() {
        // A 20×10 white bar into 16×16: 16×8 across the middle, the rows above and below clear.
        let svg = crate::svg::parse(r##"<svg width="20" height="10" viewBox="0 0 20 10"><rect fill="#FFFFFF" width="20" height="10"/></svg>"##).expect("svg");
        let p = rasterize(&Image::Vector(std::sync::Arc::new(svg)), 16, 16).expect("pixmap");
        let alpha = |x: u32, y: u32| p.pixel(x, y).map_or(0, |p| p.alpha());
        assert_eq!((p.width(), p.height()), (16, 16));
        assert_eq!(alpha(0, 4), 255);
        assert_eq!(alpha(15, 11), 255);
        assert_eq!(alpha(8, 3), 0);
        assert_eq!(alpha(8, 12), 0);
    }

    #[test]
    fn box_blur_spreads_and_keeps_the_total() {
        let (w, h) = (31usize, 31usize);
        let mut v = vec![0u8; w * h];
        for y in 13..18 {
            for x in 13..18 {
                v[y * w + x] = 200;
            }
        }
        blur_channel(&mut v, w, h, 2.0);
        assert!(v[15 * w + 15] < 200 && v[15 * w + 10] > 0, "spread");
        let total: u32 = v.iter().map(|&x| u32::from(x)).sum();
        assert!((4500..=5500).contains(&total), "kept: {total}");
        assert_eq!(v[0], 0, "out of reach");
    }
}
