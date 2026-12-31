//! The voices on the device's thread, through CS2's voice graph
//! (`sounds/graphs/csgo_voice_main.vmix`): each voice's source at its pitch; the occlusion
//! filter (`OcclusionFilter`); Steam Audio's HRTF (`MainHRTF`) mixed against the source as it is
//! by the unfiltered share; the distance EQ (`audio.EQ82`) mixed in by distance. A voice of
//! `csgo_dsp_bypass` plays as it is. Each voice is sent as the stack sends it to the main
//! graph's submixes (`AllVoices`, `reverb` and the ducking bypass ones, or `dsp_bypass`); the
//! main graph ([`vmix`](crate::vmix): the room's reverb, the deafening's filters, the final
//! compressor and the master volume) gives the stream.

use std::sync::{Arc, Mutex, PoisonError};

use cs2_assets::sound::Pcm;

use crate::bank::Slot;
use crate::ffi::{Binaural, SteamAudio};
use crate::vmix::filter::{Chain, Desc, Section};
use crate::vmix::{Context, Instance};

/// Frames a block, the HRTF's frame and the main graph's block.
pub const BLOCK: usize = 256;
/// The ramp of a cut voice (vmix ramps a voice it stops).
pub const CUT_FADE: f32 = 0.01;
/// The bit of a music piece's id ([`crate::music`]), and how long everything stopping takes the
/// music to fade.
pub(crate) const MUSIC: u64 = 1 << 63;
const MUSIC_FADE: f32 = 1.0;
/// A voice whose file is not loaded after this long is dropped.
const LOAD_WAIT: f32 = 0.5;

/// The main graph's submixes a voice is sent to (`vmix_mixgraph_send`), in [`Params::sends`]'
/// order.
pub const SENDS: [&str; 5] = ["AllVoices", "reverb", "ducking_bypass_voices", "ducking_bypass_reverb", "dsp_bypass"];

/// A voice's parameters, set each frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    /// The stack's volume (the mixgroup's and the occlusion's included), before the master
    /// volume.
    pub gain: f32,
    /// The playback rate's scale.
    pub pitch: f32,
    /// The HRTF processor's mix (1 − the unfiltered share).
    pub hrtf: f32,
    /// Toward the source from the listener, in Steam Audio's axes (X right, Y up, Z behind),
    /// unit length.
    pub direction: [f32; 3],
    /// The distance EQ's mix.
    pub eq: f32,
    /// The occlusion filter's cutoff (Hz) and mix.
    pub occlusion: (f32, f32),
    /// The sends' levels, in [`SENDS`]' order.
    pub sends: [f32; 5],
}

/// The voice graph's filters, from `csgo_voice_main.vmix`.
#[derive(Debug, Clone)]
pub struct VoiceGraph {
    /// `OcclusionFilter`'s filter (its cutoff set by the occlusion).
    pub occlusion: Desc,
    /// `audio.EQ82`'s stages.
    pub eq: Vec<Section>,
}

/// The main graph running, with what it runs with.
pub struct MainGraph {
    pub instance: Instance,
    pub cx: Context,
}

/// The stream's ceiling (not CS2's: the stream may be summed with another, the game's own, before
/// the device clips): an instant-attack peak limiter at −0.2 dBFS releasing over 80 ms, so the
/// final compressor's attack does not let a shot's onset clip.
struct Ceiling {
    release: f32,
    envelope: f32,
}

impl Ceiling {
    const LIMIT: f32 = 0.977;

    fn new(rate: f32) -> Self {
        Self { release: (-1.0 / (0.08 * rate)).exp(), envelope: 0.0 }
    }

    fn gain(&mut self, peak: f32) -> f32 {
        self.envelope = peak.max(self.envelope * self.release);
        if self.envelope > Self::LIMIT { Self::LIMIT / self.envelope } else { 1.0 }
    }
}

/// One playing voice.
struct Voice {
    id: u64,
    slot: Arc<Slot>,
    params: Params,
    /// Frames of silence before it starts.
    delay: usize,
    /// Frames it waited for its file.
    waited: usize,
    /// In source frames.
    pos: f64,
    /// The sends' gains the last block ended at (`None` before the first).
    sends: Option<[f32; 5]>,
    /// The fade's step per frame once stopped, and how far it got (1 → 0).
    stop: Option<f32>,
    fade: f32,
    binaural: Option<Binaural>,
    eq: Chain,
    /// The occlusion filter, its description and the cutoff it is designed for.
    lowpass: Chain,
    occlusion: Desc,
    cutoff: f32,
    done: bool,
}

impl Voice {
    /// Fades out over `secs`, unless it already fades.
    fn stop(&mut self, secs: f32, rate: f32) {
        self.stop.get_or_insert(1.0 / (secs * rate));
    }
}

/// Each voice's own of a frame's `params` and `stops`.
fn tell(voices: &mut [Voice], params: &[(u64, Params)], stops: &[(u64, f32)], rate: f32) {
    for v in voices {
        if let Some(&(_, p)) = params.iter().find(|(id, _)| *id == v.id) {
            v.params = p;
        }
        if let Some(&(_, secs)) = stops.iter().find(|(id, _)| *id == v.id) {
            v.stop(secs.max(CUT_FADE), rate);
        }
    }
}

/// Every voice cut; the music fades.
fn cut(voices: &mut [Voice], rate: f32) {
    for v in voices {
        v.stop(if v.id & MUSIC != 0 { MUSIC_FADE } else { CUT_FADE }, rate);
    }
}

/// What the main thread tells the device's between two blocks, and is told by it. The voices are
/// the mixer's own: neither thread waits while the other works on one.
#[derive(Default)]
struct State {
    /// The voices started, with what they were told since.
    started: Vec<Voice>,
    /// For the voices the mixer has: the last frame's parameters, the stops, and whether all were
    /// cut after those.
    params: Vec<(u64, Params)>,
    stops: Vec<(u64, f32)>,
    cut: bool,
    /// Voices played out or dropped since the main thread last looked.
    finished: Vec<u64>,
    settings: Option<Settings>,
    /// Transient inputs of the main graph to fire at the next block.
    triggers: Vec<&'static str>,
    /// Steam Audio and the main graph once loaded, for the device's thread to take.
    steam: Option<Arc<SteamAudio>>,
    graph: Option<MainGraph>,
}

/// The main thread's handle on the voices.
pub struct Voices {
    state: Arc<Mutex<State>>,
    rate: u32,
    /// The voice graph's filters, once loaded.
    graph: Option<VoiceGraph>,
}

/// The frame's mix settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub master: f32,
    pub paused: bool,
    /// Positioned sounds through the HRTF (else panned).
    pub hrtf: bool,
    /// The main graph's `RoomDSP`: the reverb preset's name hash.
    pub room: u32,
    /// `$auto:yaw.sin`: the sine of the listener's yaw.
    pub yaw_sin: f32,
}

impl Voices {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Steam Audio's HRTF, once loaded.
    pub fn set_steam(&self, steam: Arc<SteamAudio>) {
        self.state().steam = Some(steam);
    }

    /// The voice graph's filters and the main graph, once loaded.
    pub fn set_graphs(&mut self, voice: VoiceGraph, main: Option<MainGraph>) {
        self.graph = Some(voice);
        self.state().graph = main;
    }

    /// Fires the main graph's transient input `name` (`control.deafen…`) at the next block.
    pub fn trigger(&self, name: &'static str) {
        self.state().triggers.push(name);
    }

    /// Starts a voice of `slot`'s file after `delay` seconds.
    pub fn start(&self, id: u64, slot: Arc<Slot>, params: Params, delay: f32) {
        let rate = self.rate as f32;
        let Some(graph) = &self.graph else { return };
        let lowpass = Chain::new(&Desc { cutoff: params.occlusion.0, ..graph.occlusion }, rate, 2);
        let delay = (delay.max(0.0) * rate) as usize;
        let voice = Voice { id, slot, params, delay, waited: 0, pos: 0.0, sends: None, stop: None, fade: 1.0, binaural: None, eq: Chain::of(graph.eq.clone(), 2), lowpass, occlusion: graph.occlusion, cutoff: params.occlusion.0, done: false };
        self.state().started.push(voice);
    }

    /// The frame's parameters of every voice that plays, `stops` faded out over their seconds (at
    /// least a cut's ramp), and the settings; the voices finished since the last call.
    pub fn update(&self, params: &[(u64, Params)], stops: &[(u64, f32)], settings: Settings) -> Vec<u64> {
        let mut st = self.state();
        tell(&mut st.started, params, stops, self.rate as f32);
        st.params.clear();
        st.params.extend_from_slice(params);
        // (After a cut nothing the mixer has is left to stop.)
        if !st.cut {
            st.stops.extend_from_slice(stops);
        }
        st.settings = Some(settings);
        std::mem::take(&mut st.finished)
    }

    /// Cuts every voice; the music fades.
    pub fn stop_all(&self) {
        let mut st = self.state();
        cut(&mut st.started, self.rate as f32);
        st.cut = true;
    }
}

/// The device's side: renders blocks of the voices.
pub struct Mixer {
    state: Arc<Mutex<State>>,
    rate: u32,
    /// The voices playing, in the order they started.
    voices: Vec<Voice>,
    /// [`State`]'s lists as taken for a block, empty between two (and handed back so, with their
    /// room).
    started: Vec<Voice>,
    params: Vec<(u64, Params)>,
    stops: Vec<(u64, f32)>,
    triggers: Vec<&'static str>,
    /// Steam Audio, and effects of finished voices, reset, for the next ones.
    steam: Option<Arc<SteamAudio>>,
    pool: Vec<Binaural>,
    graph: Option<MainGraph>,
    ceiling: Ceiling,
    /// The last rendered block and how much of it was handed out.
    block: Vec<[f32; 2]>,
    read: usize,
    /// The sends' blocks, stereo (a mono submix takes their sum).
    sends: [[Vec<f32>; 2]; 5],
    /// Per-voice scratch: the source, the HRTF's input and output.
    dry: Vec<[f32; 2]>,
    mono: Vec<f32>,
    wet: [Vec<f32>; 2],
}

/// The voices and the stream that plays them at `rate`.
pub fn mixer(rate: u32) -> (Voices, Mixer) {
    let state = Arc::new(Mutex::new(State::default()));
    let mixer = Mixer {
        state: Arc::clone(&state),
        rate,
        voices: Vec::new(),
        started: Vec::new(),
        params: Vec::new(),
        stops: Vec::new(),
        triggers: Vec::new(),
        steam: None,
        pool: Vec::new(),
        graph: None,
        ceiling: Ceiling::new(rate as f32),
        block: vec![[0.0; 2]; BLOCK],
        read: BLOCK,
        sends: std::array::from_fn(|_| [vec![0.0; BLOCK], vec![0.0; BLOCK]]),
        dry: vec![[0.0; 2]; BLOCK],
        mono: vec![0.0; BLOCK],
        wet: [vec![0.0; BLOCK], vec![0.0; BLOCK]],
    };
    (Voices { state, rate, graph: None }, mixer)
}

/// Channel `c` of `pcm` at frame `i`: 0 outside it, a looped sound wrapping to its loop start.
fn at(pcm: &Pcm, i: i64, c: usize) -> f32 {
    let frames = pcm.frames() as i64;
    let ch = usize::from(pcm.channels.max(1));
    let i = match pcm.loop_start {
        Some(start) if i >= frames && (start as i64) < frames => start as i64 + (i - frames) % (frames - start as i64),
        _ => i,
    };
    if i < 0 || i >= frames {
        return 0.0;
    }
    pcm.samples.get(i as usize * ch + c.min(ch - 1)).map_or(0.0, |&s| f32::from(s) / 32768.0)
}

/// `pcm`'s channel `c` at fractional frame `pos` (four-point Hermite).
fn interpolate(pcm: &Pcm, pos: f64, c: usize) -> f32 {
    let i = pos.floor() as i64;
    let t = (pos - pos.floor()) as f32;
    let (x0, x1, x2, x3) = (at(pcm, i - 1, c), at(pcm, i, c), at(pcm, i + 1, c), at(pcm, i + 2, c));
    x1 + 0.5 * t * (x2 - x0 + t * (2.0 * x0 - 5.0 * x1 + 4.0 * x2 - x3 + t * (3.0 * (x1 - x2) + x3 - x0)))
}

/// An equal-power pan to the right share `x` (−1 left … 1 right), unity in the middle: the
/// panner without the HRTF.
fn pan(x: f32) -> [f32; 2] {
    let x = x.clamp(-1.0, 1.0);
    [(1.0 - x).sqrt(), (1.0 + x).sqrt()]
}

impl Mixer {
    /// What the main thread told since the last block, all of it at once: the voices it started
    /// and what they and the others were told, the graphs loaded, the triggers (which wait while
    /// paused); the settings.
    fn listen(&mut self) -> Settings {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::swap(&mut self.started, &mut st.started);
        std::mem::swap(&mut self.params, &mut st.params);
        std::mem::swap(&mut self.stops, &mut st.stops);
        let all = std::mem::take(&mut st.cut);
        if let Some(s) = st.steam.take() {
            self.steam = Some(s);
        }
        if let Some(g) = st.graph.take() {
            self.graph = Some(g);
        }
        let settings = st.settings.unwrap_or(Settings { master: 1.0, paused: false, hrtf: true, room: 0, yaw_sin: 0.0 });
        if !settings.paused {
            std::mem::swap(&mut self.triggers, &mut st.triggers);
        }
        drop(st);
        let rate = self.rate as f32;
        tell(&mut self.voices, &self.params, &self.stops, rate);
        self.params.clear();
        self.stops.clear();
        if all {
            cut(&mut self.voices, rate);
        }
        self.voices.append(&mut self.started);
        settings
    }

    /// Renders the next block into `self.block`.
    fn render(&mut self) {
        self.block.fill([0.0; 2]);
        self.read = 0;
        for send in &mut self.sends {
            for c in send.iter_mut() {
                c.fill(0.0);
            }
        }
        let settings = self.listen();
        if settings.paused {
            return;
        }
        let steam = self.steam.clone().filter(|_| settings.hrtf);
        let mut voices = std::mem::take(&mut self.voices);
        for v in &mut voices {
            self.voice(v, steam.as_ref());
        }
        if voices.iter().any(|v| v.done) {
            self.state.lock().unwrap_or_else(PoisonError::into_inner).finished.extend(voices.iter().filter(|v| v.done).map(|v| v.id));
            for mut b in voices.iter_mut().filter(|v| v.done).filter_map(|v| v.binaural.take()) {
                b.reset();
                self.pool.push(b);
            }
            voices.retain(|v| !v.done);
        }
        self.voices = voices;
        match self.graph.as_mut() {
            Some(g) => {
                for (name, send) in SENDS.iter().zip(&self.sends) {
                    if let Some(sub) = g.instance.submix(name) {
                        if sub.len() == 1 {
                            for (i, x) in sub[0].iter_mut().enumerate() {
                                *x += send[0][i] + send[1][i];
                            }
                        } else {
                            for (dst, src) in sub.iter_mut().zip(send) {
                                for (x, y) in dst.iter_mut().zip(src) {
                                    *x += y;
                                }
                            }
                        }
                    }
                }
                g.instance.set_input("RoomDSP", settings.room);
                g.instance.set_input("$auto:yaw.sin", settings.yaw_sin.to_bits());
                g.instance.set_input("MasterVolume", settings.master.to_bits());
                for t in self.triggers.drain(..) {
                    g.instance.trigger(t);
                }
                let out = g.instance.run(None, &g.cx);
                for (i, f) in self.block.iter_mut().enumerate() {
                    *f = [out.first().map_or(0.0, |c| c[i]), out.get(1).or(out.first()).map_or(0.0, |c| c[i])];
                }
            }
            // Without the main graph (it did not load) the sends play summed.
            None => {
                self.triggers.clear();
                for (i, f) in self.block.iter_mut().enumerate() {
                    let l: f32 = self.sends.iter().map(|s| s[0][i]).sum();
                    let r: f32 = self.sends.iter().map(|s| s[1][i]).sum();
                    *f = [l * settings.master, r * settings.master];
                }
            }
        }
        for f in &mut self.block {
            let c = self.ceiling.gain(f[0].abs().max(f[1].abs()));
            *f = [f[0] * c, f[1] * c];
        }
    }

    /// Adds a block of voice `v` to the sends.
    fn voice(&mut self, v: &mut Voice, steam: Option<&Arc<SteamAudio>>) {
        // Stopped before it started: nothing to fade out.
        if v.delay > 0 && v.stop.is_some() {
            v.done = true;
            return;
        }
        let first = v.delay.min(BLOCK);
        v.delay -= first;
        if first == BLOCK {
            return;
        }
        let Some(loaded) = v.slot.get() else {
            v.waited += BLOCK;
            v.done = v.waited as f32 > LOAD_WAIT * self.rate as f32;
            return;
        };
        let Some(pcm) = loaded else {
            v.done = true;
            return;
        };
        let p = v.params;
        let rate = self.rate as f32;
        let step = f64::from(pcm.rate) / f64::from(self.rate) * f64::from(p.pitch.max(0.01));
        let frames = pcm.frames() as f64;
        let stereo = pcm.channels >= 2;
        let (cutoff, occluded) = p.occlusion;
        // `OcclusionFilter` is off from 22000 Hz up (vmix's filter processor).
        let occluded = if cutoff >= 22000.0 { 0.0 } else { occluded.clamp(0.0, 1.0) };
        if occluded > 0.0 && (cutoff - v.cutoff).abs() > 1.0 {
            let fresh = Chain::new(&Desc { cutoff, ..v.occlusion }, rate, 2);
            if fresh.sections.len() == v.lowpass.sections.len() {
                v.lowpass.sections = fresh.sections;
            } else {
                v.lowpass = fresh;
            }
            v.cutoff = cutoff;
        }
        for i in 0..BLOCK {
            if i < first || (pcm.loop_start.is_none() && v.pos >= frames) {
                self.dry[i] = [0.0; 2];
                continue;
            }
            let l = interpolate(pcm, v.pos, 0);
            let mut s = [l, if stereo { interpolate(pcm, v.pos, 1) } else { l }];
            if occluded > 0.0 {
                for (c, x) in s.iter_mut().enumerate() {
                    *x += (v.lowpass.run(c, *x) - *x) * occluded;
                }
            }
            self.dry[i] = s;
            v.pos += step;
        }
        let ended = pcm.loop_start.is_none() && v.pos >= frames;
        // The positioned share: Steam Audio's HRTF over the mono source, else a panner.
        let hrtf = p.hrtf.clamp(0.0, 1.0);
        let mut binaural = false;
        if hrtf > 0.0
            && let Some(steam) = steam
        {
            if v.binaural.is_none() {
                v.binaural = self.pool.pop().or_else(|| steam.binaural().map_err(|e| log::warn!("CS2 sounds: {e}")).ok());
            }
            if let Some(b) = v.binaural.as_mut() {
                for (m, d) in self.mono.iter_mut().zip(&self.dry) {
                    *m = (d[0] + d[1]) * 0.5;
                }
                let [wl, wr] = &mut self.wet;
                b.apply(p.direction, &mut self.mono, (wl, wr));
                binaural = true;
            }
        }
        let panned = pan(p.direction[0]);
        let gain = p.gain.max(0.0);
        let target = p.sends.map(|s| s.max(0.0) * gain);
        let from = v.sends.unwrap_or(target);
        v.sends = Some(target);
        let eq = p.eq.clamp(0.0, 1.0);
        for i in 0..BLOCK {
            let mut s = self.dry[i];
            let positioned = if binaural {
                [self.wet[0][i], self.wet[1][i]]
            } else {
                let m = (s[0] + s[1]) * 0.5;
                [m * panned[0], m * panned[1]]
            };
            s = [s[0] + (positioned[0] - s[0]) * hrtf, s[1] + (positioned[1] - s[1]) * hrtf];
            if eq > 0.0 {
                for (c, x) in s.iter_mut().enumerate() {
                    let filtered = v.eq.run(c, *x);
                    *x += (filtered - *x) * eq;
                }
            }
            if let Some(step) = v.stop {
                v.fade = (v.fade - step).max(0.0);
            }
            let t = (i as f32 + 1.0) / BLOCK as f32;
            for ((send, &a), &b) in self.sends.iter_mut().zip(&from).zip(&target) {
                let g = (a + (b - a) * t) * v.fade;
                if g != 0.0 {
                    send[0][i] += s[0] * g;
                    send[1][i] += s[1] * g;
                }
            }
        }
        v.done = ended || v.fade <= 0.0;
    }
}

impl Mixer {
    /// The stream's next frames (stereo, at the mixer's rate).
    pub fn fill(&mut self, out: &mut [[f32; 2]]) {
        let mut n = 0;
        while n < out.len() {
            if self.read >= BLOCK {
                self.render();
            }
            let take = (BLOCK - self.read).min(out.len() - n);
            out[n..n + take].copy_from_slice(&self.block[self.read..self.read + take]);
            self.read += take;
            n += take;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice plays its file at its rate and pitch, scaled by its gain and its send, panned by
    /// its direction without the HRTF, and is reported finished once played out.
    #[test]
    fn voice_plays_out() {
        let (mut voices, mut mixer) = mixer(48000);
        voices.set_graphs(VoiceGraph { occlusion: Desc { kind: crate::vmix::filter::Kind::LowPass, slope: 4, gain_db: 0.0, cutoff: 22000.0, q: 0.2, enabled: true }, eq: Vec::new() }, None);
        let slot = Arc::new(Slot::default());
        slot.set(Some(Pcm { rate: 24000, channels: 1, samples: vec![8192; 100], loop_start: None }));
        let params = Params { gain: 0.5, pitch: 1.0, hrtf: 0.0, direction: [0.0, 0.0, -1.0], eq: 0.0, occlusion: (22000.0, 0.0), sends: [1.0, 0.0, 0.0, 0.0, 0.0] };
        voices.start(7, Arc::clone(&slot), params, 0.0);
        voices.start(8, slot, Params { hrtf: 1.0, direction: [1.0, 0.0, 0.0], ..params }, 0.0);
        let mut out = vec![[0.0; 2]; BLOCK];
        mixer.fill(&mut out);
        // 100 frames at half the rate: 200 output frames of 0.25 · 0.5 each voice, the second
        // hard right (√2 there, nothing left), then silence.
        let right = 0.125 * std::f32::consts::SQRT_2;
        assert!((out[100][0] - 0.125).abs() < 1e-3 && (out[100][1] - (0.125 + right)).abs() < 1e-3, "{:?}", out[100]);
        assert!(out[230][0].abs() < 1e-6);
        let mut done = voices.update(&[], &[], Settings { master: 1.0, paused: false, hrtf: true, room: 0, yaw_sin: 0.0 });
        done.sort_unstable();
        assert_eq!(done, vec![7, 8]);
    }

    /// A voice stopped while it waits for its start (music for its beat) never sounds, however
    /// long its fade.
    #[test]
    fn stopped_before_its_start() {
        let settings = Settings { master: 1.0, paused: false, hrtf: false, room: 0, yaw_sin: 0.0 };
        let (mut voices, mut mixer) = mixer(48000);
        voices.set_graphs(VoiceGraph { occlusion: Desc { kind: crate::vmix::filter::Kind::LowPass, slope: 4, gain_db: 0.0, cutoff: 22000.0, q: 0.2, enabled: true }, eq: Vec::new() }, None);
        let slot = Arc::new(Slot::default());
        slot.set(Some(Pcm { rate: 48000, channels: 1, samples: vec![8192; 48000], loop_start: None }));
        let params = Params { gain: 1.0, pitch: 1.0, hrtf: 0.0, direction: [0.0, 0.0, -1.0], eq: 0.0, occlusion: (22000.0, 0.0), sends: [1.0, 0.0, 0.0, 0.0, 0.0] };
        voices.start(7, slot, params, 0.05);
        let mut out = vec![[0.0; 2]; BLOCK];
        mixer.fill(&mut out);
        voices.update(&[], &[(7, 3.0)], settings);
        let mut out = vec![[0.0; 2]; 9600];
        mixer.fill(&mut out);
        assert!(out.iter().all(|f| f[0].abs() < 1e-6));
        assert_eq!(voices.update(&[], &[], settings), vec![7]);
    }

    /// What is told between two blocks takes effect in its order: a stop's own fade stays over the
    /// cut after it, which cuts the others, one no block has played yet too, and nothing started
    /// after it.
    #[test]
    fn told_between_two_blocks() {
        let settings = Settings { master: 1.0, paused: false, hrtf: false, room: 0, yaw_sin: 0.0 };
        let (mut voices, mut mixer) = mixer(48000);
        voices.set_graphs(VoiceGraph { occlusion: Desc { kind: crate::vmix::filter::Kind::LowPass, slope: 4, gain_db: 0.0, cutoff: 22000.0, q: 0.2, enabled: true }, eq: Vec::new() }, None);
        let slot = Arc::new(Slot::default());
        slot.set(Some(Pcm { rate: 48000, channels: 1, samples: vec![16384; 4096], loop_start: None }));
        let at = |gain: f32| Params { gain, pitch: 1.0, hrtf: 0.0, direction: [0.0, 0.0, -1.0], eq: 0.0, occlusion: (22000.0, 0.0), sends: [1.0, 0.0, 0.0, 0.0, 0.0] };
        let mut block = || {
            let mut out = vec![[0.0; 2]; BLOCK];
            mixer.fill(&mut out);
            out[BLOCK - 1][0]
        };
        voices.start(1, Arc::clone(&slot), at(0.5), 0.0);
        voices.start(2, Arc::clone(&slot), at(0.25), 0.0);
        assert!((block() - 0.375).abs() < 1e-3);
        voices.start(3, Arc::clone(&slot), at(0.125), 0.0);
        voices.update(&[(1, at(0.5)), (2, at(0.25)), (3, at(0.125))], &[(1, 1.0)], settings);
        voices.stop_all();
        voices.start(4, slot, at(0.0625), 0.0);
        voices.update(&[(1, at(0.5)), (2, at(0.25)), (3, at(0.125)), (4, at(0.5))], &[(2, 1.0)], settings);
        let faded = |secs: f32| 1.0 - BLOCK as f32 / (secs * 48000.0);
        let heard = 0.5 * (0.5 * faded(1.0) + (0.25 + 0.125) * faded(CUT_FADE) + 0.5);
        let block = block();
        assert!((block - heard).abs() < 1e-3, "{block} for {heard}");
    }
}
