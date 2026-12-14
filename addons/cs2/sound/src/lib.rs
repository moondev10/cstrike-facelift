//! CS2's sounds in place of the original's (not in the original; docs/deviations.md "CS2
//! sounds"): every sound the engine starts is matched to the CS2 sound event that stands in
//! for it ([`cues`]) — shots, steps on each surface, jumps and landings, the knife, grenades, the
//! bomb, hits, bullet impacts — and the CS2 view model's clips start their own (reloads, draws,
//! inspects). The events are played by `cs2-audio` ([`cs2_audio::player`]) as CS2 plays them;
//! what is here is the game's side of it: which event a cue is, where the listener and the
//! players are (CS2 places a player's sounds from its feet), the reverb preset of the room the
//! engine's `room_type` names, the death fade, the deafening of a flashbang or a HE grenade
//! close by. Each group has its `cs2_snd_*` switch; a switched-off group, or a sound with no
//! CS2 stand-in, stays the original's. The CS2 interface's own sounds (its Panorama panels',
//! [`Link::ui`]) play at the ear.

mod cues;
mod talker;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use cs_plugin::{PluginAudio, PluginSounds, SoundCue, SoundFrame, SoundFrom};
use cs2_assets::kv3;
use cs2_audio::mix;
use cs2_audio::player::{self, Mix, Player, Source, View};

use cues::{Cue, Opt};

/// The switches (archived, hidden cvars, on by default) and their labels' tokens in settings
/// (CS2's where it has the word, else the port's own, `cs2/assets/resource`).
pub const CVARS: &[(&str, &str)] = &[
    ("cs2_snd_shots", "#CS2Port_Snd_Shots"),
    ("cs2_snd_weapon", "#CS2Port_Snd_Weapon"),
    ("cs2_snd_steps", "#CS2Port_Snd_Steps"),
    ("cs2_snd_knife", "#SFUI_WPNHUD_Knife"),
    ("cs2_snd_grenades", "#LoadoutSlot_Grenade"),
    ("cs2_snd_bomb", "#SFUI_BombSlot"),
    ("cs2_snd_hits", "#CS2Port_Snd_Hits"),
    ("cs2_snd_impacts", "#CS2Port_Snd_Impacts"),
    ("cs2_snd_hrtf", "#CS2Port_Snd_Hrtf"),
    ("cs2_snd_reverb", "#CS2Port_Snd_Reverb"),
    ("cs2_snd_mixlayers", "#CS2Port_Snd_MixLayers"),
    ("cs2_snd_deafen", "#CS2Port_Snd_Deafen"),
    ("cs2_snd_ui", "#CS2Port_Snd_Ui"),
    ("cs2_snd_radio", "#CS2Port_Snd_Radio"),
];

/// The sound event files read.
const FILES: &[&str] = &[
    "soundevents/game_sounds_weapons.vsndevts",
    "soundevents/game_sounds_footsteps.vsndevts",
    "soundevents/game_sounds_player.vsndevts",
    "soundevents/game_sounds_physics.vsndevts",
    "soundevents/game_sounds_world.vsndevts",
    "soundevents/game_sounds_ui.vsndevts",
    "soundevents/vo/announcer/game_sounds_cs2_classic.vsndevts",
];

/// The original's standing hull: its origin is this far above the feet, its eye
/// (`VEC_VIEW`) 17 above the origin. CS2's offsets are from the feet.
const HALF_HEIGHT: f32 = 36.0;
const EYE_HEIGHT: f32 = HALF_HEIGHT + 17.0;
/// A model's sound this near the view is the view model's.
const VIEW_MODEL_REACH: f32 = 100.0;
/// A step at least this loud is a jump or a landing (`PM_Jump`'s 1.0, `PM_CheckFalling`'s
/// 0.85 and 1.0; walking's are 0.7 at most).
const LOUD_STEP: f32 = 0.85;
/// A player falling this fast (units/s) as a loud step comes is landing.
const LANDING_SPEED: f32 = 150.0;
/// The entities that are players.
const PLAYERS: std::ops::RangeInclusive<i32> = 1..=32;
/// The flashbang's deafening (server `0x201a70`): within these distances of the eye the long,
/// medium or short ringing and the main graph's matching `control.deafen…`.
const DEAFEN: [(f32, &str, &str); 3] =
    [(100.0, "control.deafenLong", "Flashbang.Ring.Long"), (500.0, "control.deafenMedium", "Flashbang.Ring.Medium"), (1000.0, "control.deafenShort", "Flashbang.Ring.Short")];
/// A HE's (server `0x22d200`): blast damage (`DMG_BLAST`) of at least this much.
const DEAFEN_HE: (i32, &str, &str) = (30, "control.deafenHE", "Flashbang.Ring.Long");
const DMG_BLAST: i32 = 0x40;
/// The flash that blinded the local player (its white `ScreenFade`) and the flashbang that went
/// off (its sound) arrive within this of each other.
const FLASH_WINDOW: f64 = 0.25;
/// `cl_deathcam_audio_mix_phase1_fade_time` and `_amount`: the death fade layer's first
/// phase (client `0xd06b10`).
const DEATH_FADE: (f32, f32) = (2.0, 0.15);

/// How long the main menu's scene's event takes to stop (`UiToolkitAPI.StopSoundEvent(…, 0.1)`).
const AMBIENCE_FADE: f32 = 0.1;

/// A hit on another player is the local player's (CS2's `.AttackerFeedback`, which the server
/// sends the attacker alone: louder, unoccluded and heard far) when they shot within this of
/// it (the server's hit sound comes a round trip later) and it lies this near their aim's line.
const OWN_HIT_WINDOW: f64 = 0.5;
const OWN_HIT_REACH: f32 = 72.0;

/// What the plugin's other parts tell the sounds.
#[derive(Debug, Default)]
pub struct Link {
    /// CS2 sound events the view model's clips started since the last update.
    pub view_model: Vec<String>,
    /// The CS2 view model was drawn in the last frame (its clips play the gun's sounds).
    pub view_model_drawn: bool,
    /// Each player's team by entity index (1 T, 2 CT, else none), from the scoreboard.
    pub teams: Vec<i32>,
    /// The local player is dead (in a team, the scoreboard's dead flag).
    pub local_dead: bool,
    /// A white `ScreenFade` (a flashbang's blinding) came since the last update.
    pub flashed: bool,
    /// `Damage` messages since the last update: the damage and its bits.
    pub damage: Vec<(i32, i32)>,
    /// The interface's sound events since the last update (`mainmenu_press_home`: a name
    /// without a dot is CS2's `UIPanorama.` one).
    pub ui: Vec<String>,
    /// The sound event of the main menu's scene while it shows (`mainmenu.ts`'s
    /// `UIPanorama.BG_<map>`): started as it is named, stopped as it no longer is.
    pub ambience: Option<String>,
    /// The voices the Terrorists' and the CTs' agents may speak with, likeliest first.
    pub voices: [Vec<String>; 2],
    /// Who sent the last `SendAudio` (its radio sentence plays next).
    pub radio_from: Option<i32>,
}

pub type Shared = Rc<RefCell<Link>>;

/// The user messages the sounds hear: `ScreenFade` (white: a flashbang's blinding) and `Damage`
/// (`armor`, `damage` bytes, then the damage bits).
pub fn message(link: &Shared, name: &str, data: &[u8]) {
    match name {
        "ScreenFade" if data.len() >= 10 => {
            let [r, g, b, a] = [data[6], data[7], data[8], data[9]];
            if (r, g, b) == (255, 255, 255) && a > 0 {
                link.borrow_mut().flashed = true;
            }
        }
        "SendAudio" if !data.is_empty() => link.borrow_mut().radio_from = Some(i32::from(data[0])),
        "Damage" if data.len() >= 6 => {
            let bits = i32::from_le_bytes([data[2], data[3], data[4], data[5]]);
            link.borrow_mut().damage.push((i32::from(data[1]), bits));
        }
        _ => {}
    }
}

/// The switches as last read.
#[derive(Debug, Clone, Copy)]
struct Options([bool; CVARS.len()]);

impl Default for Options {
    fn default() -> Self {
        Self([true; CVARS.len()])
    }
}

impl Options {
    fn read(cvar: &dyn Fn(&str) -> f32) -> Self {
        let mut on = [true; CVARS.len()];
        for (o, (name, _)) in on.iter_mut().zip(CVARS) {
            *o = cvar(name) != 0.0;
        }
        Self(on)
    }

    fn allows(self, opt: Opt) -> bool {
        self.0[match opt {
            Opt::Shots => 0,
            Opt::Steps => 2,
            Opt::Knife => 3,
            Opt::Grenades => 4,
            Opt::Bomb => 5,
            Opt::Hits => 6,
            Opt::Impacts => 7,
            Opt::Ui => 12,
            Opt::Radio => 13,
        }]
    }

    fn weapon(self) -> bool {
        self.0[1]
    }

    fn hrtf(self) -> bool {
        self.0[8]
    }

    fn reverb(self) -> bool {
        self.0[9]
    }

    fn layers(self) -> bool {
        self.0[10]
    }

    fn deafen(self) -> bool {
        self.0[11]
    }

    fn ui(self) -> bool {
        self.0[12]
    }
}

/// The CS2 event a Panorama sound names (`CSGOPlaySoundEffect`, client `0xd50e60`): a name
/// without a dot is `UIPanorama.<name>`.
fn ui_event(name: &str) -> std::borrow::Cow<'_, str> {
    if name.contains('.') { name.into() } else { format!("UIPanorama.{name}").into() }
}

/// What the cues need besides CS2's sound data, read with it.
struct Extras {
    /// The original weapon's (`ak47`) shot and silenced shot events, from CS2's weapon data.
    shots: HashMap<&'static str, (String, String)>,
    /// The agents' voices.
    talker: talker::Talker,
}

/// What the loading thread hands over.
type Loaded = Result<(player::Loaded, Extras), String>;

/// Reads the data and loads Steam Audio for `rate`.
fn load(rate: u32) -> Loaded {
    let started = std::time::Instant::now();
    let vpk = cs2_assets::package().map_err(|e| e.to_string())?;
    let talker = talker::Talker::load(&vpk);
    let files: Vec<&str> = FILES.iter().copied().chain(talker.files.iter().map(String::as_str)).collect();
    let loaded = player::load(&vpk, rate, &files)?;
    let weapons = cs2_assets::read_resource(&vpk, "scripts/weapons.vdata").map_err(|e| e.to_string())?;
    let weapons = kv3::parse(weapons.data(b"DATA").ok_or("weapons.vdata without DATA")?).map_err(|e| e.to_string())?;
    let mut shots = HashMap::new();
    for weapon in cues::shot_weapons() {
        let Some(model) = cs2_items::stand_in_model(weapon) else { continue };
        let entry = weapons.members().iter().map(|(_, e)| e).find(|e| e.str("m_szWorldModel").is_some_and(|m| m.eq_ignore_ascii_case(model)));
        let sounds = entry.and_then(|e| e.get("m_aShootSounds"));
        let Some(single) = sounds.and_then(|s| s.str("WEAPON_SOUND_SINGLE")) else {
            log::warn!("CS2 sounds: no shot of {model}");
            continue;
        };
        let special = sounds.and_then(|s| s.str("WEAPON_SOUND_SPECIAL1")).unwrap_or(single);
        shots.insert(weapon, (single.to_owned(), special.to_owned()));
    }
    let (events, layers, rooms, hrtf) = loaded.counts();
    log::info!("CS2 sounds: {events} events, {layers} mix layers, {rooms} reverb presets, {} guns, HRTF {}, in {} ms", shots.len(), if hrtf { "on" } else { "off" }, started.elapsed().as_millis());
    Ok((loaded, Extras { shots, talker }))
}

/// A player's height and how fast it fell, from frame to frame.
#[derive(Debug, Clone, Copy)]
struct Fall {
    z: f32,
    time: f64,
    speed: f32,
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn length(a: [f32; 3]) -> f32 {
    a.iter().map(|c| c * c).sum::<f32>().sqrt()
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Where the engine's sound of `entity` at `origin` plays: a player's from its feet.
fn source(entity: i32, origin: [f32; 3]) -> Source {
    let feet = PLAYERS.contains(&entity);
    Source { entity, origin: if feet { sub(origin, [0.0, 0.0, HALF_HEIGHT]) } else { origin }, eye: false, feet }
}

/// The plugin's sounds on the main thread: the engine's cues in, CS2's events out to the
/// player.
struct Sounds {
    link: Shared,
    loading: Option<Receiver<Loaded>>,
    player: Player,
    extras: Option<Extras>,
    /// The main menu's scene's event playing ([`Link::ambience`]) and its voices' ids.
    ambience: Option<(String, std::ops::Range<u64>)>,
    options: Options,
    falls: HashMap<i32, Fall>,
    /// When the local player died (the death fade's first phase).
    died: Option<f64>,
    /// The last flashbang going off (where, when) and a blinding not yet matched to one.
    flashbang: Option<([f32; 3], f64)>,
    blinded: Option<f64>,
    /// When the player the view looks out of last shot.
    own_shot: f64,
}

/// The sounds and the stream they play on, for a device at `rate`; the data loads meanwhile.
pub fn start(rate: u32, link: Shared) -> PluginAudio {
    let (sounds, mixer) = Sounds::new(rate, link);
    PluginAudio { sounds: Box::new(sounds), stream: Box::new(Stream(mixer)) }
}

/// The mixer as the device's stream.
struct Stream(mix::Mixer);

impl gs_sound::device::Stream for Stream {
    fn fill(&mut self, out: &mut [[f32; 2]]) {
        self.0.fill(out);
    }
}

impl Sounds {
    /// The sounds and their mixer at `rate`; the data starts loading.
    fn new(rate: u32, link: Shared) -> (Self, mix::Mixer) {
        let (player, mixer) = Player::new(rate);
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new().name("cs2 sound data".to_owned()).spawn(move || {
            // The receiver may be gone (the game closed); nothing to tell then.
            let _ = tx.send(load(rate));
        });
        let loading = spawned.map_err(|e| log::warn!("CS2 sounds: {e}")).ok().map(|_| rx);
        let sounds = Sounds { link, loading, player, extras: None, ambience: None, options: Options::default(), falls: HashMap::new(), died: None, flashbang: None, blinded: None, own_shot: f64::NEG_INFINITY };
        (sounds, mixer)
    }

    /// Whether a hit heard at `at` (the victim's origin) is the local player's: they shot a
    /// moment ago and it lies ahead of them near their aim's line [INFERENCE: CS2's server
    /// names the attacker; the engine's hit sound names none].
    fn own_hit(&self, at: [f32; 3], view: &View) -> bool {
        let off = sub(at, view.origin);
        let along = dot(off, view.forward);
        let aim = view.forward.map(|c| c * along);
        view.time - self.own_shot <= OWN_HIT_WINDOW && along > 0.0 && length(sub(off, aim)) <= OWN_HIT_REACH
    }

    /// The data arrived: to the player, the guns' files loading.
    fn loaded(&mut self, loaded: player::Loaded, extras: Extras) {
        self.player.loaded(loaded);
        for (single, special) in extras.shots.values() {
            self.player.preload(single);
            self.player.preload(special);
        }
        self.extras = Some(extras);
    }

    /// The team prefix of the steps of `entity`'s player.
    fn team(&self, entity: i32) -> &'static str {
        let link = self.link.borrow();
        match usize::try_from(entity).ok().and_then(|e| link.teams.get(e)) {
            Some(1) => "T",
            _ => "CT",
        }
    }

    /// `entity` fell fast as of the last frame.
    fn falling(&self, entity: i32) -> bool {
        self.falls.get(&entity).is_some_and(|f| f.speed > LANDING_SPEED && self.player.view().time - f.time < 0.5)
    }

    /// An event at the listener's ear.
    fn at_ear(&mut self, name: &str) -> bool {
        let ear = Source::ear(self.player.view());
        self.player.start(name, ear, 1.0)
    }

    /// A step's CS2 events: the team's step on the surface, quieter for a quieter original
    /// step; a loud one a landing (the surface's) or a jump (a full step and the launch).
    fn step(&mut self, cue: &SoundCue, surface: &str, base: f32) -> bool {
        let at = source(cue.entity, cue.origin);
        let team = self.team(cue.entity);
        let step = format!("{team}_{surface}.StepLeft");
        if cue.volume < LOUD_STEP {
            return self.player.start(&step, at, (cue.volume / base).min(1.0));
        }
        if self.falling(cue.entity) {
            let land = if matches!(surface, "wade" | "Water") { "WaterVol" } else { surface };
            return self.player.start(&format!("Land_{land}.StepLeft"), at, 1.0);
        }
        let stepped = self.player.start(&step, at, 1.0);
        self.player.start("Default.WalkJump", at, 1.0) || stepped
    }

    /// Heights and fall speeds of the players this frame.
    fn track_falls(&mut self, frame: &SoundFrame) {
        let time = frame.time;
        let others = PLAYERS.filter(|&e| e != frame.view_entity).filter_map(|e| Some((e, frame.entity_origins.get(usize::try_from(e).ok()?).copied().flatten()?[2])));
        for (e, z) in others.chain([(frame.view_entity, frame.origin[2])]) {
            let fall = self.falls.entry(e).or_insert(Fall { z, time, speed: 0.0 });
            let dt = (time - fall.time) as f32;
            if dt > 0.0 {
                *fall = Fall { z, time, speed: ((fall.z - z) / dt).max(0.0) };
            }
        }
    }

    /// The engine's room: `room_type` (`waterroom_type` under water; none with `room_off`).
    fn room(frame: &SoundFrame) -> i32 {
        let cvar = |name: &str| (frame.cvar)(name) as i32;
        if cvar("room_off") != 0 {
            0
        } else if frame.underwater {
            cvar("waterroom_type")
        } else {
            cvar("room_type")
        }
    }

    /// The death fade layer: its first phase while the local player is dead.
    fn update_death_fade(&mut self, now: f64) {
        let dead = self.link.borrow().local_dead;
        self.died = if dead { Some(self.died.unwrap_or(now)) } else { None };
        let (time, amount) = DEATH_FADE;
        let x = self.died.map_or(0.0, |d| ((now - d) as f32 / time.max(0.001)).clamp(0.0, 1.0));
        self.player.set_layer("DeathFadeLayer", (amount * x).min(1.0));
    }

    /// A radio command: one of the lines the sender's agent speaks for `concept`, at the ear
    /// (the sender's team's agent; the local player's for no sender); whether one plays.
    fn radio(&mut self, concept: &str) -> bool {
        let (sender, voices) = {
            let mut link = self.link.borrow_mut();
            let sender = link.radio_from.take().filter(|&s| s > 0).unwrap_or(self.player.view().entity);
            let team = usize::try_from(sender).ok().and_then(|e| link.teams.get(e)).copied().unwrap_or(0);
            (sender, link.voices[usize::from(team != 1)].clone())
        };
        let Some(extras) = self.extras.as_ref() else { return false };
        let Some(events) = voices.iter().find(|v| extras.talker.has(v)).and_then(|v| extras.talker.events(v, concept)).map(<[String]>::to_vec) else {
            log::debug!("CS2 sounds: no voice says {concept} ({voices:?})");
            return false;
        };
        let pick = ((self.player.random() * events.len() as f32) as usize).min(events.len() - 1);
        log::debug!("CS2 sounds: {concept} from {sender}: {}", events[pick]);
        self.at_ear(&events[pick])
    }

    /// Deafens the listener: the main graph's `trigger` and the `ring` at the ear.
    fn deafen(&mut self, trigger: &'static str, ring: &str) {
        log::debug!("CS2 sounds: deafened ({trigger})");
        self.player.trigger(trigger);
        self.at_ear(ring);
    }

    /// A flashbang that blinded the local player deafens it by its distance from the eye; a HE's
    /// blast that hurt it enough, at once.
    fn update_deafening(&mut self, now: f64) {
        let (flashed, damage) = {
            let mut link = self.link.borrow_mut();
            (std::mem::take(&mut link.flashed), std::mem::take(&mut link.damage))
        };
        if flashed {
            self.blinded = Some(now);
        }
        if !self.options.deafen() {
            self.blinded = None;
            return;
        }
        if let (Some(blinded), Some((origin, went_off))) = (self.blinded, self.flashbang)
            && (blinded - went_off).abs() <= FLASH_WINDOW
        {
            self.blinded = None;
            self.flashbang = None;
            let distance = length(sub(origin, self.player.view().origin));
            if let Some(&(_, trigger, ring)) = DEAFEN.iter().find(|(d, _, _)| distance < *d) {
                self.deafen(trigger, ring);
            }
        }
        if self.blinded.is_some_and(|b| now - b > FLASH_WINDOW || now < b) {
            self.blinded = None;
        }
        let (least, trigger, ring) = DEAFEN_HE;
        if damage.iter().any(|&(d, bits)| bits & DMG_BLAST != 0 && d >= least) {
            self.deafen(trigger, ring);
        }
    }
}

impl PluginSounds for Sounds {
    fn cue(&mut self, cue: &SoundCue) -> bool {
        if !self.player.ready() || cue.flags & (gs_sound::flags::STOP | gs_sound::flags::CHANGE_VOL | gs_sound::flags::CHANGE_PITCH) != 0 {
            return false;
        }
        let opts = self.options;
        let drawn = self.link.borrow().view_model_drawn;
        let view = *self.player.view();
        let class = cues::classify(cue.sample, cue.from, cue.entity);
        if matches!(class, Some(Cue::Shot { .. })) && cue.entity == view.entity {
            self.own_shot = view.time;
        }
        // The view model's own sounds: its CS2 clips play theirs.
        if cue.from == SoundFrom::Model && opts.weapon() && drawn && length(sub(cue.origin, view.origin)) < VIEW_MODEL_REACH {
            log::debug!("CS2 sounds: {} left to the view model's clips", cue.sample);
            return true;
        }
        let at = source(cue.entity, cue.origin);
        if let Some(Cue::Event("Flashbang.Explode", _)) = class {
            self.flashbang = Some((cue.origin, view.time));
        }
        let taken = match class {
            Some(Cue::Shot { weapon, silenced }) if opts.allows(Opt::Shots) => {
                let Some((single, special)) = self.extras.as_ref().and_then(|d| d.shots.get(weapon)).cloned() else { return false };
                self.player.start(if silenced { &special } else { &single }, at, 1.0)
            }
            Some(Cue::Step { surface, base }) if opts.allows(Opt::Steps) => self.step(cue, surface, base),
            Some(Cue::Hit(prefix)) if opts.allows(Opt::Hits) => {
                let whose = if cue.entity == view.entity {
                    "Victim"
                } else if self.own_hit(cue.origin, &view) {
                    "AttackerFeedback"
                } else {
                    "Onlooker"
                };
                self.player.start(&format!("{prefix}.{whose}"), at, 1.0)
            }
            Some(Cue::KnifeDeploy) if opts.weapon() && drawn && cue.entity == view.entity => true,
            Some(Cue::KnifeDeploy) if opts.allows(Opt::Knife) => self.player.start("Weapon_Knife.Deploy", at, 1.0),
            Some(Cue::Event(name, opt)) if opts.allows(opt) => self.player.start(name, at, 1.0),
            Some(Cue::Silent(opt)) => opts.allows(opt),
            Some(Cue::Radio(concept)) if opts.allows(Opt::Radio) => self.radio(concept),
            _ => false,
        };
        log::trace!("CS2 sounds: {} ({:?} on {}, volume {:.2}) {}", cue.sample, cue.from, cue.entity, cue.volume, if taken { "taken" } else { "stays the original's" });
        taken
    }

    fn stop_all(&mut self) {
        self.player.stop_all();
        self.ambience = None;
    }

    fn update(&mut self, frame: &SoundFrame) {
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(Ok((loaded, extras))) => {
                    self.loading = None;
                    self.loaded(loaded, extras);
                }
                Ok(Err(e)) => {
                    log::warn!("CS2 sounds: {e} (the original's play)");
                    self.loading = None;
                }
                Err(TryRecvError::Disconnected) => self.loading = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        self.options = Options::read(frame.cvar);
        let view = View { origin: frame.origin, forward: frame.forward, right: frame.right, up: frame.up, feet: sub(frame.origin, [0.0, 0.0, EYE_HEIGHT]), entity: frame.view_entity, time: frame.time };
        let mix = Mix { master: (frame.cvar)("volume").clamp(0.0, 1.0), paused: frame.paused, hrtf: self.options.hrtf(), reverb: self.options.reverb(), layers: self.options.layers() };
        let is_player = |e: usize| i32::try_from(e).is_ok_and(|e| PLAYERS.contains(&e));
        self.player.listen(view, mix, frame.entity_origins.iter().enumerate().map(|(e, o)| if is_player(e) { o.map(|o| sub(o, [0.0, 0.0, HALF_HEIGHT])) } else { *o }));
        self.track_falls(frame);
        let ready = self.player.ready();
        let clip_sounds = std::mem::take(&mut self.link.borrow_mut().view_model);
        if self.options.weapon() && ready {
            for name in clip_sounds {
                self.at_ear(&name);
            }
        }
        // The interface's, at the ear.
        let ui_sounds = std::mem::take(&mut self.link.borrow_mut().ui);
        if self.options.ui() && ready {
            for name in ui_sounds {
                self.at_ear(&ui_event(&name));
            }
        }
        // The main menu's scene's: stopped over a tenth of a second as `mainmenu.ts` stops it.
        let wanted = self.link.borrow().ambience.clone().filter(|_| self.options.ui() && ready);
        if wanted.as_deref() != self.ambience.as_ref().map(|(name, _)| name.as_str()) {
            if let Some((_, ids)) = self.ambience.take() {
                self.player.stop_ids(&ids, AMBIENCE_FADE);
            }
            if let Some(name) = wanted {
                let first = self.player.next_id();
                self.at_ear(&name);
                self.ambience = Some((name, first..self.player.next_id()));
            }
        }
        if !ready {
            return;
        }
        self.player.set_room(Self::room(frame));
        self.update_death_fade(frame.time);
        self.update_deafening(frame.time);
        self.player.update(frame.trace);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options() {
        let off = |name: &str| if matches!(name, "cs2_snd_steps" | "cs2_snd_hrtf" | "cs2_snd_deafen") { 0.0 } else { 1.0 };
        let o = Options::read(&off);
        assert!(o.allows(Opt::Shots) && o.weapon() && o.allows(Opt::Impacts) && o.reverb() && o.layers());
        assert!(!o.allows(Opt::Steps) && !o.hrtf() && !o.deafen());
    }
}
