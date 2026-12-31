//! CS2's sound events played ([`Player`]): an event started by name at a place ([`Source`]) is
//! parsed as the `csgo_mega` stack reads it ([`stack`]), blocked by its like just played, cut
//! to its instance limit, one of its files picked, its volume and pitch drawn, and its children
//! started with it; while it plays, its voice follows the listener ([`View`]): the distance's
//! volume, pitch and EQ, the HRTF's direction, the world's occlusion (the caller's trace), the
//! mixer's groups and layers ([`mixgroups`]) and the reverb preset's share for the room. The
//! caller says what starts, where the listener and the entities are, and which room it is.

use std::collections::HashMap;
use std::sync::Arc;

use cs2_assets::kv3;
use cs2_assets::sound::SoundEvents;

use crate::ffi::SteamAudio;
use crate::mix::{self, CUT_FADE, MainGraph, Params, Settings, VoiceGraph, Voices};
use crate::mixgroups::{DspModifiers, Mixer, Resolved};
use crate::music::Music;
use crate::stack::{EventDef, GraphCurves};
use crate::{bank, vmix};

/// Child events nest at most this deep.
const MAX_DEPTH: u32 = 4;
/// Occlusion: rays to and around the source, this far apart, again after this long.
const OCCLUSION_SPREAD: f32 = 16.0;
const OCCLUSION_INTERVAL: f64 = 0.1;
/// `voice_fade_out_time`: a voice whose distance volume falls under the culling threshold.
const CULL_FADE: f32 = 0.2;

/// CS2's sound data.
struct Data {
    /// The events that play, by lowercase name, as the stack reads them: the files' own
    /// trees are not kept (sixteen thousand events of a few fields each).
    events: HashMap<String, Arc<EventDef>>,
    /// How many events the files have.
    count: usize,
    mixer: Mixer,
    dsp: DspModifiers,
    /// The main graph's reverb presets (`reverbPresetSwitch`'s subgraphs).
    rooms: Vec<String>,
    curves: GraphCurves,
}

/// What [`load`] read, for [`Player::loaded`]: the data, the graphs and Steam Audio when it
/// loaded.
pub struct Loaded {
    data: Data,
    voice: VoiceGraph,
    main: Option<MainGraph>,
    steam: Option<Arc<SteamAudio>>,
}

impl Loaded {
    /// How many events, mix layers and reverb presets there are, and whether the HRTF loaded.
    pub fn counts(&self) -> (usize, usize, usize, bool) {
        (self.data.count, self.data.mixer.layer_count(), self.data.rooms.len(), self.steam.is_some())
    }
}

/// A resource's `DATA` block.
pub fn read_data(vpk: &cs2_assets::Vpk, path: &str) -> Result<kv3::Value, String> {
    let res = cs2_assets::read_resource(vpk, path).map_err(|e| format!("{path}: {e}"))?;
    kv3::parse(res.data(b"DATA").ok_or_else(|| format!("{path} without DATA"))?).map_err(|e| format!("{path}: {e}"))
}

/// The main graph (`__main__.vmix`) at `rate` with the subgraphs its switches name, and the
/// reverb presets among them. A subgraph that does not load is reported and not switched to.
fn main_graph(vpk: &cs2_assets::Vpk, rate: u32) -> Result<(MainGraph, Vec<String>), String> {
    let main = vmix::Graph::parse(&read_data(vpk, "sounds/graphs/__main__.vmix")?)?;
    let mut names = main.subgraphs();
    names.dedup();
    let mut templates = HashMap::new();
    for name in &names {
        if templates.contains_key(&vmix::name_hash(name)) {
            continue;
        }
        match read_data(vpk, &format!("sounds/graphs/{}.vmix", name.to_ascii_lowercase())).and_then(|d| vmix::Graph::parse(&d)) {
            Ok(g) => {
                templates.insert(vmix::name_hash(&g.name), Arc::new(g));
            }
            Err(e) => log::warn!("CS2 sounds: subgraph {name}: {e} (not played)"),
        }
    }
    let rooms = names.iter().filter(|n| n.starts_with("reverb_")).cloned().collect();
    let cx = vmix::Context { rate: rate as f32, block: mix::BLOCK, templates };
    let instance = vmix::Instance::new(Arc::new(main), 2, &cx)?;
    Ok((MainGraph { instance, cx }, rooms))
}

/// Reads the events of `files` and the mixer, the graphs and the curves from `vpk`, and loads
/// Steam Audio for `rate` (slow: for a thread of its own).
pub fn load(vpk: &cs2_assets::Vpk, rate: u32, files: &[&str]) -> Result<Loaded, String> {
    let mixers = vpk.read("scripts/soundmixers.txt").map_err(|e| e.to_string()).and_then(|d| kv3::parse_text(&String::from_utf8_lossy(&d)).map_err(|e| e.to_string()))?;
    let mixer = Mixer::parse(&mixers);
    let (events, count) = {
        let read = SoundEvents::load(vpk, files);
        let events = read.names().filter_map(|name| Some((name.to_owned(), Arc::new(EventDef::parse(&read.get(name)?, &mixer)?)))).collect();
        (events, read.len())
    };
    let dsp = DspModifiers::parse(&read_data(vpk, "soundstacks/dsp_mix_modifiers.vdata")?);
    let voice_data = read_data(vpk, "sounds/graphs/csgo_voice_main.vmix")?;
    let occlusion = vmix::processor_desc(&voice_data, "OcclusionFilter").ok_or("the voice graph without OcclusionFilter")?;
    let eq = vmix::processor_desc(&voice_data, "audio.EQ82").ok_or("the voice graph without audio.EQ82")?;
    let voice = VoiceGraph { occlusion: vmix::filter::Desc::parse(occlusion)?, eq: vmix::eq_sections(eq, rate as f32)? };
    let (main, rooms) = match main_graph(vpk, rate) {
        Ok((g, rooms)) => (Some(g), rooms),
        Err(e) => {
            log::warn!("CS2 sounds: the main graph: {e} (no reverb, deafening or final compressor)");
            (None, Vec::new())
        }
    };
    let curves = GraphCurves::new().ok_or("the voice graph's curves")?;
    let steam = match cs2_assets::install::steam_audio_library() {
        Some(path) => SteamAudio::load(&path, rate, mix::BLOCK).map_err(|e| log::warn!("CS2 sounds: Steam Audio: {e} (panned instead)")).ok(),
        None => {
            log::warn!("CS2 sounds: no phonon.dll (panned instead)");
            None
        }
    };
    Ok(Loaded { data: Data { events, count, mixer, dsp, rooms, curves }, voice, main, steam })
}

/// The listener: its eye and axes, its feet (CS2's player sounds are placed from the feet),
/// the entity it is and the time (one that only goes on: the events' blocking, fades and mix
/// layers run by it).
#[derive(Debug, Clone, Copy, Default)]
pub struct View {
    pub origin: [f32; 3],
    pub forward: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub feet: [f32; 3],
    pub entity: i32,
    pub time: f64,
}

impl View {
    /// `$auto:yaw.sin`.
    fn yaw_sin(&self) -> f32 {
        if self.forward[0] == 0.0 && self.forward[1] == 0.0 { 0.0 } else { self.forward[1].atan2(self.forward[0]).sin() }
    }
}

/// Where an event plays: on `entity` (where it is now, else at `origin`, where it started), or
/// at the listener's eye (`eye`: `EntityEyePos`). A player's (`feet`): its place is its feet,
/// and the event's own offset is added to it.
#[derive(Debug, Clone, Copy)]
pub struct Source {
    pub entity: i32,
    pub origin: [f32; 3],
    pub eye: bool,
    pub feet: bool,
}

impl Source {
    /// At the eye of the listener `view`.
    pub fn ear(view: &View) -> Source {
        Source { entity: view.entity, origin: view.origin, eye: true, feet: false }
    }
}

/// How the voices are mixed, as the listener's settings say: the master volume, paused, and
/// whether the HRTF, the reverb and the mix layers are on.
#[derive(Debug, Clone, Copy)]
pub struct Mix {
    pub master: f32,
    pub paused: bool,
    pub hrtf: bool,
    pub reverb: bool,
    pub layers: bool,
}

impl Default for Mix {
    fn default() -> Self {
        Mix { master: 1.0, paused: false, hrtf: true, reverb: true, layers: true }
    }
}

/// A playing event's voice.
struct Playing {
    id: u64,
    def: Arc<EventDef>,
    at: Source,
    volume: f32,
    /// The share of its distance it is heard as from ([`Player::start_nearer`]).
    nearer: f32,
    pitch: f32,
    stopped: Option<f64>,
    /// The share of the lines to the source the world blocks, and when they were traced.
    occlusion: f32,
    traced: Option<f64>,
}

/// An event started, for `block_matching_events`.
struct Recent {
    event: String,
    entity: i32,
    origin: [f32; 3],
    time: f64,
}

/// An event setting a mix layer (`soundmixer_set_mixlayer_amount`): the layer at its curve
/// over the event's time until the curve's end or 0, the event's voice gone or not
/// (`mixlayer_keepalive`).
struct LayerSetter {
    layer: usize,
    curve: cs2_assets::sound::Curve,
    start: f64,
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

/// CS2's events playing, on the thread that starts them: events in, their voices out to the
/// mixer's.
pub struct Player {
    data: Option<Data>,
    /// Parsed events by lower-case name (`None`: not a `csgo_mega` event with files).
    voices: Voices,
    bank: bank::Bank,
    playing: Vec<Playing>,
    recent: Vec<Recent>,
    /// The file each event played last (`random_exclusive`).
    last_pick: HashMap<String, usize>,
    next_id: u64,
    rng: u64,
    view: View,
    mix: Mix,
    /// Where each entity is now, by index (a player's: its feet).
    origins: Vec<Option<[f32; 3]>>,
    /// Voices to stop at the next update, with their fade.
    stops: Vec<(u64, f32)>,
    /// The mix layers' amounts, the groups resolved with them, and what sets them.
    amounts: Vec<f32>,
    resolved: Vec<Resolved>,
    setters: Vec<LayerSetter>,
    /// The reverb preset the room selects (`RoomDSP`, a name hash).
    room: u32,
    /// The music kit's.
    music: Music,
}

impl Player {
    /// The player and its mixer (the stream's side) at `rate`; it plays once [`load`]'s data
    /// is handed to it ([`Player::loaded`]).
    pub fn new(rate: u32) -> (Player, mix::Mixer) {
        let (voices, mixer) = mix::mixer(rate);
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0x9E37_79B9_7F4A_7C15, |d| d.as_nanos() as u64) | 1;
        let player = Player {
            data: None,
            voices,
            bank: bank::Bank::start(),
            playing: Vec::new(),
            recent: Vec::new(),
            last_pick: HashMap::new(),
            next_id: 1,
            rng: seed,
            view: View::default(),
            mix: Mix::default(),
            origins: Vec::new(),
            stops: Vec::new(),
            amounts: Vec::new(),
            resolved: Vec::new(),
            setters: Vec::new(),
            room: 0,
            music: Music::default(),
        };
        (player, mixer)
    }

    /// The data arrived: the HRTF and the graphs to the voices.
    pub fn loaded(&mut self, loaded: Loaded) {
        let Loaded { data, voice, main, steam } = loaded;
        if let Some(steam) = steam {
            self.voices.set_steam(steam);
        }
        self.voices.set_graphs(voice, main);
        self.amounts = vec![0.0; data.mixer.layer_count()];
        self.resolved = data.mixer.resolve(&self.amounts);
        self.data = Some(data);
    }

    /// The data is here: events play.
    pub fn ready(&self) -> bool {
        self.data.is_some()
    }

    /// The listener as last told.
    pub fn view(&self) -> &View {
        &self.view
    }

    /// xorshift64*: a number in 0..1.
    pub fn random(&mut self) -> f32 {
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn random_in(&mut self, (min, max): (f32, f32)) -> f32 {
        min + (max - min) * self.random()
    }

    /// The event `name`, when it is one that plays.
    fn def(&self, name: &str) -> Option<Arc<EventDef>> {
        let def = self.data.as_ref()?.events.get(&name.to_ascii_lowercase()).cloned();
        if def.is_none() {
            log::debug!("CS2 sounds: no playable event {name}");
        }
        def
    }

    /// CS2 has event `name`, one that plays.
    pub fn has(&self, name: &str) -> bool {
        self.def(name).is_some()
    }

    /// Queues the files of `name` and its children, so they are decoded when it first plays.
    pub fn preload(&mut self, name: &str) {
        self.preload_nested(name, 0);
    }

    fn preload_nested(&mut self, name: &str, depth: u32) {
        let Some(def) = self.def(name) else { return };
        for f in &def.files {
            self.bank.get(f);
        }
        if depth < MAX_DEPTH {
            for c in &def.children {
                self.preload_nested(c, depth + 1);
            }
        }
    }

    /// The frame's listener, mix and entities' places (by index; a player's: its feet), for
    /// what starts in it and for [`Player::update`].
    pub fn listen(&mut self, view: View, mix: Mix, origins: impl Iterator<Item = Option<[f32; 3]>>) {
        self.view = view;
        self.mix = mix;
        self.origins.clear();
        self.origins.extend(origins);
    }

    /// Where `at` plays `def`: the eye, a player's feet plus the event's offset (the
    /// listener's own from the view), an entity's place, or where it started.
    fn position(&self, def: &EventDef, at: &Source) -> [f32; 3] {
        if at.eye {
            return self.view.origin;
        }
        if at.feet && at.entity == self.view.entity {
            return add(self.view.feet, def.position_offset);
        }
        let origin = usize::try_from(at.entity).ok().filter(|&e| e > 0).and_then(|e| self.origins.get(e).copied().flatten()).unwrap_or(at.origin);
        if at.feet { add(origin, def.position_offset) } else { origin }
    }

    /// The share of five lines from the view to and around `pos` the world blocks.
    fn occlusion(&self, pos: [f32; 3], trace: &dyn Fn([f32; 3], [f32; 3]) -> f32) -> f32 {
        let (r, u) = (scale(self.view.right, OCCLUSION_SPREAD), scale(self.view.up, OCCLUSION_SPREAD));
        let targets = [pos, add(pos, r), sub(pos, r), add(pos, u), sub(pos, u)];
        let blocked = targets.iter().filter(|&&t| trace(self.view.origin, t) < 0.99).count();
        blocked as f32 / targets.len() as f32
    }

    /// The voice's parameters now, and its distance volume. The sends are the stack's: the wet
    /// share (`reverb_wet` × the preset's modifier for the group at the distance × the group's
    /// reverb share) and the ducking bypass share, each split at equal power
    /// (`math_crossfade_float`); a `dsp_bypass` event plays as it is to that submix alone.
    fn params(&self, p: &Playing) -> Option<(Params, f32)> {
        let data = self.data.as_ref()?;
        let curves = &data.curves;
        let def = &p.def;
        let pos = self.position(def, &p.at);
        let d = sub(pos, self.view.origin);
        let distance = length(d);
        let local = [dot(d, self.view.right), dot(d, self.view.up), -dot(d, self.view.forward)];
        let direction = if distance > 1e-3 { scale(local, 1.0 / distance) } else { [0.0, 0.0, -1.0] };
        let heard = distance * p.nearer;
        let distance_volume = def.distance_volume(heard);
        let fade = match p.stopped {
            Some(at) if def.fadetime.is_some() => def.fade((self.view.time - at) as f32).0,
            _ => 1.0,
        };
        let group = def.mixgroup.and_then(|g| self.resolved.get(g)).copied().unwrap_or(Resolved { vol: 1.0, dsp: 1.0 });
        let pitch = p.pitch * def.distance_pitch(heard);
        if def.dsp_bypass {
            let gain = p.volume * distance_volume * fade * group.vol;
            return Some((Params { gain, pitch, hrtf: 0.0, direction, eq: 0.0, occlusion: (22000.0, 0.0), sends: [0.0, 0.0, 0.0, 0.0, 1.0] }, distance_volume));
        }
        let x = p.occlusion * def.occlusion_frequency_scale;
        let (occlusion_gain, occlusion) = if def.occlusion_intensity > 0.0 {
            (curves.occlusion_gain.eval(x), (curves.occlusion_cutoff.eval(x), if x > 1.0 { 1.0 } else { def.occlusion_intensity }))
        } else {
            (1.0, (22000.0, 0.0))
        };
        let wet = if self.mix.reverb { (def.reverb_wet * data.dsp.get(self.room, &data.mixer, def.mixgroup, heard * def.distance_multiplier) * group.dsp).clamp(0.0, 1.0) } else { 0.0 };
        let duck = def.ducking_bypass.clamp(0.0, 1.0);
        let half_pi = std::f32::consts::FRAC_PI_2;
        let (dry, wet) = ((wet * half_pi).cos(), (wet * half_pi).sin());
        let (kept, bypass) = ((duck * half_pi).cos(), (duck * half_pi).sin());
        let params = Params {
            gain: p.volume * distance_volume * fade * group.vol * occlusion_gain,
            pitch,
            hrtf: 1.0 - def.unfiltered(heard),
            direction,
            eq: curves.distance_eq.eval(distance) * def.distance_effect_mix,
            occlusion,
            sends: [dry * kept, wet * kept, dry * bypass, wet * bypass, 0.0],
        };
        Some((params, distance_volume))
    }

    /// Stops a voice: over its fade curve when it has one, else over `secs`.
    fn stop(&mut self, index: usize, secs: f32) {
        let time = self.view.time;
        let Some(p) = self.playing.get_mut(index) else { return };
        if p.stopped.is_some() {
            return;
        }
        p.stopped = Some(time);
        if p.def.fadetime.is_none() {
            self.stops.push((p.id, secs));
        }
    }

    /// Starts event `name` at `at`, its volume scaled by `volume`, and its children; whether
    /// it is an event (one blocked or out of earshot still counts).
    pub fn start(&mut self, name: &str, at: Source, volume: f32) -> bool {
        self.start_nested(name, at, volume, 1.0, 0)
    }

    /// [`Player::start`] of an event the listener is in reach of (one blocked by its like still
    /// counts); nothing plays out of it, and the caller's own sound may.
    pub fn start_in_reach(&mut self, name: &str, at: Source, volume: f32) -> bool {
        self.in_reach(name, &at, 0) && self.start(name, at, volume)
    }

    /// Whether event `name` or one of its children is loud enough at `at` to start a voice.
    fn in_reach(&self, name: &str, at: &Source, depth: u32) -> bool {
        let Some(def) = self.def(name) else { return false };
        let distance = length(sub(self.position(&def, at), self.view.origin));
        def.distance_volume(distance) >= def.culling || (depth < MAX_DEPTH && def.children.iter().any(|c| self.in_reach(c, at, depth + 1)))
    }

    /// [`Player::start`], the event heard as from `nearer` of its distance: the
    /// `public.distance_multiplier` CS2's game sets on an event it starts (the planted bomb's
    /// beeps, louder and heard from further off to its end).
    pub fn start_nearer(&mut self, name: &str, at: Source, volume: f32, nearer: f32) -> bool {
        self.start_nested(name, at, volume, nearer, 0)
    }

    fn start_nested(&mut self, name: &str, at: Source, volume: f32, nearer: f32, depth: u32) -> bool {
        let Some(def) = self.def(name) else { return false };
        let key = name.to_ascii_lowercase();
        let pos = self.position(&def, &at);
        let now = self.view.time;
        if let Some(b) = def.blocking {
            let blocked = self.recent.iter().any(|r| r.event == key && (!b.entity || r.entity == at.entity) && (b.distance <= 0.0 || length(sub(r.origin, pos)) <= b.distance) && now - r.time < f64::from(b.duration));
            if blocked {
                return true;
            }
        }
        self.recent.push(Recent { event: key.clone(), entity: at.entity, origin: pos, time: now });
        if let Some((layer, curve)) = &def.layer {
            self.setters.push(LayerSetter { layer: *layer, curve: curve.clone(), start: now });
        }
        if def.instance_limit > 0 {
            let same: Vec<usize> = (0..self.playing.len()).filter(|&i| self.playing[i].stopped.is_none() && self.playing[i].at.entity == at.entity && Arc::ptr_eq(&self.playing[i].def, &def)).collect();
            let excess = (same.len() + 1).saturating_sub(def.instance_limit);
            for &i in same.iter().take(excess) {
                self.stop(i, CUT_FADE);
            }
        }
        let n = def.files.len();
        let last = self.last_pick.get(&key).copied();
        let pick = match (n, last) {
            (0 | 1, _) => 0,
            (n, Some(last)) => {
                let k = ((self.random() * (n - 1) as f32) as usize).min(n - 2);
                if k >= last { k + 1 } else { k }
            }
            (n, None) => ((self.random() * n as f32) as usize).min(n - 1),
        };
        self.last_pick.insert(key, pick);
        let base_volume = (def.volume + self.random_in(def.volume_random)) * volume;
        let pitch = def.pitch + self.random_in(def.pitch_random);
        let playing = Playing { id: self.next_id, def: Arc::clone(&def), at, volume: base_volume, nearer, pitch, stopped: None, occlusion: 0.0, traced: None };
        self.next_id += 1;
        if let Some((params, distance_volume)) = self.params(&playing)
            && distance_volume >= def.culling
        {
            let slot = self.bank.get(&def.files[pick]);
            log::debug!("CS2 sound {name} on {} ({}): {:.0} units, gain {:.3}, HRTF {:.2}, sends {:?}, file {}", at.entity, if at.eye { "eye" } else { "entity" }, length(sub(pos, self.view.origin)), params.gain, params.hrtf, params.sends, def.files[pick]);
            self.voices.start(playing.id, slot, params, def.delay);
            self.playing.push(playing);
        }
        if depth < MAX_DEPTH {
            for child in &def.children {
                self.start_nested(child, at, volume, nearer, depth + 1);
            }
        }
        true
    }

    /// The id the next voice started takes (ids grow by one): the voices of what starts next
    /// are those from it up to this after.
    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    /// Stops the voices with `ids` (as [`Player::next_id`] numbered them): over their fade
    /// curves, else over `secs`.
    pub fn stop_ids(&mut self, ids: &std::ops::Range<u64>, secs: f32) {
        for i in 0..self.playing.len() {
            if ids.contains(&self.playing[i].id) {
                self.stop(i, secs);
            }
        }
    }

    /// Every voice cut; the music fades out.
    pub fn stop_all(&mut self) {
        self.voices.stop_all();
        let time = self.view.time;
        self.music.stop_all(time);
        for p in &mut self.playing {
            p.stopped.get_or_insert(time);
        }
        self.recent.clear();
    }

    /// The music kit chosen (its folder's name, `valve_cs2_01`), or none.
    pub fn set_music_kit(&mut self, name: Option<&str>) {
        self.music.set_kit(name);
    }

    /// Chooses music kit `name` and plays its preview.
    pub fn preview_music_kit(&mut self, name: &str) {
        self.music.preview(name);
    }

    /// The kit's `cue` (`StartRound`) from the next [`Player::update_music`] on.
    pub fn music(&mut self, cue: &'static str) {
        self.music.cue(cue);
    }

    /// The music of the frame, before [`Player::update`]: `menu` while the main menu shows (its
    /// music goes on then), at the volumes `cvar` gives. Whether the menu's plays.
    pub fn update_music(&mut self, menu: bool, cvar: &dyn Fn(&str) -> f32) -> bool {
        let random = self.random();
        let Some(data) = self.data.as_ref() else { return false };
        self.music.set_menu(menu);
        self.music.frame(self.view.time, random, cvar, &data.mixer, &self.resolved, &self.voices);
        self.music.menu_plays()
    }

    /// Fires the main graph's trigger `name` (`control.deafenLong`).
    pub fn trigger(&mut self, name: &'static str) {
        self.voices.trigger(name);
    }

    /// Mix layer `name` at `amount` (0..1) from the next update on.
    pub fn set_layer(&mut self, name: &str, amount: f32) {
        let Some(data) = self.data.as_ref() else { return };
        if let Some(a) = data.mixer.layer(name).and_then(|i| self.amounts.get_mut(i)) {
            *a = amount;
        }
    }

    /// The room the listener is in, by its number: `RoomDSP` takes CS2's reverb preset of that
    /// number (`reverb_N_…`), else `reverb_0_null` (the switch's last, where an unknown name
    /// falls).
    pub fn set_room(&mut self, room: i32) {
        let Some(data) = self.data.as_ref() else { return };
        let prefix = format!("reverb_{room}_");
        let name = data.rooms.iter().find(|n| n.starts_with(&prefix)).or_else(|| data.rooms.iter().find(|n| n.eq_ignore_ascii_case("reverb_0_null")));
        let hash = name.map_or(0, |n| vmix::name_hash(n));
        if hash != self.room {
            log::debug!("CS2 sounds: room {room} → {}", name.map_or("none", String::as_str));
        }
        self.room = hash;
    }

    /// The layers' amounts now (the ones set, then the ones playing events set) and the groups
    /// resolved with them (all at rest with the layers off).
    fn update_layers(&mut self) {
        let now = self.view.time;
        let Some(data) = self.data.as_ref() else { return };
        let amounts = &mut self.amounts;
        self.setters.retain(|s| {
            let t = (now - s.start) as f32;
            let v = s.curve.eval(t);
            if let Some(a) = amounts.get_mut(s.layer) {
                *a = v;
            }
            v > 0.0 && t < s.curve.x_max()
        });
        self.resolved = if self.mix.layers { data.mixer.resolve(&self.amounts) } else { data.mixer.resolve(&vec![0.0; self.amounts.len()]) };
    }

    /// Once a frame, after what started in it: every voice's parameters for where the listener
    /// and its source are now (the world between them by `trace`: the share of the line from
    /// the first point to the second that is free), the voices that faded or fell out of
    /// earshot stopped, the finished ones forgotten.
    pub fn update(&mut self, trace: &dyn Fn([f32; 3], [f32; 3]) -> f32) {
        if self.data.is_none() {
            return;
        }
        let now = self.view.time;
        self.update_layers();
        let mut params = Vec::with_capacity(self.playing.len());
        for i in 0..self.playing.len() {
            let p = &self.playing[i];
            if p.def.occlusion_intensity > 0.0 && !p.at.eye && p.at.entity != self.view.entity && p.traced.is_none_or(|t| now - t >= OCCLUSION_INTERVAL || now < t) {
                let target = self.occlusion(self.position(&p.def, &p.at), trace);
                let p = &mut self.playing[i];
                p.occlusion = if p.traced.is_some() { p.occlusion + (target - p.occlusion) * 0.5 } else { target };
                p.traced = Some(now);
            }
            let p = &self.playing[i];
            let Some((pr, distance_volume)) = self.params(p) else { continue };
            params.push((p.id, pr));
            match p.stopped {
                Some(at) if p.def.fadetime.is_some() && p.def.fade((now - at) as f32).1 => self.stops.push((p.id, CUT_FADE)),
                None if distance_volume < p.def.culling => self.stop(i, CULL_FADE),
                _ => {}
            }
        }
        params.append(&mut self.music.params);
        self.stops.append(&mut self.music.stops);
        let settings = Settings { master: self.mix.master, paused: self.mix.paused, hrtf: self.mix.hrtf, room: self.room, yaw_sin: self.view.yaw_sin() };
        let stops = std::mem::take(&mut self.stops);
        let finished = self.voices.update(&params, &stops, settings);
        self.playing.retain(|p| !finished.contains(&p.id));
        self.music.finished(&finished);
        self.recent.retain(|r| now - r.time < 1.0 && now >= r.time);
    }
}
