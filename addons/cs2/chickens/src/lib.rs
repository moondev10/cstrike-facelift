//! CS2's pet chickens running after the player: seen and heard by them alone, nothing of it reaches
//! the server and nothing is stopped by one. Each gets about the 1.6 map by itself ([`walk`]) and
//! does what CS2's do ([`cs2_models::chickens`]): runs or flies after the player, stands about them
//! when they stop, looks round, follows them with its eyes, strolls, sits down, does its tricks.
//! What CS2's chickens do on their own is not followed: they run half as fast as a player.

mod walk;

use std::sync::Arc;

use cs2_models::Layer;
use cs2_models::chickens::{self, Act, Age, Chicken, ChickenLook, ChickensFrame};
use cs2_render::models::Light;
use glam::{Vec2, Vec3};
use gs_common::rng::Rng;
use gs_render::LayerDraw;

pub use walk::{Ground, Leader};
use walk::{Gait, Trail, Walker, degrees_to, heading};

/// The switch of the chickens' voices and wings, and its label.
pub const SOUNDS: (&str, &str) = ("cs2_chicken_sounds", "#CS2Port_Chicken_Sounds");

/// The longest a frame takes them on: after a longer one they catch up.
const LONGEST: f64 = 0.1;
/// How fast one of scale 1 strolls (units a second), and from and to what speed it walks: past the
/// one it starts to run, under the other it walks again. And those its wings help it at.
const STROLL: f32 = 18.5;
const WALKS: [f32; 2] = [24.0, 30.0];
const FLAPS: [f32; 2] = [260.0, 340.0];
/// The player stands this long before one of them falls asleep.
const SLEEPY: f32 = 30.0;
/// How near to each other two of scale 1 run.
const ROOM: f32 = 16.0;
/// How far off a sound of the menu's chickens is heard here (CS2's world sounds of its chickens
/// have it so; these have none of their own).
const HEARD: f32 = 422.0;

/// A sound of theirs: whose of the flock, CS2's event, where it plays and how loud.
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    pub bird: usize,
    pub event: String,
    pub at: [f32; 3],
    pub volume: f32,
}

/// The frame the flock is drawn in.
pub struct Frame<'a> {
    pub view: &'a gs_render::View,
    pub width: u32,
    pub height: u32,
    /// The frames' clock (`realtime`).
    pub time: f64,
    /// The player, while they live.
    pub leader: Option<Leader>,
    pub ground: &'a dyn Ground,
    /// The light where a chicken stands.
    pub light: &'a dyn Fn(Vec3) -> Light,
}

struct Bird {
    walker: Walker,
    chicken: Chicken,
    /// How long till its voice is heard next.
    clucks_in: f32,
}

/// The player's chickens.
pub struct Flock {
    birds: Vec<Bird>,
    /// Where the player goes; `None` till they first play in the level.
    trail: Option<Trail>,
    /// How long the player has stood.
    stood: f32,
    /// The last frame's clock.
    last: Option<f64>,
    rng: Rng,
    sounds: Vec<Sound>,
}

impl Default for Flock {
    fn default() -> Self {
        Self { birds: Vec::new(), trail: None, stood: 0.0, last: None, rng: Rng::new(1), sounds: Vec::new() }
    }
}

impl Flock {
    /// Another level: they come with the player.
    pub fn clear(&mut self) {
        (self.trail, self.last) = (None, None);
        self.birds.clear();
        self.sounds.clear();
    }

    /// The frame's flock as the settings have it (`cvar` gives each its text), drawn by `layer`.
    pub fn frame<'c>(&mut self, cvar: impl Fn(&str) -> &'c str, device: &wgpu::Device, layer: &mut Layer, f: &Frame) -> Option<Arc<dyn LayerDraw>> {
        let dt = self.last.replace(f.time).map_or(0.0, |last| (f.time - last).clamp(0.0, LONGEST)) as f32;
        self.step(dt, &cvar, f.ground, f.leader.as_ref());
        // (Drawn without any too: the layer lets go of the models of those there were.)
        let frame = ChickensFrame { view: f.view, width: f.width, height: f.height, step: dt, light: f.light };
        let draw = layer.chickens(device, &frame, self.birds.iter_mut().map(|b| (&mut b.chicken, b.walker.seen_at(), b.walker.yaw)));
        for (n, bird) in self.birds.iter_mut().enumerate() {
            let at = bird.walker.seen_at();
            let volume = 1.0 - at.distance(f.view.origin) / HEARD;
            self.sounds.extend(bird.chicken.take_sounds().into_iter().filter(|_| volume > 0.0).map(|event| Sound { bird: n, event, at: at.to_array(), volume }));
        }
        if cvar(SOUNDS.0).trim() == "0" {
            self.sounds.clear();
        }
        draw
    }

    /// The sounds since the last call.
    pub fn take_sounds(&mut self) -> Vec<Sound> {
        std::mem::take(&mut self.sounds)
    }

    fn step<'c>(&mut self, dt: f32, cvar: &impl Fn(&str) -> &'c str, ground: &dyn Ground, leader: Option<&Leader>) {
        let count = chickens::count(cvar);
        self.birds.truncate(count);
        let leapt = match (&mut self.trail, leader) {
            (Some(trail), Some(leader)) => trail.follow(ground, leader, dt),
            (None, Some(leader)) => {
                self.trail = Some(Trail::new(ground, leader));
                true
            }
            // (Dead: they stay about where the player fell.)
            (Some(trail), None) => {
                trail.speed = 0.0;
                false
            }
            (None, None) => false,
        };
        let Some(trail) = &self.trail else { return };
        for n in self.birds.len()..count {
            let chicken = Chicken::new(ChickenLook::read(cvar, n));
            self.birds.push(Bird { walker: Walker::new(ground, trail, n), chicken, clucks_in: self.rng.float(2.0, 20.0) });
        }
        self.stood = if trail.speed > 40.0 { 0.0 } else { self.stood + dt };
        let places: Vec<Vec3> = self.birds.iter().map(|b| b.walker.seen_at()).collect();
        for (n, bird) in self.birds.iter_mut().enumerate() {
            bird.chicken.dress(ChickenLook::read(cvar, n));
            if leapt {
                bird.walker.arrive(ground, trail);
            }
            let scale = bird.chicken.look().scale();
            if dt > 0.0 {
                bird.walker.step(dt, ground, trail, kept_off(&places, n, ROOM * scale), (STROLL * scale).max(8.0));
            }
            let eyes = leader.map(|l| l.feet + Vec3::Z * l.eyes);
            let mut heard = |event: &str, at: Vec3, volume: f32| self.sounds.push(Sound { bird: n, event: event.to_owned(), at: at.to_array(), volume });
            if bird.does(trail, eyes, self.stood > SLEEPY, &mut self.rng) {
                heard("Chicken.FlapWings", bird.walker.seen_at(), 1.0);
            }
            bird.clucks_in -= dt;
            if bird.clucks_in <= 0.0 {
                bird.clucks_in = self.rng.float(9.0, 30.0);
                let (event, own) = match bird.chicken.look().age {
                    Age::Hen => ("Chicken.Idle", true),
                    Age::Pullet => ("Chicken.Idle.Pullet", false),
                    Age::Chick => ("Chicken.Idle.Chick", false),
                };
                // (The hen's gets quieter with the distance by itself.)
                let volume = eyes.filter(|_| !own).map_or(1.0, |eyes| 1.0 - bird.walker.seen_at().distance(eyes) / HEARD);
                if volume > 0.0 {
                    heard(event, bird.walker.seen_at(), volume);
                }
            }
        }
    }
}

/// Which way, and how fast, chicken `n` of those at `places` is pushed off the others nearer to it
/// than `room`.
fn kept_off(places: &[Vec3], n: usize, room: f32) -> Vec2 {
    let mut push = Vec2::ZERO;
    for (k, place) in places.iter().enumerate().filter(|(k, _)| *k != n) {
        let off = (places[n] - place).truncate();
        let near = room - off.length();
        if near > 0.0 {
            // (Two in one place part.)
            push += off.try_normalize().unwrap_or_else(|| Vec2::from_angle(if n < k { 1.0 } else { 1.0 + std::f32::consts::PI })) * near * 8.0;
        }
    }
    push
}

impl Bird {
    /// What it is seen doing by how it gets about, `eyes` the player's and `sleepy` once they have
    /// stood long enough; whether it has just taken to its wings.
    fn does(&mut self, trail: &Trail, eyes: Option<Vec3>, sleepy: bool, rng: &mut Rng) -> bool {
        let (chicken, walker) = (&mut self.chicken, &mut self.walker);
        let (act, scale) = (chicken.act(), chicken.look().scale());
        chicken.floats(walker.water);
        match walker.gait() {
            Gait::Flies => chicken.keep(Act::Fly),
            Gait::Goes { speed, wanted } => {
                let walks = wanted < scale * WALKS[usize::from(act == Act::Walk)];
                let flaps = speed > FLAPS[usize::from(act != Act::Run { flaps: true })];
                chicken.keep(if walks { Act::Walk } else { Act::Run { flaps } });
                chicken.moves(speed);
            }
            Gait::Rests => {
                let to_player = degrees_to(walker.yaw, heading((trail.at() - walker.seen_at()).truncate()));
                chicken.watch(eyes, walker.seen_at(), walker.yaw);
                let mut roll = || rng.float(0.0, 1.0);
                match act {
                    Act::Fly => chicken.start(Act::Land),
                    Act::Walk | Act::Run { .. } => chicken.start(Act::Stand(if roll() < 0.5 { 2 } else { 0 })),
                    _ if !chicken.over() => {}
                    // (One that sits gets up first.)
                    Act::Sit(_) | Act::Sleep => chicken.start(Act::Stand(0)),
                    // With its back to the player, it turns to them.
                    _ if to_player.abs() > chickens::TURNS_HEAD && roll() < 0.5 => {
                        walker.turn(to_player);
                        chicken.start(Act::Turn(to_player));
                    }
                    _ if roll() < 0.25 => walker.stroll(360.0 * roll() - 180.0, 50.0 + 70.0 * roll()),
                    _ => chicken.start(chicken.idles([roll(), roll()], sleepy)),
                }
            }
        }
        chicken.act() == Act::Fly && act != Act::Fly
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A floor without end, its top at 0.
    struct Plain;

    impl Ground for Plain {
        fn hit(&self, from: Vec3, to: Vec3) -> Option<(f32, Vec3)> {
            (from.z > 0.0 && to.z <= 0.0).then(|| (from.z / (from.z - to.z), Vec3::Z))
        }

        fn water_over(&self, _: Vec3, _: f32) -> Option<f32> {
            None
        }
    }

    fn settings(count: &'static str) -> impl Fn(&str) -> &'static str {
        move |name| if name == chickens::COUNT { count } else { chickens::CVARS.iter().find(|(cvar, _)| *cvar == name).map_or("", |(_, value)| value) }
    }

    fn player(x: f32, speed: f32) -> Leader {
        Leader { feet: Vec3::new(x, 0.0, 0.0), eyes: 64.0, velocity: Vec3::X * speed, on_ground: true, yaw: 0.0 }
    }

    #[test]
    fn there_are_as_many_as_set_and_none_before_the_player_plays() {
        let mut flock = Flock::default();
        flock.step(0.01, &settings("3"), &Plain, None);
        assert!(flock.birds.is_empty());
        for (set, count) in [("3", 3), ("10", 10), ("1", 1), ("0", 0), ("2", 2)] {
            flock.step(0.01, &settings(set), &Plain, Some(&player(0.0, 0.0)));
            assert_eq!(flock.birds.len(), count, "{set}");
        }
        assert!(flock.birds.iter().all(|b| matches!(b.chicken.act(), Act::Stand(_))));
        flock.clear();
        flock.step(0.01, &settings("2"), &Plain, None);
        assert!(flock.birds.is_empty());
    }

    #[test]
    fn they_run_while_the_player_does_and_stand_when_they_are_there_or_dead() {
        let mut flock = Flock::default();
        let set = settings("4");
        let mut x = 0.0;
        for _ in 0..300 {
            x += 2.5;
            flock.step(0.01, &set, &Plain, Some(&player(x, 250.0)));
        }
        let acts = |flock: &Flock| flock.birds.iter().map(|b| b.chicken.act()).collect::<Vec<_>>();
        assert!(acts(&flock).iter().all(|a| matches!(a, Act::Run { .. })), "{:?}", acts(&flock));
        for _ in 0..300 {
            flock.step(0.01, &set, &Plain, None);
        }
        assert!(acts(&flock).iter().all(|a| matches!(a, Act::Stand(_))), "{:?}", acts(&flock));
        // Alive again across the map: they are there with the player.
        flock.step(0.01, &set, &Plain, Some(&player(9000.0, 0.0)));
        assert!(flock.birds.iter().all(|b| b.walker.seen_at().distance(Vec3::X * 9000.0) < 150.0));
    }

    #[test]
    fn two_too_near_part_and_others_are_let_be() {
        let places = [Vec3::ZERO, Vec3::new(5.0, 0.0, 0.0), Vec3::new(200.0, 0.0, 0.0)];
        let push = [0, 1, 2].map(|n| kept_off(&places, n, 20.0));
        assert!(push[0].x < 0.0 && push[1].x > 0.0 && push[2] == Vec2::ZERO, "{push:?}");
        // In one place: each its own way.
        let [a, b] = [0, 1].map(|n| kept_off(&[Vec3::ZERO; 2], n, 20.0));
        assert!(a.dot(b) < 0.0);
    }
}
