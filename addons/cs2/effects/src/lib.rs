//! CS2's effects in the game's world, in place of the engine's sprites and temporary entities:
//! what the engine's frame says happened (the view model fired, a player's gun flashed, a shell
//! left, a grenade went off) starts CS2's own particle systems and smoke where it happened,
//! drawn among the frame's layers.
//!
//! - `flashes`: the muzzle flashes of the CS2 view model and of the players' guns, and the
//!   grenades' bursts (an HE grenade's explosion with its debris and scorch, a flashbang's);
//! - `impacts`: what the bullets throw up where they hit;
//! - `shells`: the shell casings the CS2 view model ejects;
//! - `smokes`: the smoke grenades' voxel smoke, grown in the world's solid;
//! - `steps`: what the players' steps throw up;
//! - `tracers`: the bullets' tracers, from the guns' muzzles;
//! - [`weather`]: rain and snow, the map's or the settings' pick, and what they do to the gun.
//!
//! [`Effects`] holds them for the plugin: made with the CS2 layer, told of each level, and run
//! three times a frame: before the view model is drawn ([`Effects::world`]), after it
//! ([`Effects::bursts`], which needs the gun's attachments as drawn), and after all else in the
//! world ([`Effects::smokes`], which hide it).

mod blood;
mod flashes;
mod impacts;
mod shells;
pub mod smokes;
mod steps;
mod tracers;
pub mod weather;

use std::sync::Arc;

use cs_plugin::{Detonation, Grenade, Host, RenderFrame, Stage};
use cs2_level::Scene;
use cs2_models::Layer;
use glam::{Mat4, Vec3};
use gs_render::{LayerDraw, Renderer};

/// How far the effects' look goes from CS2's (`cs2_effects_contrast`, 0–1; an archived, hidden
/// cvar; not CS2's): 0 as CS2 shows them, in the light of where they are; the more, the paler
/// and brighter ([`cs2_particles::world::Look::of`]), smoke and flashes in ever fuller light
/// wherever they are.
pub const CONTRAST: (&str, &str) = ("cs2_effects_contrast", "#CS2Port_EffectsContrast");
pub const CONTRAST_DEFAULT: &str = "0.5";

/// [`CONTRAST`] as it is set.
fn contrast(host: &Host) -> f32 {
    let value = host.cvar(CONTRAST.0);
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 }
}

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
/// How far about its grenade a smoke counts as standing for what asks whether a place is in
/// one [INFERENCE: CS:GO's `SmokeGrenadeRadius`; CS2's own is not read].
const SMOKE_RADIUS: f32 = 155.0;
/// Every explosion an HE grenade may take: CS2's stands in for the engine's once all load.
pub const HE_EXPLOSIONS: [&str; 4] = [HE_BASIC, HE_BRIEF, HE_DIRT, HE_SNOW];
/// The bomb's explosion (server.dll's planted bomb going off, `sub_1809F5730`): 8 above where
/// it lay, unturned. (The server also puts a `Scorch` decal where it lay, whose triplanar,
/// blended program is not drawn here; the system throws its own scorch.)
pub const BOMB: &str = "particles/explosions_fx/explosion_c4_500.vpcf";
const BOMB_ABOVE: f32 = 8.0;
/// Every system a hit's blood may start.
pub const BLOOD: [&str; 4] = blood::SPRAYS;
/// Every system a bullet's impact may start: CS2's stand in for the engine's once all load.
pub use impacts::{REACH as IMPACT_REACH, SYSTEMS as IMPACTS};
/// The electric sparks of the map's. (CS2's own for its `TE_SPARKS` is not in the installed game:
/// its maps' `env_spark`'s stands in [INFERENCE].)
const SPARKS: &str = "particles/ambient_fx/env_sparks_omni.vpcf";
/// The way up: the ground's face.
const UP: [f32; 3] = [0.0, 0.0, 1.0];
/// A standing player's feet under their origin, for a hit whose player is not known
/// [INFERENCE].
const FEET_BELOW: f32 = 36.0;

/// The light something at `at` stands in, over a surface facing `normal` (the ground's under it
/// where it touches none), and the sun's where it reaches it: `scene`'s, or the engine's full
/// light where that does not light the frame.
fn light_at(scene: Option<&Scene>, at: [f32; 3], normal: [f32; 3]) -> cs2_render::models::Light {
    match scene {
        Some(scene) => scene.surface_light(at, normal).unwrap_or_else(|| scene.model_light(at)),
        None => cs2_goldsrc::model_light(&gs_render::StudioLight::FULLBRIGHT),
    }
}

/// The light out in the open: `scene`'s, or the engine's full light where that does not light the
/// frame.
fn open_light(scene: Option<&Scene>) -> cs2_render::models::Light {
    scene.map_or_else(|| cs2_goldsrc::model_light(&gs_render::StudioLight::FULLBRIGHT), Scene::open_light)
}

/// A random stream's seed by where something lands [INFERENCE: CS2's callers seed theirs per
/// event].
fn seed_of(at: Vec3) -> i32 {
    (at.x.to_bits() ^ at.y.to_bits().rotate_left(11) ^ at.z.to_bits().rotate_left(22)) as i32
}

/// The control points of the sparks at `at`: 0 there, 1 how strong they are and how long their
/// trails (`env_spark`'s `Magnitude` and `TrailLength`, at their least) [INFERENCE].
fn spark_points(at: [f32; 3]) -> [flashes::Placed; 2] {
    let still = flashes::axes_of(Mat4::IDENTITY);
    [(0, at, still), (1, [1.0, 1.0, 0.0], still)]
}

/// System `name` alone, `age` seconds on, for an offline shot: started at `at` as a bullet's
/// impact on a surface facing `way`, shot from the eye at `from`, or as a tracer, when it is
/// one's, going all of `way`; and run in `world`, lit for a look `contrast` of the way from
/// CS2's ([`CONTRAST`]).
pub fn alone(vpk: &std::sync::Arc<cs2_assets::Vpk>, name: &str, [at, way, from]: [Vec3; 3], age: f32, world: Option<&Scene>, contrast: f32) -> Result<cs2_particles::world::Effect, String> {
    const STEP: f32 = 1.0 / 60.0;
    let mut effect = cs2_particles::world::Effect::new(&flashes::load(vpk, name)?, "", 1);
    let strike = cs_plugin::Strike { origin: at.to_array(), normal: way.normalize_or(Vec3::Z).to_array(), from: from.to_array(), fired: from.to_array(), texture_type: 0 };
    let points = if name.contains("weapon_tracers") {
        tracers::control_points(at, at + way, f32::INFINITY, true, 0.0).to_vec()
    } else if name == SPARKS {
        spark_points(strike.origin).to_vec()
    } else {
        impacts::control_points(&strike).to_vec()
    };
    for (cp, pos, axes) in points {
        effect.place(cp, pos, axes);
    }
    let light = light_at(world, strike.origin, strike.normal);
    log::debug!("CS2 particles {name}: the light there {light:?}");
    let thrown = IMPACTS.contains(&name) || steps::SYSTEMS.contains(&name);
    effect.light(if thrown { flashes::thrown_up(&light, contrast) } else { flashes::stood_in(&light, contrast) });
    let ground = world.map(weather::Ground::new);
    let mut left = age;
    while left > 0.0 {
        effect.view(from.to_array(), flashes::axes_of(Mat4::IDENTITY));
        effect.step(STEP.min(left), ground.as_ref().map(|g| g as &dyn cs2_particles::world::Collide));
        left -= STEP;
    }
    Ok(effect)
}

/// A model a particle is, and the light it stands in.
pub type Lit = (cs2_particles::world::ModelDraw, cs2_render::models::Light);

/// The models systems' particles are, placed in the world.
pub fn thrown_props(models: &[Lit]) -> Vec<cs2_models::Prop<'_>> {
    models
        .iter()
        .map(|(m, light)| {
            let [f, l, u] = m.axes.map(|a| Vec3::from(a) * m.scale);
            cs2_models::Prop { model: &m.model, transform: Mat4::from_cols(f.extend(0.0), l.extend(0.0), u.extend(0.0), Vec3::from(m.pos).extend(1.0)), light: *light }
        })
        .collect()
}

/// The effects running and what draws them.
pub struct Effects {
    flashes: flashes::Flashes,
    shells: shells::Shells,
    weather: weather::Weather,
    /// `None`: CS2's smoke programs did not load (the engine's gas cloud stays).
    smokes: Option<smokes::Smokes>,
    tracers: tracers::Tracers,
    /// Every gun's tracers loaded.
    tracers_loaded: bool,
}

/// What the frame's view model did, read before the frame's view model is taken
/// ([`Effects::world`]) for what follows its draw ([`Effects::bursts`]): the attachments it
/// flashed at, the shells it ejected, and the light they fall in.
pub struct Fired {
    flashes: Vec<usize>,
    shells: u32,
    light: Option<cs2_render::models::Light>,
}

/// What burst in the world this frame ([`Effects::bursts`]), for its place among the frame's
/// draws ([`Effects::smokes`]): what a smoke hides from the view, and the rest; and what the
/// frame's effects draw into its bloom alone, for the frame's post-processing.
pub struct Burst {
    hidden: Option<Arc<dyn LayerDraw>>,
    seen: Option<Arc<dyn LayerDraw>>,
    pub glow: cs2_render::post::Glow,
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
            tracers: tracers::Tracers::default(),
            tracers_loaded: false,
        }
    }

    /// Systems `names` (a grenade's burst, a gun's muzzle flash) and what they draw are
    /// loaded now, not in the frame the first of them starts in: their textures, the models
    /// of their debris, the programs of their renderers — each is run `seconds` on and drawn
    /// as it goes, to nowhere. Whether every one of them loads.
    pub fn precache(&mut self, host: &Host, layer: &mut Layer, names: &[&str], seconds: f32) -> bool {
        // Of these alone many may run at once.
        let fallbacks = names.iter().any(|n| IMPACTS.contains(n) || BLOOD.contains(n));
        self.flashes.warm((host.device, host.queue), layer, names, fallbacks, &[(0, [0.0; 3], flashes::axes_of(Mat4::IDENTITY))], seconds)
    }

    /// The guns' tracers: which each has, and their systems with what they draw, loaded now.
    pub fn precache_tracers(&mut self, host: &Host, layer: &mut Layer) {
        /// A way none of them flies in the time they are run.
        const WAY: Vec3 = Vec3::new(8000.0, 0.0, 0.0);
        const RUN: f32 = 0.25;
        self.tracers.load(layer.vpk());
        let systems = self.tracers.systems();
        let names: Vec<&str> = systems.iter().map(String::as_str).collect();
        let points = tracers::control_points(Vec3::ZERO, WAY, WAY.x, true, 0.0);
        self.tracers_loaded = !names.is_empty() && self.flashes.warm((host.device, host.queue), layer, &names, true, &points, RUN);
    }

    /// The electric sparks, what the players' steps throw up and the icons over them, loaded now.
    pub fn precache_rest(&mut self, host: &Host, layer: &mut Layer) {
        const RUN: f32 = 0.5;
        let still = flashes::axes_of(Mat4::IDENTITY);
        self.flashes.warm((host.device, host.queue), layer, &[SPARKS], true, &spark_points([0.0; 3]), RUN);
        for system in steps::SYSTEMS.iter().chain(&flashes::ICONS) {
            self.flashes.warm((host.device, host.queue), layer, &[system], true, &[(0, [0.0; 3], still)], RUN);
        }
    }

    /// The weather of a map whose own is `map` (`CEnvironment`'s type: 1 rain, 2 snow, else
    /// none), as the settings leave it, loaded now.
    pub fn precache_weather(&mut self, host: &Host, layer: &Layer, map: i32) {
        if let Some(kind) = weather::chosen(host.cvars.string(weather::SWITCH.0), map) {
            self.weather.warm(host, layer.vpk(), kind);
        }
    }

    /// The shell casings' systems `names` and the models they throw, loaded now.
    pub fn precache_shells(&mut self, host: &Host, layer: &mut Layer, names: &[String]) {
        self.shells.warm(host.device, layer, names);
    }

    /// Nothing of what runs is left: another level loads.
    pub fn clear(&mut self) {
        self.flashes.clear();
        self.shells.clear();
        self.weather.clear();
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
        for b in &frame.happened.bleeds {
            let hit = Vec3::from(b.origin);
            let from = b.from.map_or(frame.view.origin, Vec3::from);
            let feet = b.feet.map_or(hit - Vec3::Z * FEET_BELOW, Vec3::from);
            let damage = blood::damage(b);
            log::debug!("CS2 blood at {:?}: scale {} (damage ~{damage}), {}, shot from {:?}, player's feet {:?}{}", b.origin, b.scale, blood::spray(damage), b.from, b.feet, if b.viewed { ", the view's own" } else { "" });
            if !b.viewed {
                self.flashes.start(layer, blood::spray(damage), &blood::control_points(hit, from, feet), light_at(scene, b.origin, UP));
            }
            if let Some(world) = scene {
                let trace = |a: Vec3, z: Vec3| world.hit(a.to_array(), z.to_array()).map(|(f, n)| (f, Vec3::from(n)));
                let mut place = |group: &str, at: Vec3, normal: Vec3, seed: i32| {
                    world.place_decal(group, at.to_array(), normal.to_array(), seed, frame.realtime, player);
                };
                blood::bleed(hit, (hit - from).normalize_or_zero(), damage, seed_of(hit) as u32, &trace, &mut place);
            }
        }
    }

    /// CS2's blood of hits can be shown: its sprays loaded.
    pub fn bleeds(&self) -> bool {
        self.flashes.loaded(&BLOOD)
    }

    /// What the bullets throw up can be shown: every surface's system loaded.
    pub fn strikes(&self) -> bool {
        self.flashes.loaded(&IMPACTS)
    }

    /// The electric sparks can be shown.
    pub fn sparks(&self) -> bool {
        self.flashes.loaded(&[SPARKS])
    }

    /// The icons over the players can be shown.
    pub fn icons(&self) -> bool {
        self.flashes.loaded(&flashes::ICONS)
    }

    /// The bullets' tracers can be shown: every gun's loaded.
    pub fn tracers(&self) -> bool {
        self.tracers_loaded
    }

    /// csgo_weapon's weather inputs for the gun `layer` drew last (wet, frosted, its barrel's
    /// heat).
    pub fn gun_weather(&self, layer: &Layer) -> cs2_render::models::Weather {
        self.weather.gun(layer.barrel_point(weather::HEAT_AT))
    }

    /// The frame's smokes grow on in `world`, which is drawn (`lit`) or the engine's is, to be
    /// drawn by [`Effects::smokes`]; without one they are the engine's clouds.
    pub fn grow_smokes(&mut self, host: &Host, world: Option<&Scene>, lit: bool, frame: &RenderFrame) {
        let Some(smokes) = self.smokes.as_mut() else { return };
        smokes.set_contrast(contrast(host));
        match world {
            Some(world) => smokes.follow(world, lit, frame),
            None => smokes.let_go(frame),
        }
    }

    /// What stands in the world whatever the gun does, before the view model is drawn: the
    /// weather over `world`, drawn lit the CS2 way (`lit`) or not. Gives what the frame's view
    /// model fired, for [`Effects::bursts`].
    pub fn world(&mut self, host: &Host, layer: &Layer, world: Option<&Scene>, lit: bool, frame: &mut RenderFrame) -> Fired {
        self.flashes.set_contrast(contrast(host));
        let fired: Vec<usize> = frame.view_model().map(|v| v.flashes.to_vec()).unwrap_or_default();
        if let Some(world) = world
            && let Some(draw) = self.weather.frame(host, layer.vpk(), world, lit, frame, fired.len() as u32)
        {
            frame.draw(Stage::Translucent, draw);
        }
        let scene = world.filter(|_| lit);
        // The shells in the view model's light: the scene's at the eye in the CS2 world.
        let (shells, light) = frame.view_model().map_or((0, None), |v| (v.shells, Some(scene.map_or_else(|| cs2_goldsrc::model_light(&v.light), |w| w.model_light(frame.view.origin.to_array())))));
        Fired { flashes: fired, shells, light }
    }

    /// The step a player at `origin` makes on `surface`, as CS2's sounds name it, throws up what
    /// the ground there (`world`'s, drawn lit the CS2 way) has to: before the frame's
    /// [`Effects::bursts`].
    pub fn step(&mut self, layer: &Layer, world: &Scene, surface: &str, origin: [f32; 3]) {
        let Some(system) = steps::system(surface) else { return };
        let Some((at, normal)) = steps::place(Vec3::from(origin), world) else { return };
        let light = light_at(Some(world), at.to_array(), normal.to_array());
        self.flashes.step(layer, system, &[(0, at.to_array(), flashes::axes_of(Mat4::IDENTITY))], light);
    }

    /// What the frame's events start, after the view model is drawn (its attachments stand
    /// where it was drawn): the muzzle flashes of the gun (`fired`) and of the players' guns,
    /// the grenades' bursts with what they throw onto the world and their debris, the hits'
    /// blood, the bullets' impacts and tracers, the electric sparks, the icons over the players,
    /// the shells. Gives what is drawn of it in the world last ([`Effects::smokes`]).
    pub fn bursts(&mut self, host: &Host, layer: &mut Layer, world: Option<&Scene>, lit: bool, frame: &mut RenderFrame, fired: &Fired) -> Burst {
        let scene = world.filter(|_| lit);
        // (The layer goes on telling of the last gun drawn while there is none.)
        if frame.view_model().is_none() {
            self.flashes.put_away();
        }
        if !fired.flashes.is_empty() {
            let light = light_at(scene, frame.view.origin.to_array(), UP);
            for muzzle in fired.flashes.iter().filter_map(|&n| layer.muzzle(n)) {
                self.flashes.fire(layer, &muzzle, &light);
            }
        }
        for flash in frame.flashes {
            self.flashes.fire_world(layer, flash, light_at(scene, flash.origin, UP));
        }
        // A flashbang's burst where it went off (server.dll `sub_1803A1650`), an HE
        // grenade's explosion, the bomb's.
        for d in &frame.happened.detonations {
            if d.grenade == Grenade::Bomb {
                let at = Vec3::from(d.origin) + Vec3::Z * BOMB_ABOVE;
                log::debug!("CS2 bomb explosion at {at}");
                self.flashes.start(layer, BOMB, &[(0, at.to_array(), flashes::axes_of(Mat4::IDENTITY))], light_at(scene, at.to_array(), UP));
                continue;
            }
            let system = match d.grenade {
                Grenade::Flashbang => FLASHBANG_BURST,
                // CS2's `IsInsideSmokeCloud`, server.dll `sub_180326FC0`: nearer a smoke's
                // grenade than its radius and that reach together.
                Grenade::Explosive if frame.smokes.iter().any(|s| s.left > 0.0 && Vec3::from(s.origin).distance(Vec3::from(d.origin)) < HE_IN_SMOKE + SMOKE_RADIUS) => HE_BRIEF,
                Grenade::Explosive | Grenade::Bomb => match d.ground {
                    b'D' => HE_DIRT,
                    b'N' => HE_SNOW,
                    _ => HE_BASIC,
                },
            };
            self.flashes.burst(layer, system, d.origin, light_at(scene, d.origin, UP));
        }
        self.bleed(layer, scene, frame);
        for strike in &frame.happened.strikes {
            let light = light_at(scene, strike.origin, strike.normal);
            self.flashes.strike(layer, impacts::system(strike.texture_type), &impacts::control_points(strike), light);
        }
        for (system, points) in self.tracers.frame(layer, frame) {
            let light = light_at(scene, points.first().map_or(frame.view.origin.to_array(), |(_, at, _)| *at), UP);
            self.flashes.tracer(layer, system, &points, light);
        }
        for &at in &frame.happened.sparks {
            self.flashes.sparks(layer, SPARKS, &spark_points(at), light_at(scene, at, UP));
        }
        // (To be seen wherever the player is: CS2 has them in the light of the open everywhere.)
        self.flashes.icons(layer, frame.icons, open_light(scene));
        let hides = |a: Vec3, b: Vec3| smokes::hides(self.smokes.as_ref(), frame, a, b);
        let draws = self.flashes.frame(host, layer, frame.view, (frame.width, frame.height), frame.realtime, world, &hides);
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
        if let Some(draw) = draws.view_model {
            frame.draw(Stage::ViewModel, draw);
        }
        // The models their particles are (an explosion's debris, the chips of a wall), and the
        // shells' casings.
        self.shells.eject(layer, fired.shells, frame);
        let mut models = draws.models;
        models.extend(self.shells.frame(layer, frame, world, fired.light));
        if !models.is_empty() {
            let props = thrown_props(&models);
            let view_proj = gs_render::camera::view_projection(frame.view, frame.width, frame.height);
            if let Some(draw) = layer.props(host.device, &cs2_models::PropsFrame { props: &props, view_proj, eye: frame.view.origin }) {
                frame.draw(Stage::Opaque, draw);
            }
        }
        Burst { hidden: draws.hidden, seen: draws.world, glow: draws.glow }
    }

    /// The smokes, after everything else in the world: a smoke lets nothing behind it through,
    /// and takes no part in the depth a translucent draw after it would test. What burst behind
    /// one goes under it (and under the engine's own cloud of one, which goes with the frame's
    /// translucent entities), the rest over them. `world` as [`Effects::grow_smokes`] had it.
    pub fn smokes(&mut self, world: Option<&Scene>, frame: &mut RenderFrame, burst: Burst) {
        if let Some(draw) = burst.hidden {
            frame.draw(Stage::Opaque, draw);
        }
        if let (Some(smokes), Some(world)) = (self.smokes.as_mut(), world) {
            smokes.draw(world, frame);
        }
        if let Some(draw) = burst.seen {
            frame.draw(Stage::Translucent, draw);
        }
    }
}
