//! vmix's compressor (`CDynamicsCompressorAudioProcessor`, `soundsystem.dll`): the level of the
//! input or of a side chain (the louder channel), followed as a peak (`0x357680`) or as a mean
//! square (`0x357950`) over `m_flRMSTimeMS`, through a knee (`0x357be0`) to a gain that moves
//! every four frames by the attack or the release (`0x3573f0`), the frames between
//! interpolated, applied with the wet mix and the output gain (`0x34cc60`).

use cs2_assets::kv3::Value;

/// `ln(0.001)`: the coefficients reach −60 dB over their time (`0x15040`).
const LN_MILLI: f32 = -6.907_755;

#[derive(Debug, Clone)]
pub struct Compressor {
    output_gain: f32,
    wet: f32,
    peak_mode: bool,
    threshold: f32,
    knee: f32,
    /// `1/ratio − 1`.
    slope: f32,
    /// The level follower: the mean square's coefficient, the peak's rise and fall.
    mean: f32,
    rise: f32,
    fall: f32,
    /// The gain's attack and release, every four frames.
    attack: f32,
    release: f32,
    level: f32,
    gain: f32,
    /// The gain of each frame of the block.
    gains: Vec<f32>,
    /// A side chain's level for the next block, when one was generated.
    side: Option<Vec<f32>>,
}

fn coefficient(frames: f32) -> f32 {
    (LN_MILLI / frames).exp().clamp(0.0, 1.0)
}

impl Compressor {
    pub fn new(desc: &Value, rate: f32) -> Result<Self, String> {
        let f = |key: &str| desc.float(key).map(|v| v as f32).ok_or_else(|| format!("compressor without {key}"));
        let flag = |key: &str| desc.get(key).and_then(Value::as_bool).unwrap_or(false);
        if flag("m_bAutoMakeupGain") {
            return Err("auto makeup gain (not taken from the binary)".to_owned());
        }
        if f("m_flSCHighPassFreq")? > 1.0 {
            return Err("a side chain high pass (not taken from the binary)".to_owned());
        }
        let ratio = f("m_flCompressionRatio")?;
        let rms = f("m_flRMSTimeMS")? * 0.001;
        let out_db = f("m_fldbOutputGain")?;
        Ok(Self {
            output_gain: if out_db <= -90.0 { 0.0 } else { 10f32.powf(out_db * 0.05) },
            wet: f("m_flWetMix")?,
            peak_mode: flag("m_bPeakMode"),
            threshold: f("m_fldbCompressionThreshold")?,
            knee: f("m_fldbKneeWidth")?,
            slope: if ratio < 40.0 && ratio > 0.0 { 1.0 / ratio - 1.0 } else { -1.0 },
            mean: coefficient(rms * rate),
            rise: (LN_MILLI / (rms * 0.02 * rate)).exp(),
            fall: (LN_MILLI / (rms * rate)).exp(),
            attack: coefficient(f("m_flAttackTimeMS")? * 0.001 * rate / 4.0),
            release: coefficient(f("m_flReleaseTimeMS")? * 0.001 * rate / 4.0),
            level: 0.0,
            gain: 1.0,
            gains: Vec::new(),
            side: None,
        })
    }

    /// The gain reduction (dB, ≤ 0) at `db`: none under the knee, a quadratic over the knee
    /// (threshold ± width), the ratio's slope above.
    fn curve(&self, db: f32) -> f32 {
        if self.knee > 0.0 {
            let start = self.threshold - self.knee;
            if db <= start {
                0.0
            } else if db < self.threshold + self.knee {
                let d = db - start;
                self.slope / (4.0 * self.knee) * d * d
            } else {
                self.slope * self.knee + self.slope * (db - (self.threshold + self.knee))
            }
        } else if db <= self.threshold {
            0.0
        } else {
            self.slope * (db - self.threshold)
        }
    }

    /// The gains of a block from the levels `levels` (the louder channel's magnitude a frame).
    fn follow(&mut self, levels: &[f32]) {
        self.gains.clear();
        for group in levels.chunks(4) {
            let db = if self.peak_mode {
                for &x in group {
                    self.level = if x > self.level { x + (self.level - x) * self.rise } else { self.level * self.fall };
                }
                if 3.2e-5 >= self.level { -90.0 } else { 20.0 * self.level.log10() }
            } else {
                for &x in group {
                    self.level = self.mean * self.level + (1.0 - self.mean) * x * x;
                }
                if 1.024e-9 >= self.level { -90.0 } else { 10.0 * self.level.log10() }
            };
            let reduction = self.curve(db);
            let target = if -90.0 >= reduction { 0.0 } else { 10f32.powf(reduction * 0.05) };
            let k = if self.gain > target { self.attack } else { self.release };
            let from = self.gain;
            self.gain = target + (self.gain - target) * k;
            let n = group.len() as f32;
            self.gains.extend((1..=group.len()).map(|i| from + (self.gain - from) * i as f32 / n));
        }
    }

    /// The levels of `channels` for the next block's gain (`CMD_SUBMIX_GENERATE_SIDECHAIN`).
    pub fn side_chain(&mut self, channels: &[Vec<f32>]) {
        self.side = Some(levels(channels));
    }

    pub fn process(&mut self, io: &mut [Vec<f32>]) {
        let levels = self.side.take().unwrap_or_else(|| levels(io));
        self.follow(&levels);
        let dry = 1.0 - self.wet;
        let wet = self.wet * self.output_gain;
        for buf in io.iter_mut() {
            for (x, g) in buf.iter_mut().zip(&self.gains) {
                *x *= dry + wet * g;
            }
        }
    }
}

/// The louder channel's magnitude, frame by frame.
fn levels(channels: &[Vec<f32>]) -> Vec<f32> {
    let n = channels.first().map_or(0, Vec::len);
    (0..n).map(|i| channels.iter().map(|c| c[i].abs()).fold(0.0, f32::max)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glue() -> Compressor {
        let desc = cs2_assets::kv3::Value::Object(
            [
                ("m_fldbOutputGain", 0.0),
                ("m_fldbCompressionThreshold", -6.0),
                ("m_fldbKneeWidth", 3.125),
                ("m_flCompressionRatio", 40.0),
                ("m_flAttackTimeMS", 4.0),
                ("m_flReleaseTimeMS", 458.0),
                ("m_flRMSTimeMS", 300.0),
                ("m_flWetMix", 1.0),
                ("m_flSCHighPassFreq", 0.0),
            ]
            .iter()
            .map(|&(k, v)| (k.to_owned(), Value::Float(v)))
            .chain([("m_bPeakMode".to_owned(), Value::Bool(true)), ("m_bAutoMakeupGain".to_owned(), Value::Bool(false))])
            .collect(),
        );
        Compressor::new(&desc, 48000.0).unwrap_or_else(|e| panic!("{e}"))
    }

    /// `FinalMixGlue` leaves a quiet mix alone and holds a loud one at its threshold (40:1
    /// counts as a limiter: no slope above the knee).
    #[test]
    fn holds_the_threshold() {
        let mut c = glue();
        let mut quiet = vec![vec![0.1; 256]; 2];
        for _ in 0..200 {
            quiet = vec![vec![0.1; 256]; 2];
            c.process(&mut quiet);
        }
        assert!((quiet[0][255] - 0.1).abs() < 1e-4);
        let mut loud = vec![vec![2.0; 256]; 2];
        for _ in 0..400 {
            loud = vec![vec![2.0; 256]; 2];
            c.process(&mut loud);
        }
        let db = 20.0 * loud[1][255].log10();
        assert!(db > -6.5 && db < -5.5, "{db}");
    }
}
