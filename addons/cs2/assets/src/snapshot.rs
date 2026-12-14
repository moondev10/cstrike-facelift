//! Particle snapshots (`.vsnap`): a set of particles' attributes made ahead in the tools, which
//! a system binds to a control point and its functions read (`C_INIT_InitFromCPSnapshot`; an
//! emitter releasing them by their creation times). Its `DATA` block names the attributes
//! (`position`, `normal`, `creation_time`, …: name, type, where in the data); its `SNAP` block
//! is the data in Valve's block compression (particles.dll `sub_180380810`,
//! `CBlockCompress::FastDecompress`).

use crate::error::{Result, malformed};
use crate::kv3;
use crate::{Vpk, compress, read_resource};

const WHAT: &str = "particle snapshot";

/// A snapshot: how many particles, and each attribute's values (a float's one a particle, a
/// vector's three).
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub count: usize,
    attributes: Vec<(String, usize, Vec<f32>)>,
}

impl Snapshot {
    /// Snapshot `path` (`….vsnap`).
    pub fn load(vpk: &Vpk, path: &str) -> Result<Snapshot> {
        let res = read_resource(vpk, path)?;
        let data = kv3::parse(res.data(b"DATA").ok_or_else(|| malformed(WHAT, "no DATA block"))?)?;
        let snap = res.data(b"SNAP").ok_or_else(|| malformed(WHAT, "no SNAP block"))?;
        let bytes = compress::block(snap, WHAT)?;
        let count = data.int("num_particles").and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
        let mut attributes = Vec::new();
        for a in data.array("attributes") {
            let (Some(name), Some(kind)) = (a.str("name"), a.str("type")) else { continue };
            let width = match kind {
                "float" => 1,
                "float3" | "vector" => 3,
                other => {
                    log::debug!("{WHAT} {path}: attribute {name} of type {other} left out");
                    continue;
                }
            };
            let offset = a.int("data_offset").and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
            let len = count * width;
            let values = bytes
                .get(offset..offset + len * 4)
                .ok_or_else(|| malformed(WHAT, format!("{name} past the data")))?
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            attributes.push((name.to_owned(), width, values));
        }
        Ok(Snapshot { count, attributes })
    }

    /// Attribute `name`'s value for particle `k` (a float's in the first of three), if it has
    /// the attribute.
    pub fn get(&self, name: &str, k: usize) -> Option<[f32; 3]> {
        let (_, width, values) = self.attributes.iter().find(|(n, _, _)| n == name)?;
        let at = k.checked_mul(*width)?;
        match width {
            1 => values.get(at).map(|&v| [v, 0.0, 0.0]),
            _ => values.get(at..at + 3).map(|v| [v[0], v[1], v[2]]),
        }
    }
}
