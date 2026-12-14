//! Textures (`*.vtex_c`): the `DATA` block's header and extra data, then the mip chain after it,
//! smallest mip first, each optionally LZ4/zstd-compressed, a cube's six faces one after another
//! in each. [`load`] keeps the stored format (block-compressed data goes to the GPU as is);
//! [`decode`] gives RGBA8 (Panorama's images keep a PNG file there instead of mips).

use crate::compress;
use crate::error::{Reader, Result, malformed, slice};
use crate::resource::Resource;

const WHAT: &str = "texture";

const EXTRA_SHEET: u32 = 2;
const EXTRA_COMPRESSED_MIP_SIZE: u32 = 4;
const EXTRA_CUBEMAP_RADIANCE_SH: u32 = 5;
const FLAG_CUBE: u16 = 1 << 4;
const FLAG_VOLUME: u16 = 1 << 5;
const FLAG_ARRAY: u16 = 1 << 6;

// `VTexFormat`.
const DXT1: u8 = 1;
const DXT5: u8 = 2;
const RGBA8888: u8 = 4;
const RGBA16161616F: u8 = 10;
const BC6H: u8 = 19;
const BC7: u8 = 20;
const ATI2N: u8 = 21;
const ATI1N: u8 = 27;
const BGRA8888: u8 = 28;
const R8_UNORM: u8 = 33;
const PNG_RGBA8888: u8 = 16;
/// A PNG file too, compressed to DXT5 as the game loads it (the maps' screenshots).
const PNG_DXT5: u8 = 18;

pub struct Texture {
    pub width: u32,
    pub height: u32,
    /// RGBA8, row by row.
    pub rgba: Vec<u8>,
}

/// The stored pixel formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Bc1,
    Bc3,
    Bc4,
    Bc5,
    Bc6h,
    Bc7,
    Rgba8,
    Bgra8,
    /// One channel.
    R8,
    /// Half floats (position maps).
    Rgba16f,
}

impl Format {
    fn from_vtex(f: u8) -> Result<Self> {
        Ok(match f {
            DXT1 => Self::Bc1,
            DXT5 => Self::Bc3,
            ATI1N => Self::Bc4,
            ATI2N => Self::Bc5,
            BC6H => Self::Bc6h,
            BC7 => Self::Bc7,
            RGBA8888 => Self::Rgba8,
            BGRA8888 => Self::Bgra8,
            R8_UNORM => Self::R8,
            RGBA16161616F => Self::Rgba16f,
            f => return Err(malformed(WHAT, format!("unsupported format {f}"))),
        })
    }

    /// Bytes per 4×4 block, or per pixel for the plain formats (`None`).
    pub fn block_bytes(self) -> Option<usize> {
        match self {
            Self::Bc1 | Self::Bc4 => Some(8),
            Self::Bc3 | Self::Bc5 | Self::Bc6h | Self::Bc7 => Some(16),
            Self::Rgba8 | Self::Bgra8 | Self::R8 | Self::Rgba16f => None,
        }
    }

    /// Bytes per pixel of a plain format.
    pub fn pixel_bytes(self) -> usize {
        match self {
            Self::R8 => 1,
            Self::Rgba16f => 8,
            _ => 4,
        }
    }

    /// Bytes of a `width × height` image.
    pub fn image_bytes(self, width: usize, height: usize) -> usize {
        match self.block_bytes() {
            Some(b) => width.div_ceil(4).max(1) * height.div_ceil(4).max(1) * b,
            None => width * height * self.pixel_bytes(),
        }
    }
}

/// A texture's mip chain in its stored format, from the first level no larger than the size
/// asked for down to 1×1.
pub struct Mips {
    pub format: Format,
    /// The first level's size.
    pub width: u32,
    pub height: u32,
    /// 6 for a cube, 6 per cube of a cube array, its layers for an array, else 1.
    pub faces: u32,
    /// A volume's slices at the first level (halved with each level); 1 for the others.
    pub depth: u32,
    /// Largest first; each holds its faces (or layers, or a volume's slices) one after another
    /// (+X, −X, +Y, −Y, +Z up, −Z).
    pub levels: Vec<Vec<u8>>,
}

/// Bytes of one mip level `width × height` in `format`.
fn mip_bytes(format: u8, width: usize, height: usize) -> Result<usize> {
    Ok(Format::from_vtex(format)?.image_bytes(width, height))
}

struct Header {
    flags: u16,
    width: u16,
    height: u16,
    depth: u16,
    format: u8,
    mip_count: usize,
    /// The mip compression method and each stored level's (or level face's) packed size.
    compressed: Option<(u32, Vec<usize>)>,
    /// Where the mip data starts in the resource.
    data: usize,
}

fn header(res: &Resource) -> Result<Header> {
    let block = *res.find(b"DATA").ok_or_else(|| malformed(WHAT, "no DATA block"))?;
    let mut r = Reader::new(res.block_data(&block), WHAT);
    if r.u16()? != 1 {
        return Err(malformed(WHAT, "header version"));
    }
    let flags = r.u16()?;
    r.bytes(16)?; // reflectivity
    let (width, height, depth) = (r.u16()?, r.u16()?, r.u16()?);
    let format = r.u8()?;
    let mip_count = usize::from(r.u8()?.max(1));
    let _picmip = r.u32()?;
    let extra_at = r.pos();
    let extra_offset = r.u32()? as usize;
    let extra_count = r.u32()?;
    let mut compressed = None;
    r.seek(extra_at + extra_offset)?;
    for _ in 0..extra_count {
        let kind = r.u32()?;
        let at = r.pos();
        let offset = r.u32()? as usize;
        let _size = r.u32()?;
        let next = r.pos();
        if kind == EXTRA_COMPRESSED_MIP_SIZE {
            r.seek(at + offset)?;
            let method = r.u32()?;
            let sizes_at = r.pos();
            let sizes_offset = r.u32()? as usize;
            let count = r.u32()?;
            r.seek(sizes_at + sizes_offset)?;
            let sizes = (0..count).map(|_| r.i32().map(|s| s.max(0) as usize)).collect::<Result<Vec<_>>>()?;
            compressed = Some((method, sizes));
        }
        r.seek(next)?;
    }
    Ok(Header { flags, width, height, depth, format, mip_count, compressed, data: block.offset + block.size })
}

/// The texture's reflectivity as stored in its header (its average colour, linear), which
/// shaders read as `TextureAverageColor`.
pub fn reflectivity(res: &Resource) -> Result<[f32; 4]> {
    let block = *res.find(b"DATA").ok_or_else(|| malformed(WHAT, "no DATA block"))?;
    let mut r = Reader::new(res.block_data(&block), WHAT);
    r.bytes(4)?;
    let b = r.bytes(16)?;
    Ok(std::array::from_fn(|i| f32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]])))
}

/// Texture `path`'s reflectivity ([`reflectivity`]), reading of `vpk` its header and blocks
/// (the mips after them) only.
pub fn average(vpk: &crate::Vpk, path: &str) -> Result<[f32; 4]> {
    const HEAD: usize = 64 * 1024;
    let compiled = if path.ends_with("_c") { path.to_owned() } else { format!("{path}_c") };
    // Blocks past the first bytes (a cube's spherical harmonics): the whole file.
    match Resource::parse(vpk.read_prefix(&compiled, HEAD)?) {
        Ok(res) => reflectivity(&res),
        Err(_) => reflectivity(&Resource::parse(vpk.read(&compiled)?)?),
    }
}

impl Header {
    /// The faces (cube faces, array layers, volume slices) stored at `level`.
    fn faces(&self, level: usize) -> usize {
        let depth = usize::from(self.depth.max(1));
        if self.flags & FLAG_VOLUME != 0 {
            (depth >> level).max(1)
        } else if self.flags & FLAG_CUBE != 0 {
            6 * if self.flags & FLAG_ARRAY != 0 { depth } else { 1 }
        } else if self.flags & FLAG_ARRAY != 0 {
            depth
        } else {
            1
        }
    }

    fn mip_size(&self, level: usize) -> (usize, usize) {
        ((usize::from(self.width) >> level).max(1), (usize::from(self.height) >> level).max(1))
    }

    /// The first level no larger than `max_size` on either side.
    fn first_level(&self, max_size: u32) -> usize {
        (0..self.mip_count)
            .find(|&l| {
                let (w, h) = self.mip_size(l);
                w.max(h) <= max_size as usize
            })
            .unwrap_or(self.mip_count - 1)
    }

    /// Each stored level's raw size and its packed pieces (one per face when they are packed
    /// apart), smallest level first as stored.
    fn level_layout(&self, level: usize) -> Result<(usize, Vec<usize>)> {
        let (w, h) = self.mip_size(level);
        let faces = self.faces(level);
        let face_raw = mip_bytes(self.format, w, h)?;
        let raw = face_raw * faces;
        let packed = match &self.compressed {
            Some((_, sizes)) if sizes.len() == self.mip_count * faces && faces > 1 => (0..faces).map(|f| sizes.get(level * faces + f).copied().unwrap_or(face_raw).min(face_raw)).collect(),
            Some((_, sizes)) => vec![sizes.get(level).copied().unwrap_or(raw).min(raw)],
            None => vec![raw],
        };
        Ok((raw, packed))
    }

    /// The levels from `first` down, each decompressed, all faces.
    fn read_levels(&self, res: &Resource, first: usize) -> Result<Vec<Vec<u8>>> {
        let data = res.bytes();
        let mut pos = self.data;
        let mut levels = vec![Vec::new(); self.mip_count - first];
        // Stored smallest first.
        for l in (0..self.mip_count).rev() {
            let (raw, packed) = self.level_layout(l)?;
            if l < first {
                break;
            }
            let total_packed: usize = packed.iter().sum();
            let mut out = Vec::with_capacity(raw);
            let piece_raw = raw / packed.len();
            let mut at = pos;
            for &p in &packed {
                let bytes = slice(data, at, p, WHAT)?;
                if p < piece_raw {
                    match self.compressed.as_ref().map(|(m, _)| *m) {
                        Some(1) => out.extend(compress::lz4(bytes, piece_raw, WHAT)?),
                        Some(2) => out.extend(compress::zstd(bytes, piece_raw, WHAT)?),
                        m => return Err(malformed(WHAT, format!("mip compression {m:?}"))),
                    }
                } else {
                    out.extend_from_slice(bytes);
                }
                at += p;
            }
            pos += total_packed;
            levels[l - first] = out;
        }
        Ok(levels)
    }
}

/// The mip chain from the first level no larger than `max_size` on either side, as stored.
pub fn load(res: &Resource, max_size: u32) -> Result<Mips> {
    let h = header(res)?;
    let first = h.first_level(max_size);
    let (w, ht) = h.mip_size(first);
    let depth = if h.flags & FLAG_VOLUME != 0 { h.faces(first) as u32 } else { 1 };
    let faces = if depth > 1 { 1 } else { h.faces(first) as u32 };
    Ok(Mips { format: Format::from_vtex(h.format)?, width: w as u32, height: ht as u32, faces, depth, levels: h.read_levels(res, first)? })
}

/// What [`load`] (a PNG: [`decode`]) gives of `res` no larger than `max_size`, without its
/// texels: the first level's size and how many levels there are.
pub fn extent(res: &Resource, max_size: u32) -> Result<(u32, u32, u32)> {
    let h = header(res)?;
    if matches!(h.format, PNG_RGBA8888 | PNG_DXT5) {
        let file = std::io::Cursor::new(res.bytes().get(h.data..).unwrap_or_default());
        let (w, ht) = image::ImageReader::with_format(file, image::ImageFormat::Png).into_dimensions().map_err(|e| malformed(WHAT, format!("PNG: {e}")))?;
        let (w, ht) = png_size(w, ht, max_size);
        return Ok((w, ht, 1));
    }
    Format::from_vtex(h.format)?;
    let first = h.first_level(max_size);
    let (w, ht) = h.mip_size(first);
    Ok((w as u32, ht as u32, (h.mip_count - first) as u32))
}

/// The largest mip level of `res` no bigger than `max_size` on either side, as RGBA8 (a cube's
/// first face).
pub fn decode(res: &Resource, max_size: u32) -> Result<Texture> {
    let h = header(res)?;
    if matches!(h.format, PNG_RGBA8888 | PNG_DXT5) {
        return decode_png(res.bytes().get(h.data..).unwrap_or_default(), max_size);
    }
    let level = h.first_level(max_size);
    let bytes = h.read_levels(res, level)?.into_iter().next().unwrap_or_default();
    let (w, ht) = h.mip_size(level);
    let rgba = to_rgba8(Format::from_vtex(h.format)?, &bytes, w, ht)?;
    Ok(Texture { width: w as u32, height: ht as u32, rgba })
}

/// A sprite sheet's frame: how long it shows and its first image's cropped and uncropped boxes
/// (texture coordinates `u0 v0 u1 v1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub time: f32,
    pub cropped: [f32; 4],
    pub uncropped: [f32; 4],
}

/// A sprite sheet's sequence: whether it holds its last frame (else loops) and its frames.
#[derive(Debug, Clone, PartialEq)]
pub struct Sequence {
    pub clamp: bool,
    pub frames: Vec<Frame>,
}

/// The sprite sheet's sequences (the `SHEET` extra data), in order; none without a sheet.
pub fn sheet(res: &Resource) -> Result<Vec<Sequence>> {
    let block = *res.find(b"DATA").ok_or_else(|| malformed(WHAT, "no DATA block"))?;
    let mut r = Reader::new(res.block_data(&block), WHAT);
    if !seek_extra(&mut r, EXTRA_SHEET)? {
        return Ok(Vec::new());
    }
    read_sheet(&mut r)
}

/// A cube (array)'s radiance as spherical harmonics (the `CUBEMAP_RADIANCE_SH` extra data), per
/// cube: red's nine coefficients, then green's, then blue's; none without it.
pub fn radiance_sh(res: &Resource) -> Result<Vec<[f32; 27]>> {
    let block = *res.find(b"DATA").ok_or_else(|| malformed(WHAT, "no DATA block"))?;
    let mut r = Reader::new(res.block_data(&block), WHAT);
    if !seek_extra(&mut r, EXTRA_CUBEMAP_RADIANCE_SH)? {
        return Ok(Vec::new());
    }
    // Where the coefficients are from here and how many.
    let at = r.pos();
    let offset = r.u32()? as usize;
    let count = r.u32()? as usize;
    r.seek(at + offset)?;
    let values = (0..count).map(|_| r.u32().map(f32::from_bits)).collect::<Result<Vec<f32>>>()?;
    Ok(values.chunks_exact(27).map(|c| std::array::from_fn(|i| c[i])).collect())
}

/// Moves `r` to the extra data of `kind`; false without any.
fn seek_extra(r: &mut Reader, kind: u32) -> Result<bool> {
    // Past the version, flags, reflectivity, size, format, mip count and picmip.
    r.seek(32)?;
    let extra_at = r.pos();
    let extra_offset = r.u32()? as usize;
    let extra_count = r.u32()?;
    r.seek(extra_at + extra_offset)?;
    for _ in 0..extra_count {
        let found = r.u32()?;
        let at = r.pos();
        let offset = r.u32()? as usize;
        let _size = r.u32()?;
        if found == kind {
            r.seek(at + offset)?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// A sheet: its version and sequence count, then 32 bytes a sequence (its id, whether it
/// clamps, its frames' offset from there and count, …), a frame being its display time and its
/// images' offset and count, an image its cropped and uncropped boxes.
fn read_sheet(r: &mut Reader) -> Result<Vec<Sequence>> {
    let _version = r.u32()?;
    let count = r.u32()? as usize;
    let f32_ = |r: &mut Reader| r.u32().map(f32::from_bits);
    let rect = |r: &mut Reader| -> Result<[f32; 4]> { Ok([f32_(r)?, f32_(r)?, f32_(r)?, f32_(r)?]) };
    let mut out = Vec::with_capacity(count.min(256));
    for _ in 0..count {
        let at = r.pos();
        r.seek(at + 4)?;
        let clamp = r.u32()? & 0xFF != 0;
        let frames = at + 8 + r.u32()? as usize;
        let n = r.u32()? as usize;
        r.seek(frames)?;
        let mut sequence = Sequence { clamp, frames: Vec::with_capacity(n.min(256)) };
        for _ in 0..n {
            let time = f32_(r)?;
            let images = r.pos() + r.u32()? as usize;
            let image_count = r.u32()?;
            let after = r.pos();
            if image_count > 0 {
                r.seek(images)?;
                sequence.frames.push(Frame { time, cropped: rect(r)?, uncropped: rect(r)? });
            }
            r.seek(after)?;
        }
        out.push(sequence);
        r.seek(at + 32)?;
    }
    Ok(out)
}

/// A PNG file as RGBA8, shrunk to fit `max_size` on either side.
fn decode_png(file: &[u8], max_size: u32) -> Result<Texture> {
    let image = image::load_from_memory_with_format(file, image::ImageFormat::Png).map_err(|e| malformed(WHAT, format!("PNG: {e}")))?.to_rgba8();
    let (w, h) = image.dimensions();
    let size = png_size(w, h, max_size);
    let image = if size == (w, h) { image } else { image::imageops::resize(&image, size.0, size.1, image::imageops::FilterType::Triangle) };
    Ok(Texture { width: image.width(), height: image.height(), rgba: image.into_raw() })
}

/// A `w` × `h` PNG's size no larger than `max_size` on either side.
fn png_size(w: u32, h: u32, max_size: u32) -> (u32, u32) {
    if w.max(h) <= max_size {
        return (w, h);
    }
    let scale = max_size as f32 / w.max(h) as f32;
    let size = |v: u32| ((v as f32 * scale).round() as u32).max(1);
    (size(w), size(h))
}

/// One `width × height` image (a mip level's face) as RGBA8.
pub fn to_rgba8(format: Format, data: &[u8], width: usize, height: usize) -> Result<Vec<u8>> {
    match format {
        Format::Rgba8 => Ok(slice(data, 0, width * height * 4, WHAT)?.to_vec()),
        Format::Bgra8 => Ok(slice(data, 0, width * height * 4, WHAT)?.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect()),
        Format::R8 => Ok(slice(data, 0, width * height, WHAT)?.iter().flat_map(|&r| [r, 0, 0, 255]).collect()),
        Format::Rgba16f => Ok(slice(data, 0, width * height * 8, WHAT)?
            .chunks_exact(2)
            .map(|h| (half_to_f32(u16::from_le_bytes([h[0], h[1]])).clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect()),
        _ => {
            let mut pixels = vec![0u32; width * height];
            let decoded = match format {
                Format::Bc1 => texture2ddecoder::decode_bc1(data, width, height, &mut pixels),
                Format::Bc3 => texture2ddecoder::decode_bc3(data, width, height, &mut pixels),
                Format::Bc7 => texture2ddecoder::decode_bc7(data, width, height, &mut pixels),
                Format::Bc4 => texture2ddecoder::decode_bc4(data, width, height, &mut pixels),
                Format::Bc5 => texture2ddecoder::decode_bc5(data, width, height, &mut pixels),
                _ => texture2ddecoder::decode_bc6(data, width, height, &mut pixels, false),
            };
            decoded.map_err(|e| malformed(WHAT, e))?;
            // The decoder's pixels are little-endian BGRA.
            Ok(pixels.iter().flat_map(|p| {
                let [b, g, r, a] = p.to_le_bytes();
                [r, g, b, a]
            }).collect())
        }
    }
}

/// An IEEE half float's value.
fn half_to_f32(h: u16) -> f32 {
    let (sign, exp, man) = (if h & 0x8000 != 0 { -1.0 } else { 1.0 }, i32::from((h >> 10) & 0x1F), f32::from(h & 0x3FF));
    sign * match exp {
        0 => man * 2f32.powi(-24),
        31 if man == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        e => (1.0 + man / 1024.0) * 2f32.powi(e - 15),
    }
}
