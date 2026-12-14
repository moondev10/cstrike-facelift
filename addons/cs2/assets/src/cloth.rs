//! A model's cloth (`m_pFeModel` in its `PHYS` block, Rubikon's FeModel), as far as charms use
//! it: a gun's box colliders (`m_BoxRigids`, each on a node that is one of its bones), and a
//! charm's nodes and the constraints between them (quads, rods, hinge limits, rigid node
//! groups), the bones they drive (node bases, reverse offsets), its gravity and solver passes.

use crate::error::{Result, malformed};
use crate::kv3::Value;

const WHAT: &str = "cloth";

/// A box the cloth of a child model (a charm) collides with.
#[derive(Debug, Clone, PartialEq)]
pub struct BoxCollider {
    /// The bone (the node's control) it moves with.
    pub bone: String,
    /// Its centre and rotation (`[x, y, z, w]`) in that bone's space.
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    /// Half its size along its axes.
    pub half_size: [f32; 3],
}

/// A node: its control's name (a bone's, for the nodes that are bones), its place in the model
/// at rest (`m_InitPose`), its inverse mass (0: static) and collision radius (0: none).
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub name: String,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub inv_mass: f32,
    pub radius: f32,
}

/// Four nodes kept in a shape (`vShape`: each node's place in the quad's frame, and its share
/// of the quad's mass).
#[derive(Debug, Clone, PartialEq)]
pub struct Quad {
    pub nodes: [usize; 4],
    pub shape: [[f32; 4]; 4],
}

/// Two nodes kept between `min` and `max` apart, `weight0` of the correction moving the first.
#[derive(Debug, Clone, PartialEq)]
pub struct Rod {
    pub nodes: [usize; 2],
    pub weight0: f32,
    pub relaxation: f32,
    pub min: f32,
    pub max: f32,
}

/// The angle about the axis from node 0 to node 1 from a reference point (nodes 2 and 4,
/// `weight4` of the way) to a target (nodes 3 and 5, `weight5` of the way), kept within
/// `extents` of `center` (radians).
#[derive(Debug, Clone, PartialEq)]
pub struct Hinge {
    pub nodes: [usize; 6],
    pub weight4: f32,
    pub weight5: f32,
    pub center: f32,
    pub extents: f32,
}

/// Nodes moved together as one rigid body (a vertex map's volumetric solve), each with its
/// weight.
#[derive(Debug, Clone, PartialEq)]
pub struct RigidGroup {
    pub nodes: Vec<(usize, f32)>,
    pub strength: f32,
}

/// How a node's rotation follows the nodes: its Y axis from node `y[0]` to `y[1]`, its X axis
/// from `x[0]` to `x[1]` (square to Y), then turned by `adjust`.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeBase {
    pub node: usize,
    pub x: [usize; 2],
    pub y: [usize; 2],
    pub adjust: [f32; 4],
}

/// Where a bone's node goes: `offset` (in the bone's rotation) short of node `target`.
#[derive(Debug, Clone, PartialEq)]
pub struct ReverseOffset {
    pub bone: usize,
    pub target: usize,
    pub offset: [f32; 3],
}

/// A charm's simulation: the first `static_nodes` nodes are held to the model's parent; the
/// nodes from `position_driven` on are placed from the others (their bones' node bases and
/// reverse offsets), not simulated.
#[derive(Debug, Clone, PartialEq)]
pub struct FeModel {
    pub nodes: Vec<Node>,
    pub static_nodes: usize,
    pub position_driven: usize,
    pub quads: Vec<Quad>,
    pub rods: Vec<Rod>,
    pub hinges: Vec<Hinge>,
    pub rigid_groups: Vec<RigidGroup>,
    pub bases: Vec<NodeBase>,
    pub reverse_offsets: Vec<ReverseOffset>,
    /// Units per second², down.
    pub gravity: f32,
    /// Constraint passes a step (1 and `m_nExtraIterations`).
    pub iterations: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cloth {
    pub boxes: Vec<BoxCollider>,
    /// `None` without nodes that move.
    pub sim: Option<FeModel>,
}

impl Cloth {
    /// From a `PHYS` block's value; empty without a FeModel.
    pub fn from_phys(phys: &Value) -> Result<Self> {
        let Some(fe) = phys.get("m_pFeModel") else { return Ok(Self::default()) };
        let names: Vec<&str> = fe.array("m_CtrlName").iter().map(|n| n.as_str().unwrap_or_default()).collect();
        let boxes = fe
            .array("m_BoxRigids")
            .iter()
            .map(|b| {
                let node = index(b, "nNode", names.len())?;
                // `tmFrame2`: position, scale, rotation.
                let frame: [f32; 8] = floats(b, "tmFrame2")?;
                let [x, y, z, _, qx, qy, qz, qw] = frame;
                Ok(BoxCollider { bone: names[node].to_owned(), position: [x, y, z], rotation: [qx, qy, qz, qw], half_size: floats(b, "vSize")? })
            })
            .collect::<Result<_>>()?;
        let sim = FeModel::parse(fe, &names)?;
        Ok(Self { boxes, sim })
    }
}

impl FeModel {
    fn parse(fe: &Value, names: &[&str]) -> Result<Option<Self>> {
        let count = names.len();
        let static_nodes = usize::try_from(fe.int("m_nStaticNodes").unwrap_or(0)).map_err(|_| malformed(WHAT, "static node count"))?.min(count);
        let position_driven = usize::try_from(fe.int("m_nFirstPositionDrivenNode").unwrap_or(0)).map_err(|_| malformed(WHAT, "first position driven node"))?;
        // Nodes from there on are placed; none means all are simulated.
        let position_driven = if position_driven <= static_nodes { count } else { position_driven.min(count) };
        let inv_masses = fe.floats("m_NodeInvMasses");
        if count == static_nodes || inv_masses.len() != count {
            return Ok(None);
        }
        let poses = fe.array("m_InitPose");
        // Collision radii (and so on) are per dynamic node.
        let radii = fe.floats("m_NodeCollisionRadii");
        let nodes = (0..count)
            .map(|i| {
                let pose: [f32; 8] = poses.get(i).map(number_array).ok_or_else(|| malformed(WHAT, format!("node {i}: no initial pose")))??;
                let [x, y, z, _, qx, qy, qz, qw] = pose;
                let radius = i.checked_sub(static_nodes).and_then(|d| radii.get(d)).copied().unwrap_or(0.0);
                Ok(Node { name: names[i].to_owned(), position: [x, y, z], rotation: [qx, qy, qz, qw], inv_mass: inv_masses[i], radius })
            })
            .collect::<Result<_>>()?;
        let quads = fe
            .array("m_Quads")
            .iter()
            .map(|q| {
                let shape = q.array("vShape").iter().map(number_array).collect::<Result<Vec<[f32; 4]>>>()?;
                let shape = shape.try_into().map_err(|_| malformed(WHAT, "quad shape"))?;
                Ok(Quad { nodes: indices(q, "nNode", count)?, shape })
            })
            .collect::<Result<_>>()?;
        let rods = fe
            .array("m_Rods")
            .iter()
            .map(|r| {
                Ok(Rod {
                    nodes: indices(r, "nNode", count)?,
                    weight0: float(r, "flWeight0")?,
                    relaxation: float(r, "flRelaxationFactor")?,
                    min: float(r, "flMinDist")?,
                    max: float(r, "flMaxDist")?,
                })
            })
            .collect::<Result<_>>()?;
        let hinges = fe
            .array("m_HingeLimits")
            .iter()
            .map(|h| {
                Ok(Hinge {
                    nodes: indices(h, "nNode", count)?,
                    weight4: float(h, "flWeight4")?,
                    weight5: float(h, "flWeight5")?,
                    center: float(h, "flAngleCenter")?,
                    extents: float(h, "flAngleExtents")?,
                })
            })
            .collect::<Result<_>>()?;
        // A vertex map's nodes: from `nVertexBase`, weighted by its values (255 is whole).
        let map_values = fe.array("m_VertexMapValues");
        let rigid_groups = fe
            .array("m_VertexMaps")
            .iter()
            .filter(|m| m.float("flVolumetricSolveStrength").is_some_and(|s| s > 0.0))
            .map(|m| {
                let base = index(m, "nVertexBase", count)?;
                let n = usize::try_from(m.int("nVertexCount").unwrap_or(0)).map_err(|_| malformed(WHAT, "vertex map size"))?;
                let offset = usize::try_from(m.int("nMapOffset").unwrap_or(0)).map_err(|_| malformed(WHAT, "vertex map offset"))?;
                let nodes = (0..n)
                    .map(|k| {
                        let node = base + k;
                        let value = map_values.get(offset + k).and_then(Value::as_f64).ok_or_else(|| malformed(WHAT, "vertex map value"))?;
                        if node >= count {
                            return Err(malformed(WHAT, format!("vertex map node {node} of {count}")));
                        }
                        Ok((node, value as f32 / 255.0))
                    })
                    .collect::<Result<_>>()?;
                Ok(RigidGroup { nodes, strength: float(m, "flVolumetricSolveStrength")? })
            })
            .collect::<Result<_>>()?;
        let bases = fe
            .array("m_NodeBases")
            .iter()
            .map(|b| {
                Ok(NodeBase {
                    node: index(b, "nNode", count)?,
                    x: [index(b, "nNodeX0", count)?, index(b, "nNodeX1", count)?],
                    y: [index(b, "nNodeY0", count)?, index(b, "nNodeY1", count)?],
                    adjust: floats(b, "qAdjust")?,
                })
            })
            .collect::<Result<_>>()?;
        let reverse_offsets = fe
            .array("m_ReverseOffsets")
            .iter()
            .map(|r| Ok(ReverseOffset { bone: index(r, "nBoneCtrl", count)?, target: index(r, "nTargetNode", count)?, offset: floats(r, "vOffset")? }))
            .collect::<Result<_>>()?;
        let scale = fe.float("m_flDefaultGravityScale").map_or(1.0, |s| s as f32);
        let gravity = fe.array("m_NodeIntegrator").iter().filter_map(|n| n.float("flGravity")).fold(0.0f32, |g, x| g.max(x as f32)) * scale;
        let iterations = 1 + usize::try_from(fe.int("m_nExtraIterations").unwrap_or(0)).unwrap_or(0);
        Ok(Some(Self { nodes, static_nodes, position_driven, quads, rods, hinges, rigid_groups, bases, reverse_offsets, gravity, iterations }))
    }
}

fn float(v: &Value, key: &str) -> Result<f32> {
    v.float(key).map(|f| f as f32).ok_or_else(|| malformed(WHAT, format!("no {key}")))
}

fn number_array<const N: usize>(v: &Value) -> Result<[f32; N]> {
    let numbers: Vec<f32> = v.as_array().unwrap_or_default().iter().filter_map(Value::as_f64).map(|f| f as f32).collect();
    numbers.try_into().map_err(|n: Vec<f32>| malformed(WHAT, format!("{} numbers, not {N}", n.len())))
}

fn floats<const N: usize>(v: &Value, key: &str) -> Result<[f32; N]> {
    number_array(v.get(key).ok_or_else(|| malformed(WHAT, format!("no {key}")))?)
}

/// `key` as a node index below `count`.
fn index(v: &Value, key: &str, count: usize) -> Result<usize> {
    v.int(key).and_then(|i| usize::try_from(i).ok()).filter(|&i| i < count).ok_or_else(|| malformed(WHAT, format!("{key}: not a node of {count}")))
}

/// `key` as `N` node indices below `count`.
fn indices<const N: usize>(v: &Value, key: &str, count: usize) -> Result<[usize; N]> {
    let list: Vec<usize> = v.array(key).iter().filter_map(Value::as_i64).filter_map(|i| usize::try_from(i).ok()).filter(|&i| i < count).collect();
    list.try_into().map_err(|_| malformed(WHAT, format!("{key}: not {N} nodes of {count}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(pairs: &[(&str, Value)]) -> Value {
        Value::Object(pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
    }

    fn numbers(v: &[f64]) -> Value {
        Value::Array(v.iter().map(|&x| Value::Float(x)).collect())
    }

    fn ints(v: &[i64]) -> Value {
        Value::Array(v.iter().map(|&x| Value::Int(x)).collect())
    }

    fn pose(x: f64, y: f64, z: f64) -> Value {
        numbers(&[x, y, z, 1.0, 0.0, 0.0, 0.0, 1.0])
    }

    #[test]
    fn a_charms_nodes_take_their_radius_per_dynamic_node_and_a_guns_boxes_their_bone() {
        let names = ["ring", "joint1", "chain", "body"].map(|n| Value::String(n.into()));
        let fe = obj(&[
            ("m_CtrlName", Value::Array(names.to_vec())),
            ("m_nStaticNodes", Value::Int(2)),
            ("m_NodeInvMasses", numbers(&[0.0, 0.0, 0.5, 0.25])),
            ("m_InitPose", Value::Array(vec![pose(0.0, 0.0, 0.0), pose(0.0, 0.0, 0.0), pose(0.0, 0.1, 0.0), pose(0.0, 0.1, -1.0)])),
            ("m_NodeCollisionRadii", numbers(&[0.0, 0.65])),
            (
                "m_BoxRigids",
                Value::Array(vec![obj(&[("nNode", Value::Int(1)), ("tmFrame2", numbers(&[1.0, 2.0, 3.0, 1.0, 0.0, 0.0, 0.0, 1.0])), ("vSize", numbers(&[0.5, 0.25, 2.0]))])]),
            ),
            ("m_VertexMaps", Value::Array(vec![obj(&[("nVertexBase", Value::Int(2)), ("nVertexCount", Value::Int(2)), ("nMapOffset", Value::Int(0)), ("flVolumetricSolveStrength", Value::Float(1.0))])])),
            ("m_VertexMapValues", ints(&[255, 0])),
            ("m_NodeIntegrator", Value::Array(vec![obj(&[("flGravity", Value::Float(360.0))])])),
            ("m_flDefaultGravityScale", Value::Float(0.5)),
            ("m_nExtraIterations", Value::Int(10)),
        ]);
        let cloth = Cloth::from_phys(&obj(&[("m_pFeModel", fe)])).unwrap();
        assert_eq!(cloth.boxes, vec![BoxCollider { bone: "joint1".into(), position: [1.0, 2.0, 3.0], rotation: [0.0, 0.0, 0.0, 1.0], half_size: [0.5, 0.25, 2.0] }]);
        let sim = cloth.sim.unwrap();
        assert_eq!(sim.nodes.iter().map(|n| n.radius).collect::<Vec<_>>(), [0.0, 0.0, 0.0, 0.65]);
        assert_eq!(sim.rigid_groups, vec![RigidGroup { nodes: vec![(2, 1.0), (3, 0.0)], strength: 1.0 }]);
        assert_eq!((sim.gravity, sim.iterations), (180.0, 11));
        assert_eq!(Cloth::from_phys(&obj(&[])).unwrap(), Cloth::default());
    }

    #[test]
    fn a_constraint_on_a_node_that_is_not_there_is_malformed() {
        let fe = obj(&[
            ("m_CtrlName", Value::Array(vec![Value::String("a".into()), Value::String("b".into())])),
            ("m_NodeInvMasses", numbers(&[0.0, 1.0])),
            ("m_InitPose", Value::Array(vec![pose(0.0, 0.0, 0.0), pose(0.0, 0.0, -1.0)])),
            ("m_Rods", Value::Array(vec![obj(&[("nNode", ints(&[0, 2])), ("flWeight0", Value::Float(0.0)), ("flRelaxationFactor", Value::Float(1.0)), ("flMinDist", Value::Float(1.0)), ("flMaxDist", Value::Float(2.0))])])),
        ]);
        assert!(Cloth::from_phys(&obj(&[("m_pFeModel", fe)])).is_err());
    }
}
