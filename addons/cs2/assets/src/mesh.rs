//! Models (`*.vmdl_c`) with embedded meshes: the `CTRL` block lists each mesh's `MDAT` block
//! (draw calls) and its `MVTX` / `MIDX` buffers (layout, meshopt / zstd compression), or, in
//! older models, its `MBUF` block holding them all (`VBIB`).

use crate::cloth::Cloth;
use crate::compress;
use crate::constraint::{self, Constraint};
use crate::error::{Result, malformed};
use crate::kv3::{self, Value};
use crate::meshopt;
use crate::resource::Resource;

const WHAT: &str = "mesh";

// DXGI formats the vertex attributes use.
const R32G32B32A32_FLOAT: i64 = 2;
const R32G32B32_FLOAT: i64 = 6;
const R16G16B16A16_FLOAT: i64 = 10;
const R32G32_FLOAT: i64 = 16;
const R8G8B8A8_UNORM: i64 = 28;
const R8G8B8A8_UINT: i64 = 30;
const R16G16_FLOAT: i64 = 34;
const R16G16_UNORM: i64 = 35;
const R16G16_SNORM: i64 = 37;
const R32_UINT: i64 = 42;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    /// The tangent along U, with the bitangent's sign (`cross(normal, tangent) · w`) in W.
    pub tangent: [f32; 4],
    pub uv: [f32; 2],
    /// The second UV set (`TEXCOORD1`): where `csgo_weapon` places stickers; zero without it.
    pub uv2: [f32; 2],
    /// Model bones (through the mesh's remapping table) and their weights, summing to 1.
    pub bones: [u16; 4],
    pub weights: [f32; 4],
    /// A map's world mesh's lightmap UV (`TEXCOORD3`); zero without it.
    pub lightmap: [f32; 2],
    /// Its colour (`COLOR`); white without it.
    pub color: [f32; 4],
    /// A world mesh's paint (`TEXCOORD4`, the shaders' `vColorBlendValues`: the layers' blend,
    /// the puddles'); zero without it.
    pub paint: [f32; 4],
}

/// A range of the mesh's index buffer drawn with one material.
#[derive(Debug, Clone)]
pub struct Draw {
    /// The material resource (`….vmat`, without `_c`).
    pub material: String,
    pub base_vertex: u32,
    pub start_index: u32,
    pub index_count: u32,
    /// Which of the mesh's vertex sets and index buffers the draw uses.
    pub vertex_buffer: usize,
    pub index_buffer: usize,
    /// Its cloth folds into itself: where its normals are seen much more edge on than its surface is
    /// (or from behind), it is shaded as the surface lies. No file says so: for a mesh changed after
    /// it was read.
    pub folds: bool,
}

/// A named point on the model (`muzzle_flash`, `shell_eject`): a weighted blend of offsets in
/// bones' spaces.
#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    pub name: String,
    pub influences: Vec<Influence>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Influence {
    pub bone: String,
    pub offset: [f32; 3],
    /// Quaternion `[x, y, z, w]`.
    pub rotation: [f32; 4],
    pub weight: f32,
}

pub struct Mesh {
    pub name: String,
    /// The model's mesh groups (bits into [`Model::mesh_groups`]) and LODs (bit 0 the
    /// highest) the mesh belongs to.
    pub group_mask: u64,
    pub lod_mask: u64,
    /// The vertices of each set of vertex buffers a draw binds (a map's world meshes keep their
    /// attributes in several streams), merged.
    pub vertex_buffers: Vec<Vec<Vertex>>,
    pub index_buffers: Vec<Vec<u32>>,
    pub draws: Vec<Draw>,
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    /// Bind pose relative to the parent.
    pub position: [f32; 3],
    /// Quaternion `[x, y, z, w]`.
    pub rotation: [f32; 4],
}

pub struct Model {
    pub name: String,
    pub bones: Vec<Bone>,
    /// Mesh group names: `<body group>_@<n>_#&<choice>` (`body_@0_#&body_hd`) or plain.
    pub mesh_groups: Vec<String>,
    /// The groups on by default (bit N for group N).
    pub default_mesh_groups: u64,
    pub meshes: Vec<Mesh>,
    /// The keyvalues' bone constraints; unreadable keyvalues give none.
    pub constraints: Vec<Constraint>,
    /// The keyvalues' sticker slots (`StickerMarkup`).
    pub sticker_slots: Vec<StickerSlot>,
    /// The keyvalues' ambient occlusion proxies.
    pub ao_proxies: Vec<AoProxy>,
    /// What its cloth gives a charm: colliders (a gun's), collision spheres and gravity (a
    /// charm's).
    pub cloth: Cloth,
}

/// An ambient occlusion proxy (the keyvalues' `ao_proxy_capsule_list` and `ao_proxy_box_list`,
/// as scenesystem's `sub_180051BA0` reads them): a capsule or a box on a bone (`None`: the
/// model itself) that darkens what is around it.
#[derive(Debug, Clone, PartialEq)]
pub struct AoProxy {
    pub bone: Option<String>,
    pub shape: AoShape,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AoShape {
    Capsule { radius: f32, point0: [f32; 3], point1: [f32; 3] },
    /// `angles`: pitch, yaw, roll (degrees).
    Box { origin: [f32; 3], angles: [f32; 3], dimensions: [f32; 3] },
}

impl AoProxy {
    fn parse_list(keyvalues: &Value) -> Vec<Self> {
        let bone = |p: &Value| p.str("bonename").filter(|b| !b.is_empty()).map(str::to_owned);
        let vector = |p: &Value, key: &str| {
            let v = p.floats(key);
            Some([*v.first()?, *v.get(1)?, *v.get(2)?])
        };
        let capsules = keyvalues.array("ao_proxy_capsule_list").iter().filter_map(|p| {
            Some(Self { bone: bone(p), shape: AoShape::Capsule { radius: p.float("radius")? as f32, point0: vector(p, "point0")?, point1: vector(p, "point1")? } })
        });
        let boxes = keyvalues.array("ao_proxy_box_list").iter().filter_map(|p| {
            Some(Self { bone: bone(p), shape: AoShape::Box { origin: vector(p, "offset_origin")?, angles: vector(p, "offset_angles")?, dimensions: vector(p, "dimensions")? } })
        });
        capsules.chain(boxes).collect()
    }
}

/// A gun's sticker slot (`StickerMarkup`): where on its mesh's second UV set slot `index`'s
/// sticker goes, as `csgo_weapon`'s `g_vSticker<N>Offset` / `Scale` / `Rotation`.
#[derive(Debug, Clone, PartialEq)]
pub struct StickerSlot {
    pub index: u32,
    /// The mesh it is on (`body_hd`, `body_legacy`).
    pub mesh: String,
    /// On the legacy (CS:GO) model.
    pub legacy: bool,
    pub offset: [f32; 2],
    pub scale: f32,
    /// In turns.
    pub rotation: f32,
    /// The triangles a sticker's offset may be moved over (its `Polygons`; none: it stays).
    pub area: Vec<[[f32; 2]; 3]>,
}

impl StickerSlot {
    /// Where on the second UV set the slot's sticker goes moved by `moved` and turned by
    /// `degrees` (the item's `sticker slot N offset x`, `… offset y` and `… rotation`): its
    /// offset, scale and rotation in turns (client.dll `sub_180783A30`).
    pub fn place(&self, moved: [f32; 2], degrees: f32) -> [f32; 4] {
        let [x, y] = self.held(moved);
        [self.offset[0] + x, self.offset[1] + y, self.scale, self.rotation + degrees / 360.0]
    }

    /// `moved` held to what the slot's area allows: as it is where the sticker's place is on
    /// it, else to the nearest place that is (client.dll `sub_180788390`).
    pub fn held(&self, moved: [f32; 2]) -> [f32; 2] {
        if moved == [0.0; 2] {
            return moved;
        }
        let at = [self.offset[0] + moved[0], self.offset[1] + moved[1]];
        let mut nearest: Option<(f32, [f32; 2])> = None;
        for t in &self.area {
            let edges = [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]];
            let sides = edges.map(|[a, b]| (b[0] - a[0]) * (at[1] - a[1]) - (b[1] - a[1]) * (at[0] - a[0]));
            if sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0) {
                return moved;
            }
            for [a, b] in edges {
                let (along, to) = ([b[0] - a[0], b[1] - a[1]], [at[0] - a[0], at[1] - a[1]]);
                let length = along[0] * along[0] + along[1] * along[1];
                let share = if length > 0.0 { ((along[0] * to[0] + along[1] * to[1]) / length).clamp(0.0, 1.0) } else { 0.0 };
                let on = [a[0] + along[0] * share, a[1] + along[1] * share];
                let distance = (at[0] - on[0]).powi(2) + (at[1] - on[1]).powi(2);
                if nearest.is_none_or(|(d, _)| distance < d) {
                    nearest = Some((distance, on));
                }
            }
        }
        nearest.map_or([0.0; 2], |(_, on)| [on[0] - self.offset[0], on[1] - self.offset[1]])
    }

    /// The least and the greatest move along each axis that keeps the sticker's place within
    /// the box about the slot's area.
    pub fn reach(&self) -> [[f32; 2]; 2] {
        let mut out = [[0.0f32; 2]; 2];
        for corner in self.area.iter().flatten() {
            for axis in 0..2 {
                let moved = corner[axis] - self.offset[axis];
                out[0][axis] = out[0][axis].min(moved);
                out[1][axis] = out[1][axis].max(moved);
            }
        }
        out
    }

    fn parse_list(keyvalues: &Value) -> Vec<Self> {
        keyvalues
            .array("StickerMarkup")
            .iter()
            .filter_map(|s| {
                let offset = s.floats("Offset");
                Some(Self {
                    index: u32::try_from(s.int("Index")?).ok()?,
                    mesh: s.str("Mesh").unwrap_or_default().to_owned(),
                    legacy: s.get("LegacyModel").and_then(Value::as_bool).unwrap_or(false),
                    offset: [*offset.first()?, *offset.get(1)?],
                    scale: s.float("Scale")? as f32,
                    rotation: s.float("Rotation").unwrap_or(0.0) as f32,
                    area: s.array("Polygons").iter().flat_map(|p| p.floats("Vertices").chunks_exact(6).map(|v| [[v[0], v[1]], [v[2], v[3]], [v[4], v[5]]]).collect::<Vec<_>>()).collect(),
                })
            })
            .collect()
    }
}

/// The text of a model's keyvalues (`m_keyValueText`) read, when it has any.
fn keyvalues(data: &Value) -> Option<Result<Value>> {
    data.get("m_modelInfo").and_then(|i| i.str("m_keyValueText")).filter(|t| !t.is_empty()).map(kv3::parse_text)
}

/// The sticker slots of the model in `res` alone, its meshes left unread.
pub fn sticker_slots(res: &Resource) -> Result<Vec<StickerSlot>> {
    let data = kv3::parse(res.data(b"DATA").ok_or_else(|| malformed(WHAT, "no DATA block"))?)?;
    keyvalues(&data).map_or(Ok(Vec::new()), |kv| kv.map(|kv| StickerSlot::parse_list(&kv)))
}

impl Model {
    pub fn parse(res: &Resource) -> Result<Self> {
        let data = kv3::parse(res.data(b"DATA").ok_or_else(|| malformed(WHAT, "no DATA block"))?)?;
        let ctrl = kv3::parse(res.data(b"CTRL").ok_or_else(|| malformed(WHAT, "no CTRL block (no embedded meshes)"))?)?;
        let skeleton = data.get("m_modelSkeleton").ok_or_else(|| malformed(WHAT, "no skeleton"))?;
        let parents = skeleton.array("m_nParent");
        let positions = skeleton.array("m_bonePosParent");
        let rotations = skeleton.array("m_boneRotParent");
        let bones = skeleton
            .array("m_boneName")
            .iter()
            .enumerate()
            .map(|(i, name)| Bone {
                name: name.as_str().unwrap_or_default().to_owned(),
                parent: parents.get(i).and_then(Value::as_i64).and_then(|p| usize::try_from(p).ok()),
                position: vec3(positions.get(i)),
                rotation: quat(rotations.get(i)),
            })
            .collect();
        let remap: Vec<u16> = data.array("m_remappingTable").iter().filter_map(Value::as_i64).map(|b| b as u16).collect();
        let remap_starts: Vec<usize> = data.array("m_remappingTableStarts").iter().filter_map(Value::as_i64).map(|s| s as usize).collect();
        let mask = |key: &str, i: usize| data.array(key).get(i).and_then(mask_bits).unwrap_or(u64::MAX);
        let meshes = ctrl
            .array("embedded_meshes")
            .iter()
            .map(|m| {
                let index = m.int("m_nMeshIndex").or_else(|| m.int("mesh_index")).and_then(|i| usize::try_from(i).ok()).unwrap_or(0);
                let remap_start = remap_starts.get(index).copied().unwrap_or(0);
                let mut mesh = Mesh::parse(res, m, remap.get(remap_start..).unwrap_or_default())?;
                (mesh.group_mask, mesh.lod_mask) = (mask("m_refMeshGroupMasks", index), mask("m_refLODGroupMasks", index));
                Ok(mesh)
            })
            .collect::<Result<_>>()?;
        let name = data.str("m_name").unwrap_or_default().to_owned();
        let (constraints, sticker_slots, ao_proxies) = match keyvalues(&data) {
            Some(Ok(kv)) => (constraint::parse_list(&kv), StickerSlot::parse_list(&kv), AoProxy::parse_list(&kv)),
            Some(Err(e)) => {
                log::warn!("{name}: keyvalues: {e}");
                (Vec::new(), Vec::new(), Vec::new())
            }
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        let mesh_groups = data.array("m_meshGroups").iter().map(|g| g.as_str().unwrap_or_default().to_owned()).collect();
        let default_mesh_groups = data.get("m_nDefaultMeshGroupMask").and_then(mask_bits).unwrap_or(u64::MAX);
        let cloth = match res.data(b"PHYS").map(|phys| kv3::parse(phys).and_then(|v| Cloth::from_phys(&v))) {
            Some(Ok(cloth)) => cloth,
            Some(Err(e)) => {
                log::warn!("{name}: cloth: {e}");
                Cloth::default()
            }
            None => Cloth::default(),
        };
        Ok(Self { name, bones, mesh_groups, default_mesh_groups, meshes, constraints, sticker_slots, ao_proxies, cloth })
    }

    /// The groups to draw: the defaults, with the group whose choice is named `choice`
    /// (`firstperson_default`) taking the place of the other choices of its body group.
    pub fn mesh_mask(&self, choice: &str) -> u64 {
        let body = |g: &str| g.split_once("_@").map(|(b, _)| b.to_owned());
        let mut mask = self.default_mesh_groups;
        let Some(i) = self.mesh_groups.iter().position(|g| g.rsplit("#&").next() == Some(choice)).filter(|&i| i < 64) else { return mask };
        let group = body(&self.mesh_groups[i]);
        for (j, g) in self.mesh_groups.iter().enumerate().take(64) {
            if group.is_some() && body(g) == group {
                mask &= !(1 << j);
            }
        }
        mask | 1 << i
    }
}

/// A group mask, stored signed or unsigned (all groups is `u64::MAX`).
fn mask_bits(v: &Value) -> Option<u64> {
    match *v {
        Value::UInt(u) => Some(u),
        Value::Int(i) => Some(i as u64),
        _ => None,
    }
}

impl Mesh {
    fn parse(res: &Resource, embedded: &Value, remap: &[u16]) -> Result<Self> {
        let block = |key: &str| -> Result<&[u8]> {
            let i = embedded.int(key).and_then(|i| usize::try_from(i).ok()).ok_or_else(|| malformed(WHAT, format!("{key} missing")))?;
            let b = res.blocks.get(i).ok_or_else(|| malformed(WHAT, format!("{key} {i} out of range")))?;
            Ok(res.block_data(b))
        };
        let (mdat, streams, index_buffers) = if embedded.int("m_nDataBlock").is_some() {
            let streams = embedded.array("m_vertexBuffers").iter().map(|vb| Stored::described(res, vb)?.stream()).collect::<Result<Vec<_>>>()?;
            let indices = embedded.array("m_indexBuffers").iter().map(|ib| decode_indices(&Stored::described(res, ib)?)).collect::<Result<_>>()?;
            (kv3::parse(block("m_nDataBlock")?)?, streams, indices)
        } else {
            let (vertices, indices) = Stored::vbib(block("vbib_block")?)?;
            let streams = vertices.into_iter().map(Stored::stream).collect::<Result<Vec<_>>>()?;
            let indices = indices.iter().map(decode_indices).collect::<Result<_>>()?;
            (kv3::parse(block("data_block")?)?, streams, indices)
        };
        let mut sets: Vec<Vec<usize>> = Vec::new();
        let mut draws = Vec::new();
        for object in mdat.array("m_sceneObjects") {
            for dc in object.array("m_drawCalls") {
                if dc.str("m_nPrimitiveType").is_some_and(|p| p != "RENDER_PRIM_TRIANGLES") {
                    continue;
                }
                let handle = |v: &Value| v.int("m_hBuffer").and_then(|h| usize::try_from(h).ok()).unwrap_or(0);
                let mut set: Vec<usize> = dc.array("m_vertexBuffers").iter().map(handle).collect();
                if set.is_empty() {
                    set.push(0);
                }
                let vertex_buffer = sets.iter().position(|s| *s == set).unwrap_or_else(|| {
                    sets.push(set);
                    sets.len() - 1
                });
                draws.push(Draw {
                    material: dc.str("m_material").unwrap_or_default().to_owned(),
                    base_vertex: dc.int("m_nBaseVertex").unwrap_or(0) as u32,
                    start_index: dc.int("m_nStartIndex").unwrap_or(0) as u32,
                    index_count: dc.int("m_nIndexCount").unwrap_or(0) as u32,
                    vertex_buffer,
                    index_buffer: dc.get("m_indexBuffer").map_or(0, handle),
                    folds: false,
                });
            }
        }
        let vertex_buffers = sets
            .iter()
            .map(|set| {
                let bound: Vec<&Stream> = set.iter().map(|&h| streams.get(h).ok_or_else(|| malformed(WHAT, format!("vertex buffer {h} out of range")))).collect::<Result<_>>()?;
                decode_vertices(&bound, remap)
            })
            .collect::<Result<_>>()?;
        let attachments = mdat.array("m_attachments").iter().filter_map(|a| a.get("value")).map(parse_attachment).collect();
        let name = embedded.str("m_Name").or_else(|| embedded.str("name")).unwrap_or_default().to_owned();
        Ok(Self { name, group_mask: u64::MAX, lod_mask: u64::MAX, vertex_buffers, index_buffers, draws, attachments })
    }
}

fn parse_attachment(a: &Value) -> Attachment {
    let count = a.int("m_nInfluences").and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
    let (names, offsets, rotations, weights) = (a.array("m_influenceNames"), a.array("m_vInfluenceOffsets"), a.array("m_vInfluenceRotations"), a.floats("m_influenceWeights"));
    let influences = (0..count.min(names.len()))
        .map(|i| Influence {
            bone: names[i].as_str().unwrap_or_default().to_owned(),
            offset: vec3(offsets.get(i)),
            rotation: quat(rotations.get(i)),
            weight: weights.get(i).copied().unwrap_or(0.0),
        })
        .collect();
    Attachment { name: a.str("m_name").unwrap_or_default().to_owned(), influences }
}

/// A buffer as stored: its elements, their layout (a vertex buffer's), its bytes, and how they
/// are compressed (meshopt: `None` when its bytes not being its elements' tell).
struct Stored<'a> {
    count: usize,
    size: usize,
    fields: Vec<Field>,
    data: &'a [u8],
    zstd: bool,
    meshopt: Option<bool>,
}

/// A vertex attribute: its semantic and its index, its format and its offset in the vertex.
struct Field {
    name: String,
    index: i64,
    format: i64,
    offset: usize,
}

/// A vertex buffer's decoded bytes: its elements' count and size, and their fields.
struct Stream {
    data: Vec<u8>,
    count: usize,
    stride: usize,
    fields: Vec<Field>,
}

/// A `VBIB` buffer header's size, and a layout field's.
const VBIB_HEADER: usize = 24;
const VBIB_FIELD: usize = 56;
/// A `VBIB` element size's flag for zstd, and the bits of the size itself.
const VBIB_ZSTD: usize = 0x800_0000;
const VBIB_SIZE: usize = 0x3FF_FFFF;

impl<'a> Stored<'a> {
    /// A buffer the `CTRL` block describes (`m_vertexBuffers`, `m_indexBuffers`), its bytes in
    /// a block of its own.
    fn described(res: &'a Resource, desc: &Value) -> Result<Self> {
        let count = desc.int("m_nElementCount").and_then(|c| usize::try_from(c).ok()).ok_or_else(|| malformed(WHAT, "element count"))?;
        let size = desc.int("m_nElementSizeInBytes").and_then(|c| usize::try_from(c).ok()).ok_or_else(|| malformed(WHAT, "element size"))?;
        let index = desc.int("m_nBlockIndex").and_then(|c| usize::try_from(c).ok()).ok_or_else(|| malformed(WHAT, "buffer block"))?;
        let block = res.blocks.get(index).ok_or_else(|| malformed(WHAT, "buffer block out of range"))?;
        let fields = desc
            .array("m_inputLayoutFields")
            .iter()
            .map(|f| Field { name: f.str("m_pSemanticName").unwrap_or_default().to_owned(), index: f.int("m_nSemanticIndex").unwrap_or(0), format: f.int("m_Format").unwrap_or(0), offset: f.int("m_nOffset").unwrap_or(0) as usize })
            .collect();
        let flag = |key: &str| desc.get(key).and_then(Value::as_bool) == Some(true);
        Ok(Self { count, size, fields, data: res.block_data(block), zstd: flag("m_bCompressedZSTD"), meshopt: Some(flag("m_bMeshoptCompressed")) })
    }

    /// The vertex and index buffers of a `VBIB` block (`MBUF`): its vertex buffers' headers
    /// from where its first word says, its index buffers' from 8 past where its third says;
    /// each header's layout and bytes where it says, from its third and fifth words.
    fn vbib(b: &'a [u8]) -> Result<(Vec<Self>, Vec<Self>)> {
        let word = |at: usize| -> Result<usize> { b.get(at..at + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]) as usize).ok_or_else(|| malformed(WHAT, "VBIB past its block")) };
        let list = |start: usize, n: usize| -> Result<Vec<Self>> {
            (0..n)
                .map(|k| {
                    let h = start + k * VBIB_HEADER;
                    let (count, raw) = (word(h)?, word(h + 4)?);
                    let (fields_at, n_fields) = (h + 8 + word(h + 8)?, word(h + 12)?);
                    let (data_at, len) = (h + 16 + word(h + 16)?, word(h + 20)?);
                    let fields = (0..n_fields)
                        .map(|j| {
                            let f = fields_at + j * VBIB_FIELD;
                            let name = b.get(f..f + 32).ok_or_else(|| malformed(WHAT, "VBIB field past its block"))?;
                            let name = String::from_utf8_lossy(name.split(|&c| c == 0).next().unwrap_or_default()).into_owned();
                            Ok(Field { name, index: i64::from(word(f + 32)? as u32 as i32), format: word(f + 36)? as i64, offset: word(f + 40)? })
                        })
                        .collect::<Result<_>>()?;
                    let data = b.get(data_at..data_at + len).ok_or_else(|| malformed(WHAT, "VBIB data past its block"))?;
                    Ok(Self { count, size: raw & VBIB_SIZE, fields, data, zstd: raw & VBIB_ZSTD != 0, meshopt: None })
                })
                .collect()
        };
        Ok((list(word(0)?, word(4)?)?, list(8 + word(8)?, word(12)?)?))
    }

    /// Its bytes, zstd and/or meshopt decoded, and its elements' count and size.
    fn bytes(&self, vertex: bool) -> Result<(Vec<u8>, usize, usize)> {
        let (count, size) = (self.count, self.size);
        let total = count.checked_mul(size).ok_or_else(|| malformed(WHAT, "buffer size"))?;
        let mut data = self.data.to_vec();
        if self.zstd {
            // A meshopt stream inside zstd is at most a few bytes larger than the raw data.
            data = if self.meshopt != Some(false) { compress::zstd_bounded(&data, total + total / 4 + 4096, WHAT)? } else { compress::zstd(&data, total, WHAT)? };
        }
        if self.meshopt.unwrap_or(data.len() != total) {
            data = if vertex {
                meshopt::decode_vertex_buffer(count, size, &data)?
            } else {
                let indices = meshopt::decode_index_buffer(count, &data)?;
                return Ok((indices.iter().flat_map(|i| i.to_le_bytes()).collect(), count, 4));
            };
        }
        if data.len() < total {
            return Err(malformed(WHAT, "buffer shorter than its elements"));
        }
        Ok((data, count, size))
    }

    /// A vertex buffer's bytes decoded, with its fields.
    fn stream(self) -> Result<Stream> {
        let (data, count, stride) = self.bytes(true)?;
        Ok(Stream { data, count, stride, fields: self.fields })
    }
}

fn decode_indices(stored: &Stored) -> Result<Vec<u32>> {
    let (data, count, size) = stored.bytes(false)?;
    Ok(match size {
        2 => data.chunks_exact(2).take(count).map(|c| u32::from(u16::from_le_bytes([c[0], c[1]]))).collect(),
        4 => data.chunks_exact(4).take(count).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
        s => return Err(malformed(WHAT, format!("index size {s}"))),
    })
}

/// A vertex attribute: the stream it is in, its format and its offset in the stream's vertex.
struct Attribute {
    stream: usize,
    format: i64,
    offset: usize,
}

/// The vertices of `streams` bound together, each attribute read from the first stream that has
/// it.
fn decode_vertices(streams: &[&Stream], remap: &[u16]) -> Result<Vec<Vertex>> {
    let count = streams.iter().map(|s| s.count).min().unwrap_or(0);
    let attribute_at = |name: &str, index: i64| -> Option<Attribute> {
        streams.iter().enumerate().find_map(|(stream, s)| s.fields.iter().find(|f| f.name.eq_ignore_ascii_case(name) && f.index == index).map(|f| Attribute { stream, format: f.format, offset: f.offset }))
    };
    let attribute = |name: &str| attribute_at(name, 0);
    let position = attribute("POSITION").ok_or_else(|| malformed(WHAT, "no POSITION"))?;
    let (normal, uv, uv2, tangent) = (attribute("NORMAL"), attribute("TEXCOORD"), attribute_at("TEXCOORD", 1), attribute("TANGENT"));
    let (blend, weight) = (attribute("BLENDINDICES"), attribute("BLENDWEIGHT"));
    let (lightmap, color, paint) = (attribute_at("TEXCOORD", 3), attribute("COLOR"), attribute_at("TEXCOORD", 4));
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let field = |a: &Attribute, len: usize| {
            let s = streams[a.stream];
            let at = i * s.stride + a.offset;
            s.data.get(at..at + len).filter(|_| a.offset + len <= s.stride).ok_or_else(|| malformed(WHAT, "attribute past the vertex"))
        };
        let f32_at = |b: &[u8], k: usize| f32::from_le_bytes([b[k * 4], b[k * 4 + 1], b[k * 4 + 2], b[k * 4 + 3]]);
        let position = match position.format {
            R32G32B32_FLOAT | R32G32B32A32_FLOAT => {
                let b = field(&position, 12)?;
                [f32_at(b, 0), f32_at(b, 1), f32_at(b, 2)]
            }
            R16G16B16A16_FLOAT => {
                let b = field(&position, 6)?;
                [half(b, 0), half(b, 1), half(b, 2)]
            }
            f => return Err(malformed(WHAT, format!("position format {f}"))),
        };
        let (normal, tangent) = match &normal {
            Some(a) if a.format == R32_UINT => {
                let b = field(a, 4)?;
                frame_v2(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            }
            Some(a) if a.format == R8G8B8A8_UNORM => {
                let b = field(a, 4)?;
                let t = normal_v1(f32::from(b[2]), f32::from(b[3]));
                (normal_v1(f32::from(b[0]), f32::from(b[1])), [t[0], t[1], t[2], if b[3] < 128 { -1.0 } else { 1.0 }])
            }
            Some(a) if a.format == R32G32B32_FLOAT => {
                let b = field(a, 12)?;
                let n = [f32_at(b, 0), f32_at(b, 1), f32_at(b, 2)];
                let t = match &tangent {
                    Some(t) if t.format == R32G32B32A32_FLOAT => {
                        let b = field(t, 16)?;
                        [f32_at(b, 0), f32_at(b, 1), f32_at(b, 2), f32_at(b, 3).signum()]
                    }
                    _ => any_tangent(n),
                };
                (n, t)
            }
            _ => ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0, 1.0]),
        };
        let texcoord = |a: &Option<Attribute>| -> Result<[f32; 2]> {
            Ok(match a {
                Some(a) if a.format == R32G32_FLOAT => {
                    let b = field(a, 8)?;
                    [f32_at(b, 0), f32_at(b, 1)]
                }
                Some(a) if a.format == R16G16_FLOAT => {
                    let b = field(a, 4)?;
                    [half(b, 0), half(b, 1)]
                }
                Some(a) if a.format == R16G16_UNORM => {
                    let b = field(a, 4)?;
                    [f32::from(u16::from_le_bytes([b[0], b[1]])) / 65535.0, f32::from(u16::from_le_bytes([b[2], b[3]])) / 65535.0]
                }
                Some(a) if a.format == R16G16_SNORM => {
                    let b = field(a, 4)?;
                    [f32::from(i16::from_le_bytes([b[0], b[1]])) / 32767.0, f32::from(i16::from_le_bytes([b[2], b[3]])) / 32767.0]
                }
                _ => [0.0, 0.0],
            })
        };
        let (uv, uv2, lightmap) = (texcoord(&uv)?, texcoord(&uv2)?, texcoord(&lightmap)?);
        let unorm8 = |a: &Option<Attribute>, default: [f32; 4]| -> Result<[f32; 4]> {
            Ok(match a.as_ref().filter(|a| a.format == R8G8B8A8_UNORM) {
                Some(a) => {
                    let b = field(a, 4)?;
                    [0, 1, 2, 3].map(|k| f32::from(b[k]) / 255.0)
                }
                None => default,
            })
        };
        let (color, paint) = (unorm8(&color, [1.0; 4])?, unorm8(&paint, [0.0; 4])?);
        let mut bones = [remap.first().copied().unwrap_or(0); 4];
        if let Some(a) = blend.as_ref().filter(|a| a.format == R8G8B8A8_UINT) {
            for (bone, &local) in bones.iter_mut().zip(field(a, 4)?) {
                *bone = remap.get(usize::from(local)).copied().unwrap_or(0);
            }
        }
        // No weights: the first bone alone (rigid meshes carry indices only).
        let mut weights = [1.0, 0.0, 0.0, 0.0];
        if let Some(a) = weight.as_ref().filter(|a| a.format == R8G8B8A8_UNORM) {
            let b = field(a, 4)?;
            let sum: u32 = b.iter().map(|&w| u32::from(w)).sum();
            if sum > 0 {
                weights = [0, 1, 2, 3].map(|k| f32::from(b[k]) / sum as f32);
            }
        }
        out.push(Vertex { position, normal, tangent, uv, uv2, bones, weights, lightmap, color, paint });
    }
    Ok(out)
}

/// Half float `k` of `b`.
fn half(b: &[u8], k: usize) -> f32 {
    let h = u16::from_le_bytes([b[k * 2], b[k * 2 + 1]]);
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((h >> 10) & 0x1F);
    let frac = f32::from(h & 0x3FF);
    sign * match exp {
        0 => frac * 2f32.powi(-24),
        31 => f32::INFINITY,
        e => (1.0 + frac / 1024.0) * 2f32.powi(e - 15),
    }
}

/// A version 2 compressed tangent frame (CS2): the normal octahedral in X/Y (10 bits each), the
/// tangent as an 11-bit angle around it from a direction derived from the normal alone, and the
/// bitangent's sign in the low bit.
fn frame_v2(packed: u32) -> ([f32; 3], [f32; 4]) {
    let x = ((packed >> 12) & 0x3FF) as f32 / 1023.0 * 2.0 - 1.0;
    let y = ((packed >> 22) & 0x3FF) as f32 / 1023.0 * 2.0 - 1.0;
    let z = 1.0 - x.abs() - y.abs();
    // Below the octahedron's equator X and Y carry the folded-over part of Z.
    let fold = (-z).clamp(0.0, 1.0);
    let x = x + if x >= 0.0 { -fold } else { fold };
    let y = y + if y >= 0.0 { -fold } else { fold };
    let n = normalize([x, y, z]);
    let sign = if n[2] >= 0.0 { 1.0 } else { -1.0 };
    let rcp = 1.0 / (sign + n[2]);
    let base = [-sign * n[0] * n[0] * rcp + 1.0, -sign * (n[0] * n[1]) * rcp, -sign * n[0]];
    let angle = ((packed >> 1) & 0x7FF) as f32 / 2047.0 * std::f32::consts::TAU;
    let (s, c) = angle.sin_cos();
    let cross = [n[1] * base[2] - n[2] * base[1], n[2] * base[0] - n[0] * base[2], n[0] * base[1] - n[1] * base[0]];
    let t = [0, 1, 2].map(|i| base[i] * c + cross[i] * s);
    (n, [t[0], t[1], t[2], if packed & 1 == 0 { -1.0 } else { 1.0 }])
}

/// Some unit vector at right angles to `n`, with a positive bitangent sign.
fn any_tangent(n: [f32; 3]) -> [f32; 4] {
    let axis = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let d = axis[0] * n[0] + axis[1] * n[1] + axis[2] * n[2];
    let t = normalize([axis[0] - n[0] * d, axis[1] - n[1] * d, axis[2] - n[2] * d]);
    [t[0], t[1], t[2], 1.0]
}

/// The normal of a version 1 compressed tangent frame (two bytes).
fn normal_v1(x: f32, y: f32) -> [f32; 3] {
    let (x, y) = (x - 128.0, y - 128.0);
    let z_sign_bit = if x < 0.0 { 1.0 } else { 0.0 };
    let t_sign_bit = if y < 0.0 { 1.0 } else { 0.0 };
    let z_sign = -(2.0 * z_sign_bit - 1.0);
    let t_sign = -(2.0 * t_sign_bit - 1.0);
    let x = x * z_sign - z_sign_bit - 64.0;
    let y = y * t_sign - t_sign_bit - 64.0;
    let x_sign_bit = if x < 0.0 { 1.0 } else { 0.0 };
    let y_sign_bit = if y < 0.0 { 1.0 } else { 0.0 };
    let x_sign = -(2.0 * x_sign_bit - 1.0);
    let y_sign = -(2.0 * y_sign_bit - 1.0);
    let x = (x * x_sign - x_sign_bit) / 63.0;
    let y = (y * y_sign - y_sign_bit) / 63.0;
    let z = 1.0 - x - y;
    let n = normalize([x, y, z]);
    [n[0] * x_sign, n[1] * y_sign, n[2] * z_sign]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 0.0 { [v[0] / len, v[1] / len, v[2] / len] } else { [0.0, 0.0, 1.0] }
}

fn vec3(v: Option<&Value>) -> [f32; 3] {
    let a: Vec<f32> = v.and_then(Value::as_array).unwrap_or_default().iter().filter_map(Value::as_f64).map(|f| f as f32).collect();
    [a.first().copied().unwrap_or(0.0), a.get(1).copied().unwrap_or(0.0), a.get(2).copied().unwrap_or(0.0)]
}

fn quat(v: Option<&Value>) -> [f32; 4] {
    let a: Vec<f32> = v.and_then(Value::as_array).unwrap_or_default().iter().filter_map(Value::as_f64).map(|f| f as f32).collect();
    if a.len() == 4 { [a[0], a[1], a[2], a[3]] } else { [0.0, 0.0, 0.0, 1.0] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_tangent_frames_unfold_the_octahedron() {
        let dot = |a: [f32; 3], b: [f32; 4]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        // X = Y = 0 (the 10-bit midpoint 511.5 rounds to 512) points along +Z.
        let (up, t) = frame_v2((512 << 12) | (512 << 22));
        assert!((up[2] - 1.0).abs() < 0.01, "{up:?}");
        // Angle 0 leaves the tangent on +X; the low bit clear means a negative bitangent.
        assert!((t[0] - 1.0).abs() < 0.01 && t[3] == -1.0, "{t:?}");
        // X = 1, Y = 0 is on the equator: +X; a quarter turn rotates the tangent about it.
        let (x, t) = frame_v2((1023 << 12) | (512 << 22) | (512 << 1) | 1);
        assert!((x[0] - 1.0).abs() < 0.01 && x[2].abs() < 0.01, "{x:?}");
        assert!(dot(x, t).abs() < 0.01 && t[3] == 1.0, "{t:?}");
        // X = Y = 1 folds below the equator: -Z.
        let (down, t) = frame_v2((1023 << 12) | (1023 << 22));
        assert!((down[2] + 1.0).abs() < 0.01 && dot(down, t).abs() < 0.01, "{down:?} {t:?}");
    }

    /// A slot at (0.4, 0.3) on the area from (0.2, 0.2) to (0.6, 0.4), as a model has it.
    fn sticker_slot() -> StickerSlot {
        let markup = "{\n\tStickerMarkup = [ { Index = 2 Mesh = \"body_hd\" Offset = [0.4, 0.3] Scale = 3.0 Rotation = 0.25 Polygons = [ { Vertices = [0.2, 0.2, 0.6, 0.2, 0.6, 0.4, 0.2, 0.2, 0.6, 0.4, 0.2, 0.4] } ] } ]\n}";
        let header = "<!-- kv3 encoding:text:version{e21c7f3c-8a33-41c5-9977-a76d3a32aa0d} format:generic:version{7412167c-06e9-4698-aff2-e63eb59037e7} -->\n";
        let mut slots = StickerSlot::parse_list(&kv3::parse_text(&format!("{header}{markup}")).unwrap());
        assert_eq!(slots.len(), 1);
        slots.remove(0)
    }

    #[test]
    fn a_sticker_goes_where_it_was_moved_and_turned() {
        let slot = sticker_slot();
        let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
        assert_eq!(slot.place([0.0; 2], 0.0), [0.4, 0.3, 3.0, 0.25], "left alone, its own place to the bit");
        assert!(close(slot.place([-0.1, 0.05], 90.0), [0.3, 0.35, 3.0, 0.5]), "a quarter turn on");
        assert!(close(slot.place([0.1, -0.05], -180.0), [0.5, 0.25, 3.0, -0.25]));
    }

    #[test]
    fn a_sticker_stays_on_its_slot_s_area() {
        let mut slot = sticker_slot();
        let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6;
        assert!(close(slot.held([0.9, 0.05]), [0.2, 0.05]), "off its side: to the nearest place on it");
        assert!(close(slot.held([-1.0, -1.0]), [-0.2, -0.1]), "off a corner: to the corner");
        assert!(slot.reach().into_iter().zip([[-0.2, -0.1], [0.2, 0.1]]).all(|(a, b)| close(a, b)));
        slot.area.clear();
        assert_eq!(slot.held([0.1, 0.0]), [0.0; 2], "no area: it does not move");
        assert_eq!(slot.reach(), [[0.0; 2]; 2]);
    }

    #[test]
    fn vbib_buffers_are_read_where_their_headers_point() {
        // One vertex buffer (3 positions, 12 bytes each) and one index buffer (3 u16s), each
        // header's offsets taken from the word they are read at.
        let mut b = Vec::new();
        let word = |b: &mut Vec<u8>, w: u32| b.extend_from_slice(&w.to_le_bytes());
        word(&mut b, 16); // vertex headers at 16
        word(&mut b, 1);
        word(&mut b, 32); // index headers at 8 + 32 = 40
        word(&mut b, 1);
        // Vertex header at 16: layout at 24 + 40 = 64, data at 32 + 88 = 120 (36 bytes).
        for w in [3, 12, 40, 1, 88, 36] {
            word(&mut b, w);
        }
        // Index header at 40: no layout, data at 56 + 100 = 156 (6 bytes).
        for w in [3, 2, 0, 0, 100, 6] {
            word(&mut b, w);
        }
        b.extend_from_slice(b"POSITION\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
        for w in [0, R32G32B32_FLOAT as u32, 0, 0, 0, 0] {
            word(&mut b, w);
        }
        for v in [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for i in [2u16, 0, 1] {
            b.extend_from_slice(&i.to_le_bytes());
        }
        let (vertices, indices) = Stored::vbib(&b).expect("read");
        let stream = vertices.into_iter().next().expect("a vertex buffer").stream().expect("its bytes");
        let positions: Vec<[f32; 3]> = decode_vertices(&[&stream], &[]).expect("vertices").iter().map(|v| v.position).collect();
        assert_eq!(positions, [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]]);
        assert_eq!(decode_indices(&indices[0]).expect("indices"), [2, 0, 1]);
    }
}
