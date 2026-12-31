//! Particle batches ([`Particles`]) drawn by CS2's own `spritecard` shaders: a pipeline built
//! once per feature set (`cs2_render::vfx`, the `D_PANORAMA_PARTICLE` dynamic combos), blended as the
//! pixel shader's render states say, the constant blocks moved to the modules' layout, the
//! textures bound by the shader's names (read as sRGB where its variable says), the samplers
//! as its states say. What each binding is given is looked up by those names once a pipeline
//! ([`Source`]): under fire some hundred batches are prepared every frame.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cs2_assets::spirv::{BindingKind, Member};
use cs2_assets::vfxeval::Value;
use cs2_render::mboit;
use cs2_render::particle_scene::ParticleScene;
use cs2_render::vfx::alter::TONE_BINDING;
use cs2_render::vfx::bind::{SAMPLER_BINDING, SAMPLER_STATES, TEXTURE_BINDING};
use cs2_render::vfx::{Combos, Library, Pipe, Samplers, Shader, Target, align_block};
use wgpu::util::DeviceExt;

/// What the modes drawing the game's frame read besides a batch: the world's the scene (its
/// lights, fog), MBOIT's moments (its light pass), and the scene's
/// `PerViewConstantBufferCsgo_t` at the mixed resolution (its passes there); Panorama's combos
/// the power their light is raised to and the share of it drawn (none: as CS2 has it).
#[derive(Clone, Copy, Default)]
pub struct Inputs<'a> {
    pub scene: Option<&'a ParticleScene>,
    pub moments: Option<&'a mboit::Targets>,
    pub csgo: Option<&'a [u8]>,
    pub tone: Option<[f32; 2]>,
}

use crate::system::Features;
use crate::textures::TexId;

/// A particle renderer drawn by CS2's own `spritecard` shaders (their Panorama combos): the
/// shader's features, its constant blocks as CS2 lays them (the view, one for all that are seen
/// through it, the vertex and pixel controls), its textures by the shader's names, its instances
/// (`spritecardparticlesnormal`, a trail's `spritecardparticlestrailwithnormal`), into canvas
/// pixels `viewport` (`x y w h`), cut to `scissor` (`x0 y0 x1 y1`).
#[derive(Debug, Clone, PartialEq)]
pub struct Particles {
    pub features: Features,
    pub view: Arc<[u8]>,
    pub vertex: Vec<u8>,
    pub pixel: Vec<u8>,
    pub textures: Vec<(&'static str, TexId)>,
    pub instances: Vec<u8>,
    pub count: u32,
    pub viewport: [f32; 4],
    pub scissor: [f32; 4],
}


/// How a batch is drawn: by Panorama's combos (a panel's, or the game's frame without a scene),
/// into the frame or into its bloom alone ([`cs2_render::post::Glow`]); by the world's
/// (`D_PANORAMA_PARTICLE` 0) into the frame; or into MBOIT's targets, its moments
/// (`D_MBOIT_PASS1`) or its light (`D_MBOIT_PASS2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    Panorama,
    Glow,
    World,
    Moments,
    Light,
}

const SHADER: &str = "spritecard";
/// The corners of an instance's square (`spritecard`'s vertex stream 0), as a strip.
const CORNERS: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]];

use wgpu::VertexFormat as V;

use crate::system::{sprite_instance as s, trail_instance as t};
/// A sprite instance's fields by the shader's inputs (`particles.dll`'s table `0xb1460`):
/// input, format, byte offset.
const SPRITE_INPUTS: [(u32, V, usize); 6] = [
    (1, V::Float32x4, s::TIME),
    (2, V::Float32x4, s::SEQUENCE),
    (3, V::Unorm8x4, s::COLOR),
    (4, V::Float32x3, s::POSITION),
    (5, V::Float32x4, s::ROTATION),
    (6, V::Float32x3, s::NORMAL),
];
/// A trail instance's: the crop and flips declared before the head's colour, as the shader
/// has them.
const TRAIL_INPUTS: [(u32, V, usize); 12] = [
    (1, V::Float32x4, t::TIME),
    (2, V::Float32x4, t::SEQUENCE),
    (3, V::Unorm8x4, t::TAIL_COLOR),
    (4, V::Float32x4, t::point(0)),
    (5, V::Float32x4, t::point(1)),
    (6, V::Float32x4, t::point(2)),
    (7, V::Float32x4, t::point(3)),
    (8, V::Float32x4, t::END),
    (9, V::Unorm8x4, t::CROP),
    (10, V::Unorm8x4, t::HEAD_COLOR),
    (11, V::Float32x3, t::TAIL_NORMAL),
    (12, V::Float32x3, t::HEAD_NORMAL),
];

/// A lock taken whatever a panicked holder left (the library's caches hold whole entries).
fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A built pipeline, its programs and what their expressions give for its features.
struct Built {
    shader: Arc<Shader>,
    pipe: Pipe,
    values: [Vec<Value>; 2],
}

/// A pipeline to draw with, and its groups: each's layout and what its bindings are given, in
/// their order.
struct Ready {
    pipeline: wgpu::RenderPipeline,
    groups: Vec<(wgpu::BindGroupLayout, Vec<(u32, Source)>)>,
}

/// What a binding is given.
enum Source {
    /// A constant block, its members moved to where the module has them.
    Block { block: Block, size: u32, members: Vec<Member> },
    /// A storage buffer of the scene's.
    Buffer(fn(&ParticleScene) -> &wgpu::Buffer),
    /// The scene's or MBOIT's texture of its name where they are given, else the batch's (read as
    /// sRGB or not), else `without`; with none of them the batch is not drawn.
    Texture { name: String, srgb: bool, scene: Option<fn(&ParticleScene) -> &wgpu::TextureView>, moments: Option<fn(&mboit::Targets) -> &wgpu::TextureView>, without: Option<wgpu::TextureView> },
    Sampler(wgpu::Sampler),
}

/// What a constant block holds: a batch's view or controls, the scene's constants or lighting
/// (`PerViewConstantBufferCsgo_t`, `PerViewLightingConstantBufferGpu_t`), how Panorama's combos
/// show their light ([`Inputs::tone`]), or zeros.
#[derive(Clone, Copy)]
enum Block {
    View,
    Vertex,
    Pixel,
    Csgo,
    Lighting,
    Tone,
    Zeros,
}

/// The scene's texture for the shader's `name`.
fn of_scene(name: &str) -> Option<fn(&ParticleScene) -> &wgpu::TextureView> {
    match name {
        "g_tShadowDepthBufferDepth" => Some(|s| &s.shadow_depth),
        "g_tLightCookieTexture" => Some(|s| &s.cookies),
        "g_tFogCubeTexture" => Some(|s| &s.fog_cube),
        _ => None,
    }
}

/// MBOIT's moments for the shader's `name`.
fn of_moments(name: &str) -> Option<fn(&mboit::Targets) -> &wgpu::TextureView> {
    match name {
        "g_tZeroth_Moment" => Some(|m| &m.zeroth),
        "g_tMoments" => Some(|m| &m.moments),
        "g_tExtra_Moment" => Some(|m| &m.extra),
        _ => None,
    }
}

/// A batch ready to draw: its pipeline and the instances' square, its groups and instances, and
/// the viewport and scissor of its panel's box (none in the game's frame: the pass's own).
pub struct Prepared {
    pipeline: wgpu::RenderPipeline,
    corners: wgpu::Buffer,
    /// Each group and its blocks' offsets (by binding).
    groups: Vec<(wgpu::BindGroup, Vec<u32>)>,
    /// The instances' bytes in the frame's instance arena.
    instances: (wgpu::Buffer, std::ops::Range<u64>),
    count: u32,
    area: Option<([f32; 4], [u32; 4])>,
}

impl Prepared {
    /// Draws it into `pass`; its viewport and scissor, if it has them, are left set.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(([x, y, w, h], s)) = self.area {
            pass.set_viewport(x, y, w, h, 0.0, 1.0);
            pass.set_scissor_rect(s[0], s[1], s[2] - s[0], s[3] - s[1]);
        }
        pass.set_pipeline(&self.pipeline);
        for (i, (g, offsets)) in self.groups.iter().enumerate() {
            pass.set_bind_group(i as u32, g, offsets);
        }
        pass.set_vertex_buffer(0, self.corners.slice(..));
        pass.set_vertex_buffer(1, self.instances.0.slice(self.instances.1.clone()));
        pass.draw(0..4, 0..self.count);
    }
}

/// What the cards draw into, linear light: the target's format, the pass's depth format
/// (tested, not written) when it has one, and its samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Output {
    pub format: wgpu::TextureFormat,
    pub depth: Option<wgpu::TextureFormat>,
    pub samples: u32,
}

/// A pipeline's key.
type Key = (Features, Mode);

/// Pipelines being built off the frame ([`Cards::build_off_frame`]): the ends of the threads
/// building them, and which are not here yet.
struct Building {
    done: Sender<(Key, Option<Built>)>,
    ready: Receiver<(Key, Option<Built>)>,
    pending: HashSet<Key>,
    /// The shader itself, being read (`None`: read, or to be read where first needed).
    shader: Option<Receiver<Option<Arc<Shader>>>>,
}

/// Bytes for one frame's batches in buffers kept from frame to frame: the frame's bytes are
/// gathered on the CPU and written at each [`Cards::upload`] (what came since the last)
/// instead of a buffer made (and dropped) for every block of every batch. A chunk never
/// grows, so the groups made over it stay good; a frame needing more takes another, kept for
/// the frames after. Nothing of a frame is written over before the next
/// ([`Cards::begin_frame`]): its uploads all land before its commands run, so a later draw of
/// the frame writing where an earlier one's bytes are would show them its own.
struct Arena {
    usage: wgpu::BufferUsages,
    align: u64,
    /// Each chunk with the frame's bytes in it and how many of them are written.
    chunks: Vec<(wgpu::Buffer, Vec<u8>, usize)>,
}

/// An arena chunk's size (one bigger than this is made for a bigger allocation).
const CHUNK: u64 = 1 << 20;

/// What a group binds: a block's buffer and size (its offset is dynamic), a buffer whole, a
/// texture, a sampler.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Bound {
    Block(wgpu::Buffer, u64),
    Buffer(wgpu::Buffer),
    View(wgpu::TextureView),
    Sampler(wgpu::Sampler),
}

/// A group by its layout and what it binds, in its bindings' order.
type GroupKey = (wgpu::BindGroupLayout, Vec<Bound>);

/// Frames a group not used is kept.
const GROUP_FRAMES: u64 = 120;

impl Arena {
    fn new(usage: wgpu::BufferUsages, align: u64) -> Arena {
        Arena { usage: usage | wgpu::BufferUsages::COPY_DST, align: align.max(wgpu::COPY_BUFFER_ALIGNMENT), chunks: Vec::new() }
    }

    /// `len` bytes of this frame's arena, clear before `fill` has them: the buffer and where in
    /// it they are.
    fn alloc(&mut self, device: &wgpu::Device, len: u64, fill: impl FnOnce(&mut [u8])) -> (wgpu::Buffer, std::ops::Range<u64>) {
        let next = |data: &Vec<u8>| (data.len() as u64).next_multiple_of(self.align);
        let k = match self.chunks.iter().position(|(buffer, data, _)| next(data) + len <= buffer.size()) {
            Some(k) => k,
            None => {
                let size = len.max(CHUNK).next_multiple_of(CHUNK);
                self.chunks.push((device.create_buffer(&wgpu::BufferDescriptor { label: Some("spritecard arena"), size, usage: self.usage, mapped_at_creation: false }), Vec::new(), 0));
                self.chunks.len() - 1
            }
        };
        let (buffer, data, _) = &mut self.chunks[k];
        let at = next(data);
        data.resize((at + len) as usize, 0);
        fill(&mut data[at as usize..]);
        (buffer.clone(), at..at + len)
    }

    /// The frame's bytes onto the GPU (written before the frame's commands run).
    fn upload(&mut self, queue: &wgpu::Queue) {
        for (buffer, data, written) in &mut self.chunks {
            if data.len() > *written {
                data.resize((data.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT) as usize, 0);
                queue.write_buffer(buffer, *written as u64, &data[*written..]);
                *written = data.len();
            }
        }
    }

    /// A new frame: the chunks free again (the last frame's commands, submitted, read theirs
    /// before this frame's writes land).
    fn recycle(&mut self) {
        for (_, data, written) in &mut self.chunks {
            data.clear();
            *written = 0;
        }
    }
}

pub struct Cards {
    library: Arc<Mutex<Library>>,
    shader: Option<Option<Arc<Shader>>>,
    /// The pipelines by features and mode (`None`: it cannot be built).
    ready: HashMap<Key, Option<Ready>>,
    /// Set: a pipeline first needed is built by a thread of its own, and its batches are left
    /// out until it is ready.
    building: Option<Building>,
    samplers: Samplers,
    corners: wgpu::Buffer,
    white: wgpu::TextureView,
    cube: wgpu::TextureView,
    /// The sampler comparing depth (the lights' shadows), as the receivers' (`shadows.rs`).
    compare: wgpu::Sampler,
    output: Output,
    /// The frame's constant blocks and instances.
    uniforms: Arena,
    instances: Arena,
    /// The groups made, kept while used (the frame each was last), the frame's count: a group
    /// of the same layout, blocks' buffers, textures and samplers serves frame after frame.
    groups: HashMap<GroupKey, (wgpu::BindGroup, u64)>,
    frame: u64,
}

/// `RenderBlendMode_t` (from 0) as wgpu's.
fn factor(v: i64) -> wgpu::BlendFactor {
    use wgpu::BlendFactor as F;
    match v {
        0 => F::Zero,
        2 => F::Src,
        3 => F::OneMinusSrc,
        4 => F::SrcAlpha,
        5 => F::OneMinusSrcAlpha,
        6 => F::DstAlpha,
        7 => F::OneMinusDstAlpha,
        8 => F::Dst,
        9 => F::OneMinusDst,
        10 => F::SrcAlphaSaturated,
        11 => F::Constant,
        12 => F::OneMinusConstant,
        _ => F::One,
    }
}

/// `RenderBlendOp_t` as wgpu's.
fn operation(v: i64) -> wgpu::BlendOperation {
    use wgpu::BlendOperation as O;
    match v {
        1 => O::Subtract,
        2 => O::ReverseSubtract,
        3 => O::Min,
        4 => O::Max,
        _ => O::Add,
    }
}

/// A 1×1 texture of `layers` faces holding `texel`.
fn solid(device: &wgpu::Device, queue: &wgpu::Queue, layers: u32, dimension: wgpu::TextureViewDimension) -> wgpu::TextureView {
    let size = wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: layers };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("spritecard default"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(texture.as_image_copy(), &vec![255u8; 4 * layers as usize], wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) }, size);
    texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(dimension), ..Default::default() })
}

impl Cards {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, output: Output) -> Cards {
        Cards {
            library: Arc::new(Mutex::new(Library::new())),
            shader: None,
            ready: HashMap::new(),
            building: None,
            samplers: Samplers::default(),
            corners: device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("spritecard corners"), contents: bytemuck::cast_slice(&CORNERS), usage: wgpu::BufferUsages::VERTEX }),
            white: solid(device, queue, 1, wgpu::TextureViewDimension::D2),
            cube: solid(device, queue, 6, wgpu::TextureViewDimension::Cube),
            compare: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("spritecard shadow compare"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                compare: Some(wgpu::CompareFunction::LessEqual),
                ..Default::default()
            }),
            output,
            uniforms: Arena::new(wgpu::BufferUsages::UNIFORM, u64::from(device.limits().min_uniform_buffer_offset_alignment)),
            instances: Arena::new(wgpu::BufferUsages::VERTEX, wgpu::VERTEX_ALIGNMENT),
            groups: HashMap::new(),
            frame: 0,
        }
    }

    /// A new frame's batches to prepare: the last frame's bytes are let go, and the groups
    /// unused for a while. Once a frame (its first prepare after the last frame's commands are
    /// submitted), whatever number of draws it makes.
    pub fn begin_frame(&mut self) {
        self.uniforms.recycle();
        self.instances.recycle();
        self.frame += 1;
        let frame = self.frame;
        self.groups.retain(|_, (_, used)| frame - *used <= GROUP_FRAMES);
    }

    /// The prepared batches' bytes onto the GPU: after a draw's prepares, before the frame's
    /// commands are submitted.
    pub fn upload(&mut self, queue: &wgpu::Queue) {
        self.uniforms.upload(queue);
        self.instances.upload(queue);
    }

    /// From now on a pipeline is built off the frame that first needs it (a tenth of a second
    /// of compiling), and what it draws shows from the frame it is ready in: for what is drawn
    /// frame after frame. Without this a pipeline is built where it is first needed (one
    /// drawing, or what is drawn ahead to warm it).
    pub fn build_off_frame(&mut self) {
        if self.building.is_none() {
            let (done, ready) = channel();
            // The shader is read now, ahead of the first batch.
            let (read, shader) = channel();
            let library = Arc::clone(&self.library);
            let spawned = std::thread::Builder::new().name("cs2 spritecard".to_owned()).spawn(move || drop(read.send(locked(&library).shader(SHADER))));
            let shader = spawned.map_err(|e| log::warn!("CS2 shader {SHADER}: no thread to read on ({e})")).ok().map(|_| shader);
            self.building = Some(Building { done, ready, pending: HashSet::new(), shader });
        }
    }

    /// The shader; `None` while it is being read off the frame, or when it cannot be.
    fn shader(&mut self) -> Option<Arc<Shader>> {
        if self.shader.is_none() {
            let reading = self.building.as_mut().and_then(|b| b.shader.take());
            match reading.as_ref().map(Receiver::try_recv) {
                Some(Ok(shader)) => self.shader = Some(shader),
                Some(Err(TryRecvError::Empty)) => {
                    if let Some(b) = self.building.as_mut() {
                        b.shader = reading;
                    }
                    return None;
                }
                // (The reading thread is gone without it: read here.)
                Some(Err(TryRecvError::Disconnected)) | None => self.shader = Some(locked(&self.library).shader(SHADER)),
            }
        }
        self.shader.clone().flatten()
    }

    /// MBOIT for the frame the cards draw into (its format, depth and samples), built from the
    /// cards' shaders; `None` (logged) without a depth to test against or `mboitfinal`.
    pub fn mboit(&mut self, device: &wgpu::Device) -> Option<mboit::Mboit> {
        let output = cs2_render::Targets { color: self.output.format, depth: self.output.depth?, samples: self.output.samples };
        mboit::Mboit::new(device, &mut locked(&self.library), output).map_err(|e| log::warn!("CS2 MBOIT: {e}")).ok()
    }

    /// The pipeline for `features` and its programs' values, in `mode`: Panorama's combos, or the
    /// world's (`D_PANORAMA_PARTICLE` 0): drawn into the frame, its bloom, or MBOIT's passes into
    /// its targets (one sample, the frame's depth tested; every target added, the combos'
    /// `blendStateDesc`).
    fn build(device: &wgpu::Device, library: &Library, output: Output, shader: Arc<Shader>, (features, mode): Key) -> Result<Built, String> {
        let trail = features.trail;
        let features: Vec<i64> = shader.features.combos.iter().map(|c| features.value(&c.name)).collect();
        let dynamic: &[(&str, i64)] = match mode {
            Mode::Panorama | Mode::Glow => &[("D_PANORAMA_PARTICLE", 1)],
            Mode::World => &[],
            Mode::Moments => &[("D_MBOIT_PASS1", 1)],
            Mode::Light => &[("D_MBOIT_PASS2", 1)],
        };
        let (vs, ps) = (shader.vs.combo(&features).ok_or("no vertex combo")?, shader.ps.combo(&features).ok_or("no pixel combo")?);
        // The vertex program has no MBOIT combos of its own.
        let vs_dynamic: &[(&str, i64)] = if matches!(mode, Mode::Panorama | Mode::Glow) { dynamic } else { &[] };
        let combos = Combos {
            vs: (vs, shader.vs.dynamic_combo(vs, vs_dynamic).ok_or("no vertex combo for the mode")?),
            ps: (ps, shader.ps.dynamic_combo(ps, dynamic).ok_or("no pixel combo for the mode")?),
        };
        let values = [shader.vs.values(&[], &features), shader.ps.values(&[], &features)];
        // The blend the pixel shader's render states give.
        let layout = shader.ps.layout(combos.ps.0, combos.ps.1);
        let state = |name: &str| layout.resources.iter().find(|r| shader.ps.variables.get(r.variable).is_some_and(|v| v.name == name)).and_then(|r| values[1].get(r.variable)).map(|v| v[0] as i64);
        let blend = (state("BlendEnable").unwrap_or(0) != 0).then(|| wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: factor(state("SrcBlend").unwrap_or(1)), dst_factor: factor(state("DstBlend").unwrap_or(0)), operation: operation(state("BlendOp").unwrap_or(0)) },
            alpha: wgpu::BlendComponent {
                src_factor: factor(state("SrcBlendAlpha").unwrap_or(1)),
                dst_factor: factor(state("DstBlendAlpha").unwrap_or(0)),
                operation: operation(state("BlendOpAlpha").unwrap_or(0)),
            },
        });
        // The instances as `particles.dll` writes them, the corners as stream 0.
        let vertex = |_: &[cs2_assets::spirv::Input]| {
            let at = |&(location, format, offset): &(u32, V, usize)| wgpu::VertexAttribute { shader_location: location, format, offset: offset as u64 };
            let (stride, inputs): (usize, &[(u32, V, usize)]) = if trail { (t::STRIDE, &TRAIL_INPUTS) } else { (s::STRIDE, &SPRITE_INPUTS) };
            vec![(8, wgpu::VertexStepMode::Vertex, vec![at(&(0, V::Float32x2, 0))]), (stride as u64, wgpu::VertexStepMode::Instance, inputs.iter().map(at).collect())]
        };
        // The channels written (`ColorWriteEnable0`: R 1, G 2, B 4, A 8, as wgpu's).
        let write = wgpu::ColorWrites::from_bits_truncate(state("ColorWriteEnable0").unwrap_or(15) as u32);
        let tested = |format| wgpu::DepthStencilState {
            format,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let add = |format| wgpu::ColorTargetState { format, blend: Some(mboit::ADD), write_mask: wgpu::ColorWrites::ALL };
        let output = if mode == Mode::Glow {
            let glow = cs2_render::post::glow_targets(device);
            Output { format: glow.color, depth: Some(glow.depth), samples: glow.samples }
        } else {
            output
        };
        let target = match mode {
            Mode::Panorama | Mode::Glow | Mode::World => Target {
                format: Some(output.format),
                blend,
                write,
                extra: Vec::new(),
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                cull: None,
                depth: output.depth.map(tested),
                samples: output.samples,
                unfilterable: &[],
            },
            Mode::Moments => Target {
                format: Some(mboit::ZEROTH),
                blend: Some(mboit::ADD),
                write: wgpu::ColorWrites::ALL,
                extra: vec![add(mboit::MOMENTS), add(mboit::EXTRA)],
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                cull: None,
                depth: Some(tested(mboit::DEPTH)),
                samples: 1,
                unfilterable: &[],
            },
            Mode::Light => Target { format: Some(mboit::OUTPUT), blend: Some(mboit::ADD), write: wgpu::ColorWrites::ALL, extra: Vec::new(), topology: wgpu::PrimitiveTopology::TriangleStrip, cull: None, depth: Some(tested(mboit::DEPTH)), samples: 1, unfilterable: &[] },
        };
        // (A panel's have no depth, and nothing to tone.)
        let toned = matches!(mode, Mode::Panorama | Mode::Glow) && output.depth.is_some();
        let pipe = Pipe::build_dynamic(device, library, SHADER, &shader, combos, vertex, &target, toned)?;
        Ok(Built { shader, pipe, values })
    }

    /// Sees to `key`'s pipeline: takes those built off the frame since, and builds it the first
    /// time it is asked for, on a thread of its own when they are ([`Cards::build_off_frame`]: it
    /// is not here meanwhile).
    fn see_to(&mut self, device: &wgpu::Device, key: Key) {
        let done: Vec<(Key, Option<Built>)> = self.building.as_ref().map(|b| b.ready.try_iter().collect()).unwrap_or_default();
        for (key, built) in done {
            if let Some(b) = self.building.as_mut() {
                b.pending.remove(&key);
            }
            self.keep(device, key, built);
        }
        if self.ready.contains_key(&key) || self.building.as_ref().is_some_and(|b| b.pending.contains(&key)) {
            return;
        }
        let Some(shader) = self.shader() else { return };
        let (device_here, library, output) = (device.clone(), Arc::clone(&self.library), self.output);
        let build = move || Self::build(&device_here, &locked(&library), output, shader, key).map_err(|e| log::warn!("CS2 shader {SHADER} {key:?}: {e}")).ok();
        let built = match self.building.as_mut() {
            Some(b) => {
                let (done, here) = (b.done.clone(), build.clone());
                // (The cards may be gone by then: nothing to tell.)
                match std::thread::Builder::new().name("cs2 spritecard".to_owned()).spawn(move || drop(done.send((key, build())))) {
                    Ok(_) => {
                        b.pending.insert(key);
                        return;
                    }
                    Err(e) => {
                        log::warn!("CS2 shader {SHADER}: no thread to build on ({e}); built in the frame");
                        here()
                    }
                }
            }
            None => build(),
        };
        self.keep(device, key, built);
    }

    /// `built` is `key`'s from now on, once what its bindings are given is found.
    fn keep(&mut self, device: &wgpu::Device, key: Key, built: Option<Built>) {
        let ready = built.and_then(|b| self.ready(device, &b));
        self.ready.insert(key, ready);
    }

    /// What `built`'s bindings are given, by the names its programs have for them. `None` when it
    /// reads a storage buffer there is none for.
    fn ready(&mut self, device: &wgpu::Device, built: &Built) -> Option<Ready> {
        let Built { shader, pipe, values } = built;
        let stages = [(&pipe.vs, &shader.vs, &values[0]), (&pipe.ps, &shader.ps, &values[1])];
        let mut groups = Vec::new();
        for (set, layout) in (0..).zip(&pipe.groups) {
            let mut sources: BTreeMap<u32, Source> = BTreeMap::new();
            for (stage, program, values) in stages {
                for b in stage.reflection.bindings.iter().filter(|b| b.set == set) {
                    if sources.contains_key(&b.binding) {
                        continue;
                    }
                    let at = |base: u32| stage.layout.resources.iter().filter(move |r| r.set == set && r.slot + base == b.binding).filter_map(|r| Some((r.variable, program.variables.get(r.variable)?)));
                    let source = match &b.kind {
                        BindingKind::Uniform { size, members } => {
                            // A constant block's name: its slot's low byte is its binding.
                            let here = stage.layout.resources.iter().filter(|r| r.set == set && r.slot & 0xff == b.binding).filter_map(|r| program.variables.get(r.variable));
                            let block = match here.map(|v| v.name.as_str()).find(|n| n.ends_with("_t")) {
                                Some("PerViewConstantBuffer_t") => Block::View,
                                Some("SpritecardVertexControls_t") => Block::Vertex,
                                Some("SpriteCardPixelControls_t") => Block::Pixel,
                                Some("PerViewConstantBufferCsgo_t") => Block::Csgo,
                                Some("PerViewLightingConstantBufferGpu_t") => Block::Lighting,
                                None if b.binding == TONE_BINDING => Block::Tone,
                                _ => Block::Zeros,
                            };
                            Source::Block { block, size: *size, members: members.clone() }
                        }
                        BindingKind::Storage => match at(TEXTURE_BINDING).map(|(_, v)| v.name.as_str()).next() {
                            Some("g_CullBits") => Source::Buffer(|s| &s.cull_bits),
                            Some("g_BarnLights") => Source::Buffer(|s| &s.barn_lights),
                            _ => return None,
                        },
                        BindingKind::Texture { dim, depth, .. } => {
                            let var = at(TEXTURE_BINDING).map(|(_, v)| v).find(|v| !SAMPLER_STATES.contains(&v.name.as_str()));
                            let name = var.map(|v| v.name.clone()).unwrap_or_default();
                            let without = match (dim, depth) {
                                // No default for a depth or 3D texture: the scene gives those.
                                (_, true) | (2, _) => None,
                                (3, _) => Some(self.cube.clone()),
                                _ => Some(self.white.clone()),
                            };
                            Source::Texture { srgb: var.is_some_and(|v| v.srgb_read), scene: of_scene(&name), moments: of_moments(&name), without, name }
                        }
                        BindingKind::Sampler { comparison: true, .. } => Source::Sampler(self.compare.clone()),
                        BindingKind::Sampler { .. } => {
                            let state = |name: &str, default: u32| at(SAMPLER_BINDING).find(|(_, v)| v.name == name).and_then(|(i, _)| values.get(i)).map_or(default, |v| v[0] as u32);
                            Source::Sampler(self.samplers.get(device, (state("AddressU", 0), state("AddressV", 0), state("Filter", 0x15))))
                        }
                        BindingKind::StorageTexture { .. } => continue,
                    };
                    sources.insert(b.binding, source);
                }
            }
            groups.push((layout.clone(), sources.into_iter().collect()));
        }
        Some(Ready { pipeline: pipe.pipeline.clone(), groups })
    }

    /// `batch` ready to draw in `mode`: into a target of `size` whose origin is canvas pixel
    /// `origin` (`area`), else into the game's frame as the pass is (or MBOIT's targets);
    /// `view` gives a texture's view, as sRGB or not. The world's modes read `inputs` (the
    /// scene's lights and fog; MBOIT's moments in its light pass). `None` when it cannot be
    /// drawn (logged once a feature set).
    pub fn prepare(&mut self, device: &wgpu::Device, view: &dyn Fn(TexId, bool) -> Option<wgpu::TextureView>, batch: &Particles, area: Option<([f32; 2], (u32, u32))>, mode: Mode, inputs: Inputs) -> Option<Prepared> {
        let Inputs { scene, moments, csgo, tone } = inputs;
        let [power, share] = tone.unwrap_or([1.0; 2]);
        let tone = [power, share, 0.0, 0.0];
        if batch.count == 0 || batch.instances.is_empty() {
            return None;
        }
        let key = (batch.features, mode);
        self.see_to(device, key);
        let ready = self.ready.get(&key)?.as_ref()?;
        let mut groups = Vec::with_capacity(ready.groups.len());
        for (layout, sources) in &ready.groups {
            let mut offsets = Vec::new();
            let mut bound = Vec::with_capacity(sources.len());
            for (_, source) in sources {
                bound.push(match source {
                    // Its bytes are a part of the frame's arena, bound at a dynamic offset.
                    Source::Block { block, size, members } => {
                        let bytes: &[u8] = match (block, scene) {
                            (Block::View, _) => &batch.view,
                            (Block::Vertex, _) => &batch.vertex,
                            (Block::Pixel, _) => &batch.pixel,
                            (Block::Csgo, Some(s)) => csgo.unwrap_or(&s.csgo),
                            (Block::Lighting, Some(s)) => &s.lighting,
                            (Block::Tone, _) => bytemuck::bytes_of(&tone),
                            _ => &[],
                        };
                        let (buffer, at) = self.uniforms.alloc(device, u64::from(*size), |out| align_block(out, members, bytes));
                        offsets.push(at.start as u32);
                        Bound::Block(buffer, u64::from(*size))
                    }
                    Source::Buffer(of) => Bound::Buffer(of(scene?).clone()),
                    Source::Texture { name, srgb, scene: seen, moments: left, without } => {
                        let given = seen.zip(scene).map(|(of, s)| of(s)).or_else(|| left.zip(moments).map(|(of, m)| of(m)));
                        let own = || batch.textures.iter().find(|(n, _)| n == name).and_then(|(_, id)| view(*id, *srgb));
                        Bound::View(given.cloned().or_else(own).or_else(|| without.clone())?)
                    }
                    Source::Sampler(sampler) => Bound::Sampler(sampler.clone()),
                });
            }
            let frame = self.frame;
            let group = match self.groups.entry((layout.clone(), bound)) {
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    e.get_mut().1 = frame;
                    e.get().0.clone()
                }
                std::collections::hash_map::Entry::Vacant(e) => {
                    let entries: Vec<wgpu::BindGroupEntry> = sources
                        .iter()
                        .zip(&e.key().1)
                        .map(|((binding, _), b)| wgpu::BindGroupEntry {
                            binding: *binding,
                            resource: match b {
                                Bound::Block(buffer, size) => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer, offset: 0, size: wgpu::BufferSize::new(*size) }),
                                Bound::Buffer(buffer) => buffer.as_entire_binding(),
                                Bound::View(view) => wgpu::BindingResource::TextureView(view),
                                Bound::Sampler(sampler) => wgpu::BindingResource::Sampler(sampler),
                            },
                        })
                        .collect();
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(SHADER), layout, entries: &entries });
                    e.insert((group.clone(), frame));
                    group
                }
            };
            groups.push((group, offsets));
        }
        let instances = self.instances.alloc(device, batch.instances.len() as u64, |out| out.copy_from_slice(&batch.instances));
        let (pipeline, corners) = (ready.pipeline.clone(), self.corners.clone());
        let Some((origin, size)) = area else { return Some(Prepared { pipeline, corners, groups, instances, count: batch.count, area: None }) };
        let [x, y, w, h] = batch.viewport;
        let clip = |v: f32, origin: f32, limit: u32| (v - origin).round().clamp(0.0, limit as f32) as u32;
        let scissor = [clip(batch.scissor[0], origin[0], size.0), clip(batch.scissor[1], origin[1], size.1), clip(batch.scissor[2], origin[0], size.0), clip(batch.scissor[3], origin[1], size.1)];
        if scissor[2] <= scissor[0] || scissor[3] <= scissor[1] || w <= 0.0 || h <= 0.0 {
            return None;
        }
        Some(Prepared { pipeline, corners, groups, instances, count: batch.count, area: Some(([x - origin[0], y - origin[1], w, h], scissor)) })
    }
}
