//! CS2's weather in place of the engine's: the map's own (`env_rain`, `env_snow`) or the one the
//! settings pick on any map ([`SWITCH`]). CS2's own precipitation systems
//! (`particles/rain_fx/rain.vpcf` with its splashes, `particles/rain_fx/snow.vpcf`) run around
//! the eye, kept to where the open sky is above them (the world's sky standing in for CS2's
//! precipitation volumes), and are drawn by CS2's own `spritecard` shaders with the world's
//! translucent things. And what the weather does to the gun the player holds, as csgo_weapon
//! draws it ([`models::Weather`]): wet under the rain, frosted under the snow, the frost
//! melting indoors and by the barrel's heat as it fires, its water drying.

use std::sync::Arc;

use cs2_assets::Vpk;
use cs2_level::Scene;
use cs2_particles::world::{Collide, Definition, Drawn, Effect, Look, Painter};
use cs2_render::models;
use cs_plugin::{Host, RenderFrame};
use glam::Vec3;
use gs_render::{LayerDraw, Renderer};

/// The weather switch (`cs2_weather`; an archived, hidden cvar): the map's own, none, or CS2's
/// rain or snow on any map.
pub const SWITCH: (&str, &str) = ("cs2_weather", "#CS2Port_Weather");
pub const OPTIONS: &[(&str, &str)] = &[("#CS2Port_Weather_Map", MAP), ("#CS2Port_Weather_None", "none"), ("#CS2Port_Weather_Rain", "rain"), ("#CS2Port_Weather_Snow", "snow")];
pub const MAP: &str = "map";

/// CS2's rain and snow.
const RAIN: &str = "particles/rain_fx/rain.vpcf";
const SNOW: &str = "particles/rain_fx/snow.vpcf";
/// How far over the eye the rain's control points hang (where the drops start) [INFERENCE:
/// CS2's game code places them; this has the drops fall past the eye]; the snow's hang at the
/// eye, its flakes made around it [INFERENCE].
const RAIN_OVER: f32 = 240.0;
/// How far under what is over the eye they hang when it is lower than that.
const CEILING_GAP: f32 = 16.0;
/// The longest step it runs at once (a frame missed runs as this).
const MAX_STEP: f64 = 0.1;
/// How often (game seconds) its state goes to the debug log.
const LOG_EVERY: f64 = 2.0;

/// CS2's frost (`r_csgo_frost_*`'s defaults in `client.dll`): seconds outdoors for it to grow
/// full, indoors for it to melt, for the melted frost to dry; the barrel's heat per shot (1
/// clears the whole barrel), seconds for a hot barrel to cool, and where the heat sits from the
/// shell eject (0) to the muzzle (1).
const FROST_GROW: f32 = 10.0;
const FROST_MELT: f32 = 10.0;
const FROST_DRY: f32 = 20.0;
const HEAT_PER_SHOT: f32 = 0.05;
const HEAT_COOL: f32 = 20.0;
pub(crate) const HEAT_AT: f32 = 0.33;
/// Seconds under the rain for the gun to soak, and out of it to dry [INFERENCE].
const RAIN_SOAK: f32 = 5.0;
const RAIN_DRY: f32 = 30.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Rain,
    Snow,
}

/// The weather the switch's value `choice` leaves on a map whose own is `map` (`CEnvironment`'s
/// type: 1 rain, 2 snow).
pub(crate) fn chosen(choice: &str, map: i32) -> Option<Kind> {
    match choice {
        "none" => None,
        "rain" => Some(Kind::Rain),
        "snow" => Some(Kind::Snow),
        _ => match map {
            1 => Some(Kind::Rain),
            2 => Some(Kind::Snow),
            _ => None,
        },
    }
}

/// What the weather has done to the gun: how soaked it is (0–1) and for how long it has been
/// wet; its frost now, the most it had since it last thawed and dried, the water melted from it;
/// its barrel's heat.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Gun {
    soaked: f32,
    wet_for: f32,
    frost: f32,
    peak: f32,
    water: f32,
    heat: f32,
}

impl Gun {
    /// A step of `dt` seconds in `weather`, under the open sky or not, `shots` fired.
    fn step(&mut self, dt: f32, weather: Option<Kind>, outdoors: bool, shots: u32) {
        let raining = outdoors && weather == Some(Kind::Rain);
        self.soaked = if raining { (self.soaked + dt / RAIN_SOAK).min(1.0) } else { (self.soaked - dt / RAIN_DRY).max(0.0) };
        self.wet_for = if self.soaked > 0.0 { self.wet_for + dt } else { 0.0 };
        if outdoors && weather == Some(Kind::Snow) {
            self.frost = (self.frost + dt / FROST_GROW).min(1.0);
            self.peak = self.peak.max(self.frost);
        } else {
            let melted = self.frost.min(dt / FROST_MELT);
            self.frost -= melted;
            self.water += melted;
        }
        self.water = (self.water - dt * self.peak / FROST_DRY).clamp(0.0, (self.peak - self.frost).max(0.0));
        if self.frost <= 0.0 && self.water <= 0.0 {
            self.peak = 0.0;
        }
        self.heat = (self.heat + shots as f32 * HEAT_PER_SHOT - dt / HEAT_COOL).clamp(0.0, 1.0);
    }

    /// csgo_weapon's inputs for it, its barrel's heat at `barrel` (model space).
    fn shading(&self, weather: Option<Kind>, barrel: Option<[f32; 3]>) -> models::Weather {
        let strength = if weather == Some(Kind::Rain) { 1.0 } else { f32::from(self.soaked > 0.0) };
        let heat = barrel.map_or([0.0; 4], |[x, y, z]| [x, y, z, self.heat]);
        models::Weather { rain_exposure: self.soaked, rain_timer: self.wet_for, rain_strength: strength, frost: [self.frost, self.peak, self.water, 0.0], heat }
    }
}

/// The weather running, what draws it, and what it did to the gun.
pub(crate) struct Weather {
    /// Each kind's system, loaded at its first fall; `None` inside when it does not load.
    rain: Option<Option<Definition>>,
    snow: Option<Option<Definition>>,
    running: Option<(Kind, Effect)>,
    painter: Painter,
    last: Option<f64>,
    /// When its state last went to the log.
    logged: f64,
    /// The weather of the last frame.
    now: Option<Kind>,
    gun: Gun,
}

/// The weather's draw with the world's translucent things.
#[derive(Debug)]
struct WeatherDraw(Drawn);

impl LayerDraw for WeatherDraw {
    fn upload(&self, _write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {}

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.0.record(pass);
    }
}

/// The level's world as CS2's particles meet it (the weather, the shells).
pub(crate) struct Ground<'a> {
    solids: cs2_level::Solids<'a>,
    light: Arc<cs2_level::SceneLight>,
}

impl Ground<'_> {
    pub(crate) fn new(world: &Scene) -> Ground<'_> {
        Ground { solids: world.solids(), light: world.light() }
    }
}

impl Collide for Ground<'_> {
    fn hit(&self, from: [f32; 3], to: [f32; 3]) -> Option<(f32, [f32; 3])> {
        self.solids.hit(from, to)
    }

    fn open_sky(&self, p: [f32; 3]) -> bool {
        self.light.open_sky(p)
    }
}

impl Weather {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue, renderer: &Renderer) -> Weather {
        let painter = Painter::new(device, queue, cs2_render::post::FORMAT, Some(renderer.depth_format()), cs2_render::post::samples());
        Weather { rain: None, snow: None, running: None, painter, last: None, logged: f64::MIN, now: None, gun: Gun::default() }
    }

    /// `kind`'s system read from `vpk` the first time.
    fn definition(&mut self, vpk: &Arc<Vpk>, kind: Kind) -> Option<&Definition> {
        let (slot, path) = match kind {
            Kind::Rain => (&mut self.rain, RAIN),
            Kind::Snow => (&mut self.snow, SNOW),
        };
        slot.get_or_insert_with(|| Definition::load(vpk, path).map_err(|e| log::warn!("CS2 weather {path}: {e}")).ok()).as_ref()
    }

    /// `kind`'s system and what draws it are loaded now, not in the frame its first drop falls
    /// in: it is run a moment and drawn as it goes, to nowhere.
    pub(crate) fn warm(&mut self, host: &Host, vpk: &Arc<Vpk>, kind: Kind) {
        const STEP: f32 = 0.1;
        const STEPS: usize = 10;
        let loaded = matches!((kind, &self.rain, &self.snow), (Kind::Rain, Some(_), _) | (Kind::Snow, _, Some(_)));
        let Some(definition) = self.definition(vpk, kind).filter(|_| !loaded).cloned() else { return };
        self.painter.prepare(host.device, host.queue, &definition);
        let mut effect = Effect::new(&definition, "", 1);
        for _ in 0..STEPS {
            effect.step(STEP, None);
            self.painter.begin_frame();
            drop(self.painter.draw(host.device, host.queue, &[&effect], &crate::flashes::nowhere(), None, Look::of(crate::flashes::EVERY)));
        }
    }

    /// Nothing falls until the next frame: another level.
    pub(crate) fn clear(&mut self) {
        self.running = None;
    }

    /// The frame: the weather the switch ([`SWITCH`]) leaves on the map runs on around the eye in
    /// `world` and is drawn as the frame's view sees it, in the light of `world` where that lights
    /// the frame (`lit`); the gun takes it, `shots` fired. `None` with nothing to draw.
    pub(crate) fn frame(&mut self, host: &Host, vpk: &Arc<Vpk>, world: &Scene, lit: bool, frame: &RenderFrame, shots: u32) -> Option<Arc<dyn LayerDraw>> {
        let kind = chosen(host.cvars.string(SWITCH.0), frame.weather);
        let dt = self.last.map_or(0.0, |last| (frame.realtime - last).clamp(0.0, MAX_STEP)) as f32;
        self.last = Some(frame.realtime);
        self.now = kind;
        let view = frame.view;
        let eye = view.origin.to_array();
        self.gun.step(dt, kind, world.open_sky(eye), shots);
        let Some(kind) = kind else {
            self.running = None;
            return None;
        };
        if self.running.as_ref().is_none_or(|(k, _)| *k != kind) {
            let effect = Effect::new(self.definition(vpk, kind)?, "", 1);
            self.running = Some((kind, effect));
        }
        let contrast = crate::contrast(host);
        let (_, effect) = self.running.as_mut()?;
        // Over the eye under the sky (or a roof where it is lower).
        let over = if kind == Kind::Rain { RAIN_OVER } else { 0.0 };
        let room = world.trace(eye, [eye[0], eye[1], eye[2] + over]).map_or(over, |f| (f * over - CEILING_GAP).max(0.0));
        let at = (view.origin + Vec3::new(0.0, 0.0, room)).to_array();
        let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        for cp in 0..2 {
            effect.place(cp, at, axes);
        }
        // (It falls out in the open, wherever it is seen from.)
        effect.light(crate::flashes::stood_in(&crate::open_light(Some(world).filter(|_| lit)), contrast));
        effect.step(dt, Some(&Ground::new(world)));
        if frame.realtime >= self.logged + LOG_EVERY {
            self.logged = frame.realtime;
            log::debug!("CS2 {kind:?} at {at:?} (open sky there: {}): particles {:?}, the gun {:?}", world.open_sky(at), effect.counts(), self.gun);
        }
        let size = (frame.width, frame.height);
        let seen = crate::flashes::seen(view, gs_render::camera::view_projection(view, size.0, size.1), size);
        self.painter.begin_frame();
        let drawn = self.painter.draw(host.device, host.queue, &[&*effect], &seen, None, Look::of(contrast));
        (!drawn.is_empty()).then(|| Arc::new(WeatherDraw(drawn)) as Arc<dyn LayerDraw>)
    }

    /// csgo_weapon's weather inputs for the gun, its barrel's heat at `barrel` (its model space).
    pub(crate) fn gun(&self, barrel: Option<[f32; 3]>) -> models::Weather {
        self.gun.shading(self.now, barrel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_overrides_the_maps_weather() {
        assert_eq!(chosen(MAP, 1), Some(Kind::Rain));
        assert_eq!(chosen(MAP, 2), Some(Kind::Snow));
        assert_eq!(chosen(MAP, 0), None);
        assert_eq!(chosen("none", 1), None, "a raining map dry");
        assert_eq!(chosen("snow", 1), Some(Kind::Snow));
        assert_eq!(chosen("rain", 0), Some(Kind::Rain), "rain on a dry map");
    }

    #[test]
    fn frost_grows_outdoors_melts_indoors_and_its_water_dries() {
        let mut gun = Gun::default();
        for _ in 0..50 {
            gun.step(0.1, Some(Kind::Snow), true, 0);
        }
        assert!((gun.frost - 0.5).abs() < 1e-4 && gun.peak == gun.frost, "half grown in half the grow time: {gun:?}");
        for _ in 0..30 {
            gun.step(0.1, Some(Kind::Snow), false, 0);
        }
        assert!(gun.frost < 0.5 && gun.water > 0.0 && gun.water <= gun.peak - gun.frost + 1e-6, "melting indoors into water: {gun:?}");
        for _ in 0..400 {
            gun.step(0.1, None, false, 0);
        }
        assert_eq!((gun.frost, gun.water, gun.peak), (0.0, 0.0, 0.0), "thawed and dry");
    }

    #[test]
    fn rain_soaks_the_gun_outdoors_only_and_shots_heat_its_barrel() {
        let mut gun = Gun::default();
        gun.step(1.0, Some(Kind::Rain), false, 0);
        assert_eq!(gun.soaked, 0.0, "dry under a roof");
        gun.step(1.0, Some(Kind::Rain), true, 10);
        assert!((gun.soaked - 1.0 / RAIN_SOAK).abs() < 1e-6);
        assert!((gun.heat - (10.0 * HEAT_PER_SHOT - 1.0 / HEAT_COOL)).abs() < 1e-6, "ten shots' heat, a second cooled: {}", gun.heat);
    }
}
