//! CS2's SSAO, as client.dll's view model rendering runs it (`sub_1811ED3E0`): the view model
//! alone drawn into a depth buffer of its own ("ViewModel Depth Prepass" into `SSAODepth`),
//! then scenesystem's SSAO passes (`sub_1801821B0` and its neighbours, the `materials/dev/ssao_*`
//! shaders) into `SSAO_Target`, which csgo_weapon multiplies its occlusion by. The settings are
//! scenesystem's cvars' defaults: `r_ssao_radius` 30, `r_ssao_bias` 0.5, `r_ssao_strength`
//! 1.2, `r_ssao_blur` on.

use std::sync::{Mutex, PoisonError};

use glam::Mat4;

const RADIUS: f32 = 30.0;
const BIAS: f32 = 0.5;
const STRENGTH: f32 = 1.2;
/// The linear depth's mip levels (the obscurance reads up to the sixth).
const MIPS: u32 = 6;
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const LINEAR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Params {
    size: [f32; 2],
    depth_range: [f32; 2],
    linear: [f32; 4],
    proj_info: [f32; 4],
    radius: [f32; 4],
    inv_radius2: [f32; 4],
    bias: f32,
    strength: f32,
    rotation: f32,
    _pad: f32,
}

impl Params {
    /// The constants for a target of `size` seen through `proj` (the view model's projection,
    /// depth 0 to 1): the depth made linear from it, a pixel's direction at depth 1, the radius
    /// in pixels (the target's width over the tangent of half the horizontal field of view,
    /// times the radius, as scenesystem sets it).
    pub fn new(proj: Mat4, size: (u32, u32)) -> Params {
        let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
        let (p00, p11) = (proj.x_axis.x, proj.y_axis.y);
        let (p22, p23, p32) = (proj.z_axis.z, proj.z_axis.w, proj.w_axis.z);
        Params {
            size: [w, h],
            depth_range: [0.0, 1.0],
            linear: [p32, 1.0, -p22 * p23, 0.0],
            proj_info: [2.0 / (w * p00), -2.0 / (h * p11), -1.0 / p00, 1.0 / p11],
            radius: [RADIUS, 0.0, 0.0, w * p00 * RADIUS],
            inv_radius2: [1.0 / (RADIUS * RADIUS), 0.0, 0.0, 0.0],
            bias: BIAS,
            strength: STRENGTH,
            rotation: 0.0,
            _pad: 0.0,
        }
    }
}

/// The targets of one size and the groups reading and writing them.
#[derive(Debug)]
struct Targets {
    size: (u32, u32),
    depth: wgpu::TextureView,
    target: wgpu::TextureView,
    /// Per linear depth level, its size.
    sizes: Vec<(u32, u32)>,
    convert: wgpu::BindGroup,
    downsample: Vec<wgpu::BindGroup>,
    sao: wgpu::BindGroup,
    across: wgpu::BindGroup,
    down: wgpu::BindGroup,
}

#[derive(Debug)]
pub struct Ssao {
    device: wgpu::Device,
    source_layout: wgpu::BindGroupLayout,
    depth_layout: wgpu::BindGroupLayout,
    downsample_layout: wgpu::BindGroupLayout,
    blur_layout: wgpu::BindGroupLayout,
    convert: wgpu::ComputePipeline,
    downsample: wgpu::ComputePipeline,
    sao: wgpu::RenderPipeline,
    across: wgpu::ComputePipeline,
    down: wgpu::ComputePipeline,
    params: wgpu::Buffer,
    targets: Mutex<Option<Targets>>,
}

impl Ssao {
    pub fn new(device: &wgpu::Device) -> Ssao {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 ssao"), source: wgpu::ShaderSource::Wgsl(shader!("ssao.wgsl").into()) });
        let (fragment, compute) = (wgpu::ShaderStages::FRAGMENT, wgpu::ShaderStages::COMPUTE);
        let uniform = |visibility| wgpu::BindGroupLayoutEntry { binding: 0, visibility, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let source = |visibility| wgpu::BindGroupLayoutEntry { binding: 1, visibility, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None };
        let written = |binding: u32, format| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format, view_dimension: wgpu::TextureViewDimension::D2 },
            count: None,
        };
        let layout = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries });
        let source_layout = layout("cs2 ssao source", &[uniform(fragment), source(fragment)]);
        let depth_layout = layout(
            "cs2 ssao depth",
            &[
                uniform(compute),
                wgpu::BindGroupLayoutEntry { binding: 2, visibility: compute, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                written(3, LINEAR_FORMAT),
            ],
        );
        let downsample_layout = layout("cs2 ssao downsample", &[uniform(compute), source(compute), written(3, LINEAR_FORMAT)]);
        let blur_layout = layout("cs2 ssao blur", &[uniform(compute), source(compute), written(4, TARGET_FORMAT)]);
        let pipeline_layout = |layout: &wgpu::BindGroupLayout| device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 ssao"), bind_group_layouts: &[Some(layout)], immediate_size: 0 });
        let compute_pipeline = |layout: &wgpu::BindGroupLayout, entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout(layout)),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let sao = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fs_sao"),
            layout: Some(&pipeline_layout(&source_layout)),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_full"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some("fs_sao"), compilation_options: Default::default(), targets: &[Some(TARGET_FORMAT.into())] }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Ssao {
            device: device.clone(),
            convert: compute_pipeline(&depth_layout, "cs_convert"),
            downsample: compute_pipeline(&downsample_layout, "cs_downsample"),
            sao,
            across: compute_pipeline(&blur_layout, "cs_blur_across"),
            down: compute_pipeline(&blur_layout, "cs_blur_down"),
            params: device.create_buffer(&wgpu::BufferDescriptor { label: Some("cs2 ssao params"), size: size_of::<Params>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            source_layout,
            depth_layout,
            downsample_layout,
            blur_layout,
            targets: Mutex::new(None),
        }
    }

    /// The frame's constants into its uploads.
    pub fn upload(&self, params: &Params, write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {
        write(&self.params, 0, bytemuck::bytes_of(params));
    }

    /// The target the obscurance ends in and the depth buffer the view model is drawn into, at
    /// `size` (made for it the first time, or a new size).
    pub fn views(&self, size: (u32, u32)) -> (wgpu::TextureView, wgpu::TextureView) {
        let mut targets = self.targets.lock().unwrap_or_else(PoisonError::into_inner);
        if targets.as_ref().is_some_and(|t| t.size != size) {
            *targets = None;
        }
        let t = targets.get_or_insert_with(|| self.make(size));
        (t.target.clone(), t.depth.clone())
    }

    fn make(&self, size: (u32, u32)) -> Targets {
        let device = &self.device;
        let (width, height) = (size.0.max(1), size.1.max(1));
        let texture = |label: &str, format: wgpu::TextureFormat, mips: u32, usage: wgpu::TextureUsages| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let (drawn, written) = (wgpu::TextureUsages::RENDER_ATTACHMENT, wgpu::TextureUsages::STORAGE_BINDING);
        let mips = MIPS.min(32 - width.min(height).leading_zeros());
        let depth = texture("cs2 SSAODepth", DEPTH_FORMAT, 1, drawn).create_view(&Default::default());
        let linear = texture("cs2 ssao linear depth", LINEAR_FORMAT, mips, written);
        let levels: Vec<wgpu::TextureView> = (0..mips).map(|k| linear.create_view(&wgpu::TextureViewDescriptor { base_mip_level: k, mip_level_count: Some(1), ..Default::default() })).collect();
        let sizes = (0..mips).map(|k| ((width >> k).max(1), (height >> k).max(1))).collect();
        let all = linear.create_view(&Default::default());
        let target = texture("cs2 SSAO_Target", TARGET_FORMAT, 1, drawn | written).create_view(&Default::default());
        let temp = texture("cs2 SSAO_Target_Temp", TARGET_FORMAT, 1, written).create_view(&Default::default());
        let group = |layout: &wgpu::BindGroupLayout, entries: &[(u32, &wgpu::TextureView)]| {
            let mut all = vec![wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() }];
            all.extend(entries.iter().map(|&(binding, view)| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(view) }));
            device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("cs2 ssao"), layout, entries: &all })
        };
        let convert = group(&self.depth_layout, &[(2, &depth), (3, &levels[0])]);
        let downsample = levels.windows(2).map(|w| group(&self.downsample_layout, &[(1, &w[0]), (3, &w[1])])).collect();
        Targets {
            size,
            sao: group(&self.source_layout, &[(1, &all)]),
            across: group(&self.blur_layout, &[(1, &target), (4, &temp)]),
            down: group(&self.blur_layout, &[(1, &temp), (4, &target)]),
            convert,
            downsample,
            sizes,
            depth,
            target,
        }
    }

    /// Records the passes after the depth prepass: the depth made linear and its mips (a
    /// compute pass), the obscurance (a render pass: it takes its normal from its quad's
    /// derivatives), the blur across and down (a compute pass).
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        let targets = self.targets.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(t) = targets.as_ref() else { return };
        let dispatch = |pass: &mut wgpu::ComputePass<'_>, pipeline: &wgpu::ComputePipeline, group: &wgpu::BindGroup, (w, h): (u32, u32)| {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        };
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("cs2 ssao linear depth"), timestamp_writes: None });
            dispatch(&mut pass, &self.convert, &t.convert, t.size);
            for (group, &size) in t.downsample.iter().zip(t.sizes.iter().skip(1)) {
                dispatch(&mut pass, &self.downsample, group, size);
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cs2 ssao"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &t.target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.sao);
            pass.set_bind_group(0, &t.sao, &[]);
            pass.draw(0..3, 0..1);
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("cs2 ssao blur"), timestamp_writes: None });
        dispatch(&mut pass, &self.across, &t.across, t.size);
        dispatch(&mut pass, &self.down, &t.down, t.size);
    }
}
