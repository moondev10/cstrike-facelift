//! Materials (`*.vmat_c`): the shader and its texture, number, vector and string parameters.

use crate::error::{Result, malformed};
use crate::kv3::{self, Value};
use crate::resource::Resource;

pub struct Material {
    pub name: String,
    pub shader: String,
    /// Texture parameters (`g_tColor`, …) and their texture resources (`….vtex`, without `_c`).
    pub textures: Vec<(String, String)>,
    pub ints: Vec<(String, i64)>,
    pub floats: Vec<(String, f32)>,
    pub vectors: Vec<(String, [f32; 4])>,
    /// The parameters worked out as the material is drawn, from attributes of what it is drawn on
    /// (their expressions are not kept: each has its value without any among the others).
    pub dynamic: Vec<String>,
    /// String attributes (`composite_inputs`, …).
    pub strings: Vec<(String, String)>,
    /// Number attributes (`left` on a left glove).
    pub int_attributes: Vec<(String, i64)>,
    pub float_attributes: Vec<(String, f32)>,
}

impl Material {
    pub fn parse(res: &Resource) -> Result<Self> {
        let data = kv3::parse(res.data(b"DATA").ok_or_else(|| malformed("material", "no DATA block"))?)?;
        let pairs = |key: &str, value_key: &str| -> Vec<(String, Value)> {
            data.array(key).iter().filter_map(|p| Some((p.str("m_name")?.to_owned(), p.get(value_key)?.clone()))).collect()
        };
        let vec4 = |v: &Value| {
            let f: Vec<f32> = v.as_array().unwrap_or_default().iter().filter_map(Value::as_f64).map(|x| x as f32).collect();
            [0, 1, 2, 3].map(|i| f.get(i).copied().unwrap_or(0.0))
        };
        Ok(Self {
            name: data.str("m_materialName").unwrap_or_default().to_owned(),
            shader: data.str("m_shaderName").unwrap_or_default().to_owned(),
            textures: pairs("m_textureParams", "m_pValue").into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_owned()))).collect(),
            ints: pairs("m_intParams", "m_nValue").into_iter().filter_map(|(k, v)| Some((k, v.as_i64()?))).collect(),
            floats: pairs("m_floatParams", "m_flValue").into_iter().filter_map(|(k, v)| Some((k, v.as_f64()? as f32))).collect(),
            vectors: pairs("m_vectorParams", "m_value").into_iter().map(|(k, v)| (k, vec4(&v))).collect(),
            dynamic: data.array("m_dynamicParams").iter().filter_map(|p| Some(p.str("m_name")?.to_owned())).collect(),
            strings: pairs("m_stringAttributes", "m_value").into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_owned()))).collect(),
            int_attributes: pairs("m_intAttributes", "m_nValue").into_iter().filter_map(|(k, v)| Some((k, v.as_i64()?))).collect(),
            float_attributes: pairs("m_floatAttributes", "m_flValue").into_iter().filter_map(|(k, v)| Some((k, v.as_f64()? as f32))).collect(),
        })
    }

    /// The texture resource of a parameter (`g_tColor`).
    pub fn texture(&self, param: &str) -> Option<&str> {
        self.textures.iter().find(|(k, _)| k == param).map(|(_, v)| v.as_str())
    }

    pub fn string(&self, name: &str) -> Option<&str> {
        self.strings.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    pub fn float(&self, name: &str) -> Option<f32> {
        self.floats.iter().find(|(k, _)| k == name).map(|(_, v)| *v)
    }

    pub fn vector(&self, name: &str) -> Option<[f32; 4]> {
        self.vectors.iter().find(|(k, _)| k == name).map(|(_, v)| *v)
    }

    pub fn int(&self, name: &str) -> Option<i64> {
        self.ints.iter().find(|(k, _)| k == name).map(|(_, v)| *v)
    }
}
