//! A GoldSrc map's light styles over its baked light: the engine splits a face's light by the
//! styles it goes with (lamps that flicker, pulse, are switched) and shows their sum by the
//! frame's values. The bake holds them all at normal; what a luxel's light becomes under other
//! values is told by what the engine shows there then against what it shows at normal
//! ([`relit`]), and the lightmap's texels of the faces a changed value lights are drawn so on
//! the GPU before the frame (`relight.wgsl`): nothing is worked out per face on the frame's
//! thread, and the map's shaders read their one lightmap as ever.

use std::ops::Range;
use std::sync::{Mutex, PoisonError};

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use wgpu::util::DeviceExt;

use super::dlights::LightCurve;

/// The engine's light styles (`MAX_LIGHTSTYLES`), and the most a face has.
pub const STYLES: usize = 64;
const FACE_STYLES: usize = 4;
/// A style's place past a face's last.
pub const NO_STYLE: u8 = 255;

/// The luminance of [`relit`]'s light under which a luxel shows none of its own [INFERENCE].
const LEAST: f32 = 1e-5;
/// The most a luxel brightens (a style's brightest, twice its normal, is some six times the
/// light) [INFERENCE].
const MOST: f32 = 8.0;

pub(super) fn luminance(c: Vec3) -> f32 {
    c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// A light `light` baked where the engine shows `was` with every style at normal, where it now
/// shows `now` (linear): as much brighter or darker, its colour turned to the engine's own as far
/// as the bake took it from there (by the square of how coloured it is, as the bake does
/// [INFERENCE]); no darker than its share `open`, which no lamp gives. That share, and the light
/// where the engine shows nothing at normal, go by `plain`: what is left of style 0's.
pub fn relit(light: Vec3, open: f32, was: Vec3, now: Vec3, plain: f32) -> Vec3 {
    let (before, after) = (luminance(was), luminance(now));
    let ratio = ((after + LEAST * plain) / (before + LEAST)).min(MOST);
    let coloured = 1.0 - was.min_element() / was.max_element().max(LEAST);
    let turned = (now - was * (after / before.max(LEAST))) * (luminance(light) / before.max(LEAST)).min(MOST) * (coloured * coloured);
    let (lit, least) = ((light * ratio + turned).max(Vec3::ZERO), light * (open * plain));
    if luminance(lit) < luminance(least) { least } else { lit }
}

/// A lit face: its lightmap's corner and size in the atlas, its styles ([`NO_STYLE`] past the
/// last).
#[derive(Debug, Clone, Copy)]
pub struct StyledFace {
    pub texel: (u32, u32),
    pub size: (u32, u32),
    pub styles: [u8; FACE_STYLES],
}

/// A map's light by its styles ([`super::Map::set_styled`]); the baked light's alpha is the share
/// of it no lamp gives ([`relit`]'s `open`).
pub struct Styled {
    pub faces: Vec<StyledFace>,
    /// The samples (RGBA8 over the atlas, the alpha unused) of the faces' first styles, of
    /// their second, …: as many as the most a face has.
    pub samples: Vec<Vec<u8>>,
    /// The level ([`LightCurve`]) of a sample of 1 at a style's normal.
    pub step: f32,
}

/// The styles' values: 1 their normal; what is left of style 0's light around where the engine
/// shows none of its own ([`LightCurve::share`]), and what comes of its sun.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Values {
    pub levels: [f32; STYLES],
    pub around: f32,
    pub sun: f32,
}

impl Values {
    pub const NORMAL: Values = Values { levels: [1.0; STYLES], around: 1.0, sun: 1.0 };
}

/// `relight.wgsl`'s `Values`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ValuesUniform {
    levels: [f32; STYLES],
    /// [`Values::around`], and nothing.
    plain: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Row {
    /// Its corner and size in the atlas.
    rect: [u16; 4],
    styles: [u8; FACE_STYLES],
}

/// Which styles' values `now` are others than `was`, a bit each.
fn changed(was: &Values, now: &Values) -> u64 {
    was.levels.iter().zip(&now.levels).enumerate().filter(|(_, (a, b))| a != b).fold(0, |m, (i, _)| m | 1 << i)
}

/// The faces ordered by their styles, and each run of one set: its styles, a bit each, and its
/// place among them.
fn grouped(faces: &[StyledFace]) -> (Vec<Row>, Vec<(u64, Range<u32>)>) {
    let mut faces: Vec<&StyledFace> = faces.iter().collect();
    faces.sort_by_key(|f| f.styles);
    let mut groups: Vec<(u64, Range<u32>)> = Vec::new();
    for (i, f) in (0u32..).zip(&faces) {
        let bits = f.styles.iter().take_while(|&&s| s != NO_STYLE).fold(0, |m, &s| m | 1 << (usize::from(s) % STYLES));
        match groups.last_mut() {
            Some((last, range)) if *last == bits => range.end = i + 1,
            _ => groups.push((bits, i..i + 1)),
        }
    }
    let rows = faces.iter().map(|f| Row { rect: [f.texel.0, f.texel.1, f.size.0, f.size.1].map(|v| v as u16), styles: f.styles }).collect();
    (rows, groups)
}

/// Draws the baked light under the styles' values into the lightmap the map's shaders read.
pub(super) struct Relight {
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    values: wgpu::Buffer,
    rows: wgpu::Buffer,
    groups: Vec<(u64, Range<u32>)>,
    live: wgpu::TextureView,
    state: Mutex<State>,
}

/// The values the light is asked under, those it was last drawn under, and whether its next
/// drawing has them in its buffer.
struct State {
    wanted: Values,
    drawn: Values,
    written: bool,
}

impl Relight {
    /// For the baked light `live` (RGBA16F, drawn into and copied from; all styles at normal
    /// now), `styled` over its texels, shown by `curve`.
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue, live: wgpu::TextureView, styled: &Styled, curve: &LightCurve) -> Relight {
        let size = live.texture().size();
        let layers = styled.samples.len().clamp(1, FACE_STYLES) as u32;
        let texture = |label: &str, depth: u32, format: wgpu::TextureFormat| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { depth_or_array_layers: depth, ..size },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        // The light as baked, kept to draw from.
        let baked = texture("cs2 map baked light", 1, live.texture().format());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("cs2 map baked light") });
        encoder.copy_texture_to_texture(live.texture().as_image_copy(), baked.as_image_copy(), size);
        queue.submit([encoder.finish()]);
        let samples = texture("cs2 map light samples", layers, wgpu::TextureFormat::Rgba8Unorm);
        for (z, layer) in (0..layers).zip(&styled.samples) {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &samples, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: 0, z }, aspect: wgpu::TextureAspect::All },
                layer,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.width * 4), rows_per_image: Some(size.height) },
                wgpu::Extent3d { depth_or_array_layers: 1, ..size },
            );
        }
        let (rows, groups) = grouped(&styled.faces);
        // [the atlas's width, its height, the samples' step × 255, the styles a face has at most]
        let constants = [size.width as f32, size.height as f32, styled.step * 255.0, layers as f32];
        let uniform = |label: &str, contents: &[u8]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        let constants = uniform("cs2 map light styles", bytemuck::bytes_of(&constants));
        let values = uniform("cs2 map light style values", bytemuck::bytes_of(&ValuesUniform::from(&Values::NORMAL)));
        let curve = uniform("cs2 map light curve", bytemuck::bytes_of(&curve.constants()));
        let rows = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 map lit faces"), contents: bytemuck::cast_slice(&rows), usage: wgpu::BufferUsages::VERTEX });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cs2 map relight"), source: wgpu::ShaderSource::Wgsl(format!("{}{}", shader!("map/relight.wgsl"), shader!("map/curve.wgsl")).into()) });
        let stages = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let buffer = |binding: u32| wgpu::BindGroupLayoutEntry { binding, visibility: stages, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let image = |binding: u32, view_dimension: wgpu::TextureViewDimension| wgpu::BindGroupLayoutEntry { binding, visibility: stages, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension, multisampled: false }, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 map relight"),
            entries: &[buffer(0), buffer(1), image(2, wgpu::TextureViewDimension::D2), image(3, wgpu::TextureViewDimension::D2Array), buffer(17)],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 map relight"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: constants.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: values.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&baked.create_view(&Default::default())) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&samples.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })) },
                wgpu::BindGroupEntry { binding: 17, resource: curve.as_entire_binding() },
            ],
        });
        const ROW: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Uint16x4, 1 => Uint8x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cs2 map relight"),
            layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cs2 map relight"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 })),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_relight"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: size_of::<Row>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &ROW })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_relight"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: live.texture().format(), blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Relight { pipeline, group, values, rows, groups, live, state: Mutex::new(State { wanted: Values::NORMAL, drawn: Values::NORMAL, written: false }) }
    }

    /// The light under `values` from the next frame drawn on.
    pub(super) fn set(&self, values: &Values) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).wanted = *values;
    }

    /// The values into their buffer, when the light is to be drawn under others.
    pub(super) fn upload(&self, write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.written = state.wanted != state.drawn;
        if state.written {
            write(&self.values, 0, bytemuck::bytes_of(&ValuesUniform::from(&state.wanted)));
        }
    }

    /// The faces the changed values light, drawn under them.
    pub(super) fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !std::mem::take(&mut state.written) {
            return;
        }
        let bits = changed(&state.drawn, &state.wanted);
        state.drawn = state.wanted;
        if self.groups.iter().all(|(styles, _)| styles & bits == 0) {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cs2 map relight"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &self.live, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.set_vertex_buffer(0, self.rows.slice(..));
        for (_, faces) in self.groups.iter().filter(|(styles, _)| styles & bits != 0) {
            pass.draw(0..4, faces.clone());
        }
    }
}

impl From<&Values> for ValuesUniform {
    fn from(v: &Values) -> ValuesUniform {
        ValuesUniform { levels: v.levels, plain: [v.around, 0.0, 0.0, 0.0] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(v: f32) -> Vec3 {
        Vec3::splat(v)
    }

    #[test]
    fn a_luxels_light_follows_what_the_engine_shows_there() {
        let light = Vec3::new(0.3, 0.2, 0.1);
        assert!(relit(light, 0.0, grey(0.2), grey(0.2), 1.0).abs_diff_eq(light, 1e-6), "at normal, as baked");
        assert!(relit(light, 0.0, grey(0.2), Vec3::ZERO, 1.0).max_element() < 1e-4, "its one lamp off: dark");
        assert!(relit(light, 0.0, grey(0.2), grey(0.05), 1.0).abs_diff_eq(light * 0.25, 1e-4), "a quarter of the light left");
        assert!(relit(light, 0.4, grey(0.2), grey(0.05), 1.0).abs_diff_eq(light * 0.4, 1e-6), "but what no lamp gives stays");
        // None of its own: the light around of style 0.
        assert_eq!(relit(light, 0.0, Vec3::ZERO, Vec3::ZERO, 1.0), light);
        assert!(relit(light, 0.0, Vec3::ZERO, Vec3::ZERO, 0.5).abs_diff_eq(light * 0.5, 1e-6));
    }

    #[test]
    fn a_coloured_lamp_going_out_takes_its_colour_with_it() {
        // White light and a red lamp's, the bake coloured as they are together.
        let (white, both) = (grey(0.1), Vec3::new(0.6, 0.1, 0.1));
        let left = relit(both, 0.0, both, white, 1.0);
        assert!((luminance(left) - luminance(white)).abs() < 1e-3, "{left}");
        assert!(left.x / left.y < 2.0 && left.min_element() > 0.0, "mostly white, not red nor its opposite: {left}");
    }

    #[test]
    fn only_the_faces_a_changed_style_lights_are_drawn_again() {
        let face = |styles: [u8; 4]| StyledFace { texel: (0, 0), size: (1, 1), styles };
        let (rows, groups) = grouped(&[face([0, 33, 255, 255]), face([0, 255, 255, 255]), face([0, 33, 255, 255])]);
        assert_eq!(groups, vec![(1 | 1 << 33, 0..2), (1, 2..3)]);
        assert_eq!(rows[2].styles, [0, 255, 255, 255]);
        let mut now = Values::NORMAL;
        now.levels[33] = 0.0;
        assert_eq!(changed(&Values::NORMAL, &now), 1 << 33);
        assert_eq!(changed(&now, &now), 0);
    }
}
