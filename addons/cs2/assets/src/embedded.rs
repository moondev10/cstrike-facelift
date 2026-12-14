//! A model's own animations (its `ANIM` block, decoded by its `AGRP` block's key), the
//! sequences a model plays without an animation graph (`dropped`, `inventory_inspect`).
//!
//! The animation group's decode key names the bones (their bind pose) and the channels (each
//! bone's position, angle and scale: one element per bone). An animation's frame block lists
//! the segments holding its frames; a segment's container is its decoder's index, the values'
//! cardinality, its element count and its length (`i16` each), its elements (`i16`: indices
//! among all the channels' elements, `m_nElementIndexArray`), then the values: per element when static, per frame then per
//! element otherwise.

use glam::{Quat, Vec3};

use crate::anim::Transform;
use crate::error::{Result, malformed};
use crate::kv3::{self, Value};
use crate::resource::Resource;

const WHAT: &str = "model animation";

/// A model's animation decoded: its bones (by name, with their parent's index), its rate and
/// each frame's parent-space transforms (the bind pose where its segments hold none of a
/// bone's channels).
#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    pub bones: Vec<(String, Option<usize>)>,
    pub fps: f32,
    pub frames: Vec<Vec<Transform>>,
}

impl Animation {
    /// The pose `time` seconds in (held at the last frame past the end; `looping`: from the
    /// start again), between the two frames it falls between.
    pub fn sample(&self, time: f32, looping: bool, out: &mut Vec<Transform>) {
        out.clear();
        let Some(last) = self.frames.len().checked_sub(1) else { return };
        let mut at = (time * self.fps).max(0.0);
        if looping && last > 0 {
            at %= last as f32;
        }
        let k = (at.floor() as usize).min(last);
        let t = if k == last { 0.0 } else { at - k as f32 };
        let (a, b) = (&self.frames[k], &self.frames[(k + 1).min(last)]);
        out.extend(a.iter().zip(b).map(|(a, b)| a.blend(b, t)));
    }
}

/// The model's animation `name` decoded.
pub fn read(res: &Resource, name: &str) -> Result<Animation> {
    let anim = kv3::parse(res.data(b"ANIM").ok_or_else(|| malformed(WHAT, "no ANIM block"))?)?;
    let group = kv3::parse(res.data(b"AGRP").ok_or_else(|| malformed(WHAT, "no AGRP block"))?)?;
    let key = group.get("m_decodeKey").ok_or_else(|| malformed(WHAT, "no decode key"))?;
    let floats = |v: Option<&Value>| -> Vec<f32> { v.and_then(Value::as_array).unwrap_or_default().iter().filter_map(Value::as_f64).map(|f| f as f32).collect() };
    let mut bones = Vec::new();
    let mut bind = Vec::new();
    for b in key.array("m_boneArray") {
        let pos = floats(b.get("m_pos"));
        let quat = floats(b.get("m_quat"));
        let translation = if let [x, y, z] = pos[..] { Vec3::new(x, y, z) } else { Vec3::ZERO };
        let rotation = if let [x, y, z, w] = quat[..] { Quat::from_xyzw(x, y, z, w).normalize() } else { Quat::IDENTITY };
        let scale = b.get("m_scale").and_then(Value::as_f64).map_or(1.0, |s| s as f32);
        bones.push((b.str("m_name").unwrap_or_default().to_owned(), b.get("m_parent").and_then(Value::as_i64).and_then(|p| usize::try_from(p).ok())));
        bind.push(Transform { translation, scale, rotation });
    }
    // Each channel's variable and its elements: their index among all channels' elements (as
    // segments name them) and their bone.
    let channels: Vec<Channel> = key
        .array("m_dataChannelArray")
        .iter()
        .map(|c| {
            let of = c.array("m_szElementNameArray").iter().map(|n| n.as_str().and_then(|n| bones.iter().position(|(b, _)| b == n)));
            (c.str("m_szVariableName").unwrap_or_default(), c.array("m_nElementIndexArray").iter().filter_map(Value::as_i64).zip(of).collect())
        })
        .collect();
    let decoders: Vec<&str> = anim.array("m_decoderArray").iter().map(|d| d.str("m_szName").unwrap_or_default()).collect();
    let segments = anim.array("m_segmentArray");
    let entry = anim.array("m_animArray").iter().find(|a| a.str("m_name") == Some(name)).ok_or_else(|| malformed(WHAT, format!("no animation {name}")))?;
    let fps = entry.get("fps").and_then(Value::as_f64).map_or(30.0, |f| f as f32);
    let data = entry.get("m_pData").ok_or_else(|| malformed(WHAT, "no frame data"))?;
    let count = data.get("m_nFrames").and_then(Value::as_i64).and_then(|n| usize::try_from(n).ok()).unwrap_or(1).max(1);
    let mut frames = vec![bind; count];
    for block in data.array("m_frameblockArray") {
        let (Some(start), Some(end)) = (block.get("m_nStartFrame").and_then(Value::as_i64), block.get("m_nEndFrame").and_then(Value::as_i64)) else { continue };
        let (Ok(start), Ok(end)) = (usize::try_from(start), usize::try_from(end)) else { continue };
        for index in block.array("m_segmentIndexArray").iter().filter_map(Value::as_i64) {
            let segment = usize::try_from(index).ok().and_then(|i| segments.get(i)).ok_or_else(|| malformed(WHAT, "segment out of range"))?;
            let Some((variable, elements)) = segment.get("m_nLocalChannel").and_then(Value::as_i64).and_then(|c| channels.get(usize::try_from(c).ok()?)) else { continue };
            let Some(Value::Blob(container)) = segment.get("m_container") else { continue };
            for (k, frame) in frames.iter_mut().enumerate().take(end + 1).skip(start) {
                for (element, value) in decode(container, &decoders, k - start)? {
                    let Some(&(_, Some(bone))) = elements.iter().find(|(e, _)| *e == element) else { continue };
                    let t = &mut frame[bone];
                    match (*variable, value) {
                        ("Position", Decoded::Vector(v)) => t.translation = v,
                        ("Angle", Decoded::Quaternion(q)) => t.rotation = q,
                        ("Scale", Decoded::Float(s)) => t.scale = s,
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(Animation { bones, fps, frames })
}

/// A channel's variable (`Position`, `Angle`, `Scale`) and its elements: their index among all
/// the channels' elements and their bone.
type Channel<'a> = (&'a str, Vec<(i64, Option<usize>)>);

/// A decoded value of a segment's element.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Decoded {
    Float(f32),
    Vector(Vec3),
    Quaternion(Quat),
}

/// A segment's container's values at its frame `frame` (counted from its block's first), by
/// element (an index among all the channels' elements); none for a decoder this does not read.
/// A static decoder holds a value per element, an animated one a value per element a frame.
fn decode(container: &[u8], decoders: &[&str], frame: usize) -> Result<Vec<(i64, Decoded)>> {
    let short = |k: usize| container.get(k * 2..k * 2 + 2).map(|b| i16::from_le_bytes([b[0], b[1]]));
    let (Some(decoder), Some(count)) = (short(0), short(2)) else { return Err(malformed(WHAT, "short segment")) };
    let count = usize::try_from(count).map_err(|_| malformed(WHAT, "negative element count"))?;
    let elements: Vec<i64> = (0..count).map(|k| short(4 + k).map(i64::from)).collect::<Option<_>>().ok_or_else(|| malformed(WHAT, "short segment"))?;
    let values = &container[(4 + count) * 2..];
    let f32_at = |k: usize| values.get(k * 4..k * 4 + 4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let half_at = |k: usize| values.get(k * 2..k * 2 + 2).map(|b| half(u16::from_le_bytes([b[0], b[1]])));
    let name = usize::try_from(decoder).ok().and_then(|d| decoders.get(d)).copied().unwrap_or_default();
    let mut out = Vec::with_capacity(count);
    for (i, &element) in elements.iter().enumerate() {
        let f = frame * count + i;
        let value = match name {
            "CCompressedStaticFloat" => f32_at(i).map(Decoded::Float),
            "CCompressedFullFloat" => f32_at(f).map(Decoded::Float),
            "CCompressedStaticFullVector3" => (|| Some(Decoded::Vector(Vec3::new(f32_at(i * 3)?, f32_at(i * 3 + 1)?, f32_at(i * 3 + 2)?))))(),
            "CCompressedFullVector3" => (|| Some(Decoded::Vector(Vec3::new(f32_at(f * 3)?, f32_at(f * 3 + 1)?, f32_at(f * 3 + 2)?))))(),
            "CCompressedStaticVector3" => (|| Some(Decoded::Vector(Vec3::new(half_at(i * 3)?, half_at(i * 3 + 1)?, half_at(i * 3 + 2)?))))(),
            "CCompressedAnimVector3" => (|| Some(Decoded::Vector(Vec3::new(half_at(f * 3)?, half_at(f * 3 + 1)?, half_at(f * 3 + 2)?))))(),
            // A base per element, then each frame's offset from it.
            "CCompressedDeltaVector3" => (|| {
                let base = Vec3::new(f32_at(i * 3)?, f32_at(i * 3 + 1)?, f32_at(i * 3 + 2)?);
                let deltas = count * 6;
                Some(Decoded::Vector(base + Vec3::new(half_at(deltas + f * 3)?, half_at(deltas + f * 3 + 1)?, half_at(deltas + f * 3 + 2)?)))
            })(),
            "CCompressedStaticQuaternion" => values.get(i * 6..i * 6 + 6).map(|b| Decoded::Quaternion(quaternion48(b))),
            "CCompressedAnimQuaternion" => values.get(f * 6..f * 6 + 6).map(|b| Decoded::Quaternion(quaternion48(b))),
            "CCompressedFullQuaternion" => (|| Some(Decoded::Quaternion(Quat::from_xyzw(f32_at(f * 4)?, f32_at(f * 4 + 1)?, f32_at(f * 4 + 2)?, f32_at(f * 4 + 3)?).normalize())))(),
            _ => None,
        };
        if let Some(v) = value {
            out.push((element, v));
        }
    }
    Ok(out)
}

/// A quaternion in 6 bytes: three components of 15 bits each (14 of value, the 15th choosing
/// the range), scaled to ±√½, the fourth (the largest) left out and made up, the top bits of the
/// second and third bytes choosing which it is and the sixth's its sign.
fn quaternion48(b: &[u8]) -> Quat {
    let value = |lo: u8, hi: u8| i32::from(lo) + (i32::from(hi & 63) << 8);
    let scale = std::f32::consts::FRAC_1_SQRT_2 / 16384.0;
    let component = |lo: u8, hi: u8| {
        let v = value(lo, hi);
        scale * if hi & 64 == 0 { (v - 16384) as f32 } else { v as f32 }
    };
    let (x, y, z) = (component(b[0], b[1]), component(b[2], b[3]), component(b[4], b[5]));
    let mut w = (1.0 - x * x - y * y - z * z).max(0.0).sqrt();
    if b[5] & 128 != 0 {
        w = -w;
    }
    let q = match (b[1] & 128 != 0, b[3] & 128 != 0) {
        (true, true) => Quat::from_xyzw(y, z, w, x),
        (true, false) => Quat::from_xyzw(z, w, x, y),
        (false, true) => Quat::from_xyzw(w, x, y, z),
        (false, false) => Quat::from_xyzw(x, y, z, w),
    };
    q.normalize()
}

/// An IEEE half float's value.
fn half(h: u16) -> f32 {
    let (sign, exp, man) = (if h & 0x8000 != 0 { -1.0 } else { 1.0 }, i32::from((h >> 10) & 0x1F), f32::from(h & 0x3FF));
    sign * match exp {
        0 => man * 2f32.powi(-24),
        31 => f32::INFINITY,
        e => (1.0 + man / 1024.0) * 2f32.powi(e - 15),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_container_names_its_elements_among_all_channels_and_holds_their_first_values() {
        // The butterfly knife's inspect angles (its decoder 1 of these, two of its elements):
        // its root turned half a turn about Z, its blade's (`0x40` set: the plain range) none.
        let mut c: Vec<u8> = Vec::new();
        for v in [1i16, 4, 2, 0, 7, 8] {
            c.extend_from_slice(&v.to_le_bytes());
        }
        c.extend_from_slice(&[1, 192, 0, 192, 1, 64, 0, 64, 0, 64, 0, 64]);
        let got = decode(&c, &["CCompressedStaticFloat", "CCompressedStaticQuaternion"], 0).unwrap();
        let [(7, Decoded::Quaternion(root)), (8, Decoded::Quaternion(blade))] = got[..] else { panic!("{got:?}") };
        assert!(root.angle_between(Quat::from_rotation_z(std::f32::consts::PI)) < 1e-3, "{root:?}");
        assert!(blade.angle_between(Quat::IDENTITY) < 1e-3, "{blade:?}");
    }
}
