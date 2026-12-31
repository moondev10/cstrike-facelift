//! Animation: skeletons (`*.vnmskel_c`) and compressed clips (`*.vnmclip_c`), both one binary
//! KV3 `DATA` block. A clip stores, per frame, each skeleton bone's parent-space transform:
//! a quaternion in three `u16` (smallest three, 15 bits each plus the dropped component's
//! index), a translation in three `u16` and a scale in one, each quantized to the track's range
//! and left out when the track holds it constant.

use glam::{Quat, Vec3};

use crate::error::{Result, malformed};
use crate::kv3::{self, Value};
use crate::resource::Resource;
use crate::sound::Curve;

const WHAT: &str = "animation";

/// A bone's transform relative to its parent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub scale: f32,
    pub rotation: Quat,
}

impl Transform {
    pub const IDENTITY: Self = Self { translation: Vec3::ZERO, scale: 1.0, rotation: Quat::IDENTITY };

    /// The KV3 form: `[tx, ty, tz, scale, qx, qy, qz, qw]`.
    fn from_value(v: &Value) -> Self {
        let f: Vec<f32> = v.as_array().unwrap_or_default().iter().filter_map(Value::as_f64).map(|f| f as f32).collect();
        match f[..] {
            [tx, ty, tz, scale, qx, qy, qz, qw] => Self { translation: Vec3::new(tx, ty, tz), scale, rotation: Quat::from_xyzw(qx, qy, qz, qw).normalize() },
            _ => Self::IDENTITY,
        }
    }

    /// `t` of the way from `self` to `to`.
    pub fn blend(&self, to: &Self, t: f32) -> Self {
        Self { translation: self.translation.lerp(to.translation, t), scale: self.scale + (to.scale - self.scale) * t, rotation: self.rotation.slerp(to.rotation, t) }
    }
}

/// A skeleton attached to a bone of another (a weapon's to the arms' `wpn`).
#[derive(Debug, Clone)]
pub struct SecondarySkeleton {
    pub attach_bone: String,
    /// The skeleton resource (`….vnmskel`).
    pub skeleton: String,
}

/// One skeleton's weights of a bone mask: its listed bones' (the rest follow their nearest
/// listed ancestor).
#[derive(Debug, Clone, PartialEq)]
pub struct BoneWeightList {
    pub skeleton: String,
    pub bones: Vec<String>,
    pub weights: Vec<f32>,
}

/// A named bone mask (`m_maskDefinitions`): weights for the skeleton's bones and for the
/// skeletons attached to it.
#[derive(Debug, Clone, PartialEq)]
pub struct BoneMaskDefinition {
    pub id: String,
    pub lists: Vec<BoneWeightList>,
}

#[derive(Debug, Clone)]
pub struct Skeleton {
    /// The resource name (`….vnmskel`), which clips name in `m_skeleton`.
    pub id: String,
    pub bones: Vec<String>,
    /// Each bone's parent; parents come before their children.
    pub parents: Vec<Option<usize>>,
    /// The reference pose, relative to the parents.
    pub reference: Vec<Transform>,
    pub secondary: Vec<SecondarySkeleton>,
    pub masks: Vec<BoneMaskDefinition>,
}

impl Skeleton {
    pub fn parse(res: &Resource) -> Result<Self> {
        let data = kv3::parse(res.data(b"DATA").ok_or_else(|| malformed(WHAT, "skeleton without DATA"))?)?;
        let bones: Vec<String> = data.array("m_boneIDs").iter().map(|b| b.as_str().unwrap_or_default().to_owned()).collect();
        let parents: Vec<Option<usize>> = data.array("m_parentIndices").iter().map(|p| p.as_i64().and_then(|p| usize::try_from(p).ok())).collect();
        let reference: Vec<Transform> = data.array("m_parentSpaceReferencePose").iter().map(Transform::from_value).collect();
        if parents.len() != bones.len() || reference.len() != bones.len() {
            return Err(malformed(WHAT, format!("{} bones, {} parents, {} reference transforms", bones.len(), parents.len(), reference.len())));
        }
        if parents.iter().enumerate().any(|(i, p)| p.is_some_and(|p| p >= i)) {
            return Err(malformed(WHAT, "a bone before its parent"));
        }
        let secondary = data
            .array("m_secondarySkeletons")
            .iter()
            .map(|s| SecondarySkeleton { attach_bone: s.str("m_attachToBoneID").unwrap_or_default().to_owned(), skeleton: s.str("m_skeleton").unwrap_or_default().to_owned() })
            .collect();
        let list = |l: &Value| BoneWeightList {
            skeleton: l.str("m_skeletonName").unwrap_or_default().to_owned(),
            bones: l.array("m_boneIDs").iter().map(|b| b.as_str().unwrap_or_default().to_owned()).collect(),
            weights: l.floats("m_weights"),
        };
        let masks = data
            .array("m_maskDefinitions")
            .iter()
            .map(|m| BoneMaskDefinition { id: m.str("m_ID").unwrap_or_default().to_owned(), lists: m.get("m_primaryWeightList").into_iter().chain(m.array("m_secondaryWeightLists")).map(list).collect() })
            .collect();
        Ok(Self { id: data.str("m_ID").unwrap_or_default().to_owned(), bones, parents, reference, secondary, masks })
    }

    pub fn bone(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b == name)
    }
}

/// How one bone's track is stored: its quantization ranges and which parts are constant.
#[derive(Debug, Clone, Copy)]
struct Track {
    translation_start: Vec3,
    translation_length: Vec3,
    scale_start: f32,
    scale_length: f32,
    constant_rotation: Quat,
    static_rotation: bool,
    static_translation: bool,
    static_scale: bool,
}

/// A named stretch of a clip (`WPN_RELOAD_INTRO`, `WPN_RELOAD_LOOP`, …), as fractions of it.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncEvent {
    pub id: String,
    pub start: f32,
    pub duration: f32,
}

/// An ID event (`CNmIDEvent`): an ID over a stretch of the clip, as fractions of it, which the
/// animation graph's conditions look for.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipEvent {
    pub id: String,
    pub start: f32,
    pub duration: f32,
}

/// A sound event (`CNmSoundEvent`): the sound event name (`Weapon_AK47.Clipout`) and when it
/// starts, as a fraction of the clip.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipSound {
    pub name: String,
    pub start: f32,
}

/// A material attribute event (`CNmMaterialAttributeEvent`): over a stretch of the clip, as
/// fractions of it, an attribute the model's materials read (the bomb's `c4_digits`) has a value,
/// by its curve over that stretch.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipAttribute {
    pub name: String,
    pub start: f32,
    pub duration: f32,
    pub value: Curve,
}

impl ClipAttribute {
    /// The attribute's value at `at` (a fraction of the clip); `None` out of the event's stretch.
    pub fn at(&self, at: f32) -> Option<f32> {
        let through = at - self.start;
        (0.0..self.duration).contains(&through).then(|| self.value.eval(through / self.duration))
    }
}

/// A particle event (`CNmParticleEvent` creating a system): the system, the control point
/// configuration it starts in (`Create_CFG`; none: its own first), its tags (`muzzleflash`)
/// and when it starts, as a fraction of the clip.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipParticle {
    pub system: String,
    pub config: String,
    pub tags: String,
    pub start: f32,
}

/// The particle systems the clip in `resource` starts, by start: its events alone are read
/// (not its poses).
pub fn clip_particles(resource: &Resource) -> Result<Vec<ClipParticle>> {
    let data = resource.data(b"DATA").ok_or_else(|| malformed("clip", "no DATA"))?;
    Ok(particle_events(&kv3::parse(data)?))
}

fn particle_events(clip: &Value) -> Vec<ClipParticle> {
    let mut particles: Vec<ClipParticle> = clip
        .array("m_events")
        .iter()
        .filter(|e| e.str("_class") == Some("CNmParticleEvent") && e.str("m_type").is_some_and(|t| t.starts_with("Create")))
        .filter_map(|e| {
            let system = e.str("m_hParticleSystem").filter(|n| !n.is_empty())?;
            let start = e.get("m_flStartTime").and_then(|t| t.float("m_flValue")).unwrap_or(0.0) as f32;
            Some(ClipParticle { system: system.to_owned(), config: e.str("m_config").unwrap_or_default().to_owned(), tags: e.str("m_tags").unwrap_or_default().to_owned(), start })
        })
        .collect();
    particles.sort_by(|a, b| a.start.total_cmp(&b.start));
    particles
}

#[derive(Debug, Clone)]
pub struct Clip {
    /// The skeleton the tracks follow (`….vnmskel`), one track per bone.
    pub skeleton: String,
    pub frames: usize,
    /// Seconds; frames are evenly spaced over it.
    pub duration: f32,
    /// The sync track's events, in order.
    pub sync: Vec<SyncEvent>,
    /// The ID events, by start.
    pub events: Vec<ClipEvent>,
    /// The sound events, by start.
    pub sounds: Vec<ClipSound>,
    /// The material attribute events (each attribute's first number, all that the bomb's use).
    pub attributes: Vec<ClipAttribute>,
    /// Additive: each bone's transform is an offset from the pose it is layered over.
    pub additive: bool,
    tracks: Vec<Track>,
    data: Vec<u16>,
    /// Where each frame starts in `data`.
    offsets: Vec<usize>,
    /// The same clip for skeletons attached to this one's (the weapon's).
    pub secondary: Vec<Clip>,
}

impl Clip {
    pub fn parse(res: &Resource) -> Result<Self> {
        Self::from_value(&kv3::parse(res.data(b"DATA").ok_or_else(|| malformed(WHAT, "clip without DATA"))?)?)
    }

    fn from_value(v: &Value) -> Result<Self> {
        let range = |t: &Value, key: &str| t.get(key).map_or((0.0, 0.0), |r| (r.float("m_flRangeStart").unwrap_or(0.0) as f32, r.float("m_flRangeLength").unwrap_or(0.0) as f32));
        let tracks = v
            .array("m_trackCompressionSettings")
            .iter()
            .map(|t| {
                let (x, y, z, s) = (range(t, "m_translationRangeX"), range(t, "m_translationRangeY"), range(t, "m_translationRangeZ"), range(t, "m_scaleRange"));
                let q: Vec<f32> = t.array("m_constantRotation").iter().filter_map(Value::as_f64).map(|f| f as f32).collect();
                Track {
                    translation_start: Vec3::new(x.0, y.0, z.0),
                    translation_length: Vec3::new(x.1, y.1, z.1),
                    scale_start: s.0,
                    scale_length: s.1,
                    constant_rotation: match q[..] {
                        [x, y, z, w] => Quat::from_xyzw(x, y, z, w).normalize(),
                        _ => Quat::IDENTITY,
                    },
                    static_rotation: t.get("m_bIsRotationStatic").and_then(Value::as_bool).unwrap_or(true),
                    static_translation: t.get("m_bIsTranslationStatic").and_then(Value::as_bool).unwrap_or(true),
                    static_scale: t.get("m_bIsScaleStatic").and_then(Value::as_bool).unwrap_or(true),
                }
            })
            .collect();
        let data = v.get("m_compressedPoseData").and_then(Value::as_blob).unwrap_or_default().chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let offsets = v.array("m_compressedPoseOffsets").iter().map(|o| o.as_i64().and_then(|o| usize::try_from(o).ok()).ok_or_else(|| malformed(WHAT, "pose offset"))).collect::<Result<Vec<_>>>()?;
        let frames = v.int("m_nNumFrames").and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
        if frames == 0 || offsets.len() != frames {
            return Err(malformed(WHAT, format!("{frames} frames, {} pose offsets", offsets.len())));
        }
        let fraction = |e: &Value, key: &str| e.get(key).and_then(|t| t.float("m_flValue")).unwrap_or(0.0) as f32;
        let sync = v
            .get("m_syncTrack")
            .map(|t| t.array("m_syncEvents"))
            .unwrap_or_default()
            .iter()
            .map(|e| SyncEvent { id: e.str("m_ID").unwrap_or_default().to_owned(), start: fraction(e, "m_startTime"), duration: fraction(e, "m_duration") })
            .collect();
        let mut events: Vec<ClipEvent> = v
            .array("m_events")
            .iter()
            .filter(|e| e.str("_class") == Some("CNmIDEvent"))
            .map(|e| ClipEvent { id: e.str("m_ID").unwrap_or_default().to_owned(), start: fraction(e, "m_flStartTime"), duration: fraction(e, "m_flDuration") })
            .collect();
        events.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut sounds: Vec<ClipSound> = v
            .array("m_events")
            .iter()
            .filter(|e| e.str("_class") == Some("CNmSoundEvent"))
            .filter_map(|e| e.str("m_name").filter(|n| !n.is_empty()).map(|n| ClipSound { name: n.to_owned(), start: fraction(e, "m_flStartTime") }))
            .collect();
        sounds.sort_by(|a, b| a.start.total_cmp(&b.start));
        let attributes = v
            .array("m_events")
            .iter()
            .filter(|e| e.str("_class") == Some("CNmMaterialAttributeEvent"))
            .filter_map(|e| {
                let name = e.str("m_attributeName").filter(|n| !n.is_empty())?.to_owned();
                Some(ClipAttribute { name, start: fraction(e, "m_flStartTime"), duration: fraction(e, "m_flDuration"), value: Curve::from_spline(e.get("m_x")?)? })
            })
            .collect();
        Ok(Self {
            skeleton: v.str("m_skeleton").unwrap_or_default().to_owned(),
            frames,
            duration: v.float("m_flDuration").unwrap_or(0.0) as f32,
            sync,
            events,
            sounds,
            attributes,
            additive: v.get("m_bIsAdditive").and_then(Value::as_bool).unwrap_or(false),
            tracks,
            data,
            offsets,
            secondary: v.array("m_secondaryAnimations").iter().map(Self::from_value).collect::<Result<_>>()?,
        })
    }

    /// The bone transforms `time` seconds in (clamped to the clip), interpolated between the
    /// two nearest frames; one per track, into `out` (cleared first).
    pub fn sample(&self, time: f32, out: &mut Vec<Transform>) -> Result<()> {
        let last = self.frames - 1;
        let at = if self.duration > 0.0 { (time / self.duration).clamp(0.0, 1.0) * last as f32 } else { 0.0 };
        let first = (at as usize).min(last);
        let next = (first + 1).min(last);
        let t = at - first as f32;
        out.clear();
        let (mut a, mut b) = (self.frame_data(first)?, self.frame_data(next)?);
        for track in &self.tracks {
            let from = decode_bone(track, &mut a)?;
            out.push(if t > 0.0 { from.blend(&decode_bone(track, &mut b)?, t) } else { from });
        }
        Ok(())
    }

    fn frame_data(&self, frame: usize) -> Result<&[u16]> {
        self.offsets.get(frame).and_then(|&o| self.data.get(o..)).ok_or_else(|| malformed(WHAT, format!("frame {frame} past the pose data")))
    }
}

/// One bone of a frame, advancing `data` past it.
fn decode_bone(track: &Track, data: &mut &[u16]) -> Result<Transform> {
    let mut take = |n: usize| -> Result<&[u16]> {
        let (head, rest) = data.split_at_checked(n).ok_or_else(|| malformed(WHAT, "pose data ends inside a frame"))?;
        *data = rest;
        Ok(head)
    };
    let mut bone = Transform { translation: track.translation_start, scale: track.scale_start, rotation: track.constant_rotation };
    if !track.static_rotation {
        bone.rotation = decode_quaternion(take(3)?);
    }
    if !track.static_translation {
        let t = take(3)?;
        bone.translation = track.translation_start + Vec3::new(unorm(t[0]), unorm(t[1]), unorm(t[2])) * track.translation_length;
    }
    if !track.static_scale {
        bone.scale = track.scale_start + unorm(take(1)?[0]) * track.scale_length;
    }
    Ok(bone)
}

fn unorm(v: u16) -> f32 {
    f32::from(v) / f32::from(u16::MAX)
}

/// The smallest three components in ±1/√2 (15 bits each); the top bits of the first two
/// words give the index of the dropped (largest, positive) component.
fn decode_quaternion(d: &[u16]) -> Quat {
    let scale = std::f32::consts::SQRT_2 / f32::from(0x7FFF_u16);
    let min = -std::f32::consts::FRAC_1_SQRT_2;
    let a = f32::from(d[0] & 0x7FFF) * scale + min;
    let b = f32::from(d[1] & 0x7FFF) * scale + min;
    let c = f32::from(d[2]) * scale + min;
    let w = (1.0 - a * a - b * b - c * c).max(0.0).sqrt();
    match (d[0] >> 14 & 2) | d[1] >> 15 {
        0 => Quat::from_xyzw(w, a, b, c),
        1 => Quat::from_xyzw(a, w, b, c),
        2 => Quat::from_xyzw(a, b, w, c),
        _ => Quat::from_xyzw(a, b, c, w),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 15-bit code of `v` in ±1/√2.
    fn q15(v: f32) -> u16 {
        ((v + std::f32::consts::FRAC_1_SQRT_2) / std::f32::consts::SQRT_2 * f32::from(0x7FFF_u16)).round() as u16
    }

    #[test]
    fn quaternions_rebuild_the_dropped_component_in_its_place() {
        let q = Quat::from_xyzw(0.1, -0.2, 0.3, 0.0).normalize();
        let w = (1.0 - q.x * q.x - q.y * q.y - q.z * q.z).sqrt();
        let full = Quat::from_xyzw(q.x, q.y, q.z, w);
        // Dropped W (index 3): both flag bits set.
        let d = [q15(full.x) | 0x8000, q15(full.y) | 0x8000, q15(full.z)];
        assert!(decode_quaternion(&d).abs_diff_eq(full, 1e-3));
        // Dropped X (index 0): the stored three are Y, Z, W.
        let big_x = Quat::from_xyzw(w, q.x, q.y, q.z);
        let d = [q15(q.x), q15(q.y), q15(q.z)];
        assert!(decode_quaternion(&d).abs_diff_eq(big_x, 1e-3));
    }

    #[test]
    fn static_parts_keep_the_track_constants_and_animated_parts_use_the_range() {
        let track = Track {
            translation_start: Vec3::new(-1.0, 0.0, 2.0),
            translation_length: Vec3::new(2.0, 4.0, 0.0),
            scale_start: 1.0,
            scale_length: 0.5,
            constant_rotation: Quat::from_rotation_z(0.5),
            static_rotation: true,
            static_translation: false,
            static_scale: true,
        };
        let words = [u16::MAX, 0, 0, 7];
        let mut data = &words[..];
        let bone = decode_bone(&track, &mut data).expect("decodes");
        assert!(bone.translation.abs_diff_eq(Vec3::new(1.0, 0.0, 2.0), 1e-5));
        assert_eq!((bone.scale, bone.rotation), (1.0, Quat::from_rotation_z(0.5)));
        // Only the translation's three words were consumed.
        assert_eq!(data, &[7]);
        let mut short = &words[..2];
        assert!(decode_bone(&track, &mut short).is_err());
    }
}
