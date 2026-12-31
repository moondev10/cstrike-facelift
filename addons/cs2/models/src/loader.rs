//! Loading off the frame: a model a frame first needs (a gun's view model with its clips, the
//! arms, a weapon in the world, an agent, a particle's model) is read, made and uploaded by a
//! thread of its own ([`Jobs`]), and drawn from the frame it is ready in; the frame that asked
//! draws without it. One [`Loader`] holds what loading takes (CS2's package, the textures read
//! so far, the skins' compositor), shared with the menu's agent, which loads
//! where it is asked.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use cs2_anim::animgraph;
use cs2_anim::rig::{self, Binding, Rig};
use cs2_assets::mesh::Model;
use cs2_assets::{Material, Skeleton, Vpk, read_resource};
use cs2_items::{Catalog, Skin, TeamLoadout, knife_model, weapons};
use cs2_render::models::compositor::{self, Compositor};
use cs2_render::models::{self, GpuModel, StickerDraw, composite};
use cs2_render::vfx::textures::Textures;

use crate::{Arms, FALLBACK_AGENTS, Finish, SkinPlan, VIEWMODEL_GRAPH, ViewModel, VpkSources, charm, chickens, driver, hostages, players, view_model_effects, world};

/// A lock taken whatever a panicked holder left (the caches it guards hold whole entries).
pub(crate) fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What loading a model takes.
pub(crate) struct Loader {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) vpk: Arc<Vpk>,
    pub(crate) pipeline: Arc<models::Pipeline>,
    pub(crate) textures: Textures,
    pub(crate) compositor: Compositor,
    /// The game's language (`russian`), the item names'.
    pub(crate) language: String,
    /// The first-person animation skeleton, read when first needed (`Some(None)`: unreadable).
    pub(crate) skeleton: Option<Option<Arc<Skeleton>>>,
    /// The guns something shows, for what shows the same gun next.
    pub(crate) guns: Vec<Gun>,
    /// How the CS2 weapons laid over the engine's so far rest, by model.
    pub(crate) shapes: HashMap<String, Option<Arc<world::Shape>>>,
    /// The StatTrak™ modules, a gun's and a knife's, read when first needed
    /// (`Some(None)`: unreadable).
    pub(crate) counters: [Option<Option<Arc<GpuModel>>>; 2],
    /// What the chickens have in common, once one is loaded.
    pub(crate) chickens: Option<Arc<chickens::Body>>,
}

/// A gun or a knife as a loadout has it: its CS2 model, its finish and its stickers (the kit in
/// each slot, and the team whose loadout places them).
#[derive(PartialEq)]
struct Look {
    path: String,
    skin: Option<Skin>,
    stickers: Option<(usize, Vec<(u8, String)>)>,
}

/// A gun loaded, one for all that show it the same (in the hands, in the world, in the menus), for
/// as long as one of them holds it, and whether its finish goes on the legacy mesh.
pub(crate) struct Gun {
    look: Look,
    legacy: bool,
    model: Weak<GpuModel>,
}

/// A model to load: a wearer's arms ([`crate::wearer`]), a wearer's view model by the engine's
/// (its file name, lowercase), a wearer's weapon in the world by the engine view model naming
/// it, a team's agent, CS2's hostage in one of its looks, a model drawn as it is, a chicken in its
/// plumage.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Want {
    Arms(usize),
    ViewModel(usize, String),
    World(usize, &'static str),
    Agent(usize),
    Hostage(usize),
    Prop(String),
    Chicken(chickens::Plumage),
}

/// A model loaded (`None`: it cannot be; not asked for again).
pub(crate) enum Loaded {
    Arms(usize, Option<Arms>),
    /// With the graphs and clips its animation plays.
    ViewModel(usize, String, Option<Box<ViewModel>>, animgraph::Library),
    World(usize, &'static str, Option<Box<world::WorldWeapon>>),
    Agent(usize, Option<players::Agent>),
    Hostage(usize, Option<hostages::Hostage>),
    Prop(String, Option<Arc<GpuModel>>),
    /// With the graph and the clips they all play, the first time.
    Chicken(chickens::Plumage, Option<Box<chickens::Bird>>, animgraph::Library),
}

impl Loaded {
    pub(crate) fn want(&self) -> Want {
        match self {
            Loaded::Arms(w, _) => Want::Arms(*w),
            Loaded::ViewModel(w, key, ..) => Want::ViewModel(*w, key.clone()),
            Loaded::World(w, key, _) => Want::World(*w, key),
            Loaded::Agent(t, _) => Want::Agent(*t),
            Loaded::Hostage(look, _) => Want::Hostage(*look),
            Loaded::Prop(path, _) => Want::Prop(path.clone()),
            Loaded::Chicken(plumage, ..) => Want::Chicken(*plumage),
        }
    }
}

impl Loader {
    pub(crate) fn catalog(&self) -> Option<Arc<Catalog>> {
        Catalog::shared(&self.language)
    }

    fn skeleton(&mut self) -> Option<Arc<Skeleton>> {
        let vpk = &self.vpk;
        self.skeleton.get_or_insert_with(|| read_resource(vpk, rig::ARMS_SKELETON).and_then(|r| Skeleton::parse(&r)).map(Arc::new).map_err(|e| log::warn!("CS2 arms skeleton: {e}")).ok()).clone()
    }

    /// Loads `want` as `team` wears it (the wearer's or the team's loadout; a hostage, a prop and a
    /// chicken take none).
    pub(crate) fn load(&mut self, want: Want, team: &TeamLoadout) -> Loaded {
        match want {
            Want::Arms(w) => {
                let arms = self.skeleton().and_then(|s| self.arms(team, w % 2, &s).map_err(|e| log::warn!("CS2 arms: {e}")).ok());
                Loaded::Arms(w, arms)
            }
            Want::ViewModel(w, key) => {
                let vm = self.skeleton().and_then(|s| self.view_model(team, w % 2, &s, &key).map_err(|e| log::warn!("CS2 {key}: {e}")).ok());
                let graphs = vm.as_ref().map(|vm| self.graphs(vm)).unwrap_or_default();
                Loaded::ViewModel(w, key, vm.map(Box::new), graphs)
            }
            Want::World(w, key) => {
                let weapon = self.world(team, w % 2, key).map_err(|e| log::warn!("CS2 world model for {key}: {e}")).ok();
                Loaded::World(w, key, weapon.map(Box::new))
            }
            Want::Agent(t) => Loaded::Agent(t, self.agent(&team.agent, t)),
            Want::Hostage(look) => Loaded::Hostage(look, self.hostage(look).map_err(|e| log::warn!("CS2 hostage {look}: {e}")).ok()),
            Want::Chicken(plumage) => {
                let first = self.chickens.is_none();
                let bird = self.chicken(plumage).map_err(|e| log::warn!("CS2 chicken {plumage:?}: {e}")).ok();
                let graphs = if first && bird.is_some() { self.chicken_graph() } else { animgraph::Library::default() };
                Loaded::Chicken(plumage, bird.map(Box::new), graphs)
            }
            Want::Prop(path) if self.laid_over(&path) => {
                log::debug!("CS2 model {path}: laid over the frame, not drawn");
                Loaded::Prop(path, None)
            }
            Want::Prop(path) => {
                let model = self.upload(&path, "", &[], Finish { skin: None, stickers: &[], material: None }).map(Arc::new).map_err(|e| log::warn!("CS2 model {path}: {e}")).ok();
                Loaded::Prop(path, model)
            }
        }
    }

    /// Model `path` has a material laid over what is behind it (`csgo_effects`: the puff of
    /// dust a bullet's impact blows up as a mesh), which the models' programs would draw solid.
    fn laid_over(&self, path: &str) -> bool {
        let Ok(model) = read_resource(&self.vpk, path).and_then(|r| cs2_assets::Model::parse(&r)) else { return false };
        model.meshes.iter().flat_map(|m| &m.draws).any(|d| read_resource(&self.vpk, &d.material).and_then(|r| Material::parse(&r)).is_ok_and(|m| m.shader.starts_with("csgo_effects")))
    }

    /// The graphs and clips `vm`'s animation plays, read here, not in the frame of its first shot,
    /// reload or inspect: its graph, started as a frame starts it, picks the weapon's, and looked
    /// at, the inspects of a weapon without a graph of its own (the bomb).
    fn graphs(&self, vm: &ViewModel) -> animgraph::Library {
        let mut graphs = animgraph::Library::default();
        if let Some(graph) = graphs.graph(&self.vpk, VIEWMODEL_GRAPH) {
            let mut player = animgraph::Player::new(graph);
            let mut driver = driver::Driver::new(&vm.weapon_type, vm.category, vm.clip, vm.legacy, 0.0);
            for look_pressed in [false, true] {
                driver.keys(driver::Keys { look_pressed, ..Default::default() }, false, 0.0, None);
                drop(crate::advance(&mut player, &mut driver, 0.0, None, &mut graphs, &self.vpk, &vm.rig, None));
            }
            player.read_ahead(&mut graphs, &self.vpk);
        }
        graphs
    }

    /// The arms of `team` on team `t`: the agent's first-person sleeves, with its own gloves or
    /// the chosen ones (skinned when the loadout has a skin for them).
    fn arms(&mut self, team: &TeamLoadout, t: usize, skeleton: &Skeleton) -> cs2_assets::Result<Arms> {
        let catalog = self.catalog();
        let model_of = |item: &str| catalog.as_ref().and_then(|c| c.item(item)?.model_player.clone());
        let agent = self.agent_model(&team.agent, t);
        let gloves = team.gloves.as_deref().and_then(|g| model_of(g).map(|m| (g.to_owned(), m)));
        let choice = if gloves.is_some() { "firstperson_hide_default_gloves" } else { "firstperson_default" };
        let mut parts = vec![self.part(&agent, choice, None, skeleton)?];
        if let Some((item, model)) = gloves {
            let skin = self.skin_plan(catalog.as_deref(), team, &item);
            match self.part(&model, "firstperson_default", skin.as_ref(), skeleton) {
                Ok(p) => parts.push(p),
                Err(e) => log::warn!("CS2 gloves {model}: {e}"),
            }
        }
        log::info!("CS2 arms loaded: {agent} ({choice}), gloves {:?}", team.gloves);
        Ok(Arms { parts })
    }

    /// The model of agent `agent` on team `t` (the team's stock one without the schema).
    pub(crate) fn agent_model(&self, agent: &str, t: usize) -> String {
        self.catalog().as_ref().and_then(|c| c.item(agent)?.model_player.clone()).unwrap_or_else(|| FALLBACK_AGENTS[t].to_owned())
    }

    fn part(&mut self, path: &str, choice: &str, skin: Option<&SkinPlan>, skeleton: &Skeleton) -> cs2_assets::Result<(Arc<GpuModel>, Binding)> {
        let model = self.upload(path, choice, &[], Finish { skin, stickers: &[], material: None })?;
        let binding = Binding::new(&model.bones, &model.constraints, skeleton);
        Ok((Arc::new(model), binding))
    }

    /// Uploads a model, its materials made by the finish's skin where its composite material
    /// applies, with the finish's stickers.
    pub(crate) fn upload(&mut self, path: &str, choice: &str, hidden: &[&str], finish: Finish) -> cs2_assets::Result<GpuModel> {
        let model = Model::parse(&read_resource(&self.vpk, path)?)?;
        Ok(self.upload_model(model, choice, hidden, finish))
    }

    /// Uploads a model read as [`Loader::upload`] does.
    pub(crate) fn upload_model(&mut self, model: Model, choice: &str, hidden: &[&str], finish: Finish) -> GpuModel {
        let mut l = models::Loader { device: &self.device, queue: &self.queue, vpk: &self.vpk, textures: &mut self.textures, compositor: &mut self.compositor };
        let mut replace = |l: &mut models::Loader, m: &Material| {
            if let Some(m) = finish.material {
                return Some(composite::Bag::from_material(m));
            }
            let plan = finish.skin?;
            let mut sources = VpkSources(l.vpk);
            composite::apply(&plan.doc, m, plan.instance, &mut sources, &mut compositor::Gpu { l })
        };
        let model = self.pipeline.upload(&mut l, model, choice, hidden, &mut replace, finish.stickers);
        self.let_go();
        model
    }

    /// What no model loaded holds is let go: the textures the last one's skin was made of, and
    /// those of models no longer there.
    pub(crate) fn let_go(&mut self) {
        self.guns.retain(|gun| gun.model.strong_count() > 0);
        self.compositor.clear();
        self.textures.let_go();
    }

    /// The gun (or knife) `path`, the schema's `item`, as the loadout `team` of team `t` has it
    /// (without the meshes `hidden`), and whether it is its legacy mesh: the one something shows
    /// already, or loaded.
    pub(crate) fn gun(&mut self, catalog: Option<&Catalog>, (team, t): (&TeamLoadout, usize), item: Option<&str>, path: &str, hidden: &[&str]) -> cs2_assets::Result<(Arc<GpuModel>, bool)> {
        let look = Look {
            path: path.to_owned(),
            skin: item.and_then(|i| team.skins.get(i)).cloned(),
            stickers: item.and_then(|i| team.stickers.get(i)).filter(|on| !on.is_empty()).map(|on| (t, on.iter().map(|(slot, s)| (*slot, s.kit.clone())).collect())),
        };
        if let Some(shown) = self.guns.iter().filter(|gun| gun.look == look).find_map(|gun| Some((gun.model.upgrade()?, gun.legacy))) {
            return Ok(shown);
        }
        let skin = item.and_then(|i| self.skin_plan(catalog, team, i));
        let stickers = item.map(|i| self.stickers(catalog, team, i)).unwrap_or_default();
        let legacy = skin.as_ref().is_some_and(|s| s.legacy);
        let model = Arc::new(self.upload(path, if legacy { "body_legacy" } else { "" }, hidden, Finish { skin: skin.as_ref(), stickers: &stickers, material: None })?);
        self.guns.push(Gun { look, legacy, model: Arc::downgrade(&model) });
        Ok((model, legacy))
    }

    /// The stickers the team's loadout puts on `item`, with their materials and the constants
    /// their shader gives them.
    pub(crate) fn stickers(&mut self, catalog: Option<&Catalog>, team: &TeamLoadout, item: &str) -> Vec<StickerDraw> {
        let (Some(slots), Some(catalog)) = (team.stickers.get(item), catalog) else { return Vec::new() };
        slots
            .iter()
            .filter_map(|(&slot, s)| {
                let Some(kit) = catalog.sticker(&s.kit) else {
                    log::warn!("CS2 sticker {}: not in the item schema", s.kit);
                    return None;
                };
                let path = cs2_items::sticker_material(&kit.material);
                let material = read_resource(&self.vpk, &path).and_then(|r| Material::parse(&r)).map_err(|e| log::warn!("CS2 sticker {path}: {e}")).ok()?;
                let params: Vec<(String, [f32; 4])> = material.ints.iter().map(|(k, v)| (k.clone(), [*v as f32; 4]))
                    .chain(material.floats.iter().map(|(k, v)| (k.clone(), [*v; 4])))
                    .chain(material.vectors.iter().map(|(k, v)| (k.clone(), *v)))
                    .collect();
                let shader = material.shader.trim_end_matches(".vfx");
                let Some(values) = self.compositor.pixel_values(shader, &params) else {
                    log::warn!("CS2 sticker {path}: no {shader} shader to give its constants");
                    return None;
                };
                let constants = models::StickerConstants::new(|name| values.get(name).copied());
                Some(StickerDraw { slot: usize::from(slot), pose: sticker_pose(s), material, constants })
            })
            .collect()
    }

    /// The skin the team's loadout has for `item`, ready to make.
    pub(crate) fn skin_plan(&self, catalog: Option<&Catalog>, team: &TeamLoadout, item: &str) -> Option<SkinPlan> {
        let skin = team.skins.get(item)?;
        let catalog = catalog?;
        let kit = catalog.kit(&skin.paint);
        let Some(path) = catalog.composite(&skin.paint) else {
            log::warn!("CS2 skin {}: no composite material", skin.paint);
            return None;
        };
        let doc = composite::Sources::composite(&mut VpkSources(&self.vpk), path)?;
        let wear = kit.map_or(skin.wear, |k| skin.wear.clamp(k.wear_min, k.wear_max));
        Some(SkinPlan { doc, instance: composite::Instance { seed: skin.seed, wear }, legacy: kit.is_some_and(|k| k.legacy) })
    }

    /// The gun standing in for engine view model `key` (or the wearer's knife for the knife),
    /// skinned as what `team` of team `t` wears says.
    fn view_model(&mut self, team: &TeamLoadout, t: usize, arms: &Skeleton, key: &str) -> cs2_assets::Result<ViewModel> {
        let (model_path, folder, hidden, attachments, category, clip) = if key == weapons::KNIFE {
            // The default CT knife's clips live under `_default_knife`.
            let dir = if team.knife == "knife_default_ct" { "_default_knife" } else { team.knife.as_str() };
            (knife_model(&team.knife), format!("knife/{dir}"), &[][..], weapons::MUZZLE, weapons::KNIFE_CATEGORY, 0)
        } else {
            let w = weapons::weapon(key).ok_or_else(|| cs2_assets::Error::NotFound(format!("a CS2 weapon for {key}")))?;
            (w.model.to_owned(), w.clips.to_owned(), w.hidden, w.attachments, w.category, w.clip)
        };
        let rig = Rig::load(&self.vpk, arms, &folder)?;
        let catalog = self.catalog();
        let item = catalog.as_ref().and_then(|c| c.item_by_model(&model_path)).map(|i| i.name.clone());
        let (model, legacy) = self.gun(catalog.as_deref(), (team, t), item.as_deref(), &model_path, hidden)?;
        let binding = Binding::new(&model.bones, &model.constraints, &rig.weapon);
        // The animation graph picks the weapon's own graph by its item name.
        let weapon_type = item.clone().unwrap_or_else(|| {
            log::warn!("CS2 {key}: {model_path} is not in the item schema; its animation graph cannot be picked");
            String::new()
        });
        let charm = item.as_deref().and_then(|i| self.charm(catalog.as_deref(), team, i, legacy));
        let modules = item.as_deref().map(|i| self.modules(team, i, legacy, &model)).unwrap_or_default();
        log::info!(
            "CS2 {key}: {model_path} ({}, {} stickers, charm {:?}) and its clips loaded",
            team.skins.get(item.as_deref().unwrap_or_default()).map_or("no skin", |s| s.paint.as_str()),
            item.as_deref().and_then(|i| team.stickers.get(i)).map_or(0, |on| on.len()),
            item.as_deref().and_then(|i| team.keychains.get(i))
        );
        let (muzzles, shells) = view_model_effects(&self.vpk, &model_path, &folder);
        Ok(ViewModel { rig, model, binding, attachments, muzzles: muzzles.into(), shells: shells.into(), charm, modules, weapon_type, category, clip, legacy, playing: None })
    }

    /// The charm the team's loadout hangs on `item`, loaded to hang from the gun's `keychain`
    /// attachment (`keychain_legacy` on the legacy mesh).
    pub(crate) fn charm(&mut self, catalog: Option<&Catalog>, team: &TeamLoadout, item: &str, legacy: bool) -> Option<charm::Charm> {
        let name = team.keychains.get(item)?;
        let Some(keychain) = catalog?.keychain(name) else {
            log::warn!("CS2 charm {name}: not in the item schema");
            return None;
        };
        let material = match &keychain.material {
            Some(path) => match read_resource(&self.vpk, path).and_then(|r| Material::parse(&r)) {
                Ok(m) => Some(m),
                Err(e) => {
                    log::warn!("CS2 charm {name}: its material {path}: {e}");
                    return None;
                }
            },
            None => None,
        };
        let finish = Finish { skin: None, stickers: &[], material: material.as_ref() };
        let model = self.upload(&keychain.model, "", &[], finish).map_err(|e| log::warn!("CS2 charm {}: {e}", keychain.model)).ok()?;
        Some(charm::Charm::new(model, if legacy { "keychain_legacy" } else { "keychain" }))
    }
}

/// Where a loadout has sticker `s`, and how scraped.
pub(crate) fn sticker_pose(s: &cs2_items::Sticker) -> models::StickerPose {
    models::StickerPose { moved: [s.place.x, s.place.y], turned: s.place.rotation, wear: s.wear }
}

/// What the loading thread is told: a model to load as a loadout wears it (`now`: a frame
/// is drawing without it; else it was asked for ahead) and the request's number, or that one
/// asked for ahead is needed now.
enum Request {
    Load { id: u64, want: Want, team: Box<TeamLoadout>, now: bool },
    Hurry(Want),
    /// Work of another kind to do ahead of the frames, done when it is read.
    Work(Box<dyn FnOnce() + Send>),
}

/// What the loading thread has to load, in the order asked.
#[derive(Default)]
struct Queue(VecDeque<(u64, Want, Box<TeamLoadout>, bool)>);

impl Queue {
    fn take(&mut self, request: Request) {
        match request {
            // What waits here to be loaded as the loadout had it is loaded as it has it now, once.
            Request::Load { id, want, team, now } => match self.0.iter_mut().find(|(_, w, ..)| *w == want) {
                Some(waiting) => *waiting = (id, want, team, now || waiting.3),
                None => self.0.push_back((id, want, team, now)),
            },
            Request::Hurry(want) => self.0.iter_mut().filter(|(_, w, ..)| *w == want).for_each(|(.., now)| *now = true),
            Request::Work(work) => work(),
        }
    }

    /// The next to load: the first a frame is drawing without, else the first asked ahead.
    fn next(&mut self) -> Option<(u64, Want, Box<TeamLoadout>)> {
        let at = self.0.iter().position(|(.., now)| *now).unwrap_or(0);
        self.0.remove(at).map(|(id, want, team, _)| (id, want, team))
    }
}

/// The loading thread's ends on the frame's side: what was asked and is not here yet.
pub(crate) struct Jobs {
    requests: Sender<Request>,
    results: Receiver<(u64, Loaded)>,
    /// What is asked for and not here yet: the request that is to bring it (what an earlier one
    /// brings is not taken), and whether a frame is drawing without it.
    pending: HashMap<Want, (u64, bool)>,
    /// How many requests have been made, which numbers them.
    asked: u64,
}

impl Jobs {
    /// Starts the thread loading with `loader`.
    pub(crate) fn start(loader: &Arc<Mutex<Loader>>) -> Jobs {
        let (requests, asked) = channel::<Request>();
        let (done, results) = channel();
        let loader = Arc::clone(loader);
        let spawned = std::thread::Builder::new().name("cs2 models".to_owned()).spawn(move || {
            let mut queue = Queue::default();
            loop {
                // Everything asked so far is known before the next is picked.
                if queue.0.is_empty() {
                    let Ok(request) = asked.recv() else { break };
                    queue.take(request);
                }
                asked.try_iter().for_each(|request| queue.take(request));
                let Some((id, want, team)) = queue.next() else { continue };
                let loaded = locked(&loader).load(want, &team);
                // The layer may be gone (the game closed): nothing more to load then.
                if done.send((id, loaded)).is_err() {
                    break;
                }
            }
        });
        if let Err(e) = spawned {
            log::warn!("CS2 models: no loading thread ({e}); the models load in the frames that ask");
        }
        Jobs { requests, results, pending: HashMap::new(), asked: 0 }
    }

    /// Asks for `want` as `team` wears it, once (`now`: a frame is drawing without it, and it
    /// goes before what was asked for ahead, also when it was itself); without the thread it
    /// is loaded here by `loader` and given back.
    pub(crate) fn ask(&mut self, want: Want, team: TeamLoadout, now: bool, loader: &Mutex<Loader>) -> Option<Loaded> {
        let (want, team) = self.request(want, team, now)?;
        Some(locked(loader).load(want, &team))
    }

    /// [`Jobs::ask`] of the thread; what there is no thread for is given back.
    fn request(&mut self, want: Want, team: TeamLoadout, now: bool) -> Option<(Want, Box<TeamLoadout>)> {
        if let Some((_, hurried)) = self.pending.get_mut(&want) {
            if now && !*hurried {
                *hurried = true;
                // (Unsent: the thread is gone, and so is what it had to load.)
                let _ = self.requests.send(Request::Hurry(want));
            }
            return None;
        }
        self.asked += 1;
        self.pending.insert(want.clone(), (self.asked, now));
        match self.requests.send(Request::Load { id: self.asked, want, team: Box::new(team), now }) {
            Ok(()) => None,
            Err(unsent) => {
                let Request::Load { want, team, .. } = unsent.0 else { return None };
                self.pending.remove(&want);
                Some((want, team))
            }
        }
    }

    /// Has the thread do `work` before it loads the next model; not done without the thread.
    pub(crate) fn work(&mut self, work: Box<dyn FnOnce() + Send>) {
        let _ = self.requests.send(Request::Work(work));
    }

    /// What has been loaded since the last call, as last asked for.
    pub(crate) fn take(&mut self) -> Vec<Loaded> {
        let mut out = Vec::new();
        while let Ok(loaded) = self.results.try_recv() {
            out.extend(self.current(loaded));
        }
        out
    }

    /// Waits for `want` (asked for), or for everything asked for; gives what was loaded
    /// meanwhile.
    pub(crate) fn wait(&mut self, want: Option<&Want>) -> Vec<Loaded> {
        let mut out = Vec::new();
        while want.map_or(!self.pending.is_empty(), |w| self.pending.contains_key(w)) {
            let Ok(loaded) = self.results.recv() else { break };
            out.extend(self.current(loaded));
        }
        out
    }

    fn current(&mut self, (id, loaded): (u64, Loaded)) -> Option<Loaded> {
        let want = loaded.want();
        if self.pending.get(&want).is_none_or(|(asked, _)| *asked != id) {
            return None;
        }
        self.pending.remove(&want);
        Some(loaded)
    }

    /// What is asked for and not here yet that is `changed` since, each with whether a frame is
    /// drawing without it: what is loaded of it is no longer taken, and it is to be asked for
    /// again.
    pub(crate) fn forget(&mut self, changed: impl Fn(&Want) -> bool) -> Vec<(Want, bool)> {
        self.pending.extract_if(|want, _| changed(want)).map(|(want, (_, now))| (want, now)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loadout changes twice while the thread is at the first model: each is loaded once more,
    /// as asked for last, what has not changed keeps its place, and who waits gets the last.
    #[test]
    fn what_was_asked_for_another_loadout_is_loaded_once_as_it_is_now() {
        let (requests, asked) = channel();
        let (done, results) = channel();
        let mut jobs = Jobs { requests, results, pending: HashMap::new(), asked: 0 };
        let team = |agent: &str| TeamLoadout { agent: agent.to_owned(), ..cs2_items::Loadout::default().teams[0].clone() };
        let shell = || Want::Prop("shell.vmdl".to_owned());
        for want in [Want::Arms(0), Want::Arms(1), shell()] {
            assert!(jobs.request(want, team("old"), false).is_none());
        }
        let mut queue = Queue::default();
        asked.try_iter().for_each(|request| queue.take(request));
        let first = queue.next().map(|(id, want, _)| (id, want));
        assert_eq!(first, Some((1, Want::Arms(0))));
        for agent in ["newer", "newest"] {
            let mut changed = jobs.forget(|want| matches!(want, Want::Arms(_)));
            changed.sort_by_key(|(want, _)| *want != Want::Arms(0));
            assert_eq!(changed.iter().map(|(want, _)| want.clone()).collect::<Vec<_>>(), [Want::Arms(0), Want::Arms(1)]);
            for (want, _) in changed {
                assert!(jobs.request(want, team(agent), false).is_none());
            }
            asked.try_iter().for_each(|request| queue.take(request));
        }
        // The first as it was arrives: not taken, and still waited for.
        assert!(done.send((1, Loaded::Arms(0, None))).is_ok());
        assert!(jobs.take().is_empty() && jobs.pending.len() == 3);
        let left: Vec<(u64, Want, String)> = std::iter::from_fn(|| queue.next()).map(|(id, want, team)| (id, want, team.agent)).collect();
        assert_eq!(left.iter().map(|(_, want, agent)| (want.clone(), agent.as_str())).collect::<Vec<_>>(), [(Want::Arms(1), "newest"), (shell(), "old"), (Want::Arms(0), "newest")]);
        for (id, want, _) in left {
            let loaded = match want {
                Want::Arms(w) => Loaded::Arms(w, None),
                _ => Loaded::Prop("shell.vmdl".to_owned(), None),
            };
            assert!(done.send((id, loaded)).is_ok());
        }
        assert_eq!(jobs.wait(Some(&Want::Arms(0))).len(), 3);
        assert!(jobs.pending.is_empty());
    }

    #[test]
    fn what_a_frame_draws_without_loads_before_what_was_asked_ahead() {
        let load = |want: Want, now: bool| Request::Load { id: 0, want, team: Box::new(cs2_items::Loadout::default().teams[0].clone()), now };
        let order = |queue: &mut Queue| std::iter::from_fn(|| queue.next()).map(|(_, want, _)| want).collect::<Vec<_>>();
        let (pistol, rifle, knife) = (Want::ViewModel(0, "v_usp.mdl".to_owned()), Want::ViewModel(0, "v_ak47.mdl".to_owned()), Want::ViewModel(0, "v_knife.mdl".to_owned()));
        // Ahead of the frames: in the order asked.
        let mut queue = Queue::default();
        queue.take(load(pistol.clone(), false));
        queue.take(load(rifle.clone(), false));
        assert_eq!(order(&mut queue), [pistol.clone(), rifle.clone()]);
        // The gun a frame asks for goes first; so does one asked ahead that a frame then needs.
        queue.take(load(pistol.clone(), false));
        queue.take(load(rifle.clone(), false));
        queue.take(load(knife.clone(), true));
        queue.take(Request::Hurry(rifle.clone()));
        assert_eq!(order(&mut queue), [rifle, knife, pistol]);
    }
}
