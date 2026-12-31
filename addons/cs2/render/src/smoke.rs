//! CS2's smoke grenade volume as its simulation builds it, before anything is drawn:
//!
//! - the server's (server.dll `SmokeVolume`, smokegrenade_projectile.cpp): a 32³ grid of 20-unit
//!   voxels around the detonation, a voxel solid where the world overlaps its cube
//!   (`VoxelOctree::Voxelize`), a breadth-first walk from the detonation (`sub_1809B7150`,
//!   `sub_1809B4880`) choosing 40 emitters, never two side by side, the ones nearly above the centre
//!   lifted by up to 29 units;
//! - the client's (client.dll cs_smoke_volume_visual.cpp): density injected once around the
//!   emitters (`sub_1807D6DF0`), then each server frame a diffusion between face neighbours
//!   (`sub_1807D75F0`) and the volume's brick of texels (`sub_1807DAC40`: this frame's density and
//!   the last's).

use glam::Vec3;

/// Voxels along an edge of the grid, their size (units), the grid's half extent in voxels.
pub const DIM: usize = 32;
pub const VOXELS: usize = DIM * DIM * DIM;
pub const VOXEL_SIZE: f32 = 20.0;
const HALF: f32 = 16.0;
/// Emitters the server's walk chooses, and is content with.
pub const EMITTERS: usize = 40;
/// A voxel's density when full (`sub_1807D3DD0`: density / 50 is what the texels hold).
pub const FULL: f32 = 50.0;
/// What an emitter puts into each neighbour once (`vol+260` 50, halved).
const INJECT: f32 = FULL * 0.5;
/// The density over which a voxel wakes its neighbours.
const WAKE: f32 = 5.0;
/// How far the voxels nearly above the centre are lifted (units) and how upward they must lie.
const LIFT: f32 = 29.0;
const LIFT_FROM: f32 = 0.8;

/// The 26 neighbours in the order both walks visit them (server `0x1818D3BB0`, client `0x181BC5E00`).
const AROUND: [[i32; 3]; 26] = [
    [-1, 0, 0], [-1, 1, 0], [0, 1, 0], [1, 1, 0], [1, 0, 0], [1, -1, 0], [0, -1, 0], [-1, -1, 0],
    [-1, 0, 1], [-1, 1, 1], [0, 1, 1], [1, 1, 1], [1, 0, 1], [1, -1, 1], [0, -1, 1], [-1, -1, 1],
    [0, 0, 1],
    [-1, 0, -1], [-1, 1, -1], [0, 1, -1], [1, 1, -1], [1, 0, -1], [1, -1, -1], [0, -1, -1], [-1, -1, -1],
    [0, 0, -1],
];
/// The 6 face neighbours (server `0x1818D3B60`, client `0x181BC5DB0`): −x, +x, −y, +y, −z, +z.
const FACES: [[i32; 3]; 6] = [[-1, 0, 0], [1, 0, 0], [0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1]];
/// How readily density comes in from each face neighbour (`sub_1807D75F0`'s switch): sideways
/// 1.25 along the neighbour's flow, else 0.9; from below 0.79, from above 1.2.
const ALONG_FLOW: f32 = 1.25;
const ACROSS_FLOW: f32 = 0.9;
const FROM_BELOW: f32 = 0.79;
const FROM_ABOVE: f32 = 1.2;
/// The flow a sideways neighbour must have towards a voxel for [`ALONG_FLOW`].
const FLOWING: f32 = 0.2;

/// What the walks ask of the world.
pub trait World {
    /// The world's solid overlaps the cube of half size `half` around `centre` (the server's box
    /// trace of no length, mask 12289).
    fn overlaps(&self, centre: Vec3, half: f32) -> bool;
    /// `p` is in the world's solid.
    fn solid(&self, p: Vec3) -> bool;
    /// How far along the line from `from` to `to` (0..1) the solid starts, if it does.
    fn trace(&self, from: Vec3, to: Vec3) -> Option<f32>;
    /// The straight line from `from` to `to` meets no solid.
    fn clear(&self, from: Vec3, to: Vec3) -> bool {
        !self.solid(from) && !self.solid(to) && self.trace(from, to).is_none()
    }
}

/// A voxel's place in the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Voxel {
    pub x: u8,
    pub y: u8,
    pub z: u8,
}

impl Voxel {
    /// Its index in the grid's Morton order (x in bit 0, y bit 1, z bit 2 of each level).
    pub fn morton(self) -> usize {
        let spread = |v: u8| {
            let mut out = 0usize;
            for bit in 0..5 {
                out |= usize::from((v >> bit) & 1) << (3 * bit);
            }
            out
        };
        spread(self.x) | spread(self.y) << 1 | spread(self.z) << 2
    }

    /// Its index in a brick of texels, rows of x, then y, then z.
    pub fn linear(self) -> usize {
        usize::from(self.x) + DIM * (usize::from(self.y) + DIM * usize::from(self.z))
    }

    pub fn from_morton(m: usize) -> Voxel {
        let gather = |shift: usize| {
            let mut out = 0u8;
            for bit in 0..5 {
                out |= (((m >> (3 * bit + shift)) & 1) as u8) << bit;
            }
            out
        };
        Voxel { x: gather(0), y: gather(1), z: gather(2) }
    }

    fn offset(self, d: [i32; 3]) -> Option<Voxel> {
        let one = |v: u8, d: i32| u8::try_from(i32::from(v) + d).ok().filter(|&v| usize::from(v) < DIM);
        Some(Voxel { x: one(self.x, d[0])?, y: one(self.y, d[1])?, z: one(self.z, d[2])? })
    }
}

/// The grid around a detonation: which voxels are solid (asked of the world once each).
pub struct Grid<'a> {
    pub centre: Vec3,
    world: &'a dyn World,
    solid: Vec<Option<bool>>,
}

impl<'a> Grid<'a> {
    pub fn new(world: &'a dyn World, centre: Vec3) -> Grid<'a> {
        Grid { centre, world, solid: vec![None; VOXELS] }
    }

    /// The grid with every voxel's solidity known (by Morton index).
    pub fn known(world: &'a dyn World, centre: Vec3, solid: &[bool]) -> Grid<'a> {
        Grid { centre, world, solid: solid.iter().map(|&s| Some(s)).collect() }
    }

    /// The voxel holding `p` (`sub_1809D0980`: (p − centre)·0.05 + 16), if inside.
    pub fn voxel(&self, p: Vec3) -> Option<Voxel> {
        let v = (p - self.centre) / VOXEL_SIZE + Vec3::splat(HALF);
        let one = |c: f32| (c >= 0.0 && c < DIM as f32).then_some(c as u8);
        Some(Voxel { x: one(v.x)?, y: one(v.y)?, z: one(v.z)? })
    }

    /// A voxel's centre.
    pub fn centre_of(&self, v: Voxel) -> Vec3 {
        self.centre + (Vec3::new(f32::from(v.x), f32::from(v.y), f32::from(v.z)) - Vec3::splat(HALF)) * VOXEL_SIZE + Vec3::splat(VOXEL_SIZE * 0.5)
    }

    /// The world overlaps the voxel's cube.
    pub fn solid(&mut self, v: Voxel) -> bool {
        let m = v.morton();
        if let Some(s) = self.solid[m] {
            return s;
        }
        let s = self.world.overlaps(self.centre_of(v), VOXEL_SIZE * 0.5);
        self.solid[m] = Some(s);
        s
    }
}

/// How far about the grenade another place is looked for to start its smoke from (voxels each
/// way) [INFERENCE: CS2's server tries the last 16 places of the grenade, 20 units apart, and
/// a ring 40 units around it].
const PLACES: i32 = 3;
/// Steps out of a solid the grenade is in (units): a server's coordinates in eighths of a unit,
/// then a thin brush.
const OUT: [f32; 4] = [0.25, 1.0, 4.0, 16.0];
/// How far under the place told the ground is looked for that the grenade lay on (a server's own
/// cloud is told of 50 over it), and how far over it the grid's voxels begin (units): from the
/// ground itself, some would be partly in it by the rounding of its height alone.
const GROUND: f32 = 64.0;
const OVER_GROUND: f32 = 0.5;
/// What the smoke fills on past CS2's emitters, for it to hide what the original's cloud hides:
/// that far across from the grenade, above it and below it (units). The original's inner puffs,
/// 200 units wide, stand 45 to 110 off it and 45 to 60 above; CS2's 40 emitters end the smoke
/// 125 above an open floor [measured].
const COVER: Vec3 = Vec3::new(110.0, 110.0, 130.0);

/// Where the smoke of a grenade told to have gone off at `at` stands, its grid's centre: out of
/// the solid that may be in (the nearest way, up first), then on the ground under it. `None`:
/// solid all about.
pub fn stand(world: &dyn World, at: Vec3) -> Option<Vec3> {
    let around = || std::iter::once([0, 0, 1]).chain(AROUND);
    let from = if world.solid(at) {
        OUT.iter().flat_map(|&reach| around().map(move |d| at + Vec3::from(d.map(|c| c as f32)) * reach)).find(|&p| !world.solid(p))?
    } else {
        at
    };
    let Some(down) = world.trace(from, from - Vec3::Z * GROUND) else { return Some(from) };
    Some(from.with_z(from.z - down * GROUND + OVER_GROUND))
}

/// A smoke's emitters, in the order found: the server's walk from the grid's centre; while
/// it finds fewer than [`EMITTERS`] (a corner, a slope: every voxel by the grenade is partly in
/// the solid; a hollow too small), from the next open place about it that a line reaches, the
/// nearest first, and the fullest of them where none has as many (`sub_1809ABBC0`, of the
/// places the grenade was at). None: nothing open about it.
pub fn emitters(grid: &mut Grid) -> Vec<Voxel> {
    let from = grid.centre;
    let mut seen = vec![false; VOXELS];
    let mut queue = std::collections::VecDeque::new();
    seed(grid, from, &mut queue, &mut seen);
    let higher = from + Vec3::Z * VOXEL_SIZE;
    if queue.is_empty() && grid.world.clear(from, higher) {
        seed(grid, higher, &mut queue, &mut seen);
    }
    let mut best = walk(grid, queue, &mut seen);
    if best.len() >= EMITTERS {
        return best;
    }
    let Some(own) = grid.voxel(from) else { return best };
    let reach = || -PLACES..=PLACES;
    let mut places: Vec<Voxel> = reach().flat_map(|z| reach().flat_map(move |y| reach().map(move |x| [x, y, z]))).filter_map(|d| own.offset(d)).collect();
    places.sort_by(|a, b| grid.centre_of(*a).distance_squared(from).total_cmp(&grid.centre_of(*b).distance_squared(from)));
    for place in places {
        // What an earlier walk went through holds no more than it found.
        if seen[place.morton()] || grid.solid(place) || !grid.world.clear(from, grid.centre_of(place)) {
            continue;
        }
        seen[place.morton()] = true;
        let found = walk(grid, [place].into(), &mut seen);
        if found.len() > best.len() {
            best = found;
        }
        if best.len() >= EMITTERS {
            break;
        }
    }
    best
}

/// The seed (`sub_1809B7150`): the voxel of `from` if open, else the open face neighbours a line
/// from it reaches (`sub_1809CF100`).
fn seed(grid: &mut Grid, from: Vec3, queue: &mut std::collections::VecDeque<Voxel>, seen: &mut [bool]) {
    let Some(v) = grid.voxel(from) else { return };
    if !grid.solid(v) {
        seen[v.morton()] = true;
        queue.push_back(v);
        return;
    }
    for n in FACES {
        let Some(nb) = v.offset(n) else { continue };
        if grid.world.clear(from, grid.centre_of(nb)) && !grid.solid(nb) {
            seen[nb.morton()] = true;
            queue.push_back(nb);
        }
    }
}

/// The walk (`sub_1809B4880`) from the voxels of `queue` through the open ones not `seen` yet:
/// an emitter where neither the voxel nor any neighbour in the grid has been an emitter's
/// target yet, [`EMITTERS`] of them, then the rest of [`COVER`]'s (not CS2's).
fn walk(grid: &mut Grid, mut queue: std::collections::VecDeque<Voxel>, seen: &mut [bool]) -> Vec<Voxel> {
    let mut targeted = vec![0u8; VOXELS];
    let mut out = Vec::new();
    while let Some(v) = queue.pop_front() {
        let at = grid.centre_of(v);
        if out.len() >= EMITTERS && ((at - grid.centre) / COVER).length_squared() > 1.0 {
            continue;
        }
        let mut near = 0u32;
        for n in AROUND {
            let Some(nb) = v.offset(n) else { continue };
            near += u32::from(targeted[nb.morton()]);
            if !seen[nb.morton()] {
                seen[nb.morton()] = true;
                if !grid.solid(nb) {
                    queue.push_back(nb);
                }
            }
        }
        if targeted[v.morton()] != 0 || near != 0 {
            continue;
        }
        // Lifted when nearly straight above the centre.
        let up = (at - grid.centre).normalize_or_zero().z;
        let lift = if up > LIFT_FROM { up * LIFT } else { 0.0 };
        let target = grid.voxel(at + Vec3::Z * lift).filter(|&t| t == v || !grid.solid(t)).unwrap_or(v);
        targeted[target.morton()] += 1;
        out.push(target);
    }
    out
}

/// The client's volume: each voxel's density and flow, double-buffered as the client keeps them,
/// which voxels take part, the emitters (each with how blocked it is), and the brick of texels it
/// uploads.
pub struct Volume {
    solid: Vec<bool>,
    /// The grid's centre (the detonation).
    pub centre: Vec3,
    emitters: Vec<(Voxel, f32)>,
    density: [Vec<f32>; 2],
    flow: [Vec<Vec3>; 2],
    active: [Vec<bool>; 2],
    current: usize,
    inject: bool,
    /// Past the server's 19 s (`vol+1093640`): the emitters stop, the density fades by half as
    /// much a frame.
    pub late: bool,
    texels: Vec<u8>,
}

/// Emitters nearer the centre than this keep emitting (`sub_1807D6DF0`: 80 units).
const NEAR_CENTRE: f32 = 80.0;
/// How a blocked emitter clears each frame, and the neighbours' mean density (0..1) that counts
/// as smoke around it (`sub_1807BFDD0`).
const UNBLOCK: f32 = 0.8;
const SMOKE_AROUND: f32 = 0.2;
/// An emitter counts as open under this blocking; with fewer open, each may hold up to 3.5
/// times a full voxel.
const OPEN: f32 = 0.01;
const MOST: f32 = 3.5;

impl Volume {
    /// The volume over `solid` (by Morton index) of the grid around `centre`, with the server's
    /// `emitters` (all open).
    pub fn new(solid: Vec<bool>, centre: Vec3, emitters: Vec<Voxel>) -> Volume {
        Volume {
            solid,
            centre,
            emitters: emitters.into_iter().map(|e| (e, 0.0)).collect(),
            density: [vec![0.0; VOXELS], vec![0.0; VOXELS]],
            flow: [vec![Vec3::ZERO; VOXELS], vec![Vec3::ZERO; VOXELS]],
            active: [vec![false; VOXELS], vec![false; VOXELS]],
            current: 0,
            inject: true,
            late: false,
            texels: vec![0; VOXELS * 4],
        }
    }

    /// A voxel's density as the texels hold it (0..1).
    pub fn density(&self, v: Voxel) -> f32 {
        (self.density[self.current][v.morton()] / FULL).clamp(0.0, 1.0)
    }

    /// One server frame (`sub_1807C0AE0`): the first injects, then every active voxel takes from
    /// its neighbours, the two buffers are made one again, and the texels follow.
    pub fn step(&mut self) {
        let (cur, other) = (self.current, 1 - self.current);
        if self.inject {
            // `sub_1807D6DF0`, the first frame: each emitter's open, inactive neighbours get
            // density; it is active.
            for i in 0..self.emitters.len() {
                let e = self.emitters[i].0;
                for n in AROUND {
                    let Some(nb) = e.offset(n) else { continue };
                    let m = nb.morton();
                    if !self.active[cur][m] && !self.solid[m] {
                        let d = self.density[cur][m] + INJECT;
                        self.density[cur][m] = d;
                        self.density[other][m] = d;
                        self.active[cur][m] = true;
                    }
                }
                self.active[cur][e.morton()] = true;
            }
            self.inject = false;
        } else {
            self.emit();
        }
        for m in 0..VOXELS {
            if self.active[cur][m] {
                self.update(Voxel::from_morton(m));
            }
        }
        for m in 0..VOXELS {
            if self.active[cur][m] {
                self.density[cur][m] = self.density[other][m];
                self.flow[cur][m] = self.flow[other][m];
            }
            let a = self.active[cur][m] || self.active[other][m];
            self.active[cur][m] = a;
            self.active[other][m] = a;
        }
        self.current = other;
        self.write_texels();
    }

    /// `sub_1807D6DF0`'s other frames: each emitter adds to its voxel what its blocking lets
    /// through, a blocked one clearing once there is smoke around it or it is near the centre.
    fn emit(&mut self) {
        let (cur, other) = (self.current, 1 - self.current);
        let open = self.emitters.iter().filter(|(_, b)| *b < OPEN).count();
        let most = ((1.0 - open as f32 / EMITTERS as f32) * MOST).max(1.0);
        for i in 0..self.emitters.len() {
            let (e, mut blocked) = self.emitters[i];
            let m = e.morton();
            if self.late {
                self.density[cur][m] = 0.0;
            } else {
                let at = self.centre + (Vec3::new(f32::from(e.x), f32::from(e.y), f32::from(e.z)) - Vec3::splat(HALF)) * VOXEL_SIZE + Vec3::splat(VOXEL_SIZE * 0.5);
                if at.distance(self.centre) <= NEAR_CENTRE {
                    blocked *= UNBLOCK;
                } else if self.smoke_around(e) {
                    if blocked > 0.0 {
                        blocked *= UNBLOCK;
                    }
                } else {
                    blocked = 1.0;
                }
                self.emitters[i].1 = blocked;
                self.density[cur][m] = (most * FULL).min((1.0 - blocked) * FULL + self.density[cur][m]);
            }
            self.active[cur][m] = true;
            self.density[other][m] = self.density[cur][m];
            self.flow[other][m] = self.flow[cur][m];
        }
    }

    /// `sub_1807BFDD0`: the face neighbours' mean density (inactive ones none) passes
    /// [`SMOKE_AROUND`].
    fn smoke_around(&self, e: Voxel) -> bool {
        let cur = self.current;
        let sum: f32 = FACES.iter().filter_map(|&d| e.offset(d)).filter(|nb| self.active[cur][nb.morton()]).map(|nb| (self.density[cur][nb.morton()] / FULL).clamp(0.0, 1.0)).sum();
        sum / 6.0 > SMOKE_AROUND
    }

    /// `sub_1807D75F0` for voxel `v`: what flows in from each face neighbour, the flow it is left
    /// with, its fading.
    fn update(&mut self, v: Voxel) {
        let (cur, other) = (self.current, 1 - self.current);
        let m = v.morton();
        if self.solid[m] {
            self.density[other][m] = 0.0;
            return;
        }
        let own = (self.density[other][m] / FULL).clamp(0.0, 1.0);
        let mut around = [0.0f32; 6];
        // The solid faces' normals, each at its face.
        let mut walls = [Vec3::ZERO; 6];
        let mut taken = 0.0;
        for (k, d) in FACES.iter().enumerate() {
            let dir = Vec3::new(d[0] as f32, d[1] as f32, d[2] as f32);
            let Some(nb) = v.offset(*d).filter(|nb| !self.solid[nb.morton()]) else {
                walls[k] = -dir;
                continue;
            };
            let n = nb.morton();
            let theirs = self.density[cur][n];
            around[k] = theirs;
            let k_in = match k {
                0..=3 => {
                    if (-dir).dot(self.flow[cur][n]) > FLOWING {
                        ALONG_FLOW
                    } else {
                        ACROSS_FLOW
                    }
                }
                4 => FROM_BELOW,
                _ => FROM_ABOVE,
            };
            let flow = theirs / 6.0 * ((1.0 - own) * k_in);
            taken += flow;
            self.density[other][n] = (self.density[other][n] - flow).max(0.0);
            if !self.active[cur][n] && self.density[cur][m] > WAKE {
                self.active[other][n] = true;
            }
        }
        // Voxels on the grid's faces only fade.
        let edge = |c: u8| c == 0 || usize::from(c) >= DIM - 1;
        if edge(v.x) || edge(v.y) || edge(v.z) {
            self.density[other][m] *= 0.3;
            return;
        }
        self.density[other][m] += taken;
        let mut flow = Vec3::new(around[0] - around[1], around[2] - around[3], 0.0);
        for w in &walls {
            flow -= *w * flow.dot(*w);
        }
        self.flow[other][m] = flow.normalize_or_zero();
        let fade = if self.late { 0.5 } else { 1.0 };
        self.density[other][m] = (self.density[other][m] - fade * 0.5).max(0.0);
    }

    /// `sub_1807DAC40`: each active voxel's texel takes this frame's density in green and alpha,
    /// last frame's in red and blue; its solid face neighbours take its density in green, none in
    /// alpha (the first voxel to reach one sets it).
    fn write_texels(&mut self) {
        let mut walled = vec![false; VOXELS];
        for m in 0..VOXELS {
            if !self.active[self.current][m] {
                continue;
            }
            let v = Voxel::from_morton(m);
            let b = (self.density(v) * 255.0) as u8;
            let t = v.linear() * 4;
            self.texels[t] = self.texels[t + 1];
            self.texels[t + 2] = self.texels[t + 3];
            self.texels[t + 1] = b;
            self.texels[t + 3] = b;
            for d in FACES {
                let Some(nb) = v.offset(d) else { continue };
                if !self.solid[nb.morton()] || walled[nb.morton()] {
                    continue;
                }
                walled[nb.morton()] = true;
                let t = nb.linear() * 4;
                self.texels[t] = self.texels[t + 1];
                self.texels[t + 2] = self.texels[t + 3];
                self.texels[t + 1] = b;
                self.texels[t + 3] = 0;
            }
        }
    }

    /// The brick of texels (RGBA8, x fastest, 32³).
    pub fn texels(&self) -> &[u8] {
        &self.texels
    }

    /// The active voxels' bounds, grown by two voxels, in voxels (min, max), if any.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let mut out: Option<(Vec3, Vec3)> = None;
        for m in (0..VOXELS).filter(|&m| self.active[self.current][m]) {
            let v = Voxel::from_morton(m);
            let p = Vec3::new(f32::from(v.x), f32::from(v.y), f32::from(v.z));
            out = Some(out.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))));
        }
        out.map(|(lo, hi)| (lo - Vec3::splat(2.0), hi + Vec3::splat(2.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The solid is these boxes (from, to).
    struct Boxes(Vec<(Vec3, Vec3)>);

    impl World for Boxes {
        fn overlaps(&self, centre: Vec3, half: f32) -> bool {
            self.0.iter().any(|(lo, hi)| (centre - half).cmplt(*hi).all() && (centre + half).cmpgt(*lo).all())
        }

        fn solid(&self, p: Vec3) -> bool {
            self.0.iter().any(|(lo, hi)| p.cmpgt(*lo).all() && p.cmplt(*hi).all())
        }

        fn trace(&self, from: Vec3, to: Vec3) -> Option<f32> {
            let along = to - from;
            let entry = |(lo, hi): &(Vec3, Vec3)| {
                let (a, b) = ((*lo - from) / along, (*hi - from) / along);
                let (mut enter, mut leave) = (0.0f32, 1.0f32);
                for k in 0..3 {
                    if along[k] == 0.0 {
                        if from[k] <= lo[k] || from[k] >= hi[k] {
                            return None;
                        }
                    } else {
                        enter = enter.max(a[k].min(b[k]));
                        leave = leave.min(a[k].max(b[k]));
                    }
                }
                (enter < leave).then_some(enter)
            };
            self.0.iter().filter_map(entry).min_by(f32::total_cmp)
        }
    }

    const FAR: f32 = 4096.0;

    /// The floor under z 0, and everything of `walls`.
    fn room(walls: &[(Vec3, Vec3)]) -> Boxes {
        Boxes(std::iter::once((Vec3::new(-FAR, -FAR, -FAR), Vec3::new(FAR, FAR, 0.0))).chain(walls.iter().copied()).collect())
    }

    /// The smoke of a grenade that went off at `at`, ten seconds old, and how many emitters it has.
    fn smoke(world: &Boxes, at: Vec3) -> Option<(usize, Volume)> {
        let centre = stand(world, at)?;
        let mut grid = Grid::new(world, centre);
        let emitters = emitters(&mut grid);
        let solid = (0..VOXELS).map(|m| grid.solid(Voxel::from_morton(m))).collect();
        let count = emitters.len();
        let mut volume = Volume::new(solid, centre, emitters);
        for _ in 0..100 {
            volume.step();
        }
        Some((count, volume))
    }

    /// How dense the smoke is at `p` (0..1).
    fn at(volume: &Volume, p: Vec3) -> f32 {
        let v = ((p - volume.centre) / VOXEL_SIZE + HALF).as_ivec3().to_array();
        volume.density(Voxel { x: v[0] as u8, y: v[1] as u8, z: v[2] as u8 })
    }

    #[test]
    fn a_grenade_in_a_corner_makes_a_whole_smoke_whichever_way_the_corner_looks() {
        for (x, y) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
            // The grenade against both walls and on the floor; and told a little in them.
            for off in [0.03, 0.0, -0.1] {
                let far = |c: f32| if c > 0.0 { (off, FAR) } else { (-FAR, -off) };
                let ((x0, x1), (y0, y1)) = (far(x), far(y));
                let world = room(&[(Vec3::new(x0, -FAR, -FAR), Vec3::new(x1, FAR, FAR)), (Vec3::new(-FAR, y0, -FAR), Vec3::new(FAR, y1, FAR))]);
                let (count, volume) = smoke(&world, Vec3::new(0.0, 0.0, off)).unwrap();
                assert!(count >= EMITTERS, "corner {x} {y}, {off} off it: {count}");
                let body = at(&volume, Vec3::new(-50.0 * x, -50.0 * y, 50.0));
                assert!(body > 0.5, "corner {x} {y}, {off} off it: {body}");
            }
        }
    }

    #[test]
    fn a_smoke_fills_a_corridor_64_units_wide_from_wall_to_wall() {
        // Along x, the grid never in step with the walls; the grenade against one, and between.
        for y in [0.02, 7.0, 13.0, 32.0, 63.98] {
            let world = room(&[(Vec3::new(-FAR, -FAR, -FAR), Vec3::new(FAR, 0.0, FAR)), (Vec3::new(-FAR, 64.0, -FAR), Vec3::new(FAR, FAR, FAR))]);
            let (count, volume) = smoke(&world, Vec3::new(0.0, y, 0.0)).unwrap();
            assert!(count >= EMITTERS, "{y}: {count}");
            // Whoever looks along it looks through it: dense across, up to a voxel off the walls.
            for across in [21.0, 32.0, 43.0] {
                let deep: f32 = (-5..=5).map(|k| at(&volume, Vec3::new(k as f32 * 20.0 + 5.0, across, 45.0))).sum();
                assert!(deep > 4.0, "from {y}, looking along at {across}: {deep}");
            }
        }
    }

    #[test]
    fn a_smoke_in_a_closet_stays_in_it() {
        // 100 units square and 80 high, its walls thinner than a voxel.
        let wall = |from: [f32; 3], to: [f32; 3]| (Vec3::from(from), Vec3::from(to));
        let world = room(&[
            wall([-58.0, -58.0, 0.0], [-50.0, 58.0, 88.0]),
            wall([50.0, -58.0, 0.0], [58.0, 58.0, 88.0]),
            wall([-58.0, -58.0, 0.0], [58.0, -50.0, 88.0]),
            wall([-58.0, 50.0, 0.0], [58.0, 58.0, 88.0]),
            wall([-58.0, -58.0, 80.0], [58.0, 58.0, 88.0]),
        ]);
        let (count, volume) = smoke(&world, Vec3::new(49.9, 49.9, 0.0)).unwrap();
        assert!((1..EMITTERS).contains(&count), "{count}");
        assert!(at(&volume, Vec3::new(0.0, 0.0, 40.0)) > 0.5);
        for out in [Vec3::new(75.0, 0.0, 40.0), Vec3::new(0.0, -75.0, 40.0), Vec3::new(70.0, 70.0, 10.0), Vec3::new(0.0, 0.0, 105.0)] {
            assert_eq!(at(&volume, out), 0.0, "{out}");
        }
    }

    #[test]
    fn a_smoke_told_of_over_the_ground_stands_on_it() {
        let (_, volume) = smoke(&room(&[]), Vec3::new(0.0, 0.0, 50.0)).unwrap();
        for (x, y) in [(5.0, 5.0), (-75.0, 5.0), (5.0, 75.0)] {
            assert!(at(&volume, Vec3::new(x, y, 10.0)) > 0.5, "{x} {y}");
        }
    }

    #[test]
    fn nothing_stands_in_the_solid() {
        assert!(smoke(&room(&[]), Vec3::new(0.0, 0.0, -100.0)).is_none());
        assert!(smoke(&room(&[]), Vec3::new(0.0, 0.0, -3.0)).is_some());
    }
}
