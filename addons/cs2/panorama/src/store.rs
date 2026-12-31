//! The textures a document's canvases draw from, as changes for the GPU to apply
//! ([`TextureOp`]): glyphs packed into pages, images as decoded, vector images rasterized at the
//! size drawn, blurred shadows, gradients' colour rows. A texture stays while an element's
//! canvas draws it, and some builds after while it may be drawn again.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use tiny_skia::{Pixmap, Transform};

use crate::display::{TexFormat, TexId, TextureOp};
use crate::style::Color;
use crate::svg::Svg;
use crate::text::GlyphKey;
use crate::tree::Rect;

/// A glyph page's side.
const PAGE: u32 = 1024;
/// Pages kept before the glyphs start over.
const MAX_PAGES: usize = 8;
/// A gradient's row, texels.
const GRADIENT_WIDTH: u32 = 256;
/// Builds a texture no canvas draws is kept for.
const KEEP_BUILDS: u64 = 600;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    /// A decoded image, by address.
    Raster(usize),
    /// A vector image by address, at a size.
    Vector(usize, u32, u32),
    Shadow(u64),
    Gradient(u64),
}

/// What made a texture, kept while it stands so its address is not reused; held by nothing else,
/// it is never drawn again.
type Source = Option<Arc<dyn std::any::Any + Send + Sync>>;

struct Entry {
    id: TexId,
    source: Source,
    /// The build that last drew it.
    used: u64,
}

struct Page {
    id: TexId,
    shelves: Vec<Shelf>,
    top: u32,
}

struct Shelf {
    y: u32,
    height: u32,
    x: u32,
}

pub(crate) struct Store {
    next: u32,
    ops: Vec<TextureOp>,
    pages: Vec<Page>,
    /// Where each glyph lies (`None` for one with no pixels): its page and texture coordinates.
    glyphs: HashMap<GlyphKey, Option<(TexId, [f32; 4])>>,
    entries: HashMap<Key, Entry>,
    /// Per element: the textures its canvas draws.
    live: Vec<HashSet<TexId>>,
    /// The textures the canvas being built draws.
    using: HashSet<TexId>,
    build: u64,
}

impl Store {
    pub(crate) fn new(elements: usize) -> Store {
        Store { next: 0, ops: Vec::new(), pages: Vec::new(), glyphs: HashMap::new(), entries: HashMap::new(), live: vec![HashSet::new(); elements], using: HashSet::new(), build: 0 }
    }

    fn create(&mut self, width: u32, height: u32, format: TexFormat) -> TexId {
        let id = TexId(self.next);
        self.next += 1;
        self.ops.push(TextureOp::Create { id, width, height, format });
        id
    }

    /// The texture of `key`, made by `make` (its size, format and texels) when there is none.
    fn entry(&mut self, key: Key, source: impl FnOnce() -> Source, make: impl FnOnce() -> Option<(u32, u32, TexFormat, Vec<u8>)>) -> Option<TexId> {
        if let Some(e) = self.entries.get_mut(&key) {
            e.used = self.build;
            self.using.insert(e.id);
            return Some(e.id);
        }
        let (width, height, format, data) = make().filter(|(w, h, _, _)| *w > 0 && *h > 0)?;
        let id = self.create(width, height, format);
        self.ops.push(TextureOp::Write { id, x: 0, y: 0, width, height, data });
        self.entries.insert(key, Entry { id, source: source(), used: self.build });
        self.using.insert(id);
        Some(id)
    }

    /// A decoded image's texture.
    pub(crate) fn raster(&mut self, pixmap: &Arc<Pixmap>) -> Option<TexId> {
        let key = Key::Raster(Arc::as_ptr(pixmap) as usize);
        self.entry(key, || Some(pixmap.clone() as Arc<dyn std::any::Any + Send + Sync>), || Some((pixmap.width(), pixmap.height(), TexFormat::Rgba, pixmap.data().to_vec())))
    }

    /// A particle texture's (CS2's texels as they are).
    pub(crate) fn texels(&mut self, texels: &Arc<cs2_particles::system::Texels>) -> Option<TexId> {
        let key = Key::Raster(Arc::as_ptr(texels) as usize);
        self.entry(key, || Some(texels.clone() as Arc<dyn std::any::Any + Send + Sync>), || {
            let data = texels.data().map_err(|e| log::warn!("Panorama particles: {e}")).ok()?;
            Some((texels.width, texels.height, texels.format, data.into_owned()))
        })
    }

    /// A vector image rasterized at `width` × `height` pixels (its view box stretched over them).
    pub(crate) fn vector(&mut self, svg: &Arc<Svg>, width: u32, height: u32) -> Option<TexId> {
        let key = Key::Vector(Arc::as_ptr(svg) as usize, width, height);
        let image = crate::images::Image::Vector(svg.clone());
        self.entry(key, || Some(svg.clone() as Arc<dyn std::any::Any + Send + Sync>), || {
            let mut canvas = Pixmap::new(width, height)?;
            crate::raster::draw_image(&mut canvas, &image, Rect { x: 0.0, y: 0.0, w: width as f32, h: height as f32 }, Transform::identity(), 1.0);
            Some((width, height, TexFormat::Rgba, canvas.take()))
        })
    }

    /// A blurred shadow's coverage by its `hash`, made by `make` when there is none.
    pub(crate) fn shadow(&mut self, hash: u64, make: impl FnOnce() -> Option<(u32, u32, Vec<u8>)>) -> Option<TexId> {
        self.entry(Key::Shadow(hash), || None, || make().map(|(w, h, data)| (w, h, TexFormat::Coverage, data)))
    }

    /// A gradient's row: its stops mixed premultiplied, as Panorama mixes them, from the first
    /// texel (position 0) to the last (1).
    pub(crate) fn gradient(&mut self, stops: &[(f32, Color)]) -> Option<TexId> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for (t, c) in stops {
            t.to_bits().hash(&mut h);
            c.0.map(f32::to_bits).hash(&mut h);
        }
        let premultiplied = |c: Color| crate::raster::premultiplied(c);
        self.entry(Key::Gradient(h.finish()), || None, || {
            let first = stops.first()?;
            let mut row = Vec::with_capacity(GRADIENT_WIDTH as usize * 4);
            for i in 0..GRADIENT_WIDTH {
                let t = i as f32 / (GRADIENT_WIDTH - 1) as f32;
                let c = match stops.iter().position(|(at, _)| *at >= t) {
                    None => premultiplied(stops[stops.len() - 1].1),
                    Some(0) => premultiplied(first.1),
                    Some(n) => {
                        let ((a_at, a), (b_at, b)) = (stops[n - 1], stops[n]);
                        let f = if b_at > a_at { (t - a_at) / (b_at - a_at) } else { 1.0 };
                        let (a, b) = (premultiplied(a), premultiplied(b));
                        std::array::from_fn(|k| a[k] + (b[k] - a[k]) * f)
                    }
                };
                row.extend(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
            }
            Some((GRADIENT_WIDTH, 1, TexFormat::Rgba, row))
        })
    }

    /// Where glyph `key` (`width` × `height` of `coverage`) lies: its page and texture
    /// coordinates; packed into a page the first time. `None` for a glyph with no pixels.
    pub(crate) fn glyph(&mut self, key: GlyphKey, width: usize, height: usize, coverage: &[u8]) -> Option<(TexId, [f32; 4])> {
        if let Some(found) = self.glyphs.get(&key) {
            if let Some((page, _)) = found {
                self.using.insert(*page);
            }
            return *found;
        }
        let placed = (width > 0 && height > 0 && coverage.len() >= width * height).then(|| self.pack(width as u32, height as u32)).flatten().map(|(page, x, y)| {
            self.ops.push(TextureOp::Write { id: page, x, y, width: width as u32, height: height as u32, data: coverage[..width * height].to_vec() });
            let p = PAGE as f32;
            (page, [x as f32 / p, y as f32 / p, (x + width as u32) as f32 / p, (y + height as u32) as f32 / p])
        });
        self.glyphs.insert(key, placed);
        if let Some((page, _)) = placed {
            self.using.insert(page);
        }
        placed
    }

    /// A place for `w` × `h` texels (a texel apart from the others) on a page: on a shelf it
    /// fits, a new shelf, or a new page.
    fn pack(&mut self, w: u32, h: u32) -> Option<(TexId, u32, u32)> {
        let (pw, ph) = (w + 1, h + 1);
        if pw > PAGE || ph > PAGE {
            return None;
        }
        for page in &mut self.pages {
            if let Some(shelf) = page.shelves.iter_mut().find(|s| ph <= s.height && s.x + pw <= PAGE) {
                let at = (page.id, shelf.x, shelf.y);
                shelf.x += pw;
                return Some(at);
            }
            if page.top + ph <= PAGE {
                page.shelves.push(Shelf { y: page.top, height: ph, x: pw });
                let at = (page.id, 0, page.top);
                page.top += ph;
                return Some(at);
            }
        }
        let id = self.create(PAGE, PAGE, TexFormat::Coverage);
        self.pages.push(Page { id, shelves: vec![Shelf { y: 0, height: ph, x: pw }], top: ph });
        Some((id, 0, 0))
    }

    /// The glyph pages outgrew their budget: they start over, every canvas built again.
    pub(crate) fn glyphs_full(&self) -> bool {
        self.pages.len() > MAX_PAGES
    }

    pub(crate) fn reset_glyphs(&mut self) {
        for page in self.pages.drain(..) {
            self.ops.push(TextureOp::Free(page.id));
            for live in &mut self.live {
                live.remove(&page.id);
            }
        }
        self.glyphs.clear();
    }

    /// Element `k`'s canvas, just built, draws the textures used since the last call (`None`:
    /// it shows nothing).
    pub(crate) fn finish_element(&mut self, k: usize, shown: bool) {
        let used = std::mem::take(&mut self.using);
        if let Some(live) = self.live.get_mut(k) {
            *live = if shown { used } else { HashSet::new() };
        }
    }

    /// The end of a build: the textures no canvas draws go, at once those whose image is gone (a
    /// radar's map, made anew as the player moves), the others after a while. The changes since
    /// the last call.
    pub(crate) fn finish(&mut self) -> Vec<TextureOp> {
        let live: HashSet<TexId> = self.live.iter().flatten().copied().collect();
        let build = self.build;
        let mut freed = Vec::new();
        self.entries.retain(|_, e| {
            let keep = if live.contains(&e.id) {
                e.used = build;
                true
            } else {
                build.saturating_sub(e.used) <= KEEP_BUILDS && e.source.as_ref().is_none_or(|s| Arc::strong_count(s) > 1)
            };
            if !keep {
                freed.push(e.id);
            }
            keep
        });
        self.ops.extend(freed.into_iter().map(TextureOp::Free));
        self.build += 1;
        std::mem::take(&mut self.ops)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_replaced_takes_its_texture_with_it() {
        let image = || Arc::new(Pixmap::new(4, 4).expect("pixmap"));
        let mut store = Store::new(1);
        // Element 0 drawn anew with `images`; the textures that go.
        let mut draw = |images: &[&Arc<Pixmap>]| {
            let ids: Vec<TexId> = images.iter().map(|i| store.raster(i).expect("texture")).collect();
            store.finish_element(0, true);
            let freed: Vec<TexId> = store.finish().into_iter().filter_map(|op| if let TextureOp::Free(id) = op { Some(id) } else { None }).collect();
            (ids, freed)
        };
        let (map, icon) = (image(), image());
        let (ids, freed) = draw(&[&map, &icon]);
        assert!(freed.is_empty());
        drop(map);
        let next = image();
        assert_eq!(draw(&[&next]).1, [ids[0]], "the icon, still held, may be drawn again");
        assert_eq!(draw(&[&icon, &next]), (vec![ids[1], TexId(2)], Vec::new()));
    }
}
