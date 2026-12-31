//! A clothed model bound folded up, opened for poses it was not made for. CS2's hostage only ever
//! kneels: where its cloth lies on cloth (the seat and the thighs on the calves, the sleeves on the
//! back) its mesh goes straight over from one to the other, and there is nothing between them.
//! Stood up, those triangles stretch from the seat to the heels. Here they are cut out, and each
//! hole they leave is closed with the smallest surface its edge spans, as the model stands with its
//! limbs spread. The vertices of that surface are copies of the edge's: they keep their places on
//! the cloth's texture, which has the parts that the mesh leaves out.

use std::collections::{HashMap, HashSet};

use glam::Vec3;

/// How much longer than bound (units) an edge gets as the model opens before its triangle counts
/// as reaching from one part to another.
const TORN: f32 = 0.8;
/// How far apart (units) vertices bound at one place may stand and still be one.
const APART: f32 = 0.05;
/// What is left between cuts, joined to nothing, is a scrap under this share of the triangles: a
/// fold that lay between the parts, not a part.
const SCRAP: f32 = 0.1;

/// The sides of a mesh's triangles: from point to point, the triangle and the side's place in it.
type Sides = HashMap<(u32, u32), (usize, usize)>;

/// The places vertices are bound at: each place's number, and the points there (where each goes,
/// and its number).
type Places = HashMap<[u32; 3], (u32, Vec<(Vec3, u32)>)>;

/// A mesh opened: its triangles, and the vertices added after its own (each the vertex it is a copy
/// of).
pub(crate) struct Unfolded {
    pub triangles: Vec<[u32; 3]>,
    pub added: Vec<u32>,
}

/// The triangles `triangles` (of vertices `bound`, `spread` as the model opens: each where it is and
/// the way it faces) with those reaching from part to part, or turned over between them, cut out and
/// the holes closed; `None` when none does.
pub(crate) fn unfold(bound: &[(Vec3, Vec3)], spread: &[(Vec3, Vec3)], triangles: &[[u32; 3]]) -> Option<Unfolded> {
    let grown = |a: u32, b: u32| spread[a as usize].0.distance(spread[b as usize].0) - bound[a as usize].0.distance(bound[b as usize].0);
    // Whether a triangle's front is the side its vertices face.
    let front = |of: &[(Vec3, Vec3)], t: &[u32; 3]| {
        let [a, b, c] = t.map(|v| of[v as usize]);
        (b.0 - a.0).cross(c.0 - a.0).dot(a.1 + b.1 + c.1) > 0.0
    };
    let reaches = |&[a, b, c]: &[u32; 3]| grown(a, b).max(grown(b, c)).max(grown(c, a)) > TORN;
    let torn: Vec<bool> = triangles.iter().map(|t| reaches(t) || front(bound, t) != front(spread, t)).collect();
    if !torn.contains(&true) {
        return None;
    }
    // Vertices bound at one place are one point of the mesh; those of them that stay together as it
    // opens (split by the texture's seams alone, not of two parts that touch there), one of the
    // cloth.
    let mut places: Places = HashMap::new();
    let mut points = 0;
    let point: Vec<(u32, u32)> = bound
        .iter()
        .zip(spread)
        .map(|((p, _), (at, _))| {
            let next = places.len() as u32;
            let (place, together) = places.entry(p.to_array().map(f32::to_bits)).or_insert((next, Vec::new()));
            let known = together.iter().find(|(other, _)| other.distance(*at) < APART).map(|(_, point)| *point);
            let point = known.unwrap_or_else(|| {
                points += 1;
                together.push((*at, points));
                points
            });
            (*place, point)
        })
        .collect();
    // The sides the mesh has, by their places in their triangles' order.
    let whole: HashSet<(u32, u32)> = triangles.iter().flat_map(|t| (0..3).map(|k| (point[t[k] as usize].0, point[t[(k + 1) % 3] as usize].0))).collect();
    // A side the mesh went on over.
    let went_on = |t: usize, k: usize| {
        let [a, b] = [k, (k + 1) % 3].map(|k| point[triangles[t][k] as usize].0);
        whole.contains(&(b, a))
    };
    let corners = |t: usize| triangles[t].map(|v| point[v as usize].1);
    // Each side by its points in its triangle's order: the triangle and the side's place in it.
    let sides = |of: &[bool]| -> Sides {
        let all = (0..triangles.len()).filter(|&t| of[t]).flat_map(|t| (0..3).map(move |k| (t, k)));
        all.map(|(t, k)| ((corners(t)[k], corners(t)[(k + 1) % 3]), (t, k))).collect()
    };
    let mut kept: Vec<bool> = torn.iter().map(|t| !t).collect();
    // What hangs by one side at a cut goes with it, so that the edge is as even as it can be.
    let mut cut = sides(&kept);
    loop {
        let hangs = |t: usize| (0..3).filter(|&k| !cut.contains_key(&(corners(t)[(k + 1) % 3], corners(t)[k])) && went_on(t, k)).count() > 1;
        let hanging: Vec<usize> = (0..triangles.len()).filter(|&t| kept[t] && hangs(t)).collect();
        if hanging.is_empty() {
            break;
        }
        hanging.into_iter().for_each(|t| kept[t] = false);
        cut = sides(&kept);
    }
    drop_scraps(&mut kept, &cut, &corners, &went_on);
    let sides = sides(&kept);

    let mut added: Vec<u32> = Vec::new();
    let mut out: Vec<[u32; 3]> = triangles.iter().zip(&kept).filter(|(_, kept)| **kept).map(|(t, _)| *t).collect();
    let open = |t: usize, k: usize| !sides.contains_key(&(corners(t)[(k + 1) % 3], corners(t)[k]));
    // The open side after `(t, k)` along the edge: around the point it ends at, from triangle to
    // triangle.
    let after = |(mut t, mut k): (usize, usize)| {
        for _ in 0..triangles.len() {
            k = (k + 1) % 3;
            match sides.get(&(corners(t)[(k + 1) % 3], corners(t)[k])) {
                Some(&next) => (t, k) = next,
                None => return Some((t, k)),
            }
        }
        None
    };
    let mut seen = vec![[false; 3]; triangles.len()];
    for t in 0..triangles.len() {
        for k in 0..3 {
            if !kept[t] || seen[t][k] || !open(t, k) {
                continue;
            }
            // Around one edge: the sides that were cut there; those the cloth always ended at (a
            // cuff) are passed over straight.
            let mut hole: Vec<u32> = Vec::new();
            let mut at = (t, k);
            while !std::mem::replace(&mut seen[at.0][at.1], true) {
                let [a, b] = [0, 1].map(|n| triangles[at.0][(at.1 + n) % 3]);
                if went_on(at.0, at.1) {
                    for v in [a, b] {
                        if hole.last().is_none_or(|&last| point[last as usize] != point[v as usize]) {
                            hole.push(v);
                        }
                    }
                }
                match after(at) {
                    Some(next) => at = next,
                    None => break,
                }
            }
            if hole.len() > 1 && hole.first().map(|&v| point[v as usize]) == hole.last().map(|&v| point[v as usize]) {
                hole.pop();
            }
            // The other way around it: the new triangles face as their neighbours do.
            hole.reverse();
            let ring: Vec<Vec3> = hole.iter().map(|&v| spread[v as usize].0).collect();
            let first = bound.len() + added.len();
            added.extend(hole);
            out.extend(close(&ring).into_iter().map(|t| t.map(|v| (first + v) as u32)));
        }
    }
    Some(Unfolded { triangles: out, added })
}

/// Takes out of `kept` the [`SCRAP`]s the cuts left.
fn drop_scraps(kept: &mut [bool], sides: &Sides, corners: &dyn Fn(usize) -> [u32; 3], went_on: &dyn Fn(usize, usize) -> bool) {
    let mut seen = vec![false; kept.len()];
    for first in 0..kept.len() {
        if !kept[first] || seen[first] {
            continue;
        }
        let (mut piece, mut cut) = (vec![first], false);
        seen[first] = true;
        let mut n = 0;
        while let Some(&t) = piece.get(n) {
            n += 1;
            let c = corners(t);
            for k in 0..3 {
                match sides.get(&(c[(k + 1) % 3], c[k])) {
                    Some(&(next, _)) if !std::mem::replace(&mut seen[next], true) => piece.push(next),
                    Some(_) => {}
                    None => cut |= went_on(t, k),
                }
            }
        }
        if cut && (piece.len() as f32) < kept.len() as f32 * SCRAP {
            piece.iter().for_each(|&t| kept[t] = false);
        }
    }
}

/// The triangles of the smallest surface over the ring of points `p` (their places in it): of every
/// way to cut the ring into triangles, the one of the least area (by the rings between two of its
/// points, the shorter first).
fn close(p: &[Vec3]) -> Vec<[usize; 3]> {
    let n = p.len();
    if n < 3 {
        return Vec::new();
    }
    // The least area of the ring from `i` to `j`, and the vertex its triangle on `i`–`j` goes to.
    let mut least = vec![(0.0f32, 0usize); n * n];
    for span in 2..n {
        for i in 0..n - span {
            let j = i + span;
            let mut best = (f32::INFINITY, i + 1);
            for k in i + 1..j {
                let area = least[i * n + k].0 + least[k * n + j].0 + (p[k] - p[i]).cross(p[j] - p[i]).length();
                if area < best.0 {
                    best = (area, k);
                }
            }
            least[i * n + j] = best;
        }
    }
    let mut out = Vec::with_capacity(n - 2);
    let mut rings = vec![(0, n - 1)];
    while let Some((i, j)) = rings.pop() {
        if j < i + 2 {
            continue;
        }
        let k = least[i * n + j].1;
        out.push([i, k, j]);
        rings.extend([(i, k), (k, j)]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many sides around each part.
    const N: u32 = 48;

    /// Two cones lying mouth to mouth, a band between the mouths, as parts of one cloth: the
    /// upper's point and mouth, then the lower's, each vertex facing out.
    fn cones(apart: f32) -> Vec<(Vec3, Vec3)> {
        let mouth = |z: f32| {
            (0..N).map(move |k| {
                let (y, x) = (std::f32::consts::TAU * k as f32 / N as f32).sin_cos();
                (Vec3::new(4.0 * x, 4.0 * y, z), Vec3::new(x, y, 0.0))
            })
        };
        let up = 0.1 + apart;
        let upper = [(Vec3::new(0.0, 0.0, up + 4.0), Vec3::Z)].into_iter().chain(mouth(up));
        upper.chain([(Vec3::new(0.0, 0.0, -4.0), Vec3::NEG_Z)]).chain(mouth(0.0)).collect()
    }

    #[test]
    fn parts_that_come_apart_are_cut_and_closed() {
        let mut triangles = Vec::new();
        for k in 0..N {
            let next = (k + 1) % N;
            let (upper, lower) = ([1 + k, 1 + next], [N + 2 + k, N + 2 + next]);
            triangles.push([0, upper[0], upper[1]]);
            triangles.push([N + 1, lower[1], lower[0]]);
            triangles.push([upper[0], lower[0], upper[1]]);
            triangles.push([upper[1], lower[0], lower[1]]);
        }
        assert!(unfold(&cones(0.0), &cones(0.5), &triangles).is_none(), "cloth that only gives is left alone");
        let bound = cones(0.0);
        let opened = unfold(&bound, &cones(20.0), &triangles).unwrap();
        // The band gone, a lid over each mouth.
        assert_eq!(opened.triangles.len() as u32, 2 * N + 2 * (N - 2));
        let source = |v: u32| (v as usize).checked_sub(bound.len()).map_or(v, |added| opened.added[added]);
        let part = |v: u32| source(v) > N;
        assert!(opened.triangles.iter().all(|&[a, b, c]| part(a) == part(b) && part(b) == part(c)), "nothing reaches across");
        // Every side is met by one going the other way: no hole, and the lids face out as the
        // cones do.
        let sides: Vec<(u32, u32)> = opened.triangles.iter().flat_map(|t| (0..3).map(|k| (source(t[k]), source(t[(k + 1) % 3])))).collect();
        assert!(sides.iter().all(|&(a, b)| sides.iter().filter(|&&s| s == (b, a)).count() == 1));
    }
}
