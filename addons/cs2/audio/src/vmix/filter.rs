//! vmix's filters (`soundsystem.dll`): the trapezoidal state-variable sections its filter, EQ
//! and reverb processors run (designed at `0x331360`/`0x331640`, chained by slope at
//! `0x330c40`), and the cookbook biquad its delay and freeverb use (`0x330f40`).

use std::f64::consts::PI;

use cs2_assets::kv3::Value;

/// `m_nFilterType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    LowPass,
    HighPass,
    BandPass,
    Notch,
    Peaking,
    LowShelf,
    HighShelf,
    AllPass,
    Pass,
}

impl Kind {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "FILTER_LOWPASS" => Kind::LowPass,
            "FILTER_HIGHPASS" => Kind::HighPass,
            "FILTER_BANDPASS" => Kind::BandPass,
            "FILTER_NOTCH" => Kind::Notch,
            "FILTER_PEAKING_EQ" => Kind::Peaking,
            "FILTER_LOW_SHELF" => Kind::LowShelf,
            "FILTER_HIGH_SHELF" => Kind::HighShelf,
            "FILTER_ALLPASS" => Kind::AllPass,
            "FILTER_PASSTHROUGH" => Kind::Pass,
            _ => return None,
        })
    }
}

/// `VMixFilterDesc_t`. `slope` is `m_nFilterSlope`'s value: 0–3 one-pole 6–24 dB, 4–7 12–48 dB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Desc {
    pub kind: Kind,
    pub slope: u8,
    pub gain_db: f32,
    pub cutoff: f32,
    pub q: f32,
    pub enabled: bool,
}

impl Desc {
    /// A filter description (`m_fldbGain`, `m_flCutoffFreq`, `m_flQ`, `m_nFilterType`,
    /// `m_nFilterSlope`, `m_bEnabled`).
    pub fn parse(v: &Value) -> Result<Self, String> {
        let kind = v.str("m_nFilterType").and_then(Kind::parse).ok_or_else(|| format!("filter type {:?}", v.str("m_nFilterType")))?;
        let slope = match v.str("m_nFilterSlope") {
            Some("FILTER_SLOPE_1POLE_6dB") => 0,
            Some("FILTER_SLOPE_1POLE_12dB") => 1,
            Some("FILTER_SLOPE_1POLE_18dB") => 2,
            Some("FILTER_SLOPE_1POLE_24dB") => 3,
            Some("FILTER_SLOPE_12dB") => 4,
            Some("FILTER_SLOPE_24dB") => 5,
            Some("FILTER_SLOPE_36dB") => 6,
            Some("FILTER_SLOPE_48dB") => 7,
            other => return Err(format!("filter slope {other:?}")),
        };
        let float = |key: &str| v.float(key).map(|f| f as f32).ok_or_else(|| format!("filter without {key}"));
        Ok(Self { kind, slope, gain_db: float("m_fldbGain")?, cutoff: float("m_flCutoffFreq")?, q: float("m_flQ")?, enabled: v.get("m_bEnabled").and_then(Value::as_bool).unwrap_or(true) })
    }
}

/// One state-variable section: `hp = a·x' − d·s1`, `bp = s1 + b·x' − e·s1`,
/// `lp = s2 + c·x' + b·s1` (`x' = x − s2`), mixed by `m` and scaled by `gain`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Section {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    m: [f32; 3],
    pub gain: f32,
}

impl Section {
    /// A section of `kind` at `cutoff` Hz with quality `q` (a shelf's slope), `gain_db` for the
    /// peak and the shelves; a one-pole low or high pass when `one_pole`.
    pub fn new(kind: Kind, gain_db: f32, cutoff: f32, q: f32, rate: f32, one_pole: bool) -> Self {
        let mut g = (PI * f64::from(cutoff) / f64::from(rate)).tan();
        let mut k = 1.0 / f64::from(q.max(0.01));
        let amp = 10f64.powf(f64::from(gain_db) / 40.0);
        let slope = f64::from(q.clamp(0.01, 3.0));
        let shelf = ((1.0 / slope - 1.0) * (amp + 1.0 / amp) + 2.0).max(1e-4).sqrt();
        let m = match kind {
            Kind::HighPass => [1.0, 0.0, 0.0],
            Kind::BandPass => [0.0, 1.0, 0.0],
            Kind::Notch => [1.0, 0.0, 1.0],
            Kind::Peaking => {
                let m1 = amp * k;
                k /= amp;
                [1.0, m1, 1.0]
            }
            Kind::LowShelf => {
                k = shelf;
                g /= amp.sqrt();
                [1.0, shelf * amp, amp * amp]
            }
            Kind::HighShelf => {
                k = shelf;
                g /= amp.sqrt();
                [amp * amp, shelf * amp, 1.0]
            }
            // The all-pass and the pass-through fall to the low pass in the design's switch.
            Kind::LowPass | Kind::AllPass | Kind::Pass => [0.0, 0.0, 1.0],
        };
        let m = m.map(|v| v as f32);
        if one_pole {
            let big = g / (1.0 + g);
            return Self { a: (1.0 - big) as f32, b: 0.0, c: big as f32, d: 0.0, e: 0.0, m, gain: 1.0 };
        }
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        Self { a: a1 as f32, b: a2 as f32, c: (g * a2) as f32, d: (a1 * (g + k)) as f32, e: (a1 * (g + k) * g) as f32, m, gain: 1.0 }
    }

    /// One sample through the section with state `s`.
    pub fn run(&self, s: &mut [f32; 2], x: f32) -> f32 {
        let xd = x - s[1];
        let v1 = self.b * xd - self.e * s[0];
        let v2 = self.c * xd + self.b * s[0];
        let hp = self.a * xd - self.d * s[0];
        let bp = v1 + s[0];
        let lp = v2 + s[1];
        s[0] += 2.0 * v1;
        s[1] += 2.0 * v2;
        self.gain * (self.m[0] * hp + self.m[1] * bp + self.m[2] * lp)
    }
}

/// The section qualities of a Butterworth cascade of 1–4 sections (`0x51c458`…).
const BUTTERWORTH: [&[f32]; 4] = [&[0.707_106_77], &[0.541_196_1, 1.306_563], &[0.517_638_1, 0.707_106_77, 1.931_851_7], &[0.509_795_6, 0.601_344_9, 0.899_976_2, 2.562_915_3]];

/// A filter's cascade, with each channel's state.
#[derive(Debug, Clone)]
pub struct Chain {
    pub sections: Vec<Section>,
    state: Vec<[f32; 2]>,
}

impl Chain {
    /// `desc`'s sections at `rate` (`0x330c40`): a one-pole low or high pass of one to four
    /// poles, a Butterworth low, high or band pass of one to four sections whose last takes the
    /// desc's Q (× √2), any other kind one section; `channels` of state.
    pub fn new(desc: &Desc, rate: f32, channels: usize) -> Self {
        let mut slope = desc.slope;
        let mut q = desc.q;
        let mut one_pole = false;
        if slope < 4 {
            q = 0.707_106_77;
            if matches!(desc.kind, Kind::LowPass | Kind::HighPass) {
                one_pole = true;
            } else {
                slope = if slope <= 1 { 4 } else { 5 };
            }
        }
        let sections: Vec<Section> = if matches!(desc.kind, Kind::LowPass | Kind::HighPass | Kind::BandPass) {
            // One-pole slopes count their poles; the others their sections from 12 dB.
            let count = if one_pole { usize::from(slope) + 1 } else { usize::from(slope - 3) };
            let qs = BUTTERWORTH[count.clamp(1, 4) - 1];
            let last = qs.len() - 1;
            qs.iter().enumerate().map(|(i, &sq)| Section::new(desc.kind, desc.gain_db, desc.cutoff, if i == last { sq * q * std::f32::consts::SQRT_2 } else { sq }, rate, one_pole)).collect()
        } else {
            vec![Section::new(desc.kind, desc.gain_db, desc.cutoff, q, rate, false)]
        };
        let state = vec![[0.0; 2]; sections.len() * channels];
        Self { sections, state }
    }

    /// Sections given as they are, `channels` of state.
    pub fn of(sections: Vec<Section>, channels: usize) -> Self {
        let state = vec![[0.0; 2]; sections.len() * channels];
        Self { sections, state }
    }

    /// One sample of channel `c` through every section.
    pub fn run(&mut self, c: usize, x: f32) -> f32 {
        let n = self.sections.len();
        let state = &mut self.state[c * n..(c + 1) * n];
        self.sections.iter().zip(state).fold(x, |y, (s, st)| s.run(st, y))
    }
}

/// The cookbook biquad of vmix's delay and freeverb, transposed direct form II, one channel.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    /// `kind` at `cutoff` Hz (`0x330f40`); `None` for the kinds the shipped graphs do not use
    /// (whose coefficients were not taken from the binary). The all-pass is a first-order one.
    pub fn new(kind: Kind, gain_db: f32, cutoff: f32, q: f32, rate: f32) -> Option<Self> {
        let q = q.max(0.01);
        let w = cutoff * std::f32::consts::TAU / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        let (b, a0, a1, a2) = match kind {
            Kind::LowPass => ([(1.0 - cos) * 0.5, 1.0 - cos, (1.0 - cos) * 0.5], 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            Kind::HighShelf => {
                let amp = 10f32.powf(gain_db / 40.0);
                // The shelf's slope from Q: √(A²(1/S − 1) + 2A)·sin w.
                let beta = (amp * amp * (1.0 / q - 1.0) + 2.0 * amp).max(0.0).sqrt() * sin;
                (
                    [amp * ((amp + 1.0) + (amp - 1.0) * cos + beta), -2.0 * amp * ((amp - 1.0) + (amp + 1.0) * cos), amp * ((amp + 1.0) + (amp - 1.0) * cos - beta)],
                    (amp + 1.0) - (amp - 1.0) * cos + beta,
                    2.0 * ((amp - 1.0) - (amp + 1.0) * cos),
                    (amp + 1.0) - (amp - 1.0) * cos - beta,
                )
            }
            Kind::AllPass => {
                let c = (1.0 - cutoff.max(175.0) / rate) * 1.99 - 1.0;
                ([c, -1.0, 0.0], 1.0, -c, 0.0)
            }
            _ => return None,
        };
        Some(Self { b: b.map(|v| v / a0), a: [a1 / a0, a2 / a0], z: [0.0; 2] })
    }

    pub fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The response of a chain to a sine at `f` Hz, dB, from its RMS once it settles.
    fn response(chain: &mut Chain, f: f32, rate: f32) -> f32 {
        let n = rate as usize;
        let mut sum = 0f64;
        for i in 0..n {
            let y = chain.run(0, (std::f64::consts::TAU * f64::from(f) * i as f64 / f64::from(rate)).sin() as f32);
            if i >= n / 2 {
                sum += f64::from(y) * f64::from(y);
            }
        }
        (10.0 * (2.0 * sum / (n / 2) as f64).log10()) as f32
    }

    fn desc(kind: Kind, slope: u8, gain_db: f32, cutoff: f32, q: f32) -> Desc {
        Desc { kind, slope, gain_db, cutoff, q, enabled: true }
    }

    /// A 12 dB low pass is −3 dB at its cutoff, a 48 dB one falls four times as steeply, a
    /// one-pole one by 6 dB an octave; shelves and a peak reach their gain.
    #[test]
    fn sections() {
        let rate = 48000.0;
        let mut lp12 = Chain::new(&desc(Kind::LowPass, 4, 0.0, 1000.0, 0.707), rate, 1);
        assert!((response(&mut lp12, 1000.0, rate) + 3.0).abs() < 0.3);
        assert!(response(&mut lp12, 100.0, rate).abs() < 0.1);
        let mut lp48 = Chain::new(&desc(Kind::LowPass, 7, 0.0, 1000.0, 0.707), rate, 1);
        let at = response(&mut lp48, 2000.0, rate);
        assert!(at < -46.0 && at > -50.0, "{at}");
        let mut one = Chain::new(&desc(Kind::LowPass, 0, 0.0, 1000.0, 3.0), rate, 1);
        let (a, b) = (response(&mut one, 2000.0, rate), response(&mut one, 4000.0, rate));
        assert!((a - b - 6.0).abs() < 1.5, "{a} {b}");
        let mut low = Chain::new(&desc(Kind::LowShelf, 4, -30.0, 224.55, 1.034), rate, 1);
        let bass = response(&mut low, 20.0, rate);
        let mut low = Chain::new(&desc(Kind::LowShelf, 4, -30.0, 224.55, 1.034), rate, 1);
        let treble = response(&mut low, 8000.0, rate);
        assert!((bass + 30.0).abs() < 1.0 && treble.abs() < 0.2, "{bass} {treble}");
        let mut high = Chain::new(&desc(Kind::HighShelf, 4, -21.35, 5832.68, 1.0), rate, 1);
        assert!((response(&mut high, 20000.0, rate) + 21.35).abs() < 1.5);
        let mut peak = Chain::new(&desc(Kind::Peaking, 4, -2.83, 1374.38, 1.667), rate, 1);
        assert!((response(&mut peak, 1374.38, rate) + 2.83).abs() < 0.1);
    }

    /// The first-order all-pass passes every frequency at unity.
    #[test]
    fn all_pass() {
        let rate = 48000.0;
        for f in [100.0, 2000.0, 15000.0] {
            let mut ap = Biquad::new(Kind::AllPass, 0.0, 17494.0, 0.707, rate).unwrap_or_default();
            let mut peak = 0f32;
            for i in 0..24000 {
                let y = ap.run((std::f32::consts::TAU * f * i as f32 / rate).sin());
                if i > 12000 {
                    peak = peak.max(y.abs());
                }
            }
            assert!((peak - 1.0).abs() < 0.01, "{f}: {peak}");
        }
    }
}
