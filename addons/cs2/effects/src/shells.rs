//! CS2's shell casings in place of the engine's brass. As the engine would eject one of the
//! local player's shells, the CS2 gun's own shell system (its model's `shell_casing` event's)
//! starts at the CS2 attachment its configuration names (`shell_eject`), carried from the view
//! model's field of view into the world's as Source's `FormatViewModelAttachment` does; its
//! casings fly, bounce on the world and lie there, drawn as CS2's casing models.

use std::collections::HashMap;
use std::sync::Arc;

use cs_plugin::{Host, RenderFrame};
use cs2_level::Scene;
use cs2_particles::world::{Definition, Effect};
use cs2_models::{Layer, Prop, PropsFrame};
use glam::{Mat4, Vec3};
use gs_render::LayerDraw;

use crate::flashes::{axes_of, focal};
use crate::weather::Ground;

/// The attachment a shell system's own configuration falls back to.
const SHELL_EJECT: &str = "shell_eject";
/// The longest step the shells run at once (a frame missed runs as this).
const MAX_STEP: f64 = 0.1;

/// The shells flying or lying, and the light they were last seen in.
pub(crate) struct Shells {
    definitions: HashMap<String, Option<Definition>>,
    live: Vec<Effect>,
    light: Option<cs2_render::models::Light>,
    /// The frame's time last run at.
    last: Option<f64>,
    /// The next shell's draws.
    seed: u32,
}

/// Source's `FormatViewModelAttachment`: point `p` by the view model, seen through its field of
/// view, moved to where the world's shows it at the same depth (across and up scaled by
/// `factor`: the tangent of the world's half field of view over the view model's).
fn into_world_fov(p: Vec3, view: &gs_render::View, factor: f32) -> Vec3 {
    let (forward, right, up) = gs_render::camera::angle_vectors(view.angles);
    let d = p - view.origin;
    view.origin + right * (d.dot(right) * factor) + up * (d.dot(up) * factor) + forward * d.dot(forward)
}

impl Shells {
    pub(crate) fn new() -> Shells {
        Shells { definitions: HashMap::new(), live: Vec::new(), light: None, last: None, seed: 1 }
    }

    /// `n` shells of the gun drawn last: its shell system in its event's configuration, each
    /// placed on the gun.
    pub(crate) fn eject(&mut self, layer: &Layer, n: u32, frame: &RenderFrame) {
        let Some(shells) = layer.shells() else { return };
        let Some((name, config)) = shells.first() else { return };
        let Some(definition) = self.definition(layer, name) else { return };
        for _ in 0..n {
            let mut effect = Effect::new(&definition, config, self.seed);
            self.seed = self.seed.wrapping_add(0x9e37_79b9);
            Self::place(&mut effect, layer, frame);
            self.live.push(effect);
        }
    }

    /// The systems `names` are read and the models they throw asked for now, not at a gun's
    /// first shot: each is run a second on to nowhere.
    pub(crate) fn warm(&mut self, device: &wgpu::Device, layer: &mut Layer, names: &[String]) {
        let mut models: Vec<String> = Vec::new();
        for name in names {
            let Some(definition) = self.definition(layer, name) else { continue };
            let mut effect = Effect::new(&definition, "", 1);
            for _ in 0..20 {
                effect.step(0.05, None);
                for m in effect.models() {
                    if !models.iter().any(|known| *known == *m.model) {
                        models.push(m.model.to_string());
                    }
                }
            }
        }
        let props: Vec<Prop> = models.iter().map(|m| Prop { model: m, transform: Mat4::IDENTITY }).collect();
        let light = cs2_goldsrc::model_light(&gs_render::StudioLight::FULLBRIGHT);
        drop(layer.props(device, &PropsFrame { props: &props, view_proj: Mat4::IDENTITY, eye: Vec3::ZERO, light }));
    }

    /// `name`'s definition, loaded the first time.
    fn definition(&mut self, layer: &Layer, name: &str) -> Option<Definition> {
        self.definitions
            .entry(name.to_owned())
            .or_insert_with(|| Definition::load(layer.vpk(), name).map_err(|e| log::warn!("CS2 shells {name}: {e}")).ok())
            .clone()
    }

    /// `effect`'s control points where its configuration places them: on the gun drawn last
    /// (carried into the world's field of view), or in the world.
    fn place(effect: &mut Effect, layer: &Layer, frame: &RenderFrame) {
        let Some(gun_proj) = layer.view_proj() else { return };
        let world_proj = gs_render::camera::view_projection(frame.view, frame.width, frame.height);
        let factor = focal(gun_proj) / focal(world_proj);
        let drivers: Vec<_> = effect.drivers().to_vec();
        for d in drivers {
            let (m, on_gun) = match &d.attachment {
                Some(name) => (layer.attachment_frame(name.as_deref().unwrap_or(SHELL_EJECT)), true),
                None => (Some(Mat4::IDENTITY), false),
            };
            let Some(m) = m else { continue };
            let p = m.transform_point3(Vec3::from(d.offset));
            let p = if on_gun { into_world_fov(p, frame.view, factor) } else { p };
            effect.place(d.cp, p.to_array(), axes_of(m));
        }
    }

    /// The frame: the shells run on in `world` (those still coming out following the gun) and
    /// are drawn in the light of `light` (the view model's, else the last seen).
    pub(crate) fn frame(&mut self, host: &Host, layer: &mut Layer, frame: &RenderFrame, world: Option<&Scene>, light: Option<cs2_render::models::Light>) -> Option<Arc<dyn LayerDraw>> {
        let dt = self.last.map_or(0.0, |last| (frame.realtime - last).clamp(0.0, MAX_STEP)) as f32;
        self.last = Some(frame.realtime);
        self.light = light.or(self.light);
        let ground = world.map(Ground);
        for effect in &mut self.live {
            Self::place(effect, layer, frame);
            effect.step(dt, ground.as_ref().map(|g| g as &dyn cs2_particles::world::Collide));
        }
        self.live.retain(|e| !e.finished());
        let light = self.light?;
        let models: Vec<_> = self.live.iter().flat_map(Effect::models).collect();
        let props: Vec<Prop> = models
            .iter()
            .map(|m| {
                let [f, l, u] = m.axes.map(|a| Vec3::from(a) * m.scale);
                Prop { model: &m.model, transform: Mat4::from_cols(f.extend(0.0), l.extend(0.0), u.extend(0.0), Vec3::from(m.pos).extend(1.0)) }
            })
            .collect();
        if props.is_empty() {
            return None;
        }
        let view_proj = gs_render::camera::view_projection(frame.view, frame.width, frame.height);
        layer.props(host.device, &PropsFrame { props: &props, view_proj, eye: frame.view.origin, light })
    }
}
