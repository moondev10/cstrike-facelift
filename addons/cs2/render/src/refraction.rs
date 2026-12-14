//! The frame behind the water as csgo_water_fancy reads it, client.dll's "Water" layers before
//! the water (`sub_1811D2410`, `r_csgo_water_refraction` 1): the frame's light resolved into a
//! target of its own ("WaterRefractionColorResolve" into `water_refract_color_resolve`, the
//! frame's size and format at one sample) and the depth already resolved copied into another
//! (`r_csgo_gpu_opt_water_refraction_resolve` 1: "WaterRefractionDepthCopy" into
//! `water_refract_depth_resolve`): here the depth prepass's ([`crate::aoproxy`], CS2's "Depth
//! Prepass" of the opaque geometry), its first sample.

/// The water's view of the frame of a size: its light ([`crate::post::FORMAT`]) and depth
/// (`R32Float`, the depth buffer's value).
#[derive(Debug)]
pub struct Refraction {
    pub size: (u32, u32),
    pub color: wgpu::TextureView,
    pub depth: wgpu::TextureView,
}

/// The depth's format.
pub const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

impl Refraction {
    pub fn new(device: &wgpu::Device, size: (u32, u32)) -> Refraction {
        let texture = |label: &str, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: size.0.max(1), height: size.1.max(1), depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        Refraction {
            size,
            color: texture("cs2 water refract color resolve", crate::post::FORMAT, wgpu::TextureUsages::COPY_DST),
            depth: texture("cs2 water refract depth resolve", DEPTH, wgpu::TextureUsages::empty()),
        }
    }

    /// Records the resolve of the frame's light drawn so far (`light`: its size, `samples`
    /// samples) into its own.
    pub fn copy(&self, encoder: &mut wgpu::CommandEncoder, light: &wgpu::TextureView, samples: u32) {
        if samples > 1 {
            // A pass that keeps the light and resolves it (the samples averaged).
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cs2 water refraction color resolve"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: light, depth_slice: None, resolve_target: Some(&self.color), ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            return;
        }
        let size = wgpu::Extent3d { width: self.size.0.max(1), height: self.size.1.max(1), depth_or_array_layers: 1 };
        encoder.copy_texture_to_texture(light.texture().as_image_copy(), self.color.texture().as_image_copy(), size);
    }
}
