//! CS2 models drawn as they are (unposed: their bind pose) in the world, where the caller
//! places them: a particle system's models (`C_OP_RenderModels`: the shells a gun ejects).

use std::sync::Arc;

use cs2_render::models::{Placement, Weather};
use glam::{Mat4, Vec3};
use gs_render::LayerDraw;

use crate::loader::Want;
use crate::Layer;

/// Particle models cast no shadows [INFERENCE: C_OP_RenderModels' m_bCastShadows off].
/// A model to draw: its path in CS2's package, its placement (model space into the world) and
/// the light it stands in.
pub struct Prop<'a> {
    pub model: &'a str,
    pub transform: Mat4,
    pub light: cs2_render::models::Light,
}

/// The frame's models, seen through `view_proj` from `eye`.
pub struct PropsFrame<'a> {
    pub props: &'a [Prop<'a>],
    pub view_proj: Mat4,
    pub eye: Vec3,
}

impl Layer {
    /// The frame's models, all of them in one call (the next writes over the buffers of this),
    /// each asked for at its first draw and drawn once it is loaded; one that cannot be loaded
    /// is left out, and one out of the view leaves its AO alone.
    pub fn props(&mut self, device: &wgpu::Device, f: &PropsFrame) -> Option<Arc<dyn LayerDraw>> {
        self.collect();
        let mut draws = Vec::new();
        let mut ao = Vec::new();
        // In its bind pose every bone's skinning matrix is the identity.
        let mut bound: Vec<Mat4> = Vec::new();
        for p in f.props {
            if !self.props.contains_key(p.model) {
                self.ask(Want::Prop(p.model.to_owned()));
            }
            let Some(Some(model)) = self.props.get(p.model) else { continue };
            // Unposed: every bone at its bind pose under the model's place.
            ao.extend(model.ao_object(&[], p.transform));
            if !model.in_view(f.view_proj, p.transform) {
                continue;
            }
            let at = Placement { view_proj: f.view_proj, transform: p.transform, eye: f.eye, light: p.light, weather: Weather::default(), view_model: false, legs: None, opacity: 1.0 };
            let bones = model.bones.len().max(1);
            if bound.len() < bones {
                bound.resize(bones, Mat4::IDENTITY);
            }
            let bytes = model.pose(&at, &bound[..bones]);
            if self.prop_instances.len() <= draws.len() {
                self.prop_instances.push(Arc::new(self.pipeline.instance(device, "cs2 prop")));
            }
            draws.push((Arc::clone(&self.prop_instances[draws.len()]), Arc::clone(model), bytes));
        }
        (!draws.is_empty() || !ao.is_empty()).then(|| cs2_goldsrc::layer(Arc::new(cs2_render::models::Pipeline::no_shadows(self.pipeline.draw_instances(draws)).with_ao(ao))))
    }
}
