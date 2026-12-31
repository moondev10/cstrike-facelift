//! CS2's view model in the frame: the engine's view model's frame handed to the CS2 models'
//! layer (`cs2-models`), lit by the CS2 world or the engine's light, moved by CS2's view model
//! motion; and the keys that inspect the gun as CS2's do.

use std::sync::Arc;

use cs_plugin::{Host, RenderFrame};
use cs2_render::models::Weather;
use gs_console::Args;
use gs_render::{LayerDraw, StudioLight};
use winit::event::{ElementState, WindowEvent};
use winit::keyboard::PhysicalKey;

use crate::Cs2;
use crate::switches::{VIEWMODEL_MOTION, VIEWMODEL_SHADOWS, VIEWMODEL_SYNC, WORLD};

/// The least ambient light the CS2 view model gets: what the engine gives its own view model
/// when that is an alias model (`R_DrawViewModel`'s "always give some light on gun", docs/re
/// render.md B.17). Its studio view models get none and go black where the light trace finds no
/// lit surface below the view; CS2's view model never does.
const VIEW_MODEL_MIN_LIGHT: i32 = 24;

/// The engine's light at the view model lifted to [`VIEW_MODEL_MIN_LIGHT`] of ambient. The light
/// added is white, as the engine's minimum is a level, not a colour: the colour of a very weak
/// light (normalized to its brightest channel) would otherwise tint the whole view model.
fn lifted_light(light: StudioLight) -> StudioLight {
    let added = VIEW_MODEL_MIN_LIGHT - light.ambient;
    if added <= 0 {
        return light;
    }
    let own = (light.ambient + light.shade).max(0) as f32;
    let mixed = light.color.map(|c| c * own + added as f32);
    let top = mixed.into_iter().fold(0.0f32, f32::max);
    let color = if top > 0.0 { mixed.map(|c| c / top) } else { [1.0; 3] };
    StudioLight { ambient: VIEW_MODEL_MIN_LIGHT, color, ..light }
}

/// The keys of the gun's inspect and reload: the inspect as CS2's `+lookatweapon`, on its own
/// command or on the flashlight key (`impulse 100`, which then stays local); `+reload` ends an
/// inspect as CS2's R does, and goes on to the engine.
#[derive(Default)]
pub(crate) struct Keys {
    /// The look-at key (`+lookatweapon`, or the flashlight key) was pressed since the last frame.
    inspect: bool,
    /// It is down: `+lookatweapon` until `-lookatweapon`, or the key whose press sent
    /// `impulse 100` until it is let go (held, CS2 loops the inspect).
    inspect_held: bool,
    /// The key behind `impulse 100`, while it is down.
    inspect_key: Option<PhysicalKey>,
    /// The key pressed last, while it is down.
    last_key: Option<PhysicalKey>,
    /// `+reload` since the last frame, and the key down until `-reload`.
    reload: bool,
    reload_held: bool,
}

impl Keys {
    /// One of the keys' commands: `Some`, and whether it stays with the plugin (the reload and
    /// the flashlight, `impulse 100 flashlight`, go on to the engine).
    pub(crate) fn command(&mut self, args: &Args) -> Option<bool> {
        match args.arg(0).to_ascii_lowercase().as_str() {
            "+lookatweapon" => {
                self.inspect = true;
                self.inspect_held = true;
            }
            "-lookatweapon" => self.inspect_held = false,
            "impulse" if args.arg(1).trim() == "100" && args.arg(2).trim().eq_ignore_ascii_case("flashlight") => return Some(false),
            "impulse" if args.arg(1).trim() == "100" => {
                // The key binding runs as its key goes down, after the window's event.
                self.inspect = true;
                self.inspect_key = self.last_key;
                self.inspect_held = self.inspect_key.is_some();
            }
            "+reload" => {
                self.reload = true;
                self.reload_held = true;
                return Some(false);
            }
            "-reload" => {
                self.reload_held = false;
                return Some(false);
            }
            _ => return None,
        }
        Some(true)
    }

    /// The keys going down and up tell how long the flashlight key is held; the window losing
    /// the keyboard lets them all go.
    pub(crate) fn event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::KeyboardInput { event, .. } => match event.state {
                ElementState::Pressed if !event.repeat => self.last_key = Some(event.physical_key),
                ElementState::Pressed => {}
                ElementState::Released => {
                    if self.last_key == Some(event.physical_key) {
                        self.last_key = None;
                    }
                    if self.inspect_key == Some(event.physical_key) {
                        self.inspect_key = None;
                        self.inspect_held = false;
                    }
                }
            },
            WindowEvent::Focused(false) => {
                (self.last_key, self.inspect_key) = (None, None);
                self.inspect_held = false;
                self.reload_held = false;
            }
            _ => {}
        }
    }
}

impl Cs2 {
    /// The frame's view model as CS2's, when the layer named a stand-in for it and has a draw;
    /// an inspect (or the reload key) asked for without one is dropped.
    pub(crate) fn view_model(&mut self, host: &Host, frame: &RenderFrame) -> Option<Arc<dyn LayerDraw>> {
        let inspect = std::mem::take(&mut self.keys.inspect);
        let reload = std::mem::take(&mut self.keys.reload);
        self.sounds.borrow_mut().view_model_drawn = false;
        let (layer, f) = (self.layer.as_mut()?, frame.view_model()?);
        let dark = f.light.ambient < VIEW_MODEL_MIN_LIGHT;
        let asked = std::mem::take(&mut self.where_asked);
        if dark != self.view_model_dark || asked {
            self.view_model_dark = dark;
            let l = f.light;
            let what = if asked { "asked" } else if dark { "under the least" } else { "back over the least" };
            let level = if asked { log::Level::Info } else { log::Level::Debug };
            log::log!(level, "CS2 view model at {:?} looking {:?}: the engine's light ambient {}, shade {}, colour {:?}, from {:?} ({what})", f.origin, f.angles, l.ambient, l.shade, l.color, l.dir);
        }
        let m = f.motion;
        let motion = (host.cvar(VIEWMODEL_MOTION.0) != 0.0).then_some(cs2_models::MotionInput {
            eye: m.eye,
            eye_angles: m.eye_angles,
            aim: m.aim,
            origin: m.origin,
            velocity: m.velocity,
            onground: m.onground,
            ladder: m.ladder,
            maxspeed: m.maxspeed,
            zoomed: m.zoomed,
            weapon: m.weapon,
            burst: m.burst,
            time: frame.realtime,
            frametime: m.frametime,
        });
        let vm = cs2_models::ViewModelFrame {
            view: frame.view,
            width: frame.width,
            height: frame.height,
            model: f.model,
            origin: f.origin,
            // CS2's view model follows the view punch (the engine's keeps the unpunched angles,
            // so it dips as the view kicks up); the gun's pitch is inverted.
            angles: [f.angles[0] - m.punch[0], f.angles[1] + m.punch[1], f.angles[2] + m.punch[2]],
            motion,
            fov: host.cvar("viewmodel_fov"),
            offset: ["viewmodel_offset_x", "viewmodel_offset_y", "viewmodel_offset_z"].map(|n| host.cvar(n)),
            // In the CS2 world, the scene's light where the eye is (the world's exposure and
            // sun), else the engine's.
            light: self.world.as_ref().filter(|_| host.cvar(WORLD.0) != 0.0).map_or_else(|| cs2_goldsrc::model_light(&lifted_light(f.light)), |w| w.model_light(frame.view.origin.to_array())),
            action: f.action,
            action_age: f.action_age,
            silenced: f.silenced,
            // (The frames' own clock: the game's is pulled about by the server's.)
            time: frame.realtime,
            mirrored: f.mirrored,
            own: f.own,
            team: f.team,
            ammo: f.ammo,
            busy_for: f.busy_for,
            in_time: host.cvar(VIEWMODEL_SYNC.0) != 0.0,
            weather: self.effects.as_ref().map_or_else(Weather::default, |e| e.gun_weather(layer)),
            shadows: host.cvar(VIEWMODEL_SHADOWS.0) != 0.0,
        };
        if reload {
            layer.reload_pressed();
        }
        if inspect {
            layer.inspect();
        }
        layer.set_inspect_held(self.keys.inspect_held);
        layer.set_reload_held(self.keys.reload_held);
        let drawn = layer.frame(&vm);
        let mut sounds = self.sounds.borrow_mut();
        // (One still loading is CS2's too: its clips play its sounds from the frame it is ready in.)
        sounds.view_model_drawn = drawn.is_some() || layer.view_model_loading();
        sounds.view_model.extend(layer.take_sounds());
        drawn
    }
}
