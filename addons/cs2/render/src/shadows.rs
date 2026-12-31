//! The frame's shadowing lights, shared by the map and the models drawn with it, as CS2 shadows:
//! the sun's cascaded shadow maps (the highest preset's three slices of the view out to the
//! shadows' reach, split as CS2 splits them, each drawn as the sun sees it, texel-snapped so the
//! shadows hold still, blended into the next over their edges and faded out at the reach), and
//! the per-pixel lights (its light binner's barn, omni and rect lights) with their shadow atlas
//! (each shadowing light's depth through its own box, in a square of the atlas sized by how much
//! of the screen the light covers). The map fills them each frame and draws into them first;
//! the models draw into them after; both read them.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use bytemuck::{Pod, Zeroable};
use glam::camera::rh::{proj::directx, view};
use glam::{Mat4, Vec3};

/// The cascades and their side (texels): the highest video preset's (client.dll's preset table:
/// `csm_max_num_cascades_override` 3, `lb_csm_cascade_size_override` 2048).
pub const CASCADES: usize = 3;
/// The shadow maps' layers: the cascades, then the view model's own (`csm_viewmodel_shadows` 1
/// at the preset: from `csm_viewmodel_nearz` 0.5 to `csm_viewmodel_max_shadow_dist` 21 units of
/// the view; scenesystem's cascade setup adds it after the others).
pub const LAYERS: usize = CASCADES + 1;
pub const VIEW_MODEL_CASCADE: usize = CASCADES;
const VIEW_MODEL_NEAR: f32 = 0.5;
const VIEW_MODEL_REACH: f32 = 21.0;
/// The cascades' side: the preset's 2048, or less as the player sets it ([`set_size`]).
static SIZE: AtomicU32 = AtomicU32::new(2048);

/// The sun's shadow maps' side (texels, [`SIZE`]).
pub fn size() -> u32 {
    SIZE.load(Ordering::Relaxed)
}

/// Sets the sun's shadow maps' side: 2048, 1024 or 512 (any other side is 2048). Only before
/// the [`Shadows`] are made.
pub fn set_size(side: u32) {
    SIZE.store(if matches!(side, 1024 | 512) { side } else { 2048 }, Ordering::Relaxed);
}

/// How far the sun's shadows reach (the preset's `csm_max_shadow_dist_override` 560, which
/// scenesystem's cascade setup takes over the view's default 1000).
const SHADOW_DISTANCE: f32 = 560.0;
/// The preset's `lb_csm_cross_fade_override` (0.1: the outer tenth of a cascade blends into the
/// next) and `lb_csm_distance_fade_override` (0.05: the last twentieth of the reach fades out).
const CROSS_FADE: f32 = 0.1;
const DISTANCE_FADE: f32 = 0.05;
/// Each cascade's receiver depth bias (CS2's per-cascade defaults, off the stored depth).
const CASCADE_BIAS: [f32; 4] = [-5e-6, -5e-6, -8e-6, -9e-5];
/// How deep the sun's view reaches either side of a cascade (units).
const DEPTH: f32 = 8192.0;
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The lights' shadow atlas's side (texels): what CS2's one shadow texture at the highest preset
/// (`lb_shadow_texture_width_override` and `_height_override` 5760) leaves the lights past its
/// four cascade squares of 2048, about 4050² [INFERENCE: the view model's square the cascades'
/// size].
pub const ATLAS: u32 = 4096;
/// The most lights a frame holds, and the most of them shadowing.
pub const MAX_LIGHTS: usize = 256;
pub const MAX_SHADOWED: usize = 64;
/// The receivers' depth bias (`lb_csm_receiver_plane_depth_bias`, off the stored depth as the
/// depth grows away).
pub const RECEIVER_BIAS: f32 = -1.526e-5;

/// What a receiver's shader reads the shadows with (`GROUP` its bind group):
/// `sun_shadow(world, normal)`, 1 lit, 0 in shadow, from the first cascade holding the point,
/// filtered as CS2's light binner filters; the per-pixel `lights` (`light_params.x` of them) and
/// `light_shadow(light, box)`, a light's shadow at a point of its box.
pub const RECEIVER: &str = r#"
struct SunCascades {
    view_proj: array<mat4x4<f32>, LAYERS>,
    // Each cascade's receiver depth bias.
    bias: vec4<f32>,
    // [1 / the maps' side, 0, 0, 1 when on]
    params: vec4<f32>,
    // The cross-fade's and the distance fade's ramps (scenesystem's constants: the weight
    // 1 − clamp(|xy| × y + x) per axis; the fade clamp(distance × w + z)).
    fade: vec4<f32>,
    // The eye the distance fade is measured from.
    eye: vec4<f32>,
}
@group(GROUP) @binding(0) var sun_shadow_maps: texture_depth_2d_array;
@group(GROUP) @binding(1) var sun_shadow_compare: sampler_comparison;
@group(GROUP) @binding(2) var<uniform> sun_cascades: SunCascades;

fn sun_tap(uv: vec2<f32>, k: i32, z: f32) -> f32 {
    return textureSampleCompareLevel(sun_shadow_maps, sun_shadow_compare, uv, k, z);
}

// The sun's cascades' receiver bias where a transmissive surface faces away from the sun
// (`lb_csm_receiver_plane_depth_bias_transmissive_backface` 1.5e-4, off the stored depth).
const TRANSMISSIVE_BACKFACE_BIAS: f32 = -1.5e-4;

// Cascade `k`'s shadow at its light-space point `p` (its depth biased by `bias`), filtered as
// CS2's light binner filters.
fn sun_cascade(p: vec3<f32>, k: i32, bias: f32) -> f32 {
    let uv = p.xy * vec2(0.5, -0.5) + vec2(0.5);
    let z = clamp(p.z + bias, 0.0, 1.0);
    let t = sun_cascades.params.x;
    let corners = (sun_tap(uv + vec2(t, t), k, z) + sun_tap(uv + vec2(-t, t), k, z) + sun_tap(uv + vec2(t, -t), k, z) + sun_tap(uv + vec2(-t, -t), k, z)) * 0.25;
    if corners == 0.0 || corners == 1.0 {
        return corners;
    }
    let sides = sun_tap(uv + vec2(t, 0.0), k, z) + sun_tap(uv + vec2(-t, 0.0), k, z) + sun_tap(uv + vec2(0.0, t), k, z) + sun_tap(uv + vec2(0.0, -t), k, z);
    return corners * (0.07490636 * 4.0) + sides * 0.12359551 + sun_tap(uv, k, z) * 0.2059925;
}

// As csgo_lightmappedgeneric reads the sun's cascades: the first holding the point, blended
// into the next over its outer edge, the whole faded out towards the shadows' reach.
fn sun_shadow(world: vec3<f32>, normal: vec3<f32>) -> f32 {
    return sun_shadow_at(world, false);
}

// The sun's cascades at `world`, with csgo_foliage's transmissive bias where its surface faces
// away from the sun (`backface`).
fn sun_shadow_at(world: vec3<f32>, backface: bool) -> f32 {
    return sun_shadow_faded_at(world, world, backface);
}

// The sun's cascades at `world`, faded by the distance of `faded` (csgo_projected_decals shades a
// unit out along the decal's normal and fades there).
fn sun_shadow_faded(world: vec3<f32>, faded: vec3<f32>) -> f32 {
    return sun_shadow_faded_at(world, faded, false);
}

fn sun_shadow_faded_at(world: vec3<f32>, faded: vec3<f32>, backface: bool) -> f32 {
    if sun_cascades.params.w < 0.5 {
        return 1.0;
    }
    var shadow = 1.0;
    for (var k = 0; k < CASCADES; k++) {
        let p = (sun_cascades.view_proj[k] * vec4(world, 1.0)).xyz;
        if max(abs(p.x), abs(p.y)) < 1.0 && p.z < 1.0 {
            let edge = vec2(1.0) - clamp(abs(p.xy) * sun_cascades.fade.y + sun_cascades.fade.x, vec2(0.0), vec2(1.0));
            let weight = clamp(edge.x * edge.y, 0.0, 1.0);
            shadow = sun_cascade(p, k, select(sun_cascades.bias[k], TRANSMISSIVE_BACKFACE_BIAS, backface));
            if weight < 1.0 {
                var next = 1.0;
                if k < CASCADES - 1 {
                    next = sun_cascade((sun_cascades.view_proj[k + 1] * vec4(world, 1.0)).xyz, k + 1, select(sun_cascades.bias[k + 1], TRANSMISSIVE_BACKFACE_BIAS, backface));
                }
                shadow = mix(next, shadow, weight);
            }
            break;
        }
    }
    return mix(shadow, 1.0, clamp(distance(faded, sun_cascades.eye.xyz) * sun_cascades.fade.w + sun_cascades.fade.z, 0.0, 1.0));
}

// The view model's sun shadow (csm_viewmodel_shadows: its view's own lighting constants with
// the view model's cascade, 0.5 to 21 units of the view, which it and the world near the eye
// draw into): that cascade where it holds the point, blended into the world's over its edge.
fn sun_shadow_view_model(world: vec3<f32>, normal: vec3<f32>) -> f32 {
    if sun_cascades.params.w < 0.5 {
        return 1.0;
    }
    let p = (sun_cascades.view_proj[CASCADES] * vec4(world, 1.0)).xyz;
    if max(abs(p.x), abs(p.y)) >= 1.0 || p.z >= 1.0 {
        return sun_shadow(world, normal);
    }
    let edge = vec2(1.0) - clamp(abs(p.xy) * sun_cascades.fade.y + sun_cascades.fade.x, vec2(0.0), vec2(1.0));
    let weight = clamp(edge.x * edge.y, 0.0, 1.0);
    let own = sun_cascade(p, CASCADES, sun_cascades.bias[CASCADES]);
    if weight < 1.0 {
        return mix(sun_shadow(world, normal), own, weight);
    }
    return own;
}

// A per-pixel light (CS2's barn light constants): world → its box (rows; lit inside |x|, |y|
// < 1, 0 < z < 1), world → its bounds' unit box (rows; zero: unbounded), where it shines from
// (w: the squared distance its falloff starts at; 0: parallel, xyz towards it), [distance fade
// x, y, 1 / near skirt, 1 / far skirt], its light, its axis, [angle fade x, y, 0, 0], [window
// inner x, y, roundness, least roughness], its baked shadow channel's mask, its square of the
// shadow atlas (the box's ±1 → atlas: xy + box × zw; z 0: none), [its shadow's strength, 0, 0,
// 0], its tube's line from its middle (along its own Y).
struct Light {
    to_light: array<vec4<f32>, 4>,
    bounds: array<vec4<f32>, 3>,
    position: vec4<f32>,
    fades: vec4<f32>,
    color: vec4<f32>,
    axis: vec4<f32>,
    angle: vec4<f32>,
    window: vec4<f32>,
    shadow_mask: vec4<f32>,
    shadow_rect: vec4<f32>,
    shadow: vec4<f32>,
    line: vec4<f32>,
}
@group(GROUP) @binding(3) var light_atlas: texture_depth_2d;
@group(GROUP) @binding(4) var<storage, read> lights: array<Light>;
// [the lights, 1 / the atlas's width, 1 / its height, the receiver's depth bias]
@group(GROUP) @binding(5) var<uniform> light_params: vec4<f32>;

fn light_tap(uv: vec2<f32>, z: f32) -> f32 {
    return textureSampleCompareLevel(light_atlas, sun_shadow_compare, uv, z);
}

// The light binner's filter: the four corners a texel off; where they disagree, those weighted
// with the four sides and the middle (a 3×3 tent).
fn light_shadow(l: Light, q: vec3<f32>) -> f32 {
    if l.shadow_rect.z == 0.0 {
        return 1.0;
    }
    let uv = q.xy * l.shadow_rect.zw + l.shadow_rect.xy;
    let z = clamp(q.z + light_params.w, 0.0, 1.0);
    let u = light_params.y;
    let v = light_params.z;
    let corners = (light_tap(uv + vec2(u, v), z) + light_tap(uv + vec2(-u, v), z) + light_tap(uv + vec2(u, -v), z) + light_tap(uv + vec2(-u, -v), z)) * 0.25;
    var lit = corners;
    if corners != 0.0 && corners != 1.0 {
        let sides = light_tap(uv + vec2(u, 0.0), z) + light_tap(uv + vec2(-u, 0.0), z) + light_tap(uv + vec2(0.0, -v), z) + light_tap(uv + vec2(0.0, v), z);
        lit = corners * (0.07490636 * 4.0) + sides * 0.12359551 + light_tap(uv, z) * 0.2059925;
    }
    return mix(1.0, lit, l.shadow.x);
}

// CS2's AO proxies (`aoproxy.rs`): their buffer (`DynamicAmbientOcclusion`, an occlusion per
// light), its depth (`AmbientOcclusionDepth`), and their constants: [1 on, 1 / the ratio to the
// frame, 1 / the buffer's width, 1 / its height], the lights' directions, strengths, ambient.
struct AoParams {
    view: vec4<f32>,
    dirs: array<vec4<f32>, 4>,
    strengths: vec4<f32>,
    ambient: vec4<f32>,
}
@group(GROUP) @binding(6) var ao_buffer: texture_2d<f32>;
@group(GROUP) @binding(7) var ao_depth: texture_depth_2d;
@group(GROUP) @binding(8) var<uniform> ao: AoParams;
@group(GROUP) @binding(9) var ao_gather: sampler;

// The AO proxies' occlusion of the indirect light at `clip` (the fragment's position) for vertex
// normal `n`, as csgo_lightmappedgeneric and the model shaders read it: the buffer's texel
// under the fragment or the neighbour whose depth is nearest the fragment's (its depth's
// differences as the reverse depth buffer's, the first's sign kept as theirs), each light's
// occlusion weighted by how the normal faces it and by how `towards` (the directional
// lightmap's direction; else −n) faces away from it.
fn ao_proxy(towards: vec3<f32>, n: vec3<f32>, clip: vec4<f32>) -> f32 {
    if ao.view.x < 0.5 {
        return 1.0;
    }
    let texel = ao.view.zw;
    let uv = floor(clip.xy * ao.view.y) * texel + texel * 0.5;
    let g = vec4(clip.z) - textureGather(ao_depth, ao_gather, uv);
    let c1 = abs(g.z) < g.w;
    let o1 = select(vec2(0.0), vec2(texel.x, 0.0), c1);
    let b1 = select(g.w, g.z, c1);
    let c2 = abs(g.x) < b1;
    let o2 = select(o1, vec2(0.0, texel.y), c2);
    let b2 = select(b1, g.x, c2);
    let o3 = select(o2, texel, abs(g.y) < b2);
    let s = ao.strengths;
    let d = ao.dirs;
    let raw = vec4(
        s.x * (dot(towards, normalize(vec3(d[0].xy, 0.25))) * 0.5 + 0.5),
        s.y * (dot(towards, normalize(vec3(d[1].xy, 0.25))) * 0.5 + 0.5),
        s.z * (dot(towards, normalize(vec3(d[2].xy, 0.25))) * 0.5 + 0.5),
        s.w * (dot(towards, normalize(vec3(d[3].xy, 0.25))) * 0.5 + 0.5),
    );
    let w = normalize(raw);
    let top = max(max(w.x, w.y), max(w.z, w.w));
    let f = max(vec4(dot(d[0].xyz, n), dot(d[1].xyz, n), dot(d[2].xyz, n), dot(d[3].xyz, n)), vec4(0.0)) * normalize(clamp((w - vec4(top) + vec4(0.2)) * 5.0, vec4(0.0), vec4(1.0)));
    let occlusion = textureLoad(ao_buffer, vec2<i32>((uv + o3) / texel), 0);
    return (ao.ambient.x + dot(f, occlusion)) / (dot(f, vec4(1.0)) + ao.ambient.x);
}
"#;

/// The frame's post-processing as CS2's post-processing system hands it to client.dll's
/// pipeline (`CPostProcessingState`'s data from the map's volume, materialsystem2's
/// `sub_18005A3B0`…`sub_18005BD10`), as `post.rs` binds it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct FramePost {
    /// `PostProcessingConstantBuffer_t` (`sub_18005AD60`): [2 to the exposure bias, shoulder
    /// strength, linear strength, linear angle], [toe strength, toe numerator, toe denominator,
    /// 2 to the white point], [1 / the curve at it, 0, 0, 0].
    pub tonemap: [[f32; 4]; 3],
    /// `g_vNormalizedBloomStrengths` (added, screened, blended) and
    /// `g_vUnNormalizedBloomStrengths`' blended.
    pub bloom: [f32; 4],
    /// `g_vThresholdParams` (−threshold / width, 1 / width, skybox bloom strength) and
    /// `g_flBloomScale` (the greatest strength).
    pub threshold: [f32; 4],
    /// Each bloom blur level's weight times its tint.
    pub tints: [[f32; 4]; 5],
    /// The local contrast: [strength, edge strength, vignette start, vignette end], [blurred
    /// vignette strength, 1 on, 0, 0].
    pub contrast: [[f32; 4]; 2],
    /// `VignetteConstantBuffer_t` (`sub_18005B420`'s eleven floats) and `D_VIGNETTE` (0 none, 1
    /// round, 2 by its roundness) after them.
    pub vignette: [[f32; 4]; 3],
    /// [`g_flColorCorrectionDefaultWeight`, 1 with a colour correction volume, 0, 0].
    pub correction: [f32; 4],
}

/// CS2's auto exposure's settings (`CTonemapSystem`'s, from the post-processing volume): the
/// scale's limits, its compensation (a multiplier; ≤ 0 none), how fast it climbs and falls
/// (stops per second), and the stops from the target within which it slows to half the gap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoExposure {
    pub min: f32,
    pub max: f32,
    pub compensation: f32,
    pub up: f32,
    pub down: f32,
    pub smoothing: f32,
}

impl Default for AutoExposure {
    /// No volume: CS2's `Tonemapping_DefaultAutoExposureMin`/`Max` (csgo's `gameinfo.gi`: 1 and
    /// 1) and `CTonemapSystem`'s own defaults (up 1, down 2, smoothing 100).
    fn default() -> AutoExposure {
        AutoExposure { min: 1.0, max: 1.0, compensation: -1.0, up: 1.0, down: 2.0, smoothing: 100.0 }
    }
}

/// [`RECEIVER`] for bind group `group`.
pub fn receiver(group: u32) -> String {
    RECEIVER.replace("GROUP", &group.to_string()).replace("CASCADES", &CASCADES.to_string()).replace("LAYERS", &LAYERS.to_string())
}

/// What a frame's shadows are read with: each layer's world-to-shadow transform (the cascades,
/// then the view model's), its receiver bias, `[1 / texel of the first, 0, 0, 1 when on]`, the
/// cross-fade's and distance fade's ramps and the eye.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Cascades {
    pub view_proj: [[[f32; 4]; 4]; LAYERS],
    pub bias: [f32; 4],
    pub params: [f32; 4],
    pub fade: [f32; 4],
    pub eye: [f32; 4],
}

impl Cascades {
    /// No shadows (no sun).
    pub fn off() -> Cascades {
        Cascades::zeroed()
    }

    /// The cascades of the view `view_proj` (its eye `eye`) for a sun towards `towards`: the
    /// view split from its near plane to the shadows' reach as CS2 splits it (each split 85% of
    /// the way from the even split to the logarithmic one, 0.1 further), then the view model's
    /// slice of it; each slice's bounding sphere seen down the sun, texel-snapped.
    pub fn new(view_proj: Mat4, eye: Vec3, towards: Vec3) -> Cascades {
        let back = view_proj.inverse();
        let corner = |x: f32, y: f32, z: f32| back.project_point3(Vec3::new(x, y, z));
        let near = [corner(-1.0, -1.0, 0.0), corner(1.0, -1.0, 0.0), corner(-1.0, 1.0, 0.0), corner(1.0, 1.0, 0.0)];
        let far = [corner(-1.0, -1.0, 1.0), corner(1.0, -1.0, 1.0), corner(-1.0, 1.0, 1.0), corner(1.0, 1.0, 1.0)];
        let forward = ((far.iter().sum::<Vec3>() - near.iter().sum::<Vec3>()) * 0.25).normalize_or(Vec3::X);
        let depth = |p: Vec3| (p - eye).dot(forward);
        let (z_near, z_far) = (depth(near[0]).max(0.125), depth(far[0]).min(SHADOW_DISTANCE));
        let mut splits = [z_near; CASCADES + 1];
        for i in 1..=CASCADES {
            let t = i as f32 / CASCADES as f32;
            let even = z_near + (z_far - z_near) * t;
            let log = z_near * (z_far / z_near).powf(t);
            splits[i] = ((log - even) * 0.85 + even + 0.1).max(splits[i - 1]);
        }
        // A point of the frustum's corner ray `k` at view depth `d`.
        let at = |k: usize, d: f32| {
            let (a, b) = (near[k], far[k]);
            let (da, db) = (depth(a), depth(b));
            a.lerp(b, ((d - da) / (db - da).max(1e-6)).clamp(0.0, 1.0))
        };
        let goes = -towards.normalize_or(Vec3::Z);
        let up = if goes.z.abs() > 0.99 { Vec3::X } else { Vec3::Z };
        let look = view::look_to_mat4(Vec3::ZERO, goes, up);
        let fit = |d0: f32, d1: f32| {
            let points: Vec<Vec3> = (0..4).flat_map(|c| [at(c, d0), at(c, d1)]).collect();
            let centre = points.iter().sum::<Vec3>() / points.len() as f32;
            let reach = points.iter().map(|p| (*p - centre).length()).fold(0.0, f32::max).max(1.0).ceil();
            let texel = 2.0 * reach / size() as f32;
            let c = look.transform_point3(centre);
            let (cx, cy) = ((c.x / texel).round() * texel, (c.y / texel).round() * texel);
            let proj = directx::orthographic(cx - reach, cx + reach, cy - reach, cy + reach, -c.z - DEPTH, -c.z + DEPTH);
            (proj * look).to_cols_array_2d()
        };
        let mut out = [[[0.0; 4]; 4]; LAYERS];
        for (k, slot) in out.iter_mut().take(CASCADES).enumerate() {
            *slot = fit(splits[k], splits[k + 1]);
        }
        out[VIEW_MODEL_CASCADE] = fit(VIEW_MODEL_NEAR, VIEW_MODEL_REACH);
        // scenesystem's ramps (sub_1801AF7B0): the cross-fade c as −(1 − c) / c and 1 / c over a
        // cascade's light-space extent; the distance fade d over the reach D as
        // −(1 − d) D / (D d) and 1 / (D d) [INFERENCE: D the shadows' reach].
        let (c, d) = (CROSS_FADE, DISTANCE_FADE);
        let fade = [-(1.0 - c) / c, 1.0 / c, -(1.0 - d) * z_far / (z_far * d), 1.0 / (z_far * d)];
        Cascades { view_proj: out, bias: CASCADE_BIAS, params: [1.0 / size() as f32, 0.0, 0.0, 1.0], fade, eye: [eye.x, eye.y, eye.z, 0.0] }
    }
}

/// A per-pixel light as the shaders read it ([`RECEIVER`]'s `Light`; matrices by rows).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct LightRow {
    pub to_light: [[f32; 4]; 4],
    pub bounds: [[f32; 4]; 3],
    pub position: [f32; 4],
    pub fades: [f32; 4],
    pub color: [f32; 4],
    pub axis: [f32; 4],
    pub angle: [f32; 4],
    pub window: [f32; 4],
    pub shadow_mask: [f32; 4],
    pub shadow_rect: [f32; 4],
    pub shadow: [f32; 4],
    /// The tube's line: its half length along the light's own Y (the binner's rotation's).
    pub line: [f32; 4],
}

/// A square of the light atlas a light's shadow is drawn into this frame: the light's box as
/// the caster's transform, and the square (x, y, side; texels).
#[derive(Debug, Clone, Copy)]
pub struct Tile {
    pub to_light: Mat4,
    pub square: [u32; 3],
}

impl Tile {
    /// Where the box's ±1 lands in the atlas: `xy + box × zw` (y down the atlas).
    pub fn rect(&self) -> [f32; 4] {
        let [x, y, side] = self.square.map(|v| v as f32);
        let a = ATLAS as f32;
        [(x + side * 0.5) / a, (y + side * 0.5) / a, side * 0.5 / a, -side * 0.5 / a]
    }
}

/// What casts into the sun's cascades and the lights' squares besides the map (the models): drawn
/// in the map's passes, one a cascade and one for the squares, where the map draws them, in place
/// of passes of its own (a pass costs more than its draws).
pub trait Caster: std::fmt::Debug + Send + Sync {
    /// Whether it casts into cascade `k`.
    fn casts_into(&self, k: usize) -> bool;
    /// Whether it casts into the lights' squares.
    fn casts_into_squares(&self) -> bool;
    /// Its draws into a pass of the cascades or the atlas, `caster` the cascade's or square's
    /// group.
    fn cast(&self, pass: &mut wgpu::RenderPass<'_>, caster: &wgpu::BindGroup);
}

/// A caster of this frame and whether the map's passes have taken it.
type FrameCaster = (Arc<dyn Caster>, Arc<AtomicBool>);

/// A frame's depth prepass draws and AO proxy objects, and the water's view of the frame when
/// water is drawn ([`crate::refraction`]).
#[derive(Debug, Default)]
pub struct FrameWork {
    pub prepass: Vec<Arc<dyn crate::DepthDraw>>,
    pub ao: Vec<crate::aoproxy::AoObject>,
    pub refraction: Option<Arc<crate::refraction::Refraction>>,
}

/// The shadow maps and lights, and what reads and draws them; the frame's post-processing
/// state its map hands on; what the frame's draws give CS2's frame passes before the frame's
/// own pass (their depth prepass, their AO proxies, the water's view of the frame).
#[derive(Debug)]
pub struct Shadows {
    /// What a receiver binds: the sun's maps (a depth array), the comparing sampler, the
    /// cascades; the light atlas, the lights, their constants; the AO proxies' buffer, its
    /// depth, their constants and the sampler gathering the depth. Rebuilt when the AO proxies'
    /// buffers are.
    pub layout: wgpu::BindGroupLayout,
    group: Mutex<wgpu::BindGroup>,
    array: wgpu::TextureView,
    compare: wgpu::Sampler,
    buffer: wgpu::Buffer,
    ao_params: wgpu::Buffer,
    ao_gather: wgpu::Sampler,
    /// The frame's post-processing constants, the auto exposure's settings and the colour
    /// correction volume (a 3D texture).
    post: Mutex<(FramePost, AutoExposure, wgpu::TextureView)>,
    /// Per cascade: the map's layer to draw into, and the group a caster binds (its transform
    /// alone, `caster_layout`).
    layers: Vec<wgpu::TextureView>,
    pub caster_layout: wgpu::BindGroupLayout,
    casters: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    /// The lights' shadow atlas; a texel while no scene's lights cast into it
    /// ([`Shadows::make_atlas`]).
    atlas: Mutex<wgpu::TextureView>,
    /// The AO proxies' buffer and its depth, as the receivers' group has them.
    ao: Mutex<[wgpu::TextureView; 2]>,
    lights: wgpu::Buffer,
    light_params: wgpu::Buffer,
    /// Per atlas square: the group a caster binds.
    light_casters: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    /// This frame's atlas squares.
    tiles: Mutex<Vec<Tile>>,
    /// This frame's depth prepass draws, AO proxy objects and refraction, taken by its frame
    /// passes.
    frame: Mutex<FrameWork>,
    /// This frame's casters for the map's passes ([`Caster`]).
    casters_of_frame: Mutex<Vec<FrameCaster>>,
    /// The water's view of the frame at the last size it was asked for.
    refraction: Mutex<Option<Arc<crate::refraction::Refraction>>>,
}

impl Shadows {
    pub fn new(device: &wgpu::Device) -> Arc<Shadows> {
        let texture = depth_texture(device, "cs2 sun shadows", (size(), size(), LAYERS as u32));
        let layers = (0..LAYERS as u32)
            .map(|k| texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2), base_array_layer: k, array_layer_count: Some(1), ..Default::default() }))
            .collect();
        let array = texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let atlas = atlas(device, 1);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cs2 shadows"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let uniform = |label: &str, size: usize| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: size as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let buffer = uniform("cs2 sun cascades", size_of::<Cascades>());
        let lights = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cs2 lights"),
            size: (MAX_LIGHTS * size_of::<LightRow>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let light_params = uniform("cs2 light constants", size_of::<[f32; 4]>());
        let stages = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let depth = |binding: u32, view_dimension: wgpu::TextureViewDimension| wgpu::BindGroupLayoutEntry { binding, visibility: stages, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension, multisampled: false }, count: None };
        let buffer_entry = |binding: u32, ty: wgpu::BufferBindingType| wgpu::BindGroupLayoutEntry { binding, visibility: stages, ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 shadows"),
            entries: &[
                depth(0, wgpu::TextureViewDimension::D2Array),
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: stages, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison), count: None },
                buffer_entry(2, wgpu::BufferBindingType::Uniform),
                depth(3, wgpu::TextureViewDimension::D2),
                buffer_entry(4, wgpu::BufferBindingType::Storage { read_only: true }),
                buffer_entry(5, wgpu::BufferBindingType::Uniform),
                wgpu::BindGroupLayoutEntry { binding: 6, visibility: stages, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                depth(7, wgpu::TextureViewDimension::D2),
                buffer_entry(8, wgpu::BufferBindingType::Uniform),
                wgpu::BindGroupLayoutEntry { binding: 9, visibility: stages, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering), count: None },
            ],
        });
        let lut = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("cs2 no colour correction"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        // No AO proxies until the frame passes make their buffers (their constants off).
        let blank = |label: &str, format: wgpu::TextureFormat| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let ao_params = uniform("cs2 AO proxy constants", size_of::<crate::aoproxy::Params>());
        let ao_gather = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("cs2 AO proxy depth"), ..Default::default() });
        let receivers = Receivers { layout: &layout, array: &array, compare: &sampler, buffer: &buffer, atlas: &atlas, lights: &lights, light_params: &light_params, ao_params: &ao_params, ao_gather: &ao_gather };
        let ao = [blank("cs2 no AO proxies", crate::aoproxy::FORMAT), blank("cs2 no AO proxy depth", crate::aoproxy::DEPTH)];
        let group = receivers.group(device, &ao);
        let caster_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 shadow caster"),
            entries: &[wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }],
        });
        let caster = |label: &str| {
            let b = uniform(label, size_of::<[[f32; 4]; 4]>());
            let g = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout: &caster_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: b.as_entire_binding() }] });
            (b, g)
        };
        let casters = (0..LAYERS).map(|_| caster("cs2 sun cascade")).collect();
        let light_casters = (0..MAX_SHADOWED).map(|_| caster("cs2 light shadow")).collect();
        Arc::new(Shadows {
            layout,
            group: Mutex::new(group),
            array,
            compare: sampler,
            buffer,
            ao_params,
            ao_gather,
            post: Mutex::new((crate::map::frame_post(&crate::map::Post::default()), AutoExposure::default(), lut)),
            layers,
            caster_layout,
            casters,
            atlas: Mutex::new(atlas),
            ao: Mutex::new(ao),
            lights,
            light_params,
            light_casters,
            tiles: Mutex::new(Vec::new()),
            frame: Mutex::new(FrameWork::default()),
            casters_of_frame: Mutex::new(Vec::new()),
            refraction: Mutex::new(None),
        })
    }

    /// The lights' shadow atlas (depth), for what reads it apart from the receivers (CS2's
    /// world particles, [`crate::particle_scene`]).
    pub fn atlas(&self) -> wgpu::TextureView {
        self.atlas.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The lights' shadow atlas is there for the frame to come: some of its lights cast. (64
    /// megabytes, which a level of the game's, its lamps baked, has no use for.)
    pub fn make_atlas(&self, device: &wgpu::Device) {
        self.set_atlas(device, ATLAS);
    }

    /// The lights' shadow atlas is let go, till a scene's lights cast again.
    pub fn let_atlas_go(&self, device: &wgpu::Device) {
        self.set_atlas(device, 1);
    }

    fn set_atlas(&self, device: &wgpu::Device, side: u32) {
        if self.atlas().texture().width() != side {
            *self.atlas.lock().unwrap_or_else(PoisonError::into_inner) = atlas(device, side);
            self.regroup(device);
        }
    }

    /// The group receivers bind this frame.
    pub fn group(&self) -> wgpu::BindGroup {
        self.group.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Binds the AO proxies' buffer (`buffer`) and its depth (`depth`) for the receivers.
    pub fn set_ao(&self, device: &wgpu::Device, buffer: &wgpu::TextureView, depth: &wgpu::TextureView) {
        *self.ao.lock().unwrap_or_else(PoisonError::into_inner) = [buffer.clone(), depth.clone()];
        self.regroup(device);
    }

    /// The receivers' group anew, of the atlas and the AO proxies' buffers there are now.
    fn regroup(&self, device: &wgpu::Device) {
        let ao = self.ao.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let receivers = Receivers {
            layout: &self.layout,
            array: &self.array,
            compare: &self.compare,
            buffer: &self.buffer,
            atlas: &self.atlas(),
            lights: &self.lights,
            light_params: &self.light_params,
            ao_params: &self.ao_params,
            ao_gather: &self.ao_gather,
        };
        *self.group.lock().unwrap_or_else(PoisonError::into_inner) = receivers.group(device, &ao);
    }

    /// The buffer of the AO proxies' constants the receivers read ([`crate::aoproxy::Params`]).
    pub fn ao_params(&self) -> &wgpu::Buffer {
        &self.ao_params
    }

    /// A draw of this frame's depth prepass and its AO proxy objects.
    pub fn add_to_frame(&self, prepass: Option<Arc<dyn crate::DepthDraw>>, ao: &[crate::aoproxy::AoObject]) {
        let mut frame = self.frame.lock().unwrap_or_else(PoisonError::into_inner);
        frame.prepass.extend(prepass);
        frame.ao.extend_from_slice(ao);
    }

    /// A caster drawn in the map's shadow passes this frame if the map draws them: `taken` is set
    /// then (its own are not to be drawn). Before the frames' passes (in a draw's upload); its
    /// own prepare calls [`Shadows::drop_caster`] after.
    pub fn add_caster(&self, caster: Arc<dyn Caster>, taken: &Arc<AtomicBool>) {
        taken.store(false, Ordering::Relaxed);
        self.casters_of_frame.lock().unwrap_or_else(PoisonError::into_inner).push((caster, Arc::clone(taken)));
    }

    /// The caster `taken` marks is no longer this frame's (taken by the map's passes or not).
    pub fn drop_caster(&self, taken: &Arc<AtomicBool>) {
        self.casters_of_frame.lock().unwrap_or_else(PoisonError::into_inner).retain(|(_, t)| !Arc::ptr_eq(t, taken));
    }

    /// The frame's casters into cascade `k` drawn into `pass` (the map's pass of that cascade).
    pub fn cast_others(&self, k: usize, pass: &mut wgpu::RenderPass<'_>) {
        let Some((_, group)) = self.casters.get(k) else { return };
        for (caster, _) in self.casters_of_frame.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|(c, _)| c.casts_into(k)) {
            caster.cast(pass, group);
        }
    }

    /// The frame's casters into the lights' squares drawn into `pass`, set to square `k` (the
    /// map's atlas pass).
    pub fn cast_others_into_square(&self, k: usize, pass: &mut wgpu::RenderPass<'_>) {
        let Some((_, group)) = self.light_casters.get(k) else { return };
        for (caster, _) in self.casters_of_frame.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|(c, _)| c.casts_into_squares()) {
            caster.cast(pass, group);
        }
    }

    /// The map's passes have drawn the frame's casters: each is told, and none is kept.
    pub fn casters_taken(&self) {
        for (_, taken) in self.casters_of_frame.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
            taken.store(true, Ordering::Relaxed);
        }
    }

    /// This frame's depth prepass draws, AO proxy objects and refraction, taken for its frame
    /// passes.
    pub fn take_frame(&self) -> FrameWork {
        std::mem::take(&mut *self.frame.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The water's view of the frame at `size`, made at its first use or a new size.
    pub fn refraction(&self, device: &wgpu::Device, size: (u32, u32)) -> Arc<crate::refraction::Refraction> {
        let mut kept = self.refraction.lock().unwrap_or_else(PoisonError::into_inner);
        match kept.as_ref().filter(|r| r.size == size) {
            Some(r) => Arc::clone(r),
            None => {
                let r = Arc::new(crate::refraction::Refraction::new(device, size));
                *kept = Some(Arc::clone(&r));
                r
            }
        }
    }

    /// Water reads `r` this frame: its frame passes fill it.
    pub fn refract_frame(&self, r: &Arc<crate::refraction::Refraction>) {
        self.frame.lock().unwrap_or_else(PoisonError::into_inner).refraction = Some(Arc::clone(r));
    }

    /// This frame's post-processing constants, the auto exposure's settings for it to adapt by,
    /// and the colour correction volume the constants read (`None`: they read none, the last
    /// one stays bound). Each frame's own: a scene drawn after another (the main menu's after
    /// a level) must not grade its frame with the other's volume (a map without one has a
    /// white one).
    pub fn set_post(&self, post: &FramePost, auto: AutoExposure, lut: Option<&wgpu::TextureView>) {
        let mut state = self.post.lock().unwrap_or_else(PoisonError::into_inner);
        state.0 = *post;
        state.1 = auto;
        if let Some(lut) = lut {
            state.2 = lut.clone();
        }
    }

    /// The frame's post-processing constants, the auto exposure's settings and the colour
    /// correction volume.
    pub fn post(&self) -> (FramePost, AutoExposure, wgpu::TextureView) {
        self.post.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// This frame's cascades, as the buffer writes the renderer stages.
    pub fn upload(&self, cascades: &Cascades, write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {
        write(&self.buffer, 0, bytemuck::bytes_of(cascades));
        for ((buffer, _), view_proj) in self.casters.iter().zip(&cascades.view_proj) {
            write(buffer, 0, bytemuck::bytes_of(view_proj));
        }
    }

    /// This frame's lights (at most [`MAX_LIGHTS`]) and their atlas squares (at most
    /// [`MAX_SHADOWED`]; their rects already in the lights'), as the buffer writes the renderer
    /// stages.
    pub fn upload_lights(&self, rows: &[LightRow], tiles: &[Tile], write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {
        let rows = &rows[..rows.len().min(MAX_LIGHTS)];
        if !rows.is_empty() {
            write(&self.lights, 0, bytemuck::cast_slice(rows));
        }
        let texel = 1.0 / ATLAS as f32;
        write(&self.light_params, 0, bytemuck::bytes_of(&[rows.len() as f32, texel, texel, RECEIVER_BIAS]));
        let tiles = &tiles[..tiles.len().min(MAX_SHADOWED)];
        for ((buffer, _), tile) in self.light_casters.iter().zip(tiles) {
            write(buffer, 0, bytemuck::bytes_of(&tile.to_light.to_cols_array_2d()));
        }
        *self.tiles.lock().unwrap_or_else(PoisonError::into_inner) = tiles.to_vec();
    }

    /// This frame's atlas squares.
    pub fn tiles(&self) -> Vec<Tile> {
        self.tiles.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// A pass drawing into cascade `k` (cleared first with `clear`), its caster group bound at
    /// `group`.
    pub fn pass<'a>(&self, encoder: &'a mut wgpu::CommandEncoder, k: usize, clear: bool, group: u32) -> Option<wgpu::RenderPass<'a>> {
        let (view, (_, caster)) = (self.layers.get(k)?, self.casters.get(k)?);
        let mut pass = depth_pass(encoder, "cs2 sun shadow cascade", view, clear);
        pass.set_bind_group(group, caster, &[]);
        Some(pass)
    }

    /// A pass drawing into the light atlas, cleared first (the frame's first, before any
    /// square is drawn) or kept; each square drawn after [`Shadows::tile`]. One pass for all
    /// the squares: a pass each costs more than their draws.
    pub fn atlas_pass<'a>(&self, encoder: &'a mut wgpu::CommandEncoder, clear: bool) -> wgpu::RenderPass<'a> {
        depth_pass(encoder, "cs2 light shadow", &self.atlas(), clear)
    }

    /// `pass` (an [`Shadows::atlas_pass`]) set to draw into atlas square `k` of this frame
    /// (`tiles[k]`), its caster group bound at `group`; false: no such square.
    pub fn tile(&self, pass: &mut wgpu::RenderPass<'_>, tile: &Tile, k: usize, group: u32) -> bool {
        let Some((_, caster)) = self.light_casters.get(k) else { return false };
        let [x, y, side] = tile.square;
        pass.set_viewport(x as f32, y as f32, side as f32, side as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, side, side);
        pass.set_bind_group(group, caster, &[]);
        true
    }
}

/// What the receivers' group is made of but the AO proxies' buffers.
struct Receivers<'a> {
    layout: &'a wgpu::BindGroupLayout,
    array: &'a wgpu::TextureView,
    compare: &'a wgpu::Sampler,
    buffer: &'a wgpu::Buffer,
    atlas: &'a wgpu::TextureView,
    lights: &'a wgpu::Buffer,
    light_params: &'a wgpu::Buffer,
    ao_params: &'a wgpu::Buffer,
    ao_gather: &'a wgpu::Sampler,
}

impl Receivers<'_> {
    fn group(&self, device: &wgpu::Device, [ao_buffer, ao_depth]: &[wgpu::TextureView; 2]) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 shadows"),
            layout: self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(self.array) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(self.compare) },
                wgpu::BindGroupEntry { binding: 2, resource: self.buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(self.atlas) },
                wgpu::BindGroupEntry { binding: 4, resource: self.lights.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: self.light_params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(ao_buffer) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(ao_depth) },
                wgpu::BindGroupEntry { binding: 8, resource: self.ao_params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::Sampler(self.ao_gather) },
            ],
        })
    }
}

fn depth_texture(device: &wgpu::Device, label: &str, (width, height, layers): (u32, u32, u32)) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: layers },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

/// A shadow atlas for the lights, `side` texels a side.
fn atlas(device: &wgpu::Device, side: u32) -> wgpu::TextureView {
    depth_texture(device, "cs2 light shadow atlas", (side, side, 1)).create_view(&Default::default())
}

fn depth_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, label: &str, view: &wgpu::TextureView, clear: bool) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations { load: if clear { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load }, store: wgpu::StoreOp::Store }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// The depth state of a pass drawing into the shadow maps: CS2's shadow depth bias
/// (`sc_shadow_depth_bias` 256, `sc_shadow_slopescale_depth_bias` 2.13, unclamped).
pub fn caster_depth() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: FORMAT,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::LessEqual),
        stencil: Default::default(),
        bias: wgpu::DepthBiasState { constant: 256, slope_scale: 2.13, clamp: 0.0 },
    }
}
