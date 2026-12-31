//! Sounds: compiled `.vsnd_c` audio decoded to 16-bit PCM, sound event curves evaluated as
//! soundsystem.dll's `CPiecewiseCurve`, and `.vsndevts` sound events with their `base` chains.

use std::collections::HashMap;

use nanomp3_core::{Decoder, MAX_SAMPLES_PER_FRAME};

use crate::error::{Reader, Result, malformed, slice};
use crate::kv3::{self, Value};
use crate::{Error, Resource, Vpk};

/// Input bytes handed to the MP3 decoder at once (several frames, so frames are recognised).
const DECODE_WINDOW: usize = 16 * 1024;

/// A decoded `.vsnd`: 16-bit samples interleaved by channel.
#[derive(Debug, Clone, PartialEq)]
pub struct Pcm {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<i16>,
    /// The frame a looped sound restarts at; `None` for a one-shot.
    pub loop_start: Option<usize>,
}

impl Pcm {
    /// Samples per channel.
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels.max(1))
    }
}

/// The audio stream's encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Pcm16,
    /// Unsigned, 128 the middle.
    Pcm8,
    Mp3,
}

/// What a `.vsnd_c` declares about its audio.
#[derive(Debug, Clone, Copy)]
struct Header {
    rate: u32,
    channels: u16,
    format: Format,
    loop_start: Option<usize>,
    frames: usize,
    /// Audio bytes after the resource header.
    size: usize,
}

/// A compiled `.vsnd_c` decoded (a `CTRL` `CVoiceContainerDefault` or the older 48-byte `DATA`) to 16 bits.
pub fn decode_vsnd(res: &Resource) -> Result<Pcm> {
    let header = match (res.data(b"CTRL"), res.data(b"DATA")) {
        (Some(ctrl), _) => ctrl_header(&kv3::parse(ctrl)?)?,
        (None, Some(data)) if data.len() == 48 => data_header(data)?,
        (None, Some(data)) => return Err(malformed("vsnd", format!("DATA of {} bytes and no CTRL", data.len()))),
        (None, None) => return Err(malformed("vsnd", "no CTRL or DATA block")),
    };
    let start = Reader::new(res.bytes(), "vsnd").u32()? as usize;
    decode_audio(&header, slice(res.bytes(), start, header.size, "vsnd audio")?)
}

/// The newer layout: `CTRL`'s `m_vSound` of a `CVoiceContainerDefault`.
fn ctrl_header(ctrl: &Value) -> Result<Header> {
    let class = ctrl.str("_class").unwrap_or("");
    if class != "CVoiceContainerDefault" {
        return Err(Error::Unsupported(format!("vsnd container {class:?}")));
    }
    let s = ctrl.get("m_vSound").ok_or_else(|| malformed("vsnd", "no m_vSound"))?;
    let format = match s.str("m_nFormat") {
        Some("PCM16") => Format::Pcm16,
        Some("PCM8") => Format::Pcm8,
        Some("MP3") => Format::Mp3,
        other => return Err(Error::Unsupported(format!("vsnd format {other:?}"))),
    };
    Ok(Header {
        rate: field(s, "m_nRate")?,
        channels: field(s, "m_nChannels")?,
        format,
        loop_start: usize::try_from(field::<i64>(s, "m_nLoopStart")?).ok(),
        frames: field(s, "m_nSampleCount")?,
        size: field(s, "m_nStreamingSize")?,
    })
}

/// `m_vSound`'s integer `key`, in range for `T`.
fn field<T: TryFrom<i64>>(s: &Value, key: &'static str) -> Result<T> {
    let v = s.int(key).ok_or_else(|| malformed("vsnd", format!("no {key}")))?;
    T::try_from(v).map_err(|_| malformed("vsnd", format!("{key} = {v}")))
}

/// The older layout: a 48-byte `DATA` of `rate | type << 16`, loop start, frames, duration, …, byte size.
fn data_header(data: &[u8]) -> Result<Header> {
    let mut r = Reader::new(data, "vsnd DATA");
    let rate_type = r.u32()?;
    let loop_start = r.u32()?;
    let frames = r.u32()?;
    r.seek(28)?;
    let size = r.u32()?;
    let kind = rate_type >> 16;
    let format = match kind & 0xFF {
        0 => Format::Pcm16,
        1 => Format::Pcm8,
        2 => Format::Mp3,
        _ => return Err(Error::Unsupported(format!("vsnd type {kind:#x}"))),
    };
    Ok(Header {
        rate: rate_type & 0xFFFF,
        channels: (kind >> 8) as u16,
        format,
        loop_start: (loop_start != u32::MAX).then_some(loop_start as usize),
        frames: frames as usize,
        size: size as usize,
    })
}

/// `audio` (exactly the declared bytes) decoded as `header` describes.
fn decode_audio(header: &Header, audio: &[u8]) -> Result<Pcm> {
    if header.channels == 0 {
        return Err(malformed("vsnd", "0 channels"));
    }
    let channels = usize::from(header.channels);
    let samples = match header.format {
        Format::Pcm16 => {
            let n = header.frames.checked_mul(channels * 2).ok_or_else(|| malformed("vsnd", "frame count"))?;
            let bytes = slice(audio, 0, n, "vsnd PCM16")?;
            bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
        }
        Format::Pcm8 => {
            let n = header.frames.checked_mul(channels).ok_or_else(|| malformed("vsnd", "frame count"))?;
            slice(audio, 0, n, "vsnd PCM8")?.iter().map(|&b| (i16::from(b) - 128) << 8).collect()
        }
        Format::Mp3 => {
            let mut samples = decode_mp3(audio, channels)?;
            samples.truncate(header.frames.saturating_mul(channels));
            // They are kept as long as the game runs: without the room they grew into.
            samples.shrink_to_fit();
            samples
        }
    };
    Ok(Pcm { rate: header.rate, channels: header.channels, samples, loop_start: header.loop_start })
}

/// The size of a leading ID3v2 tag.
fn id3v2_len(d: &[u8]) -> usize {
    if d.len() >= 10 && &d[..3] == b"ID3" {
        let size = d[6..10].iter().fold(0usize, |a, &b| (a << 7) | usize::from(b & 0x7F));
        let footer = if d[5] & 0x10 != 0 { 10 } else { 0 };
        (10 + size + footer).min(d.len())
    } else {
        0
    }
}

/// A whole MP3 stream as 16-bit samples interleaved over `channels`.
fn decode_mp3(data: &[u8], channels: usize) -> Result<Vec<i16>> {
    // A trailing ID3v1 tag would make the decoder drop the last frame (it is no frame header).
    let data = match data.len().checked_sub(128) {
        Some(tag) if data[tag..].starts_with(b"TAG") => &data[..tag],
        _ => data,
    };
    let mut decoder = Box::new(Decoder::new());
    let mut pcm = vec![0f32; MAX_SAMPLES_PER_FRAME];
    let mut out = Vec::new();
    let mut pos = id3v2_len(data);
    while pos < data.len() {
        let end = (pos + DECODE_WINDOW).min(data.len());
        let (used, r) = decoder.decode(&data[pos..end], &mut pcm);
        pos = if used == 0 { end } else { pos + used };
        let Ok(info) = r else { continue };
        let n = info.samples_produced;
        if n == 0 {
            continue;
        }
        if usize::from(info.channels.num()) != channels {
            return Err(malformed("vsnd MP3", format!("{} channels in a {channels}-channel sound", info.channels.num())));
        }
        out.extend(pcm[..n * channels].iter().map(|&v| (v * 32768.0).round().clamp(-32768.0, 32767.0) as i16));
    }
    if out.is_empty() {
        return Err(malformed("vsnd MP3", "no decodable frame"));
    }
    Ok(out)
}

/// `CPiecewiseCurve` knot interpolation modes (FREE, and unknown modes, keep the stored slope).
const LINEAR: i32 = 0;
const SPLINE: i32 = 1;
const FREE: i32 = 2;
const MIRROR: i32 = 3;
const SINE: i32 = 4;
const FLAT: i32 = 5;
/// SINE tangent numerators: entering a rise / a fall, leaving a rise / a fall.
const SINE_IN_RISE: f32 = -0.041_337_7;
const SINE_IN_FALL: f32 = -1.603_05;
const SINE_OUT_RISE: f32 = 1.603_05;
const SINE_OUT_FALL: f32 = 0.041_337_7;

/// One curve knot with its tangents.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Knot {
    x: f32,
    y: f32,
    slope_in: f32,
    slope_out: f32,
}

/// A sound event curve: `float6` knots `[x, y, slope_in, slope_out, mode_in, mode_out]`, evaluated as soundsystem.dll's `CPiecewiseCurve` does.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    /// At least two, x strictly increasing, tangents recomputed from the modes.
    knots: Vec<Knot>,
    y_min: f32,
    y_max: f32,
}

impl Curve {
    /// An array of at least two arrays of 6 numbers; else `None`.
    pub fn parse(v: &Value) -> Option<Curve> {
        let rows = v.as_array()?;
        let mut raw = Vec::with_capacity(rows.len());
        for row in rows {
            let row = row.as_array()?;
            if row.len() != 6 {
                return None;
            }
            let mut f = [0f32; 6];
            for (o, n) in f.iter_mut().zip(row) {
                *o = n.as_f64()? as f32;
            }
            raw.push(f);
        }
        if raw.len() < 2 {
            return None;
        }
        Some(Self::from_raw(raw))
    }

    /// A `CPiecewiseCurve` as other resources keep one (`m_spline`: its knots, their slopes
    /// worked out); `None` with less than two knots.
    pub fn from_spline(v: &Value) -> Option<Curve> {
        let raw: Vec<[f32; 6]> = v
            .array("m_spline")
            .iter()
            .map(|k| {
                let number = |key: &str| k.float(key).unwrap_or(0.0) as f32;
                [number("x"), number("y"), number("m_flSlopeIncoming"), number("m_flSlopeOutgoing"), FREE as f32, FREE as f32]
            })
            .collect();
        (raw.len() >= 2).then(|| Self::from_raw(raw))
    }

    /// Sorts, dedups and spaces the knots, then recomputes their tangents.
    fn from_raw(mut raw: Vec<[f32; 6]>) -> Curve {
        // Stable: of a repeated x the later knot comes last, and is the one kept.
        raw.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let mut sorted: Vec<[f32; 6]> = Vec::with_capacity(raw.len());
        for k in raw {
            match sorted.last_mut() {
                Some(last) if last[0] == k[0] => *last = k,
                _ => sorted.push(k),
            }
        }
        for i in 1..sorted.len() {
            sorted[i][0] = sorted[i][0].max(sorted[i - 1][0] + 1e-4);
        }
        let n = sorted.len();
        let mut knots = Vec::with_capacity(n);
        for i in 0..n {
            let [x, y, stored_in, stored_out, mode_in, mode_out] = sorted[i];
            let (mode_in, mode_out) = (mode_in as i32, mode_out as i32);
            let (dxp, dyp) = if i > 0 { (x - sorted[i - 1][0], y - sorted[i - 1][1]) } else { (0.0, 0.0) };
            let sp = if i > 0 { dyp / dxp } else { 0.0 };
            let (dxn, dyn_) = if i + 1 < n { (sorted[i + 1][0] - x, sorted[i + 1][1] - y) } else { (0.0, 0.0) };
            let sn = if i + 1 < n { dyn_ / dxn } else { 0.0 };
            let spline = if i == 0 {
                sn
            } else if i == n - 1 {
                sp
            } else {
                (sorted[i + 1][1] - sorted[i - 1][1]) / (sorted[i + 1][0] - sorted[i - 1][0])
            };
            let slope_in = match mode_in {
                LINEAR => sp,
                SPLINE => spline,
                MIRROR | FLAT => 0.0,
                SINE => {
                    let c = if dyp > 0.0 { SINE_IN_RISE } else { SINE_IN_FALL };
                    if dxp == 0.0 { c } else { c / dxp }
                }
                // FREE and unknown modes.
                _ => stored_in,
            };
            let slope_out = match mode_out {
                LINEAR => sn,
                SPLINE => spline,
                MIRROR => slope_in,
                SINE => {
                    let c = if dyn_ > 0.0 { SINE_OUT_RISE } else { SINE_OUT_FALL };
                    if dxn == 0.0 { c } else { c / dxn }
                }
                FLAT => 0.0,
                // FREE and unknown modes.
                _ => stored_out,
            };
            let slope_in = if mode_in == MIRROR { slope_out } else { slope_in };
            knots.push(Knot { x, y, slope_in, slope_out });
        }
        let y_min = knots.iter().map(|k| k.y).fold(f32::INFINITY, f32::min);
        let y_max = knots.iter().map(|k| k.y).fold(f32::NEG_INFINITY, f32::max);
        Curve { knots, y_min, y_max }
    }

    /// The curve at `x`: a cubic Hermite segment, clamped to the knots' y range; x beyond either end holds the end value.
    pub fn eval(&self, x: f32) -> f32 {
        let n = self.knots.len();
        let k = (1..n).find(|&k| x <= self.knots[k].x).unwrap_or(n - 1);
        let (a, b) = (self.knots[k - 1], self.knots[k]);
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let t = if dx == 0.0 { x - a.x } else { (x - a.x) / dx };
        let t = t.clamp(0.0, 1.0);
        let (m0, m1) = (a.slope_out, b.slope_in);
        let y = a.y + t * (m0 * dx + t * (3.0 * dy - (2.0 * m0 + m1) * dx + t * ((m0 + m1) * dx - 2.0 * dy)));
        y.clamp(self.y_min, self.y_max)
    }

    /// The last knot's x.
    pub fn x_max(&self) -> f32 {
        self.knots.last().map_or(0.0, |k| k.x)
    }
}

/// The sound events of `.vsndevts` files by name (case-insensitive), each given with its `base` chain merged under it.
#[derive(Debug, Clone, Default)]
pub struct SoundEvents {
    /// By lowercase name, as written: an event is merged with its bases when it is asked for
    /// (sixteen thousand of them kept merged were half a gigabyte, for the few dozen a game
    /// plays).
    events: HashMap<String, Value>,
}

impl SoundEvents {
    /// Reads `files` (`soundevents/game_sounds_weapons.vsndevts`, with or without `_c`); a file that fails to read/parse is skipped with `log::warn!`.
    pub fn load(vpk: &Vpk, files: &[&str]) -> Self {
        let mut raw = Vec::new();
        for file in files {
            let parsed = crate::read_resource(vpk, file).and_then(|res| kv3::parse(res.data(b"DATA").ok_or_else(|| malformed("vsndevts", "no DATA block"))?));
            match parsed {
                Ok(Value::Object(members)) => raw.extend(members),
                Ok(_) => log::warn!("{file}: sound events are not an object"),
                Err(e) => log::warn!("{file}: {e}"),
            }
        }
        Self::from_events(raw)
    }

    /// Events by name (a repeated name means the last one).
    fn from_events(raw: Vec<(String, Value)>) -> Self {
        Self { events: raw.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect() }
    }

    /// An event's fields, its base's (recursively) under its own: an `Object` whose members are the base's with the event's overriding/added.
    pub fn get(&self, name: &str) -> Option<Value> {
        let name = name.to_ascii_lowercase();
        self.events.get(&name).map(|event| resolve(&self.events, &name, event))
    }

    /// Every event's name (lower case).
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.events.keys().map(String::as_str)
    }

    /// The number of events.
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// No events loaded.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// `event` with its `base` chain merged under it; a missing base or a cycle ends the chain.
fn resolve(raw: &HashMap<String, Value>, name: &str, event: &Value) -> Value {
    let mut chain = vec![event];
    let mut seen = vec![name.to_owned()];
    let mut current = event;
    while let Some(base) = current.str("base") {
        let key = base.to_ascii_lowercase();
        if seen.contains(&key) {
            log::debug!("sound event {name}: base cycle at {base}");
            break;
        }
        let Some(next) = raw.get(&key) else {
            log::debug!("sound event {name}: no base {base}");
            break;
        };
        chain.push(next);
        seen.push(key);
        current = next;
    }
    let mut merged: Vec<(String, Value)> = Vec::new();
    for v in chain.into_iter().rev() {
        for (k, val) in v.members() {
            match merged.iter_mut().find(|(m, _)| m == k) {
                Some(slot) => slot.1 = val.clone(),
                None => merged.push((k.clone(), val.clone())),
            }
        }
    }
    Value::Object(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(knots: &[[f64; 6]]) -> Curve {
        let v = Value::Array(knots.iter().map(|k| Value::Array(k.iter().map(|&f| Value::Float(f)).collect())).collect());
        Curve::parse(&v).unwrap()
    }

    fn check(c: &Curve, cases: &[(f64, f64)]) {
        for &(x, want) in cases {
            let got = c.eval(x as f32);
            assert!((f64::from(got) - want).abs() < 1e-5, "eval({x}) = {got}, want {want}");
        }
    }

    #[test]
    fn curves() {
        let footstep = curve(&[
            [49.591427, 0.45, 0.010452, 0.010452, 3.0, 1.0],
            [116.563492, 1.0, -0.001429, -0.001429, 2.0, 3.0],
            [402.285736, 0.488971, -0.000991, -0.000991, 3.0, 1.0],
            [1095.0, 0.03, -0.000701, -0.000701, 1.0, 1.0],
            [1100.0, 0.0, -0.000476, -0.000476, 2.0, 3.0],
        ]);
        check(&footstep, &[(0.0, 0.45), (80.0, 0.7724029), (116.563492, 1.0), (200.0, 0.8520552), (700.0, 0.2626760), (1098.0, 0.0105663), (2000.0, 3.7e-9)]);
        assert_eq!(footstep.x_max(), 1100.0);
        let ak = curve(&[
            [25.0, 0.8, 0.04, 0.04, 1.0, 1.0],
            [30.0, 1.0, 0.001327, 0.001327, 1.0, 1.0],
            [175.714279, 1.0, -0.000949, -0.000646, 2.0, 1.0],
            [440.0, 0.735294, -0.000602, -0.000602, 1.0, 1.0],
            [1288.0, 0.330882, -0.00035, -0.00035, 1.0, 1.0],
            [2500.0, 0.014706, -0.000156, -0.000156, 2.0, 3.0],
        ]);
        check(&ak, &[(27.5, 0.9241706), (300.0, 0.8755461), (800.0, 0.5375681), (2000.0, 0.1162697), (5000.0, 0.0147061)]);
        let near = curve(&[[35.10849, 1.0, 0.0, -0.003775, 0.0, 0.0], [300.0, 0.0, 0.0, 0.0, 2.0, 3.0], [300.000092, 0.0, 0.0, 0.0, 0.0, 0.0]]);
        check(&near, &[(100.0, 0.7097153), (200.0, 0.2312306), (301.0, 0.0)]);
        let sine = curve(&[[0.0, 0.0, 0.0, 0.0, 4.0, 4.0], [1.0, 1.0, 0.0, 0.0, 4.0, 4.0], [2.0, 0.5, 0.0, 0.0, 4.0, 4.0]]);
        check(&sine, &[(0.5, 0.7055485), (1.5, 0.9555485)]);
    }

    #[test]
    fn curve_parse_rejects() {
        let row = |n: usize| Value::Array(vec![Value::Float(1.0); n]);
        assert!(Curve::parse(&Value::Array(vec![row(6)])).is_none());
        assert!(Curve::parse(&Value::Array(vec![row(6), row(5)])).is_none());
        assert!(Curve::parse(&Value::Float(1.0)).is_none());
        // A repeated x keeps the later knot.
        let c = curve(&[[0.0, 0.0, 0.0, 0.0, 0.0, 0.0], [1.0, 5.0, 0.0, 0.0, 0.0, 0.0], [1.0, 1.0, 0.0, 0.0, 0.0, 0.0]]);
        assert_eq!(c.knots.len(), 2);
        assert_eq!(c.eval(1.0), 1.0);
    }

    /// A resource of a RED2 and a 48-byte DATA block (the old layout) followed by `audio`.
    fn old_vsnd(rate_type: u32, loop_start: u32, frames: u32, audio: &[u8]) -> Vec<u8> {
        let header_size = 16 + 2 * 12 + 48;
        let mut b = Vec::new();
        b.extend_from_slice(&(header_size as u32).to_le_bytes());
        b.extend_from_slice(&12u16.to_le_bytes());
        b.extend_from_slice(&4u16.to_le_bytes());
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&2u32.to_le_bytes());
        // RED2: empty, at the DATA's offset.
        b.extend_from_slice(b"RED2");
        b.extend_from_slice(&((40 - 20) as u32).to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(b"DATA");
        b.extend_from_slice(&((40 - 32) as u32).to_le_bytes());
        b.extend_from_slice(&48u32.to_le_bytes());
        let mut data = [0u32; 12];
        data[0] = rate_type;
        data[1] = loop_start;
        data[2] = frames;
        data[7] = audio.len() as u32;
        for w in data {
            b.extend_from_slice(&w.to_le_bytes());
        }
        assert_eq!(b.len(), header_size);
        b.extend_from_slice(audio);
        b
    }

    fn le(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn old_pcm16() {
        let mono = [1i16, -2, 32767, -32768];
        let res = Resource::parse(old_vsnd(0x0100_AC44, u32::MAX, 4, &le(&mono))).unwrap();
        let pcm = decode_vsnd(&res).unwrap();
        assert_eq!(pcm, Pcm { rate: 44100, channels: 1, samples: mono.to_vec(), loop_start: None });
        assert_eq!(pcm.frames(), 4);

        let stereo = [1i16, 2, 3, 4, 5, 6];
        let res = Resource::parse(old_vsnd(0x0200_5622, 1, 3, &le(&stereo))).unwrap();
        let pcm = decode_vsnd(&res).unwrap();
        assert_eq!(pcm, Pcm { rate: 22050, channels: 2, samples: stereo.to_vec(), loop_start: Some(1) });
        assert_eq!(pcm.frames(), 3);

        // More frames than bytes, and an unknown type.
        let res = Resource::parse(old_vsnd(0x0200_5622, u32::MAX, 4, &le(&stereo))).unwrap();
        assert!(decode_vsnd(&res).is_err());
        let res = Resource::parse(old_vsnd(0x0103_5622, u32::MAX, 3, &le(&stereo))).unwrap();
        assert!(decode_vsnd(&res).is_err());
    }

    #[test]
    fn old_pcm8() {
        let res = Resource::parse(old_vsnd(0x0101_5622, u32::MAX, 4, &[128, 0, 255, 129])).unwrap();
        assert_eq!(decode_vsnd(&res).unwrap(), Pcm { rate: 22050, channels: 1, samples: vec![0, -32768, 32512, 256], loop_start: None });
        let res = Resource::parse(old_vsnd(0x0101_5622, u32::MAX, 5, &[128; 4])).unwrap();
        assert!(decode_vsnd(&res).is_err(), "more frames than bytes");
    }

    /// Forty MPEG-1 layer III frames of silence (128 kbit/s, 44.1 kHz, stereo): cut to the frames
    /// declared, in no more room than they take.
    #[test]
    fn old_mp3() {
        let mut frame = [0u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        let res = Resource::parse(old_vsnd(0x0202_AC44, u32::MAX, 40000, &frame.repeat(40))).unwrap();
        let pcm = decode_vsnd(&res).unwrap();
        assert_eq!((pcm.rate, pcm.channels, pcm.frames()), (44100, 2, 40000));
        assert!(pcm.samples.capacity() < 40000 * 2 + 1000, "{}", pcm.samples.capacity());
    }

    fn obj(members: &[(&str, Value)]) -> Value {
        Value::Object(members.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
    }

    fn s(v: &str) -> Value {
        Value::String(v.to_owned())
    }

    #[test]
    fn base_merge() {
        let events = SoundEvents::from_events(vec![
            ("Base.Root".to_owned(), obj(&[("volume", Value::Float(0.5)), ("mixgroup", s("Root"))])),
            ("Base.Step".to_owned(), obj(&[("base", s("base.root")), ("mixgroup", s("Footsteps")), ("pitch", Value::Float(1.0))])),
            ("Step".to_owned(), obj(&[("base", s("Base.Step")), ("volume", Value::Float(0.9)), ("track", s("a"))])),
            ("Orphan".to_owned(), obj(&[("base", s("Missing")), ("volume", Value::Float(0.2))])),
            ("A".to_owned(), obj(&[("base", s("B")), ("a", Value::Int(1))])),
            ("B".to_owned(), obj(&[("base", s("A")), ("b", Value::Int(2))])),
        ]);
        assert_eq!(events.len(), 6);
        let step = events.get("step").unwrap();
        assert_eq!(step.float("volume"), Some(0.9));
        assert_eq!(step.str("mixgroup"), Some("Footsteps"));
        assert_eq!(step.float("pitch"), Some(1.0));
        assert_eq!(step.str("track"), Some("a"));
        assert_eq!(step.members().len(), 5);
        let orphan = events.get("ORPHAN").unwrap();
        assert_eq!(orphan.float("volume"), Some(0.2));
        assert_eq!(orphan.members().len(), 2);
        let a = events.get("A").unwrap();
        assert_eq!((a.int("a"), a.int("b")), (Some(1), Some(2)));
        assert!(events.get("Nope").is_none());
    }
}
