//! vmix's reverb processors (`soundsystem.dll`), as their presets (`sounds/graphs/reverb_*`)
//! use them: the delay (`0x3344d0`), the diffusor (`0x33c120`), the box reverb with its delay
//! lines (`0x347b60`, `0x343040`), the freeverb (`0x34a790`) and the plate (`0x34b6a0`).
//!
//! vmix runs at 44100 Hz in blocks of 512; here a processor runs at the stream's rate, its
//! lengths kept in time. The block-wise ones read a delay line a block (512 frames) short of
//! its length when they read it after writing the block, and feed back a block late; those
//! offsets are kept too.

use cs2_assets::kv3::Value;

use super::filter::{Biquad, Chain, Desc, Kind};

/// vmix's rate and block.
const RATE44: f32 = 44100.0;
const BLOCK44: f32 = 512.0;

/// `n` frames at 44100 Hz in frames at `rate`.
fn scaled(n: f32, rate: f32) -> usize {
    (n * rate / RATE44).round().max(0.0) as usize
}

/// dB to gain, at most −90 dB silent (vmix's `0x4b2070` floor).
fn gain(db: f32) -> f32 {
    if db <= -90.0 { 0.0 } else { 10f32.powf(db * 0.05) }
}

fn float(desc: &Value, key: &str) -> Result<f32, String> {
    desc.float(key).map(|f| f as f32).ok_or_else(|| format!("no {key}"))
}

/// A delay line of the last `len` frames.
#[derive(Debug, Clone)]
struct Ring {
    buf: Vec<f32>,
    pos: usize,
}

impl Ring {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(1)], pos: 0 }
    }

    /// The frame written `ago` writes back (1: the last one), at most the line's length.
    fn back(&self, ago: usize) -> f32 {
        let n = self.buf.len();
        self.buf[(self.pos + n - ago.clamp(1, n)) % n]
    }

    /// `ago` frames back with a fraction, linearly between the two frames around it.
    fn back_frac(&self, ago: f32) -> f32 {
        let whole = ago.floor();
        let frac = ago - whole;
        let a = self.back(whole as usize);
        if frac < 1e-6 { a } else { a + (self.back(whole as usize + 1) - a) * frac }
    }

    fn push(&mut self, x: f32) {
        self.buf[self.pos] = x;
        self.pos = (self.pos + 1) % self.buf.len();
    }
}

/// `CVMixDelayProcessor`: a delay whose output, through its filter, feeds back crossed between
/// the channels by `width`; the output is the input at the direct gain plus the filtered delay.
#[derive(Debug, Clone)]
pub struct Delay {
    direct: f32,
    delayed: f32,
    feedback: f32,
    width: f32,
    filters: Vec<Biquad>,
    lines: Vec<Ring>,
    /// Each channel's frames back.
    delays: Vec<usize>,
    filtered: Vec<f32>,
}

impl Delay {
    /// `desc` (`m_desc`) with the delay (ms) and the filter's cutoff from its parameters.
    pub fn new(desc: &Value, delay_ms: f32, cutoff: f32, channels: usize, rate: f32) -> Result<Self, String> {
        let width = float(desc, "m_flWidth")?.clamp(-1.0, 1.0);
        let filter_on = desc.get("m_bEnableFilter").and_then(Value::as_bool).unwrap_or(false);
        let mut filters = Vec::new();
        if filter_on {
            let f = Desc::parse(desc.get("m_feedbackFilter").ok_or("no m_feedbackFilter")?)?;
            let q = Biquad::new(f.kind, f.gain_db, cutoff, f.q, rate).ok_or_else(|| format!("delay filter {:?} (not taken from the binary)", f.kind))?;
            filters = vec![q; channels];
        }
        let mut delays = Vec::with_capacity(channels);
        for ch in 0..channels {
            // The even channel's delay is longer by half the width cubed (`0x334561`).
            let factor = if ch % 2 == 1 { 1.0 } else { width.powf(3.0) * 0.5 + 1.0 };
            let frames44 = (factor * delay_ms * 0.001 * RATE44).ceil();
            // Read after the block is written: a block short.
            if frames44 < BLOCK44 {
                return Err(format!("a delay of {delay_ms} ms, under vmix's block"));
            }
            delays.push(scaled(frames44 - BLOCK44, rate).max(1));
        }
        let lines = delays.iter().map(|&d| Ring::new(d)).collect();
        Ok(Self {
            direct: gain(float(desc, "m_flDirectGain")?),
            delayed: gain(float(desc, "m_flDelayGain")?),
            feedback: gain(float(desc, "m_flFeedbackGain")?.clamp(-120.0, -0.05)),
            width,
            filters,
            lines,
            delays,
            filtered: vec![0.0; channels],
        })
    }

    pub fn process(&mut self, io: &mut [Vec<f32>]) {
        let channels = io.len().min(self.lines.len());
        let n = io.first().map_or(0, Vec::len);
        let cross = if channels > 1 && self.width > 0.0 { self.width.min(1.0) } else { 0.0 };
        for i in 0..n {
            for (c, filtered) in self.filtered.iter_mut().enumerate().take(channels) {
                let d = self.lines[c].back(self.delays[c]);
                *filtered = match self.filters.get_mut(c) {
                    Some(f) => f.run(d),
                    None => d,
                };
            }
            for (c, buf) in io.iter_mut().enumerate().take(channels) {
                let x = buf[i];
                let partner = if c < 4 { self.filtered.get(c ^ 1).copied().unwrap_or(0.0) } else { 0.0 };
                let w = if c < 4 { cross } else { 0.0 };
                let fb = if self.feedback > 0.001 { self.feedback * ((1.0 - w) * self.filtered[c] + w * partner) } else { 0.0 };
                self.lines[c].push(x + fb);
                buf[i] = self.direct * x + self.delayed * self.filtered[c];
            }
        }
    }
}

/// `CVMixDiffusorProcessor`: a chain of up to eight all-passes.
#[derive(Debug, Clone)]
pub struct Diffusor {
    g: f32,
    out: f32,
    /// Each channel's stages.
    stages: Vec<Vec<Ring>>,
}

/// Each stage's length in ms per unit of size (`0x4729a0`).
const DIFFUSOR_MS: [f32; 8] = [13.0, 19.0, 26.0, 21.0, 32.0, 36.0, 38.0, 16.0];

impl Diffusor {
    pub fn new(desc: &Value, channels: usize, rate: f32) -> Result<Self, String> {
        let size = float(desc, "m_flSize")?;
        let count = (float(desc, "m_flComplexity")? as i32).clamp(1, 8) as usize;
        let lengths: Vec<usize> = DIFFUSOR_MS[..count].iter().map(|&ms| scaled(((size * ms) as i32 as f32 * 0.001 * RATE44).ceil().max(1.0), rate).max(1)).collect();
        let stages = (0..channels).map(|_| lengths.iter().map(|&l| Ring::new(l)).collect()).collect();
        Ok(Self { g: gain(float(desc, "m_flFeedback")?), out: gain(float(desc, "m_flOutputGain")?), stages })
    }

    pub fn process(&mut self, io: &mut [Vec<f32>]) {
        for (buf, stages) in io.iter_mut().zip(&mut self.stages) {
            for x in buf.iter_mut() {
                let mut y = *x;
                for s in stages.iter_mut() {
                    let d = s.back(s.buf.len());
                    let w = self.g * d + y;
                    s.push(w);
                    y = (d - self.g * w) * self.out;
                }
                *x = y;
            }
        }
    }
}

/// A box reverb line's kind (`[0x2e0]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    /// 0: feedback by the gain.
    Plain,
    /// 2: feedback through the filter, whose last section carries the gain.
    Filtered,
    /// 5: four taps out, the longest fed back through the filter.
    FilteredTaps,
    /// 6: four taps out, the longest fed back by the gain.
    Taps,
}

/// The modulation of a line's length: every `period` frames a new length at random, faded to.
#[derive(Debug, Clone)]
struct Wander {
    /// The shortest length, frames.
    shortest: usize,
    period: usize,
    counter: usize,
    /// The step of the fade a frame, and the fade to a new length under way.
    step: f32,
    fade: Option<(usize, f32)>,
}

/// One delay line of the box reverb (`CReverbDelayLineWithSource`).
#[derive(Debug, Clone)]
struct Line {
    kind: LineKind,
    ring: Ring,
    gain: f32,
    feedback: f32,
    /// The taps (frames back); the first is the line's length but for the tapped kinds.
    taps: [usize; 4],
    filter: Option<Chain>,
    wander: Option<Wander>,
}

impl Line {
    /// The line's sample `taps[0]` back, faded toward a new length when one is under way.
    fn main(&self) -> f32 {
        let d = self.ring.back(self.taps[0]);
        match self.wander.as_ref().and_then(|w| w.fade) {
            Some((to, pos)) => d + (self.ring.back(to) - d) * pos,
            None => d,
        }
    }

    fn run(&mut self, x: f32) -> f32 {
        match self.kind {
            LineKind::Plain => {
                let v = self.main() * self.feedback + x;
                self.ring.push(v);
                v * self.gain
            }
            LineKind::Filtered => {
                let d = self.main();
                let f = self.filter.as_mut().map_or(d, |c| c.run(0, d));
                let v = f + x;
                self.ring.push(v);
                v * self.gain
            }
            LineKind::FilteredTaps | LineKind::Taps => {
                let last = self.ring.back(self.taps[3]);
                let sum = self.ring.back(self.taps[0]) + self.ring.back(self.taps[1]) + self.ring.back(self.taps[2]) + last;
                if self.kind == LineKind::FilteredTaps {
                    let f = self.filter.as_mut().map_or(last, |c| c.run(0, last));
                    self.ring.push(f + x);
                } else {
                    self.ring.push(last * self.feedback + x);
                }
                (sum + x) * self.gain
            }
        }
    }
}

/// `CVMixBoxverbProcessor`: parallel delay lines (`m_flComplexity` of them) from
/// `m_flSizeMin` to `m_flSizeMax` ms, or a box's three dimensions; each feeds back to itself.
#[derive(Debug, Clone)]
pub struct Boxverb {
    /// Each channel's lines.
    lines: Vec<Vec<Line>>,
    /// The filter after the lines when they are in series (`!m_bParallel`), per channel.
    output: Option<Chain>,
    rng: u64,
}

/// What `0x347b60` computes before it builds the lines: lengths (frames at 44100 Hz), feedback
/// and gain of each.
struct Plan {
    lengths: Vec<i32>,
    feedback: Vec<f32>,
    gains: Vec<f32>,
}

/// The box mode (`0x345d80`): lines along the box's three dimensions sorted longest first,
/// their feedback from the dimensions' own or the scale over their ratio.
fn box_plan(desc: &Value, count: usize) -> Result<Plan, String> {
    let clamp = |v: f32| if -1.0 > v { -1.0 } else { v.min(1.0) };
    let mut dims = [float(desc, "m_flWidth")?, float(desc, "m_flDepth")?, float(desc, "m_flHeight")?];
    let mut fbs = [clamp(float(desc, "m_flFeedbackWidth")?), clamp(float(desc, "m_flFeedbackDepth")?), clamp(float(desc, "m_flFeedbackHeight")?)];
    let scale = float(desc, "m_flFeedbackScale")?;
    let og = gain(float(desc, "m_flOutputGain")?);
    if dims[2] > dims[1] {
        dims.swap(1, 2);
        fbs.swap(1, 2);
    }
    if dims[1] > dims[0] {
        dims.swap(0, 1);
        fbs.swap(0, 1);
    }
    if dims[2] > dims[1] {
        dims.swap(1, 2);
        fbs.swap(1, 2);
    }
    if fbs == [0.0; 3] {
        let shortest = dims[2] as i32 as f32;
        fbs = [scale.powf(dims[0] as i32 as f32 / shortest), scale.powf(dims[1] as i32 as f32 / shortest), scale];
    }
    let seven = (7 * (count as i32 / 3)) as f32;
    let adjust = seven - (dims[1] - dims[2]);
    if seven >= dims[1] - dims[2] {
        dims[1] += adjust;
    }
    if seven >= dims[0] - dims[1] {
        dims[0] += adjust;
    }
    let mut plan = Plan { lengths: Vec::new(), feedback: Vec::new(), gains: Vec::new() };
    for i in 0..count {
        let k = i % 3;
        let f = fbs[k];
        let mut d = dims[k] as i32;
        let negative = f < 0.0 && i < 3;
        if f < 0.0 && !negative {
            d = 7.max((f64::from(dims[k]) * 0.25) as i32);
        }
        let row = (i / 3) as f32;
        let extra = if i >= 3 { (row * 7.0).max(d as f32 * 0.18 * row) } else { 0.0 };
        let ms = extra as i32 + d;
        plan.lengths.push((ms as f32 * RATE44 / 1000.0) as i32);
        let fb = f.abs().min(0.999);
        plan.feedback.push(if negative { -fb } else { fb });
        plan.gains.push(og / count as f32);
    }
    Ok(plan)
}

impl Boxverb {
    pub fn new(desc: &Value, channels: usize, rate: f32, seed: u64) -> Result<Self, String> {
        let mut count = (float(desc, "m_flComplexity")? as i32).clamp(1, 12) as usize;
        let boxed = float(desc, "m_flWidth")? as i32 != 0 && float(desc, "m_flHeight")? as i32 != 0 && float(desc, "m_flDepth")? as i32 != 0;
        let plan = if boxed {
            count = match count {
                ..=3 => 3,
                4..=6 => 6,
                7..=9 => 9,
                _ => 12,
            };
            box_plan(desc, count)?
        } else {
            let (max, min) = (float(desc, "m_flSizeMax")?, float(desc, "m_flSizeMin")?);
            let scale = float(desc, "m_flFeedbackScale")?;
            let og = gain(float(desc, "m_flOutputGain")?) / count as f32;
            let mut plan = Plan { lengths: Vec::new(), feedback: Vec::new(), gains: Vec::new() };
            for i in 0..count {
                let ms = ((max - min) / count as f32 * i as f32) as i32 as f32 + min;
                let len = (ms * 0.001 * RATE44).ceil() as i32;
                let fb = match plan.lengths.first() {
                    Some(&first) => scale.powf(len as f32 / first as f32),
                    None => scale,
                };
                plan.lengths.push(len);
                plan.feedback.push(fb.min(0.999));
                plan.gains.push(og);
            }
            plan
        };
        let taps = float(desc, "m_flTaps")?;
        let tapped = taps > 0.0;
        let parallel = desc.get("m_bParallel").and_then(Value::as_bool).unwrap_or(true);
        let filter = Desc::parse(desc.get("m_filterType").ok_or("no m_filterType")?)?;
        let depth = float(desc, "m_flModDepth")?;
        let mod_rate = float(desc, "m_flModRate")?;
        if depth > 0.0 && tapped {
            return Err("taps with modulation (not taken from the binary)".to_owned());
        }
        let mut lines = Vec::with_capacity(count);
        for i in 0..count {
            let (len44, fb, g) = (plan.lengths[i], plan.feedback[i], plan.gains[i]);
            let kind = if filter.enabled && parallel {
                if fb < 0.0 {
                    return Err("negative feedback through the filter (not taken from the binary)".to_owned());
                }
                if tapped { LineKind::FilteredTaps } else { LineKind::Filtered }
            } else if tapped {
                LineKind::Taps
            } else {
                LineKind::Plain
            };
            let g = if tapped { g * 0.25 } else { g };
            let afb = fb.abs();
            // The gain makes up for the feedback: 4(1 − feedback) within ¼…1.
            let comp = 1.0 / (1.0 / (1.0 - afb.min(0.999))) * 4.0;
            let comp = if 0.25 > comp { 0.25 } else { comp.min(1.0) };
            let size44 = len44.max(1);
            let size = scaled(size44 as f32, rate).max(1);
            let mut taps44 = [size44; 4];
            if tapped {
                let len = len44 as f32;
                // 5, 7 and 10 ms at 44100 Hz and the taps' spread, as the binary has them.
                let a = f32::from_bits(0x435C_8001).ceil().max((1.0 - taps * f32::from_bits(0x4049_0FD8)) * len) as i32;
                let b = f32::from_bits(0x439A_599A).ceil().max((1.0 - taps * f32::from_bits(0x3FD9_38B4)) * len) as i32;
                let c = f32::from_bits(0x43DC_8001).ceil().max((1.0 - taps * f32::from_bits(0x3F76_978D)) * len) as i32;
                let mut sorted = [a, b, c, len44];
                sorted.sort_unstable();
                taps44 = sorted.map(|t| t.min(size44));
            }
            let taps = taps44.map(|t| scaled(t.max(1) as f32, rate).clamp(1, size));
            let filter = matches!(kind, LineKind::Filtered | LineKind::FilteredTaps).then(|| {
                let mut chain = Chain::new(&filter, rate, 1);
                if let Some(last) = chain.sections.last_mut() {
                    last.gain = afb;
                }
                chain
            });
            let wander = (depth > 0.0).then(|| {
                let depth = depth.min(100.0) * 0.001;
                let mod_rate = if 0.01 > mod_rate { 0.01 } else { mod_rate.min(10.0) };
                let seconds = size44 as f32 * 2.267_573_7e-5;
                let frac = (depth / seconds).clamp(0.01, 0.99);
                let period = scaled((mod_rate * seconds * RATE44) as i32 as f32, rate);
                Wander { shortest: scaled(((1.0 - frac) * size44 as f32) as i32 as f32, rate).clamp(1, size), period, counter: period, step: 1.0 / (mod_rate * seconds * 0.5).min(0.02), fade: None }
            });
            lines.push(Line { kind, ring: Ring::new(size), gain: comp * g, feedback: afb, taps, filter, wander });
        }
        let output = (filter.enabled && !parallel).then(|| Chain::new(&filter, rate, channels));
        Ok(Self { lines: vec![lines; channels], output, rng: seed | 1 })
    }

    /// xorshift64*: an integer in `lo..=hi` (vmix's `RandomInt`).
    fn random(rng: &mut u64, lo: usize, hi: usize) -> usize {
        *rng ^= *rng >> 12;
        *rng ^= *rng << 25;
        *rng ^= *rng >> 27;
        let r = rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32;
        lo + (r as usize) % (hi.saturating_sub(lo) + 1)
    }

    pub fn process(&mut self, io: &mut [Vec<f32>]) {
        for (c, buf) in io.iter_mut().enumerate() {
            let Some(lines) = self.lines.get_mut(c) else { continue };
            for x in buf.iter_mut() {
                let mut sum = 0.0;
                for line in lines.iter_mut() {
                    sum += line.run(*x);
                    let size = line.ring.buf.len();
                    if let Some(w) = line.wander.as_mut() {
                        if let Some((to, pos)) = w.fade {
                            let pos = pos + w.step;
                            if pos >= 1.0 {
                                w.fade = None;
                                line.taps[0] = to;
                            } else {
                                w.fade = Some((to, pos));
                            }
                        }
                        if w.period != 0 {
                            if w.counter == 0 {
                                w.counter = w.period;
                                w.fade = Some((Self::random(&mut self.rng, w.shortest, size), 0.0));
                            } else {
                                w.counter -= 1;
                            }
                        }
                    }
                }
                *x = match self.output.as_mut() {
                    Some(f) => f.run(c, sum),
                    None => sum,
                };
            }
        }
    }
}

/// One stage of the freeverb's banks: a line fed back to itself a block late through its
/// filter.
#[derive(Debug, Clone)]
struct Comb {
    ring: Ring,
    /// Frames back the line is read, a block short of its length.
    read: f32,
    filter: Biquad,
    /// The filtered output of the last block, fed back.
    late: Ring,
}

impl Comb {
    /// A line of `ms` (vmix reads `ceil(ms·44.1)` frames through `0x333c30`'s fraction).
    fn new(ms: f32, filter: Biquad, rate: f32) -> Self {
        let len44 = (ms * 0.001 * RATE44).ceil() as i32;
        let d = (len44 as f32 / RATE44 * 1000.0) * 0.001 * RATE44;
        let read = ((d - BLOCK44) * rate / RATE44).max(0.0);
        let block = scaled(BLOCK44, rate).max(1);
        Self { ring: Ring::new(read.ceil() as usize + 2), read, filter, late: Ring::new(block) }
    }

    /// `x` in, plus `feedback` × the output a block back; the output now.
    fn run(&mut self, x: f32, feedback: f32) -> f32 {
        let back = self.late.back(self.late.buf.len());
        self.ring.push(x + feedback * back);
        let y = self.filter.run(self.ring.back_frac(self.read + 1.0));
        self.late.push(y);
        y
    }
}

/// `CVMixFreeverbProcessor`: seven lines in parallel through a high shelf each, then four in
/// series through an all-pass each; the late part mixed against the early.
#[derive(Debug, Clone)]
pub struct Freeverb {
    room: f32,
    late: f32,
    /// Each channel's combs and all-passes.
    channels: Vec<(Vec<Comb>, Vec<Comb>)>,
}

/// The lines' lengths, ms (`0x472c4c`…), and the stereo spread (`0x472c38`).
const FREEVERB_COMBS: [f32; 7] = [179.055, 185.955, 171.465, 146.855, 155.94, 136.62, 128.34];
const FREEVERB_ALLPASSES: [f32; 4] = [25.875, 63.94, 50.715, 39.215];
const FREEVERB_SPREAD: f32 = 23.0;

impl Freeverb {
    pub fn new(desc: &Value, channels: usize, rate: f32) -> Result<Self, String> {
        let damp = float(desc, "m_flDamp")?;
        let width = float(desc, "m_flWidth")?.max(0.1);
        let half = damp * 0.5;
        let shelf_db = if 3.2e-5 >= half { -90.0 } else { 20.0 * half.log10() };
        let shelf = Biquad::new(Kind::HighShelf, shelf_db, 3200.0, 1.0, rate).ok_or("freeverb shelf")?;
        let all_pass = Biquad::new(Kind::AllPass, 0.0, 17494.0, 0.707, rate).ok_or("freeverb all-pass")?;
        let banks = (0..channels)
            .map(|c| {
                // The odd channels' lines are longer by the spread.
                let spread = if c % 2 == 1 { width * FREEVERB_SPREAD } else { 0.0 };
                let combs = FREEVERB_COMBS.iter().map(|&ms| Comb::new(ms + spread, shelf, rate)).collect();
                let all_passes = FREEVERB_ALLPASSES.iter().map(|&ms| Comb::new(ms + spread, all_pass, rate)).collect();
                (combs, all_passes)
            })
            .collect();
        Ok(Self { room: float(desc, "m_flRoomSize")? * 0.99, late: float(desc, "m_flLateReflections")?, channels: banks })
    }

    pub fn process(&mut self, io: &mut [Vec<f32>]) {
        for (buf, (combs, all_passes)) in io.iter_mut().zip(&mut self.channels) {
            for x in buf.iter_mut() {
                let early: f32 = combs.iter_mut().map(|c| c.run(*x, self.room * 0.84) * 0.2).sum();
                let mut y = early;
                let last = all_passes.len().saturating_sub(1);
                let mut late = 0.0;
                for (i, a) in all_passes.iter_mut().enumerate() {
                    let out = a.run(y, self.room * 0.25);
                    if i == last {
                        late = out;
                    }
                    y = out * 0.5;
                }
                *x = late * self.late * 3.0 + early * (1.0 - self.late) * 0.725;
            }
        }
    }
}

/// One all-pass of the plate: `v = x ∓ g·d`, the output `d ± g·v`.
#[derive(Debug, Clone)]
struct AllPass {
    ring: Ring,
}

impl AllPass {
    fn new(len: usize) -> Self {
        Self { ring: Ring::new(len) }
    }

    /// The diffusing all-pass (`0x34b310`), the line `offset` frames short.
    fn run(&mut self, x: f32, g: f32, offset: usize, inverted: bool) -> f32 {
        let n = self.ring.buf.len();
        let d = self.ring.back(n.saturating_sub(offset).max(1));
        if inverted {
            let v = x + g * d;
            self.ring.push(v);
            d - g * v
        } else {
            let v = x - g * d;
            self.ring.push(v);
            g * v + d
        }
    }
}

/// `CVMixPlateReverbProcessor`: Dattorro's plate (its lengths at 29761 Hz), a block-wise
/// tank, its output tapped where vmix taps it.
#[derive(Debug, Clone)]
pub struct Plate {
    prefilter: f32,
    input: [f32; 2],
    decay: f32,
    damp: f32,
    feedback: [f32; 2],
    /// Frames of a block; the modulation's depth (frames, half the swing) and its phase a
    /// block (a swing a second: 2π over 86.13 blocks of 512 at 44100 Hz).
    block: usize,
    depth: f32,
    lfo: f64,
    channels: Vec<PlateTank>,
    lengths: PlateLengths,
}

#[derive(Debug, Clone, Copy)]
struct PlateLengths {
    /// The tank's delays: each half's line and the line that crosses to the other half.
    d1: usize,
    d2: usize,
    d3: usize,
    d4: usize,
    /// The taps of the lines read at the block's start (`ms` 0: the ring's whole length).
    t1: usize,
    t2: usize,
    t4: usize,
    /// The all-passes' taps (their length, a block short).
    a1: usize,
    a2: usize,
}

#[derive(Debug, Clone)]
struct PlateTank {
    bandwidth: f32,
    input: [AllPass; 4],
    mod1: AllPass,
    mod2: AllPass,
    d1: Ring,
    d2: Ring,
    d3: Ring,
    d4: Ring,
    ap1: AllPass,
    ap2: AllPass,
    damp: [f32; 2],
    /// Frames into the block, and blocks played (the modulation's clock).
    frame: usize,
    blocks: u64,
    offset: usize,
}

/// Dattorro's lengths (frames at 29761 Hz).
const PLATE_RATE: f32 = 29761.0;

impl Plate {
    pub fn new(desc: &Value, channels: usize, rate: f32) -> Result<Self, String> {
        let p = |key: &str| float(desc, key).map(|v| v.clamp(0.01, 0.995));
        let r = rate / PLATE_RATE;
        let excursion = 16.0 * rate / RATE44;
        let line = |n: f32| (r * n).floor() as usize;
        let ap = |n: f32| (r * n).floor() as usize + 1;
        let block = scaled(BLOCK44, rate).max(1);
        // The output taps read a ring a block short of its whole length (blocks of 512 at
        // 44100 Hz holding the line).
        let tap = |n: f32| {
            let len44 = ((RATE44 / PLATE_RATE) * n).floor() as usize;
            let blocks = (len44 + 1023) >> 9;
            scaled((blocks * 512 - 512) as f32, rate).max(1)
        };
        let lengths = PlateLengths {
            d1: line(4453.0),
            d2: line(4217.0),
            d3: line(3720.0),
            d4: line(3163.0),
            t1: tap(4453.0),
            t2: tap(4217.0),
            t4: tap(3163.0),
            a1: ap(1800.0).saturating_sub(block).max(1),
            a2: ap(2656.0).saturating_sub(block).max(1),
        };
        let ring = |len: usize, t: usize| Ring::new(len.max(t) + 1);
        let tank = PlateTank {
            bandwidth: 0.0,
            input: [AllPass::new(ap(142.0)), AllPass::new(ap(107.0)), AllPass::new(ap(379.0)), AllPass::new(ap(277.0))],
            mod1: AllPass::new((r * 672.0 + excursion).floor() as usize + 1),
            mod2: AllPass::new((r * 908.0 + excursion).floor() as usize + 1),
            d1: ring(lengths.d1, lengths.t1),
            d2: ring(lengths.d2, lengths.t2),
            d3: ring(lengths.d3, 0),
            d4: ring(lengths.d4, lengths.t4),
            ap1: AllPass::new(ap(1800.0)),
            ap2: AllPass::new(ap(2656.0)),
            damp: [0.0; 2],
            frame: 0,
            blocks: 0,
            offset: 0,
        };
        Ok(Self {
            prefilter: p("m_flPrefilter")?,
            input: [p("m_flInputDiffusion1")?, p("m_flInputDiffusion2")?],
            decay: p("m_flDecay")?,
            damp: p("m_flDamp")?,
            feedback: [p("m_flFeedbackDiffusion1")?, p("m_flFeedbackDiffusion2")?],
            block,
            depth: 8.0 * rate / RATE44,
            lfo: std::f64::consts::TAU * block as f64 / f64::from(rate),
            channels: vec![tank; channels],
            lengths,
        })
    }

    pub fn process(&mut self, io: &mut [Vec<f32>]) {
        let l = self.lengths;
        let (block, depth, lfo) = (self.block, self.depth, self.lfo);
        for (buf, t) in io.iter_mut().zip(&mut self.channels) {
            for x in buf.iter_mut() {
                if t.frame == 0 {
                    // A block's offset of the modulated all-passes, a swing a second.
                    t.blocks += 1;
                    let phase = lfo * t.blocks as f64;
                    t.offset = ((phase.sin() as f32 + 1.0) * depth).floor().max(0.0) as usize;
                }
                t.frame = (t.frame + 1) % block;
                t.bandwidth = self.prefilter * (*x * 0.5) + (1.0 - self.prefilter) * t.bandwidth;
                let mut u = t.bandwidth;
                for (i, a) in t.input.iter_mut().enumerate() {
                    u = a.run(u, self.input[i / 2], 0, false);
                }
                let a_in = u + self.decay * t.d4.back(l.d4.max(1));
                let b_in = u + self.decay * t.d3.back(l.d3.max(1));
                // The first half.
                let y = t.mod1.run(a_in, self.feedback[0], t.offset, true);
                t.d1.push(y);
                let a = t.d1.back(l.d1.saturating_sub(block) + 1);
                t.damp[0] = self.damp * a + (1.0 - self.damp) * t.damp[0];
                let y = t.ap1.run(self.decay * t.damp[0], self.feedback[0], 0, false);
                t.d3.push(y);
                // The second half.
                let y = t.mod2.run(b_in, self.feedback[1], t.offset, true);
                t.d2.push(y);
                let b = t.d2.back(l.d2.saturating_sub(block) + 1);
                t.damp[1] = self.damp * b + (1.0 - self.damp) * t.damp[1];
                let y = t.ap2.run(self.decay * t.damp[1], self.feedback[1], 0, false);
                t.d4.push(y);
                let d2 = t.d2.back(l.t2 + 1);
                *x = 0.6 * d2 + 0.6 * d2 - 0.6 * t.ap2.ring.back(l.a2 + 1) + 0.6 * t.d4.back(l.t4 + 1) - 0.6 * t.d1.back(l.t1 + 1) - 0.6 * t.ap1.ring.back(l.a1 + 1);
            }
        }
    }
}

