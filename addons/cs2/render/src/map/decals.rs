//! CS2's projected decals (csgo_projected_decals, `decals.wgsl`): its decal groups
//! (`scripts/decalgroups.vdata`), each option's material (its constants as its shader's programs
//! give them, its textures, the decal attributes its placement reads), the decals placed as its
//! client places them and their draw over the frame's depth.
//!
//! Placement (client.dll `sub_18036DAE0`, the material's decal from `sub_180375600`): a random
//! stream (seeded by the caller) picks the group's option by its probability, turns the decal
//! about the surface's normal at random, varies its size, height and depth by the material's
//! variances; grows it toward `r_decals_distance_scale` when placed far from the local player
//! (materials whose box grows: `g_flDecalBoxGrowth` over 1), and its box by that growth
//! (`sub_18036A650`); its box centred `DecalDepthOffset` plus
//! half its depth plus `r_decals_additional_offset` out along the normal. It fades over
//! `DecalFadeDuration` (`r_decals_default_fade_duration`) after `DecalFadeStartTime`
//! (`r_decals_default_start_fade`); at most `r_decals` at once, the oldest going first.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use bytemuck::{Pod, Zeroable};
use cs2_assets::{Material as Vmat, kv3, read_resource};
use glam::Vec3;
use wgpu::util::DeviceExt;

use super::environment::{Values, feature};
use super::wind::UniformStream;
use super::{Gpu, Texture, Uploader};
use crate::{Camera, Draw, Targets, vfx};

/// `r_decals`: the most decals at once.
const MAX: usize = 2048;
/// `r_decals_default_start_fade`, `r_decals_default_fade_duration`.
const START_FADE: f32 = 30.0;
const FADE_DURATION: f32 = 3.0;
/// `r_decals_distance_scale`, `r_decals_distance_scale_start`, `r_decals_distance_scale_end`.
const DISTANCE_SCALE: f32 = 1.35;
const DISTANCE_SCALE_START: f32 = 256.0;
const DISTANCE_SCALE_END: f32 = 1536.0;
/// `r_decals_additional_offset`.
const ADDITIONAL_OFFSET: f32 = 0.01;
/// How near its box the eye may come before the box is drawn from inside (its back faces, the
/// depth untested) [INFERENCE: the programs' `D_FRONT_FACE_CULL` render state; the eye's near
/// plane is closer].
const INSIDE_MARGIN: f32 = 8.0;

/// `decals.wgsl`'s material flags.
const CUTOFF_ANGLE: i32 = 1;
const NORMAL_MAP: i32 = 2;
const PARALLAX: i32 = 4;
const ALPHA_CUTOFF: i32 = 8;
const FOG: i32 = 16;
const PBR_COLOR_FITTING: i32 = 32;
const SPECULAR_DIRECT: i32 = 64;
const SPECULAR_INDIRECT: i32 = 128;
const BLOOD_AGING: i32 = 256;
/// `decals.wgsl`'s instance flags: the texture mirrored, lit by the lightmap's texel.
const LIGHTMAPPED: u32 = 2;

/// `decals.wgsl`'s `DecalMaterial`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Params {
    surface: [f32; 4],
    modes: [i32; 4],
    levels: [[f32; 4]; 3],
    alpha: [f32; 4],
}

/// A decal instance's row: its box (the rows of box → world, its axes the decal's extents), its
/// tint (linear, its alpha the fade), its lightmap UV and flags.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Row {
    rows: [[f32; 4]; 3],
    tint: [f32; 4],
    lightmap: [f32; 2],
    flags: u32,
    /// Seconds since it was placed (a thrown one's: what its particle says), which blood's
    /// aging reads.
    age: f32,
}

/// The decal attributes of a material its placement reads (`sub_180375600`: its float
/// attributes, the cvars' fade without its own).
#[derive(Debug, Clone, Copy)]
struct Attributes {
    width: f32,
    height: f32,
    size_variance: f32,
    height_variance: f32,
    depth: f32,
    depth_offset: f32,
    depth_variance: f32,
    fade_start: f32,
    fade_duration: f32,
    box_growth: f32,
}

impl Attributes {
    /// `m`'s attributes; `box_growth` its program's `g_flDecalBoxGrowth` (what the placement
    /// reads at the material's decal's +68).
    fn of(m: &Vmat, box_growth: f32) -> Self {
        let attr = |name: &str, default: f32| m.float_attributes.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map_or(default, |(_, v)| *v);
        let width = attr("DecalWorldWidth", 64.0);
        Attributes {
            width,
            height: attr("DecalWorldHeight", width),
            size_variance: attr("DecalSizeVariance", 0.0),
            height_variance: attr("DecalHeightVariance", 0.0),
            depth: attr("DecalDepth", 4.0),
            depth_offset: attr("DecalDepthOffset", 0.0),
            depth_variance: attr("DecalDepthVariance", 0.0),
            fade_start: attr("DecalFadeStartTime", START_FADE),
            fade_duration: attr("DecalFadeDuration", FADE_DURATION),
            box_growth: box_growth.max(1.0),
        }
    }
}

/// A decal material on the GPU: its group, its attributes, whether it samples the lightmap.
struct DecalMaterial {
    group: wgpu::BindGroup,
    attrs: Attributes,
    lightmap: bool,
}

/// A decal placed: its material, box rows, when, its lightmap UV and flags.
#[derive(Debug, Clone, Copy)]
struct Placed {
    material: usize,
    rows: [[f32; 4]; 3],
    created: f64,
    lightmap: [f32; 2],
    flags: u32,
}

/// What a frame draws of the decals: the rows (faded), and the runs of them by material, each
/// drawn from outside (or, for a box around the eye, from inside).
#[derive(Default)]
struct Frame {
    rows: Vec<Row>,
    runs: Vec<(usize, std::ops::Range<u32>, bool)>,
    /// Each decal's box holds the eye, its material, which of them it is.
    order: Vec<(bool, usize, usize)>,
    zoom: f32,
}

/// The decal groups' materials loaded, the decals placed, the pipelines and buffers.
pub(super) struct Decals {
    material_layout: wgpu::BindGroupLayout,
    view_layout: wgpu::BindGroupLayout,
    /// From outside the box (its front faces over the depth), from inside (its back faces).
    pipelines: [wgpu::RenderPipeline; 2],
    corners: wgpu::Buffer,
    indices: wgpu::Buffer,
    rows: wgpu::Buffer,
    view: wgpu::Buffer,
    samples: u32,
    sampler: wgpu::Sampler,
    library: Mutex<Library>,
    placed: Mutex<Vec<Placed>>,
    /// What is thrown onto the world this frame ([`Decals::project`]).
    thrown: Mutex<Vec<Thrown>>,
    frame: Mutex<Frame>,
    depth: Mutex<Option<(wgpu::TextureView, wgpu::BindGroup)>>,
}

/// The decal groups: each's options (their probability and material) and the materials, with
/// those loaded by their own path ([`Decals::project`]; `None`: not one drawn here).
#[derive(Default)]
struct Library {
    groups: HashMap<String, Vec<(f32, usize)>>,
    materials: Vec<DecalMaterial>,
    by_path: HashMap<String, Option<usize>>,
    /// `csgo_projected_decals`, read once (`None`: not asked for yet): a material thrown in a
    /// frame does not wait for the program's file again.
    shader: Option<Option<Arc<vfx::Shader>>>,
}

impl Library {
    fn shader(&mut self) -> Option<Arc<vfx::Shader>> {
        self.shader.get_or_insert_with(|| vfx::Library::new().shader("csgo_projected_decals")).clone()
    }
}

/// A material thrown onto the world for a frame (a particle system's `C_OP_RenderProjected`):
/// its material, where and along what normal, how far across either way, turned by `roll`
/// (degrees) about the normal, its tint (linear, its alpha the particle's), reaching `depths`
/// behind and before `at` along the normal; the age its material reads (`$particle_age`, blood's
/// drying; none: just placed).
#[derive(Debug, Clone, Copy)]
pub struct Projected<'a> {
    pub material: &'a str,
    pub at: Vec3,
    pub normal: Vec3,
    pub radius: f32,
    pub roll: f32,
    pub tint: [f32; 4],
    pub depths: [f32; 2],
    pub age: Option<f32>,
}

/// A projected material's box for the frame.
#[derive(Debug, Clone, Copy)]
struct Thrown {
    material: usize,
    rows: [[f32; 4]; 3],
    tint: [f32; 4],
    age: f32,
}

/// Where a decal goes: its group, the point on the surface and the surface's normal there (out
/// of it), the lightmap's UV there when the surface has one, the seed of its random stream,
/// when (the frame's time), and the local player's eye.
#[derive(Debug, Clone, Copy)]
pub struct Impact<'a> {
    pub group: &'a str,
    pub at: Vec3,
    pub normal: Vec3,
    pub lightmap: Option<[f32; 2]>,
    pub seed: i32,
    pub time: f64,
    pub player: Option<Vec3>,
}

/// The box's corners (±0.5) and its faces (counter-clockwise from outside).
const CORNERS: [[f32; 3]; 8] = [[-0.5, -0.5, -0.5], [0.5, -0.5, -0.5], [-0.5, 0.5, -0.5], [0.5, 0.5, -0.5], [-0.5, -0.5, 0.5], [0.5, -0.5, 0.5], [-0.5, 0.5, 0.5], [0.5, 0.5, 0.5]];
const FACES: [[u16; 4]; 6] = [[1, 3, 7, 5], [0, 4, 6, 2], [2, 6, 7, 3], [0, 1, 5, 4], [4, 5, 7, 6], [0, 2, 3, 1]];

impl Decals {
    /// The pipelines over the map's frame (`frame`), shadows (`shadows`) groups, drawn into
    /// `targets`.
    pub(super) fn new(device: &wgpu::Device, frame: &wgpu::BindGroupLayout, shadows: &wgpu::BindGroupLayout, targets: Targets) -> Self {
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let texture = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let uniform = |binding: u32| wgpu::BindGroupLayoutEntry { binding, visibility: fragment, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 decal material"),
            entries: &[uniform(0), texture(1), texture(2), texture(3), texture(4), wgpu::BindGroupLayoutEntry { binding: 5, visibility: fragment, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None }],
        });
        let multisampled = targets.samples > 1;
        let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 decal view"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: fragment, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled }, count: None },
                uniform(1),
            ],
        });
        let depth_type = if multisampled { "texture_depth_multisampled_2d" } else { "texture_depth_2d" };
        let source = format!("{}{}{}{}", shader!("map/shading.wgsl"), shader!("map/curve.wgsl"), crate::shadows::receiver(2), shader!("map/decals.wgsl").replace("DEPTH_TYPE", depth_type));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 decals"), source: wgpu::ShaderSource::Wgsl(source.into()) });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 decals"), bind_group_layouts: &[Some(frame), Some(&material_layout), Some(shadows), Some(&view_layout)], immediate_size: 0 });
        const CORNER: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];
        const ROW: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x2, 6 => Uint32, 7 => Float32];
        let pipeline = |inside: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cs2 decals"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_decal"),
                    compilation_options: Default::default(),
                    buffers: &[
                        Some(wgpu::VertexBufferLayout { array_stride: 12, step_mode: wgpu::VertexStepMode::Vertex, attributes: &CORNER }),
                        Some(wgpu::VertexBufferLayout { array_stride: size_of::<Row>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &ROW }),
                    ],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_decal"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format: targets.color, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
                }),
                primitive: wgpu::PrimitiveState { cull_mode: Some(if inside { wgpu::Face::Front } else { wgpu::Face::Back }), ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: targets.depth,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(if inside { wgpu::CompareFunction::Always } else { wgpu::CompareFunction::LessEqual }),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: targets.samples, ..Default::default() },
                multiview_mask: None,
                cache: None,
            })
        };
        let indices: Vec<u16> = FACES.iter().flat_map(|&[a, b, c, d]| [a, b, c, a, c, d]).collect();
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cs2 decal"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        Decals {
            material_layout,
            view_layout,
            pipelines: [pipeline(false), pipeline(true)],
            corners: device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 decal box"), contents: bytemuck::cast_slice(&CORNERS), usage: wgpu::BufferUsages::VERTEX }),
            indices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 decal box"), contents: bytemuck::cast_slice(&indices), usage: wgpu::BufferUsages::INDEX }),
            rows: device.create_buffer(&wgpu::BufferDescriptor { label: Some("cs2 decals"), size: (MAX * size_of::<Row>()) as u64, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            view: device.create_buffer(&wgpu::BufferDescriptor { label: Some("cs2 decal view"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            samples: targets.samples,
            sampler,
            library: Mutex::new(Library::default()),
            placed: Mutex::new(Vec::new()),
            thrown: Mutex::new(Vec::new()),
            frame: Mutex::new(Frame::default()),
            depth: Mutex::new(None),
        }
    }

    /// The decal groups of `scripts/decalgroups.vdata` and their options' materials (those of
    /// csgo_projected_decals whose features are ported), read from `uploader`'s package.
    pub(super) fn load(&self, uploader: &mut Uploader) {
        let vdata = match read_resource(uploader.vpk, "scripts/decalgroups.vdata").and_then(|r| kv3::parse(r.data(b"DATA").unwrap_or_default())) {
            Ok(v) => v,
            Err(e) => {
                log::warn!("CS2 decal groups: {e}");
                return;
            }
        };
        let mut library = self.library.lock().unwrap_or_else(PoisonError::into_inner);
        let shader = library.shader();
        let mut by_path: HashMap<String, Option<usize>> = HashMap::new();
        for (name, group) in vdata.members() {
            let options: Vec<(f32, usize)> = group
                .array("m_vecOptions")
                .iter()
                .filter_map(|o| {
                    let path = o.str("m_hMaterial")?;
                    let index = *by_path.entry(path.to_owned()).or_insert_with(|| {
                        let m = material(uploader, shader.as_deref()?, path)?;
                        library.materials.push(self.gpu_material(uploader, m));
                        Some(library.materials.len() - 1)
                    });
                    Some((o.float("m_flProbability").unwrap_or(1.0) as f32, index?))
                })
                .collect();
            if !options.is_empty() {
                library.groups.insert(name.clone(), options);
            }
        }
        log::info!("CS2 decals: {} groups, {} materials", library.groups.len(), library.materials.len());
    }

    fn gpu_material(&self, uploader: &mut Uploader, m: Material) -> DecalMaterial {
        let device = uploader.device;
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 decal material"), contents: bytemuck::bytes_of(&m.params), usage: wgpu::BufferUsages::UNIFORM });
        let views: Vec<wgpu::TextureView> = m.textures.iter().map(|t| uploader.material(t)).collect();
        let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }];
        entries.extend(views.iter().enumerate().map(|(i, v)| wgpu::BindGroupEntry { binding: i as u32 + 1, resource: wgpu::BindingResource::TextureView(v) }));
        entries.push(wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(&self.sampler) });
        DecalMaterial { group: device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("cs2 decal material"), layout: &self.material_layout, entries: &entries }), attrs: m.attrs, lightmap: m.lightmap }
    }

    /// The materials thrown onto the world from now on (till the next call): each's box about
    /// its place, its material loaded at its first use (`uploader` makes one when asked).
    pub(super) fn project<'a>(&self, list: &[Projected], uploader: &mut dyn FnMut() -> Uploader<'a>) {
        let mut library = self.library.lock().unwrap_or_else(PoisonError::into_inner);
        let mut thrown = self.thrown.lock().unwrap_or_else(PoisonError::into_inner);
        thrown.clear();
        for p in list {
            let known = library.by_path.get(p.material).copied();
            let material = known.unwrap_or_else(|| {
                let mut up = uploader();
                let loaded = library.shader().and_then(|shader| material(&up, &shader, p.material)).map(|m| self.gpu_material(&mut up, m));
                if loaded.is_none() {
                    log::warn!("CS2 projected material {}: not one csgo_projected_decals draws here", p.material);
                }
                let index = loaded.map(|m| {
                    library.materials.push(m);
                    library.materials.len() - 1
                });
                library.by_path.insert(p.material.to_owned(), index);
                index
            });
            let (Some(material), Some(n)) = (material, p.normal.try_normalize()) else { continue };
            // Across the normal, turned about it by the roll.
            let aside = if n.z.abs() > 0.999 { Vec3::X } else { Vec3::Z }.cross(n).normalize();
            let over = n.cross(aside);
            let (sin, cos) = p.roll.to_radians().sin_cos();
            let (right, up) = (aside * cos + over * sin, over * cos - aside * sin);
            let centre = p.at + n * ((p.depths[0] + p.depths[1]) * 0.5);
            let (x, y, z) = (right * (2.0 * p.radius), up * (2.0 * p.radius), n * (p.depths[1] - p.depths[0]).abs().max(1e-3));
            thrown.push(Thrown { material, rows: [[x.x, y.x, z.x, centre.x], [x.y, y.y, z.y, centre.y], [x.z, y.z, z.z, centre.z]], tint: p.tint, age: p.age.unwrap_or(0.0) });
        }
    }

    /// A decal of `impact`'s group placed as CS2's client places one; false without the group.
    pub(super) fn place(&self, impact: &Impact) -> bool {
        let library = self.library.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(options) = library.groups.get(impact.group) else { return false };
        let mut stream = UniformStream::new(impact.seed);
        // The option by its probability (sub_1809A61C0): a draw in [0, the probabilities' sum),
        // the options walked from the last, each taken where its probability reaches what is
        // left of the draw, the first otherwise.
        let total: f32 = options.iter().map(|(p, _)| p).sum();
        let mut pick = stream.float(0.0, total);
        let mut chosen = 0;
        for (i, &(p, _)) in options.iter().enumerate().rev() {
            chosen = i;
            if p >= pick || i == 0 {
                break;
            }
            pick -= p;
        }
        let Some(&(_, material)) = options.get(chosen) else { return false };
        let Some(m) = library.materials.get(material) else { return false };
        let a = m.attrs;
        let n = impact.normal.normalize_or_zero();
        if n == Vec3::ZERO {
            return false;
        }
        // Turned about the normal at random: across it, a random direction off the normal.
        let random = loop {
            let z = stream.float(0.0, 1.0) * 2.0 - 1.0;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let phi = stream.float(0.0, 1.0) * std::f32::consts::TAU;
            let v = Vec3::new(r * phi.cos(), r * phi.sin(), z);
            if v.dot(n).abs() <= 0.99 {
                break v;
            }
        };
        let right = n.cross(random).normalize();
        let up = n.cross(right);
        let (mut width, mut height) = (a.width, a.height);
        if a.size_variance > 0.0 {
            let r = stream.float(-a.size_variance, a.size_variance);
            width = (width + r).max(0.0);
            height = (height + r).max(0.0);
        }
        if a.height_variance > 0.0 {
            height = (height + stream.float(-a.height_variance, a.height_variance)).max(0.0);
        }
        let mut depth = a.depth;
        if a.depth_variance > 0.0 {
            depth = (depth + stream.float(-a.depth_variance, a.depth_variance)).max(0.0);
        }
        // Grown toward `r_decals_distance_scale` placed far from the local player.
        if a.box_growth > 1.0
            && let Some(player) = impact.player
        {
            let d = impact.at.distance(player);
            let scale = if d >= DISTANCE_SCALE_END { DISTANCE_SCALE } else if d > DISTANCE_SCALE_START { 1.0 + (d - DISTANCE_SCALE_START) * (DISTANCE_SCALE - 1.0) / (DISTANCE_SCALE_END - DISTANCE_SCALE_START) } else { 1.0 };
            width *= scale;
            height *= scale;
        }
        let centre = impact.at + n * (a.depth_offset + depth * 0.5 + ADDITIONAL_OFFSET);
        // The box as wide and tall as the decal times its growth (`sub_18036A650`: the axes by
        // the decal's +232, the material's growth): the program draws the decal over the box's
        // middle near the eye (one over the growth of it) and over more of it farther off.
        let (x, y, z) = (right * (width * a.box_growth), up * (height * a.box_growth), n * depth);
        let rows = [[x.x, y.x, z.x, centre.x], [x.y, y.y, z.y, centre.y], [x.z, y.z, z.z, centre.z]];
        let lightmap = impact.lightmap.filter(|_| m.lightmap);
        let flags = if lightmap.is_some() { LIGHTMAPPED } else { 0 };
        drop(library);
        let mut placed = self.placed.lock().unwrap_or_else(PoisonError::into_inner);
        if placed.len() >= MAX {
            placed.remove(0);
        }
        placed.push(Placed { material, rows, created: impact.time, lightmap: lightmap.unwrap_or([0.0; 2]), flags });
        true
    }

    /// The decals of this frame (at `camera`'s time, seen from its eye): the faded gone, the
    /// rest's rows by material.
    pub(super) fn frame(&self, camera: &Camera) {
        let library = self.library.lock().unwrap_or_else(PoisonError::into_inner);
        let mut placed = self.placed.lock().unwrap_or_else(PoisonError::into_inner);
        let fade = |p: &Placed| {
            let a = library.materials.get(p.material).map(|m| m.attrs);
            a.filter(|a| a.fade_start > 0.0).map_or(1.0, |a| 1.0 - (((camera.time - p.created) as f32 - a.fade_start) / a.fade_duration.max(1e-3)).clamp(0.0, 1.0))
        };
        placed.retain(|p| fade(p) > 0.0);
        let mut frame = self.frame.lock().unwrap_or_else(PoisonError::into_inner);
        let Frame { rows, runs, order, zoom } = &mut *frame;
        rows.clear();
        runs.clear();
        // The view's field of view over its default (90° across a 4:3 screen).
        let tan_half = 1.0 / camera.view_proj.row(1).truncate().length().max(1e-6);
        *zoom = 2.0 * (tan_half * 4.0 / 3.0).atan() / std::f32::consts::FRAC_PI_2;
        let eye = camera.eye;
        let inside = |rows: &[[f32; 4]; 3]| {
            let centre = Vec3::new(rows[0][3], rows[1][3], rows[2][3]);
            (0..3).all(|k| {
                let axis = Vec3::new(rows[0][k], rows[1][k], rows[2][k]);
                let len = axis.length();
                len > 0.0 && (eye - centre).dot(axis / len).abs() < len * 0.5 + INSIDE_MARGIN
            })
        };
        // The decals placed, then what is thrown onto the world this frame (the fewer rows the
        // buffer holds going to the placed, the oldest of which are the first).
        let thrown = self.thrown.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = MAX.saturating_sub(thrown.len().min(MAX));
        let skip = placed.len().saturating_sub(kept);
        let all: Vec<(usize, Row)> = placed[skip..]
            .iter()
            .map(|p| (p.material, Row { rows: p.rows, tint: [1.0, 1.0, 1.0, fade(p)], lightmap: p.lightmap, flags: p.flags, age: (camera.time - p.created) as f32 }))
            .chain(thrown.iter().take(MAX).map(|t| (t.material, Row { rows: t.rows, tint: t.tint, lightmap: [0.0; 2], flags: 0, age: t.age })))
            .collect();
        order.clear();
        order.extend(all.iter().enumerate().map(|(i, (material, row))| (inside(&row.rows), *material, i)));
        order.sort_unstable();
        for &(within, material, i) in order.iter() {
            let start = rows.len() as u32;
            rows.push(all[i].1);
            match runs.last_mut() {
                Some((m, range, false)) if *m == material && !within => range.end = start + 1,
                _ => runs.push((material, start..start + 1, within)),
            }
        }
    }

    /// Forgets every decal placed.
    pub(super) fn clear(&self) {
        self.placed.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

/// A projected-decal material: its constants, colour, normal, occlusion (R) and metalness (G),
/// height textures; its decal attributes; whether it samples the lightmap.
struct Material {
    params: Params,
    textures: [Texture; 4],
    attrs: Attributes,
    lightmap: bool,
}

/// Material `path` as csgo_projected_decals draws it; `None` for another shader or features
/// not ported (triplanar mapping, sheets, blend modes but the first). Its alpha
/// mode 1 (`S_ALPHA_MODE`): the decal's own alpha is added to the texture's, scaled and biased
/// by `g_vAlphaCutoffScaleAndBias`, in place of multiplying it.
fn material(uploader: &Uploader, shader: &vfx::Shader, path: &str) -> Option<Material> {
    let m = read_resource(uploader.vpk, path).and_then(|r| Vmat::parse(&r)).map_err(|e| log::warn!("CS2 decal material {path}: {e}")).ok()?;
    if m.shader.trim_end_matches(".vfx") != "csgo_projected_decals" {
        return None;
    }
    let int = |name: &str| feature(&m, name);
    if ["F_TRIPLANAR_MAPPING", "F_USE_SHEETS", "F_BLEND_MODE", "F_DETAIL_TEXTURE"].iter().any(|f| int(f) != 0) || int("F_ALPHA_MODE") > 1 {
        return None;
    }
    let v = Values::new(shader, &m, uploader.vpk)?;
    let mut flags = 0;
    for (name, flag) in [("F_CUTOFF_ANGLE", CUTOFF_ANGLE), ("F_NORMAL_MAP", NORMAL_MAP), ("F_PARALLAX", PARALLAX), ("F_SPECULAR_DIRECT", SPECULAR_DIRECT), ("F_SPECULAR_INDIRECT", SPECULAR_INDIRECT), ("F_BLOOD_AGING", BLOOD_AGING)] {
        if int(name) != 0 {
            flags |= flag;
        }
    }
    if int("F_ALPHA_MODE") == 1 {
        flags |= ALPHA_CUTOFF;
    }
    if v.on("g_bFogEnabled") {
        flags |= FOG;
    }
    if v.on("bAutomaticPBRColorFitting") {
        flags |= PBR_COLOR_FITTING;
    }
    let cutoff = v.four("g_vCutoffBiasScale");
    let alpha = v.four("g_vAlphaCutoffScaleAndBias");
    let params = Params {
        surface: [cutoff[0], cutoff[1], v.one("g_flDecalBoxGrowth"), v.one("g_flHeightMapScale")],
        modes: [v.one("g_nMinSamples") as i32, v.one("g_nMaxSamples") as i32, v.one("g_nLODThreshold") as i32, flags],
        levels: [v.four("g_vAlbedoLevels"), v.four("g_vDarkMetallicAlbedoLevels"), v.four("g_vMetallicAlbedoLevels")],
        alpha: [alpha[0], alpha[1], v.one("g_flDecalAgeTimer"), 0.0],
    };
    let tex = |name: &str, srgb: bool, fallback: [u8; 4]| m.textures.iter().find(|(k, _)| k == name).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb });
    Some(Material {
        params,
        textures: [tex("g_tColor", true, [255; 4]), tex("g_tNormal", false, [128, 128, 255, 255]), tex("g_tAmbientOcclusion", false, [255, 0, 0, 0]), tex("g_tHeight", false, [255; 4])],
        attrs: Attributes::of(&m, params.surface[2]),
        lightmap: int("F_SAMPLE_LIGHTMAP") != 0,
    })
}

/// A frame's draw of the decals over the frame's depth.
pub(super) struct DecalDraw {
    pub(super) gpu: Arc<Gpu>,
    pub(super) decals: Arc<Decals>,
}

impl std::fmt::Debug for DecalDraw {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecalDraw").finish_non_exhaustive()
    }
}

impl Draw for DecalDraw {
    fn upload(&self, write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {
        let frame = self.decals.frame.lock().unwrap_or_else(PoisonError::into_inner);
        if !frame.rows.is_empty() {
            write(&self.decals.rows, 0, bytemuck::cast_slice(&frame.rows));
        }
        write(&self.decals.view, 0, bytemuck::cast_slice(&[frame.zoom, self.decals.samples as f32, 0.0, 0.0]));
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let d = &*self.decals;
        let frame = d.frame.lock().unwrap_or_else(PoisonError::into_inner);
        let depth = d.depth.lock().unwrap_or_else(PoisonError::into_inner);
        let (Some((_, view)), false) = (depth.as_ref(), frame.runs.is_empty()) else { return };
        let library = d.library.lock().unwrap_or_else(PoisonError::into_inner);
        pass.set_bind_group(0, &self.gpu.frame_group, &[]);
        pass.set_bind_group(2, &self.gpu.shadows.group(), &[]);
        pass.set_bind_group(3, view, &[]);
        pass.set_vertex_buffer(0, d.corners.slice(..));
        pass.set_vertex_buffer(1, d.rows.slice(..));
        pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint16);
        for (material, range, inside) in &frame.runs {
            let Some(m) = library.materials.get(*material) else { continue };
            pass.set_pipeline(&d.pipelines[usize::from(*inside)]);
            pass.set_bind_group(1, &m.group, &[]);
            pass.draw_indexed(0..36, 0, range.clone());
        }
    }

    /// With no decal to draw, the frame's pass goes on unbroken.
    fn reads_depth(&self) -> bool {
        !self.decals.frame.lock().unwrap_or_else(PoisonError::into_inner).runs.is_empty()
    }

    fn depth(&self, depth: &wgpu::TextureView) {
        let d = &*self.decals;
        let mut held = d.depth.lock().unwrap_or_else(PoisonError::into_inner);
        if held.as_ref().is_some_and(|(view, _)| view == depth) {
            return;
        }
        let group = self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 decal view"),
            layout: &d.view_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(depth) }, wgpu::BindGroupEntry { binding: 1, resource: d.view.as_entire_binding() }],
        });
        *held = Some((depth.clone(), group));
    }
}
