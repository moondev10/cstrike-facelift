//! CS2's music kits played: a cue's event (`Music.StartRound.<kit>`) as the `csgo_music` stack
//! reads it (`soundstacks/soundstacks_csgo_music.vsndstck`), one piece at a time, each fading
//! out as the next starts — on the next beat of the piece playing where the kit marks its beats
//! (`syncpoints`). A chosen kit's events and files are read and decoded on a thread of their
//! own, ahead of the cues; without one there is neither the thread nor anything read.
//!
//! [INFERENCE: how the stack's track queue starts a piece on a beat and what a restart's
//! `preroll` is lie in `soundsystem.dll`; taken from the kits' own numbers — the beats and the
//! end point stand a whole number of bars from the start point.]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use cs2_assets::kv3::Value;
use cs2_assets::sound::{Pcm, SoundEvents, decode_vsnd};

use crate::bank::Slot;
use crate::mix::{CUT_FADE, MUSIC, Params, SENDS, Voices};
use crate::mixgroups::{Mixer, Resolved};

/// The main menu's cue, a kit's preview's (its MVP anthem) and the ones of a round.
const MENU: &str = "Background";
const PREVIEW: &str = "MVPPreview";
const ROUND: [&str; 8] = ["StartRound", "StartAction", "BombPlanted", "BombTenSecCount", "TenSecCount", "WonRound", "LostRound", "DeathCam"];
/// The volume over every cue's own (`output_snd_musicvolume_convar`).
const MASTER: &str = "snd_musicvolume";
/// The menu's music waits this long at the first menu, and fades over this as it is left
/// (client `0x180d52d30`).
const MENU_WAIT: f64 = 2.5;
const MENU_FADE: f32 = 3.0;
/// How often the cues' volumes are looked at for files to load ahead.
const LOOK: f64 = 1.0;

/// One of a piece's recordings.
#[derive(Debug, Clone, Default, PartialEq)]
struct Take {
    path: String,
    /// Where its music starts and ends in the file (`startpoint_…`, `endpoint_…`; 0 the file's
    /// end), and where a repeat starts it (`restart_startpoint_…`), in seconds.
    start: f64,
    end: f64,
    restart: f64,
    /// Its beats, for what comes next to start on.
    beats: Vec<f64>,
}

/// A cue's event.
#[derive(Debug, Clone, Default, PartialEq)]
struct Piece {
    takes: Vec<Take>,
    volume: f32,
    mixgroup: String,
    /// The volume variable (`snd_roundstart_volume`).
    cvar: String,
    /// The volume's way over the seconds since its start: from, till, at and before the first, at
    /// and after the second (`volume_fade_initial_…`).
    settle: [f32; 4],
    /// Seconds it fades out over.
    fade: f32,
    /// It stops by itself after this long.
    stop_at: Option<f64>,
    looped: bool,
    /// It waits for a beat of what plays; it has beats itself; it takes the take of the same
    /// number as the last with beats.
    on_beat: bool,
    has_beats: bool,
    follows: bool,
    /// Left out altogether with its volume at 0 (what plays goes on).
    skip_muted: bool,
}

fn truth(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::String(s)) => s == "true" || s == "1",
        Some(other) => other.as_bool().or_else(|| other.as_f64().map(|f| f != 0.0)).unwrap_or(false),
        None => false,
    }
}

impl Piece {
    /// The event's fields over the stack's defaults; `None` for another stack's or one without
    /// files.
    fn parse(v: &Value) -> Option<Piece> {
        if v.str("type") != Some("csgo_music") {
            return None;
        }
        let paths: Vec<&str> = match v.get("vsnd_files")? {
            Value::String(s) => vec![s],
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            _ => return None,
        };
        let num = |key: &str, default: f64| v.float(key).unwrap_or(default);
        let has_beats = truth(v, "update_track_syncpoint_index");
        let takes: Vec<Take> = paths
            .iter()
            .zip(1..)
            .map(|(path, n)| Take {
                path: (*path).to_owned(),
                start: num(&format!("startpoint_{n:02}"), 0.0),
                end: num(&format!("endpoint_{n:02}"), 0.0),
                restart: num(&format!("restart_startpoint_{n:02}"), 0.0),
                beats: if has_beats { v.floats(&format!("syncpoints_{n:02}")).into_iter().map(f64::from).collect() } else { Vec::new() },
            })
            .collect();
        (!takes.is_empty()).then(|| Piece {
            takes,
            volume: num("volume", 1.0) as f32,
            mixgroup: v.str("mixgroup").unwrap_or("Music").to_owned(),
            cvar: v.str("volume_convar").unwrap_or(MASTER).to_owned(),
            settle: [("min", 0.0), ("max", 0.0), ("map_min", 1.0), ("map_max", 1.0)].map(|(k, d)| num(&format!("volume_fade_initial_input_{k}"), d) as f32),
            fade: num("volume_fade_out_input_max", 1.0) as f32,
            stop_at: Some(num("stop_at_time", -1.0)).filter(|&s| s >= 0.0),
            looped: truth(v, "loop_track"),
            on_beat: truth(v, "should_queue_track"),
            has_beats,
            follows: truth(v, "sync_action_to_startround"),
            skip_muted: truth(v, "skip_if_muted"),
        })
    }

    /// The volume's share `elapsed` seconds after the start.
    fn settled(&self, elapsed: f32) -> f32 {
        let [from, till, first, last] = self.settle;
        if till <= from { first } else { first + (last - first) * ((elapsed - from) / (till - from)).clamp(0.0, 1.0) }
    }
}

/// When the next pass of `take`, a file of `duration` seconds, comes in: as far before the end
/// point as its own music starts after its beginning.
fn pass(take: &Take, duration: f64) -> f64 {
    (if take.end > 0.0 { take.end } else { duration }) - take.start
}

/// `pcm`'s length in seconds.
fn duration(pcm: &Pcm) -> f64 {
    pcm.frames() as f64 / f64::from(pcm.rate.max(1))
}

/// `pcm` made to repeat as the stack repeats `take`: the next pass comes in over the last one's
/// tail, which is mixed in here, and plays on from there.
fn looped(pcm: &mut Pcm, take: &Take) {
    let (frames, channels) = (pcm.frames(), usize::from(pcm.channels.max(1)));
    let rate = f64::from(pcm.rate);
    let at = (pass(take, duration(pcm)) * rate).round().max(0.0) as usize;
    let restart = (take.restart * rate).round().max(0.0) as usize;
    if at <= restart || at >= frames {
        pcm.loop_start = (restart < frames).then_some(restart);
        return;
    }
    // The tail reaches no further than the pass under it still is alone.
    let tail = (frames - at).min(at - restart);
    pcm.samples.truncate((at + tail) * channels);
    for i in 0..tail * channels {
        let over = pcm.samples[restart * channels + i];
        let s = &mut pcm.samples[at * channels + i];
        *s = s.saturating_add(over);
    }
    pcm.loop_start = Some(restart + tail);
}

/// When a piece whose music starts `lead` seconds into its file may start, so that it does on a
/// beat of the one that started at `started`, whose beats come round every `period`: the first
/// from `now` on; `None` without beats.
fn next_beat(beats: &[f64], period: f64, started: f64, lead: f64, now: f64) -> Option<f64> {
    let passes = if period > 0.0 { ((now - started) / period).floor().max(0.0) } else { 0.0 };
    (0..3).flat_map(|k| beats.iter().map(move |b| started + (passes + f64::from(k)) * period + b - lead)).filter(|&t| t >= now).min_by(f64::total_cmp)
}

/// A kit's events by cue.
type Kit = HashMap<String, Arc<Piece>>;

enum Job {
    /// Read kit `name`'s events.
    Kit(String),
    /// Decode a take's file, repeating when it does, into the slot.
    File(Take, bool, Arc<Slot>),
}

/// The loading thread's queue and the kits it read.
struct Loader {
    jobs: Sender<Job>,
    kits: Receiver<(String, Kit)>,
}

impl Loader {
    fn start() -> Option<Loader> {
        let (jobs, queue) = channel();
        let (read, kits) = channel();
        std::thread::Builder::new()
            .name("cs2 music".to_owned())
            .spawn(move || run(&queue, &read))
            .map_err(|e| log::warn!("CS2 music: no loading thread: {e}"))
            .ok()?;
        Some(Loader { jobs, kits })
    }
}

fn run(queue: &Receiver<Job>, read: &Sender<(String, Kit)>) {
    let vpk = match cs2_assets::package() {
        Ok(vpk) => vpk,
        Err(e) => return log::warn!("CS2 music: {e}"),
    };
    for job in queue {
        match job {
            Job::Kit(name) => {
                let file = format!("soundevents/music/{name}/game_sounds_music.vsndevts");
                let events = SoundEvents::load(&vpk, &[&file]);
                let kit: Kit = ROUND.iter().chain([&MENU, &PREVIEW]).filter_map(|cue| Some(((*cue).to_owned(), Arc::new(Piece::parse(&events.get(&format!("Music.{cue}.{name}"))?)?)))).collect();
                log::info!("CS2 music: kit {name}, {} cues", kit.len());
                if read.send((name, kit)).is_err() {
                    return;
                }
            }
            // One no longer wanted (another kit was picked) is left out.
            Job::File(_, _, slot) if Arc::strong_count(&slot) == 1 => {}
            Job::File(take, repeats, slot) => {
                let compiled = format!("{}_c", take.path.to_ascii_lowercase());
                let pcm = cs2_assets::read_resource(&vpk, &compiled).and_then(|res| decode_vsnd(&res)).map(|mut pcm| {
                    pcm.loop_start = None;
                    if repeats {
                        looped(&mut pcm, &take);
                    }
                    pcm
                });
                slot.set(pcm.map_err(|e| log::warn!("CS2 music {compiled}: {e}")).ok());
            }
        }
    }
}

/// A piece playing, waiting for its beat or its file, or fading out.
struct Playing {
    id: u64,
    cue: &'static str,
    piece: Arc<Piece>,
    take: usize,
    slot: Arc<Slot>,
    /// When it starts; whether its voice has.
    start: f64,
    begun: bool,
    /// When it stops and over how long; whether its voice was told.
    stop: Option<(f64, f32)>,
    stopped: bool,
}

/// What was asked for since the last frame.
enum Ask {
    Cue(&'static str),
    Stop,
}

/// The music of the kit chosen.
#[derive(Default)]
pub(crate) struct Music {
    loader: Option<Loader>,
    /// The kit chosen and its events, once read.
    name: Option<String>,
    kit: Option<Kit>,
    /// The takes' files loaded or loading, by cue and take.
    slots: HashMap<(&'static str, usize), Arc<Slot>>,
    asked: Vec<Ask>,
    /// A preview asked for before its kit was read.
    preview: bool,
    /// The main menu shows, and when its music may start.
    menu: bool,
    menu_from: Option<f64>,
    playing: Vec<Playing>,
    /// The take each cue played last, and the last one with beats.
    last: HashMap<&'static str, usize>,
    beat_take: usize,
    looked: Option<f64>,
    next_id: u64,
    /// The frame's voices' parameters and the ones to stop.
    pub(crate) params: Vec<(u64, Params)>,
    pub(crate) stops: Vec<(u64, f32)>,
}

impl Music {
    /// The kit chosen (`valve_cs2_01`), or none: what plays of another fades out.
    pub(crate) fn set_kit(&mut self, name: Option<&str>) {
        if self.name.as_deref() == name {
            return;
        }
        self.name = name.map(str::to_owned);
        self.kit = None;
        self.slots.clear();
        self.asked = vec![Ask::Stop];
        (self.preview, self.looked) = (false, None);
        let Some(name) = name else {
            // The thread ends with its queue.
            self.loader = None;
            return;
        };
        if self.loader.is_none() {
            self.loader = Loader::start();
        }
        if let Some(loader) = &self.loader {
            // (A thread that ended has said why.)
            let _ = loader.jobs.send(Job::Kit(name.to_owned()));
        }
    }

    /// Kit `name` chosen, its preview played.
    pub(crate) fn preview(&mut self, name: &str) {
        self.set_kit(Some(name));
        self.preview = true;
    }

    pub(crate) fn cue(&mut self, cue: &'static str) {
        if self.name.is_some() {
            self.asked.push(Ask::Cue(cue));
        }
    }

    pub(crate) fn set_menu(&mut self, on: bool) {
        self.menu = on;
    }

    /// Everything stops: the voices by the mixer, which fades them ([`Voices::stop_all`]), what
    /// waits here.
    pub(crate) fn stop_all(&mut self, now: f64) {
        self.asked.clear();
        self.playing.retain(|p| p.begun);
        for p in &mut self.playing {
            p.stop.get_or_insert((now, p.piece.fade));
            p.stopped = true;
        }
    }

    /// The main menu's music plays.
    pub(crate) fn menu_plays(&self) -> bool {
        self.playing.iter().any(|p| p.cue == MENU && p.begun && p.stop.is_none())
    }

    /// The voices that ended.
    pub(crate) fn finished(&mut self, ids: &[u64]) {
        if !self.playing.is_empty() {
            self.playing.retain(|p| !p.begun || !ids.contains(&p.id));
        }
    }

    /// The slot of `cue`'s take `take`, its file queued on the first ask.
    fn slot(&mut self, cue: &'static str, take: usize, piece: &Piece) -> Arc<Slot> {
        if let Some(slot) = self.slots.get(&(cue, take)) {
            return Arc::clone(slot);
        }
        let slot = Arc::new(Slot::default());
        if let Some(loader) = &self.loader {
            let _ = loader.jobs.send(Job::File(piece.takes[take].clone(), piece.looped, Arc::clone(&slot)));
        }
        self.slots.insert((cue, take), Arc::clone(&slot));
        slot
    }

    /// What plays stops at `at`, over `fade` or its own fade.
    fn stop(&mut self, at: f64, fade: Option<f32>) {
        for p in &mut self.playing {
            if p.stop.is_none_or(|(t, _)| t > at) {
                p.stop = Some((at, fade.unwrap_or(p.piece.fade)));
            }
        }
    }

    /// Starts `cue`: `random` (0–1) picks its take.
    fn start(&mut self, cue: &'static str, now: f64, random: f32, cvar: &dyn Fn(&str) -> f32) {
        let Some(piece) = self.kit.as_ref().and_then(|k| k.get(cue)).cloned() else { return };
        let muted = cvar(MASTER) * cvar(&piece.cvar) <= 0.0;
        if muted && piece.skip_muted {
            return;
        }
        let n = piece.takes.len();
        let take = match self.last.get(cue) {
            _ if piece.follows => self.beat_take.min(n - 1),
            Some(&last) if n > 1 && last < n => (last + 1 + ((random * (n - 1) as f32) as usize).min(n - 2)) % n,
            _ => ((random * n as f32) as usize).min(n - 1),
        };
        self.last.insert(cue, take);
        if piece.has_beats {
            self.beat_take = take;
        }
        let lead = piece.takes[take].start;
        let beats = self.playing.iter().rev().find(|p| piece.on_beat && p.begun && p.stop.is_none() && p.piece.has_beats).and_then(|p| {
            let take = &p.piece.takes[p.take];
            // The file as it repeats is as long as it was.
            next_beat(&take.beats, pass(take, duration(p.slot.get()??)) - take.restart, p.start, lead, now)
        });
        let at = beats.unwrap_or(now);
        self.stop(at, None);
        // Silent, it is only the end of what played.
        if muted {
            return;
        }
        let slot = self.slot(cue, take, &piece);
        self.next_id += 1;
        log::debug!("CS2 music: {cue}, take {take}, in {:.2} s", at - now);
        self.playing.push(Playing { id: MUSIC | self.next_id, cue, piece, take, slot, start: at, begun: false, stop: None, stopped: false });
    }

    /// Loads ahead what a round's cues play at the volumes set; the menu's track goes when it is
    /// over.
    fn look_ahead(&mut self, now: f64, cvar: &dyn Fn(&str) -> f32) {
        if self.looked.is_some_and(|t| now - t < LOOK) {
            return;
        }
        self.looked = Some(now);
        let master = cvar(MASTER);
        for cue in ROUND {
            let Some(piece) = self.kit.as_ref().and_then(|k| k.get(cue)).cloned() else { continue };
            if master * cvar(&piece.cvar) > 0.0 {
                for take in 0..piece.takes.len() {
                    self.slot(cue, take, &piece);
                }
            }
        }
        if !self.menu && !self.playing.iter().any(|p| matches!(p.cue, MENU | PREVIEW)) {
            self.slots.retain(|(cue, _), _| !matches!(*cue, MENU | PREVIEW));
        }
    }

    /// A frame at `now`: what was asked for starts, the menu's music goes on while it shows, and
    /// every piece is at its volume.
    pub(crate) fn frame(&mut self, now: f64, random: f32, cvar: &dyn Fn(&str) -> f32, mixer: &Mixer, groups: &[Resolved], voices: &Voices) {
        self.params.clear();
        self.stops.clear();
        if self.name.is_none() && self.playing.is_empty() {
            return;
        }
        if let Some(loader) = &self.loader {
            for (name, kit) in loader.kits.try_iter() {
                if self.name.as_ref() == Some(&name) {
                    self.kit = Some(kit);
                }
            }
        }
        for ask in std::mem::take(&mut self.asked) {
            match ask {
                Ask::Cue(cue) => self.start(cue, now, random, cvar),
                Ask::Stop => self.stop(now, None),
            }
        }
        if self.kit.is_some() {
            if std::mem::take(&mut self.preview) {
                self.start(PREVIEW, now, random, cvar);
            }
            self.look_ahead(now, cvar);
        }
        if self.menu {
            let from = *self.menu_from.get_or_insert(now + MENU_WAIT);
            if now >= from && self.kit.is_some() && !self.playing.iter().any(|p| p.stop.is_none()) {
                self.start(MENU, now, random, cvar);
            }
        } else {
            for p in self.playing.iter_mut().filter(|p| p.cue == MENU && p.stop.is_none()) {
                p.stop = Some((now, MENU_FADE));
            }
        }
        let master = cvar(MASTER);
        let mut gone = false;
        for p in &mut self.playing {
            if !p.begun {
                let file = p.slot.get();
                // Stopped before it came, or its file did not load.
                p.stopped = p.stop.is_some_and(|(at, _)| at <= now) || matches!(file, Some(None));
                gone |= p.stopped;
                // (One whose file still loads starts once it has.)
                if p.stopped || file.is_none() {
                    continue;
                }
                p.start = p.start.max(now);
            }
            let elapsed = (now - p.start).max(0.0);
            if let Some(at) = p.piece.stop_at
                && p.stop.is_none()
                && elapsed >= at
            {
                p.stop = Some((now, p.piece.fade));
            }
            let group = mixer.group(&p.piece.mixgroup).and_then(|g| groups.get(g)).map_or(1.0, |g| g.vol);
            let gain = master * cvar(&p.piece.cvar) * p.piece.settled(elapsed as f32) * group * p.piece.volume;
            // Past the world's processing and its ducking, as it is (`vmix_mixgraph_send`).
            let sends = SENDS.map(|s| if s == "ducking_bypass_voices" { 1.0 } else { 0.0 });
            let params = Params { gain, pitch: 1.0, hrtf: 0.0, direction: [0.0, 0.0, -1.0], eq: 0.0, occlusion: (22000.0, 0.0), sends };
            if p.begun {
                self.params.push((p.id, params));
            } else {
                voices.start(p.id, Arc::clone(&p.slot), params, (p.start - now) as f32);
                p.begun = true;
            }
            if let Some((at, fade)) = p.stop
                && at <= now
                && !p.stopped
            {
                p.stopped = true;
                self.stops.push((p.id, fade.max(CUT_FADE)));
            }
        }
        if gone {
            self.playing.retain(|p| p.begun || !p.stopped);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(start: f64, end: f64) -> Take {
        Take { start, end, ..Take::default() }
    }

    /// The repeat's music starts where the first pass's ends, over its tail; then it goes on.
    #[test]
    fn a_repeat_comes_in_over_the_tail() {
        // Ten frames a second: the music from 0.2 s to 0.8 s of a second, so a pass every 6 frames.
        let mut pcm = Pcm { rate: 10, channels: 1, samples: (1..=10).collect(), loop_start: None };
        looped(&mut pcm, &take(0.2, 0.8));
        assert_eq!(pcm.samples, [1, 2, 3, 4, 5, 6, 7 + 1, 8 + 2, 9 + 3, 10 + 4]);
        assert_eq!(pcm.loop_start, Some(4), "on from the fifth frame of the pass that came in");
        // Without an end point the file's end is.
        let mut pcm = Pcm { rate: 10, channels: 1, samples: (1..=10).collect(), loop_start: None };
        looped(&mut pcm, &take(0.0, 0.0));
        assert_eq!((pcm.samples.len(), pcm.loop_start), (10, Some(0)));
    }

    #[test]
    fn the_next_piece_s_music_starts_on_a_beat() {
        let beats = [0.5, 2.5, 4.5];
        // Playing since 100 s, a pass every 6 s; the next one's music starts 0.25 s into its file.
        assert_eq!(next_beat(&beats, 6.0, 100.0, 0.25, 101.0), Some(102.25));
        assert_eq!(next_beat(&beats, 6.0, 100.0, 0.25, 104.5), Some(106.25), "past the last: the next pass's first");
        assert_eq!(next_beat(&beats, 6.0, 100.0, 0.25, 113.0), Some(114.25));
        assert_eq!(next_beat(&[], 6.0, 100.0, 0.25, 101.0), None);
    }

    #[test]
    fn the_volume_settles_as_it_plays() {
        let piece = Piece { settle: [4.0, 12.0, 1.0, 0.5], ..Piece::default() };
        assert_eq!([0.0, 4.0, 8.0, 20.0].map(|t| piece.settled(t)), [1.0, 1.0, 0.75, 0.5]);
        assert_eq!(Piece { settle: [0.0, 0.0, 1.0, 1.0], ..Piece::default() }.settled(3.0), 1.0);
    }
}
