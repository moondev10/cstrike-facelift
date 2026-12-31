//! A layer over the engine: Counter-Strike 2 models, read from the installed CS2, drawn in
//! place of the view model (and, when asked, of the player models: [`players`]). The engine
//! renders as before; the game asks this layer for draws to put in the frame's pass at a
//! [`gs_render::Stage`] (with the view model, or after the opaque entities) and leaves out the
//! models it replaces.
//! Nothing here touches the network or the game: shots, timings and sounds stay the engine's,
//! and the server sees the original client.
//!
//! The gun (or knife) is held by CS2's first-person arms — the team's agent's sleeves with its
//! own or the chosen gloves — placed and projected like CS2's view model (`viewmodel_fov` and
//! `viewmodel_offset_*` at their defaults) and animated by CS2's own animation graph
//! ([`animgraph`]), which the engine view model's sequences drive ([`driver`]). Skins are made
//! at load like CS2 makes them: the paint kit's composite material run by the paint's own
//! compiled shader ([`cs2_render::models::composite`]).

mod change;
mod charm;
pub mod chickens;
mod driver;
mod hostages;
mod inspect;
mod loader;
mod modules;
mod motion;
mod players;
mod props;
mod retarget;
mod standing;
mod unfold;
mod vanity;
mod world;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

pub use cs_client::weapons::WeaponAction;
use cs2_assets::compmat::CompositeMaterial;
use cs2_assets::{Material, Vpk, read_resource};
use cs2_render::models::compositor::Compositor;
use cs2_render::models::{self, GpuModel, StickerDraw, Weather, composite};
use cs2_render::vfx::textures::Textures;
use glam::camera::rh::{proj::directx, view};
use glam::{Mat4, Vec3};
use gs_render::LayerDraw;
pub use hostages::{HOSTAGE_LOOKS, HostageModel, HostagesFrame};
pub use players::{PlayerModel, PlayersDraws, PlayersFrame};
pub use props::{Prop, PropsFrame};
pub use inspect::{InspectFrame, InspectItem};
pub use vanity::{VanityFrame, vanity_weapons};
pub use world::{Holder, WorldFrame, WorldModel};
pub use motion::MotionInput;
use cs2_anim::{animgraph, rig};
use cs2_items::stattrak::{Counter, Counts};
use cs2_items::{Catalog, Loadout, TeamLoadout, loadout, valid, weapons};
use loader::{Jobs, Loaded, Loader, Want};
use modules::Modules;
use rig::{Binding, Rig};

/// CS2's view model cvars: name, default, least and greatest value. `viewmodel_fov` is
/// horizontal degrees at 4:3, widened with the aspect ratio; `viewmodel_offset_x` / `_y` / `_z`
/// move the view model right, forward and up.
pub const VIEWMODEL_CVARS: [(&str, f32, f32, f32); 4] = [
    ("viewmodel_fov", 60.0, 54.0, 68.0),
    ("viewmodel_offset_x", 1.0, -2.0, 2.5),
    ("viewmodel_offset_y", 1.0, -2.0, 2.0),
    ("viewmodel_offset_z", -1.0, -2.0, 2.0),
];

/// The graph advanced by `time` in steps of [`MAX_STEP`] at most, the driver told of each
/// step's events; the sound events of the last step go to `sounds` (those of the steps before
/// it, long over, are not heard). The pose after the last step.
#[allow(clippy::too_many_arguments)]
pub(crate) fn advance(
    player: &mut animgraph::Player,
    driver: &mut driver::Driver,
    time: f32,
    ammo: Option<(i32, i32)>,
    graphs: &mut animgraph::Library,
    vpk: &Vpk,
    rig: &Rig,
    sounds: Option<&mut Vec<String>>,
) -> Option<rig::Locals> {
    let mut left = time;
    loop {
        let step = left.min(MAX_STEP);
        left -= step;
        let locals = player.update(step, driver.params(ammo), graphs, vpk, rig);
        driver.events(player.events());
        if left <= 0.0 {
            if let Some(sounds) = sounds {
                sounds.extend(player.sounds().map(str::to_owned));
            }
            return locals;
        }
    }
}

/// `value` of view model cvar `i` held in its range (as CS2 holds it).
fn viewmodel_cvar(i: usize, value: f32) -> f32 {
    let (_, default, least, greatest) = VIEWMODEL_CVARS[i];
    if value.is_finite() { value.clamp(least, greatest) } else { default }
}
/// The view model projection's depth planes.
const NEAR: f32 = 1.0;
const FAR: f32 = 1024.0;
/// The view model's animation graph, which picks each weapon's own by `weapon_type`.
const VIEWMODEL_GRAPH: &str = "animation/graphs/viewmodel/viewmodel.vnmgraph";
/// The longest step the graph is advanced by at once: a longer time passes in such steps.
const MAX_STEP: f32 = 0.25;
/// The longest time the graph is advanced by for a frame (the gun not drawn meanwhile, a
/// pause): what it plays is over by then.
const MAX_UNSEEN: f64 = 4.0;
/// An action the engine times is measured in steps of this many seconds, up to the limit.
const PROBE: (f32, f32) = (1.0 / 120.0, 8.0);
/// The paces an action may be played at to be ready with the engine in CS2's look: within
/// ±15 % of its own a change of pace goes unseen; past it, the rest of the difference is left (a
/// shot cuts what is left of an action anyway). In time with the game
/// ([`ViewModelFrame::in_time`]) whatever pace that takes. And the shortest engine time matched:
/// a hair left of an action is not stretched for.
const PACE: (f32, f32) = (0.87, 1.15);
const SHORTEST_TIMED: f32 = 0.05;
/// The guns whose shot works a bolt or a pump, which the game waits for before the next shot
/// (`CAWP`, `CSCOUT`, `CM3`'s `m_flNextPrimaryAttack`): in time with the game their shot is
/// timed too.
const CYCLED: [&str; 3] = ["v_awp.mdl", "v_scout.mdl", "v_m3.mdl"];
/// The shotguns' shell reload as the game times it (`CM3::Reload`, `CXM1014::Reload`): its
/// start, then a shell every so many seconds, each credited as its time is up.
const SHELL_START: f32 = 0.55;
const SHELLS: [(&str, f32); 2] = [("v_m3.mdl", 0.45), ("v_xm1014.mdl", 0.30)];

/// The seconds the game takes from `action` of shotgun `key` to crediting the shell it starts
/// ([`SHELLS`]): the reload's start and its first shell, or one shell.
fn shell_time(key: &str, action: Option<WeaponAction>) -> Option<f32> {
    let (_, shell) = SHELLS.iter().find(|(k, _)| *k == key)?;
    match action? {
        WeaponAction::ReloadStart => Some(SHELL_START + shell),
        WeaponAction::ReloadInsert => Some(*shell),
        _ => None,
    }
}

/// The engine's view model this frame.
pub struct ViewModelFrame<'a> {
    /// The rendered view and its viewport; the view model is projected from its camera.
    pub view: &'a gs_render::View,
    pub width: u32,
    pub height: u32,
    /// The engine view model (`models/v_ak47.mdl`).
    pub model: &'a str,
    /// `refdef.gun_origin` / `gun_angles` (the view model entity, bob included; the gun's pitch
    /// inverted), where the gun goes without [`ViewModelFrame::motion`].
    pub origin: [f32; 3],
    pub angles: [f32; 3],
    /// CS2's own motion of the gun off the eye ([`motion`]) in place of the pose above.
    pub motion: Option<MotionInput>,
    /// `viewmodel_fov` and `viewmodel_offset_x` / `_y` / `_z` ([`VIEWMODEL_CVARS`]; held in
    /// their ranges here).
    pub fov: f32,
    pub offset: [f32; 3],
    /// The light the view model is drawn in.
    pub light: models::Light,
    /// What the game's weapon code started since the last frame, if anything, and whether the
    /// gun's silencer is on once what plays has played.
    pub action: Option<WeaponAction>,
    /// The seconds since that started (0 when it starts with this frame): the gun was not
    /// drawn meanwhile and what it started plays from then.
    pub action_age: f32,
    pub silenced: bool,
    /// The frames' clock (`realtime`: their steps added up). Not `cl.time`, which the engine
    /// pulls toward the server's and which stalls, runs fast and steps back as it does: the
    /// gun's animation went as unevenly on a connection whose delay varies.
    pub time: f64,
    /// The engine mirrors its model: right-handed for the guns (authored left-handed), left-handed
    /// for the knife (authored right-handed).
    pub mirrored: bool,
    /// The local player's own, drawn as their loadout says; else that of the player watched
    /// through their eyes, drawn as it comes ([`Layer::worn`]).
    pub own: bool,
    /// The team of the player whose it is (`TeamInfo`: 1 T, 2 CT, else none).
    pub team: i32,
    /// The current weapon's clip and its ammo in reserve, as the HUD shows them.
    pub ammo: Option<(i32, i32)>,
    /// The seconds before the player may attack again: how long the engine's draw, reload,
    /// silencer change or shot playing still holds them; its CS2 animation is played to be
    /// ready with it. `None` when unknown (watching someone).
    pub busy_for: Option<f32>,
    /// Every action the game times ends with it, whatever pace that takes: a draw, a reload, a
    /// silencer change and a bolt's or pump's shot played whole by then, a shotgun's shells
    /// going in as the game's do (`cs2_viewmodel_sync`). Else CS2's look: near CS2's own pace,
    /// ready at CS2's ready moment (a silencer's turn), the shots and shells at CS2's pace.
    pub in_time: bool,
    /// CS2's weather on the gun and the arms.
    pub weather: Weather,
    /// The gun and the arms cast their shadows on themselves (CS2's `csm_viewmodel_shadows`).
    pub shadows: bool,
}

pub struct Layer {
    vpk: Arc<Vpk>,
    queue: wgpu::Queue,
    pipeline: Arc<models::Pipeline>,
    /// The sun's shadow maps the models and the world drawn with them share.
    shadows: Arc<cs2_render::shadows::Shadows>,
    /// What loads the models, and the thread loading those the frames ask for ([`loader`]):
    /// a model is drawn from the frame it is ready in.
    loader: Arc<Mutex<Loader>>,
    jobs: Jobs,
    /// What was asked for ahead ([`Layer::precache`]): asked again when the loadout changes.
    ahead: Vec<Want>,
    /// What is loaded as an earlier loadout had it ([`change`]): drawn so until what is loaded in
    /// its place, asked for once it is drawn, is here.
    outdated: HashSet<Want>,
    /// The game's language (`russian`), the item names'.
    language: String,
    loadout: Loadout,
    /// Each wearer's arms ([`wearer`]: the local player on either team, then another player on
    /// either), asked for at their first draw; `Some(None)` after a failed load (not retried).
    arms: [Option<Option<Arms>>; 4],
    /// Guns by wearer and engine view model file name (lowercase), asked for at their first
    /// draw; `None` after a failed load (not retried).
    view_models: HashMap<(usize, String), Option<ViewModel>>,
    /// The last frame's view model is still loading: nothing of it was drawn.
    view_model_loading: bool,
    /// What the game's weapon code started on a gun while it was loading: played from the
    /// frame the gun is first drawn in.
    missed: Option<((usize, String), WeaponAction)>,
    /// The animation graphs and clips read so far.
    graphs: animgraph::Library,
    /// The view model drawn last and the time it was drawn at.
    held: Option<((usize, String), f64)>,
    /// The gun drawn last frame: its model, posed, placed and projected, the CS2 attachment
    /// standing in for each engine attachment, and its muzzle flashes' particle systems.
    drawn: Option<DrawnGun>,
    /// The look-at and reload keys: down, and pressed since the last frame.
    keys: driver::Keys,
    /// The player asked for the gun in the left hand or the right one: it is drawn again there
    /// once it is.
    hand_asked: Option<bool>,
    /// The loadout team of the last frame drawn.
    team: Option<usize>,
    /// The sound events the view model's clips started since [`Layer::take_sounds`] last ran.
    sounds: Vec<String>,
    /// The shot effects of CS2's guns read so far, by engine model file name (lowercase).
    shot_effects: HashMap<String, Arc<[(String, String)]>>,
    /// The models drawn as they are ([`Layer::props`]), asked for at their first draw (`None`
    /// after a failed load, not retried), and a uniform for each copy drawn in a frame.
    props: HashMap<String, Option<Arc<GpuModel>>>,
    prop_instances: Vec<Arc<models::Instance>>,
    /// CS2's weapons in the world ([`world`]) by wearer and the engine view model naming them,
    /// asked for at their first draw (`None` after a failed load, not retried), and a uniform
    /// for each drawn in a frame.
    world: HashMap<(usize, &'static str), Option<world::WorldWeapon>>,
    world_instances: Vec<Arc<models::Instance>>,
    /// Where each CS2 weapon (by its model) goes on the engine models of it met so far, whoever
    /// has it.
    places: HashMap<String, Vec<world::Laid>>,
    /// The grenades on their own drawn last frame, and the clock then ([`world::GrenadeTrack`]).
    grenades: Vec<world::GrenadeTrack>,
    grenades_at: f64,
    /// Each team's agent for the players, asked for when the layer is made; `Some(None)` after
    /// a failed load (not retried).
    agents: [Option<Option<players::Agent>>; 2],
    /// CS2's hostage in each of its looks, asked for on a map with hostages (`Some(None)` after a
    /// failed load, not retried), a uniform for each drawn in a frame, and the level's hostages
    /// (their entities) in the order first seen, which gives each its look.
    hostages: [Option<Option<hostages::Hostage>>; HOSTAGE_LOOKS],
    hostage_instances: Vec<Arc<models::Instance>>,
    hostage_entities: Vec<usize>,
    /// The chickens' models in the plumages the last ones drawn have, asked for at their first
    /// draw (`None` after a failed load, not retried), and a uniform for each and its hat.
    chickens: HashMap<chickens::Plumage, Option<Box<chickens::Bird>>>,
    chicken_instances: Vec<Arc<models::Instance>>,
    /// CS2's view model motion between frames.
    motion: motion::Motion,
    /// The main menu's agent ([`vanity`]) for the team and weapon it was last drawn with.
    vanity: Option<Shown<vanity::AgentKey, vanity::Vanity>>,
    /// The item inspected ([`inspect`]) for the team and item it was last drawn with.
    inspected: Option<Shown<(usize, InspectItem), inspect::Inspected>>,
    /// The kills the StatTrak™ counters show.
    counter: Counter,
    /// When the layer was made.
    started: std::time::Instant,
}

/// What a menu shows, loaded where it is drawn.
struct Shown<K, T> {
    key: K,
    /// `None` after a failed load.
    it: Option<T>,
    /// The loadout has it otherwise since: loaded again as it is next drawn, this one held till
    /// then for what of it stays the same ([`loader::Gun`]).
    outdated: bool,
}

/// The gun as drawn last frame ([`Layer::drawn`]).
struct DrawnGun {
    model: Arc<GpuModel>,
    posed: Vec<Mat4>,
    root: Mat4,
    view_proj: Mat4,
    attachments: [&'static str; 4],
    muzzles: Arc<[(String, String)]>,
    shells: Arc<[(String, String)]>,
}

/// A muzzle flash of the drawn gun at an engine attachment: the CS2 attachment standing in
/// for it, and the particle systems the gun's model starts as it shoots (each with the control
/// point configuration its event names).
#[derive(Debug, Clone)]
pub struct Muzzle {
    pub attachment: &'static str,
    pub effects: Arc<[(String, String)]>,
}

/// Particle systems, each with the control point configuration it starts in.
type Systems = Vec<(String, String)>;

/// The particle systems a CS2 model's animations start (`AE_CL_CREATE_PARTICLE_EFFECT_CFG`),
/// each with the control point configuration its event names: its muzzle flashes, then its
/// shell casings (`…shell_casing…`).
fn gun_effects(vpk: &Vpk, model: &str) -> (Systems, Systems) {
    fn walk(v: &cs2_assets::kv3::Value, out: &mut Systems) {
        if let Some(e) = v.get("m_EventData")
            && v.str("m_sEventName").is_some_and(|n| n.starts_with("AE_CL_CREATE_PARTICLE_EFFECT"))
            && let Some(name) = e.str("name").filter(|n| n.ends_with(".vpcf"))
        {
            let entry = (name.to_owned(), e.str("config").unwrap_or("").to_owned());
            if !out.contains(&entry) {
                out.push(entry);
            }
        }
        match v {
            cs2_assets::kv3::Value::Array(items) => items.iter().for_each(|x| walk(x, out)),
            cs2_assets::kv3::Value::Object(members) => members.iter().for_each(|(_, x)| walk(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    if let Ok(res) = read_resource(vpk, model)
        && let Some(Ok(anim)) = res.data(b"ANIM").map(cs2_assets::kv3::parse)
    {
        walk(&anim, &mut out);
    }
    out.into_iter().partition(|(name, _)| !name.contains("shell_casing"))
}

/// The agent's first-person sleeves (with its gloves, or without them under chosen gloves) and
/// the chosen gloves, each bound to the arms skeleton.
struct Arms {
    parts: Vec<(Arc<GpuModel>, Binding)>,
}

struct ViewModel {
    rig: Rig,
    model: Arc<GpuModel>,
    binding: Binding,
    /// The CS2 attachment standing in for each engine attachment.
    attachments: [&'static str; 4],
    /// The particle systems of its shots and its shell casings ([`gun_effects`]).
    muzzles: Arc<[(String, String)]>,
    shells: Arc<[(String, String)]>,
    /// The charm hanging from the gun.
    charm: Option<charm::Charm>,
    /// Its StatTrak™ counter and its name tag.
    modules: Modules,
    /// The animation graph's weapon (`weapon_ak47`), category, the clip size and whether the
    /// legacy mesh is drawn.
    weapon_type: String,
    category: &'static str,
    clip: i32,
    legacy: bool,
    /// The graph playing while the gun is held, and what drives it.
    playing: Option<(animgraph::Player, driver::Driver)>,
}

/// The particle systems CS2's first-person clips of a gun (those under
/// `animation/anims/viewmodel/<folder>/`) start as it shoots (`CNmParticleEvent`), each with
/// its configuration: its muzzle flashes (tagged `muzzleflash`: the systems made for the
/// first person, `…_fps`, a third the size of the world model's), then its shell casings.
fn clip_effects(vpk: &Vpk, folder: &str) -> (Systems, Systems) {
    let prefix = format!("animation/anims/viewmodel/{folder}/");
    let mut clips: Vec<&str> = vpk.paths().filter(|p| p.starts_with(&prefix) && p.ends_with(".vnmclip_c")).collect();
    clips.sort_unstable();
    let (mut flashes, mut casings) = (Systems::new(), Systems::new());
    for path in clips {
        let events = read_resource(vpk, path.trim_end_matches("_c")).and_then(|r| cs2_assets::clip_particles(&r));
        for e in events.map_err(|e| log::warn!("CS2 clip {path}: {e}")).unwrap_or_default() {
            let into = if e.system.contains("shell_casing") {
                &mut casings
            } else if e.tags.split_whitespace().any(|t| t == "muzzleflash") {
                &mut flashes
            } else {
                continue;
            };
            let entry = (e.system, e.config);
            if !into.contains(&entry) {
                into.push(entry);
            }
        }
    }
    (flashes, casings)
}

/// What the view model of the gun at `model` with first-person clips under `folder` starts as
/// it shoots: its clips' systems, else (a gun with none of its own) its model's.
pub(crate) fn view_model_effects(vpk: &Vpk, model: &str, folder: &str) -> (Systems, Systems) {
    let (flashes, casings) = clip_effects(vpk, folder);
    if !flashes.is_empty() && !casings.is_empty() {
        return (flashes, casings);
    }
    let (model_flashes, model_casings) = gun_effects(vpk, model);
    (if flashes.is_empty() { model_flashes } else { flashes }, if casings.is_empty() { model_casings } else { casings })
}

/// CS2's environment cubemaps for reflections (by name; the file names end in a hash), in order
/// of preference: the de_dust lighting the tools preview with, a generic exterior.
const ENVIRONMENTS: &[&str] = &["materials/editor/toolscene_lighting_de_dust_cubemap_exr_", "materials/cubemaps/cubemap_exterior_01_exr_"];

/// Each team's agent model when the schema cannot be read.
const FALLBACK_AGENTS: [&str; 2] = ["agents/models/tm_phoenix/tm_phoenix.vmdl", "agents/models/ctm_sas/ctm_sas.vmdl"];

/// A skin to make for a model: the paint kit's composite material, the item it is made for,
/// and whether the paint goes on the gun's legacy (CS:GO) mesh.
struct SkinPlan {
    doc: CompositeMaterial,
    instance: composite::Instance,
    legacy: bool,
}

/// How a model is finished: the skin made for its materials, the stickers on its gun, or a
/// material standing in for all of its own (a community charm's).
#[derive(Clone, Copy)]
struct Finish<'a> {
    skin: Option<&'a SkinPlan>,
    stickers: &'a [StickerDraw],
    material: Option<&'a Material>,
}

/// Composite materials and materials read from CS2's package.
struct VpkSources<'a>(&'a Vpk);

impl composite::Sources for VpkSources<'_> {
    fn composite(&mut self, path: &str) -> Option<CompositeMaterial> {
        read_resource(self.0, path).and_then(|r| CompositeMaterial::parse(&r)).map_err(|e| log::warn!("CS2 composite material {path}: {e}")).ok()
    }
    fn material(&mut self, path: &str) -> Option<Material> {
        read_resource(self.0, path).and_then(|r| Material::parse(&r)).map_err(|e| log::warn!("CS2 material {path}: {e}")).ok()
    }
}

impl Layer {
    /// Opens the installed CS2 and builds the pipeline for the engine's frame targets; refused on
    /// a device that cannot sample the model shader's textures in one stage (wgpu's OpenGL
    /// backend allows 16). Item names are in `language`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, formats: (wgpu::TextureFormat, wgpu::TextureFormat), samples: u32, loadout: Loadout, language: &str) -> cs2_assets::Result<Self> {
        let (color_format, depth_format) = formats;
        let limit = device.limits().max_sampled_textures_per_shader_stage;
        if limit < models::FRAGMENT_TEXTURES {
            return Err(cs2_assets::Error::Unsupported(format!("the renderer samples {limit} textures per shader stage, CS2 models need {}", models::FRAGMENT_TEXTURES)));
        }
        let vpk = cs2_assets::package()?;
        let mut textures = Textures::new(device);
        let env = ENVIRONMENTS
            .iter()
            .filter_map(|prefix| vpk.paths().find(|p| p.starts_with(prefix) && p.ends_with(".vtex_c")).map(str::to_owned))
            .find_map(|path| textures.get(device, queue, &vpk, &path, false))
            .unwrap_or_else(|| {
                log::warn!("CS2: no environment cubemap; reflections are flat grey");
                textures.solid_cube(device, queue, [96, 96, 96, 255])
            });
        // csgo_weapon's per-view textures: its BRDF lookup's layer 1, its rain ripples, its frost.
        let brdf_lut = textures.layer(device, queue, &vpk, "textures/dev/brdf_lut.vtex", 1).unwrap_or_else(|| textures.solid(device, queue, [0, 255, 0, 255], false));
        let rain = textures.get(device, queue, &vpk, "materials/dev/rain_ripples.vtex", false).unwrap_or_else(|| textures.solid(device, queue, [128, 128, 0, 0], false));
        let frost = textures.get(device, queue, &vpk, "materials/dev/frost.vtex", false).unwrap_or_else(|| textures.solid(device, queue, [128, 128, 128, 0], false));
        let shadows = cs2_render::shadows::Shadows::new(device);
        let shared = models::Shared { env: &env, brdf_lut: &brdf_lut, rain: &rain, frost: &frost, shadows: &shadows };
        let pipeline = Arc::new(models::Pipeline::new(device, color_format, depth_format, samples, &shared));
        let loader = Arc::new(Mutex::new(Loader {
            device: device.clone(),
            queue: queue.clone(),
            vpk: Arc::clone(&vpk),
            pipeline: Arc::clone(&pipeline),
            textures,
            compositor: Compositor::new(),
            language: language.to_owned(),
            skeleton: None,
            guns: Vec::new(),
            shapes: HashMap::new(),
            counters: [None, None],
            chickens: None,
        }));
        let layer = Self {
            queue: queue.clone(),
            pipeline,
            shadows,
            vpk,
            jobs: Jobs::start(&loader),
            ahead: Vec::new(),
            outdated: HashSet::new(),
            loader,
            language: language.to_owned(),
            loadout: valid(loadout),
            arms: [None, None, None, None],
            view_models: HashMap::new(),
            view_model_loading: false,
            missed: None,
            graphs: animgraph::Library::default(),
            held: None,
            drawn: None,
            keys: driver::Keys::default(),
            hand_asked: None,
            team: None,
            sounds: Vec::new(),
            shot_effects: HashMap::new(),
            props: HashMap::new(),
            prop_instances: Vec::new(),
            world: HashMap::new(),
            world_instances: Vec::new(),
            places: HashMap::new(),
            grenades: Vec::new(),
            grenades_at: 0.0,
            agents: [None, None],
            hostages: [const { None }; HOSTAGE_LOOKS],
            hostage_instances: Vec::new(),
            hostage_entities: Vec::new(),
            chickens: HashMap::new(),
            chicken_instances: Vec::new(),
            motion: motion::Motion::default(),
            vanity: None,
            inspected: None,
            counter: Counter::default(),
            started: std::time::Instant::now(),
        };
        Ok(layer)
    }

    /// Asks the loading thread for `models` ahead of the frames that draw them (which ask
    /// for what they find missing, and draw without it until it is ready): what is known to
    /// be shown soon. One the layer has no CS2 model for is passed over.
    pub fn precache(&mut self, models: &[Ahead]) {
        for model in models {
            let want = match *model {
                Ahead::Agent(team) => Some(Want::Agent(team)),
                Ahead::Hostage(look) => (look < HOSTAGE_LOOKS).then_some(Want::Hostage(look)),
                Ahead::Arms { team, own } => Some(Want::Arms(wearer(team, own))),
                Ahead::ViewModel { team, model } => stock_key(model).map(|key| Want::ViewModel(wearer(team, true), key.to_owned())),
                Ahead::World { team, own, model } => stock_key(model).map(|key| Want::World(wearer(team, own), key)),
            };
            if let Some(want) = want {
                if !self.ahead.contains(&want) {
                    self.ahead.push(want.clone());
                }
                self.ask_for(want, false);
            }
        }
    }

    /// Has the loading thread do `work` that a frame would else do where it first needs it.
    pub fn do_ahead(&mut self, work: impl FnOnce() + Send + 'static) {
        self.jobs.work(Box::new(work));
    }

    /// Whether `want` is here (loaded, or known not to load) as the loadout has it.
    fn has(&self, want: &Want) -> bool {
        let here = match want {
            Want::Arms(w) => self.arms[*w].is_some(),
            Want::ViewModel(w, key) => self.view_models.keys().any(|(worn_by, k)| worn_by == w && k == key),
            Want::World(w, key) => self.world.contains_key(&(*w, *key)),
            Want::Agent(t) => self.agents[*t].is_some(),
            Want::Hostage(look) => self.hostages[*look].is_some(),
            Want::Prop(path) => self.props.contains_key(path),
            Want::Chicken(plumage) => self.chickens.contains_key(plumage),
        };
        here && !self.outdated.contains(want)
    }

    /// What is here that a loadout wears.
    fn worn_things(&self) -> impl Iterator<Item = Want> {
        let agents = (0..).zip(&self.agents).filter(|(_, agent)| agent.is_some()).map(|(t, _)| Want::Agent(t));
        let arms = (0..).zip(&self.arms).filter(|(_, arms)| arms.is_some()).map(|(w, _)| Want::Arms(w));
        let view_models = self.view_models.keys().map(|(w, key)| Want::ViewModel(*w, key.clone()));
        agents.chain(arms).chain(view_models).chain(self.world.keys().map(|&(w, key)| Want::World(w, key)))
    }

    /// Asks the loading thread for `want`, which a frame is drawing without, unless it is
    /// here.
    fn ask(&mut self, want: Want) {
        self.ask_for(want, true);
    }

    /// Asks the loading thread for `want` unless it is here or asked for (`now`: a frame is
    /// drawing without it; it goes before what was asked for ahead).
    fn ask_for(&mut self, want: Want, now: bool) {
        if self.has(&want) {
            return;
        }
        let team = match want {
            Want::Arms(w) | Want::ViewModel(w, _) | Want::World(w, _) => self.worn(w),
            Want::Agent(t) => self.loadout.teams[t].clone(),
            // (A hostage, a prop and a chicken are as they come.)
            Want::Hostage(_) | Want::Prop(_) | Want::Chicken(_) => self.loadout.teams[loadout::T].clone(),
        };
        if let Some(loaded) = self.jobs.ask(want, team, now, &self.loader) {
            self.keep(loaded);
        }
    }

    /// Takes what the loading thread has ready.
    fn collect(&mut self) {
        for loaded in self.jobs.take() {
            self.keep(loaded);
        }
    }

    /// Waits for everything asked for so far (a frame drawn off the game's clock, which has
    /// no later frame to show it in: asked in one drawing, drawn in the next).
    pub fn finish_loading(&mut self) {
        for loaded in self.jobs.wait(None) {
            self.keep(loaded);
        }
    }

    /// Asks for `want` and waits for it.
    fn load_now(&mut self, want: Want) {
        self.ask(want.clone());
        for loaded in self.jobs.wait(Some(&want)) {
            self.keep(loaded);
        }
    }

    fn keep(&mut self, loaded: Loaded) {
        if !self.outdated.is_empty() {
            self.outdated.remove(&loaded.want());
        }
        match loaded {
            Loaded::Arms(w, arms) => self.arms[w] = Some(arms),
            Loaded::ViewModel(w, key, vm, graphs) => {
                self.graphs.absorb(graphs);
                // (Its stickers may have moved while it was loading.)
                if let Some(vm) = vm.as_ref().filter(|_| w < 2) {
                    move_stickers(&self.queue, &vm.model, &self.loadout.teams[w], &vm.weapon_type);
                }
                let (key, mut vm) = ((w, key), vm.map(|vm| *vm));
                // In place of the same gun with something else on it, it plays on where that was.
                if let (Some(vm), Some(Some(old))) = (&mut vm, self.view_models.get_mut(&key))
                    && (&old.weapon_type, old.legacy) == (&vm.weapon_type, vm.legacy)
                {
                    vm.playing = old.playing.take();
                }
                self.view_models.insert(key, vm);
            }
            Loaded::World(w, key, weapon) => {
                if let Some(weapon) = weapon.as_ref().filter(|_| w < 2) {
                    move_stickers(&self.queue, &weapon.model, &self.loadout.teams[w], weapon.modules.item());
                }
                self.world.insert((w, key), weapon.map(|w| *w));
            }
            Loaded::Agent(t, agent) => self.agents[t] = Some(agent),
            Loaded::Hostage(look, hostage) => self.hostages[look] = Some(hostage),
            Loaded::Prop(path, model) => {
                self.props.insert(path, model);
            }
            Loaded::Chicken(plumage, bird, graphs) => {
                self.graphs.absorb(graphs);
                self.chickens.insert(plumage, bird);
            }
        }
    }

    /// Whether the layer draws in place of this engine view model (its precache path,
    /// `models/v_ak47.mdl`).
    pub fn replaces(&self, view_model: &str) -> bool {
        let name = weapons::file_name(view_model);
        name.eq_ignore_ascii_case(weapons::KNIFE) || weapons::weapon(name).is_some()
    }

    /// The stock view model (`models/v_ak47.mdl`) a server's own view model stands for: while a
    /// weapon is held (`weapon_id`, `m_iId`), a model of another file name in its place, the
    /// knife's included. Its sequences are the stock model's, by index (the weapon code sends
    /// the indices). A shield model keeps the engine's.
    pub fn stock_view_model(&self, view_model: &str, weapon_id: i32) -> Option<String> {
        let name = weapons::file_name(view_model);
        if self.replaces(name) || name.to_ascii_lowercase().contains("shield") {
            return None;
        }
        weapons::engine_model(weapon_id).map(|m| format!("models/{m}"))
    }

    pub fn loadout(&self) -> &Loadout {
        &self.loadout
    }

    /// Draws `loadout` from the next frame on: what is drawn otherwise by it ([`change`]) is
    /// loaded again and drawn as it was until it is; its stickers' places and scrapes change on
    /// what is loaded.
    pub fn set_loadout(&mut self, loadout: Loadout) {
        let loadout = valid(loadout);
        if loadout == self.loadout {
            return;
        }
        self.collect();
        let old = std::mem::replace(&mut self.loadout, loadout);
        self.move_stickers();
        let catalog = Catalog::shared(&self.language);
        let item = |model: &str| catalog.as_ref().and_then(|c| c.item_by_model(model)).map(|i| i.name.clone());
        let change = change::Change::new(&old, &self.loadout, &item);
        if change.is_none() {
            return;
        }
        let outdated: Vec<Want> = self.worn_things().filter(|want| change.of(want)).collect();
        self.outdated.extend(outdated);
        if let Some(shown) = &mut self.vanity {
            shown.outdated |= shown.key.changed(&change);
        }
        if let Some(shown) = &mut self.inspected {
            shown.outdated |= change.of_inspected(shown.key.0, &shown.key.1);
        }
        // What is still loading as the old loadout wears it, and what was asked for ahead.
        let again = self.jobs.forget(|want| change.of(want));
        for (want, now) in again.into_iter().chain(self.ahead.clone().into_iter().map(|want| (want, false))) {
            self.ask_for(want, now);
        }
    }

    /// The stickers of every loaded gun of the loadout's put where it has them now.
    fn move_stickers(&self) {
        let teams = &self.loadout.teams;
        let own = self.view_models.iter().filter(|((w, _), _)| *w < 2).filter_map(|((w, _), vm)| vm.as_ref().map(|vm| (*w, &*vm.model, vm.weapon_type.as_str())));
        let world = self.world.iter().filter(|((w, _), _)| *w < 2).filter_map(|((w, _), gun)| gun.as_ref().map(|gun| (*w, &*gun.model, gun.modules.item())));
        let inspected = self.inspected.iter().filter_map(|shown| shown.it.as_ref().map(|it| (shown.key.0, &*it.model, it.modules.item())));
        let menu = self.vanity.iter().filter_map(|shown| {
            let (model, item) = shown.it.as_ref()?.weapon();
            Some((shown.key.items(), model, item))
        });
        for (t, model, item) in own.chain(world).chain(inspected).chain(menu) {
            move_stickers(&self.queue, model, &teams[t], item);
        }
    }

    /// The StatTrak™ counters show, and from now on keep, the kills in the file at `path`.
    pub fn keep_counts(&mut self, path: std::path::PathBuf) {
        self.counter = Counter::open(path);
    }

    /// The StatTrak™ kills by weapon and finish.
    pub fn counts(&self) -> &Arc<Counts> {
        self.counter.counts()
    }

    /// A kill the local player made with `item` of team `t`'s loadout ([`loadout::T`],
    /// [`loadout::CT`]): counted for the finish it has there.
    pub fn count_kill(&mut self, t: usize, item: &str) {
        self.counter.add(item, self.loadout.teams[t].skins.get(item).map(|s| s.paint.as_str()));
    }

    /// The kills made with `item` in `finish` back to zero.
    pub fn reset_count(&mut self, item: &str, finish: Option<&str>) {
        self.counter.reset(item, finish);
    }

    /// What wearer `w` ([`wearer`]) holds and wears: the local player their team's loadout;
    /// another player (watched through their eyes) the game's own setup — the team's stock
    /// knife, the agent's own gloves, nothing painted or stuck on — on the agent the team's
    /// players are drawn as. Whose skins another player has the game does not tell.
    fn worn(&self, w: usize) -> TeamLoadout {
        let team = &self.loadout.teams[w % 2];
        if w < 2 { team.clone() } else { TeamLoadout { agent: team.agent.clone(), ..Loadout::default().teams[w % 2].clone() } }
    }

    /// CS2's item schema, read at the first call; `None` when it cannot be read.
    pub fn catalog(&mut self) -> Option<Arc<Catalog>> {
        Catalog::shared(&self.language)
    }

    /// The loadout team ([`loadout::T`], [`loadout::CT`]) the last frame was drawn for: the
    /// local player's.
    pub fn team(&self) -> Option<usize> {
        self.team
    }

    /// The look-at key (`+lookatweapon`) was pressed: the gun in hand inspects from the next
    /// frame as CS2's does.
    pub fn inspect(&mut self) {
        self.keys.look_pressed = true;
    }

    /// The player changes hands (CS2's `switchhands`): the gun goes to the left one or the right
    /// one, where the frames that follow mirror it, and is drawn again there.
    pub fn switch_hands(&mut self, left: bool) {
        self.hand_asked = Some(left);
    }

    /// Whether the look-at key is down: held, an inspect loops, starts again once over, and the
    /// reload key does not end it.
    pub fn set_inspect_held(&mut self, held: bool) {
        self.keys.look_held = held;
    }

    /// The installed CS2's package the models come from.
    pub fn vpk(&self) -> &Arc<Vpk> {
        &self.vpk
    }

    /// The sun's shadow maps its models draw into and read, for the world drawn with them.
    pub fn shadows(&self) -> Arc<cs2_render::shadows::Shadows> {
        Arc::clone(&self.shadows)
    }

    /// The particle systems CS2's gun standing in for engine model `model` (a `v_` or `p_` model:
    /// `models/p_ak47.mdl`) starts as it shoots: its muzzle flashes ([`gun_effects`]), read
    /// once; none for another model.
    pub fn shot_effects(&mut self, model: &str) -> Arc<[(String, String)]> {
        let name = model.rsplit(['/', '\\']).next().unwrap_or(model).to_ascii_lowercase();
        let key = name.strip_prefix("p_").map_or_else(|| name.clone(), |rest| format!("v_{rest}"));
        if let Some(effects) = self.shot_effects.get(&key) {
            return Arc::clone(effects);
        }
        let effects: Arc<[(String, String)]> = weapons::weapon(&key).map_or_else(Vec::new, |w| gun_effects(&self.vpk, w.model).0).into();
        self.shot_effects.insert(key, Arc::clone(&effects));
        effects
    }

    /// The systems every CS2 gun standing in for one of the engine's starts as it shoots, each
    /// once: the muzzle flashes' (the world model's and the first person's), then the shell
    /// casings'. Read now (every gun's model and first-person clips), for what warms them
    /// ahead of the first shot; [`Layer::shot_effects`] reads none after.
    pub fn all_shot_effects(&mut self) -> (Vec<String>, Vec<String>) {
        let (mut flashes, mut casings) = (Vec::new(), Vec::new());
        let add = |into: &mut Vec<String>, systems: &[(String, String)]| {
            for (name, _) in systems {
                if !into.contains(name) {
                    into.push(name.clone());
                }
            }
        };
        for w in weapons::WEAPONS {
            let (muzzles, shells) = gun_effects(&self.vpk, w.model);
            add(&mut flashes, &muzzles);
            add(&mut casings, &shells);
            let (first_person, ejected) = clip_effects(&self.vpk, w.clips);
            add(&mut flashes, &first_person);
            add(&mut casings, &ejected);
            self.shot_effects.entry(w.engine.to_ascii_lowercase()).or_insert_with(|| muzzles.into());
        }
        (flashes, casings)
    }

    /// The reload key (`+reload`) was pressed: with nothing to load it ends an inspect, as CS2's
    /// R (the engine still reloads a gun that needs it).
    pub fn reload_pressed(&mut self) {
        self.keys.reload_pressed = true;
    }

    /// Whether the reload key is down: CS2 tries to end the inspect for as long as it is.
    pub fn set_reload_held(&mut self, held: bool) {
        self.keys.reload_held = held;
    }

    /// The CS2 sound events (`Weapon_AK47.Clipout`) the view model's clips started since the
    /// last call, in order.
    pub fn take_sounds(&mut self) -> Vec<String> {
        std::mem::take(&mut self.sounds)
    }

    /// The arms and gun's draw for this frame, `None` when they cannot be loaded.
    pub fn frame(&mut self, f: &ViewModelFrame) -> Option<Arc<dyn LayerDraw>> {
        self.drawn = None;
        // Presses this frame cannot use are dropped.
        let keys = self.keys;
        (self.keys.look_pressed, self.keys.reload_pressed) = (false, false);
        let t = if f.team == 1 { loadout::T } else { loadout::CT };
        if f.own {
            self.team = Some(t);
        }
        let w = wearer(t, f.own);
        let key = weapons::file_name(f.model).to_ascii_lowercase();
        let vm_key = (w, key.clone());
        self.collect();
        if self.arms[w].is_none() || !self.outdated.is_empty() {
            self.ask(Want::Arms(w));
        }
        if !self.view_models.contains_key(&vm_key) || !self.outdated.is_empty() {
            self.ask(Want::ViewModel(w, key.clone()));
        }
        // Still loading: nothing is drawn of it, and what its gun starts meanwhile is kept
        // for the frame it is ready in.
        self.view_model_loading = self.arms[w].is_none() || !self.view_models.contains_key(&vm_key);
        if self.view_model_loading {
            if let Some(action) = f.action {
                self.missed = Some((vm_key, action));
            }
            return None;
        }
        let action = f.action.or_else(|| self.missed.take().filter(|(missed, _)| *missed == vm_key).map(|(_, action)| action));
        self.missed = None;
        let arms = self.arms[w].as_mut()?.as_mut()?;
        let vm = self.view_models.get_mut(&vm_key)?.as_mut()?;
        // A gun just taken plays from a fresh graph; the graph steps by the time since the last
        // frame drawn, the frames it was not drawn in (zoomed in) too, as the engine's sequence
        // plays on unseen.
        let elapsed = match self.held.replace((vm_key.clone(), f.time)) {
            Some((held, at)) if held == vm_key => (f.time - at).clamp(0.0, MAX_UNSEEN) as f32,
            _ => {
                vm.playing = None;
                0.0
            }
        };
        // What was started while it was not drawn started that long ago: the graph steps up to
        // then first, and from then on with the action. One started this very frame (a shot
        // zoomed in, in the frame the zoom goes off and the gun shows) starts after all the time
        // unseen, not that much into itself.
        let age = if action.is_some() { f.action_age.clamp(0.0, elapsed) } else { 0.0 };
        if vm.playing.is_none() {
            let graph = self.graphs.graph(&self.vpk, VIEWMODEL_GRAPH)?;
            vm.playing = Some((animgraph::Player::new(graph), driver::Driver::new(&vm.weapon_type, vm.category, vm.clip, vm.legacy, f.time)));
        }
        let (player, driver) = vm.playing.as_mut()?;
        let before = driver.action();
        if action.is_some() && elapsed > age {
            // (Of a frame's time its sounds are heard, only a time unseen is long over: the
            // game's draw comes the frame after the gun does, whose clip starts with its sound.)
            let heard = (elapsed <= MAX_STEP).then_some(&mut self.sounds);
            advance(player, driver, elapsed - age, f.ammo, &mut self.graphs, &self.vpk, &vm.rig, heard);
        }
        let step = if action.is_some() { age } else { elapsed };
        if let Some(action) = action {
            driver.weapon_action(action, f.silenced, f.time - f64::from(age));
        }
        // CS2's models are right-handed: mirrored for a left-handed player.
        let left_handed = if key == weapons::KNIFE { f.mirrored } else { !f.mirrored };
        if f.own {
            let asked = self.hand_asked.take_if(|left| *left == left_handed).is_some();
            driver.hold_in(left_handed, asked, f.time);
        }
        driver.keys(keys, f.busy_for.is_some_and(|b| b > 0.0), f.time, f.ammo);
        // An action the engine times plays at the pace that leaves the gun ready when the engine
        // lets the player act again: the time to its ready moment, measured on a copy of the
        // graph, over the time the game takes. In CS2's look a draw, a reload or a silencer
        // change, near its own pace, ready at CS2's ready moment; in time with the game a bolt's
        // or pump's shot too, each played whole by then, and a shotgun's next shell put in when
        // the game credits it. A knife keeps CS2's look even in time with the game: its clips
        // sped up or slowed down that far break up.
        let in_time = f.in_time && key != weapons::KNIFE;
        let shot = in_time && action == Some(WeaponAction::Fire) && CYCLED.contains(&key.as_str());
        let paced = if driver.take_timed() || shot {
            f.busy_for.map(|left| (driver.ready_event(in_time), left))
        } else if in_time {
            shell_time(&key, action).map(|shell| ("WPN_RELOAD_ADD_AMMO", shell - age))
        } else {
            None
        };
        if let Some((event, left)) = paced.filter(|&(_, left)| left > SHORTEST_TIMED) {
            let (first, then) = driver.upcoming_params(f.ammo);
            let measuring = std::time::Instant::now();
            if let Some(own) = player.time_to(event, (&first, &then), PROBE, &mut self.graphs, &self.vpk, &vm.rig) {
                let pace = own / (left + age);
                let pace = if in_time { pace } else { pace.clamp(PACE.0, PACE.1) };
                driver.set_speed(pace, in_time);
                log::debug!(
                    "CS2 view model {key}: {:?} {own:.3} s in CS2, {left:.3} s left in the game at {:.3}: pace {pace:.3} (to {event}, measured in {} ms)",
                    driver.action(),
                    f.time,
                    measuring.elapsed().as_millis()
                );
            }
        }
        let locals = advance(player, driver, step, f.ammo, &mut self.graphs, &self.vpk, &vm.rig, Some(&mut self.sounds)).unwrap_or_else(|| vm.rig.reference());
        if driver.action() != before {
            log::debug!("CS2 view model {key}: {before:?} → {:?} at {:.3} (the game's {:?})", driver.action(), f.time, action);
        }
        if log::log_enabled!(log::Level::Trace) {
            log::trace!("CS2 view model {key} at {:.3}:{}", f.time, player.describe());
        }
        let globals = vm.rig.globals(&locals);
        // What the clip gives the gun's materials: the code on the bomb's screen as it is typed,
        // its light as the last of it is.
        let given = |name: &str| player.attribute(name).unwrap_or(0.0);
        let shown = models::Shown { digits: given("c4_digits"), light: given("c4_light") };
        // Off the eye by CS2's own motion (its angles turned to the gun's, pitch inverted), or
        // where the engine put its own.
        let (origin, angles) = match &f.motion {
            Some(input) => {
                let (o, a) = self.motion.place(input, left_handed);
                (o, [-a[0], a[1], a[2]])
            }
            None => (f.origin, f.angles),
        };
        // The offset (right, forward, up) in the view model's space (X forward, Y left, Z up);
        // a left-handed player's gun is the right-handed one mirrored where it stands, its
        // offset with it (mirrored about its own middle and then moved right, it stood nearer
        // the screen's middle than the right-handed one by twice the offset).
        let [x, y, z] = [1, 2, 3].map(|i| viewmodel_cvar(i, f.offset[i - 1]));
        let mut root = mat4(&gs_studio::pose::entity_rotation(origin, angles));
        if left_handed {
            root *= Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        }
        root *= Mat4::from_translation(Vec3::new(y, -x, z));
        let (proj, view) = projection(f.view, f.width, f.height, viewmodel_cvar(0, f.fov));
        let at = models::Placement { view_proj: proj * view, transform: root, eye: f.view.origin, light: f.light, weather: f.weather, view_model: true, legs: None, opacity: 1.0 };
        // The barrel's heat is in the gun's model space: the arms take none.
        let arms_at = models::Placement { weather: Weather { heat: [0.0; 4], ..f.weather }, ..at };
        let mut models: Vec<_> = arms
            .parts
            .iter_mut()
            .map(|(model, binding)| {
                let posed = binding.pose(&globals.arms);
                (Arc::clone(model), model.pose(&arms_at, &binding.skin(&posed)))
            })
            .collect();
        let posed = vm.binding.pose(&globals.weapon);
        models.push((Arc::clone(&vm.model), vm.model.pose_showing(&at, &vm.binding.skin(&posed), shown)));
        models.extend(vm.modules.pose(&vm.model, &posed, &at, self.counter.counts()));
        if let Some(charm) = &mut vm.charm
            && let Some(frame) = vm.model.attachment_on_bone(&posed, charm.attachment)
        {
            let palette = charm.palette(root, frame, f.time, &vm.model.colliders(&posed, root));
            let world = models::Placement { transform: Mat4::IDENTITY, ..at };
            models.push((Arc::clone(&charm.model), charm.model.pose(&world, &palette)));
        }
        self.drawn = Some(DrawnGun { model: Arc::clone(&vm.model), posed, root, view_proj: at.view_proj, attachments: vm.attachments, muzzles: Arc::clone(&vm.muzzles), shells: Arc::clone(&vm.shells) });
        let draw = self.pipeline.draw(models, proj, (f.width, f.height));
        Some(cs2_goldsrc::layer(Arc::new(if f.shadows { draw } else { models::Pipeline::no_shadows(draw) })))
    }

    /// The point along the gun drawn last frame from its shell eject (0) to its muzzle (1), in
    /// its model space as posed.
    pub fn barrel_point(&self, along: f32) -> Option<[f32; 3]> {
        let gun = self.drawn.as_ref()?;
        let at = |name: &str| gun.model.attachment_frame(&gun.posed, name).map(|m| m.w_axis.truncate());
        Some(at("shell_eject")?.lerp(at(gun.attachments[0])?, along).to_array())
    }

    /// The muzzle flash of the gun drawn last frame at engine attachment `n` (0–3), when it has
    /// one.
    pub fn muzzle(&self, n: usize) -> Option<Muzzle> {
        let gun = self.drawn.as_ref()?;
        Some(Muzzle { attachment: gun.attachments.get(n)?, effects: Arc::clone(&gun.muzzles) }).filter(|m| !m.effects.is_empty())
    }

    /// The shell casing systems of the gun drawn last frame (each with its configuration), when
    /// it has any.
    pub fn shells(&self) -> Option<Arc<[(String, String)]>> {
        self.drawn.as_ref().map(|g| Arc::clone(&g.shells)).filter(|s| !s.is_empty())
    }

    /// The last frame's view model was not drawn because it is still loading (the engine's own
    /// is not to show in its place).
    pub fn view_model_loading(&self) -> bool {
        self.view_model_loading
    }

    /// Where CS2 attachment `name` of the gun drawn last frame stood: its frame in the world.
    pub fn attachment_frame(&self, name: &str) -> Option<Mat4> {
        let gun = self.drawn.as_ref()?;
        gun.model.attachment_frame(&gun.posed, name).map(|f| gun.root * f)
    }

    /// The projection the gun drawn last frame was drawn with (CS2's view model field of view).
    pub fn view_proj(&self) -> Option<Mat4> {
        self.drawn.as_ref().map(|g| g.view_proj)
    }

    /// The voices team `t`'s agent may speak with, likeliest first: its `vo_prefix`, else its
    /// model's folder (`tm_leet` → `leet`) and CS2's name for that voice (`ctm_st6` → `seal`)
    /// [INFERENCE: the talker files' names], the team's stock one last.
    pub fn agent_voices(&mut self, t: usize) -> Vec<String> {
        let agent = self.loadout.teams[t].agent.clone();
        let item = self.catalog().as_ref().and_then(|c| c.item(&agent).cloned());
        let strip = |s: &str| s.strip_prefix("ctm_").or_else(|| s.strip_prefix("tm_")).unwrap_or(s).to_owned();
        let mut out = Vec::new();
        if let Some(vo) = item.as_ref().and_then(|i| i.vo_prefix.as_deref()) {
            out.push(strip(vo));
        }
        let model = item.and_then(|i| i.model_player).unwrap_or_else(|| FALLBACK_AGENTS[t].to_owned());
        if let Some(dir) = model.rsplit('/').nth(1) {
            let dir = strip(dir);
            let alias = match dir.as_str() {
                "st6" => Some("seal"),
                "fbi" => Some("fbihrt"),
                "gendarmerie" => Some("gendarmerie_male"),
                "jungle_raider" => Some("jungle_male"),
                "diver" => Some("seal_diver_01"),
                _ => None,
            };
            out.push(dir);
            out.extend(alias.map(str::to_owned));
        }
        out.push(if t == loadout::T { "phoenix" } else { "sas" }.to_owned());
        out
    }
}

/// A model asked for ahead of its first draw ([`Layer::precache`]); a team is
/// [`loadout::T`] or [`loadout::CT`], a weapon the engine view model naming it (`v_usp.mdl`,
/// any directory).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ahead<'a> {
    /// A team's agent, the players' on it.
    Agent(usize),
    /// CS2's hostage in one of its looks (under [`HOSTAGE_LOOKS`]).
    Hostage(usize),
    /// The arms of a player on a team: the local player's (`own`) or another's.
    Arms { team: usize, own: bool },
    /// A weapon in the local player's hands on a team, with its clips.
    ViewModel { team: usize, model: &'a str },
    /// A weapon in the world as a player on a team carries it (`own`: the local player).
    World { team: usize, own: bool, model: &'a str },
}

/// The name the layer keeps engine view model `model`'s stand-in by; none for one CS2 has no
/// weapon for.
fn stock_key(model: &str) -> Option<&'static str> {
    let name = weapons::file_name(model);
    if name.eq_ignore_ascii_case(weapons::KNIFE) { Some(weapons::KNIFE) } else { weapons::weapon(name).map(|w| w.engine) }
}

/// Whose view model is drawn, for what is loaded for each: the local player on team `t`
/// ([`loadout::T`], [`loadout::CT`]), or another player on it.
fn wearer(t: usize, own: bool) -> usize {
    if own { t } else { t + 2 }
}


/// `item`'s stickers on its loaded `model` put where `team` has them.
fn move_stickers(queue: &wgpu::Queue, model: &GpuModel, team: &TeamLoadout, item: &str) {
    if let Some(on) = team.stickers.get(item) {
        model.move_stickers(queue, |slot| u8::try_from(slot).ok().and_then(|k| on.get(&k)).map(loader::sticker_pose));
    }
}

/// The view model's projection (its field of view `fov` at 4:3 made vertical) and the view.
fn projection(v: &gs_render::View, width: u32, height: u32, fov: f32) -> (Mat4, Mat4) {
    let (forward, _, up) = gs_render::camera::angle_vectors(v.angles);
    let fov_y = 2.0 * ((fov.to_radians() * 0.5).tan() * 0.75).atan();
    let aspect = width.max(1) as f32 / height.max(1) as f32;
    (directx::perspective(fov_y, aspect, NEAR, FAR), view::look_to_mat4(v.origin, forward, up))
}

/// A studio `Mat3x4` (rows) as a column-major 4×4.
fn mat4(m: &[[f32; 4]; 3]) -> Mat4 {
    Mat4::from_cols_array(&[m[0][0], m[1][0], m[2][0], 0.0, m[0][1], m[1][1], m[2][1], 0.0, m[0][2], m[1][2], m[2][2], 0.0, m[0][3], m[1][3], m[2][3], 1.0])
}
