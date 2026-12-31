//! CS2's drawing over the GoldSrc engine, the adapters between the two: what [`cs2_render`]
//! draws put in the engine's frame pass ([`Layer`], seen by the engine's [`View`], lit by the
//! engine's light), its high-range light resolved by CS2's post-processing ([`Post`]).

use std::sync::Arc;

use gs_render::{LayerDraw, Renderer, StudioLight, View};

/// A CS2 draw as one of the engine's frame layers.
#[derive(Debug)]
pub struct Layer(pub Arc<dyn cs2_render::Draw>);

impl LayerDraw for Layer {
    fn upload(&self, write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {
        self.0.upload(write);
    }

    fn prepare(&self, encoder: &mut wgpu::CommandEncoder) {
        self.0.prepare(encoder);
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.0.draw(pass);
    }

    fn reads_frame(&self) -> bool {
        self.0.reads_frame()
    }

    fn reads_depth(&self) -> bool {
        self.0.reads_depth()
    }

    fn depth(&self, depth: &wgpu::TextureView) {
        self.0.depth(depth);
    }

    fn passes(&self, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView) {
        self.0.passes(encoder, depth);
    }
}

/// `draw` as a frame layer.
pub fn layer(draw: Arc<dyn cs2_render::Draw>) -> Arc<dyn LayerDraw> {
    Arc::new(Layer(draw))
}

/// What the CS2 layers draw into: the plugins' high-range target ([`cs2_render::post::FORMAT`]
/// at CS2's own samples, [`cs2_render::post::samples`]; resolved by [`Post`]) and depth.
pub fn targets(renderer: &Renderer) -> cs2_render::Targets {
    cs2_render::Targets { color: cs2_render::post::FORMAT, depth: renderer.depth_format(), samples: cs2_render::post::samples() }
}

/// CS2's post-processing as the engine's resolve of the plugins' high-range layers into its
/// frame (of `format`).
#[derive(Debug)]
pub struct Post {
    pub post: cs2_render::post::Post,
    pub format: wgpu::TextureFormat,
}

impl gs_render::HdrResolve for Post {
    fn format(&self) -> wgpu::TextureFormat {
        cs2_render::post::FORMAT
    }

    fn samples(&self) -> u32 {
        cs2_render::post::samples()
    }

    fn scale(&self) -> f32 {
        self.post.render_scale()
    }

    fn prepare(&self, encoder: &mut wgpu::CommandEncoder, view: &View, size: (u32, u32)) {
        self.post.prepare(encoder, &camera(view, size, view.time));
    }

    fn resolve(&self, encoder: &mut wgpu::CommandEncoder, source: &wgpu::TextureView, target: &wgpu::TextureView, _size: (u32, u32), samples: u32) {
        self.post.resolve(encoder, source, target, self.format, samples);
    }

    fn copy_frame(&self, encoder: &mut wgpu::CommandEncoder, light: &wgpu::TextureView) {
        self.post.copy_frame(encoder, light);
    }

    fn prepass(&self) -> Option<wgpu::TextureView> {
        self.post.prepass()
    }

    fn display_levels(&self) -> [f32; gs_render::LIGHT_LEVELS] {
        self.post.display_levels()
    }
}

/// The engine's view of a frame of `size` as a CS2 camera, `time` its scene's clock.
pub fn camera(view: &View, size: (u32, u32), time: f64) -> cs2_render::Camera {
    cs2_render::Camera { view_proj: gs_render::camera::view_projection(view, size.0, size.1), eye: view.origin, size, time }
}

/// The engine's light at a model as CS2's models take it: its ambient level from all round and
/// its shade level from its direction, in its colour.
pub fn model_light(light: &StudioLight) -> cs2_render::models::Light {
    let level = |l: i32| light.color.map(|c| c * l as f32 / 255.0);
    cs2_render::models::Light::even(level(light.ambient), level(light.shade), light.dir)
}

/// The engine's light on each side of what stands in it (+X, −X, +Y, −Y, +Z, −Z), as the engine
/// shades a model's faces turned that way.
pub fn sides_light(light: &StudioLight) -> [[f32; 3]; 6] {
    std::array::from_fn(|side| {
        let along = if side % 2 == 0 { light.dir[side / 2] } else { -light.dir[side / 2] };
        let level = light.level(along) / 255.0;
        light.color.map(|c| c * level)
    })
}
