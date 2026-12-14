//! CS2's effects in the game's world, in place of the engine's sprites and temporary entities:
//! what the engine's frame says happened (the view model fired, a player's gun flashed, a shell
//! left, a grenade went off) starts CS2's own particle systems and smoke where it happened,
//! drawn among the frame's layers.
//!
//! - `flashes`: the muzzle flashes of the CS2 view model and of the players' guns, and the
//!   grenades' bursts (an HE grenade's explosion with its debris and scorch, a flashbang's);
//! - `shells`: the shell casings the CS2 view model ejects;
//! - `smokes`: the smoke grenades' voxel smoke, grown in the world's solid;
//! - [`weather`]: rain and snow, the map's or the settings' pick, and what they do to the gun.
//!
//! [`Effects`] holds them for the plugin: made with the CS2 layer, told of each level, and run
//! twice a frame, before the view model is drawn ([`Effects::world`]) and after
//! ([`Effects::bursts`], which needs the gun's attachments as drawn).

mod blood;
mod flashes;
mod shells;
mod smokes;
pub mod weather;

use cs_plugin::{Detonation, Grenade, Host, RenderFrame, Stage};
use cs2_level::Scene;
use cs2_models::Layer;
use glam::{Mat4, Vec3};
use gs_render::Renderer;

/// The flashbang's burst (client.dll's and server.dll's `explosion_flashbang`).
pub const FLASHBANG_BURST: &str = "particles/explosions_fx/explosion_flashbang.vpcf";
/// An HE grenade's explosion as server.dll picks it (`CHEGrenadeProjectile`'s
/// `sub_1803A2970`): in a smoke (within 115 of one's reach, `IsInsideSmokeCloud`) the brief
/// one; else by the ground under it, the dirt's (surface properties 0xB, 0x44, 0x4A, 0x4E,
/// 0x4F) or the snow's (0x4B), else the basic one. (In water it is `explosion_basic_water`,
/// which is not run here: the engine's own explosion stays.) The ground is 1.6's texture type
/// here [INFERENCE: `D` for the dirt's surfaces, `N` for the snow's].
const HE_BASIC: &str = "particles/explosions_fx/explosion_basic.vpcf";
const HE_BRIEF: &str = "particles/explosions_fx/explosion_hegrenade_brief.vpcf";
const HE_DIRT: &str = "particles/explosions_fx/explosion_hegrenade_dirt.vpcf";
const HE_SNOW: &str = "particles/explosions_fx/explosion_hegrenade_snow.vpcf";
const HE_IN_SMOKE: f32 = 115.0;
/// Every explosion an HE grenade may take: CS2's stands in for the engine's once all load.
pub const HE_EXPLOSIONS: [&str; 4] = [HE_BASIC, HE_BRIEF, HE_DIRT, HE_SNOW];
/// The bomb's explosion (server.dll's planted bomb going off, `sub_1809F5730`): 8 above where
/// it lay, unturned. (The server also puts a `Scorch` decal where it lay, whose triplanar,
/// blended program is not drawn here; the system throws its own scorch.)
pub const BOMB: &str = "particles/explosions_fx/explosion_c4_500.vpcf";
const BOMB_ABOVE: f32 = 8.0;
/// Every system a hit's blood may start.
pub const BLOOD: [&str; 4] = blood::SPRAYS;
/// A standing player's feet under their origin, for a hit whose player is not known
/// [INFERENCE].
const FEET_BELOW: f32 = 36.0;

/// A random stream's seed by where something lands [INFERENCE: CS2's callers seed theirs per
/// event].
fn seed_of(at: Vec3) -> i32 {
    (at.x.to_bits() ^ at.y.to_bits().rotate_left(11) ^ at.z.to_bits().rotate_left(22)) as i32
}

/// The effects running and what draws them.
pub struct Effects {
    flashes: flashes::Flashes,
    shells: shells::Shells,
    weather: weather::Weather,
    /// `None`: CS2's smoke programs did not load (the engine's gas cloud stays).
    smokes: Option<smokes::Smokes>,
}

/// What the frame's view model did, read before the frame's view model is taken
/// ([`Effects::world`]) for what follows its draw ([`Effects::bursts`]): the attachments it
/// flashed at, the shells it ejected, and the light they fall in.
pub struct Fired {
    flashes: Vec<usize>,
    shells: u32,
    light: Option<cs2_render::models::Light>,
}

impl Effects {
    /// The effects, drawn into the frame `renderer` draws; their systems are read from `vpk`
    /// as each first runs.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, renderer: &Renderer, vpk: &cs2_assets::Vpk) -> Effects {
        Effects {
            flashes: flashes::Flashes::new(device, queue, renderer),
            shells: shells::Shells::new(),
            weather: weather::Weather::new(device, queue, renderer),
            smokes: smokes::Smokes::new(device, queue, renderer, vpk),
        }
    }

    /// Systems `names` (a grenade's burst, a gun's muzzle flash) and what they draw are
    /// loaded now, not in the frame the first of them starts in: their textures, the models
    /// of their debris, the programs of their renderers — each is run `seconds` on and drawn
    /// as it goes, to nowhere. Whether every one of them loads.
    pub fn precache(&mut self, host: &Host, layer: &mut Layer, names: &[&str], seconds: f32) -> bool {
        self.flashes.warm(host.device, host.queue, layer, names, seconds)
    }

    /// The shell casings' systems `names` and the models they throw, loaded now.
    pub fn precache_shells(&mut self, host: &Host, layer: &mut Layer, names: &[String]) {
        self.shells.warm(host.device, layer, names);
    }

    /// A level loaded, `world` its CS2 scene: what the systems loaded so far throw onto a
    /// world (an explosion's scorch) is read into this one, which keeps its own.
    pub fn level(&mut self, host: &Host, layer: &Layer, world: &Scene) {
        self.flashes.thrown(host.queue, layer, world);
    }

    /// CS2's explosion stands in for `d`'s: its systems loaded (an HE grenade's not in water).
    pub fn explodes(&self, d: &Detonation) -> bool {
        match d.grenade {
            Grenade::Bomb => self.flashes.loaded(&[BOMB]),
            _ => !d.in_water && self.flashes.loaded(&HE_EXPLOSIONS),
        }
    }

    /// The frame's hits: each's spray where it hit (not the view's own player's: CS2 shows
    /// theirs on the screen), and in the CS2 world the blood thrown behind them. A hit whose
    /// shot is not known came from the view [INFERENCE].
    fn bleed(&mut self, layer: &Layer, scene: Option<&Scene>, frame: &RenderFrame) {
        let player = frame.view_model().map(|v| v.motion.origin);
        for b in frame.bleeds {
            let hit = Vec3::from(b.origin);
            let from = b.from.map_or(frame.view.origin, Vec3::from);
            let feet = b.feet.map_or(hit - Vec3::Z * FEET_BELOW, Vec3::from);
            let damage = blood::damage(b);
            log::debug!("CS2 blood at {:?}: scale {} (damage ~{damage}), {}, shot from {:?}, player's feet {:?}{}", b.origin, b.scale, blood::spray(damage), b.from, b.feet, if b.viewed { ", the view's own" } else { "" });
            if !b.viewed {
                self.flashes.start(layer, blood::spray(damage), &blood::control_points(hit, from, feet));
            }
            if let Some(world) = scene {
                let trace = |a: Vec3, z: Vec3| world.hit(a.to_array(), z.to_array()).map(|(f, n)| (f, Vec3::from(n)));
                let mut place = |group: &str, at: Vec3, normal: Vec3, seed: i32| {
                    world.place_decal(group, at.to_array(), normal.to_array(), seed, frame.time, player);
                };
                blood::bleed(hit, (hit - from).normalize_or_zero(), damage, seed_of(hit) as u32, &trace, &mut place);
            }
        }
    }

    /// CS2's blood of hits can be shown: its sprays loaded.
    pub fn bleeds(&self) -> bool {
        self.flashes.loaded(&BLOOD)
    }

    /// CS2's smokes can grow (in the CS2 world).
    pub fn smokes(&self) -> bool {
        self.smokes.is_some()
    }

    /// csgo_weapon's weather inputs for the gun `layer` drew last (wet, frosted, its barrel's
    /// heat).
    pub fn gun_weather(&self, layer: &Layer) -> cs2_render::models::Weather {
        self.weather.gun(layer.barrel_point(weather::HEAT_AT))
    }

    /// What stands in the world whatever the gun does, before the view model is drawn: the
    /// weather over `world`, and, in the world lit the CS2 way (`lit`), the smokes of the
    /// frame's smoke grenades. Gives what the frame's view model fired, for
    /// [`Effects::bursts`].
    pub fn world(&mut self, host: &Host, layer: &Layer, world: Option<&Scene>, lit: bool, frame: &mut RenderFrame) -> Fired {
        let fired: Vec<usize> = frame.view_model().map(|v| v.flashes.to_vec()).unwrap_or_default();
        if let Some(world) = world
            && let Some(draw) = self.weather.frame(host, layer.vpk(), world, frame, host.cvars.string(weather::SWITCH.0), fired.len() as u32)
        {
            frame.draw(Stage::Translucent, draw);
        }
        let scene = world.filter(|_| lit);
        if let (Some(smokes), Some(world)) = (self.smokes.as_mut(), scene)
            && let Some(draw) = smokes.frame(world, frame)
        {
            frame.draw(Stage::Translucent, draw);
        }
        // The shells in the view model's light: the scene's at the eye in the CS2 world.
        let (shells, light) = frame.view_model().map_or((0, None), |v| (v.shells, Some(scene.map_or_else(|| cs2_goldsrc::model_light(&v.light), |w| w.model_light(frame.view.origin.to_array())))));
        Fired { flashes: fired, shells, light }
    }

    /// What the frame's events start, after the view model is drawn (its attachments stand
    /// where it was drawn): the muzzle flashes of the gun (`fired`) and of the players' guns,
    /// the grenades' bursts with what they throw onto the world and their debris, the shells.
    pub fn bursts(&mut self, host: &Host, layer: &mut Layer, world: Option<&Scene>, lit: bool, frame: &mut RenderFrame, fired: &Fired) {
        let scene = world.filter(|_| lit);
        for muzzle in fired.flashes.iter().filter_map(|&n| layer.muzzle(n)) {
            self.flashes.fire(layer, &muzzle);
        }
        for flash in frame.flashes {
            self.flashes.fire_world(layer, flash);
        }
        // A flashbang's burst where it went off (server.dll `sub_1803A1650`), an HE
        // grenade's explosion, the bomb's.
        for d in frame.detonations {
            if d.grenade == Grenade::Bomb {
                let at = Vec3::from(d.origin) + Vec3::Z * BOMB_ABOVE;
                log::debug!("CS2 bomb explosion at {at}");
                self.flashes.start(layer, BOMB, &[(0, at.to_array(), flashes::axes_of(Mat4::IDENTITY))]);
                continue;
            }
            let system = match d.grenade {
                Grenade::Flashbang => FLASHBANG_BURST,
                Grenade::Explosive if self.smokes.as_ref().is_some_and(|s| s.inside(Vec3::from(d.origin), HE_IN_SMOKE)) => HE_BRIEF,
                Grenade::Explosive | Grenade::Bomb => match d.ground {
                    b'D' => HE_DIRT,
                    b'N' => HE_SNOW,
                    _ => HE_BASIC,
                },
            };
            self.flashes.burst(layer, system, d.origin);
        }
        self.bleed(layer, scene, frame);
        let draws = self.flashes.frame(host, layer, frame.view, (frame.width, frame.height), frame.realtime, scene);
        if let Some(draw) = draws.world {
            frame.draw(Stage::Translucent, draw);
        }
        // What they throw onto the world (an explosion's scorch), in the CS2 world; the
        // particles' colour is the eye's, the world's light linear.
        if let Some(world) = scene {
            let linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            let thrown: Vec<cs2_render::map::Projected> = draws
                .projected
                .iter()
                .map(|p| cs2_render::map::Projected {
                    material: &p.material,
                    at: Vec3::from(p.pos),
                    normal: Vec3::from(p.normal),
                    radius: p.radius,
                    roll: p.roll,
                    tint: [linear(p.color[0]), linear(p.color[1]), linear(p.color[2]), p.alpha],
                    depths: p.depths,
                    age: p.age,
                })
                .collect();
            world.project(host.queue, layer.vpk(), &thrown);
        }
        // The models their particles are (an explosion's debris), in the light where the
        // first is.
        if let Some(first) = draws.models.first() {
            let light = scene.map_or_else(|| cs2_goldsrc::model_light(&gs_render::StudioLight::FULLBRIGHT), |w| w.model_light(first.pos));
            let props: Vec<cs2_models::Prop> = draws
                .models
                .iter()
                .map(|m| {
                    let [f, l, u] = m.axes.map(|a| Vec3::from(a) * m.scale);
                    cs2_models::Prop { model: &m.model, transform: Mat4::from_cols(f.extend(0.0), l.extend(0.0), u.extend(0.0), Vec3::from(m.pos).extend(1.0)) }
                })
                .collect();
            let view_proj = gs_render::camera::view_projection(frame.view, frame.width, frame.height);
            if let Some(draw) = layer.props(host.device, &cs2_models::PropsFrame { props: &props, view_proj, eye: frame.view.origin, light }) {
                frame.draw(Stage::Opaque, draw);
            }
        }
        if let Some(draw) = draws.view_model {
            frame.draw(Stage::ViewModel, draw);
        }
        self.shells.eject(layer, fired.shells, frame);
        if let Some(draw) = self.shells.frame(host, layer, frame, world, fired.light) {
            frame.draw(Stage::Opaque, draw);
        }
    }
}
