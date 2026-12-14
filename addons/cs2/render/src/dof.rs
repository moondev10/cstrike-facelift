//! CS2's depth of field (`dof2.vfx`, client.dll `sub_1811F2140`): over the resolved light,
//! before its bloom and tone mapping. "DOF2 CoC" writes how blurred each pixel is, 0 to 1: its
//! distance from the lens plane (through the eye, across the view's forward with its Z scaled
//! by 1 − the camera's tilt to the ground) ramped from blurry to crisp before the focus and
//! from crisp to blurry past it. "DOF2 Final" gathers the light over a spiral of taps
//! (`sub_1811FF020`: each a golden angle on from the last, `r_dof2_radiusscale` over its
//! radius further out, up to `r_dof2_maxblursize` pixels), a tap taken where its own blur
//! reaches its radius.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

/// `r_dof2_radiusscale`, `r_dof2_maxblursize` (their defaults), and the angle from a tap to the
/// next (`dword_182248ED4`: the golden angle).
const RADIUS_SCALE: f32 = 0.25;
const MAX_BLUR: f32 = 5.0;
const TAP_ANGLE: f32 = 2.399_963;
/// The most taps (`Dof2CBParams_t`'s array).
const TAPS: usize = 256;

/// A camera's depth of field (`point_camera`'s `dof_*` keys): the distances it is all blurred
/// before, crisp from, crisp to and all blurred past, and its tilt to the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lens {
    pub near_blurry: f32,
    pub near_crisp: f32,
    pub far_crisp: f32,
    pub far_blurry: f32,
    pub tilt_to_ground: f32,
}

/// `dof.wgsl`'s `Dof`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Constants {
    to_world: [[f32; 4]; 4],
    lens_plane: [f32; 4],
    ramps: [f32; 4],
    kernel: [f32; 4],
    taps: [[f32; 4]; TAPS],
}

/// The spiral's taps for a target of `size`: each's offset in the texture and the blurs
/// (pixels) it comes in between; and how many.
fn taps(size: (u32, u32)) -> ([[f32; 4]; TAPS], usize) {
    let mut out = [[0.0; 4]; TAPS];
    let (mut radius, mut angle, mut count) = (RADIUS_SCALE, 0.0f32, 0);
    while radius < MAX_BLUR && count < TAPS {
        out[count] = [angle.cos() / size.0 as f32 * radius, angle.sin() / size.1 as f32 * radius, radius - 0.5, radius + 0.5];
        angle += TAP_ANGLE;
        radius += RADIUS_SCALE / radius;
        count += 1;
    }
    (out, count)
}

/// The lens plane of a view at `eye` looking along `forward` (a world point's distance from
/// it: `xyz` · the point + `w`), and the blur's ramps over that distance.
fn lens_plane(lens: &Lens, eye: Vec3, forward: Vec3) -> ([f32; 4], [f32; 4]) {
    let n = Vec3::new(forward.x, forward.y, forward.z * (1.0 - lens.tilt_to_ground)).normalize_or_zero();
    let near = lens.near_crisp - lens.near_blurry;
    let far = lens.far_blurry - lens.far_crisp;
    ([n.x, n.y, n.z, -n.dot(eye)], [-1.0 / near, lens.near_blurry / near + 1.0, 1.0 / far, -lens.far_crisp / far])
}

/// The size-bound targets: how blurred each pixel is, the blurred light.
struct Targets {
    size: (u32, u32),
    coc: wgpu::TextureView,
    out: wgpu::TextureView,
}

pub(crate) struct Pass {
    layout: wgpu::BindGroupLayout,
    pipelines: [wgpu::RenderPipeline; 2],
    constants: wgpu::Buffer,
    sampler: wgpu::Sampler,
    format: wgpu::TextureFormat,
    targets: Option<Targets>,
}

impl std::fmt::Debug for Pass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("dof::Pass").finish_non_exhaustive()
    }
}

/// How blurred a pixel is: one channel.
const COC_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

impl Pass {
    /// The passes over a light of `format`, reading a depth of `samples` samples.
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Pass {
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let texture = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 depth of field"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: fragment, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
                texture(1),
                texture(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: fragment,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: samples > 1 },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 4, visibility: fragment, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let depth_type = if samples > 1 { "texture_depth_multisampled_2d" } else { "texture_depth_2d" };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 depth of field"), source: wgpu::ShaderSource::Wgsl(shader!("dof.wgsl").replace("DEPTH_TYPE", depth_type).into()) });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 depth of field"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = |entry: &str, target: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_full"), compilation_options: Default::default(), buffers: &[] },
                fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some(entry), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: target, blend: None, write_mask: wgpu::ColorWrites::ALL })] }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Pass {
            pipelines: [pipeline("fs_coc", COC_FORMAT), pipeline("fs_dof", format)],
            constants: device.create_buffer(&wgpu::BufferDescriptor { label: Some("cs2 depth of field"), size: size_of::<Constants>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor { label: Some("cs2 depth of field"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() }),
            layout,
            format,
            targets: None,
        }
    }

    /// Records the two passes over `light` (the resolved light, `size`) by the frame's `depth`
    /// seen through `view_proj` from `eye`; the blurred light.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, light: &wgpu::TextureView, depth: &wgpu::TextureView, (view_proj, eye): (Mat4, Vec3), lens: &Lens, size: (u32, u32)) -> wgpu::TextureView {
        if self.targets.as_ref().is_none_or(|t| t.size != size) {
            let texture = |label: &str, format: wgpu::TextureFormat| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            self.targets = Some(Targets { size, coc: texture("cs2 depth of field blur", COC_FORMAT), out: texture("cs2 depth of field", self.format) });
        }
        let Some(t) = self.targets.as_ref() else { return light.clone() };
        let to_world = view_proj.inverse();
        // The view's forward: from the near plane's middle to the far's.
        let forward = (to_world.project_point3(Vec3::new(0.0, 0.0, 1.0)) - to_world.project_point3(Vec3::ZERO)).normalize_or_zero();
        let (plane, ramps) = lens_plane(lens, eye, forward);
        let (taps, count) = taps(size);
        let constants = Constants { to_world: to_world.to_cols_array_2d(), lens_plane: plane, ramps, kernel: [MAX_BLUR, count as f32, 1.0 / size.0 as f32, 1.0 / size.1 as f32], taps };
        queue.write_buffer(&self.constants, 0, bytemuck::bytes_of(&constants));
        // "DOF2 CoC" reads the depth; "DOF2 Final" the light and that blur.
        let group = |blur: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cs2 depth of field"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.constants.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(light) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(blur) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(depth) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                ],
            })
        };
        // (The first pass binds the light in the blur's place: it reads neither.)
        for (k, (label, target, blur)) in [("DOF2 CoC", &t.coc, light), ("DOF2 Final", &t.out, &t.coc)].into_iter().enumerate() {
            let group = group(blur);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipelines[k]);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        t.out.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spiral_s_taps_go_out_to_the_most_blur() {
        let (taps, count) = taps((1000, 500));
        assert!(count > 40 && count < TAPS, "{count}");
        // The first at the radius scale along X, each on a pixel's share of the texture.
        assert_eq!(taps[0], [RADIUS_SCALE / 1000.0, 0.0, RADIUS_SCALE - 0.5, RADIUS_SCALE + 0.5]);
        let radius = |k: usize| (taps[k][2] + taps[k][3]) * 0.5;
        assert!((0..count - 1).all(|k| radius(k + 1) > radius(k)) && radius(count - 1) < MAX_BLUR && radius(count - 1) > MAX_BLUR - 0.1, "{}", radius(count - 1));
        assert_eq!(taps[count], [0.0; 4]);
    }

    #[test]
    fn the_blur_ramps_from_blurry_to_crisp_and_back_over_the_lens_plane_s_distance() {
        let lens = Lens { near_blurry: 100.0, near_crisp: 210.0, far_crisp: 210.0, far_blurry: 2000.0, tilt_to_ground: 0.5 };
        // Looking level along X from (10, 0, 50): the plane's distance is the X past the eye.
        let (plane, ramps) = lens_plane(&lens, Vec3::new(10.0, 0.0, 50.0), Vec3::X);
        let blur = |p: Vec3| {
            let off = plane[0] * p.x + plane[1] * p.y + plane[2] * p.z + plane[3];
            (off * ramps[0] + ramps[1]).clamp(0.0, 1.0).max((off * ramps[2] + ramps[3]).clamp(0.0, 1.0))
        };
        for (x, want) in [(60.0, 1.0), (110.0, 1.0), (165.0, 0.5), (220.0, 0.0), (1115.0, 0.5), (2010.0, 1.0), (9000.0, 1.0)] {
            assert!((blur(Vec3::new(x, 300.0, -40.0)) - want).abs() < 1e-3, "{x}: {}", blur(Vec3::new(x, 300.0, -40.0)));
        }
        // Looking down: the tilt lays the plane's normal toward the level.
        let down = Vec3::new(1.0, 0.0, -1.0).normalize();
        let (tilted, _) = lens_plane(&lens, Vec3::ZERO, down);
        assert!((tilted[2] / tilted[0] + 0.5).abs() < 1e-5, "{tilted:?}");
    }
}
