//! How a chicken gets after the player: over the ground and up what it can step on, by the way the
//! player went where the straight one is closed, on its wings over the rest, afloat on the water;
//! and, once it is too far behind or can get no nearer, there at once.

use std::collections::VecDeque;

use glam::{Vec2, Vec3};

/// What a chicken goes by of the level.
pub trait Ground {
    /// How far along the line from `from` to `to` (0..1) something solid starts, and its normal.
    fn hit(&self, from: Vec3, to: Vec3) -> Option<(f32, Vec3)>;
    /// How far over `p` the top of the water it is in is, `most` at the most; `None` out of it.
    fn water_over(&self, p: Vec3, most: f32) -> Option<f32>;
}

impl Ground for cs2_level::Solids<'_> {
    fn hit(&self, from: Vec3, to: Vec3) -> Option<(f32, Vec3)> {
        cs2_level::Solids::hit(self, from.to_array(), to.to_array()).map(|(share, normal)| (share, Vec3::from(normal)))
    }

    fn water_over(&self, p: Vec3, most: f32) -> Option<f32> {
        cs2_level::Solids::water_over(self, p.to_array(), most)
    }
}

const UP: Vec3 = Vec3::Z;
/// What a chicken steps up and down as it runs (the player's `sv_stepsize`), and how tall it is.
const STEP: f32 = 18.0;
const TALL: f32 = 20.0;
/// From its middle to its breast.
const GIRTH: f32 = 8.0;
/// How deep a chicken floats, and how much water over it is looked through.
const DRAUGHT: f32 = 5.0;
const DEEPEST: f32 = 512.0;
/// The floor this far under the player in the air is still the one they are on (a jump's).
const HOP: f32 = 72.0;
/// Where the player went is kept in places this far apart, so many of them; nobody goes further
/// than that last in a frame, but by a spawn or a teleport.
const APART: f32 = 24.0;
const TRAIL: usize = 256;
const LEAP: f32 = 400.0;
/// Left this far behind, a chicken is there at once.
const LOST: f32 = 1400.0;
/// How often it looks for its way, and how many places of the trail it looks for.
const LOOK: f32 = 0.12;
const PLACES: usize = 8;
/// Speeds, units a second: the slowest it runs, the fastest however fast the player goes, and what
/// it gains or loses of it a second.
const RUN: f32 = 70.0;
const FASTEST: f32 = 900.0;
const QUICK: f32 = 480.0;
const ACCELERATION: f32 = 1200.0;
/// The player slower than this stands.
const STILL: f32 = 40.0;
/// In the air: the speed it leaves the ground with, its fastest up and down and to a floor right
/// under it, how fast it gets to them, and how high over a floor it flies to.
const LEAVES: f32 = 160.0;
const CLIMBS: f32 = 320.0;
const DIVES: f32 = 600.0;
const SETTLES: f32 = 150.0;
const LIFT: f32 = 1600.0;
const DROP: f32 = 700.0;
const HOVER: f32 = 8.0;
/// It is over a place this near to right over it, and there this near to it.
const OVER: f32 = 24.0;
const THERE: f32 = 10.0;
/// Gone no further than this in so many seconds, and not there, it can get no nearer.
const NEARER: f32 = 12.0;
const GIVES_UP: f32 = 2.0;
/// Against a wall for so long, it takes to its wings.
const BLOCKED: f32 = 0.35;
/// How fast it turns as it goes (degrees a second), how fast its picture catches up on a step, and
/// how fast its aim moves over to where its place by a running player is by its last look.
const TURNS: f32 = 540.0;
const CATCHES_UP: f32 = 14.0;
const SHIFTS: f32 = 6.0;

/// How many degrees from `from` to `to`, the short way, left positive.
pub(crate) fn degrees_to(from: f32, to: f32) -> f32 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}

/// The way `v` goes seen from above, degrees.
pub(crate) fn heading(v: Vec2) -> f32 {
    v.y.atan2(v.x).to_degrees()
}

fn towards(degrees: f32) -> Vec3 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Vec3::new(cos, sin, 0.0)
}

fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, v.y, 0.0)
}

/// What a chicken stands on: how high it is there, in water, on the level.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Footing {
    z: f32,
    water: bool,
    level: bool,
}

/// What there is to stand on at `p`, no higher than `up` over it (which is free) and `down` under
/// it: the floor, or the water where it is too deep to stand in, under what is over that.
fn footing(ground: &dyn Ground, p: Vec3, up: f32, down: f32) -> Option<Footing> {
    let afloat = |over: Vec3| {
        let depth = ground.water_over(over, DEEPEST)?;
        let depth = ground.hit(over, over + UP * depth).map_or(depth, |(share, _)| depth * share);
        // (One afloat is just so deep.)
        (depth + 1.5 > DRAUGHT).then_some(Footing { z: over.z + depth - DRAUGHT, water: true, level: true })
    };
    if let Some(water) = afloat(p + UP) {
        return Some(water);
    }
    let (share, normal) = ground.hit(p + UP * up, p - UP * down)?;
    let z = p.z + up - share * (up + down);
    afloat(Vec3::new(p.x, p.y, z + 1.0)).or(Some(Footing { z, water: false, level: normal.z > 0.99 }))
}

/// How much room there is over `p`, a step at the most.
fn room(ground: &dyn Ground, p: Vec3) -> f32 {
    ground.hit(p + UP, p + UP * STEP).map_or(STEP, |(share, _)| 1.0 + share * (STEP - 1.0) - 0.5)
}

/// The player the flock runs after.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leader {
    /// Where their feet are, how high over them their eyes, and how they move.
    pub feet: Vec3,
    pub eyes: f32,
    pub velocity: Vec3,
    pub on_ground: bool,
    /// Which way they look (degrees).
    pub yaw: f32,
}

/// A place the player was: on a floor, or in the air.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spot {
    at: Vec3,
    floor: bool,
}

impl Spot {
    fn of(ground: &dyn Ground, leader: &Leader) -> Spot {
        if leader.on_ground {
            return Spot { at: leader.feet, floor: true };
        }
        match footing(ground, leader.feet, STEP, HOP) {
            Some(under) => Spot { at: leader.feet.with_z(under.z), floor: true },
            None => Spot { at: leader.feet, floor: false },
        }
    }
}

/// Where the player went, and how they go now.
#[derive(Debug)]
pub(crate) struct Trail {
    /// The places they were, the newest last, and how many there were before the first of them.
    spots: VecDeque<Spot>,
    gone: usize,
    now: Spot,
    pub(crate) speed: f32,
    /// Which way they went last (degrees): the flock is behind.
    heading: f32,
}

impl Trail {
    pub(crate) fn new(ground: &dyn Ground, leader: &Leader) -> Trail {
        let now = Spot::of(ground, leader);
        Trail { spots: VecDeque::from([now]), gone: 0, now, speed: 0.0, heading: leader.yaw }
    }

    /// The player is there a frame later; whether they got there as nobody walks: the trail starts
    /// anew, whoever is on it is to be there at once.
    pub(crate) fn follow(&mut self, ground: &dyn Ground, leader: &Leader, dt: f32) -> bool {
        let now = Spot::of(ground, leader);
        if now.at.distance(self.now.at) > LEAP {
            *self = Trail { gone: self.end(), ..Trail::new(ground, leader) };
            return true;
        }
        (self.now, self.speed) = (now, leader.velocity.truncate().length());
        if self.speed > STILL {
            self.heading += degrees_to(self.heading, heading(leader.velocity.truncate())).clamp(-240.0 * dt, 240.0 * dt);
        }
        if self.spots.back().is_none_or(|last| last.at.distance(now.at) >= APART) {
            self.spots.push_back(now);
            if self.spots.len() > TRAIL {
                self.spots.pop_front();
                self.gone += 1;
            }
        }
        false
    }

    /// Past the newest place's number.
    fn end(&self) -> usize {
        self.gone + self.spots.len()
    }

    fn spot(&self, n: usize) -> Option<Spot> {
        self.spots.get(n.checked_sub(self.gone)?).copied()
    }

    /// Where the player's feet are, or the floor under them.
    pub(crate) fn at(&self) -> Vec3 {
        self.now.at
    }
}

/// A turn on the spot: from where, by how much, and how long it has gone on.
#[derive(Debug, Clone, Copy)]
struct Turn {
    from: f32,
    by: f32,
    since: f32,
}

/// How a chicken gets about now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Gait {
    Rests,
    /// Goes over the ground, or the water: how fast, and how fast it is getting to go.
    Goes { speed: f32, wanted: f32 },
    Flies,
}

/// A chicken on its way.
#[derive(Debug)]
pub(crate) struct Walker {
    /// Its feet, the way it faces (degrees), and how far over its feet it is seen, a step just taken
    /// being caught up on.
    at: Vec3,
    pub(crate) yaw: f32,
    lag: f32,
    velocity: Vec3,
    /// How fast it is getting to go.
    wanted: f32,
    /// How long it has been in the air, when it is.
    flown: Option<f32>,
    pub(crate) water: bool,
    rests: bool,
    turn: Option<Turn>,
    /// Its place behind the player: how many degrees off straight behind, and how far. And the one
    /// it goes to for a change while they stand.
    seat: (f32, f32),
    strolls: Option<(f32, f32)>,
    /// Where that is from the player, by its last look, and what of it it aims at now.
    place: Vec3,
    offset: Vec3,
    /// It goes straight there; else to this place of the trail.
    straight: bool,
    next: usize,
    /// How long till it looks for its way again, how long it has been against a wall, and since when
    /// it has been where.
    look_in: f32,
    blocked: f32,
    stuck: (Vec3, f32),
}

impl Walker {
    /// The flock's chicken `n`, by the player.
    pub(crate) fn new(ground: &dyn Ground, trail: &Trail, n: usize) -> Walker {
        // Behind the player, in a widening fan.
        const FAN: [(f32, f32); 10] = [(12.0, 62.0), (-32.0, 74.0), (48.0, 80.0), (-68.0, 90.0), (80.0, 94.0), (-6.0, 104.0), (30.0, 116.0), (-48.0, 118.0), (64.0, 126.0), (-88.0, 116.0)];
        let mut walker = Walker {
            at: trail.now.at,
            yaw: 0.0,
            lag: 0.0,
            velocity: Vec3::ZERO,
            wanted: 0.0,
            flown: None,
            water: false,
            rests: true,
            turn: None,
            seat: FAN[n % FAN.len()],
            strolls: None,
            place: Vec3::ZERO,
            offset: Vec3::ZERO,
            straight: true,
            next: 0,
            look_in: 0.0,
            blocked: 0.0,
            stuck: (trail.now.at, 0.0),
        };
        walker.arrive(ground, trail);
        walker
    }

    /// Where it is seen, and how it gets about.
    pub(crate) fn seen_at(&self) -> Vec3 {
        self.at + UP * self.lag
    }

    pub(crate) fn gait(&self) -> Gait {
        match self.flown {
            // (Off a kerb is no flight.)
            Some(flown) if flown > 0.12 => Gait::Flies,
            _ if self.rests => Gait::Rests,
            _ => Gait::Goes { speed: self.velocity.truncate().length(), wanted: self.wanted },
        }
    }

    /// There at once: at its place by the player, or in the air by them.
    pub(crate) fn arrive(&mut self, ground: &dyn Ground, trail: &Trail) {
        self.strolls = None;
        self.place = self.find_place(ground, trail);
        self.offset = self.place;
        self.at = trail.now.at + self.offset;
        self.yaw = heading((trail.now.at - self.at).truncate());
        (self.velocity, self.lag, self.turn, self.water) = (Vec3::ZERO, 0.0, None, false);
        (self.rests, self.flown) = if trail.now.floor { (true, None) } else { (false, Some(0.0)) };
        (self.straight, self.next) = (true, trail.end() - 1);
        (self.look_in, self.blocked, self.stuck) = (0.0, 0.0, (self.at, 0.0));
    }

    /// As it stands: turns by `degrees` on the spot.
    pub(crate) fn turn(&mut self, degrees: f32) {
        self.turn = Some(Turn { from: self.yaw, by: degrees, since: 0.0 });
    }

    /// As it stands: walks over to another place about the player, `angle` degrees off straight
    /// behind them and so far from them.
    pub(crate) fn stroll(&mut self, angle: f32, distance: f32) {
        (self.strolls, self.rests, self.turn, self.look_in) = (Some((angle, distance)), false, None, 0.0);
        self.stuck = (self.at, 0.0);
    }

    /// Its place by the player: as far out as nothing is between and there is floor to stand on
    /// about as high as theirs, else right by them.
    fn find_place(&self, ground: &dyn Ground, trail: &Trail) -> Vec3 {
        let (angle, distance) = self.strolls.unwrap_or(self.seat);
        let (way, from) = (towards(trail.heading + 180.0 + angle), trail.now.at + UP * STEP);
        for share in [1.0, 0.6, 0.35] {
            let offset = way * distance * share;
            if ground.hit(from, from + offset + way * GIRTH).is_some() {
                continue;
            }
            if !trail.now.floor {
                return offset;
            }
            if let Some(floor) = footing(ground, trail.now.at + offset, STEP, 2.0 * STEP) {
                return offset + UP * (floor.z - trail.now.at.z);
            }
        }
        Vec3::ZERO
    }

    /// Looks for its way: straight to its place if it sees it, else to the newest place of the trail
    /// it does.
    fn look(&mut self, ground: &dyn Ground, trail: &Trail) {
        self.place = self.find_place(ground, trail);
        let eyes = self.at + UP * room(ground, self.at);
        let sees = |p: Vec3| ground.hit(eyes, p + UP * STEP).is_none();
        self.straight = sees(trail.now.at + self.place);
        if self.straight {
            self.next = trail.end() - 1;
            return;
        }
        self.next = self.next.clamp(trail.gone, trail.end() - 1);
        let ahead = trail.end() - self.next;
        let places = (0..PLACES).map(|k| trail.end() - 1 - k * ahead / PLACES);
        if let Some(seen) = places.filter(|&n| n > self.next).find(|&n| trail.spot(n).is_some_and(|spot| sees(spot.at))) {
            self.next = seen;
        }
    }

    /// `dt` seconds on, kept off the others by `push` (units a second).
    pub(crate) fn step(&mut self, dt: f32, ground: &dyn Ground, trail: &Trail, push: Vec2, stroll: f32) {
        self.lag *= (-CATCHES_UP * dt).exp();
        let off = trail.now.at - self.at;
        if off.length() > LOST {
            return self.arrive(ground, trail);
        }
        let (apart, level) = (off.truncate().length(), off.z.abs() < 2.0 * STEP);
        if self.rests {
            // It stays while the player is about, but not under their feet.
            let loose = 60.0 + self.seat.1;
            let trodden = apart < 2.0 * GIRTH && trail.speed > STILL;
            if level && apart < loose && !trodden {
                return self.stand(dt, ground);
            }
            (self.rests, self.turn, self.look_in, self.stuck) = (false, None, 0.0, (self.at, 0.0));
        }
        if trail.speed > STILL {
            self.strolls = None;
        }
        self.look_in -= dt;
        if self.look_in <= 0.0 {
            self.look(ground, trail);
            self.look_in = LOOK;
        }
        self.offset += (self.place - self.offset) * if trail.speed > STILL { (SHIFTS * dt).min(1.0) } else { 1.0 };
        let own = Spot { at: trail.now.at + self.offset, floor: trail.now.floor };
        let (to, last) = trail.spot(self.next).filter(|_| !self.straight).map_or((own, true), |spot| (spot, false));
        let over = to.at - self.at;
        let away = over.truncate().length();
        if last && away < THERE && over.z.abs() < STEP && self.flown.is_none() && trail.speed < STILL {
            (self.rests, self.strolls, self.velocity) = (true, None, Vec3::ZERO);
            return;
        }
        if !last && away < 1.5 * THERE && over.z.abs() < 1.5 * STEP {
            (self.next, self.look_in) = (self.next + 1, 0.0);
        }
        // Stuck where it gets no nearer: by the player that will do, else it is there at once.
        // (Over its place it may hang in the air, by a player on a ladder.)
        let there = last && away < 2.0 * THERE && over.z.abs() < 2.0 * STEP;
        if there || self.at.distance(self.stuck.0) > NEARER {
            self.stuck = (self.at, 0.0);
        } else {
            self.stuck.1 += dt;
            if self.stuck.1 > GIVES_UP {
                if apart < 2.0 * self.seat.1 && level && self.flown.is_none() {
                    (self.rests, self.strolls, self.velocity) = (true, None, Vec3::ZERO);
                } else {
                    self.arrive(ground, trail);
                }
                return;
            }
        }
        let left = away + if last { 0.0 } else { own.at.distance(to.at) };
        let speed = if self.strolls.is_some() {
            stroll
        } else if trail.speed > STILL {
            (trail.speed + (left - 40.0) * 1.5).clamp(STILL, QUICK.max(trail.speed * 1.3).min(FASTEST))
        } else {
            (left * 2.2).clamp(RUN, QUICK)
        };
        self.wanted = speed;
        let want = flat(over).normalize_or_zero() * speed.min(away / dt.max(1e-3)) + push.extend(0.0);
        self.velocity += (flat(want) - flat(self.velocity)).clamp_length_max(ACCELERATION * dt);
        // Up where no step goes, over what is in the way: on its wings.
        let up = over.z > STEP + 4.0 && (away < 1.5 * THERE || self.blocked > 0.0);
        if self.flown.is_none() && (up || self.blocked > BLOCKED) {
            (self.flown, self.velocity.z) = (Some(0.0), LEAVES);
        }
        if self.flown.is_some() { self.fly(dt, ground, over, to.floor) } else { self.walk(dt, ground) }
        if self.velocity.truncate().length() > 8.0 {
            let turned = self.yaw + degrees_to(self.yaw, heading(self.velocity.truncate())).clamp(-TURNS * dt, TURNS * dt);
            self.yaw = degrees_to(0.0, turned);
        }
    }

    /// Stands: on what it stands on, wherever that goes; turning on the spot.
    fn stand(&mut self, dt: f32, ground: &dyn Ground) {
        match footing(ground, self.at, room(ground, self.at), STEP) {
            Some(floor) => (self.at.z, self.water) = (floor.z, floor.water),
            None => (self.rests, self.flown, self.velocity) = (false, Some(0.0), Vec3::ZERO),
        }
        if let Some(turn) = &mut self.turn {
            turn.since += dt;
            // (As the turn's clips take: a third of a second for an eighth, one for a half.)
            let share = (turn.since / (0.12 + 0.0039 * turn.by.abs())).min(1.0);
            self.yaw = turn.from + turn.by * share * share * (3.0 - 2.0 * share);
            if share >= 1.0 {
                self.turn = None;
            }
        }
    }

    /// `step` with the walls in its way taken out of it, `up` over the feet, and whether there was
    /// one: along it, else no step.
    fn past_walls(&self, ground: &dyn Ground, step: Vec3, up: f32) -> (Vec3, bool) {
        let from = self.at + UP * up;
        let free = |step: Vec3| ground.hit(from, from + step + step.normalize_or_zero() * GIRTH);
        let Some((_, normal)) = free(step) else { return (step, false) };
        let normal = flat(normal).normalize_or_zero();
        let along = step - normal * step.dot(normal).min(0.0);
        if normal == Vec3::ZERO || free(along).is_some() { (Vec3::ZERO, true) } else { (along, true) }
    }

    fn walk(&mut self, dt: f32, ground: &dyn Ground) {
        let up = room(ground, self.at);
        let (step, blocked) = self.past_walls(ground, flat(self.velocity) * dt, up);
        self.blocked = if blocked { self.blocked + dt } else { 0.0 };
        self.velocity = step / dt.max(1e-3);
        let to = self.at + step;
        match footing(ground, to, up, STEP) {
            Some(floor) => {
                // A step is caught up on; a slope is no step.
                let rise = floor.z - self.at.z;
                if floor.level && rise.abs() > 1.0 {
                    self.lag = (self.lag - rise).clamp(-STEP, STEP);
                }
                (self.at, self.water) = (to.with_z(floor.z), floor.water);
            }
            // Over the edge.
            None => (self.at, self.flown, self.water) = (to, Some(0.0), false),
        }
    }

    /// In the air on its way to what is `over` from it: a floor, or a place in the air.
    fn fly(&mut self, dt: f32, ground: &dyn Ground, over: Vec3, to_floor: bool) {
        let flown = self.flown.unwrap_or(0.0) + dt;
        let up = room(ground, self.at);
        let vertical = self.velocity.z;
        let (step, blocked) = self.past_walls(ground, flat(self.velocity) * dt, up);
        self.blocked = if blocked { self.blocked + dt } else { 0.0 };
        let to = self.at + step;
        let floor = footing(ground, to, up, STEP + DIVES * dt);
        let mut aim = if to_floor && over.truncate().length() < OVER && over.z < 4.0 {
            -SETTLES
        } else {
            ((over.z + if to_floor { HOVER } else { 0.0 }) * 4.0).clamp(-DIVES, CLIMBS)
        };
        if blocked {
            aim = aim.max(CLIMBS * 0.6);
        } else if flown > 0.25 && over.z < STEP && floor.is_some_and(|f| to.z - f.z < 0.8 * STEP) {
            // Nothing up there to get to, and a floor to run on.
            aim = aim.min(-SETTLES);
        }
        let mut rise = vertical + (aim - vertical).clamp(-DROP * dt, LIFT * dt);
        if rise > 0.0 && ground.hit(to + UP * up, to + UP * (TALL + rise * dt)).is_some() {
            rise = 0.0;
        }
        self.velocity = (step / dt.max(1e-3)).with_z(rise);
        let z = to.z + rise * dt;
        match floor {
            Some(floor) if z <= floor.z => {
                self.lag = (self.lag + z - floor.z).clamp(-STEP, STEP);
                (self.at, self.water, self.flown, self.velocity.z) = (to.with_z(floor.z), floor.water, None, 0.0);
            }
            _ => (self.at, self.water, self.flown) = (to.with_z(z), false, Some(flown)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Boxes to stand on and run into, and a pool.
    #[derive(Default)]
    struct Boxes {
        solid: Vec<(Vec3, Vec3)>,
        water: Option<(Vec3, Vec3)>,
    }

    impl Boxes {
        /// A floor whose top is at 0, and `solid` on it.
        fn floor(solid: &[(Vec3, Vec3)]) -> Boxes {
            let floor = (Vec3::new(-4000.0, -4000.0, -64.0), Vec3::new(4000.0, 4000.0, 0.0));
            Boxes { solid: [&[floor], solid].concat(), water: None }
        }

        fn inside(&self, p: Vec3) -> bool {
            self.solid.iter().any(|(lo, hi)| p.cmpgt(*lo).all() && p.cmplt(*hi).all())
        }
    }

    impl Ground for Boxes {
        fn hit(&self, from: Vec3, to: Vec3) -> Option<(f32, Vec3)> {
            let way = to - from;
            let through = |(lo, hi): &(Vec3, Vec3)| {
                let (mut enter, mut leave, mut normal) = (0.0_f32, 1.0_f32, None);
                for k in 0..3 {
                    if way[k].abs() < 1e-6 {
                        if from[k] <= lo[k] || from[k] >= hi[k] {
                            return None;
                        }
                        continue;
                    }
                    let (mut a, mut b) = ((lo[k] - from[k]) / way[k], (hi[k] - from[k]) / way[k]);
                    if a > b {
                        std::mem::swap(&mut a, &mut b);
                    }
                    if a >= enter {
                        let mut n = Vec3::ZERO;
                        n[k] = -way[k].signum();
                        (enter, normal) = (a, Some(n));
                    }
                    leave = leave.min(b);
                }
                normal.filter(|_| enter < leave).map(|n| (enter, n))
            };
            self.solid.iter().filter_map(through).min_by(|a, b| a.0.total_cmp(&b.0))
        }

        fn water_over(&self, p: Vec3, most: f32) -> Option<f32> {
            let (lo, hi) = self.water?;
            (p.cmpge(lo).all() && p.cmplt(hi).all() && !self.inside(p)).then(|| (hi.z - p.z).min(most))
        }
    }

    const FRAME: f32 = 0.01;

    fn at(feet: Vec3) -> Leader {
        Leader { feet, eyes: 64.0, velocity: Vec3::ZERO, on_ground: true, yaw: 0.0 }
    }

    /// A flock of `n` behind a player who goes through `way` at 250 units a second, on the ground but
    /// where `air` says, then stands for `stands` seconds; each of the flock is shown to `seen`
    /// after every frame.
    fn run(ground: &Boxes, n: usize, way: &[Vec3], air: impl Fn(Vec3) -> bool, stands: f32, mut seen: impl FnMut(&Walker, Vec3)) -> (Vec<Walker>, Trail) {
        let mut feet = way[0];
        let mut trail = Trail::new(ground, &at(feet));
        let mut flock: Vec<Walker> = (0..n).map(|k| Walker::new(ground, &trail, k)).collect();
        let mut frame = |leader: Leader, trail: &mut Trail| {
            let leapt = trail.follow(ground, &leader, FRAME);
            for walker in &mut flock {
                if leapt {
                    walker.arrive(ground, trail);
                }
                walker.step(FRAME, ground, trail, Vec2::ZERO, 26.0);
                seen(walker, leader.feet);
            }
        };
        for &to in &way[1..] {
            while feet.distance(to) > 1.0 {
                let velocity = (to - feet).normalize() * 250.0;
                feet += velocity.clamp_length_max(feet.distance(to) / FRAME) * FRAME;
                frame(Leader { velocity, on_ground: !air(feet), ..at(feet) }, &mut trail);
            }
        }
        for _ in 0..(stands / FRAME) as usize {
            frame(Leader { on_ground: !air(feet), ..at(feet) }, &mut trail);
        }
        (flock, trail)
    }

    fn none(_: Vec3) -> bool {
        false
    }

    /// All of them stand about the player, on the floor `z` high.
    fn all_there(flock: &[Walker], feet: Vec3, z: f32) {
        for (n, w) in flock.iter().enumerate() {
            let apart = (w.at - feet).truncate().length();
            assert!(w.gait() == Gait::Rests && (15.0..150.0).contains(&apart) && (w.at.z - z).abs() < 0.5, "{n}: {:?} at {:?}, {apart} from the player", w.gait(), w.at);
        }
    }

    #[test]
    fn the_flock_keeps_up_with_a_running_player_and_stops_about_them() {
        let end = Vec3::new(1500.0, 0.0, 0.0);
        let mut worst = 0.0_f32;
        let (flock, _) = run(&Boxes::floor(&[]), 10, &[Vec3::ZERO, end], none, 3.0, |w, feet| {
            worst = worst.max(w.at.distance(feet));
            assert!(w.gait() != Gait::Flies, "on open ground");
        });
        all_there(&flock, end, 0.0);
        assert!(worst < 300.0, "{worst}");
        // None is where another is.
        for (i, a) in flock.iter().enumerate() {
            assert!(flock[..i].iter().all(|b| a.at.distance(b.at) > 12.0));
        }
    }

    #[test]
    fn it_goes_round_a_house_the_way_the_player_went() {
        let house = (Vec3::new(200.0, -300.0, 0.0), Vec3::new(500.0, 100.0, 300.0));
        let level = Boxes::floor(&[house]);
        let way = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 160.0, 0.0), Vec3::new(700.0, 160.0, 0.0), Vec3::new(700.0, -200.0, 0.0)];
        let (flock, _) = run(&level, 6, &way, none, 3.0, |w, _| {
            assert!(!level.inside(w.at + UP), "in the wall at {:?}", w.at);
            assert!(w.at.z < 40.0, "over the roof at {:?}", w.at);
        });
        all_there(&flock, way[3], 0.0);
    }

    #[test]
    fn it_runs_up_stairs_and_takes_wing_for_a_crate() {
        let stairs: Vec<(Vec3, Vec3)> = (0..8).map(|k| (Vec3::new(300.0 + 32.0 * k as f32, -200.0, 0.0), Vec3::new(1400.0, 200.0, 16.0 * (k + 1) as f32))).collect();
        let top = Vec3::new(1000.0, 0.0, 128.0);
        let climb: Vec<Vec3> = std::iter::once(Vec3::ZERO).chain((0..8).map(|k| Vec3::new(300.0 + 32.0 * k as f32, 0.0, 16.0 * (k + 1) as f32))).chain([top]).collect();
        let (flock, _) = run(&Boxes::floor(&stairs), 4, &climb, none, 3.0, |w, _| assert!(w.gait() != Gait::Flies, "on the stairs at {:?}", w.at));
        all_there(&flock, top, 128.0);

        let on_top = Vec3::new(400.0, 0.0, 64.0);
        let crate_ = (Vec3::new(300.0, -100.0, 0.0), Vec3::new(500.0, 100.0, 64.0));
        let mut flew = false;
        let (flock, _) = run(&Boxes::floor(&[crate_]), 3, &[Vec3::ZERO, Vec3::new(290.0, 0.0, 0.0), Vec3::new(310.0, 0.0, 64.0), on_top], none, 3.0, |w, _| flew |= w.gait() == Gait::Flies);
        all_there(&flock, on_top, 64.0);
        assert!(flew);
    }

    #[test]
    fn it_flies_over_a_pit_and_up_a_ladder_and_glides_down() {
        // Two roofs 300 up with 200 between them, over nothing.
        let roofs = [(Vec3::new(-400.0, -300.0, 0.0), Vec3::new(300.0, 300.0, 300.0)), (Vec3::new(500.0, -300.0, 0.0), Vec3::new(1500.0, 300.0, 300.0))];
        let level = Boxes { solid: roofs.to_vec(), water: None };
        let over = Vec3::new(900.0, 0.0, 300.0);
        let (flock, _) = run(&level, 5, &[Vec3::new(0.0, 0.0, 300.0), over], |p| (300.0..500.0).contains(&p.x), 3.0, |w, _| assert!(w.at.z > 200.0, "down the pit at {:?}", w.at));
        all_there(&flock, over, 300.0);

        // Up a ladder on the side of one, and down off it on the other.
        let level = Boxes::floor(&[(Vec3::new(300.0, -200.0, 0.0), Vec3::new(700.0, 200.0, 250.0))]);
        let ladder = |p: Vec3| p.x < 300.0 && p.z > 1.0;
        let top = [Vec3::ZERO, Vec3::new(280.0, 0.0, 0.0), Vec3::new(280.0, 0.0, 260.0), Vec3::new(320.0, 0.0, 250.0), Vec3::new(500.0, 0.0, 250.0)];
        let (flock, _) = run(&level, 4, &top, ladder, 4.0, |_, _| {});
        all_there(&flock, top[4], 250.0);
        let down = [Vec3::new(500.0, 0.0, 250.0), Vec3::new(720.0, 0.0, 250.0), Vec3::new(740.0, 0.0, 0.0), Vec3::new(1100.0, 0.0, 0.0)];
        let (flock, _) = run(&level, 4, &down, |p| p.x > 700.0 && p.z > 1.0, 3.0, |_, _| {});
        all_there(&flock, down[3], 0.0);
    }

    #[test]
    fn it_swims_where_it_cannot_stand() {
        let bank = |x: [f32; 2], top: f32| (Vec3::new(x[0], -500.0, -200.0), Vec3::new(x[1], 500.0, top));
        let level = Boxes { solid: vec![bank([-600.0, 200.0], 0.0), bank([200.0, 1000.0], -100.0), bank([1000.0, 1800.0], 0.0)], water: Some((Vec3::new(200.0, -500.0, -100.0), Vec3::new(1000.0, 500.0, -4.0))) };
        // The player swims with their eyes just over the water.
        let way = [Vec3::ZERO, Vec3::new(260.0, 0.0, -40.0), Vec3::new(600.0, 0.0, -40.0)];
        let (flock, _) = run(&level, 3, &way, |p| p.x > 200.0, 3.0, |_, _| {});
        for w in &flock {
            assert!(w.gait() == Gait::Rests && w.water && (w.at.z - (-4.0 - DRAUGHT)).abs() < 0.6 && (15.0..150.0).contains(&(w.at - way[2]).truncate().length()), "{:?} at {:?}", w.gait(), w.at);
        }
        let ashore = [way[2], Vec3::new(990.0, 0.0, -30.0), Vec3::new(1010.0, 0.0, 0.0), Vec3::new(1400.0, 0.0, 0.0)];
        let (flock, _) = run(&level, 3, &ashore, |p| p.x < 1000.0, 3.0, |_, _| {});
        all_there(&flock, ashore[3], 0.0);
        assert!(flock.iter().all(|w| !w.water));
    }

    #[test]
    fn it_is_there_at_once_after_a_teleport_and_when_the_way_is_shut() {
        let level = Boxes::floor(&[]);
        let mut trail = Trail::new(&level, &at(Vec3::ZERO));
        let mut hen = Walker::new(&level, &trail, 0);
        let far = Vec3::new(0.0, 3000.0, 0.0);
        assert!(trail.follow(&level, &at(far), FRAME));
        hen.arrive(&level, &trail);
        assert!(hen.at.distance(far) < 100.0 && hen.gait() == Gait::Rests);

        // The player in a cell that shut behind them, the hen outside of it.
        let (lo, hi) = (Vec3::new(-100.0, -100.0, 0.0), Vec3::new(100.0, 100.0, 200.0));
        let walls = [(lo, Vec3::new(-90.0, 100.0, 200.0)), (Vec3::new(90.0, -100.0, 0.0), hi), (lo, Vec3::new(100.0, -90.0, 200.0)), (Vec3::new(-100.0, 90.0, 0.0), hi), (Vec3::new(-100.0, -100.0, 190.0), Vec3::new(100.0, 100.0, 210.0))];
        let cell = Boxes::floor(&walls);
        let trail = Trail::new(&cell, &at(Vec3::ZERO));
        let mut hen = Walker::new(&cell, &trail, 0);
        hen.at = Vec3::new(400.0, 0.0, 0.0);
        hen.stuck = (hen.at, 0.0);
        let mut waited = 0.0;
        while hen.at.truncate().length() > 90.0 {
            hen.step(FRAME, &cell, &trail, Vec2::ZERO, 26.0);
            waited += FRAME;
            assert!(waited < 6.0, "still at {:?}", hen.at);
        }
        assert!(!cell.inside(hen.at + UP));
    }

    #[test]
    fn it_strolls_about_a_standing_player_and_turns_on_the_spot() {
        let level = Boxes::floor(&[]);
        let trail = Trail::new(&level, &at(Vec3::ZERO));
        let mut hen = Walker::new(&level, &trail, 0);
        hen.stroll(180.0, 90.0);
        let mut fastest = 0.0_f32;
        for _ in 0..1000 {
            hen.step(FRAME, &level, &trail, Vec2::ZERO, 26.0);
            if let Gait::Goes { speed, .. } = hen.gait() {
                fastest = fastest.max(speed);
            }
        }
        // Right before the player now, and it did not run there.
        assert!(hen.at.distance(Vec3::new(90.0, 0.0, 0.0)) < 2.0 * THERE && hen.gait() == Gait::Rests, "{:?}", hen.at);
        assert!((20.0..27.0).contains(&fastest), "{fastest}");
        let before = hen.yaw;
        hen.turn(-90.0);
        for _ in 0..100 {
            hen.step(FRAME, &level, &trail, Vec2::ZERO, 26.0);
        }
        assert!((degrees_to(before, hen.yaw) + 90.0).abs() < 1e-2);
    }
}
