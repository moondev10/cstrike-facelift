//! CS2's mix graphs (`sounds/graphs/*.vmix`) run as vmix runs them (`soundsystem.dll`'s
//! interpreter at `0x70dd0`): each graph's commands in order over its heap of values, its
//! submixes and its processors, a block at a time. The main graph (`__main__`) takes the voices'
//! sends and gives the output; its switches run the reverb presets and the deafening's filters
//! as subgraphs.
//!
//! The graphs are read from the installed CS2; a processor or a command this does not run is
//! reported when the graph loads (the graph is then not played), except
//! `CMD_CONTROL_EVALUATE_CURVE`, which only sets the VOIP submix's volume (no voice here
//! goes there) and is skipped.

pub mod dynamics;
pub mod filter;
pub mod reverb;

use std::collections::HashMap;
use std::sync::Arc;

use cs2_assets::kv3::Value;

use dynamics::Compressor;
use filter::{Chain, Desc, Kind, Section};
use reverb::{Boxverb, Delay, Diffusor, Freeverb, Plate};

/// A graph's or a subgraph's name hash: MurmurHash2 of the lower-cased name (seed
/// `0x31415926`), as the switches and `RoomDSP` hold them.
pub fn name_hash(name: &str) -> u32 {
    cs2_assets::constraint::bone_hash(name)
}

/// An operand's category (`VMixOffsetCategory`), the top three bits of an offset.
const HEAP: u32 = 1;
const INPUT: u32 = 2;
const SUBMIX: u32 = 3;

fn category(raw: u32) -> u32 {
    raw >> 29
}

/// A processor's `m_desc` in a graph resource's data, by `m_name` (the voice graph's filters,
/// which the voices run themselves).
pub fn processor_desc<'a>(data: &'a Value, name: &str) -> Option<&'a Value> {
    data.array("Graphs").first()?.array("m_Processors").iter().find(|p| p.str("m_name") == Some(name))?.get("m_desc")
}

/// An EQ8's stages (`m_desc`) as sections at `rate`, for a stereo voice.
pub fn eq_sections(desc: &Value, rate: f32) -> Result<Vec<Section>, String> {
    let eq = Eq8::new(desc, None, 2)?;
    Ok(eq.stages.iter().filter(|(_, set)| Eq8::applies(*set, 0, 2) && Eq8::applies(*set, 1, 2)).map(|(d, _)| Section::new(d.kind, d.gain_db, d.cutoff, d.q, rate, false)).collect())
}

fn index(raw: u32) -> usize {
    (raw & 0x7ffff) as usize
}

/// An offset object (`category`, `type`, `index`) as its 32 bits; a raw float stored in one
/// keeps its bits.
fn offset(v: Option<&Value>) -> Result<u32, String> {
    let Some(v) = v else { return Ok(0) };
    let part = |key: &str, names: &[&str]| -> Result<u32, String> {
        match v.get(key) {
            Some(Value::String(s)) => names.iter().position(|n| n == s).map(|i| i as u32).ok_or_else(|| format!("offset {key} {s}")),
            Some(other) => other.as_i64().map(|i| i as u32).ok_or_else(|| format!("offset {key}")),
            None => Ok(0),
        }
    };
    let cat = part("category", &["NULL_POINTER", "HEAP_OFFSET", "INPUT_INDEX", "SUBMIX_INDEX"])?;
    let ty = part(
        "type",
        &["VO_CHAR", "VO_ARRAY", "VO_BOOL", "VO_FLOAT", "VO_UINT32", "VO_INT32", "VO_VECTOR", "VO_QUATERNION", "VO_CUBIC_SPLINE", "VO_VSND_INPUT", "VO_FLOAT_UTLVECTOR", "VO_SHAREDPTR_IR"],
    )?;
    let idx = v.int("index").unwrap_or(0) as u32;
    Ok((cat << 29) | (ty << 19) | (idx & 0x7ffff))
}

/// A processor's parameter (`m_param…`): the heap value it reads.
fn param(p: &Value, key: &str) -> Result<Option<usize>, String> {
    let raw = offset(p.get(key).and_then(|v| v.get("m_offset")))?;
    Ok((category(raw) == HEAP).then(|| index(raw)))
}

/// `VMixCommand_t`'s commands the shipped graphs use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    TransientStore,
    TransientReset,
    EvaluateCurve,
    Copy,
    CondCopyIfNegative,
    Max,
    ResetTimer,
    IncrementTimer,
    EvalEnvelope,
    Process,
    GenerateSidechain,
    Output,
    Output2,
    SubmixCopy,
    Accumulate,
    /// Debug and meters.
    Nothing,
}

impl Op {
    fn parse(s: &str) -> Result<Self, String> {
        Ok(match s {
            "CMD_CONTROL_TRANSIENT_INPUT_STORE" => Op::TransientStore,
            "CMD_CONTROL_TRANSIENT_INPUT_RESET" => Op::TransientReset,
            "CMD_CONTROL_EVALUATE_CURVE" => Op::EvaluateCurve,
            "CMD_CONTROL_COPY" => Op::Copy,
            "CMD_CONTROL_COND_COPY_IF_NEGATIVE" => Op::CondCopyIfNegative,
            "CMD_CONTROL_MAX" => Op::Max,
            "CMD_CONTROL_RESET_TIMER" => Op::ResetTimer,
            "CMD_CONTROL_INCREMENT_TIMER" => Op::IncrementTimer,
            "CMD_CONTROL_EVAL_ENVELOPE" => Op::EvalEnvelope,
            "CMD_SUBMIX_PROCESS" => Op::Process,
            "CMD_SUBMIX_GENERATE_SIDECHAIN" => Op::GenerateSidechain,
            "CMD_SUBMIX_OUTPUT" => Op::Output,
            "CMD_SUBMIX_OUTPUTx2" => Op::Output2,
            "CMD_SUBMIX_COPY" => Op::SubmixCopy,
            "CMD_SUBMIX_ACCUMULATE" => Op::Accumulate,
            "CMD_SUBMIX_DEBUG" | "CMD_SUBMIX_METER" | "CMD_SUBMIX_METER_SPECTRUM" => Op::Nothing,
            other => return Err(format!("command {other} (not taken from the binary)")),
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct Command {
    op: Op,
    param: u32,
    out: u32,
    in0: u32,
    in1: u32,
    /// The processor's index, or a float's bits (an envelope's hold).
    processor: i64,
    v0: u32,
    v1: u32,
}

/// A processor class the graphs use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Delay,
    Diffusor,
    Boxverb,
    Freeverb,
    Plate,
    Filter,
    Eq8,
    Panner,
    Compressor,
    Switch,
}

#[derive(Debug, Clone)]
struct ProcDesc {
    class: Class,
    name: String,
    /// `m_nChannels` (−1: the submix's).
    channels: i32,
    value: Value,
}

/// A loaded graph.
#[derive(Debug, Clone)]
pub struct Graph {
    pub name: String,
    hash: u32,
    heap: Vec<u32>,
    commands: Vec<Command>,
    processors: Vec<ProcDesc>,
    /// Each submix's name and channels (−1: the graph's).
    submixes: Vec<(String, i32)>,
    /// `m_graphInputs`: a name's heap value.
    inputs: Vec<(String, usize)>,
    /// `m_controlTransientInputs`: their names and defaults.
    transients: Vec<(String, f32)>,
}

impl Graph {
    /// The graph in a `.vmix` resource's data.
    pub fn parse(data: &Value) -> Result<Self, String> {
        let g = data.array("Graphs").first().ok_or("no graph")?;
        let name = g.str("Name").ok_or("graph without a name")?.to_owned();
        let heap = g.get("m_heap").map(|h| h.array("m_storage")).unwrap_or_default().iter().map(|v| v.as_i64().unwrap_or(0) as u32).collect();
        let mut processors = Vec::new();
        for p in g.array("m_Processors") {
            let class = match p.str("_class") {
                Some("CVMixDelayProcessorDesc") => Class::Delay,
                Some("CVMixDiffusorProcessorDesc") => Class::Diffusor,
                Some("CVMixBoxverbProcessorDesc") => Class::Boxverb,
                Some("CVMixFreeverbProcessorDesc") => Class::Freeverb,
                Some("CVMixPlateReverbProcessorDesc") => Class::Plate,
                Some("CVMixFilterProcessorDesc") => Class::Filter,
                Some("CVMixEQ8ProcessorDesc") => Class::Eq8,
                Some("CVMixPannerProcessorDesc") => Class::Panner,
                Some("CVMixDynamicsCompressorProcessorDesc") => Class::Compressor,
                Some("CVMixSubgraphSwitchProcessorDesc") => Class::Switch,
                other => return Err(format!("{name}: processor {other:?} (not taken from the binary)")),
            };
            processors.push(ProcDesc { class, name: p.str("m_name").unwrap_or("").to_owned(), channels: p.int("m_nChannels").unwrap_or(-1) as i32, value: p.clone() });
        }
        let mut commands = Vec::new();
        for c in g.array("m_MixCommands") {
            let op = Op::parse(c.str("command").unwrap_or("")).map_err(|e| format!("{name}: {e}"))?;
            commands.push(Command {
                op,
                param: c.int("paramName").unwrap_or(0) as u32,
                out: offset(c.get("outputSubmix"))?,
                in0: offset(c.get("inputSubmix0"))?,
                in1: offset(c.get("inputSubmix1"))?,
                processor: c.int("processor").unwrap_or(-1),
                v0: offset(c.get("m_nInputValue0"))?,
                v1: offset(c.get("m_nInputValue1"))?,
            });
        }
        let submixes = g.array("m_Submixes").iter().map(|s| (s.str("m_name").unwrap_or("").to_owned(), s.int("m_nChannels").unwrap_or(-1) as i32)).collect();
        let mut inputs = Vec::new();
        for i in g.array("m_graphInputs") {
            let raw = offset(i.get("m_nOffset"))?;
            if category(raw) == HEAP {
                inputs.push((i.str("m_name").unwrap_or("").to_owned(), index(raw)));
            }
        }
        let transients = g.array("m_controlTransientInputs").iter().map(|t| (t.str("m_name").unwrap_or("").to_owned(), t.float("m_flDefaultValue").unwrap_or(-1.0) as f32)).collect();
        let graph = Self { hash: name_hash(&name), name, heap, commands, processors, submixes, inputs, transients };
        if graph.commands.iter().any(|c| c.op == Op::EvaluateCurve) {
            log::debug!("CS2 sounds: {}: its curve command (the VOIP volume) is skipped", graph.name);
        }
        Ok(graph)
    }

    /// The subgraphs the graph's switches name.
    pub fn subgraphs(&self) -> Vec<String> {
        self.processors.iter().filter(|p| p.class == Class::Switch).flat_map(|p| p.value.get("m_desc").map(|d| d.array("m_subgraphs")).unwrap_or_default().iter().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>()).collect()
    }
}

/// What graphs run with: the rate, the block's length and the subgraphs by name hash.
#[derive(Debug, Clone)]
pub struct Context {
    pub rate: f32,
    pub block: usize,
    pub templates: HashMap<u32, Arc<Graph>>,
}

/// A processor's own state.
enum ProcKind {
    Delay(Delay),
    Diffusor(Diffusor),
    Boxverb(Boxverb),
    Freeverb(Freeverb),
    Plate(Plate),
    Filter(FilterProc),
    Eq8(Eq8),
    Panner(Panner),
    Compressor(Compressor),
    Switch(Box<Switch>),
}

/// A processor with its enable and mix (`0x262ac0`): their product (0…1) crossfades the
/// processed against the input, ramped over the block.
struct Proc {
    kind: ProcKind,
    enable: Option<usize>,
    mix: Option<usize>,
    last: Option<f32>,
    dry: Vec<Vec<f32>>,
}

fn heap_f32(heap: &[u32], i: Option<usize>, default: f32) -> f32 {
    i.and_then(|i| heap.get(i)).map_or(default, |&b| f32::from_bits(b))
}

impl Proc {
    fn new(d: &ProcDesc, heap: &[u32], channels: usize, cx: &Context, seed: u64) -> Result<Self, String> {
        let p = &d.value;
        let desc = p.get("m_desc").ok_or_else(|| format!("{}: no m_desc", d.name))?;
        let channels = if d.channels > 0 { d.channels as usize } else { channels };
        let rate = cx.rate;
        let kind = match d.class {
            Class::Delay => {
                let delay = heap_f32(heap, param(p, "m_paramDelay")?, desc.float("m_flDelay").unwrap_or(0.0) as f32);
                let filter = desc.get("m_feedbackFilter").and_then(|f| f.float("m_flCutoffFreq")).unwrap_or(1000.0) as f32;
                let cutoff = heap_f32(heap, param(p, "m_paramCutoffFrequency")?, filter);
                ProcKind::Delay(Delay::new(desc, delay, cutoff, channels, rate)?)
            }
            Class::Diffusor => ProcKind::Diffusor(Diffusor::new(desc, channels, rate)?),
            Class::Boxverb => ProcKind::Boxverb(Boxverb::new(desc, channels, rate, seed)?),
            Class::Freeverb => ProcKind::Freeverb(Freeverb::new(desc, channels, rate)?),
            Class::Plate => ProcKind::Plate(Plate::new(desc, channels, rate)?),
            Class::Filter => ProcKind::Filter(FilterProc { desc: Desc::parse(desc)?, cutoff: param(p, "m_paramCutoffFreq")?, q: param(p, "m_paramQ")?, built: None, chain: None, channels }),
            Class::Eq8 => ProcKind::Eq8(Eq8::new(desc, param(p, "m_paramEQScale")?, channels)?),
            Class::Panner => ProcKind::Panner(Panner::new(desc, param(p, "m_paramPan")?)?),
            Class::Compressor => ProcKind::Compressor(Compressor::new(desc, rate)?),
            Class::Switch => ProcKind::Switch(Box::new(Switch::new(desc, param(p, "m_paramEffectName")?, param(p, "m_paramSelectionIndex")?, d.channels)?)),
        };
        Ok(Self { kind, enable: param(p, "m_paramEnable")?, mix: param(p, "m_paramMix")?, last: None, dry: Vec::new() })
    }

    fn process(&mut self, heap: &[u32], io: &mut [Vec<f32>], cx: &Context) {
        let mix = (heap_f32(heap, self.enable, 1.0) * heap_f32(heap, self.mix, 1.0)).clamp(0.0, 1.0);
        let from = self.last.unwrap_or(mix);
        self.last = Some(mix);
        if mix <= 0.0 && from <= 0.0 {
            return;
        }
        let blend = mix < 1.0 || from < 1.0;
        if blend {
            self.dry.clear();
            self.dry.extend(io.iter().cloned());
        }
        match &mut self.kind {
            ProcKind::Delay(p) => p.process(io),
            ProcKind::Diffusor(p) => p.process(io),
            ProcKind::Boxverb(p) => p.process(io),
            ProcKind::Freeverb(p) => p.process(io),
            ProcKind::Plate(p) => p.process(io),
            ProcKind::Filter(p) => p.process(heap, io, cx.rate),
            ProcKind::Eq8(p) => p.process(heap, io, cx.rate),
            ProcKind::Panner(p) => p.process(heap, io),
            ProcKind::Compressor(p) => p.process(io),
            ProcKind::Switch(p) => p.process(heap, io, cx),
        }
        if blend {
            for (wet, dry) in io.iter_mut().zip(&self.dry) {
                let n = wet.len() as f32;
                for (i, (w, d)) in wet.iter_mut().zip(dry).enumerate() {
                    let m = from + (mix - from) * (i as f32 + 1.0) / n;
                    *w = d + (*w - d) * m;
                }
            }
        }
    }
}

/// `CVMixFilterProcessor`: one filter, its cutoff and Q from the heap; a low pass from
/// 22000 Hz up or a high pass at 1 Hz or under is off.
struct FilterProc {
    desc: Desc,
    cutoff: Option<usize>,
    q: Option<usize>,
    built: Option<(f32, f32)>,
    chain: Option<Chain>,
    channels: usize,
}

impl FilterProc {
    fn process(&mut self, heap: &[u32], io: &mut [Vec<f32>], rate: f32) {
        let cutoff = heap_f32(heap, self.cutoff, self.desc.cutoff);
        let q = heap_f32(heap, self.q, self.desc.q);
        let off = !self.desc.enabled || (self.desc.kind == Kind::LowPass && cutoff >= 22000.0) || (self.desc.kind == Kind::HighPass && cutoff <= 1.0);
        if off {
            return;
        }
        if self.built != Some((cutoff, q)) {
            let desc = Desc { cutoff, q, ..self.desc };
            let fresh = Chain::new(&desc, rate, self.channels.max(io.len()));
            // A new design keeps the running state.
            match &mut self.chain {
                Some(c) if c.sections.len() == fresh.sections.len() => c.sections = fresh.sections,
                _ => self.chain = Some(fresh),
            }
            self.built = Some((cutoff, q));
        }
        if let Some(chain) = self.chain.as_mut() {
            for (c, buf) in io.iter_mut().enumerate() {
                for x in buf.iter_mut() {
                    *x = chain.run(c, *x);
                }
            }
        }
    }
}

/// `CVMixEQ8Processor`: up to eight sections, one a stage, their gains scaled by `EQScale`.
struct Eq8 {
    stages: Vec<(Desc, u8)>,
    scale: Option<usize>,
    built: Option<f32>,
    /// Each channel's sections.
    chains: Vec<Chain>,
}

impl Eq8 {
    fn new(desc: &Value, scale: Option<usize>, channels: usize) -> Result<Self, String> {
        let mut stages = Vec::new();
        for s in desc.array("m_stages") {
            let d = Desc::parse(s)?;
            let set = match s.str("m_nChannelSet") {
                Some("FILTER_ALL_CHANNELS") | None => 0,
                Some("FILTER_LEFT_ONLY") => 1,
                Some("FILTER_RIGHT_ONLY") => 2,
                Some("FILTER_MID_ONLY") => 3,
                Some("FILTER_SIDE_ONLY") => 4,
                Some(other) => return Err(format!("EQ channel set {other}")),
            };
            if d.enabled {
                stages.push((d, set));
            }
        }
        Ok(Self { stages, scale, built: None, chains: (0..channels).map(|_| Chain::of(Vec::new(), 1)).collect() })
    }

    /// Whether a stage of channel set `set` filters channel `c` of `channels` (`0x337cb0`).
    fn applies(set: u8, c: usize, channels: usize) -> bool {
        match set {
            0 => true,
            _ if channels == 1 => set != 4,
            1 => c == 0,
            2 => c == 1,
            _ => false,
        }
    }

    fn process(&mut self, heap: &[u32], io: &mut [Vec<f32>], rate: f32) {
        let scale = heap_f32(heap, self.scale, 1.0).clamp(0.0, 1.0);
        let channels = io.len();
        if self.built != Some(scale) || self.chains.len() != channels {
            self.chains = (0..channels)
                .map(|c| {
                    let sections = self.stages.iter().filter(|(_, set)| Self::applies(*set, c, channels)).map(|(d, _)| Section::new(d.kind, d.gain_db * scale, d.cutoff, d.q, rate, false)).collect();
                    let mut chain = Chain::of(sections, 1);
                    // A new scale keeps the running state.
                    if let Some(old) = self.chains.get(c)
                        && old.sections.len() == chain.sections.len()
                    {
                        let sections = std::mem::take(&mut chain.sections);
                        chain = old.clone();
                        chain.sections = sections;
                    }
                    chain
                })
                .collect();
            self.built = Some(scale);
        }
        for (buf, chain) in io.iter_mut().zip(&mut self.chains) {
            for x in buf.iter_mut() {
                *x = chain.run(0, *x);
            }
        }
    }
}

/// `CVMixPannerProcessor` (`0x3391a0`): the left channel by the cosine of the pan, the right by
/// its sine (equal power) or each by how far the pan leans away (linear), at `m_flStrength`;
/// ramped over the block.
struct Panner {
    equal_power: bool,
    strength: f32,
    pan: Option<usize>,
    last: [Option<f32>; 2],
}

impl Panner {
    fn new(desc: &Value, pan: Option<usize>) -> Result<Self, String> {
        let equal_power = match desc.str("m_type") {
            Some("PANNER_TYPE_LINEAR") => false,
            Some("PANNER_TYPE_EQUAL_POWER") => true,
            other => return Err(format!("panner {other:?}")),
        };
        Ok(Self { equal_power, strength: desc.float("m_flStrength").unwrap_or(1.0) as f32, pan, last: [None; 2] })
    }

    fn process(&mut self, heap: &[u32], io: &mut [Vec<f32>]) {
        let pan = heap_f32(heap, self.pan, 0.0);
        let s = self.strength;
        for (c, buf) in io.iter_mut().enumerate().take(2) {
            let right = c % 2 == 1;
            let g = if self.equal_power {
                let angle = (pan * 0.5 + 0.5) * std::f32::consts::PI * 0.5;
                ((1.0 - s) + s * if right { angle.sin() } else { angle.cos() }).max(0.0)
            } else {
                let lean = if right { (-pan).max(0.0) } else { pan.max(0.0) };
                (1.0 - lean * s).max(0.0)
            };
            let from = self.last[c].unwrap_or(g);
            self.last[c] = Some(g);
            let n = buf.len() as f32;
            for (i, x) in buf.iter_mut().enumerate() {
                *x *= from + (g - from) * (i as f32 + 1.0) / n;
            }
        }
    }
}

/// `CVMixSubgraphSwitchProcessor` (`0x268220`): plays the subgraph its effect name or index
/// selects; a new one comes in as the last fades out (`TEMPORAL_FADE_OUT`, the old one fed
/// nothing when only its tails fade) or crossfades (`TEMPORAL_CROSSFADE`) over the
/// interpolation time.
struct Switch {
    hashes: Vec<u32>,
    /// `m_interpolationMode`: 0 crossfade, 1 fade out, 2 keep the last running.
    mode: u8,
    tails: bool,
    fade_secs: f32,
    effect: Option<usize>,
    selection: Option<usize>,
    channels: i32,
    target: u32,
    index: f32,
    current: Option<Box<Instance>>,
    next: Option<Box<Instance>>,
    pos: f32,
    step: f32,
    left: usize,
    finished: bool,
    old: Vec<Vec<f32>>,
}

impl Switch {
    /// A subgraph that did not load is not switched to (vmix keeps the last then too).
    fn new(desc: &Value, effect: Option<usize>, selection: Option<usize>, channels: i32) -> Result<Self, String> {
        let names: Vec<&str> = desc.array("m_subgraphs").iter().filter_map(Value::as_str).collect();
        if names.is_empty() {
            return Err("a switch without subgraphs".to_owned());
        }
        let mode = match desc.str("m_interpolationMode") {
            Some("SUBGRAPH_INTERPOLATION_TEMPORAL_CROSSFADE") => 0,
            Some("SUBGRAPH_INTERPOLATION_TEMPORAL_FADE_OUT") => 1,
            Some("SUBGRAPH_INTERPOLATION_KEEP_LAST_SUBGRAPH_RUNNING") => 2,
            other => return Err(format!("switch mode {other:?}")),
        };
        let hashes: Vec<u32> = names.iter().map(|n| name_hash(n)).collect();
        let last = hashes.len() - 1;
        Ok(Self {
            target: hashes[last],
            index: last as f32,
            hashes,
            mode,
            tails: desc.get("m_bOnlyTailsOnFadeOut").and_then(Value::as_bool).unwrap_or(false),
            fade_secs: desc.float("m_flInterpolationTime").unwrap_or(0.0) as f32,
            effect,
            selection,
            channels,
            current: None,
            next: None,
            pos: 0.0,
            step: 0.0,
            left: 0,
            finished: false,
            old: Vec::new(),
        })
    }

    /// The selection from the heap (`0x268f00`): an index within the list (else the last), or
    /// an effect name the list has (else the last).
    fn select(&mut self, heap: &[u32]) {
        let count = self.hashes.len();
        if let Some(i) = self.selection {
            let v = heap_f32(heap, Some(i), self.index);
            let last = (count - 1) as f32;
            if v != last {
                let k = if v >= 0.0 && (count as f32) > v { v as usize } else { count - 1 };
                self.index = k as f32;
                self.target = self.hashes[k];
            }
        }
        if let Some(i) = self.effect {
            let h = heap.get(i).copied().unwrap_or(0);
            if h != self.target {
                match self.hashes.iter().position(|&x| x == h) {
                    Some(k) => {
                        self.index = k as f32;
                        self.target = h;
                    }
                    None => {
                        self.index = (count - 1) as f32;
                        self.target = self.hashes[count - 1];
                    }
                }
            }
        }
    }

    /// The transition (`0x267ff0`): a finished fade drops the old subgraph; a new selection
    /// starts the next.
    fn transition(&mut self, channels: usize, cx: &Context) {
        if self.finished {
            self.current = self.next.take();
            self.finished = false;
            self.pos = 0.0;
            self.left = 0;
        }
        if self.next.is_some() || self.target == 0 || self.current.as_ref().is_some_and(|c| c.graph.hash == self.target) {
            return;
        }
        let Some(graph) = cx.templates.get(&self.target) else { return };
        let instance = match Instance::new(Arc::clone(graph), channels, cx) {
            Ok(i) => Box::new(i),
            Err(e) => {
                log::warn!("CS2 sounds: {}: {e}", graph.name);
                return;
            }
        };
        if self.current.is_none() {
            self.current = Some(instance);
            return;
        }
        let block = cx.block as f32 / cx.rate;
        self.left = ((self.fade_secs / block).ceil() as usize).max(1);
        self.step = (1.0 - self.pos) / self.left as f32;
        self.next = Some(instance);
    }

    fn process(&mut self, heap: &[u32], io: &mut [Vec<f32>], cx: &Context) {
        let channels = if self.channels > 0 { (self.channels as usize).min(io.len()) } else { io.len() };
        self.transition(channels, cx);
        self.select(heap);
        let Some(current) = self.current.as_mut() else { return };
        let fading = self.next.is_some();
        let input = if fading && self.tails { None } else { Some(&*io) };
        let out_old = current.run(input, cx);
        self.old.clear();
        self.old.extend(out_old.iter().cloned());
        let Some(next) = self.next.as_mut() else {
            for (o, s) in io.iter_mut().zip(&self.old) {
                o.copy_from_slice(s);
            }
            return;
        };
        let out_new = next.run(Some(io), cx);
        let from = self.pos;
        if self.left > 0 {
            self.pos += self.step;
            self.left -= 1;
        }
        let to = self.pos;
        let (new_gain, old_gain) = match self.mode {
            0 => ((from, to), (1.0 - from, 1.0 - to)),
            1 => ((1.0, 1.0), (1.0 - from, 1.0 - to)),
            _ => ((1.0, 1.0), (1.0, 1.0)),
        };
        for ((o, n), old) in io.iter_mut().zip(out_new).zip(&self.old) {
            let len = o.len() as f32;
            for (i, ((x, &nv), &ov)) in o.iter_mut().zip(n).zip(old).enumerate() {
                let t = (i as f32 + 1.0) / len;
                *x = nv * (new_gain.0 + (new_gain.1 - new_gain.0) * t) + ov * (old_gain.0 + (old_gain.1 - old_gain.0) * t);
            }
        }
        self.finished = self.mode != 2 && self.left == 0;
    }
}

/// A running graph.
pub struct Instance {
    graph: Arc<Graph>,
    heap: Vec<u32>,
    transients: Vec<f32>,
    /// Each submix's channels.
    submixes: Vec<Vec<Vec<f32>>>,
    procs: Vec<Proc>,
    out: Vec<Vec<f32>>,
}

impl Instance {
    /// `graph` with `channels` output channels; its processors built from its heap.
    pub fn new(graph: Arc<Graph>, channels: usize, cx: &Context) -> Result<Self, String> {
        let heap = graph.heap.clone();
        let mut procs = Vec::with_capacity(graph.processors.len());
        for (i, d) in graph.processors.iter().enumerate() {
            procs.push(Proc::new(d, &heap, channels, cx, u64::from(graph.hash) << 8 | i as u64).map_err(|e| format!("{}: {}: {e}", graph.name, d.name))?);
        }
        let submixes = graph.submixes.iter().map(|&(_, c)| vec![vec![0.0; cx.block]; if c > 0 { c as usize } else { channels }]).collect();
        let transients = graph.transients.iter().map(|&(_, d)| d).collect();
        Ok(Self { heap, transients, submixes, procs, out: vec![vec![0.0; cx.block]; channels], graph })
    }

    /// Sets the graph input `name` (a float, or a hash's bits).
    pub fn set_input(&mut self, name: &str, bits: u32) {
        if let Some(&(_, i)) = self.graph.inputs.iter().find(|(n, _)| n == name)
            && let Some(h) = self.heap.get_mut(i)
        {
            *h = bits;
        }
    }

    /// Fires the transient input `name` (`control.…`) for the next block.
    pub fn trigger(&mut self, name: &str) {
        if let Some(i) = self.graph.transients.iter().position(|(n, _)| n == name) {
            self.transients[i] = 1.0;
        }
    }

    /// The submix `name`'s channels, to send voices to before `run`.
    pub fn submix(&mut self, name: &str) -> Option<&mut [Vec<f32>]> {
        let i = self.graph.submixes.iter().position(|(n, _)| n == name)?;
        self.submixes.get_mut(i).map(Vec::as_mut_slice)
    }

    fn value(&self, raw: u32) -> Option<f32> {
        match category(raw) {
            HEAP => self.heap.get(index(raw)).map(|&b| f32::from_bits(b)),
            INPUT => self.transients.get(index(raw)).copied(),
            _ => None,
        }
    }

    fn set(&mut self, raw: u32, v: f32) {
        if category(raw) == HEAP
            && let Some(h) = self.heap.get_mut(index(raw))
        {
            *h = v.to_bits();
        }
    }

    fn submix_index(raw: u32) -> Option<usize> {
        (category(raw) == SUBMIX).then(|| index(raw))
    }

    /// One block: `input` (the subgraph's) into its first submix, the commands, the output.
    pub fn run(&mut self, input: Option<&[Vec<f32>]>, cx: &Context) -> &[Vec<f32>] {
        let n = cx.block;
        for o in &mut self.out {
            o.fill(0.0);
        }
        if let (Some(input), Some(first)) = (input, self.submixes.first_mut()) {
            mix_into(first, input, 1.0, 1.0);
        }
        let dt = n as f32 / cx.rate;
        let graph = Arc::clone(&self.graph);
        for c in &graph.commands {
            match c.op {
                Op::TransientStore => {
                    let v = self.value(c.v1).unwrap_or(-1.0);
                    self.set(c.v0, v);
                }
                Op::TransientReset => {
                    if category(c.v0) == INPUT
                        && let Some(t) = self.transients.get_mut(index(c.v0))
                    {
                        *t = -1.0;
                    }
                }
                Op::Copy => {
                    if let Some(v) = self.value(c.v1) {
                        self.set(c.v0, v);
                    }
                }
                Op::CondCopyIfNegative => {
                    if self.value(c.v0).is_some_and(|v| v < 0.0)
                        && let Some(v) = self.value(c.v1)
                    {
                        self.set(c.v0, v);
                    }
                }
                Op::Max => {
                    let v = [c.in0, c.in1, c.v0, c.v1].iter().filter_map(|&r| self.value(r)).fold(-32768.0, f32::max);
                    self.set(c.out, v);
                }
                Op::ResetTimer => {
                    if self.value(c.v1).is_some_and(|v| v >= 0.0) {
                        self.set(c.v0, 0.0);
                    }
                }
                Op::IncrementTimer => {
                    if let Some(t) = self.value(c.v0)
                        && t >= 0.0
                    {
                        self.set(c.v0, t + dt);
                    }
                }
                Op::EvalEnvelope => {
                    let (base, peak, attack, hold, release) = (f32::from_bits(c.in0), f32::from_bits(c.in1), f32::from_bits(c.v1), f32::from_bits(c.processor as u32), f32::from_bits(c.param));
                    let t = self.value(c.v0).unwrap_or(-1.0);
                    let v = if t < 0.0 {
                        base
                    } else if t <= attack {
                        if attack > 0.0 { base + (peak - base) * t / attack } else { peak }
                    } else if t - attack <= hold {
                        peak
                    } else if t - attack - hold <= release {
                        peak + (base - peak) * (t - attack - hold) / release
                    } else {
                        self.set(c.v0, -1.0);
                        base
                    };
                    self.set(c.out, v);
                }
                Op::Process => {
                    let (Some(s), Some(p)) = (Self::submix_index(c.in0), usize::try_from(c.processor).ok()) else { continue };
                    if let Some(out) = Self::submix_index(c.out)
                        && out != s
                        && let (Some(src), Some(_)) = (self.submixes.get(s).cloned(), self.submixes.get(out))
                    {
                        let dst = &mut self.submixes[out];
                        for (d, s) in dst.iter_mut().zip(&src) {
                            d.copy_from_slice(s);
                        }
                    }
                    let target = Self::submix_index(c.out).unwrap_or(s);
                    if let (Some(proc), Some(io)) = (self.procs.get_mut(p), self.submixes.get_mut(target)) {
                        proc.process(&self.heap, io, cx);
                    }
                }
                Op::GenerateSidechain => {
                    let (Some(s), Some(p)) = (Self::submix_index(c.in0), usize::try_from(c.processor).ok()) else { continue };
                    if let (Some(Proc { kind: ProcKind::Compressor(comp), .. }), Some(io)) = (self.procs.get_mut(p), self.submixes.get(s)) {
                        comp.side_chain(io);
                    }
                }
                Op::SubmixCopy => {
                    let (Some(s), Some(o)) = (Self::submix_index(c.in0), Self::submix_index(c.out)) else { continue };
                    let g1 = self.value(c.v0).unwrap_or(1.0);
                    let g2 = self.value(c.v1).unwrap_or(g1);
                    if s == o {
                        if let Some(io) = self.submixes.get_mut(o) {
                            for buf in io.iter_mut() {
                                ramp(buf, g1, g2);
                            }
                        }
                    } else if let Some(src) = self.submixes.get(s).cloned()
                        && let Some(dst) = self.submixes.get_mut(o)
                    {
                        for (d, s) in dst.iter_mut().zip(&src) {
                            d.copy_from_slice(s);
                            ramp(d, g1, g2);
                        }
                    }
                }
                Op::Accumulate => {
                    let (Some(s), Some(o)) = (Self::submix_index(c.in0), Self::submix_index(c.out)) else { continue };
                    let g = self.value(c.v0).unwrap_or(1.0);
                    if s != o
                        && let Some(src) = self.submixes.get(s).cloned()
                        && let Some(dst) = self.submixes.get_mut(o)
                    {
                        mix_into(dst, &src, g, g);
                    }
                }
                Op::Output | Op::Output2 => {
                    let pairs = if c.op == Op::Output2 { vec![(c.in0, c.v0), (c.in1, c.v1)] } else { vec![(c.in0, c.v0)] };
                    for (sub, gain) in pairs {
                        let g = self.value(gain).unwrap_or(1.0);
                        if let Some(src) = Self::submix_index(sub).and_then(|s| self.submixes.get(s)) {
                            mix_into(&mut self.out, src, g, g);
                        }
                    }
                }
                Op::EvaluateCurve | Op::Nothing => {}
            }
        }
        for s in &mut self.submixes {
            for c in s.iter_mut() {
                c.fill(0.0);
            }
        }
        &self.out
    }
}

/// `buf` scaled by a gain ramped from `from` to `to` over it.
fn ramp(buf: &mut [f32], from: f32, to: f32) {
    let n = buf.len() as f32;
    for (i, x) in buf.iter_mut().enumerate() {
        *x *= from + (to - from) * (i as f32 + 1.0) / n;
    }
}

/// `src` added into `dst` at a ramped gain (`0x2587a0`): channel by channel, a mono source
/// into every channel.
fn mix_into(dst: &mut [Vec<f32>], src: &[Vec<f32>], from: f32, to: f32) {
    let mono = src.len() == 1;
    for (c, d) in dst.iter_mut().enumerate() {
        let Some(s) = (if mono { src.first() } else { src.get(c) }) else { continue };
        let n = d.len() as f32;
        for (i, (x, &y)) in d.iter_mut().zip(s).enumerate() {
            *x += y * (from + (to - from) * (i as f32 + 1.0) / n);
        }
    }
}
