//! Generated skin textures, made like CS2 makes them: the paint material's own compiled
//! composite shader (`csgo_customweapon`, the glove compositor …) read from
//! `shaders_vulkan_dir.vpk`, its static combo picked by the material's features, its constants
//! derived from the material's parameters by the shader's own expressions, drawn over the
//! texture's square in screen space; a mip chain is filtered down from the result, and the whole
//! made BC7 by CS2's own compressor ([`crate::compress`]). A texture made of the same is made
//! once while a model shows it (CS2's cache of composite materials, by their hash).

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Weak};

use cs2_assets::spirv::BindingKind;
use cs2_assets::{read_resource, texture};

use super::Loader;
use super::composite::{Bag, Generator, Prop, Tex};
use crate::compress::Compressor;
use crate::vfx::{Combos, Library, Pipe, Samplers, Shader, Target};

/// Generated textures are stored sRGB (CS2's targets are; data passes linearise their output)
/// and read through a linear view where the consumer wants the bytes as they are.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const LINEAR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Where a slot's texture and sampler sit in the shaders' descriptor sets.
const TEXTURE_BINDING: u32 = 30;
const SAMPLER_BINDING: u32 = 14;
/// Variables that describe a sampler, not a texture, in a resource slot.
const SAMPLER_STATES: &[&str] = &["AddressU", "AddressV", "AddressW", "Filter", "AllowGlobalMipBiasOverride", "MaxAniso", "BorderColor", "ComparisonFunc"];
/// csgo_customweapon paint styles (`F_PAINT_STYLE`) whose pattern is the paint's colour, not a
/// mask: custom paint (6), patina (7) and gunsmith (8). CS2's own composite materials declare
/// those patterns colour inputs ([`Tex::Color`]); legacy paints (a `.vmat` container) declare
/// nothing, so their style decides.
const COLOUR_PATTERN_STYLES: &[i64] = &[6, 7, 8];

/// A texture made here, for as long as the models showing it hold it: what it was made of
/// ([`Compositor::key`]) and itself.
#[derive(Debug)]
pub struct Made {
    key: u64,
    texture: wgpu::Texture,
}

pub struct Compositor {
    library: Library,
    pipes: HashMap<(String, usize, usize), Option<Arc<Pipe>>>,
    generated: Vec<Arc<Made>>,
    /// Those of them the model being loaded shows.
    shown: Vec<Arc<Made>>,
    /// Those models show, by what they were made of: a gun in the hands and the same gun in the
    /// world wear one skin.
    alive: HashMap<u64, Weak<Made>>,
    /// CS2's compressor, made with the first texture (`Some(None)`: there is none).
    compressor: Option<Option<Compressor>>,
    /// The texture the last was drawn in, for the next of its size.
    scratch: Option<wgpu::Texture>,
    /// Textures generated so far (names the diagnostic dumps).
    made: usize,
    blits: Option<[wgpu::RenderPipeline; 2]>,
    samplers: Samplers,
    /// Texture resources' average colours, for `TextureAverageColor`.
    averages: HashMap<String, Option<[f32; 4]>>,
}

impl Default for Compositor {
    fn default() -> Self {
        Self::new()
    }
}

impl Compositor {
    /// CS2's shaders; without them nothing is generated (skins keep the plain textures).
    pub fn new() -> Self {
        Self {
            library: Library::new(),
            pipes: HashMap::new(),
            generated: Vec::new(),
            shown: Vec::new(),
            alive: HashMap::new(),
            compressor: None,
            scratch: None,
            made: 0,
            blits: None,
            samplers: Samplers::default(),
            averages: HashMap::new(),
        }
    }

    /// Generated texture `id`, read as sRGB colour or as stored.
    fn view(&self, id: usize, srgb: bool) -> Option<wgpu::TextureView> {
        let texture = &self.generated.get(id)?.texture;
        let stored = texture.format();
        let format = if srgb { stored.add_srgb_suffix() } else { stored.remove_srgb_suffix() };
        Some(texture.create_view(&wgpu::TextureViewDescriptor { format: Some(format), ..Default::default() }))
    }

    /// [`Compositor::view`] for a material of the model being loaded.
    pub(super) fn show(&mut self, id: usize, srgb: bool) -> Option<wgpu::TextureView> {
        let made = self.generated.get(id)?;
        if !self.shown.iter().any(|s| Arc::ptr_eq(s, made)) {
            self.shown.push(Arc::clone(made));
        }
        self.view(id, srgb)
    }

    /// The textures the model loaded shows, for it to hold.
    pub(super) fn shown(&mut self) -> Vec<Arc<Made>> {
        std::mem::take(&mut self.shown)
    }

    /// The texture made of `key` already, while a model shows it, among the generated ones; its
    /// id.
    fn again(&mut self, key: u64) -> Option<usize> {
        let made = self.alive.get(&key)?.upgrade()?;
        self.generated.push(made);
        Some(self.generated.len() - 1)
    }

    /// `texture`, made of `key`, among the generated ones; its id.
    fn keep(&mut self, key: u64, texture: wgpu::Texture) -> usize {
        let made = Arc::new(Made { key, texture });
        self.alive.insert(key, Arc::downgrade(&made));
        self.generated.push(made);
        self.generated.len() - 1
    }

    /// What `param`'s texture `size` across is made of: the shader and the material's
    /// properties, a texture made here by what that was made of.
    fn key(&self, bag: &Bag, size: u32, param: &str) -> u64 {
        let mut h = DefaultHasher::new();
        (&bag.shader, size, param).hash(&mut h);
        for (name, value) in &bag.props {
            (name, std::mem::discriminant(value)).hash(&mut h);
            match value {
                Prop::Int(i) => i.hash(&mut h),
                Prop::Bool(b) => b.hash(&mut h),
                Prop::Float(f) => f.map(f32::to_bits).hash(&mut h),
                Prop::Text(t) => t.hash(&mut h),
                Prop::Texture(texture) => {
                    std::mem::discriminant(texture).hash(&mut h);
                    match texture {
                        Tex::Resource(path) | Tex::Color(path) => path.hash(&mut h),
                        Tex::Generated(id) => self.generated.get(*id).map(|m| m.key).hash(&mut h),
                    }
                }
            }
        }
        h.finish()
    }

    /// `texture`, drawn whole, as a material is to have it: made BC7, `texture` the next one's to
    /// be drawn in; itself where nothing compresses it.
    fn finished(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, param: &str, texture: wgpu::Texture) -> wgpu::Texture {
        match self.compressor.get_or_insert_with(|| Compressor::new(device)) {
            Some(compressor) => {
                let compressed = compressor.compress(device, queue, param, &texture);
                self.scratch = Some(texture);
                compressed
            }
            None => texture,
        }
    }

    /// A texture of `width` × `height` sRGB pixels (RGBA) made elsewhere, its mips filtered down,
    /// among the generated ones; its id.
    pub fn insert(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32, rgba: &[u8]) -> usize {
        let key = {
            let mut h = DefaultHasher::new();
            (width, height, rgba).hash(&mut h);
            h.finish()
        };
        if let Some(id) = self.again(key) {
            return id;
        }
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cs2 made texture"),
            size,
            mip_level_count: size.max_mips(wgpu::TextureDimension::D2),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[LINEAR],
        });
        queue.write_texture(texture.as_image_copy(), rgba, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) }, size);
        self.mips(device, queue, &texture, true);
        self.keep(key, texture)
    }

    /// Drops the generated textures no model holds, and what they were drawn in.
    pub fn clear(&mut self) {
        self.generated.clear();
        self.shown.clear();
        self.scratch = None;
        self.alive.retain(|_, made| made.strong_count() > 0);
    }

    fn shader(&mut self, name: &str) -> Option<Arc<Shader>> {
        self.library.shader(name)
    }

    /// What shader `name`'s pixel stage gives its variables for a material's `params` (each
    /// variable's own dynamic expression evaluated, else the parameter, else the shader's
    /// default), by variable name; `None` without the shader.
    pub fn pixel_values(&mut self, name: &str, params: &[(String, [f32; 4])]) -> Option<HashMap<String, [f32; 4]>> {
        let shader = self.shader(name)?;
        let features: Vec<i64> = shader.features.combos.iter().map(|f| params.iter().find(|(k, _)| *k == f.name).map_or(0, |(_, v)| v[0] as i64)).collect();
        let values = shader.ps.values(params, &features);
        Some(shader.ps.variables.iter().zip(values).map(|(v, x)| (v.name.clone(), [x[0], x[1], x[2], x[3]])).collect())
    }

    fn pipe(&mut self, device: &wgpu::Device, name: &str, shader: &Shader, combos: (usize, usize)) -> Option<Arc<Pipe>> {
        let key = (name.to_owned(), combos.0, combos.1);
        if let Some(p) = self.pipes.get(&key) {
            return p.clone();
        }
        let target = Target { format: Some(FORMAT), blend: None, write: wgpu::ColorWrites::ALL, extra: Vec::new(), topology: wgpu::PrimitiveTopology::TriangleList, cull: None, depth: None, samples: 1, unfilterable: &[] };
        // One vertex buffer, the inputs in location order.
        let vertex = |reflected: &[cs2_assets::spirv::Input]| {
            let mut offset = 0;
            let attributes = inputs(shader, reflected)
                .iter()
                .map(|&(location, components, _)| {
                    let format = match components {
                        1 => wgpu::VertexFormat::Float32,
                        2 => wgpu::VertexFormat::Float32x2,
                        3 => wgpu::VertexFormat::Float32x3,
                        _ => wgpu::VertexFormat::Float32x4,
                    };
                    let a = wgpu::VertexAttribute { format, offset, shader_location: location };
                    offset += u64::from(components.clamp(1, 4)) * 4;
                    a
                })
                .collect();
            vec![(offset, wgpu::VertexStepMode::Vertex, attributes)]
        };
        let pipe = Pipe::build(device, &self.library, name, shader, Combos { vs: (combos.0, 0), ps: (combos.1, 0) }, vertex, &target).map_err(|e| log::warn!("CS2 shader {name} {combos:?}: {e}")).ok().map(Arc::new);
        self.pipes.insert(key, pipe.clone());
        pipe
    }

    /// Filters `texture`'s mips down from level 0, as colour or as data.
    fn mips(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, srgb: bool) {
        let blits = self.blits.get_or_insert_with(|| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 mips"), source: wgpu::ShaderSource::Wgsl(shader!("models/mips.wgsl").into()) });
            [FORMAT, LINEAR].map(|format| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("cs2 mips"),
                    layout: None,
                    vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
                    fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs_main"), compilation_options: Default::default(), targets: &[Some(format.into())] }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            })
        });
        let pipeline = &blits[usize::from(!srgb)];
        let format = if srgb { FORMAT } else { LINEAR };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("cs2 mips") });
        let level = |mip: u32| texture.create_view(&wgpu::TextureViewDescriptor { format: Some(format), base_mip_level: mip, mip_level_count: Some(1), ..Default::default() });
        for mip in 1..texture.mip_level_count() {
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cs2 mips"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&level(mip - 1)) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
                ],
            });
            let target = level(mip);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cs2 mips"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
    }
}

/// The compositor working for one load: the GPU, CS2's files and the texture cache.
pub struct Gpu<'a, 'b> {
    pub l: &'a mut Loader<'b>,
}

impl Generator for Gpu<'_, '_> {
    fn generate(&mut self, bag: &Bag, resolution: u32, param: &str) -> Option<usize> {
        let name = bag.shader.trim_end_matches(".vfx").to_owned();
        let Loader { device, queue, vpk, textures, compositor } = &mut *self.l;
        let (device, queue, vpk) = (*device, *queue, *vpk);
        let size = resolution.max(1);
        let key = compositor.key(bag, size, param);
        if let Some(id) = compositor.again(key) {
            log::debug!("CS2 skin: {param} of {name} at {size}² is made already");
            return Some(id);
        }
        let shader = compositor.shader(&name)?;
        let features: Vec<i64> = shader.features.combos.iter().map(|f| bag.int(&f.name).unwrap_or(0)).collect();
        let combos = (shader.vs.combo(&features)?, shader.ps.combo(&features)?);
        let pipe = compositor.pipe(device, &name, &shader, combos)?;
        let colour_pattern = bag.int("F_PAINT_STYLE").is_some_and(|s| COLOUR_PATTERN_STYLES.contains(&s));
        let mut params: Vec<(String, [f32; 4])> = bag.props.iter().filter_map(|(k, v)| Some((k.clone(), v.number()?))).collect();
        for (k, v) in &bag.props {
            if let Prop::Texture(Tex::Resource(path) | Tex::Color(path)) = v {
                let average = compositor.averages.entry(path.clone()).or_insert_with(|| read_resource(vpk, path).and_then(|r| texture::reflectivity(&r)).ok());
                if let Some(a) = *average {
                    params.push((k.clone(), a));
                }
            }
        }
        params.push(("g_vViewport".into(), [0.0, 0.0, size as f32, size as f32]));
        let values = [shader.vs.values(&params, &features), shader.ps.values(&params, &features)];
        let stages = [(&pipe.vs, &shader.vs, &values[0]), (&pipe.ps, &shader.ps, &values[1])];
        let mut groups = Vec::new();
        for (set, layout) in pipe.groups.iter().enumerate() {
            let set = set as u32;
            let mut buffers = Vec::new();
            let mut views = Vec::new();
            let mut samplers = Vec::new();
            for &(stage, program, values) in &stages {
                for b in stage.reflection.bindings.iter().filter(|b| b.set == set) {
                    let at = |slot_base: u32| stage.layout.resources.iter().filter(move |r| r.set == set && r.slot + slot_base == b.binding).filter_map(|r| Some((r.variable, program.variables.get(r.variable)?)));
                    match &b.kind {
                        BindingKind::Uniform { size, members } => {
                            if buffers.iter().any(|(binding, _)| *binding == b.binding) {
                                continue;
                            }
                            let mut bytes = vec![0u8; *size as usize];
                            for &(var, offset) in &stage.layout.constants {
                                let (Some(m), Some(v)) = (members.iter().find(|m| m.offset == offset * 4), values.get(var)) else { continue };
                                for (c, x) in v.iter().enumerate().take(m.components.min(16) as usize) {
                                    let word = if m.float { x.to_le_bytes() } else { (*x as i32).to_le_bytes() };
                                    let at = m.aligned as usize + c * 4;
                                    if let Some(dst) = bytes.get_mut(at..at + 4) {
                                        dst.copy_from_slice(&word);
                                    }
                                }
                            }
                            let names = stage.layout.constants.iter().filter_map(|&(var, _)| Some(format!("{}={:?}", program.variables.get(var)?.name, values.get(var)?.get(..4)?)));
                            log::debug!("CS2 skin {param}: constants {}", names.collect::<Vec<_>>().join(" "));
                            buffers.push((b.binding, wgpu::util::DeviceExt::create_buffer_init(device, &wgpu::util::BufferInitDescriptor { label: Some(&name), contents: &bytes, usage: wgpu::BufferUsages::UNIFORM })));
                        }
                        BindingKind::Texture { dim, .. } => {
                            if views.iter().any(|(binding, _)| *binding == b.binding) {
                                continue;
                            }
                            let var = at(TEXTURE_BINDING).find(|(_, v)| !SAMPLER_STATES.contains(&v.name.as_str())).map(|(_, v)| v);
                            let srgb = var.is_some_and(|v| v.color_space == 1 || (colour_pattern && v.name == "g_tPattern"));
                            let fallback = var.map_or([255; 4], |v| v.float_default.map(|f| (f.clamp(0.0, 1.0) * 255.0).round() as u8));
                            let source = var.and_then(|v| bag.get(&v.name));
                            log::debug!("CS2 skin {param}: binding {} {} ← {source:?} (sRGB {srgb}, default {fallback:?})", b.binding, var.map_or("?", |v| v.name.as_str()));
                            let view = if *dim == 3 {
                                textures.solid_cube(device, queue, fallback)
                            } else {
                                match source {
                                    Some(Prop::Texture(Tex::Resource(path))) => textures.lend(device, queue, vpk, path, srgb),
                                    Some(Prop::Texture(Tex::Color(path))) => textures.lend(device, queue, vpk, path, true),
                                    Some(Prop::Texture(Tex::Generated(id))) => compositor.view(*id, srgb),
                                    _ => None,
                                }
                                .unwrap_or_else(|| textures.solid(device, queue, fallback, srgb))
                            };
                            views.push((b.binding, view));
                        }
                        BindingKind::Sampler { .. } => {
                            if samplers.iter().any(|(binding, _)| *binding == b.binding) {
                                continue;
                            }
                            let state = |name: &str, default: u32| at(SAMPLER_BINDING).find(|(_, v)| v.name == name).and_then(|(i, _)| values.get(i)).map_or(default, |v| v[0] as u32);
                            let sampler = compositor.samplers.get(device, (state("AddressU", 0), state("AddressV", 0), state("Filter", 0x15)));
                            samplers.push((b.binding, sampler));
                        }
                        BindingKind::Storage | BindingKind::StorageTexture { .. } => {}
                    }
                }
            }
            let mut entries: Vec<wgpu::BindGroupEntry> = Vec::new();
            entries.extend(buffers.iter().map(|(binding, buffer)| wgpu::BindGroupEntry { binding: *binding, resource: buffer.as_entire_binding() }));
            entries.extend(views.iter().map(|(binding, view)| wgpu::BindGroupEntry { binding: *binding, resource: wgpu::BindingResource::TextureView(view) }));
            entries.extend(samplers.iter().map(|(binding, sampler)| wgpu::BindGroupEntry { binding: *binding, resource: wgpu::BindingResource::Sampler(sampler) }));
            groups.push(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(&name), layout, entries: &entries }));
        }
        // The square, in screen pixels with Y up (CS2's shader maps pixel rows down, wgpu's clip
        // space has Y up) so texture row 0 gets the top of the UV range.
        let mut vertices: Vec<f32> = Vec::new();
        for (u, v) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            for (_, components, semantic) in &inputs(&shader, &pipe.vs.reflection.inputs) {
                let value: [f32; 4] = match semantic.as_str() {
                    "POSITION" => [u * size as f32, (1.0 - v) * size as f32, 0.0, 1.0],
                    "COLOR" => [1.0; 4],
                    "TEXCOORD" => [u, v, 0.0, 0.0],
                    _ => [0.0; 4],
                };
                vertices.extend_from_slice(&value[..(*components).clamp(1, 4) as usize]);
            }
        }
        let vertex_buffer = wgpu::util::DeviceExt::create_buffer_init(device, &wgpu::util::BufferInitDescriptor { label: Some(&name), contents: bytemuck::cast_slice(&vertices), usage: wgpu::BufferUsages::VERTEX });
        let texture = compositor.scratch.take().filter(|t| t.width() == size).unwrap_or_else(|| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(param),
                size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
                mip_level_count: 32 - size.leading_zeros(),
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[LINEAR],
            })
        });
        let target = texture.create_view(&wgpu::TextureViewDescriptor { base_mip_level: 0, mip_level_count: Some(1), ..Default::default() });
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(&name) });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(&name),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipe.pipeline);
            for (i, g) in groups.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            pass.set_vertex_buffer(0, vertex_buffer.slice(..));
            pass.draw(0..6, 0..1);
        }
        queue.submit([encoder.finish()]);
        if let Some(e) = pollster::block_on(scope.pop()) {
            log::warn!("CS2 shader {name}: {param} not drawn: {}", crate::vfx::error_chain(&e));
            return None;
        }
        compositor.mips(device, queue, &texture, param == "g_tColor");
        compositor.made += 1;
        dump(device, queue, &texture, &format!("{:03}_{name}_{param}.tga", compositor.made));
        let texture = compositor.finished(device, queue, param, texture);
        log::debug!("CS2 skin: {param} generated with {name} {combos:?} at {size}²");
        Some(compositor.keep(key, texture))
    }
}

/// The vertex stage's inputs: location, components and D3D semantic. The signature lists them
/// by name, so they are matched by their semantic's place in the vertex layout order.
fn inputs(shader: &Shader, reflected: &[cs2_assets::spirv::Input]) -> Vec<(u32, u32, String)> {
    let rank = |semantic: &str| ["POSITION", "BLENDWEIGHT", "BLENDINDICES", "NORMAL", "TANGENT", "COLOR", "TEXCOORD"].iter().position(|s| *s == semantic).unwrap_or(7);
    let mut semantics: Vec<&str> = shader.vs.inputs.iter().map(|(_, s)| s.as_str()).collect();
    semantics.sort_by_key(|s| rank(s));
    reflected.iter().zip(semantics.iter().map(|s| (*s).to_owned()).chain(std::iter::repeat(String::new()))).map(|(i, s)| (i.location, i.components, s)).collect()
}

/// With `CS2_DUMP_SKINS` set to a folder, a generated texture's top level is written there as
/// a TGA (its stored bytes), to check skins against CS2's.
fn dump(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, file: &str) {
    let Some(dir) = std::env::var_os("CS2_DUMP_SKINS") else { return };
    let path = std::path::Path::new(&dir).join(file);
    let (width, height, pixels) = match crate::vfx::textures::read_rgba8(device, queue, texture) {
        Ok(i) => i,
        Err(e) => return log::warn!("CS2 skin dump {}: {e}", path.display()),
    };
    // An uncompressed true-colour TGA: 32 bits, rows from the top, 8 alpha bits.
    let mut tga = vec![0u8, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    tga.extend_from_slice(&(width as u16).to_le_bytes());
    tga.extend_from_slice(&(height as u16).to_le_bytes());
    tga.extend_from_slice(&[32, 0x20 | 8]);
    tga.extend(pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    match std::fs::write(&path, tga) {
        Ok(()) => log::info!("CS2 skin dumped to {}", path.display()),
        Err(e) => log::warn!("CS2 skin dump {}: {e}", path.display()),
    }
}

