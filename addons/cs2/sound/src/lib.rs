//! CS2's sounds in place of the original's (not in the original; docs/deviations.md "CS2
//! sounds"): every sound the engine starts is matched to the CS2 sound event that stands in
//! for it ([`cues`]) — shots, steps on each surface, jumps and landings, the knife, grenades, the
//! bomb, hits, bullet impacts, pickups, scopes, doors, what breaks, hostages — and the CS2 view
//! model's clips start their own (reloads, draws, inspects). The events are played by `cs2-audio` ([`cs2_audio::player`]) as CS2 plays them;
//! what is here is the game's side of it: which event a cue is, whose hit it was and whether it
//! killed ([`hits`]), where the listener and the
//! players are (CS2 places a player's sounds from its feet), the reverb preset of the room the
//! engine's `room_type` names, the death fade, the deafening of a flashbang or a HE grenade
//! close by. Each group has its `cs2_snd_*` switch; a switched-off group, or a sound with no
//! CS2 stand-in, stays the original's. The CS2 interface's own sounds (its Panorama panels',
//! [`Link::ui`]) play at the ear; the music kit chosen ([`Link::music_kit`]) plays its cues as
//! the round goes ([`round`]) and in the main menu.

mod bomb;
mod cues;
mod deafen;
mod hits;
mod round;
mod talker;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use cs_plugin::{PluginAudio, PluginSounds, SoundCue, SoundFrame, SoundFrom};
use cs2_assets::kv3;
use cs2_audio::mix;
use cs2_audio::player::{self, Mix, Player, Source, View};

use bomb::Bomb;
use cues::{Cue, Door, Opt};
use deafen::Deafening;
use hits::{Ear, Hits};
use round::Round;
pub use round::{News, Seen};

/// The deafening's switch, the one of [`CVARS`] off by default. (It was `cs2_snd_deafen`, on by
/// default, and saved so in the configs.)
pub const DEAFENING: &str = "cs2_snd_deafening";

/// The switches (archived, hidden cvars, on by default but [`DEAFENING`]) and their labels'
/// tokens in settings (CS2's where it has the word, else the port's own, `cs2/assets/resource`).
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
    (DEAFENING, "#CS2Port_Snd_Deafen"),
    ("cs2_snd_ui", "#CS2Port_Snd_Ui"),
    ("cs2_snd_radio", "#CS2Port_Snd_Radio"),
    ("cs2_snd_world", "#CS2Port_Snd_World"),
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
    "soundevents/vo/game_sounds_hostage.vsndevts",
];

/// The original's standing hull: its origin is this far above the feet, its eye
/// (`VEC_VIEW`) 17 above the origin. CS2's offsets are from the feet.
const HALF_HEIGHT: f32 = 36.0;
const EYE_HEIGHT: f32 = HALF_HEIGHT + 17.0;
/// A step at least this loud is a jump or a landing (`PM_Jump`'s 1.0, `PM_CheckFalling`'s
/// 0.85 and 1.0; walking's are 0.7 at most).
const LOUD_STEP: f32 = 0.85;
/// A player falling this fast (units/s) as a loud step comes is landing.
const LANDING_SPEED: f32 = 150.0;
/// The entities that are players.
const PLAYERS: std::ops::RangeInclusive<i32> = 1..=32;
/// `cl_deathcam_audio_mix_phase1_fade_time` and `_amount`: the death fade layer's first
/// phase (client `0xd06b10`).
const DEATH_FADE: (f32, f32) = (2.0, 0.15);

/// A music kit's preview (its MVP anthem), before the kit's name.
const MUSIC_PREVIEW: &str = "Music.MVPPreview.";

/// How long the main menu's scene's event takes to stop (`UiToolkitAPI.StopSoundEvent(…, 0.1)`).
const AMBIENCE_FADE: f32 = 0.1;

/// A hit on another player is the local player's when they shot within this of it (the server's
/// hit sound comes a round trip later) and it lies this near the line of that shot, whatever they
/// aim at by now.
const OWN_HIT_WINDOW: f64 = 0.5;
const OWN_HIT_REACH: f32 = 72.0;
/// A sound under this volume is not for the ears: some servers send such ones (at 0.004 and
/// 0.008, hits and cries where nobody is) to mislead who reads the sounds' places.
const DECOY: f32 = 0.02;

/// The message of what the local player picked up comes with the sound of it, or this long before.
const PICKUP_WINDOW: Duration = Duration::from_secs(1);
/// Ammunition's sound is on the weapon it is for, which the player has on them: this near their
/// feet it is theirs.
const PICKUP_REACH: f32 = 96.0;
/// The original's weapons (`m_iId`) and ammunition that are grenades (HE, smoke, flash), and the
/// bomb.
const GRENADES: [u32; 3] = [4, 9, 25];
const GRENADE_AMMO: std::ops::RangeInclusive<u8> = 11..=13;
const BOMB: u32 = 6;
/// The rifles (`m_iId`) whose scopes the original zooms without a sound.
const QUIET_SCOPES: [(i32, &str); 2] = [(8, "aug"), (27, "sg552")];
/// Any scope's field of view is under this.
const ZOOMED: f32 = 80.0;
/// A door within this of where the level has it (units or degrees) is closed, within the second
/// only starting to open: its first sound comes with its first move.
const DOOR_CLOSED: f32 = 1.0;
const DOOR_OPENING: f32 = 24.0;
/// A door's moving sound ends over this as the door arrives.
const DOOR_FADE: f32 = 0.1;

/// The planted bomb's first sample is sent with an attenuation of 1.5; a map's `env_bombglow`
/// plays the same one at 1, a beep at a time.
const PLANTED_ATTENUATION: f32 = 1.25;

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
    /// A flashbang's `ScreenFade` came since the last update.
    pub flashed: bool,
    /// `Damage` messages since the last update: the damage and where what did it is.
    pub damage: Vec<(i32, [f32; 3])>,
    /// `DeathMsg` messages since the last update: who killed whom, and whether by a hit to the
    /// head.
    pub kills: Vec<(u8, u8, bool)>,
    /// Which way the local player's shots go (the view may show less of the recoil), while the
    /// view looks out of them.
    pub aim: Option<[f32; 3]>,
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
    /// When the local player got a grenade more (`AmmoPickup`), till its sound comes.
    pub grenades: Vec<Instant>,
    /// The weapon the local player holds (`m_iId`), all they had at the last frame (a bit for
    /// each) and the HUD's field of view.
    pub held: Option<i32>,
    pub carried: u32,
    pub fov: i32,
    /// The server's `mp_c4timer` (seconds), once it told its rules.
    pub c4_timer: Option<f32>,
    /// What the server told of the round, and what the HUD showed of it since the last update
    /// (nothing while it is not drawn, as under the pause menu).
    pub news: News,
    pub seen: Option<Seen>,
    /// The music kit chosen (`valve_cs2_01`), empty for none; the main menu shows; its music
    /// plays (the sounds tell).
    pub music_kit: String,
    pub main_menu: bool,
    pub menu_music: bool,
    /// The players' steps heard since a frame was last drawn, whichever sounds play them (at
    /// most [`MOST_STEPS`], while none is).
    pub steps: Vec<Step>,
    /// The sound events of what the plugin itself has in the world, since the last update.
    pub placed: Vec<Placed>,
}

/// A CS2 sound event in the world: which one, which of those making them makes it (its next ends
/// none of another's), where, and how loud.
#[derive(Debug, Clone)]
pub struct Placed {
    pub event: String,
    pub who: i32,
    pub origin: [f32; 3],
    pub volume: f32,
}

/// A step heard: the CS2 surface it is on as the sounds name it (`Dirt`; `Water` feet in it,
/// `wade` knees in it) and the player's origin.
#[derive(Debug, Clone, Copy)]
pub struct Step {
    pub surface: &'static str,
    pub origin: [f32; 3],
    /// The `realtime` of the frame before it.
    pub time: f64,
}

/// The steps kept for a frame that is not drawn.
const MOST_STEPS: usize = 64;

pub type Shared = Rc<RefCell<Link>>;

/// The user messages the sounds hear: `ScreenFade` (a flashbang's), `Damage` (`armor`, `damage`
/// bytes, the damage bits, three coordinates), `DeathMsg`, what was picked up and the round's
/// ([`News::message`]).
pub fn message(link: &Shared, name: &str, data: &[u8]) {
    link.borrow_mut().news.message(name, data, Instant::now());
    match name {
        "ScreenFade" if deafen::blinds(data) => link.borrow_mut().flashed = true,
        "AmmoPickup" if data.first().is_some_and(|ammo| GRENADE_AMMO.contains(ammo)) => {
            let grenades = &mut link.borrow_mut().grenades;
            grenades.retain(|at| at.elapsed() < PICKUP_WINDOW);
            grenades.push(Instant::now());
        }
        "SendAudio" if !data.is_empty() => link.borrow_mut().radio_from = Some(i32::from(data[0])),
        "Damage" if data.len() >= 12 => {
            let from = std::array::from_fn(|k| f32::from(i16::from_le_bytes([data[6 + 2 * k], data[7 + 2 * k]])) / 8.0);
            link.borrow_mut().damage.push((i32::from(data[1]), from));
        }
        "DeathMsg" if data.len() >= 3 => link.borrow_mut().kills.push((data[0], data[1], data[2] != 0)),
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
            Opt::Weapon => 1,
            Opt::Steps => 2,
            Opt::Knife => 3,
            Opt::Grenades => 4,
            Opt::Bomb => 5,
            Opt::Hits => 6,
            Opt::Impacts => 7,
            Opt::Ui => 12,
            Opt::Radio => 13,
            Opt::World => 14,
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
    /// A scoped one's events zooming in and out.
    zooms: HashMap<&'static str, (String, String)>,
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
    let (mut shots, mut zooms) = (HashMap::new(), HashMap::new());
    for weapon in cues::shot_weapons() {
        let Some(model) = cs2_items::stand_in_model(weapon) else { continue };
        let entry = weapons.members().iter().map(|(_, e)| e).find(|e| e.str("m_szWorldModel").is_some_and(|m| m.eq_ignore_ascii_case(model)));
        let sounds = entry.and_then(|e| e.get("m_aShootSounds"));
        let Some(single) = sounds.and_then(|s| s.str("WEAPON_SOUND_SINGLE")) else {
            log::warn!("CS2 sounds: no shot of {model}");
            continue;
        };
        if let Some((zoom_in, zoom_out)) = sounds.and_then(|s| Some((s.str("WEAPON_SOUND_ZOOM_IN")?, s.str("WEAPON_SOUND_ZOOM_OUT")?))) {
            zooms.insert(weapon, (zoom_in.to_owned(), zoom_out.to_owned()));
        }
        let special = sounds.and_then(|s| s.str("WEAPON_SOUND_SPECIAL1")).unwrap_or(single);
        shots.insert(weapon, (single.to_owned(), special.to_owned()));
    }
    let (events, layers, rooms, hrtf) = loaded.counts();
    log::info!("CS2 sounds: {events} events, {layers} mix layers, {rooms} reverb presets, {} guns, HRTF {}, in {} ms", shots.len(), if hrtf { "on" } else { "off" }, started.elapsed().as_millis());
    Ok((loaded, Extras { shots, zooms, talker }))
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

/// A shot of the player the view looks out of: when, from where and which way.
struct Shot {
    time: f64,
    from: [f32; 3],
    way: [f32; 3],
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
    deafening: Deafening,
    /// The last half second's shots of the player the view looks out of.
    own_shots: Vec<Shot>,
    /// The hits on players, and whether CS2 has them all (else the original's play).
    hits: Hits,
    cs2_hits: bool,
    /// The doors moving to CS2's sounds, by entity: what each is and its moving sound's voices.
    doors: HashMap<i32, (Door, std::ops::Range<u64>)>,
    /// The weapon held and the field of view at the last update.
    scope: (Option<i32>, i32),
    /// The round so far, and the planted bomb while the server beeps it.
    round: Round,
    bomb: Option<Bomb>,
    /// CS2 has the bomb's beep (else the original's samples beep).
    bomb_beeps: bool,
    /// The music kit chosen, as last told.
    music_kit: String,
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
        let sounds = Sounds { link, loading, player, extras: None, ambience: None, options: Options::default(), falls: HashMap::new(), died: None, deafening: Deafening::default(), own_shots: Vec::new(), hits: Hits::default(), cs2_hits: false, doors: HashMap::new(), scope: (None, 0), round: Round::default(), bomb: None, bomb_beeps: false, music_kit: String::new() };
        (sounds, mixer)
    }

    /// The player the view looks out of shoots: the local one where their recoil sends it.
    fn own_shot(&mut self, view: &View) {
        let way = self.link.borrow().aim.unwrap_or(view.forward);
        self.own_shots.retain(|shot| view.time - shot.time <= OWN_HIT_WINDOW);
        self.own_shots.push(Shot { time: view.time, from: view.origin, way });
    }

    /// Whether a hit heard at `at` (the victim's origin) is the local player's: it lies near the
    /// line of a shot of theirs a moment ago [INFERENCE: CS2's server names the attacker; the
    /// engine's hit sound names none].
    fn own_hit(&self, at: [f32; 3], now: f64) -> bool {
        self.own_shots.iter().filter(|shot| now - shot.time <= OWN_HIT_WINDOW).any(|shot| {
            let off = sub(at, shot.from);
            let along = dot(off, shot.way);
            along > 0.0 && length(sub(off, shot.way.map(|c| c * along))) <= OWN_HIT_REACH
        })
    }

    /// The data arrived: to the player, the files of the guns, the hits and the bomb loading.
    fn loaded(&mut self, loaded: player::Loaded, extras: Extras) {
        self.player.loaded(loaded);
        self.cs2_hits = hits::events().all(|event| self.player.has(&event));
        for event in hits::events() {
            self.player.preload(&event);
        }
        self.bomb_beeps = self.player.has(bomb::BEEP);
        for event in bomb::EVENTS {
            self.player.preload(event);
        }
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

    /// The local player got a grenade more a moment ago; each is told once.
    fn got_grenade(&mut self) -> bool {
        let grenades = &mut self.link.borrow_mut().grenades;
        grenades.retain(|at| at.elapsed() < PICKUP_WINDOW);
        !grenades.is_empty() && {
            grenades.remove(0);
            true
        }
    }

    /// A weapon picked up, as CS2's server plays it (`0x180b15da0`): a grenade, the bomb, or any
    /// other weapon (its data's pistols', rifles' … own sounds it plays for none). The local
    /// player's is what they have now and had not at the last frame, `carries` as of the sound.
    fn pickup(&mut self, at: Source, carries: Option<u32>) -> bool {
        let weapon = {
            let mut link = self.link.borrow_mut();
            let new = carries.unwrap_or(0) & !link.carried;
            link.carried |= new & new.wrapping_neg();
            (new != 0).then(|| new.trailing_zeros())
        };
        let event = match weapon {
            Some(id) if GRENADES.contains(&id) => {
                // (The first of its kind: its ammunition had no sound of its own.)
                self.got_grenade();
                "Player.PickupGrenadeAudible"
            }
            Some(BOMB) => "Player.PickupC4",
            _ => "Player.PickupWeaponAudible",
        };
        self.player.start_in_reach(event, at, 1.0)
    }

    /// Ammunition sounding at `origin`: a grenade more of the local player's; a gun's rounds and
    /// others' stay the original's.
    fn ammo(&mut self, origin: [f32; 3]) -> bool {
        let view = *self.player.view();
        let at = Source { entity: view.entity, origin: view.feet, eye: false, feet: true };
        length(sub(origin, view.feet)) <= PICKUP_REACH && self.got_grenade() && self.player.start("Player.PickupGrenadeAudible", at, 1.0)
    }

    /// The scope of `weapon` (`awp`) going in or out.
    fn zoom(&mut self, weapon: &str, zoomed: bool, at: Source) -> bool {
        let Some((zoom_in, zoom_out)) = self.extras.as_ref().and_then(|e| e.zooms.get(weapon)).cloned() else { return false };
        self.player.start_in_reach(if zoomed { &zoom_in } else { &zoom_out }, at, 1.0)
    }

    /// The original's zoom sound on a player: by the rifle in their hands; the local player's by
    /// where their field of view went, another's (which nothing tells) as going in.
    fn scope_sound(&mut self, cue: &SoundCue, at: Source) -> bool {
        let Some(weapon) = cue.on.weapon.and_then(|w| w.strip_prefix("models/p_")).and_then(|w| w.strip_suffix(".mdl")) else { return false };
        self.zoom(weapon, cue.on.fov.is_none_or(|fov| fov > 0.0 && fov < ZOOMED), at)
    }

    /// The local player's scopes the original zooms in silence, as their field of view changes
    /// with the rifle in hand.
    fn update_scope(&mut self) {
        let (held, fov, dead) = {
            let link = self.link.borrow();
            (link.held, link.fov, link.local_dead)
        };
        let (was_held, was_fov) = std::mem::replace(&mut self.scope, (held, fov));
        let weapon = QUIET_SCOPES.iter().find(|(id, _)| held == Some(*id)).filter(|_| held == was_held && !dead && was_fov != 0);
        let zoomed = |fov: i32| (fov as f32) < ZOOMED;
        if let Some(&(_, weapon)) = weapon
            && zoomed(fov) != zoomed(was_fov)
            && self.options.allows(Opt::Weapon)
        {
            let view = self.player.view();
            let at = Source { entity: view.entity, origin: view.feet, eye: false, feet: true };
            self.zoom(weapon, zoomed(fov), at);
        }
    }

    /// A door starting to move, by what its texture says it is made of, else its sample.
    fn door(&mut self, cue: &SoundCue, at: Source, sounds_like: Door) -> bool {
        let door = Door::of(cue.on.material).unwrap_or(sounds_like);
        let first = self.player.next_id();
        let mut played = false;
        for event in door.start(cue.on.moved < DOOR_OPENING) {
            played |= self.player.start_in_reach(event, at, 1.0);
        }
        if played {
            self.doors.insert(cue.entity, (door, first..self.player.next_id()));
        } else {
            self.doors.remove(&cue.entity);
        }
        played
    }

    /// A door arriving, as what it started as; one that started with the original's sound arrives
    /// with it too.
    fn door_stop(&mut self, cue: &SoundCue, at: Source) -> bool {
        let Some((door, ids)) = self.doors.remove(&cue.entity) else { return false };
        self.player.stop_ids(&ids, DOOR_FADE);
        self.player.start_in_reach(door.arrive(cue.on.moved < DOOR_CLOSED), at, 1.0)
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
        let time = frame.realtime;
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

    /// The round `dt` seconds on, and the music's cue it comes to.
    fn update_round(&mut self, dt: f32) {
        let (news, seen, timer) = {
            let mut link = self.link.borrow_mut();
            (link.news.take(), link.seen.take(), link.c4_timer)
        };
        if let Some(cue) = self.round.update(dt, news, seen, timer) {
            self.player.music(cue);
        }
    }

    /// The music kit as chosen, and the frame's music; the volumes are CS2's variables.
    fn update_music(&mut self, cvar: &dyn Fn(&str) -> f32) {
        let mut link = self.link.borrow_mut();
        if link.music_kit != self.music_kit {
            self.music_kit.clone_from(&link.music_kit);
            self.player.set_music_kit(Some(self.music_kit.as_str()).filter(|k| !k.is_empty()));
        }
        link.menu_music = self.player.update_music(link.main_menu, cvar);
    }

    /// The planted bomb beeps by CS2's clock, `dt` seconds on, for as long as the server's beeps
    /// come.
    fn update_bomb(&mut self, dt: f32) {
        let timer = self.link.borrow().c4_timer;
        if self.round.began || !self.options.allows(Opt::Bomb) || self.bomb.as_ref().is_some_and(Bomb::gone) {
            self.bomb = None;
        }
        let Some(bomb) = self.bomb.as_mut() else { return };
        let at = bomb.at;
        let Some(beep) = bomb.tick(dt, timer) else { return };
        for event in beep.events {
            self.player.start_nearer(event, at, 1.0, beep.nearer);
        }
    }

    /// The frame's hits and deaths, with the news of the kills of the player the view looks out of.
    fn update_hits(&mut self, frame: &SoundFrame) {
        let view = *self.player.view();
        for (killer, victim, head) in std::mem::take(&mut self.link.borrow_mut().kills) {
            if i32::from(killer) == view.entity && victim != killer && self.options.allows(Opt::Hits) {
                let place = frame.entity_origins.get(usize::from(victim)).copied().flatten();
                let at = place.map_or_else(|| Source::ear(&view), |place| source(i32::from(victim), place));
                self.hits.killed(at, head, view.time);
            }
        }
        for (event, at) in self.hits.take(view.time) {
            self.player.start(&event, at, 1.0);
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

    /// A flashbang that blinded the local player deafens it, and so does a blast that hurt it
    /// enough ([`deafen`]).
    fn update_deafening(&mut self, now: f64) {
        let (flashed, damage) = {
            let mut link = self.link.borrow_mut();
            (std::mem::take(&mut link.flashed), std::mem::take(&mut link.damage))
        };
        let deafened = self.deafening.update(flashed, &damage, self.player.view().origin, now);
        if let Some((trigger, ring)) = deafened.filter(|_| self.options.deafen()) {
            self.deafen(trigger, ring);
        }
    }
}

impl PluginSounds for Sounds {
    fn cue(&mut self, cue: &SoundCue) -> bool {
        if cue.flags & (gs_sound::flags::STOP | gs_sound::flags::CHANGE_VOL | gs_sound::flags::CHANGE_PITCH) != 0 {
            // A door arriving ends its moving sound.
            if cue.flags & gs_sound::flags::STOP != 0
                && let Some((_, ids)) = self.doors.get(&cue.entity)
                && matches!(cues::classify(cue.sample, cue.from, cue.entity), Some(Cue::Door(_)))
            {
                self.player.stop_ids(ids, DOOR_FADE);
            }
            return false;
        }
        if cue.volume < DECOY {
            return false;
        }
        let class = cues::classify(cue.sample, cue.from, cue.entity);
        if let Some(Cue::Step { surface, .. }) = class {
            let steps = &mut self.link.borrow_mut().steps;
            if steps.len() < MOST_STEPS {
                steps.push(Step { surface, origin: cue.origin, time: self.player.view().time });
            }
        }
        if !self.player.ready() {
            return false;
        }
        let opts = self.options;
        let drawn = self.link.borrow().view_model_drawn;
        let view = *self.player.view();
        if matches!(class, Some(Cue::Shot { .. })) && cue.entity == view.entity {
            self.own_shot(&view);
        }
        // The view model's own sounds (its studio events, wherever its attachment lies): its CS2
        // clips play theirs.
        if cue.from == SoundFrom::ViewModel && opts.weapon() && drawn {
            log::debug!("CS2 sounds: {} left to the view model's clips", cue.sample);
            return true;
        }
        let at = source(cue.entity, cue.origin);
        match class {
            Some(Cue::Event("Flashbang.Explode", _)) => self.deafening.flashbang(cue.origin, view.time),
            Some(Cue::Event("BaseGrenade.Explode" | "c4.explode", _)) => self.deafening.blast(cue.origin, view.time),
            _ => {}
        }
        if let Some(Cue::Event("c4.disarmfinish" | "c4.explode", _)) = class {
            self.bomb = None;
        }
        let taken = match class {
            Some(Cue::Shot { weapon, silenced }) if opts.allows(Opt::Shots) => {
                let Some((single, special)) = self.extras.as_ref().and_then(|d| d.shots.get(weapon)).cloned() else { return false };
                self.player.start(if silenced { &special } else { &single }, at, 1.0)
            }
            Some(Cue::Step { surface, base }) if opts.allows(Opt::Steps) => self.step(cue, surface, base),
            Some(Cue::Hit(part)) if opts.allows(Opt::Hits) && self.cs2_hits => {
                let ear = if cue.entity == view.entity {
                    Ear::Victim
                } else if self.own_hit(cue.origin, view.time) {
                    Ear::Attacker
                } else {
                    Ear::Onlooker
                };
                self.hits.hit(part, at, ear);
                true
            }
            Some(Cue::Event(hits::CRY, opt)) if opts.allows(opt) => !self.hits.cry(cue.entity, view.time) || self.player.start(hits::CRY, at, 1.0),
            Some(Cue::KnifeDeploy) if opts.weapon() && drawn && cue.entity == view.entity => true,
            Some(Cue::KnifeDeploy) if opts.allows(Opt::Knife) => self.player.start("Weapon_Knife.Deploy", at, 1.0),
            // Pickups' and the level's: as loud as the server has them (sparks a tenth to a third),
            // and the original's where CS2's are not heard as far.
            Some(Cue::Event(name, opt @ (Opt::Weapon | Opt::World))) if opts.allows(opt) => self.player.start_in_reach(name, at, cue.volume),
            Some(Cue::Beep(_)) if !self.bomb_beeps => false,
            Some(Cue::Beep(0)) if opts.allows(Opt::Bomb) && cue.attenuation < PLANTED_ATTENUATION => self.player.start(bomb::BEEP, at, 1.0),
            Some(Cue::Beep(stage)) if opts.allows(Opt::Bomb) => {
                Bomb::hear(&mut self.bomb, stage, Source { feet: true, ..at }, self.round.planted);
                true
            }
            Some(Cue::Event(name, opt)) if opts.allows(opt) => self.player.start(name, at, 1.0),
            Some(Cue::Silent(opt)) => opts.allows(opt),
            Some(Cue::Radio(concept)) if opts.allows(Opt::Radio) => self.radio(concept),
            Some(Cue::Pickup) if opts.weapon() => self.pickup(at, cue.on.carries),
            Some(Cue::Ammo) if opts.weapon() => self.ammo(cue.origin),
            Some(Cue::Zoom) if opts.weapon() => self.scope_sound(cue, at),
            Some(Cue::Door(sounds_like)) if opts.allows(Opt::World) => self.door(cue, at, sounds_like),
            Some(Cue::DoorStop) if opts.allows(Opt::World) => self.door_stop(cue, at),
            _ => false,
        };
        log::trace!("CS2 sounds: {} ({:?} on {}, volume {:.2}) {}", cue.sample, cue.from, cue.entity, cue.volume, if taken { "taken" } else { "stays the original's" });
        taken
    }

    fn stop_all(&mut self) {
        self.player.stop_all();
        self.ambience = None;
        self.doors.clear();
        self.bomb = None;
        self.hits = Hits::default();
    }

    fn level_over(&mut self) {
        self.round = Round::default();
        let mut link = self.link.borrow_mut();
        // (Only a level's HUD tells whether the player lives.)
        (link.news, link.seen, link.local_dead) = (News::default(), None, false);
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
        let view = View { origin: frame.origin, forward: frame.forward, right: frame.right, up: frame.up, feet: sub(frame.origin, [0.0, 0.0, EYE_HEIGHT]), entity: frame.view_entity, time: frame.realtime };
        let mix = Mix { master: (frame.cvar)("volume").clamp(0.0, 1.0), paused: frame.paused, hrtf: self.options.hrtf(), reverb: self.options.reverb(), layers: self.options.layers() };
        let passed = if frame.paused { 0.0 } else { (frame.realtime - self.player.view().time).max(0.0) as f32 };
        let is_player = |e: usize| i32::try_from(e).is_ok_and(|e| PLAYERS.contains(&e));
        self.player.listen(view, mix, frame.entity_origins.iter().enumerate().map(|(e, o)| if is_player(e) { o.map(|o| sub(o, [0.0, 0.0, HALF_HEIGHT])) } else { *o }));
        self.track_falls(frame);
        let ready = self.player.ready();
        let placed = std::mem::take(&mut self.link.borrow_mut().placed);
        if ready {
            for s in placed {
                // (Under the entities' numbers.)
                self.player.start_in_reach(&s.event, Source { entity: -1 - s.who, origin: s.origin, eye: false, feet: false }, s.volume);
            }
        }
        let clip_sounds = std::mem::take(&mut self.link.borrow_mut().view_model);
        if self.options.weapon() && ready {
            for name in clip_sounds {
                self.at_ear(&name);
            }
        }
        // The interface's, at the ear.
        let mut ui_sounds = std::mem::take(&mut self.link.borrow_mut().ui);
        // A music kit picked in the settings previews, whatever the interface's switch.
        ui_sounds.retain(|name| {
            let kit = name.strip_prefix(MUSIC_PREVIEW);
            if let Some(kit) = kit {
                self.player.preview_music_kit(kit);
            }
            kit.is_none()
        });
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
        self.update_death_fade(frame.realtime);
        self.update_deafening(frame.realtime);
        self.update_hits(frame);
        self.update_scope();
        self.update_round(passed);
        self.update_bomb(passed);
        self.update_music(frame.cvar);
        self.player.update(frame.trace);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options() {
        let off = |name: &str| if matches!(name, "cs2_snd_steps" | "cs2_snd_hrtf" | DEAFENING) { 0.0 } else { 1.0 };
        let o = Options::read(&off);
        assert!(o.allows(Opt::Shots) && o.weapon() && o.allows(Opt::Impacts) && o.reverb() && o.layers());
        assert!(!o.allows(Opt::Steps) && !o.hrtf() && !o.deafen());
    }
}
