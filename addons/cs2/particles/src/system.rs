//! CS2's UI particles (`ParticleScenePanel`): a particle system (`.vpcf`) and its children run in
//! the panel's own scene, seen from its camera (`cameraOrigin` towards `lookAt`, `fov` across the
//! panel's width), and their sprites, trails and ropes drawn into the panel's box. Code moves its
//! control points (`SetControlPoint`), each keeping when it last changed, and starts the scene
//! over with a system or stops it (`SetParticleName`, `StartParticles`,
//! `StopParticlesImmediately`). A child runs on its parent's control points as the parent's
//! pre-emission operators left them, and stops with it. What runs is what CS2's main menu's top
//! bar and the HUD's kill streaks use: instantaneous, continuous and maintaining emitters (and a
//! system's initial particles); grids, rings, spheres and paths; float and vector inputs
//! (literal, random, biased, a control point's component or change age, the particle's age,
//! number or attribute, the system's age; direct, scaled, remapped or through a curve, clamped
//! or looped); distance remaps, warps, what the parent's particles hand down; oscillation,
//! movement, spin, radius and colour interpolation, fades and decay; stopping after a time, and
//! the end cap. A definition with any other class is not shown (logged once). Sprites are drawn
//! by CS2's own `spritecard` shaders ([`spritecard`]); a trail's or rope's textures are layered
//! into its first.

use std::f32::consts::PI;
use std::sync::Arc;

use cs2_assets::kv3::Value;
use cs2_assets::snapshot::Snapshot;
use cs2_assets::{Vpk, read_resource};

mod spritecard;
pub(crate) use spritecard::view_constants;
pub use spritecard::{Batch, Features, Texels, sprite_instance, trail_instance};

/// The control points a system has.
const CONTROL_POINTS: usize = 64;
/// The longest step simulated at once (a frame missed runs as this).
const MAX_STEP: f32 = 0.1;
/// Pre-simulation's steps.
const PRE_STEP: f32 = 1.0 / 30.0;
/// Children nested deeper than this are left out.
const MAX_DEPTH: usize = 4;
/// The effects' detail level read by inputs (`ParticleDetailLevel_t`: low 0 … ultra 3).
const DETAIL_LEVEL: usize = 2;

/// The particle attributes run here (`ParticleAttributeIndex_t`, as `particles.dll`'s attribute
/// name table orders them); what writes others does nothing.
mod field {
    pub const POSITION: i64 = 0;
    pub const LIFETIME: i64 = 1;
    pub const RADIUS: i64 = 3;
    pub const ROLL: i64 = 4;
    pub const ROLL_SPEED: i64 = 5;
    pub const COLOR: i64 = 6;
    pub const ALPHA: i64 = 7;
    pub const SEQUENCE: i64 = 9;
    pub const TRAIL_LENGTH: i64 = 10;
    pub const ALPHA_ALTERNATE: i64 = 16;
    pub const SCRATCH_VECTOR: i64 = 17;
    pub const SCRATCH_FLOAT: i64 = 18;
    pub const YAW: i64 = 12;
    pub const PITCH: i64 = 20;
    pub const NORMAL: i64 = 21;
    pub const SCRATCH_FLOAT2: i64 = 26;
    /// Another the systems keep numbers of their own in (an impact's chips: how fast they
    /// tumble).
    pub const SCRATCH_FLOAT3: i64 = 27;
    /// The frame a renderer animating by `ANIMATION_TYPE_MANUAL_FRAMES` shows.
    pub const MANUAL_FRAME: i64 = 38;
    /// What the renderers hand their shader besides (`SPRITECARD_TEXTURE_PP_SCALE_SHADER_EXTRA_DATA1`
    /// and `2`).
    pub const EXTRA_DATA1: i64 = 39;
    pub const EXTRA_DATA2: i64 = 40;
}

/// The float attributes a particle keeps, by slot.
const FLOATS: [i64; 16] = [
    field::LIFETIME,
    field::RADIUS,
    field::ROLL,
    field::ROLL_SPEED,
    field::ALPHA,
    field::TRAIL_LENGTH,
    field::ALPHA_ALTERNATE,
    field::SCRATCH_FLOAT,
    field::SEQUENCE,
    field::YAW,
    field::SCRATCH_FLOAT2,
    field::MANUAL_FRAME,
    field::PITCH,
    field::SCRATCH_FLOAT3,
    field::EXTRA_DATA1,
    field::EXTRA_DATA2,
];
const LIFE: usize = 0;
const RADIUS: usize = 1;
const ROLL: usize = 2;
const SPIN: usize = 3;
const ALPHA: usize = 4;
const TRAIL: usize = 5;
const ALPHA2: usize = 6;
const SEQUENCE: usize = 8;
const YAW: usize = 9;
const MANUAL_FRAME: usize = 11;
const PITCH: usize = 12;
const EXTRA1: usize = 14;
const EXTRA2: usize = 15;

fn slot(field: i64) -> Option<usize> {
    FLOATS.iter().position(|&f| f == field)
}

/// How a value goes into a particle's attribute (`m_nSetMethod`).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Set {
    Value,
    ScaleInitial,
    ScaleCurrent,
    AddInitial,
    AddCurrent,
}

fn set_method(v: &Value) -> Set {
    match v.str("m_nSetMethod") {
        Some("PARTICLE_SET_SCALE_INITIAL_VALUE") => Set::ScaleInitial,
        Some("PARTICLE_SET_SCALE_CURRENT_VALUE") => Set::ScaleCurrent,
        Some("PARTICLE_SET_ADD_TO_INITIAL_VALUE") => Set::AddInitial,
        Some("PARTICLE_SET_ADD_TO_CURRENT_VALUE") => Set::AddCurrent,
        _ => Set::Value,
    }
}

fn num(v: &Value, key: &str, default: f32) -> f32 {
    v.float(key).map_or(default, |x| x as f32)
}

fn index(v: &Value, key: &str, default: usize) -> usize {
    v.int(key).and_then(|i| usize::try_from(i).ok()).unwrap_or(default)
}

fn flag(v: &Value, key: &str, default: bool) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn vec3(v: &Value, key: &str, default: [f32; 3]) -> [f32; 3] {
    match v.floats(key)[..] {
        [x, y, z, ..] => [x, y, z],
        _ => default,
    }
}

/// The control point a function's transform input names (`m_TransformInput`, `m_TransformStart`).
fn transform_cp(v: &Value, key: &str) -> usize {
    v.get(key).map_or(0, |t| index(t, "m_nControlPoint", 0))
}

/// Likewise, none for an input that is off (`PT_TYPE_INVALID`: the world's origin and axes).
fn transform_cp_or_none(v: &Value, key: &str) -> Option<usize> {
    let off = v.get(key).is_some_and(|t| t.str("m_nType") == Some("PT_TYPE_INVALID"));
    (!off).then(|| transform_cp(v, key))
}

/// The control point a function names by a reference (its number under
/// `m_controlPointNameString`).
fn named_cp(v: &Value, key: &str) -> usize {
    v.get(key).map_or(0, |r| r.str("m_controlPointNameString").and_then(|s| s.parse().ok()).unwrap_or_else(|| index(r, "m_controlPointNameString", 0)))
}

/// A share of the way from `from` to `to`, held to 0..1; without a way between them, a step
/// at it.
fn share(x: f32, from: f32, to: f32) -> f32 {
    if to != from { ((x - from) / (to - from)).clamp(0.0, 1.0) } else { f32::from(x >= from) }
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f32; 3], k: f32) -> [f32; 3] {
    a.map(|c| c * k)
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

fn normalized(a: [f32; 3]) -> [f32; 3] {
    let l = length(a);
    if l > 0.0 { a.map(|c| c / l) } else { a }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|k| lerp(a[k], b[k], t))
}

/// `Bias(x, amount)`: `x` bent towards 0 (amount under ½) or 1, as `particles.dll` bends it
/// (Schlick's: `x / ((1/amount − 2)(1 − x) + 1)`, its constant made once by `0x5b550` and
/// `C_OP_InterpolateRadius`'s `0x1d7030`; 0 at or below an amount of 0, 1 at or above 1).
fn bias(x: f32, amount: f32) -> f32 {
    if amount <= 0.0 {
        0.0
    } else if amount >= 1.0 {
        1.0
    } else {
        x / ((1.0 / amount - 2.0) * (1.0 - x) + 1.0)
    }
}

/// How a biased input bends its 0..1 (`PF_BIAS_TYPE`): made from `m_flBiasParameter` by
/// `0x5b550`, applied by `0x6f180`.
#[derive(Debug, Clone, Copy)]
enum Bend {
    /// The parameter at an end: always this.
    Constant(f32),
    /// `t / ((1 − t)·k + 1)`, `k` = 1 / ((p + 1) / 2) − 2.
    Bias(f32),
    /// The bias of each half, mirrored (`k` likewise).
    Gain(f32),
    /// `t` to this power.
    Power(f32),
}

impl Bend {
    fn parse(x: &Value) -> Result<Bend, String> {
        let p = num(x, "m_flBiasParameter", 0.0);
        let kind = x.str("m_nBiasType").unwrap_or("PF_BIAS_TYPE_STANDARD");
        if kind == "PF_BIAS_TYPE_EXPONENTIAL" {
            let k = if p < 0.0 { 20.0 - 19.0 * (p + 1.0).clamp(0.0, 1.0) } else { 1.0 - p.clamp(0.0, 1.0) };
            return Ok(if k <= 0.0 { Bend::Constant(1.0) } else { Bend::Power(k.min(20.0)) });
        }
        let a = ((p + 1.0) * 0.5).clamp(0.0, 1.0);
        let k = 1.0 / a - 2.0;
        match kind {
            _ if a <= 0.0 => Ok(Bend::Constant(0.0)),
            _ if a >= 1.0 => Ok(Bend::Constant(1.0)),
            "PF_BIAS_TYPE_STANDARD" => Ok(Bend::Bias(k)),
            "PF_BIAS_TYPE_GAIN" => Ok(Bend::Gain(k)),
            other => Err(format!("m_nBiasType: {other}")),
        }
    }

    fn apply(self, t: f32) -> f32 {
        let bias = |t: f32, k: f32| t / ((1.0 - t) * k + 1.0);
        match self {
            Bend::Constant(v) => v,
            Bend::Bias(k) => bias(t, k),
            Bend::Gain(k) if t < 0.5 => 0.5 * bias(2.0 * t, k),
            Bend::Gain(k) => 1.0 - 0.5 * bias(2.0 - 2.0 * t, k),
            Bend::Power(_) if t <= 0.0 => 0.0,
            Bend::Power(_) if t >= 1.0 => 1.0,
            Bend::Power(e) => t.powf(e),
        }
    }
}

/// `SimpleSpline`: 3t² − 2t³.
fn spline(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `x` brought into `0..span` (`x − ⌊x / span⌋ · span`, as `particles.dll`'s looped inputs
/// wrap, `0x5a993`); left as it is with no span.
fn wrap(x: f32, span: f32) -> f32 {
    if span != 0.0 { x - (x / span).floor() * span } else { x }
}

/// `AngleMatrix(pitch, yaw, roll)` (degrees): its rows turn a vector (`VectorRotate`).
fn angle_matrix([pitch, yaw, roll]: [f32; 3]) -> [[f32; 3]; 3] {
    let (sp, cp) = pitch.to_radians().sin_cos();
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sr, cr) = roll.to_radians().sin_cos();
    [[cp * cy, sr * sp * cy - cr * sy, cr * sp * cy + sr * sy], [cp * sy, sr * sp * sy + cr * cy, cr * sp * sy - sr * cy], [-sp, sr * cp, cr * cp]]
}

/// `v` turned `degrees` about the unit `axis` (right-handed).
fn turned(v: [f32; 3], axis: [f32; 3], degrees: f32) -> [f32; 3] {
    let (s, c) = degrees.to_radians().sin_cos();
    add(add(scale(v, c), scale(cross(axis, v), s)), scale(axis, dot(axis, v) * (1.0 - c)))
}

/// A fixed-seed generator: the same scene runs the same way.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// 0..1.
    fn unit(&mut self) -> f32 {
        (self.next() >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// A particle's own constant draw `salt` (0..1) from its `seed`, for operators.
fn hashed(seed: u32, salt: u32) -> f32 {
    let mut x = seed ^ salt.wrapping_mul(0x9e37_79b9);
    x = (x ^ 61) ^ (x >> 16);
    x = x.wrapping_add(x << 3);
    x ^= x >> 4;
    x = x.wrapping_mul(0x27d4_eb2d);
    x ^= x >> 15;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

/// Smooth noise over space, -1..1: a draw at each whole point, eased between them
/// [INFERENCE: CS2's is Perlin's noise; this has its scale and smoothness, not its values].
fn noise(p: [f32; 3]) -> f32 {
    let c = p.map(f32::floor);
    let s = [0, 1, 2].map(|k| {
        let t = p[k] - c[k];
        t * t * (3.0 - 2.0 * t)
    });
    let at = |dx: i32, dy: i32, dz: i32| {
        let (x, y, z) = (c[0] as i32 + dx, c[1] as i32 + dy, c[2] as i32 + dz);
        let h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ (z as u32).wrapping_mul(0xcb1a_b31f);
        hashed(h, 0x51) * 2.0 - 1.0
    };
    let edge = |dy, dz| lerp(at(0, dy, dz), at(1, dy, dz), s[0]);
    lerp(lerp(edge(0, 0), edge(1, 0), s[1]), lerp(edge(0, 1), edge(1, 1), s[1]), s[2])
}

/// The curl of a field of [`noise`] at `p` (a flow without sources: smoke curling).
fn curl(p: [f32; 3]) -> [f32; 3] {
    const E: f32 = 0.05;
    let field = |q: [f32; 3]| [noise(q), noise(add(q, [31.4, 0.0, 0.0])), noise(add(q, [0.0, 57.2, 0.0]))];
    let d = |axis: usize| {
        let mut a = p;
        let mut b = p;
        a[axis] += E;
        b[axis] -= E;
        let (fa, fb) = (field(a), field(b));
        [0, 1, 2].map(|k| (fa[k] - fb[k]) / (2.0 * E))
    };
    let (dx, dy, dz) = (d(0), d(1), d(2));
    [dy[2] - dz[1], dz[0] - dx[2], dx[1] - dy[0]]
}

/// A curve (`m_Curve`): its points' `x`, `y` and slopes in and out, Hermite between them,
/// level past its ends, held within its domain's `y` (`particles.dll` `0x36fab0`); a looped
/// input wraps by its domain's top `x` (`0x5aada`). Its domain is `m_vDomainMins`/`Maxs`,
/// else its points'.
#[derive(Debug, Clone)]
struct Curve {
    points: Vec<[f32; 4]>,
    /// `x0 y0 x1 y1`.
    domain: [f32; 4],
}

impl Curve {
    fn parse(v: &Value) -> Curve {
        let points: Vec<[f32; 4]> = v.array("m_spline").iter().map(|p| [num(p, "x", 0.0), num(p, "y", 0.0), num(p, "m_flSlopeIncoming", 0.0), num(p, "m_flSlopeOutgoing", 0.0)]).collect();
        let span = |k: usize| points.iter().map(|p| p[k]).fold([f32::MAX, f32::MIN], |[lo, hi], v| [lo.min(v), hi.max(v)]);
        let domain = match (&v.floats("m_vDomainMins")[..], &v.floats("m_vDomainMaxs")[..]) {
            (&[x0, y0, ..], &[x1, y1, ..]) => [x0, y0, x1, y1],
            _ if !points.is_empty() => [span(0)[0], span(1)[0], span(0)[1], span(1)[1]],
            _ => [0.0, 0.0, 1.0, 0.0],
        };
        Curve { points, domain }
    }

    fn at(&self, x: f32) -> f32 {
        let p = &self.points;
        // Fewer than two points: nothing (`0x6f320`).
        if p.len() < 2 {
            return 0.0;
        }
        let (a, b) = match p.windows(2).find(|w| x <= w[1][0]) {
            Some(w) => (w[0], w[1]),
            None => (p[p.len() - 2], p[p.len() - 1]),
        };
        // A segment no wider than nothing runs over a unit of `x`.
        let h = b[0] - a[0];
        let t = (if h != 0.0 { (x - a[0]) / h } else { x - a[0] }).clamp(0.0, 1.0);
        let (t2, t3) = (t * t, t * t * t);
        let y = (2.0 * t3 - 3.0 * t2 + 1.0) * a[1] + (t3 - 2.0 * t2 + t) * h * a[3] + (3.0 * t2 - 2.0 * t3) * b[1] + (t3 - t2) * h * b[2];
        y.max(self.domain[1]).min(self.domain[3])
    }
}

/// What a float input reads (`m_nType`).
#[derive(Debug, Clone)]
enum Input {
    Literal(f32),
    Uniform(f32, f32),
    /// A draw over 0..1 bent, onto `min..max`.
    Biased { min: f32, max: f32, bend: Bend },
    Component { cp: usize, axis: usize },
    /// The particle's age over its life, and in seconds.
    Age,
    Seconds,
    /// The effects' detail: CS2's at its high setting [INFERENCE: `PARTICLEDETAIL_HIGH`].
    /// The detail level's value of the four (`m_flLOD0` … `m_flLOD3`).
    Detail([f32; 4]),
    /// Its number (`0x6fff0`): in an initializer, its emission's; in an operator, its place
    /// among the system's particles. Normalized, that place over the last's (version 12).
    Number,
    NumberNormalized,
    /// One of its attributes, as it is or as it was made (`PF_TYPE_PARTICLE_INITIAL_FLOAT`).
    Attribute(i64),
    Initial(i64),
    /// The system's age.
    CollectionAge,
    ChangeAge(usize),
    /// How fast it moves (`PF_TYPE_PARTICLE_SPEED`).
    Speed,
    /// Noise where it is (`PF_TYPE_PARTICLE_NOISE`): `scale` waves a unit, drifting `rate` a
    /// second from `offset`, onto `out` [INFERENCE: how the place, the drift and the offset
    /// make the noise's point; its octaves and turbulence are not run].
    Noise { out: [f32; 2], scale: f32, rate: [f32; 3], offset: f32 },
}

/// How a read input maps to the value (`m_nMapType`).
#[derive(Debug, Clone)]
enum Map {
    Direct,
    Mult(f32),
    /// Input 0..1 to output 0..1, clamped (a step at the input's start without a range).
    Remap([f32; 4]),
    /// Likewise, the input's share (no more than 1) bent before it maps
    /// (`PF_MAP_TYPE_REMAP_BIASED`, `0x5aa20`).
    RemapBiased([f32; 4], Bend),
    Curve(Curve),
}

/// `CParticleFloatInput`: what it reads and how that maps, the input wrapped into `0..` the
/// remap's second input or the curve's domain's top when `looped` (`PF_INPUT_MODE_LOOPED`);
/// a random draw is turned negative every other time with `flip` (`m_bHasRandomSignFlip`).
#[derive(Debug, Clone)]
struct Float {
    input: Input,
    map: Map,
    looped: bool,
    flip: bool,
}

/// What an input reads besides the particle: the control points, the scene's time (by which
/// they count their change ages), the system's age and its step's length, how many particles
/// it has (those being made among them), whether an initializer reads it, and the world the
/// system runs in (none in a panel).
struct Cx<'a> {
    cps: &'a [Cp],
    time: f32,
    age: f32,
    dt: f32,
    count: f32,
    init: bool,
    world: Option<&'a dyn Collide>,
    /// The light where the system is, when it is told ([`WorldSystem::light`]).
    light: Option<[f32; 3]>,
}

impl Cx<'_> {
    fn cp(&self, k: usize) -> [f32; 3] {
        self.cps.get(k).map_or([0.0; 3], |c| c.pos)
    }

    /// Control point `k` whole (the world's origin and axes when there is none).
    fn point(&self, k: usize) -> Cp {
        self.cps.get(k).copied().unwrap_or_default()
    }
}

/// What the world gives the systems running in it: where along the line from `from` to `to`
/// (0..1) something solid first stands, if anything does, and the normal of its face there;
/// whether the sky is open above a point (where rain falls). Several threads ask it at once.
pub trait Collide: Sync {
    fn hit(&self, from: [f32; 3], to: [f32; 3]) -> Option<(f32, [f32; 3])>;
    fn open_sky(&self, p: [f32; 3]) -> bool;

    /// Where along the line from `from` to `to` (0..1) something solid first stands.
    fn trace(&self, from: [f32; 3], to: [f32; 3]) -> Option<f32> {
        self.hit(from, to).map(|(f, _)| f)
    }
}

/// Nothing to read: a definition's constants.
const NO_CX: Cx<'static> = Cx { cps: &[], time: 0.0, age: 0.0, dt: 0.0, count: 1.0, init: false, world: None, light: None };

impl Float {
    fn literal(v: f32) -> Float {
        Float { input: Input::Literal(v), map: Map::Direct, looped: false, flip: false }
    }

    fn uniform(min: f32, max: f32) -> Float {
        Float { input: Input::Uniform(min, max), map: Map::Direct, looped: false, flip: false }
    }

    /// `key` of `v` (a number or a `CParticleFloatInput`), `default` without it.
    fn parse(v: &Value, key: &str, default: f32) -> Result<Float, String> {
        let Some(x) = v.get(key) else { return Ok(Float::literal(default)) };
        if let Some(n) = x.as_f64() {
            return Ok(Float::literal(n as f32));
        }
        // A random draw is the value: its map is the editor's leftover.
        let random = |input| Ok(Float { input, map: Map::Direct, looped: false, flip: flag(x, "m_bHasRandomSignFlip", false) });
        let input = match x.str("m_nType") {
            Some("PF_TYPE_LITERAL") | None => return Ok(Float::literal(num(x, "m_flLiteralValue", default))),
            Some("PF_TYPE_RANDOM_UNIFORM") => return random(Input::Uniform(num(x, "m_flRandomMin", 0.0), num(x, "m_flRandomMax", 1.0))),
            Some("PF_TYPE_RANDOM_BIASED") => return random(Input::Biased { min: num(x, "m_flRandomMin", 0.0), max: num(x, "m_flRandomMax", 1.0), bend: Bend::parse(x).map_err(|e| format!("{key}: {e}"))? }),
            Some("PF_TYPE_CONTROL_POINT_COMPONENT") => Input::Component { cp: index(x, "m_nControlPoint", 0), axis: index(x, "m_nVectorComponent", 0).min(2) },
            Some("PF_TYPE_PARTICLE_AGE_NORMALIZED") => Input::Age,
            Some("PF_TYPE_PARTICLE_AGE") => Input::Seconds,
            // [INFERENCE: without its values, the level itself]
            Some("PF_TYPE_PARTICLE_DETAIL_LEVEL") => Input::Detail([0, 1, 2, 3].map(|k| num(x, &format!("m_flLOD{k}"), k as f32))),
            Some("PF_TYPE_PARTICLE_NUMBER") => Input::Number,
            Some("PF_TYPE_PARTICLE_NUMBER_NORMALIZED") => Input::NumberNormalized,
            Some("PF_TYPE_PARTICLE_FLOAT") => Input::Attribute(x.int("m_nScalarAttribute").unwrap_or(field::RADIUS)),
            Some("PF_TYPE_PARTICLE_INITIAL_FLOAT") => Input::Initial(x.int("m_nScalarAttribute").unwrap_or(field::RADIUS)),
            Some("PF_TYPE_COLLECTION_AGE") => Input::CollectionAge,
            Some("PF_TYPE_PARTICLE_SPEED") => Input::Speed,
            Some("PF_TYPE_PARTICLE_NOISE") => Input::Noise {
                out: [num(x, "m_flNoiseOutputMin", 0.0), num(x, "m_flNoiseOutputMax", 1.0)],
                scale: num(x, "m_flNoiseScale", 0.1),
                rate: vec3(x, "m_vecNoiseOffsetRate", [0.0; 3]),
                offset: num(x, "m_flNoiseOffset", 0.0),
            },
            Some("PF_TYPE_CONTROL_POINT_CHANGE_AGE") => Input::ChangeAge(index(x, "m_nControlPoint", 0)),
            Some(other) => return Err(format!("{key}: {other}")),
        };
        let looped = match x.str("m_nInputMode") {
            Some("PF_INPUT_MODE_CLAMPED") | None => false,
            Some("PF_INPUT_MODE_LOOPED") => true,
            Some(other) => return Err(format!("{key}: {other}")),
        };
        let remap = [num(x, "m_flInput0", 0.0), num(x, "m_flInput1", 1.0), num(x, "m_flOutput0", 0.0), num(x, "m_flOutput1", 1.0)];
        let map = match x.str("m_nMapType") {
            Some("PF_MAP_TYPE_DIRECT") | None => Map::Direct,
            Some("PF_MAP_TYPE_MULT") => Map::Mult(num(x, "m_flMultFactor", 1.0)),
            Some("PF_MAP_TYPE_REMAP") => Map::Remap(remap),
            Some("PF_MAP_TYPE_REMAP_BIASED") => Map::RemapBiased(remap, Bend::parse(x).map_err(|e| format!("{key}: {e}"))?),
            Some("PF_MAP_TYPE_CURVE") => Map::Curve(x.get("m_Curve").map_or(Curve { points: Vec::new(), domain: [0.0, 0.0, 1.0, 0.0] }, Curve::parse)),
            Some(other) => return Err(format!("{key}: {other}")),
        };
        Ok(Float { input, map, looped, flip: false })
    }

    /// A function's strength (`m_flOpStrength`), when it has one.
    fn strength(o: &Value) -> Result<Option<Float>, String> {
        o.get("m_flOpStrength").map(|_| Float::parse(o, "m_flOpStrength", 1.0)).transpose()
    }

    /// Its value for particle `p`.
    fn eval(&self, cx: &Cx, p: &Particle, rng: &mut Rng) -> f32 {
        let turned = |v: f32, rng: &mut Rng| if self.flip && rng.unit() < 0.5 { -v } else { v };
        let x = match &self.input {
            Input::Literal(v) => return *v,
            Input::Uniform(a, b) => {
                let v = lerp(*a, *b, rng.unit());
                return turned(v, rng);
            }
            Input::Biased { min, max, bend } => {
                let v = lerp(*min, *max, bend.apply(rng.unit())).clamp(min.min(*max), max.max(*min));
                return turned(v, rng);
            }
            Input::Component { cp, axis } => cx.cp(*cp)[*axis],
            Input::Age => p.age_norm(),
            Input::Seconds => p.age,
            Input::Detail(levels) => levels[DETAIL_LEVEL],
            Input::Number => (if cx.init { p.number } else { p.slot }) as f32,
            Input::NumberNormalized => p.slot as f32 / (cx.count - 1.0).max(1.0),
            Input::Attribute(f) => p.get(*f).unwrap_or(0.0),
            Input::Initial(f) => slot(*f).map_or(0.0, |k| p.f0[k]),
            Input::CollectionAge => cx.age,
            Input::Speed => length(p.vel),
            Input::Noise { out, scale: k, rate, offset } => {
                let at = add(scale(add(p.pos, scale(*rate, cx.time)), *k), [*offset; 3]);
                lerp(out[0], out[1], noise(at) * 0.5 + 0.5)
            }
            Input::ChangeAge(cp) => cx.cps.get(*cp).map_or(f32::MAX, |c| cx.time - c.changed),
        };
        match &self.map {
            Map::Direct => x,
            Map::Mult(k) => x * k,
            Map::Remap([i0, i1, o0, o1]) => {
                let x = if self.looped { wrap(x, *i1) } else { x };
                let t = if i1 != i0 { ((x - i0) / (i1 - i0)).clamp(0.0, 1.0) } else if x >= *i0 { 1.0 } else { 0.0 };
                lerp(*o0, *o1, t)
            }
            Map::RemapBiased([i0, i1, o0, o1], bend) => {
                let x = if self.looped { wrap(x, *i1) } else { x };
                let t = if i1 != i0 { (x - i0) / (i1 - i0) } else if x >= *i0 { 1.0 } else { 0.0 };
                lerp(*o0, *o1, bend.apply(t.min(1.0))).clamp(o0.min(*o1), o1.max(*o0))
            }
            Map::Curve(c) => c.at(if self.looped { wrap(x, c.domain[2]) } else { x }),
        }
    }

    /// Its value with nothing to read (a definition's constant).
    fn constant(&self) -> f32 {
        self.eval(&NO_CX, &Particle::default(), &mut Rng(1))
    }
}

/// `CParticleVecInput`.
#[derive(Debug, Clone)]
enum Vector {
    Literal([f32; 3]),
    CpValue { cp: usize, scale: [f32; 3] },
    Components(Box<[Float; 3]>),
    /// One of the particle's vector attributes.
    Attribute(i64),
    /// The way it moves (`PVEC_TYPE_PARTICLE_VELOCITY`).
    Velocity,
    /// Between two vectors by a float's place between two values
    /// (`PVEC_TYPE_FLOAT_INTERP_CLAMPED`, `…_OPEN`).
    Interp(Box<Interp>),
    /// A gradient's colour at a float's place between two values
    /// (`PVEC_TYPE_FLOAT_INTERP_GRADIENT`): between the stops (a place 0..1 and a colour
    /// each) about it, the first's before them, the last's past them [INFERENCE: as the
    /// gradients' textures are laid].
    Gradient { input: Box<Float>, range: [f32; 2], stops: Vec<(f32, [f32; 3])> },
    /// A draw between two vectors, each axis its own (`PVEC_TYPE_RANDOM_UNIFORM`).
    Uniform([[f32; 3]; 2]),
}

/// [`Vector::Interp`]: the float, its two values, the two vectors, and whether it goes past
/// them (`open`) or is held to them.
#[derive(Debug, Clone)]
struct Interp {
    input: Float,
    range: [f32; 2],
    out: [[f32; 3]; 2],
    open: bool,
}

impl Vector {
    /// `key` of `v` (three numbers or a `CParticleVecInput`), `default` without it.
    fn parse(v: &Value, key: &str, default: [f32; 3]) -> Result<Vector, String> {
        let Some(x) = v.get(key) else { return Ok(Vector::Literal(default)) };
        if x.as_array().is_some() {
            return Ok(Vector::Literal(vec3(v, key, default)));
        }
        Ok(match x.str("m_nType") {
            Some("PVEC_TYPE_LITERAL") | None => Vector::Literal(vec3(x, "m_vLiteralValue", default)),
            Some("PVEC_TYPE_LITERAL_COLOR") => Vector::Literal(vec3(x, "m_LiteralColor", [255.0; 3]).map(|c| c / 255.0)),
            Some("PVEC_TYPE_CP_VALUE") => Vector::CpValue { cp: index(x, "m_nControlPoint", 0), scale: vec3(x, "m_vCPValueScale", [1.0; 3]) },
            Some("PVEC_TYPE_FLOAT_COMPONENTS") => Vector::Components(Box::new([Float::parse(x, "m_FloatComponentX", 0.0)?, Float::parse(x, "m_FloatComponentY", 0.0)?, Float::parse(x, "m_FloatComponentZ", 0.0)?])),
            Some("PVEC_TYPE_PARTICLE_VECTOR") => Vector::Attribute(x.int("m_nVectorAttribute").unwrap_or(field::COLOR)),
            Some("PVEC_TYPE_PARTICLE_VELOCITY") => Vector::Velocity,
            Some("PVEC_TYPE_RANDOM_UNIFORM") => Vector::Uniform([vec3(x, "m_vRandomMin", [0.0; 3]), vec3(x, "m_vRandomMax", [0.0; 3])]),
            Some(kind @ ("PVEC_TYPE_FLOAT_INTERP_CLAMPED" | "PVEC_TYPE_FLOAT_INTERP_OPEN")) => Vector::Interp(Box::new(Interp {
                input: Float::parse(x, "m_FloatInterp", 0.0)?,
                range: [num(x, "m_flInterpInput0", 0.0), num(x, "m_flInterpInput1", 1.0)],
                out: [vec3(x, "m_vInterpOutput0", [0.0; 3]), vec3(x, "m_vInterpOutput1", [1.0; 3])],
                open: kind == "PVEC_TYPE_FLOAT_INTERP_OPEN",
            })),
            Some("PVEC_TYPE_FLOAT_INTERP_GRADIENT") => Vector::Gradient {
                input: Box::new(Float::parse(x, "m_FloatInterp", 0.0)?),
                range: [num(x, "m_flInterpInput0", 0.0), num(x, "m_flInterpInput1", 1.0)],
                stops: x
                    .get("m_Gradient")
                    .map(|g| g.array("m_Stops"))
                    .unwrap_or_default()
                    .iter()
                    .map(|s| {
                        let c = s.floats("m_Color");
                        (num(s, "m_flPosition", 0.0), [0, 1, 2].map(|k| c.get(k).copied().unwrap_or(255.0) / 255.0))
                    })
                    .collect(),
            },
            Some(other) => return Err(format!("{key}: {other}")),
        })
    }

    fn eval(&self, cx: &Cx, p: &Particle, rng: &mut Rng) -> [f32; 3] {
        match self {
            Vector::Literal(v) => *v,
            Vector::CpValue { cp, scale } => {
                let c = cx.cp(*cp);
                [c[0] * scale[0], c[1] * scale[1], c[2] * scale[2]]
            }
            Vector::Components(c) => [c[0].eval(cx, p, rng), c[1].eval(cx, p, rng), c[2].eval(cx, p, rng)],
            Vector::Attribute(f) => p.get_vec(*f).unwrap_or([0.0; 3]),
            Vector::Velocity => p.vel,
            Vector::Uniform([lo, hi]) => [0, 1, 2].map(|k| lerp(lo[k], hi[k], rng.unit())),
            Vector::Interp(i) => {
                let x = i.input.eval(cx, p, rng);
                let t = if i.range[1] != i.range[0] { (x - i.range[0]) / (i.range[1] - i.range[0]) } else { 0.0 };
                lerp3(i.out[0], i.out[1], if i.open { t } else { t.clamp(0.0, 1.0) })
            }
            Vector::Gradient { input, range, stops } => {
                let x = input.eval(cx, p, rng);
                let t = if range[1] != range[0] { ((x - range[0]) / (range[1] - range[0])).clamp(0.0, 1.0) } else { 0.0 };
                match stops.iter().rposition(|s| s.0 <= t) {
                    _ if stops.is_empty() => [1.0; 3],
                    None => stops[0].1,
                    Some(i) if i + 1 == stops.len() => stops[i].1,
                    Some(i) => {
                        let (a, b) = (stops[i], stops[i + 1]);
                        if b.0 - a.0 < 1e-5 { a.1 } else { lerp3(a.1, b.1, (t - a.0) / (b.0 - a.0)) }
                    }
                }
            }
        }
    }
}

/// A control point: its position and axes (forward, left, up), where it was and how it was
/// turned a step ago (what particles locked to it move with), its velocity over that step, and
/// the scene time it last changed.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cp {
    pos: [f32; 3],
    axes: [[f32; 3]; 3],
    last: [f32; 3],
    last_axes: [[f32; 3]; 3],
    vel: [f32; 3],
    changed: f32,
}

/// The world's axes: forward (X), left (Y), up (Z).
const WORLD_AXES: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

impl Default for Cp {
    fn default() -> Self {
        Cp { pos: [0.0; 3], axes: WORLD_AXES, last: [0.0; 3], last_axes: WORLD_AXES, vel: [0.0; 3], changed: 0.0 }
    }
}

/// A scene's or a system's control points. Few are ever placed, the first ones mostly: those
/// from `placed` on are as they were made, and are neither stepped nor copied.
#[derive(Debug, Clone)]
struct Cps {
    all: Vec<Cp>,
    placed: usize,
}

impl Default for Cps {
    fn default() -> Self {
        Cps { all: vec![Cp::default(); CONTROL_POINTS], placed: 0 }
    }
}

impl std::ops::Deref for Cps {
    type Target = [Cp];

    fn deref(&self) -> &[Cp] {
        &self.all
    }
}

impl Cps {
    /// Control point `k`, to be placed.
    fn get_mut(&mut self, k: usize) -> Option<&mut Cp> {
        let c = self.all.get_mut(k)?;
        self.placed = self.placed.max(k + 1);
        Some(c)
    }

    /// Those that may have been placed.
    fn placed_mut(&mut self) -> &mut [Cp] {
        &mut self.all[..self.placed]
    }

    /// They are `from`'s from now on.
    fn copy(&mut self, from: &Cps) {
        let n = self.placed.max(from.placed);
        self.all[..n].copy_from_slice(&from.all[..n]);
        self.placed = from.placed;
    }
}

impl Cp {
    /// `v` given along its axes, in the world.
    fn to_world(self, v: [f32; 3]) -> [f32; 3] {
        along(&self.axes, v)
    }
}

/// `v` given along `axes` (forward, left, up), in the world.
fn along(axes: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    add(add(scale(axes[0], v[0]), scale(axes[1], v[1])), scale(axes[2], v[2]))
}

/// World vector `v` along `axes`.
fn onto(axes: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [dot(v, axes[0]), dot(v, axes[1]), dot(v, axes[2])]
}

/// `CPathParameters`: a quadratic Bézier from one control point (plus `offsets[0]`) to another
/// (plus `offsets[2]`), its middle control point made to pass a third control point halfway,
/// else `midpoint` of the way along bulged by `bulge` (`bulge_control` 0: a draw up to it
/// each way, drawn for each particle along a path, once for a batch along a sequential one; 1
/// or 2: along the start's or the end's forward axis, by the line's length, the more the more
/// across it the line runs), plus `offsets[1]` (`particles.dll` `0x4d110`).
#[derive(Debug, Clone)]
struct PathParams {
    from: usize,
    mid: Option<usize>,
    to: usize,
    offsets: [[f32; 3]; 3],
    bulge: f32,
    bulge_control: i64,
    midpoint: f32,
}

impl PathParams {
    /// `o`'s `m_PathParams`.
    fn parse(o: &Value) -> PathParams {
        let p = o.get("m_PathParams").unwrap_or(&Value::Null);
        PathParams {
            from: index(p, "m_nStartControlPointNumber", 0),
            mid: p.int("m_nMidControlPointNumber").and_then(|k| usize::try_from(k).ok()),
            to: index(p, "m_nEndControlPointNumber", 0),
            offsets: [vec3(p, "m_vStartPointOffset", [0.0; 3]), vec3(p, "m_vMidPointOffset", [0.0; 3]), vec3(p, "m_vEndOffset", [0.0; 3])],
            bulge: num(p, "m_flBulge", 0.0),
            bulge_control: p.int("m_nBulgeControl").unwrap_or(0),
            midpoint: num(p, "m_flMidPoint", 0.5),
        }
    }

    /// The curve's start, middle and end control points.
    fn points(&self, cx: &Cx, rng: &mut Rng) -> [[f32; 3]; 3] {
        let start = add(cx.cp(self.from), self.offsets[0]);
        let end = add(cx.cp(self.to), self.offsets[2]);
        let mid = match self.mid {
            // Through the point halfway: B(½) = ¼ start + ½ mid + ¼ end.
            Some(k) => scale(sub(cx.cp(k), scale(add(start, end), 0.25)), 2.0),
            None => {
                let line = sub(end, start);
                let mid = add(start, scale(line, self.midpoint));
                if self.bulge_control == 0 {
                    add(mid, [0, 1, 2].map(|_| lerp(-self.bulge, self.bulge, rng.unit())))
                } else {
                    // The control points turn nowhere here: their forward axis is +X
                    // [INFERENCE: the control point's vector at +0x18].
                    let forward = [1.0, 0.0, 0.0];
                    let reach = length(line);
                    let across = if reach > 1e-6 { 1.0 - dot(scale(line, 1.0 / reach), forward).abs() } else { 0.0 };
                    add(mid, scale(forward, reach * self.bulge * across))
                }
            }
        };
        [start, add(mid, self.offsets[1]), end]
    }

    /// The point `t` along the curve through `points`.
    fn at([start, mid, end]: [[f32; 3]; 3], t: f32) -> [f32; 3] {
        lerp3(lerp3(start, mid, t), lerp3(mid, end, t), t)
    }
}

/// `C_INIT_CreateSequentialPathV2`'s running place along its path (`0x14e450`, its step made
/// anew by `0x14dd50` as the count changes).
#[derive(Debug, Clone, Copy, Default)]
struct PathPlace {
    at: f32,
    step: f32,
    count: f32,
}

impl PathPlace {
    /// The place for the next particle, moving on past it.
    fn next(&mut self, count: f32, looped: bool) -> f32 {
        if count != self.count {
            self.count = count;
            self.step = if count > 1.0 { 1.0 / (count - 1.0) } else { 0.0 };
        }
        let here = self.at;
        let mut next = here + self.step;
        if self.step > 1e-5 {
            if (next - 1.0).abs() < 1e-5 {
                next = 1.0;
            } else if next.abs() < 1e-5 {
                next = 0.0;
            }
        }
        if (0.0..=1.0).contains(&next) {
            self.at = next;
        } else {
            let over = if self.step > 0.0 { next - 1.0 } else { -next };
            if looped {
                self.at = if here == 1.0 { 0.0 } else { over };
            } else {
                self.at = if self.step < 0.0 { over } else { 1.0 - over };
                self.step = -self.step;
            }
        }
        here
    }
}

/// A pre-emission operator: control points set each step, relative to another (none: in the
/// world's own terms, a number an effect keeps in one).
#[derive(Debug, Clone)]
struct Place {
    cp: usize,
    from: Option<usize>,
    pos: Vector,
}

/// When a function runs (`m_nOpEndCapState`): always, until the system's end cap, or only in it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum When {
    Always,
    Running,
    EndCap,
}

impl When {
    fn of(o: &Value) -> When {
        match o.str("m_nOpEndCapState") {
            Some("PARTICLE_ENDCAP_ENDCAP_ON") => When::EndCap,
            Some("PARTICLE_ENDCAP_ENDCAP_OFF") => When::Running,
            _ => When::Always,
        }
    }

    fn now(self, end_cap: bool) -> bool {
        match self {
            When::Always => true,
            When::Running => !end_cap,
            When::EndCap => end_cap,
        }
    }
}

/// `C_OP_StopAfterCPDuration`: at the system's age `duration` its emission stops (and its
/// children's), its particles going with `destroy`, its end cap played with `end_cap`; one that
/// runs in the end cap ends the system once its end cap is that old.
#[derive(Debug, Clone)]
struct Stop {
    duration: Float,
    destroy: bool,
    end_cap: bool,
    when: When,
}

#[derive(Debug, Clone)]
enum Emitter {
    /// A rate that wanders between `range`'s ends by a noise over the system's time
    /// (`C_OP_NoiseEmitter`).
    Noise { range: [f32; 2], scale: f32, offset: f32, abs: bool, inverted: bool, start: f32, duration: Option<f32> },
    /// Keeps `count` × `scale` alive.
    Maintain { count: f32, scale: Float },
    /// `count` once the system is `start` old, no more than `per_frame` a step, and of a step's
    /// only the share its `strength` is. With
    /// `from_killed` (`m_flInitFromKilledParentParticles`, `0x180103820`), every step `count`
    /// × it for each of its parent's particles killed in that step. With a snapshot's control
    /// point (`m_nSnapshotControlPoint`, `0x180104690`): the snapshot's particles, each once
    /// the system is as old as its creation time (none without a snapshot there).
    Instant { count: Float, strength: Option<Float>, start: f32, per_frame: Option<f32>, from_killed: f32, snapshot: Option<usize> },
    /// `rate` a second from `start` on, for `duration` (for ever without one).
    Continuous { rate: Float, start: f32, duration: Option<f32> },
}

/// How much of a drawn colour is the light where the system is (`C_INIT_RandomColor`'s
/// `m_flTintPerc`), and between what bounds that light [INFERENCE: as Source's initializer of
/// the name, by the light as a colour's bytes hold it].
#[derive(Debug, Clone, Copy)]
struct Tint {
    share: f32,
    min: [f32; 3],
    max: [f32; 3],
}

impl Tint {
    /// `None` without a share, for a light taken at another control point than the first (the
    /// one told is the system's own), and for one not laid over plainly (`m_nTintBlendMode`).
    fn parse(o: &Value) -> Option<Tint> {
        let plain = index(o, "m_nTintCP", 0) == 0 && o.str("m_nTintBlendMode").is_none();
        let share = num(o, "m_flTintPerc", 0.0);
        let bound = |key, or| vec3(o, key, [or; 3]).map(|c| c / 255.0);
        (plain && share > 0.0).then(|| Tint { share, min: bound("m_TintMin", 0.0), max: bound("m_TintMax", 255.0) })
    }

    fn apply(&self, color: [f32; 3], light: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|k| lerp(color[k], light[k].max(0.0).powf(1.0 / 2.2).min(self.max[k]).max(self.min[k]), self.share))
    }
}

#[derive(Debug, Clone)]
enum Init {
    /// The normal moved by a draw between `min` and `max` on each axis (the world's, or
    /// control point `cp`'s with one: `m_bLocalCoords`), then made a unit when `normalize`
    /// (`C_INIT_NormalOffset`, `0x15a8b0`).
    NormalOffset { cp: Option<usize>, min: [f32; 3], max: [f32; 3], normalize: bool },
    /// The particle's place in a grid around control point 0 (centred unless told), by its
    /// emission's number.
    Grid { counts: [Float; 3], spacing: [Float; 3], centred: bool },
    /// `C_INIT_InitFloat`: with a `strength`, that much of the way from what the attribute is
    /// to what it would be set to (past it over 1; `0x18016f630`).
    Float { input: Float, field: i64, set: Set, strength: Option<Float> },
    Vec { input: Vector, field: i64, normalize: bool, set: Set },
    Color { min: [f32; 3], max: [f32; 3], tint: Option<Tint> },
    /// The distance to a control point remapped (`C_INIT_DistanceToCPInit`).
    Distance { field: i64, remap: Remap, cp: usize, set: Set },
    /// A velocity drawn along control point `cp`'s axes between `min` and `max`, plus a speed
    /// drawn in `speed` in a random direction (`C_INIT_VelocityRandom`).
    Velocity { cp: usize, min: Vector, max: Vector, speed: [Float; 2] },
    /// Within a sphere about control point `cp` (`C_INIT_CreateWithinSphereTransform`, its
    /// defaults from `particles.dll`'s): a direction drawn, its components made positive where
    /// `bias_abs` says and scaled by `bias` (along the control point's axes with `local`), out
    /// to a reach drawn between the radii; moving out along it at a speed drawn in `speed`,
    /// plus a velocity drawn along the control point's axes between `local_speed`'s
    /// [INFERENCE: Source 1's `C_INIT_CreateWithinSphere`].
    Sphere { cp: usize, radius: [Float; 2], speed: [Float; 2], local_speed: [Vector; 2], bias: Vector, bias_abs: [f32; 3], local: bool },
    /// Along a path (`C_INIT_CreateSequentialPathV2`, `0x14e450`): each particle at the op's
    /// running place on it (from 0 in steps of 1 / (`count` − 1); past the end over again
    /// from 0 when `looped`, else back and forth), plus a draw up to `spread` each way.
    Path { path: PathParams, count: Float, looped: bool, spread: Float },
    /// At `t` along a path (a draw over it by default) plus a draw up to `spread` each way
    /// (`C_INIT_CreateAlongPath`, `0x149b80`).
    AlongPath { path: PathParams, t: Float, spread: Float },
    /// Moved by a draw between `min` and `max`, along control point `cp`'s axes with `local`,
    /// times its radius with `by_radius` (`m_bProportional`).
    Offset { cp: usize, min: Vector, max: Vector, local: bool, by_radius: bool },
    /// Sent to control point `cp`, `past` further along the way and to a point within a sphere
    /// of `spread` about it, from `ahead` along the way, at a speed drawn in `speed`: its life
    /// is the time it takes, its trail's length longer with `trail`
    /// (`C_INIT_MoveBetweenPoints`: a tracer's).
    MoveBetween { cp: usize, speed: [Float; 2], spread: Float, ahead: Float, past: Float, trail: bool },
    /// At control point `cp` plus a draw between `min` and `max`, along its axes with `local`
    /// (`C_INIT_CreateWithinBox`).
    Box { cp: usize, min: Vector, max: Vector, local: bool },
    /// Its radius, its place about control point `cp` and its velocity scaled by `scale` (times
    /// control point `scale_cp`'s X with one) where told (`C_INIT_GlobalScale`, all by
    /// default).
    Scale { scale: f32, scale_cp: Option<usize>, cp: usize, radius: bool, position: bool, velocity: bool },
    /// Control point `cp`'s velocity times `scale` added (`C_INIT_InheritVelocity`).
    InheritVelocity { cp: usize, scale: f32 },
    /// An attribute set to one draw for all the system's particles
    /// (`C_INIT_InitFloatCollection`) [INFERENCE: drawn once a system].
    Collection { input: Float, field: i64, slot: usize },
    /// A velocity between `min` and `max` (along control point `cp`'s axes, the world's
    /// without one) by noise over the particle's place and the system's time, each component's
    /// noise made positive where `abs` says and turned over where `inv` says, added
    /// (`C_INIT_InitialVelocityNoise`); the noise's time runs `offset` ahead [INFERENCE: as
    /// Source 1's `m_flOffset`].
    VelocityNoise { cp: Option<usize>, min: Vector, max: Vector, scale: Float, scale_loc: Float, offset: Float, abs: [f32; 3], inv: [f32; 3] },
    /// Its age set ahead, by noise, between `range`'s shares of its life (`C_INIT_AgeNoise`)
    /// [INFERENCE: the share of the life].
    AgeNoise { range: [f32; 2], scale: f32, scale_loc: f32 },
    /// An attribute between `range`'s by noise (`C_INIT_CreationNoise`).
    Noise { field: i64, range: [f32; 2], scale: f32, scale_loc: f32, world_time: f32 },
    /// Its place about control point `cp` scaled along its axes by a draw between `min` and
    /// `max` (`C_INIT_PositionWarp`) [INFERENCE: drawn per particle].
    Warp3 { cp: usize, min: Vector, max: Vector },
    /// A vector attribute set to the way from control point `cp` to the particle, scaled
    /// (`C_INIT_RemapInitialDirectionToTransformToVector`).
    Direction { cp: usize, field: i64, scale: f32, normalize: bool },
    /// A float attribute's place in `range` to a vector between `out`'s, a place along control
    /// point `cp`'s axes from it when it is the position (`C_INIT_RemapScalarToVector`).
    ScalarToVector { input: i64, output: i64, range: [f32; 2], out: [[f32; 3]; 2], cp: usize, local: bool },
    /// Moving along its normal at a speed drawn in `speed` (`C_INIT_VelocityFromNormal`).
    FromNormal { speed: [f32; 2] },
    /// Moved down onto what is below it within `reach` (`C_INIT_PositionPlaceOnGround`) — along
    /// its normal with `along_normal` —, the face's normal its own with `set_normal`; gone with
    /// `kill` when nothing is there.
    Ground { reach: Float, offset: Float, kill: bool, along_normal: bool, set_normal: bool },
    /// An attribute taken from the particles its parent lost this step, in turn
    /// (`C_INIT_InitFromParentKilled`, `0x18015ef30`); nothing without any.
    FromKilled { field: i64 },
    /// An attribute read from the snapshot bound to control point `cp`, the particle's own
    /// (the snapshot's particle by its emission's number), written to `write`; a position
    /// read in the axes of control point `local` (`C_INIT_InitFromCPSnapshot`) [INFERENCE: the
    /// snapshot's particles in turn, its other index modes not run; a normal not turned].
    FromSnapshot { cp: usize, read: i64, write: i64, local: Option<usize> },
    /// Moving out from control point `cp` at a speed drawn in `speed`, scaled along its axes by
    /// `scale` (`C_INIT_VelocityRadialRandom`) [INFERENCE: away from the control point, its
    /// axes the control point's].
    Radial { cp: usize, speed: [Float; 2], scale: [f32; 3] },
    /// Gone where precipitation does not fall: under anything but the open sky
    /// (`C_INIT_RtEnvCull` on the `PRECIPITATION` and `PRECIPITATIONBLOCKER` environments, which
    /// the world's sky stands in for).
    Sheltered,
    /// Its life ending where it would first hit something moving as it does: a trace along its
    /// velocity from `offset` behind it (no further back than is open), `reach` long, the hit
    /// kept in the system's cache of `planes` (`C_INIT_LifespanFromVelocity`).
    LifeToHit { offset: f32, reach: f32, scale: f32, planes: usize },
    /// At one of the parent's cached hits, moved by a draw between `min` and `max`
    /// (`C_INIT_CreateFromPlaneCache`); gone when the parent has none.
    FromPlanes { min: [f32; 3], max: [f32; 3] },
    /// `C_INIT_RingWave` (`particles.dll` `0x125160`): about a control point at `radius`, the
    /// op's `n`th particle (counting on from its last) at `n` × 2π / `per_orbit` with `even` (the
    /// system's particle count without `per_orbit`), else `n` × a drawn turn; the ring turned
    /// by `angles` (pitch, yaw, roll; `AngleMatrix`), plus a point drawn within a sphere of
    /// `thickness`; moving out from the control point at a speed drawn in `speed`, upright
    /// speed dropped with `xy_only` (by default).
    Ring { cp: usize, per_orbit: Float, radius: Float, thickness: Float, speed: [Float; 2], angles: [Float; 3], even: bool, xy_only: bool },
    /// The position's offset from a control point scaled per axis between `min` and `max` by
    /// `input` (`C_INIT_PositionWarpScalar`).
    Warp { cp: usize, min: [f32; 3], max: [f32; 3], input: Float },
    /// An attribute taken from one of the parent's particles, in turn (every `increment`th) or
    /// drawn (`C_INIT_InheritFromParentParticles`); nothing while it has none.
    Inherit { field: i64, scale: f32, increment: usize, random: bool },
    /// A sheet's sequence drawn in `range` (`C_INIT_RandomSequence`).
    Sequence { range: [f32; 2] },
    /// The normal along an axis of control point `cp` (`axis`: forward, left, up; `negative`:
    /// against it) (`C_INIT_NormalAlignToCP`).
    AlignNormal { cp: usize, axis: usize, negative: bool },
}

#[derive(Debug, Clone)]
enum Op {
    Ramp { field: i64, rate: [f32; 2] },
    /// `C_OP_OscillateVector` on the position (`particles.dll` `0x1c5ff0`): each axis moves at a
    /// rate drawn between its two, times the sine of `add + mult × frequency × age` half-turns
    /// (2 a whole period), within its share of the life (`times`; the age's share with
    /// `proportional_op`, else seconds).
    Oscillate { rate: [[f32; 3]; 2], frequency: [[f32; 3]; 2], times: [f32; 2], mult: f32, add: f32, proportional: bool, proportional_op: bool },
    /// The distance to a control point (each axis scaled) remapped (`C_OP_DistanceToTransform`).
    Distance { field: i64, remap: Remap, cp: usize, set: Set, scale: Vector },
    /// Gone behind the plane through control point `cp` moved `offset` along `dir`
    /// (`C_OP_PlaneCull`) [INFERENCE: as Source 1's; its local space is not run].
    PlaneCull { cp: usize, dir: [f32; 3], offset: f32 },
    /// How far two control points are apart, remapped (`C_OP_DistanceBetweenTransforms`; its
    /// line-of-sight test is not run).
    CpsDistance { field: i64, remap: Remap, cps: [usize; 2], set: Set },
    SetFloat { input: Float, field: i64, set: Set },
    SetVec { input: Vector, field: i64, normalize: bool, set: Set },
    Decay,
    FadeAndKill { fade_in: [f32; 2], fade_out: [f32; 2], alpha: [f32; 2] },
    /// `C_OP_BasicMovement` (`0x1c0b40`): the last step's movement kept by (1 − `drag`) to the
    /// power of the step in thirtieths of a second, the gravity's added on top, then the step.
    Movement { drag: f32, gravity: [f32; 3] },
    /// The radius from `scales[0]` to `scales[1]` times its initial one over the share of the
    /// life `times` (and a step past it), bent by `bias` or eased, kept between the scales
    /// (`C_OP_InterpolateRadius`, `0x1d7120`).
    Radius { times: [f32; 2], scales: [f32; 2], bias: f32, ease: bool },
    /// The alpha down to nothing over the last `time` of the life, eased, never raised
    /// (`C_OP_FadeOutSimple`, `0x1c4df0`).
    FadeOutSimple { time: f32 },
    /// The roll turning at the roll speed, degrees a second (`C_OP_SpinUpdate`).
    Spin,
    /// The colour from its initial one to `fade` over the share of the life `times` (a range
    /// backwards starts at `fade`), eased with `ease` (`C_OP_ColorInterpolate`).
    ColorFade { fade: [f32; 3], times: [f32; 2], ease: bool },
    /// In the end cap, an attribute to `output` over `time` (`C_OP_LerpEndCapScalar`).
    LerpEndCap { field: i64, output: f32, time: f32 },
    /// Gone once the end cap is `time` old (`C_OP_EndCapTimedDecay`, `C_OP_EndCapDecay`).
    EndCapDecay { time: f32 },
    Clamp { field: i64, range: [Float; 2] },
    /// The alpha up from nothing over a share of the life drawn in `times` (seconds without
    /// `proportional`), eased (`C_OP_FadeIn`, `0x1c4300`).
    FadeIn { times: [f32; 2], proportional: bool },
    /// The alpha down to nothing over the end of the life likewise, eased with `ease`, else
    /// bent by `bias` (`C_OP_FadeOut`).
    FadeOut { times: [f32; 2], proportional: bool, ease: bool, bias: f32 },
    /// The position (and the velocity) turning about an axis through a control point, `rate`
    /// degrees a second (`C_OP_MovementRotateParticleAroundAxis`).
    Revolve { axis: [f32; 3], rate: Float, cp: usize },
    /// Particles dying, `share` of them by the end of `times` of their life, more as it goes by
    /// `exp` (`C_OP_Cull`).
    Cull { share: f32, times: [f32; 2], exp: f32 },
    /// An attribute swinging at a rate drawn between `rate` times the sine of `add + mult ×
    /// frequency × age` half-turns (the frequency drawn between `frequency`), over `times` of
    /// its life (`C_OP_OscillateScalar`, as [`Op::Oscillate`]).
    OscillateScalar { field: i64, rate: [f32; 2], frequency: [f32; 2], times: [f32; 2], mult: f32, add: f32, proportional: bool, proportional_op: bool },
    /// Gone beyond `distance` of control point `cp` (within it, when `inside`)
    /// (`C_OP_DistanceCull`).
    DistanceCull { cp: usize, distance: Float, inside: bool },
    /// A force turning it about `axis` through control point `cp`, `amount` strong
    /// (`C_OP_TwistAroundAxis`) [INFERENCE: across the axis, its strength not faded].
    Twist { cp: usize, axis: [f32; 3], amount: f32 },
    /// A force of noise across space: the curl of a field `freq` waves a unit wide, `scale`
    /// strong (`C_OP_CurlNoiseForce`), or noise of four octaves, `strength` of it
    /// (`C_OP_TurbulenceForce`) [INFERENCE: the noise's own].
    Curl { freq: Vector, scale: Vector },
    Turbulence { coords: [f32; 4], amounts: [[f32; 3]; 4], strength: Float },
    /// An attribute from its initial value to `output` over `times` of the life
    /// (`C_OP_LerpScalar`).
    Lerp { field: i64, output: Float, times: [f32; 2] },
    /// Accelerating along control point `cp`'s axes (`C_OP_LocalAccelerationForce`).
    LocalAccel { cp: usize, accel: Vector },
    /// Its speed kept within `min` and `max` (`C_OP_MaxVelocity`).
    MaxSpeed { max: f32, min: Float },
    /// A force, scaled per particle (`C_OP_PerParticleForce`).
    Force { scale: Float, force: Vector },
    /// Moving (and turning, with `rot`) with control point `cp` as it moves, wholly until a
    /// share of the life drawn in `start` (its whole life and past it with a start of 1,
    /// `0x1801d8e30`) and not at all past one drawn in `end`, nor when it jumped further than
    /// `jump` (`C_OP_PositionLock`).
    Lock { cp: usize, start: [f32; 2], end: [f32; 2], rot: bool, jump: f32 },
    /// An attribute rising `rate` a second over `times` of the life
    /// (`C_OP_RampScalarLinearSimple`).
    RampSimple { field: i64, rate: f32, times: [f32; 2] },
    /// The roll turning `rate` degrees a second, less and less between the system's ages
    /// `fade_out` (`C_OP_Spin`; `m_flOpStartFadeOutTime`, `m_flOpEndFadeOutTime`; none
    /// without an end).
    Turn { rate: f32, fade_out: [f32; 2] },
    /// The yaw turning `rate` degrees a second (`C_OP_SpinYaw`) [INFERENCE: as `C_OP_Spin`
    /// on the yaw].
    TurnYaw { rate: f32 },
    /// A vector attribute turning about an axis drawn per particle between `axes`, at a rate
    /// drawn between `rates` (degrees a second) times `scale`, kept unit long when `normalize`
    /// (`C_OP_RotateVector`).
    RotateVector { field: i64, axes: [[f32; 3]; 2], rates: [f32; 2], normalize: bool, scale: Float },
    /// An attribute from how much two directions go together (the cosine between them): what
    /// `facing` names and control point `to`'s forward axis, `input` mapped onto `output`,
    /// nothing outside `input` with `active` (`C_OP_RemapDotProductToScalar`: the flash of an
    /// impact seen along the ricochet).
    DotProduct { facing: Facing, to: usize, field: i64, input: [f32; 2], output: [f32; 2], active: bool, set: Set },
    /// A vector attribute set to where control point `cp` is (`C_OP_SetCPtoVector`).
    CpToVector { cp: usize, field: i64 },
    /// Gone once it moves slower than this (`C_OP_VelocityDecay`: its step's movement squared
    /// over the step's length, at or under `min` squared).
    VelocityDecay { min: f32 },
    /// Gone once its alpha is this or less (`C_OP_AlphaDecay`).
    AlphaDecay { min: f32 },
    /// A vector attribute from `start`, two control points' places and two vector attributes,
    /// each `scales` times over, the sum `out` times (a unit when it is the normal)
    /// (`C_OP_CalculateVectorAttribute`).
    CalculateVector { start: [f32; 3], cps: [usize; 2], fields: [i64; 2], scales: [f32; 4], out: [f32; 3], field: i64 },
    /// An angle turned `strength` of the way to the direction of `input` across the world's
    /// ground, half a turn and `offset` on (`C_OP_OrientTo2dDirection`).
    OrientTo2d { input: Vector, offset: f32, strength: f32, field: i64 },
    /// A force going from the first of `forces` to the second over the ages `times`
    /// (`C_OP_TimeVaryingForce`).
    TimeForce { forces: [[f32; 3]; 2], times: [f32; 2] },
    /// Its movement held back within `range` of control point `cp`, by its distance's share
    /// of the range to the power `scale` (`C_OP_DampenToCP`).
    DampenToCp { cp: usize, range: f32, scale: f32 },
    /// A tracer's fades over its life, its last step ending where its life ends
    /// (`C_OP_FadeAndKillForTracers`).
    TracerFade { fade_in: [f32; 2], fade_out: [f32; 2], alpha: [f32; 2] },
    /// A vector attribute turned toward the next particle (the one before, with `previous`),
    /// `share` of the way (`C_OP_PointVectorAtNextParticle`).
    TowardNext { field: i64, share: f32, previous: bool },
    /// An attribute from the speed, `input` mapped onto `output`, clamped (`C_OP_RemapSpeed`).
    RemapSpeed { field: i64, input: [f32; 2], output: [f32; 2], set: Set },
    /// `C_OP_RandomForce` (`0x10f4f0`): a push drawn anew each step, each axis its own between
    /// `min` and `max`.
    RandomForce { min: [f32; 3], max: [f32; 3] },
    /// `C_OP_AttractToControlPoint` (`0x110df0`): a push toward control point `cp` (away, with
    /// an amount below 0), `amount` strong each axis times `scale`, over the distance to it to
    /// the power `falloff` (taken in quarters); none at the point itself.
    Attract { cp: usize, amount: Float, falloff: f32, scale: [f32; 3] },
    /// `C_OP_Noise` (`0x1d0840`): an attribute from noise over the place (`scale` waves a
    /// unit, drifting `anim` a second), its -1..1 onto `range`; `additive`, that much a second
    /// more.
    Noise { field: i64, range: [f32; 2], scale: f32, anim: f32, additive: bool },
    /// `C_OP_VectorNoise` (`0x1d0a50`): likewise a vector attribute, each axis its own noise;
    /// `additive`, that much a second times `strength` more (the place moved leaves the speed
    /// as it was: where it was a step ago moves along).
    VectorNoise { field: i64, min: [f32; 3], max: [f32; 3], scale: f32, anim: f32, additive: bool, strength: Float },
    /// `C_OP_SetAttributeToScalarExpression`: an attribute from two inputs put together.
    Expression { field: i64, a: Float, b: Float, by: Expression, set: Set },
    /// `C_OP_InheritFromParentParticlesV2` with `MISSING_PARENT_KILL`: gone once the system
    /// over it has no particle [INFERENCE: which of the parent's is a particle's own is not
    /// run; the attribute it hands down (33) is not drawn here].
    ParentGone,
    /// `C_OP_SetChildControlPoints` (`0x1db280`): the systems under it of group `group` get
    /// control points `first..` at its particles `source..`, up to `count`.
    ChildCps { group: i64, first: usize, count: usize, source: Float },
    /// `C_OP_SetPerChildControlPoint` among the operators ([`Pre::PerChildCp`]).
    PerChildCp { group: i64, cp: usize, count: Option<usize>, source: Float },
}

/// What [`Op::DotProduct`] holds against a control point: another one's forward axis, the way
/// the particle moves, or its normal.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Facing {
    Cp(usize),
    Velocity,
    Normal,
}

/// `ScalarExpressionType_t`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Expression {
    Add,
    Subtract,
    Multiply,
    Divide,
    First,
    Min,
    Max,
    Mod,
}

/// What a system does before it emits, besides placing control points (`places`, `orients`),
/// in the file's order.
#[derive(Debug, Clone)]
enum Pre {
    /// `C_OP_SetControlPointToPlayer` (`0x281180`): control point `cp` where the local player
    /// is plus `offset`, turned as their eyes when `eyes` [INFERENCE: the view's place stands
    /// for the player's].
    ToViewer { cp: usize, offset: [f32; 3], eyes: bool },
    /// `C_OP_DistanceBetweenCPsToCP` (`0x280b80`): how far control points `start` and `end`
    /// are apart, `input` mapped onto `output` (clamped), into axis `axis` of control point
    /// `out`; `once`, at the first step alone. (Its line-of-sight test is not run.)
    CpDistance { start: usize, end: usize, out: usize, axis: usize, input: [f32; 2], output: [f32; 2], once: bool },
    /// `C_OP_SetPerChildControlPoint`: each system under it of group `group` gets control
    /// point `cp` at a particle of its own, the n-th the particle `source` + n, for the first
    /// `count` (`None`: as many as it has particles).
    PerChildCp { group: i64, cp: usize, count: Option<usize>, source: Float },
    /// `C_OP_EnableChildrenFromParentParticleCount` (`0x2857f0`): of the systems under it of
    /// group `group`, as many run as it has particles past the `first` (no more than `most`,
    /// when that is not below 0), the others wait [INFERENCE: what it does with one that is
    /// over is not run].
    EnableChildren { group: i64, first: usize, most: Float },
}

/// What keeps the particles where they may be.
#[derive(Debug, Clone)]
enum Constraint {
    /// `C_OP_WorldTraceConstraint`: a particle moving into the world stops at it, bouncing back
    /// by `bounce` of its speed into it and sliding on by `slide` of its speed along it; slower
    /// than `stop` it rests there [INFERENCE: the response, as Source 1's]; its normal then the
    /// face's with `set_normal` (a chip lying flat where it fell).
    World { bounce: Float, slide: Float, stop: Float, set_normal: bool },
    /// `C_OP_ConstrainDistance`: no nearer control point `cp` (plus `offset`) than `min`, no
    /// further than `max` [INFERENCE: put back along its line from there, as Source 1's].
    Distance { cp: usize, offset: [f32; 3], min: Float, max: Float },
}

/// How far off a face a particle stopped by it rests [INFERENCE].
const REST_OFF: f32 = 0.25;

/// A model a renderer draws at each particle (`C_OP_RenderModels`): the first of its list,
/// turned by the particle's normal unless it ignores it (its up axis along it with `up`,
/// `m_bOrientZ`, else its forward).
#[derive(Debug, Clone)]
struct ModelRender {
    model: Arc<str>,
    ignore_normal: bool,
    up: bool,
}

/// A model drawn at a particle: which, where, its axes (forward, left, up) and its scale (the
/// particle's radius).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelDraw {
    pub model: Arc<str>,
    pub pos: [f32; 3],
    pub axes: [[f32; 3]; 3],
    pub scale: f32,
}

/// A material a renderer throws onto the world at each particle (`C_OP_RenderProjected`), and
/// how far it reaches behind and before the particle along its normal
/// (`m_flMinProjectionDepth`, `m_flMaxProjectionDepth`; without them the particle's radius
/// [INFERENCE]).
#[derive(Debug, Clone)]
struct ProjectedRender {
    material: Arc<str>,
    depths: Option<[f32; 2]>,
    /// The attribute its material's `$particle_age` reads (`m_MaterialVars`), when it has it.
    age: Option<i64>,
}

/// A material thrown onto the world at a particle: which, where, along what normal, how far
/// across (the particle's radius either way), turned by its roll (degrees), in its colour and
/// alpha, reaching `depths` behind and before it; the age its material reads (`$particle_age`:
/// blood's drying), when it reads one.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedDraw {
    pub material: Arc<str>,
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub radius: f32,
    pub roll: f32,
    pub color: [f32; 3],
    pub alpha: f32,
    pub depths: [f32; 2],
    pub age: Option<f32>,
}

/// A system's definition and its children's.
#[derive(Debug)]
pub struct Def {
    max: usize,
    radius: f32,
    life: f32,
    color: [f32; 3],
    roll: f32,
    spin: f32,
    /// Its particles' sheet sequence (`m_nConstantSequenceNumber`).
    sequence: f32,
    /// How far from the camera it is still drawn in the world (`m_flMaxDrawDistance`).
    max_draw: f32,
    /// What runs in its place once this many of it do (`m_hFallback`, `m_nFallbackMaxCount`).
    fallback: Option<(String, usize)>,
    /// Particles made as it starts (`m_nInitialParticles`).
    initial: usize,
    pre_sim: f32,
    places: Vec<Place>,
    /// Control points turned (`C_OP_SetControlPointOrientation`): which, by what angles.
    orients: Vec<(usize, [f32; 3])>,
    /// The groups of its children run (`C_OP_ChooseRandomChildrenInGroup`): of those whose
    /// group is the first, as many as the second says, drawn; and its own group
    /// (`m_nGroupID`).
    choose: Vec<(i64, Float)>,
    group: i64,
    pre: Vec<Pre>,
    /// What places its control points, by name (`m_controlPointConfigurations`).
    configs: Vec<Config>,
    stops: Vec<Stop>,
    emitters: Vec<Emitter>,
    inits: Vec<Init>,
    ops: Vec<(Op, When)>,
    renders: Vec<spritecard::Card>,
    constraints: Vec<Constraint>,
    models: Vec<ModelRender>,
    projected: Vec<ProjectedRender>,
    children: Vec<Def>,
    /// The particle snapshot it binds to a control point (`m_hSnapshot`,
    /// `m_nSnapshotControlPoint`), which the systems under it read there too.
    snapshot: Option<Bound>,
    /// Its particles keep their order as some die (`0x38bc0` sets it: a rope, a renderer
    /// sorting by creation, an operator told to, or such a child); else the last takes a dead
    /// one's place (`0x4cf20`).
    ordered: bool,
}

/// A control point configuration: its name and what places its control points.
#[derive(Debug, Clone, PartialEq)]
struct Config {
    name: String,
    drivers: Vec<Driver>,
}

/// What places a control point (`m_drivers`): an attachment of the entity it is on (its place
/// and axes; `None`: the entity's origin), or the world's origin; plus an offset.
#[derive(Debug, Clone, PartialEq)]
pub struct Driver {
    pub cp: usize,
    pub attachment: Option<Option<String>>,
    pub offset: [f32; 3],
}

/// `key`'s functions of definition `v` but those switched off (`m_bDisableOperator`).
fn functions<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.array(key).iter().filter(|o| !flag(o, "m_bDisableOperator", false))
}

/// How a texture reads its channels (`SpriteCardTextureChannel_t`, in its order).
const CHANNEL_MIXES: [&str; 15] = ["RGB", "RGBA", "A", "RGB_A", "RGB_ALPHAMASK", "RGB_RGBMASK", "RGBA_RGBALPHA", "A_RGBALPHA", "RGB_A_RGBALPHA", "R", "G", "B", "RALPHA", "GALPHA", "BALPHA"];
/// How a texture blends onto what is below it (`SpriteCardTextureBlendMode_t`, in its order).
const TEXTURE_BLENDS: [&str; 7] = ["MULTIPLY", "MOD2X", "REPLACE", "ADD", "SUBTRACT", "AVERAGE", "LUMINANCE"];
/// The texels across a gradient's texture: 64 by 1 (`0x2be6f0`, from `0x2c4e3d`).
const GRADIENT_WIDTH: usize = 64;

/// A gradient's colours (`m_Stops`: a position 0..1 and an RGB colour each) across its texture
/// as `particles.dll` lays them (`0x371bd0`): texel `x` at `x` / 64, between the last stop at
/// or before it and the next, each channel truncated to a byte; opaque; white without stops.
fn gradient(v: Option<&Value>) -> Vec<[f32; 4]> {
    let stops: Vec<(f32, [f32; 3])> = v
        .map(|g| g.array("m_Stops"))
        .unwrap_or_default()
        .iter()
        .map(|s| {
            let c = s.floats("m_Color");
            (num(s, "m_flPosition", 0.0), [0, 1, 2].map(|k| c.get(k).copied().unwrap_or(255.0).clamp(0.0, 255.0).trunc()))
        })
        .collect();
    (0..GRADIENT_WIDTH)
        .map(|x| {
            let t = x as f32 / GRADIENT_WIDTH as f32;
            let c = match stops.iter().rposition(|s| s.0 <= t) {
                _ if stops.is_empty() => [255.0; 3],
                None => stops[0].1,
                Some(i) if i + 1 == stops.len() => stops[i].1,
                Some(i) => {
                    let (a, b) = (stops[i], stops[i + 1]);
                    let gap = b.0 - a.0;
                    if gap < 1e-5 { a.1 } else { [0, 1, 2].map(|k| (a.1[k] + (b.1[k] - a.1[k]) * ((t - a.0) / gap)).trunc()) }
                }
            };
            [c[0] / 255.0, c[1] / 255.0, c[2] / 255.0, 1.0]
        })
        .collect()
}

impl Def {
    /// It has control point configuration `name`.
    pub fn has_config(&self, name: &str) -> bool {
        self.configs.iter().any(|c| c.name == name)
    }

    /// `path` (`particles/ui/x.vpcf`) and its children.
    /// The textures its renderers and its children's draw with, into `out`.
    pub(crate) fn textures(&self, out: &mut Vec<Arc<spritecard::Texels>>) {
        out.extend(self.renders.iter().flat_map(spritecard::Card::textures).cloned());
        for child in &self.children {
            child.textures(out);
        }
    }

    fn load(vpk: &Arc<Vpk>, path: &str, depth: usize) -> Result<Def, String> {
        let res = read_resource(vpk, path).map_err(|e| format!("{path}: {e}"))?;
        let data = res.data(b"DATA").ok_or_else(|| format!("{path}: no DATA"))?;
        let v = cs2_assets::kv3::parse(data).map_err(|e| format!("{path}: {e}"))?;
        let at = |e: String| format!("{path}: {e}");
        let class = |o: &Value| o.str("_class").unwrap_or("").to_owned();
        let mut places = Vec::new();
        let mut stops = Vec::new();
        let mut orients = Vec::new();
        let mut choose = Vec::new();
        let mut pre = Vec::new();
        for o in functions(&v, "m_PreEmissionOperators") {
            match class(o).as_str() {
                "C_OP_SetControlPointPositions" => {
                    let from = index(o, "m_nHeadLocation", 0);
                    for k in 1..=4 {
                        places.push(Place { cp: index(o, &format!("m_nCP{k}"), k), from: Some(from), pos: Vector::Literal(vec3(o, &format!("m_vecCP{k}Pos"), [0.0; 3])) });
                    }
                }
                "C_OP_SetSingleControlPointPosition" => places.push(Place { cp: index(o, "m_nCP1", 1), from: transform_cp_or_none(o, "m_transformInput"), pos: Vector::parse(o, "m_vecCP1Pos", [0.0; 3]).map_err(at)? }),
                "C_OP_StopAfterCPDuration" => stops.push(Stop {
                    duration: Float::parse(o, "m_flDuration", 1.0).map_err(at)?,
                    destroy: flag(o, "m_bDestroyImmediately", false),
                    end_cap: flag(o, "m_bPlayEndCap", true),
                    when: When::of(o),
                }),
                "C_OP_SetControlPointOrientation" => orients.push((index(o, "m_nCP", 1), vec3(o, "m_vecRotation", [0.0; 3]))),
                "C_OP_ChooseRandomChildrenInGroup" => choose.push((o.int("m_nChildGroupID").unwrap_or(1), Float::parse(o, "m_flNumberOfChildren", 1.0).map_err(at)?)),
                "C_OP_SetControlPointToPlayer" => pre.push(Pre::ToViewer { cp: index(o, "m_nCP1", 1), offset: vec3(o, "m_vecCP1Pos", [0.0; 3]), eyes: flag(o, "m_bOrientToEyes", true) }),
                "C_OP_DistanceBetweenCPsToCP" => pre.push(Pre::CpDistance {
                    start: index(o, "m_nStartCP", 0),
                    end: index(o, "m_nEndCP", 1),
                    out: index(o, "m_nOutputCP", 2),
                    axis: index(o, "m_nOutputCPField", 0).min(2),
                    input: [num(o, "m_flInputMin", 0.0), num(o, "m_flInputMax", 128.0)],
                    output: [num(o, "m_flOutputMin", 0.0), num(o, "m_flOutputMax", 1.0)],
                    once: flag(o, "m_bSetOnce", false),
                }),
                "C_OP_SetPerChildControlPoint" => pre.push(Pre::PerChildCp {
                    group: o.int("m_nChildGroupID").unwrap_or(0),
                    cp: index(o, "m_nFirstControlPoint", 0),
                    count: (!flag(o, "m_bNumBasedOnParticleCount", false)).then(|| index(o, "m_nNumControlPoints", 1)),
                    source: Float::parse(o, "m_nFirstSourcePoint", 0.0).map_err(at)?,
                }),
                "C_OP_EnableChildrenFromParentParticleCount" => pre.push(Pre::EnableChildren {
                    group: o.int("m_nChildGroupID").unwrap_or(0),
                    first: index(o, "m_nFirstChild", 0),
                    most: Float::parse(o, "m_nNumChildrenToEnable", -1.0).map_err(at)?,
                }),
                other => return Err(at(other.to_owned())),
            }
        }
        let mut emitters = Vec::new();
        for o in functions(&v, "m_Emitters") {
            let float = |key: &str, d: f32| Float::parse(o, key, d).map_err(at);
            emitters.push(match class(o).as_str() {
                "C_OP_MaintainEmitter" if num(o, "m_flEmissionRate", 0.0) == 0.0 => Emitter::Maintain { count: num(o, "m_nParticlesToMaintain", 100.0), scale: float("m_flScale", 1.0)? },
                "C_OP_InstantaneousEmitter" => Emitter::Instant {
                    count: float("m_nParticlesToEmit", 100.0)?,
                    strength: Float::strength(o).map_err(at)?,
                    start: float("m_flStartTime", 0.0)?.constant(),
                    per_frame: o.int("m_nMaxEmittedPerFrame").filter(|&n| n > 0).map(|n| n as f32),
                    from_killed: num(o, "m_flInitFromKilledParentParticles", 0.0),
                    snapshot: o.int("m_nSnapshotControlPoint").and_then(|k| usize::try_from(k).ok()),
                },
                "C_OP_ContinuousEmitter" => Emitter::Continuous {
                    rate: float("m_flEmitRate", 100.0)?,
                    start: float("m_flStartTime", 0.0)?.constant(),
                    duration: Some(float("m_flEmissionDuration", 0.0)?.constant()).filter(|&d| d > 0.0),
                },
                "C_OP_NoiseEmitter" => Emitter::Noise {
                    range: [num(o, "m_flOutputMin", 0.0), num(o, "m_flOutputMax", 100.0)],
                    scale: num(o, "m_flNoiseScale", 0.1),
                    offset: num(o, "m_flOffset", 0.0),
                    abs: flag(o, "m_bAbsVal", false),
                    inverted: flag(o, "m_bAbsValInv", false),
                    start: num(o, "m_flStartTime", 0.0),
                    duration: Some(num(o, "m_flEmissionDuration", 0.0)).filter(|&d| d > 0.0),
                },
                other => return Err(at(other.to_owned())),
            });
        }
        let mut inits = Vec::new();
        for o in functions(&v, "m_Initializers") {
            let float = |key: &str, d: f32| Float::parse(o, key, d).map_err(at);
            let vector = |key: &str, d: [f32; 3]| Vector::parse(o, key, d).map_err(at);
            let field = |key: &str, d: i64| o.int(key).unwrap_or(d);
            let init = match class(o).as_str() {
                "C_INIT_CreateOnGrid" => Init::Grid {
                    counts: [float("m_nXCount", 1.0)?, float("m_nYCount", 1.0)?, float("m_nZCount", 1.0)?],
                    spacing: [float("m_nXSpacing", 1.0)?, float("m_nYSpacing", 1.0)?, float("m_nZSpacing", 1.0)?],
                    centred: flag(o, "m_bCenter", true),
                },
                "C_INIT_InitFloat" => Init::Float { input: float("m_InputValue", 0.0)?, field: field("m_nOutputField", field::RADIUS), set: set_method(o), strength: Float::strength(o).map_err(at)? },
                "C_INIT_InitVec" => Init::Vec { input: vector("m_InputValue", [0.0; 3])?, field: field("m_nOutputField", field::COLOR), normalize: flag(o, "m_bNormalizedOutput", false), set: set_method(o) },
                "C_INIT_NormalOffset" => Init::NormalOffset {
                    cp: flag(o, "m_bLocalCoords", false).then(|| index(o, "m_nControlPointNumber", 0)),
                    min: vec3(o, "m_OffsetMin", [0.0; 3]),
                    max: vec3(o, "m_OffsetMax", [0.0; 3]),
                    normalize: flag(o, "m_bNormalize", false),
                },
                "C_INIT_RandomColor" => Init::Color { min: vec3(o, "m_ColorMin", [255.0; 3]).map(|c| c / 255.0), max: vec3(o, "m_ColorMax", [255.0; 3]).map(|c| c / 255.0), tint: Tint::parse(o) },
                // Lit at its place [INFERENCE: by a full light: the colour drawn as is].
                "C_INIT_ColorLitPerParticle" => Init::Color { min: vec3(o, "m_ColorMin", [255.0; 3]).map(|c| c / 255.0), max: vec3(o, "m_ColorMax", [255.0; 3]).map(|c| c / 255.0), tint: None },
                "C_INIT_DistanceToCPInit" => Init::Distance { field: field("m_nFieldOutput", field::RADIUS), remap: Remap::parse(o, num(o, "m_flRemapBias", 0.5)).map_err(at)?, cp: index(o, "m_nStartCP", 0), set: set_method(o) },
                "C_INIT_VelocityRandom" => Init::Velocity {
                    cp: index(o, "m_nControlPointNumber", 0),
                    min: vector("m_LocalCoordinateSystemSpeedMin", [0.0; 3])?,
                    max: vector("m_LocalCoordinateSystemSpeedMax", [0.0; 3])?,
                    speed: [float("m_fSpeedMin", 0.0)?, float("m_fSpeedMax", 0.0)?],
                },
                "C_INIT_CreateWithinSphereTransform" => Init::Sphere {
                    cp: transform_cp(o, "m_TransformInput"),
                    radius: [float("m_fRadiusMin", 0.0)?, float("m_fRadiusMax", 0.0)?],
                    speed: [float("m_fSpeedMin", 0.0)?, float("m_fSpeedMax", 0.0)?],
                    local_speed: [vector("m_LocalCoordinateSystemSpeedMin", [0.0; 3])?, vector("m_LocalCoordinateSystemSpeedMax", [0.0; 3])?],
                    bias: vector("m_vecDistanceBias", [1.0; 3])?,
                    bias_abs: vec3(o, "m_vecDistanceBiasAbs", [0.0; 3]),
                    local: flag(o, "m_bLocalCoords", false),
                },
                "C_INIT_CreateSequentialPathV2" => Init::Path {
                    path: PathParams::parse(o),
                    count: float("m_flNumToAssign", 100.0)?,
                    looped: flag(o, "m_bLoop", true),
                    spread: float("m_fMaxDistance", 0.0)?,
                },
                "C_INIT_CreateAlongPath" => Init::AlongPath {
                    path: PathParams::parse(o),
                    // A draw over 0..1 by default (the constructor's `0x383950`).
                    t: match o.get("m_fT") {
                        Some(x) if x.as_f64().is_some() || x.str("m_nType").is_some() => float("m_fT", 0.0)?,
                        x => Float::uniform(x.map_or(0.0, |x| num(x, "m_flRandomMin", 0.0)), x.map_or(1.0, |x| num(x, "m_flRandomMax", 1.0))),
                    },
                    spread: float("m_fMaxDistance", 0.0)?,
                },
                "C_INIT_PositionOffset" => Init::Offset {
                    cp: transform_cp(o, "m_TransformInput"),
                    min: vector("m_OffsetMin", [0.0; 3])?,
                    max: vector("m_OffsetMax", [0.0; 3])?,
                    local: flag(o, "m_bLocalCoords", false),
                    by_radius: flag(o, "m_bProportional", false),
                },
                "C_INIT_MoveBetweenPoints" => Init::MoveBetween {
                    cp: index(o, "m_nEndControlPointNumber", 1),
                    speed: [float("m_flSpeedMin", 1.0)?, float("m_flSpeedMax", 1.0)?],
                    spread: float("m_flEndSpread", 0.0)?,
                    ahead: float("m_flStartOffset", 0.0)?,
                    past: float("m_flEndOffset", 0.0)?,
                    trail: flag(o, "m_bTrailBias", false),
                },
                "C_INIT_CreateWithinBox" => Init::Box { cp: index(o, "m_nControlPointNumber", 0), min: vector("m_vecMin", [0.0; 3])?, max: vector("m_vecMax", [0.0; 3])?, local: flag(o, "m_bLocalSpace", false) },
                "C_INIT_GlobalScale" => Init::Scale {
                    scale: num(o, "m_flScale", 1.0),
                    scale_cp: o.int("m_nScaleControlPointNumber").and_then(|k| usize::try_from(k).ok()),
                    cp: index(o, "m_nControlPointNumber", 0),
                    radius: flag(o, "m_bScaleRadius", true),
                    position: flag(o, "m_bScalePosition", true),
                    velocity: flag(o, "m_bScaleVelocity", true),
                },
                "C_INIT_InheritVelocity" => Init::InheritVelocity { cp: index(o, "m_nControlPointNumber", 0), scale: num(o, "m_flVelocityScale", 1.0) },
                "C_INIT_InitFloatCollection" => Init::Collection { input: float("m_InputValue", 0.0)?, field: field("m_nOutputField", field::RADIUS), slot: inits.len() },
                "C_INIT_InitialVelocityNoise" => Init::VelocityNoise {
                    cp: transform_cp_or_none(o, "m_TransformInput"),
                    min: vector("m_vecOutputMin", [0.0; 3])?,
                    max: vector("m_vecOutputMax", [1.0; 3])?,
                    scale: float("m_flNoiseScale", 1.0)?,
                    scale_loc: float("m_flNoiseScaleLoc", 0.01)?,
                    offset: float("m_flOffset", 0.0)?,
                    abs: vec3(o, "m_vecAbsVal", [0.0; 3]),
                    inv: vec3(o, "m_vecAbsValInv", [0.0; 3]),
                },
                "C_INIT_AgeNoise" => Init::AgeNoise { range: [num(o, "m_flAgeMin", 0.0), num(o, "m_flAgeMax", 1.0)], scale: num(o, "m_flNoiseScale", 1.0), scale_loc: num(o, "m_flNoiseScaleLoc", 1.0) },
                "C_INIT_CreationNoise" => Init::Noise {
                    field: field("m_nFieldOutput", field::RADIUS),
                    range: [num(o, "m_flOutputMin", 0.0), num(o, "m_flOutputMax", 1.0)],
                    scale: num(o, "m_flNoiseScale", 0.1),
                    scale_loc: num(o, "m_flNoiseScaleLoc", 0.001),
                    world_time: num(o, "m_flWorldTimeScale", 0.0),
                },
                "C_INIT_PositionWarp" => Init::Warp3 { cp: index(o, "m_nControlPointNumber", 0), min: vector("m_vecWarpMin", [1.0; 3])?, max: vector("m_vecWarpMax", [1.0; 3])? },
                "C_INIT_RemapInitialDirectionToTransformToVector" => Init::Direction {
                    cp: transform_cp(o, "m_TransformInput"),
                    field: field("m_nFieldOutput", field::POSITION),
                    scale: num(o, "m_flScale", 1.0),
                    normalize: flag(o, "m_bNormalize", false),
                },
                "C_INIT_RemapScalarToVector" => Init::ScalarToVector {
                    input: field("m_nFieldInput", 8),
                    output: field("m_nFieldOutput", field::POSITION),
                    range: [num(o, "m_flInputMin", 0.0), num(o, "m_flInputMax", 1.0)],
                    out: [vec3(o, "m_vecOutputMin", [0.0; 3]), vec3(o, "m_vecOutputMax", [1.0; 3])],
                    cp: index(o, "m_nControlPointNumber", 0),
                    local: flag(o, "m_bLocalCoords", true),
                },
                "C_INIT_VelocityFromNormal" => Init::FromNormal { speed: [num(o, "m_fSpeedMin", 0.0), num(o, "m_fSpeedMax", 0.0)] },
                "C_INIT_PositionPlaceOnGround" => Init::Ground {
                    reach: float("m_flMaxTraceLength", 128.0)?,
                    offset: float("m_flOffset", 0.0)?,
                    kill: o.str("m_nTraceMissBehavior") == Some("PARTICLE_TRACE_MISS_BEHAVIOR_KILL"),
                    along_normal: flag(o, "m_bTraceAlongNormal", false),
                    set_normal: flag(o, "m_bSetNormal", false),
                },
                "C_INIT_InitFromParentKilled" => Init::FromKilled { field: field("m_nAttributeToCopy", field::POSITION) },
                "C_INIT_InitFromCPSnapshot" => {
                    let read = field("m_nAttributeToRead", field::POSITION);
                    Init::FromSnapshot {
                        cp: index(o, "m_nControlPointNumber", 0),
                        read,
                        write: field("m_nAttributeToWrite", read),
                        local: o.int("m_nLocalSpaceCP").and_then(|k| usize::try_from(k).ok()),
                    }
                }
                "C_INIT_VelocityRadialRandom" => Init::Radial {
                    cp: index(o, "m_nControlPointNumber", 0),
                    speed: [float("m_fSpeedMin", 0.0)?, float("m_fSpeedMax", 0.0)?],
                    scale: vec3(o, "m_vecLocalCoordinateSystemSpeedScale", [1.0; 3]),
                },
                "C_INIT_RtEnvCull" => match (o.str("m_RtEnvName").unwrap_or("PRECIPITATION"), flag(o, "m_bCullOnMiss", false), flag(o, "m_bLifeAdjust", false)) {
                    // The life cut where a blocker stands along the way: the trace of its
                    // lifespan does it.
                    (_, _, true) => continue,
                    ("PRECIPITATION", true, _) | ("PRECIPITATIONBLOCKER", _, _) => Init::Sheltered,
                    _ => continue,
                },
                "C_INIT_LifespanFromVelocity" => Init::LifeToHit {
                    offset: num(o, "m_flTraceOffset", 0.0),
                    reach: num(o, "m_flMaxTraceLength", 1024.0),
                    scale: vec3(o, "m_vecComponentScale", [1.0; 3])[2],
                    planes: index(o, "m_nMaxPlanes", 16),
                },
                "C_INIT_CreateFromPlaneCache" => Init::FromPlanes { min: vec3(o, "m_vecOffsetMin", [0.0; 3]), max: vec3(o, "m_vecOffsetMax", [0.0; 3]) },
                "C_INIT_RingWave" => Init::Ring {
                    cp: o.get("m_TransformInput").map_or_else(|| index(o, "m_nControlPointNumber", 0), |t| index(t, "m_nControlPoint", 0)),
                    per_orbit: float("m_flParticlesPerOrbit", -1.0)?,
                    radius: float("m_flInitialRadius", 0.0)?,
                    thickness: float("m_flThickness", 0.0)?,
                    speed: [float("m_flInitialSpeedMin", 0.0)?, float("m_flInitialSpeedMax", 0.0)?],
                    angles: [float("m_flPitch", 0.0)?, float("m_flYaw", 0.0)?, float("m_flRoll", 0.0)?],
                    even: flag(o, "m_bEvenDistribution", false),
                    xy_only: flag(o, "m_bXYVelocityOnly", true),
                },
                "C_INIT_PositionWarpScalar" => Init::Warp { cp: index(o, "m_nControlPointNumber", 0), min: vec3(o, "m_vecWarpMin", [1.0; 3]), max: vec3(o, "m_vecWarpMax", [1.0; 3]), input: float("m_InputValue", 0.0)? },
                "C_INIT_InheritFromParentParticles" => Init::Inherit { field: field("m_nFieldOutput", field::RADIUS), scale: num(o, "m_flScale", 1.0), increment: index(o, "m_nIncrement", 1).max(1), random: flag(o, "m_bRandomDistribution", false) },
                "C_INIT_RandomSequence" => Init::Sequence { range: [num(o, "m_nSequenceMin", 0.0), num(o, "m_nSequenceMax", 0.0)] },
                "C_INIT_NormalAlignToCP" => {
                    const AXES: [&str; 6] = ["PARTICLE_CP_AXIS_X", "PARTICLE_CP_AXIS_Y", "PARTICLE_CP_AXIS_Z", "PARTICLE_CP_AXIS_NEGATIVE_X", "PARTICLE_CP_AXIS_NEGATIVE_Y", "PARTICLE_CP_AXIS_NEGATIVE_Z"];
                    let k = o.str("m_nControlPointAxis").and_then(|a| AXES.iter().position(|&n| n == a)).unwrap_or(0);
                    Init::AlignNormal { cp: transform_cp(o, "m_transformInput"), axis: k % 3, negative: k >= 3 }
                }
                // The yaw (set, or flipped by half a turn): not drawn here; a second sequence,
                // which no renderer here reads.
                "C_INIT_Orient2DRelToCP" | "C_INIT_RandomYawFlip" | "C_INIT_RandomSecondSequence" => continue,
                other => return Err(at(other.to_owned())),
            };
            inits.push(init);
        }
        let mut ops = Vec::new();
        // The force generators first: the step's movement takes their pushes.
        for (o, force) in functions(&v, "m_ForceGenerators").map(|o| (o, true)).chain(functions(&v, "m_Operators").map(|o| (o, false))) {
            let float = |key: &str, d: f32| Float::parse(o, key, d).map_err(at);
            let field = |key: &str, d: i64| o.int(key).unwrap_or(d);
            let op = match class(o).as_str() {
                "C_OP_RampScalarLinear" => Op::Ramp { field: field("m_nField", field::RADIUS), rate: [num(o, "m_RateMin", 0.0), num(o, "m_RateMax", 0.0)] },
                "C_OP_OscillateVector" if field("m_nField", field::POSITION) == field::POSITION => Op::Oscillate {
                    rate: [vec3(o, "m_RateMin", [0.0; 3]), vec3(o, "m_RateMax", [0.0; 3])],
                    frequency: [vec3(o, "m_FrequencyMin", [1.0; 3]), vec3(o, "m_FrequencyMax", [1.0; 3])],
                    times: [num(o, "m_flStartTime_min", 0.0), num(o, "m_flEndTime_min", 1.0)],
                    mult: num(o, "m_flOscMult", 2.0),
                    add: num(o, "m_flOscAdd", 0.5),
                    proportional: flag(o, "m_bProportional", true),
                    proportional_op: flag(o, "m_bProportionalOp", true),
                },
                "C_OP_DistanceToTransform" => Op::Distance {
                    field: field("m_nFieldOutput", field::RADIUS),
                    remap: Remap::parse(o, 0.5).map_err(at)?,
                    cp: transform_cp(o, "m_TransformStart"),
                    set: set_method(o),
                    scale: Vector::parse(o, "m_vecComponentScale", [1.0; 3]).map_err(at)?,
                },
                "C_OP_SetFloat" => Op::SetFloat { input: float("m_InputValue", 0.0)?, field: field("m_nOutputField", field::RADIUS), set: set_method(o) },
                "C_OP_SetVec" => Op::SetVec { input: Vector::parse(o, "m_InputValue", [1.0; 3]).map_err(at)?, field: field("m_nOutputField", field::COLOR), normalize: flag(o, "m_bNormalizedOutput", false), set: set_method(o) },
                "C_OP_Decay" => Op::Decay,
                "C_OP_FadeAndKill" => Op::FadeAndKill {
                    fade_in: [num(o, "m_flStartFadeInTime", 0.0), num(o, "m_flEndFadeInTime", 0.5)],
                    fade_out: [num(o, "m_flStartFadeOutTime", 0.5), num(o, "m_flEndFadeOutTime", 1.0)],
                    alpha: [num(o, "m_flStartAlpha", 1.0), num(o, "m_flEndAlpha", 0.0)],
                },
                "C_OP_BasicMovement" => Op::Movement { drag: num(o, "m_fDrag", 0.0), gravity: vec3(o, "m_Gravity", [0.0; 3]) },
                "C_OP_InterpolateRadius" => Op::Radius {
                    times: [num(o, "m_flStartTime", 0.0), num(o, "m_flEndTime", 1.0)],
                    scales: [num(o, "m_flStartScale", 1.0), num(o, "m_flEndScale", 1.0)],
                    bias: num(o, "m_flBias", 0.5),
                    ease: flag(o, "m_bEaseInAndOut", false),
                },
                "C_OP_FadeOutSimple" => Op::FadeOutSimple { time: num(o, "m_flFadeOutTime", 0.25) },
                // The simple fade in is the other with one time, a share of the life.
                "C_OP_FadeInSimple" => Op::FadeIn { times: [num(o, "m_flFadeInTime", 0.25); 2], proportional: true },
                "C_OP_PlaneCull" => Op::PlaneCull { cp: index(o, "m_nPlaneControlPoint", 0), dir: normalized(vec3(o, "m_vecPlaneDirection", [0.0, 0.0, 1.0])), offset: num(o, "m_flPlaneOffset", 0.0) },
                "C_OP_DistanceBetweenTransforms" => Op::CpsDistance {
                    field: field("m_nFieldOutput", field::RADIUS),
                    remap: Remap::parse(o, 0.5).map_err(at)?,
                    cps: [transform_cp(o, "m_TransformStart"), transform_cp(o, "m_TransformEnd")],
                    set: set_method(o),
                },
                "C_OP_SpinUpdate" => Op::Spin,
                "C_OP_ColorInterpolate" => Op::ColorFade {
                    fade: vec3(o, "m_ColorFade", [255.0; 3]).map(|c| c / 255.0),
                    times: [num(o, "m_flFadeStartTime", 0.0), num(o, "m_flFadeEndTime", 1.0)],
                    ease: flag(o, "m_bEaseInOut", true),
                },
                "C_OP_LerpEndCapScalar" => Op::LerpEndCap { field: field("m_nFieldOutput", field::RADIUS), output: num(o, "m_flOutput", 1.0), time: num(o, "m_flLerpTime", 1.0) },
                "C_OP_EndCapTimedDecay" => Op::EndCapDecay { time: num(o, "m_flDecayTime", 1.0) },
                "C_OP_EndCapDecay" => Op::EndCapDecay { time: 0.0 },
                "C_OP_ClampScalar" => Op::Clamp { field: field("m_nFieldOutput", field::RADIUS), range: [float("m_flOutputMin", 0.0)?, float("m_flOutputMax", 1.0)?] },
                "C_OP_FadeIn" => Op::FadeIn { times: [num(o, "m_flFadeInTimeMin", 0.25), num(o, "m_flFadeInTimeMax", 0.25)], proportional: flag(o, "m_bProportional", true) },
                "C_OP_FadeOut" => Op::FadeOut {
                    times: [num(o, "m_flFadeOutTimeMin", 0.25), num(o, "m_flFadeOutTimeMax", 0.25)],
                    proportional: flag(o, "m_bProportional", true),
                    ease: flag(o, "m_bEaseInAndOut", true),
                    bias: num(o, "m_flFadeBias", 0.5),
                },
                "C_OP_MovementRotateParticleAroundAxis" => Op::Revolve { axis: normalized(vec3(o, "m_vecRotAxis", [0.0, 0.0, 1.0])), rate: float("m_flRotRate", 180.0)?, cp: transform_cp(o, "m_TransformInput") },
                "C_OP_Cull" => Op::Cull { share: num(o, "m_flCullPerc", 0.5), times: [num(o, "m_flCullStart", 0.0), num(o, "m_flCullEnd", 1.0)], exp: num(o, "m_flCullExp", 1.0) },
                "C_OP_CurlNoiseForce" => Op::Curl { freq: Vector::parse(o, "m_vecNoiseFreq", [1.0; 3]).map_err(at)?, scale: Vector::parse(o, "m_vecNoiseScale", [1000.0; 3]).map_err(at)? },
                "C_OP_TurbulenceForce" => Op::Turbulence {
                    coords: [num(o, "m_flNoiseCoordScale0", 1.0), num(o, "m_flNoiseCoordScale1", 0.0), num(o, "m_flNoiseCoordScale2", 0.0), num(o, "m_flNoiseCoordScale3", 0.0)],
                    amounts: [vec3(o, "m_vecNoiseAmount0", [1.0; 3]), vec3(o, "m_vecNoiseAmount1", [0.5; 3]), vec3(o, "m_vecNoiseAmount2", [0.25; 3]), vec3(o, "m_vecNoiseAmount3", [0.125; 3])],
                    strength: float("m_flOpStrength", 1.0)?,
                },
                "C_OP_LerpScalar" => Op::Lerp { field: field("m_nFieldOutput", field::RADIUS), output: float("m_flOutput", 0.0)?, times: [num(o, "m_flStartTime", 0.0), num(o, "m_flEndTime", 1.0)] },
                "C_OP_LocalAccelerationForce" => Op::LocalAccel { cp: index(o, "m_nCP", 0), accel: Vector::parse(o, "m_vecAccel", [0.0; 3]).map_err(at)? },
                "C_OP_MaxVelocity" => Op::MaxSpeed { max: num(o, "m_flMaxVelocity", 0.0), min: float("m_flMinVelocity", 0.0)? },
                "C_OP_PerParticleForce" => Op::Force { scale: float("m_flForceScale", 1.0)?, force: Vector::parse(o, "m_vForce", [0.0; 3]).map_err(at)? },
                "C_OP_PositionLock" => Op::Lock {
                    cp: transform_cp(o, "m_TransformInput"),
                    start: [num(o, "m_flStartTime_min", 1.0), num(o, "m_flStartTime_max", 1.0)],
                    end: [num(o, "m_flEndTime_min", 1.0), num(o, "m_flEndTime_max", 1.0)],
                    rot: flag(o, "m_bLockRot", false),
                    jump: num(o, "m_flJumpThreshold", 512.0),
                },
                "C_OP_RampScalarLinearSimple" => Op::RampSimple { field: field("m_nField", field::RADIUS), rate: num(o, "m_Rate", 0.0), times: [num(o, "m_flStartTime", 0.0), num(o, "m_flEndTime", 1.0)] },
                "C_OP_Spin" => Op::Turn { rate: num(o, "m_nSpinRateDegrees", 0.0), fade_out: [num(o, "m_flOpStartFadeOutTime", 0.0), num(o, "m_flOpEndFadeOutTime", 0.0)] },
                "C_OP_SpinYaw" => Op::TurnYaw { rate: num(o, "m_nSpinRateDegrees", 0.0) },
                // What keeps particles on the ground as they move: the one system running it
                // (the bomb's ground ring) lives a step [INFERENCE: not run].
                "C_OP_MovementPlaceOnGround" => continue,
                // The defaults: `particles.dll`'s constructor (the axes': [INFERENCE] none set).
                "C_OP_RotateVector" => Op::RotateVector {
                    field: field("m_nFieldOutput", field::NORMAL),
                    axes: [vec3(o, "m_vecRotAxisMin", [0.0; 3]), vec3(o, "m_vecRotAxisMax", [0.0; 3])],
                    rates: [num(o, "m_flRotRateMin", 180.0), num(o, "m_flRotRateMax", 180.0)],
                    normalize: flag(o, "m_bNormalize", true),
                    scale: float("m_flScale", 1.0)?,
                },
                "C_OP_RemapDotProductToScalar" => {
                    let output = field("m_nFieldOutput", field::RADIUS);
                    // An alpha takes no more than its 0..1.
                    let held = |v: f32| if matches!(output, field::ALPHA | field::ALPHA_ALTERNATE) { v.clamp(0.0, 1.0) } else { v };
                    Op::DotProduct {
                        facing: match (flag(o, "m_bUseParticleVelocity", false), flag(o, "m_bUseParticleNormal", false)) {
                            (true, _) => Facing::Velocity,
                            (_, true) => Facing::Normal,
                            _ => Facing::Cp(index(o, "m_nInputCP1", 0)),
                        },
                        to: index(o, "m_nInputCP2", 0),
                        field: output,
                        input: [num(o, "m_flInputMin", 0.0), num(o, "m_flInputMax", 1.0)],
                        output: [held(num(o, "m_flOutputMin", 0.0)), held(num(o, "m_flOutputMax", 1.0))],
                        active: flag(o, "m_bActiveRange", false),
                        set: set_method(o),
                    }
                }
                "C_OP_SetCPtoVector" => Op::CpToVector { cp: index(o, "m_nCPInput", 0), field: field("m_nFieldOutput", field::POSITION) },
                "C_OP_VelocityDecay" => Op::VelocityDecay { min: num(o, "m_flMinVelocity", 1.0) },
                "C_OP_AlphaDecay" => Op::AlphaDecay { min: num(o, "m_flMinAlpha", 0.0) },
                "C_OP_CalculateVectorAttribute" => Op::CalculateVector {
                    start: vec3(o, "m_vStartValue", [0.0; 3]),
                    cps: [named_cp(o, "m_nControlPointInput1"), named_cp(o, "m_nControlPointInput2")],
                    fields: [field("m_nFieldInput1", field::POSITION), field("m_nFieldInput2", field::POSITION)],
                    scales: [num(o, "m_flControlPointScale1", -1.0), num(o, "m_flControlPointScale2", 0.0), num(o, "m_flInputScale1", 1.0), num(o, "m_flInputScale2", 0.0)],
                    out: vec3(o, "m_vFinalOutputScale", [1.0; 3]),
                    field: field("m_nFieldOutput", field::NORMAL),
                },
                "C_OP_OrientTo2dDirection" => Op::OrientTo2d {
                    // The way it moves by default (`PVEC_TYPE_PARTICLE_VELOCITY`).
                    input: if o.get("m_vecInput").is_some() { Vector::parse(o, "m_vecInput", [0.0; 3]).map_err(at)? } else { Vector::Velocity },
                    offset: num(o, "m_flRotOffset", 0.0),
                    strength: num(o, "m_flSpinStrength", 1.0),
                    field: field("m_nFieldOutput", field::ROLL),
                },
                "C_OP_TimeVaryingForce" => Op::TimeForce {
                    forces: [vec3(o, "m_StartingForce", [0.0; 3]), vec3(o, "m_EndingForce", [0.0; 3])],
                    times: [num(o, "m_flStartLerpTime", 0.0), num(o, "m_flEndLerpTime", 10.0)],
                },
                "C_OP_DampenToCP" => Op::DampenToCp { cp: index(o, "m_nControlPointNumber", 0), range: num(o, "m_flRange", 100.0), scale: num(o, "m_flScale", 1.0) },
                "C_OP_FadeAndKillForTracers" => Op::TracerFade {
                    fade_in: [num(o, "m_flStartFadeInTime", 0.0), num(o, "m_flEndFadeInTime", 0.5)],
                    fade_out: [num(o, "m_flStartFadeOutTime", 0.5), num(o, "m_flEndFadeOutTime", 1.0)],
                    alpha: [num(o, "m_flStartAlpha", 1.0), num(o, "m_flEndAlpha", 0.0)],
                },
                // Wholly toward it by default [INFERENCE: the constructor's value not read].
                "C_OP_PointVectorAtNextParticle" => Op::TowardNext { field: field("m_nFieldOutput", field::NORMAL), share: float("m_flInterpolation", 1.0)?.constant(), previous: flag(o, "m_bPrevious", false) },
                "C_OP_RemapSpeed" => Op::RemapSpeed {
                    field: field("m_nFieldOutput", field::RADIUS),
                    input: [num(o, "m_flInputMin", 0.0), num(o, "m_flInputMax", 1.0)],
                    output: [num(o, "m_flOutputMin", 0.0), num(o, "m_flOutputMax", 1.0)],
                    set: set_method(o),
                },
                "C_OP_OscillateScalar" => Op::OscillateScalar {
                    field: field("m_nField", field::ALPHA),
                    rate: [num(o, "m_RateMin", 0.0), num(o, "m_RateMax", 0.0)],
                    frequency: [num(o, "m_FrequencyMin", 1.0), num(o, "m_FrequencyMax", 1.0)],
                    times: [num(o, "m_flStartTime_min", 0.0), num(o, "m_flEndTime_min", 1.0)],
                    mult: num(o, "m_flOscMult", 2.0),
                    add: num(o, "m_flOscAdd", 0.5),
                    proportional: flag(o, "m_bProportional", true),
                    proportional_op: flag(o, "m_bProportionalOp", true),
                },
                "C_OP_DistanceCull" => Op::DistanceCull { cp: index(o, "m_nControlPoint", 0), distance: float("m_flDistance", 0.0)?, inside: flag(o, "m_bCullInside", false) },
                "C_OP_TwistAroundAxis" => Op::Twist { cp: index(o, "m_nControlPointNumber", 0), axis: normalized(vec3(o, "m_TwistAxis", [0.0, 0.0, 1.0])), amount: num(o, "m_fForceAmount", 0.0) },
                // What sets the normal or turns by an orientation (the control points have
                // none), oscillates what is not drawn, or blows with a wind the world has not.
                "C_OP_OscillateVector" | "C_OP_RemapControlPointOrientationToRotation" | "C_OP_ExternalWindForce" => continue,
                "C_OP_RandomForce" => Op::RandomForce { min: vec3(o, "m_MinForce", [0.0; 3]), max: vec3(o, "m_MaxForce", [0.0; 3]) },
                "C_OP_AttractToControlPoint" => Op::Attract {
                    cp: transform_cp(o, "m_TransformInput"),
                    amount: float("m_fForceAmount", 100.0)?,
                    falloff: num(o, "m_fFalloffPower", 2.0),
                    scale: vec3(o, "m_vecComponentScale", [1.0; 3]),
                },
                "C_OP_Noise" => Op::Noise {
                    field: field("m_nFieldOutput", field::RADIUS),
                    range: [num(o, "m_flOutputMin", 0.0), num(o, "m_flOutputMax", 1.0)],
                    scale: num(o, "m_fl4NoiseScale", 0.1),
                    anim: num(o, "m_flNoiseAnimationTimeScale", 0.0),
                    additive: flag(o, "m_bAdditive", false),
                },
                "C_OP_VectorNoise" => Op::VectorNoise {
                    field: field("m_nFieldOutput", field::COLOR),
                    min: vec3(o, "m_vecOutputMin", [0.0; 3]),
                    max: vec3(o, "m_vecOutputMax", [1.0; 3]),
                    scale: num(o, "m_fl4NoiseScale", 0.1),
                    anim: num(o, "m_flNoiseAnimationTimeScale", 0.0),
                    additive: flag(o, "m_bAdditive", false),
                    strength: float("m_flOpStrength", 1.0)?,
                },
                "C_OP_SetAttributeToScalarExpression" => Op::Expression {
                    field: field("m_nOutputField", field::RADIUS),
                    a: float("m_flInput1", 0.0)?,
                    b: float("m_flInput2", 0.0)?,
                    by: match o.str("m_nExpression") {
                        Some("SCALAR_EXPRESSION_ADD") | None => Expression::Add,
                        Some("SCALAR_EXPRESSION_SUBTRACT") => Expression::Subtract,
                        Some("SCALAR_EXPRESSION_MUL") => Expression::Multiply,
                        Some("SCALAR_EXPRESSION_DIVIDE") => Expression::Divide,
                        Some("SCALAR_EXPRESSION_INPUT_1") => Expression::First,
                        Some("SCALAR_EXPRESSION_MIN") => Expression::Min,
                        Some("SCALAR_EXPRESSION_MAX") => Expression::Max,
                        Some("SCALAR_EXPRESSION_MOD") => Expression::Mod,
                        Some(other) => return Err(at(other.to_owned())),
                    },
                    set: set_method(o),
                },
                // The collection's value is every particle's.
                "C_OP_SetFloatCollection" => Op::SetFloat { input: float("m_InputValue", 0.0)?, field: field("m_nOutputField", field::RADIUS), set: set_method(o) },
                "C_OP_InheritFromParentParticlesV2" if o.str("m_nMissingParentBehavior") == Some("MISSING_PARENT_KILL") => Op::ParentGone,
                "C_OP_InheritFromParentParticlesV2" => continue,
                "C_OP_SetPerChildControlPoint" => Op::PerChildCp {
                    group: o.int("m_nChildGroupID").unwrap_or(0),
                    cp: index(o, "m_nFirstControlPoint", 0),
                    count: (!flag(o, "m_bNumBasedOnParticleCount", false)).then(|| index(o, "m_nNumControlPoints", 1)),
                    source: float("m_nFirstSourcePoint", 0.0)?,
                },
                "C_OP_SetChildControlPoints" => Op::ChildCps {
                    group: o.int("m_nChildGroupID").unwrap_or(0),
                    first: index(o, "m_nFirstControlPoint", 0),
                    count: index(o, "m_nNumControlPoints", 1),
                    source: float("m_nFirstSourcePoint", 0.0)?,
                },
                // A force not run here pushes nothing.
                _ if force => continue,
                other => return Err(at(other.to_owned())),
            };
            ops.push((op, When::of(o)));
        }
        let mut renders = Vec::new();
        let mut models = Vec::new();
        let mut projected = Vec::new();
        for o in functions(&v, "m_Renderers") {
            // One bending what is behind it (a ripple) reads the frame drawn so far, which these
            // are not given: its texture alone would be a coloured square.
            if flag(o, "m_bRefract", false) {
                continue;
            }
            let kind = match class(o).as_str() {
                "C_OP_RenderSprites" => spritecard::Kind::Sprites,
                "C_OP_RenderTrails" => spritecard::Kind::Trails,
                "C_OP_RenderRopes" => spritecard::Kind::Ropes,
                // A light the particles cast: the game's own light of the shot stands in.
                // A sound it plays: the game plays its own.
                "C_OP_RenderStandardLight" | "C_OP_RenderSound" => continue,
                // A material thrown onto the world (a scorch mark): the world draws it.
                "C_OP_RenderProjected" => {
                    // Its material, or the first of its list [INFERENCE: one a particle, of a
                    // list of one here].
                    let material = o.str("m_hProjectedMaterial").filter(|m| !m.is_empty()).or_else(|| o.array("m_vecProjectedMaterials").iter().find_map(|m| m.str("m_hMaterial").filter(|m| !m.is_empty())));
                    if let Some(material) = material {
                        let depths = flag(o, "m_bEnableProjectedDepthControls", false).then(|| [num(o, "m_flMinProjectionDepth", -8.0), num(o, "m_flMaxProjectionDepth", 8.0)]);
                        // [INFERENCE: a variable's attribute by default the scratch float, which
                        // the systems feeding `$particle_age` set]
                        let age = o.array("m_MaterialVars").iter().find(|v| v.str("m_strVariable") == Some("$particle_age")).map(|v| v.int("m_nVariableField").unwrap_or(field::SCRATCH_FLOAT));
                        projected.push(ProjectedRender { material: material.into(), depths, age });
                    }
                    continue;
                }
                "C_OP_RenderModels" => {
                    if let Some(model) = o.array("m_ModelList").iter().find_map(|m| m.str("m_model").filter(|m| !m.is_empty())) {
                        models.push(ModelRender { model: model.into(), ignore_normal: flag(o, "m_bIgnoreNormal", false), up: flag(o, "m_bOrientZ", false) });
                    }
                    continue;
                }
                other => return Err(at(other.to_owned())),
            };
            renders.push(spritecard::Card::parse(vpk, o, kind).map_err(at)?);
        }
        // The other constraints are not run here.
        let mut constraints = Vec::new();
        for o in functions(&v, "m_Constraints") {
            let float = |key: &str, d: f32| Float::parse(o, key, d).map_err(at);
            match class(o).as_str() {
                "C_OP_WorldTraceConstraint" => constraints.push(Constraint::World {
                    bounce: float("m_flBounceAmount", 0.0)?,
                    slide: float("m_flSlideAmount", 0.0)?,
                    stop: float("m_flStopSpeed", -1.0)?,
                    set_normal: flag(o, "m_bSetNormal", false),
                }),
                "C_OP_ConstrainDistance" => constraints.push(Constraint::Distance {
                    cp: index(o, "m_nControlPointNumber", 0),
                    offset: vec3(o, "m_CenterOffset", [0.0; 3]),
                    min: float("m_fMinDistance", 0.0)?,
                    max: float("m_fMaxDistance", 100.0)?,
                }),
                _ => {}
            }
        }
        let mut children = Vec::new();
        for c in v.array("m_Children") {
            if depth < MAX_DEPTH
                && !flag(c, "m_bDisableChild", false)
                && let Some(child) = c.str("m_ChildRef")
            {
                children.push(Def::load(vpk, child, depth + 1)?);
            }
        }
        let color = match v.floats("m_ConstantColor")[..] {
            [r, g, b, ..] => [r / 255.0, g / 255.0, b / 255.0],
            _ => [1.0; 3],
        };
        let snapshot = match (v.str("m_hSnapshot").filter(|p| !p.is_empty()), v.int("m_nSnapshotControlPoint").and_then(|k| usize::try_from(k).ok())) {
            (Some(file), Some(cp)) => Some((cp, Arc::new(Snapshot::load(vpk, file).map_err(|e| format!("{path}: {file}: {e}"))?))),
            _ => None,
        };
        let ordered = functions(&v, "m_Renderers").any(|o| class(o) == "C_OP_RenderRopes" || o.str("m_nSortMethod") == Some("PARTICLE_SORTING_CREATION_TIME"))
            || functions(&v, "m_Operators").any(|o| flag(o, "m_bForcePreserveParticleOrder", false))
            || children.iter().any(|c| c.ordered);
        let configs = v
            .array("m_controlPointConfigurations")
            .iter()
            .map(|c| Config {
                name: c.str("m_name").unwrap_or("").to_owned(),
                drivers: c
                    .array("m_drivers")
                    .iter()
                    .map(|d| Driver {
                        cp: index(d, "m_iControlPoint", 0),
                        attachment: match d.str("m_iAttachType") {
                            Some("PATTACH_POINT" | "PATTACH_POINT_FOLLOW") => Some(d.str("m_attachmentName").map(str::to_owned)),
                            Some("PATTACH_WORLDORIGIN") => None,
                            _ => Some(None),
                        },
                        offset: vec3(d, "m_vecOffset", [0.0; 3]),
                    })
                    .collect(),
            })
            .collect();
        Ok(Def {
            max: index(&v, "m_nMaxParticles", 1000),
            radius: num(&v, "m_flConstantRadius", 5.0),
            life: num(&v, "m_flConstantLifespan", 1.0),
            color,
            roll: num(&v, "m_flConstantRotation", 0.0),
            spin: num(&v, "m_flConstantRotationSpeed", 0.0),
            sequence: num(&v, "m_nConstantSequenceNumber", 0.0),
            max_draw: num(&v, "m_flMaxDrawDistance", f32::MAX),
            fallback: v.str("m_hFallback").filter(|p| !p.is_empty()).map(|p| (p.to_owned(), index(&v, "m_nFallbackMaxCount", 0))).filter(|f| f.1 > 0),
            initial: index(&v, "m_nInitialParticles", 0),
            pre_sim: num(&v, "m_flPreSimulationTime", 0.0),
            places,
            orients,
            choose,
            pre,
            group: v.int("m_nGroupID").unwrap_or(0),
            configs,
            stops,
            emitters,
            inits,
            ops,
            renders,
            constraints,
            models,
            projected,
            children,
            snapshot,
            ordered,
        })
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Particle {
    pos: [f32; 3],
    vel: [f32; 3],
    color: [f32; 3],
    scratch: [f32; 3],
    normal: [f32; 3],
    /// Its float attributes by slot ([`FLOATS`]), and what it was made with.
    f: [f32; FLOATS.len()],
    f0: [f32; FLOATS.len()],
    color0: [f32; 3],
    /// Seconds since it was made.
    age: f32,
    /// Its emission's number.
    number: u32,
    /// Its place among its system's particles.
    slot: u32,
    /// Its own draws for operators ([`hashed`]).
    seed: u32,
    dead: bool,
    /// Where it was as the step began.
    prev: [f32; 3],
    /// It rests on what stopped it ([`Constraint::World`]).
    stuck: bool,
}

impl Particle {
    /// Its life gone by, 0..1.
    fn age_norm(&self) -> f32 {
        if self.f[LIFE] > 0.0 { (self.age / self.f[LIFE]).clamp(0.0, 1.0) } else { 1.0 }
    }

    /// `v` into float attribute `field` as `set` says (while it is made, its initial value is
    /// its current one).
    fn set(&mut self, field: i64, v: f32, set: Set) {
        let Some(k) = slot(field) else { return };
        let (current, initial) = (self.f[k], self.f0[k]);
        self.f[k] = match set {
            Set::Value => v,
            Set::ScaleInitial => initial * v,
            Set::ScaleCurrent => current * v,
            Set::AddInitial => initial + v,
            Set::AddCurrent => current + v,
        };
    }

    fn get(&self, field: i64) -> Option<f32> {
        slot(field).map(|k| self.f[k])
    }

    fn set_vec(&mut self, field: i64, v: [f32; 3]) {
        match field {
            field::POSITION => self.pos = v,
            field::COLOR => self.color = v,
            field::SCRATCH_VECTOR => self.scratch = v,
            field::NORMAL => self.normal = v,
            _ => {}
        }
    }

    fn get_vec(&self, field: i64) -> Option<[f32; 3]> {
        match field {
            field::POSITION => Some(self.pos),
            field::COLOR => Some(self.color),
            field::SCRATCH_VECTOR => Some(self.scratch),
            field::NORMAL => Some(self.normal),
            _ => None,
        }
    }

    /// Its initial values: what it was made with.
    fn made(&mut self) {
        self.f0 = self.f;
        self.color0 = self.color;
    }
}

/// What befalls a system and the systems under it: emission stops (its particles going with
/// `destroy`, its end cap playing with `end_cap`), or it ends.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Event {
    Stop { destroy: bool, end_cap: bool },
    End,
}

/// A system running: its definition, its parent's place in the scene's list and where the
/// systems under it end there, its control points (its parent's or the scene's, then its own
/// operators'), its particles and its emitters' progress.
struct Instance {
    def: Arc<DefRef>,
    parent: Option<usize>,
    end: usize,
    cps: Cps,
    particles: Vec<Particle>,
    emitted: u32,
    started: bool,
    /// Its age, and its end cap's once it plays.
    age: f32,
    /// Its last step's length.
    step: f32,
    end_cap: Option<f32>,
    stopped: bool,
    ended: bool,
    /// Per emitter: an instantaneous one's particles still to come (below 0 before its start),
    /// a continuous one's share of a particle carried.
    emitting: Vec<f32>,
    /// What its initializers count across emissions, and the hits its lifespan traces found.
    counters: Counters,
    planes: Planes,
    /// The control points it hands the systems under it: each group's ([`Op::ChildCps`]), and
    /// each group's by which of the group a system is ([`Pre::PerChildCp`]).
    handed: Vec<(i64, usize, [f32; 3])>,
    handed_each: Vec<(i64, usize, usize, [f32; 3])>,
    /// The control points its parent handed it last, each with where the parent's own was then:
    /// kept once the particle that placed it is gone, till the parent's own moves (CS2's
    /// children hold their control points; a parent's reach them only as they are set).
    kept: Vec<(usize, [f32; 3], [f32; 3])>,
    /// How many of each group under it run ([`Pre::EnableChildren`]).
    enabled: Vec<(i64, usize)>,
    /// What its operators that run once found, by their place among [`Def::pre`].
    once: Vec<Option<f32>>,
    /// Its particles killed in its last step, as they were (what the systems under it start
    /// from: [`Init::FromKilled`]).
    killed: Vec<Particle>,
    /// It has nothing left to do ([`Instance::done`]) as of its last step; nor has any under
    /// it, and it runs no more: an impact's dust outlives a dozen systems of its by seconds.
    spent: bool,
    over: bool,
    /// The snapshot bound to a control point: its own definition's, else its parent's.
    snapshot: Option<Bound>,
    /// The light where it is, when it is told ([`WorldSystem::light`]).
    light: Option<[f32; 3]>,
}

/// The hits a system's lifespan traces found (`C_INIT_LifespanFromVelocity`'s plane cache),
/// which its children start from: the newest, the oldest replaced first.
#[derive(Debug, Default)]
struct Planes {
    points: Vec<[f32; 3]>,
    next: usize,
}

impl Planes {
    /// `p` kept among the `most` newest.
    fn keep(&mut self, p: [f32; 3], most: usize) {
        if self.points.len() < most.max(1) {
            self.points.push(p);
        } else {
            let k = self.next % self.points.len();
            self.points[k] = p;
            self.next = k + 1;
        }
    }
}

/// What a system's initializers count across its emissions: the parent's particles handed
/// down from, the ring wave's particles placed, the place along a path, the draws made once for
/// the system (by initializer); and the particles it has as one is made.
#[derive(Debug, Clone, Copy, Default)]
struct Counters {
    inherited: u32,
    ring: u32,
    path: PathPlace,
    /// The sequential path's curve for the particles being made (`0x14e450` makes it once
    /// for a batch, its control points unchanged).
    curve: Option<[[f32; 3]; 3]>,
    collection: [Option<f32>; COLLECTION_SLOTS],
    active: usize,
    /// The particle's place in this step's emission (what it starts from of the parent's
    /// killed: [`Init::FromKilled`]).
    batch: u32,
}

/// The initializers that may draw once for a system.
const COLLECTION_SLOTS: usize = 32;

/// A definition shared by its instance (a child's within its parent's tree).
struct DefRef {
    root: Arc<Def>,
    /// The child indices from the root down to it.
    path: Vec<usize>,
}

impl DefRef {
    fn get(&self) -> &Def {
        self.path.iter().fold(&*self.root, |d, &k| &d.children[k])
    }
}

/// The scene's camera: its place, its axes and its focal length over the panel's half-width;
/// in the game's world, its own world-to-clip matrix (by columns, clip Y down as CS2's
/// shaders take it).
#[derive(Debug, Clone, Copy)]
pub struct Camera {
    pub origin: [f32; 3],
    pub forward: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    /// 1 / tan(fov / 2).
    pub focal: f32,
    pub clip: Option<[f32; 16]>,
}

impl Camera {
    fn new(origin: [f32; 3], look_at: [f32; 3], fov: f32) -> Camera {
        let forward = normalized(sub(look_at, origin));
        let world_up = if forward[2].abs() > 0.999 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
        let right = normalized(cross(forward, world_up));
        let up = cross(right, forward);
        Camera { origin, forward, right, up, focal: 1.0 / (fov.to_radians() / 2.0).tan().max(1e-3), clip: None }
    }
}

/// The systems a list of instances (parents before their children) runs on: a step of `dt` at
/// `time`, the scene's control points `cps` and the world `world`.
fn advance(instances: &mut [Instance], (cps, time, dt): (&Cps, f32, f32), rng: &mut Rng, (world, viewer): (Option<&dyn Collide>, Option<Cp>)) {
    for i in 0..instances.len() {
        let (before, rest) = instances.split_at_mut(i);
        let Some((inst, after)) = rest.split_first_mut() else { continue };
        if inst.over {
            continue;
        }
        let parent = inst.parent.and_then(|p| before.get(p));
        if let Some(event) = inst.step(cps, parent, (time, dt), rng, (world, viewer)) {
            let under = inst.end.saturating_sub(i + 1);
            for child in after.iter_mut().take(under) {
                child.apply(event);
            }
        }
    }
    for i in instances.iter_mut().filter(|i| !i.over) {
        i.spent = i.done() && i.killed.is_empty();
        i.over = i.spent;
    }
    // The last first: what runs under one keeps it running, and one that starts as its parent's
    // particles die waits for them.
    for i in (0..instances.len()).rev() {
        let Some(p) = instances[i].parent else { continue };
        instances[i].over &= instances[p].spent || !instances[i].waits_for_deaths();
        instances[p].over &= instances[i].over;
    }
}

/// What the instances' renderers draw seen by `camera`, bottom first.
fn draws(instances: &[Instance], time: f32, camera: &Camera) -> Vec<Batch> {
    let mut out = Vec::new();
    let mut rng = Rng(7);
    for inst in instances.iter().filter(|i| !i.ended && !i.particles.is_empty()) {
        let def = inst.def.get();
        // Too far from the game's view [INFERENCE: by its first control point].
        if camera.clip.is_some() && length(sub(inst.cps[0].pos, camera.origin)) > def.max_draw {
            continue;
        }
        let cx = Cx { cps: &inst.cps, time, age: inst.age, dt: inst.step, count: inst.particles.len() as f32, init: false, world: None, light: inst.light };
        out.extend(def.renders.iter().filter_map(|card| card.batch(&inst.particles, &cx, camera, &mut rng)));
    }
    out
}

/// The children the systems' group choices leave out (`C_OP_ChooseRandomChildrenInGroup`, run
/// once as the systems start): of a system's children in a group, all but as many as it
/// keeps, drawn, end with what runs under them.
fn choose_children(list: &mut [Instance], rng: &mut Rng) {
    for i in 0..list.len() {
        let def = Arc::clone(&list[i].def);
        for (group, count) in &def.get().choose {
            let end = list[i].end;
            let mut members: Vec<usize> = (i + 1..end).filter(|&j| list[j].parent == Some(i) && list[j].def.get().group == *group).collect();
            let keep = count.constant().round().max(0.0) as usize;
            while members.len() > keep {
                let k = ((rng.unit() * members.len() as f32) as usize).min(members.len() - 1);
                let j = members.swap_remove(k);
                let under = list[j].end;
                for x in &mut list[j..under] {
                    x.ended = true;
                }
            }
        }
    }
}

/// The instances of definition `root` and its children, its choices of them made.
fn instances_of(root: &Arc<Def>, rng: &mut Rng) -> Vec<Instance> {
    let mut list = Vec::new();
    instances(root, Vec::new(), None, &mut list);
    choose_children(&mut list, rng);
    list
}

/// The system at `path` and its children, loaded.
pub fn load_def(vpk: &Arc<Vpk>, path: &str) -> Result<Arc<Def>, String> {
    Def::load(vpk, path, 0).map(Arc::new)
}

/// The system at `path` as [`load_def`] loads it, its own particles drawn by the renderers of
/// the system at `drawn_by`.
pub fn load_def_drawn_by(vpk: &Arc<Vpk>, path: &str, drawn_by: &str) -> Result<Arc<Def>, String> {
    let renders = Def::load(vpk, drawn_by, MAX_DEPTH)?.renders;
    Ok(Arc::new(Def { renders, ..Def::load(vpk, path, 0)? }))
}

impl Def {
    /// What runs in its place, and from how many of it.
    pub fn fallback(&self) -> Option<(&str, usize)> {
        self.fallback.as_ref().map(|(path, most)| (path.as_str(), *most))
    }

    /// How far from the camera it is still drawn.
    pub fn max_draw(&self) -> f32 {
        self.max_draw
    }
}

/// A system running in the game's world: its control points as the game places them (each
/// keeping where it was a step ago), its time and its instances.
pub struct WorldSystem {
    cps: Cps,
    time: f32,
    instances: Vec<Instance>,
    rng: Rng,
    config: Option<Config>,
    /// Where the game's view is and how it is turned (forward, left, up).
    viewer: Option<Cp>,
}

impl WorldSystem {
    /// A run of definition `root`, its control points to be placed by its configuration
    /// `config` (else its first but the editor's preview), its draws from `seed`.
    pub fn new(root: &Arc<Def>, config: &str, seed: u32) -> WorldSystem {
        let mut rng = Rng(seed | 1);
        let instances = instances_of(root, &mut rng);
        let config = root.configs.iter().find(|c| c.name == config).or_else(|| root.configs.iter().find(|c| c.name != "preview")).cloned();
        WorldSystem { cps: Cps::default(), time: 0.0, instances, rng, config, viewer: None }
    }

    /// What places its control points.
    pub fn drivers(&self) -> &[Driver] {
        self.config.as_ref().map_or(&[], |c| &c.drivers)
    }

    /// Control point `cp` at `pos`, turned to `axes` (forward, left, up); the first placing
    /// is where it was too.
    pub fn place(&mut self, cp: usize, pos: [f32; 3], axes: [[f32; 3]; 3]) {
        let started = self.time > 0.0;
        if let Some(c) = self.cps.get_mut(cp) {
            *c = Cp { pos, axes, ..*c };
            if !started {
                (c.last, c.last_axes) = (pos, axes);
            }
        }
    }

    /// The game's view at `pos`, turned to `axes` (forward, left, up), for the systems that
    /// go by where the player is.
    pub fn view(&mut self, pos: [f32; 3], axes: [[f32; 3]; 3]) {
        self.viewer = Some(Cp { pos, axes, ..Cp::default() });
    }

    /// The light its particles stand in: each renderer takes its share of it
    /// (`m_flDiffuseAmount`) beside what glows by itself (`m_flSelfIllumAmount`), and a colour
    /// drawn with a tint takes it; a full light, and no tint, without it being told.
    pub fn light(&mut self, light: [f32; 3]) {
        for i in &mut self.instances {
            i.light = Some(light);
        }
    }

    /// A step of `dt` in `world`.
    pub fn step(&mut self, dt: f32, world: Option<&dyn Collide>) {
        if dt <= 0.0 {
            return;
        }
        let dt = dt.min(MAX_STEP);
        for c in self.cps.placed_mut() {
            c.vel = scale(sub(c.pos, c.last), 1.0 / dt);
        }
        self.time += dt;
        advance(&mut self.instances, (&self.cps, self.time, dt), &mut self.rng, (world, self.viewer));
        for c in self.cps.placed_mut() {
            (c.last, c.last_axes) = (c.pos, c.axes);
        }
    }

    /// Its systems are over: ended, stopped or spent (each instantaneous emitter done, each
    /// emitting for a while past its while; one emitting for ever never is) with no particles
    /// left. A system never spent is never dropped: every impact's would run on every frame.
    /// One emitting as its parent's particles die is done when every system is (no particle
    /// left anywhere to die); one emitting a snapshot's when it has them all (or none bound).
    pub fn finished(&self) -> bool {
        self.instances.iter().all(|i| i.over || i.done())
    }

    /// The particles its systems have, each's.
    pub fn counts(&self) -> Vec<usize> {
        self.instances.iter().map(|i| i.particles.len()).collect()
    }

    /// What its renderers draw seen by `camera`, bottom first.
    pub fn draws(&self, camera: &Camera) -> Vec<Batch> {
        draws(&self.instances, self.time, camera)
    }

    /// The materials its renderers throw onto the world at their particles.
    pub fn projected(&self) -> Vec<ProjectedDraw> {
        let mut out = Vec::new();
        for i in &self.instances {
            for r in &i.def.get().projected {
                out.extend(i.particles.iter().filter(|p| !p.dead).map(|p| {
                    let radius = p.f[RADIUS];
                    ProjectedDraw {
                        material: Arc::clone(&r.material),
                        pos: p.pos,
                        normal: p.normal,
                        radius,
                        roll: p.f[ROLL],
                        color: p.color,
                        alpha: p.f[ALPHA],
                        depths: r.depths.unwrap_or([-radius, radius]),
                        age: r.age.and_then(|f| p.get(f)),
                    }
                }));
            }
        }
        out
    }

    /// Where its particles are.
    pub fn places(&self) -> impl Iterator<Item = [f32; 3]> + '_ {
        self.instances.iter().flat_map(|i| i.particles.iter().map(|p| p.pos))
    }

    /// The models its renderers draw at their particles.
    pub fn models(&self) -> Vec<ModelDraw> {
        let mut out = Vec::new();
        for i in &self.instances {
            for m in &i.def.get().models {
                out.extend(i.particles.iter().map(|p| {
                    let [f, l, u] = model_axes(p, m.ignore_normal);
                    let axes = if m.up { [scale(u, -1.0), l, f] } else { [f, l, u] };
                    ModelDraw { model: Arc::clone(&m.model), pos: p.pos, axes, scale: p.f[RADIUS] }
                }));
            }
        }
        out
    }
}

/// The systems a scene runs once loaded.
struct Systems {
    camera: Camera,
    instances: Vec<Instance>,
    rng: Rng,
}

/// What a panel needs to run: its system (`particleName`) and camera.
pub struct Setup<'a> {
    pub name: &'a str,
    pub camera: [f32; 3],
    pub look_at: [f32; 3],
    pub fov: f32,
}

/// A `ParticleScenePanel`'s scene: its control points as code set them, its time, and its
/// systems once loaded; the system code gave it and whether code started or stopped it (over
/// its panel's `particleName` and `startActive`), and whether it ran on at the last frame.
pub struct Scene {
    cps: Cps,
    time: f32,
    last: Option<f64>,
    /// `None` until first run; `Some(None)` when its system did not load.
    systems: Option<Option<Systems>>,
    pub name: Option<String>,
    pub active: Option<bool>,
    pub was_live: bool,
}

impl Default for Scene {
    fn default() -> Self {
        Scene { cps: Cps::default(), time: 0.0, last: None, systems: None, name: None, active: None, was_live: false }
    }
}

/// The instances of `def` (the root `root` at `path`) and its children, parents first, the
/// systems under each following it.
fn instances(root: &Arc<Def>, path: Vec<usize>, parent: Option<usize>, out: &mut Vec<Instance>) {
    let def = Arc::new(DefRef { root: Arc::clone(root), path });
    let d = def.get();
    let emitting = d.emitters.iter().map(|e| if matches!(e, Emitter::Instant { .. }) { -1.0 } else { 0.0 }).collect();
    let children = d.children.len();
    let once = vec![None; d.pre.len()];
    let path = def.path.clone();
    let me = out.len();
    let snapshot = d.snapshot.clone().or_else(|| parent.and_then(|p| out.get(p)).and_then(|p| p.snapshot.clone()));
    out.push(Instance {
        def,
        parent,
        end: me + 1,
        cps: Cps::default(),
        particles: Vec::new(),
        emitted: 0,
        started: false,
        age: 0.0,
        step: 0.0,
        end_cap: None,
        stopped: false,
        ended: false,
        emitting,
        counters: Counters::default(),
        planes: Planes::default(),
        handed: Vec::new(),
        handed_each: Vec::new(),
        kept: Vec::new(),
        enabled: Vec::new(),
        once,
        killed: Vec::new(),
        light: None,
        spent: false,
        over: false,
        snapshot,
    });
    for k in 0..children {
        let mut p = path.clone();
        p.push(k);
        instances(root, p, Some(me), out);
    }
    let end = out.len();
    if let Some(i) = out.get_mut(me) {
        i.end = end;
    }
}

impl Scene {
    /// Control point `cp` at `pos`: a new place counts as a change.
    pub fn set_control_point(&mut self, cp: usize, pos: [f32; 3]) {
        if let Some(c) = self.cps.get_mut(cp)
            && c.pos != pos
        {
            *c = Cp { pos, changed: self.time, ..*c };
        }
    }

    /// `SetParticleName(name)` and `StartParticles()`: `name` runs from its start.
    pub fn restart(&mut self, name: String) {
        self.name = Some(name);
        self.active = Some(true);
        self.systems = None;
        self.last = None;
    }

    /// `StopParticlesImmediately()`: its systems go.
    pub fn stop(&mut self) {
        self.active = Some(false);
        self.systems = None;
        self.last = None;
    }

    /// Its systems are over (ended, or stopped with no particles left), or did not load.
    pub fn finished(&self) -> bool {
        match &self.systems {
            Some(Some(s)) => s.instances.iter().all(|i| i.ended || (i.stopped && i.particles.is_empty())),
            Some(None) => true,
            None => false,
        }
    }

    /// Not shown: it waits, and goes on from where it was when shown again.
    pub fn pause(&mut self) {
        self.last = None;
    }

    /// Runs on to `now` (seconds, any clock); its systems loaded at the first run.
    pub fn step(&mut self, vpk: &Arc<Vpk>, setup: &Setup, now: f64) {
        if self.systems.is_none() {
            let mut rng = Rng(0x2545_f491);
            let loaded = load_def(vpk, setup.name).map_err(|e| log::warn!("Panorama particles {}: {e}", setup.name)).ok();
            self.systems = Some(loaded.map(|root| Systems { camera: Camera::new(setup.camera, setup.look_at, setup.fov), instances: instances_of(&root, &mut rng), rng }));
            let pre = self.systems.as_ref().and_then(Option::as_ref).map_or(0.0, |s| s.instances.iter().map(|i| i.def.get().pre_sim).fold(0.0, f32::max));
            let mut t = 0.0;
            while t < pre {
                self.advance(PRE_STEP);
                t += PRE_STEP;
            }
        }
        let dt = self.last.map_or(0.0, |last| ((now - last) as f32).clamp(0.0, MAX_STEP));
        self.last = Some(now);
        if dt > 0.0 {
            self.advance(dt);
        }
    }

    fn advance(&mut self, dt: f32) {
        self.time += dt;
        let Some(Some(Systems { instances, rng, .. })) = self.systems.as_mut() else { return };
        advance(instances, (&self.cps, self.time, dt), rng, (None, None));
    }

    /// What its renderers draw, bottom first.
    pub fn draws(&self) -> Vec<Batch> {
        let Some(Some(systems)) = self.systems.as_ref() else { return Vec::new() };
        draws(&systems.instances, self.time, &systems.camera)
    }

    /// Its camera's view over a `w` × `h` box as the shaders read it; `None` without its systems.
    pub fn view(&self, w: f32, h: f32) -> Option<Arc<[u8]>> {
        let systems = self.systems.as_ref()?.as_ref()?;
        Some(view_constants(&systems.camera, w, h))
    }
}

impl Instance {
    /// It is over by itself: ended, stopped or spent ([`WorldSystem::finished`]) with no
    /// particles left.
    fn done(&self) -> bool {
        let emitted = |(e, &n): (&Emitter, &f32)| match e {
            Emitter::Instant { from_killed, .. } if *from_killed > 0.0 => true,
            Emitter::Instant { snapshot: Some(cp), .. } => self.snapshot.as_ref().filter(|(at, _)| at == cp).is_none_or(|(_, snap)| n >= snap.count as f32),
            Emitter::Instant { .. } => n == 0.0,
            Emitter::Continuous { start, duration: Some(d), .. } | Emitter::Noise { start, duration: Some(d), .. } => self.age >= start + d,
            _ => false,
        };
        self.ended || (self.particles.is_empty() && (self.stopped || (self.started && self.def.get().emitters.iter().zip(&self.emitting).all(emitted))))
    }

    /// It emits as its parent's particles die.
    fn waits_for_deaths(&self) -> bool {
        self.def.get().emitters.iter().any(|e| matches!(e, Emitter::Instant { from_killed, .. } if *from_killed > 0.0))
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::Stop { destroy, end_cap } => {
                self.stopped = true;
                if destroy {
                    self.particles.clear();
                }
                if end_cap && self.end_cap.is_none() {
                    self.end_cap = Some(0.0);
                }
            }
            Event::End => {
                self.ended = true;
                self.particles.clear();
            }
        }
    }

    /// A step of `dt`: its control points, stops, emission and operators; what befell it, for
    /// the systems under it.
    fn step(&mut self, scene: &Cps, parent: Option<&Instance>, (time, dt): (f32, f32), rng: &mut Rng, (world, viewer): (Option<&dyn Collide>, Option<Cp>)) -> Option<Event> {
        if self.ended {
            return None;
        }
        let def_ref = Arc::clone(&self.def);
        let def = def_ref.get();
        // Which of its group under its parent it is; one its parent does not let run waits.
        let nth = match (parent, def_ref.path.last()) {
            (Some(p), Some(&k)) => p.def.get().children.iter().take(k).filter(|c| c.group == def.group).count(),
            _ => 0,
        };
        if parent.is_some_and(|p| p.enabled.iter().any(|&(group, n)| group == def.group && nth >= n)) {
            return None;
        }
        let count = self.particles.len() as f32;
        self.age += dt;
        self.step = dt;
        if let Some(e) = self.end_cap.as_mut() {
            *e += dt;
        }
        self.cps.copy(parent.map_or(scene, |p| &p.cps));
        if let Some(p) = parent {
            let parents = |cp: usize| p.cps.get(cp).map(|c| c.pos);
            self.kept.retain(|&(cp, _, then)| parents(cp) == Some(then));
            let mine = p.handed.iter().filter(|h| h.0 == def.group).map(|&(_, cp, pos)| (cp, pos));
            let own = p.handed_each.iter().filter(|h| h.0 == def.group && h.2 == nth).map(|&(_, cp, _, pos)| (cp, pos));
            for (cp, pos) in mine.chain(own) {
                let Some(then) = parents(cp) else { continue };
                match self.kept.iter_mut().find(|k| k.0 == cp) {
                    Some(k) => *k = (cp, pos, then),
                    None => self.kept.push((cp, pos, then)),
                }
            }
            for &(cp, pos, _) in &self.kept {
                if let Some(c) = self.cps.get_mut(cp) {
                    c.pos = pos;
                }
            }
        }
        let none = Particle::default();
        for place in &def.places {
            let pos = place.pos.eval(&Cx { cps: &self.cps, time, age: self.age, dt, count, init: false, world, light: self.light }, &none, rng);
            let from = place.from.and_then(|k| self.cps.get(k)).map_or([0.0; 3], |c| c.pos);
            if let Some(c) = self.cps.get_mut(place.cp) {
                c.pos = add(from, pos);
            }
        }
        for &(cp, angles) in &def.orients {
            if let Some(c) = self.cps.get_mut(cp) {
                let m = angle_matrix(angles);
                c.axes = [0, 1, 2].map(|col| [m[0][col], m[1][col], m[2][col]]);
            }
        }
        self.handed.clear();
        self.handed_each.clear();
        self.enabled.clear();
        for (k, pre) in def.pre.iter().enumerate() {
            match pre {
                Pre::ToViewer { cp, offset, eyes } => {
                    if let (Some(v), Some(c)) = (viewer, self.cps.get_mut(*cp)) {
                        c.pos = add(v.pos, *offset);
                        if *eyes {
                            c.axes = v.axes;
                        }
                    }
                }
                Pre::CpDistance { start, end, out, axis, input, output, once } => {
                    let found = self.once.get(k).copied().flatten().filter(|_| *once);
                    let value = found.unwrap_or_else(|| {
                        let d = length(sub(self.cps.get(*start).map_or([0.0; 3], |c| c.pos), self.cps.get(*end).map_or([0.0; 3], |c| c.pos)));
                        if input[0] == input[1] {
                            if d < input[1] { output[0] } else { output[1] }
                        } else {
                            lerp(output[0], output[1], ((d - input[0]) / (input[1] - input[0])).clamp(0.0, 1.0))
                        }
                    });
                    if let Some(slot) = self.once.get_mut(k) {
                        *slot = Some(value);
                    }
                    if let Some(c) = self.cps.get_mut(*out) {
                        c.pos[*axis] = value;
                    }
                }
                Pre::PerChildCp { group, cp, count, source } => {
                    let from = source.eval(&Cx { cps: &self.cps, time, age: self.age, dt, count: self.particles.len() as f32, init: false, world, light: self.light }, &none, rng).max(0.0) as usize;
                    let n = count.unwrap_or(self.particles.len());
                    self.handed_each.extend(self.particles.iter().skip(from).take(n).enumerate().map(|(i, p)| (*group, *cp, i, p.pos)));
                }
                Pre::EnableChildren { group, first, most } => {
                    let most = most.eval(&Cx { cps: &self.cps, time, age: self.age, dt, count: self.particles.len() as f32, init: false, world, light: self.light }, &none, rng);
                    let n = self.particles.len().saturating_sub(*first);
                    self.enabled.push((*group, if most >= 0.0 { n.min(most as usize) } else { n }));
                }
            }
        }
        let mut event = None;
        let cx = Cx { cps: &self.cps, time, age: self.age, dt, count, init: false, world, light: self.light };
        // `0x282200`: past `duration` of the system's age (in the end cap too), emission stops.
        for stop in &def.stops {
            let duration = stop.duration.eval(&cx, &none, rng);
            match stop.when {
                When::EndCap if self.end_cap.is_some() && self.age > duration => event = Some(Event::End),
                When::Always | When::Running if !self.stopped && self.end_cap.is_none() && self.age > duration => {
                    event = event.or(Some(Event::Stop { destroy: stop.destroy, end_cap: stop.end_cap }));
                }
                _ => {}
            }
        }
        if let Some(e) = event {
            self.apply(e);
            if e == Event::End {
                return event;
            }
        }
        self.killed.clear();
        for p in &mut self.particles {
            p.age += dt;
            p.prev = p.pos;
        }
        let cx = Cx { cps: &self.cps, time, age: self.age, dt, count, init: false, world, light: self.light };
        if !self.stopped {
            let mut emit = if self.started { 0 } else { def.initial };
            for (k, e) in def.emitters.iter().enumerate() {
                match e {
                    Emitter::Maintain { count, scale } => {
                        let target = (count * scale.eval(&cx, &none, rng)).max(0.0) as usize;
                        emit += target.saturating_sub(self.particles.len());
                    }
                    Emitter::Instant { start, per_frame, snapshot: Some(cp), .. } => {
                        // The snapshot's particles as the system reaches their creation times
                        // (`emitting`: the next of them).
                        let Some(snap) = self.snapshot.as_ref().filter(|(at, _)| at == cp).map(|(_, s)| Arc::clone(s)) else { continue };
                        if self.age < *start {
                            continue;
                        }
                        let next = self.emitting[k].max(0.0) as usize;
                        let since = self.age - start;
                        let most = per_frame.map_or(snap.count, |m| (next + m as usize).min(snap.count));
                        let mut n = next;
                        while n < most && snap.get("creation_time", n).map_or(0.0, |c| c[0]) <= since {
                            n += 1;
                        }
                        self.emitting[k] = n as f32;
                        emit += n - next;
                    }
                    Emitter::Instant { count, strength, start, per_frame, from_killed, .. } if *from_killed > 0.0 => {
                        let killed = parent.map_or(0, |p| p.killed.len());
                        if killed > 0 && self.age >= *start {
                            let n = (killed as f32 * count.eval(&cx, &none, rng).max(0.0) * from_killed) as usize;
                            let n = per_frame.map_or(n, |m| n.min(m as usize));
                            emit += (n as f32 * strength.as_ref().map_or(1.0, |s| s.eval(&cx, &none, rng))).max(0.0) as usize;
                        }
                    }
                    // `0x180103820` counts whole particles; `0x180104690` then makes of a
                    // frame's share as many as the emitter's strength is of it, whole ones too.
                    Emitter::Instant { count, strength, start, per_frame, .. } => {
                        if self.emitting[k] < 0.0 && self.age >= *start {
                            self.emitting[k] = count.eval(&cx, &none, rng).max(0.0).trunc();
                        }
                        if self.emitting[k] > 0.0 {
                            let n = per_frame.map_or(self.emitting[k], |m| self.emitting[k].min(m));
                            self.emitting[k] -= n;
                            emit += (n * strength.as_ref().map_or(1.0, |s| s.eval(&cx, &none, rng))).max(0.0) as usize;
                        }
                    }
                    // `0x108d90`: the rate between the range's ends by a noise over the
                    // system's time (its magnitude when `abs`, from the far end `inverted`),
                    // none under 0.
                    Emitter::Noise { range, scale, offset, abs, inverted, start, duration } => {
                        let from = (self.age - dt).max(*start);
                        let to = duration.map_or(self.age, |d| self.age.min(start + d));
                        if to > from {
                            let n = noise([(offset + self.age) * scale, 0.0, 0.0]);
                            let n = if *abs { n.abs() } else { n };
                            let n = if *inverted { 1.0 - n } else { n };
                            let share = if *abs { n } else { 0.5 * n + 0.5 };
                            self.emitting[k] += lerp(range[0], range[1], share).max(0.0) * (to - from);
                            let n = self.emitting[k].floor();
                            self.emitting[k] -= n;
                            emit += n as usize;
                        }
                    }
                    Emitter::Continuous { rate, start, duration } => {
                        let from = (self.age - dt).max(*start);
                        let to = duration.map_or(self.age, |d| self.age.min(start + d));
                        if to > from {
                            self.emitting[k] += rate.eval(&cx, &none, rng).max(0.0) * (to - from);
                            let n = self.emitting[k].floor();
                            self.emitting[k] -= n;
                            emit += n as usize;
                        }
                    }
                }
            }
            self.started = true;
            emit = emit.min(def.max.saturating_sub(self.particles.len()));
            // The particles made together, then each initialized, reading how many there are.
            let made = Cx { count: (self.particles.len() + emit) as f32, init: true, ..cx };
            self.counters.curve = None;
            for b in 0..emit {
                self.counters.active = self.particles.len();
                self.counters.batch = b as u32;
                let p = spawn(def, &made, (self.emitted, self.particles.len() as u32), (parent, &mut self.counters, &mut self.planes, self.snapshot.as_ref()), rng);
                self.emitted = self.emitted.wrapping_add(1);
                if !p.dead {
                    self.particles.push(p);
                }
            }
        }
        let end_cap = self.end_cap;
        let mut cx = Cx { count: self.particles.len() as f32, ..cx };
        renumber(&mut self.particles);
        for (op, when) in &def.ops {
            if when.now(end_cap.is_some()) {
                match op {
                    Op::ChildCps { group, first, count: n, source } => {
                        let from = source.eval(&cx, &none, rng).max(0.0) as usize;
                        self.handed.extend(self.particles.iter().skip(from).take((*n).min(CONTROL_POINTS.saturating_sub(*first))).enumerate().map(|(i, p)| (*group, first + i, p.pos)));
                    }
                    Op::PerChildCp { group, cp, count: n, source } => {
                        let from = source.eval(&cx, &none, rng).max(0.0) as usize;
                        let n = n.unwrap_or(self.particles.len());
                        self.handed_each.extend(self.particles.iter().skip(from).take(n).enumerate().map(|(i, p)| (*group, *cp, i, p.pos)));
                    }
                    Op::TowardNext { field, share, previous } => toward_next(&mut self.particles, *field, *share, *previous),
                    Op::ParentGone => {
                        if parent.is_some_and(|p| p.particles.is_empty()) {
                            self.particles.iter_mut().for_each(|p| p.dead = true);
                        }
                    }
                    _ => {
                        for p in &mut self.particles {
                            operate(op, p, &cx, (dt, end_cap), rng);
                        }
                    }
                }
                // An operator's kills are applied as it ends (`0x372f0`), the killed kept for the
                // step.
                if self.particles.iter().any(|p| p.dead) {
                    self.killed.extend(self.particles.iter().filter(|p| p.dead).copied());
                    remove_dead(&mut self.particles, def.ordered);
                    renumber(&mut self.particles);
                    cx.count = self.particles.len() as f32;
                }
            }
        }
        for c in &def.constraints {
            for p in &mut self.particles {
                constrain(c, p, &cx, rng);
            }
        }
        event
    }
}

/// `C_OP_PointVectorAtNextParticle`: each particle's vector attribute `field` turned `share` of
/// the way to its next particle's direction (the one's before it with `previous`); the one at
/// the end, with none there, takes its neighbour's.
fn toward_next(particles: &mut [Particle], field: i64, share: f32, previous: bool) {
    let n = particles.len();
    let mut last = None;
    for k in 0..n {
        // From the end that has a neighbour ahead, so that the last can take the one's before.
        let (here, there) = if previous { (n - 1 - k, (n - 1 - k).checked_sub(1)) } else { (k, Some(k + 1).filter(|&j| j < n)) };
        let to = match there {
            Some(j) => normalized(sub(particles[j].pos, particles[here].pos)),
            None => last.unwrap_or(particles[here].normal),
        };
        last = Some(to);
        let p = &mut particles[here];
        let v = lerp3(p.get_vec(field).unwrap_or(to), to, share);
        p.set_vec(field, v);
    }
}

/// Constraint `c` on particle `p` moved this step.
fn constrain(c: &Constraint, p: &mut Particle, cx: &Cx, rng: &mut Rng) {
    let (bounce, slide, stop, set_normal) = match c {
        Constraint::World { bounce, slide, stop, set_normal } => (bounce, slide, stop, set_normal),
        Constraint::Distance { cp, offset, min, max } => {
            let center = add(cx.cp(*cp), *offset);
            let off = sub(p.pos, center);
            let d = length(off);
            let (min, max) = (min.eval(cx, p, rng), max.eval(cx, p, rng));
            let to = d.clamp(min, max.max(min));
            if d > 0.0 && to != d {
                p.pos = add(center, scale(off, to / d));
                // It moves as far as it was let.
                if cx.dt > 0.0 {
                    p.vel = scale(sub(p.pos, p.prev), 1.0 / cx.dt);
                }
            }
            return;
        }
    };
    let Some(world) = cx.world else { return };
    if p.stuck {
        (p.pos, p.vel) = (p.prev, [0.0; 3]);
        return;
    }
    let Some((f, n)) = world.hit(p.prev, p.pos) else { return };
    let into = dot(p.vel, n);
    let along = sub(p.vel, scale(n, into));
    let (bounce, slide, stop) = (bounce.eval(cx, p, rng), slide.eval(cx, p, rng), stop.eval(cx, p, rng));
    let vel = add(scale(along, slide), scale(n, -into.min(0.0) * bounce));
    if *set_normal {
        p.normal = n;
    }
    p.pos = add(lerp3(p.prev, p.pos, f), scale(n, REST_OFF));
    if length(vel) < stop {
        (p.vel, p.stuck) = ([0.0; 3], true);
    } else {
        p.vel = vel;
    }
}

/// A model's axes at particle `p` (forward, left, up): forward along its normal (unless
/// `ignore_normal`, or it has none: then turned by its yaw), up as near the world's as that
/// allows (`C_OP_RenderModels`' `0x1802e0f30`: the normal its X), then rolled about forward by
/// its roll [INFERENCE: the roll].
fn model_axes(p: &Particle, ignore_normal: bool) -> [[f32; 3]; 3] {
    let n = normalized(p.normal);
    let forward = if ignore_normal || length(n) == 0.0 {
        let (s, c) = p.f[slot(field::YAW).unwrap_or(0)].to_radians().sin_cos();
        [c, s, 0.0]
    } else {
        n
    };
    let up = if forward[2].abs() > 0.999 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] };
    let left = normalized(cross(up, forward));
    let up = cross(forward, left);
    let (s, c) = p.f[ROLL].to_radians().sin_cos();
    [forward, add(scale(left, c), scale(up, s)), sub(scale(up, c), scale(left, s))]
}

/// Each particle's place among its system's.
fn renumber(particles: &mut [Particle]) {
    for (k, p) in particles.iter_mut().enumerate() {
        p.slot = k as u32;
    }
}

/// A particle snapshot bound to a control point.
type Bound = (usize, Arc<Snapshot>);

/// A snapshot's attribute by the particle attribute it gives (`ParticleAttributeIndex_t`).
fn snapshot_attribute(field: i64) -> Option<&'static str> {
    Some(match field {
        field::POSITION => "position",
        field::LIFETIME => "lifespan",
        field::RADIUS => "radius",
        field::COLOR => "color",
        field::ALPHA => "opacity",
        8 => "creation_time",
        field::SCRATCH_VECTOR => "scratch_vec",
        field::SCRATCH_FLOAT => "scratch_float",
        field::NORMAL => "normal",
        _ => return None,
    })
}

/// The dead particles gone (`0x4cf20`): the rest keeping their order when `ordered`, else
/// each dead one's place, from the first, taken by the last living one.
fn remove_dead(particles: &mut Vec<Particle>, ordered: bool) {
    if ordered {
        particles.retain(|p| !p.dead);
        return;
    }
    let kills: Vec<usize> = particles.iter().enumerate().filter(|(_, p)| p.dead).map(|(k, _)| k).collect();
    let mut n = particles.len();
    let (mut i, mut j) = (0, kills.len());
    while i < j {
        let k = kills[i];
        i += 1;
        while i < j && kills[j - 1] + 1 == n {
            n -= 1;
            j -= 1;
        }
        n -= 1;
        if k != n {
            particles.swap(k, n);
        }
    }
    particles.truncate(n);
}

/// A particle made by `def`'s initializers, the `number`th emitted; the parent's particles to
/// hand down, and what the initializers count.
fn spawn(def: &Def, cx: &Cx, (number, slot): (u32, u32), (parent, counters, planes, snapshot): (Option<&Instance>, &mut Counters, &mut Planes, Option<&Bound>), rng: &mut Rng) -> Particle {
    let cp0 = cx.cp(0);
    let mut p = Particle { pos: cp0, color: def.color, normal: [0.0, 0.0, 1.0], number, slot, seed: rng.next(), ..Particle::default() };
    (p.f[LIFE], p.f[RADIUS], p.f[ROLL], p.f[SPIN], p.f[ALPHA], p.f[TRAIL], p.f[ALPHA2]) = (def.life, def.radius, def.roll, def.spin, 1.0, 0.1, 1.0);
    // The shader's extra data 1 without a function setting it [INFERENCE: the systems scale
    // what it is at first].
    (p.f[SEQUENCE], p.f[EXTRA1], p.f[EXTRA2]) = (def.sequence, 1.0, 1.0);
    p.made();
    for init in &def.inits {
        match init {
            Init::Grid { counts, spacing, centred } => {
                let n = counts.each_ref().map(|c| c.eval(cx, &p, rng).round().max(1.0) as u32);
                let s = spacing.each_ref().map(|c| c.eval(cx, &p, rng));
                let k = number % (n[0] * n[1] * n[2]).max(1);
                let cell = [k % n[0], (k / n[0]) % n[1], k / (n[0] * n[1])];
                for a in 0..3 {
                    let centre = if *centred { (n[a] - 1) as f32 * s[a] / 2.0 } else { 0.0 };
                    p.pos[a] = cp0[a] + cell[a] as f32 * s[a] - centre;
                }
            }
            Init::Float { input, field, set, strength } => {
                let v = input.eval(cx, &p, rng);
                let before = p.get(*field);
                p.set(*field, v, *set);
                if let (Some(s), Some(before), Some(after)) = (strength, before, p.get(*field)) {
                    let s = s.eval(cx, &p, rng);
                    p.set(*field, lerp(before, after, s), Set::Value);
                }
            }
            Init::Vec { input, field, normalize, set } => {
                let v = input.eval(cx, &p, rng);
                // (What it scales or adds to is what the initializers before it made.)
                let v = match (set, p.get_vec(*field)) {
                    (Set::ScaleInitial | Set::ScaleCurrent, Some(c)) => [c[0] * v[0], c[1] * v[1], c[2] * v[2]],
                    (Set::AddInitial | Set::AddCurrent, Some(c)) => add(c, v),
                    _ => v,
                };
                p.set_vec(*field, if *normalize { normalized(v) } else { v });
            }
            Init::NormalOffset { cp, min, max, normalize } => {
                let off = [0, 1, 2].map(|k| lerp(min[k], max[k], rng.unit()));
                let moved = add(p.normal, cp.map_or(off, |cp| cx.point(cp).to_world(off)));
                p.normal = if *normalize && length(moved) > 0.0 { normalized(moved) } else { moved };
            }
            Init::Color { min, max, tint } => {
                let t = rng.unit();
                p.color = lerp3(*min, *max, t);
                if let (Some(tint), Some(light)) = (tint, cx.light) {
                    p.color = tint.apply(p.color, light);
                }
            }
            Init::Distance { field, remap, cp, set } => {
                let d = length(sub(p.pos, cx.cp(*cp)));
                if let Some(v) = remap.apply(d, cx, &p, rng) {
                    p.set(*field, v, *set);
                }
            }
            Init::Velocity { cp, min, max, speed } => {
                let (lo, hi) = (min.eval(cx, &p, rng), max.eval(cx, &p, rng));
                let local = [0, 1, 2].map(|k| lerp(lo[k], hi[k], rng.unit()));
                // (Added to what the initializers before it gave.)
                p.vel = add(p.vel, cx.point(*cp).to_world(local));
                let (s0, s1) = (speed[0].eval(cx, &p, rng), speed[1].eval(cx, &p, rng));
                if s0 != 0.0 || s1 != 0.0 {
                    let s = lerp(s0, s1, rng.unit());
                    p.vel = add(p.vel, scale(normalized([rng.unit() - 0.5, rng.unit() - 0.5, rng.unit() - 0.5]), s));
                }
            }
            Init::Sphere { cp, radius, speed, local_speed, bias, bias_abs, local } => {
                let c = cx.point(*cp);
                let r = lerp(radius[0].eval(cx, &p, rng), radius[1].eval(cx, &p, rng), rng.unit());
                let mut dir = normalized([rng.unit() - 0.5, rng.unit() - 0.5, rng.unit() - 0.5]);
                for k in 0..3 {
                    if bias_abs[k] != 0.0 {
                        dir[k] = dir[k].abs();
                    }
                }
                let b = bias.eval(cx, &p, rng);
                let dir = normalized([dir[0] * b[0], dir[1] * b[1], dir[2] * b[2]]);
                let dir = if *local { c.to_world(dir) } else { dir };
                p.pos = add(c.pos, scale(dir, r));
                let (s0, s1) = (speed[0].eval(cx, &p, rng), speed[1].eval(cx, &p, rng));
                let mut v = if s0 != 0.0 || s1 != 0.0 { scale(dir, lerp(s0, s1, rng.unit())) } else { [0.0; 3] };
                let (l0, l1) = (local_speed[0].eval(cx, &p, rng), local_speed[1].eval(cx, &p, rng));
                if l0 != [0.0; 3] || l1 != [0.0; 3] {
                    v = add(v, c.to_world([0, 1, 2].map(|k| lerp(l0[k], l1[k], rng.unit()))));
                }
                p.vel = v;
            }
            Init::Box { cp, min, max, local } => {
                let c = cx.point(*cp);
                let (lo, hi) = (min.eval(cx, &p, rng), max.eval(cx, &p, rng));
                let off = [0, 1, 2].map(|k| lerp(lo[k], hi[k], rng.unit()));
                p.pos = add(c.pos, if *local { c.to_world(off) } else { off });
            }
            Init::Scale { scale: k, scale_cp, cp, radius, position, velocity } => {
                let k = k * scale_cp.map_or(1.0, |s| cx.cp(s)[0]);
                if *radius {
                    p.f[RADIUS] *= k;
                }
                if *position {
                    let c = cx.cp(*cp);
                    p.pos = add(c, scale(sub(p.pos, c), k));
                }
                if *velocity {
                    p.vel = scale(p.vel, k);
                }
            }
            Init::InheritVelocity { cp, scale: k } => p.vel = add(p.vel, scale(cx.point(*cp).vel, *k)),
            Init::Collection { input, field, slot } => {
                let kept = counters.collection.get_mut((*slot).min(COLLECTION_SLOTS - 1));
                let v = match kept {
                    Some(Some(v)) => *v,
                    Some(kept) => *kept.insert(input.eval(cx, &p, rng)),
                    None => input.eval(cx, &p, rng),
                };
                p.set(*field, v, Set::Value);
            }
            Init::VelocityNoise { cp, min, max, scale: s, scale_loc, offset, abs, inv } => {
                let (s, sl) = (s.eval(cx, &p, rng), scale_loc.eval(cx, &p, rng));
                let q = add(scale(p.pos, sl), [(cx.time + offset.eval(cx, &p, rng)) * s; 3]);
                let n = [noise(q), noise(add(q, [31.4, 0.0, 0.0])), noise(add(q, [0.0, 57.2, 0.0]))];
                let t = [0, 1, 2].map(|k| match (abs[k] != 0.0, inv[k] != 0.0) {
                    (true, true) => 1.0 - n[k].abs(),
                    (true, false) => n[k].abs(),
                    (false, _) => n[k] * 0.5 + 0.5,
                });
                let (lo, hi) = (min.eval(cx, &p, rng), max.eval(cx, &p, rng));
                let v = [0, 1, 2].map(|k| lerp(lo[k], hi[k], t[k]));
                p.vel = add(p.vel, cp.map_or(v, |cp| cx.point(cp).to_world(v)));
            }
            Init::AgeNoise { range, scale: s, scale_loc } => {
                let n = noise(add(scale(p.pos, *scale_loc), [cx.time * s; 3])) * 0.5 + 0.5;
                p.age = lerp(range[0], range[1], n) * p.f[LIFE];
            }
            Init::Noise { field, range, scale: s, scale_loc, world_time } => {
                let n = noise(add(scale(p.pos, *scale_loc), [cx.time * s * world_time.max(1.0); 3])) * 0.5 + 0.5;
                p.set(*field, lerp(range[0], range[1], n), Set::Value);
            }
            Init::Warp3 { cp, min, max } => {
                let c = cx.point(*cp);
                let w = lerp3(min.eval(cx, &p, rng), max.eval(cx, &p, rng), rng.unit());
                let rel = onto(&c.axes, sub(p.pos, c.pos));
                p.pos = add(c.pos, c.to_world([rel[0] * w[0], rel[1] * w[1], rel[2] * w[2]]));
            }
            Init::Direction { cp, field, scale: k, normalize } => {
                let d = sub(p.pos, cx.cp(*cp));
                p.set_vec(*field, scale(if *normalize { normalized(d) } else { d }, *k));
            }
            Init::ScalarToVector { input, output, range, out, cp, local } => {
                let x = p.get(*input).unwrap_or(0.0);
                let t = if range[1] != range[0] { ((x - range[0]) / (range[1] - range[0])).clamp(0.0, 1.0) } else { 0.0 };
                let v = lerp3(out[0], out[1], t);
                let c = cx.point(*cp);
                p.set_vec(*output, if *output == field::POSITION && *local { add(c.pos, c.to_world(v)) } else { v });
            }
            Init::FromNormal { speed } => {
                let s = lerp(speed[0], speed[1], rng.unit());
                p.vel = scale(p.normal, s);
            }
            Init::Ground { reach, offset, kill, along_normal, set_normal } => {
                let (reach, offset) = (reach.eval(cx, &p, rng), offset.eval(cx, &p, rng));
                let way = if *along_normal { normalized(p.normal) } else { [0.0, 0.0, -1.0] };
                let end = add(p.pos, scale(way, reach));
                match cx.world.and_then(|w| w.hit(p.pos, end)) {
                    Some((f, n)) => {
                        // [INFERENCE: along a normal, the offset out of the face hit]
                        p.pos = if *along_normal { add(lerp3(p.pos, end, f), scale(n, offset)) } else { add(lerp3(p.pos, end, f), [0.0, 0.0, offset]) };
                        if *set_normal {
                            p.normal = n;
                        }
                    }
                    None => p.dead |= *kill,
                }
            }
            Init::FromKilled { field } => {
                if let Some(from) = parent.map(|q| &q.killed).filter(|k| !k.is_empty()) {
                    let q = &from[counters.batch as usize % from.len()];
                    if let Some(v) = q.get_vec(*field) {
                        p.set_vec(*field, v);
                    } else if let Some(v) = q.get(*field) {
                        p.set(*field, v, Set::Value);
                    }
                }
            }
            Init::FromSnapshot { cp, read, write, local } => {
                let Some((_, snap)) = snapshot.filter(|(at, _)| at == cp) else { continue };
                let Some(name) = snapshot_attribute(*read) else { continue };
                let Some(v) = snap.get(name, number as usize % snap.count.max(1)) else { continue };
                if *write == field::POSITION {
                    p.pos = match local {
                        Some(k) => add(cx.cp(*k), cx.point(*k).to_world(v)),
                        None => v,
                    };
                } else if p.get_vec(*write).is_some() {
                    p.set_vec(*write, v);
                } else {
                    p.set(*write, v[0], Set::Value);
                }
            }
            Init::Radial { cp, speed, scale: k } => {
                let c = cx.point(*cp);
                let s = lerp(speed[0].eval(cx, &p, rng), speed[1].eval(cx, &p, rng), rng.unit());
                let out = onto(&c.axes, scale(normalized(sub(p.pos, c.pos)), s));
                p.vel = add(p.vel, c.to_world([out[0] * k[0], out[1] * k[1], out[2] * k[2]]));
            }
            Init::Sheltered => p.dead |= cx.world.is_some_and(|w| !w.open_sky(p.pos)),
            Init::LifeToHit { offset, reach, scale: k, planes: most } => {
                let speed = length(p.vel);
                if let Some(world) = cx.world.filter(|_| speed > 0.0) {
                    let dir = scale(p.vel, 1.0 / speed);
                    let back = add(p.pos, scale(dir, *offset));
                    let from = world.trace(p.pos, back).map_or(back, |f| lerp3(p.pos, back, f * 0.99));
                    if let Some(f) = world.trace(from, add(from, scale(dir, *reach))) {
                        let hit = add(from, scale(dir, f * reach));
                        p.f[LIFE] = (dot(sub(hit, p.pos), dir) * k / speed).max(0.0);
                        planes.keep(hit, *most);
                    }
                }
            }
            Init::FromPlanes { min, max } => match parent.map(|q| &q.planes.points).filter(|h| !h.is_empty()) {
                Some(hits) => {
                    let at = hits[((rng.unit() * hits.len() as f32) as usize).min(hits.len() - 1)];
                    p.pos = add(at, [0, 1, 2].map(|k| lerp(min[k], max[k], rng.unit())));
                }
                None => p.dead = true,
            },
            Init::Path { path, count, looped, spread } => {
                let t = counters.path.next(count.eval(cx, &p, rng), *looped);
                let d = spread.eval(cx, &p, rng);
                let points = *counters.curve.get_or_insert_with(|| path.points(cx, rng));
                p.pos = add(PathParams::at(points, t), [0, 1, 2].map(|_| lerp(-d, d, rng.unit())));
            }
            Init::AlongPath { path, t, spread } => {
                let t = t.eval(cx, &p, rng);
                let d = spread.eval(cx, &p, rng);
                p.pos = add(PathParams::at(path.points(cx, rng), t), [0, 1, 2].map(|_| lerp(-d, d, rng.unit())));
            }
            Init::Offset { cp, min, max, local, by_radius } => {
                let (lo, hi) = (min.eval(cx, &p, rng), max.eval(cx, &p, rng));
                let k = if *by_radius { p.f[RADIUS] } else { 1.0 };
                let off = [0, 1, 2].map(|a| lerp(lo[a], hi[a], rng.unit()) * k);
                p.pos = add(p.pos, if *local { cx.point(*cp).to_world(off) } else { off });
            }
            Init::MoveBetween { cp, speed, spread, ahead, past, trail } => {
                let around = scale(normalized([rng.unit() - 0.5, rng.unit() - 0.5, rng.unit() - 0.5]), spread.eval(cx, &p, rng) * rng.unit().cbrt());
                let way = sub(add(cx.cp(*cp), around), p.pos);
                let dir = normalized(way);
                let (ahead, past) = (ahead.eval(cx, &p, rng), past.eval(cx, &p, rng));
                p.pos = add(p.pos, scale(dir, ahead));
                let far = length(way) + past - ahead + if *trail { p.f[TRAIL] } else { 0.0 };
                let s = lerp(speed[0].eval(cx, &p, rng), speed[1].eval(cx, &p, rng), rng.unit()).max(1e-3);
                p.vel = scale(dir, s);
                p.f[LIFE] = (far / s).max(0.0);
            }
            Init::Ring { cp, per_orbit, radius, thickness, speed, angles, even, xy_only } => {
                let per = per_orbit.eval(cx, &p, rng);
                let per = if *even && per == -1.0 { counters.active as f32 } else { per };
                let step = 2.0 * PI / per.max(1.0);
                counters.ring = counters.ring.wrapping_add(1);
                let r = radius.eval(cx, &p, rng);
                let t = thickness.eval(cx, &p, rng);
                let (lo, hi) = (speed[0].eval(cx, &p, rng), speed[1].eval(cx, &p, rng));
                // A point drawn within the unit sphere: a height, a turn, a cube root's reach.
                let draw = |rng: &mut Rng| rng.unit() * 0.9999 + 0.0001;
                let z = 2.0 * draw(rng) - 1.0;
                let (sin_a, cos_a) = (2.0 * PI * draw(rng)).sin_cos();
                let reach = draw(rng).cbrt();
                let flat = (1.0 - z * z).max(0.0).sqrt() * reach;
                let within = [flat * cos_a * t, flat * sin_a * t, z * reach * t];
                let turn = if *even { step } else { 2.0 * PI * draw(rng) };
                let (sin, cos) = (counters.ring as f32 * turn).sin_cos();
                let m = angle_matrix(angles.each_ref().map(|a| a.eval(cx, &p, rng)));
                let local = [r * cos, r * sin, 0.0];
                let out = add([dot(local, m[0]), dot(local, m[1]), dot(local, m[2])], within);
                p.pos = add(cx.cp(*cp), out);
                let s = lo + rng.unit() * (hi - lo);
                let dir = normalized(out);
                p.vel = [dir[0] * s, dir[1] * s, if *xy_only { 0.0 } else { dir[2] * s }];
            }
            Init::Warp { cp, min, max, input } => {
                let t = input.eval(cx, &p, rng);
                let c = cx.cp(*cp);
                for k in 0..3 {
                    p.pos[k] = c[k] + (p.pos[k] - c[k]) * lerp(min[k], max[k], t);
                }
            }
            Init::Inherit { field, scale: k, increment, random } => {
                if let Some(from) = parent.map(|q| &q.particles).filter(|q| !q.is_empty()) {
                    let i = if *random { (rng.unit() * from.len() as f32) as usize } else { counters.inherited as usize * increment };
                    counters.inherited = counters.inherited.wrapping_add(1);
                    let q = &from[i % from.len()];
                    if let Some(v) = q.get_vec(*field) {
                        p.set_vec(*field, scale(v, *k));
                    } else if let Some(v) = q.get(*field) {
                        p.set(*field, v * k, Set::Value);
                    }
                }
            }
            Init::AlignNormal { cp, axis, negative } => {
                let a = cx.point(*cp).axes[*axis];
                p.normal = if *negative { scale(a, -1.0) } else { a };
            }
            Init::Sequence { range } => {
                let k = lerp(range[0], range[1] + 1.0, rng.unit()).floor().min(range[1]);
                p.set(field::SEQUENCE, k, Set::Value);
            }
        }
        p.made();
    }
    p.prev = p.pos;
    p
}

/// A distance's remap: from the input range to the output's, clamped and bent by `bias` (½:
/// straight); outside the input range, nothing when only it counts (`active`).
#[derive(Debug, Clone)]
struct Remap {
    input: [Float; 2],
    output: [Float; 2],
    bias: f32,
    active: bool,
}

impl Remap {
    fn parse(o: &Value, bias: f32) -> Result<Remap, String> {
        Ok(Remap {
            input: [Float::parse(o, "m_flInputMin", 0.0)?, Float::parse(o, "m_flInputMax", 128.0)?],
            output: [Float::parse(o, "m_flOutputMin", 0.0)?, Float::parse(o, "m_flOutputMax", 1.0)?],
            bias,
            active: flag(o, "m_bActiveRange", false),
        })
    }

    fn apply(&self, d: f32, cx: &Cx, p: &Particle, rng: &mut Rng) -> Option<f32> {
        let (i0, i1) = (self.input[0].eval(cx, p, rng), self.input[1].eval(cx, p, rng));
        if self.active && (d < i0.min(i1) || d > i0.max(i1)) {
            return None;
        }
        let mut t = if i1 != i0 { ((d - i0) / (i1 - i0)).clamp(0.0, 1.0) } else { 0.0 };
        if (self.bias - 0.5).abs() > 1e-4 {
            t = bias(t, self.bias);
        }
        Some(lerp(self.output[0].eval(cx, p, rng), self.output[1].eval(cx, p, rng), t))
    }
}

/// Operator `op` on particle `p` over a step `dt`, the end cap that old if it plays.
fn operate(op: &Op, p: &mut Particle, cx: &Cx, (dt, end_cap): (f32, Option<f32>), rng: &mut Rng) {
    let age = p.age_norm();
    match op {
        Op::Ramp { field, rate } => {
            if let Some(v) = p.get(*field) {
                p.set(*field, v + lerp(rate[0], rate[1], hashed(p.seed, 1)) * dt, Set::Value);
            }
        }
        Op::Oscillate { rate, frequency, times, mult, add: phase, proportional, proportional_op } => {
            let t = if *proportional_op { age } else { p.age };
            if t < times[0] || t >= times[1] {
                return;
            }
            for k in 0..3 {
                let r = lerp(rate[0][k], rate[1][k], hashed(p.seed, 2 + k as u32));
                let f = lerp(frequency[0][k], frequency[1][k], hashed(p.seed, 5 + k as u32));
                let x = if *proportional { phase + mult * f * age } else { f * (phase + mult * cx.time) };
                p.pos[k] += dt * r * (PI * x).sin();
            }
        }
        Op::Distance { field, remap, cp, set, scale: s } => {
            let s = s.eval(cx, p, rng);
            let rel = sub(p.pos, cx.cp(*cp));
            let d = (0..3).map(|k| (rel[k] * s[k]).powi(2)).sum::<f32>().sqrt();
            if let Some(v) = remap.apply(d, cx, p, rng) {
                p.set(*field, v, *set);
            }
        }
        Op::PlaneCull { cp, dir, offset } => p.dead |= dot(sub(p.pos, cx.cp(*cp)), *dir) - offset < 0.0,
        Op::CpsDistance { field, remap, cps, set } => {
            if let Some(v) = remap.apply(length(sub(cx.cp(cps[0]), cx.cp(cps[1]))), cx, p, rng) {
                p.set(*field, v, *set);
            }
        }
        Op::SetFloat { input, field, set } => {
            let v = input.eval(cx, p, rng);
            p.set(*field, v, *set);
        }
        Op::SetVec { input, field, normalize, set } => {
            let v = input.eval(cx, p, rng);
            let v = match (set, p.get_vec(*field)) {
                (Set::ScaleInitial | Set::ScaleCurrent, Some(c)) => [c[0] * v[0], c[1] * v[1], c[2] * v[2]],
                (Set::AddInitial | Set::AddCurrent, Some(c)) => add(c, v),
                _ => v,
            };
            p.set_vec(*field, if *normalize { normalized(v) } else { v });
        }
        Op::Decay => p.dead |= p.age >= p.f[LIFE],
        Op::FadeAndKill { fade_in, fade_out, alpha } => {
            if age >= 1.0 {
                p.dead = true;
                return;
            }
            let k = if age < fade_in[1] {
                let t = if fade_in[1] > fade_in[0] { (age - fade_in[0]) / (fade_in[1] - fade_in[0]) } else { 1.0 };
                lerp(alpha[0], 1.0, spline(t))
            } else if age > fade_out[0] {
                let t = if fade_out[1] > fade_out[0] { (age - fade_out[0]) / (fade_out[1] - fade_out[0]) } else { 1.0 };
                lerp(1.0, alpha[1], spline(t))
            } else {
                1.0
            };
            p.f[ALPHA] = p.f0[ALPHA] * k;
        }
        Op::Movement { drag, gravity } => {
            // One resting where the world stopped it stays [INFERENCE].
            if p.stuck {
                p.vel = [0.0; 3];
                return;
            }
            let keep = (1.0 - drag.clamp(0.0, 1.0)).powf(dt * 30.0);
            p.vel = add(scale(p.vel, keep), scale(*gravity, dt));
            p.pos = add(p.pos, scale(p.vel, dt));
        }
        Op::Radius { times, scales, bias: b, ease } => {
            // While its age's share is within the times and a step past them (all of a window
            // shorter than a step one step long), as `0x1d7120` runs it.
            let life = p.f[LIFE];
            if times[0] >= times[1] || life <= 0.0 {
                return;
            }
            let share = p.age / life;
            let step = dt / life;
            let end = if life * (times[1] - times[0]) <= dt { times[0] + step } else { times[1] };
            if share >= times[0] && share <= end + step {
                let t = (share - times[0]) / (times[1] - times[0]);
                let t = if *ease {
                    t * t * (3.0 - 2.0 * t)
                } else if *b == 0.5 {
                    t
                } else {
                    bias(t, *b)
                };
                let v = lerp(scales[0], scales[1], t).clamp(scales[0].min(scales[1]), scales[0].max(scales[1]));
                p.f[RADIUS] = p.f0[RADIUS] * v;
            }
        }
        Op::FadeOutSimple { time } => {
            let start = 1.0 - time;
            if *time > 0.0 && p.f[LIFE] > 0.0 && p.age / p.f[LIFE] > start {
                let k = spline(((p.age / p.f[LIFE] - start) / time).clamp(0.0, 1.0));
                p.f[ALPHA] = ((1.0 - k) * p.f0[ALPHA]).min(p.f[ALPHA]);
            }
        }
        Op::Spin => p.f[ROLL] += p.f[SPIN] * dt,
        Op::ColorFade { fade, times, ease } => {
            let span = times[1] - times[0];
            let t = if span != 0.0 {
                ((age - times[0]) / span).clamp(0.0, 1.0)
            } else if age >= times[0] {
                1.0
            } else {
                0.0
            };
            p.color = lerp3(p.color0, *fade, if *ease { spline(t) } else { t });
        }
        Op::LerpEndCap { field, output, time } => {
            if let (Some(e), Some(v)) = (end_cap, p.get(*field)) {
                // What is left of the way, over what is left of the time.
                let left = (time - (e - dt)).max(dt);
                p.set(*field, lerp(v, *output, (dt / left).clamp(0.0, 1.0)), Set::Value);
            }
        }
        Op::EndCapDecay { time } => p.dead |= end_cap.is_some_and(|e| e >= *time),
        Op::Clamp { field, range } => {
            if let Some(v) = p.get(*field) {
                let (a, b) = (range[0].eval(cx, p, rng), range[1].eval(cx, p, rng));
                p.set(*field, v.clamp(a.min(b), a.max(b)), Set::Value);
            }
        }
        Op::FadeIn { times, proportional } => {
            // `0x1c4300`: the initial alpha times the eased share of the fade gone by.
            let t = lerp(times[0], times[1], hashed(p.seed, 8));
            let (x, step) = if *proportional { (age, dt / p.f[LIFE].max(1e-6)) } else { (p.age, dt) };
            if t > 0.0 && x < t {
                p.f[ALPHA] = p.f0[ALPHA] * spline(x / t);
            } else if x - step < t {
                // The step that ends the fade ends it whole (the original leaves the alpha of
                // its last step within the fade: all but whole at its frame rates, short of it
                // after a long frame).
                p.f[ALPHA] = p.f0[ALPHA];
            }
        }
        Op::FadeOut { times, proportional, ease, bias: b } => {
            let t = lerp(times[0], times[1], hashed(p.seed, 9));
            let (x, end) = if *proportional { (age, 1.0) } else { (p.age, p.f[LIFE]) };
            if t > 0.0 && x > end - t {
                let k = ((x - (end - t)) / t).clamp(0.0, 1.0);
                p.f[ALPHA] = p.f0[ALPHA] * (1.0 - if *ease { spline(k) } else { bias(k, *b) });
            }
        }
        Op::Revolve { axis, rate, cp } => {
            let degrees = rate.eval(cx, p, rng) * dt;
            let c = cx.cp(*cp);
            p.pos = add(c, turned(sub(p.pos, c), *axis, degrees));
            p.vel = turned(p.vel, *axis, degrees);
        }
        Op::OscillateScalar { field, rate, frequency, times, mult, add: phase, proportional, proportional_op } => {
            let t = if *proportional_op { age } else { p.age };
            if t < times[0] || t >= times[1] {
                return;
            }
            let Some(k) = slot(*field) else { return };
            let r = lerp(rate[0], rate[1], hashed(p.seed, 21));
            let f = lerp(frequency[0], frequency[1], hashed(p.seed, 22));
            let x = if *proportional { phase + mult * f * age } else { f * (phase + mult * cx.time) };
            p.f[k] += dt * r * (PI * x).sin();
        }
        Op::DistanceCull { cp, distance, inside } => {
            let far = length(sub(p.pos, cx.cp(*cp))) > distance.eval(cx, p, rng);
            p.dead |= far != *inside;
        }
        Op::Twist { cp, axis, amount } => {
            let off = sub(p.pos, cx.cp(*cp));
            let across = normalized(sub(off, scale(*axis, dot(off, *axis))));
            p.vel = add(p.vel, scale(cross(*axis, across), amount * dt));
        }
        Op::Cull { share, times, exp } => {
            let t = if times[1] > times[0] { ((age - times[0]) / (times[1] - times[0])).clamp(0.0, 1.0) } else { f32::from(age >= times[0]) };
            p.dead |= t > 0.0 && hashed(p.seed, 12) < share * t.powf(*exp);
        }
        Op::Curl { freq, scale: s } => {
            let (f, s) = (freq.eval(cx, p, rng), s.eval(cx, p, rng));
            let c = curl([p.pos[0] * f[0], p.pos[1] * f[1], p.pos[2] * f[2]]);
            p.vel = add(p.vel, scale([c[0] * s[0], c[1] * s[1], c[2] * s[2]], dt));
        }
        Op::Turbulence { coords, amounts, strength } => {
            let dt = dt * strength.eval(cx, p, rng);
            for (k, a) in coords.iter().zip(amounts) {
                if *k != 0.0 {
                    let q = scale(p.pos, *k);
                    let n = [noise(q), noise(add(q, [17.0, 0.0, 0.0])), noise(add(q, [0.0, 23.0, 0.0]))];
                    p.vel = add(p.vel, scale([n[0] * a[0], n[1] * a[1], n[2] * a[2]], dt));
                }
            }
        }
        Op::Lerp { field, output, times } => {
            if let Some(k) = slot(*field) {
                let t = if times[1] > times[0] { ((age - times[0]) / (times[1] - times[0])).clamp(0.0, 1.0) } else { f32::from(age >= times[0]) };
                let to = output.eval(cx, p, rng);
                p.f[k] = lerp(p.f0[k], to, t);
            }
        }
        Op::LocalAccel { cp, accel } => {
            let a = accel.eval(cx, p, rng);
            p.vel = add(p.vel, scale(cx.point(*cp).to_world(a), dt));
        }
        Op::MaxSpeed { max, min } => {
            let speed = length(p.vel);
            let low = min.eval(cx, p, rng);
            if *max > 0.0 && speed > *max {
                p.vel = scale(p.vel, max / speed);
            } else if speed > 0.0 && speed < low {
                p.vel = scale(p.vel, low / speed);
            }
        }
        Op::Force { scale: k, force } => {
            let (k, f) = (k.eval(cx, p, rng), force.eval(cx, p, rng));
            p.vel = add(p.vel, scale(f, k * dt));
        }
        Op::RandomForce { min, max } => {
            let f = [0, 1, 2].map(|k| lerp(min[k], max[k], rng.unit()));
            p.vel = add(p.vel, scale(f, dt));
        }
        Op::Attract { cp, amount, falloff, scale: s } => {
            let off = sub(p.pos, cx.cp(*cp));
            let d = length(off);
            if d > f32::EPSILON {
                let k = amount.eval(cx, p, rng) * d.powf((falloff * -4.0) as i32 as f32 / 4.0) / d * dt;
                p.vel = sub(p.vel, [off[0] * k * s[0], off[1] * k * s[1], off[2] * k * s[2]]);
            }
        }
        Op::Noise { field, range, scale: k, anim, additive } => {
            let half = (range[1] - range[0]) * 0.5;
            let v = noise(add(scale(p.pos, *k), [cx.time * anim; 3])) * half + range[0] + half;
            if !additive {
                p.set(*field, v, Set::Value);
            } else if let Some(now) = p.get(*field) {
                p.set(*field, now + v * dt, Set::Value);
            }
        }
        Op::VectorNoise { field, min, max, scale: k, anim, additive, strength } => {
            // Each axis its own noise: the second's and third's 100000.5 and 110000.25 further.
            let at = add(scale(p.pos, *k), [cx.time * anim; 3]);
            let n = [noise(at), noise(add(at, [100_000.5; 3])), noise(add(at, [210_000.75; 3]))];
            let v = [0, 1, 2].map(|a| {
                let half = (max[a] - min[a]) * 0.5;
                n[a] * half + min[a] + half
            });
            if !additive {
                p.set_vec(*field, v);
            } else if let Some(now) = p.get_vec(*field) {
                let more = scale(v, dt * strength.eval(cx, p, rng));
                p.set_vec(*field, add(now, more));
                if *field == field::POSITION {
                    p.prev = add(p.prev, more);
                }
            }
        }
        Op::Expression { field, a, b, by, set } => {
            let (a, b) = (a.eval(cx, p, rng), b.eval(cx, p, rng));
            let v = match by {
                Expression::Add => a + b,
                Expression::Subtract => a - b,
                Expression::Multiply => a * b,
                Expression::Divide => if b != 0.0 { a / b } else { 0.0 },
                Expression::First => a,
                Expression::Min => a.min(b),
                Expression::Max => a.max(b),
                Expression::Mod => if b != 0.0 { a % b } else { 0.0 },
            };
            p.set(*field, v, *set);
        }
        // The system's own ([`Instance::step`]).
        Op::ParentGone | Op::ChildCps { .. } | Op::PerChildCp { .. } | Op::TowardNext { .. } => {}
        Op::DotProduct { facing, to, field, input, output, active, set } => {
            let from = match facing {
                Facing::Cp(cp) => cx.point(*cp).axes[0],
                Facing::Velocity => normalized(p.vel),
                Facing::Normal => p.normal,
            };
            let d = dot(from, cx.point(*to).axes[0]);
            if !*active || (input[0]..=input[1]).contains(&d) {
                p.set(*field, lerp(output[0], output[1], share(d, input[0], input[1])), *set);
            }
        }
        Op::CpToVector { cp, field } => p.set_vec(*field, cx.cp(*cp)),
        Op::VelocityDecay { min } => p.dead |= dot(p.vel, p.vel) * dt <= min * min,
        Op::AlphaDecay { min } => p.dead |= p.f[ALPHA] * p.f[ALPHA2] <= min + f32::EPSILON,
        Op::CalculateVector { start, cps, fields, scales, out, field } => {
            let of = |f: i64| p.get_vec(f).unwrap_or([0.0; 3]);
            let parts = [cx.cp(cps[0]), cx.cp(cps[1]), of(fields[0]), of(fields[1])];
            let sum = parts.iter().zip(scales).fold(*start, |sum, (v, k)| add(sum, scale(*v, *k)));
            let v = [sum[0] * out[0], sum[1] * out[1], sum[2] * out[2]];
            p.set_vec(*field, if *field == field::NORMAL { normalized(v) } else { v });
        }
        Op::OrientTo2d { input, offset, strength, field } => {
            let v = input.eval(cx, p, rng);
            if let Some(now) = p.get(*field)
                && (v[0] != 0.0 || v[1] != 0.0)
            {
                p.set(*field, lerp(now, v[1].atan2(v[0]).to_degrees() + 180.0 + offset, *strength), Set::Value);
            }
        }
        Op::TimeForce { forces, times } => p.vel = add(p.vel, scale(lerp3(forces[0], forces[1], share(p.age, times[0], times[1])), dt)),
        Op::DampenToCp { cp, range, scale: power } => {
            let far = length(sub(p.pos, cx.cp(*cp)));
            if far < *range {
                let k = (far / range).powf(*power);
                p.pos = lerp3(p.prev, p.pos, k);
                p.vel = scale(p.vel, k);
            }
        }
        Op::TracerFade { fade_in, fade_out, alpha } => {
            let life = p.f[LIFE];
            if p.age >= life {
                // Its last step goes only as far as its life did: it is seen at its end once.
                let before = p.age - dt;
                if before >= life {
                    p.dead = true;
                    return;
                }
                let k = (life - before) / dt;
                p.pos = lerp3(p.prev, p.pos, k);
                p.f[TRAIL] *= k;
            } else if (fade_in[0]..fade_in[1]).contains(&age) {
                p.f[ALPHA] = p.f0[ALPHA] * lerp(alpha[0], 1.0, spline(share(age, fade_in[0], fade_in[1])));
            } else if (fade_out[0]..fade_out[1]).contains(&age) {
                p.f[ALPHA] = p.f0[ALPHA] * lerp(1.0, alpha[1], spline(share(age, fade_out[0], fade_out[1])));
            }
        }
        Op::Lock { cp, start, end, rot, jump } => {
            // Made this step where the control point is now: nothing to follow yet.
            let c = cx.point(*cp);
            let moved = sub(c.pos, c.last);
            if p.age <= 0.0 || length(moved) > *jump {
                return;
            }
            let (s, e) = (lerp(start[0], start[1], hashed(p.seed, 10)), lerp(end[0], end[1], hashed(p.seed, 11)));
            let k = if age < s || start[0] >= 1.0 {
                1.0
            } else if e > s {
                1.0 - ((age - s) / (e - s)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if k > 0.0 {
                let to = if *rot { add(c.pos, along(&c.axes, onto(&c.last_axes, sub(p.pos, c.last)))) } else { add(p.pos, moved) };
                p.pos = lerp3(p.pos, to, k);
            }
        }
        Op::RampSimple { field, rate, times } => {
            if age >= times[0]
                && age <= times[1]
                && let Some(v) = p.get(*field)
            {
                p.set(*field, v + rate * dt, Set::Value);
            }
        }
        Op::Turn { rate, fade_out } => {
            let faded = if fade_out[1] > 0.0 { share(cx.age, fade_out[0], fade_out[1]) } else { 0.0 };
            p.f[ROLL] += rate * (1.0 - faded) * dt;
        }
        Op::TurnYaw { rate } => {
            if let Some(k) = slot(field::YAW) {
                p.f[k] += rate * dt;
            }
        }
        Op::RotateVector { field, axes, rates, normalize, scale: k } => {
            let Some(v) = p.get_vec(*field) else { return };
            let axis = normalized([0, 1, 2].map(|c| lerp(axes[0][c], axes[1][c], hashed(p.seed, 101 + c as u32))));
            let rate = lerp(rates[0], rates[1], hashed(p.seed, 104));
            let (s, c) = (rate * k.eval(cx, p, rng) * dt).to_radians().sin_cos();
            // Rodrigues: v turned about the axis.
            let v = add(add(scale(v, c), scale(cross(axis, v), s)), scale(axis, dot(axis, v) * (1.0 - c)));
            p.set_vec(*field, if *normalize { normalized(v) } else { v });
        }
        Op::RemapSpeed { field, input, output, set } => {
            let span = input[1] - input[0];
            let t = if span != 0.0 { ((length(p.vel) - input[0]) / span).clamp(0.0, 1.0) } else { 0.0 };
            p.set(*field, lerp(output[0], output[1], t), *set);
        }
    }
}

/// `particles` in the order a renderer draws them: farthest from the camera first when it
/// sorts (`0x238b0` heap-sorts their squared distances, then draws from the far end), else as
/// they are.
fn draw_order<'a>(particles: &'a [Particle], camera: &Camera, sorted: bool) -> Vec<&'a Particle> {
    let mut order: Vec<&Particle> = particles.iter().collect();
    if sorted {
        let far = |p: &Particle| {
            let d = sub(p.pos, camera.origin);
            dot(d, d)
        };
        order.sort_by(|a, b| far(b).total_cmp(&far(a)));
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_pass_through_their_points_and_level_off_past_them() {
        let c = Curve { points: vec![[0.0, 1.0, -5.0, -5.0], [0.2, 0.0, -5.0, -5.0]], domain: [0.0, 0.0, 0.2, 1.0] };
        assert_eq!((c.at(-1.0), c.at(0.0), c.at(0.2), c.at(3.0)), (1.0, 1.0, 0.0, 0.0));
        assert!((c.at(0.1) - 0.5).abs() < 1e-4, "{}", c.at(0.1));
    }

    #[test]
    fn a_looped_input_starts_its_curve_over() {
        // The kill streaks' lines: their warp by the particle's number, every 50th starting over.
        let curve = Curve { points: vec![[0.0, 0.0, 0.02, 0.02], [50.0, 1.0, 0.02, 0.02]], domain: [0.0, 0.0, 50.0, 1.0] };
        let f = Float { input: Input::Number, map: Map::Curve(curve), looped: true, flip: false };
        let p = |slot| Particle { slot, ..Particle::default() };
        let at = |n| f.eval(&NO_CX, &p(n), &mut Rng(1));
        assert!((at(60) - at(10)).abs() < 1e-5 && at(10) < at(40), "{} {} {}", at(10), at(40), at(60));
    }

    #[test]
    fn a_path_starts_over_at_its_end_or_turns_back() {
        // Three to a path: its start, middle and end, then the start again, or back.
        let run = |looped| {
            let mut place = PathPlace::default();
            (0..7).map(|_| place.next(3.0, looped)).collect::<Vec<_>>()
        };
        assert_eq!(run(true), [0.0, 0.5, 1.0, 0.0, 0.5, 1.0, 0.0]);
        assert_eq!(run(false), [0.0, 0.5, 1.0, 0.5, 0.0, 0.5, 1.0]);
    }

    #[test]
    fn the_last_living_particle_takes_a_dead_ones_place_unless_order_is_kept() {
        // Five particles, the second and the last dying: the fourth moves into the second's
        // place; kept in order, it stays behind the third.
        let run = |ordered| {
            let mut ps: Vec<Particle> = (0..5).map(|number| Particle { number, dead: number == 1 || number == 4, ..Particle::default() }).collect();
            remove_dead(&mut ps, ordered);
            ps.iter().map(|p| p.number).collect::<Vec<_>>()
        };
        assert_eq!(run(false), [0, 3, 2]);
        assert_eq!(run(true), [0, 2, 3]);
    }

    #[test]
    fn oscillation_starts_at_its_full_rate_and_eases_off_over_the_life() {
        // The top bar's: X at ±rate, 0.1 of a period over the life from the half-turn phase.
        let op = Op::Oscillate { rate: [[10.0, 0.0, 0.0]; 2], frequency: [[0.1, 1.0, 1.0]; 2], times: [0.0, 1.0], mult: 2.0, add: 0.5, proportional: true, proportional_op: true };
        let mut life = [0.0; FLOATS.len()];
        life[LIFE] = 1.0;
        let mut p = Particle { f: life, ..Particle::default() };
        operate(&op, &mut p, &NO_CX, (1.0, None), &mut Rng(1));
        assert!((p.pos[0] - 10.0).abs() < 1e-4, "at birth, sin(π/2): {}", p.pos[0]);
        let mut p = Particle { f: life, age: 0.99, ..Particle::default() };
        operate(&op, &mut p, &NO_CX, (1.0, None), &mut Rng(1));
        assert!((p.pos[0] - 10.0 * (0.698 * PI).sin()).abs() < 1e-2, "near its end: {}", p.pos[0]);
    }

    #[test]
    fn a_ring_turned_a_quarter_by_its_roll_faces_the_camera() {
        // The kill streaks' rings (roll 90, pitch 90): in the XZ plane, which a camera on Y sees.
        let ring = Init::Ring { cp: 0, per_orbit: Float::literal(4.0), radius: Float::literal(10.0), thickness: Float::literal(0.0), speed: [Float::literal(0.0), Float::literal(0.0)], angles: [Float::literal(90.0), Float::literal(0.0), Float::literal(90.0)], even: true, xy_only: true };
        let def = Def { max: 4, inits: vec![ring], ..def(vec![], vec![], vec![], vec![]) };
        let cps = [Cp::default()];
        let cx = Cx { cps: &cps, time: 0.0, age: 0.0, dt: 0.0, count: 4.0, init: true, world: None, light: None };
        let mut counters = Counters::default();
        for n in 0..4 {
            let p = spawn(&def, &cx, (n, n), (None, &mut counters, &mut Planes::default(), None), &mut Rng(1));
            assert!(p.pos[1].abs() < 1e-4 && (length(p.pos) - 10.0).abs() < 1e-3, "{n}: {:?}", p.pos);
        }
    }

    #[test]
    fn a_vector_scaling_what_is_there_keeps_its_direction() {
        // The AWP's muzzle brake: each particle's normal is the way out of the brake, scaled
        // (not replaced) by its place among the particles, and the particle leaves along it.
        let out = Init::Vec { input: Vector::Literal([0.0, 1.0, 0.0]), field: field::NORMAL, normalize: false, set: Set::Value };
        let faster = Init::Vec { input: Vector::Literal([30.0; 3]), field: field::NORMAL, normalize: false, set: Set::ScaleInitial };
        let leave = Init::FromNormal { speed: [10.0, 10.0] };
        let def = Def { inits: vec![out, faster, leave], ..def(vec![], vec![], vec![], vec![]) };
        let cps = [Cp::default()];
        let cx = Cx { cps: &cps, time: 0.0, age: 0.0, dt: 0.0, count: 1.0, init: true, world: None, light: None };
        let p = spawn(&def, &cx, (0, 0), (None, &mut Counters::default(), &mut Planes::default(), None), &mut Rng(1));
        assert_eq!(p.vel, [0.0, 300.0, 0.0]);
    }

    /// A definition with `ops` and `stops` and no renderers, under `children`.
    fn def(stops: Vec<Stop>, emitters: Vec<Emitter>, ops: Vec<(Op, When)>, children: Vec<Def>) -> Def {
        Def { snapshot: None, max: 100, radius: 1.0, life: 10.0, color: [1.0; 3], roll: 0.0, spin: 0.0, sequence: 0.0, max_draw: f32::MAX, fallback: None, initial: 0, pre_sim: 0.0, places: vec![], orients: vec![], choose: vec![], pre: vec![], group: 0, configs: vec![], stops, emitters, inits: vec![], ops, renders: vec![], constraints: vec![], models: vec![], projected: vec![], children, ordered: false }
    }

    #[test]
    fn a_stop_with_its_end_cap_ends_the_children_and_runs_their_end_cap_functions() {
        // The kill blast's: emission stops at 0.5 s, the end cap's ramp then fades the child out.
        let fade = (Op::Ramp { field: field::ALPHA_ALTERNATE, rate: [-6.0, -6.0] }, When::EndCap);
        let instant = || Emitter::Instant { count: Float::literal(2.0), strength: None, start: 0.0, per_frame: None, from_killed: 0.0, snapshot: None };
        let child = def(vec![], vec![instant()], vec![fade], vec![]);
        let stop = Stop { duration: Float::literal(0.5), destroy: false, end_cap: true, when: When::Always };
        let root = Arc::new(def(vec![stop], vec![instant()], vec![], vec![child]));
        let mut scene = Scene::default();
        let mut list = Vec::new();
        instances(&root, Vec::new(), None, &mut list);
        scene.systems = Some(Some(Systems { camera: Camera::new([0.0, 1.0, 0.0], [0.0; 3], 90.0), instances: list, rng: Rng(1) }));
        let child = |s: &Scene| s.systems.as_ref().and_then(Option::as_ref).map(|s| (s.instances[1].particles.clone(), s.instances[1].end_cap)).unwrap_or_default();
        scene.advance(0.25);
        let (particles, end_cap) = child(&scene);
        assert_eq!((particles.len(), particles[0].f[ALPHA2], end_cap), (2, 1.0, None), "running, the end cap's ramp waits");
        scene.advance(0.25);
        scene.advance(0.1);
        let (particles, end_cap) = child(&scene);
        assert!(end_cap.is_some() && particles[0].f[ALPHA2] < 1.0, "stopped with its parent, it fades: {:?}", particles[0].f[ALPHA2]);
        assert!(!scene.finished(), "its particles live on");
    }

    #[test]
    fn a_system_emitting_from_killed_parents_starts_where_each_died_in_that_step_only() {
        // Blood's ground decal: a flying drop dies (its life over), a decal starts where it did.
        let drop = || Emitter::Instant { count: Float::literal(1.0), strength: None, start: 0.0, per_frame: None, from_killed: 0.0, snapshot: None };
        let fly = (Op::Movement { drag: 0.0, gravity: [0.0, 0.0, 0.0] }, When::Always);
        let mut child = def(vec![], vec![Emitter::Instant { count: Float::literal(1.0), strength: None, start: 0.0, per_frame: None, from_killed: 1.0, snapshot: None }], vec![], vec![]);
        child.inits = vec![Init::FromKilled { field: field::POSITION }];
        let mut parent = def(vec![], vec![drop()], vec![fly, (Op::Decay, When::Always)], vec![child]);
        parent.life = 0.3;
        parent.inits = vec![Init::Velocity { cp: 0, min: Vector::Literal([100.0, 0.0, 0.0]), max: Vector::Literal([100.0, 0.0, 0.0]), speed: [Float::literal(0.0), Float::literal(0.0)] }];
        let mut list = Vec::new();
        instances(&Arc::new(parent), Vec::new(), None, &mut list);
        let (cps, mut rng) = (Cps::default(), Rng(1));
        let mut died_at = None;
        for k in 1..=8 {
            let before = list[0].particles.first().map(|p| p.pos);
            advance(&mut list, (&cps, 0.1 * k as f32, 0.1), &mut rng, (None, None));
            if list[0].particles.is_empty() && died_at.is_none() {
                died_at = before.map(|b| [b[0] + 10.0, b[1], b[2]]);
            }
        }
        let decals: Vec<[f32; 3]> = list[1].particles.iter().map(|p| p.pos).collect();
        assert_eq!(decals.len(), 1, "one decal, as the one drop died: {decals:?}");
        let (at, died) = (decals[0], died_at.unwrap_or_default());
        assert!((at[0] - died[0]).abs() < 1e-3 && at[0] > 20.0, "where it died, not where it started: {at:?} {died:?}");
        assert!(list[0].spent && !list[1].over && !list[0].over, "the decal lies on, and keeps what is over it");
    }

    #[test]
    fn a_system_with_nothing_left_runs_no_more_unless_one_under_it_does() {
        let now = || Emitter::Instant { count: Float::literal(1.0), strength: None, start: 0.0, per_frame: None, from_killed: 0.0, snapshot: None };
        let life = |life: f32| Def { life, ..def(vec![], vec![now()], vec![(Op::Decay, When::Always)], vec![]) };
        let mut list = Vec::new();
        instances(&Arc::new(Def { children: vec![life(0.3), life(1.0)], ..life(0.1) }), Vec::new(), None, &mut list);
        let (cps, mut rng) = (Cps::default(), Rng(1));
        let mut over = Vec::new();
        for k in 1..=16 {
            advance(&mut list, (&cps, 0.1 * k as f32, 0.1), &mut rng, (None, None));
            over.push(list.iter().map(|i| i.over).collect::<Vec<_>>());
        }
        let since = |i: usize| over.iter().position(|o| o[i]);
        assert!(since(1) < since(2) && since(1).is_some(), "each on its own: {over:?}");
        assert_eq!(since(0), since(2), "the one they are under with the last of them");
    }

    #[test]
    fn a_trail_runs_while_its_parent_has_a_particle_and_at_that_particle() {
        // An HE grenade's spark trails: a system of one particle (emitted half a second in)
        // lets as many of the systems under it run as it has particles, and hands them where
        // its particle is as their control point 1.
        let later = Emitter::Instant { count: Float::literal(1.0), strength: None, start: 0.5, per_frame: None, from_killed: 0.0, snapshot: None };
        let now = || Emitter::Instant { count: Float::literal(1.0), strength: None, start: 0.0, per_frame: None, from_killed: 0.0, snapshot: None };
        let hand = (Op::ChildCps { group: 0, first: 1, count: 1, source: Float::literal(0.0) }, When::Always);
        let fly = (Op::Movement { drag: 0.0, gravity: [0.0, 0.0, 100.0] }, When::Always);
        let mut parent = def(vec![], vec![later], vec![fly, hand], vec![def(vec![], vec![now()], vec![], vec![])]);
        parent.pre = vec![Pre::EnableChildren { group: 0, first: 0, most: Float::literal(-1.0) }];
        let mut list = Vec::new();
        instances(&Arc::new(parent), Vec::new(), None, &mut list);
        let (cps, mut rng) = (Cps::default(), Rng(1));
        advance(&mut list, (&cps, 0.25, 0.25), &mut rng, (None, None));
        assert!(list[1].particles.is_empty(), "no particle over it yet: the trail waits");
        for k in 2..5 {
            advance(&mut list, (&cps, 0.25 * k as f32, 0.25), &mut rng, (None, None));
        }
        let at = list[0].particles[0].pos;
        assert!(at[2] > 1.0, "the parent's particle rose: {at:?}");
        assert_eq!((list[1].particles.len(), list[1].cps[1].pos), (1, at), "the trail runs at the parent's particle");
    }

    #[test]
    fn a_handed_control_point_stays_where_its_particle_died() {
        // An HE grenade's smoke trails: each flying particle hands its place to a rope's control
        // point 1; the particle gone, the rope's end stays where it died (not the parent's own
        // control point 1, never placed: the map's origin, a rope across the map) till the
        // parent's own is placed.
        let now = || Emitter::Instant { count: Float::literal(1.0), strength: None, start: 0.0, per_frame: None, from_killed: 0.0, snapshot: None };
        let hand = (Op::PerChildCp { group: 0, cp: 1, count: None, source: Float::literal(0.0) }, When::Always);
        let fly = (Op::Movement { drag: 0.0, gravity: [0.0, 0.0, 100.0] }, When::Always);
        let mut parent = def(vec![], vec![now()], vec![fly, hand, (Op::Decay, When::Always)], vec![def(vec![], vec![now()], vec![], vec![])]);
        parent.life = 0.6;
        let mut list = Vec::new();
        instances(&Arc::new(parent), Vec::new(), None, &mut list);
        let (mut cps, mut rng) = (Cps { all: vec![Cp { pos: [500.0, 0.0, 0.0], ..Cp::default() }; CONTROL_POINTS], placed: CONTROL_POINTS }, Rng(1));
        let mut seen = None;
        for k in 1..=5 {
            seen = list[0].particles.first().map(|p| p.pos).or(seen);
            advance(&mut list, (&cps, 0.25 * k as f32, 0.25), &mut rng, (None, None));
        }
        assert!(list[0].particles.is_empty(), "the parent's particle died");
        // Handed as it last moved, in the step it died: on up its path from where it was seen.
        let (held, seen) = (list[1].cps[1].pos, seen.unwrap_or_default());
        assert!(seen[2] > 1.0 && held[0] == 500.0 && held[2] > seen[2], "held where it was last handed: {held:?}, last seen at {seen:?}");
        cps.all[1].pos = [0.0, 300.0, 0.0];
        advance(&mut list, (&cps, 1.5, 0.25), &mut rng, (None, None));
        assert_eq!(list[1].cps[1].pos, [0.0, 300.0, 0.0], "the parent's own, once placed");
    }

    #[test]
    fn a_distance_constraint_holds_a_particle_between_its_bounds() {
        // An HE grenade's smoke blast: no nearer its control point than a radius that grows.
        let c = Constraint::Distance { cp: 0, offset: [0.0, 0.0, 10.0], min: Float::literal(50.0), max: Float::literal(80.0) };
        let cps = vec![Cp::default(); CONTROL_POINTS];
        let cx = Cx { cps: &cps, time: 0.0, age: 0.0, dt: 0.1, count: 1.0, init: false, world: None, light: None };
        let mut p = Particle { pos: [3.0, 0.0, 14.0], prev: [3.0, 0.0, 14.0], ..Particle::default() };
        constrain(&c, &mut p, &cx, &mut Rng(1));
        assert!((length(sub(p.pos, [0.0, 0.0, 10.0])) - 50.0).abs() < 1e-3 && (p.pos[0] - 30.0).abs() < 1e-3, "pushed out to the inner bound along its line: {:?}", p.pos);
        p.pos = [0.0, 200.0, 10.0];
        constrain(&c, &mut p, &cx, &mut Rng(1));
        assert!((p.pos[1] - 80.0).abs() < 1e-3, "pulled in to the outer bound: {:?}", p.pos);
    }

    #[test]
    fn a_group_choice_runs_as_many_of_its_group_as_it_keeps_and_the_rest_of_the_children() {
        // A muzzle flash's: two of three in group 2, one of two in group 1, the smoke (group 0)
        // always.
        let child = |group| Def { group, ..def(vec![], vec![], vec![], vec![]) };
        let children = vec![child(2), child(2), child(2), child(1), child(1), child(0)];
        let root = Arc::new(Def { choose: vec![(2, Float::literal(2.0)), (1, Float::literal(1.0))], ..def(vec![], vec![], vec![], children) });
        for seed in 1..20 {
            let list = instances_of(&root, &mut Rng(seed));
            let running = |group| list.iter().skip(1).filter(|i| i.def.get().group == group && !i.ended).count();
            assert_eq!((running(2), running(1), running(0)), (2, 1, 1), "seed {seed}");
        }
    }

    #[test]
    fn a_locked_particle_moves_and_turns_with_its_control_point() {
        // A particle 10 units ahead of the muzzle, which then moves 5 up and turns a quarter to
        // the left: the particle stays 10 ahead of it.
        let lock = Op::Lock { cp: 0, start: [1.0; 2], end: [1.0; 2], rot: true, jump: 512.0 };
        let mut life = [0.0; FLOATS.len()];
        life[LIFE] = 1.0;
        let mut p = Particle { pos: [10.0, 0.0, 0.0], f: life, age: 0.1, ..Particle::default() };
        let cp = Cp { pos: [0.0, 0.0, 5.0], axes: [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], ..Cp::default() };
        let cps = [cp];
        let cx = Cx { cps: &cps, ..NO_CX };
        operate(&lock, &mut p, &cx, (0.016, None), &mut Rng(1));
        assert!(length(sub(p.pos, [0.0, 10.0, 5.0])) < 1e-4, "{:?}", p.pos);
    }

    /// Operator `op` on `p` over `dt`, among control points `cps`.
    fn run(op: &Op, p: &mut Particle, cps: &[Cp], dt: f32) {
        operate(op, p, &Cx { cps, ..NO_CX }, (dt, None), &mut Rng(1));
    }

    /// A particle living `life` seconds.
    fn living(life: f32) -> Particle {
        let mut p = Particle::default();
        (p.f[LIFE], p.f[RADIUS], p.f[ALPHA], p.f[ALPHA2], p.f[TRAIL]) = (life, 1.0, 1.0, 1.0, 1.0);
        p.made();
        p
    }

    #[test]
    fn a_tracer_flies_from_its_start_to_its_end_and_no_further() {
        // 1000 units at 10000 a second: a tenth of a second's life, run in steps of 0.03; made
        // as its first step runs, it is past the end by its fourth and seen exactly there.
        let send = Init::MoveBetween { cp: 1, speed: [Float::literal(10_000.0), Float::literal(10_000.0)], spread: Float::literal(0.0), ahead: Float::literal(0.0), past: Float::literal(0.0), trail: false };
        let fade = Op::TracerFade { fade_in: [0.2, 0.4], fade_out: [0.95, 1.0], alpha: [0.0, 0.0] };
        let def = Def { inits: vec![send], ..def(vec![], vec![], vec![], vec![]) };
        let cps = [Cp::default(), Cp { pos: [0.0, 1000.0, 0.0], ..Cp::default() }];
        let mut p = spawn(&def, &Cx { cps: &cps, init: true, ..NO_CX }, (0, 0), (None, &mut Counters::default(), &mut Planes::default(), None), &mut Rng(1));
        assert_eq!((p.vel, p.f[LIFE]), ([0.0, 10_000.0, 0.0], 0.1));
        let fly = Op::Movement { drag: 0.0, gravity: [0.0; 3] };
        // Its age 0.03, 0.3 of its life: halfway into the fade in, eased to a half.
        (p.pos, p.prev, p.age) = ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], 0.03);
        run(&fly, &mut p, &cps, 0.03);
        run(&fade, &mut p, &cps, 0.03);
        assert!((p.pos[1] - 300.0).abs() < 1e-2 && (p.f[ALPHA] - 0.5).abs() < 1e-3, "{:?} {}", p.pos, p.f[ALPHA]);
        (p.pos, p.prev, p.age) = ([0.0, 900.0, 0.0], [0.0, 900.0, 0.0], 0.12);
        run(&fly, &mut p, &cps, 0.03);
        run(&fade, &mut p, &cps, 0.03);
        assert!(!p.dead && (p.pos[1] - 1000.0).abs() < 1e-1, "its last step ends at its end: {:?}", p.pos);
        p.age = 0.15;
        run(&fade, &mut p, &cps, 0.03);
        assert!(p.dead, "and it is gone the step after");
    }

    #[test]
    fn a_wisp_keeps_still_near_the_control_points_and_points_along_its_rope() {
        // 25 from the control point with a range of 100 at the power ½: half of its movement.
        let damp = Op::DampenToCp { cp: 0, range: 100.0, scale: 0.5 };
        let mut p = Particle { pos: [25.0, 0.0, 0.0], prev: [15.0, 0.0, 0.0], vel: [100.0, 0.0, 0.0], ..living(1.0) };
        run(&damp, &mut p, &[Cp::default()], 0.1);
        assert_eq!((p.pos, p.vel), ([20.0, 0.0, 0.0], [50.0, 0.0, 0.0]));
        let at = |pos| Particle { pos, normal: [0.0, 0.0, 1.0], ..living(1.0) };
        let mut rope = [at([0.0, 0.0, 0.0]), at([10.0, 0.0, 0.0]), at([10.0, 5.0, 0.0])];
        toward_next(&mut rope, field::NORMAL, 1.0, false);
        assert_eq!(rope.map(|p| p.normal), [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 0.0]], "the last takes its neighbour's");
    }

    #[test]
    fn particles_too_slow_or_too_faint_are_gone() {
        // At 100 steps a second, 10 units a second is 10² × 0.01 = 1: gone; 11 goes on.
        for (speed, dead) in [(10.0, true), (11.0, false)] {
            let mut p = Particle { vel: [0.0, speed, 0.0], ..living(1.0) };
            run(&Op::VelocityDecay { min: 1.0 }, &mut p, &[], 0.01);
            assert_eq!(p.dead, dead, "at {speed}");
        }
        let mut p = living(1.0);
        run(&Op::AlphaDecay { min: 0.0 }, &mut p, &[], 0.01);
        assert!(!p.dead);
        p.f[ALPHA2] = 0.0;
        run(&Op::AlphaDecay { min: 0.0 }, &mut p, &[], 0.01);
        assert!(p.dead, "either alpha at nothing");
    }

    #[test]
    fn a_tinted_colour_takes_its_share_of_the_light_within_its_bounds() {
        let tint = Tint { share: 0.5, min: [0.2; 3], max: [0.6; 3] };
        let near = |a: [f32; 3], b: [f32; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-5);
        assert!(near(tint.apply([1.0, 0.0, 0.0], [4.0, 0.0, 0.4f32.powf(2.2)]), [0.8, 0.1, 0.2]), "bright light, none, and one between the bounds");
    }

    #[test]
    fn what_an_impact_reads_of_its_control_points() {
        // Control point 1 faces up, control point 3 is the viewer 100 units along X.
        let cps = [Cp::default(), Cp { axes: [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]], ..Cp::default() }, Cp::default(), Cp { pos: [100.0, 0.0, 0.0], ..Cp::default() }];
        // Its flash: a normal 60 degrees off control point 1's way is half along it, mapped from
        // -1..1 onto 0..1 (the output's below 0 held): three quarters.
        let normal = [0.75f32.sqrt(), 0.0, 0.5];
        let mut p = Particle { normal, ..living(1.0) };
        let flash = Op::DotProduct { facing: Facing::Normal, to: 1, field: field::ALPHA_ALTERNATE, input: [-1.0, 1.0], output: [0.0, 1.0], active: false, set: Set::Value };
        run(&flash, &mut p, &cps, 0.01);
        assert!((p.f[ALPHA2] - 0.75).abs() < 1e-6, "{}", p.f[ALPHA2]);
        // Its smoke turned from the viewer: the way from control point 3 to the particle.
        let away = Op::CalculateVector { start: [0.0; 3], cps: [3, 0], fields: [field::POSITION; 2], scales: [-1.0, 0.0, 1.0, 0.0], out: [1.0; 3], field: field::NORMAL };
        p.pos = [100.0, 30.0, 0.0];
        run(&away, &mut p, &cps, 0.01);
        assert_eq!(p.normal, [0.0, 1.0, 0.0]);
        run(&Op::CpToVector { cp: 3, field: field::SCRATCH_VECTOR }, &mut p, &cps, 0.01);
        assert_eq!(p.scratch, [100.0, 0.0, 0.0]);
        // A splash along its way: moving along Y (a quarter turn), and half a turn on.
        p.vel = [0.0, 5.0, 3.0];
        run(&Op::OrientTo2d { input: Vector::Velocity, offset: 0.0, strength: 1.0, field: field::ROLL }, &mut p, &cps, 0.01);
        assert!((p.f[ROLL] - 270.0).abs() < 1e-3, "{}", p.f[ROLL]);
        // A draught growing over four seconds, a quarter of it after one.
        (p.vel, p.age) = ([0.0; 3], 1.0);
        run(&Op::TimeForce { forces: [[0.0; 3], [80.0, 40.0, 0.0]], times: [0.0, 4.0] }, &mut p, &cps, 0.5);
        assert_eq!(p.vel, [10.0, 5.0, 0.0]);
    }

    #[test]
    fn a_strength_goes_that_far_from_what_was_there() {
        // An impact's dust: a radius of 5 set to 3 at a strength of 1.5 goes past it, to 2; its
        // offset then is by that radius, along control point 0's up (here the world's X).
        let radius = Init::Float { input: Float::literal(3.0), field: field::RADIUS, set: Set::Value, strength: Some(Float::literal(1.5)) };
        let half = || Vector::Literal([0.0, 0.0, 0.5]);
        let out = Init::Offset { cp: 0, min: half(), max: half(), local: true, by_radius: true };
        let def = Def { radius: 5.0, inits: vec![radius, out], ..def(vec![], vec![], vec![], vec![]) };
        let cps = [Cp { axes: [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]], ..Cp::default() }];
        let p = spawn(&def, &Cx { cps: &cps, init: true, ..NO_CX }, (0, 0), (None, &mut Counters::default(), &mut Planes::default(), None), &mut Rng(1));
        assert_eq!((p.f[RADIUS], p.pos), (2.0, [1.0, 0.0, 0.0]));
    }

    #[test]
    fn a_particle_locked_for_its_whole_life_follows_past_it() {
        // The voice icon's bubble lives a second and never decays: it follows its player on.
        let lock = Op::Lock { cp: 0, start: [1.0; 2], end: [1.0; 2], rot: false, jump: 512.0 };
        let mut p = Particle { age: 5.0, ..living(1.0) };
        run(&lock, &mut p, &[Cp { pos: [3.0, 0.0, 0.0], ..Cp::default() }], 0.01);
        assert_eq!(p.pos, [3.0, 0.0, 0.0]);
    }
}
