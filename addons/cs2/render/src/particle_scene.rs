//! The scene as CS2's world particle programs read it (`spritecard`'s world combos, not
//! Panorama's): the CSGO per-view constants (`PerViewConstantBufferCsgo_t`, client.dll
//! `sub_1811FA820`) and the light binner's (`PerViewLightingConstantBufferGpu_t`, scenesystem
//! `sub_1801AF7B0`) as CS2 lays them, its cull bits and barn lights (`g_CullBits`,
//! `g_BarnLights`), the lights' shadow atlas and cookies, the cubemap fog's sky.

use glam::{Mat3, Quat, Vec3};

use crate::shadows::{self, LightRow};

/// `PerViewConstantBufferCsgo_t`'s size.
pub const CSGO_SIZE: usize = 656;
/// `PerViewLightingConstantBufferGpu_t` as far as the particle programs read it.
pub const LIGHTING_SIZE: usize = 31260;
/// A barn light (`g_BarnLights`' element).
pub const BARN_LIGHT: usize = 480;

/// What a frame's world particles read of the scene.
pub struct ParticleScene {
    /// `PerViewConstantBufferCsgo_t`'s bytes.
    pub csgo: Vec<u8>,
    /// `PerViewLightingConstantBufferGpu_t`'s bytes.
    pub lighting: Vec<u8>,
    /// `g_CullBits` and `g_BarnLights`.
    pub cull_bits: wgpu::Buffer,
    pub barn_lights: wgpu::Buffer,
    /// The lights' shadow atlas (`g_tShadowDepthBufferDepth`), their cookies
    /// (`g_tLightCookieTexture`) and the cubemap fog's sky (`g_tFogCubeTexture`).
    pub shadow_depth: wgpu::TextureView,
    pub cookies: wgpu::TextureView,
    pub fog_cube: wgpu::TextureView,
    /// The light probe volumes.
    pub probes: Probes,
}

/// Entries of scenesystem's light probe volume table
/// (`PerViewLightProbeVolumeConstantBuffer_t`, `sub_1801BA530`).
pub const PROBE_VOLUMES: usize = 400;
/// An entry's size.
pub const PROBE_ENTRY: usize = 144;

/// The map's light probe volumes as CS2's own programs read them: the table, each volume's
/// place for choosing those around something, the irradiance atlas (ambient cubes, six slices
/// deep) and the shadows' (`g_tLPV_Irradiance`, `g_tLPV_Shadows`).
#[derive(Clone)]
pub struct Probes {
    pub table: std::sync::Arc<[u8]>,
    pub volumes: std::sync::Arc<[ProbeBox]>,
    pub irradiance: wgpu::TextureView,
    pub shadows: wgpu::TextureView,
}

/// A probe volume's box in its own space (mins, maxs), world to that space (rows), its index
/// in the table.
#[derive(Debug, Clone, Copy)]
pub struct ProbeBox {
    pub mins: Vec3,
    pub maxs: Vec3,
    pub to_local: [[f32; 4]; 3],
    pub index: u32,
}

impl Probes {
    /// The table of `volumes` in an atlas of `atlas` texels (six slices deep), each entry as the
    /// light probe volume programs read it (`smoke_volume_lpv`): +0 world to the box's 0..1
    /// (rows), +48 and +64 the box clamped half a probe in (Z a sixth, the shader's slice
    /// space), +80 what the irradiance read is multiplied by ([INFERENCE] 1: its source in
    /// scenesystem not found yet), +96 the atlas scale, +112 its offset.
    pub fn new(volumes: &[crate::map::ProbeVolume], atlas: (u32, u32, u32), irradiance: wgpu::TextureView, shadows: wgpu::TextureView) -> Probes {
        let (aw, ah, ad) = (atlas.0 as f32, atlas.1 as f32, (atlas.2 / 6).max(1) as f32);
        let mut table = vec![0u8; PROBE_VOLUMES * PROBE_ENTRY];
        let mut boxes = Vec::new();
        for (k, v) in volumes.iter().enumerate().take(PROBE_VOLUMES) {
            let to_local = glam::Mat4::from_mat3(v.rotation.transpose()) * glam::Mat4::from_translation(-v.origin);
            let to_box = glam::Mat4::from_scale(1.0 / (v.maxs - v.mins).max(Vec3::splat(1e-3))) * glam::Mat4::from_translation(-v.mins) * to_local;
            let rows = |m: glam::Mat4| {
                let t = m.transpose().to_cols_array_2d();
                [t[0], t[1], t[2]]
            };
            let size = v.size.max(Vec3::ONE);
            let inset = Vec3::splat(0.5) / size;
            let at = k * PROBE_ENTRY;
            let to_box_rows = rows(to_box);
            for (r, row) in to_box_rows.iter().enumerate() {
                put(&mut table, at + 16 * r, row);
            }
            put(&mut table, at + 48, &[inset.x, inset.y, inset.z / 6.0]);
            put(&mut table, at + 64, &[1.0 - inset.x, 1.0 - inset.y, (1.0 - inset.z) / 6.0]);
            put(&mut table, at + 96, &[size.x / aw, size.y / ah, size.z / ad]);
            put(&mut table, at + 80, &[1.0, 1.0, 1.0, 1.0]);
            put(&mut table, at + 112, &[v.atlas.x / aw, v.atlas.y / ah, v.atlas.z / ad]);
            boxes.push(ProbeBox { mins: v.mins, maxs: v.maxs, to_local: rows(to_local), index: k as u32 });
        }
        Probes { table: table.into(), volumes: boxes.into(), irradiance, shadows }
    }
}

impl std::fmt::Debug for ParticleScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParticleScene").finish_non_exhaustive()
    }
}

/// The fog a view has: CS2's gradient fog constants and its cubemap fog's (each four rows, as
/// client.dll fills them, `map.rs`' `gradient_fog_constants` and `fog_constants`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewFog {
    pub gradient: Option<[[f32; 4]; 4]>,
    pub cube: Option<[[f32; 4]; 4]>,
}

fn put(bytes: &mut [u8], at: usize, values: &[f32]) {
    for (k, v) in values.iter().enumerate() {
        if let Some(dst) = bytes.get_mut(at + 4 * k..at + 4 * k + 4) {
            dst.copy_from_slice(&v.to_le_bytes());
        }
    }
}

fn put_u32(bytes: &mut [u8], at: usize, values: &[u32]) {
    for (k, v) in values.iter().enumerate() {
        if let Some(dst) = bytes.get_mut(at + 4 * k..at + 4 * k + 4) {
            dst.copy_from_slice(&v.to_le_bytes());
        }
    }
}

/// `PerViewConstantBufferCsgo_t` of a full-resolution view whose depth runs from `near` to
/// `far`, fogged as `fog`: +0 `r_csgo_directional_lightmaps` (1), the gradient fog's and the
/// cubemap fog's switches; +368 the gradient fog's rows; +432, +448 the cubemap fog's first
/// rows, +464 its sky's rotation (none), +528, +544 its last rows; +176 and +180 the blue noise
/// texture's size less one (`sub_1811FA820`: `textures/dev/blue_noise_256.vtex`, the mask its
/// readers wrap the pixel with); +588 the mixed resolution's
/// scale (1: not mixed), +592 `r_csgo_mboit_overestimation` (0.01) and +596 `r_csgo_mboit_bias`
/// (5e-6) (their defaults: client `dword_181AD4030`, `dword_181D26498`; `sub_1811FA820` copies
/// them), +600 one over the scale, +604 and +608 the logarithms of the view's near and far planes
/// (the moments' depth). The reprojection's switch (+32) and the lighting's offset (+560) are
/// 0 for a view of the world.
pub fn csgo_constants(near: f32, far: f32, fog: ViewFog) -> Vec<u8> {
    let mut b = vec![0u8; CSGO_SIZE];
    put_u32(&mut b, 0, &[1, u32::from(fog.gradient.is_some()), u32::from(fog.cube.is_some()), 0]);
    if let Some(rows) = fog.gradient {
        for (k, row) in rows.iter().enumerate() {
            put(&mut b, 368 + 16 * k, row);
        }
    }
    if let Some(rows) = fog.cube {
        put(&mut b, 432, &rows[0]);
        put(&mut b, 448, &rows[1]);
        put(&mut b, 464, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        put(&mut b, 528, &rows[2]);
        put(&mut b, 544, &rows[3]);
    }
    put_u32(&mut b, 176, &[BLUE_NOISE_SIZE - 1, BLUE_NOISE_SIZE - 1]);
    put(&mut b, 588, &[1.0, MBOIT_OVERESTIMATION, MBOIT_BIAS, 1.0, near.max(1e-3).ln(), far.max(1e-3).ln()]);
    b
}

/// The frame's blue noise texture's size (`blue_noise_256`).
const BLUE_NOISE_SIZE: u32 = 256;

/// `r_csgo_mboit_overestimation`, `r_csgo_mboit_bias`: their defaults.
const MBOIT_OVERESTIMATION: f32 = 0.01;
const MBOIT_BIAS: f32 = 5e-6;

/// `csgo` (a view's `PerViewConstantBufferCsgo_t`) for its passes at the mixed resolution
/// (`sub_1811DE800`): +588 the mixed resolution's scale, +600 one over it.
pub fn mixed_csgo(csgo: &[u8], scale: f32) -> Vec<u8> {
    let mut b = csgo.to_vec();
    put(&mut b, 588, &[scale]);
    put(&mut b, 600, &[1.0 / scale]);
    b
}

/// `PerViewLightingConstantBufferGpu_t` as the particle programs read it, `lights` barn lights
/// binned: the shadow filter's weights (`xmmword_180600710`, `…210`) and its taps a texel of
/// the atlas off (+32, +48: −2, −1, 1, 2 texels); +112 the scene's ambient rows (their w the
/// light everywhere); +288 the view model's light (0 for the world); +304, +352, +368 the
/// binning: every cell the same words, all the lights' bits set (the lights clip to their own
/// boxes, so the sum is the binned one); +31136 the sun's light; +31256 the receiver's depth
/// bias (`lb_csm_receiver_plane_depth_bias`, negated without reversed depth).
pub fn lighting_constants(ambient: [[f32; 4]; 3], sun_color: Vec3, lights: usize) -> Vec<u8> {
    let mut b = vec![0u8; LIGHTING_SIZE];
    let texel = 1.0 / shadows::ATLAS as f32;
    put(&mut b, 0, &[0.003_745_318_4, 0.026_217_228, 0.014_981_274, 0.074_906_364]);
    put(&mut b, 16, &[0.123_595_51, 0.205_992_5, 0.0, 0.0]);
    put(&mut b, 32, &[-2.0 * texel, -texel, texel, 2.0 * texel]);
    put(&mut b, 48, &[-2.0 * texel, -texel, texel, 2.0 * texel]);
    for (k, row) in ambient.iter().enumerate() {
        put(&mut b, 112 + 16 * k, row);
    }
    put_u32(&mut b, 304, &[0, 0, words(lights) as u32, 0]);
    put_u32(&mut b, 352, &[31, 0, 0, 0]);
    put(&mut b, 31136, &[sun_color.x, sun_color.y, sun_color.z, 0.0]);
    put(&mut b, 31256, &[shadows::RECEIVER_BIAS]);
    b
}

/// The cull bits' words for `lights` lights.
pub fn words(lights: usize) -> usize {
    lights.div_ceil(32).max(1)
}

/// The cull bits of every cell: `lights` lights' bits set.
pub fn cull_bits(lights: usize) -> Vec<u32> {
    (0..words(lights)).map(|w| {
        let n = lights.saturating_sub(32 * w).min(32);
        if n == 32 { u32::MAX } else { (1u32 << n) - 1 }
    }).collect()
}

/// A light as `g_BarnLights` holds it (scenesystem's barn light, 480 bytes): +0 world → its
/// box, +128 where it shines from and the square distance its falloff starts at, +144 its
/// distance fade and skirts, +160 its light (w 0: no cookie), +176 its rotation (a quaternion:
/// X the axis its angle is measured off, Y its tube's line), +192 its angle fade and the tube's
/// half length, +208 its shadow's square of the atlas, +224 its window, +260 its shadow's
/// strength, +272 world → its bounds' box.
pub fn barn_light(row: &LightRow, axis: Vec3, line_axis: Vec3, line: f32) -> [u8; BARN_LIGHT] {
    let mut b = [0u8; BARN_LIGHT];
    for (k, column) in row.to_light.iter().enumerate() {
        put(&mut b, 16 * k, column);
    }
    put(&mut b, 128, &row.position);
    put(&mut b, 144, &row.fades);
    put(&mut b, 160, &[row.color[0], row.color[1], row.color[2], 0.0]);
    let x = axis.normalize_or(Vec3::X);
    let y = (line_axis - x * line_axis.dot(x)).normalize_or(x.any_orthonormal_vector());
    let q = Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y)));
    put(&mut b, 176, &[q.x, q.y, q.z, q.w]);
    put(&mut b, 192, &[row.angle[0], row.angle[1], line]);
    put(&mut b, 208, &row.shadow_rect);
    put(&mut b, 224, &row.window);
    put(&mut b, 260, &[row.shadow[0]]);
    for (k, r) in row.bounds.iter().enumerate() {
        put(&mut b, 272 + 16 * k, r);
    }
    b
}
