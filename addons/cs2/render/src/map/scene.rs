//! A CS2 map as its compiled files hold it: the world node's scene objects (a model placed by
//! a matrix, tinted) and aggregates (a model's draws, each placed by its fragment's matrix or
//! as it is), the baked lighting (its textures, the lightmap UVs' scale, the lights' shadow
//! channels), the entities of its lumps, and the prefab maps it instances (`RERL`; the skybox
//! prefab's holds the sun, the sky and the 3D skybox).

use cs2_assets::kv3::{self, Value};
use cs2_assets::{Error, Result, Vpk, read_resource};
use glam::{Mat4, Vec3, Vec4};

/// A model placed in the world.
#[derive(Debug, Clone)]
pub struct Object {
    pub model: String,
    /// Its draws: all of the model's at one matrix, or an aggregate's own.
    pub draws: Draws,
    /// The object's colour (sRGB, 0–1) and opacity.
    pub tint: [f32; 4],
    /// Its `ObjectTypeFlags_t` (an aggregate's per draw).
    pub flags: u32,
    /// Where its light is taken (`m_vLightingOrigin`, in its own space; `None`: its bounds'
    /// centre).
    pub lighting_origin: Option<Vec3>,
}

#[derive(Debug, Clone)]
pub enum Draws {
    All(Mat4),
    /// Draw call `n` of the model's first mesh at its matrix, with its own tint and type flags.
    Some(Vec<(usize, Mat4, [f32; 4], u32)>),
}

/// `ObjectTypeFlags_t`'s `OBJECT_TYPE_NO_SHADOWS`: drawn into no shadow map.
pub const NO_SHADOWS: u32 = 0x20;
/// The `ObjectTypeFlags_t` bit worldrenderer turns into `NEEDS_STATIC_ENVMAP_BINDING`
/// (`sub_18001DA70`): one environment map chosen for the object once.
pub const STATIC_ENVMAP: u32 = 0x8000;

/// The baked lighting: its textures (none without lightmaps), the scale the lightmap UVs are
/// read at, and each baked light's shadow channel in `shadows` (by the light's hash).
#[derive(Debug, Clone, Default)]
pub struct Baked {
    pub uv_scale: [f32; 2],
    pub irradiance: Option<String>,
    pub directional: Option<String>,
    pub shadows: Option<String>,
    pub shadow_channels: Vec<(u32, u32)>,
}

pub struct Scene {
    pub objects: Vec<Object>,
    pub baked: Baked,
    /// Each entity's keyvalues (`classname`, `origin`, …).
    pub entities: Vec<Value>,
    /// The prefab maps instanced (`maps/prefabs/…/x.vmap`).
    pub prefabs: Vec<String>,
}

impl Scene {
    /// Map `name` (`maps/de_dust2`, `maps/prefabs/de_dust2/de_dust2_skybox`) from `vpk`.
    pub fn read(vpk: &Vpk, name: &str) -> Result<Self> {
        let root = read_resource(vpk, &format!("{name}.vmap"))?;
        let prefabs = root.references()?.into_iter().filter(|r| r.ends_with(".vmap")).collect();
        let world = data(vpk, &format!("{name}/world.vwrld"))?;
        let lighting = world.get("m_worldLightingInfo");
        let baked = lighting.map(baked).unwrap_or_default();
        let mut objects = Vec::new();
        for node in world.array("m_worldNodes") {
            let prefix = node.str("m_worldNodePrefix").unwrap_or_default().replace('\\', "/");
            let node = data(vpk, &format!("{prefix}.vwnod"))?;
            objects.extend(node.array("m_sceneObjects").iter().filter_map(scene_object));
            objects.extend(node.array("m_aggregateSceneObjects").iter().filter_map(aggregate));
        }
        let mut entities = Vec::new();
        for lump in world.array("m_entityLumps").iter().filter_map(Value::as_str) {
            lump_entities(vpk, lump, &mut entities)?;
        }
        Ok(Self { objects, baked, entities, prefabs })
    }

    /// The first entity of class `class`.
    pub fn entity(&self, class: &str) -> Option<&Value> {
        self.entities.iter().find(|e| e.str("classname") == Some(class))
    }
}

/// A resource's `DATA` block as KV3.
fn data(vpk: &Vpk, path: &str) -> Result<Value> {
    let res = read_resource(vpk, path)?;
    kv3::parse(res.data(b"DATA").ok_or_else(|| Error::Malformed { what: "map", detail: format!("{path}: no DATA block") })?)
}

fn baked(info: &Value) -> Baked {
    let maps: Vec<&str> = info.array("m_lightMaps").iter().filter_map(Value::as_str).collect();
    let find = |stem: &str| maps.iter().find(|m| m.ends_with(&format!("/{stem}.vtex"))).map(|m| (*m).to_owned());
    let scale = info.floats("m_vLightmapUvScale");
    Baked {
        uv_scale: [scale.first().copied().unwrap_or(1.0), scale.get(1).copied().unwrap_or(1.0)],
        irradiance: find("irradiance"),
        directional: find("directional_irradiance"),
        shadows: find("direct_light_shadows"),
        shadow_channels: info.array("m_bakedShadows").iter().filter_map(|s| Some((s.int("m_nLightHash")? as u32, s.int("m_nShadowChannel")? as u32))).collect(),
    }
}

/// A `m_vTransform`-style matrix: three rows of four.
fn matrix(v: Option<&Value>) -> Option<Mat4> {
    let rows: Vec<Vec<f32>> = v?.as_array()?.iter().map(|r| r.as_array().unwrap_or_default().iter().filter_map(Value::as_f64).map(|f| f as f32).collect()).collect();
    let row = |i: usize| -> Option<Vec4> {
        let r = rows.get(i)?;
        Some(Vec4::new(*r.first()?, *r.get(1)?, *r.get(2)?, *r.get(3)?))
    };
    Some(Mat4::from_cols_array_2d(&[row(0)?.to_array(), row(1)?.to_array(), row(2)?.to_array(), [0.0, 0.0, 0.0, 1.0]]).transpose())
}

/// A colour and opacity (`key`, its channels over `scale`; missing: white, opaque). A scene
/// object's all zero is unset: the compiled world meshes' (a skybox prefab's buildings and cloud
/// dome) carry `[0, 0, 0, 0]` and show in CS2 untinted and opaque [INFERENCE: taken black, the
/// dust2 skybox's csgo_unlitgeneric cloud dome (g_flModelTintAmount 1) covered its sky black].
fn colour(v: &Value, key: &str, scale: f32) -> [f32; 4] {
    let c = v.floats(key);
    if !c.is_empty() && c.iter().all(|x| *x == 0.0) {
        return [1.0; 4];
    }
    [0, 1, 2, 3].map(|i| c.get(i).map_or(1.0, |x| x / scale))
}

fn scene_object(o: &Value) -> Option<Object> {
    let model = o.str("m_renderableModel").filter(|m| !m.is_empty())?.to_owned();
    // `m_vLightingOrigin`: unset as FLT_MAX.
    let origin = o.floats("m_vLightingOrigin");
    let lighting_origin = (origin.len() == 3 && origin.iter().all(|c| *c < f32::MAX)).then(|| Vec3::new(origin[0], origin[1], origin[2]));
    Some(Object { model, draws: Draws::All(matrix(o.get("m_vTransform"))?), tint: colour(o, "m_vTintColor", 1.0), flags: o.int("m_nObjectTypeFlags").unwrap_or(0) as u32, lighting_origin })
}

fn aggregate(a: &Value) -> Option<Object> {
    let model = a.str("m_renderableModel").filter(|m| !m.is_empty())?.to_owned();
    let mut fragments = a.array("m_fragmentTransforms").iter().map(|t| matrix(Some(t)));
    let flags = a.int("m_allFlags").unwrap_or(0) as u32;
    let draws = a
        .array("m_aggregateMeshes")
        .iter()
        .filter_map(|m| {
            let at = if m.get("m_bHasTransform").and_then(Value::as_bool) == Some(true) { fragments.next().flatten()? } else { Mat4::IDENTITY };
            Some((m.int("m_nDrawCallIndex")? as usize, at, colour(m, "m_vTintColor", 255.0), m.int("m_objectFlags").map_or(flags, |f| f as u32)))
        })
        .collect();
    Some(Object { model, draws: Draws::Some(draws), tint: [1.0; 4], flags, lighting_origin: None })
}

/// An entity lump's entities (and its child lumps'), each its `keyValues3Data.values`.
fn lump_entities(vpk: &Vpk, path: &str, out: &mut Vec<Value>) -> Result<()> {
    let lump = data(vpk, path)?;
    out.extend(lump.array("m_entityKeyValues").iter().filter_map(|e| e.get("keyValues3Data")?.get("values")).cloned());
    for child in lump.array("m_childLumps").iter().filter_map(Value::as_str) {
        lump_entities(vpk, child, out)?;
    }
    Ok(())
}
