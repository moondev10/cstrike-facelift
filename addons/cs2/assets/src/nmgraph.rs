//! Animation graphs (`*.vnmgraph_c`): CS2's NM graphs, one binary KV3 `DATA` block holding the
//! compiled graph definition: its nodes in index order (the control parameters first), the
//! root node, the resources (clips, referenced graphs) its data slots name, and the graphs it
//! references. The node set and its fields follow the Esoterica engine's animation graph, which
//! CS2's is a fork of.

use std::sync::Arc;

use crate::error::{Result, malformed};
use crate::kv3::{self, Value};
use crate::resource::Resource;

const WHAT: &str = "animation graph";

/// A node index into [`Graph::nodes`] (`None`: not connected).
pub type NodeIdx = Option<usize>;

/// An ID (`StringID`): parameter values, event and mask names; shared, as the runtime passes
/// them around every update.
pub type Id = Arc<str>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterType {
    Bool,
    Float,
    Id,
    Vector,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatComparison {
    GreaterThanEqual,
    LessThanEqual,
    NearEqual,
    GreaterThan,
    LessThan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatOperator {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Abs,
    Negate,
    Floor,
    Ceiling,
    IntegerPart,
    FractionalPart,
    InverseFractionalPart,
}

/// `TimedEvent::Comparison`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeComparison {
    LessThanEqual,
    GreaterThanEqual,
}

/// A state's event sampled while its time (elapsed, or remaining) compares to a value.
#[derive(Debug, Clone, PartialEq)]
pub struct TimedEvent {
    pub id: Id,
    pub seconds: f32,
    pub comparison: TimeComparison,
}

/// `GraphEventTypeCondition`: which of a state's graph events a condition takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphEventType {
    Entry,
    FullyInState,
    Exit,
    EntryAndFullyInState,
    FullyInStateAndExit,
    Any,
}

/// `EventConditionRules` bits.
pub mod rules {
    pub const LIMIT_SEARCH_TO_SOURCE_STATE: u32 = 1 << 0;
    pub const IGNORE_INACTIVE_EVENTS: u32 = 1 << 1;
    pub const OPERATOR_OR: u32 = 1 << 4;
    pub const SEARCH_ONLY_GRAPH_EVENTS: u32 = 1 << 6;
    pub const SEARCH_ONLY_ANIM_EVENTS: u32 = 1 << 7;
    pub const SEARCH_BOTH: u32 = 1 << 8;
}

/// `TransitionOptions` bits as CS2 stores them (Esoterica's, with `ForcedTransitionAllowed`
/// still at bit 1).
pub mod transition {
    pub const CLAMP_DURATION: u32 = 1 << 0;
    pub const SYNCHRONIZED: u32 = 1 << 2;
    pub const MATCH_SOURCE_TIME: u32 = 1 << 3;
    pub const MATCH_SYNC_EVENT_INDEX: u32 = 1 << 4;
    pub const MATCH_SYNC_EVENT_ID: u32 = 1 << 5;
    pub const MATCH_SYNC_EVENT_PERCENTAGE: u32 = 1 << 6;
    pub const PREFER_CLOSEST_SYNC_EVENT_ID: u32 = 1 << 7;
    pub const MATCH_TIME_IN_SECONDS: u32 = 1 << 8;
    pub const OFFSET_TIME_IN_SECONDS: u32 = 1 << 9;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Easing {
    Linear,
    InOutQuad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerMode {
    Overlay,
    Additive,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub input: usize,
    pub weight: NodeIdx,
    pub bone_mask: NodeIdx,
    pub synchronized: bool,
    pub ignore_events: bool,
    pub state_machine_layer: bool,
    pub mode: LayerMode,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SmTransition {
    pub target_state: usize,
    pub condition: usize,
    pub transition: usize,
    pub can_be_forced: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SmState {
    pub state: usize,
    pub entry_condition: NodeIdx,
    pub transitions: Vec<SmTransition>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlendRange {
    pub input0: usize,
    pub input1: usize,
    pub min: f32,
    pub max: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Parameter(ParameterType),
    ConstId(Id),
    ConstFloat(f32),
    And(Vec<usize>),
    Or(Vec<usize>),
    Not(usize),
    IdComparison { input: usize, matches: bool, ids: Vec<Id> },
    FloatComparison { input: usize, comparand: NodeIdx, comparison: FloatComparison, epsilon: f32, value: f32 },
    FloatMath { a: usize, b: NodeIdx, value_b: f32, operator: FloatOperator, absolute: bool, negate: bool },
    FloatSwitch { switch: usize, if_true: NodeIdx, if_false: NodeIdx, true_value: f32, false_value: f32 },
    IdSwitch { switch: usize, if_true: NodeIdx, if_false: NodeIdx, true_value: Id, false_value: Id },
    CurrentSyncEventId { source_state: usize },
    IdEventCondition { source_state: NodeIdx, rules: u32, ids: Vec<Id> },
    GraphEventCondition { source_state: NodeIdx, rules: u32, conditions: Vec<(Id, GraphEventType)> },
    StateCompleted { source_state: usize, duration_override: NodeIdx, duration: f32 },
    BoneMask(Id),
    Clip { slot: Option<usize>, looping: bool, speed: f32, start_sync_event_offset: i32, reset_time: NodeIdx, reverse: NodeIdx, graph_events: Vec<Id> },
    AnimationPose { slot: Option<usize>, time: NodeIdx, remap: Option<(f32, f32)>, user_time: f32, frames: bool },
    Selector { options: Vec<usize>, conditions: Vec<usize> },
    ParameterizedSelector { options: Vec<usize>, weights: Option<Vec<u32>>, parameter: usize, ignore_invalid: bool },
    Blend1D { sources: Vec<usize>, parameter: usize, looping: bool, ranges: Vec<BlendRange>, range: (f32, f32) },
    LayerBlend { base: usize, layers: Vec<Layer> },
    Scale { child: usize, mask: usize, enable: NodeIdx },
    SpeedScale { child: usize, input: NodeIdx, default: f32 },
    ReferencedGraph { graph: Option<usize>, fallback: NodeIdx },
    StateMachine { states: Vec<SmState>, default: usize },
    State {
        child: NodeIdx,
        entry_events: Vec<Id>,
        execute_events: Vec<Id>,
        exit_events: Vec<Id>,
        timed_remaining: Vec<TimedEvent>,
        timed_elapsed: Vec<TimedEvent>,
        layer_weight: NodeIdx,
        layer_bone_mask: NodeIdx,
        off: bool,
        actual_elapsed_time: bool,
    },
    Transition {
        target: usize,
        duration: f32,
        duration_override: NodeIdx,
        time_offset: f32,
        time_offset_override: NodeIdx,
        options: u32,
        target_sync_id: NodeIdx,
        easing: Easing,
        start_bone_mask: NodeIdx,
        bone_mask_blend_in: f32,
    },
    /// `TwoBoneIKNode`: the child's pose with the effector bone's two-bone chain reaching the
    /// target (a bone's model transform), eased in and out over `blend_time` as `enabled` turns.
    TwoBoneIk { child: usize, effector: Id, target: usize, enabled: NodeIdx, blend_time: f32 },
    /// A constant target: a bone (`None`: not a bone target, or unset).
    ConstTarget(Option<Id>),
    /// CS2's `CNmSnapWeaponNode` (client.dll): the child's pose with the weapon snapped to the
    /// right hand and the left hand reaching it, by the flash's amount and the weapon's category
    /// and type.
    SnapWeapon { child: usize, flashed: NodeIdx, category: NodeIdx, weapon_type: NodeIdx },
    /// `CNmIDBasedSelectorNode`, `CNmIDBasedClipSelectorNode`: the option whose ID the
    /// parameter holds, else the fallback (invalid options skipped when `ignore_invalid`).
    IdSelector { options: Vec<usize>, ids: Vec<Id>, parameter: usize, fallback: NodeIdx, ignore_invalid: bool },
    /// `CNmIDToFloatNode`: the value beside the ID the input holds, else the default.
    IdToFloat { input: usize, ids: Vec<Id>, values: Vec<f32>, default: f32 },
    /// `CNmChainLookatNode`: the child's pose with the chain of bones down to the effector (as
    /// many as there are shares) turned so that the effector's `forward` axis looks at the target,
    /// a place in the character's own space, each bone by its share; eased in and out over
    /// `blend_time` as `enabled` turns.
    ChainLookat { child: usize, effector: Id, forward: [f32; 3], target: usize, enabled: NodeIdx, blend_time: f32, shares: Vec<f32> },
    /// `CNmReferencePoseNode`: the skeleton's reference pose.
    ReferencePose,
    /// A node of another kind (named), or one that is not a pose or value this runtime needs.
    Unsupported(String),
}

#[derive(Debug, Clone)]
pub struct Graph {
    /// The variation (`ak47`, `Default`).
    pub variation: String,
    pub skeleton: String,
    pub root: usize,
    pub nodes: Vec<Node>,
    /// The control parameters: their IDs, which are nodes `0..`.
    pub parameters: Vec<String>,
    /// Virtual parameters: IDs and the value nodes standing for them.
    pub virtual_parameters: Vec<(String, usize)>,
    /// The resources the data slots name (clips, referenced graphs), `….vnmclip`.
    pub resources: Vec<String>,
    /// The data slot of each referenced graph, by [`Node::ReferencedGraph::graph`].
    pub referenced_graphs: Vec<usize>,
    /// Each node's path in the graph's editor tree (`actions/Attack/SM/…`), for debugging.
    pub paths: Vec<String>,
}

fn idx(v: &Value, key: &str) -> NodeIdx {
    v.int(key).and_then(|i| usize::try_from(i).ok())
}

fn indices(v: &Value, key: &str) -> Vec<usize> {
    v.array(key).iter().filter_map(|i| i.as_i64().and_then(|i| usize::try_from(i).ok())).collect()
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.array(key).iter().map(|s| s.as_str().unwrap_or_default().to_owned()).collect()
}

fn id(v: &Value, key: &str) -> Id {
    Id::from(v.str(key).unwrap_or_default())
}

fn ids(v: &Value, key: &str) -> Vec<Id> {
    v.array(key).iter().map(|s| Id::from(s.as_str().unwrap_or_default())).collect()
}

fn float(v: &Value, key: &str) -> f32 {
    v.float(key).unwrap_or(0.0) as f32
}

fn vector(v: &Value, key: &str) -> [f32; 3] {
    <[f32; 3]>::try_from(v.floats(key)).unwrap_or_default()
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn flags(v: &Value, key: &str) -> u32 {
    v.get(key).and_then(|f| f.int("m_flags")).and_then(|f| u32::try_from(f).ok()).unwrap_or(0)
}

fn required(v: &Value, key: &str, class: &str) -> Result<usize> {
    idx(v, key).ok_or_else(|| malformed(WHAT, format!("{class} without {key}")))
}

fn timed(v: &Value, key: &str) -> Vec<TimedEvent> {
    v.array(key)
        .iter()
        .map(|e| TimedEvent {
            id: id(e, "m_ID"),
            seconds: float(e, "m_flTimeValueSeconds"),
            comparison: if e.str("m_comparisionOperator") == Some("GreaterThanEqual") { TimeComparison::GreaterThanEqual } else { TimeComparison::LessThanEqual },
        })
        .collect()
}

fn node(v: &Value) -> Result<Node> {
    let class = v.str("_class").unwrap_or_default();
    let class = class.strip_suffix("::CDefinition").unwrap_or(class);
    let req = |key: &str| required(v, key, class);
    Ok(match class {
        "CNmControlParameterBoolNode" => Node::Parameter(ParameterType::Bool),
        "CNmControlParameterFloatNode" => Node::Parameter(ParameterType::Float),
        "CNmControlParameterIDNode" => Node::Parameter(ParameterType::Id),
        "CNmControlParameterVectorNode" => Node::Parameter(ParameterType::Vector),
        "CNmConstIDNode" => Node::ConstId(id(v, "m_value")),
        "CNmConstFloatNode" => Node::ConstFloat(float(v, "m_flValue")),
        "CNmAndNode" => Node::And(indices(v, "m_conditionNodeIndices")),
        "CNmOrNode" => Node::Or(indices(v, "m_conditionNodeIndices")),
        "CNmNotNode" => Node::Not(req("m_nInputValueNodeIdx")?),
        "CNmIDComparisonNode" => Node::IdComparison { input: req("m_nInputValueNodeIdx")?, matches: v.str("m_comparison") != Some("DoesntMatch"), ids: ids(v, "m_comparisionIDs") },
        "CNmFloatComparisonNode" => Node::FloatComparison {
            input: req("m_nInputValueNodeIdx")?,
            comparand: idx(v, "m_nComparandValueNodeIdx"),
            comparison: match v.str("m_comparison").unwrap_or_default() {
                "GreaterThanEqual" => FloatComparison::GreaterThanEqual,
                "LessThanEqual" => FloatComparison::LessThanEqual,
                "NearEqual" => FloatComparison::NearEqual,
                "GreaterThan" => FloatComparison::GreaterThan,
                "LessThan" => FloatComparison::LessThan,
                other => return Err(malformed(WHAT, format!("float comparison {other}"))),
            },
            epsilon: float(v, "m_flEpsilon"),
            value: float(v, "m_flComparisonValue"),
        },
        "CNmFloatMathNode" => Node::FloatMath {
            a: req("m_nInputValueNodeIdxA")?,
            b: idx(v, "m_nInputValueNodeIdxB"),
            value_b: float(v, "m_flValueB"),
            operator: match v.str("m_operator").unwrap_or_default() {
                "Add" => FloatOperator::Add,
                "Sub" => FloatOperator::Sub,
                "Mul" => FloatOperator::Mul,
                "Div" => FloatOperator::Div,
                "Mod" => FloatOperator::Mod,
                "Abs" => FloatOperator::Abs,
                "Negate" => FloatOperator::Negate,
                "Floor" => FloatOperator::Floor,
                "Ceiling" => FloatOperator::Ceiling,
                "IntegerPart" => FloatOperator::IntegerPart,
                "FractionalPart" => FloatOperator::FractionalPart,
                "InverseFractionalPart" => FloatOperator::InverseFractionalPart,
                other => return Err(malformed(WHAT, format!("float operator {other}"))),
            },
            absolute: flag(v, "m_bReturnAbsoluteResult"),
            negate: flag(v, "m_bReturnNegatedResult"),
        },
        "CNmFloatSwitchNode" => Node::FloatSwitch {
            switch: req("m_nSwitchValueNodeIdx")?,
            if_true: idx(v, "m_nTrueValueNodeIdx"),
            if_false: idx(v, "m_nFalseValueNodeIdx"),
            true_value: float(v, "m_flTrueValue"),
            false_value: float(v, "m_flFalseValue"),
        },
        "CNmIDSwitchNode" => Node::IdSwitch {
            switch: req("m_nSwitchValueNodeIdx")?,
            if_true: idx(v, "m_nTrueValueNodeIdx"),
            if_false: idx(v, "m_nFalseValueNodeIdx"),
            true_value: id(v, "m_trueValue"),
            false_value: id(v, "m_falseValue"),
        },
        "CNmCurrentSyncEventIDNode" => Node::CurrentSyncEventId { source_state: req("m_nSourceStateNodeIdx")? },
        "CNmIDEventConditionNode" => Node::IdEventCondition { source_state: idx(v, "m_nSourceStateNodeIdx"), rules: flags(v, "m_eventConditionRules"), ids: ids(v, "m_eventIDs") },
        "CNmGraphEventConditionNode" => Node::GraphEventCondition {
            source_state: idx(v, "m_nSourceStateNodeIdx"),
            rules: flags(v, "m_eventConditionRules"),
            conditions: v
                .array("m_conditions")
                .iter()
                .map(|c| {
                    let kind = match c.str("m_eventTypeCondition").unwrap_or_default() {
                        "Entry" => GraphEventType::Entry,
                        "FullyInState" => GraphEventType::FullyInState,
                        "Exit" => GraphEventType::Exit,
                        "EntryAndFullyInState" => GraphEventType::EntryAndFullyInState,
                        "FullyInStateAndExit" => GraphEventType::FullyInStateAndExit,
                        _ => GraphEventType::Any,
                    };
                    (id(c, "m_eventID"), kind)
                })
                .collect(),
        },
        "CNmStateCompletedConditionNode" => Node::StateCompleted { source_state: req("m_nSourceStateNodeIdx")?, duration_override: idx(v, "m_nTransitionDurationOverrideNodeIdx"), duration: float(v, "m_flTransitionDurationSeconds") },
        "CNmBoneMaskNode" => Node::BoneMask(id(v, "m_boneMaskID")),
        "CNmClipNode" => Node::Clip {
            slot: idx(v, "m_nDataSlotIdx"),
            looping: flag(v, "m_bAllowLooping"),
            speed: v.float("m_flSpeedMultiplier").map_or(1.0, |s| s as f32),
            start_sync_event_offset: v.int("m_nStartSyncEventOffset").and_then(|o| i32::try_from(o).ok()).unwrap_or(0),
            reset_time: idx(v, "m_nResetTimeValueNodeIdx"),
            reverse: idx(v, "m_nPlayInReverseValueNodeIdx"),
            graph_events: ids(v, "m_graphEvents"),
        },
        "CNmAnimationPoseNode" => {
            let range = v.get("m_inputTimeRemapRange").map(|r| (float(r, "m_flMin"), float(r, "m_flMax")));
            Node::AnimationPose {
                slot: idx(v, "m_nDataSlotIdx"),
                time: idx(v, "m_nPoseTimeValueNodeIdx"),
                // An unset range is (max, min).
                remap: range.filter(|(lo, hi)| lo <= hi),
                user_time: float(v, "m_flUserSpecifiedTime"),
                frames: flag(v, "m_bUseFramesAsInput"),
            }
        }
        "CNmClipSelectorNode" | "CNmSelectorNode" => Node::Selector { options: indices(v, "m_optionNodeIndices"), conditions: indices(v, "m_conditionNodeIndices") },
        "CNmParameterizedClipSelectorNode" | "CNmParameterizedSelectorNode" => Node::ParameterizedSelector {
            options: indices(v, "m_optionNodeIndices"),
            weights: flag(v, "m_bHasWeightsSet").then(|| v.array("m_optionWeights").iter().map(|w| w.as_i64().and_then(|w| u32::try_from(w).ok()).unwrap_or(0)).collect()),
            parameter: req("m_parameterNodeIdx")?,
            ignore_invalid: flag(v, "m_bIgnoreInvalidOptions"),
        },
        "CNmBlend1DNode" => {
            let p = v.get("m_parameterization");
            let range = |r: Option<&Value>| r.map_or((0.0, 0.0), |r| (float(r, "m_flMin"), float(r, "m_flMax")));
            Node::Blend1D {
                sources: indices(v, "m_sourceNodeIndices"),
                parameter: req("m_nInputParameterValueNodeIdx")?,
                looping: flag(v, "m_bAllowLooping"),
                ranges: p
                    .map(|p| p.array("m_blendRanges"))
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|r| {
                        let (min, max) = range(r.get("m_parameterValueRange"));
                        Some(BlendRange { input0: idx(r, "m_nInputIdx0")?, input1: idx(r, "m_nInputIdx1")?, min, max })
                    })
                    .collect(),
                range: range(p.and_then(|p| p.get("m_parameterRange"))),
            }
        }
        "CNmLayerBlendNode" => Node::LayerBlend {
            base: req("m_nBaseNodeIdx")?,
            layers: v
                .array("m_layerDefinition")
                .iter()
                .map(|l| {
                    Ok(Layer {
                        input: required(l, "m_nInputNodeIdx", class)?,
                        weight: idx(l, "m_nWeightValueNodeIdx"),
                        bone_mask: idx(l, "m_nBoneMaskValueNodeIdx"),
                        synchronized: flag(l, "m_bIsSynchronized"),
                        ignore_events: flag(l, "m_bIgnoreEvents"),
                        state_machine_layer: flag(l, "m_bIsStateMachineLayer"),
                        mode: if l.str("m_blendMode") == Some("Additive") { LayerMode::Additive } else { LayerMode::Overlay },
                    })
                })
                .collect::<Result<_>>()?,
        },
        "CNmScaleNode" => Node::Scale { child: req("m_nChildNodeIdx")?, mask: req("m_nMaskNodeIdx")?, enable: idx(v, "m_nEnableNodeIdx") },
        "CNmSpeedScaleNode" => Node::SpeedScale { child: req("m_nChildNodeIdx")?, input: idx(v, "m_nInputValueNodeIdx"), default: v.float("m_flDefaultInputValue").map_or(1.0, |d| d as f32) },
        "CNmReferencedGraphNode" => Node::ReferencedGraph { graph: idx(v, "m_nReferencedGraphIdx"), fallback: idx(v, "m_nFallbackNodeIdx") },
        "CNmStateMachineNode" => Node::StateMachine {
            states: v
                .array("m_stateDefinitions")
                .iter()
                .map(|s| {
                    Ok(SmState {
                        state: required(s, "m_nStateNodeIdx", class)?,
                        entry_condition: idx(s, "m_nEntryConditionNodeIdx"),
                        transitions: s
                            .array("m_transitionDefinitions")
                            .iter()
                            .map(|t| {
                                Ok(SmTransition {
                                    target_state: required(t, "m_nTargetStateIdx", class)?,
                                    condition: required(t, "m_nConditionNodeIdx", class)?,
                                    transition: required(t, "m_nTransitionNodeIdx", class)?,
                                    can_be_forced: flag(t, "m_bCanBeForced"),
                                })
                            })
                            .collect::<Result<_>>()?,
                    })
                })
                .collect::<Result<_>>()?,
            default: idx(v, "m_nDefaultStateIndex").unwrap_or(0),
        },
        "CNmStateNode" => Node::State {
            child: idx(v, "m_nChildNodeIdx"),
            entry_events: ids(v, "m_entryEvents"),
            execute_events: ids(v, "m_executeEvents"),
            exit_events: ids(v, "m_exitEvents"),
            timed_remaining: timed(v, "m_timedRemainingEvents"),
            timed_elapsed: timed(v, "m_timedElapsedEvents"),
            layer_weight: idx(v, "m_nLayerWeightNodeIdx"),
            layer_bone_mask: idx(v, "m_nLayerBoneMaskNodeIdx"),
            off: flag(v, "m_bIsOffState"),
            actual_elapsed_time: flag(v, "m_bUseActualElapsedTimeInStateForTimedEvents"),
        },
        "CNmTransitionNode" => Node::Transition {
            target: req("m_nTargetStateNodeIdx")?,
            duration: float(v, "m_flDuration"),
            duration_override: idx(v, "m_nDurationOverrideNodeIdx"),
            time_offset: float(v, "m_flTimeOffset"),
            time_offset_override: idx(v, "m_timeOffsetOverrideNodeIdx"),
            options: flags(v, "m_transitionOptions"),
            target_sync_id: idx(v, "m_targetSyncIDNodeIdx"),
            easing: if v.str("m_blendWeightEasing") == Some("InOutQuad") { Easing::InOutQuad } else { Easing::Linear },
            start_bone_mask: idx(v, "m_startBoneMaskNodeIdx"),
            bone_mask_blend_in: v.get("m_boneMaskBlendInTimePercentage").map_or(0.0, |p| float(p, "m_flValue")),
        },
        "CNmTwoBoneIKNode" => Node::TwoBoneIk {
            child: req("m_nChildNodeIdx")?,
            effector: id(v, "m_effectorBoneID"),
            target: req("m_nEffectorTargetNodeIdx")?,
            enabled: idx(v, "m_nEnabledNodeIdx"),
            blend_time: float(v, "m_flBlendTimeSeconds"),
        },
        "CNmSnapWeaponNode" => Node::SnapWeapon { child: req("m_nChildNodeIdx")?, flashed: idx(v, "m_nFlashedAmountNodeIdx"), category: idx(v, "m_nWeaponCategoryNodeIdx"), weapon_type: idx(v, "m_nWeaponTypeNodeIdx") },
        "CNmIDBasedSelectorNode" | "CNmIDBasedClipSelectorNode" => Node::IdSelector {
            options: indices(v, "m_optionNodeIndices"),
            ids: ids(v, "m_optionIDs"),
            parameter: req("m_nParameterNodeIdx")?,
            fallback: idx(v, "m_nFallbackNodeIdx"),
            ignore_invalid: flag(v, "m_bIgnoreInvalidOptions"),
        },
        "CNmIDToFloatNode" => Node::IdToFloat { input: req("m_nInputValueNodeIdx")?, ids: ids(v, "m_IDs"), values: v.floats("m_values"), default: float(v, "m_defaultValue") },
        // (A target in the world's space would need the character's place in it.)
        "CNmChainLookatNode" if !flag(v, "m_bIsTargetInWorldSpace") => Node::ChainLookat {
            child: req("m_nChildNodeIdx")?,
            effector: id(v, "m_endEffectorBoneID"),
            forward: vector(v, "m_endEffectorForwardAxis"),
            target: req("m_nLookatTargetNodeIdx")?,
            enabled: idx(v, "m_nEnabledNodeIdx"),
            blend_time: float(v, "m_flBlendTimeSeconds"),
            shares: v.floats("m_chainWeights"),
        },
        "CNmReferencePoseNode" => Node::ReferencePose,
        "CNmConstTargetNode" => Node::ConstTarget(v.get("m_value").filter(|t| flag(t, "m_bIsBoneTarget") && flag(t, "m_bIsSet")).map(|t| id(t, "m_boneID"))),
        other => Node::Unsupported(other.to_owned()),
    })
}

impl Graph {
    pub fn parse(res: &Resource) -> Result<Self> {
        Self::from_value(&kv3::parse(res.data(b"DATA").ok_or_else(|| malformed(WHAT, "graph without DATA"))?)?)
    }

    fn from_value(v: &Value) -> Result<Self> {
        let nodes = v.array("m_nodes").iter().map(node).collect::<Result<Vec<_>>>()?;
        let root = idx(v, "m_nRootNodeIdx").filter(|&r| r < nodes.len()).ok_or_else(|| malformed(WHAT, "no root node"))?;
        let virtual_parameters = strings(v, "m_virtualParameterIDs").into_iter().zip(indices(v, "m_virtualParameterNodeIndices")).collect();
        Ok(Self {
            variation: v.str("m_variationID").unwrap_or_default().to_owned(),
            skeleton: v.str("m_skeleton").unwrap_or_default().to_owned(),
            root,
            nodes,
            parameters: strings(v, "m_controlParameterIDs"),
            virtual_parameters,
            resources: strings(v, "m_resources"),
            referenced_graphs: v.array("m_referencedGraphSlots").iter().filter_map(|s| idx(s, "m_dataSlotIdx")).collect(),
            paths: strings(v, "m_nodePaths"),
        })
    }

    /// The control parameter `id`'s node.
    pub fn parameter(&self, id: &str) -> Option<usize> {
        self.parameters.iter().position(|p| p == id).or_else(|| self.virtual_parameters.iter().find(|(p, _)| p == id).map(|&(_, n)| n))
    }

    /// The resource data slot `slot` names, if any.
    pub fn resource(&self, slot: Option<usize>) -> Option<&str> {
        slot.and_then(|s| self.resources.get(s)).map(String::as_str).filter(|r| !r.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kv3::Value;

    fn obj(pairs: &[(&str, Value)]) -> Value {
        Value::Object(pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
    }

    fn s(v: &str) -> Value {
        Value::String(v.to_owned())
    }

    #[test]
    fn graph_reads_nodes_parameters_and_transition_options() {
        let transition = obj(&[
            ("_class", s("CNmTransitionNode::CDefinition")),
            ("m_nTargetStateNodeIdx", Value::Int(2)),
            ("m_nDurationOverrideNodeIdx", Value::Int(-1)),
            ("m_flDuration", Value::Float(0.2)),
            ("m_transitionOptions", obj(&[("m_flags", Value::Int(40))])),
            ("m_targetSyncIDNodeIdx", Value::Int(1)),
            ("m_blendWeightEasing", s("InOutQuad")),
        ]);
        let doc = obj(&[
            ("m_variationID", s("ak47")),
            ("m_nRootNodeIdx", Value::Int(2)),
            ("m_controlParameterIDs", Value::Array(vec![s("action")])),
            (
                "m_nodes",
                Value::Array(vec![
                    obj(&[("_class", s("CNmControlParameterIDNode::CDefinition"))]),
                    obj(&[("_class", s("CNmConstIDNode::CDefinition")), ("m_value", s("WPN_INSPECT_LOOP"))]),
                    obj(&[("_class", s("CNmStateNode::CDefinition")), ("m_nChildNodeIdx", Value::Int(-1)), ("m_bIsOffState", Value::Bool(true))]),
                    transition,
                    obj(&[("_class", s("CNmFootIKNode::CDefinition"))]),
                ]),
            ),
            ("m_resources", Value::Array(vec![s(""), s("a.vnmclip")])),
        ]);
        let g = Graph::from_value(&doc).expect("graph");
        assert_eq!((g.variation.as_str(), g.root, g.parameter("action")), ("ak47", 2, Some(0)));
        assert_eq!(g.nodes[1], Node::ConstId("WPN_INSPECT_LOOP".into()));
        let Node::State { child, off, .. } = &g.nodes[2] else { panic!("state") };
        assert_eq!((*child, *off), (None, true));
        let Node::Transition { options, target_sync_id, easing, duration_override, .. } = &g.nodes[3] else { panic!("transition") };
        assert_eq!(*options, transition::MATCH_SOURCE_TIME | transition::MATCH_SYNC_EVENT_ID);
        assert_eq!((*target_sync_id, *easing, *duration_override), (Some(1), Easing::InOutQuad, None));
        assert_eq!(g.nodes[4], Node::Unsupported("CNmFootIKNode".into()));
        assert_eq!((g.resource(Some(0)), g.resource(Some(1)), g.resource(None)), (None, Some("a.vnmclip"), None));
    }

    #[test]
    fn graph_reads_a_look_at_a_target_and_a_number_by_id() {
        let looks = |world: bool| {
            node(&obj(&[
                ("_class", s("CNmChainLookatNode::CDefinition")),
                ("m_nChildNodeIdx", Value::Int(4)),
                ("m_endEffectorBoneID", s("head")),
                ("m_endEffectorForwardAxis", Value::Array(vec![Value::Float(1.0), Value::Float(0.0), Value::Float(0.0)])),
                ("m_nLookatTargetNodeIdx", Value::Int(7)),
                ("m_nEnabledNodeIdx", Value::Int(-1)),
                ("m_flBlendTimeSeconds", Value::Float(0.25)),
                ("m_chainWeights", Value::Array(vec![Value::Float(0.25), Value::Float(0.75)])),
                ("m_bIsTargetInWorldSpace", Value::Bool(world)),
            ]))
        };
        let expected = Node::ChainLookat { child: 4, effector: "head".into(), forward: [1.0, 0.0, 0.0], target: 7, enabled: None, blend_time: 0.25, shares: vec![0.25, 0.75] };
        assert_eq!(looks(false).expect("look"), expected);
        // One that looks at a place in the world is not played: the pose has none.
        assert_eq!(looks(true).expect("look"), Node::Unsupported("CNmChainLookatNode".into()));
        let stage = node(&obj(&[
            ("_class", s("CNmIDToFloatNode::CDefinition")),
            ("m_nInputValueNodeIdx", Value::Int(5)),
            ("m_defaultValue", Value::Float(0.0)),
            ("m_IDs", Value::Array(vec![s("lifestage_chick"), s("lifestage_adult")])),
            ("m_values", Value::Array(vec![Value::Float(1.0), Value::Float(3.0)])),
        ]));
        assert_eq!(stage.expect("number"), Node::IdToFloat { input: 5, ids: vec!["lifestage_chick".into(), "lifestage_adult".into()], values: vec![1.0, 3.0], default: 0.0 });
        assert_eq!(node(&obj(&[("_class", s("CNmControlParameterVectorNode::CDefinition"))])).expect("parameter"), Node::Parameter(ParameterType::Vector));
    }
}
