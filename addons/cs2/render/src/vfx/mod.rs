//! CS2's own compiled shaders as wgpu pipelines: a shader's programs read from
//! `shaders_vulkan_dir.vpk` (their zstd dictionaries from the material system library), a
//! static combo's module for a dynamic combo, its uniform blocks moved to 16-byte slots
//! ([`spirv::align_uniforms`]), one bind group layout per descriptor set with both stages'
//! bindings merged; the module translated to WGSL on this PC and kept ([`cache`]). Each module
//! is checked against those the renderer has been tried with ([`tested`]): one CS2 compiled
//! otherwise (an update) is told in a window, and still drawn.

pub mod alter;
pub mod bind;
pub mod cache;
pub mod tested;
pub mod textures;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use cs2_assets::spirv::{self, BindingKind};
use cs2_assets::{Vpk, install, vcs};

/// A shader's name and programs: its features file and its stages.
pub struct Shader {
    pub name: String,
    pub features: vcs::Program,
    pub vs: vcs::Program,
    pub ps: vcs::Program,
}

/// The installed shaders, each read once for the whole game: every library is the same one
/// (a shader's description is large, the character's pixel program's tens of megabytes, and
/// a dozen parts of the game draw with the same few shaders).
pub struct Library {
    shared: &'static Shared,
}

/// What the libraries share: CS2's shader packages, the dictionaries their shaders are
/// compressed with, and the shaders read so far (`None`: one that cannot be).
struct Shared {
    package: Option<Arc<Vpk>>,
    dicts: vcs::Dictionaries,
    shaders: Mutex<HashMap<String, Option<Arc<Shader>>>>,
    computes: Mutex<HashMap<String, Option<Arc<Compute>>>>,
}

static SHARED: LazyLock<Shared> = LazyLock::new(|| {
    let package = cs2_assets::store::shaders().map_err(|e| log::warn!("CS2 shaders: {e}")).ok();
    let library = install::material_system().and_then(|p| std::fs::read(&p).map_err(|e| log::warn!("CS2 material system {}: {e}", p.display())).ok());
    if package.is_none() || library.is_none() {
        log::warn!("CS2: no shader package or material system; CS2 shaders are not drawn");
    }
    Shared { package, dicts: vcs::Dictionaries::find(library.as_deref().unwrap_or_default()), shaders: Mutex::default(), computes: Mutex::default() }
});

impl Default for Library {
    fn default() -> Self {
        Self::new()
    }
}

impl Library {
    /// CS2's shader packages and the dictionaries their shaders are compressed with (read at
    /// the first library); without them no shader loads.
    pub fn new() -> Self {
        Self { shared: &SHARED }
    }

    /// Shader `name` (`spritecard`), loaded once; `None` (logged once) without it.
    pub fn shader(&mut self, name: &str) -> Option<Arc<Shader>> {
        let held = |shaders: &Mutex<HashMap<String, Option<Arc<Shader>>>>| shaders.lock().unwrap_or_else(PoisonError::into_inner).get(name).cloned();
        if let Some(s) = held(&self.shared.shaders) {
            return s;
        }
        // (Read outside the lock: another shader is not held up by this one's reading.)
        let shader = (|| Ok::<_, cs2_assets::Error>(Shader { name: name.to_owned(), features: self.program(name, "features")?, vs: self.program(name, "vs")?, ps: self.program(name, "ps")? }))()
            .map_err(|e| log::warn!("CS2 shader {name}: {e}"))
            .ok()
            .map(Arc::new);
        self.shared.shaders.lock().unwrap_or_else(PoisonError::into_inner).entry(name.to_owned()).or_insert(shader).clone()
    }

    /// Compute shader `name` (`smoke_volume_lpv`), loaded once; `None` (logged once) without it.
    pub fn compute(&mut self, name: &str) -> Option<Arc<Compute>> {
        if let Some(s) = self.shared.computes.lock().unwrap_or_else(PoisonError::into_inner).get(name).cloned() {
            return s;
        }
        let shader = (|| Ok::<_, cs2_assets::Error>(Compute { name: name.to_owned(), features: self.program(name, "features")?, cs: self.program(name, "cs")? }))()
            .map_err(|e| log::warn!("CS2 shader {name}: {e}"))
            .ok()
            .map(Arc::new);
        self.shared.computes.lock().unwrap_or_else(PoisonError::into_inner).entry(name.to_owned()).or_insert(shader).clone()
    }

    /// Shader `name`'s `stage` program (`features`, `vs`, `ps`, `cs`): its description, its
    /// bytecode left in the package until a combo of it is built.
    fn program(&self, name: &str, stage: &str) -> cs2_assets::Result<vcs::Program> {
        let package = self.shared.package.as_ref().ok_or_else(|| cs2_assets::Error::NotFound("shaders_vulkan_dir.vpk".into()))?;
        vcs::Program::open(package, &format!("shaders/vfx/{name}_vulkan_50_{stage}.vcs"))
    }

    /// The SPIR-V words and reflection of `program`'s static combo `combo`, dynamic combo
    /// `dynamic` (its module's index), its uniform blocks aligned.
    pub fn module(&self, program: &vcs::Program, (combo, dynamic): (usize, usize)) -> Result<(Vec<u32>, Stage), String> {
        let module = program.module_index(combo, dynamic);
        let spirv = program.spirv(combo, &self.shared.dicts).map_err(|e| e.to_string())?.into_iter().nth(module).ok_or("no such dynamic combo")?;
        let compiled = source_hash(&spirv);
        let (spirv, reflection) = spirv::align_uniforms(&spirv).map_err(|e| e.to_string())?;
        let words = spirv.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        Ok((words, Stage { layout: program.layout(combo, dynamic), reflection, compiled }))
    }
}

/// FNV-1a of a module's SPIR-V as CS2 compiled it: what [`tested`] knows modules by (the
/// module as rewritten, [`spirv::align_uniforms`], is not the same bytes from one run to the next).
pub fn source_hash(spirv: &[u8]) -> u64 {
    spirv.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// Shader `shader`'s `stage` program's static combo `combo`, dynamic combo `dynamic`, whose
/// module CS2 compiled as `compiled` ([`Stage::compiled`]), about to be built: one the renderer
/// has not been tried with ([`tested::tested`]: a CS2 update changed it, or a combo never drawn
/// yet) is logged, and the first of a session told in a window the game goes on behind.
fn check(shader: &str, stage: &str, program: &vcs::Program, (combo, dynamic): (usize, usize), compiled: u64) {
    if tested::tested(shader, stage, compiled) {
        return;
    }
    let module = program.module_index(combo, dynamic);
    let what = format!("CS2 shader {shader} ({stage}, static combo {combo}, module {module}, {compiled:016x})");
    log::warn!("{what}: not tried with this game (a CS2 update changed it, or it was never drawn); drawn as CS2 compiled it");
    static TOLD: std::sync::Once = std::sync::Once::new();
    TOLD.call_once(|| {
        let text = format!("{what} is not one this game has been tried with: a CS2 update may have changed it. It is drawn as CS2 compiled it and may look wrong.\n\nOthers like it are only logged.");
        std::thread::spawn(move || rfd::MessageDialog::new().set_level(rfd::MessageLevel::Warning).set_title("Counter-Strike 1.6: CS2 shader changed").set_description(text).set_buttons(rfd::MessageButtons::Ok).show());
    });
}

/// What wgpu builds shader `shader`'s `stage` program's static combo `combo`, dynamic combo
/// `dynamic` from, once [`check`]ed: its module `words` ([`Stage`] `built`; a compute program's
/// storage images as format `storage`) translated on this PC ([`cache`]), else (naga could not
/// write it out) the SPIR-V itself.
fn source(shader: &str, stage: &str, program: &vcs::Program, combos: (usize, usize), built: &Stage, storage: u32, words: Vec<u32>) -> wgpu::ShaderSource<'static> {
    check(shader, stage, program, combos, built.compiled);
    match cache::wgsl(shader, stage, built.compiled, storage, &words) {
        Ok(wgsl) => wgpu::ShaderSource::Wgsl(wgsl.into()),
        Err(e) => {
            log::warn!("CS2 shader {shader} ({stage}, {:016x}): not translated to WGSL ({e}); built from its SPIR-V", built.compiled);
            wgpu::ShaderSource::SpirV(words.into())
        }
    }
}

/// `program`'s values as a layer sets them: `attributes` (by variable) over what their
/// expressions would derive (the layer's attributes the variables read, e.g.
/// `g_nDownsampleRatioW`), the rest the material's ([`vcs::Program::values`]).
pub fn layer_values(program: &vcs::Program, attributes: &[(String, [f32; 4])]) -> Vec<cs2_assets::vfxeval::Value> {
    let mut values = program.values(attributes, &[]);
    for (name, v) in attributes {
        if let Some(slot) = program.variables.iter().position(|var| &var.name == name).and_then(|k| values.get_mut(k)) {
            slot[..4].copy_from_slice(v);
        }
    }
    values
}

/// A stage as built: where its variables go, what it binds and reads, and [`source_hash`] of
/// its module as CS2 compiled it.
pub struct Stage {
    pub layout: vcs::Layout,
    pub reflection: spirv::Reflection,
    pub compiled: u64,
}

/// The static combo and the dynamic combo's module index of each stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Combos {
    pub vs: (usize, usize),
    pub ps: (usize, usize),
}

/// A vertex buffer: its stride, step mode and attributes.
pub type VertexBuffer = (u64, wgpu::VertexStepMode, Vec<wgpu::VertexAttribute>);

/// What a pipeline draws into: the target's format (none: the program writes depth alone), the
/// blend and the channels written, the colour targets after it (a program writing several, as
/// CS2's MBOIT moments), the primitives, the pass's depth (tested as it says) and its samples.
/// `unfilterable` names the textures (shader variables) bound to depth targets, read as numbers:
/// bound unfiltered, the samplers reading them nearest.
pub struct Target {
    pub format: Option<wgpu::TextureFormat>,
    pub blend: Option<wgpu::BlendState>,
    pub write: wgpu::ColorWrites,
    pub extra: Vec<wgpu::ColorTargetState>,
    pub topology: wgpu::PrimitiveTopology,
    /// The faces not drawn (`smoke_volume_mask`'s boxes: the front ones).
    pub cull: Option<wgpu::Face>,
    pub depth: Option<wgpu::DepthStencilState>,
    pub samples: u32,
    pub unfilterable: &'static [&'static str],
}

/// What a pixel program is altered by as it is built ([`alter`]).
enum Altered<'a> {
    No,
    /// Nothing drawn where the texture variable holds 0 in the component.
    Masked(&'a str, u32),
    /// Its colour as [`alter::tone_binding`]'s constants have it.
    Toned,
}

/// A built pipeline: its bind group layouts by descriptor set, its stages, and its samplers
/// (set, binding) that must not filter.
pub struct Pipe {
    pub pipeline: wgpu::RenderPipeline,
    pub groups: Vec<wgpu::BindGroupLayout>,
    pub vs: Stage,
    pub ps: Stage,
    pub nearest: Vec<(u32, u32)>,
}

impl Pipe {
    /// Shader `name`'s pipeline for `combos`, its vertex buffers laid out by `vertex` from the
    /// vertex stage's inputs, drawing into `target`.
    pub fn build(device: &wgpu::Device, library: &Library, name: &str, shader: &Shader, combos: Combos, vertex: impl FnOnce(&[spirv::Input]) -> Vec<VertexBuffer>, target: &Target) -> Result<Pipe, String> {
        Self::build_with(device, library, (name, shader, combos), vertex, target, false, &Altered::No)
    }

    /// The same for a program with nothing to draw where its texture variable `mask` holds 0 in
    /// the component given: it leaves those pixels before it starts ([`alter::masked`]).
    #[allow(clippy::too_many_arguments)]
    pub fn build_masked(device: &wgpu::Device, library: &Library, name: &str, shader: &Shader, combos: Combos, vertex: impl FnOnce(&[spirv::Input]) -> Vec<VertexBuffer>, target: &Target, mask: (&str, u32)) -> Result<Pipe, String> {
        Self::build_with(device, library, (name, shader, combos), vertex, target, false, &Altered::Masked(mask.0, mask.1))
    }

    /// The same with its constant blocks bound at dynamic offsets: a group of one buffer's
    /// blocks serves every draw whose blocks are in that buffer. `toned`: its colour goes through
    /// a tone of its own block ([`alter::toned`], among its stage's bindings with the rest).
    #[allow(clippy::too_many_arguments)]
    pub fn build_dynamic(device: &wgpu::Device, library: &Library, name: &str, shader: &Shader, combos: Combos, vertex: impl FnOnce(&[spirv::Input]) -> Vec<VertexBuffer>, target: &Target, toned: bool) -> Result<Pipe, String> {
        Self::build_with(device, library, (name, shader, combos), vertex, target, true, if toned { &Altered::Toned } else { &Altered::No })
    }

    fn build_with(device: &wgpu::Device, library: &Library, (name, shader, combos): (&str, &Shader, Combos), vertex: impl FnOnce(&[spirv::Input]) -> Vec<VertexBuffer>, target: &Target, dynamic: bool, altered: &Altered) -> Result<Pipe, String> {
        let (vs_words, vs) = library.module(&shader.vs, combos.vs)?;
        let (ps_words, mut ps) = library.module(&shader.ps, combos.ps)?;
        if matches!(altered, Altered::Toned) {
            ps.reflection.bindings.push(alter::tone_binding());
        }
        let (sets, nearest) = layout_entries(&[(&vs, &shader.vs, wgpu::ShaderStages::VERTEX), (&ps, &shader.ps, wgpu::ShaderStages::FRAGMENT)], target.unfilterable, dynamic)?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let groups: Vec<wgpu::BindGroupLayout> = sets.iter().map(|entries| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(name), entries })).collect();
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(name), bind_group_layouts: &groups.iter().map(Some).collect::<Vec<_>>(), immediate_size: 0 });
        let vs_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(name), source: source(&shader.name, "vs", &shader.vs, combos.vs, &vs, 0, vs_words) });
        let ps_source = source(&shader.name, "ps", &shader.ps, combos.ps, &ps, 0, ps_words);
        let ps_source = match *altered {
            Altered::Masked(texture, component) => {
                let at = ps.layout.resources.iter().find(|r| shader.ps.variables.get(r.variable).is_some_and(|v| v.name == texture)).map(|r| (r.set, r.slot + bind::TEXTURE_BINDING));
                match at.ok_or_else(|| "it reads no such texture".to_owned()).and_then(|at| alter::masked(&ps_source, at, component)) {
                    Ok(module) => wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(module)),
                    Err(e) => {
                        log::warn!("CS2 shader {name}: {texture}'s empty pixels not left out: {e}");
                        ps_source
                    }
                }
            }
            Altered::Toned => wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(alter::toned(&ps_source)?)),
            Altered::No => ps_source,
        };
        let ps_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(name), source: ps_source });
        let buffers = vertex(&vs.reflection.inputs);
        let layouts: Vec<Option<wgpu::VertexBufferLayout>> = buffers.iter().map(|(stride, step, attributes)| Some(wgpu::VertexBufferLayout { array_stride: *stride, step_mode: *step, attributes })).collect();
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(name),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &vs_module, entry_point: None, compilation_options: Default::default(), buffers: &layouts },
            fragment: Some(wgpu::FragmentState {
                module: &ps_module,
                entry_point: None,
                compilation_options: Default::default(),
                targets: &target.format.map(|format| wgpu::ColorTargetState { format, blend: target.blend, write_mask: target.write }).into_iter().chain(target.extra.iter().cloned()).map(Some).collect::<Vec<_>>(),
            }),
            primitive: wgpu::PrimitiveState { topology: target.topology, cull_mode: target.cull, ..Default::default() },
            depth_stencil: target.depth.clone(),
            multisample: wgpu::MultisampleState { count: target.samples.max(1), ..Default::default() },
            multiview_mask: None,
            cache: None,
        });
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(error_chain(&e));
        }
        log::info!("CS2 shader {name}: combos {combos:?} built");
        Ok(Pipe { pipeline, groups, vs, ps, nearest })
    }
}

/// The bind group layouts' entries, set by set, and the samplers (set, binding) that must not
/// filter.
type Layouts = (Vec<Vec<wgpu::BindGroupLayoutEntry>>, Vec<(u32, u32)>);

/// The [`Layouts`] of `stages` (each stage's bindings, merged where they meet), the samplers
/// that must not filter those reading the textures `unfilterable` names (depth targets read as
/// numbers) or multisampled ones; constant blocks at `dynamic` offsets.
fn layout_entries(stages: &[(&Stage, &vcs::Program, wgpu::ShaderStages)], unfilterable: &[&str], dynamic: bool) -> Result<Layouts, String> {
    let mut unfiltered: Vec<(u32, u32)> = Vec::new();
    for &(stage, program, _) in stages {
        for b in &stage.reflection.bindings {
            let BindingKind::Texture { multisampled, .. } = b.kind else { continue };
            let named = stage.layout.resources.iter().filter(|r| r.set == b.set && r.slot + bind::TEXTURE_BINDING == b.binding).filter_map(|r| program.variables.get(r.variable)).any(|v| unfilterable.contains(&v.name.as_str()));
            // A texture split from its comparing samples (`spirv::split_comparison_samplers`)
            // is a depth texture read as numbers.
            let split = stage.reflection.bindings.iter().any(|t| t.set == b.set && t.binding == b.binding + cs2_assets::spirv::COMPARISON_SPLIT);
            if multisampled || named || split {
                unfiltered.push((b.set, b.binding));
            }
        }
    }
    let mut sets: Vec<Vec<wgpu::BindGroupLayoutEntry>> = Vec::new();
    let mut nearest = Vec::new();
    for &(stage, _, visibility) in stages {
        for b in &stage.reflection.bindings {
            let set = b.set as usize;
            if sets.len() <= set {
                sets.resize_with(set + 1, Vec::new);
            }
            if let Some(e) = sets[set].iter_mut().find(|e| e.binding == b.binding) {
                e.visibility |= visibility;
                continue;
            }
            let dimension = |dim: u32, arrayed: bool| match (dim, arrayed) {
                (3, _) => Ok(wgpu::TextureViewDimension::Cube),
                (_, true) => Err("array textures".to_owned()),
                (2, _) => Ok(wgpu::TextureViewDimension::D3),
                _ => Ok(wgpu::TextureViewDimension::D2),
            };
            let ty = match &b.kind {
                BindingKind::Uniform { .. } => wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: dynamic, min_binding_size: None },
                BindingKind::Texture { dim, arrayed, depth, multisampled } => wgpu::BindingType::Texture {
                    sample_type: if *depth {
                        wgpu::TextureSampleType::Depth
                    } else {
                        wgpu::TextureSampleType::Float { filterable: !unfiltered.contains(&(b.set, b.binding)) }
                    },
                    view_dimension: dimension(*dim, *arrayed)?,
                    multisampled: *multisampled,
                },
                BindingKind::Sampler { comparison: true, .. } => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                BindingKind::Sampler { images, .. } if images.iter().any(|i| unfiltered.contains(i)) => {
                    nearest.push((b.set, b.binding));
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering)
                }
                BindingKind::Sampler { .. } => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                BindingKind::Storage => wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
                BindingKind::StorageTexture { dim, format, write_only } => wgpu::BindingType::StorageTexture {
                    access: if *write_only { wgpu::StorageTextureAccess::WriteOnly } else { wgpu::StorageTextureAccess::ReadWrite },
                    format: storage_format(*format).ok_or_else(|| format!("storage image format {format}"))?,
                    view_dimension: dimension(*dim, false)?,
                },
            };
            sets[set].push(wgpu::BindGroupLayoutEntry { binding: b.binding, visibility, ty, count: None });
        }
    }
    Ok((sets, nearest))
}

/// A SPIR-V `ImageFormat` as wgpu's.
fn storage_format(format: u32) -> Option<wgpu::TextureFormat> {
    Some(match format {
        1 => wgpu::TextureFormat::Rgba32Float,
        2 => wgpu::TextureFormat::Rgba16Float,
        3 => wgpu::TextureFormat::R32Float,
        4 => wgpu::TextureFormat::Rgba8Unorm,
        6 => wgpu::TextureFormat::Rg32Float,
        7 => wgpu::TextureFormat::Rg16Float,
        9 => wgpu::TextureFormat::R16Float,
        30 => wgpu::TextureFormat::Rgba32Uint,
        _ => return None,
    })
}

/// A compute shader's name and programs: its features file and its stage.
pub struct Compute {
    pub name: String,
    pub features: vcs::Program,
    pub cs: vcs::Program,
}

/// A built compute pipeline: its bind group layouts by descriptor set, its stage, and its
/// samplers that must not filter.
pub struct ComputePipe {
    pub pipeline: wgpu::ComputePipeline,
    pub groups: Vec<wgpu::BindGroupLayout>,
    pub cs: Stage,
    pub nearest: Vec<(u32, u32)>,
}

impl ComputePipe {
    /// Compute shader `name`'s pipeline for its static combo and dynamic combo `combo`;
    /// `unfilterable` as [`Target::unfilterable`]; `storage` the format (a SPIR-V
    /// `ImageFormat`) of storage images declared without one.
    pub fn build(device: &wgpu::Device, library: &Library, name: &str, shader: &Compute, combo: (usize, usize), unfilterable: &[&str], storage: u32) -> Result<ComputePipe, String> {
        let (mut words, mut cs) = library.module(&shader.cs, combo)?;
        storage_formats(&mut words, &mut cs.reflection, storage);
        let (sets, nearest) = layout_entries(&[(&cs, &shader.cs, wgpu::ShaderStages::COMPUTE)], unfilterable, false)?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let groups: Vec<wgpu::BindGroupLayout> = sets.iter().map(|entries| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(name), entries })).collect();
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(name), bind_group_layouts: &groups.iter().map(Some).collect::<Vec<_>>(), immediate_size: 0 });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(name), source: source(&shader.name, "cs", &shader.cs, combo, &cs, storage, words) });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(name), layout: Some(&layout), module: &module, entry_point: None, compilation_options: Default::default(), cache: None });
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(error_chain(&e));
        }
        log::info!("CS2 shader {name}: compute combo {combo:?} built");
        Ok(ComputePipe { pipeline, groups, cs, nearest })
    }
}

/// `words` (a compute module) and its `reflection` with the storage images declared without a
/// format (written without one) taking `storage`'s (a SPIR-V `ImageFormat`: the texture's they
/// are bound to).
pub fn storage_formats(words: &mut [u32], reflection: &mut spirv::Reflection, storage: u32) {
    let mut at = 5;
    while let Some(&w) = words.get(at) {
        let (count, op) = ((w >> 16) as usize, w & 0xffff);
        if count == 0 {
            break;
        }
        if op == 25 && count >= 9 && words[at + 7] == 2 && words[at + 8] == 0 {
            words[at + 8] = storage;
        }
        // OpCapability StorageImageReadWithoutFormat / WriteWithoutFormat: needless now (naga
        // takes neither): the module's Shader capability again.
        if op == 17 && count == 2 && matches!(words[at + 1], 55 | 56) {
            words[at + 1] = 1;
        }
        at += count;
    }
    for b in &mut reflection.bindings {
        if let BindingKind::StorageTexture { format, .. } = &mut b.kind
            && *format == 0
        {
            *format = storage;
        }
    }
}

/// Samplers by D3D address modes and filter, each made once.
#[derive(Default)]
pub struct Samplers {
    made: HashMap<(u32, u32, u32), wgpu::Sampler>,
}

impl Samplers {
    /// The sampler for address modes `u`, `v` (D3D: 0 wrap, 1 mirror, 2 clamp, 3 border) and
    /// `filter` (D3D bits: mip linear 0x01, mag linear 0x04, min linear 0x10, anisotropic
    /// 0x40).
    pub fn get(&mut self, device: &wgpu::Device, (u, v, filter): (u32, u32, u32)) -> wgpu::Sampler {
        let address = |m: u32| match m {
            1 => wgpu::AddressMode::MirrorRepeat,
            2 => wgpu::AddressMode::ClampToEdge,
            3 => wgpu::AddressMode::ClampToBorder,
            _ => wgpu::AddressMode::Repeat,
        };
        let pick = |bit: u32| if filter & bit != 0 { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest };
        self.made
            .entry((u, v, filter))
            .or_insert_with(|| {
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("cs2"),
                    address_mode_u: address(u),
                    address_mode_v: address(v),
                    mag_filter: pick(0x04),
                    min_filter: pick(0x10),
                    mipmap_filter: if filter & 0x01 != 0 { wgpu::MipmapFilterMode::Linear } else { wgpu::MipmapFilterMode::Nearest },
                    anisotropy_clamp: if filter & 0x40 != 0 && filter & 0x15 == 0x15 { 8 } else { 1 },
                    border_color: (u == 3 || v == 3).then_some(wgpu::SamplerBorderColor::TransparentBlack),
                    ..Default::default()
                })
            })
            .clone()
    }

    /// A comparison sampler (linear, clamped) for comparison function `func` (Source 2's:
    /// 0 never, 1 less, 2 equal, 3 less or equal, 4 greater, 5 not equal, 6 greater or equal,
    /// 7 always), made once; kept apart from the filtering ones by a key they never use.
    pub fn compare(&mut self, device: &wgpu::Device, func: u32) -> wgpu::Sampler {
        let compare = match func {
            0 => wgpu::CompareFunction::Never,
            1 => wgpu::CompareFunction::Less,
            2 => wgpu::CompareFunction::Equal,
            4 => wgpu::CompareFunction::Greater,
            5 => wgpu::CompareFunction::NotEqual,
            6 => wgpu::CompareFunction::GreaterEqual,
            7 => wgpu::CompareFunction::Always,
            _ => wgpu::CompareFunction::LessEqual,
        };
        self.made
            .entry((u32::MAX, func, u32::MAX))
            .or_insert_with(|| {
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("cs2 compare"),
                    address_mode_u: wgpu::AddressMode::ClampToEdge,
                    address_mode_v: wgpu::AddressMode::ClampToEdge,
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    compare: Some(compare),
                    ..Default::default()
                })
            })
            .clone()
    }
}

/// `bytes` (a uniform block as CS2 lays it, members tightly packed, a matrix's columns 16
/// bytes apart) at the members' aligned offsets in a buffer of the block's aligned size.
pub fn aligned_block(size: u32, members: &[spirv::Member], bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; size as usize];
    align_block(&mut out, members, bytes);
    out
}

/// [`aligned_block`] into `out`, the block's place in a buffer of several.
pub fn align_block(out: &mut [u8], members: &[spirv::Member], bytes: &[u8]) {
    for m in members {
        let len = m.components.min(4) as usize * 4;
        for c in 0..m.columns as usize {
            let (from, to) = (m.offset as usize + c * 16, m.aligned as usize + c * 16);
            if let (Some(src), Some(dst)) = (bytes.get(from..from + len), out.get_mut(to..to + len)) {
                dst.copy_from_slice(src);
            }
        }
    }
}

/// A wgpu error with what failed (validation errors say it in their description), on one line.
pub fn error_chain(e: &wgpu::Error) -> String {
    let text = match e {
        wgpu::Error::Validation { description, .. } => description.clone(),
        other => other.to_string(),
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
