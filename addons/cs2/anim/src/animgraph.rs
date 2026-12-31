//! The view model's animation: CS2's animation graph (`viewmodel.vnmgraph`, which picks the
//! weapon's own graph by `weapon_type`) played the way the Esoterica engine's graph runtime
//! plays it (CS2's is a fork): state machines and their transitions, clips with their sync
//! tracks and ID events, selectors (by condition, by parameter, by ID), 1D blends, layers, bone
//! masks, referenced graphs, the reference pose, two-bone IK and CS2's own weapon snap.
//!
//! Differences from Esoterica: a node's pose is computed as it updates (there is no task
//! system); a transition whose source drops out blends from the source's last pose (Esoterica's
//! cached pose, which it keeps only towards forceable states); bone masks fill unlisted bones
//! from their nearest listed ancestor; root motion, IK and debug recording are left out.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use cs2_assets::nmgraph::{Easing, FloatComparison, FloatOperator, Graph, GraphEventType, Id, LayerMode, Node, ParameterType, TimeComparison, rules, transition as opt};
use cs2_assets::{Clip, ClipAttribute, Skeleton, Transform, Vpk, read_resource};
use glam::Vec3;

use crate::rig::{self, Locals, Rig};

static EMPTY: LazyLock<Id> = LazyLock::new(|| Id::from(""));
static DEFAULT_TRACK: LazyLock<SyncTrack> = LazyLock::new(|| SyncTrack { events: vec![SyncEvent { id: EMPTY.clone(), start: 0.0, duration: 1.0 }], offset: 0 });

/// Layer weights below this skip the layer.
const LAYER_EPSILON: f32 = 1.0e-3;

// ------------------------------------------------------------------------------------------
// Sync tracks.

#[derive(Debug, Clone, PartialEq)]
struct SyncEvent {
    id: Id,
    start: f32,
    duration: f32,
}

/// A clip's (or a blend's) sync events: its stretches as fractions of it.
#[derive(Debug, Clone, PartialEq)]
struct SyncTrack {
    events: Vec<SyncEvent>,
    offset: i32,
}

/// A place on a sync track: an event and the fraction through it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct SyncTime {
    event: i32,
    through: f32,
}

impl SyncTime {
    fn to_float(self) -> f32 {
        self.event as f32 + self.through
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct SyncRange {
    start: SyncTime,
    end: SyncTime,
}

fn gcd(a: i32, b: i32) -> i32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Esoterica's `Percentage::GetNormalizedTime`: the fraction past whole loops (1 stays 1).
fn normalized(p: f32) -> f32 {
    if p > 1.0 {
        let f = p.fract();
        if f == 0.0 { 1.0 } else { f }
    } else {
        p
    }
}

/// `Percentage::Clamp`: wrapped when looping, else capped at 1.
fn clamp_percentage(p: f32, looping: bool) -> f32 {
    if looping { normalized(p) } else { p.clamp(0.0, 1.0) }
}

impl SyncTrack {
    fn from_clip(clip: &Clip, offset: i32) -> Self {
        if clip.sync.is_empty() {
            return DEFAULT_TRACK.clone();
        }
        let mut track = Self { events: clip.sync.iter().map(|e| SyncEvent { id: Id::from(e.id.as_str()), start: e.start, duration: e.duration }).collect(), offset: 0 };
        track.offset = track.wrap(offset) as i32;
        track
    }

    fn len(&self) -> i32 {
        self.events.len() as i32
    }

    fn wrap(&self, i: i32) -> usize {
        i.rem_euclid(self.len().max(1)) as usize
    }

    fn event(&self, i: i32) -> &SyncEvent {
        &self.events[self.wrap(i + self.offset)]
    }

    /// `GetTime`: the sync time `p` (a fraction, past 1 when looped) falls at.
    fn time(&self, p: f32) -> SyncTime {
        let n = self.len();
        if p == 1.0 {
            return SyncTime { event: n - 1, through: 1.0 };
        }
        let loops = p.floor();
        let through = p - loops;
        let mut time = SyncTime::default();
        let first = &self.events[0];
        if through < first.start {
            time.event = n - 1;
            let last = &self.events[self.events.len() - 1];
            time.through = if last.duration > 0.0 { (last.duration - (first.start - through)) / last.duration } else { 0.0 };
        } else {
            for (i, e) in self.events.iter().enumerate() {
                if e.start + e.duration >= through {
                    time.event = i as i32;
                    time.through = if e.duration > 0.0 { (through - e.start) / e.duration } else { 0.0 };
                    break;
                }
            }
        }
        time.event += loops as i32 * n;
        time.event = self.wrap(time.event - self.offset) as i32;
        time
    }

    /// `GetPercentageThrough`.
    fn percentage(&self, t: SyncTime) -> f32 {
        let e = &self.events[self.wrap(t.event + self.offset)];
        normalized(e.start + e.duration * t.through)
    }

    /// Two tracks blended `w` of the way, over their events' least common multiple.
    fn blend(a: &Self, b: &Self, w: f32) -> Self {
        let (na, nb) = (a.len().max(1), b.len().max(1));
        let lcm = na / gcd(na, nb) * nb;
        let (sa, sb) = (na as f32 / lcm as f32, nb as f32 / lcm as f32);
        let mut events = Vec::with_capacity(lcm as usize);
        let mut start = 0.0;
        for i in 0..lcm {
            let (ea, eb) = (a.event(i), b.event(i));
            let duration = lerp(ea.duration * sa, eb.duration * sb, w);
            events.push(SyncEvent { id: if w > 0.5 { eb.id.clone() } else { ea.id.clone() }, start, duration });
            start += duration;
        }
        if start > 0.0 {
            for e in &mut events {
                e.start /= start;
                e.duration /= start;
            }
        }
        if let Some(last) = events.last_mut() {
            last.duration = 1.0 - last.start;
        }
        Self { events, offset: 0 }
    }

    fn index_for_id(&self, id: &str) -> i32 {
        match self.events.iter().position(|e| &*e.id == id) {
            Some(i) => self.wrap(i as i32 - self.offset) as i32,
            None => self.offset,
        }
    }

    fn closest_index_for_id(&self, time: SyncTime, id: &str) -> i32 {
        let at = self.wrap(time.event);
        if &*self.events[at].id == id {
            return self.wrap(at as i32 - self.offset) as i32;
        }
        let lower = (1..at).rev().find(|&i| &*self.events[i].id == id);
        let upper = (at + 1..self.events.len()).find(|&i| &*self.events[i].id == id);
        let found = match (lower, upper) {
            (Some(l), Some(u)) => Some(if at - l < u - at { l } else { u }),
            (l, u) => l.or(u),
        };
        found.map_or(self.offset, |i| self.wrap(i as i32 - self.offset) as i32)
    }

    /// `CalculatePercentageCovered`: how much of the track a range covers.
    fn covered(&self, r: SyncRange) -> f32 {
        let distance = if r.start.event == r.end.event && r.start.through < r.end.through {
            r.end.through - r.start.through
        } else {
            let mut d = 1.0 - r.start.through;
            let mut i = r.start.event + 1;
            let mut guard = 0;
            while i != r.end.event && guard < 4 * self.len().max(1) {
                if i >= self.len() {
                    i = 0;
                } else {
                    d += 1.0;
                    i += 1;
                }
                guard += 1;
            }
            d + r.end.through
        };
        distance / self.len().max(1) as f32
    }
}

/// `SyncTrack::CalculateDurationSynchronized`.
fn synchronized_duration(d0: f32, d1: f32, n0: i32, n1: i32, lcm: i32, w: f32) -> f32 {
    lerp(d0 * (lcm as f32 / n0.max(1) as f32), d1 * (lcm as f32 / n1.max(1) as f32), w)
}

// ------------------------------------------------------------------------------------------
// Loaded graphs and clips.

/// A clip as a graph plays it: the clip, its sync track, its ID events, its sounds and its
/// material attributes.
pub struct GraphClip {
    pub clip: Clip,
    sync: SyncTrack,
    /// ID events: the ID and the stretch (fractions of the clip).
    events: Vec<(Id, f32, f32)>,
    /// Sound events: the name and the start (a fraction of the clip), by start.
    sounds: Vec<(Id, f32)>,
    attributes: Vec<(Id, ClipAttribute)>,
}

impl GraphClip {
    fn single_frame(&self) -> bool {
        self.clip.frames <= 1
    }
}

/// The graphs and clips read so far (`None`: unreadable), shared by every weapon.
#[derive(Default, Clone)]
pub struct Library {
    graphs: HashMap<String, Option<Arc<Graph>>>,
    clips: HashMap<String, Option<Arc<GraphClip>>>,
}

impl Library {
    /// Takes what `other` has read and this has not (read on another thread, ahead of the
    /// frame that plays it).
    pub fn absorb(&mut self, other: Library) {
        for (path, graph) in other.graphs {
            self.graphs.entry(path).or_insert(graph);
        }
        for (path, clip) in other.clips {
            self.clips.entry(path).or_insert(clip);
        }
    }

    pub fn graph(&mut self, vpk: &Vpk, path: &str) -> Option<Arc<Graph>> {
        self.graphs
            .entry(path.to_owned())
            .or_insert_with(|| read_resource(vpk, path).and_then(|r| Graph::parse(&r)).map(Arc::new).map_err(|e| log::warn!("CS2 animation graph {path}: {e}")).ok())
            .clone()
    }

    fn clip(&mut self, vpk: &Vpk, path: &str, skeleton: &str) -> Option<Arc<GraphClip>> {
        let clip = self
            .clips
            .entry(path.to_owned())
            .or_insert_with(|| {
                let clip = read_resource(vpk, path).and_then(|r| Clip::parse(&r)).map_err(|e| log::warn!("CS2 clip {path}: {e}")).ok()?;
                let sync = SyncTrack::from_clip(&clip, 0);
                let events = clip.events.iter().map(|e| (Id::from(e.id.as_str()), e.start, e.start + e.duration)).collect();
                let sounds = clip.sounds.iter().map(|s| (Id::from(s.name.as_str()), s.start)).collect();
                let attributes = clip.attributes.iter().map(|a| (Id::from(a.name.as_str()), a.clone())).collect();
                Some(Arc::new(GraphClip { clip, sync, events, sounds, attributes }))
            })
            .clone()?;
        (clip.clip.skeleton == skeleton).then_some(clip)
    }

    /// Reads the clips `graph` names.
    fn read_clips(&mut self, vpk: &Vpk, graph: &Graph) {
        for path in graph.resources.iter().filter(|r| r.ends_with(".vnmclip")) {
            self.clip(vpk, path, &graph.skeleton);
        }
    }

    /// Reads the clips `graph` names, the graphs it refers to and theirs.
    fn read_whole(&mut self, vpk: &Vpk, graph: &Graph) {
        self.read_clips(vpk, graph);
        for &slot in &graph.referenced_graphs {
            if let Some(referenced) = graph.resource(Some(slot)).and_then(|path| self.graph(vpk, path)) {
                self.read_whole(vpk, &referenced);
            }
        }
    }
}

// ------------------------------------------------------------------------------------------
// Parameters, values, events, masks.

/// A value a node gives.
#[derive(Debug, Clone)]
pub enum Val {
    Bool(bool),
    Float(f32),
    Id(Id),
    Mask(Option<Arc<Mask>>),
    /// A bone target (the bone's name).
    Target(Option<Id>),
    Vector(Vec3),
}

impl Val {
    fn bool(&self) -> bool {
        matches!(self, Val::Bool(true))
    }
    fn float(&self) -> f32 {
        if let Val::Float(f) = self { *f } else { 0.0 }
    }
    fn id(&self) -> Id {
        if let Val::Id(i) = self { i.clone() } else { EMPTY.clone() }
    }
    fn mask(&self) -> Option<Arc<Mask>> {
        if let Val::Mask(m) = self { m.clone() } else { None }
    }
    fn target(&self) -> Option<Id> {
        if let Val::Target(t) = self { t.clone() } else { None }
    }
    fn vector(&self) -> Vec3 {
        if let Val::Vector(v) = self { *v } else { Vec3::ZERO }
    }
}

/// The control parameters, by ID; one the game does not set reads as false, 0 or no ID.
#[derive(Debug, Default, Clone)]
pub struct Params {
    values: HashMap<&'static str, Val>,
}

impl Params {
    pub fn set(&mut self, id: &'static str, v: Val) {
        self.values.insert(id, v);
    }
    pub fn id(&mut self, id: &'static str, v: &Id) {
        self.values.insert(id, Val::Id(v.clone()));
    }
    pub fn get(&self, id: &str) -> Option<&Val> {
        self.values.get(id)
    }
}

/// A sampled graph event's kind (`GraphEventType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GraphEvent {
    Entry,
    FullyInState,
    Exit,
    Timed,
    Generic,
}

/// What an event sampled is: one of the graph's or of a clip's by its ID, which the graph's
/// conditions look for; or what they do not see, by its name: a clip's sound, or a material
/// attribute and the value the clip gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Event,
    Sound,
    Attribute(f32),
}

#[derive(Debug, Clone)]
struct Sampled {
    id: Id,
    /// `None`: a clip's.
    graph: Option<GraphEvent>,
    kind: Kind,
    active: bool,
    ignored: bool,
    weight: f32,
    /// How far through the event the update got (a graph event: 1).
    through: f32,
}

type Range = (usize, usize);

/// An update from `from` to `to` (fractions of the clip) passed a sound starting at `start`:
/// `from <= start < to`, or the clip's very end reached; looped, `[from, 1)` and `[0, to)`.
fn sound_passed(start: f32, (from, to): (f32, f32), looped: bool) -> bool {
    if to == from {
        false
    } else if looped {
        (from <= start && start < 1.0) || start < to
    } else {
        (from <= start && start < to) || (start == 1.0 && to == 1.0 && from < 1.0)
    }
}

/// Per-bone weights of a mask for both skeletons (`None`: every bone fully).
#[derive(Debug, Clone, PartialEq)]
pub struct Mask {
    arms: Option<Vec<f32>>,
    weapon: Option<Vec<f32>>,
}

fn weights(definition: &cs2_assets::BoneMaskDefinition, skeleton: &Skeleton) -> Option<Vec<f32>> {
    let list = definition.lists.iter().find(|l| l.skeleton == skeleton.id)?;
    if list.bones.is_empty() {
        return None;
    }
    let mut set: Vec<Option<f32>> = vec![None; skeleton.bones.len()];
    for (bone, &w) in list.bones.iter().zip(&list.weights) {
        if let Some(i) = skeleton.bone(bone) {
            set[i] = Some(w.clamp(0.0, 1.0));
        }
    }
    // Parents come first: an unlisted bone takes its nearest listed ancestor's weight.
    let mut out = vec![0.0; skeleton.bones.len()];
    for i in 0..out.len() {
        out[i] = match set[i] {
            Some(w) => w,
            None => skeleton.parents[i].map_or(0.0, |p| out[p]),
        };
    }
    Some(out)
}

impl Mask {
    fn build(id: &str, rig: &Rig) -> Option<Self> {
        let definition = rig.arms.masks.iter().find(|m| &*m.id == id).or_else(|| rig.weapon.masks.iter().find(|m| &*m.id == id))?;
        Some(Self { arms: weights(definition, &rig.arms), weapon: weights(definition, &rig.weapon) })
    }

    fn zip(a: &Option<Vec<f32>>, b: &Option<Vec<f32>>, f: impl Fn(f32, f32) -> f32) -> Option<Vec<f32>> {
        match (a, b) {
            (None, None) => None,
            (Some(a), None) => Some(a.iter().map(|&x| f(x, 1.0)).collect()),
            (None, Some(b)) => Some(b.iter().map(|&y| f(1.0, y)).collect()),
            (Some(a), Some(b)) => Some(a.iter().zip(b).map(|(&x, &y)| f(x, y)).collect()),
        }
    }

    /// `BlendTo`: `w` of the way to `to`.
    fn lerp(&self, to: &Self, w: f32) -> Self {
        Self { arms: Self::zip(&self.arms, &to.arms, |a, b| lerp(a, b, w)), weapon: Self::zip(&self.weapon, &to.weapon, |a, b| lerp(a, b, w)) }
    }

    /// `CombineWith`: both masks at once.
    fn combine(&self, with: &Self) -> Self {
        Self { arms: Self::zip(&self.arms, &with.arms, |a, b| a * b), weapon: Self::zip(&self.weapon, &with.weapon, |a, b| a * b) }
    }

    fn full() -> Self {
        Self { arms: None, weapon: None }
    }
}

fn mask_weight(mask: Option<&[f32]>, i: usize) -> f32 {
    mask.and_then(|m| m.get(i).copied()).unwrap_or(1.0)
}

/// `Blender::ParentSpaceBlend`, per bone `w` times the mask's weight.
fn blend_pose(a: &Locals, b: &Locals, w: f32, mask: Option<&Mask>) -> Locals {
    let mix = |a: &[Transform], b: &[Transform], m: Option<&[f32]>| a.iter().zip(b).enumerate().map(|(i, (x, y))| x.blend(y, w * mask_weight(m, i))).collect();
    Locals { arms: mix(&a.arms, &b.arms, mask.and_then(|m| m.arms.as_deref())), weapon: mix(&a.weapon, &b.weapon, mask.and_then(|m| m.weapon.as_deref())) }
}

/// `Blender::AdditiveBlend`: the additive pose's offsets added on, `w` of them.
fn add_pose(base: &Locals, add: &Locals, w: f32, mask: Option<&Mask>) -> Locals {
    let mix = |a: &[Transform], b: &[Transform], m: Option<&[f32]>| {
        a.iter()
            .zip(b)
            .enumerate()
            .map(|(i, (x, y))| {
                let t = w * mask_weight(m, i);
                Transform { rotation: x.rotation.slerp(y.rotation * x.rotation, t), translation: x.translation + y.translation * t, scale: x.scale + y.scale * t }
            })
            .collect()
    };
    Locals { arms: mix(&base.arms, &add.arms, mask.and_then(|m| m.arms.as_deref())), weapon: mix(&base.weapon, &add.weapon, mask.and_then(|m| m.weapon.as_deref())) }
}

/// `ScaleTask`: each bone's scale times the mask's weight.
fn scale_pose(pose: &mut Locals, mask: &Mask) {
    for (bones, weights) in [(&mut pose.arms, &mask.arms), (&mut pose.weapon, &mask.weapon)] {
        if let Some(weights) = weights {
            for (t, w) in bones.iter_mut().zip(weights) {
                t.scale *= w;
            }
        }
    }
}

fn ease(easing: Easing, t: f32) -> f32 {
    match easing {
        Easing::Linear => t,
        Easing::InOutQuad if t < 0.5 => 2.0 * t * t,
        Easing::InOutQuad => 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0,
    }
}

// ------------------------------------------------------------------------------------------
// The running graph.

/// The layer a node updates in (`GraphLayerContext`): its weight and mask, which the states in
/// it set.
#[derive(Debug, Clone)]
struct LayerCtx {
    weight: f32,
    mask: Option<Mask>,
    additive: bool,
}

impl LayerCtx {
    fn new(additive: bool) -> Self {
        Self { weight: 1.0, mask: None, additive }
    }
}

struct Ctx<'a> {
    dt: f32,
    update: u32,
    params: &'a Params,
    events: &'a mut Vec<Sampled>,
    /// The branch is the one playing (not a transition's source).
    active: bool,
    layer: Option<LayerCtx>,
    lib: &'a mut Library,
    vpk: &'a Vpk,
    rig: &'a Rig,
}

impl Ctx<'_> {
    fn empty(&self) -> Range {
        (self.events.len(), self.events.len())
    }

    fn reference(&self) -> Locals {
        if self.layer.as_ref().is_some_and(|l| l.additive) {
            let zero = Transform { scale: 0.0, ..Transform::IDENTITY };
            Locals { arms: vec![zero; self.rig.arms.bones.len()], weapon: vec![zero; self.rig.weapon.bones.len()] }
        } else {
            Locals { arms: self.rig.arms.reference.clone(), weapon: self.rig.weapon.reference.clone() }
        }
    }

    fn graph_event(&mut self, id: &Id, kind: GraphEvent) {
        self.events.push(Sampled { id: id.clone(), graph: Some(kind), kind: Kind::Event, active: self.active, ignored: false, weight: 1.0, through: 1.0 });
    }

    /// `BlendEventRanges`: the source's events weighed down, the target's up.
    fn blend_events(&mut self, source: Range, target: Range, w: f32) -> Range {
        for e in &mut self.events[source.0..source.1] {
            e.weight *= 1.0 - w;
        }
        for e in &mut self.events[target.0..target.1] {
            e.weight *= w;
        }
        match (source.0 < source.1, target.0 < target.1) {
            (true, true) => (source.0.min(target.0), source.1.max(target.1)),
            (true, false) => source,
            _ => target,
        }
    }
}

struct PoseOut {
    pose: Option<Locals>,
    events: Range,
}

#[derive(Debug, Clone, Copy, Default)]
struct Time {
    duration: f32,
    current: f32,
    previous: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    None,
    In,
    Out,
}

#[derive(Clone)]
enum Source {
    /// A state or transition node.
    Node(usize),
    /// The last pose of a source that dropped out.
    Cached(Option<Locals>),
}

#[derive(Clone)]
struct TransitionState {
    progress: f32,
    duration: f32,
    weight: f32,
    offset: f32,
    blended_duration: f32,
    sync: SyncTrack,
    source: Option<Source>,
    /// The source's pose at the last update, should it drop out.
    last_source: Option<Locals>,
}

#[derive(Clone)]
enum State {
    None,
    Clip { clip: Option<Arc<GraphClip>>, sync: Option<SyncTrack>, first: bool, reverse: bool },
    Pose { clip: Option<Arc<GraphClip>> },
    Selector { selected: Option<usize> },
    Blend { weight: f32, sources: (Option<usize>, Option<usize>), sync: SyncTrack, update: u32 },
    Machine { active: usize, transition: Option<usize> },
    /// A graph state node's: its time in the state, whether its first update is next, its part in
    /// a transition and its events of the last update.
    Entered { elapsed: f32, first: bool, phase: Phase, events: Range },
    Transition(Box<TransitionState>),
    /// A two-bone IK's or a look's weight, eased in and out.
    Ik { weight: f32 },
}

#[derive(Clone)]
pub struct Instance {
    graph: Arc<Graph>,
    states: Vec<State>,
    times: Vec<Time>,
    /// Values cached for an update.
    values: Vec<Option<(u32, Val)>>,
    referenced: Vec<Option<Instance>>,
    masks: HashMap<Id, Option<Arc<Mask>>>,
    /// A referenced graph's parameters as the graph referencing it has them (by parameter).
    reflected: Vec<Option<Val>>,
}

impl Instance {
    fn new(graph: Arc<Graph>) -> Self {
        let n = graph.nodes.len();
        Self {
            states: (0..n).map(|_| State::None).collect(),
            times: vec![Time::default(); n],
            values: vec![None; n],
            referenced: (0..graph.referenced_graphs.len()).map(|_| None).collect(),
            masks: HashMap::new(),
            reflected: vec![None; graph.parameters.len()],
            graph,
        }
    }

    /// `ReflectControlParametersFromParent`: a referenced graph's parameters take this graph's
    /// values of the same IDs (its virtual parameters included).
    fn reflect(&mut self, child: &mut Instance, ctx: &mut Ctx) {
        let g = self.graph.clone();
        for (i, id) in child.graph.parameters.iter().enumerate() {
            child.reflected[i] = g.parameter(id).map(|n| self.value(n, ctx));
        }
    }

    fn sync(&self, idx: usize) -> &SyncTrack {
        match (&self.graph.nodes[idx], &self.states[idx]) {
            (_, State::Clip { clip: Some(c), sync, .. }) => sync.as_ref().unwrap_or(&c.sync),
            (_, State::Selector { selected: Some(s) }) => self.sync(*s),
            (_, State::Blend { sync, .. }) => sync,
            (Node::StateMachine { states, .. }, State::Machine { active, transition }) => match transition {
                Some(t) => self.sync(*t),
                None => states.get(*active).map_or(&*DEFAULT_TRACK, |s| self.sync(s.state)),
            },
            (Node::State { child: Some(c), .. }, _) => self.sync(*c),
            (_, State::Transition(t)) => &t.sync,
            (Node::LayerBlend { base, .. }, _) => self.sync(*base),
            (Node::Scale { child, .. } | Node::SpeedScale { child, .. } | Node::TwoBoneIk { child, .. } | Node::ChainLookat { child, .. } | Node::SnapWeapon { child, .. }, _) => self.sync(*child),
            (Node::ReferencedGraph { graph: Some(g), fallback }, _) => match self.referenced.get(*g).and_then(Option::as_ref) {
                Some(child) => child.sync(child.graph.root),
                None => fallback.map_or(&*DEFAULT_TRACK, |f| self.sync(f)),
            },
            _ => &DEFAULT_TRACK,
        }
    }

    fn phase(&self, idx: usize) -> Phase {
        if let State::Entered { phase, .. } = self.states[idx] { phase } else { Phase::None }
    }

    fn set_phase(&mut self, idx: usize, to: Phase) {
        if let State::Entered { phase, .. } = &mut self.states[idx] {
            *phase = to;
        }
    }

    fn is_off(&self, idx: usize) -> bool {
        matches!(self.graph.nodes[idx], Node::State { off: true, .. })
    }

    /// A node's path, for the logs.
    fn path(&self, idx: usize) -> &str {
        self.graph.paths.get(idx).map_or("?", String::as_str)
    }

    // ---- values ---------------------------------------------------------------------------

    fn value(&mut self, idx: usize, ctx: &mut Ctx) -> Val {
        if let Some((update, v)) = &self.values[idx]
            && *update == ctx.update
        {
            return v.clone();
        }
        let v = self.compute(idx, ctx);
        self.values[idx] = Some((ctx.update, v.clone()));
        v
    }

    fn value_or(&mut self, idx: Option<usize>, ctx: &mut Ctx, default: f32) -> f32 {
        idx.map_or(default, |i| self.value(i, ctx).float())
    }

    fn compute(&mut self, idx: usize, ctx: &mut Ctx) -> Val {
        let g = self.graph.clone();
        match &g.nodes[idx] {
            Node::Parameter(kind) => {
                if let Some(Some(v)) = self.reflected.get(idx) {
                    return v.clone();
                }
                let id = g.parameters.get(idx).map(String::as_str).unwrap_or_default();
                match (ctx.params.get(id), kind) {
                    (Some(v), _) => v.clone(),
                    (None, ParameterType::Bool) => Val::Bool(false),
                    (None, ParameterType::Float) => Val::Float(0.0),
                    (None, ParameterType::Id) => Val::Id(EMPTY.clone()),
                    (None, ParameterType::Vector) => Val::Vector(Vec3::ZERO),
                }
            }
            Node::ConstId(id) => Val::Id(id.clone()),
            Node::ConstFloat(f) => Val::Float(*f),
            Node::ConstTarget(t) => Val::Target(t.clone()),
            Node::And(inputs) => Val::Bool(inputs.iter().all(|&i| self.value(i, ctx).bool())),
            Node::Or(inputs) => Val::Bool(inputs.iter().any(|&i| self.value(i, ctx).bool())),
            Node::Not(input) => Val::Bool(!self.value(*input, ctx).bool()),
            Node::IdComparison { input, matches, ids } => {
                let v = self.value(*input, ctx).id();
                Val::Bool(ids.iter().any(|i| **i == *v) == *matches)
            }
            Node::FloatComparison { input, comparand, comparison, epsilon, value } => {
                let a = self.value(*input, ctx).float();
                let b = self.value_or(*comparand, ctx, *value);
                Val::Bool(match comparison {
                    FloatComparison::GreaterThanEqual => a >= b,
                    FloatComparison::LessThanEqual => a <= b,
                    FloatComparison::NearEqual => (a - b).abs() <= *epsilon,
                    FloatComparison::GreaterThan => a > b,
                    FloatComparison::LessThan => a < b,
                })
            }
            Node::FloatMath { a, b, value_b, operator, absolute, negate } => {
                let x = self.value(*a, ctx).float();
                let y = self.value_or(*b, ctx, *value_b);
                let mut r = match operator {
                    FloatOperator::Add => x + y,
                    FloatOperator::Sub => x - y,
                    FloatOperator::Mul => x * y,
                    FloatOperator::Div if y.abs() < 1.0e-6 => 0.0,
                    FloatOperator::Div => x / y,
                    FloatOperator::Mod if y.abs() < 1.0e-6 => 0.0,
                    FloatOperator::Mod => x % y,
                    FloatOperator::Abs => x.abs(),
                    FloatOperator::Negate => -x,
                    FloatOperator::Floor => x.floor(),
                    FloatOperator::Ceiling => x.ceil(),
                    FloatOperator::IntegerPart => x.trunc(),
                    FloatOperator::FractionalPart => x.fract(),
                    FloatOperator::InverseFractionalPart => 1.0 - x.fract(),
                };
                if *absolute {
                    r = r.abs();
                }
                if *negate {
                    r = -r;
                }
                Val::Float(r)
            }
            Node::FloatSwitch { switch, if_true, if_false, true_value, false_value } => {
                Val::Float(if self.value(*switch, ctx).bool() { self.value_or(*if_true, ctx, *true_value) } else { self.value_or(*if_false, ctx, *false_value) })
            }
            Node::IdSwitch { switch, if_true, if_false, true_value, false_value } => {
                let (node, constant) = if self.value(*switch, ctx).bool() { (*if_true, true_value) } else { (*if_false, false_value) };
                Val::Id(node.map_or_else(|| constant.clone(), |n| self.value(n, ctx).id()))
            }
            Node::IdToFloat { input, ids, values, default } => {
                let id = self.value(*input, ctx).id();
                Val::Float(ids.iter().position(|i| **i == *id).and_then(|i| values.get(i)).copied().unwrap_or(*default))
            }
            Node::CurrentSyncEventId { source_state } => {
                let track = self.sync(*source_state);
                let time = track.time(self.times[*source_state].current);
                Val::Id(track.event(time.event).id.clone())
            }
            Node::IdEventCondition { rules: r, ids, .. } => {
                let anim = r & (rules::SEARCH_BOTH | rules::SEARCH_ONLY_ANIM_EVENTS) != 0;
                let graph = r & (rules::SEARCH_BOTH | rules::SEARCH_ONLY_GRAPH_EVENTS) != 0;
                let mut found = vec![false; ids.len()];
                for e in ctx.events.iter() {
                    if e.kind != Kind::Event || e.ignored || (r & rules::IGNORE_INACTIVE_EVENTS != 0 && !e.active) || (e.graph.is_none() && !anim) || (e.graph.is_some() && !graph) {
                        continue;
                    }
                    if let Some(i) = ids.iter().position(|i| **i == *e.id) {
                        if r & rules::OPERATOR_OR != 0 {
                            return Val::Bool(true);
                        }
                        found[i] = true;
                    }
                }
                Val::Bool(r & rules::OPERATOR_OR == 0 && found.iter().all(|&f| f))
            }
            Node::GraphEventCondition { rules: r, conditions, .. } => {
                let mut found = vec![false; conditions.len()];
                for e in ctx.events.iter() {
                    let Some(kind) = e.graph else { continue };
                    if e.ignored || (r & rules::IGNORE_INACTIVE_EVENTS != 0 && !e.active) {
                        continue;
                    }
                    let matching = |t: GraphEventType| match t {
                        GraphEventType::Entry => kind == GraphEvent::Entry,
                        GraphEventType::FullyInState => kind == GraphEvent::FullyInState,
                        GraphEventType::Exit => kind == GraphEvent::Exit,
                        GraphEventType::EntryAndFullyInState => matches!(kind, GraphEvent::Entry | GraphEvent::FullyInState),
                        GraphEventType::FullyInStateAndExit => matches!(kind, GraphEvent::FullyInState | GraphEvent::Exit),
                        GraphEventType::Any => true,
                    };
                    if let Some(i) = conditions.iter().position(|(id, t)| **id == *e.id && matching(*t)) {
                        if r & rules::OPERATOR_OR != 0 {
                            return Val::Bool(true);
                        }
                        found[i] = true;
                    }
                }
                Val::Bool(r & rules::OPERATOR_OR == 0 && found.iter().all(|&f| f))
            }
            Node::StateCompleted { source_state, duration_override, duration } => {
                let blend = self.value_or(*duration_override, ctx, *duration);
                let t = self.times[*source_state];
                Val::Bool(if t.duration == 0.0 {
                    true
                } else if blend.abs() < 1.0e-6 {
                    (t.current - 1.0).abs() < 1.0e-5 || t.current < t.previous
                } else {
                    t.current >= 1.0 - blend / t.duration
                })
            }
            Node::BoneMask(id) => {
                let rig = ctx.rig;
                Val::Mask(self.masks.entry(id.clone()).or_insert_with(|| Mask::build(id, rig).map(Arc::new)).clone())
            }
            _ => Val::Bool(false),
        }
    }

    // ---- lifecycle ------------------------------------------------------------------------

    fn copy_time(&mut self, to: usize, from: usize) {
        self.times[to] = self.times[from];
    }

    /// Whether a pose node can give a pose (`IsValid`).
    fn valid(&mut self, idx: usize, ctx: &mut Ctx) -> bool {
        match &self.graph.nodes[idx] {
            Node::Clip { slot, .. } | Node::AnimationPose { slot, .. } => {
                let g = self.graph.clone();
                g.resource(*slot).is_some_and(|path| ctx.lib.clip(ctx.vpk, path, &ctx.rig.arms.id).is_some())
            }
            Node::Unsupported(_) => false,
            _ => true,
        }
    }

    fn initialize(&mut self, idx: usize, ctx: &mut Ctx, at: SyncTime) {
        let g = self.graph.clone();
        self.times[idx] = Time::default();
        match &g.nodes[idx] {
            Node::Clip { slot, speed, start_sync_event_offset, .. } => {
                let clip = g.resource(*slot).and_then(|path| ctx.lib.clip(ctx.vpk, path, &ctx.rig.arms.id));
                let sync = clip.as_ref().filter(|_| *start_sync_event_offset != 0).map(|c| SyncTrack::from_clip(&c.clip, *start_sync_event_offset));
                if let Some(c) = &clip {
                    let p = sync.as_ref().unwrap_or(&c.sync).percentage(at);
                    self.times[idx] = Time { duration: if *speed > 0.0 { c.clip.duration / speed } else { c.clip.duration }, current: p, previous: p };
                }
                self.states[idx] = State::Clip { clip, sync, first: true, reverse: false };
            }
            Node::AnimationPose { slot, .. } => {
                let clip = g.resource(*slot).and_then(|path| ctx.lib.clip(ctx.vpk, path, &ctx.rig.arms.id));
                self.times[idx] = Time { duration: 0.0, current: 1.0, previous: 1.0 };
                self.states[idx] = State::Pose { clip };
            }
            Node::Selector { options, conditions } => {
                let picked = options.iter().zip(conditions).find(|&(_, &c)| self.value(c, ctx).bool()).map(|(&o, _)| o);
                self.select(idx, picked, ctx, at);
            }
            Node::ParameterizedSelector { options, weights, parameter, ignore_invalid } => {
                let mut pool: Vec<usize> = Vec::new();
                for (i, &o) in options.iter().enumerate() {
                    if *ignore_invalid && !self.valid(o, ctx) {
                        continue;
                    }
                    let w = weights.as_ref().map_or(1, |w| w.get(i).copied().unwrap_or(0));
                    pool.extend(std::iter::repeat_n(o, w as usize));
                }
                let seed = self.value(*parameter, ctx).float().abs().floor() as usize;
                let picked = (!pool.is_empty()).then(|| pool[seed % pool.len()]);
                self.select(idx, picked, ctx, at);
            }
            Node::Blend1D { sources, .. } => {
                for &s in sources {
                    self.initialize(s, ctx, at);
                }
                self.states[idx] = State::Blend { weight: 0.0, sources: (None, None), sync: DEFAULT_TRACK.clone(), update: u32::MAX };
                self.evaluate_blend(idx, ctx);
                let p = self.sync(idx).percentage(at);
                self.times[idx].current = p;
                self.times[idx].previous = p;
            }
            Node::LayerBlend { base, layers } => {
                self.initialize(*base, ctx, at);
                self.times[idx] = Time { previous: 0.0, ..self.times[*base] };
                for l in layers {
                    self.initialize(l.input, ctx, if l.synchronized { at } else { SyncTime::default() });
                }
            }
            Node::Scale { child, .. } | Node::SpeedScale { child, .. } | Node::SnapWeapon { child, .. } => {
                self.initialize(*child, ctx, at);
                self.copy_time(idx, *child);
            }
            Node::IdSelector { options, ids, parameter, fallback, ignore_invalid } => {
                let id = self.value(*parameter, ctx).id();
                let mut picked = None;
                for (&o, option_id) in options.iter().zip(ids) {
                    if **option_id == *id && (!*ignore_invalid || self.valid(o, ctx)) {
                        picked = Some(o);
                        break;
                    }
                }
                self.select(idx, picked.or(*fallback), ctx, at);
            }
            Node::TwoBoneIk { child, enabled, .. } | Node::ChainLookat { child, enabled, .. } => {
                self.initialize(*child, ctx, at);
                self.copy_time(idx, *child);
                let on = enabled.is_none_or(|e| self.value(e, ctx).bool());
                self.states[idx] = State::Ik { weight: if on { 1.0 } else { 0.0 } };
            }
            Node::ReferencedGraph { graph, fallback } => {
                let instance = graph.and_then(|gi| {
                    if self.referenced.get(gi)?.is_none() {
                        let path = g.resource(g.referenced_graphs.get(gi).copied())?;
                        let child = ctx.lib.graph(ctx.vpk, path)?;
                        self.referenced[gi] = Some(Instance::new(child));
                    }
                    Some(gi)
                });
                match instance {
                    Some(gi) => {
                        if let Some(mut child) = self.referenced[gi].take() {
                            self.reflect(&mut child, ctx);
                            let root = child.graph.root;
                            child.initialize(root, ctx, at);
                            self.times[idx] = Time { previous: child.times[root].current, ..child.times[root] };
                            self.referenced[gi] = Some(child);
                        }
                    }
                    None => {
                        if let Some(f) = *fallback {
                            self.initialize(f, ctx, at);
                            self.copy_time(idx, f);
                        }
                    }
                }
            }
            Node::StateMachine { states, default } => {
                let picked = states.iter().position(|s| s.entry_condition.is_some_and(|c| self.value(c, ctx).bool())).unwrap_or(*default).min(states.len().saturating_sub(1));
                self.states[idx] = State::Machine { active: picked, transition: None };
                if let Some(s) = states.get(picked) {
                    log::trace!("CS2 graph {}: enters {}", g.variation, self.path(s.state));
                    self.initialize(s.state, ctx, at);
                    self.copy_time(idx, s.state);
                }
            }
            Node::State { child, .. } => {
                let empty = ctx.empty();
                self.states[idx] = State::Entered { elapsed: 0.0, first: true, phase: Phase::None, events: empty };
                if let Some(c) = *child {
                    self.initialize(c, ctx, at);
                    self.copy_time(idx, c);
                }
            }
            Node::Transition { duration, duration_override, .. } => {
                let duration = match *duration_override {
                    Some(o) => self.value(o, ctx).float().clamp(0.0, 10.0),
                    None => *duration,
                };
                self.states[idx] = State::Transition(Box::new(TransitionState {
                    progress: 0.0,
                    duration,
                    weight: 0.0,
                    offset: 0.0,
                    blended_duration: 0.0,
                    sync: DEFAULT_TRACK.clone(),
                    source: None,
                    last_source: None,
                }));
            }
            _ => self.states[idx] = State::None,
        }
    }

    fn select(&mut self, idx: usize, picked: Option<usize>, ctx: &mut Ctx, at: SyncTime) {
        let mut selected = picked;
        if let Some(s) = picked {
            self.initialize(s, ctx, at);
            if self.valid(s, ctx) {
                self.copy_time(idx, s);
            } else {
                self.shutdown(s, ctx);
                selected = None;
            }
        }
        self.states[idx] = State::Selector { selected };
    }

    fn shutdown(&mut self, idx: usize, ctx: &mut Ctx) {
        let g = self.graph.clone();
        match (&g.nodes[idx], std::mem::replace(&mut self.states[idx], State::None)) {
            (_, State::Selector { selected: Some(s) }) => self.shutdown(s, ctx),
            (Node::StateMachine { states, .. }, State::Machine { active, transition }) => {
                if let Some(t) = transition {
                    self.shutdown(t, ctx);
                }
                if let Some(s) = states.get(active) {
                    self.shutdown(s.state, ctx);
                }
            }
            (Node::State { child: Some(c), .. }, _) => self.shutdown(*c, ctx),
            (Node::Transition { target, .. }, State::Transition(t)) => {
                self.set_phase(*target, Phase::None);
                if let Some(Source::Node(s)) = t.source {
                    self.shutdown_source(s, ctx);
                }
            }
            (Node::Blend1D { sources, .. }, _) => {
                for &s in sources {
                    self.shutdown(s, ctx);
                }
            }
            (Node::LayerBlend { base, layers }, _) => {
                self.shutdown(*base, ctx);
                for l in layers {
                    self.shutdown(l.input, ctx);
                }
            }
            (Node::Scale { child, .. } | Node::SpeedScale { child, .. } | Node::TwoBoneIk { child, .. } | Node::ChainLookat { child, .. } | Node::SnapWeapon { child, .. }, _) => self.shutdown(*child, ctx),
            (Node::ReferencedGraph { graph: Some(gi), fallback }, _) => match self.referenced.get_mut(*gi).and_then(Option::as_mut) {
                Some(child) => {
                    let root = child.graph.root;
                    child.shutdown(root, ctx);
                }
                None => {
                    if let Some(f) = *fallback {
                        self.shutdown(f, ctx);
                    }
                }
            },
            _ => {}
        }
    }

    /// A transition's source shut down: a source transition takes its own target state down
    /// with it.
    fn shutdown_source(&mut self, source: usize, ctx: &mut Ctx) {
        if let Node::Transition { target, .. } = self.graph.nodes[source] {
            self.shutdown(source, ctx);
            self.shutdown(target, ctx);
        } else {
            self.shutdown(source, ctx);
        }
    }

    // ---- update ---------------------------------------------------------------------------

    /// How far in node `idx` is, stepped on: over `blend_time` seconds in while `enabled` (or
    /// nothing says), out while not.
    fn eased(&mut self, idx: usize, ctx: &mut Ctx, enabled: Option<usize>, blend_time: f32) -> f32 {
        let on = enabled.is_none_or(|e| self.value(e, ctx).bool());
        let step = if blend_time > 0.0 { ctx.dt / blend_time } else { 1.0 };
        let State::Ik { weight } = &mut self.states[idx] else { return 0.0 };
        *weight = if on { (*weight + step).min(1.0) } else { (*weight - step).max(0.0) };
        *weight
    }

    fn update(&mut self, idx: usize, ctx: &mut Ctx, range: Option<SyncRange>) -> PoseOut {
        let g = self.graph.clone();
        match &g.nodes[idx] {
            Node::Clip { .. } => self.update_clip(idx, ctx, range),
            Node::AnimationPose { time, remap, user_time, frames, .. } => {
                let empty = ctx.empty();
                let State::Pose { clip: Some(clip) } = &self.states[idx] else { return PoseOut { pose: None, events: empty } };
                let clip = clip.clone();
                let p = if clip.single_frame() {
                    0.0
                } else {
                    let mut v = time.map_or(*user_time, |t| self.value(t, ctx).float());
                    if let Some((lo, hi)) = remap {
                        v = if hi > lo { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
                    }
                    if *frames {
                        v /= (clip.clip.frames.max(2) - 1) as f32;
                    }
                    v.clamp(0.0, 1.0)
                };
                self.times[idx].current = p;
                self.times[idx].previous = p;
                PoseOut { pose: Some(ctx.rig.sample(&clip.clip, p * clip.clip.duration)), events: empty }
            }
            Node::Selector { .. } | Node::ParameterizedSelector { .. } | Node::IdSelector { .. } => {
                let State::Selector { selected: Some(s) } = self.states[idx] else { return PoseOut { pose: None, events: ctx.empty() } };
                let out = self.update(s, ctx, range);
                self.copy_time(idx, s);
                out
            }
            Node::Blend1D { looping, .. } => self.update_blend(idx, ctx, range, *looping),
            Node::LayerBlend { base, layers } => self.update_layers(idx, ctx, range, *base, layers),
            Node::Scale { child, mask, enable } => {
                let mut out = self.update(*child, ctx, range);
                self.copy_time(idx, *child);
                let enabled = enable.is_none_or(|e| self.value(e, ctx).bool());
                if enabled
                    && let (Some(pose), Some(mask)) = (out.pose.as_mut(), self.value(*mask, ctx).mask())
                {
                    scale_pose(pose, &mask);
                }
                out
            }
            Node::SpeedScale { child, input, default } => {
                let dt = ctx.dt;
                if range.is_none() {
                    ctx.dt *= self.value_or(*input, ctx, *default).max(0.0);
                }
                let out = self.update(*child, ctx, range);
                ctx.dt = dt;
                self.copy_time(idx, *child);
                out
            }
            Node::SnapWeapon { child, flashed, category, weapon_type } => {
                let mut out = self.update(*child, ctx, range);
                self.copy_time(idx, *child);
                // `CNmSnapWeaponNode::Update` (client.dll `sub_1807086D0`): the left hand reaches
                // the weapon unless the player is flashed, an event of the update turns the hand
                // IK off, or the weapon is a grenade, the health shot or a knife other than the
                // Shadow Daggers; the Molotov's and the Shadow Daggers' own placing of their
                // second part (`lighter`, `weapon_l`) is left out [INFERENCE: not decompiled].
                let off_events = ctx.events.iter().any(|e| e.kind == Kind::Event && e.graph.is_none() && matches!(&*e.id, "WPN_DISABLE_LEFT_HAND_IK" | "WPN_DISABLE_HAND_IK"));
                let kind = weapon_type.map(|n| self.value(n, ctx).id()).unwrap_or_else(|| EMPTY.clone());
                let group = category.map(|n| self.value(n, ctx).id()).unwrap_or_else(|| EMPTY.clone());
                let mut left_hand = !(flashed.is_some_and(|n| self.value(n, ctx).float() > 0.0) || off_events);
                left_hand &= &*group != "weapon_category_grenade" && &*kind != "weapon_healthshot";
                left_hand &= &*group != "weapon_category_knife" || &*kind == "weapon_knife_push";
                let own = !matches!(&*kind, "weapon_molotov" | "weapon_knife_push");
                if let Some(pose) = out.pose.as_mut() {
                    rig::snap_weapon(&ctx.rig.arms, &mut pose.arms, left_hand && own);
                }
                out
            }
            Node::ReferencePose => PoseOut { pose: Some(ctx.rig.reference()), events: ctx.empty() },
            Node::TwoBoneIk { child, effector, target, enabled, blend_time } => {
                let mut out = self.update(*child, ctx, range);
                self.copy_time(idx, *child);
                let weight = self.eased(idx, ctx, *enabled, *blend_time);
                if weight > 0.0
                    && let (Some(pose), Some(bone)) = (out.pose.as_mut(), self.value(*target, ctx).target())
                    && let (Some(e), Some(t)) = (ctx.rig.arms.bone(effector), ctx.rig.arms.bone(&bone))
                {
                    rig::two_bone_ik(&ctx.rig.arms, &mut pose.arms, e, t, weight);
                }
                out
            }
            Node::ChainLookat { child, effector, forward, target, enabled, blend_time, shares } => {
                let mut out = self.update(*child, ctx, range);
                self.copy_time(idx, *child);
                let weight = self.eased(idx, ctx, *enabled, *blend_time);
                if weight > 0.0
                    && let (Some(pose), Some(bone)) = (out.pose.as_mut(), ctx.rig.arms.bone(effector))
                {
                    let target = self.value(*target, ctx).vector();
                    rig::chain_lookat(&ctx.rig.arms, &mut pose.arms, bone, Vec3::from(*forward), target, shares, weight);
                }
                out
            }
            Node::ReferencedGraph { graph, fallback } => match graph.and_then(|gi| Some((gi, self.referenced.get_mut(gi)?.take()?))) {
                Some((gi, mut child)) => {
                    self.reflect(&mut child, ctx);
                    let root = child.graph.root;
                    let out = child.update(root, ctx, range);
                    self.times[idx] = child.times[root];
                    self.referenced[gi] = Some(child);
                    out
                }
                None => match *fallback {
                    Some(f) => {
                        let out = self.update(f, ctx, range);
                        self.copy_time(idx, f);
                        out
                    }
                    None => PoseOut { pose: None, events: ctx.empty() },
                },
            },
            Node::StateMachine { .. } => self.update_machine(idx, ctx, range),
            Node::State { .. } => self.update_state(idx, ctx, range),
            Node::Transition { .. } => self.update_transition(idx, ctx, range),
            _ => PoseOut { pose: None, events: ctx.empty() },
        }
    }

    fn update_clip(&mut self, idx: usize, ctx: &mut Ctx, range: Option<SyncRange>) -> PoseOut {
        let g = self.graph.clone();
        let empty = ctx.empty();
        let Node::Clip { looping, reset_time, reverse: reverse_node, graph_events, .. } = &g.nodes[idx] else { return PoseOut { pose: None, events: empty } };
        let (looping, reset_time, reverse_node) = (*looping, *reset_time, *reverse_node);
        let State::Clip { clip: Some(clip), sync, first, reverse } = &self.states[idx] else { return PoseOut { pose: None, events: empty } };
        let (clip, mut first, mut reverse) = (clip.clone(), *first, *reverse);
        let track = sync.clone().unwrap_or_else(|| clip.sync.clone());
        let mut t = self.times[idx];
        let mut looped = false;
        match range {
            Some(r) => {
                if clip.single_frame() {
                    t.previous = 1.0;
                    t.current = 1.0;
                } else {
                    t.previous = track.percentage(r.start);
                    t.current = track.percentage(r.end);
                    looped = t.current < t.previous;
                }
            }
            None => {
                if let Some(n) = reverse_node
                    && self.value(n, ctx).bool() != reverse
                {
                    reverse = !reverse;
                    t.current = 1.0 - t.current;
                    if t.current == 1.0 {
                        t.current = 0.0;
                    }
                }
                if reset_time.is_some_and(|n| self.value(n, ctx).bool()) {
                    t.previous = 0.0;
                    t.current = 0.0;
                }
                if clip.single_frame() {
                    t.previous = if first { 0.0 } else { 1.0 };
                    t.current = 1.0;
                } else {
                    let delta = if t.duration > 0.0 { ctx.dt / t.duration } else { 0.0 };
                    t.previous = t.current;
                    if looping {
                        t.current += delta;
                        if t.current > 1.0 {
                            t.current = normalized(t.current);
                            looped = true;
                        }
                    } else {
                        t.current = (t.current + delta).clamp(0.0, 1.0);
                    }
                }
            }
        }
        self.times[idx] = t;
        let (from, to) = if reverse { (1.0 - t.current, 1.0 - t.previous) } else { (t.previous, t.current) };
        let start = ctx.events.len();
        if looped {
            self.sample_clip_events(ctx, &clip, from, 1.0);
            self.sample_clip_events(ctx, &clip, 0.0, to);
            // An event sampled on both sides of the loop counts once.
            let mut i = start;
            while i < ctx.events.len() {
                if ctx.events[start..i].iter().any(|e| e.id == ctx.events[i].id && e.graph == ctx.events[i].graph) {
                    ctx.events.remove(i);
                } else {
                    i += 1;
                }
            }
        } else {
            self.sample_clip_events(ctx, &clip, from, to);
        }
        for (name, at) in &clip.sounds {
            if sound_passed(*at, (from, to), looped) {
                ctx.events.push(Sampled { id: name.clone(), graph: None, kind: Kind::Sound, active: ctx.active, ignored: false, weight: 1.0, through: 1.0 });
            }
        }
        for (name, attribute) in &clip.attributes {
            if let Some(value) = attribute.at(to) {
                ctx.events.push(Sampled { id: name.clone(), graph: None, kind: Kind::Attribute(value), active: ctx.active, ignored: false, weight: 1.0, through: 1.0 });
            }
        }
        for id in graph_events {
            ctx.graph_event(id, GraphEvent::Generic);
        }
        first = false;
        if let State::Clip { first: f, reverse: r, .. } = &mut self.states[idx] {
            *f = first;
            *r = reverse;
        }
        let sample = if reverse { 1.0 - t.current } else { t.current };
        PoseOut { pose: Some(ctx.rig.sample(&clip.clip, sample * clip.clip.duration)), events: (start, ctx.events.len()) }
    }

    fn sample_clip_events(&self, ctx: &mut Ctx, clip: &GraphClip, from: f32, to: f32) {
        let trailing = to == 1.0;
        for (id, start, end) in &clip.events {
            if *start > to {
                break;
            }
            if from <= *end && *start <= to && (trailing || *start != to) {
                let through = if end > start { ((to - start) / (end - start)).clamp(0.0, 1.0) } else { 1.0 };
                ctx.events.push(Sampled { id: id.clone(), graph: None, kind: Kind::Event, active: ctx.active, ignored: false, weight: 1.0, through });
            }
        }
    }

    fn evaluate_blend(&mut self, idx: usize, ctx: &mut Ctx) {
        let g = self.graph.clone();
        let Node::Blend1D { sources, parameter, ranges, range, .. } = &g.nodes[idx] else { return };
        if let State::Blend { update, .. } = &self.states[idx]
            && *update == ctx.update
        {
            return;
        }
        let v = self.value(*parameter, ctx).float().clamp(range.0.min(range.1), range.0.max(range.1));
        let (picked, mut w) = ranges.iter().find(|r| v >= r.min && v <= r.max).map_or((None, 0.0), |r| (Some(r), if r.max > r.min { (v - r.min) / (r.max - r.min) } else { 0.0 }));
        let Some(r) = picked else {
            self.states[idx] = State::Blend { weight: 0.0, sources: (None, None), sync: DEFAULT_TRACK.clone(), update: ctx.update };
            return;
        };
        let (a, b) = (sources.get(r.input0).copied(), sources.get(r.input1).copied());
        let pair = if w.abs() < 1.0e-5 {
            (a, None)
        } else if (w - 1.0).abs() < 1.0e-5 {
            w = 1.0;
            (b, None)
        } else {
            (a, b)
        };
        let (sync, duration) = match pair {
            (Some(s0), Some(s1)) => {
                let (t0, t1) = (self.sync(s0), self.sync(s1));
                let blended = SyncTrack::blend(t0, t1, w);
                let d = synchronized_duration(self.times[s0].duration, self.times[s1].duration, t0.len(), t1.len(), blended.len(), w);
                (blended, d)
            }
            (Some(s0), None) => (self.sync(s0).clone(), self.times[s0].duration),
            _ => (DEFAULT_TRACK.clone(), 0.0),
        };
        self.times[idx].duration = duration;
        self.states[idx] = State::Blend { weight: w, sources: pair, sync, update: ctx.update };
    }

    fn update_blend(&mut self, idx: usize, ctx: &mut Ctx, range: Option<SyncRange>, looping: bool) -> PoseOut {
        self.evaluate_blend(idx, ctx);
        let State::Blend { weight, sources, .. } = &self.states[idx] else { return PoseOut { pose: None, events: ctx.empty() } };
        let (w, (s0, s1)) = (*weight, *sources);
        let range = range.unwrap_or_else(|| {
            let t = self.times[idx];
            let delta = if t.duration > 0.0 { ctx.dt / t.duration } else { 0.0 };
            let track = self.sync(idx);
            SyncRange { start: track.time(t.current), end: track.time(clamp_percentage(t.current + delta, looping)) }
        });
        let out = match (s0, s1) {
            (Some(a), None) => self.update(a, ctx, Some(range)),
            (Some(a), Some(b)) => {
                let o0 = self.update(a, ctx, Some(range));
                let o1 = self.update(b, ctx, Some(range));
                let events = ctx.blend_events(o0.events, o1.events, w);
                let reference = ctx.reference();
                let (p0, p1) = (o0.pose.unwrap_or_else(|| reference.clone()), o1.pose.unwrap_or(reference));
                PoseOut { pose: Some(blend_pose(&p0, &p1, w, None)), events }
            }
            _ => PoseOut { pose: None, events: ctx.empty() },
        };
        let track = self.sync(idx);
        let (previous, current) = (track.percentage(range.start), track.percentage(range.end));
        self.times[idx].previous = previous;
        self.times[idx].current = current;
        out
    }

    fn update_layers(&mut self, idx: usize, ctx: &mut Ctx, range: Option<SyncRange>, base: usize, layers: &[cs2_assets::nmgraph::Layer]) -> PoseOut {
        let previous_time = self.times[base].current;
        let mut out = self.update(base, ctx, range);
        self.times[idx] = Time { previous: if range.is_some() { self.times[base].previous } else { previous_time }, ..self.times[base] };
        let mut pose = out.pose.take().unwrap_or_else(|| ctx.reference());
        let base_track = self.sync(base);
        let base_range = SyncRange { start: base_track.time(self.times[base].previous), end: base_track.time(self.times[base].current) };
        let outer = ctx.layer.take();
        for l in layers {
            let mut layer = LayerCtx::new(l.mode == LayerMode::Additive);
            if !l.state_machine_layer {
                if let Some(w) = l.weight {
                    ctx.layer = Some(layer.clone());
                    layer.weight = self.value(w, ctx).float().clamp(0.0, 1.0);
                }
                if let Some(m) = l.bone_mask {
                    layer.mask = self.value(m, ctx).mask().map(|m| (*m).clone());
                }
            }
            ctx.layer = Some(layer);
            let weight_now = ctx.layer.as_ref().map_or(0.0, |l| l.weight);
            let result = if l.state_machine_layer || weight_now > 0.0 {
                Some(self.update(l.input, ctx, if l.synchronized { Some(base_range) } else { None }))
            } else {
                None
            };
            let layer = ctx.layer.take().unwrap_or_else(|| LayerCtx::new(false));
            if let Some(result) = result {
                if let Some(layer_pose) = &result.pose
                    && layer.weight > LAYER_EPSILON
                {
                    pose = match l.mode {
                        LayerMode::Overlay => blend_pose(&pose, layer_pose, layer.weight, layer.mask.as_ref()),
                        LayerMode::Additive => add_pose(&pose, layer_pose, layer.weight, layer.mask.as_ref()),
                    };
                } else if result.pose.is_some() {
                    for e in &mut ctx.events[result.events.0..result.events.1] {
                        e.ignored = true;
                    }
                }
                if result.events.1 > result.events.0 {
                    for e in &mut ctx.events[result.events.0..result.events.1] {
                        e.weight *= layer.weight;
                        if l.ignore_events {
                            e.ignored = true;
                        }
                    }
                    out.events = if out.events.1 > out.events.0 { (out.events.0, result.events.1) } else { result.events };
                }
            }
        }
        ctx.layer = outer;
        out.pose = Some(pose);
        out
    }

    fn update_machine(&mut self, idx: usize, ctx: &mut Ctx, range: Option<SyncRange>) -> PoseOut {
        let g = self.graph.clone();
        let Node::StateMachine { states, .. } = &g.nodes[idx] else { return PoseOut { pose: None, events: ctx.empty() } };
        let State::Machine { active, transition } = self.states[idx] else { return PoseOut { pose: None, events: ctx.empty() } };
        let mut transition = transition;
        if let Some(t) = transition
            && self.transition_complete(t, ctx.dt)
        {
            self.shutdown(t, ctx);
            transition = None;
        }
        let Some(info) = states.get(active) else { return PoseOut { pose: None, events: ctx.empty() } };
        let playing = transition.unwrap_or(info.state);
        let mut out = self.update(playing, ctx, range);
        self.copy_time(idx, playing);
        let mut active = active;
        if ctx.active {
            let picked = info.transitions.iter().find(|t| (t.can_be_forced || self.phase(states.get(t.target_state).map_or(0, |s| s.state)) == Phase::None) && self.value(t.condition, ctx).bool());
            if let Some(t) = picked
                && let Some(target) = states.get(t.target_state)
            {
                if let Some(current) = transition {
                    self.notify_new_transition(current, target.state, ctx);
                }
                self.initialize(t.transition, ctx, SyncTime::default());
                let source = Source::Node(transition.unwrap_or(info.state));
                out = self.start_transition(t.transition, ctx, source, out, range);
                log::trace!("CS2 graph {}: {} → {}", g.variation, self.path(info.state), self.path(target.state));
                transition = Some(t.transition);
                active = t.target_state;
                self.copy_time(idx, target.state);
            }
        }
        self.states[idx] = State::Machine { active, transition };
        out
    }

    fn transition_complete(&self, t: usize, dt: f32) -> bool {
        let State::Transition(s) = &self.states[t] else { return true };
        s.duration <= 0.0 || s.progress + dt / s.duration >= 1.0
    }

    /// `NotifyNewTransitionStarting`: a transition going back to a state its source is (or is
    /// heading to) drops that source, keeping its last pose.
    fn notify_new_transition(&mut self, t: usize, target_state: usize, ctx: &mut Ctx) {
        let source = match &self.states[t] {
            State::Transition(s) => match s.source {
                Some(Source::Node(n)) => n,
                _ => return,
            },
            _ => return,
        };
        let drops = match self.graph.nodes[source] {
            Node::Transition { target, .. } if target != target_state => {
                self.notify_new_transition(source, target_state, ctx);
                return;
            }
            Node::Transition { .. } => true,
            _ => source == target_state,
        };
        if drops {
            if let State::Transition(s) = &mut self.states[t] {
                s.source = Some(Source::Cached(s.last_source.take()));
            }
            self.shutdown_source(source, ctx);
        }
    }

    /// `StartTransitionOut` of a transition's source: a state marks itself (and its events) as
    /// leaving; a transition's target does.
    fn start_transition_out(&mut self, source: usize, ctx: &mut Ctx, instant: bool) {
        let state = match self.graph.nodes[source] {
            Node::Transition { target, .. } => target,
            _ => source,
        };
        self.set_phase(state, Phase::Out);
        if let State::Entered { events, .. } = self.states[state] {
            let n = ctx.events.len();
            for e in &mut ctx.events[events.0.min(n)..events.1.min(n)] {
                e.active = false;
            }
        }
        if instant {
            let active = std::mem::replace(&mut ctx.active, false);
            self.sample_state_events(state, ctx);
            ctx.active = active;
        }
    }

    fn start_transition(&mut self, idx: usize, ctx: &mut Ctx, source: Source, source_out: PoseOut, range: Option<SyncRange>) -> PoseOut {
        let g = self.graph.clone();
        let Node::Transition { target, time_offset, time_offset_override, options, target_sync_id, .. } = &g.nodes[idx] else { return source_out };
        let (target, options) = (*target, *options);
        let Source::Node(source_node) = source else { return source_out };
        let mut duration = if let State::Transition(s) = &self.states[idx] { s.duration } else { 0.0 };
        let instant = duration == 0.0;
        let source_time = self.times[source_node];
        let mut offset = 0.0;
        let synchronized = options & opt::SYNCHRONIZED != 0 || range.is_some();
        let target_range;
        let target_out = if synchronized {
            let track = self.sync(source_node).clone();
            let source_range = SyncRange { start: track.time(source_time.previous), end: track.time(source_time.current) };
            if options & opt::CLAMP_DURATION != 0 && source_time.duration > 0.0 {
                let end = track.percentage(SyncTime { event: track.len() - 1, through: 1.0 });
                let now = track.percentage(source_range.start);
                let left = if end > now { end - now } else { 1.0 - (now - end) };
                duration = duration.min(source_time.duration * left);
            }
            if range.is_none() {
                offset = time_offset_override.map_or(*time_offset, |o| self.value(o, ctx).float()).floor();
            }
            let shift = offset as i32;
            let r = SyncRange { start: SyncTime { event: source_range.start.event + shift, ..source_range.start }, end: SyncTime { event: source_range.end.event + shift, ..source_range.end } };
            target_range = Some(r);
            self.start_transition_out(source_node, ctx, instant);
            self.initialize(target, ctx, r.start);
            self.set_phase(target, Phase::In);
            self.update(target, ctx, Some(r))
        } else {
            target_range = None;
            offset = time_offset_override.map_or(*time_offset, |o| self.value(o, ctx).float());
            if options & opt::CLAMP_DURATION != 0 && source_time.duration > 0.0 {
                duration = duration.min((1.0 - source_time.current) * source_time.duration);
            }
            let match_time = options & opt::MATCH_SOURCE_TIME != 0;
            if match_time || offset.abs() > 1.0e-6 {
                let mut start = SyncTime::default();
                if options & (opt::MATCH_TIME_IN_SECONDS | opt::OFFSET_TIME_IN_SECONDS) != 0 {
                    let seconds = if options & opt::MATCH_TIME_IN_SECONDS != 0 { source_time.duration * source_time.current } else { 0.0 } + offset;
                    offset = 0.0;
                    self.initialize(target, ctx, SyncTime::default());
                    let target_duration = self.times[target].duration;
                    let p = if target_duration == 0.0 { 0.0 } else { (seconds / target_duration).clamp(0.0, 1.0) };
                    start = self.sync(target).time(p);
                    self.shutdown(target, ctx);
                } else {
                    if match_time {
                        let track = self.sync(source_node).clone();
                        let from = track.time(source_time.current);
                        if options & opt::MATCH_SYNC_EVENT_INDEX != 0 {
                            start.event = from.event;
                        } else if options & opt::MATCH_SYNC_EVENT_ID != 0 {
                            let id = match *target_sync_id {
                                Some(n) => self.value(n, ctx).id(),
                                None => track.event(from.event).id.clone(),
                            };
                            if !id.is_empty() {
                                self.initialize(target, ctx, start);
                                let target_track = self.sync(target);
                                start.event = if options & opt::PREFER_CLOSEST_SYNC_EVENT_ID != 0 { target_track.closest_index_for_id(from, &id) } else { target_track.index_for_id(&id) };
                                self.shutdown(target, ctx);
                            }
                        }
                        if options & opt::MATCH_SYNC_EVENT_PERCENTAGE != 0 {
                            start.through = from.through;
                        }
                    }
                    let shifted = start.to_float() + offset;
                    start = SyncTime { event: shifted.trunc() as i32, through: shifted.fract().abs() };
                }
                self.start_transition_out(source_node, ctx, instant);
                self.initialize(target, ctx, start);
                self.set_phase(target, Phase::In);
                let dt = std::mem::replace(&mut ctx.dt, 0.0);
                let out = self.update(target, ctx, None);
                ctx.dt = dt;
                out
            } else {
                self.start_transition_out(source_node, ctx, instant);
                self.initialize(target, ctx, SyncTime::default());
                self.set_phase(target, Phase::In);
                self.update(target, ctx, None)
            }
        };
        let source_pose = source_out.pose.clone();
        let mut source_events = source_out.events;
        let mut kept_source = Some(Source::Node(source_node));
        if instant {
            self.shutdown_source(source_node, ctx);
            kept_source = None;
            source_events = (source_events.1, source_events.1);
        }
        let target_time = self.times[target];
        let source_track = self.sync(source_node).clone();
        let target_track = self.sync(target).clone();
        let State::Transition(s) = &mut self.states[idx] else { return target_out };
        s.duration = duration;
        s.offset = offset;
        s.progress = 0.0;
        s.weight = 0.0;
        s.last_source = source_pose;
        let mut time = Time { duration: target_time.duration, current: 0.0, previous: 0.0 };
        if kept_source.is_none() {
            s.blended_duration = target_time.duration;
            s.sync = target_track;
        } else if let (true, Some(r)) = (synchronized, target_range) {
            s.sync = SyncTrack::blend(&source_track, &target_track, 0.0);
            s.blended_duration = synchronized_duration(source_time.duration, target_time.duration, source_track.len(), target_track.len(), s.sync.len(), 0.0);
            time.previous = s.sync.percentage(r.start);
            time.current = s.sync.percentage(r.end);
        } else {
            s.blended_duration = source_time.duration;
            s.sync = target_track;
        }
        s.source = kept_source;
        self.times[idx] = time;
        let events = ctx.blend_events(source_events, target_out.events, 0.0);
        let pose = match (instant, source_out.pose, target_out.pose) {
            (true, _, t) => t,
            (false, Some(s), Some(_)) => Some(s),
            (false, s, t) => s.or(t),
        };
        PoseOut { pose, events }
    }

    fn update_transition(&mut self, idx: usize, ctx: &mut Ctx, range: Option<SyncRange>) -> PoseOut {
        let g = self.graph.clone();
        let Node::Transition { target, options, easing, start_bone_mask, bone_mask_blend_in, .. } = &g.nodes[idx] else { return PoseOut { pose: None, events: ctx.empty() } };
        let target = *target;
        let State::Transition(s) = &self.states[idx] else { return PoseOut { pose: None, events: ctx.empty() } };
        let cached = !matches!(s.source, Some(Source::Node(_)));
        let mut source = match &s.source {
            Some(Source::Node(n)) => Some(*n),
            _ => None,
        };
        let synchronized_flag = options & opt::SYNCHRONIZED != 0;
        let (sync_update, update_range) = match range {
            Some(r) => (true, r),
            None if !cached && synchronized_flag => {
                let delta = if s.blended_duration > 0.0 { ctx.dt / s.blended_duration } else { 0.0 };
                let t = self.times[idx];
                (true, SyncRange { start: s.sync.time(t.current), end: s.sync.time(clamp_percentage(t.current + delta, true)) })
            }
            None => (false, SyncRange::default()),
        };
        // A source transition that has finished leaves its target as the source.
        if let Some(n) = source
            && let Node::Transition { target: source_target, .. } = g.nodes[n]
            && self.transition_complete(n, ctx.dt)
        {
            self.shutdown(n, ctx);
            self.set_phase(source_target, Phase::Out);
            source = Some(source_target);
            if let State::Transition(s) = &mut self.states[idx] {
                s.source = Some(Source::Node(source_target));
            }
        }
        let State::Transition(s) = &mut self.states[idx] else { return PoseOut { pose: None, events: ctx.empty() } };
        let step = if sync_update && options & opt::CLAMP_DURATION != 0 { s.sync.covered(update_range) } else { ctx.dt };
        s.progress = if s.duration > 0.0 { (s.progress + step / s.duration).clamp(0.0, 1.0) } else { 1.0 };
        s.weight = ease(*easing, s.progress).clamp(0.0, 1.0);
        let (weight, progress, offset) = (s.weight, s.progress, s.offset as i32);
        let cached_pose = match &s.source {
            Some(Source::Cached(p)) => p.clone(),
            _ => None,
        };
        let empty = ctx.empty();
        let source_out = match source {
            Some(n) => {
                let active = std::mem::replace(&mut ctx.active, false);
                let r = sync_update.then(|| {
                    let mut r = SyncRange { start: SyncTime { event: update_range.start.event - offset, ..update_range.start }, end: SyncTime { event: update_range.end.event - offset, ..update_range.end } };
                    if options & opt::CLAMP_DURATION != 0 && progress >= 1.0 {
                        r.end = SyncTime { event: r.start.event, through: 1.0 };
                    }
                    r
                });
                let out = self.update(n, ctx, r);
                ctx.active = active;
                out
            }
            None => PoseOut { pose: cached_pose, events: empty },
        };
        let source_layer = ctx.layer.clone();
        if let Some(l) = &source_layer {
            ctx.layer = Some(LayerCtx::new(l.additive));
        }
        let target_out = self.update(target, ctx, sync_update.then_some(update_range));
        if let Some(src) = source_layer {
            let tgt = ctx.layer.take().unwrap_or_else(|| LayerCtx::new(src.additive));
            let source_off = source.is_some_and(|n| self.is_off(n));
            let mask = match (src.mask, tgt.mask) {
                (Some(a), Some(b)) => Some(a.lerp(&b, weight)),
                (Some(a), None) if self.is_off(target) => Some(a),
                (Some(a), None) => Some(a.lerp(&Mask::full(), weight)),
                (None, Some(b)) if source_off => Some(b),
                (None, Some(b)) => Some(Mask::full().lerp(&b, weight)),
                (None, None) => None,
            };
            ctx.layer = Some(LayerCtx { weight: lerp(src.weight, tgt.weight, weight), mask, additive: src.additive });
        }
        // The pose: the source blended into the target (with a start mask: the masked bones
        // first, the rest after).
        let pose = match (source_out.pose.as_ref(), target_out.pose.as_ref()) {
            (Some(a), Some(b)) => match start_bone_mask.and_then(|m| self.value(m, ctx).mask()) {
                Some(mask) => {
                    let split = bone_mask_blend_in.clamp(1.0e-3, 1.0);
                    let (pose_weight, mask_weight) = if progress >= split { (1.0, if split < 1.0 { (progress - split) / (1.0 - split) } else { 1.0 }) } else { (progress / split, 0.0) };
                    let mask = mask.lerp(&Mask::full(), mask_weight);
                    Some(blend_pose(a, b, pose_weight, Some(&mask)))
                }
                None => Some(blend_pose(a, b, weight, None)),
            },
            (Some(a), None) => Some(a.clone()),
            (None, b) => b.cloned(),
        };
        let source_time = source.map(|n| self.times[n]);
        let target_time = self.times[target];
        let source_track = source.map(|n| self.sync(n).clone());
        let target_track = self.sync(target).clone();
        let events = ctx.blend_events(source_out.events, target_out.events, weight);
        let mut time = self.times[idx];
        let State::Transition(s) = &mut self.states[idx] else { return PoseOut { pose, events } };
        if source.is_some() {
            s.last_source = source_out.pose;
        }
        match (sync_update, source_time, source_track) {
            (true, Some(st), Some(track)) => {
                s.sync = SyncTrack::blend(&track, &target_track, weight);
                s.blended_duration = synchronized_duration(st.duration, target_time.duration, track.len(), target_track.len(), s.sync.len(), weight);
                time.previous = s.sync.percentage(update_range.start);
                time.current = s.sync.percentage(update_range.end);
            }
            (_, st, _) => {
                s.blended_duration = lerp(st.map_or(0.0, |t| t.duration), target_time.duration, weight);
                if s.blended_duration > 0.0 {
                    time.previous = time.current;
                    time.current = clamp_percentage(time.current + ctx.dt / s.blended_duration, true);
                } else {
                    time.previous = 1.0;
                    time.current = 1.0;
                }
            }
        }
        time.duration = target_time.duration;
        self.times[idx] = time;
        PoseOut { pose, events }
    }

    fn sample_state_events(&mut self, idx: usize, ctx: &mut Ctx) {
        let g = self.graph.clone();
        let Node::State { entry_events, execute_events, exit_events, timed_remaining, timed_elapsed, actual_elapsed_time, .. } = &g.nodes[idx] else { return };
        let State::Entered { elapsed, first, phase, .. } = self.states[idx] else { return };
        if first || (phase == Phase::In && ctx.active) {
            for id in entry_events {
                ctx.graph_event(id, GraphEvent::Entry);
            }
        } else if phase == Phase::None && ctx.active {
            for id in execute_events {
                ctx.graph_event(id, GraphEvent::FullyInState);
            }
        } else if phase == Phase::Out {
            for id in exit_events {
                ctx.graph_event(id, GraphEvent::Exit);
            }
        }
        let t = self.times[idx];
        let elapsed = if *actual_elapsed_time { elapsed } else { t.duration * t.current };
        let remaining = (1.0 - t.current) * t.duration;
        for (events, value) in [(timed_elapsed, elapsed), (timed_remaining, remaining)] {
            for e in events {
                let hit = match e.comparison {
                    TimeComparison::GreaterThanEqual => value >= e.seconds,
                    TimeComparison::LessThanEqual => value <= e.seconds,
                };
                if hit {
                    ctx.graph_event(&e.id, GraphEvent::Timed);
                }
            }
        }
        let end = ctx.events.len();
        if let State::Entered { events, .. } = &mut self.states[idx] {
            events.1 = end;
        }
    }

    fn update_state(&mut self, idx: usize, ctx: &mut Ctx, range: Option<SyncRange>) -> PoseOut {
        let g = self.graph.clone();
        let Node::State { child, layer_weight, layer_bone_mask, off, .. } = &g.nodes[idx] else { return PoseOut { pose: None, events: ctx.empty() } };
        if let State::Entered { elapsed, .. } = &mut self.states[idx] {
            *elapsed += ctx.dt;
        }
        let mut out = PoseOut { pose: None, events: ctx.empty() };
        if let Some(c) = *child {
            out = self.update(c, ctx, range);
            self.copy_time(idx, c);
        }
        if let State::Entered { events, .. } = &mut self.states[idx] {
            *events = out.events;
        }
        self.sample_state_events(idx, ctx);
        if let State::Entered { events, first, .. } = &mut self.states[idx] {
            out.events = *events;
            *first = false;
        }
        if ctx.layer.is_some() {
            if *off {
                if let Some(l) = ctx.layer.as_mut() {
                    l.weight = 0.0;
                }
            } else if let Some(w) = *layer_weight {
                let w = self.value(w, ctx).float().clamp(0.0, 1.0);
                if let Some(l) = ctx.layer.as_mut() {
                    l.weight *= w;
                }
            }
            if let Some(m) = *layer_bone_mask
                && let Some(mask) = self.value(m, ctx).mask()
                && let Some(l) = ctx.layer.as_mut()
            {
                l.mask = Some(match &l.mask {
                    Some(existing) => existing.combine(&mask),
                    None => (*mask).clone(),
                });
            }
        }
        out
    }

    /// The states and transitions playing under `idx`, for the logs: each state machine's
    /// active state (or `[source ⇒ target]` while it transitions), nested.
    fn describe(&self, idx: usize, out: &mut String) {
        match (&self.graph.nodes[idx], &self.states[idx]) {
            (Node::StateMachine { states, .. }, State::Machine { active, transition }) => {
                if let Some(t) = transition
                    && let State::Transition(s) = &self.states[*t]
                {
                    let source = match &s.source {
                        Some(Source::Node(n)) => self.path(*n).rsplit('/').next().unwrap_or("?").to_owned(),
                        Some(Source::Cached(Some(_))) => "cached".to_owned(),
                        Some(Source::Cached(None)) => "cached nothing".to_owned(),
                        None => "none".to_owned(),
                    };
                    out.push_str(&format!(" [{source} ⇒ {:.2}]", s.progress));
                }
                if let Some(s) = states.get(*active) {
                    out.push_str(&format!(" {}", self.path(s.state)));
                    self.describe(s.state, out);
                }
            }
            (Node::State { child: Some(c), .. }, _)
            | (Node::Scale { child: c, .. } | Node::SpeedScale { child: c, .. } | Node::TwoBoneIk { child: c, .. } | Node::ChainLookat { child: c, .. } | Node::SnapWeapon { child: c, .. }, _) => self.describe(*c, out),
            (Node::LayerBlend { base, .. }, _) => self.describe(*base, out),
            (_, State::Selector { selected: Some(s) }) => self.describe(*s, out),
            (Node::ReferencedGraph { graph: Some(g), .. }, _) => {
                if let Some(child) = self.referenced.get(*g).and_then(Option::as_ref) {
                    child.describe(child.graph.root, out);
                }
            }
            _ => {}
        }
    }
}

/// A view model's graph playing: the root graph with the weapon's graphs it references, the
/// events of the last update and a running update count.
#[derive(Clone)]
pub struct Player {
    root: Instance,
    started: bool,
    update: u32,
    events: Vec<Sampled>,
}

impl Player {
    pub fn new(graph: Arc<Graph>) -> Self {
        Self { root: Instance::new(graph), started: false, update: 0, events: Vec::new() }
    }

    /// The pose after `dt` seconds with these parameters; `None` before the graph gives one.
    pub fn update(&mut self, dt: f32, params: &Params, lib: &mut Library, vpk: &Vpk, rig: &Rig) -> Option<Locals> {
        self.update = self.update.wrapping_add(1);
        self.events.clear();
        let mut ctx = Ctx { dt: dt.max(0.0), update: self.update, params, events: &mut self.events, active: true, layer: None, lib, vpk, rig };
        let root = self.root.graph.root;
        if !self.started {
            self.root.initialize(root, &mut ctx, SyncTime::default());
            self.started = true;
        }
        self.root.update(root, &mut ctx, None).pose
    }

    /// Reads into `lib` what the graph may play from here on: its own clips, and all of the
    /// graphs it has picked (the weapon's; the rest it refers to are the other weapons').
    pub fn read_ahead(&self, lib: &mut Library, vpk: &Vpk) {
        lib.read_clips(vpk, &self.root.graph);
        for picked in self.root.referenced.iter().flatten() {
            lib.read_whole(vpk, &picked.graph);
        }
    }

    /// The seconds till what plays is over (its base layer's clip; a looped one's lap), for one
    /// who starts the next action then.
    pub fn left(&self) -> f32 {
        let t = self.root.times[self.root.graph.root];
        ((1.0 - t.current) * t.duration).max(0.0)
    }

    /// The states and transitions playing, for the logs.
    pub fn describe(&self) -> String {
        let mut out = String::new();
        self.root.describe(self.root.graph.root, &mut out);
        out
    }

    /// The playing branch's clip and graph events of the last update, with how far through
    /// each it got.
    pub fn events(&self) -> impl Iterator<Item = (&str, f32)> {
        self.events.iter().filter(|e| e.kind == Kind::Event && e.active && !e.ignored).map(|e| (&*e.id, e.through))
    }

    /// The value the clip playing (of several, the one that weighs most) gives material
    /// attribute `name` where the last update left it; `None` where none gives it one.
    pub fn attribute(&self, name: &str) -> Option<f32> {
        let given = self.events.iter().filter(|e| e.active && !e.ignored && *e.id == *name).filter_map(|e| if let Kind::Attribute(value) = e.kind { Some((e.weight, value)) } else { None });
        given.max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, value)| value)
    }

    /// The playing branch's clip sounds the last update passed the start of, each name once.
    pub fn sounds(&self) -> impl Iterator<Item = &str> {
        let heard = |e: &Sampled| e.kind == Kind::Sound && e.active && !e.ignored;
        self.events.iter().enumerate().filter(move |&(i, e)| heard(e) && !self.events[..i].iter().any(|p| heard(p) && p.id == e.id)).map(|(_, e)| &*e.id)
    }

    /// How long the graph plays from here, its first update with `first` and the rest with
    /// `then`, before an update brings `event`, in steps of `step` seconds and up to `limit`;
    /// played on a copy, this one left as it is. `None` past the limit.
    pub fn time_to(&self, event: &str, (first, then): (&Params, &Params), (step, limit): (f32, f32), lib: &mut Library, vpk: &Vpk, rig: &Rig) -> Option<f32> {
        let mut probe = self.clone();
        let mut elapsed = 0.0;
        while elapsed < limit {
            probe.update(step, if elapsed == 0.0 { first } else { then }, lib, vpk, rig);
            elapsed += step;
            if probe.events().any(|(id, _)| id == event) {
                return Some(elapsed);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(events: &[(&str, f32, f32)]) -> SyncTrack {
        SyncTrack { events: events.iter().map(|&(id, start, duration)| SyncEvent { id: Id::from(id), start, duration }).collect(), offset: 0 }
    }

    #[test]
    fn sync_times_map_both_ways() {
        let t = track(&[("intro", 0.0, 0.25), ("loop", 0.25, 0.5), ("outro", 0.75, 0.25)]);
        let at = t.time(0.5);
        assert_eq!(at.event, 1);
        assert!((at.through - 0.5).abs() < 1e-6);
        assert!((t.percentage(at) - 0.5).abs() < 1e-6);
        assert_eq!(t.time(1.0), SyncTime { event: 2, through: 1.0 });
        assert_eq!((t.index_for_id("outro"), t.index_for_id("missing")), (2, 0));
        // A whole event and half the next: (0.25 + 0.5 · 0.5)… as events: 1.5 of 3.
        assert!((t.covered(SyncRange { start: SyncTime { event: 0, through: 0.0 }, end: SyncTime { event: 1, through: 0.5 } }) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn blended_tracks_cover_both_event_counts() {
        let a = track(&[("a", 0.0, 0.5), ("b", 0.5, 0.5)]);
        let b = track(&[("c", 0.0, 1.0 / 3.0), ("d", 1.0 / 3.0, 1.0 / 3.0), ("e", 2.0 / 3.0, 1.0 / 3.0)]);
        let m = SyncTrack::blend(&a, &b, 1.0);
        assert_eq!(m.len(), 6);
        assert_eq!(&*m.events[0].id, "c");
        assert!((m.events.iter().map(|e| e.duration).sum::<f32>() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn masks_blend_and_combine_bone_by_bone() {
        let half = Mask { arms: Some(vec![0.5, 1.0]), weapon: None };
        let zero = Mask { arms: Some(vec![0.0, 0.0]), weapon: Some(vec![0.0]) };
        assert_eq!(half.lerp(&zero, 0.5), Mask { arms: Some(vec![0.25, 0.5]), weapon: Some(vec![0.5]) });
        assert_eq!(half.combine(&zero).arms, Some(vec![0.0, 0.0]));
        assert_eq!(half.combine(&Mask::full()), half);
    }

    #[test]
    fn eased_weights_meet_the_ends() {
        for e in [Easing::Linear, Easing::InOutQuad] {
            assert_eq!((ease(e, 0.0), ease(e, 1.0)), (0.0, 1.0));
        }
        assert!((ease(Easing::InOutQuad, 0.25) - 0.125).abs() < 1e-6);
    }

    /// How many times each of `sounds` fires over updates covering `ranges` (`(from, to, looped)`).
    fn fired(sounds: &[f32], ranges: &[(f32, f32, bool)]) -> Vec<usize> {
        sounds.iter().map(|&s| ranges.iter().filter(|&&(from, to, looped)| sound_passed(s, (from, to), looped)).count()).collect()
    }

    #[test]
    fn sounds_fire_once_as_the_clip_passes_them() {
        let sounds = [0.0, 0.5, 1.0];
        // A standing first update, then on through the end, then held there.
        let steps = [(0.0, 0.0, false), (0.0, 0.3, false), (0.3, 0.5, false), (0.5, 0.9, false), (0.9, 1.0, false), (1.0, 1.0, false)];
        assert_eq!(fired(&sounds, &steps), [1, 1, 1]);
        assert!(sound_passed(0.0, (0.0, 0.3), false) && !sound_passed(0.0, (0.0, 0.0), false));
        assert!(!sound_passed(0.5, (0.3, 0.5), false) && sound_passed(0.5, (0.5, 0.9), false));
        assert!(sound_passed(1.0, (0.9, 1.0), false));
        // A looped wrap from 0.4 round to 0.1: 0.5 before the end, 0.0 after it; 1.0 is 0.0.
        assert_eq!(fired(&sounds, &[(0.4, 0.1, true)]), [1, 1, 0]);
        // Looping on: each once per lap (three laps started).
        let laps = [(0.0, 0.3, false), (0.3, 0.8, false), (0.8, 0.1, true), (0.1, 0.6, false), (0.6, 0.05, true)];
        assert_eq!(fired(&sounds, &laps), [3, 2, 0]);
    }
}
