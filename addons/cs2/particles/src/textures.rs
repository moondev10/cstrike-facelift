//! The textures a document's or an effect's draws read: what names one, the texels one holds,
//! and one on the GPU, made and written.

/// A texture among those a draw's textures are named from (a document's, an effect's).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TexId(pub u32);

/// A texture's texels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TexFormat {
    /// Premultiplied RGBA, 4 bytes a texel.
    Rgba,
    /// Coverage (a glyph's, a blurred shadow's), a byte a texel.
    Coverage,
    /// Straight RGBA as CS2 stores a texture, 4 bytes a texel, `levels` mips (written whole,
    /// level 0 first); read as sRGB or not as the shader reading it says.
    Straight { levels: u32 },
    /// A particle sheet's rows (`spritecard`'s sheet texture): RGBA, 16-bit normalized.
    Sheet,
}

/// A texture of `format` and `size`, clear, its view, and its view read as sRGB where its texels
/// are read either way. A sheet's 16-bit texels are half floats where the device has no 16-bit
/// normalized textures.
pub fn create_texture(device: &wgpu::Device, format: TexFormat, (width, height): (u32, u32)) -> (wgpu::Texture, wgpu::TextureView, Option<wgpu::TextureView>) {
    let unorm16 = device.features().contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM);
    let (texture_format, levels, srgb) = match format {
        TexFormat::Rgba => (wgpu::TextureFormat::Rgba8Unorm, 1, None),
        TexFormat::Coverage => (wgpu::TextureFormat::R8Unorm, 1, None),
        TexFormat::Straight { levels } => (wgpu::TextureFormat::Rgba8Unorm, levels.max(1), Some(wgpu::TextureFormat::Rgba8UnormSrgb)),
        TexFormat::Sheet if unorm16 => (wgpu::TextureFormat::Rgba16Unorm, 1, None),
        TexFormat::Sheet => (wgpu::TextureFormat::Rgba16Float, 1, None),
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("cs2 texture"),
        size: wgpu::Extent3d { width: width.max(1), height: height.max(1), depth_or_array_layers: 1 },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: texture_format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: srgb.as_slice(),
    });
    let view = texture.create_view(&Default::default());
    let srgb = srgb.map(|f| texture.create_view(&wgpu::TextureViewDescriptor { format: Some(f), ..Default::default() }));
    (texture, view, srgb)
}

/// `data` written into `texture` (of `format`) at `x y`, `width` × `height`: each level whole
/// after the one above it (a texture written at once).
pub fn write_texture(device: &wgpu::Device, queue: &wgpu::Queue, (texture, format): (&wgpu::Texture, TexFormat), [x, y, width, height]: [u32; 4], data: &[u8]) {
    let size = texture.size();
    if width == 0 || height == 0 || x + width > size.width || y + height > size.height {
        return;
    }
    let unorm16 = device.features().contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM);
    let (texel, levels) = match format {
        TexFormat::Rgba => (4, 1),
        TexFormat::Coverage => (1, 1),
        TexFormat::Straight { .. } => (4, texture.mip_level_count()),
        TexFormat::Sheet => (8, 1),
    };
    let half: Vec<u8>;
    let data = match format {
        TexFormat::Sheet if !unorm16 => {
            half = data.chunks_exact(2).flat_map(|c| half_float(f32::from(u16::from_le_bytes([c[0], c[1]])) / 65535.0).to_le_bytes()).collect();
            &half[..]
        }
        _ => data,
    };
    let mut at = 0usize;
    for level in 0..levels {
        let (w, h) = ((width >> level).max(1), (height >> level).max(1));
        let len = (w * h * texel) as usize;
        let Some(bytes) = data.get(at..at + len) else { return };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture, mip_level: level, origin: wgpu::Origin3d { x: x >> level, y: y >> level, z: 0 }, aspect: wgpu::TextureAspect::All },
            bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * texel), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        at += len;
    }
}

/// `v` (0..1) as an IEEE half float's bits.
fn half_float(v: f32) -> u16 {
    let v = v.clamp(0.0, 1.0);
    if v < 6.103_515_6e-5 {
        // Subnormal: in steps of 2^-24.
        return (v * 16_777_216.0).round() as u16;
    }
    let bits = v.to_bits();
    let exp = (((bits >> 23) & 0xFF) + 15 - 127) << 10;
    (exp | ((bits >> 13) & 0x3FF)) as u16 + ((bits >> 12) & 1) as u16
}

