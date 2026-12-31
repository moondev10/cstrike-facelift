//! CS2's own BC7 compressor, its `cs_compress_bc7`, run as its material system runs it on the
//! textures composite materials draw (`composite_material_use_gpu` and
//! `composite_material_use_bc7`, both 1): each level in a dispatch of its own, the last three
//! (4×4, 2×2 and 1×1) in one, a block's sixteen bytes written as the four words of a texel into
//! a texture a quarter the size, and copied from there into the compressed one.

use std::sync::Arc;

use crate::vfx::bind::ComputeSources;
use crate::vfx::{Compute, ComputePipe, Library, Samplers};

/// CS2's program, its combo of the last three levels (`D_4x4`), and the blocks a group of the
/// other's threads makes, across and down.
const PROGRAM: &str = "cs_compress_bc7";
const LAST: &str = "D_4x4";
const GROUP: u32 = 8;
/// A block's texels, across and down, and its bytes.
const BLOCK: u32 = 4;
const BLOCK_BYTES: u32 = 16;

pub struct Compressor {
    shader: Arc<Compute>,
    level: ComputePipe,
    last: ComputePipe,
    samplers: Samplers,
}

impl Compressor {
    /// `None` where the device takes no BC7, or without CS2's program.
    pub fn new(device: &wgpu::Device) -> Option<Compressor> {
        if !device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC) {
            return None;
        }
        let mut library = Library::new();
        let shader = library.compute(PROGRAM)?;
        let build = |last: i64| {
            let combo = shader.cs.dynamic_combo(0, &[(LAST, last)]).ok_or_else(|| "no such combo".to_owned())?;
            ComputePipe::build(device, &library, PROGRAM, &shader, (0, combo), &[], 0)
        };
        match build(0).and_then(|level| Ok((level, build(1)?))) {
            Ok((level, last)) => Some(Compressor { shader, level, last, samplers: Samplers::default() }),
            Err(e) => {
                log::warn!("CS2 shader {PROGRAM}: {e}: textures made here stay uncompressed");
                None
            }
        }
    }

    /// `source` in BC7, read as sRGB or as stored as `source` is: every level of an RGBA8
    /// texture drawn here, square and a power of two across, as CS2's composites are.
    pub fn compress(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, label: &str, source: &wgpu::Texture) -> wgpu::Texture {
        let (size, levels) = (source.width(), source.mip_level_count());
        // The texels as they are stored: what is read as sRGB is compressed as sRGB.
        let texels = source.create_view(&wgpu::TextureViewDescriptor { format: Some(source.format().remove_srgb_suffix()), ..Default::default() });
        let side = |level: u32| (size >> level).max(1);
        let blocks: Vec<wgpu::Texture> = (0..levels)
            .map(|level| {
                let across = side(level).div_ceil(BLOCK);
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("cs2 blocks"),
                    size: wgpu::Extent3d { width: across, height: across, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba32Uint,
                    usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                })
            })
            .collect();
        let views: Vec<wgpu::TextureView> = blocks.iter().map(|b| b.create_view(&Default::default())).collect();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(PROGRAM) });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(PROGRAM), timestamp_writes: None });
            for level in (0..levels).take_while(|&level| side(level) >= BLOCK) {
                let last = side(level) == BLOCK;
                let across = side(level) as f32;
                let values = self.shader.cs.values(&[("g_nMipLevel".into(), [level as f32; 4]), ("g_vImageSize".into(), [across, across, 0.0, 0.0])], &[]);
                let mut texture = |v: &cs2_assets::vcs::Variable, _: bool| match v.name.as_str() {
                    "OutputBC7Texture" => views.get(level as usize).cloned(),
                    "OutputBC7Texture_2x2" => views.get(level as usize + 1).cloned(),
                    "OutputBC7Texture_1x1" => views.get(level as usize + 2).cloned(),
                    _ => Some(texels.clone()),
                };
                let sources = ComputeSources { program: (&self.shader.cs, &values), blocks: &|_, _| None, texture: &mut texture, solid: &mut |_, _| texels.clone() };
                let pipe = if last { &self.last } else { &self.level };
                pass.set_pipeline(&pipe.pipeline);
                for (set, group) in (0..).zip(&pipe.bind_groups(device, &mut self.samplers, sources)) {
                    pass.set_bind_group(set, group, &[]);
                }
                if last {
                    pass.dispatch_workgroups(3, 1, 1);
                } else {
                    let groups = side(level).div_ceil(BLOCK * GROUP);
                    pass.dispatch_workgroups(groups, groups, 1);
                }
            }
        }
        let compressed = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bc7RgbaUnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[wgpu::TextureFormat::Bc7RgbaUnorm],
        });
        // (Through a buffer: textures of different formats are not copied into one another.)
        let stride = |across: u32| (across * BLOCK_BYTES).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let bytes = blocks.iter().map(|b| u64::from(stride(b.width())) * u64::from(b.height())).sum();
        let between = device.create_buffer(&wgpu::BufferDescriptor { label: Some("cs2 blocks"), size: bytes, usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut offset = 0;
        for (level, b) in (0..).zip(&blocks) {
            let across = b.width();
            let layout = wgpu::TexelCopyBufferLayout { offset, bytes_per_row: Some(stride(across)), rows_per_image: None };
            encoder.copy_texture_to_buffer(b.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &between, layout }, b.size());
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo { buffer: &between, layout },
                wgpu::TexelCopyTextureInfo { mip_level: level, ..compressed.as_image_copy() },
                wgpu::Extent3d { width: across * BLOCK, height: across * BLOCK, depth_or_array_layers: 1 },
            );
            offset += u64::from(stride(across)) * u64::from(across);
        }
        queue.submit([encoder.finish()]);
        compressed
    }
}
