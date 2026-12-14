//! Composite materials (`*.vcompmat_c`, a `CCompositeMaterialEditorDoc`): how a skin is made of
//! a target material (the gun's, the glove's), the paint's material and loose variables (the
//! item's wear and pattern seed). Procedures apply to target materials that carry an attribute;
//! each names its input containers by alias and runs property mutators that build the output
//! material, rendering some of its textures with the paint's composite shader. A procedure may
//! include others (the shared recipe), its containers taking the place of theirs.

use crate::error::{Result, malformed};
use crate::kv3::{self, Value};
use crate::resource::Resource;

const WHAT: &str = "composite material";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CompositeMaterial {
    pub procedures: Vec<Procedure>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Procedure {
    /// Tests on the target material's attributes, all of which must pass.
    pub filters: Vec<MatchFilter>,
    /// Composite materials whose procedures run with this one's containers.
    pub includes: Vec<String>,
    pub containers: Vec<Container>,
    pub mutators: Vec<Mutator>,
}

/// `MATCH_FILTER_MATERIAL_ATTRIBUTE_EXISTS`: the target has `attribute` (`composite_inputs`,
/// `composite_target`), or — `pass_when_true` false — has not (`scope_material`: the gun's
/// body, not its scope).
#[derive(Debug, Clone, PartialEq)]
pub struct MatchFilter {
    pub attribute: String,
    pub pass_when_true: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Container {
    pub alias: String,
    pub source: Source,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// The material being skinned.
    Target,
    /// The material being skinned as the instance draws it.
    TargetInstance,
    /// The material named by one of the target's string attributes.
    MaterialFromTargetAttr(String),
    /// One variable, valued by the target's attribute of that name.
    VariableFromTargetAttr(String),
    /// A material by path (`….vmat`).
    Material(String),
    Loose(Vec<Variable>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    pub name: String,
    pub value: VariableValue,
    /// Per-component bounds a random roll picks within.
    pub bounds: Option<([f32; 4], [f32; 4])>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VariableValue {
    Int(i64),
    Bool(bool),
    /// Up to four floats; a colour is its 0–255 channels over 255.
    Float([f32; 4]),
    /// A texture resource; `color` when the material declares it a colour input
    /// (`INPUT_TEXTURE_TYPE_COLOR`, read as sRGB whatever the shader's slot says).
    Texture { path: String, color: bool },
    Material(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub container: String,
    pub variable: String,
    /// `Some(value)` compares, `None` tests existence.
    pub equals: Option<String>,
    /// `false` passes when the test fails.
    pub pass_when_true: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mutator {
    pub kind: MutatorKind,
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MutatorKind {
    Init { container: String },
    CopyProperty { container: String, property: String, target: String },
    CopyMatchingKeys { container: String },
    SetValue(Variable),
    GenerateTexture { target: String, container: String, resolution: u32, instructions: Vec<Mutator> },
    RandomRoll { seed: String, variables: Vec<String> },
    Conditional(Vec<Mutator>),
    /// A mutator this reader does not know (its type).
    Unknown(String),
}

impl CompositeMaterial {
    pub fn parse(res: &Resource) -> Result<Self> {
        let data = kv3::parse(res.data(b"DATA").ok_or_else(|| malformed(WHAT, "no DATA block"))?)?;
        Ok(Self::from_value(&data))
    }

    pub fn from_value(data: &Value) -> Self {
        let procedures = data.array("m_Points").iter().flat_map(|p| p.array("m_vecCompositeMaterialAssemblyProcedures")).map(procedure).collect();
        Self { procedures }
    }
}

fn text(v: &Value, key: &str) -> String {
    v.str(key).unwrap_or_default().to_owned()
}

fn procedure(p: &Value) -> Procedure {
    Procedure {
        filters: p
            .array("m_vecMatchFilters")
            .iter()
            .filter(|f| f.str("m_nCompositeMaterialMatchFilterType") == Some("MATCH_FILTER_MATERIAL_ATTRIBUTE_EXISTS"))
            .map(|f| MatchFilter { attribute: text(f, "m_strMatchFilter"), pass_when_true: f.get("m_bPassWhenTrue").and_then(Value::as_bool).unwrap_or(true) })
            .collect(),
        includes: p.array("m_vecCompMatIncludes").iter().filter_map(|i| i.as_str().map(str::to_owned)).collect(),
        containers: p.array("m_vecCompositeInputContainers").iter().filter_map(container).collect(),
        mutators: mutators(p.array("m_vecPropertyMutators")),
    }
}

fn container(c: &Value) -> Option<Container> {
    let source = match c.str("m_nCompositeMaterialInputContainerSourceType")? {
        "CONTAINER_SOURCE_TYPE_TARGET_MATERIAL" => Source::Target,
        "CONTAINER_SOURCE_TYPE_TARGET_INSTANCE_MATERIAL" => Source::TargetInstance,
        "CONTAINER_SOURCE_TYPE_MATERIAL_FROM_TARGET_ATTR" => Source::MaterialFromTargetAttr(text(c, "m_strAttrName")),
        "CONTAINER_SOURCE_TYPE_VARIABLE_FROM_TARGET_ATTR" => Source::VariableFromTargetAttr(text(c, "m_strAttrNameForVar")),
        "CONTAINER_SOURCE_TYPE_SPECIFIC_MATERIAL" => Source::Material(text(c, "m_strSpecificContainerMaterial")),
        "CONTAINER_SOURCE_TYPE_LOOSE_VARIABLES" => Source::Loose(c.array("m_vecLooseVariables").iter().filter_map(variable).collect()),
        other => {
            log::debug!("{WHAT}: container source {other} skipped");
            return None;
        }
    };
    Some(Container { alias: text(c, "m_strAlias"), source })
}

fn variable(v: &Value) -> Option<Variable> {
    let axes = ["X", "Y", "Z", "W"];
    let floats = |suffix: &str| axes.map(|a| v.float(&format!("m_flValueFloat{a}{suffix}")).unwrap_or(0.0) as f32);
    let value = match v.str("m_nVariableType")? {
        "LOOSE_VARIABLE_TYPE_INTEGER1" => VariableValue::Int(v.int("m_nValueIntX").unwrap_or(0)),
        "LOOSE_VARIABLE_TYPE_BOOLEAN" => VariableValue::Bool(v.get("m_bValueBoolean").and_then(Value::as_bool).unwrap_or(false)),
        "LOOSE_VARIABLE_TYPE_FLOAT1" | "LOOSE_VARIABLE_TYPE_FLOAT2" | "LOOSE_VARIABLE_TYPE_FLOAT3" | "LOOSE_VARIABLE_TYPE_FLOAT4" => VariableValue::Float(floats("")),
        "LOOSE_VARIABLE_TYPE_COLOR4" => {
            let c = v.array("m_cValueColor4");
            VariableValue::Float([0, 1, 2, 3].map(|i| c.get(i).and_then(Value::as_f64).map_or(1.0, |x| x as f32 / 255.0)))
        }
        "LOOSE_VARIABLE_TYPE_RESOURCE_TEXTURE" => VariableValue::Texture { path: text(v, "m_strTextureRuntimeResourcePath"), color: v.str("m_nTextureType") == Some("INPUT_TEXTURE_TYPE_COLOR") },
        "LOOSE_VARIABLE_TYPE_RESOURCE_MATERIAL" => VariableValue::Material(text(v, "m_strResourceMaterial")),
        other => {
            log::debug!("{WHAT}: variable type {other} skipped");
            return None;
        }
    };
    let bounded = v.get("m_bHasFloatBounds").and_then(Value::as_bool).unwrap_or(false);
    Some(Variable { name: text(v, "m_strName"), value, bounds: bounded.then(|| (floats("_Min"), floats("_Max"))) })
}

fn mutators(list: &[Value]) -> Vec<Mutator> {
    list.iter().map(mutator).collect()
}

fn mutator(m: &Value) -> Mutator {
    let kind = match m.str("m_nMutatorCommandType").unwrap_or_default() {
        "COMP_MAT_PROPERTY_MUTATOR_INIT" => MutatorKind::Init { container: text(m, "m_strInitWith_Container") },
        "COMP_MAT_PROPERTY_MUTATOR_COPY_PROPERTY" => MutatorKind::CopyProperty {
            container: text(m, "m_strCopyProperty_InputContainerSrc"),
            property: text(m, "m_strCopyProperty_InputContainerProperty"),
            target: text(m, "m_strCopyProperty_TargetProperty"),
        },
        "COMP_MAT_PROPERTY_MUTATOR_COPY_MATCHING_KEYS" => MutatorKind::CopyMatchingKeys { container: text(m, "m_strCopyMatchingKeys_InputContainerSrc") },
        "COMP_MAT_PROPERTY_MUTATOR_SET_VALUE" => match m.get("m_nSetValue_Value").and_then(variable) {
            Some(v) => MutatorKind::SetValue(v),
            None => MutatorKind::Unknown("SET_VALUE without a value".to_owned()),
        },
        "COMP_MAT_PROPERTY_MUTATOR_GENERATE_TEXTURE" => MutatorKind::GenerateTexture {
            target: text(m, "m_strGenerateTexture_TargetParam"),
            container: text(m, "m_strGenerateTexture_InitialContainer"),
            resolution: m.int("m_nResolution").and_then(|r| u32::try_from(r).ok()).unwrap_or(1024),
            instructions: mutators(m.array("m_vecTexGenInstructions")),
        },
        "COMP_MAT_PROPERTY_MUTATOR_RANDOM_ROLL_INPUT_VARIABLES" => MutatorKind::RandomRoll {
            seed: text(m, "m_strRandomRollInputVars_SeedInputVar"),
            variables: m.array("m_vecRandomRollInputVars_InputVarsToRoll").iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        },
        "COMP_MAT_PROPERTY_MUTATOR_CONDITIONAL_MUTATORS" => MutatorKind::Conditional(mutators(m.array("m_vecConditionalMutators"))),
        other => MutatorKind::Unknown(other.to_owned()),
    };
    let conditions = m
        .array("m_vecConditions")
        .iter()
        .map(|c| Condition {
            container: text(c, "m_strMutatorConditionContainerName"),
            variable: text(c, "m_strMutatorConditionContainerVarName"),
            equals: (c.str("m_nMutatorCondition") != Some("COMP_MAT_MUTATOR_CONDITION_INPUT_CONTAINER_VALUE_EXISTS")).then(|| text(c, "m_strMutatorConditionContainerVarValue")),
            pass_when_true: c.get("m_bPassWhenTrue").and_then(Value::as_bool).unwrap_or(true),
        })
        .collect();
    Mutator { kind, conditions }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Value {
        Value::String(v.to_owned())
    }

    fn obj(members: &[(&str, Value)]) -> Value {
        Value::Object(members.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
    }

    #[test]
    fn procedures_read_containers_mutators_and_conditions() {
        let roll = obj(&[
            ("m_nMutatorCommandType", s("COMP_MAT_PROPERTY_MUTATOR_RANDOM_ROLL_INPUT_VARIABLES")),
            ("m_strRandomRollInputVars_SeedInputVar", s("econ_instance.g_nRandomSeed")),
            ("m_vecRandomRollInputVars_InputVarsToRoll", Value::Array(vec![s("grunge_wear.g_vWearTexCoordOffset.xy")])),
            (
                "m_vecConditions",
                Value::Array(vec![obj(&[
                    ("m_nMutatorCondition", s("COMP_MAT_MUTATOR_CONDITION_INPUT_CONTAINER_VALUE_EQUALS")),
                    ("m_strMutatorConditionContainerName", s("material_seed")),
                    ("m_strMutatorConditionContainerVarName", s("seed_offset")),
                    ("m_strMutatorConditionContainerVarValue", s("1")),
                    ("m_bPassWhenTrue", Value::Bool(false)),
                ])]),
            ),
        ]);
        let wear = obj(&[
            ("m_strName", s("g_vWearTexCoordOffset")),
            ("m_nVariableType", s("LOOSE_VARIABLE_TYPE_FLOAT2")),
            ("m_bHasFloatBounds", Value::Bool(true)),
            ("m_flValueFloatX", Value::Float(0.25)),
            ("m_flValueFloatX_Max", Value::Float(1.0)),
            ("m_flValueFloatY_Max", Value::Float(0.5)),
        ]);
        let generate = obj(&[
            ("m_nMutatorCommandType", s("COMP_MAT_PROPERTY_MUTATOR_GENERATE_TEXTURE")),
            ("m_strGenerateTexture_TargetParam", s("g_tColor")),
            ("m_strGenerateTexture_InitialContainer", s("paint")),
            ("m_nResolution", Value::Int(4096)),
            ("m_vecTexGenInstructions", Value::Array(vec![obj(&[("m_nMutatorCommandType", s("COMP_MAT_PROPERTY_MUTATOR_COPY_MATCHING_KEYS")), ("m_strCopyMatchingKeys_InputContainerSrc", s("composite_inputs"))])])),
        ]);
        let doc = obj(&[(
            "m_Points",
            Value::Array(vec![obj(&[(
                "m_vecCompositeMaterialAssemblyProcedures",
                Value::Array(vec![obj(&[
                    (
                        "m_vecMatchFilters",
                        Value::Array(vec![
                            obj(&[("m_nCompositeMaterialMatchFilterType", s("MATCH_FILTER_MATERIAL_ATTRIBUTE_EXISTS")), ("m_strMatchFilter", s("composite_inputs"))]),
                            obj(&[("m_nCompositeMaterialMatchFilterType", s("MATCH_FILTER_MATERIAL_ATTRIBUTE_EXISTS")), ("m_strMatchFilter", s("scope_material")), ("m_bPassWhenTrue", Value::Bool(false))]),
                        ]),
                    ),
                    (
                        "m_vecCompositeInputContainers",
                        Value::Array(vec![
                            obj(&[("m_nCompositeMaterialInputContainerSourceType", s("CONTAINER_SOURCE_TYPE_MATERIAL_FROM_TARGET_ATTR")), ("m_strAttrName", s("composite_inputs")), ("m_strAlias", s("composite_inputs"))]),
                            obj(&[("m_nCompositeMaterialInputContainerSourceType", s("CONTAINER_SOURCE_TYPE_LOOSE_VARIABLES")), ("m_strAlias", s("grunge_wear")), ("m_vecLooseVariables", Value::Array(vec![wear]))]),
                        ]),
                    ),
                    ("m_vecPropertyMutators", Value::Array(vec![roll, generate, obj(&[("m_nMutatorCommandType", s("COMP_MAT_PROPERTY_MUTATOR_DRAW_TEXT"))])])),
                ])]),
            )])]),
        )]);
        let c = CompositeMaterial::from_value(&doc);
        let p = &c.procedures[0];
        let filter = |attribute: &str, pass_when_true| MatchFilter { attribute: attribute.into(), pass_when_true };
        assert_eq!(p.filters, [filter("composite_inputs", true), filter("scope_material", false)]);
        assert_eq!(p.containers[0].source, Source::MaterialFromTargetAttr("composite_inputs".into()));
        let Source::Loose(vars) = &p.containers[1].source else { panic!("loose") };
        assert_eq!(vars[0].value, VariableValue::Float([0.25, 0.0, 0.0, 0.0]));
        assert_eq!(vars[0].bounds, Some(([0.0; 4], [1.0, 0.5, 0.0, 0.0])));
        assert_eq!(p.mutators[0].conditions[0], Condition { container: "material_seed".into(), variable: "seed_offset".into(), equals: Some("1".into()), pass_when_true: false });
        let MutatorKind::GenerateTexture { resolution, instructions, .. } = &p.mutators[1].kind else { panic!("generate") };
        assert_eq!(*resolution, 4096);
        assert_eq!(instructions[0].kind, MutatorKind::CopyMatchingKeys { container: "composite_inputs".into() });
        assert_eq!(p.mutators[2].kind, MutatorKind::Unknown("COMP_MAT_PROPERTY_MUTATOR_DRAW_TEXT".into()));
    }
}
