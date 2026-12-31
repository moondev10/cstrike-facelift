//! A built pipeline's bind groups filled as CS2's material system fills them: a stage's material
//! constants (`_Globals_`) from its variables' values at the offsets its layout gives, textures
//! from its resource slots (bound at [`TEXTURE_BINDING`] + slot) by variable, samplers from the
//! sampler states in its slots (at [`SAMPLER_BINDING`] + slot); the scene's own blocks (the view,
//! the lights) are buffers the caller keeps and writes each frame.

use cs2_assets::spirv::{BindingKind, Member};
use cs2_assets::vcs::{Program, Variable};
use cs2_assets::vfxeval::Value;
use wgpu::util::DeviceExt;

use super::{ComputePipe, Pipe, Samplers, Stage};

/// Where a resource slot's texture and sampler sit in a descriptor set.
pub const TEXTURE_BINDING: u32 = 30;
pub const SAMPLER_BINDING: u32 = 14;
/// Where a resource slot's storage image sits (`smoke_volume_lpv`'s `g_SmokeVolumeLPV`, slot 0,
/// at binding 158).
pub const STORAGE_TEXTURE_BINDING: u32 = 158;
/// The kinds ([`Variable::kind`]) of a storage image's variable, `RWTexture1D` to
/// `RWTexture3D`: a texture and a sampler's states may have the same slot.
const STORAGE_IMAGES: std::ops::RangeInclusive<i64> = 30..=34;
/// Variables that describe a sampler, not a texture, in a resource slot.
pub const SAMPLER_STATES: &[&str] = &["AddressU", "AddressV", "AddressW", "Filter", "AllowGlobalMipBiasOverride", "MaxAniso", "BorderColor", "ComparisonFunc"];

/// A buffer a block is bound to: all of it, or a part (from where, how long).
#[derive(Debug, Clone)]
pub struct Bind {
    pub buffer: wgpu::Buffer,
    pub part: Option<(u64, u64)>,
}

impl From<wgpu::Buffer> for Bind {
    fn from(buffer: wgpu::Buffer) -> Bind {
        Bind { buffer, part: None }
    }
}

impl Bind {
    fn resource(&self) -> wgpu::BindingResource<'_> {
        match self.part {
            Some((offset, size)) => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.buffer, offset, size: wgpu::BufferSize::new(size) }),
            None => self.buffer.as_entire_binding(),
        }
    }
}

/// What a pipeline's groups are filled from.
pub struct Sources<'a> {
    /// The vertex and pixel programs and their variables' values ([`Program::values`]).
    pub programs: [(&'a Program, &'a [Value]); 2],
    /// A scene block's (or storage buffer's) buffer by set and binding; a uniform block it gives
    /// none for is a stage's material constants.
    pub blocks: &'a dyn Fn(u32, u32) -> Option<Bind>,
    /// A texture variable's view (`cube`: a cube is bound there); `None` for its default colour.
    /// Storage images are asked for too.
    pub texture: &'a mut dyn FnMut(&Variable, bool) -> Option<wgpu::TextureView>,
    /// The texture for a variable without one: a colour, as a cube or not.
    pub solid: &'a mut dyn FnMut([u8; 4], bool) -> wgpu::TextureView,
}

/// A compute pipeline's groups' sources: as [`Sources`], one program.
pub struct ComputeSources<'a> {
    pub program: (&'a Program, &'a [Value]),
    pub blocks: &'a dyn Fn(u32, u32) -> Option<Bind>,
    pub texture: &'a mut dyn FnMut(&Variable, bool) -> Option<wgpu::TextureView>,
    pub solid: &'a mut dyn FnMut([u8; 4], bool) -> wgpu::TextureView,
}

impl ComputePipe {
    /// The size and members of the uniform block at `set`, `binding`.
    pub fn block(&self, set: u32, binding: u32) -> Option<(u32, &[Member])> {
        block(&[&self.cs], set, binding)
    }

    /// The pipeline's bind groups, set by set, filled from `src`.
    pub fn bind_groups(&self, device: &wgpu::Device, samplers: &mut Samplers, src: ComputeSources) -> Vec<wgpu::BindGroup> {
        let ComputeSources { program, blocks, texture, solid } = src;
        fill(device, samplers, &self.groups, &self.nearest, &[(&self.cs, program)], blocks, texture, solid)
    }
}

/// The variable naming the scene block or storage buffer at `set`, `binding` of `stages` (a
/// block's binding is its slot's low byte): `PerViewConstantBuffer_t`, `g_BarnLights`; `None`
/// for a stage's material constants.
pub fn block_name<'a>(stages: &[(&Stage, &'a Program)], set: u32, binding: u32) -> Option<&'a str> {
    stages.iter().find_map(|(stage, program)| {
        let here = stage.layout.resources.iter().filter(|r| r.set == set && (r.slot & 0xff == binding || r.slot + TEXTURE_BINDING == binding));
        here.filter_map(|r| program.variables.get(r.variable)).map(|v| v.name.as_str()).find(|n| n.ends_with("_t") || n.starts_with("g_") && !n.starts_with("g_t"))
    })
}

/// The uniform block at `set`, `binding` of any of `stages`.
fn block<'a>(stages: &[&'a Stage], set: u32, binding: u32) -> Option<(u32, &'a [Member])> {
    stages.iter().flat_map(|s| &s.reflection.bindings).find(|b| b.set == set && b.binding == binding).and_then(|b| match &b.kind {
        BindingKind::Uniform { size, members } => Some((*size, members.as_slice())),
        _ => None,
    })
}

impl Pipe {
    /// The size (aligned layout) and members of the uniform block at `set`, `binding` of
    /// either stage.
    pub fn block(&self, set: u32, binding: u32) -> Option<(u32, &[Member])> {
        block(&[&self.vs, &self.ps], set, binding)
    }

    /// The set and binding of each uniform block of either stage.
    pub fn uniform_blocks(&self) -> Vec<(u32, u32)> {
        let mut at: Vec<(u32, u32)> = [&self.vs, &self.ps].into_iter().flat_map(|s| &s.reflection.bindings).filter(|b| matches!(b.kind, BindingKind::Uniform { .. })).map(|b| (b.set, b.binding)).collect();
        at.sort_unstable();
        at.dedup();
        at
    }

    /// The pipeline's bind groups, set by set, filled from `src`.
    pub fn bind_groups(&self, device: &wgpu::Device, samplers: &mut Samplers, src: Sources) -> Vec<wgpu::BindGroup> {
        let Sources { programs, blocks, texture, solid } = src;
        fill(device, samplers, &self.groups, &self.nearest, &[(&self.vs, programs[0]), (&self.ps, programs[1])], blocks, texture, solid)
    }
}

/// Bind groups for `layouts`, set by set, from `stages` and their programs' values; `nearest`
/// the samplers that must not filter.
#[allow(clippy::too_many_arguments)]
fn fill(
    device: &wgpu::Device,
    samplers: &mut Samplers,
    layouts: &[wgpu::BindGroupLayout],
    nearest: &[(u32, u32)],
    stages: &[(&Stage, (&Program, &[Value]))],
    blocks: &dyn Fn(u32, u32) -> Option<Bind>,
    texture: &mut dyn FnMut(&Variable, bool) -> Option<wgpu::TextureView>,
    solid: &mut dyn FnMut([u8; 4], bool) -> wgpu::TextureView,
) -> Vec<wgpu::BindGroup> {
    let mut groups = Vec::new();
    for (set, layout) in layouts.iter().enumerate() {
        let set = set as u32;
        let mut buffers: Vec<(u32, Bind)> = Vec::new();
        let mut views: Vec<(u32, wgpu::TextureView)> = Vec::new();
        let mut sampled: Vec<(u32, wgpu::Sampler)> = Vec::new();
        for &(stage, (program, values)) in stages {
            for b in stage.reflection.bindings.iter().filter(|b| b.set == set) {
                // A twin split off for comparing samples or depth reads takes its original's slot.
                let binding = cs2_assets::spirv::unsplit(b.binding);
                let slot = |base: u32| stage.layout.resources.iter().filter(move |r| r.set == set && r.slot + base == binding).filter_map(|r| Some((r.variable, program.variables.get(r.variable)?)));
                match &b.kind {
                    BindingKind::Uniform { size, members } if !buffers.iter().any(|(n, _)| *n == b.binding) => {
                        let buffer = blocks(set, b.binding).unwrap_or_else(|| {
                            let bytes = constants(*size, members, &stage.layout.constants, values);
                            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 material constants"), contents: &bytes, usage: wgpu::BufferUsages::UNIFORM }).into()
                        });
                        buffers.push((b.binding, buffer));
                    }
                    BindingKind::Storage if !buffers.iter().any(|(n, _)| *n == b.binding) => {
                        if let Some(buffer) = blocks(set, b.binding) {
                            buffers.push((b.binding, buffer));
                        }
                    }
                    BindingKind::Texture { dim, .. } if !views.iter().any(|(n, _)| *n == b.binding) => {
                        let cube = *dim == 3;
                        let var = slot(TEXTURE_BINDING).map(|(_, v)| v).find(|v| !SAMPLER_STATES.contains(&v.name.as_str()));
                        let fallback = var.map_or([255; 4], |v| v.float_default.map(|f| (f.clamp(0.0, 1.0) * 255.0).round() as u8));
                        let view = var.and_then(|v| texture(v, cube)).unwrap_or_else(|| solid(fallback, cube));
                        views.push((b.binding, view));
                    }
                    BindingKind::StorageTexture { .. } if !views.iter().any(|(n, _)| *n == b.binding) => {
                        if let Some(view) = slot(STORAGE_TEXTURE_BINDING).map(|(_, v)| v).find(|v| STORAGE_IMAGES.contains(&v.kind)).and_then(|v| texture(v, false)) {
                            views.push((b.binding, view));
                        }
                    }
                    BindingKind::Sampler { comparison, .. } if !sampled.iter().any(|(n, _)| *n == b.binding) => {
                        let state = |name: &str, default: u32| slot(SAMPLER_BINDING).find(|(_, v)| v.name == name).and_then(|(i, _)| values.get(i)).map_or(default, |v| v[0] as u32);
                        if *comparison {
                            // A shadow lookup (its `ComparisonFunc`, 3: less or equal).
                            sampled.push((b.binding, samplers.compare(device, state("ComparisonFunc", 3))));
                            continue;
                        }
                        // A sampler reading a depth target as numbers does not filter.
                        let filter = if nearest.contains(&(set, b.binding)) { 0 } else { state("Filter", 0x15) };
                        sampled.push((b.binding, samplers.get(device, (state("AddressU", 0), state("AddressV", 0), filter))));
                    }
                    _ => {}
                }
            }
        }
        let mut entries: Vec<wgpu::BindGroupEntry> = Vec::new();
        entries.extend(buffers.iter().map(|(binding, buffer)| wgpu::BindGroupEntry { binding: *binding, resource: buffer.resource() }));
        entries.extend(views.iter().map(|(binding, view)| wgpu::BindGroupEntry { binding: *binding, resource: wgpu::BindingResource::TextureView(view) }));
        entries.extend(sampled.iter().map(|(binding, sampler)| wgpu::BindGroupEntry { binding: *binding, resource: wgpu::BindingResource::Sampler(sampler) }));
        groups.push(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("cs2 material"), layout, entries: &entries }));
    }
    groups
}

/// A material constants block (aligned layout, `size` bytes): each variable the layout places
/// (`constants`: variable, offset in 4-byte units) at its member, from `values`.
fn constants(size: u32, members: &[Member], constants: &[(usize, u32)], values: &[Value]) -> Vec<u8> {
    let mut bytes = vec![0u8; size as usize];
    for &(var, offset) in constants {
        let (Some(m), Some(v)) = (members.iter().find(|m| m.offset == offset * 4), values.get(var)) else { continue };
        let per_column = m.components.min(4) as usize;
        for column in 0..m.columns.max(1) as usize {
            for c in 0..per_column {
                let Some(x) = v.get(column * 4 + c) else { continue };
                let word = if m.float { x.to_le_bytes() } else { (*x as i32).to_le_bytes() };
                let at = m.aligned as usize + column * 16 + c * 4;
                if let Some(dst) = bytes.get_mut(at..at + 4) {
                    dst.copy_from_slice(&word);
                }
            }
        }
    }
    bytes
}
