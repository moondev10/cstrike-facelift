//! CS2's muzzle flashes in place of the engine's sprites. As the engine's view model fires a
//! muzzle flash at one of its attachments, the CS2 gun's own particle system for its shots (its
//! model's shot event's) starts at the CS2 attachment standing in for it, placed as the system's
//! control point configuration says (following the gun), and is drawn by CS2's own `spritecard`
//! shaders after the gun, through its projection. As a player's gun fires one, CS2's same gun's
//! system starts there in its third-person configuration, turned the way the player faces, and
//! is drawn with the world's translucent things.

use std::collections::HashMap;
use std::sync::Arc;

use cs_plugin::{OverheadIcon, OverheadKind, WorldFlash};
use cs2_particles::world::{Definition, Drawn, Effect, Look, Painter, View};
use cs2_models::{Layer, Muzzle};
use cs2_render::models::Light;
use glam::{Mat4, Vec3};
use gs_render::{LayerDraw, Renderer};

use crate::Lit;

/// The configuration a first-person flash is placed by when its system has one, and a
/// third-person flash's.
const FIRST_PERSON: &str = "fps_view";
const THIRD_PERSON: &str = "thirdperson";
/// The longest step an effect runs at once (a frame missed runs as this).
const MAX_STEP: f64 = 0.1;
/// The most bullets' impacts shown at once: past them the oldest's makes room. (Not CS2's, whose
/// cheap fallbacks alone have no end: a full server's shots would pile up.)
const MOST_STRIKES: usize = 48;
/// The electric sparks likewise, each flight some hundred particles; and how far from the eye
/// they are drawn (their systems' own `m_flMaxDrawDistance`, which their root has none of).
const MOST_SPARKS: usize = 8;
const SPARKS_REACH: f32 = 1500.0;
/// The longest a tracer's particle is drawn behind it (the tracers' `m_flMaxLength`).
const LONGEST_TRAIL: f32 = 1200.0;

/// An effect running in the world, with what it is a run of and what for.
struct Running {
    definition: Definition,
    effect: Effect,
    what: What,
    /// Where it started, or, following something, is now.
    at: Vec3,
    /// The light where it started: its models are lit by it.
    light: Light,
}

/// What an effect runs for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum What {
    /// A bullet's impact.
    Strike,
    /// Electric sparks.
    Sparks,
    /// A bullet's tracer.
    Tracer,
    /// The icon over a player.
    Icon(usize, OverheadKind),
    /// Anything else.
    Event,
}

/// The flashes running (the view model's and the world's) and what draws them.
pub(crate) struct Flashes {
    definitions: HashMap<String, Option<Definition>>,
    /// The materials the systems warmed throw onto the world (an explosion's scorch): each
    /// level's world reads them as it loads ([`Flashes::thrown`]).
    thrown: Vec<String>,
    view_model: Vec<Effect>,
    world: Vec<Running>,
    /// Where the view was last frame.
    eye: Vec3,
    painter: Painter,
    /// The frame's time last run at.
    last: Option<f64>,
    /// The next flash's draws.
    seed: u32,
    /// How far they are from CS2's look ([`crate::CONTRAST`], 0–1).
    contrast: f32,
}

impl Running {
    /// A smoke `hides` it from the view: where it started; of an impact and of sparks any
    /// particle too; of a tracer all from the last of its particles, a trail's length before
    /// it, to the first.
    fn hidden(&self, hides: &dyn Fn(Vec3, Vec3) -> bool) -> bool {
        match self.what {
            What::Icon(..) | What::Event => hides(self.at, self.at),
            What::Strike | What::Sparks => hides(self.at, self.at) || self.effect.places().any(|p| hides(p.into(), p.into())),
            What::Tracer => {
                let off = |p: &[f32; 3]| self.at.distance(Vec3::from(*p));
                let Some(first) = self.effect.places().max_by(|a, b| off(a).total_cmp(&off(b))) else { return hides(self.at, self.at) };
                let last = self.effect.places().map(|p| off(&p)).fold(f32::INFINITY, f32::min);
                let way = (Vec3::from(first) - self.at).normalize_or_zero();
                hides(self.at + way * (last - LONGEST_TRAIL).max(0.0), first.into())
            }
        }
    }
}

/// The systems of the icons over the players: the one talking, and the one on the radio, which
/// CS2 ships without its renderers (its particles, green, are drawn by the other's here).
const VOICE_ICON: &str = "particles/overhead_icon_fx/speech_voice.vpcf";
const RADIO_ICON: &str = "particles/overhead_icon_fx/radio_voice.vpcf";
pub(crate) const ICONS: [&str; 2] = [VOICE_ICON, RADIO_ICON];

/// System `name` read from `vpk`.
pub(crate) fn load(vpk: &Arc<cs2_assets::Vpk>, name: &str) -> Result<Definition, String> {
    if name == RADIO_ICON { Definition::load_drawn_by(vpk, name, VOICE_ICON) } else { Definition::load(vpk, name) }
}

fn icon_system(kind: OverheadKind) -> &'static str {
    match kind {
        OverheadKind::Voice => VOICE_ICON,
        OverheadKind::Radio => RADIO_ICON,
    }
}

/// A control point placed: which, where, and its axes (forward, left, up).
pub(crate) type Placed = (usize, [f32; 3], [[f32; 3]; 3]);

/// Flashes' draw at a stage of the frame.
#[derive(Debug)]
struct FlashDraw(Drawn);

impl LayerDraw for FlashDraw {
    fn upload(&self, _write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {}

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.0.record(pass);
    }
}

/// The frame's draws of the flashes: the view model's, the world's (those a smoke hides, and
/// the others), what they draw into the frame's bloom alone (nothing of those a smoke hides:
/// it would show through), and the models the world's systems draw at their particles (an
/// explosion's debris).
pub(crate) struct Draws {
    pub view_model: Option<Arc<dyn LayerDraw>>,
    pub hidden: Option<Arc<dyn LayerDraw>>,
    pub world: Option<Arc<dyn LayerDraw>>,
    pub glow: cs2_render::post::Glow,
    pub models: Vec<Lit>,
    /// The materials the world's effects throw onto it (an explosion's scorch).
    pub projected: Vec<cs2_particles::world::ProjectedDraw>,
}

/// The scale across a projection gives (its first row's): 1 / tan of half its field of view.
pub(crate) fn focal(view_proj: Mat4) -> f32 {
    Vec3::new(view_proj.x_axis.x, view_proj.y_axis.x, view_proj.z_axis.x).length().max(1e-3)
}

/// What comes from around in `light`.
fn around(light: &Light) -> [f32; 3] {
    [0, 1, 2].map(|k| light.around.iter().map(|side| side[k]).sum::<f32>() / 6.0)
}

/// The light a particle stands in in `light`, as CS2's world programs sum it (`spritecard`'s
/// vertex program): what comes from around it, and all of the sun's, whichever way it faces;
/// `contrast` of the way ([`crate::CONTRAST`]) to a full light wherever it is.
pub(crate) fn stood_in(light: &Light, contrast: f32) -> [f32; 3] {
    let around = around(light);
    [0, 1, 2].map(|k| (around[k] + light.sun[k]).powf(1.0 - contrast))
}

/// The same for what a surface throws up, which looks its own at any `contrast`: only the sun's
/// goes down to half of it, as on the one side of a puff it falls on.
pub(crate) fn thrown_up(light: &Light, contrast: f32) -> [f32; 3] {
    let around = around(light);
    [0, 1, 2].map(|k| around[k] + light.sun[k] * (1.0 - contrast * 0.5))
}

/// A view of nothing, for what is drawn ahead to load it.
pub(crate) fn nowhere() -> View {
    View { origin: [-200.0, 0.0, 60.0], forward: [1.0, 0.0, 0.0], right: [0.0, -1.0, 0.0], up: [0.0, 0.0, 1.0], fov: 90.0, world_to_clip: Mat4::IDENTITY.to_cols_array(), size: (16, 16) }
}

/// The look under which every program of a system is drawn, for what is drawn ahead to load it.
pub(crate) const EVERY: f32 = 0.5;

/// `m`'s axes (forward, left, up).
pub(crate) fn axes_of(m: Mat4) -> [[f32; 3]; 3] {
    let axis = |v: glam::Vec4| v.truncate().normalize_or_zero().to_array();
    [axis(m.x_axis), axis(m.y_axis), axis(m.z_axis)]
}

/// What CS2's particle shaders take of the frame's `view` seen through `view_proj` over `size`.
pub(crate) fn seen(view: &gs_render::View, view_proj: Mat4, size: (u32, u32)) -> View {
    let (forward, right, up) = gs_render::camera::angle_vectors(view.angles);
    View {
        origin: view.origin.to_array(),
        forward: forward.to_array(),
        right: right.to_array(),
        up: up.to_array(),
        fov: 2.0 * (1.0 / focal(view_proj)).atan().to_degrees(),
        world_to_clip: view_proj.to_cols_array(),
        size,
    }
}

impl Flashes {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue, renderer: &Renderer) -> Flashes {
        Flashes {
            definitions: HashMap::new(),
            thrown: Vec::new(),
            view_model: Vec::new(),
            world: Vec::new(),
            eye: Vec3::ZERO,
            painter: Painter::new(device, queue, cs2_render::post::FORMAT, Some(renderer.depth_format()), cs2_render::post::samples()),
            last: None,
            seed: 1,
            contrast: 0.0,
        }
    }

    /// The effects show `contrast` of the way from CS2's look ([`crate::CONTRAST`]) from now on.
    pub(crate) fn set_contrast(&mut self, contrast: f32) {
        self.contrast = contrast;
    }

    /// Nothing of what runs is left: another level.
    pub(crate) fn clear(&mut self) {
        self.view_model.clear();
        self.world.clear();
    }

    /// No gun is in view: what it was firing went with it.
    pub(crate) fn put_away(&mut self) {
        self.view_model.clear();
    }

    /// The flash of `muzzle`, its smoke in `light`: of the gun's shot systems, the one for its
    /// attachment (a silenced one at the silencer's end, `muzzle_flash2`, where the gun has both
    /// kinds) whose configuration places it there.
    pub(crate) fn fire(&mut self, layer: &Layer, muzzle: &Muzzle, light: &Light) {
        let silencer = muzzle.attachment == "muzzle_flash2";
        let silenced = |name: &str| name.contains("silenced");
        let both = muzzle.effects.iter().any(|(n, _)| silenced(n)) && muzzle.effects.iter().any(|(n, _)| !silenced(n));
        let candidates: Vec<&(String, String)> = muzzle.effects.iter().filter(|(n, _)| !both || silenced(n) == silencer).collect();
        let mut chosen = None;
        for (name, config) in candidates {
            let Some(definition) = self.definition(layer, name) else { continue };
            let effect = [FIRST_PERSON, config.as_str()].into_iter().map(|c| Effect::new(&definition, c, self.seed)).find(|e| e.drivers().iter().any(|d| d.cp == 0 && d.attachment.as_ref().and_then(Option::as_deref) == Some(muzzle.attachment)));
            match effect {
                Some(e) => {
                    chosen = Some(e);
                    break;
                }
                None => chosen = chosen.or_else(|| Some(Effect::new(&definition, config, self.seed))),
            }
        }
        self.seed = self.seed.wrapping_add(0x9e37_79b9);
        if let Some(mut effect) = chosen {
            Self::place(&mut effect, layer, muzzle.attachment);
            effect.light(stood_in(light, self.contrast));
            self.view_model.push(effect);
        }
    }

    /// The flash of a player's gun (`flash`): CS2's same gun's shot system (an unsilenced one
    /// where it has both) in its third-person configuration (else its event's), at the muzzle,
    /// turned the way the player faces [INFERENCE: level; the entity's pitch is the model's],
    /// its fixed points where the configuration puts them, its smoke in `light`. Nothing for a
    /// gun CS2 has not.
    pub(crate) fn fire_world(&mut self, layer: &mut Layer, flash: &WorldFlash, light: Light) {
        let effects = layer.shot_effects(&flash.weapon);
        let silenced = |name: &str| name.contains("silenced");
        let Some((name, config)) = effects.iter().find(|(n, _)| !silenced(n)).or_else(|| effects.first()) else { return };
        let Some(definition) = self.definition(layer, name) else { return };
        let config = if definition.has_config(THIRD_PERSON) { THIRD_PERSON } else { config.as_str() };
        let mut effect = Effect::new(&definition, config, self.seed);
        self.seed = self.seed.wrapping_add(0x9e37_79b9);
        let (forward, left) = {
            let (s, c) = flash.angles[1].to_radians().sin_cos();
            ([c, s, 0.0], [-s, c, 0.0])
        };
        let at = Mat4::from_cols(Vec3::from(forward).extend(0.0), Vec3::from(left).extend(0.0), Vec3::Z.extend(0.0), Vec3::from(flash.origin).extend(1.0));
        let drivers: Vec<_> = effect.drivers().to_vec();
        for d in drivers {
            let m = if d.attachment.is_some() { at } else { Mat4::IDENTITY };
            effect.place(d.cp, m.transform_point3(Vec3::from(d.offset)).to_array(), axes_of(m));
        }
        effect.light(stood_in(&light, self.contrast));
        self.world.push(Running { definition, effect, what: What::Event, at: Vec3::from(flash.origin), light });
    }

    /// System `name` started in the world at `origin`, its control points all there, turned as
    /// the world is (as client.dll starts a grenade's explosion effect, `sub_1807D3280`: the
    /// system with its first control point at `m_vecExplodeEffectOrigin`), its smoke in `light`.
    pub(crate) fn burst(&mut self, layer: &Layer, name: &str, origin: [f32; 3], light: Light) {
        let Some(definition) = self.definition(layer, name) else { return };
        let mut effect = Effect::new(&definition, "", self.seed);
        self.seed = self.seed.wrapping_add(0x9e37_79b9);
        let drivers: Vec<_> = effect.drivers().to_vec();
        for d in drivers {
            effect.place(d.cp, origin, axes_of(Mat4::IDENTITY));
        }
        effect.place(0, origin, axes_of(Mat4::IDENTITY));
        effect.light(stood_in(&light, self.contrast));
        self.world.push(Running { definition, effect, what: What::Event, at: Vec3::from(origin), light });
    }

    /// Every one of the systems `names` loads (what an effect's stand-in is taken on), with
    /// what runs in its place under load where such `fallbacks` are started ([`Flashes::start`]
    /// and the like, for the systems there may be many of); and what they draw is loaded now,
    /// not as the first of them starts in a game (an HE explosion's nineteen systems' textures
    /// and its debris' models): each is run `seconds` on, its control points `cps`, and drawn as it goes, to
    /// nowhere.
    pub(crate) fn warm(&mut self, (device, queue): (&wgpu::Device, &wgpu::Queue), layer: &mut Layer, names: &[&str], fallbacks: bool, cps: &[Placed], seconds: f32) -> bool {
        const STEP: f32 = 0.05;
        let mut definitions: Vec<Definition> = Vec::new();
        for name in names {
            let Some(mut definition) = self.definition(layer, name) else { return false };
            while !definitions.iter().any(|d| d.same(&definition)) {
                let fallback = definition.fallback().filter(|_| fallbacks).map(|(name, _)| name.to_owned());
                definitions.push(definition);
                let Some(next) = fallback.and_then(|name| self.definition(layer, &name)) else { break };
                definition = next;
            }
        }
        let view = nowhere();
        for definition in &definitions {
            self.painter.prepare(device, queue, definition);
            let mut effect = Effect::new(definition, "", 1);
            for &(cp, pos, axes) in cps {
                effect.place(cp, pos, axes);
            }
            let mut models: Vec<String> = Vec::new();
            for k in 0..(seconds / STEP).ceil() as u32 {
                effect.step(STEP, None);
                if k % 4 == 0 {
                    // Drawn to warm its pipelines, not shown: a frame of its own.
                    self.painter.begin_frame();
                    drop(self.painter.draw(device, queue, &[&effect], &view, None, Look::of(EVERY)));
                    for m in effect.models() {
                        if !models.iter().any(|known| *known == *m.model) {
                            models.push(m.model.to_string());
                        }
                    }
                    for p in effect.projected() {
                        if !self.thrown.iter().any(|known| *known == *p.material) {
                            self.thrown.push(p.material.to_string());
                        }
                    }
                }
            }
            let light = cs2_goldsrc::model_light(&gs_render::StudioLight::FULLBRIGHT);
            let props: Vec<cs2_models::Prop> = models.iter().map(|m| cs2_models::Prop { model: m, transform: Mat4::IDENTITY, light }).collect();
            drop(layer.props(device, &cs2_models::PropsFrame { props: &props, view_proj: Mat4::IDENTITY, eye: Vec3::from(view.origin) }));
        }
        true
    }

    /// The materials the warmed systems throw are read into `world` now (a level's world keeps
    /// its own), not in the frame of the level's first explosion.
    pub(crate) fn thrown(&self, queue: &wgpu::Queue, layer: &Layer, world: &cs2_level::Scene) {
        let list: Vec<cs2_render::map::Projected> =
            self.thrown.iter().map(|material| cs2_render::map::Projected { material, at: Vec3::ZERO, normal: Vec3::Z, radius: 1.0, roll: 0.0, tint: [0.0; 4], depths: [0.0, 1.0], age: None }).collect();
        world.project(queue, layer.vpk(), &list);
        world.project(queue, layer.vpk(), &[]);
    }

    /// System `name` started in the world, its control points `cps` placed (each's place and
    /// axes: forward, left, up): the system that runs in its place while it has its fill of it
    /// (`m_nFallbackMaxCount`), none beyond the distance it is drawn to; its smoke in `light`.
    pub(crate) fn start(&mut self, layer: &Layer, name: &str, cps: &[Placed], light: Light) {
        self.run(layer, name, cps, What::Event, light, stood_in(&light, self.contrast));
    }

    /// The system `name` a surface throws up under a step started likewise.
    pub(crate) fn step(&mut self, layer: &Layer, name: &str, cps: &[Placed], light: Light) {
        self.run(layer, name, cps, What::Event, light, thrown_up(&light, self.contrast));
    }

    /// The system `name` of a tracer started likewise.
    pub(crate) fn tracer(&mut self, layer: &Layer, name: &str, cps: &[Placed], light: Light) {
        self.run(layer, name, cps, What::Tracer, light, stood_in(&light, self.contrast));
    }

    /// The frame's `icons` over the players: each its system, following it, run again as it
    /// ends, in `light`; those no longer there gone.
    pub(crate) fn icons(&mut self, layer: &Layer, icons: &[OverheadIcon], light: Light) {
        let what = |i: &OverheadIcon| What::Icon(i.player, i.kind);
        self.world.retain(|r| !matches!(r.what, What::Icon(..)) || icons.iter().any(|i| what(i) == r.what));
        for icon in icons {
            let at = (0, icon.origin, axes_of(Mat4::IDENTITY));
            match self.world.iter_mut().find(|r| r.what == what(icon)) {
                Some(r) => {
                    r.at = Vec3::from(icon.origin);
                    r.effect.place(at.0, at.1, at.2);
                }
                None => self.run(layer, icon_system(icon.kind), &[at], what(icon), light, stood_in(&light, self.contrast)),
            }
        }
    }

    /// The system `name` of a bullet's impact started likewise, among the [`MOST_STRIKES`]
    /// newest, its dust in `light`.
    pub(crate) fn strike(&mut self, layer: &Layer, name: &str, cps: &[Placed], light: Light) {
        self.room(What::Strike, MOST_STRIKES);
        self.run(layer, name, cps, What::Strike, light, thrown_up(&light, self.contrast));
    }

    /// The system `name` of electric sparks started likewise, among the [`MOST_SPARKS`] newest;
    /// none out of [`SPARKS_REACH`].
    pub(crate) fn sparks(&mut self, layer: &Layer, name: &str, cps: &[Placed], light: Light) {
        if cps.first().is_some_and(|(_, at, _)| self.eye.distance(Vec3::from(*at)) > SPARKS_REACH) {
            return;
        }
        self.room(What::Sparks, MOST_SPARKS);
        self.run(layer, name, cps, What::Sparks, light, stood_in(&light, self.contrast));
    }

    /// Room for one more run of `what` among `most`: the oldest makes it.
    fn room(&mut self, what: What, most: usize) {
        if self.world.iter().filter(|r| r.what == what).count() >= most
            && let Some(oldest) = self.world.iter().position(|r| r.what == what)
        {
            self.world.remove(oldest);
        }
    }

    /// System `name` started: its models in `light`, its particles in as much light as `lit`.
    fn run(&mut self, layer: &Layer, name: &str, cps: &[Placed], what: What, light: Light, lit: [f32; 3]) {
        let Some(mut definition) = self.definition(layer, name) else { return };
        let running = |world: &[Running], d: &Definition| world.iter().filter(|r| r.definition.same(d)).count();
        if let Some((fallback, most)) = definition.fallback().map(|(name, most)| (name.to_owned(), most))
            && running(&self.world, &definition) >= most
        {
            let Some(cheaper) = self.definition(layer, &fallback) else { return };
            definition = cheaper;
        }
        if cps.first().is_some_and(|(_, at, _)| self.eye.distance(Vec3::from(*at)) > definition.max_draw()) {
            return;
        }
        let mut effect = Effect::new(&definition, "", self.seed);
        self.seed = self.seed.wrapping_add(0x9e37_79b9);
        for &(cp, pos, axes) in cps {
            effect.place(cp, pos, axes);
        }
        effect.light(lit);
        let at = cps.first().map_or(Vec3::ZERO, |&(_, at, _)| Vec3::from(at));
        self.world.push(Running { definition, effect, what, at, light });
    }

    /// Every one of the systems `names` is loaded.
    pub(crate) fn loaded(&self, names: &[&str]) -> bool {
        names.iter().all(|name| self.definitions.get(*name).is_some_and(Option::is_some))
    }

    /// `name`'s definition, loaded the first time.
    fn definition(&mut self, layer: &Layer, name: &str) -> Option<Definition> {
        self.definitions
            .entry(name.to_owned())
            .or_insert_with(|| load(layer.vpk(), name).map_err(|e| log::warn!("CS2 effect {name}: {e}")).ok())
            .clone()
    }

    /// `effect`'s control points where its configuration places them on the gun drawn last
    /// (an attachment's frame, the muzzle's for the gun itself), or in the world.
    fn place(effect: &mut Effect, layer: &Layer, muzzle: &str) {
        let drivers: Vec<_> = effect.drivers().to_vec();
        for d in drivers {
            let at = match &d.attachment {
                Some(name) => layer.attachment_frame(name.as_deref().unwrap_or(muzzle)),
                None => Some(Mat4::IDENTITY),
            };
            if let Some(m) = at {
                effect.place(d.cp, m.transform_point3(Vec3::from(d.offset)).to_array(), axes_of(m));
            }
        }
    }

    /// The frame at `time`: the flashes run on, the view model's following the gun, and are
    /// drawn as `view` sees them: the view model's through the gun's projection, the world's
    /// through the world's. The world's run in `world` (what their particles land on), told
    /// where the view is; those a smoke `hides` from it, any of what lies from one point to
    /// another, are drawn apart.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn frame(&mut self, host: &cs_plugin::Host, layer: &Layer, view: &gs_render::View, size: (u32, u32), time: f64, world: Option<&cs2_level::Scene>, hides: &dyn Fn(Vec3, Vec3) -> bool) -> Draws {
        let dt = self.last.map_or(0.0, |last| (time - last).clamp(0.0, MAX_STEP)) as f32;
        self.last = Some(time);
        let muzzle = layer.muzzle(0).map(|m| m.attachment).unwrap_or("muzzle_flash");
        for effect in &mut self.view_model {
            Self::place(effect, layer, muzzle);
            effect.step(dt, None);
        }
        let ground = world.map(crate::weather::Ground::new);
        let (forward, right, up) = gs_render::camera::angle_vectors(view.angles);
        self.eye = view.origin;
        cs2_particles::threads::each(&mut self.world, |r| {
            r.effect.view(view.origin.to_array(), [forward.to_array(), (-right).to_array(), up.to_array()]);
            r.effect.step(dt, ground.as_ref().map(|g| g as &dyn cs2_particles::world::Collide));
        });
        self.view_model.retain(|e| !e.finished());
        self.world.retain(|r| !r.effect.finished());
        // One frame for all the draws: the view model's bytes are not the world's to write over.
        self.painter.begin_frame();
        let look = Look::of(self.contrast);
        let mut draw = |effects: &[&Effect], view_proj: Mat4| {
            if effects.is_empty() {
                return (None, None);
            }
            let mut drawn = self.painter.draw(host.device, host.queue, effects, &seen(view, view_proj, size), None, look);
            let glow = drawn.take_glow();
            ((!drawn.is_empty()).then(|| Arc::new(FlashDraw(drawn)) as Arc<dyn LayerDraw>), glow)
        };
        let (view_model, held) = layer.view_proj().map_or((None, None), |p| draw(&self.view_model.iter().collect::<Vec<_>>(), p));
        let mut running = [Vec::new(), Vec::new()];
        for r in &self.world {
            running[usize::from(r.hidden(hides))].push(&r.effect);
        }
        let view_proj = gs_render::camera::view_projection(view, size.0, size.1);
        let [(world, glow), (hidden, _)] = running.map(|effects| draw(&effects, view_proj));
        // The models their particles are, each effect's in the light where it started.
        let models = self.world.iter().flat_map(|r| r.effect.models().into_iter().map(|m| (m, r.light))).collect();
        Draws { view_model, hidden, world, glow: cs2_render::post::Glow { held, world: glow }, models, projected: self.world.iter().flat_map(|r| r.effect.projected()).collect() }
    }
}
