//! Compiled shaders (`shaders/vfx/<shader>_vulkan_50_<features|vs|ps>.vcs` in
//! `shaders_vulkan_dir.vpk`). Each is a resource whose `DATA` block (binary KV3) describes the
//! program: its static combos, its variables (with the compiled dynamic expressions that derive
//! some of them from material parameters). A stage's file goes on with its static combos'
//! bytecode blocks, zstd-compressed with one of two dictionaries the engine's material system
//! carries; a block holds one SPIR-V module per dynamic combo. The features file lists the
//! material's `F_*` switches the stages' static combos follow.

use std::sync::Arc;

use crate::Vpk;
use crate::compress;
use crate::error::{Result, malformed};
use crate::kv3::{self, Value};
use crate::resource::Resource;

const WHAT: &str = "shader";
const SPIRV_MAGIC: u32 = 0x0723_0203;
/// A zstd dictionary's magic number, then the two dictionary ids the shaders use.
const DICT_MAGIC: u32 = 0xEC30_A437;
const DICT_IDS: [u32; 2] = [0x2BC2_FA87, 0x255D_F362];
/// The dictionaries are 64 KiB.
const DICT_LEN: usize = 65536;

/// The zstd dictionaries compressed shader blocks may need, found in the engine's material
/// system library by their magic number and id.
pub struct Dictionaries {
    dicts: [Option<Vec<u8>>; 2],
}

impl Dictionaries {
    pub fn find(library: &[u8]) -> Self {
        let find = |id: u32| {
            let mut pattern = DICT_MAGIC.to_le_bytes().to_vec();
            pattern.extend_from_slice(&id.to_le_bytes());
            library.windows(8).position(|w| w == pattern.as_slice()).and_then(|at| library.get(at..at + DICT_LEN)).map(<[u8]>::to_vec)
        };
        Self { dicts: DICT_IDS.map(find) }
    }
}

/// A shader variable (`m_variableDescriptionArray`).
#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    pub name: String,
    /// `m_type`: 1–4 float1–4, 5–8 int1–4, 9 bool, textures and others above.
    pub kind: i64,
    pub float_default: [f32; 4],
    pub int_default: [i64; 4],
    /// The compiled dynamic expression deriving it (empty: the material parameter itself).
    pub expression: Vec<u8>,
    /// A texture's `m_inputColorSpace`.
    pub color_space: i64,
    /// A texture read as sRGB (`SrgbRead(true)`: bit 0 of `m_nTypeSpecificBits`).
    pub srgb_read: bool,
}

impl Variable {
    /// The default as four floats (ints and bools converted).
    pub fn default_value(&self) -> [f32; 4] {
        match self.kind {
            5..=9 => self.int_default.map(|i| i as f32),
            _ => self.float_default,
        }
    }
}

/// A static combo (`S_PAINT_STYLE`).
#[derive(Debug, Clone, PartialEq)]
pub struct StaticCombo {
    pub name: String,
    /// Its weight in the static combo id, and its largest value.
    pub multiplier: i64,
    pub max: i64,
    /// The feature (index into [`Program::features`] of the features file) it follows, if any.
    pub feature: Option<usize>,
}

/// Where a program's bytecode is: in the file's bytes, held whole, or in the file in its
/// package, read a combo's block at a time (the character shader's pixel program is a third
/// of a gigabyte, all but a hundredth of it the bytecode of combos nothing draws).
enum Code {
    Held(Vec<u8>),
    Package { vpk: Arc<Vpk>, path: String },
}

impl Code {
    /// `len` bytes at `at` in the file.
    fn read(&self, at: usize, len: usize) -> Result<Vec<u8>> {
        let past = || malformed(WHAT, "bytecode block past the file");
        match self {
            Code::Held(bytes) => bytes.get(at..at + len).map(<[u8]>::to_vec).ok_or_else(past),
            Code::Package { vpk, path } => vpk.read_range(path, at, len).and_then(|b| if b.len() == len { Ok(b) } else { Err(past()) }),
        }
    }
}

pub struct Program {
    code: Code,
    file_size: usize,
    pub variables: Vec<Variable>,
    /// The static combos (in a features file: the features, `F_*`).
    pub combos: Vec<StaticCombo>,
    /// The dynamic combos (`D_*`), which the engine picks per draw.
    pub dynamic: Vec<StaticCombo>,
    /// A vertex shader's inputs: name and D3D semantic (`vPositionSs`, `POSITION`), from its
    /// first input signature.
    pub inputs: Vec<(String, String)>,
    combo_ids: Vec<i64>,
    combo_data: Combos,
    byte_code: Vec<ByteCode>,
}

/// The static combos as the file describes them (`m_staticComboData`), kept as numbers alone
/// and end to end: a program has tens of thousands, each a few numbers.
#[derive(Default)]
struct Combos {
    /// Each combo's bytecode block (`m_nByteCodeDataIdx`; `u32::MAX`: none) and where its
    /// numbers end in `modules`, `dynamic_ids`, `vars` and `refs` (they begin where the combo
    /// before ends).
    spans: Vec<(u32, [u32; 4])>,
    /// `m_byteCodeIndex`: each dynamic combo's module in the block (none: one each).
    modules: Vec<u32>,
    /// `m_dynamicComboIDs` (none: every dynamic combo compiled).
    dynamic_ids: Vec<i64>,
    /// `m_dynamicComboVars`: where the variables go, packed ([`Program::layout`]).
    vars: Vec<u32>,
    /// `m_dynamicComboVarsRef`, a dynamic combo each: its stretch of `vars` (start, count) and
    /// where the render states and the constants begin in it.
    refs: Vec<[u32; 4]>,
}

/// One static combo of [`Combos`].
#[derive(Clone, Copy)]
struct Combo<'a> {
    byte_code: Option<u32>,
    modules: &'a [u32],
    dynamic_ids: &'a [i64],
    vars: &'a [u32],
    refs: &'a [[u32; 4]],
}

impl Combos {
    fn parse(combos: &[Value]) -> Combos {
        let mut all = Combos::default();
        for v in combos {
            let ints = |key: &str| v.array(key).iter().filter_map(Value::as_i64);
            let field = |r: &Value, key: &str| r.int(key).unwrap_or(0).max(0) as u32;
            all.modules.extend(ints("m_byteCodeIndex").map(|i| i.max(0) as u32));
            all.dynamic_ids.extend(ints("m_dynamicComboIDs"));
            all.vars.extend(ints("m_dynamicComboVars").map(|e| e as u32));
            all.refs.extend(
                v.array("m_dynamicComboVarsRef")
                    .iter()
                    .map(|r| [field(r, "m_indexAndRegisterOffsetStart"), field(r, "m_indexAndRegisterOffsetCount"), field(r, "m_nFirstRenderStateElement"), field(r, "m_nFirstConstantElement")]),
            );
            let byte_code = v.int("m_nByteCodeDataIdx").and_then(|i| u32::try_from(i).ok()).unwrap_or(u32::MAX);
            all.spans.push((byte_code, [all.modules.len() as u32, all.dynamic_ids.len() as u32, all.vars.len() as u32, all.refs.len() as u32]));
        }
        all.modules.shrink_to_fit();
        all.dynamic_ids.shrink_to_fit();
        all.vars.shrink_to_fit();
        all.refs.shrink_to_fit();
        all
    }

    fn get(&self, combo: usize) -> Option<Combo<'_>> {
        let &(byte_code, end) = self.spans.get(combo)?;
        let start = combo.checked_sub(1).and_then(|before| self.spans.get(before)).map_or([0; 4], |s| s.1);
        let span = |k: usize| start[k] as usize..end[k] as usize;
        Some(Combo {
            byte_code: (byte_code != u32::MAX).then_some(byte_code),
            modules: self.modules.get(span(0))?,
            dynamic_ids: self.dynamic_ids.get(span(1))?,
            vars: self.vars.get(span(2))?,
            refs: self.refs.get(span(3))?,
        })
    }
}

/// A bytecode block (`m_byteCodeData`): where it is past the file's description, and where
/// each of its modules begins in it once unpacked.
struct ByteCode {
    offset: usize,
    modules: Vec<u32>,
}

/// Where a static combo's variables go.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    /// `_Globals_` members: variable and offset in 4-byte units.
    pub constants: Vec<(usize, u32)>,
    /// Textures and sampler states.
    pub resources: Vec<Slot>,
}

/// A texture (bound at `30 + slot`) or one state of a sampler (`14 + slot`) in a set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub variable: usize,
    pub set: u32,
    pub slot: u32,
}

impl Program {
    /// The program in `res`, a shader file read whole.
    pub fn parse(res: Resource) -> Result<Self> {
        let bytes = res.bytes().to_vec();
        Self::described(&res, Code::Held(bytes))
    }

    /// The program in shader file `path` of `vpk`: its description is read now, its bytecode
    /// where a combo is built.
    pub fn open(vpk: &Arc<Vpk>, path: &str) -> Result<Self> {
        // (The file's first word is the size of what describes it; the bytecode follows.)
        let head = vpk.read_prefix(path, 4)?;
        let described = head.get(..4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
        let res = Resource::parse(vpk.read_prefix(path, described)?)?;
        Self::described(&res, Code::Package { vpk: Arc::clone(vpk), path: path.to_owned() })
    }

    fn described(res: &Resource, code: Code) -> Result<Self> {
        let top = kv3::parse(res.data(b"DATA").ok_or_else(|| malformed(WHAT, "no DATA block"))?)?;
        // A features file nests its program description.
        let data = top.get("m_programData").unwrap_or(&top);
        let file_size = res.bytes().get(..4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
        let four = |v: &Value, key: &str| -> [f64; 4] {
            let a = v.array(key);
            [0, 1, 2, 3].map(|i| a.get(i).and_then(Value::as_f64).unwrap_or(0.0))
        };
        // A sampled texture's colour space is its channel processor's output.
        let processors: Vec<i64> = data.array("m_textureChannelProcessorArray").iter().map(|p| p.int("m_outputColorSpace").unwrap_or(0)).collect();
        let variables = data
            .array("m_variableDescriptionArray")
            .iter()
            .map(|v| Variable {
                name: v.str("m_szName").unwrap_or_default().to_owned(),
                kind: v.int("m_type").unwrap_or(0),
                float_default: four(v, "m_flDefault").map(|f| f as f32),
                int_default: four(v, "m_intDefault").map(|f| f as i64),
                expression: v.get("m_pCompiledExpression").and_then(Value::as_blob).unwrap_or_default().to_vec(),
                color_space: v
                    .array("m_nChannelInfoIndex")
                    .first()
                    .and_then(Value::as_i64)
                    .and_then(|i| usize::try_from(i).ok())
                    .and_then(|i| processors.get(i))
                    .copied()
                    .unwrap_or_else(|| v.int("m_inputColorSpace").unwrap_or(0)),
                srgb_read: v.int("m_nTypeSpecificBits").is_some_and(|b| b & 1 != 0),
            })
            .collect();
        let combos = data
            .array("m_staticComboArray")
            .iter()
            .map(|c| StaticCombo {
                name: c.str("m_szName").unwrap_or_default().to_owned(),
                multiplier: c.int("m_nComboIndexValue").unwrap_or(0),
                max: c.int("m_nMax").unwrap_or(0),
                feature: c.int("m_iFeatureIndex").and_then(|i| usize::try_from(i).ok()),
            })
            .collect();
        let dynamic = data
            .array("m_dynamicComboArray")
            .iter()
            .map(|c| StaticCombo { name: c.str("m_szName").unwrap_or_default().to_owned(), multiplier: c.int("m_nComboIndexValue").unwrap_or(0), max: c.int("m_nMax").unwrap_or(0), feature: None })
            .collect();
        Ok(Self {
            file_size,
            variables,
            combos,
            dynamic,
            inputs: data
                .array("m_vsInputSignatureArray")
                .first()
                .and_then(Value::as_array)
                .unwrap_or_default()
                .iter()
                .map(|i| (i.str("m_pName").unwrap_or_default().to_owned(), i.str("m_pD3DSemanticName").unwrap_or_default().to_owned()))
                .collect(),
            combo_ids: data.array("m_staticComboIDs").iter().filter_map(Value::as_i64).collect(),
            combo_data: Combos::parse(data.array("m_staticComboData")),
            byte_code: data
                .array("m_byteCodeData")
                .iter()
                .map(|b| ByteCode { offset: b.int("m_nOffs").unwrap_or(0).max(0) as usize, modules: b.array("m_offs").iter().filter_map(Value::as_i64).map(|o| o.max(0) as u32).collect() })
                .collect(),
            code,
        })
    }

    /// The static combo for these feature values (by [`StaticCombo::feature`] index), by index.
    pub fn combo(&self, features: &[i64]) -> Option<usize> {
        self.combo_with(features, &[])
    }

    /// The static combo for these feature values and the statics no feature sets
    /// (`S_SHADER_QUALITY`) by name (others 0), by index.
    pub fn combo_with(&self, features: &[i64], statics: &[(&str, i64)]) -> Option<usize> {
        let value = |c: &StaticCombo| c.feature.and_then(|f| features.get(f).copied()).or_else(|| statics.iter().find(|(n, _)| *n == c.name).map(|&(_, v)| v)).unwrap_or(0);
        let id: i64 = self.combos.iter().map(|c| value(c).clamp(0, c.max) * c.multiplier).sum();
        self.combo_ids.iter().position(|&c| c == id)
    }

    /// Static combo `combo`'s dynamic combo for these `D_*` values (others 0), as its index in
    /// the combo's per-dynamic-combo arrays: its place in `m_dynamicComboIDs`, or with that list
    /// empty (every dynamic combo compiled), the ID itself.
    pub fn dynamic_combo(&self, combo: usize, values: &[(&str, i64)]) -> Option<usize> {
        let id: i64 = self.dynamic.iter().map(|d| values.iter().find(|(n, _)| *n == d.name).map_or(0, |&(_, v)| v.clamp(0, d.max)) * d.multiplier).sum();
        let data = self.combo_data.get(combo)?;
        if data.dynamic_ids.is_empty() {
            return usize::try_from(id).ok().filter(|&i| i < data.refs.len());
        }
        data.dynamic_ids.iter().position(|&v| v == id)
    }

    /// The index in [`Program::spirv`] of static combo `combo`'s dynamic combo `dynamic`: the
    /// compiler shares one module between dynamic combos that compile alike
    /// (`m_byteCodeIndex`; without it, one module each).
    pub fn module_index(&self, combo: usize, dynamic: usize) -> usize {
        self.combo_data.get(combo).and_then(|c| c.modules.get(dynamic)).map_or(dynamic, |&i| i as usize)
    }

    /// Where static combo `combo`'s dynamic combo `dynamic` puts its variables
    /// (`m_dynamicComboVars`; each element packs the register offset or slot in its low half,
    /// the variable in the next 12 bits and the descriptor set in the top 4).
    pub fn layout(&self, combo: usize, dynamic: usize) -> Layout {
        let mut layout = Layout::default();
        let Some(c) = self.combo_data.get(combo) else { return layout };
        let Some(&[start, count, first_state, first_constant]) = c.refs.get(dynamic) else { return layout };
        let (first_state, first_constant) = (first_state as usize, first_constant as usize);
        let vars = c.vars.iter().skip(start as usize).take(count as usize);
        for (i, &e) in vars.enumerate() {
            let (low, variable, set) = (e & 0xFFFF, ((e >> 16) & 0xFFF) as usize, (e >> 28) & 0xF);
            if i >= first_constant {
                layout.constants.push((variable, low));
            } else if i >= first_state {
                layout.resources.push(Slot { variable, set, slot: low });
            }
        }
        layout
    }

    /// Every variable's value for a material: what its expression derives, else its parameter,
    /// else its default (vectors in the first four floats, matrices in all sixteen, see
    /// [`crate::vfxeval`]). `params` are the material's parameters (numbers as four floats),
    /// `features` its feature values in the features file's order.
    pub fn values(&self, params: &[(String, [f32; 4])], features: &[i64]) -> Vec<crate::vfxeval::Value> {
        let by_token: std::collections::HashMap<u32, [f32; 4]> = params.iter().map(|(name, v)| (crate::constraint::bone_hash(name), *v)).collect();
        let defaults: std::collections::HashMap<u32, [f32; 4]> = self.variables.iter().rev().map(|v| (crate::constraint::bone_hash(&v.name), v.default_value())).collect();
        let this = crate::vfxeval::this_token();
        self.variables
            .iter()
            .map(|v| {
                let own = by_token.get(&crate::constraint::bone_hash(&v.name)).copied().unwrap_or_else(|| v.default_value());
                let mut plain = [0.0; 16];
                plain[..4].copy_from_slice(&own);
                if v.expression.is_empty() {
                    return plain;
                }
                let env = Values { own, this, params: &by_token, defaults: &defaults, features };
                crate::vfxeval::eval(&v.expression, &env).unwrap_or_else(|e| {
                    log::warn!("shader variable {}: {e}", v.name);
                    plain
                })
            })
            .collect()
    }

    /// The SPIR-V of each dynamic combo of static combo `combo`.
    pub fn spirv(&self, combo: usize, dicts: &Dictionaries) -> Result<Vec<Vec<u8>>> {
        let c = self.combo_data.get(combo).ok_or_else(|| malformed(WHAT, format!("no static combo {combo}")))?;
        let index = c.byte_code.ok_or_else(|| malformed(WHAT, "static combo without bytecode"))? as usize;
        let block = self.byte_code.get(index).ok_or_else(|| malformed(WHAT, format!("bytecode block {index} missing")))?;
        let stream = self.block(self.file_size + block.offset, dicts)?;
        block.modules.windows(2).map(|w| stream.get(w[0] as usize..w[1] as usize).and_then(spirv_module).ok_or_else(|| malformed(WHAT, "no SPIR-V in a shader file"))).collect()
    }

    /// One bytecode block: `-type`, sizes, then the (compressed) bytes.
    fn block(&self, at: usize, dicts: &Dictionaries) -> Result<Vec<u8>> {
        let head = self.code.read(at, 12)?;
        let word = |i: usize| i32::from_le_bytes([head[i * 4], head[i * 4 + 1], head[i * 4 + 2], head[i * 4 + 3]]);
        let (kind, raw, packed) = (word(0), word(1).max(0) as usize, word(2).max(0) as usize);
        let data = self.code.read(at + 12, packed)?;
        let data = data.as_slice();
        match -kind {
            1 => Ok(data.to_vec()),
            2 => compress::zstd(data, raw, WHAT),
            3 | 5 => {
                let dict = dicts.dicts[usize::from(-kind == 5)].as_deref().ok_or_else(|| malformed(WHAT, "the material system's zstd dictionary was not found"))?;
                compress::zstd_dict(data, raw, dict, WHAT)
            }
            k => Err(malformed(WHAT, format!("bytecode compression {k}"))),
        }
    }
}

/// The SPIR-V module in a shader file: from its magic number to the end of its last function.
fn spirv_module(file: &[u8]) -> Option<Vec<u8>> {
    let words: Vec<u32> = file.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let start = words.iter().position(|&w| w == SPIRV_MAGIC)?;
    let mut at = start + 5;
    let mut end = None;
    while let Some(&w) = words.get(at) {
        let (count, op) = ((w >> 16) as usize, w & 0xFFFF);
        if count == 0 || at + count > words.len() {
            break;
        }
        at += count;
        // OpFunctionEnd.
        if op == 56 {
            end = Some(at);
        }
    }
    Some(words[start..end?].iter().flat_map(|w| w.to_le_bytes()).collect())
}

/// What a variable's expression reads: the material's parameters, the shader's defaults.
struct Values<'a> {
    own: [f32; 4],
    this: u32,
    params: &'a std::collections::HashMap<u32, [f32; 4]>,
    defaults: &'a std::collections::HashMap<u32, [f32; 4]>,
    features: &'a [i64],
}

impl crate::vfxeval::Env for Values<'_> {
    fn param(&self, token: u32) -> Option<[f32; 4]> {
        if token == self.this {
            return Some(self.own);
        }
        self.params.get(&token).or_else(|| self.defaults.get(&token)).copied()
    }
    fn feature(&self, index: usize) -> f32 {
        self.features.get(index).copied().unwrap_or(0) as f32
    }
    fn attribute(&self, _: u32) -> Option<[f32; 4]> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spirv_modules_end_after_their_last_function() {
        // Header (5 words), OpFunctionEnd, then a stray word that is not an instruction.
        let words = [0xDEAD_BEEF, SPIRV_MAGIC, 0x0001_0000, 0, 8, 0, (1 << 16) | 56, 0];
        let bytes: Vec<u8> = words.iter().flat_map(|w: &u32| w.to_le_bytes()).collect();
        let module = spirv_module(&bytes).expect("module");
        assert_eq!(module.len(), 6 * 4);
        assert_eq!(&module[..4], &SPIRV_MAGIC.to_le_bytes());
        assert!(spirv_module(&bytes[..12]).is_none());
    }
}
