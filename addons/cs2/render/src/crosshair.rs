//! CS2's crosshair, drawn by its own program: client.dll's "CSGOCrosshair" layer
//! (`sub_1811CE970`) and the settings' preview panel (`CCSGO_CrosshairPreview`,
//! `sub_180D962C0`) draw `materials/dev/csgo_crosshair.vmat` (`csgo_crosshair.vfx`, the installed
//! CS2's program) over the shapes the layout put in a `CrosshairParamBuffer_t` ([`Params`]):
//! rectangles, rings, rings cut into quarters, the grenade throw's numerals and the friendly-fire
//! icon, each with its outline. The program keeps, per pixel, the strongest of the shapes'
//! fills and of their outlines and lays the fill over the outline (premultiplied light); the
//! icon's light adds under them.
//!
//! The layer cuts the shapes' box into tiles of `r_csgo_crosshair_tile_size` pixels (128) from
//! the viewport's corner, each a quad carrying the bits of the shapes whose boxes
//! (`sub_181201150`) reach into it (`CCsgoCrosshairTileRenderer`). The program's blend is
//! `mboitfinal`'s (its `blendStateDesc`): its light ONE over what is there by INV_SRC_ALPHA;
//! drawn here into targets of their own, its alpha is laid the same way.

use crate::vfx::bind::Sources;
use crate::vfx::textures::Textures;
use crate::vfx::{Combos, Library, Pipe, Samplers, Target};

/// The program and its only combos.
const SHADER: &str = "csgo_crosshair";
const COMBOS: Combos = Combos { vs: (0, 0), ps: (0, 0) };
/// The material naming the textures the program reads.
const MATERIAL: &str = "materials/dev/csgo_crosshair.vmat";
/// The shapes a buffer holds.
pub const ITEMS: usize = 64;
/// `CrosshairParamBuffer_t`: the shapes, then the offset taken off the pixels' positions (8
/// bytes) and the count (4), padded.
const BUFFER: usize = 4112;
const OFFSET: usize = ITEMS * 64;
const COUNT: usize = OFFSET + 8;
/// `r_csgo_crosshair_tile_size`'s default.
pub const TILE: i32 = 128;
/// The tiles one draw may take.
const MAX_TILES: usize = 1024;

/// A shape's kind (`CrosshairParamBuffer_t` item `+20`).
pub mod kind {
    /// A rectangle of whole pixels, its outline a band around it.
    pub const RECT: u32 = 0;
    /// A ring, its edges smoothed.
    pub const CIRCLE: u32 = 1;
    /// A ring cut into four quarters, the cuts on the diagonals.
    pub const QUAD: u32 = 2;
    /// A numeral of `grenade_crosshair_numerals` over the rectangle.
    pub const GLYPH: u32 = 3;
    /// `friendly_crosshair_icon` over the rectangle, its light added.
    pub const FRIENDLY: u32 = 4;
}

/// One shape (64 bytes, as the program's buffer lays it out).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Item {
    /// A rectangle's first and last pixels (`x0 y0 x1 y1`, both inside); a ring's centre, outer
    /// radius and width.
    pub area: [f32; 4],
    /// A quad ring's cuts (radians, each); a numeral's glyph (0–9, then the atlas's others).
    pub param: f32,
    pub kind: u32,
    /// How far the outline reaches out: before the shape and after it (a rectangle's left and
    /// top, its right and bottom), or a ring's at its top left and its bottom right.
    pub outline: [f32; 2],
    /// The fill's and the outline's linear colour and alpha.
    pub fill: [f32; 4],
    pub edge: [f32; 4],
}

impl Item {
    /// `sub_181201150`: the pixels the shape may touch, `x0 y0 x1 y1` (the ends past them).
    pub fn bounds(&self) -> [i32; 4] {
        let [x0, y0, x1, y1] = self.area;
        let (min, max) = match self.kind {
            kind::CIRCLE | kind::QUAD => {
                let reach = self.outline[0].max(self.outline[1]) + x1;
                ([x0 - reach, y0 - reach], [x0 + reach, y0 + reach])
            }
            kind::GLYPH | kind::FRIENDLY => ([x0, y0], [x1, y1]),
            _ => ([x0 - self.outline[0], y0 - self.outline[0]], [x1 + self.outline[1], y1 + self.outline[1]]),
        };
        [min[0].floor() as i32 - 1, min[1].floor() as i32 - 1, max[0].ceil() as i32 + 2, max[1].ceil() as i32 + 2]
    }
}

/// The shapes of a crosshair, in the order drawn (the first 64).
#[derive(Debug, Clone, PartialEq)]
pub struct Params {
    items: [Item; ITEMS],
    count: usize,
}

impl Default for Params {
    fn default() -> Self {
        Params { items: [Item::default(); ITEMS], count: 0 }
    }
}

impl Params {
    /// Adds a shape; past the 64th none is added (as the layout's adders do).
    pub fn push(&mut self, item: Item) {
        if let Some(slot) = self.items.get_mut(self.count) {
            *slot = item;
            self.count += 1;
        }
    }

    pub fn clear(&mut self) {
        self.count = 0;
    }

    pub fn items(&self) -> &[Item] {
        &self.items[..self.count]
    }

    /// The pixels all the shapes may touch, `x0 y0 x1 y1` (the ends past them); `None` without
    /// shapes.
    pub fn bounds(&self) -> Option<[i32; 4]> {
        self.items().iter().map(Item::bounds).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
    }

    /// The buffer as the program reads it: `offset` is taken off a target pixel's position to
    /// give the crosshair's.
    fn write(&self, offset: [f32; 2], out: &mut [u8; BUFFER]) {
        out.fill(0);
        out[..self.count * 64].copy_from_slice(bytemuck::cast_slice(self.items()));
        out[OFFSET..OFFSET + 4].copy_from_slice(&offset[0].to_le_bytes());
        out[OFFSET + 4..OFFSET + 8].copy_from_slice(&offset[1].to_le_bytes());
        out[COUNT..COUNT + 4].copy_from_slice(&(self.count as u32).to_le_bytes());
    }
}

/// A tile's corner: its position (the program's `vPositionSs`: the target's clip space, y
/// down) and its shapes' bits (`nPrimMaskLo`, `nPrimMaskHi`).
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    position: [f32; 3],
    mask: [u32; 2],
}

/// The tiles' two triangles, by corner (`x0 y0`, `x1 y0`, `x0 y1`, `x1 y1`).
const CORNERS: [usize; 6] = [0, 1, 2, 2, 1, 3];

/// The program built for a target format, with its buffers: one crosshair drawn per
/// submission.
pub struct Pass {
    pipe: Pipe,
    groups: Vec<wgpu::BindGroup>,
    buffer: wgpu::Buffer,
    vertices: wgpu::Buffer,
    /// What [`Pass::prepare`] put: the vertices, the bytes and each tile's bits.
    staging: Vec<Vertex>,
    bytes: Box<[u8; BUFFER]>,
    masks: Vec<u64>,
    count: u32,
}

impl std::fmt::Debug for Pass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "crosshair::Pass({} vertices)", self.count)
    }
}

impl Pass {
    /// The program into targets of `format`; `None` (logged) when the installed CS2's program
    /// or its material cannot be read.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Option<Pass> {
        let mut library = Library::new();
        let shader = library.shader(SHADER)?;
        let target = Target {
            format: Some(format),
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write: wgpu::ColorWrites::ALL,
            extra: Vec::new(),
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull: None,
            depth: None,
            samples: 1,
            encode: false,
            unfilterable: &[],
        };
        // The position (three floats), then the two masks, by their locations.
        let vertex = |inputs: &[cs2_assets::spirv::Input]| {
            let mut sorted: Vec<&cs2_assets::spirv::Input> = inputs.iter().collect();
            sorted.sort_by_key(|i| i.location);
            let attributes = sorted
                .iter()
                .enumerate()
                .map(|(k, i)| match k {
                    0 => wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: i.location },
                    1 => wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 12, shader_location: i.location },
                    _ => wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 16, shader_location: i.location },
                })
                .collect();
            vec![(size_of::<Vertex>() as u64, wgpu::VertexStepMode::Vertex, attributes)]
        };
        let pipe = Pipe::build(device, &library, SHADER, &shader, COMBOS, vertex, &target).map_err(|e| log::warn!("CS2 crosshair shader: {e}")).ok()?;
        // Its one block: the shapes.
        let at = pipe.ps.reflection.bindings.iter().find_map(|b| match &b.kind {
            cs2_assets::spirv::BindingKind::Uniform { .. } => pipe.block(b.set, b.binding).filter(|(size, _)| *size as usize >= COUNT).map(|_| (b.set, b.binding)),
            _ => None,
        });
        let Some(at) = at else {
            log::warn!("CS2 crosshair shader: no CrosshairParamBuffer_t");
            return None;
        };
        let vpk = cs2_assets::package().map_err(|e| log::warn!("CS2 crosshair: {e}")).ok()?;
        let material = cs2_assets::read_resource(&vpk, MATERIAL).and_then(|r| cs2_assets::Material::parse(&r)).map_err(|e| log::warn!("CS2 crosshair: {MATERIAL}: {e}")).ok()?;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("cs2 crosshair shapes"), size: BUFFER as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cs2 crosshair tiles"),
            size: (MAX_TILES * CORNERS.len() * size_of::<Vertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let values = [shader.vs.values(&[], &[]), shader.ps.values(&[], &[])];
        let mut textures = Textures::new(device);
        let blocks = |set: u32, binding: u32| ((set, binding) == at).then(|| buffer.clone());
        let mut texture = |v: &cs2_assets::vcs::Variable, _cube: bool| {
            let (_, path) = material.textures.iter().find(|(name, _)| *name == v.name)?;
            textures.get(device, queue, &vpk, path, v.srgb_read)
        };
        let mut solid_textures = Textures::new(device);
        let mut solid = |rgba: [u8; 4], _cube: bool| solid_textures.solid(device, queue, rgba, false);
        let groups = pipe.bind_groups(device, &mut Samplers::default(), Sources { programs: [(&shader.vs, &values[0]), (&shader.ps, &values[1])], blocks: &blocks, texture: &mut texture, solid: &mut solid });
        Some(Pass { pipe, groups, buffer, vertices, staging: Vec::with_capacity(MAX_TILES * CORNERS.len()), bytes: Box::new([0; BUFFER]), masks: Vec::new(), count: 0 })
    }

    /// Puts `params` for a target of `size` pixels whose pixel (0, 0) is the crosshair's point
    /// `origin`, drawn within `clip` (the crosshair's pixels `x0 y0 x1 y1`, the ends past it;
    /// the tiles from its corner): what [`Pass::draw`] draws. The box drawn, in the crosshair's
    /// pixels; `None` when nothing shows.
    pub fn prepare(&mut self, queue: &wgpu::Queue, params: &Params, size: (u32, u32), origin: [i32; 2], clip: [i32; 4]) -> Option<[i32; 4]> {
        self.count = 0;
        self.staging.clear();
        let [x0, y0, x1, y1] = params.bounds()?;
        // What the target holds, within the clip.
        let view = [clip[0].max(origin[0]), clip[1].max(origin[1]), clip[2].min(origin[0] + size.0 as i32), clip[3].min(origin[1] + size.1 as i32)];
        let area = [x0.max(view[0]), y0.max(view[1]), x1.min(view[2]), y1.min(view[3])];
        if area[0] >= area[2] || area[1] >= area[3] {
            return None;
        }
        // The tiles over the area, from the clip's corner, and the shapes reaching each.
        let tile = |v: i32, from: i32| (v - from).div_euclid(TILE);
        let (tx0, ty0, tx1, ty1) = (tile(area[0], clip[0]), tile(area[1], clip[1]), tile(area[2] - 1, clip[0]), tile(area[3] - 1, clip[1]));
        let columns = (tx1 - tx0 + 1) as usize;
        self.masks.clear();
        self.masks.resize(columns * (ty1 - ty0 + 1) as usize, 0);
        for (k, item) in params.items().iter().enumerate() {
            let b = item.bounds();
            let b = [b[0].max(area[0]), b[1].max(area[1]), b[2].min(area[2]), b[3].min(area[3])];
            if b[0] >= b[2] || b[1] >= b[3] {
                continue;
            }
            for ty in tile(b[1], clip[1])..=tile(b[3] - 1, clip[1]) {
                for tx in tile(b[0], clip[0])..=tile(b[2] - 1, clip[0]) {
                    self.masks[(ty - ty0) as usize * columns + (tx - tx0) as usize] |= 1u64 << k;
                }
            }
        }
        let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
        for (n, &mask) in self.masks.iter().enumerate() {
            if mask == 0 || self.staging.len() + CORNERS.len() > self.staging.capacity() {
                continue;
            }
            let (tx, ty) = (tx0 + (n % columns) as i32, ty0 + (n / columns) as i32);
            let r = [
                (clip[0] + tx * TILE).max(area[0]),
                (clip[1] + ty * TILE).max(area[1]),
                (clip[0] + (tx + 1) * TILE).min(area[2]),
                (clip[1] + (ty + 1) * TILE).min(area[3]),
            ];
            let at = |x: i32, y: i32| [2.0 * (x - origin[0]) as f32 / w - 1.0, 2.0 * (y - origin[1]) as f32 / h - 1.0, 0.0];
            let corners = [at(r[0], r[1]), at(r[2], r[1]), at(r[0], r[3]), at(r[2], r[3])];
            let mask = [mask as u32, (mask >> 32) as u32];
            self.staging.extend(CORNERS.iter().map(|&c| Vertex { position: corners[c], mask }));
        }
        if self.staging.is_empty() {
            return None;
        }
        params.write([-origin[0] as f32, -origin[1] as f32], &mut self.bytes);
        queue.write_buffer(&self.buffer, 0, &self.bytes[..]);
        queue.write_buffer(&self.vertices, 0, bytemuck::cast_slice(&self.staging));
        self.count = self.staging.len() as u32;
        Some(area)
    }

    /// Draws what [`Pass::prepare`] put, into the pass's target (its viewport the whole target).
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipe.pipeline);
        for (i, g) in self.groups.iter().enumerate() {
            pass.set_bind_group(i as u32, g, &[]);
        }
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(0..self.count, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(area: [f32; 4], outline: [f32; 2]) -> Item {
        Item { area, kind: kind::RECT, outline, ..Item::default() }
    }

    #[test]
    fn a_rectangles_box_takes_in_its_outline_and_a_margin() {
        assert_eq!(rect([10.0, 20.0, 13.0, 21.0], [1.0, 0.0]).bounds(), [8, 18, 15, 23]);
    }

    #[test]
    fn a_rings_box_reaches_its_radius_and_widest_outline_from_its_centre() {
        let ring = Item { area: [99.5, 99.5, 6.0, 2.0], kind: kind::CIRCLE, outline: [1.0, 0.0], ..Item::default() };
        assert_eq!(ring.bounds(), [91, 91, 109, 109]);
    }

    #[test]
    fn past_the_sixty_fourth_shape_none_is_kept() {
        let mut p = Params::default();
        for k in 0..70 {
            p.push(rect([k as f32, 0.0, k as f32, 0.0], [0.0; 2]));
        }
        assert_eq!(p.items().len(), ITEMS);
        assert_eq!(p.items()[63].area[0], 63.0);
    }
}
