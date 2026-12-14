//! CS2's glows around models (client.dll's glow passes, `sub_1811FE690`, after the translucent
//! screen-space layers and before the post-processing): each glowing model posed in its colour
//! into a frame-size target (`r_csgo_outline_glow_scaledenom` 1), that down to a quarter and
//! blurred across then down, the glowing models drawn again into a mask of where they are, and
//! the blurred glow over the frame where the mask is clear: a halo around a model's outline,
//! in sight or behind a wall, never over the model itself [INFERENCE: the stencil pass marks a
//! model glowing both occluded and not whatever the depth, as CS:GO's glow manager does with
//! its depth-fail operation replacing too] (`glow_objects.wgsl`, `glow_screen.wgsl`).

use std::sync::{Arc, Mutex, PoisonError};

use wgpu::util::DeviceExt;

use super::{GpuModel, Instance, POSED, Vertex};
use crate::Draw;

/// The glow targets' format: light in its colour, the alpha what is let through.
const GLOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The mask's: set where a glowing model is.
const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// The glowing objects one draw takes (`glow_objects.wgsl`'s `colors`).
pub const MAX_GLOWING: usize = 64;
/// blur.vfx's `g_flOverbrightAmount` as the glows' blur leaves it (`cl_glow_brightness` 1).
const OVERBRIGHT: f32 = 1.0;

/// What the glows draw with: their pipelines, layouts and sampler, the colours' uniform, and
/// their targets at the last frame size.
pub(super) struct Glow {
    solid: wgpu::RenderPipeline,
    mask: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
    blur: [wgpu::RenderPipeline; 2],
    composite: wgpu::RenderPipeline,
    screen_layout: wgpu::BindGroupLayout,
    mask_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    colors: wgpu::Buffer,
    colors_group: wgpu::BindGroup,
    targets: Mutex<Option<Arc<Targets>>>,
}

impl std::fmt::Debug for Glow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Glow")
    }
}

/// The glow's targets at a frame size, and the groups reading them.
#[derive(Debug)]
struct Targets {
    size: (u32, u32),
    glow: wgpu::TextureView,
    quarter: wgpu::TextureView,
    quarter2: wgpu::TextureView,
    mask: wgpu::TextureView,
    downsample: wgpu::BindGroup,
    blur: [wgpu::BindGroup; 2],
    composite: wgpu::BindGroup,
    mask_group: wgpu::BindGroup,
}

fn target(device: &wgpu::Device, label: &str, (width, height): (u32, u32), format: wgpu::TextureFormat) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: width.max(1), height: height.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

impl Glow {
    /// The glows for the frame's targets (`color_format`, `depth_format`, `samples`), the models'
    /// uniforms laid out by `frame_layout`.
    pub(super) fn new(device: &wgpu::Device, frame_layout: &wgpu::BindGroupLayout, color_format: wgpu::TextureFormat, depth_format: wgpu::TextureFormat, samples: u32) -> Glow {
        let objects = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 glow objects"), source: wgpu::ShaderSource::Wgsl(shader!("models/glow_objects.wgsl").into()) });
        let screen = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 glow screen"), source: wgpu::ShaderSource::Wgsl(shader!("models/glow_screen.wgsl").into()) });
        let colors_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 glow colours"), entries: &[super::uniform_entry(0, wgpu::ShaderStages::VERTEX)] });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let screen_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 glow pass"),
            entries: &[texture(0), wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None }, super::uniform_entry(2, wgpu::ShaderStages::FRAGMENT)],
        });
        let mask_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 glow mask"), entries: &[texture(0)] });
        let posed = [Some(wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &POSED })];
        let object_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 glow objects"), bind_group_layouts: &[Some(frame_layout), Some(&colors_layout)], immediate_size: 0 });
        let object = |label: &str, entry: &str, format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&object_layout),
                vertex: wgpu::VertexState { module: &objects, entry_point: Some("vs_object"), compilation_options: Default::default(), buffers: &posed },
                fragment: Some(wgpu::FragmentState { module: &objects, entry_point: Some(entry), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })] }),
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        // solidcolor's states with the glow material's features: the colour added (One, One),
        // the alpha what the target lets through (Zero, OneMinusSrcAlpha), no depth.
        let accumulate = wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
            alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
        };
        let solid = object("cs2 glow solid", "fs_solid", GLOW_FORMAT, Some(accumulate));
        let mask = object("cs2 glow mask", "fs_mask", MASK_FORMAT, None);
        let screen_pipeline_layout = |extra: Option<&wgpu::BindGroupLayout>| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 glow pass"), bind_group_layouts: &[Some(&screen_layout), extra], immediate_size: 0 })
        };
        let plain = screen_pipeline_layout(None);
        let full = |layout: &wgpu::PipelineLayout, label: &str, entry: &str, format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>, depth: Option<wgpu::DepthStencilState>, samples: u32| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState { module: &screen, entry_point: Some("vs_full"), compilation_options: Default::default(), buffers: &[] },
                fragment: Some(wgpu::FragmentState { module: &screen, entry_point: Some(entry), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })] }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: depth,
                multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                multiview_mask: None,
                cache: None,
            })
        };
        let downsample = full(&plain, "cs2 glow downsample", "fs_downsample", GLOW_FORMAT, None, None, 1);
        let blur = [("cs2 glow blur x", "fs_blur_x"), ("cs2 glow blur y", "fs_blur_y")].map(|(label, entry)| full(&plain, label, entry, GLOW_FORMAT, None, None, 1));
        // The colour plus the frame times the alpha (sampletexture_bicubic's F_ALPHA_BLEND with
        // F_INVERT_ALPHA: One, SrcAlpha), in a pass whose depth is the frame's, read-only.
        let over = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::SrcAlpha, operation: wgpu::BlendOperation::Add };
        let read_only = wgpu::DepthStencilState { format: depth_format, depth_write_enabled: Some(false), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() };
        let composite = full(&screen_pipeline_layout(Some(&mask_layout)), "cs2 glow composite", "fs_composite", color_format, Some(wgpu::BlendState { color: over, alpha: over }), Some(read_only), samples);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("cs2 glow"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let colors = device.create_buffer(&wgpu::BufferDescriptor { label: Some("cs2 glow colours"), size: (MAX_GLOWING * 16) as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let colors_group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("cs2 glow colours"), layout: &colors_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: colors.as_entire_binding() }] });
        Glow { solid, mask, downsample, blur, composite, screen_layout, mask_layout, sampler, colors, colors_group, targets: Mutex::new(None) }
    }

    /// The targets at frame size `size`, made again when it changes.
    fn targets(&self, device: &wgpu::Device, size: (u32, u32)) -> Arc<Targets> {
        let mut held = self.targets.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(t) = held.as_ref().filter(|t| t.size == size) {
            return Arc::clone(t);
        }
        let quarter_size = ((size.0 / 4).max(1), (size.1 / 4).max(1));
        let glow = target(device, "cs2 glowColorHalf", size, GLOW_FORMAT);
        let quarter = target(device, "cs2 glowColorQuarter", quarter_size, GLOW_FORMAT);
        let quarter2 = target(device, "cs2 glowColorQuarter2", quarter_size, GLOW_FORMAT);
        let mask = target(device, "cs2 glow mask", size, MASK_FORMAT);
        let inv = |(w, h): (u32, u32)| [1.0 / w.max(1) as f32, 1.0 / h.max(1) as f32, OVERBRIGHT, 0.0];
        let group = |label: &str, input: &wgpu::TextureView, params: [f32; 4]| {
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: bytemuck::cast_slice(&params), usage: wgpu::BufferUsages::UNIFORM });
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.screen_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(input) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    wgpu::BindGroupEntry { binding: 2, resource: buffer.as_entire_binding() },
                ],
            })
        };
        let targets = Arc::new(Targets {
            size,
            downsample: group("cs2 glow downsample", &glow, inv(size)),
            blur: [group("cs2 glow blur x", &quarter, inv(quarter_size)), group("cs2 glow blur y", &quarter2, inv(quarter_size))],
            composite: group("cs2 glow composite", &quarter, inv(size)),
            mask_group: device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("cs2 glow mask"), layout: &self.mask_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&mask) }] }),
            glow,
            quarter,
            quarter2,
            mask,
        });
        *held = Some(Arc::clone(&targets));
        targets
    }
}

/// A frame's glows: the glowing models (each its uniform as the frame's draw of it writes it)
/// and their colours, over a frame of the targets' size.
#[derive(Debug)]
pub struct GlowDraw {
    glow: Arc<Glow>,
    targets: Arc<Targets>,
    objects: Vec<(Arc<Instance>, Arc<GpuModel>)>,
    colors: Vec<[f32; 4]>,
}

impl GlowDraw {
    pub(super) fn new(device: &wgpu::Device, glow: &Arc<Glow>, objects: Vec<(Arc<Instance>, Arc<GpuModel>, [f32; 4])>, size: (u32, u32)) -> GlowDraw {
        let (objects, colors) = objects.into_iter().filter(|(_, m, _)| !m.draws.is_empty()).take(MAX_GLOWING).map(|(i, m, c)| ((i, m), c)).unzip();
        GlowDraw { glow: Arc::clone(glow), targets: glow.targets(device, size), objects, colors }
    }

    /// The objects' draws into a pass whose pipeline is set, each its colour's instance.
    fn draw_objects(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_bind_group(1, &self.glow.colors_group, &[]);
        for (k, (instance, model)) in self.objects.iter().enumerate() {
            pass.set_bind_group(0, &instance.frame_group, &[]);
            pass.set_vertex_buffer(0, model.vertices.slice(..));
            pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
            let k = k as u32;
            for d in &model.draws {
                pass.draw_indexed(d.start..d.start + d.count, d.base_vertex, k..k + 1);
            }
        }
    }

    /// A fullscreen pass of `pipeline` reading `group` into `target`.
    fn screen(encoder: &mut wgpu::CommandEncoder, label: &str, pipeline: &wgpu::RenderPipeline, group: &wgpu::BindGroup, target: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl Draw for GlowDraw {
    fn upload(&self, write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {
        if !self.colors.is_empty() {
            write(&self.glow.colors, 0, bytemuck::cast_slice(&self.colors));
        }
    }

    fn reads_depth(&self) -> bool {
        !self.objects.is_empty()
    }

    fn passes(&self, encoder: &mut wgpu::CommandEncoder, _depth: &wgpu::TextureView) {
        if self.objects.is_empty() {
            return;
        }
        let t = &self.targets;
        {
            // Cleared to nothing in it and everything let through.
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Glows: Render Objects Solid Color"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &t.glow, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.glow.solid);
            self.draw_objects(&mut pass);
        }
        Self::screen(encoder, "Glows: DownsampleToQuarter", &self.glow.downsample, &t.downsample, &t.quarter);
        Self::screen(encoder, "Glows: Blur X", &self.glow.blur[0], &t.blur[0], &t.quarter2);
        Self::screen(encoder, "Glows: Blur Y", &self.glow.blur[1], &t.blur[1], &t.quarter);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Glows: Render Objects into Stencil"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &t.mask, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.glow.mask);
        self.draw_objects(&mut pass);
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.objects.is_empty() {
            return;
        }
        pass.set_pipeline(&self.glow.composite);
        pass.set_bind_group(0, &self.targets.composite, &[]);
        pass.set_bind_group(1, &self.targets.mask_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
