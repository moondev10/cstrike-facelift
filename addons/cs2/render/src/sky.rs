//! CS2's skies, drawn by CS2's own sky shader (`sky.vfx`, read from the installed CS2) with the
//! sky material's own constants, cube and sampler: as CS2 draws them, a cube around the eye (and
//! a mirrored eye's) each frame, into a texture of their light the size of the screen.

use std::sync::Arc;

use cs2_assets::spirv::Member;
use cs2_assets::{Material, Vpk, read_resource};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::vfx::bind::Sources;
use crate::vfx::textures::Textures;
use crate::vfx::{Combos, Library, Pipe, Samplers, Target};

/// `PerViewConstantBuffer_t` as far as the sky's vertex shader reads it: its size and fields
/// (byte offsets).
const VIEW: usize = 0x1d0;
mod view {
    /// The world to clip space, by columns.
    pub const WORLD_TO_CLIP: usize = 0;
    /// What the sky's object space is scaled by to the world: the two add up.
    pub const SKY_SCALE: usize = 376;
    pub const SKY_SCALE_2: usize = 380;
    /// Added to the sky's world position before the projection.
    pub const SKY_OFFSET: usize = 384;
    pub const CAMERA: usize = 416;
}
/// Where the view block sits.
const VIEW_SET: u32 = 0;
const VIEW_BINDING: u32 = 1;
/// The sky's world-to-object rotation, which the scene sets (`env_sky`'s angles).
const SKY_TO_OBJECT: &str = "g_matSkyWsToOs";
/// The light the sky's texture holds goes out as this.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The cube the sky is drawn on: its half size in units (well past the near plane), and its
/// corners (object space: from the eye), three a triangle.
const CUBE_SIZE: f32 = 32.0;
const CUBE: [[f32; 4]; 36] = {
    let mut out = [[0.0; 4]; 36];
    // Each face: its axis, its side, the other two axes.
    let faces = [(0, 1.0, 1, 2), (0, -1.0, 1, 2), (1, 1.0, 0, 2), (1, -1.0, 0, 2), (2, 1.0, 0, 1), (2, -1.0, 0, 1)];
    let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let mut f = 0;
    while f < 6 {
        let (axis, side, u, v) = faces[f];
        let mut c = 0;
        while c < 6 {
            let mut p = [0.0, 0.0, 0.0, 1.0];
            p[axis] = side;
            p[u] = corners[c].0;
            p[v] = corners[c].1;
            out[f * 6 + c] = p;
            c += 1;
        }
        f += 1;
    }
    out
};

/// One view the sky is drawn for: its view block, the groups binding it.
struct Seen {
    view: wgpu::Buffer,
    groups: Vec<wgpu::BindGroup>,
}

/// A CS2 sky ready to draw.
pub struct Skybox {
    pub material: String,
    pipe: Pipe,
    view_layout: (u32, Vec<Member>),
    /// The frame's view and the water mirror's.
    seen: [Seen; 2],
    /// [`CUBE`]'s corners.
    cube: wgpu::Buffer,
}

/// A material's parameters as the shader's expressions read them.
fn params(m: &Material) -> Vec<(String, [f32; 4])> {
    let mut out: Vec<(String, [f32; 4])> = m.floats.iter().map(|(k, v)| (k.clone(), [*v, 0.0, 0.0, 0.0])).collect();
    out.extend(m.vectors.iter().cloned());
    out.extend(m.ints.iter().map(|(k, v)| (k.clone(), [*v as f32, 0.0, 0.0, 0.0])));
    out
}

/// What one frame draws of a sky: its view blocks (CS2's layout), the frame's and the mirror's.
pub struct Frame {
    pub view: [Vec<u8>; 2],
}

impl Skybox {
    /// Sky `material` (a `sky.vfx` material: a map's `env_sky`'s, one of CS2's skies), its sky
    /// cube `cube` in place of its own when given; `None` (logged) when it cannot be drawn.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, cs2: &mut Cs2, material: &str, cube: Option<&wgpu::TextureView>) -> Option<Skybox> {
        let mat = read_resource(&cs2.vpk, material).and_then(|r| Material::parse(&r)).map_err(|e| log::warn!("CS2 sky {material}: {e}")).ok()?;
        let shader = cs2.library.shader("sky")?;
        let features: Vec<i64> = shader.features.combos.iter().map(|f| mat.int(&f.name).unwrap_or(0)).collect();
        let (vs, ps) = (shader.vs.combo(&features)?, shader.ps.combo(&features)?);
        // The plain sky: no fog.
        let combos = Combos { vs: (vs, 0), ps: (ps, shader.ps.dynamic_combo(ps, &[])?) };
        let target = Target { format: Some(FORMAT), blend: None, write: wgpu::ColorWrites::ALL, extra: Vec::new(), topology: wgpu::PrimitiveTopology::TriangleList, cull: None, depth: None, samples: 1, encode: false, unfilterable: &[] };
        let vertex = |_: &[cs2_assets::spirv::Input]| vec![(16, wgpu::VertexStepMode::Vertex, vec![wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 0, shader_location: 0 }])];
        let pipe = Pipe::build(device, &cs2.library, "sky", &shader, combos, vertex, &target).map_err(|e| log::warn!("CS2 sky shader: {e}")).ok()?;
        // A cube of the caller's is shown as it is: none of the material's tint or exposure bias.
        let params: Vec<(String, [f32; 4])> = params(&mat).into_iter().filter(|(k, _)| cube.is_none() || !(k.contains("Tint") || k.contains("Exposure") || k.contains("Brightness"))).collect();
        let mut values = [shader.vs.values(&params, &features), shader.ps.values(&params, &features)];
        // The sky entity's orientation (`env_sky` sets it; the world's own axes here).
        for (program, values) in [&shader.vs, &shader.ps].into_iter().zip(values.iter_mut()) {
            if let Some(k) = program.variables.iter().position(|v| v.name == SKY_TO_OBJECT)
                && let Some(v) = values.get_mut(k)
            {
                *v = Mat4::IDENTITY.to_cols_array();
            }
        }
        let (size, members) = pipe.block(VIEW_SET, VIEW_BINDING).map(|(s, m)| (s, m.to_vec()))?;
        let mut seen = Vec::new();
        for label in ["cs2 sky view", "cs2 sky mirrored view"] {
            let view = device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: u64::from(size), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let blocks = |set: u32, binding: u32| (set == VIEW_SET && binding == VIEW_BINDING).then(|| view.clone());
            let (vpk, textures) = (&cs2.vpk, &mut cs2.textures);
            let mut solid_textures = Textures::new(device);
            let mut texture = |v: &cs2_assets::vcs::Variable, _cube: bool| match cube.filter(|_| v.name == "g_tSkyTexture") {
                Some(c) => Some(c.clone()),
                None => mat.texture(&v.name).and_then(|path| textures.get(device, queue, vpk, path, v.srgb_read)),
            };
            let mut solid = |rgba: [u8; 4], cube: bool| if cube { solid_textures.solid_cube(device, queue, rgba) } else { solid_textures.solid(device, queue, rgba, false) };
            let groups = pipe.bind_groups(
                device,
                &mut cs2.samplers,
                Sources { programs: [(&shader.vs, &values[0]), (&shader.ps, &values[1])], blocks: &blocks, texture: &mut texture, solid: &mut solid },
            );
            seen.push(Seen { view, groups });
        }
        let seen: [Seen; 2] = seen.try_into().ok()?;
        let cube = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 sky cube"), contents: bytemuck::cast_slice(&CUBE), usage: wgpu::BufferUsages::VERTEX });
        log::info!("CS2 sky {material}");
        Some(Skybox { material: material.to_owned(), pipe, view_layout: (size, members), seen, cube })
    }

    /// The frame's view and a mirrored view (a water's; each its projection and eye) as the
    /// sky's shaders take them.
    pub fn frame(&self, views: [(Mat4, Vec3); 2]) -> Frame {
        let one = |(world_to_clip, eye): (Mat4, Vec3)| {
            let mut block = vec![0u8; VIEW];
            let mut put = |at: usize, values: &[f32]| {
                for (k, v) in values.iter().enumerate() {
                    block[at + 4 * k..at + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
                }
            };
            // Its Y down: the shader's Vulkan output flips it.
            put(view::WORLD_TO_CLIP, &(Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0)) * world_to_clip).to_cols_array());
            // The cube's corners from the eye, scaled to its size, around the eye.
            put(view::SKY_SCALE, &[CUBE_SIZE]);
            put(view::SKY_SCALE_2, &[0.0]);
            put(view::SKY_OFFSET, &[0.0; 4]);
            put(view::CAMERA, &eye.to_array());
            let (size, members) = &self.view_layout;
            crate::vfx::aligned_block(*size, members, &block)
        };
        Frame { view: [one(views[0]), one(views[1])] }
    }

    /// `frame`'s writes.
    pub fn upload(&self, frame: &Frame, write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {
        for (seen, view) in self.seen.iter().zip(&frame.view) {
            write(&seen.view, 0, view);
        }
    }

    /// The sky's light seen from view `k` (0 the frame's, 1 the mirrored) into `target`.
    pub fn draw(&self, encoder: &mut wgpu::CommandEncoder, k: usize, target: &wgpu::TextureView) {
        let Some(seen) = self.seen.get(k) else { return };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cs2 sky"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipe.pipeline);
        for (i, g) in seen.groups.iter().enumerate() {
            pass.set_bind_group(i as u32, g, &[]);
        }
        pass.set_vertex_buffer(0, self.cube.slice(..));
        pass.draw(0..CUBE.len() as u32, 0..1);
    }
}

/// What CS2's skies are read and drawn with: the installed CS2's package and shaders, its
/// textures as uploaded, its samplers.
pub struct Cs2 {
    pub vpk: Arc<Vpk>,
    pub library: Library,
    pub textures: Textures,
    pub samplers: Samplers,
}

impl Cs2 {
    /// The installed CS2's; `None` (logged) without it.
    pub fn open(device: &wgpu::Device) -> Option<Cs2> {
        let vpk = cs2_assets::package().map_err(|e| log::warn!("CS2 skies: {e}")).ok()?;
        Some(Cs2 { vpk, library: Library::new(), textures: Textures::new(device), samplers: Samplers::default() })
    }
}
