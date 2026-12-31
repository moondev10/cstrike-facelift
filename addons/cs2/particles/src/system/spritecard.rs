//! `C_OP_RenderSprites` as CS2 draws it in Panorama: by `spritecard`'s own shaders (their
//! `D_PANORAMA_PARTICLE` combos), with the constant blocks, textures and instances
//! `particles.dll` fills for them — the renderer's shader features and flags (its vfunc 70,
//! `0x2cb3e0` over `0x2c9610`, each through `0x2c9490`; `EnableParticleShaderFeatureBranching`
//! is on in CS2's `gameinfo.gi`, so the features past `F_MOD2X` go to the flags only), its
//! vertex controls (`0x2bf830`: `0x2c9fb0`, then `0x2c5910` for the textures), its pixel
//! controls (`0x2c3250`, then `0x2c9e20`), the per-texture selectors packed by `0x2c03f0`, and
//! its instances (`0x2cebd0` from the builders, `0x24030`…). The sheet texture's rows are laid
//! as the vertex shader reads them (rendersystem's sheet cache).

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};

use cs2_assets::kv3::Value;
use cs2_assets::texture::{self, Mips, Sequence};
use cs2_assets::{Vpk, read_resource};
use glam::{Mat4, Vec3};

use super::{ALPHA, ALPHA2, CHANNEL_MIXES, Camera, Cx, EXTRA1, EXTRA2, Float, GRADIENT_WIDTH, LIFE, MANUAL_FRAME, PITCH, Particle, RADIUS, ROLL, Rng, SEQUENCE, TEXTURE_BLENDS, TRAIL, Vector, YAW, add, dot, draw_order, flag, gradient, hashed, length, normalized, scale, sub};
use crate::textures::TexFormat;

/// Textures decode no larger than this on a side, their mips below.
const TEXTURE_SIZE: u32 = 1024;
/// The sheet cache's columns (`Rendersystem/SheetCacheTextureCols`, by default 512, `0xf3019`):
/// two texels a sample of a sequence.
const SHEET_COLS: usize = 512;
/// The shader's names for a renderer's textures, the first to the fifth.
const LAYER_NAMES: [&str; 5] = ["g_tBaseTexture", "g_tTextureLayer1", "g_tTextureLayer2", "g_tTextureLayer3", "g_tTextureLayer4"];
/// The shader's name for the sheet texture.
const SHEET_NAME: &str = "g_tParticleSheetTexture";
/// `SpritecardVertexControls_t`, `SpriteCardPixelControls_t` and `PerViewConstantBuffer_t` as
/// far as the shaders read them: bytes.
const VERTEX_CONTROLS: usize = 0x120;
const PIXEL_CONTROLS: usize = 0x140;
const VIEW: usize = 0x1e0;
/// A sprite's instance, `spritecardparticlesnormal` (byte offsets).
pub mod sprite_instance {
    pub const STRIDE: usize = 0x4c;
    /// The seed, the extra data 1, the time (or the life's part), the extra data 2.
    pub const TIME: usize = 0x00;
    /// The sequence, nothing.
    pub const SEQUENCE: usize = 0x10;
    /// RGBA, a byte each.
    pub const COLOR: usize = 0x20;
    pub const POSITION: usize = 0x24;
    /// Roll, yaw and pitch (radians), radius.
    pub const ROTATION: usize = 0x30;
    pub const NORMAL: usize = 0x40;
}

/// A trail's or rope's instance, `spritecardparticlestrailwithnormal` (layout table `0x5ca5a0`;
/// byte offsets).
pub mod trail_instance {
    pub const STRIDE: usize = 0x94;
    /// The seed, the extra data 1, the time, the extra data 2.
    pub const TIME: usize = 0x00;
    /// The sequence, nothing, a rope's V at the start, nothing.
    pub const SEQUENCE: usize = 0x10;
    /// The tail's RGBA, a byte each.
    pub const TAIL_COLOR: usize = 0x20;
    /// The spline's points `k` (0 to 3) and their widths: the segment from P1 to P2.
    pub const fn point(k: usize) -> usize {
        0x24 + 16 * k
    }
    /// A rope's V at the end, its roll, yaw and pitch.
    pub const END: usize = 0x64;
    /// The head's RGBA, a byte each.
    pub const HEAD_COLOR: usize = 0x74;
    /// The horizontal and vertical crops, U's and V's flips, a byte each (255 unflipped).
    pub const CROP: usize = 0x78;
    pub const TAIL_NORMAL: usize = 0x7c;
    pub const HEAD_NORMAL: usize = 0x88;
}

/// The panel's scene's near and far planes [INFERENCE: the near plane where the panel's camera
/// stops showing particles before].
const NEAR: f32 = 1.0;
const FAR: f32 = 100_000.0;

/// `SpriteCardTextureType_t`, in its order (types from `NORMALMAP` on are not layers).
const TEXTURE_TYPES: [&str; 5] = ["DIFFUSE", "ZOOM", "1D_COLOR_LOOKUP", "UVDISTORTION", "UVDISTORTION_ZOOM"];
/// `SpriteCardPerParticleScale_t`, in its order.
const PER_PARTICLE: [&str; 14] = [
    "NONE",
    "PARTICLE_AGE",
    "ANIMATION_FRAME",
    "SHADER_EXTRA_DATA1",
    "SHADER_EXTRA_DATA2",
    "PARTICLE_ALPHA",
    "SHADER_RADIUS",
    "ROLL",
    "YAW",
    "PITCH",
    "RANDOM",
    "NEG_RANDOM",
    "RANDOM_TIME",
    "NEG_RANDOM_TIME",
];
/// `ParticleOutputBlendMode_t`, in its order, and what each gives the pixel controls (table
/// `0x526f60`).
const OUTPUT_BLENDS: [&str; 7] = ["ALPHA", "ADD", "BLEND_ADD", "HALF_BLEND_ADD", "NEG_HALF_BLEND_ADD", "MOD2X", "LIGHTEN"];
const OUTPUT_BLEND_FACTORS: [f32; 7] = [1.0, 0.0, -1.0, 0.5, -0.5, 1.0, 1.0];
const MOD2X: usize = 5;
const LIGHTEN: usize = 6;
const ORIENTATIONS: [&str; 6] = ["SCREEN_ALIGNED", "SCREEN_Z_ALIGNED", "WORLD_Z_ALIGNED", "ALIGN_TO_PARTICLE_NORMAL", "SCREENALIGN_TO_PARTICLE_NORMAL", "FULL_3AXIS_ROTATION"];
const ANIMATION_TYPES: [&str; 3] = ["FIXED_RATE", "FIT_LIFETIME", "MANUAL_FRAMES"];
const FOG_TYPES: [&str; 3] = ["GAME_DEFAULT", "ENABLED", "DISABLED"];

/// The flags word's bits (`F_*` features past `F_MOD2X`: the feature table `0x52c3a0`'s bit
/// less 19).
mod bit {
    pub const MOD2X: u32 = 1 << 0;
    pub const ORIENTATION: u32 = 1;
    pub const ADD_SELF: u32 = 1 << 4;
    pub const SATURATE: u32 = 1 << 5;
    pub const TINT_BY_FOW: u32 = 1 << 6;
    pub const FOG: u32 = 1 << 7;
    pub const GLOBAL_LIGHT: u32 = 1 << 8;
    pub const SELF_ILLUM_OVER_1: u32 = 1 << 9;
    pub const BLEND_FRAMES: u32 = 1 << 10;
    pub const ANIMATE_IN_FPS: u32 = 1 << 12;
    pub const NO_NORMAL: u32 = 1 << 13;
    pub const ADDRESS_V_CLAMP: u32 = 1 << 14;
    pub const SEQUENCES: u32 = 1 << 15;
    pub const MAX_LUMINANCE: u32 = 1 << 16;
    pub const ALPHA_REFERENCE: u32 = 1 << 18;
}

/// `SpritecardVertexControls_t`'s fields (byte offsets; `l` a texture, 0 to 4).
mod vs {
    /// Min size, start and end fade sizes, max size (times the distance).
    pub const SIZES: usize = 0x00;
    /// Less the depth bias.
    pub const DEPTH_BIAS: usize = 0x10;
    /// The centre's offset, X and Y.
    pub const CENTER: usize = 0x14;
    pub const ANIMATION_RATE: usize = 0x1c;
    /// The start and end of the fade by angle (`m_flStartFadeDot`, `m_flEndFadeDot`).
    pub const FADE_DOTS: usize = 0x20;
    /// Over 0: sizes clamped and faded.
    pub const SIZE_CLAMP: usize = 0x28;
    pub const SUB_PIXEL: usize = 0x2c;
    pub const DIRECTIONALITY: usize = 0x30;
    /// The first texture's zoom.
    pub const ZOOM_0: usize = 0x34;
    /// A rope's V offset.
    pub const V_OFFSET: usize = 0x38;
    /// The second texture's zoom; a trail's or rope's V scale (0: none).
    pub const ZOOM_1: usize = 0x3c;
    pub const V_SCALE: usize = 0x3c;
    /// The per-particle selectors packed (as floats): offset U and randomizing, offset V, then
    /// the blend's with the alpha reference's and gamma.
    pub const SELECTORS_U: usize = 0x40;
    pub const SELECTORS_V: usize = 0x44;
    pub const SELECTORS_BLEND: usize = 0x48;
    /// Texture `l`'s rotation (radians; a sheet's degrees).
    pub const fn rotation(l: usize) -> usize {
        if l == 0 { 0x4c } else { 0xa0 + 4 * (l - 1) }
    }
    /// Texture `l`'s offset (U, V) and scale (U, V).
    pub const fn uv(l: usize) -> usize {
        0x50 + 16 * l
    }
    /// The sheet texture's columns and one over its rows.
    pub const SHEET_SIZE: usize = 0xb0;
    /// Texture `l`'s sequences in the sheet texture: the first's V and their count.
    pub const fn sheet(l: usize) -> usize {
        0xb8 + 8 * l
    }
    /// The scale, rotation, zoom and distortion selectors, 16 bits a texture (three u32).
    pub const SELECTORS: usize = 0x100;
    pub const FLAGS: usize = 0x10c;
    /// What Panorama's combos add to a full light (1 a channel) for the light on it: where the
    /// world's sum the scene's own (the sun's, what comes from around, the lamps near).
    pub const LIGHT: usize = 0x110;
}

/// `SpriteCardPixelControls_t`'s fields (byte offsets).
mod ps {
    pub const SELF_ILLUM: usize = 0x00;
    pub const DIFFUSE: usize = 0x04;
    /// The feathering's start and end (1 without).
    pub const FEATHER: usize = 0x10;
    /// The add-self factor (1 in MOD2X).
    pub const ADD_SELF: usize = 0x18;
    /// The output blend's alpha factor (table `0x526f60`).
    pub const BLEND_FACTOR: usize = 0x1c;
    pub const REFRACT: usize = 0x20;
    pub const FOG: usize = 0x28;
    pub const BUMP: usize = 0x2c;
    /// The clamped and sheetless textures and the add-self bit (as a float).
    pub const TEXTURE_FLAGS: usize = 0x38;
    /// `TEXTURE_FLAGS`: textures `l` clamped from bit `l`, sheetless from bit `12 + l`, and this.
    pub const ADD_SELF_BIT: u32 = 0x800;
    /// The tint times the overbright factor.
    pub const TINT: usize = 0x40;
    /// One over the source alpha's range.
    pub const ALPHA_SCALE: usize = 0x4c;
    pub const SHADOW_DENSITY: usize = 0x7c;
    /// Less the source alpha mapped to 0.
    pub const ALPHA_OFFSET: usize = 0x80;
    /// Texture `l`'s blend strength, zoom (mod 10) and distortion.
    pub const fn layer(l: usize) -> usize {
        0x84 + 16 * l
    }
    pub const DESATURATION: usize = 0x90;
    pub const DIFFUSE_CLAMP: usize = 0xa0;
    /// The textures' channels and blends, a byte each.
    pub const CHANNELS: usize = 0x130;
    /// The fifth texture's channels and blend, then the textures' types from bit 16.
    pub const TYPES: usize = 0x134;
    pub const FLAGS: usize = 0x138;
}

/// `PerViewConstantBuffer_t`'s fields the shaders read (byte offsets).
mod view {
    /// The world to clip space, by columns.
    pub const WORLD_TO_CLIP: usize = 0;
    /// A plane whatever is behind is clipped by.
    pub const CLIP_PLANE: usize = 272;
    /// The stored depth's scale and bias into 0..1.
    pub const DEPTH_SCALE: usize = 312;
    /// The viewport's size (pixels; its origin, 320, is 0).
    pub const VIEWPORT_SIZE: usize = 328;
    /// One over the viewport's size.
    pub const INV_VIEWPORT: usize = 336;
    /// One over the target's size (`mboitfinal`'s screen to texture).
    pub const INV_TARGET: usize = 352;
    /// `g_flViewportMaxZ` (its min, 368, is 0), `g_flNearPlane`, `g_flFarPlane`.
    pub const MAX_Z: usize = 372;
    pub const NEAR: usize = 376;
    pub const FAR: usize = 380;
    pub const CAMERA: usize = 416;
    pub const UP: usize = 432;
    pub const FORWARD: usize = 448;
    /// The linear depth from the stored depth `d`: `x / (y·d + z)`.
    pub const LINEAR_DEPTH: usize = 464;
}

/// Texels for the GPU as CS2 keeps them: straight, the shader's variable telling their colour
/// space. A texture's are read where they are put on the GPU ([`Texels::data`]) and not kept:
/// what draws them holds them there.
pub struct Texels {
    pub width: u32,
    pub height: u32,
    pub format: TexFormat,
    source: Source,
}

/// Where texels are: made here (a gradient, a sheet's table), or a texture in a package.
enum Source {
    Made(Vec<u8>),
    Texture { vpk: Arc<Vpk>, path: String },
}

impl Texels {
    /// Texels made here: level 0, then each level below it.
    pub fn made(width: u32, height: u32, format: TexFormat, data: Vec<u8>) -> Texels {
        Texels { width, height, format, source: Source::Made(data) }
    }

    /// A texture as CS2 keeps it (block compressed, most of them), read now; `None` for texels
    /// made here, and for one kept as a picture (a PNG) or in layers: [`Texels::data`] gives
    /// those.
    pub fn stored(&self) -> Option<Mips> {
        let Source::Texture { vpk, path } = &self.source else { return None };
        read_resource(vpk, path).and_then(|r| texture::load(&r, TEXTURE_SIZE)).ok().filter(|m| m.faces == 1 && m.depth == 1)
    }

    /// Level 0, then each level below it (a texture's read and decoded now).
    pub fn data(&self) -> Result<Cow<'_, [u8]>, String> {
        match &self.source {
            Source::Made(data) => Ok(Cow::Borrowed(data)),
            Source::Texture { vpk, path } => {
                let res = read_resource(vpk, path).map_err(|e| format!("{path}: {e}"))?;
                mips(&res).map(Cow::Owned).map_err(|e| format!("{path}: {e}"))
            }
        }
    }
}

impl std::fmt::Debug for Texels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let from = match &self.source {
            Source::Made(_) => "made",
            Source::Texture { path, .. } => path,
        };
        write!(f, "Texels({} × {}, {:?}, {from})", self.width, self.height, self.format)
    }
}

/// The shader's features a renderer draws by; the rest are off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Features {
    /// Its textures past the first.
    layers: u8,
    /// Its instances are a trail's (`spritecardparticlestrailwithnormal`), else sprites'.
    pub trail: bool,
    mod2x: bool,
    lighten: bool,
}

impl Features {
    /// What the shader's feature `name` is set to.
    pub fn value(self, name: &str) -> i64 {
        match name {
            "F_TEXTURE_LAYERS" => i64::from(self.layers),
            "F_DRAW_AS_TRAIL" => i64::from(self.trail),
            "F_MOD2X" => i64::from(self.mod2x),
            "F_LIGHTEN_MODE" => i64::from(self.lighten),
            _ => 0,
        }
    }
}

/// What a sprite renderer draws this frame: the shader's features, its constant blocks (CS2's
/// layout) but the view's ([`view_constants`], one for all seen through it), its textures by the
/// shader's names, its instances.
#[derive(Debug)]
pub struct Batch {
    pub features: Features,
    pub vertex: Vec<u8>,
    pub pixel: Vec<u8>,
    pub textures: Arc<[(&'static str, Arc<Texels>)]>,
    pub instances: Vec<u8>,
    pub count: u32,
    /// Drawn at the mixed resolution, where there is one (a mixed resolution renderer's system
    /// nearer than `r_particle_mixed_resolution_viewstart`).
    pub mixed: bool,
    /// Drawn into the effects' bloom alone (`m_bOnlyRenderInEffectsBloomPass`): hundreds of
    /// times as bright as what shows, it is not the frame's.
    pub bloom: bool,
}

/// `r_particle_mixed_resolution_viewstart`: how near along the view a mixed resolution
/// renderer's system draws at the mixed resolution.
const MIXED_VIEWSTART: f32 = 500.0;

/// A constant block as CS2 lays it.
struct Block(Vec<u8>);

impl Block {
    fn new(size: usize) -> Block {
        Block(vec![0; size])
    }

    fn f(&mut self, at: usize, v: f32) {
        self.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn u(&mut self, at: usize, v: u32) {
        self.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn v3(&mut self, at: usize, v: [f32; 3]) {
        for (k, c) in v.into_iter().enumerate() {
            self.f(at + 4 * k, c);
        }
    }
}

/// Writes `values` at byte `at` of an instance `record`.
fn put(record: &mut [u8], at: usize, values: &[f32]) {
    for (k, v) in values.iter().enumerate() {
        record[at + 4 * k..at + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
    }
}

/// `key`'s enumerator of `o` (`prefix` + one of `names`) by its place, `default` without it.
fn pick(o: &Value, key: &str, prefix: &str, names: &[&str], default: usize) -> Result<usize, String> {
    match o.str(key) {
        None => Ok(default),
        Some(s) => s.strip_prefix(prefix).and_then(|s| names.iter().position(|n| *n == s)).ok_or_else(|| format!("{key}: {s}")),
    }
}

fn constant(o: &Value, key: &str, default: f32) -> Result<f32, String> {
    Float::parse(o, key, default).map(|f| f.constant())
}

/// A literal input's value, else `other` (what `0x2c9610` takes a non-literal for).
fn literal(o: &Value, key: &str, default: f32, other: f32) -> Result<f32, String> {
    Ok(match o.get(key) {
        Some(x) if x.as_f64().is_none() && x.str("m_nType").is_some_and(|t| t != "PF_TYPE_LITERAL") => other,
        _ => constant(o, key, default)?,
    })
}

/// One of a renderer's textures (`TextureGroup_t`) as the shaders read it, its controls
/// evaluated each draw (`CParticleCollectionRendererFloatInput`s).
struct Layer {
    texels: Arc<Texels>,
    sheet: Vec<Sequence>,
    kind: u32,
    channels: u32,
    blend: u32,
    controls: LayerControls,
    randomize: bool,
    clamp: bool,
    /// Its per-particle selectors: blend, scale, offset U, offset V, rotation, zoom, distortion.
    pp: [u32; 7],
}

/// A texture's controls: its blend's strength (`m_flTextureBlend`), scale and offset (U, V),
/// rotation (degrees), zoom and distortion.
#[derive(Debug, Clone)]
struct LayerControls {
    has_sheet: bool,
    strength: Float,
    scale: [Float; 2],
    offset: [Float; 2],
    rotation: Float,
    zoom: Float,
    distortion: Float,
}

impl Layer {
    /// `input`, its texture's mips or its gradient (`m_bReplaceTextureWithGradient`); none
    /// without either, or for a texture that is not a layer (`m_nTextureType` from `NORMALMAP`).
    fn load(vpk: &Arc<Vpk>, input: &Value) -> Result<Option<Layer>, String> {
        let Ok(kind) = pick(input, "m_nTextureType", "SPRITECARD_TEXTURE_", &TEXTURE_TYPES, 0) else {
            log::debug!("Panorama particles: texture type {:?} left out", input.str("m_nTextureType"));
            return Ok(None);
        };
        let controls = input.get("m_TextureControls").unwrap_or(&Value::Null);
        let pp = |key: &str| pick(controls, key, "SPRITECARD_TEXTURE_PP_SCALE_", &PER_PARTICLE, 0).map(|k| k as u32);
        let (texels, sheet) = if flag(input, "m_bReplaceTextureWithGradient", false) {
            let data = gradient(input.get("m_Gradient")).iter().flat_map(|c| c.map(|v| (v * 255.0).round() as u8)).collect();
            (Arc::new(Texels::made(GRADIENT_WIDTH as u32, 1, TexFormat::Straight { levels: 1 }, data)), Vec::new())
        } else {
            let Some(path) = input.str("m_hTexture") else { return Ok(None) };
            shared(vpk, path)?
        };
        let has_sheet = !sheet.is_empty();
        Ok(Some(Layer {
            texels,
            sheet,
            kind: kind as u32,
            channels: pick(input, "m_nTextureChannels", "SPRITECARD_TEXTURE_CHANNEL_MIX_", &CHANNEL_MIXES, 1)? as u32,
            blend: pick(input, "m_nTextureBlendMode", "SPRITECARD_TEXTURE_BLEND_", &TEXTURE_BLENDS, 0)? as u32,
            controls: LayerControls {
                has_sheet,
                strength: Float::parse(input, "m_flTextureBlend", 1.0)?,
                scale: [Float::parse(controls, "m_flFinalTextureScaleU", 1.0)?, Float::parse(controls, "m_flFinalTextureScaleV", 1.0)?],
                offset: [Float::parse(controls, "m_flFinalTextureOffsetU", 0.0)?, Float::parse(controls, "m_flFinalTextureOffsetV", 0.0)?],
                rotation: Float::parse(controls, "m_flFinalTextureUVRotation", 0.0)?,
                zoom: Float::parse(controls, "m_flZoomScale", 1.0)?,
                distortion: Float::parse(controls, "m_flDistortion", 0.0)?,
            },
            randomize: flag(controls, "m_bRandomizeOffsets", false),
            clamp: flag(controls, "m_bClampUVs", false),
            pp: [
                pp("m_nPerParticleBlend")?,
                pp("m_nPerParticleScale")?,
                pp("m_nPerParticleOffsetU")?,
                pp("m_nPerParticleOffsetV")?,
                pp("m_nPerParticleRotation")?,
                pp("m_nPerParticleZoom")?,
                pp("m_nPerParticleDistortion")?,
            ],
        }))
    }
}

/// The textures a renderer still holds, by path, with their sheets.
type Shared = HashMap<String, (Weak<Texels>, Vec<Sequence>)>;

/// The texture at `path` and its sheet's sequences, one for all the renderers that hold it (a
/// gun's smoke sheet is every gun's: one each, the muzzle flashes alone were four gigabytes
/// of the same few textures, each on the GPU as a texture of its own).
fn shared(vpk: &Arc<Vpk>, path: &str) -> Result<(Arc<Texels>, Vec<Sequence>), String> {
    static HELD: LazyLock<Mutex<Shared>> = LazyLock::new(Default::default);
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((texels, sheet)) = held.get(path)
        && let Some(texels) = texels.upgrade()
    {
        return Ok((texels, sheet.clone()));
    }
    held.retain(|_, (texels, _)| texels.strong_count() > 0);
    let res = read_resource(vpk, path).map_err(|e| format!("{path}: {e}"))?;
    let (width, height, levels) = texture::extent(&res, TEXTURE_SIZE).map_err(|e| format!("{path}: {e}"))?;
    let texels = Arc::new(Texels { width, height, format: TexFormat::Straight { levels }, source: Source::Texture { vpk: Arc::clone(vpk), path: path.to_owned() } });
    let sheet = texture::sheet(&res).map_err(|e| format!("{path}: {e}"))?;
    held.insert(path.to_owned(), (Arc::downgrade(&texels), sheet.clone()));
    Ok((texels, sheet))
}

/// A sheet's table of `rows` rows, one for all the renderers that make the same (the same
/// textures' sequences: every gun's smoke renderer makes its sheet's).
fn sheet_table(rows: u32, data: Vec<u8>) -> Arc<Texels> {
    static HELD: LazyLock<Mutex<HashMap<u64, Vec<Weak<Texels>>>>> = LazyLock::new(Default::default);
    let hash = {
        let mut hasher = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(&data, &mut hasher);
        std::hash::Hasher::finish(&hasher)
    };
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.retain(|_, tables| {
        tables.retain(|t| t.strong_count() > 0);
        !tables.is_empty()
    });
    let tables = held.entry(hash).or_default();
    let same = |t: &Arc<Texels>| t.height == rows && matches!(&t.source, Source::Made(made) if *made == data);
    if let Some(table) = tables.iter().filter_map(Weak::upgrade).find(same) {
        return table;
    }
    let table = Arc::new(Texels::made(SHEET_COLS as u32, rows, TexFormat::Sheet, data));
    tables.push(Arc::downgrade(&table));
    table
}

/// A texture's mips no larger than [`TEXTURE_SIZE`], as RGBA8 (a PNG's one level), level 0
/// first ([`texture::extent`] tells their size).
fn mips(res: &cs2_assets::Resource) -> cs2_assets::Result<Vec<u8>> {
    let Ok(m) = texture::load(res, TEXTURE_SIZE) else {
        return Ok(texture::decode(res, TEXTURE_SIZE)?.rgba);
    };
    let mut data = Vec::new();
    for (i, level) in m.levels.iter().enumerate() {
        let (w, h) = ((m.width >> i).max(1) as usize, (m.height >> i).max(1) as usize);
        data.extend(texture::to_rgba8(m.format, level, w, h)?);
    }
    Ok(data)
}

/// A renderer's `CParticleCollectionRendererFloatInput`s the controls take, evaluated each
/// draw against the system (`0x2bdf60`): its control points, its time.
#[derive(Debug, Clone)]
struct Inputs {
    /// Min size, start and end fade sizes, max size.
    sizes: [Float; 4],
    depth_bias: Float,
    center: [Float; 2],
    sub_pixel: Float,
    directionality: Float,
    self_illum: Float,
    diffuse: Float,
    diffuse_clamp: Float,
    add_self: Float,
    alpha_map: [Float; 2],
    overbright: Float,
    refract: Float,
    desaturation: Float,
    fog: Float,
    radius: Float,
    alpha: Float,
    color: Vector,
}

/// A sprite renderer as the shaders take it: its textures and features, its controls (what
/// is fixed for it filled in), the inputs and texture controls the rest takes each draw, and
/// what its instances take.
#[derive(Debug, Clone)]
pub struct Card {
    textures: Arc<[(&'static str, Arc<Texels>)]>,
    features: Features,
    vertex: Vec<u8>,
    pixel: Vec<u8>,
    inputs: Inputs,
    layers: Vec<LayerControls>,
    /// Its fog switched off (`PARTICLE_FOG_DISABLED`).
    no_fog: bool,
    bloom_only: bool,
    /// The clamped textures and those without a sheet (`ps::TEXTURE_FLAGS`; `0x2d18`).
    texture_flags: u32,
    /// The animation's time is the life's share gone (`ANIMATION_TYPE_FIT_LIFETIME`), else
    /// seconds [INFERENCE: the builders by animation type].
    fit_lifetime: bool,
    /// `ANIMATION_TYPE_MANUAL_FRAMES`: a particle's time in its sequence is its manual frame
    /// attribute (`0x18002BD60` writes attribute 38 where the others write the age).
    manual_frames: bool,
    /// Drawn farthest first (`m_nSortMethod` `PARTICLE_SORTING_NEAREST`, the default).
    nearest: bool,
    /// Drawn at the mixed resolution when near (`m_bUseMixedResolutionRendering`).
    mixed: bool,
    /// Its sprites turn by their yaw and pitch: those aligned with their particle's normal or
    /// turned about all three axes [INFERENCE: the builder (`0x180024030`) leaves the yaw out
    /// by a flag of the renderer's not traced].
    turns: bool,
    shape: Shape,
}

/// What a renderer draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Sprites,
    /// `C_OP_RenderTrails`.
    Trails,
    /// `C_OP_RenderRopes`.
    Ropes,
}

/// A renderer's own, by what it draws.
#[derive(Debug, Clone)]
enum Shape {
    Sprites,
    Trails(Box<Trail>),
    Ropes(Box<Rope>),
}

impl Card {
    /// Renderer `o`'s, drawing `kind`.
    /// The textures it draws with.
    pub(crate) fn textures(&self) -> impl Iterator<Item = &Arc<Texels>> {
        self.textures.iter().map(|(_, t)| t)
    }

    pub fn parse(vpk: &Arc<Vpk>, o: &Value, kind: Kind) -> Result<Card, String> {
        // Trails and ropes run on `spritecard`'s trail combo (`0x2d74d0`, `0x2db280`).
        let trail = kind != Kind::Sprites;
        let mut layers = Vec::new();
        for input in o.array("m_vecTexturesInput").iter().filter(|i| flag(i, "m_bEnabled", true)) {
            if layers.len() < LAYER_NAMES.len()
                && let Some(l) = Layer::load(vpk, input)?
            {
                layers.push(l);
            }
        }
        let blend_mode = pick(o, "m_nOutputBlendMode", "PARTICLE_OUTPUT_BLEND_MODE_", &OUTPUT_BLENDS, 0)?;
        let orientation = pick(o, "m_nOrientationType", "PARTICLE_ORIENTATION_", &ORIENTATIONS, 0)? as u32;
        let animation = pick(o, "m_nAnimationType", "ANIMATION_TYPE_", &ANIMATION_TYPES, 0)?;
        let fog = pick(o, "m_nFogType", "PARTICLE_FOG_", &FOG_TYPES, 0)?;
        let sheets = layers.iter().any(|l| !l.sheet.is_empty());

        // The flags word (`0x2c9610`, `0x2cb3e0`): a feature an input decides by its literal
        // (another kind of input as `0x2c9610` takes it), the fog by the game's default
        // (`ParticlesFoggedByDefault` 1) unless the renderer says.
        let mut flags = orientation << bit::ORIENTATION;
        let on = |b: bool, bit: u32| if b { bit } else { 0 };
        flags |= on(blend_mode == MOD2X, bit::MOD2X);
        flags |= on(literal(o, "m_flAddSelfAmount", 0.0, 1.0)? > 0.0, bit::ADD_SELF);
        flags |= on(flag(o, "m_bSaturateColorPreAlphaBlend", true), bit::SATURATE);
        flags |= on(flag(o, "m_bTintByFOW", false), bit::TINT_BY_FOW);
        flags |= on(fog != 2, bit::FOG);
        flags |= on(flag(o, "m_bTintByGlobalLight", false), bit::GLOBAL_LIGHT);
        flags |= on(literal(o, "m_flSelfIllumAmount", 0.0, 1.1)? > 1.0, bit::SELF_ILLUM_OVER_1);
        flags |= on(flag(o, "m_bBlendFramesSeq0", true), bit::BLEND_FRAMES);
        flags |= on(flag(o, "m_bAnimateInFPS", false), bit::ANIMATE_IN_FPS);
        flags |= on(orientation != 3, bit::NO_NORMAL);
        flags |= on(sheets, bit::SEQUENCES);
        flags |= on(flag(o, "m_bMaxLuminanceBlendingSequence0", false), bit::MAX_LUMINANCE);
        flags |= on(o.int("m_nPerParticleAlphaReference").is_some_and(|v| v != 0), bit::ALPHA_REFERENCE);
        // A trail's or rope's V clamped (`m_bClampV`, `0x2d74d0`).
        flags |= on(trail && flag(o, "m_bClampV", false), bit::ADDRESS_V_CLAMP);

        // The selectors packed by texture (`0x2c1310`).
        let (mut channels, mut texture_flags, mut selectors, mut types) = ([0u32; 2], 0u32, [0u32; 3], 0u32);
        let (mut selectors_u, mut selectors_v, mut selectors_blend) = (0u32, 0u32, 0u32);
        for (l, t) in layers.iter().enumerate() {
            let [pp_blend, pp_scale, pp_u, pp_v, pp_rotation, pp_zoom, pp_distortion] = t.pp;
            channels[l / 4] |= ((t.blend << 4) | t.channels) << (8 * (l % 4));
            types |= t.kind << (3 * l);
            texture_flags |= u32::from(t.clamp) << l;
            texture_flags |= u32::from(t.kind < 3 && t.sheet.is_empty()) << (l + 12);
            let mut packed = (pp_rotation << 4) | pp_scale;
            if t.kind == 1 || t.kind == 4 {
                packed |= pp_zoom << 8;
            }
            if t.kind == 3 || t.kind == 4 {
                packed |= pp_distortion << 12;
            }
            selectors[l / 2] |= packed << (16 * (l % 2));
            selectors_u |= (u32::from(t.randomize) << (5 * l + 4)) | ((pp_u & 15) << (5 * l));
            selectors_v |= (pp_v & 15) << (4 * l);
            selectors_blend |= (pp_blend & 15) << (4 * l);
        }

        // The sheet texture: three rows a sequence, the first texture's sequences first.
        let mut sheet_rows: Vec<[u16; 4]> = Vec::new();
        let mut placed = [(0.0f32, 0.0f32); 5];
        let total: usize = layers.iter().map(|l| l.sheet.len()).sum();
        let rows = (3 * total).max(1);
        for (l, t) in layers.iter().enumerate() {
            if t.sheet.is_empty() {
                continue;
            }
            let first = sheet_rows.len() / SHEET_COLS;
            placed[l] = ((first as f32 + 0.5) / rows as f32, t.sheet.len() as f32);
            for s in &t.sheet {
                sheet_rows.extend(sequence_rows(s));
            }
        }

        // What is fixed of `SpritecardVertexControls_t` (`0x2bf830`'s defaults, `0x2c9fb0`,
        // `0x2c5910`); the rest each draw.
        let mut v = Block::new(VERTEX_CONTROLS);
        v.f(vs::ANIMATION_RATE, if animation == 2 { 1.0 } else { super::num(o, "m_flAnimationRate", 0.1) });
        v.f(vs::FADE_DOTS, super::num(o, "m_flStartFadeDot", 1.0));
        v.f(vs::FADE_DOTS + 4, super::num(o, "m_flEndFadeDot", 2.0));
        // The size clamp: a trail's or rope's by `m_bEnableFadingAndClamping` (`0x2d3630`,
        // `0x2d8d00`); a sprite's where the scene object says so: off in a panel [INFERENCE:
        // Panorama's does, the shader then holding the scene to 16:9], on in the game's world
        // ([`Card::batch`]: a first-person muzzle's smoke fades as it fills the view).
        v.f(vs::SIZE_CLAMP, if trail && flag(o, "m_bEnableFadingAndClamping", false) { 1.0 } else { 0.0 });
        v.f(vs::ZOOM_0, 1.0);
        v.f(vs::ZOOM_1, 1.0);
        v.f(vs::SELECTORS_U, selectors_u as f32);
        v.f(vs::SELECTORS_V, selectors_v as f32);
        let gamma = if flag(o, "m_bGammaCorrectVertexColors", true) { 0x10 } else { 0 };
        let alpha_window = o.int("m_nPerParticleAlphaRefWindow").unwrap_or(0) as u32;
        let alpha_reference = o.int("m_nPerParticleAlphaReference").unwrap_or(0) as u32;
        v.f(vs::SELECTORS_BLEND, ((((selectors_blend << 8) | gamma | alpha_window) << 4) | alpha_reference) as f32);
        for (l, (base, count)) in placed.into_iter().enumerate() {
            // No texture: no offset, a scale of 1.
            v.f(vs::uv(l) + 8, 1.0);
            v.f(vs::uv(l) + 12, 1.0);
            v.f(vs::sheet(l), base);
            v.f(vs::sheet(l) + 4, count);
        }
        v.f(vs::SHEET_SIZE, SHEET_COLS as f32);
        v.f(vs::SHEET_SIZE + 4, 1.0 / rows as f32);
        for (k, d) in selectors.into_iter().enumerate() {
            v.u(vs::SELECTORS + 4 * k, d);
        }
        v.u(vs::FLAGS, flags);

        // What is fixed of `SpriteCardPixelControls_t` (`0x2c3250`, `0x2c9e20`).
        let mut p = Block::new(PIXEL_CONTROLS);
        p.f(ps::FEATHER, 1.0);
        p.f(ps::FEATHER + 4, 1.0);
        p.f(ps::BLEND_FACTOR, OUTPUT_BLEND_FACTORS[blend_mode]);
        p.f(ps::BUMP, super::num(o, "m_flBumpStrength", 1.0));
        p.f(ps::SHADOW_DENSITY, super::num(o, "m_flShadowDensity", 1.0));
        p.u(ps::CHANNELS, channels[0]);
        p.u(ps::TYPES, channels[1] | (types << 16));
        p.u(ps::FLAGS, flags);

        // The textures beyond the first (none bound: the shader's default texture, white).
        let features = Features { layers: layers.len().saturating_sub(1) as u8, trail, mod2x: blend_mode == MOD2X, lighten: blend_mode == LIGHTEN };
        let mut textures: Vec<(&'static str, Arc<Texels>)> = layers.iter().zip(LAYER_NAMES).map(|(l, name)| (name, Arc::clone(&l.texels))).collect();
        if !sheet_rows.is_empty() {
            let data = sheet_rows.iter().flat_map(|t| t.iter().flat_map(|c| c.to_le_bytes())).collect();
            textures.push((SHEET_NAME, sheet_table(rows as u32, data)));
        }
        let float = |key: &str, default: f32| Float::parse(o, key, default);
        Ok(Card {
            textures: textures.into(),
            features,
            vertex: v.0,
            pixel: p.0,
            inputs: Inputs {
                sizes: [float("m_flMinSize", 0.0)?, float("m_flStartFadeSize", 100_000_000.0)?, float("m_flEndFadeSize", 200_000_000.0)?, float("m_flMaxSize", 5000.0)?],
                depth_bias: float("m_flDepthBias", 0.0)?,
                center: [float("m_flCenterXOffset", 0.0)?, float("m_flCenterYOffset", 0.0)?],
                sub_pixel: float("m_flSubPixelAAScale", 1.0)?,
                directionality: float("m_flLightingDirectionality", 0.0)?,
                self_illum: float("m_flSelfIllumAmount", 0.0)?,
                diffuse: float("m_flDiffuseAmount", 1.0)?,
                diffuse_clamp: float("m_flDiffuseClamp", -1.0)?,
                add_self: float("m_flAddSelfAmount", 0.0)?,
                alpha_map: [float("m_flSourceAlphaValueToMapToZero", 0.0)?, float("m_flSourceAlphaValueToMapToOne", 1.0)?],
                overbright: float("m_flOverbrightFactor", 1.0)?,
                refract: float("m_flRefractAmount", 1.0)?,
                desaturation: float("m_flDesaturation", 0.0)?,
                fog: float("m_flFogAmount", 1.0)?,
                radius: float("m_flRadiusScale", 1.0)?,
                alpha: float("m_flAlphaScale", 1.0)?,
                color: Vector::parse(o, "m_vecColorScale", [1.0; 3])?,
            },
            layers: layers.into_iter().map(|l| l.controls).collect(),
            no_fog: fog == 2,
            bloom_only: flag(o, "m_bOnlyRenderInEffectsBloomPass", false),
            texture_flags,
            fit_lifetime: animation == 1,
            manual_frames: animation == 2,
            nearest: o.str("m_nSortMethod").is_none_or(|s| s == "PARTICLE_SORTING_NEAREST"),
            mixed: flag(o, "m_bUseMixedResolutionRendering", false),
            turns: matches!(orientation, 3 | 5),
            shape: match kind {
                Kind::Sprites => Shape::Sprites,
                Kind::Trails => Shape::Trails(Box::new(Trail::parse(o)?)),
                Kind::Ropes => Shape::Ropes(Box::new(Rope::parse(o)?)),
            },
        })
    }

    /// Its controls with the inputs as they are now (`cx`).
    fn controls(&self, cx: &Cx, rng: &mut Rng) -> (Vec<u8>, Vec<u8>) {
        let none = Particle::default();
        let at = |f: &Float, rng: &mut Rng| f.eval(cx, &none, rng);
        let i = &self.inputs;
        let mut v = Block(self.vertex.clone());
        for (k, size) in i.sizes.iter().enumerate() {
            v.f(vs::SIZES + 4 * k, at(size, rng));
        }
        v.f(vs::DEPTH_BIAS, -at(&i.depth_bias, rng));
        v.f(vs::CENTER, at(&i.center[0], rng));
        v.f(vs::CENTER + 4, at(&i.center[1], rng));
        v.f(vs::SUB_PIXEL, at(&i.sub_pixel, rng) * if self.bloom_only { 2.0 } else { 1.0 });
        // A trail's or rope's directionality left as it was (`0x2d3630`, `0x2d8d00` set none).
        if matches!(self.shape, Shape::Sprites) {
            v.f(vs::DIRECTIONALITY, at(&i.directionality, rng));
        }
        let mut p = Block(self.pixel.clone());
        let add_self = at(&i.add_self, rng);
        let [zero, one] = [at(&i.alpha_map[0], rng), at(&i.alpha_map[1], rng)];
        let diffuse_clamp = at(&i.diffuse_clamp, rng);
        let (glow, diffuse) = (at(&i.self_illum, rng), at(&i.diffuse, rng));
        p.f(ps::SELF_ILLUM, glow);
        p.f(ps::DIFFUSE, diffuse);
        p.f(ps::ADD_SELF, if self.features.mod2x { 1.0 } else { add_self + 1.0 });
        p.f(ps::REFRACT, at(&i.refract, rng));
        p.f(ps::FOG, if self.no_fog { 0.0 } else { at(&i.fog, rng) });
        p.f(ps::TEXTURE_FLAGS, (self.texture_flags | if add_self > 0.0 { ps::ADD_SELF_BIT } else { 0 }) as f32);
        // (The program itself takes the light times the diffuse amount and the glow.)
        v.v3(vs::LIGHT, cx.light.unwrap_or([1.0; 3]).map(|c| c - 1.0));
        p.v3(ps::TINT, [at(&i.overbright, rng); 3]);
        p.f(ps::ALPHA_SCALE, 1.0 / (one - zero));
        p.f(ps::ALPHA_OFFSET, -zero);
        p.f(ps::DESATURATION, at(&i.desaturation, rng).clamp(0.0, 1.0));
        p.f(ps::DIFFUSE_CLAMP, if diffuse_clamp < 0.0 { f32::MAX } else { diffuse_clamp });
        for (l, t) in self.layers.iter().enumerate() {
            let zoom = at(&t.zoom, rng);
            v.f(vs::uv(l), at(&t.offset[0], rng));
            v.f(vs::uv(l) + 4, at(&t.offset[1], rng));
            v.f(vs::uv(l) + 8, at(&t.scale[0], rng));
            v.f(vs::uv(l) + 12, at(&t.scale[1], rng));
            // Turned in radians, but a sheet's texture in degrees as given (`0x2c69e3`).
            let rotation = at(&t.rotation, rng);
            v.f(vs::rotation(l), if t.has_sheet { rotation } else { rotation * 0.017_453_3 });
            match l {
                0 => v.f(vs::ZOOM_0, zoom),
                1 => v.f(vs::ZOOM_1, zoom),
                _ => {}
            }
            p.f(ps::layer(l), at(&t.strength, rng));
            p.f(ps::layer(l) + 4, (zoom / 10.0).fract() * 10.0);
            p.f(ps::layer(l) + 8, at(&t.distortion, rng));
        }
        match &self.shape {
            Shape::Sprites => {}
            // A trail's second texture's zoom cleared after (`0x2d47db`): no V of its own.
            Shape::Trails(_) => v.f(vs::V_SCALE, 0.0),
            // A rope's V: its offset and one over its texture's world size (`0x2d98d1`; the
            // shader's V then runs with the length along it).
            Shape::Ropes(r) => {
                v.f(vs::V_OFFSET, at(&r.v_offset, rng));
                v.f(vs::V_SCALE, 1.0 / at(&r.v_world, rng).max(1e-3));
            }
        }
        (v.0, p.0)
    }

    /// Its draw of `particles` seen by `camera`; `None` with nothing to draw, or, in the game's
    /// world, nothing of it in the view.
    pub fn batch(&self, particles: &[Particle], cx: &Cx, camera: &Camera, rng: &mut Rng) -> Option<Batch> {
        let i = &self.inputs;
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let rgba = |c: [f32; 3], a: f32| [byte(c[0]), byte(c[1]), byte(c[2]), byte(a)];
        let stride = if self.features.trail { trail_instance::STRIDE } else { sprite_instance::STRIDE };
        let mut instances = Vec::with_capacity(stride * particles.len());
        let record = |instances: &mut Vec<u8>| {
            let start = instances.len();
            instances.resize(start + stride, 0);
            start
        };
        let mut count = 0;
        // The box they are about, and the widest's radius.
        let (mut lo, mut hi, mut widest) = (Vec3::INFINITY, Vec3::NEG_INFINITY, 0.0f32);
        let mut hold = |at: [f32; 3], radius: f32| {
            (lo, hi) = (lo.min(at.into()), hi.max(at.into()));
            widest = widest.max(radius);
        };
        if let Shape::Ropes(r) = &self.shape {
            use trail_instance as t;
            // `0x32cbc0`: a segment from each particle to the next by emission, the ones before
            // and after them its spline's ends; V the length along the rope (scrolled over the
            // system's time, not brought into the texture's: a tracer's streak, its V clamped,
            // flies along the rope), its colours the two particles', U and V flipped (no bits),
            // the extra data and the time, the first's roll, yaw and pitch, the normals.
            let mut order: Vec<&Particle> = particles.iter().collect();
            order.sort_by_key(|p| p.number);
            let mut along = cx.time * r.v_scroll.eval(cx, &Particle::default(), rng);
            let n = order.len();
            for k in 0..n.saturating_sub(1) {
                let at = |j: isize| order[j.clamp(0, n as isize - 1) as usize];
                let k = k as isize;
                let (a, b) = (at(k), at(k + 1));
                let shade = |p: &Particle, rng: &mut Rng| {
                    let tint = i.color.eval(cx, p, rng);
                    rgba([0, 1, 2].map(|c| p.color[c] * tint[c]), p.f[ALPHA] * p.f[ALPHA2] * i.alpha.eval(cx, p, rng))
                };
                let step = length(sub(b.pos, a.pos));
                let start = record(&mut instances);
                let rec = &mut instances[start..];
                put(rec, t::TIME, &[0.0, a.f[EXTRA1], cx.time, a.f[EXTRA2]]);
                put(rec, t::SEQUENCE, &[0.0, 0.0, along]);
                rec[t::TAIL_COLOR..t::TAIL_COLOR + 4].copy_from_slice(&shade(a, rng));
                for (j, p) in [at(k - 1), a, b, at(k + 2)].into_iter().enumerate() {
                    let radius = p.f[RADIUS] * i.radius.eval(cx, p, rng);
                    put(rec, t::point(j), &[p.pos[0], p.pos[1], p.pos[2], radius]);
                    // (Its spline bows out of its points' box by less than their step.)
                    hold(p.pos, radius + step);
                }
                put(rec, t::END, &[along + step, a.f[ROLL].to_radians(), a.f[YAW].to_radians(), a.f[PITCH].to_radians()]);
                rec[t::HEAD_COLOR..t::HEAD_COLOR + 4].copy_from_slice(&shade(b, rng));
                put(rec, t::TAIL_NORMAL, &a.normal);
                put(rec, t::HEAD_NORMAL, &b.normal);
                along += step;
                count += 1;
            }
        } else {
            // Trails are always sorted (`0x2d70fc`); sprites unless by creation (`0x2cf9eb`).
            let order = draw_order(particles, camera, self.nearest || matches!(self.shape, Shape::Trails(_)));
            for p in &order {
                let tint = i.color.eval(cx, p, rng);
                let color = [0, 1, 2].map(|k| p.color[k] * tint[k]);
                let alpha = p.f[ALPHA] * p.f[ALPHA2] * i.alpha.eval(cx, p, rng);
                let time = if self.manual_frames {
                    p.f[MANUAL_FRAME]
                } else if self.fit_lifetime && p.f[LIFE] > 0.0 {
                    p.age / p.f[LIFE]
                } else {
                    p.age
                };
                // Its draw from CS2's table of random numbers by particle [INFERENCE: a draw of its own].
                let seed = hashed(p.number, 0xeb);
                let radius = p.f[RADIUS] * i.radius.eval(cx, p, rng);
                let sequence = p.f[SEQUENCE].max(0.0).floor();
                let start = record(&mut instances);
                let rec = &mut instances[start..];
                if let Shape::Trails(tr) = &self.shape {
                    use trail_instance as t;
                    // `0x32bea0`: the tail's colour and alpha scaled, the four points, nothing
                    // per particle beyond, the head's colour, the crop and flips, the normals.
                    let (tail, head) = (tr.tail_color.eval(cx, p, rng), tr.head_color.eval(cx, p, rng));
                    let (tail_alpha, head_alpha) = (tr.tail_alpha.eval(cx, p, rng), tr.head_alpha.eval(cx, p, rng));
                    put(rec, t::TIME, &[seed, p.f[EXTRA1], time, p.f[EXTRA2]]);
                    put(rec, t::SEQUENCE, &[sequence]);
                    rec[t::TAIL_COLOR..t::TAIL_COLOR + 4].copy_from_slice(&rgba([0, 1, 2].map(|k| color[k] * tail[k]), alpha * tail_alpha));
                    for (j, (point, width)) in tr.points(p, radius, cx, rng).into_iter().enumerate() {
                        put(rec, t::point(j), &[point[0], point[1], point[2], width]);
                        // (It is drawn between the two in the middle.)
                        if matches!(j, 1 | 2) {
                            hold(point, width);
                        }
                    }
                    rec[t::HEAD_COLOR..t::HEAD_COLOR + 4].copy_from_slice(&rgba([0, 1, 2].map(|k| color[k] * head[k]), alpha * head_alpha));
                    // No crop (`m_nHorizCropField`, `m_nVertCropField`: attribute 19, unused); U
                    // and V unflipped (`m_bFlipUVBasedOnPitchYaw` off) [INFERENCE: all bits].
                    rec[t::CROP..t::CROP + 4].copy_from_slice(&[0, 0, 255, 255]);
                    put(rec, t::TAIL_NORMAL, &p.normal);
                    put(rec, t::HEAD_NORMAL, &p.normal);
                } else {
                    use sprite_instance as s;
                    hold(p.pos, radius);
                    put(rec, s::TIME, &[seed, p.f[EXTRA1], time, p.f[EXTRA2]]);
                    put(rec, s::SEQUENCE, &[sequence]);
                    rec[s::COLOR..s::COLOR + 4].copy_from_slice(&rgba(color, alpha));
                    put(rec, s::POSITION, &p.pos);
                    let (yaw, pitch) = if self.turns { (p.f[YAW].to_radians(), p.f[PITCH].to_radians()) } else { (0.0, 0.0) };
                    put(rec, s::ROTATION, &[p.f[ROLL].to_radians(), yaw, pitch, radius]);
                    put(rec, s::NORMAL, &p.normal);
                }
                count += 1;
            }
        }
        let (mut vertex, pixel) = self.controls(cx, rng);
        if !self.features.trail && camera.clip.is_some() {
            let mut v = Block(vertex);
            v.f(vs::SIZE_CLAMP, 1.0);
            vertex = v.0;
        }
        if count == 0 {
            return None;
        }
        if let Some(clip) = &camera.clip {
            // A sprite reaches past its radius turned, and set off its middle; one too small is
            // drawn at the least size at its distance.
            let read = |at: usize| bytemuck::pod_read_unaligned::<f32>(&vertex[at..at + 4]);
            let eye = Vec3::from(camera.origin);
            let far = (lo - eye).abs().max((hi - eye).abs()).length();
            let set_off = read(vs::CENTER).abs() + read(vs::CENTER + 4).abs();
            let reach = Vec3::splat(2.0 * (1.0 + set_off) * widest.max(read(vs::SIZES) * far));
            if !cs2_render::in_view(Mat4::from_cols_array(clip), [lo - reach, hi + reach]) {
                return None;
            }
        }
        // particles.dll `sub_1802BE960`: a mixed resolution renderer in the world draws at the
        // mixed resolution while its system's bounds' centre lies nearer along the view than
        // `r_particle_mixed_resolution_viewstart` (behind the eye too).
        let near = || {
            let (lo, hi) = particles.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), p| (std::array::from_fn(|k| lo[k].min(p.pos[k])), std::array::from_fn(|k| hi[k].max(p.pos[k]))));
            let centre: [f32; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) * 0.5 - camera.origin[k]);
            dot(centre, camera.forward) <= MIXED_VIEWSTART
        };
        let mixed = self.mixed && camera.clip.is_some() && near();
        Some(Batch { features: self.features, vertex, pixel, textures: Arc::clone(&self.textures), count, instances, mixed, bloom: self.bloom_only })
    }
}

/// A rope's own (`C_OP_RenderRopes`): its texture's V a repeat every `v_world` units along it,
/// scrolling `v_scroll` a second, offset by `v_offset`.
#[derive(Debug, Clone)]
struct Rope {
    v_world: Float,
    v_scroll: Float,
    v_offset: Float,
}

impl Rope {
    fn parse(o: &Value) -> Result<Rope, String> {
        Ok(Rope {
            v_world: Float::parse(o, "m_flTextureVWorldSize", 10.0)?,
            v_scroll: Float::parse(o, "m_flTextureVScrollRate", 0.0)?,
            v_offset: Float::parse(o, "m_flTextureVOffset", 0.0)?,
        })
    }
}

/// A trail's own (`C_OP_RenderTrails`): its length (`m_flLengthScale` times the particle's
/// trail length and the distance it moved, per second unless `ignore_dt` or another point is
/// the source, grown in over `fade_in` seconds, then held within `range`), its radius held to
/// `constrain` times that, its width's taper at the head and tail, its shift ahead, and the
/// colour and alpha scales at either end.
#[derive(Debug, Clone)]
struct Trail {
    length: Float,
    fade_in: f32,
    range: [f32; 2],
    constrain: f32,
    /// Head, tail.
    taper: [Float; 2],
    shift: f32,
    head_color: Vector,
    tail_color: Vector,
    head_alpha: Float,
    tail_alpha: Float,
    /// The attribute holding the point it runs back to (`m_nPrevPntSource`), else its last
    /// step.
    prev: Option<i64>,
    ignore_dt: bool,
}

impl Trail {
    fn parse(o: &Value) -> Result<Trail, String> {
        let num = super::num;
        Ok(Trail {
            length: Float::parse(o, "m_flLengthScale", 1.0)?,
            fade_in: num(o, "m_flLengthFadeInTime", 0.0),
            range: [num(o, "m_flMinLength", 0.0), num(o, "m_flMaxLength", 2000.0)],
            constrain: num(o, "m_flConstrainRadiusToLengthRatio", 1.0),
            taper: [Float::parse(o, "m_flRadiusHeadTaper", 1.0)?, Float::parse(o, "m_flRadiusTaper", 1.0)?],
            shift: num(o, "m_flForwardShift", 0.0),
            head_color: Vector::parse(o, "m_vecHeadColorScale", [1.0; 3])?,
            tail_color: Vector::parse(o, "m_vecTailColorScale", [1.0; 3])?,
            head_alpha: Float::parse(o, "m_flHeadAlphaScale", 1.0)?,
            tail_alpha: Float::parse(o, "m_flTailAlphaScale", 1.0)?,
            prev: o.int("m_nPrevPntSource").filter(|&f| f >= 0 && f != 2),
            ignore_dt: flag(o, "m_bIgnoreDT", false),
        })
    }

    /// Particle `p`'s four points along its trail and their widths, as `0x34a320` lays them:
    /// its length along the way it moves (`d`), the head shifted ahead by `shift` of it, the
    /// tail one length behind, one more behind that and one ahead of the head (the shader's
    /// spline through them); the radius held to the length, tapered at the tail and head, the
    /// widths beyond them carried on.
    fn points(&self, p: &Particle, radius: f32, cx: &Cx, rng: &mut Rng) -> [([f32; 3], f32); 4] {
        let (back, base) = match self.prev.and_then(|f| p.get_vec(f)) {
            Some(q) => (sub(q, p.pos), length(sub(q, p.pos))),
            None => (scale(p.vel, -1.0), length(p.vel) * if self.ignore_dt { cx.dt } else { 1.0 }),
        };
        let grown = (p.age / self.fade_in.max(1e-9)).min(1.0);
        let len = (base * self.length.eval(cx, p, rng) * p.f[TRAIL] * grown).min(self.range[1]).max(self.range[0]);
        let d = scale(normalized(back), -len);
        let at = |k: f32| add(p.pos, scale(d, self.shift + k));
        let radius = radius.min(len * self.constrain);
        let (head, tail) = (radius * self.taper[0].eval(cx, p, rng), radius * self.taper[1].eval(cx, p, rng));
        [(at(-2.0), 2.0 * tail - head), (at(-1.0), tail), (at(0.0), head), (at(1.0), 2.0 * head - tail)]
    }
}

/// A sequence's three rows of the sheet texture as the vertex shader reads them, a sample in
/// each two texels, `SHEET_COLS / 2` samples over the sequence's time: the first row its
/// frames' blend (on to the next frame) there and at the next sample, the sequence's time
/// (sixteenths of a second) and whether it clamps; the second its frame's box and where its
/// cropped image lies in it; the third the next frame's box (rendersystem's
/// `CSheetDataTextureCache`, `0xf3290`, from the sheet's samples as Source's sheets make them).
fn sequence_rows(s: &Sequence) -> Vec<[u16; 4]> {
    let unorm = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let samples = SHEET_COLS / 2;
    let total: f32 = s.frames.iter().map(|f| f.time).sum();
    let n = s.frames.len();
    // The frame showing a share `t` through the sequence, and how far through it.
    let at = |t: f32| -> (usize, f32) {
        if n == 0 || total <= 0.0 {
            return (0, 0.0);
        }
        let mut time = t * total;
        for (k, f) in s.frames.iter().enumerate() {
            if time < f.time || k + 1 == n {
                return (k, if f.time > 0.0 { (time / f.time).min(1.0) } else { 0.0 });
            }
            time -= f.time;
        }
        (n - 1, 1.0)
    };
    let next = |k: usize| if k + 1 < n { k + 1 } else if s.clamp { k } else { 0 };
    let boxes = |k: usize| -> ([f32; 4], [f32; 4]) {
        let Some(f) = s.frames.get(k) else { return ([0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 1.0, 1.0]) };
        let (u, c) = (f.uncropped, f.cropped);
        let (w, h) = (u[2] - u[0], u[3] - u[1]);
        let within = if w.abs() > 1e-9 && h.abs() > 1e-9 { [(c[0] - u[0]) / w, (c[1] - u[1]) / h, (c[2] - u[0]) / w, (c[3] - u[1]) / h] } else { [0.0, 0.0, 1.0, 1.0] };
        (c, within)
    };
    let duration = ((total * 16.0).round().min(65535.0)) as u16;
    let mut rows = vec![[0u16; 4]; 3 * SHEET_COLS];
    for i in 0..samples {
        let (k, blend) = at(i as f32 / samples as f32);
        let next_blend = if i + 1 < samples { unorm(at((i + 1) as f32 / samples as f32).1) } else { u16::MAX };
        let first = [unorm(blend), duration, if s.clamp { u16::MAX } else { 0 }, next_blend];
        let (frame, within) = boxes(k);
        let (following, following_within) = boxes(next(k));
        for (row, texels) in [(0, [first, first]), (1, [frame.map(unorm), within.map(unorm)]), (2, [following.map(unorm), following_within.map(unorm)])] {
            rows[row * SHEET_COLS + 2 * i] = texels[0];
            rows[row * SHEET_COLS + 2 * i + 1] = texels[1];
        }
    }
    rows
}

/// `PerViewConstantBuffer_t` for the panel's camera over a `w` × `h` panel: the world to clip
/// space (its Y down, as the shader's Vulkan output flips it; the game's own projection for a
/// camera in its world), the clip plane keeping all, the view's inverse size, no world offset,
/// the camera's place and its up and forward axes. In the game's world, besides, what the
/// world's programs read of the view (scenesystem's names where its debug dump gives them):
/// the depth's scale and bias into 0..1 (1, 0), the viewport's origin and size, the target's
/// inverse size, `g_flViewportMinZ`/`MaxZ` (0, 1), `g_flNearPlane`/`g_flFarPlane`, and the
/// linear depth from the stored depth `d` as `x / (y·d + z)`.
pub(crate) fn view_constants(camera: &Camera, w: f32, h: f32) -> Arc<[u8]> {
    let mut b = Block::new(VIEW);
    let o = camera.origin;
    if let Some(m) = camera.clip {
        for (k, v) in m.iter().enumerate() {
            b.f(view::WORLD_TO_CLIP + 4 * k, *v);
        }
        // The planes along the middle ray (clip w is the depth along it): z = a·d + b.
        let row = |r: usize| [m[r], m[4 + r], m[8 + r], m[12 + r]];
        let z = row(2);
        let a = dot([z[0], z[1], z[2]], camera.forward);
        let bias = dot([z[0], z[1], z[2]], o) + z[3];
        let (near, far) = (-bias / a, bias / (1.0 - a));
        b.f(view::DEPTH_SCALE, 1.0);
        b.f(view::VIEWPORT_SIZE, w);
        b.f(view::VIEWPORT_SIZE + 4, h);
        b.f(view::INV_TARGET, 1.0 / w.max(1e-3));
        b.f(view::INV_TARGET + 4, 1.0 / h.max(1e-3));
        b.f(view::MAX_Z, 1.0);
        b.f(view::NEAR, near);
        b.f(view::FAR, far);
        b.v3(view::LINEAR_DEPTH, [near * far, -(far - near), far]);
    } else {
        let row = |axis: [f32; 3], k: f32| [axis[0] * k, axis[1] * k, axis[2] * k, -dot(axis, o) * k];
        let aspect = if h > 0.0 { w / h } else { 1.0 };
        let (a, z) = (FAR / (FAR - NEAR), -NEAR * FAR / (FAR - NEAR));
        let forward = row(camera.forward, 1.0);
        let rows = [row(camera.right, camera.focal), row(camera.up, -camera.focal * aspect), [forward[0] * a, forward[1] * a, forward[2] * a, forward[3] * a + z], forward];
        for c in 0..4 {
            for (r, m) in rows.iter().enumerate() {
                b.f(view::WORLD_TO_CLIP + 16 * c + 4 * r, m[c]);
            }
        }
    }
    b.f(view::CLIP_PLANE + 12, 1.0);
    b.f(view::INV_VIEWPORT, 1.0 / w.max(1e-3));
    b.f(view::INV_VIEWPORT + 4, 1.0 / h.max(1e-3));
    b.v3(view::CAMERA, o);
    b.v3(view::UP, camera.up);
    b.v3(view::FORWARD, camera.forward);
    b.0.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_sees_the_fov_across_the_panel_and_up_as_up() {
        // The main menu's top bar: 32 × 35 units across at 470 units with a 100° fov, on a
        // 670 × 64 panel. The shader outputs the clip position's Y negated.
        let camera = Camera::new([0.0, 470.0, 0.0], [0.0; 3], 100.0);
        let v = view_constants(&camera, 670.0, 64.0);
        let at = |k: usize| f32::from_le_bytes([v[k], v[k + 1], v[k + 2], v[k + 3]]);
        let clip = |p: [f32; 3]| [0, 1, 2, 3].map(|r| (0..4).map(|c| at(16 * c + 4 * r) * [p[0], p[1], p[2], 1.0][c]).sum::<f32>());
        let edge = clip([560.1, 0.0, 0.0]);
        assert!((edge[0] / edge[3] + 1.0).abs() < 2e-3 && (edge[1] / edge[3]).abs() < 1e-4, "{edge:?}");
        let above = clip([0.0, 0.0, 10.0]);
        assert!(-above[1] / above[3] > 0.0, "up is up: {above:?}");
    }
}
