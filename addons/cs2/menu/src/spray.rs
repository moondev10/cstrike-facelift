//! The spray's choice in CS2's settings: the original's logos in one of its colours, as its
//! multiplayer page makes them ([`gs_gameui::options`]), and CS2's graffiti read from the
//! installed game when picked. Either is made into the file the original sends to servers
//! (`tempdecal.wad`): a graffiti as an engine's decal in its own colours, which any 1.6 client
//! draws (its palette's last entry pure blue: the texels of that index are clear). The picture
//! beside the list is that decal as the engine reads it.

use std::collections::{BTreeMap, HashMap};

use cs2_items::Catalog;
use cs2_panorama::images::Image;
use cs2_panorama::tree::Tree;
use cs2_panorama::ui::Event;
use cs2_panorama::{Document, Panorama};
use gs_fs::FileSystem;

pub use gs_client::custom::TEMPDECAL;

/// The graffiti picked (its kit in the item schema, `spray_std_heart`; empty: the original's
/// logo) and its colour (one of CS2's `graffiti_tints`, by id), with its default.
pub const GRAFFITI: &str = "cs2_spray";
pub const TINT: (&str, &str) = ("cs2_spray_tint", "19");
/// The original's logo and its colour.
const LOGO: &str = "cl_logofile";
pub(crate) const LOGO_COLOR: &str = "cl_logocolor";

/// The row's list and picture.
pub(crate) const LIST: &str = "SprayList";
pub(crate) const PICTURE: &str = "SprayPicture";

/// CS2's graffiti colours, by id.
pub(crate) const TINTS: &[(&str, &str)] = &[
    ("#Attrib_SprayTintValue_1", "1"),
    ("#Attrib_SprayTintValue_2", "2"),
    ("#Attrib_SprayTintValue_3", "3"),
    ("#Attrib_SprayTintValue_4", "4"),
    ("#Attrib_SprayTintValue_5", "5"),
    ("#Attrib_SprayTintValue_6", "6"),
    ("#Attrib_SprayTintValue_7", "7"),
    ("#Attrib_SprayTintValue_8", "8"),
    ("#Attrib_SprayTintValue_9", "9"),
    ("#Attrib_SprayTintValue_10", "10"),
    ("#Attrib_SprayTintValue_11", "11"),
    ("#Attrib_SprayTintValue_12", "12"),
    ("#Attrib_SprayTintValue_13", "13"),
    ("#Attrib_SprayTintValue_14", "14"),
    ("#Attrib_SprayTintValue_15", "15"),
    ("#Attrib_SprayTintValue_16", "16"),
    ("#Attrib_SprayTintValue_17", "17"),
    ("#Attrib_SprayTintValue_18", "18"),
    ("#Attrib_SprayTintValue_19", "19"),
];

/// The largest a custom decal's file may be for the engine to take it, and what of that is not
/// its texels: the file's and the texture's headers, the palette, the padding, the directory.
const FILE_MOST: usize = 20480;
const NOT_TEXELS: usize = 12 + 40 + 2 + 768 + 3 + 32;
/// A decal's sides are whole times this.
const SIDE_STEP: usize = 16;
/// The longest side a graffiti is given: a decal is as many units long as its texels, the
/// original's own logos 64 at most.
const SIDE_MOST: usize = 128;
/// The texels' index that is clear, with this last palette entry.
const CLEAR: u8 = 255;
const CLEAR_COLOR: [u8; 3] = [0, 0, 255];
/// How opaque a texel is to be painted (a decal's are, or are not), and to count for where the
/// picture ends.
const PAINTED: f32 = 0.5;
const SEEN: u8 = 64;
/// How far apart a grey picture's channels are at most, on average.
const GREY: f32 = 8.0;

/// A picture CS2's graffiti are made from: straight RGBA, row by row.
#[derive(Clone, Copy)]
pub struct Picture<'a> {
    pub width: usize,
    pub height: usize,
    pub rgba: &'a [u8],
}

impl Picture<'_> {
    /// The box its paint is in: left, top, right, bottom (past the last); `None` for a clear one.
    fn painted(&self) -> Option<[usize; 4]> {
        let mut b: Option<[usize; 4]> = None;
        for (i, _) in self.rgba.chunks_exact(4).enumerate().filter(|(_, p)| p[3] >= SEEN) {
            let (x, y) = (i % self.width, i / self.width);
            b = Some(b.map_or([x, y, x + 1, y + 1], |[x0, y0, x1, _]| [x0.min(x), y0, x1.max(x + 1), y + 1]));
        }
        b
    }

    /// Box `b` drawn `width` × `height`: each texel the mean of what it covers, by its opacity.
    fn scaled(&self, [x0, y0, x1, y1]: [usize; 4], width: usize, height: usize) -> Vec<[f32; 4]> {
        // The source texels under the `n`th of `count` parts of `from..to`, each with its share.
        let under = |n: usize, count: usize, from: usize, to: usize| {
            let step = (to - from) as f32 / count as f32;
            let (a, b) = (n as f32 * step, (n + 1) as f32 * step);
            let last = (b.ceil() as usize).min(to - from);
            (a as usize..last).map(move |i| (from + i, (b.min((i + 1) as f32) - a.max(i as f32)).max(0.0)))
        };
        let mut out = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let (mut sum, mut area) = ([0.0f32; 4], 0.0f32);
                for (sy, h) in under(y, height, y0, y1) {
                    for (sx, w) in under(x, width, x0, x1) {
                        let at = (sy * self.width + sx) * 4;
                        let p = &self.rgba[at..at + 4];
                        let a = f32::from(p[3]) / 255.0 * w * h;
                        for (s, c) in sum[..3].iter_mut().zip(p) {
                            *s += f32::from(*c) * a;
                        }
                        sum[3] += a;
                        area += w * h;
                    }
                }
                let a = sum[3].max(f32::MIN_POSITIVE);
                out.push([sum[0] / a, sum[1] / a, sum[2] / a, sum[3] / area.max(f32::MIN_POSITIVE)]);
            }
        }
        out
    }

    /// Whether it is painted in greys: those CS2 colours by the graffiti's tint [INFERENCE: which
    /// ones come tinted is said by the item server, not by the schema; the pictures in colours
    /// are the schema's ones sold as they are].
    fn grey(&self) -> bool {
        let (mut spread, mut n) = (0u32, 0u32);
        for p in self.rgba.chunks_exact(4).filter(|p| p[3] >= SEEN) {
            spread += u32::from(p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]));
            n += 1;
        }
        spread as f32 <= GREY * n as f32
    }
}

/// The decal's size for a `w` × `h` picture: the one it is drawn largest in with its proportions
/// (never above its own size), of those the engine takes; the smallest such.
fn canvas(w: usize, h: usize) -> (usize, usize) {
    let scale = |(cw, ch): (usize, usize)| (cw as f32 / w as f32).min(ch as f32 / h as f32).min(1.0);
    let sides = || (SIDE_STEP..=SIDE_MOST).step_by(SIDE_STEP);
    let mut best = (SIDE_STEP, SIDE_STEP);
    for size in sides().flat_map(|cw| sides().map(move |ch| (cw, ch))) {
        // The texture's four levels: a texel and a third.
        let fits = size.0 * size.1 * 85 / 64 + NOT_TEXELS <= FILE_MOST;
        let smaller = size.0 * size.1 < best.0 * best.1;
        if fits && (scale(size) > scale(best) || (scale(size) == scale(best) && smaller)) {
            best = size;
        }
    }
    best
}

/// `picture` in the colour `tint` (its own times it, as CS2's decal is modulated) as the
/// original's spray file; `None` for a clear one.
pub fn graffiti_wad(picture: Picture, tint: [u8; 3]) -> Option<Vec<u8>> {
    let b = picture.painted()?;
    let (w, h) = (b[2] - b[0], b[3] - b[1]);
    let (cw, ch) = canvas(w, h);
    let scale = (cw as f32 / w as f32).min(ch as f32 / h as f32).min(1.0);
    let side = |n: usize, most: usize| ((n as f32 * scale).round() as usize).clamp(1, most);
    let (sw, sh) = (side(w, cw), side(h, ch));
    // In the decal's middle, nothing around it.
    let (left, top) = ((cw - sw) / 2, (ch - sh) / 2);
    let mut texels: Vec<Option<[u8; 3]>> = vec![None; cw * ch];
    for (i, [r, g, bl, a]) in picture.scaled(b, sw, sh).into_iter().enumerate() {
        if a >= PAINTED {
            let shade = |c: f32, t: u8| (c * f32::from(t) / 255.0).round() as u8;
            texels[(top + i / sw) * cw + left + i % sw] = Some([shade(r, tint[0]), shade(g, tint[1]), shade(bl, tint[2])]);
        }
    }
    let (colors, index) = few_colors(texels.iter().flatten().copied(), usize::from(CLEAR));
    if colors.is_empty() {
        return None;
    }
    let mut palette = [[0; 3]; 256];
    palette[..colors.len()].copy_from_slice(&colors);
    palette[usize::from(CLEAR)] = CLEAR_COLOR;
    let indices: Vec<u8> = texels.iter().map(|t| t.and_then(|c| index.get(&c).copied()).unwrap_or(CLEAR)).collect();
    gs_gameui::options::picture_wad(&indices, cw, ch, &palette)
}

/// `texels`' colours brought to `most` at most, and which of them each one is: the colours cut in
/// two again and again where they are widest apart and most used (the median cut), each part
/// its mean.
fn few_colors(texels: impl Iterator<Item = [u8; 3]>, most: usize) -> (Vec<[u8; 3]>, HashMap<[u8; 3], u8>) {
    let mut used: BTreeMap<[u8; 3], u32> = BTreeMap::new();
    for c in texels {
        *used.entry(c).or_default() += 1;
    }
    if used.is_empty() {
        return (Vec::new(), HashMap::new());
    }
    type Part = Vec<([u8; 3], u32)>;
    // The channel a part is widest in, and how much it asks to be cut.
    let widest = |part: &Part| {
        let spread = |c: usize| {
            let (lo, hi) = part.iter().fold((255u8, 0u8), |(lo, hi), (p, _)| (lo.min(p[c]), hi.max(p[c])));
            u64::from(hi - lo)
        };
        let channel = (0..3).max_by_key(|&c| spread(c)).unwrap_or(0);
        (channel, spread(channel) * part.iter().map(|(_, n)| u64::from(*n)).sum::<u64>())
    };
    let first: Part = used.into_iter().collect();
    let mut parts = vec![(widest(&first), first)];
    while parts.len() < most {
        let Some(k) = (0..parts.len()).filter(|&k| parts[k].0.1 > 0).max_by_key(|&k| parts[k].0.1) else { break };
        let ((channel, _), mut part) = parts.swap_remove(k);
        part.sort_by_key(|(c, _)| c[channel]);
        let half = part.iter().map(|(_, n)| u64::from(*n)).sum::<u64>() / 2;
        let mut before = 0;
        let cut = part.iter().position(|(_, n)| {
            before += u64::from(*n);
            before > half
        });
        let rest = part.split_off(cut.unwrap_or(1).clamp(1, part.len() - 1));
        parts.extend([part, rest].map(|p| (widest(&p), p)));
    }
    let mut index = HashMap::new();
    let colors = parts
        .iter()
        .enumerate()
        .map(|(k, (_, part))| {
            index.extend(part.iter().map(|(c, _)| (*c, k as u8)));
            let n: u32 = part.iter().map(|(_, n)| n).sum();
            [0, 1, 2].map(|c| ((part.iter().map(|(p, n)| u32::from(p[c]) * n).sum::<u32>() + n / 2) / n) as u8)
        })
        .collect();
    (colors, index)
}

/// The spray file `wad` as the engine paints it, straight RGBA with its size: its palette's
/// colours but the clear index, or, where the last entry is another colour, that colour as
/// strong as the texel's index.
fn painted(wad: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let texture = gs_client::custom::decal_texture(wad)?;
    let data = texture.data?;
    let last = *data.palette.last()?;
    let rgba = data.mips[0].iter().flat_map(|&i| {
        if last != CLEAR_COLOR {
            return [last[0], last[1], last[2], i];
        }
        let [r, g, b] = data.palette.get(usize::from(i)).copied().unwrap_or_default();
        [r, g, b, if i == CLEAR { 0 } else { 255 }]
    });
    Some((texture.width, texture.height, rgba.collect()))
}

/// `#rrggbb`.
fn color(hex: &str) -> Option<[u8; 3]> {
    let n = u32::from_str_radix(hex.strip_prefix('#')?, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// A spray in the list: the original's logo of this name, or CS2's graffiti of this kit.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pick {
    Logo(String),
    Graffiti(String),
}

/// A pick and its colour (`cl_logocolor`'s value, or a tint's id).
type Shown = (Pick, String);

/// The row in settings: its panels, the values its variables have, what it lists and shows.
pub(crate) struct Spray {
    /// The original's files (none: no logos), and the language CS2's names are in.
    fs: Option<FileSystem>,
    language: String,
    list: Option<usize>,
    picture: Option<usize>,
    /// The drop-downs of the logos' colours and the graffiti's.
    logo_color: Option<usize>,
    tint: Option<usize>,
    logo: String,
    color: String,
    graffiti: String,
    tint_id: String,
    /// The sprays listed, read when settings first open.
    picks: Option<Vec<Pick>>,
    shown: Option<Shown>,
    /// The graffiti shown is painted in greys (it takes a colour).
    grey: bool,
    /// Picked by the player: the file is to be written.
    picked: bool,
}

impl Spray {
    pub fn new(tree: &Tree, content: usize, fs: Option<FileSystem>, language: &str) -> Spray {
        let of = |cvar: &str| (0..tree.panels.len()).find(|&i| tree.panels[i].kind == "DropDown" && tree.attr(i, "convar") == Some(cvar));
        Spray {
            fs,
            language: language.to_owned(),
            list: tree.find(content, LIST),
            picture: tree.find(content, PICTURE),
            logo_color: of(LOGO_COLOR),
            tint: of(TINT.0),
            logo: String::new(),
            color: String::new(),
            graffiti: String::new(),
            tint_id: TINT.1.to_owned(),
            picks: None,
            shown: None,
            grey: false,
            picked: false,
        }
    }

    /// The variables it goes by.
    pub const CVARS: [&str; 4] = [LOGO, LOGO_COLOR, GRAFFITI, TINT.0];

    /// The list's row, kept in its section.
    pub fn list(&self) -> Option<usize> {
        self.list
    }

    /// The variables' values as the game has them (`value`: one's).
    pub fn set_values(&mut self, doc: &mut Document, value: &dyn Fn(&str) -> Option<String>) {
        for (mine, name) in [(&mut self.logo, LOGO), (&mut self.color, LOGO_COLOR), (&mut self.graffiti, GRAFFITI), (&mut self.tint_id, TINT.0)] {
            if let Some(v) = value(name) {
                *mine = v.trim().to_owned();
            }
        }
        self.colors(doc);
    }

    /// The colours' row that goes with the spray shows: the logos', or the graffiti's.
    fn colors(&self, doc: &mut Document) {
        let logo = self.graffiti.is_empty();
        for (d, on) in [(self.logo_color, logo), (self.tint, !logo && self.grey)] {
            let Some(row) = d.and_then(|d| doc.tree.panels[d].parent) else { continue };
            for p in crate::settings::row_panels(&doc.tree, row) {
                if doc.tree.set_hidden(p, !on) {
                    doc.touch(p);
                }
            }
        }
    }

    fn wanted(&self) -> Shown {
        if self.graffiti.is_empty() { (Pick::Logo(self.logo.clone()), self.color.clone()) } else { (Pick::Graffiti(self.graffiti.clone()), self.tint_id.clone()) }
    }

    /// A pick in its lists: the console text it runs; whether it was one.
    pub fn event(&mut self, e: Event, out: &mut Vec<String>) -> bool {
        let Event::Chose(d, k) = e else { return false };
        if Some(d) == self.list {
            match self.picks.as_ref().and_then(|p| p.get(k)).cloned() {
                Some(Pick::Logo(name)) => {
                    out.extend([crate::settings::set(LOGO, &name), crate::settings::set(GRAFFITI, "")]);
                    self.logo = name;
                    self.graffiti.clear();
                }
                Some(Pick::Graffiti(kit)) => {
                    out.push(crate::settings::set(GRAFFITI, &kit));
                    self.graffiti = kit;
                }
                None => return true,
            }
        } else if Some(d) == self.logo_color {
            let Some((_, value)) = crate::legacy::LOGO_COLORS.get(k) else { return true };
            out.push(crate::settings::set(LOGO_COLOR, value));
            (*value).clone_into(&mut self.color);
        } else if Some(d) == self.tint {
            let Some((_, value)) = TINTS.get(k) else { return true };
            out.push(crate::settings::set(TINT.0, value));
            (*value).clone_into(&mut self.tint_id);
        } else {
            return false;
        }
        self.picked = true;
        true
    }

    /// With settings open: the list read and filled the first time, the spray shown brought to
    /// the one its variables name. The file of a spray just picked, to be written.
    pub fn refresh(&mut self, doc: &mut Document, pano: &mut Panorama) -> Option<Vec<u8>> {
        let list = self.list?;
        if self.picks.is_none() {
            let mut picks = Vec::new();
            let mut names = Vec::new();
            for logo in self.fs.iter().flat_map(|fs| gs_gameui::options::logo_names(fs.find("logos/*.bmp", None))) {
                names.push(logo.clone());
                picks.push(Pick::Logo(logo));
            }
            if let Some(catalog) = Catalog::shared(&self.language) {
                let mut graffiti: Vec<(&str, &str)> = catalog.graffiti.iter().map(|g| (catalog.text(&g.item_name), g.name.as_str())).collect();
                graffiti.sort_by_key(|(name, _)| name.to_lowercase());
                let kind = pano.text("CSGO_Type_Spray").unwrap_or_default();
                for (name, kit) in graffiti {
                    names.push(format!("{kind} | {name}"));
                    picks.push(Pick::Graffiti(kit.to_owned()));
                }
            }
            crate::settings::fill_options(doc, list, &names);
            self.picks = Some(picks);
        }
        let picked = std::mem::take(&mut self.picked);
        let wanted = self.wanted();
        if self.shown.as_ref() == Some(&wanted) && !picked {
            return None;
        }
        if let Some(k) = self.picks.as_ref().and_then(|p| p.iter().position(|p| same(p, &wanted.0))) {
            cs2_panorama::ui::choose(doc, list, k);
        }
        let wad = self.make(&wanted);
        let image = wad.as_deref().and_then(painted).and_then(|(w, h, rgba)| Image::raster(w, h, rgba));
        if let Some(p) = self.picture {
            // Each picture under a name of its own: those drawn before keep theirs.
            let name = format!("cs2port/spray/{wanted:?}");
            let shows = image.is_some();
            if let Some(image) = image {
                pano.set_image(&name, image);
            }
            doc.tree.set_src(p, shows.then_some(name.as_str()));
            doc.touch(p);
        }
        self.colors(doc);
        self.shown = Some(wanted);
        wad.filter(|_| picked)
    }

    /// The spray file of `pick` in `color`.
    fn make(&mut self, (pick, color_of): &Shown) -> Option<Vec<u8>> {
        match pick {
            Pick::Logo(name) => {
                let fs = self.fs.as_ref()?;
                gs_gameui::options::logo_wad(&|path| fs.read(path).ok(), name, color_of)
            }
            Pick::Graffiti(kit) => {
                let catalog = Catalog::shared(&self.language)?;
                let graffiti = catalog.graffiti.iter().find(|g| g.name == *kit)?;
                let path = Catalog::graffiti_texture(graffiti);
                let read = || cs2_assets::texture::decode(&cs2_assets::read_resource(&*cs2_assets::package()?, &path)?, 1024);
                let texture = read().map_err(|e| log::warn!("CS2 graffiti {path}: {e}")).ok()?;
                let picture = Picture { width: texture.width as usize, height: texture.height as usize, rgba: &texture.rgba };
                self.grey = picture.grey();
                let tint = catalog.graffiti_tints.iter().find(|(id, _)| id == color_of).and_then(|(_, hex)| color(hex));
                graffiti_wad(picture, tint.filter(|_| self.grey).unwrap_or([255; 3]))
            }
        }
    }
}

/// Whether `listed` is the spray `wanted` (a logo's name in any case, as the original finds it).
fn same(listed: &Pick, wanted: &Pick) -> bool {
    match (listed, wanted) {
        (Pick::Logo(a), Pick::Logo(b)) => a.eq_ignore_ascii_case(b),
        _ => listed == wanted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `width` × `height` picture of `texel`s.
    fn made_up(width: usize, height: usize, texel: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
        (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).flat_map(|(x, y)| texel(x, y)).collect()
    }

    #[test]
    fn a_picture_becomes_a_decal_the_engine_takes_in_its_colours_and_proportions() {
        // A box 200 × 100, half red, half white, in a clear 300 × 260 picture.
        let rgba = made_up(300, 260, |x, y| match (x, y) {
            (40..140, 90..190) => [255, 0, 0, 255],
            (140..240, 90..190) => [255, 255, 255, 255],
            _ => [0, 255, 0, 0],
        });
        let wad = graffiti_wad(Picture { width: 300, height: 260, rgba: &rgba }, [255, 128, 255]).expect("a spray");
        assert!(gs_client::custom::decal_texture(&wad).is_some());
        let (w, h, shown) = painted(&wad).expect("a decal the engine takes");
        assert_eq!((w, h), (128, 64), "the box's proportions, as large as a side may be");
        let at = |x: usize, y: usize| &shown[(y * w as usize + x) * 4..][..4];
        assert_eq!((at(5, 30), at(120, 30)), (&[255, 0, 0, 255][..], &[255, 128, 255, 255][..]), "tinted");
        // Taller than wide: clear at its sides.
        let tall = made_up(40, 300, |x, _| if (10..30).contains(&x) { [90, 90, 90, 255] } else { [0; 4] });
        let (w, h, shown) = painted(&graffiti_wad(Picture { width: 40, height: 300, rgba: &tall }, [255; 3]).expect("a spray")).expect("a decal");
        let row: Vec<u8> = (0..w as usize).map(|x| shown[(h as usize / 2 * w as usize + x) * 4 + 3]).collect();
        assert_eq!((h, row.iter().filter(|a| **a == 255).count()), (128, 9), "20 × 300 on 128: 8.5 across");
        assert_eq!((row[0], row[w as usize - 1]), (0, 0));
    }

    #[test]
    fn a_picture_of_every_colour_keeps_within_the_engines_size_and_palette() {
        let rgba = made_up(512, 512, |x, y| [(x / 2) as u8, (y / 2) as u8, ((x ^ y) / 2) as u8, 255]);
        let wad = graffiti_wad(Picture { width: 512, height: 512, rgba: &rgba }, [255; 3]).expect("a spray");
        assert!(wad.len() <= 20480, "{} bytes", wad.len());
        let (w, h, shown) = painted(&wad).expect("a decal the engine takes");
        assert_eq!((w, h), (112, 112), "the largest square the size leaves");
        assert!(shown.chunks_exact(4).all(|p| p[3] == 255), "no texel took the clear index");
        // Its colours stay near the picture's own.
        let far = shown.chunks_exact(4).enumerate().map(|(i, p)| {
            let (x, y) = ((i % 112) as f32 * 512.0 / 112.0, (i / 112) as f32 * 512.0 / 112.0);
            (f32::from(p[0]) - x / 2.0).abs().max((f32::from(p[1]) - y / 2.0).abs())
        });
        assert!(far.sum::<f32>() / 112.0 / 112.0 < 24.0);
    }

    #[test]
    fn a_clear_picture_is_no_spray() {
        assert_eq!(graffiti_wad(Picture { width: 8, height: 8, rgba: &[0; 256] }, [255; 3]), None);
    }
}
