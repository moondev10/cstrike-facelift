//! What a map is drawn from ([`Desc`]): its geometry and instances, its materials as CS2's
//! shaders take them, its baked lighting, its fog and its post-processing.

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Vec3, Vec4};

use super::{cables, complex, effects, environment, environment_blend, foliage, glass, overlay, parallax, simple, vertexlit, water, wind};

/// What a map is drawn from: its vertices and indices, the instances placing them, its
/// materials, its draw calls and its lighting; and the particle effects it places, for the
/// caller to run.
pub struct Desc {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub instances: Vec<Instance>,
    pub materials: Vec<Material>,
    pub draws: Vec<DrawCall>,
    pub lighting: Lighting,
    pub effects: Vec<Effect>,
    /// Where players start: places and angles (pitch, yaw, roll).
    pub spawns: Vec<(Vec3, Vec3)>,
    /// The cameras and preview models a menu's scene names ([`Point`]).
    pub points: Vec<Point>,
}

/// A place a menu's scene names (`cam_default`, `vanity_character`): a camera
/// (`point_camera_vertical_fov`) with its vertical field of view, or where a preview model
/// stands (`csgo_player_previewmodel`, `csgo_item_previewmodel`); or, by its class, where the
/// player's chicken does (`cs_pet_placement`).
#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub name: String,
    pub origin: Vec3,
    /// Pitch, yaw, roll.
    pub angles: Vec3,
    /// A camera's vertical field of view, degrees.
    pub fov: Option<f32>,
    /// A camera's depth of field, when it has one (`dof_enabled`).
    pub lens: Option<crate::dof::Lens>,
}

/// A particle effect a map places (`info_particle_system`): its system and where it stands.
#[derive(Debug, Clone)]
pub struct Effect {
    pub system: String,
    pub origin: Vec3,
    pub rotation: Mat3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, Default)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    /// The tangent along U, the bitangent's sign in W.
    pub tangent: [f32; 4],
    pub uv: [f32; 2],
    /// Where in the lightmap (before [`Lighting::lightmap_scale`]).
    pub lightmap: [f32; 2],
    /// A world mesh's paint (`TEXCOORD4`: the layers' blend in red, the puddles' in blue and
    /// their softness in alpha).
    pub paint: [u8; 4],
    /// The second UV set (`TEXCOORD1`); of a surface that scrolls ([`Placed::scroll`], the
    /// generic shader's), in X the U it moves by for each unit of it.
    pub uv2: [f32; 2],
    /// The vertex colour (`COLOR`: a tint, its strength in alpha).
    pub color: [u8; 4],
}

/// A placement of geometry: model space into the world, its colour (sRGB) and opacity, whether
/// it moves (placed by the caller each frame, [`Placed`]; hidden in a frame it is not), and
/// whether it is of the 3D skybox (drawn behind all else of the map).
#[derive(Debug, Clone, Copy)]
pub struct Instance {
    pub transform: Mat4,
    pub tint: [f32; 4],
    pub moving: bool,
    pub sky: bool,
    /// Whether it is drawn into the shadow maps (CS2's objects without `OBJECT_TYPE_NO_SHADOWS`).
    pub casts_shadows: bool,
    /// Its environment map, when its object has one bound once (CS2's
    /// `NEEDS_STATIC_ENVMAP_BINDING`: [`Lighting::env_maps`]' index); else its pixels blend the
    /// environment maps they are in.
    pub env: Option<u32>,
}

/// A moving instance's place this frame: model space into the world, and its opacity (below 1
/// it is blended over what is behind). One that does not move may be placed where it is, for its
/// `scroll`.
#[derive(Debug, Clone, Copy)]
pub struct Placed {
    pub instance: u32,
    pub transform: Mat4,
    pub opacity: f32,
    /// How far its scrolling surfaces' textures have moved ([`Vertex::uv2`]).
    pub scroll: f32,
    /// How much nearer than it is it is drawn (clip space z), for one lying flush on another
    /// surface to show over it.
    pub lift: f32,
    /// Its draws show the second of their [`DrawCall::turns`].
    pub alternate: bool,
}

/// Indices `first_index..first_index + count` (offset by `base_vertex`) of `instance`, with
/// `material`.
#[derive(Debug, Clone, Copy)]
pub struct DrawCall {
    pub material: usize,
    pub first_index: u32,
    pub count: u32,
    pub base_vertex: i32,
    pub instance: u32,
    /// Where its material changes with the time: which of the materials the frame is given
    /// ([`super::Map::draw`]'s `shown`) it has, and which while its instance is
    /// [`Placed::alternate`]; all of `material`'s shader and pass.
    pub turns: Option<[u32; 2]>,
}

/// How a material is lit: by the lightmaps (csgo_lightmappedgeneric), by the light probe
/// volumes (the props' shaders), not at all, or black; or water (the sky reflected off its
/// ripples over its body, `map.wgsl`'s `water`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Lightmapped = 0,
    Probed = 1,
    Black = 2,
    Unlit = 3,
    Water = 4,
}

/// Material flags ([`Params::flags`]).
pub const ALPHA_TEST: u32 = 1;
pub const TINT_MASK: u32 = 2;
pub const LAYERS: u32 = 4;
/// CS2's indirect specular (`F_SPECULAR_INDIRECT`): the environment maps reflected.
pub const SPECULAR_INDIRECT: u32 = 8;
/// An overlay: CS2's static overlay (`csgo_static_overlay`, a decal blended over the surface it
/// lies on) or csgo_lightmappedgeneric's `F_OVERLAY` (a sign or a stain drawn on a wall): drawn
/// with their features' depth bias ([`OVERLAY_STATE`]), [`GENERIC_OVERLAY`]'s pipelines.
pub const OVERLAY: u32 = 16;
/// CS2's backfaces drawn (`F_RENDER_BACKFACES`): both sides of its faces.
pub const TWO_SIDED: u32 = 32;
/// CS2's direct specular (`F_SPECULAR_DIRECT`, which takes the indirect's too): the lights'
/// highlights.
pub const SPECULAR_DIRECT: u32 = 128;
/// `F_DONT_FLIP_BACKFACE_NORMALS`: a back face lit with its front's normal.
pub const DONT_FLIP: u32 = 256;
/// `F_NO_SPECULAR_AT_FULL_ROUGHNESS`: the roughness pushed past 1 near it (no highlight left).
pub const NO_SPECULAR_AT_FULL_ROUGHNESS: u32 = 512;
/// `F_DETAILTEXTURE`: the first layer's detail texture over the colour (mod 2×).
pub const DETAIL: u32 = 1024;

/// The identity texture coordinate transform (a row pair: `dot(uv, xy) + w`).
const IDENTITY_XFORM: [[f32; 4]; 2] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]];

/// A material's constants as `map.wgsl` takes them (CS2's parameters in each's doc).
#[derive(Debug, Clone, Copy)]
pub struct Params {
    pub flags: u32,
    /// `F_FANCY_BLENDING`.
    pub fancy: i32,
    /// `g_vLayer1Tint`, `g_vLayer2Tint`, `g_vColorTint`, `g_vLayerBorderTint`.
    pub tint1: [f32; 4],
    pub tint2: [f32; 4],
    pub color_tint: [f32; 4],
    pub border_tint: [f32; 4],
    /// `g_flBlendSoftness`, `g_flLayerBorderStrength`, `g_flLayerBorderOffset`,
    /// `g_flLayerBorderSoftness`.
    pub blend: [f32; 4],
    /// `g_flBevelBlendWidth`, `g_flBevelBlendSharpness`, `g_flBevelBlendStrength`,
    /// `g_flMetalness`.
    pub bevel: [f32; 4],
    /// `g_flModelTintAmount`, `g_flOpacityScale`, `g_flAlphaTestReference`,
    /// `g_flVertexColorOpacityScale`.
    pub misc: [f32; 4],
    /// The vertex program's texture coordinate transforms (`F_TEXTURETRANSFORMS`), row pairs:
    /// `g_vLayer1TexCoordXform0/1` (of the UV), then off that, `g_vLayer1NormalTexCoordXform…`,
    /// `g_vLayer2TexCoordXform…`, `g_vLayer2NormalTexCoordXform…`,
    /// `g_vBlendModulateTexCoordXform…`.
    pub xforms: [[f32; 4]; 10],
    /// `g_vLayer1DetailTintAndBlend`.
    pub detail: [f32; 4],
    /// `g_vLayer1DetailScale` (xy), `g_flOverlayLift`.
    pub detail_scale: [f32; 4],
}

impl Default for Params {
    fn default() -> Self {
        let [x0, x1] = IDENTITY_XFORM;
        Self {
            flags: 0,
            fancy: 0,
            tint1: [1.0; 4],
            tint2: [1.0; 4],
            color_tint: [1.0; 4],
            border_tint: [1.0; 4],
            blend: [0.0; 4],
            bevel: [0.0; 4],
            misc: [1.0, 1.0, 0.5, 1.0],
            xforms: [x0, x1, x0, x1, x0, x1, x0, x1, x0, x1],
            detail: [1.0, 1.0, 1.0, 0.0],
            detail_scale: [1.0, 1.0, 0.0, 0.0],
        }
    }
}

/// A material: how it is lit, whether it is blended over what is behind, and the shader that
/// draws it, with its constants and textures.
pub struct Material {
    pub kind: Kind,
    pub translucent: bool,
    pub shader: Shader,
    /// How its textures wrap (CS2's `g_sUserConfig` sampler: `g_nTextureAddressModeU`, `…V`; 0
    /// wrap, 1 mirror, 2 clamp, 3 border, 4 mirror once).
    pub address: [u32; 2],
}

/// The map's shaders, each CS2's own ported in a module of its own over `shading.wgsl`.
pub enum Shader {
    /// `map.wgsl`: csgo_lightmappedgeneric, and those not ported on their own yet: its
    /// constants and textures (each layer's colour, normal (CS2's octahedral RG) and occlusion,
    /// the layers' blend modulation, the first layer's detail).
    Generic { params: Box<Params>, textures: Box<[Texture; 8]> },
    /// `environment.wgsl`: csgo_environment.
    Environment(Box<environment::Material>),
    /// `environment_blend.wgsl`: csgo_environment_blend.
    EnvironmentBlend(Box<environment_blend::Material>),
    /// `foliage.wgsl`: csgo_foliage.
    Foliage(Box<foliage::Material>),
    /// `complex.wgsl`: csgo_complex.
    Complex(Box<complex::Material>),
    /// `overlay.wgsl`: csgo_static_overlay.
    Overlay(Box<overlay::Material>),
    /// `vertexlit.wgsl`: csgo_vertexlitgeneric.
    VertexLit(Box<vertexlit::Material>),
    /// `simple.wgsl`: csgo_simple.
    Simple(Box<simple::Material>),
    /// `parallax.wgsl`: csgo_simple_3layer_parallax.
    Parallax(Box<parallax::Material>),
    /// `glass.wgsl`: csgo_glass.
    Glass(Box<glass::Material>),
    /// `water.wgsl`: csgo_water_fancy.
    Water(Box<water::Material>),
    /// `cables.wgsl`: cables (the ropes' C_OP_RenderCables material).
    Cables(Box<cables::Material>),
    /// `effects.wgsl`: csgo_effects.
    Effects(Box<effects::Material>),
    /// `unlit.wgsl`: csgo_unlitgeneric.
    Unlit(Box<effects::Unlit>),
}

/// A texture: a CS2 texture resource, an image of the caller's, or one colour.
pub enum Texture {
    /// A `.vtex` resource, read as sRGB colour or as stored.
    Resource { path: String, srgb: bool },
    Image(Image),
    Solid { rgba: [u8; 4], srgb: bool },
}

/// An image's first level (rows from the top; a volume's slices one after another), its mips
/// made from it when asked (RGBA8 only).
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Slices deep; 1 for a flat image.
    pub depth: u32,
    pub format: ImageFormat,
    pub data: Vec<u8>,
    pub mips: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Rgba8 { srgb: bool },
    /// A normal's two channels alone (its map's roughness, where a material reads it, 0).
    Rg8,
    /// Linear light in half floats.
    Rgba16Float,
}

/// The light a map is drawn in.
pub struct Lighting {
    pub sun: Option<Sun>,
    /// The light around where no probe volume reaches: `dot(row, (n, 1))` per channel.
    pub ambient: [[f32; 4]; 3],
    /// What the vertices' lightmap UVs are scaled by.
    pub lightmap_scale: [f32; 2],
    /// The lightmaps: the baked light (linear), the direction it mostly comes from
    /// (`directional_irradiance`) and the lights' baked shadows (a channel each, 1 shadowed).
    pub irradiance: Option<Texture>,
    pub directional: Option<Texture>,
    pub shadows: Option<Texture>,
    pub probes: Option<Probes>,
    pub env_maps: Option<EnvMaps>,
    /// The lights drawn per pixel (CS2's `directlight` 2 and 3 lights), and each one's entity
    /// name and `brightness` (stops) where it has them (an entity input may switch or
    /// brighten it by its name: [`super::Map::set_lights`]).
    pub lights: Vec<Light>,
    pub light_names: Vec<(String, f32)>,
    /// The `brightness` the sun's colour holds (an entity input may set another:
    /// [`super::Map::set_sun_brightness`]).
    pub sun_brightness: f32,
    pub fog: Option<Fog>,
    pub gradient_fog: Option<GradientFog>,
    pub post: Post,
    /// The sky's material (`sky.vfx`).
    pub sky: Option<String>,
    /// The map's `env_wind` (none: worldrenderer's `r_world_wind_dir` and `_strength`).
    pub wind: Option<wind::EnvWind>,
}

/// The sun: towards it, its light (linear), its channel in the baked shadows, the least
/// roughness it lights with (`minroughness`) and how wide it is in the sky (`angulardiameter`,
/// degrees: what its baked shadows' penumbra is as wide as).
#[derive(Debug, Clone, Copy)]
pub struct Sun {
    pub towards: Vec3,
    pub color: Vec3,
    pub shadow_channel: Option<u32>,
    pub min_roughness: f32,
    pub angular_diameter: f32,
}

/// The environment maps (`env_combined_light_probe_volume`, `env_cubemap`, `env_cubemap_box`):
/// their cube array (CS2 bakes a map's into one) and each, in the light binner's order (by
/// priority, highest first, then by volume, smallest first).
pub struct EnvMaps {
    pub cubes: Texture,
    pub maps: Vec<EnvMap>,
}

/// An environment map: its placement (model space into the world), its shape and the fades at
/// its edges, its cube in the array, its priority (`indoor_outdoor_level`), its light's tint and
/// its normalization (the cube's light in a direction: `dot((n, 1), normalization)`).
#[derive(Debug, Clone, Copy)]
pub struct EnvMap {
    pub transform: Mat4,
    pub shape: EnvShape,
    pub slice: u32,
    pub priority: i32,
    pub tint: Vec3,
    pub normalization: Vec4,
}

/// An environment map's reach: a box (its own space; the fades per axis) or a sphere.
#[derive(Debug, Clone, Copy)]
pub enum EnvShape {
    Box { mins: Vec3, maxs: Vec3, fade: Vec3 },
    Sphere { radius: f32, fade: f32 },
}

/// A light drawn per pixel as CS2's scene system hands it to its shaders: where it reaches (its
/// projective box and precomputed bounds), its falloffs, its window, its light.
#[derive(Debug, Clone, Copy)]
pub struct Light {
    /// World → the light's box: lit where |x|, |y| < 1 and 0 < z < 1 after the divide.
    pub to_light: Mat4,
    /// Where it is placed (its entity's origin).
    pub origin: Vec3,
    /// World → its precomputed bounds' unit box (`None`: unbounded).
    pub bounds: Option<Mat4>,
    /// Where it shines from, and the squared distance its inverse-square falloff starts at;
    /// 0: a parallel light, `position` towards it.
    pub position: Vec3,
    pub start2: f32,
    /// `clamp(x + y × distance)`.
    pub distance_fade: [f32; 2],
    /// One over the box's depth its near and far skirts fade over (0: none).
    pub skirts: [f32; 2],
    /// Linear, where its falloff starts.
    pub color: Vec3,
    /// The way it faces (the angle is measured off it), and its tube's half length along its own
    /// Y (`line_axis`).
    pub axis: Vec3,
    pub line: f32,
    pub line_axis: Vec3,
    /// `clamp(x + y × cos)` of the angle off its axis (the cosine negated: towards it).
    pub angle_fade: [f32; 2],
    /// Its window in the box: the inner extents fully lit, and how round it is (0 a rectangle).
    pub window: [f32; 3],
    pub min_roughness: f32,
    /// Its channel of the baked shadows.
    pub shadow_channel: Option<u32>,
    /// Its world box (mins, maxs): the screen it covers is its diagonal over its distance, and
    /// what stands in it casts its shadow.
    pub extent: [Vec3; 2],
    /// The screen sizes it fades out between (`fade_size_start`, `fade_size_end`), and its
    /// shadow (`shadowfade_size_start`, `shadowfade_size_end`).
    pub fade_sizes: [f32; 2],
    pub shadow_fade_sizes: [f32; 2],
    /// Whether it shadows what moves (`castshadows` 1: drawn into the shadow atlas).
    pub casts_shadows: bool,
    /// Its `shadowmapsize` (texels; `None` without the key).
    pub shadow_map_size: Option<f32>,
}

impl Light {
    /// Whether it lights `p` at all (in its box and bounds, short of its distance and angle
    /// fades' ends), as the shader takes it.
    pub fn reaches(&self, p: Vec3) -> bool {
        let h = self.to_light * p.extend(1.0);
        let q = h.truncate() / h.w;
        if h.w <= 0.0 || q.x.abs() >= 1.0 || q.y.abs() >= 1.0 || q.z <= 0.0 || q.z >= 1.0 {
            return false;
        }
        if self.bounds.is_some_and(|b| b.transform_point3(p).abs().max_element() > 1.0) {
            return false;
        }
        if self.start2 == 0.0 {
            return true;
        }
        let d = self.position - p;
        let fade = |[x, y]: [f32; 2], t: f32| x + y * t > 0.0;
        // A tube's angle is off the nearest point of its line: no cut here.
        fade(self.distance_fade, d.length()) && (self.line > 0.0 || fade(self.angle_fade, self.axis.dot(d.normalize_or_zero())))
    }
}

/// Light probe volumes: their atlas of ambient cubes (six directions' slices along Z) and of
/// baked shadows, and each volume's box and place in them.
pub struct Probes {
    pub atlas: Texture,
    pub shadows: Texture,
    pub volumes: Vec<ProbeVolume>,
}

/// A light probe volume: its box (mins, maxs) about its origin turned by `rotation`, the fade
/// at its edges, its probes per axis and their corner in the atlas (in probes).
#[derive(Debug, Clone, Copy)]
pub struct ProbeVolume {
    pub origin: Vec3,
    pub rotation: Mat3,
    pub mins: Vec3,
    pub maxs: Vec3,
    pub fade: Vec3,
    pub size: Vec3,
    pub atlas: Vec3,
}

/// CS2's cubemap fog: towards the sky's light (a cube, at `brightness`) by distance from
/// `start` to `end` (to the power of `falloff`) and by height (start, end, exponent), at most
/// `max_opacity`, the cube's mips blurring as the fog thins (`lod_bias`).
pub struct Fog {
    pub start: f32,
    pub end: f32,
    pub falloff: f32,
    pub max_opacity: f32,
    pub lod_bias: f32,
    pub height: Option<[f32; 3]>,
    pub brightness: f32,
    pub sky: Texture,
}

/// CS2's gradient fog (`env_gradient_fog`, as `C_GradientFog` hands it on): towards `color`
/// (linear, times its strength) by distance from `start` to `end` and, with height fog, by
/// height from `start` (densest) to `end`, each to the power of its exponent, at most
/// `max_opacity`.
#[derive(Debug, Clone, Copy)]
pub struct GradientFog {
    pub start: f32,
    pub end: f32,
    pub height: Option<[f32; 2]>,
    pub max_opacity: f32,
    pub falloff: f32,
    pub vertical: f32,
    pub color: Vec3,
}

/// CS2's post-processing (a map's post-processing volume and its `.vpost`): the exposure (2 to
/// its bias), the auto exposure's settings, the filmic curve, the bloom, the local contrast, the
/// vignette and the colour correction volume.
pub struct Post {
    pub exposure: f32,
    pub auto: crate::shadows::AutoExposure,
    pub curve: Curve,
    pub bloom: Bloom,
    pub contrast: Option<LocalContrast>,
    pub vignette: Option<Vignette>,
    pub lut: Option<Lut>,
}

impl Default for Post {
    /// No volume: no exposure bias, CS2's defaults for the auto exposure and the curve, no
    /// bloom, local contrast, vignette or colour correction.
    fn default() -> Post {
        Post { exposure: 1.0, auto: crate::shadows::AutoExposure::default(), curve: Curve::default(), bloom: Bloom::default(), contrast: None, vignette: None, lut: None }
    }
}

/// A `.vpost`'s bloom (`PostProcessingBloomParameters_t`): the bright light (past `threshold`,
/// over `width`) blurred down five levels, each weighted and tinted (`m_flBlurWeight`,
/// `m_vBlurTint`), added before the curve (`add`), blended in before it (`blur`) or screened
/// over the picture after it (`screen`); the sky's own strength (`skybox`).
#[derive(Debug, Clone, Copy)]
pub struct Bloom {
    pub screen: f32,
    pub add: f32,
    pub blur: f32,
    pub threshold: f32,
    pub width: f32,
    pub skybox: f32,
    pub weights: [f32; 5],
    pub tints: [[f32; 3]; 5],
}

impl Bloom {
    /// CS2's usual (de_dust2's `.vpost`'s): screened, its five levels even and untinted.
    pub const USUAL: Bloom = Bloom { screen: 0.184, add: 0.0, blur: 0.0, threshold: 1.974, width: 2.364, skybox: 0.9994, weights: [0.2; 5], tints: [[1.0; 3]; 5] };
    /// [`Bloom::USUAL`] over a frame that is not CS2's light: what the effects draw into the
    /// bloom ([`crate::post::Glow`]) alone, the frame's own light never past the threshold.
    pub const OF_EFFECTS: Bloom = Bloom { threshold: 1e9, width: 1.0, ..Bloom::USUAL };
}

impl Default for Bloom {
    /// No bloom parameters: all zero (`sub_18005B220`).
    fn default() -> Bloom {
        Bloom { screen: 0.0, add: 0.0, blur: 0.0, threshold: 0.0, width: 0.0, skybox: 0.0, weights: [0.0; 5], tints: [[0.0; 3]; 5] }
    }
}

/// A `.vpost`'s local contrast (`PostProcessingLocalContrastParameters_t`): the light pushed
/// from its blurred surroundings by `strength`, by `edge` towards the screen's edge between the
/// vignette's `start` and `end`, where it goes `blur` of the way to the blurred light.
#[derive(Debug, Clone, Copy)]
pub struct LocalContrast {
    pub strength: f32,
    pub edge: f32,
    pub start: f32,
    pub end: f32,
    pub blur: f32,
}

/// A `.vpost`'s vignette (`PostProcessingVignetteParameters_t`).
#[derive(Debug, Clone, Copy)]
pub struct Vignette {
    pub strength: f32,
    pub center: [f32; 2],
    pub radius: f32,
    pub roundness: f32,
    pub feather: f32,
    pub tint: [f32; 3],
}

/// Hable's filmic curve as a `.vpost`'s tonemap parameters set it, to its white point (in
/// stops).
#[derive(Debug, Clone, Copy)]
pub struct Curve {
    pub shoulder: f32,
    pub linear: f32,
    pub angle: f32,
    pub toe: f32,
    pub toe_num: f32,
    pub toe_denom: f32,
    pub white: f32,
}

impl Default for Curve {
    /// No tonemap parameters: csgo's `gameinfo.gi` sets `Tonemapping_DefaultFilmicLinear`, so
    /// materialsystem2's filmic linear curve (`sub_18005A3B0`).
    fn default() -> Self {
        Self { shoulder: 0.0, linear: 0.001, angle: 0.001, toe: 1.0, toe_num: 1.0, toe_denom: 1.0, white: 1.5 }
    }
}

/// A colour correction volume: `size` on a side, RGBA8, and the share of the uncorrected
/// colour kept.
pub struct Lut {
    pub size: u32,
    pub rgba: Vec<u8>,
    pub weight: f32,
}

impl Lut {
    /// Whether it holds a whole volume.
    pub(super) fn valid(&self) -> bool {
        self.size > 0 && self.rgba.len() >= (self.size * self.size * self.size * 4) as usize
    }
}

