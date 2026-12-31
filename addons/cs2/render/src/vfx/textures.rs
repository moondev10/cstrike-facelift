//! CS2 textures on the GPU: the stored mip chain uploaded as is when the device takes block
//! compression (CS2's textures are BC1–BC7), else decoded to RGBA8; cached by resource, so the
//! many materials sharing CS2's default textures share one upload, for as long as something
//! holds it ([`Textures::let_go`]).

use std::collections::HashMap;
use std::sync::Arc;

use cs2_assets::texture::{self, Format, Mips};
use cs2_assets::{Vpk, read_resource};

/// Largest texture side uploaded; the chain below it comes along.
const MAX_TEXTURE: u32 = 2048;

pub struct Textures {
    /// The device takes BC formats.
    bc: bool,
    /// By resource and colour space.
    cache: HashMap<(String, bool), Held>,
    /// Those got since they were last taken ([`Textures::taken`]).
    got: Vec<Held>,
    solid: HashMap<[u8; 5], wgpu::TextureView>,
}

/// A texture read, for as long as what draws it holds this; `None` after a failed load (not
/// retried).
pub type Held = Arc<Option<wgpu::TextureView>>;

impl Textures {
    pub fn new(device: &wgpu::Device) -> Self {
        Self { bc: device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC), cache: HashMap::new(), got: Vec::new(), solid: HashMap::new() }
    }

    /// Texture resource `path` (`….vtex`), sRGB-decoded when `srgb`; `None` when it cannot be
    /// read (or is an array: [`Textures::layer`]).
    pub fn get(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, vpk: &Vpk, path: &str, srgb: bool) -> Option<wgpu::TextureView> {
        let held = self.read(device, queue, vpk, path, srgb);
        let view = held.as_ref().clone();
        self.got.push(held);
        view
    }

    /// [`Textures::get`] for a moment: what another texture is made of, which nothing is to hold
    /// once that is made.
    pub fn lend(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, vpk: &Vpk, path: &str, srgb: bool) -> Option<wgpu::TextureView> {
        self.read(device, queue, vpk, path, srgb).as_ref().clone()
    }

    /// The textures got since this was last asked, for what draws them to hold.
    pub fn taken(&mut self) -> Vec<Held> {
        std::mem::take(&mut self.got)
    }

    /// Lets go the textures nothing holds: those lent, and those whose models are gone.
    pub fn let_go(&mut self) {
        self.cache.retain(|_, held| held.is_none() || Arc::strong_count(held) > 1);
    }

    fn read(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, vpk: &Vpk, path: &str, srgb: bool) -> Held {
        let bc = self.bc;
        self.cache
            .entry((path.to_owned(), srgb))
            .or_insert_with(|| {
                let mips = read_resource(vpk, path).and_then(|r| texture::load(&r, MAX_TEXTURE));
                let mips = mips.and_then(|m| if m.faces == 1 || m.faces == 6 { Ok(m) } else { Err(cs2_assets::Error::NotFound(format!("{path}: an array of {} layers", m.faces))) });
                Arc::new(match mips.and_then(|m| upload(device, queue, path, &m, srgb, bc)) {
                    Ok(t) => Some(t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(dimension(&t)), ..Default::default() })),
                    Err(e) => {
                        log::warn!("CS2 texture {path}: {e}");
                        None
                    }
                })
            })
            .clone()
    }

    /// Layer `layer` of texture array `path` (linear), as a 2D texture; `None` when it cannot
    /// be read or has no such layer.
    pub fn layer(&self, device: &wgpu::Device, queue: &wgpu::Queue, vpk: &Vpk, path: &str, layer: u32) -> Option<wgpu::TextureView> {
        let loaded = read_resource(vpk, path).and_then(|r| texture::load(&r, MAX_TEXTURE)).and_then(|m| {
            if layer < m.faces { upload(device, queue, path, &m, false, self.bc) } else { Err(cs2_assets::Error::NotFound(format!("{path}: layer {layer} of {}", m.faces))) }
        });
        match loaded {
            Ok(t) => Some(t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2), base_array_layer: layer, array_layer_count: Some(1), ..Default::default() })),
            Err(e) => {
                log::warn!("CS2 texture {path}: {e}");
                None
            }
        }
    }

    /// A 1×1 texture of one colour (a material's missing texture).
    pub fn solid(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, rgba: [u8; 4], srgb: bool) -> wgpu::TextureView {
        let [r, g, b, a] = rgba;
        self.solid
            .entry([r, g, b, a, u8::from(srgb)])
            .or_insert_with(|| {
                let mips = Mips { format: Format::Rgba8, width: 1, height: 1, faces: 1, depth: 1, levels: vec![rgba.to_vec()] };
                match upload(device, queue, "cs2 solid", &mips, srgb, false) {
                    Ok(t) => t.create_view(&Default::default()),
                    // Uploading one RGBA8 pixel cannot fail to decode.
                    Err(_) => device.create_texture(&texture_desc("cs2 solid", 1, 1, (1, 1), 1, wgpu::TextureFormat::Rgba8Unorm)).create_view(&Default::default()),
                }
            })
            .clone()
    }

    /// A cube of one colour (no environment to reflect).
    pub fn solid_cube(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, rgba: [u8; 4]) -> wgpu::TextureView {
        let mips = Mips { format: Format::Rgba8, width: 1, height: 1, faces: 6, depth: 1, levels: vec![rgba.repeat(6)] };
        let texture = match upload(device, queue, "cs2 solid cube", &mips, false, false) {
            Ok(t) => t,
            // Uploading six RGBA8 pixels cannot fail to decode.
            Err(_) => device.create_texture(&texture_desc("cs2 solid cube", 1, 1, (6, 1), 1, wgpu::TextureFormat::Rgba8Unorm)),
        };
        texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::Cube), ..Default::default() })
    }
}

/// An RGBA8 texture's top level read back: its size and its pixels' bytes, rows from the top.
pub fn read_rgba8(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Result<(u32, u32, Vec<u8>), String> {
    let (width, height) = (texture.width(), texture.height());
    let row = width * 4;
    let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("cs2 readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("cs2 readback") });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(height) } },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| format!("device poll: {e}"))?;
    rx.recv().map_err(|e| format!("map callback dropped: {e}"))?.map_err(|e| format!("buffer map: {e}"))?;
    let mapped = slice.get_mapped_range().map_err(|e| format!("mapped range: {e}"))?;
    let pixels = mapped.chunks_exact(padded as usize).take(height as usize).flat_map(|r| &r[..row as usize]).copied().collect();
    Ok((width, height, pixels))
}

fn dimension(t: &wgpu::Texture) -> wgpu::TextureViewDimension {
    match (t.dimension(), t.depth_or_array_layers()) {
        (wgpu::TextureDimension::D3, _) => wgpu::TextureViewDimension::D3,
        (_, 6) => wgpu::TextureViewDimension::Cube,
        _ => wgpu::TextureViewDimension::D2,
    }
}

/// A texture of `faces` layers, or a volume `depth` slices deep.
fn texture_desc(label: &str, width: u32, height: u32, (faces, depth): (u32, u32), mips: u32, format: wgpu::TextureFormat) -> wgpu::TextureDescriptor<'_> {
    wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: faces.max(depth) },
        mip_level_count: mips,
        sample_count: 1,
        dimension: if depth > 1 { wgpu::TextureDimension::D3 } else { wgpu::TextureDimension::D2 },
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    }
}

/// The wgpu format storing `format` as is.
fn gpu_format(format: Format, srgb: bool) -> wgpu::TextureFormat {
    use wgpu::TextureFormat as F;
    match (format, srgb) {
        (Format::Bc1, false) => F::Bc1RgbaUnorm,
        (Format::Bc1, true) => F::Bc1RgbaUnormSrgb,
        (Format::Bc3, false) => F::Bc3RgbaUnorm,
        (Format::Bc3, true) => F::Bc3RgbaUnormSrgb,
        (Format::Bc4, _) => F::Bc4RUnorm,
        (Format::Bc5, _) => F::Bc5RgUnorm,
        (Format::Bc6h, _) => F::Bc6hRgbUfloat,
        (Format::Bc7, false) => F::Bc7RgbaUnorm,
        (Format::Bc7, true) => F::Bc7RgbaUnormSrgb,
        (Format::Rgba8, false) => F::Rgba8Unorm,
        (Format::Rgba8, true) | (Format::Bgra8, true) => F::Rgba8UnormSrgb,
        (Format::Bgra8, false) => F::Rgba8Unorm,
        (Format::R8, _) => F::R8Unorm,
        (Format::Rgba16f, _) => F::Rgba16Float,
    }
}

/// The most bytes of a texture written to the queue at once ([`upload`]).
const BAND_BYTES: usize = 256 * 1024;

/// Uploads every level and face (or a volume's slices) of `mips`; block-compressed data stays
/// compressed when `bc` and the size allows it (a compressed volume also needs the device to
/// take compressed volumes), else it is decoded to RGBA8 level by level.
pub fn upload(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, mips: &Mips, srgb: bool, bc: bool) -> cs2_assets::Result<wgpu::Texture> {
    put(device, queue, label, mips, srgb, bc, false)
}

/// [`upload`]ed to be read both ways: its view as the texels are stored, and as sRGB where their
/// format has that.
pub fn upload_both(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, mips: &Mips, bc: bool) -> cs2_assets::Result<(wgpu::Texture, wgpu::TextureView, Option<wgpu::TextureView>)> {
    let texture = put(device, queue, label, mips, false, bc, true)?;
    let view = texture.create_view(&Default::default());
    let srgb = Some(texture.format().add_srgb_suffix()).filter(|f| *f != texture.format());
    let srgb = srgb.map(|format| texture.create_view(&wgpu::TextureViewDescriptor { format: Some(format), ..Default::default() }));
    Ok((texture, view, srgb))
}

/// [`upload`], or with `both` [`upload_both`]'s texture.
fn put(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, mips: &Mips, srgb: bool, bc: bool, both: bool) -> cs2_assets::Result<wgpu::Texture> {
    let compressed = mips.format.block_bytes().is_some();
    let volume_ok = mips.depth <= 1 || device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC_SLICED_3D);
    let keep = !compressed || (bc && volume_ok && mips.width.is_multiple_of(4) && mips.height.is_multiple_of(4));
    let format = if keep {
        gpu_format(mips.format, srgb)
    } else if srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let stored = if keep { mips.format } else { Format::Rgba8 };
    let twin = [format.add_srgb_suffix()];
    let view_formats = if both && twin[0] != format { &twin[..] } else { &[] };
    let texture = device.create_texture(&wgpu::TextureDescriptor { view_formats, ..texture_desc(label, mips.width, mips.height, (mips.faces, mips.depth), mips.levels.len() as u32, format) });
    for (level, data) in mips.levels.iter().enumerate() {
        let (w, h) = ((mips.width >> level).max(1) as usize, (mips.height >> level).max(1) as usize);
        let face_bytes = mips.format.image_bytes(w, h);
        let faces = if mips.depth > 1 { (mips.depth >> level).max(1) } else { mips.faces };
        for face in 0..faces as usize {
            let piece = data.get(face * face_bytes..(face + 1) * face_bytes).ok_or_else(|| cs2_assets::Error::NotFound(format!("{label}: level {level} face {face} data")))?;
            let pixels = if keep {
                match mips.format {
                    Format::Bgra8 => piece.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect(),
                    _ => piece.to_vec(),
                }
            } else {
                texture::to_rgba8(mips.format, piece, w, h)?
            };
            let (bytes_per_row, rows, extent) = match stored.block_bytes() {
                Some(b) => (w.div_ceil(4) * b, h.div_ceil(4), (w.div_ceil(4) * 4, h.div_ceil(4) * 4)),
                None => (w * stored.pixel_bytes(), h, (w, h)),
            };
            // In bands of rows: a write holds the queue while it copies, and a texture read on
            // a loading thread must not hold it from the frame being drawn for a whole level.
            let band = (BAND_BYTES / bytes_per_row.max(1)).max(1);
            let row_texels = extent.1 / rows.max(1);
            for (i, part) in pixels.chunks(band * bytes_per_row.max(1)).enumerate() {
                let part_rows = part.len() / bytes_per_row.max(1);
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: level as u32, origin: wgpu::Origin3d { x: 0, y: (i * band * row_texels) as u32, z: face as u32 }, aspect: wgpu::TextureAspect::All },
                    part,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row as u32), rows_per_image: Some(part_rows as u32) },
                    wgpu::Extent3d { width: extent.0 as u32, height: (part_rows * row_texels) as u32, depth_or_array_layers: 1 },
                );
            }
        }
    }
    Ok(texture)
}
