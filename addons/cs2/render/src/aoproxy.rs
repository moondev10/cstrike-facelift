//! CS2's ambient occlusion proxies (scenesystem's `ambientocclusionproxy.cpp`, client.dll's
//! `sub_1811CCD70`): a model's capsules and boxes ([`cs2_assets::mesh::AoProxy`]) darkening
//! the indirect light around them. Each frame, on the bones as posed: each proxy's transform
//! into its own space and the object's box; the depth prepass taken down to half size (a 2×2
//! checker of the nearest and farthest); each object's box splatted over it, multiplying into
//! a half-size buffer the proxies' occlusion of each of four lights (a cone lookup); the
//! receivers' indirect light read through it (`shadows.rs`' `ao_proxy`).

use std::f32::consts::FRAC_1_SQRT_2;
use std::sync::Arc;

use cs2_assets::mesh::{AoProxy, AoShape, Bone};
use glam::{EulerRot, Mat3, Mat4, Quat, Vec3, Vec4};

use crate::Camera;
use crate::shadows::Shadows;

/// The buffer's format (`DynamicAmbientOcclusion`) and its depth's (`AmbientOcclusionDepth`).
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The buffers' fraction of the frame (`sub_1811CCD70`: 2, unless the view asks full size).
const RATIO: u32 = 2;
/// How far around a capsule (in its radii) and a box (in its longest half extent) its object's
/// box reaches (`r_aoproxy_min_dist`, `r_aoproxy_min_dist_box`).
const MIN_DIST: f32 = 3.0;
const MIN_DIST_BOX: f32 = 1.0;
/// The four lights, their cones, strengths and the ambient strength (`sub_180050830`'s
/// defaults: `r_aoproxy_default_light_position_0`…`3`, `…_cone_angles`, `…_cone_strengths`,
/// `…_ambient_strength`).
const LIGHTS: [[f32; 3]; 4] = [[0.816_496_6, 0.0, 0.577_350_3], [-0.408_248_3, FRAC_1_SQRT_2, 0.577_350_3], [-0.408_248_3, -FRAC_1_SQRT_2, 0.577_350_3], [0.0, 0.0, 1.0]];
const CONES: [f32; 4] = [0.3, 0.3, 0.3, 1.0];
const STRENGTHS: [f32; 4] = [3.0, 8.0, 1.0, 4.0];
const AMBIENT: f32 = 1.0;
/// The cone lookup (`materials/dev/aoproxy_splat.vmat`'s `g_tTextureAoConeLUT`).
const LUT: &str = "materials/dev/aoproxy_splat_lut_z000_tga_92d182a0.vtex";

/// The receivers' constants (`shadows.rs`' `AoParams`).
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Params {
    view: [f32; 4],
    dirs: [[f32; 4]; 4],
    strengths: [f32; 4],
    ambient: [f32; 4],
}

/// A model's proxy: its bone (`None`: the model) and its space as the bone's.
#[derive(Debug, Clone)]
pub struct AoLocal {
    bone: Option<usize>,
    /// The proxy's space into its bone's, and the box's half extents (a capsule's: none, its
    /// space the unit sphere).
    from_local: Mat4,
    half: Option<Vec3>,
}

/// A model's proxies on its bones (`sub_180051BA0`): a capsule as the ellipsoid along it, half
/// its length plus its radius, its radius across; a box turned and placed.
pub fn locals(bones: &[Bone], proxies: &[AoProxy]) -> Vec<AoLocal> {
    proxies
        .iter()
        .filter_map(|p| {
            let bone = match &p.bone {
                Some(name) => Some(bones.iter().position(|b| &b.name == name)?),
                None => None,
            };
            Some(match p.shape {
                AoShape::Capsule { radius, point0, point1 } => {
                    let (a, b) = (Vec3::from(point0), Vec3::from(point1));
                    let along = b - a;
                    let length = along.length();
                    let forward = if length == 0.0 { Vec3::Z } else { along / length };
                    let (right, up) = vectors(forward);
                    let basis = Mat4::from_cols(forward.extend(0.0), right.extend(0.0), up.extend(0.0), ((a + b) * 0.5).extend(1.0));
                    AoLocal { bone, from_local: basis * Mat4::from_scale(Vec3::new(length * 0.5 + radius, radius, radius)), half: None }
                }
                AoShape::Box { origin, angles, dimensions } => {
                    let turn = Mat3::from_euler(EulerRot::ZYX, angles[1].to_radians(), angles[0].to_radians(), angles[2].to_radians());
                    AoLocal { bone, from_local: Mat4::from_rotation_translation(Quat::from_mat3(&turn), Vec3::from(origin)), half: Some(Vec3::from(dimensions) * 0.5) }
                }
            })
        })
        .collect()
}

/// Source's `VectorVectors`: a right and an up across `forward`.
fn vectors(forward: Vec3) -> (Vec3, Vec3) {
    if forward.x.abs() < 1e-6 && forward.y.abs() < 1e-6 {
        return (Vec3::new(0.0, -1.0, 0.0), Vec3::new(-forward.z, 0.0, 0.0));
    }
    let right = forward.cross(Vec3::Z).normalize();
    (right, right.cross(forward).normalize())
}

/// A model's proxies placed this frame: the object's box, its opacity, each proxy's world into
/// its own space (capsules first) and the boxes' half extents.
#[derive(Debug, Clone)]
pub struct AoObject {
    min: Vec3,
    max: Vec3,
    alpha: f32,
    capsules: Vec<Mat4>,
    boxes: Vec<(Mat4, Vec3)>,
}

/// `locals` placed by `bone` (a bone's world transform; `None`: the model's) as
/// `UpdateAOProxySceneObject` places them; `None` without any.
pub fn place(locals: &[AoLocal], bone: impl Fn(Option<usize>) -> Mat4, alpha: f32) -> Option<AoObject> {
    if locals.is_empty() {
        return None;
    }
    let (mut min, mut max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    let (mut capsules, mut boxes) = (Vec::new(), Vec::new());
    for l in locals {
        let to_world = bone(l.bone) * l.from_local;
        let reach = match l.half {
            None => {
                capsules.push(to_world.inverse());
                Vec3::splat(MIN_DIST)
            }
            Some(half) => {
                boxes.push((to_world.inverse(), half));
                half + Vec3::splat(half.max_element() * MIN_DIST_BOX)
            }
        };
        for k in 0..8 {
            let corner = Vec3::new(if k & 1 == 0 { -reach.x } else { reach.x }, if k & 2 == 0 { -reach.y } else { reach.y }, if k & 4 == 0 { -reach.z } else { reach.z });
            let p = to_world.transform_point3(corner);
            min = min.min(p);
            max = max.max(p);
        }
    }
    Some(AoObject { min, max, alpha, capsules, boxes })
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct View {
    view_proj: [[f32; 4]; 4],
    inverse: [[f32; 4]; 4],
    eye: [f32; 4],
    size: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Lights {
    dirs: [[f32; 4]; 4],
    cones: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ObjectRow {
    min: [f32; 4],
    max: [f32; 4],
    alpha: [f32; 4],
    ranges: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ProxyRow {
    rows: [[f32; 4]; 3],
    half: [f32; 4],
}

impl ProxyRow {
    fn new(to_local: Mat4, half: Vec3) -> ProxyRow {
        let t = to_local.transpose();
        ProxyRow { rows: [t.x_axis.to_array(), t.y_axis.to_array(), t.z_axis.to_array()], half: half.extend(0.0).to_array() }
    }
}

/// The size-bound targets: the depth prepass (the frame's size and samples), the half-size
/// depth and buffer.
struct Targets {
    size: (u32, u32),
    prepass: wgpu::TextureView,
    depth: wgpu::TextureView,
    buffer: wgpu::TextureView,
    downsample_group: wgpu::BindGroup,
}

/// The frame passes before the frame's pass: the depth prepass and the AO proxies.
#[derive(Debug)]
pub struct Passes {
    device: wgpu::Device,
    queue: wgpu::Queue,
    shadows: Arc<Shadows>,
    samples: u32,
    downsample_layout: wgpu::BindGroupLayout,
    downsample: wgpu::RenderPipeline,
    /// The depth prepass's first sample into the water's depth ([`crate::refraction`]).
    scene_depth: wgpu::RenderPipeline,
    splat_layout: wgpu::BindGroupLayout,
    splat: wgpu::RenderPipeline,
    view: wgpu::Buffer,
    lights: wgpu::Buffer,
    lut: wgpu::TextureView,
    lut_sampler: wgpu::Sampler,
    cube: (wgpu::Buffer, wgpu::Buffer),
    rows: std::sync::Mutex<(wgpu::Buffer, wgpu::Buffer)>,
    targets: std::sync::Mutex<Option<TargetsState>>,
}

/// [`Targets`] behind a debug-printable wrapper.
struct TargetsState(Targets);

impl std::fmt::Debug for TargetsState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Targets({:?})", self.0.size)
    }
}

/// The depth prepass's format.
const PREPASS: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

impl Passes {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, shadows: Arc<Shadows>, samples: u32) -> Passes {
        use wgpu::util::DeviceExt;
        let prepass_type = if samples > 1 { "texture_depth_multisampled_2d" } else { "texture_depth_2d" };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 AO proxies"), source: wgpu::ShaderSource::Wgsl(shader!("aoproxy.wgsl").replace("PREPASS_TYPE", prepass_type).into()) });
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let vertex_fragment = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let downsample_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 AO proxy depth downsample"),
            entries: &[wgpu::BindGroupLayoutEntry { binding: 7, visibility: fragment, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: samples > 1 }, count: None }],
        });
        let buffer = |binding: u32, ty: wgpu::BufferBindingType| wgpu::BindGroupLayoutEntry { binding, visibility: vertex_fragment, ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let splat_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 AO proxy splat"),
            entries: &[
                buffer(0, wgpu::BufferBindingType::Uniform),
                buffer(1, wgpu::BufferBindingType::Uniform),
                buffer(2, wgpu::BufferBindingType::Storage { read_only: true }),
                buffer(3, wgpu::BufferBindingType::Storage { read_only: true }),
                wgpu::BindGroupLayoutEntry { binding: 4, visibility: fragment, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 5, visibility: fragment, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D3, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 6, visibility: fragment, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let layout = |label: &str, group: &wgpu::BindGroupLayout| device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[Some(group)], immediate_size: 0 });
        let downsample = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cs2 AO proxy depth downsample"),
            layout: Some(&layout("cs2 AO proxy depth downsample", &downsample_layout)),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_full"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some("fs_downsample"), compilation_options: Default::default(), targets: &[] }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH, depth_write_enabled: Some(true), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let scene_depth = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cs2 water refraction depth"),
            layout: Some(&layout("cs2 water refraction depth", &downsample_layout)),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_full"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some("fs_scene_depth"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: crate::refraction::DEPTH, blend: None, write_mask: wgpu::ColorWrites::ALL })] }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        // aoproxy_splat's render state: its back faces behind the scene's depth (GREATER; front
        // faces culled, which the test leaves alone either way: a front face behind the scene has
        // the scene's point outside the box, faded out), no depth write, the buffer multiplied by
        // its output (src ZERO, dst SRC_COLOR).
        let multiply = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add };
        let multiply_alpha = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::SrcAlpha, operation: wgpu::BlendOperation::Add };
        const CORNER: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];
        let splat = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cs2 AO proxy splat"),
            layout: Some(&layout("cs2 AO proxy splat", &splat_layout)),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_splat"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 12, step_mode: wgpu::VertexStepMode::Vertex, attributes: &CORNER })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_splat"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend: Some(wgpu::BlendState { color: multiply, alpha: multiply_alpha }), write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH, depth_write_enabled: Some(false), depth_compare: Some(wgpu::CompareFunction::Greater), stencil: Default::default(), bias: Default::default() }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let uniform = |label: &str, contents: &[u8]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        let view = uniform("cs2 AO proxy view", bytemuck::bytes_of(&View::zeroed_view()));
        let dirs = LIGHTS.map(|d| Vec3::from(d).normalize_or_zero().extend(0.0).to_array());
        let lights = uniform("cs2 AO proxy lights", bytemuck::bytes_of(&Lights { dirs, cones: CONES }));
        let mut textures = crate::vfx::textures::Textures::new(device);
        let lut = match cs2_assets::package() {
            Ok(vpk) => textures.get(device, queue, &vpk, LUT, false),
            Err(e) => {
                log::warn!("CS2 AO proxies: {LUT}: {e}");
                None
            }
        };
        // Without the lookup, no occlusion.
        let lut = lut.unwrap_or_else(|| {
            let texture = device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some("cs2 no AO cone lookup"),
                    size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D3,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &[255; 4],
            );
            texture.create_view(&Default::default())
        });
        let lut_sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("cs2 AO cone lookup"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        // The unit box (its corners from 0 to 0.5: the shader doubles them across the object's).
        let corners: Vec<f32> = (0..8).flat_map(|k| [f32::from(k & 1 != 0), f32::from(k & 2 != 0), f32::from(k & 4 != 0)].map(|c| c * 0.5)).collect();
        const FACES: [u16; 36] = [0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2, 4, 6, 1, 3, 5, 3, 7, 5];
        let cube = (
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 AO proxy box"), contents: bytemuck::cast_slice(&corners), usage: wgpu::BufferUsages::VERTEX }),
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 AO proxy box"), contents: bytemuck::cast_slice(&FACES), usage: wgpu::BufferUsages::INDEX }),
        );
        let rows = (storage(device, "cs2 AO proxy objects", 64 * size_of::<ObjectRow>()), storage(device, "cs2 AO proxies", 256 * size_of::<ProxyRow>()));
        Passes {
            device: device.clone(),
            queue: queue.clone(),
            shadows,
            samples,
            downsample_layout,
            downsample,
            scene_depth,
            splat_layout,
            splat,
            view,
            lights,
            lut,
            lut_sampler,
            cube,
            rows: std::sync::Mutex::new(rows),
            targets: std::sync::Mutex::new(None),
        }
    }

    /// Records the frame's passes before its own pass (`size`, seen by `camera`): the depth
    /// prepass of the draws that gave theirs, its half-size depth, the AO proxies the draws
    /// gave splatted into the buffer the receivers read; and where water is drawn, the depth
    /// into its view of the frame, which it returns.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder, camera: &Camera, size: (u32, u32)) -> Option<Arc<crate::refraction::Refraction>> {
        let crate::shadows::FrameWork { prepass: prepass_draws, ao: objects, refraction } = self.shadows.take_frame();
        let mut targets = self.targets.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if targets.as_ref().is_none_or(|t| t.0.size != size) {
            let t = self.targets(size);
            self.shadows.set_ao(&self.device, &t.buffer, &t.depth);
            *targets = Some(TargetsState(t));
        }
        let TargetsState(t) = targets.as_ref()?;
        let half = ((size.0 / RATIO).max(1), (size.1 / RATIO).max(1));
        let dirs = LIGHTS.map(|d| Vec3::from(d).normalize_or_zero().extend(0.0).to_array());
        let params = Params { view: [1.0, 1.0 / RATIO as f32, 1.0 / half.0 as f32, 1.0 / half.1 as f32], dirs, strengths: STRENGTHS, ambient: [AMBIENT, 0.0, 0.0, 0.0] };
        self.queue.write_buffer(self.shadows.ao_params(), 0, bytemuck::bytes_of(&params));
        let view = View { view_proj: camera.view_proj.to_cols_array_2d(), inverse: camera.view_proj.inverse().to_cols_array_2d(), eye: camera.eye.extend(1.0).to_array(), size: [half.0 as f32, half.1 as f32, 0.0, 0.0] };
        self.queue.write_buffer(&self.view, 0, bytemuck::bytes_of(&view));
        // The depth prepass.
        {
            let mut pass = depth_pass(encoder, "cs2 depth prepass", &t.prepass, wgpu::LoadOp::Clear(1.0));
            for d in &prepass_draws {
                d.draw_depth(&mut pass);
            }
        }
        // The water's depth.
        if let Some(r) = refraction.as_ref().filter(|r| r.size == size) {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cs2 water refraction depth"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &r.depth, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.scene_depth);
            pass.set_bind_group(0, &t.downsample_group, &[]);
            pass.draw(0..3, 0..1);
        }
        // Its half-size depth.
        {
            let mut pass = depth_pass(encoder, "cs2 AO proxies downsample depth", &t.depth, wgpu::LoadOp::Clear(1.0));
            pass.set_pipeline(&self.downsample);
            pass.set_bind_group(0, &t.downsample_group, &[]);
            pass.draw(0..3, 0..1);
        }
        // The objects splatted.
        let (object_rows, proxy_rows) = rows(&objects);
        let mut buffers = self.rows.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if (buffers.0.size() as usize) < object_rows.len() * size_of::<ObjectRow>() {
            buffers.0 = storage(&self.device, "cs2 AO proxy objects", object_rows.len().next_power_of_two() * size_of::<ObjectRow>());
        }
        if (buffers.1.size() as usize) < proxy_rows.len() * size_of::<ProxyRow>() {
            buffers.1 = storage(&self.device, "cs2 AO proxies", proxy_rows.len().next_power_of_two() * size_of::<ProxyRow>());
        }
        if !object_rows.is_empty() {
            self.queue.write_buffer(&buffers.0, 0, bytemuck::cast_slice(&object_rows));
        }
        if !proxy_rows.is_empty() {
            self.queue.write_buffer(&buffers.1, 0, bytemuck::cast_slice(&proxy_rows));
        }
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 AO proxy splat"),
            layout: &self.splat_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.view.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.lights.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: buffers.0.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: buffers.1.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&t.depth) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&self.lut) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&self.lut_sampler) },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cs2 AO proxies"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &t.buffer, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &t.depth, depth_ops: None, stencil_ops: None }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if !object_rows.is_empty() {
            pass.set_pipeline(&self.splat);
            pass.set_bind_group(0, &group, &[]);
            pass.set_vertex_buffer(0, self.cube.0.slice(..));
            pass.set_index_buffer(self.cube.1.slice(..), wgpu::IndexFormat::Uint16);
            pass.draw_indexed(0..36, 0, 0..object_rows.len() as u32);
        }
        refraction.filter(|r| r.size == size)
    }

    /// The depth prepass [`Passes::record`] drew last (the frame's size and samples), which the
    /// frame's pass then tests against: as CS2's "Depth Prepass" layers draw into the render
    /// targets the forward layers after them draw into (client.dll sub_1811FCF50 and
    /// sub_1811D55A0: the same view and targets).
    pub fn prepass(&self) -> Option<wgpu::TextureView> {
        self.targets.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().map(|TargetsState(t)| t.prepass.clone())
    }

    fn targets(&self, size: (u32, u32)) -> Targets {
        let texture = |label: &str, (width, height): (u32, u32), format: wgpu::TextureFormat, samples: u32| {
            self.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let half = ((size.0 / RATIO).max(1), (size.1 / RATIO).max(1));
        let prepass = texture("cs2 depth prepass", size, PREPASS, self.samples);
        let depth = texture("cs2 AO proxy depth", half, DEPTH, 1);
        let buffer = texture("cs2 AO proxies", half, FORMAT, 1);
        let downsample_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 AO proxy depth downsample"),
            layout: &self.downsample_layout,
            entries: &[wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&prepass) }],
        });
        Targets { size, prepass, depth, buffer, downsample_group }
    }
}

impl View {
    fn zeroed_view() -> View {
        bytemuck::Zeroable::zeroed()
    }
}

/// The objects' rows and their proxies' (each object's capsules, then its boxes).
fn rows(objects: &[AoObject]) -> (Vec<ObjectRow>, Vec<ProxyRow>) {
    let mut proxies = Vec::new();
    let rows = objects
        .iter()
        .map(|o| {
            let start = proxies.len() as u32;
            proxies.extend(o.capsules.iter().map(|m| ProxyRow::new(*m, Vec3::ZERO)));
            let boxes = proxies.len() as u32;
            proxies.extend(o.boxes.iter().map(|(m, half)| ProxyRow::new(*m, *half)));
            ObjectRow { min: o.min.extend(0.0).to_array(), max: Vec4::from((o.max, 1.0)).to_array(), alpha: [o.alpha, 0.0, 0.0, 0.0], ranges: [start, boxes, proxies.len() as u32, 0] }
        })
        .collect();
    (rows, proxies)
}

fn storage(device: &wgpu::Device, label: &str, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: size.max(16) as u64, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
}

fn depth_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, label: &str, view: &wgpu::TextureView, load: wgpu::LoadOp<f32>) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view, depth_ops: Some(wgpu::Operations { load, store: wgpu::StoreOp::Store }), stencil_ops: None }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}
