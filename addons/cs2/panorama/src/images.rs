//! Images from the game's archives: vector (`.vsvg`) kept as paths, raster (`.vtex`, PNGs
//! compiled to textures) decoded once; videos (`file://{resources}/videos/*.webm`, the game's
//! loose files) decoded once and shown at the frame of the drawing's time, looped.

use std::collections::HashMap;
use std::sync::Arc;

use cs2_assets::{Vpk, read_resource};
use tiny_skia::{IntSize, Pixmap};

use crate::svg::{self, Svg};

#[derive(Clone)]
pub enum Image {
    Vector(Arc<Svg>),
    Raster(Arc<Pixmap>),
}

impl Image {
    /// A picture of straight RGBA, `width` × `height`; `None` for bytes of another size.
    pub fn raster(width: u32, height: u32, mut rgba: Vec<u8>) -> Option<Image> {
        // Premultiplied, as tiny-skia keeps it.
        for px in rgba.chunks_exact_mut(4) {
            let a = u16::from(px[3]);
            for c in &mut px[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
        Pixmap::from_vec(rgba, IntSize::from_wh(width, height)?).map(|p| Image::Raster(Arc::new(p)))
    }

    /// The size it is drawn at unscaled.
    pub fn natural(&self) -> (f32, f32) {
        match self {
            Image::Vector(s) => (s.view[2], s.view[3]),
            Image::Raster(p) => (p.width() as f32, p.height() as f32),
        }
    }
}

pub struct Images {
    cache: HashMap<String, Option<Image>>,
    /// Images code made (a radar's map), kept apart from the cache.
    made: HashMap<String, Image>,
    /// Videos' frames and rates, kept.
    movies: HashMap<String, Option<(Vec<Image>, f32)>>,
    /// Raster images are decoded no larger than this on a side.
    limit: u32,
    /// The drawing's time (seconds): a video shows its frame then.
    now: f64,
}

impl Default for Images {
    fn default() -> Images {
        Images { cache: HashMap::new(), made: HashMap::new(), movies: HashMap::new(), limit: 1024, now: 0.0 }
    }
}

/// Whether `path` is a video (its frames change as time goes).
pub fn is_movie(path: &str) -> bool {
    path.ends_with(".webm")
}

/// Raster images kept decoded at most; past it the cache starts again (a long scroll through
/// item icons).
const KEPT: usize = 512;

impl Images {
    /// Raster images decode no larger than `limit` on a side (icons shown small).
    pub fn set_limit(&mut self, limit: u32) {
        self.limit = limit.max(1);
    }

    /// The drawing's time: the frame a video shows.
    pub fn set_time(&mut self, now: f64) {
        self.now = now;
    }

    /// `path` (`panorama/images/hud/armor.vsvg`); `None` (logged once) when it does not load.
    pub fn get(&mut self, vpk: &Vpk, path: &str) -> Option<Image> {
        if let Some(made) = self.made.get(path) {
            return Some(made.clone());
        }
        if is_movie(path) {
            let movie = self.movies.entry(path.to_owned()).or_insert_with(|| load_movie(path).map_err(|e| log::warn!("Panorama video {path}: {e}")).ok());
            let (frames, fps) = movie.as_ref()?;
            let k = (self.now.max(0.0) * f64::from(*fps)) as usize % frames.len().max(1);
            return frames.get(k).cloned();
        }
        if let Some(cached) = self.cache.get(path) {
            return cached.clone();
        }
        let loaded = load(vpk, path, self.limit).map_err(|e| log::warn!("Panorama image {path}: {e}")).ok();
        if self.cache.len() >= KEPT {
            self.cache.clear();
        }
        self.cache.insert(path.to_owned(), loaded.clone());
        loaded
    }

    /// Puts `image` under `path` (an image code made), over what was there.
    pub fn insert(&mut self, path: &str, image: Image) {
        self.made.insert(path.to_owned(), image);
    }
}

/// A video (`file://{resources}/videos/x.webm`: the content folder's `panorama/videos/x.webm`)
/// as its frames and its rate.
fn load_movie(path: &str) -> Result<(Vec<Image>, f32), String> {
    let rel = path.strip_prefix("file://{resources}/").map_or_else(|| path.to_owned(), |r| format!("panorama/{r}"));
    let file = cs2_assets::install::content_file(&rel).ok_or_else(|| format!("no {rel} in the game's install"))?;
    let data = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let video = cs2_assets::video::decode_webm(&data)?;
    let size = IntSize::from_wh(video.width, video.height).ok_or("empty video")?;
    // Opaque frames: premultiplied as they are.
    let frames = video.frames.into_iter().filter_map(|f| Pixmap::from_vec(f, size)).map(|p| Image::Raster(Arc::new(p))).collect::<Vec<_>>();
    if frames.is_empty() {
        return Err("no frames".to_owned());
    }
    Ok((frames, video.fps.max(1.0)))
}

fn load(vpk: &Vpk, path: &str, limit: u32) -> Result<Image, String> {
    let res = read_resource(vpk, path).map_err(|e| e.to_string())?;
    if path.ends_with(".vsvg") {
        let block = res.find(b"DATA").ok_or("no DATA block")?;
        return svg::parse_block(res.block_data(block)).map(|s| Image::Vector(Arc::new(s))).ok_or_else(|| "not an SVG".to_owned());
    }
    let t = cs2_assets::texture::decode(&res, limit).map_err(|e| e.to_string())?;
    Image::raster(t.width, t.height, t.rgba).ok_or_else(|| "bad texture size".to_owned())
}
