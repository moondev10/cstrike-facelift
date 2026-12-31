//! The GPU side of Panorama's renderer: a document's textures ([`TextureOp`]), and each
//! element's canvases drawn from their display lists ([`Canvas`]) — quads in batches by texture,
//! composition layers drawn into textures of a pool, blurred, then drawn into what holds them
//! with their effects. A canvas is drawn when it comes, and kept as a texture until its element
//! changes.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cs2_particles::cards::{Cards, Output, Prepared};
use cs2_particles::textures::{create_texture, write_texture};
use crate::display::{Canvas, Cmd, Composite, Crosshair, LayerBlend, Particles, Quad, TexFormat, TexId, TextureOp};

/// The canvases' and layers' format: premultiplied linear light, stored sRGB-encoded (blended
/// and sampled in linear light).
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Pool textures are made in steps of this many pixels a side.
const POOL_STEP: u32 = 64;
/// How long a pool texture no layer takes is kept: longer than the elements that change by the
/// second (the round's timer) wait for their next drawing.
pub const POOL_KEPT: Duration = Duration::from_secs(5);
/// Bytes between passes' uniforms (the dynamic offset alignment).
const PASS_STRIDE: u64 = 256;
/// Taps each side a blur takes at most.
const MAX_TAPS: f32 = 64.0;

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct PassUniform {
    origin: [f32; 2],
    size: [f32; 2],
    blur: [f32; 4],
    texel: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CompositeInstance {
    rect: [f32; 4],
    tint: [f32; 4],
    params: [f32; 4],
    mask_m: [f32; 4],
    mask_t: [f32; 4],
    clip: [f32; 4],
    /// The sector kept: centre, start and sweep (degrees); a negative sweep keeps all.
    radial: [f32; 4],
}

struct Texture {
    texture: wgpu::Texture,
    group: wgpu::BindGroup,
    format: TexFormat,
    view: wgpu::TextureView,
    /// Read as sRGB (a CS2 texture's), where the texture can be.
    srgb: Option<wgpu::TextureView>,
}

/// An element's canvas on the GPU: premultiplied RGBA, `generation` new each time the texture
/// is made again.
#[derive(Clone)]
pub struct Target {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
    pub generation: u64,
}

/// An element as last drawn: where its canvases lie on the screen, and each one that holds
/// anything.
#[derive(Clone, Default)]
pub struct Element {
    pub x: i32,
    pub y: i32,
    /// Its box but its particle scenes ([`Canvas::solid`]).
    pub solid: Option<[i32; 4]>,
    pub normal: Option<Target>,
    pub additive: Option<Target>,
    pub blur: Option<Target>,
}

/// What a drawing changed of a document's elements, on the GPU already: they may be drawn on
/// one thread and shown by another.
pub struct Painted {
    /// The first drawing of a document: none of another's elements stays.
    pub reset: bool,
    pub elements: Vec<(usize, Element)>,
    /// [`crate::Drawn::order`].
    pub order: Vec<usize>,
}

/// An element's canvases read back: premultiplied RGBA rows (tools drawing them offline).
pub struct ReadBack {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub normal: Option<Vec<u8>>,
    pub additive: Option<Vec<u8>>,
    pub blur: Option<Vec<u8>>,
}

/// A layer texture of the pool.
struct Pooled {
    width: u32,
    height: u32,
    /// It holds a layer the pass reading it is not planned for yet.
    busy: bool,
    /// The last update a layer took it in.
    used: Instant,
    /// Its view, and the group a pass reads it by; made before the first passes using it run.
    made: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

/// The textures the composition layers draw into. The passes of an update run in the order they
/// are planned in, so one is free for the next layer as soon as the pass reading it is planned.
struct Pool {
    layers: Vec<Pooled>,
    /// When the update being planned began.
    now: Instant,
}

impl Pool {
    fn new() -> Pool {
        Pool { layers: Vec::new(), now: Instant::now() }
    }

    /// A texture for a layer of `width` × `height`, busy until released: the smallest free one
    /// that holds it with no more than twice the texels it needs (a small layer is not to keep a
    /// big texture alive), else a new one.
    fn acquire(&mut self, (width, height): (u32, u32)) -> usize {
        let (width, height) = (width.div_ceil(POOL_STEP) * POOL_STEP, height.div_ceil(POOL_STEP) * POOL_STEP);
        let texels = |w: u32, h: u32| u64::from(w) * u64::from(h);
        let most = 2 * texels(width, height);
        let free = self.layers.iter().enumerate().filter(|(_, p)| !p.busy && p.width >= width && p.height >= height && texels(p.width, p.height) <= most);
        let i = match free.min_by_key(|(_, p)| texels(p.width, p.height)) {
            Some((i, _)) => i,
            None => {
                self.layers.push(Pooled { width, height, busy: false, used: self.now, made: None });
                self.layers.len() - 1
            }
        };
        (self.layers[i].busy, self.layers[i].used) = (true, self.now);
        i
    }

    /// The passes planned from here on may draw into texture `i`.
    fn release(&mut self, i: usize) {
        self.layers[i].busy = false;
    }

    /// The textures no layer took for [`POOL_KEPT`] before `now` go.
    fn trim(&mut self, now: Instant) {
        self.layers.retain(|p| now.saturating_duration_since(p.used) < POOL_KEPT);
    }

    /// Texture `i`'s size in texels.
    fn size(&self, i: usize) -> [f32; 2] {
        [self.layers[i].width as f32, self.layers[i].height as f32]
    }

    fn view(&self, i: usize) -> Option<&wgpu::TextureView> {
        self.layers[i].made.as_ref().map(|(view, _)| view)
    }

    fn group(&self, i: usize) -> Option<&wgpu::BindGroup> {
        self.layers[i].made.as_ref().map(|(_, group)| group)
    }
}

/// What a pass draws into.
#[derive(Clone, Copy)]
enum Dest {
    /// Element `k`'s list `n` (normal, additive, blur).
    Element(usize, usize),
    Pool(usize),
}

enum Draw {
    Quads { texture: Option<TexId>, instances: std::ops::Range<u32> },
    Composite { layer: usize, mask: Option<TexId>, instance: u32, blend: LayerBlend },
    /// The plan's particle batch.
    Particles(usize),
    /// The plan's crosshair.
    Crosshair(usize),
}

enum Step {
    Draw { into: Dest, size: (u32, u32), uniform: u32, draws: Vec<Draw> },
    Blur { from: usize, into: usize, size: (u32, u32), uniform: u32 },
}

/// A display list's layer: its canvas pixels, what it draws in order, how it is drawn into what
/// holds it (none for the canvas itself).
struct Node {
    rect: [i32; 4],
    items: Vec<Item>,
    composite: Option<Composite>,
}

impl Node {
    fn size(&self) -> (u32, u32) {
        ((self.rect[2] - self.rect[0]).max(1) as u32, (self.rect[3] - self.rect[1]).max(1) as u32)
    }
}

enum Item {
    Quad(Quad, Option<TexId>),
    Layer(usize),
    Particles(Arc<Particles>),
    Crosshair(Arc<Crosshair>),
}

/// What an update draws: the passes, and the instances and uniforms they take.
#[derive(Default)]
struct Plan {
    steps: Vec<Step>,
    quads: Vec<Quad>,
    composites: Vec<CompositeInstance>,
    uniforms: Vec<PassUniform>,
    /// Particle batches, each with its target's origin (canvas pixels) and size.
    particles: Vec<Batch>,
    /// The crosshairs, each with its target's origin (canvas pixels) and size.
    crosshairs: Vec<Aimed>,
}

/// A particle batch, its target's origin (canvas pixels) and size.
type Batch = (Arc<Particles>, [f32; 2], (u32, u32));

/// A crosshair, its target's origin (canvas pixels) and size.
type Aimed = (Arc<Crosshair>, [i32; 2], (u32, u32));

pub struct Renderer {
    quad_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    erase_pipeline: wgpu::RenderPipeline,
    add_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    texture_layout: wgpu::BindGroupLayout,
    pass_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Bound where a quad has no texture, and where a layer has no mask.
    white: wgpu::BindGroup,
    textures: HashMap<TexId, Texture>,
    elements: Vec<Element>,
    pool: Pool,
    uniforms: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    quads: Option<wgpu::Buffer>,
    composites: Option<wgpu::Buffer>,
    generation: u64,
    cards: Cards,
    /// CS2's crosshair program, built at the first crosshair (`None` inside when it cannot be):
    /// one crosshair drawn an update.
    crosshair: Option<Option<cs2_render::crosshair::Pass>>,
}

fn texture_bind(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, view: &wgpu::TextureView, sampler: &wgpu::Sampler) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("panorama texture"),
        layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) }],
    })
}

fn premultiplied_blend() -> wgpu::BlendState {
    wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
}

/// What is drawn cuts away what is under it by its alpha.
fn erase_blend() -> wgpu::BlendState {
    let cut = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
    wgpu::BlendState { color: cut, alpha: cut }
}

/// What is drawn adds its light, the alpha under it kept.
fn add_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
        alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
    }
}

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Renderer {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("panorama"), source: wgpu::ShaderSource::Wgsl(shader!("panorama/gpu.wgsl").into()) });
        let pass_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("panorama pass"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: wgpu::BufferSize::new(size_of::<PassUniform>() as u64) },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("panorama texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("panorama"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("panorama"), bind_group_layouts: groups, immediate_size: 0 });
        let quad_layout = layout(&[Some(&pass_layout), Some(&texture_layout)]);
        let composite_layout = layout(&[Some(&pass_layout), Some(&texture_layout), Some(&texture_layout)]);
        let blur_layout = layout(&[Some(&pass_layout), Some(&texture_layout)]);
        let strip = wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() };
        let quad_attributes = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x2, 2 => Uint32, 3 => Uint32, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4,
            7 => Float32x4, 8 => Float32x4, 9 => Float32x4, 10 => Float32x4, 11 => Float32x4, 12 => Float32x4, 13 => Float32x4
        ];
        let composite_attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4];
        let pipeline = |label: &str, layout: &wgpu::PipelineLayout, vs: &str, fs: &str, buffers: &[Option<wgpu::VertexBufferLayout>], primitive: wgpu::PrimitiveState, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState { module: &shader, entry_point: Some(vs), compilation_options: Default::default(), buffers },
                primitive,
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let quad_pipeline = pipeline(
            "panorama quads",
            &quad_layout,
            "vs_quad",
            "fs_quad",
            &[Some(wgpu::VertexBufferLayout { array_stride: size_of::<Quad>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &quad_attributes })],
            strip,
            Some(premultiplied_blend()),
        );
        let composite_buffers = [Some(wgpu::VertexBufferLayout { array_stride: size_of::<CompositeInstance>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &composite_attributes })];
        let composite_pipeline = pipeline("panorama layers", &composite_layout, "vs_composite", "fs_composite", &composite_buffers, strip, Some(premultiplied_blend()));
        let erase_pipeline = pipeline("panorama cuts", &composite_layout, "vs_composite", "fs_composite", &composite_buffers, strip, Some(erase_blend()));
        let add_pipeline = pipeline("panorama additive layers", &composite_layout, "vs_composite", "fs_composite_add", &composite_buffers, strip, Some(add_blend()));
        let blur_pipeline = pipeline("panorama blur", &blur_layout, "vs_full", "fs_blur", &[], wgpu::PrimitiveState::default(), None);
        let white_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("panorama white"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(white_texture.as_image_copy(), &[255; 4], wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) }, wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 });
        let white = texture_bind(device, &texture_layout, &white_texture.create_view(&Default::default()), &sampler);
        Renderer {
            quad_pipeline,
            composite_pipeline,
            erase_pipeline,
            add_pipeline,
            blur_pipeline,
            texture_layout,
            pass_layout,
            sampler,
            white,
            textures: HashMap::new(),
            elements: Vec::new(),
            pool: Pool::new(),
            uniforms: None,
            quads: None,
            composites: None,
            generation: 0,
            cards: Cards::new(device, queue, Output { format: FORMAT, depth: None, samples: 1 }),
            crosshair: None,
        }
    }

    /// Element `k` as last drawn.
    pub fn element(&self, k: usize) -> Option<&Element> {
        self.elements.get(k)
    }

    /// From now on a particle panel's pipeline is built off the frame that first needs it, and
    /// its particles show from the frame it is ready in ([`Cards::build_off_frame`]): for a
    /// document drawn frame after frame.
    pub fn build_off_frame(&mut self) {
        self.cards.build_off_frame();
    }

    /// `drawn`'s canvases drawn after its texture changes, both taken out of it.
    pub fn paint(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, drawn: &mut crate::Drawn) -> Painted {
        let (textures, canvases) = (std::mem::take(&mut drawn.textures), std::mem::take(&mut drawn.canvases));
        let again: Vec<usize> = canvases.iter().map(|(k, _)| *k).collect();
        self.update(device, queue, drawn.reset, &textures, canvases);
        let elements = again.into_iter().filter_map(|k| Some((k, self.elements.get(k)?.clone()))).collect();
        Painted { reset: drawn.reset, elements, order: std::mem::take(&mut drawn.order) }
    }

    /// Applies `textures` (in order), then draws `canvases` into their elements' canvases
    /// (`None`: the element shows nothing); after a `reset` (a new document's first drawing)
    /// nothing drawn before stays.
    pub fn update(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, reset: bool, textures: &[TextureOp], canvases: Vec<(usize, Option<Canvas>)>) {
        if reset {
            self.textures.clear();
            self.elements.clear();
        }
        for op in textures {
            self.texture(device, queue, op);
        }
        if canvases.is_empty() {
            return;
        }
        let mut plan = Plan::default();
        self.pool.now = Instant::now();
        for (k, canvas) in canvases {
            if self.elements.len() <= k {
                self.elements.resize_with(k + 1, Element::default);
            }
            let Some(canvas) = canvas else {
                self.elements[k] = Element::default();
                continue;
            };
            let size = (canvas.width, canvas.height);
            // (One that moved gets textures of its own: those it had may be shown where it was
            // for a frame more.)
            if (self.elements[k].x, self.elements[k].y) != (canvas.x, canvas.y) {
                self.elements[k] = Element::default();
            }
            for (n, list) in [canvas.normal, canvas.additive, canvas.blur].into_iter().enumerate() {
                if list.is_empty() {
                    *self.slot(k, n) = None;
                    continue;
                }
                self.ensure_target(device, k, n, size);
                plan.canvas(&mut self.pool, &parse(&list, size), Dest::Element(k, n));
            }
            self.elements[k].x = canvas.x;
            self.elements[k].y = canvas.y;
            self.elements[k].solid = canvas.solid;
        }
        self.run(device, queue, plan);
        self.pool.trim(self.pool.now);
    }

    /// Lets go the layer textures not used for a while: for the frames no canvas comes in, a
    /// document that stopped changing or showing keeping its canvases only. Whether some are
    /// kept yet.
    pub fn trim(&mut self) -> bool {
        if !self.pool.layers.is_empty() {
            self.pool.trim(Instant::now());
        }
        !self.pool.layers.is_empty()
    }

    fn slot(&mut self, k: usize, n: usize) -> &mut Option<Target> {
        let e = &mut self.elements[k];
        match n {
            0 => &mut e.normal,
            1 => &mut e.additive,
            _ => &mut e.blur,
        }
    }

    fn texture(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, op: &TextureOp) {
        match op {
            TextureOp::Create { id, width, height, format } => {
                let (texture, view, srgb) = create_texture(device, *format, (*width, *height));
                let group = texture_bind(device, &self.texture_layout, &view, &self.sampler);
                self.textures.insert(*id, Texture { texture, group, format: *format, view, srgb });
            }
            TextureOp::Write { id, x, y, width, height, data } => {
                if let Some(t) = self.textures.get(id) {
                    write_texture(device, queue, (&t.texture, t.format), [*x, *y, *width, *height], data);
                }
            }
            TextureOp::Free(id) => {
                self.textures.remove(id);
            }
        }
    }
}

impl Renderer {
    fn ensure_target(&mut self, device: &wgpu::Device, k: usize, n: usize, (width, height): (u32, u32)) {
        if self.slot(k, n).as_ref().is_some_and(|t| (t.width, t.height) == (width, height)) {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("panorama canvas"),
            size: wgpu::Extent3d { width: width.max(1), height: height.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        self.generation += 1;
        *self.slot(k, n) = Some(Target { texture, view, width, height, generation: self.generation });
    }

    /// Makes the pool's textures that were planned but are not there yet.
    fn make_layers(&mut self, device: &wgpu::Device) {
        for p in self.pool.layers.iter_mut().filter(|p| p.made.is_none()) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("panorama layer"),
                size: wgpu::Extent3d { width: p.width, height: p.height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            let group = texture_bind(device, &self.texture_layout, &view, &self.sampler);
            p.made = Some((view, group));
        }
    }

    fn buffer(device: &wgpu::Device, queue: &wgpu::Queue, slot: &mut Option<wgpu::Buffer>, bytes: &[u8], usage: wgpu::BufferUsages, label: &str) {
        if bytes.is_empty() {
            return;
        }
        if slot.as_ref().is_none_or(|b| b.size() < bytes.len() as u64) {
            *slot = Some(device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: (bytes.len() as u64).next_power_of_two(), usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }));
        }
        if let Some(b) = slot {
            queue.write_buffer(b, 0, bytes);
        }
    }

    fn run(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, plan: Plan) {
        if plan.steps.is_empty() {
            return;
        }
        self.make_layers(device);
        Self::buffer(device, queue, &mut self.quads, bytemuck::cast_slice(&plan.quads), wgpu::BufferUsages::VERTEX, "panorama quads");
        Self::buffer(device, queue, &mut self.composites, bytemuck::cast_slice(&plan.composites), wgpu::BufferUsages::VERTEX, "panorama layers");
        let mut uniform_bytes = vec![0u8; plan.uniforms.len() * PASS_STRIDE as usize];
        for (i, u) in plan.uniforms.iter().enumerate() {
            let at = i * PASS_STRIDE as usize;
            uniform_bytes[at..at + size_of::<PassUniform>()].copy_from_slice(bytemuck::bytes_of(u));
        }
        let needed = uniform_bytes.len() as u64;
        if self.uniforms.as_ref().is_none_or(|(b, _)| b.size() < needed) {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("panorama passes"), size: needed.next_power_of_two(), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("panorama passes"),
                layout: &self.pass_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &buffer, offset: 0, size: wgpu::BufferSize::new(size_of::<PassUniform>() as u64) }),
                }],
            });
            self.uniforms = Some((buffer, group));
        }
        let textures = &self.textures;
        let view = |id: TexId, srgb: bool| textures.get(&id).map(|t| if srgb { t.srgb.as_ref().unwrap_or(&t.view).clone() } else { t.view.clone() });
        self.cards.begin_frame();
        let prepared: Vec<Option<Prepared>> = plan.particles.iter().map(|(p, origin, size)| self.cards.prepare(device, &view, p, Some((*origin, *size)), cs2_particles::cards::Mode::Panorama, cs2_particles::cards::Inputs::default())).collect();
        self.cards.upload(queue);
        // The first crosshair's shapes, seen from its target's corner.
        let crosshair = plan.crosshairs.first().and_then(|(c, at, size)| {
            let pass = self.crosshair.get_or_insert_with(|| cs2_render::crosshair::Pass::new(device, queue, FORMAT)).as_mut()?;
            let [x, y] = c.origin;
            let clip = [c.clip[0] - x, c.clip[1] - y, c.clip[2] - x, c.clip[3] - y];
            pass.prepare(queue, &c.params, *size, [at[0] - x, at[1] - y], clip)?;
            Some(())
        });
        let Some((uniform_buffer, pass_group)) = &self.uniforms else { return };
        queue.write_buffer(uniform_buffer, 0, &uniform_bytes);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("panorama") });
        for step in &plan.steps {
            let (view, size, uniform) = match step {
                Step::Draw { into, size, uniform, .. } => {
                    let view = match *into {
                        Dest::Element(k, n) => {
                            let e = &self.elements[k];
                            match n {
                                0 => e.normal.as_ref(),
                                1 => e.additive.as_ref(),
                                _ => e.blur.as_ref(),
                            }
                            .map(|t| &t.view)
                        }
                        Dest::Pool(i) => self.pool.view(i),
                    };
                    (view, *size, *uniform)
                }
                Step::Blur { into, size, uniform, .. } => (self.pool.view(*into), *size, *uniform),
            };
            let Some(view) = view else { continue };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("panorama"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
            pass.set_bind_group(0, pass_group, &[uniform * PASS_STRIDE as u32]);
            match step {
                Step::Blur { from, .. } => {
                    pass.set_pipeline(&self.blur_pipeline);
                    pass.set_bind_group(1, self.pool.group(*from), &[]);
                    pass.draw(0..3, 0..1);
                }
                Step::Draw { draws, .. } => {
                    for draw in draws {
                        match draw {
                            Draw::Quads { texture, instances } => {
                                let Some(quads) = &self.quads else { continue };
                                let group = match texture {
                                    None => &self.white,
                                    Some(id) => match self.textures.get(id) {
                                        Some(t) => &t.group,
                                        None => continue,
                                    },
                                };
                                pass.set_pipeline(&self.quad_pipeline);
                                pass.set_bind_group(1, group, &[]);
                                pass.set_vertex_buffer(0, quads.slice(..));
                                pass.draw(0..4, instances.clone());
                            }
                            Draw::Composite { layer, mask, instance, blend } => {
                                let Some(composites) = &self.composites else { continue };
                                let mask = match mask {
                                    None => &self.white,
                                    Some(id) => match self.textures.get(id) {
                                        Some(t) => &t.group,
                                        None => continue,
                                    },
                                };
                                pass.set_pipeline(match blend {
                                    LayerBlend::Over => &self.composite_pipeline,
                                    LayerBlend::Cut => &self.erase_pipeline,
                                    LayerBlend::Add => &self.add_pipeline,
                                });
                                pass.set_bind_group(1, self.pool.group(*layer), &[]);
                                pass.set_bind_group(2, mask, &[]);
                                pass.set_vertex_buffer(0, composites.slice(..));
                                pass.draw(0..4, *instance..*instance + 1);
                            }
                            Draw::Particles(i) => {
                                let Some(Some(p)) = prepared.get(*i) else { continue };
                                p.draw(&mut pass);
                                // Back to the pass's own state for what follows.
                                pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
                                pass.set_scissor_rect(0, 0, size.0, size.1);
                                pass.set_bind_group(0, pass_group, &[uniform * PASS_STRIDE as u32]);
                            }
                            Draw::Crosshair(i) => {
                                let (0, Some(()), Some(Some(c))) = (*i, crosshair, self.crosshair.as_ref()) else { continue };
                                c.draw(&mut pass);
                                pass.set_bind_group(0, pass_group, &[uniform * PASS_STRIDE as u32]);
                            }
                        }
                    }
                }
            }
        }
        queue.submit([encoder.finish()]);
    }

    /// Element `k`'s canvases read back (for tools); waits for the GPU.
    pub fn read(&self, device: &wgpu::Device, queue: &wgpu::Queue, k: usize) -> Option<ReadBack> {
        let e = self.elements.get(k)?;
        let any = [&e.normal, &e.additive, &e.blur].into_iter().flatten().next()?;
        let (width, height) = (any.width, any.height);
        let read = |t: &Option<Target>| t.as_ref().and_then(|t| read_texture(device, queue, &t.texture));
        Some(ReadBack { x: e.x, y: e.y, width, height, normal: read(&e.normal), additive: read(&e.additive), blur: read(&e.blur) })
    }
}

impl Plan {
    /// The passes drawing a canvas's `nodes` into `into`.
    fn canvas(&mut self, pool: &mut Pool, nodes: &[Node], into: Dest) {
        let draws = self.draws(pool, nodes, 0);
        self.pass(pool, &nodes[0], draws, into);
    }

    /// What node `n` draws, the passes of its layers planned; their textures are busy until the
    /// pass drawing it is ([`Plan::pass`]).
    fn draws(&mut self, pool: &mut Pool, nodes: &[Node], n: usize) -> Vec<Draw> {
        let node = &nodes[n];
        let mut draws: Vec<Draw> = Vec::new();
        for item in &node.items {
            match item {
                Item::Quad(q, tex) => {
                    let at = self.quads.len() as u32;
                    self.quads.push(*q);
                    match draws.last_mut() {
                        Some(Draw::Quads { texture, instances }) if texture == tex && instances.end == at => instances.end = at + 1,
                        _ => draws.push(Draw::Quads { texture: *tex, instances: at..at + 1 }),
                    }
                }
                Item::Particles(p) => {
                    draws.push(Draw::Particles(self.particles.len()));
                    self.particles.push((Arc::clone(p), [node.rect[0] as f32, node.rect[1] as f32], node.size()));
                }
                Item::Crosshair(c) => {
                    draws.push(Draw::Crosshair(self.crosshairs.len()));
                    self.crosshairs.push((Arc::clone(c), [node.rect[0], node.rect[1]], node.size()));
                }
                Item::Layer(child) => {
                    let c = &nodes[*child];
                    let Some(composite) = c.composite else { continue };
                    let layer = self.layer(pool, nodes, *child, composite.blur);
                    let [tw, th] = pool.size(layer);
                    let (m, t) = composite.mask.map_or(([0.0; 4], [0.0; 4]), |(_, m)| ([m[0], m[1], m[2], m[3]], [m[4], m[5], 0.0, 0.0]));
                    let instance = self.composites.len() as u32;
                    self.composites.push(CompositeInstance {
                        rect: c.rect.map(|v| v as f32),
                        tint: composite.tint,
                        params: [composite.saturation, if composite.mask.is_some() { 1.0 } else { 0.0 }, tw, th],
                        mask_m: m,
                        mask_t: t,
                        clip: composite.clip,
                        radial: composite.radial.unwrap_or([0.0, 0.0, 0.0, -1.0]),
                    });
                    draws.push(Draw::Composite { layer, mask: composite.mask.map(|(id, _)| id), instance, blend: composite.blend });
                }
            }
        }
        draws
    }

    /// The passes drawing layer `n`, blurred by `blur`, into a texture of the pool, which it
    /// gives, busy. The texture is taken once the layers in it are planned: layers one in another
    /// take turns with two.
    fn layer(&mut self, pool: &mut Pool, nodes: &[Node], n: usize, blur: f32) -> usize {
        let draws = self.draws(pool, nodes, n);
        let size = nodes[n].size();
        let layer = pool.acquire(size);
        self.pass(pool, &nodes[n], draws, Dest::Pool(layer));
        if blur > 0.0 {
            let temp = pool.acquire(size);
            let taps = (blur * 3.0).ceil().min(MAX_TAPS);
            for (dir, from, into) in [([1.0, 0.0], layer, temp), ([0.0, 1.0], temp, layer)] {
                let [tw, th] = pool.size(from);
                let uniform = self.uniforms.len() as u32;
                self.uniforms.push(PassUniform { origin: [0.0; 2], size: [size.0 as f32, size.1 as f32], blur: [dir[0], dir[1], blur, taps], texel: [1.0 / tw, 1.0 / th, 0.0, 0.0] });
                self.steps.push(Step::Blur { from, into, size, uniform });
            }
            pool.release(temp);
        }
        layer
    }

    /// The pass drawing `node`'s `draws` into `into`, the last to read their layers' textures.
    fn pass(&mut self, pool: &mut Pool, node: &Node, draws: Vec<Draw>, into: Dest) {
        for draw in &draws {
            if let Draw::Composite { layer, .. } = draw {
                pool.release(*layer);
            }
        }
        let size = node.size();
        let uniform = self.uniforms.len() as u32;
        self.uniforms.push(PassUniform { origin: [node.rect[0] as f32, node.rect[1] as f32], size: [size.0 as f32, size.1 as f32], blur: [0.0; 4], texel: [0.0; 4] });
        self.steps.push(Step::Draw { into, size, uniform, draws });
    }
}

/// Documents drawn without a window (tools): a GPU device of its own, the elements drawn on it
/// and read back.
pub struct Offline {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    /// The elements in the order they paint ([`crate::Drawn::order`]).
    order: Vec<usize>,
}

impl Offline {
    /// The first GPU adapter's device; `None` without one.
    pub fn new() -> Option<Offline> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).map_err(|e| log::warn!("Panorama offline: {e}")).ok()?;
        let features = adapter.features() & (wgpu::Features::CLIP_DISTANCES | wgpu::Features::TEXTURE_FORMAT_16BIT_NORM);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_features: features, ..Default::default() })).map_err(|e| log::warn!("Panorama offline: {e}")).ok()?;
        let renderer = Renderer::new(&device, &queue);
        Some(Offline { device, queue, renderer, order: Vec::new() })
    }

    /// Draws `drawn` (over what was drawn before).
    pub fn update(&mut self, drawn: crate::Drawn) {
        self.order = drawn.order;
        self.renderer.update(&self.device, &self.queue, drawn.reset, &drawn.textures, drawn.canvases);
    }

    /// Element `k` read back.
    pub fn read(&self, k: usize) -> Option<ReadBack> {
        self.renderer.read(&self.device, &self.queue, k)
    }

    /// Every element over `image` (`width` × `height` opaque sRGB), in their paint order: what
    /// blends, then what adds, in linear light (no world to blur under them).
    pub fn composite(&self, image: &mut [u8], width: u32, height: u32) {
        for &k in &self.order {
            let Some(rb) = self.read(k) else { continue };
            for y in 0..rb.height {
                for x in 0..rb.width {
                    let (sx, sy) = (rb.x + x as i32, rb.y + y as i32);
                    if sx < 0 || sy < 0 || sx >= width as i32 || sy >= height as i32 {
                        continue;
                    }
                    let at = ((y * rb.width + x) * 4) as usize;
                    let to = ((sy as u32 * width + sx as u32) * 4) as usize;
                    let dst = &mut image[to..to + 3];
                    let mut light: [f32; 3] = std::array::from_fn(|c| decode(dst[c]));
                    if let Some(normal) = &rb.normal {
                        let a = f32::from(normal[at + 3]) / 255.0;
                        for (c, l) in light.iter_mut().enumerate() {
                            *l = decode(normal[at + c]) + *l * (1.0 - a);
                        }
                    }
                    if let Some(additive) = &rb.additive {
                        for (c, l) in light.iter_mut().enumerate() {
                            *l += decode(additive[at + c]);
                        }
                    }
                    for (d, l) in dst.iter_mut().zip(light) {
                        *d = encode(l);
                    }
                }
            }
        }
    }
}

/// An sRGB byte as linear light.
fn decode(v: u8) -> f32 {
    let s = f32::from(v) / 255.0;
    if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
}

/// Linear light as an sRGB byte.
fn encode(l: f32) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let s = if l <= 0.003_130_8 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

/// Copies an RGBA8 texture's texels back, rows in order; waits for the GPU.
fn read_texture(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Option<Vec<u8>> {
    let (width, height) = (texture.width(), texture.height());
    let row = width * 4;
    let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("panorama readback"), size: u64::from(padded) * u64::from(height), usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("panorama readback") });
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
    device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    rx.recv().ok()?.ok()?;
    let mapped = slice.get_mapped_range().ok()?;
    let mut pixels = Vec::with_capacity((row * height) as usize);
    for y in 0..height {
        let start = (y * padded) as usize;
        pixels.extend_from_slice(&mapped[start..start + row as usize]);
    }
    drop(mapped);
    buffer.unmap();
    Some(pixels)
}

/// `cmds` as layers: the canvas (`width` × `height`) first, each layer after the one holding
/// it; a layer never closed is not drawn.
fn parse(cmds: &[Cmd], (width, height): (u32, u32)) -> Vec<Node> {
    let mut nodes = vec![Node { rect: [0, 0, width as i32, height as i32], items: Vec::new(), composite: None }];
    let mut stack = vec![0usize];
    for cmd in cmds {
        let current = stack.last().copied().unwrap_or(0);
        match cmd {
            Cmd::Quad(q, tex) => nodes[current].items.push(Item::Quad(*q, *tex)),
            Cmd::Particles(p) => nodes[current].items.push(Item::Particles(Arc::clone(p))),
            Cmd::Crosshair(c) => nodes[current].items.push(Item::Crosshair(Arc::clone(c))),
            Cmd::Push(rect) => {
                let id = nodes.len();
                nodes.push(Node { rect: *rect, items: Vec::new(), composite: None });
                nodes[current].items.push(Item::Layer(id));
                stack.push(id);
            }
            Cmd::Pop(c) => {
                if stack.len() > 1 {
                    nodes[current].composite = Some(*c);
                    stack.pop();
                }
            }
        }
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::kind;

    /// The commands of a drawing written as its quads (digits) in its layers (`(…)`, or `[…]` for
    /// a blurred one), every layer of one size.
    fn commands(drawing: &str) -> Vec<Cmd> {
        let pop = |blur: f32| Cmd::Pop(Composite { tint: [1.0; 4], saturation: 1.0, blur, mask: None, clip: [0.0; 4], radial: None, blend: LayerBlend::Over });
        drawing
            .chars()
            .map(|c| match c {
                '(' | '[' => Cmd::Push([0, 0, 200, 100]),
                ')' => pop(0.0),
                ']' => pop(2.0),
                quad => Cmd::Quad(Quad::new(kind::FILL, [0.0; 6], [0.0; 4], [quad as u32 as f32; 4], [0.0; 4]), None),
            })
            .collect()
    }

    /// What the canvas holds once `plan`'s passes ran in order, written the same way (a layer as
    /// `(…)`).
    fn drawn(plan: &Plan) -> String {
        let mut held: HashMap<usize, String> = HashMap::new();
        let mut canvas = String::new();
        for step in &plan.steps {
            match step {
                Step::Blur { from, into, .. } => {
                    let blurred = held[from].clone();
                    held.insert(*into, blurred);
                }
                Step::Draw { into, draws, .. } => {
                    let mut out = String::new();
                    for draw in draws {
                        match draw {
                            Draw::Quads { instances, .. } => out.extend(plan.quads[instances.start as usize..instances.end as usize].iter().filter_map(|q| char::from_u32(q.color[0] as u32))),
                            Draw::Composite { layer, .. } => {
                                assert!(!matches!(into, Dest::Pool(i) if i == layer), "a pass reads what it draws into");
                                out += &format!("({})", held[layer]);
                            }
                            _ => {}
                        }
                    }
                    match into {
                        Dest::Pool(i) => _ = held.insert(*i, out),
                        Dest::Element(..) => canvas = out,
                    }
                }
            }
        }
        canvas
    }

    #[test]
    fn layers_share_textures_and_each_is_read_as_it_was_drawn() {
        for (drawing, textures) in [("1(2(3(4(5(6)))))7", 2), ("(1)(2)(3)", 3), ("(1(2)(3))4[5(6)7](8[9])", 4), ("[1[2[3]]]", 2)] {
            let (mut plan, mut pool) = (Plan::default(), Pool::new());
            // Twice, as two elements of an update: the second takes no more textures.
            for _ in 0..2 {
                plan.canvas(&mut pool, &parse(&commands(drawing), (200, 100)), Dest::Element(0, 0));
                assert_eq!(drawn(&plan), drawing.replace('[', "(").replace(']', ")"));
                assert_eq!(pool.layers.len(), textures, "{drawing}");
            }
            assert!(pool.layers.iter().all(|p| !p.busy), "{drawing}");
        }
    }

    #[test]
    fn a_texture_goes_to_layers_near_its_size_and_unused_goes_away() {
        let mut pool = Pool::new();
        let wide = pool.acquire((250, 100));
        pool.release(wide);
        assert_eq!(pool.acquire((100, 90)), wide, "half of it");
        pool.release(wide);
        let small = pool.acquire((60, 60));
        assert_ne!(small, wide, "too big for so little");
        pool.release(small);
        assert_ne!(pool.acquire((260, 100)), wide, "too small");
        let later = pool.now + POOL_KEPT;
        pool.now = later;
        pool.acquire((60, 60));
        pool.trim(later);
        assert_eq!(pool.layers.iter().map(|p| (p.width, p.height)).collect::<Vec<_>>(), [(64, 64)]);
    }
}
