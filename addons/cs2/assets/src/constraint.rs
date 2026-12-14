//! Bone constraints from a model's keyvalues (`BoneConstraintList`): rules that drive helper
//! bones (the arms' twist bones) from the animated ones once the animation is posed. Bones are
//! named by hash ([`bone_hash`]).

use glam::Quat;

use crate::kv3::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum Constraint {
    /// `CTiltTwistConstraint`: the slave's rotation under its parent becomes `weight` times the
    /// target's twist (under the target's parent, past `offset`) about `target_axis`, turned
    /// about `slave_axis`.
    TiltTwist { slave: u32, weight: f32, target: u32, offset: Quat, target_axis: usize, slave_axis: usize },
    /// Any other class, by name; not evaluated.
    Other(String),
}

/// A bone name's hash as constraints store it: MurmurHash2 (seed `0x31415926`) of the
/// lowercased name.
pub fn bone_hash(name: &str) -> u32 {
    const M: u32 = 0x5BD1_E995;
    let data = name.to_ascii_lowercase().into_bytes();
    let mut h = 0x3141_5926 ^ data.len() as u32;
    let mut chunks = data.chunks_exact(4);
    for c in &mut chunks {
        let mut k = u32::from_le_bytes([c[0], c[1], c[2], c[3]]).wrapping_mul(M);
        k ^= k >> 24;
        h = h.wrapping_mul(M) ^ k.wrapping_mul(M);
    }
    let rest = chunks.remainder();
    if !rest.is_empty() {
        for (i, &b) in rest.iter().enumerate() {
            h ^= u32::from(b) << (8 * i);
        }
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^ (h >> 15)
}

/// The constraints of a model's keyvalues, in order.
pub fn parse_list(keyvalues: &Value) -> Vec<Constraint> {
    keyvalues.array("BoneConstraintList").iter().map(parse).collect()
}

fn parse(c: &Value) -> Constraint {
    let class = c.str("_class").unwrap_or_default();
    if class != "CTiltTwistConstraint" {
        return Constraint::Other(class.to_owned());
    }
    let (Some(slave), Some(target)) = (c.array("m_slaves").first(), c.array("m_targets").first()) else {
        return Constraint::Other(class.to_owned());
    };
    let axis = |key: &str| c.int(key).map_or(0, |a| a.clamp(0, 2) as usize);
    Constraint::TiltTwist {
        slave: bone_ref(slave),
        weight: slave.float("m_flWeight").unwrap_or(1.0) as f32,
        target: bone_ref(target),
        offset: match target.floats("m_qOffset")[..] {
            [x, y, z, w] => Quat::from_xyzw(x, y, z, w).normalize(),
            _ => Quat::IDENTITY,
        },
        target_axis: axis("m_nTargetAxis"),
        slave_axis: axis("m_nSlaveAxis"),
    }
}

/// A named bone's hash, else the stored one.
fn bone_ref(v: &Value) -> u32 {
    match v.str("m_sName") {
        Some(name) if !name.is_empty() => bone_hash(name),
        _ => v.int("m_nBoneHash").map_or(0, |h| h as u32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_hashes_match_the_stored_ones() {
        // From the CS2 glove models' twist constraints.
        assert_eq!(bone_hash("arm_lower_L_TWIST"), bone_hash("ARM_LOWER_L_twist"));
        assert_eq!(bone_hash("head_0"), 1_462_898_209);
        assert_eq!(bone_hash("neck_0"), 2_008_498_285);
    }
}
