//! Not CS2's: models in one colour over their own drawing (`tint_objects.wgsl`), the players a
//! plugin tints (`cs_plugin::PlayerTint`): each tinted model drawn again in the frame's pass,
//! depth-tested against what is drawn (its own depth a hair nearer passes, anything nearer
//! hides it), as the colour shaded or flat, or as a shell of the colour pushed out and added,
//! as the engine's glow shell (`kRenderFxGlowShell`'s `renderamt` 20: 1 unit).

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};

use super::{GpuModel, Instance, Vertex};
use crate::Draw;

/// The most tinted models a frame draws (`tint_objects.wgsl`'s `tints`).
pub const MAX_TINTED: usize = 64;
/// How far a shell stands off its model (units): the engine's `renderamt · 0.05` at 20.
const SHELL_PUSH: f32 = 1.0;

/// How a model is tinted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TintKind {
    /// The colour shaded by the model's light, over it.
    Lit,
    /// The colour flat, over it.
    Flat,
    /// Lit, in a shell of the colour.
    Glow,
    /// The model as it is, in a shell of the colour.
    Shell,
}

/// A model's tint: its colour as the frame's light (what the post-processing shows as the
/// colour wanted) and its kind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TintLook {
    pub color: [f32; 3],
    pub kind: TintKind,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct TintUniform {
    color: [f32; 4],
    look: [f32; 4],
}

/// The pipelines (over the model, and the shell) and the layout of a draw's tints.
#[derive(Debug)]
pub(super) struct Tint {
    over: wgpu::RenderPipeline,
    shell: wgpu::RenderPipeline,
    tints_layout: wgpu::BindGroupLayout,
}

impl Tint {
    /// The pipelines for the frame's targets (`color_format`, `depth_format`, `samples`), the
    /// models' uniforms laid out by `frame_layout`.
    pub(super) fn new(device: &wgpu::Device, frame_layout: &wgpu::BindGroupLayout, color_format: wgpu::TextureFormat, depth_format: wgpu::TextureFormat, samples: u32) -> Tint {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 tint"), source: wgpu::ShaderSource::Wgsl(shader!("models/tint_objects.wgsl").into()) });
        let tints_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 tints"), entries: &[super::uniform_entry(0, wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT)] });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 tint"), bind_group_layouts: &[Some(frame_layout), Some(&tints_layout)], immediate_size: 0 });
        let attributes = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: std::mem::offset_of!(Vertex, pos) as u64, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: std::mem::offset_of!(Vertex, normal) as u64, shader_location: 1 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint16x4, offset: std::mem::offset_of!(Vertex, bones) as u64, shader_location: 4 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: std::mem::offset_of!(Vertex, weights) as u64, shader_location: 5 },
        ];
        let buffers = [Some(wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes })];
        // The frame's depth read, not written: the model's own depth (pulled a hair nearer, as
        // its own drawing's math may round otherwise) passes, anything nearer hides it.
        let depth = wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState { constant: -2, slope_scale: -1.0, clamp: 0.0 },
        };
        let pipeline = |label: &str, vertex: &str, entry: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some(vertex), compilation_options: Default::default(), buffers: &buffers },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some(entry), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: color_format, blend, write_mask: wgpu::ColorWrites::ALL })] }),
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: Some(depth.clone()),
                multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                multiview_mask: None,
                cache: None,
            })
        };
        let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let over = pipeline("cs2 tint over", "vs_object", "fs_tint", None);
        let shell = pipeline("cs2 tint shell", "vs_shell", "fs_shell", Some(wgpu::BlendState { color: add, alpha: add }));
        Tint { over, shell, tints_layout }
    }
}

/// A frame's tinted models: each posed as the frame's draw of it (its uniform as that draw
/// writes it), drawn over by its tint (the draw's own uniform: a frame has two).
#[derive(Debug)]
pub struct TintDraw {
    tint: Arc<Tint>,
    objects: Vec<(Arc<Instance>, Arc<GpuModel>, TintKind)>,
    tints_group: wgpu::BindGroup,
}

impl TintDraw {
    pub(super) fn new(device: &wgpu::Device, tint: &Arc<Tint>, objects: Vec<(Arc<Instance>, Arc<GpuModel>, TintLook)>) -> TintDraw {
        let (objects, mut uniforms): (Vec<_>, Vec<TintUniform>) = objects
            .into_iter()
            .filter(|(_, m, _)| !m.draws.is_empty())
            .take(MAX_TINTED)
            .map(|(i, m, t)| {
                let shaded = f32::from(u8::from(matches!(t.kind, TintKind::Lit | TintKind::Glow)));
                let [r, g, b] = t.color;
                ((i, m, t.kind), TintUniform { color: [r, g, b, 1.0], look: [shaded, SHELL_PUSH, 0.0, 0.0] })
            })
            .unzip();
        uniforms.resize(MAX_TINTED, TintUniform::zeroed());
        let buffer = wgpu::util::DeviceExt::create_buffer_init(device, &wgpu::util::BufferInitDescriptor { label: Some("cs2 tints"), contents: bytemuck::cast_slice(&uniforms), usage: wgpu::BufferUsages::UNIFORM });
        let tints_group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("cs2 tints"), layout: &tint.tints_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }] });
        TintDraw { tint: Arc::clone(tint), objects, tints_group }
    }

    /// The objects of `kinds` drawn with `pipeline`, each its tint's instance.
    fn draw_objects(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline, kinds: &[TintKind]) {
        let mut set = false;
        for (k, (instance, model, kind)) in self.objects.iter().enumerate() {
            if !kinds.contains(kind) {
                continue;
            }
            if !set {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(1, &self.tints_group, &[]);
                set = true;
            }
            pass.set_bind_group(0, &instance.frame_group, &[]);
            pass.set_vertex_buffer(0, model.vertices.slice(..));
            pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
            let k = k as u32;
            for d in &model.draws {
                pass.draw_indexed(d.start..d.start + d.count, d.base_vertex, k..k + 1);
            }
        }
    }
}

impl Draw for TintDraw {
    fn upload(&self, _write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {}

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.draw_objects(pass, &self.tint.over, &[TintKind::Lit, TintKind::Flat, TintKind::Glow]);
        self.draw_objects(pass, &self.tint.shell, &[TintKind::Glow, TintKind::Shell]);
    }
}
