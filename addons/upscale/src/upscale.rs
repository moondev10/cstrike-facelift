//! Images through networks that work on squares of texels: the image cut into tiles, each seen
//! with texels around it — of the texture repeating as it does over a wall, or a sky face's own
//! edge drawn on — so the tiles and a texture's own edges meet without seams. A texture
//! upscaled ([`upscale`]), and its relief made ([`relief`]).

use gs_assets::RgbaImage;

/// The texels of the texture one pass of a network of any size works out.
pub const TILE: usize = 128;
/// The texels around a tile the upscaler sees too (its sight past the tile's edges).
pub const PAD: usize = 16;
/// The square a relief network of any size is given.
pub const RELIEF_SIDE: usize = 256;
/// The longest side kept: a larger result is halved until it fits.
pub const MAX_SIDE: u32 = 2048;

/// What lies past an image's edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edges {
    /// The image again (a texture over a wall).
    Repeat,
    /// Its edge texels drawn on (a sky face, whose neighbours are other faces).
    Clamp,
}

impl Edges {
    /// The texel standing at `i` along a side of `n`.
    fn at(self, i: isize, n: usize) -> usize {
        match self {
            Edges::Repeat => i.rem_euclid(n as isize) as usize,
            Edges::Clamp => i.clamp(0, n as isize - 1) as usize,
        }
    }
}

/// A network working on a square of texels.
pub trait Network {
    /// The side of the square it takes; `None` for any.
    fn side(&self) -> Option<usize>;
    /// `channels`×`side`×`side` in 0..1, planar (all of the first channel, then the next), to
    /// three channels of its square laid out the same, and that square's side.
    fn run(&mut self, input: &[f32], channels: usize, side: usize) -> Result<(Vec<f32>, usize), String>;
}

/// Where a tile lies in the image: x, y, width, height.
type Place = [usize; 4];

/// `colour` (`w`×`h` RGBA) through `net` a tile at a time, [`PAD`] texels around each tile seen
/// too: each tile's output square, that square's side, how many times larger it is, and the
/// tile's place to `take` (the tile's own texels start `PAD` times the scale into the square).
fn tiles(colour: &[u8], (w, h): (usize, usize), edges: Edges, net: &mut dyn Network, mut take: impl FnMut(&[f32], usize, usize, Place) -> Result<(), String>) -> Result<(), String> {
    let side = net.side().unwrap_or(TILE + 2 * PAD);
    let tile = side.checked_sub(2 * PAD).filter(|&t| t > 0).ok_or_else(|| format!("a network's side of {side} leaves no tile"))?;
    let mut input = vec![0.0f32; 3 * side * side];
    for ty in (0..h).step_by(tile) {
        for tx in (0..w).step_by(tile) {
            for y in 0..side {
                let sy = edges.at(ty as isize + y as isize - PAD as isize, h);
                for x in 0..side {
                    let sx = edges.at(tx as isize + x as isize - PAD as isize, w);
                    for (c, &v) in colour[(sy * w + sx) * 4..][..3].iter().enumerate() {
                        input[c * side * side + y * side + x] = f32::from(v) / 255.0;
                    }
                }
            }
            let (out, out_side) = net.run(&input, 3, side)?;
            let s = out_side / side;
            if s == 0 || out_side != s * side || out.len() != 3 * out_side * out_side {
                return Err(format!("the network made {} values, a side of {out_side}, of a side of {side}", out.len()));
            }
            take(&out, out_side, s, [tx, ty, (w - tx).min(tile), (h - ty).min(tile)])?;
        }
    }
    Ok(())
}

fn usable(image: &RgbaImage) -> Result<(usize, usize), String> {
    let (w, h) = (image.width as usize, image.height as usize);
    if w == 0 || h == 0 || image.pixels.len() != w * h * 4 {
        return Err(format!("unusable {w}x{h} image"));
    }
    Ok((w, h))
}

/// `image` (a clear texel alpha 0) upscaled by `net`, `edges` past its edges: its colours by the
/// network, a clear texel's colour first spread from its neighbours so none of it bleeds in; its
/// clear texels smoothly enlarged and cut at half.
pub fn upscale(image: &RgbaImage, edges: Edges, net: &mut dyn Network) -> Result<RgbaImage, String> {
    let (w, h) = usable(image)?;
    let masked = image.pixels.chunks_exact(4).any(|p| p[3] == 0);
    let colour = if masked { filled(image, edges) } else { image.pixels.clone() };
    let mut scale = 0;
    let mut pixels = Vec::new();
    tiles(&colour, (w, h), edges, net, |out, out_side, s, [tx, ty, tw, th]| {
        if scale == 0 {
            scale = s;
            pixels = vec![255u8; w * s * h * s * 4];
        } else if s != scale {
            return Err(format!("the network upscaled by {s} after {scale}"));
        }
        let row = w * s;
        for y in 0..th * s {
            for x in 0..tw * s {
                let from = (PAD * s + y) * out_side + PAD * s + x;
                let to = ((ty * s + y) * row + tx * s + x) * 4;
                for c in 0..3 {
                    pixels[to + c] = (out[c * out_side * out_side + from].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                }
            }
        }
        Ok(())
    })?;
    let mut result = RgbaImage { width: (w * scale) as u32, height: (h * scale) as u32, pixels };
    if masked {
        clear(&mut result, image, edges, scale);
    }
    while result.width > MAX_SIDE || result.height > MAX_SIDE {
        result = halved(&result);
    }
    Ok(result)
}

/// The relief `net` sees in `image`'s brightness (DeepBump's: its normals from 0 to 1, Y up the
/// texture), `edges` past its edges: per texel the unit normal, X right and Y down the texture,
/// each `·0.5 + 0.5` as a byte (RGB; alpha 255); a clear texel flat. The network's squares lie
/// half a square apart, each weighed most at its middle where they overlap: it judges each
/// square as a whole, so squares cut side by side would not meet.
pub fn relief(image: &RgbaImage, edges: Edges, net: &mut dyn Network) -> Result<RgbaImage, String> {
    let (w, h) = usable(image)?;
    let colour = filled(image, edges);
    let grey: Vec<f32> = colour.chunks_exact(4).map(|p| p[..3].iter().map(|&v| f32::from(v)).sum::<f32>() / (3.0 * 255.0)).collect();
    let side = net.side().unwrap_or(RELIEF_SIDE);
    let stride = (side / 2).max(1);
    let half = side as f32 / 2.0;
    let weight = |p: usize| (1.0 - (p as f32 + 0.5 - half).abs() / half).max(1e-3);
    let mut sum = vec![[0.0f32; 3]; w * h];
    let mut input = vec![0.0f32; side * side];
    // Squares from half a square before the image to past its end: each texel in two each way.
    let starts = |n: usize| (0..=n.div_ceil(stride)).map(move |k| (k * stride) as isize - stride as isize);
    for oy in starts(h) {
        for ox in starts(w) {
            for y in 0..side {
                let sy = edges.at(oy + y as isize, h);
                for x in 0..side {
                    input[y * side + x] = grey[sy * w + edges.at(ox + x as isize, w)];
                }
            }
            let (out, out_side) = net.run(&input, 1, side)?;
            if out_side != side || out.len() != 3 * side * side {
                return Err(format!("the relief came {out_side} on a side, of a side of {side}"));
            }
            let plane = side * side;
            for y in 0..side {
                let (sy, wy) = (edges.at(oy + y as isize, h), weight(y));
                for x in 0..side {
                    let (at, k) = (sy * w + edges.at(ox + x as isize, w), wy * weight(x));
                    let from = y * side + x;
                    for (c, s) in sum[at].iter_mut().enumerate() {
                        *s += k * (out[c * plane + from] - 0.5);
                    }
                }
            }
        }
    }
    let mut pixels = Vec::with_capacity(w * h * 4);
    for (n, p) in sum.iter().zip(image.pixels.chunks_exact(4)) {
        if p[3] == 0 {
            pixels.extend_from_slice(&[128, 128, 255, 255]);
            continue;
        }
        // The network's Y up the texture turned down.
        let n = [n[0], -n[1], n[2]];
        let len = n.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        pixels.extend(n.map(|v| ((v / len * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8));
        pixels.push(255);
    }
    Ok(RgbaImage { width: w as u32, height: h as u32, pixels })
}

/// `relief` (as [`relief`] gives it) `k` times steeper: each normal's slope across the texture
/// scaled, then made unit again; a flat texel (128, 128) stays flat.
pub fn steepened(mut relief: RgbaImage, k: f32) -> RgbaImage {
    if k == 1.0 {
        return relief;
    }
    let decode = |b: u8| (f32::from(b) - 128.0) / 127.0;
    for p in relief.pixels.chunks_exact_mut(4) {
        let n = [decode(p[0]) * k, decode(p[1]) * k, decode(p[2]).max(0.0)];
        let len = n.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        for (b, v) in p.iter_mut().zip(n) {
            *b = ((v / len * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    relief
}

/// `image`'s texels with each clear one's colour the mean of its nearest opaque ones (spread a
/// ring at a time, `edges` past its edges; black without any).
fn filled(image: &RgbaImage, edges: Edges) -> Vec<u8> {
    let (w, h) = (image.width as usize, image.height as usize);
    let mut rgba = image.pixels.clone();
    let mut known: Vec<bool> = rgba.chunks_exact(4).map(|p| p[3] != 0).collect();
    loop {
        let mut next = known.clone();
        let mut grew = false;
        for y in 0..h {
            for x in 0..w {
                if known[y * w + x] {
                    continue;
                }
                let mut sum = [0u32; 3];
                let mut count = 0;
                for dy in [-1, 0, 1] {
                    for dx in [-1, 0, 1] {
                        let n = edges.at(y as isize + dy, h) * w + edges.at(x as isize + dx, w);
                        if known[n] {
                            for (s, &v) in sum.iter_mut().zip(&rgba[n * 4..n * 4 + 3]) {
                                *s += u32::from(v);
                            }
                            count += 1;
                        }
                    }
                }
                if count == 0 {
                    continue;
                }
                for (c, s) in sum.iter().enumerate() {
                    rgba[(y * w + x) * 4 + c] = (s / count) as u8;
                }
                next[y * w + x] = true;
                grew = true;
            }
        }
        known = next;
        if !grew {
            return rgba;
        }
    }
}

/// `result`'s clear texels: `source`'s opacity enlarged `scale` times smoothly (`edges` past its
/// edges) and cut at half.
fn clear(result: &mut RgbaImage, source: &RgbaImage, edges: Edges, scale: usize) {
    let (w, h) = (source.width as usize, source.height as usize);
    let opaque = |x: isize, y: isize| -> f32 {
        let (x, y) = (edges.at(x, w), edges.at(y, h));
        if source.pixels[(y * w + x) * 4 + 3] == 0 { 0.0 } else { 1.0 }
    };
    let row = result.width as usize;
    for y in 0..h * scale {
        let v = (y as f32 + 0.5) / scale as f32 - 0.5;
        let (y0, fy) = (v.floor() as isize, v - v.floor());
        for x in 0..w * scale {
            let u = (x as f32 + 0.5) / scale as f32 - 0.5;
            let (x0, fx) = (u.floor() as isize, u - u.floor());
            let top = opaque(x0, y0) * (1.0 - fx) + opaque(x0 + 1, y0) * fx;
            let bottom = opaque(x0, y0 + 1) * (1.0 - fx) + opaque(x0 + 1, y0 + 1) * fx;
            if top * (1.0 - fy) + bottom * fy < 0.5 {
                result.pixels[(y * row + x) * 4..][..4].copy_from_slice(&[0; 4]);
            }
        }
    }
}

/// `image` at half its size: each 2x2 block's opaque texels' mean colour, clear where most of it
/// is.
fn halved(image: &RgbaImage) -> RgbaImage {
    let (w, h) = ((image.width / 2).max(1) as usize, (image.height / 2).max(1) as usize);
    let row = image.width as usize;
    let mut pixels = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 3];
            let mut opaque = 0;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (sx, sy) = ((x * 2 + dx).min(row - 1), (y * 2 + dy).min(image.height as usize - 1));
                let p = &image.pixels[(sy * row + sx) * 4..][..4];
                if p[3] != 0 {
                    for (s, &v) in sum.iter_mut().zip(p) {
                        *s += u32::from(v);
                    }
                    opaque += 1;
                }
            }
            if opaque >= 2 {
                pixels.extend(sum.map(|s| (s / opaque) as u8));
                pixels.push(255);
            } else {
                pixels.extend_from_slice(&[0; 4]);
            }
        }
    }
    RgbaImage { width: w as u32, height: h as u32, pixels }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each texel made a `scale`×`scale` block: the upscaled texture is then the original's
    /// nearest enlargement, wherever the tiles fell. Of any side, or only `side`.
    struct Blocks(usize, Option<usize>);

    impl Network for Blocks {
        fn side(&self) -> Option<usize> {
            self.1
        }

        fn run(&mut self, input: &[f32], channels: usize, side: usize) -> Result<(Vec<f32>, usize), String> {
            assert!(self.1.is_none_or(|s| s == side));
            let out = side * self.0;
            let mut v = vec![0.0; 3 * out * out];
            for c in 0..3 {
                for y in 0..out {
                    for x in 0..out {
                        v[c * out * out + y * out + x] = input[c.min(channels - 1) * side * side + y / self.0 * side + x / self.0];
                    }
                }
            }
            Ok((v, out))
        }
    }

    fn texture(w: u32, h: u32, clear: impl Fn(u32, u32) -> bool) -> RgbaImage {
        let pixels = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .flat_map(|(x, y)| if clear(x, y) { [0, 0, 0, 0] } else { [(x * 7 % 256) as u8, (y * 13 % 256) as u8, ((x ^ y) % 256) as u8, 255] })
            .collect();
        RgbaImage { width: w, height: h, pixels }
    }

    #[test]
    fn tiles_meet_where_the_texture_is_cut_and_a_small_texture_repeats_into_its_one_tile() {
        // 300 wide is two whole tiles and a part; 40 high is less than one.
        for (w, h, side) in [(300, 40, None), (16, 16, None), (128, 256, None), (300, 40, Some(64))] {
            let source = texture(w, h, |_, _| false);
            let up = upscale(&source, Edges::Repeat, &mut Blocks(4, side)).unwrap();
            assert_eq!((up.width, up.height), (w * 4, h * 4));
            for y in 0..h * 4 {
                for x in 0..w * 4 {
                    let (o, s) = (((y * up.width + x) * 4) as usize, (((y / 4) * w + x / 4) * 4) as usize);
                    assert_eq!(up.pixels[o..o + 4], source.pixels[s..s + 4], "{w}x{h} at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn a_tile_sees_a_texture_repeat_and_a_sky_face_drawn_on_past_its_edges() {
        struct Seen(Vec<[f32; 2]>);
        impl Network for Seen {
            fn side(&self) -> Option<usize> {
                None
            }

            fn run(&mut self, input: &[f32], channels: usize, side: usize) -> Result<(Vec<f32>, usize), String> {
                // The red of the first and last texel of the tile's top padded row.
                self.0.push([input[0], input[side - 1]]);
                Blocks(1, None).run(input, channels, side)
            }
        }
        let source = texture(64, 64, |_, _| false);
        let red = |x: usize| f32::from((x * 7 % 256) as u8) / 255.0;
        // The padded row starts PAD texels left of x 0 and ends TILE+PAD-1 to its right.
        let mut net = Seen(Vec::new());
        upscale(&source, Edges::Repeat, &mut net).unwrap();
        assert_eq!(net.0, vec![[red(64 - PAD), red((TILE + PAD - 1) % 64)]]);
        let mut net = Seen(Vec::new());
        upscale(&source, Edges::Clamp, &mut net).unwrap();
        assert_eq!(net.0, vec![[red(0), red(63)]]);
    }

    #[test]
    fn clear_texels_stay_clear_and_lend_no_colour_to_their_neighbours() {
        // A clear hole in the middle: its colour would be black without the spreading.
        let source = texture(32, 32, |x, y| (12..20).contains(&x) && (12..20).contains(&y));
        let up = upscale(&source, Edges::Repeat, &mut Blocks(4, None)).unwrap();
        let at = |x: u32, y: u32| &up.pixels[((y * up.width + x) * 4) as usize..][..4];
        assert_eq!(at(16 * 4, 16 * 4)[3], 0, "the hole's middle is clear");
        assert_eq!(at(4 * 4, 4 * 4)[3], 255, "away from it is opaque");
        // The edge cut at half of the smoothly enlarged opacity: at the original boundary.
        assert_eq!(at(12 * 4 - 1, 16 * 4)[3], 255);
        assert_eq!(at(12 * 4, 16 * 4)[3], 0);
        let filled = filled(&source, Edges::Repeat);
        assert_ne!(filled[(16 * 32 + 16) * 4..][..3], [0, 0, 0], "the network sees its neighbours' colour in the hole");
    }

    #[test]
    fn a_result_over_the_longest_side_is_halved_until_it_fits() {
        let source = texture(1024, 256, |_, _| false);
        let up = upscale(&source, Edges::Repeat, &mut Blocks(4, None)).unwrap();
        assert_eq!((up.width, up.height), (2048, 512));
    }

    #[test]
    fn a_network_that_does_not_keep_its_scale_is_refused() {
        struct Shrinks;
        impl Network for Shrinks {
            fn side(&self) -> Option<usize> {
                None
            }

            fn run(&mut self, _input: &[f32], _channels: usize, side: usize) -> Result<(Vec<f32>, usize), String> {
                Ok((vec![0.0; 3 * (side / 2) * (side / 2)], side / 2))
            }
        }
        assert!(upscale(&texture(16, 16, |_, _| false), Edges::Repeat, &mut Shrinks).is_err());
    }

    #[test]
    fn the_relief_is_seen_in_the_brightness_turned_to_y_down_and_flat_where_clear() {
        /// The network's normal tilting towards +X where the texel is bright and up the texture
        /// (its +Y) everywhere; it sees one channel of the side it asks for.
        struct Tilt;
        impl Network for Tilt {
            fn side(&self) -> Option<usize> {
                Some(96)
            }

            fn run(&mut self, input: &[f32], channels: usize, side: usize) -> Result<(Vec<f32>, usize), String> {
                assert_eq!((channels, side, input.len()), (1, 96, 96 * 96));
                let plane = side * side;
                let mut v = vec![0.5; 3 * plane];
                for i in 0..plane {
                    v[i] = 0.5 + 0.25 * input[i];
                    v[plane + i] = 0.75;
                    v[2 * plane + i] = 1.0;
                }
                Ok((v, side))
            }
        }
        // White and black halves, a clear texel; 100 wide is more than one 32-texel tile.
        let mut source = RgbaImage { width: 100, height: 40, pixels: (0..100 * 40).flat_map(|i| if i % 100 < 50 { [255, 255, 255, 255] } else { [0, 0, 0, 255] }).collect() };
        source.pixels[(10 * 100 + 70) * 4 + 3] = 0;
        let r = relief(&source, Edges::Repeat, &mut Tilt).unwrap();
        let at = |x: usize, y: usize| &r.pixels[(y * 100 + x) * 4..][..4];
        let (white, black) = (at(20, 5), at(80, 5));
        assert!(white[0] > 128 + 20 && black[0] == 128, "bright tilts towards +X: {white:?} {black:?}");
        assert!(white[1] < 128 && black[1] < 128, "the network's up the texture is Y down's minus: {white:?} {black:?}");
        assert!(r.pixels.chunks_exact(4).all(|p| p == at(20, 5) || p == at(80, 5) || p == [128, 128, 255, 255]), "each tile alike");
        assert_eq!(at(70, 10), [128, 128, 255, 255], "a clear texel is flat");
    }

    #[test]
    fn a_steepened_relief_leans_twice_as_far_and_flat_stays_flat() {
        // Leaning right and down the texture by a slope of 0.25 each, and a flat texel.
        let n = [0.25f32, 0.25, 1.0].map(|v| v / (0.125f32 + 1.0).sqrt());
        let byte = |v: f32| ((v * 0.5 + 0.5) * 255.0).round() as u8;
        let relief = RgbaImage { width: 2, height: 1, pixels: vec![byte(n[0]), byte(n[1]), byte(n[2]), 255, 128, 128, 255, 255] };
        let s = steepened(relief, 2.0);
        let decode = |b: u8| (f32::from(b) - 128.0) / 127.0;
        let (x, y, z) = (decode(s.pixels[0]), decode(s.pixels[1]), decode(s.pixels[2]));
        assert!((x / z - 0.5).abs() < 0.03 && (y / z - 0.5).abs() < 0.03, "slope {} {}", x / z, y / z);
        assert_eq!(s.pixels[3], 255);
        assert_eq!(s.pixels[4..], [128, 128, 255, 255]);
    }
}
