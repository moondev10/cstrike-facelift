//! Particle batches ([`Particles`]) drawn by CS2's own `spritecard` shaders: a pipeline built
//! once per feature set (`cs2_render::vfx`, the `D_PANORAMA_PARTICLE` dynamic combos), blended as the
//! pixel shader's render states say, the constant blocks moved to the modules' layout, the
//! textures bound by the shader's names (read as sRGB where its variable says), the samplers
//! as its states say.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cs2_assets::spirv::BindingKind;
use cs2_assets::vfxeval::Value;
use cs2_render::mboit;
use cs2_render::particle_scene::ParticleScene;
use cs2_render::vfx::{Combos, Library, Pipe, Samplers, Shader, Target, aligned_block};
use wgpu::util::DeviceExt;

/// What the world's modes read besides a batch: the scene (its lights, fog), MBOIT's moments
/// (its light pass), and the scene's `PerViewConstantBufferCsgo_t` at the mixed resolution
/// (its passes there).
#[derive(Clone, Copy, Default)]
pub struct Inputs<'a> {
    pub scene: Option<&'a ParticleScene>,
    pub moments: Option<&'a mboit::Targets>,
    pub csgo: Option<&'a [u8]>,
}

use crate::textures::TexId;

/// A particle renderer drawn by CS2's own `spritecard` shaders (their Panorama combos): the
/// shader's features by name, its constant blocks as CS2 lays them (the view, the vertex and
/// pixel controls), its textures by the shader's names, its instances
/// (`spritecardparticlesnormal`), into canvas pixels `viewport` (`x y w h`), cut to `scissor`
/// (`x0 y0 x1 y1`).
#[derive(Debug, Clone, PartialEq)]
pub struct Particles {
    pub features: Vec<(&'static str, i64)>,
    pub view: Vec<u8>,
    pub vertex: Vec<u8>,
    pub pixel: Vec<u8>,
    pub textures: Vec<(&'static str, TexId)>,
    pub instances: Vec<u8>,
    pub count: u32,
    /// A trail's instances (`spritecardparticlestrailwithnormal`), else sprites'.
    pub trail: bool,
    pub viewport: [f32; 4],
    pub scissor: [f32; 4],
}


/// How a batch is drawn: by Panorama's combos (a panel's, or the game's frame without a scene);
/// by the world's (`D_PANORAMA_PARTICLE` 0) into the frame; or into MBOIT's targets, its moments
/// (`D_MBOIT_PASS1`) or its light (`D_MBOIT_PASS2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    Panorama,
    World,
    Moments,
    Light,
}

const SHADER: &str = "spritecard";
/// Where a set's textures and samplers bind: past these, by their slot.
const TEXTURE_BINDING: u32 = 30;
const SAMPLER_BINDING: u32 = 14;
/// A sampler's state variables (not textures).
const SAMPLER_STATES: [&str; 8] = ["AddressU", "AddressV", "AddressW", "Filter", "AllowGlobalMipBiasOverride", "MaxAniso", "BorderColor", "ComparisonFunc"];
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

/// A built pipeline and what its programs' expressions give for its features.
struct Built {
    pipe: Pipe,
    values: [Vec<Value>; 2],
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

/// What the cards draw into: the target's format, the pass's depth format (tested, not
/// written) when it has one, its samples, and whether it holds display values (gamma-encoded:
/// the game's frame) rather than Panorama's linear light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Output {
    pub format: wgpu::TextureFormat,
    pub depth: Option<wgpu::TextureFormat>,
    pub samples: u32,
    pub encode: bool,
}

/// A pipeline's key: its features (by the features file's order) and its mode.
type Key = (Vec<i64>, Mode);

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
/// texture, a sampler, by binding.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Bound {
    Block(wgpu::Buffer, u64),
    Buffer(wgpu::Buffer),
    View(wgpu::TextureView),
    Sampler(wgpu::Sampler),
}

/// A group by its layout and what it binds.
type GroupKey = (wgpu::BindGroupLayout, Vec<(u32, Bound)>);

/// Frames a group not used is kept.
const GROUP_FRAMES: u64 = 120;

impl Arena {
    fn new(usage: wgpu::BufferUsages, align: u64) -> Arena {
        Arena { usage: usage | wgpu::BufferUsages::COPY_DST, align: align.max(wgpu::COPY_BUFFER_ALIGNMENT), chunks: Vec::new() }
    }

    /// `bytes` placed in this frame's arena: the buffer and where in it.
    fn alloc(&mut self, device: &wgpu::Device, bytes: &[u8]) -> (wgpu::Buffer, std::ops::Range<u64>) {
        let len = bytes.len() as u64;
        let fits = |data: &Vec<u8>, buffer: &wgpu::Buffer| (data.len() as u64).next_multiple_of(self.align) + len <= buffer.size();
        let k = match self.chunks.iter().position(|(buffer, data, _)| fits(data, buffer)) {
            Some(k) => k,
            None => {
                let size = len.max(CHUNK).next_multiple_of(CHUNK);
                self.chunks.push((device.create_buffer(&wgpu::BufferDescriptor { label: Some("spritecard arena"), size, usage: self.usage, mapped_at_creation: false }), Vec::new(), 0));
                self.chunks.len() - 1
            }
        };
        let (buffer, data, _) = &mut self.chunks[k];
        let at = (data.len() as u64).next_multiple_of(self.align);
        data.resize(at as usize, 0);
        data.extend_from_slice(bytes);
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
    /// Built pipelines by features and mode (`None`: it cannot be built).
    built: HashMap<Key, Option<Built>>,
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
            built: HashMap::new(),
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
        let depth = self.output.depth?;
        mboit::Mboit::new(device, &mut locked(&self.library), self.output.format, depth, self.output.samples).map_err(|e| log::warn!("CS2 MBOIT: {e}")).ok()
    }

    /// The pipeline for `features` (by the features file's order) and its programs' values, in
    /// `mode`: Panorama's combos, or the world's (`D_PANORAMA_PARTICLE` 0, their light linear,
    /// never encoded): drawn into the frame, or MBOIT's passes into its targets (one sample, the
    /// frame's depth tested; every target added, the combos' `blendStateDesc`).
    fn build(device: &wgpu::Device, library: &Library, output: Output, shader: &Shader, features: &[i64], trail: bool, mode: Mode) -> Result<Built, String> {
        let dynamic: &[(&str, i64)] = match mode {
            Mode::Panorama => &[("D_PANORAMA_PARTICLE", 1)],
            Mode::World => &[],
            Mode::Moments => &[("D_MBOIT_PASS1", 1)],
            Mode::Light => &[("D_MBOIT_PASS2", 1)],
        };
        let (vs, ps) = (shader.vs.combo(features).ok_or("no vertex combo")?, shader.ps.combo(features).ok_or("no pixel combo")?);
        // The vertex program has no MBOIT combos of its own.
        let vs_dynamic: &[(&str, i64)] = if mode == Mode::Panorama { dynamic } else { &[] };
        let combos = Combos {
            vs: (vs, shader.vs.dynamic_combo(vs, vs_dynamic).ok_or("no vertex combo for the mode")?),
            ps: (ps, shader.ps.dynamic_combo(ps, dynamic).ok_or("no pixel combo for the mode")?),
        };
        let values = [shader.vs.values(&[], features), shader.ps.values(&[], features)];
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
        let target = match mode {
            Mode::Panorama | Mode::World => Target {
                format: Some(output.format),
                blend,
                write,
                extra: Vec::new(),
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                cull: None,
                depth: output.depth.map(tested),
                samples: output.samples,
                encode: output.encode && mode == Mode::Panorama,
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
                encode: false,
                unfilterable: &[],
            },
            Mode::Light => Target { format: Some(mboit::OUTPUT), blend: Some(mboit::ADD), write: wgpu::ColorWrites::ALL, extra: Vec::new(), topology: wgpu::PrimitiveTopology::TriangleStrip, cull: None, depth: Some(tested(mboit::DEPTH)), samples: 1, encode: false, unfilterable: &[] },
        };
        let pipe = Pipe::build_dynamic(device, library, SHADER, shader, combos, vertex, &target)?;
        Ok(Built { pipe, values })
    }

    /// `batch` ready to draw in `mode`: into a target of `size` whose origin is canvas pixel
    /// `origin` (`area`), else into the game's frame as the pass is (or MBOIT's targets);
    /// `view` gives a texture's view, as sRGB or not. The world's modes read `inputs` (the
    /// scene's lights and fog; MBOIT's moments in its light pass). `None` when it cannot be
    /// drawn (logged once a feature set).
    pub fn prepare(&mut self, device: &wgpu::Device, view: &dyn Fn(TexId, bool) -> Option<wgpu::TextureView>, batch: &Particles, area: Option<([f32; 2], (u32, u32))>, mode: Mode, inputs: Inputs) -> Option<Prepared> {
        let Inputs { scene, moments, csgo } = inputs;
        if batch.count == 0 || batch.instances.is_empty() {
            return None;
        }
        let shader = self.shader()?;
        let features: Vec<i64> = shader.features.combos.iter().map(|c| batch.features.iter().find(|(n, _)| *n == c.name).map_or(0, |(_, v)| *v)).collect();
        let key = (features, mode);
        if let Some(b) = self.building.as_mut() {
            for (key, built) in b.ready.try_iter() {
                b.pending.remove(&key);
                self.built.insert(key, built);
            }
        }
        if !self.built.contains_key(&key) {
            let (output, trail) = (self.output, batch.trail);
            let build = {
                let (device, library, shader, key, names) = (device.clone(), Arc::clone(&self.library), Arc::clone(&shader), key.clone(), batch.features.clone());
                move || Self::build(&device, &locked(&library), output, &shader, &key.0, trail, mode).map_err(|e| log::warn!("CS2 shader {SHADER} {names:?} {mode:?}: {e}")).ok()
            };
            match self.building.as_mut() {
                // Being built: the batch is left out meanwhile.
                Some(b) if b.pending.contains(&key) => return None,
                Some(b) => {
                    let (done, sent, here) = (b.done.clone(), key.clone(), build.clone());
                    // (The cards may be gone by then: nothing to tell.)
                    let spawned = std::thread::Builder::new().name("cs2 spritecard".to_owned()).spawn(move || drop(done.send((sent, build()))));
                    match spawned {
                        Ok(_) => {
                            b.pending.insert(key);
                            return None;
                        }
                        Err(e) => {
                            log::warn!("CS2 shader {SHADER}: no thread to build on ({e}); built in the frame");
                            self.built.insert(key.clone(), here());
                        }
                    }
                }
                None => {
                    self.built.insert(key.clone(), build());
                }
            }
        }
        let built = self.built.get(&key)?.as_ref()?;
        let stages = [(&built.pipe.vs, &shader.vs, &built.values[0]), (&built.pipe.ps, &shader.ps, &built.values[1])];
        let mut groups = Vec::new();
        for (set, layout) in built.pipe.groups.iter().enumerate() {
            let set = set as u32;
            // A block's bytes are a range of the frame's arena (bound at a dynamic offset); a
            // scene's storage buffer whole.
            let mut buffers: Vec<(u32, wgpu::Buffer, Option<std::ops::Range<u64>>)> = Vec::new();
            let mut views: Vec<(u32, wgpu::TextureView)> = Vec::new();
            let mut samplers: Vec<(u32, wgpu::Sampler)> = Vec::new();
            for &(stage, program, values) in &stages {
                for b in stage.reflection.bindings.iter().filter(|b| b.set == set) {
                    let at = |base: u32| stage.layout.resources.iter().filter(move |r| r.set == set && r.slot + base == b.binding).filter_map(|r| Some((r.variable, program.variables.get(r.variable)?)));
                    // A constant block's name: its slot's low byte is its binding.
                    let block = || stage.layout.resources.iter().filter(|r| r.set == set && r.slot & 0xff == b.binding).filter_map(|r| program.variables.get(r.variable)).map(|v| v.name.as_str()).find(|n| n.ends_with("_t"));
                    match &b.kind {
                        BindingKind::Uniform { size, members } if !buffers.iter().any(|(n, ..)| *n == b.binding) => {
                            let source: &[u8] = match (block(), scene) {
                                (Some("PerViewConstantBuffer_t"), _) => &batch.view,
                                (Some("SpritecardVertexControls_t"), _) => &batch.vertex,
                                (Some("SpriteCardPixelControls_t"), _) => &batch.pixel,
                                (Some("PerViewConstantBufferCsgo_t"), Some(s)) => csgo.unwrap_or(&s.csgo),
                                (Some("PerViewLightingConstantBufferGpu_t"), Some(s)) => &s.lighting,
                                _ => &[],
                            };
                            let bytes = aligned_block(*size, members, source);
                            let (buffer, range) = self.uniforms.alloc(device, &bytes);
                            buffers.push((b.binding, buffer, Some(range)));
                        }
                        BindingKind::Storage if !buffers.iter().any(|(n, ..)| *n == b.binding) => {
                            let name = at(TEXTURE_BINDING).map(|(_, v)| v.name.as_str()).next();
                            let buffer = match (name, scene) {
                                (Some("g_CullBits"), Some(s)) => s.cull_bits.clone(),
                                (Some("g_BarnLights"), Some(s)) => s.barn_lights.clone(),
                                _ => return None,
                            };
                            buffers.push((b.binding, buffer, None));
                        }
                        BindingKind::Texture { dim, depth, .. } if !views.iter().any(|(n, _)| *n == b.binding) => {
                            let var = at(TEXTURE_BINDING).map(|(_, v)| v).find(|v| !SAMPLER_STATES.contains(&v.name.as_str()));
                            let from_scene = var.zip(scene).and_then(|(v, s)| match v.name.as_str() {
                                "g_tShadowDepthBufferDepth" => Some(s.shadow_depth.clone()),
                                "g_tLightCookieTexture" => Some(s.cookies.clone()),
                                "g_tFogCubeTexture" => Some(s.fog_cube.clone()),
                                _ => None,
                            });
                            let from_moments = var.zip(moments).and_then(|(v, m)| match v.name.as_str() {
                                "g_tZeroth_Moment" => Some(m.zeroth.clone()),
                                "g_tMoments" => Some(m.moments.clone()),
                                "g_tExtra_Moment" => Some(m.extra.clone()),
                                _ => None,
                            });
                            let bound = from_scene.or(from_moments).or_else(|| var.and_then(|v| batch.textures.iter().find(|(name, _)| *name == v.name).and_then(|(_, id)| view(*id, v.srgb_read))));
                            let view = match (bound, dim, depth) {
                                (Some(v), ..) => v,
                                // No default for a depth or 3D texture: the scene gives those.
                                (None, _, true) | (None, 2, _) => return None,
                                (None, 3, _) => self.cube.clone(),
                                (None, ..) => self.white.clone(),
                            };
                            views.push((b.binding, view));
                        }
                        BindingKind::Sampler { comparison, .. } if !samplers.iter().any(|(n, _)| *n == b.binding) => {
                            if *comparison {
                                samplers.push((b.binding, self.compare.clone()));
                                continue;
                            }
                            let state = |name: &str, default: u32| at(SAMPLER_BINDING).find(|(_, v)| v.name == name).and_then(|(i, _)| values.get(i)).map_or(default, |v| v[0] as u32);
                            samplers.push((b.binding, self.samplers.get(device, (state("AddressU", 0), state("AddressV", 0), state("Filter", 0x15)))));
                        }
                        _ => {}
                    }
                }
            }
            let mut offsets: Vec<(u32, u32)> = buffers.iter().filter_map(|(binding, _, range)| Some((*binding, range.as_ref()?.start as u32))).collect();
            offsets.sort_unstable();
            let bound: Vec<(u32, Bound)> = buffers
                .iter()
                .map(|(binding, buffer, range)| (*binding, range.as_ref().map_or_else(|| Bound::Buffer(buffer.clone()), |r| Bound::Block(buffer.clone(), r.end - r.start))))
                .chain(views.iter().map(|(binding, view)| (*binding, Bound::View(view.clone()))))
                .chain(samplers.iter().map(|(binding, sampler)| (*binding, Bound::Sampler(sampler.clone()))))
                .collect();
            let frame = self.frame;
            let group = match self.groups.entry((layout.clone(), bound)) {
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    e.get_mut().1 = frame;
                    e.get().0.clone()
                }
                std::collections::hash_map::Entry::Vacant(e) => {
                    let entries: Vec<wgpu::BindGroupEntry> = e
                        .key()
                        .1
                        .iter()
                        .map(|(binding, b)| wgpu::BindGroupEntry {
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
            groups.push((group, offsets.into_iter().map(|(_, o)| o).collect()));
        }
        let instances = self.instances.alloc(device, &batch.instances);
        let (pipeline, corners) = (built.pipe.pipeline.clone(), self.corners.clone());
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
