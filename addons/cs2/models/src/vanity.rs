//! The agent of CS2's main menu (`MapVanityPreviewPanel`'s `vanity_character`): the loadout's
//! agent of a team holding one of its weapons, played by CS2's own animation — the UI pawn's
//! graph (`uimodel`, client.dll `C_CSGO_PreviewPlayer`'s) in its `main_menu` mode, which walks
//! the agent up and then idles by the weapon held.
//!
//! The graph's parameters as client.dll's `CCS2UIPawnGraphController` sets them
//! (`sub_180CFF360`, `sub_180CA3DF0`): `character_mode` the mode's ID, `is_CT` by the model's
//! path (no `/tm_` in it), `weapon_type` the item's name, `weapon_category` its category,
//! `team_preview_variant` and `team_preview_random` 1, `team_preview_position` −1, and
//! `animation_seed`, set once: the tick it is set at modulo 1000 plus a number of the pawn's
//! [INFERENCE: here the tick's part alone].

use std::sync::Arc;

use cs2_assets::nmgraph::Id;
use cs2_assets::{Skeleton, read_resource};
use cs2_render::models::{GpuModel, Instance, Light, Placement, Weather};
use glam::{Mat4, Vec3};
use gs_render::LayerDraw;

use crate::animgraph::{Params, Player, Val};
use crate::change::Change;
use crate::loader::{Want, locked};
use crate::modules::{self, Modules};
use crate::rig::{Binding, Rig};
use crate::{Layer, Shown, loadout, weapons};

/// The UI pawn's graph and the skeleton its clips move.
const GRAPH: &str = "animation/graphs/ui/uimodel.vnmgraph";
pub(crate) const SKELETON: &str = "animation/skeletons/characters/worldmodel.vnmskel";
/// `character_mode` for `animgraphcharactermode` `main-menu` and `inventory-inspect` (the
/// inspect popup's agent, `_InitCharScene`; client.dll `sub_180790450`, `sub_1800EF680`).
const MODE: &str = "main_menu";
const INSPECT_MODE: &str = "inventory_inspect";
/// `character_mode` for `end-of-match`, which a cheer sets (`ApplyCheer`; client.dll
/// `sub_180E61530`), with `end_of_match_celebration_ID` the cheer.
const CHEER_MODE: &str = "end_of_match";
/// The engine's ticks a second, which the seed counts.
const TICKS: f64 = 64.0;
/// The longest step of the graph in a frame (a frame after a stall does not skip its clips).
const MAX_STEP: f64 = 0.1;

/// The frame's agent of the main menu.
pub struct VanityFrame<'a> {
    /// The scene's view and its viewport.
    pub view: &'a gs_render::View,
    pub width: u32,
    pub height: u32,
    /// Where the scene stands the agent, and the way it faces (degrees).
    pub origin: Vec3,
    pub yaw: f32,
    pub light: Light,
    /// The agent's team ([`loadout::T`], [`loadout::CT`]) and the weapon held: the engine's
    /// view model naming it (`v_ak47.mdl`).
    pub team: usize,
    pub weapon: &'a str,
    /// The inspect popup's agent (its character mode), not the main menu's.
    pub inspect: bool,
    /// An agent item in place of the team's loadout agent (the inspect popup's choice).
    pub agent: Option<&'a str>,
    /// The team whose loadout paints the weapon (the inspected item's).
    pub items: usize,
    /// The end-of-match celebration played (an agent's `default_cheer` or `default_defeat`):
    /// the graph in its `end_of_match` mode.
    pub cheer: Option<&'a str>,
    /// Seconds, running.
    pub time: f64,
}

/// What the scene's agent is: its team, the weapon held (the engine view model's file name,
/// lower case), the inspect popup's or the main menu's, the agent item in place of the team's,
/// the team whose loadout paints the weapon, the cheer played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentKey {
    team: usize,
    weapon: String,
    inspect: bool,
    agent: Option<String>,
    items: usize,
    cheer: Option<String>,
}

impl AgentKey {
    /// The team whose loadout paints the weapon.
    pub(crate) fn items(&self) -> usize {
        self.items.min(1)
    }

    /// Whether `change` shows on the agent (the loadout's, when it is) or the weapon.
    pub(crate) fn changed(&self, change: &Change) -> bool {
        (self.agent.is_none() && change.of(&Want::Agent(self.team.min(1)))) || crate::stock_key(&self.weapon).is_some_and(|key| change.of(&Want::World(self.items(), key)))
    }

    fn is(&self, f: &VanityFrame) -> bool {
        self.team == f.team
            && self.weapon.eq_ignore_ascii_case(weapons::file_name(f.weapon))
            && self.inspect == f.inspect
            && self.agent.as_deref() == f.agent
            && self.items == f.items
            && self.cheer.as_deref() == f.cheer
    }

    fn of(f: &VanityFrame) -> AgentKey {
        AgentKey {
            team: f.team,
            weapon: weapons::file_name(f.weapon).to_ascii_lowercase(),
            inspect: f.inspect,
            agent: f.agent.map(str::to_owned),
            items: f.items,
            cheer: f.cheer.map(str::to_owned),
        }
    }
}

/// The agent and its weapon, each bound to the skeleton the graph moves, the weapon's counter
/// and name tag, and the graph playing.
pub(crate) struct Vanity {
    rig: Rig,
    agent: (Arc<GpuModel>, Binding, Arc<Instance>),
    weapon: (Arc<GpuModel>, Binding, Arc<Instance>),
    modules: (Modules, [Arc<Instance>; modules::MOST]),
    player: Player,
    params: Params,
    /// When the graph last stepped.
    at: f64,
}

impl Vanity {
    /// The weapon held, and its item's name.
    pub(crate) fn weapon(&self) -> (&GpuModel, &str) {
        (&self.weapon.0, self.modules.0.item())
    }
}

/// The weapons a team's agent may hold in the menu: the engine view models of the guns the
/// team buys, and its knife.
pub fn vanity_weapons(team: usize) -> &'static [&'static str] {
    const SHARED: [&str; 12] = ["v_deagle.mdl", "v_p228.mdl", "v_m3.mdl", "v_xm1014.mdl", "v_mp5.mdl", "v_ump45.mdl", "v_p90.mdl", "v_scout.mdl", "v_awp.mdl", "v_m249.mdl", "v_knife.mdl", "v_elite.mdl"];
    const T: [&str; 18] = concat(SHARED, ["v_glock18.mdl", "v_ak47.mdl", "v_galil.mdl", "v_sg552.mdl", "v_g3sg1.mdl", "v_mac10.mdl"]);
    const CT: [&str; 18] = concat(SHARED, ["v_usp.mdl", "v_m4a1.mdl", "v_famas.mdl", "v_aug.mdl", "v_sg550.mdl", "v_tmp.mdl"]);
    if team == loadout::T { &T } else { &CT }
}

const fn concat(a: [&'static str; 12], b: [&'static str; 6]) -> [&'static str; 18] {
    let mut out = [""; 18];
    let mut i = 0;
    while i < 12 {
        out[i] = a[i];
        i += 1;
    }
    while i < 18 {
        out[i] = b[i - 12];
        i += 1;
    }
    out
}

impl Layer {
    /// The main menu's agent drawn where the frame stands it; `None` when the agent, its
    /// weapon or the graph cannot be loaded.
    pub fn vanity(&mut self, device: &wgpu::Device, f: &VanityFrame) -> Option<Arc<dyn LayerDraw>> {
        if self.vanity.as_ref().is_none_or(|shown| shown.outdated || !shown.key.is(f)) {
            self.load_agent(device, AgentKey::of(f));
        }
        let Layer { vanity, graphs, vpk, pipeline, counter, .. } = self;
        let v = vanity.as_mut()?.it.as_mut()?;
        // (Its first frame steps nothing.)
        let dt = (f.time - v.at).clamp(0.0, MAX_STEP) as f32;
        v.at = f.time;
        let locals = v.player.update(dt, &v.params, graphs, vpk, &v.rig).unwrap_or_else(|| v.rig.reference());
        let globals = v.rig.globals(&locals);
        let at = Placement {
            view_proj: gs_render::camera::view_projection(f.view, f.width, f.height),
            transform: Mat4::from_translation(f.origin) * Mat4::from_rotation_z(f.yaw.to_radians()),
            eye: f.view.origin,
            light: f.light,
            weather: Weather::default(),
            view_model: false,
            legs: None,
            opacity: 1.0,
        };
        let mut ao = Vec::new();
        let mut posed = Vec::with_capacity(2 + modules::MOST);
        let mut held = Vec::new();
        for ((model, binding, instance), bones) in [(&mut v.agent, &globals.arms), (&mut v.weapon, &globals.weapon)] {
            held = binding.pose(bones);
            let palette = binding.skin(&held);
            let world: Vec<Mat4> = palette.iter().map(|m| at.transform * *m).collect();
            ao.extend(model.ao_object(&world, world.first().copied().unwrap_or(at.transform)));
            posed.push((Arc::clone(instance), Arc::clone(model), model.pose(&at, &palette)));
        }
        let (modules, instances) = &v.modules;
        let modules = modules.pose(&v.weapon.0, &held, &at, counter.counts());
        posed.extend(instances.iter().zip(modules).map(|(instance, (model, bytes))| (Arc::clone(instance), model, bytes)));
        Some(cs2_goldsrc::layer(Arc::new(pipeline.draw_instances(posed).with_ao(ao))))
    }

    /// The main menu's agent (`inspect`: the inspect popup's) of `team` holding `weapon` loaded
    /// (seconds of work the first time, none after: a failed load is not tried again), ahead of
    /// its first frame.
    pub fn load_menu_agent(&mut self, device: &wgpu::Device, team: usize, weapon: &str, inspect: bool) {
        let key = AgentKey { team, weapon: weapons::file_name(weapon).to_ascii_lowercase(), inspect, agent: None, items: team, cheer: None };
        if self.vanity.as_ref().is_none_or(|shown| shown.outdated || shown.key != key) {
            self.load_agent(device, key);
        }
    }

    /// Lets the main menu's agent and the inspect popup's go: loaded again as they are drawn.
    pub fn forget_menu_agent(&mut self) {
        (self.vanity, self.inspected) = (None, None);
    }

    fn load_agent(&mut self, device: &wgpu::Device, key: AgentKey) {
        let it = self.load_vanity(device, &key).map_err(|e| log::warn!("CS2 menu agent: {e}")).ok();
        self.vanity = Some(Shown { key, it, outdated: false });
    }

    fn load_vanity(&mut self, device: &wgpu::Device, key: &AgentKey) -> cs2_assets::Result<Vanity> {
        let (t, weapon, items) = (key.team.min(1), key.weapon.as_str(), key.items.min(1));
        let missing = |what: &str| cs2_assets::Error::NotFound(what.to_owned());
        let body = Skeleton::parse(&read_resource(&self.vpk, SKELETON)?)?;
        let agent = match key.agent.as_deref().filter(|a| *a != self.loadout.teams[t].agent) {
            // Another agent than the team's: loaded here.
            Some(a) => locked(&self.loader).agent(a, t).map(|a| a.model).ok_or_else(|| missing(a))?,
            None => {
                // The agent is the players': waited for here, the menu shows nothing before it.
                self.load_now(Want::Agent(t));
                self.agents[t].as_ref().and_then(Option::as_ref).map(|a| Arc::clone(&a.model)).ok_or_else(|| missing("the team's agent"))?
            }
        };
        let held = locked(&self.loader).world(&self.worn(items), items, weapon)?;
        let (folder, category) = if weapon == weapons::KNIFE {
            let knife = &self.loadout.teams[items].knife;
            (format!("knife/{}", if knife == "knife_default_ct" { "_default_knife" } else { knife.as_str() }), weapons::KNIFE_CATEGORY)
        } else {
            let w = weapons::weapon(weapon).ok_or_else(|| missing("a CS2 weapon"))?;
            (w.clips.to_owned(), w.category)
        };
        let rig = Rig::held(&body, Rig::weapon_skeleton(&self.vpk, &folder)?);
        let item = self.catalog().and_then(|c| c.item_by_model(&held.path).map(|i| i.name.clone())).unwrap_or_default();
        let graph = self.graphs.graph(&self.vpk, GRAPH).ok_or_else(|| missing(GRAPH))?;
        let mut params = Params::default();
        let mode = match (&key.cheer, key.inspect) {
            (Some(_), _) => CHEER_MODE,
            (None, true) => INSPECT_MODE,
            (None, false) => MODE,
        };
        params.id("character_mode", &Id::from(mode));
        if let Some(cheer) = &key.cheer {
            params.id("end_of_match_celebration_ID", &Id::from(cheer.as_str()));
        }
        params.set("is_CT", Val::Bool(t == loadout::CT));
        params.id("weapon_type", &Id::from(item.as_str()));
        params.id("weapon_category", &Id::from(category));
        params.set("team_preview_variant", Val::Float(1.0));
        params.set("team_preview_random", Val::Float(1.0));
        params.set("team_preview_position", Val::Float(-1.0));
        // The tick it is set at: the time since the game started.
        let ticks = self.started.elapsed().as_secs_f64() * TICKS + 0.5;
        params.set("animation_seed", Val::Float((ticks as i64).rem_euclid(1000) as f32));
        log::info!("CS2 menu agent: team {t} with {} ({item})", held.path);
        let bound = |model: &Arc<GpuModel>, skeleton: &Skeleton, label: &str| (Arc::clone(model), Binding::new(&model.bones, &model.constraints, skeleton), Arc::new(self.pipeline.instance(device, label)));
        Ok(Vanity {
            agent: bound(&agent, &rig.arms, "cs2 menu agent"),
            weapon: bound(&held.model, &rig.weapon, "cs2 menu weapon"),
            modules: (held.modules, std::array::from_fn(|_| Arc::new(self.pipeline.instance(device, "cs2 menu weapon module")))),
            rig,
            player: Player::new(graph),
            params,
            at: f64::MAX,
        })
    }
}
