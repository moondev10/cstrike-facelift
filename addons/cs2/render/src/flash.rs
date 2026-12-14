//! CS2's flashbang blinding: client.dll's "FlashbangOverlay" layer (`sub_1811D5120`), drawn
//! onto the frame's output (`OutputColor`) with `materials/effects/flashbang_overlay/
//! csgo_flashbang_overlay.vmat`: white by `FlashbangAlpha` and, by `FlashbangScreenshotAlpha`,
//! the frame as it was when the flash began (`FlashbangFrameTexture`, grabbed once by
//! "FlashbangResolveLayer", `sub_181217810`) four times over.
//!
//! The two alphas are the pawn's `m_flFlashOverlayAlpha` and `m_flFlashScreenshotAlpha`
//! (`sub_1808CA8E0`, over 255): for a flash of `m_flFlashDuration` and `m_flFlashMaxAlpha`, in
//! its first [`BUILD_UP`] seconds both rise to the maximum; after, the screenshot's falls evenly
//! to nothing over the duration, and the overlay's stays full until [`FADE`] seconds are left,
//! then falls as their share squared. See [`Params::of`] for what is taken of it here.

/// `sub_1808CAA50`: how long the flash builds up for.
pub const BUILD_UP: f32 = 0.094_444_446;
/// The last seconds of a flash, over which CS2's overlay fades.
pub const FADE: f32 = 3.0;

/// A flash as the game has it this frame: how long ago it began and how long it lasts, the
/// white's opacity at its fullest and now (0–1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flashed {
    pub age: f32,
    pub length: f32,
    pub max_alpha: f32,
    pub alpha: f32,
}

/// The layer's attributes for a frame, and whether the frame is to be grabbed (the flash's
/// first).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    pub alpha: f32,
    pub screenshot_alpha: f32,
    pub grab: bool,
}

impl Params {
    /// `FlashbangScreenshotAlpha` as CS2 has it for a flash that long and that strong (rising
    /// over [`BUILD_UP`], then falling evenly to the flash's end); `FlashbangAlpha` the game's
    /// own white now, not CS2's curve: how long a flash blinds is the game's to say.
    pub fn of(f: &Flashed, grab: bool) -> Params {
        let screenshot = if f.age < BUILD_UP { f.age / BUILD_UP * f.max_alpha } else { (f.length - f.age) * f.max_alpha / f.length.max(f32::MIN_POSITIVE) };
        Params { alpha: f.alpha.clamp(0.0, 1.0), screenshot_alpha: screenshot.clamp(0.0, f.max_alpha.clamp(0.0, 1.0)), grab }
    }
}

/// The frame the layer reads and the one it grabbed, of one size, and the group binding them.
struct Frames {
    size: (u32, u32),
    frame: wgpu::Texture,
    view: wgpu::TextureView,
    grabbed: wgpu::Texture,
    group: wgpu::BindGroup,
}

/// The layer, built for a target's format and samples.
pub struct Pass {
    format: wgpu::TextureFormat,
    samples: u32,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    constants: wgpu::Buffer,
    sampler: wgpu::Sampler,
    frames: Option<Frames>,
}

impl std::fmt::Debug for Pass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "flash::Pass({:?} x{})", self.format, self.samples)
    }
}

impl Pass {
    /// The layer into a target of `format` and `samples`.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Pass {
        let texture = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 flashbang overlay"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                texture(1),
                texture(2),
                wgpu::BindGroupLayoutEntry { binding: 3, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 flashbang overlay"), source: wgpu::ShaderSource::Wgsl(shader!("flash.wgsl").into()) });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 flashbang overlay"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cs2 flashbang overlay"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_full"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_flash"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState { count: samples.max(1), ..Default::default() },
            multiview_mask: None,
            cache: None,
        });
        let constants = device.create_buffer(&wgpu::BufferDescriptor { label: Some("cs2 flashbang overlay"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("cs2 flashbang frame"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        Pass { format, samples, pipeline, layout, constants, sampler, frames: None }
    }

    /// Whether the layer draws into a target of `format` and `samples`.
    pub fn fits(&self, format: wgpu::TextureFormat, samples: u32) -> bool {
        self.format == format && self.samples == samples
    }

    /// Makes the frames of `size` (the one the layer reads, [`Pass::input`], and the grabbed
    /// one), anew when the size changes; whether they were made anew (nothing is grabbed then).
    pub fn prepare(&mut self, device: &wgpu::Device, size: (u32, u32)) -> bool {
        if self.frames.as_ref().is_some_and(|f| f.size == size) {
            return false;
        }
        let texture = |label: &str| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let (frame, grabbed) = (texture("cs2 flashbang input"), texture("cs_flash_frame"));
        let view = frame.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 flashbang overlay"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.constants.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&grabbed.create_view(&wgpu::TextureViewDescriptor::default())) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        self.frames = Some(Frames { size, frame, view, grabbed, group });
        true
    }

    /// The frame the layer reads, once [`Pass::prepare`] made it.
    pub fn input(&self) -> Option<&wgpu::TextureView> {
        self.frames.as_ref().map(|f| &f.view)
    }

    /// Records the layer with `params` over [`Pass::input`]'s frame into `target`, that frame
    /// grabbed first when asked (or when there is none grabbed of this size yet: `fresh`).
    pub fn draw(&self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, params: &Params, fresh: bool) {
        let Some(frames) = &self.frames else { return };
        if params.grab || fresh {
            encoder.copy_texture_to_texture(frames.frame.as_image_copy(), frames.grabbed.as_image_copy(), wgpu::Extent3d { width: frames.size.0, height: frames.size.1, depth_or_array_layers: 1 });
        }
        queue.write_buffer(&self.constants, 0, bytemuck::bytes_of(&[params.alpha, params.screenshot_alpha, 0.0, 0.0]));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cs2 flashbang overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &frames.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: Flashed = Flashed { age: 0.0, length: 10.0, max_alpha: 1.0, alpha: 1.0 };

    #[test]
    fn the_screenshot_builds_up_then_falls_evenly_to_the_flashs_end() {
        let at = |age: f32| Params::of(&Flashed { age, ..FULL }, false).screenshot_alpha;
        assert_eq!(at(0.0), 0.0);
        assert!((at(BUILD_UP * 0.5) - 0.5).abs() < 1e-5);
        assert!((at(BUILD_UP) - (10.0 - BUILD_UP) / 10.0).abs() < 1e-5);
        assert!((at(5.0) - 0.5).abs() < 1e-6);
        assert_eq!(at(10.0), 0.0);
        // A weaker flash's is never over its maximum.
        let weak = Params::of(&Flashed { age: 1.0, max_alpha: 0.5, ..FULL }, false).screenshot_alpha;
        assert!((weak - 0.45).abs() < 1e-6);
    }

    #[test]
    fn the_white_is_the_games_own() {
        assert_eq!(Params::of(&Flashed { age: 9.0, alpha: 0.25, ..FULL }, true), Params { alpha: 0.25, screenshot_alpha: 0.1, grab: true });
    }
}
