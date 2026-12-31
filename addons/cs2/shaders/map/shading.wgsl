// What CS2's map shaders share (the highest preset's shader quality, from their compiled
// programs): the frame's constants and baked lighting, the vertex placement, the tangent frame,
// csgo_lightmappedgeneric's lighting (the baked light with its directions, the bicubic baked
// shadows, the probe volumes, the sun and the per-pixel lights with GGX highlights, the
// environment maps through the BRDF lookup normalized to the baked light, the AO proxies) and
// the fogs. Each shader's module (`map.wgsl`, …) puts its surface through `shade`.

struct Frame {
    view_proj: mat4x4<f32>,
    // xyz: the eye; w: the time.
    eye: vec4<f32>,
    // xyz: towards the sun; w: its baked shadow channel (negative: none).
    sun_dir: vec4<f32>,
    // rgb: its light (linear).
    sun_color: vec4<f32>,
    // The light around where no probe volume reaches: dot(row, (n, 1)) per channel.
    ambient: array<vec4<f32>, 3>,
    // xy: the lightmap UVs' scale; z: the probe volumes; w: a GoldSrc map's light style 0 in the
    // lightmaps' light (`style_lit`; 1 as baked).
    counts: vec4<f32>,
    // CS2's cubemap fog (its view constants): [−start / span, 1 / span, the mip's fade with the
    // fog, falloff exponent] [height offset, height scale, height exponent, the sky's last mip]
    // [nearest distance², height limit, height sign, most opacity] [its sky's brightness, on,
    // the sky's own as water mirrors it, 0]
    fog: array<vec4<f32>, 4>,
    // The water's mirror: [its height, 1 drawing the mirrored map (what is under the water
    // dropped, the light left linear), 1 with the reflection drawn this frame, 0].
    mirror: vec4<f32>,
    // [1 / the target's width, 1 / its height, 0, 0]
    screen: vec4<f32>,
    // [the lightmaps' size, the size above which the baked shadows are read bicubically, 1 with
    // directional lightmaps, the sun's least roughness]
    lighting: vec4<f32>,
    // [the environment maps' normalization limit over roughness: slope, offset; the cubes' mip
    // at roughness 1; the environment maps]
    env: vec4<f32>,
    // CS2's gradient fog (its view constants): [distance offset, height offset, distance scale,
    // height scale] [distance exponent, height exponent, 0, 0] [its colour, most opacity]
    // [nearest distance², height limit, height sign, 0]
    gradient_fog: array<vec4<f32>, 4>,
    // client.dll's per-view constants for wet surfaces (view attributes, their defaults without
    // weather): [rain, ripples, the ripples' turn, wetness]
    weather: vec4<f32>,
    // [the wetness's drying (0), `r_csgo_microshadowing`, the engine's dynamic lights, 0]
    view: vec4<f32>,
    // The world's wind (client.dll's per-view csgo constants +272, +288.x): xyz towards, w its
    // strength.
    wind: vec4<f32>,
    // Clip space → the world (the view's inverse); the view's forward and up (xyz).
    to_world: mat4x4<f32>,
    forward: vec4<f32>,
    up: vec4<f32>,
    // [the least cable radius per unit ahead of the eye (client.dll's per-view csgo constants
    // +628), 0, 0, 0]
    cables: vec4<f32>,
}

// A light probe volume: world → its box's space (rows), the box, the edge fade, and where its
// probes sit in the atlas (normalized box → atlas, per axis scale and offset, z one direction's
// slice deep).
struct Volume {
    to_local: array<vec4<f32>, 3>,
    mins: vec4<f32>,
    maxs: vec4<f32>,
    // xyz: 1 / the edge fade distances.
    fade: vec4<f32>,
    // world → normalized box (rows).
    to_box: array<vec4<f32>, 3>,
    scale: vec4<f32>,
    offset: vec4<f32>,
    // xyz: the half-probe inset (normalized); w: unused.
    inset: vec4<f32>,
}

// An environment map as the light binner hands it over: world → its space (rows), its box
// (w of mins: its cube's slice), its edge fades, its origin (w: 1 a sphere, + 2 turned), its
// tint and its normalization.
struct EnvMap {
    to_local: array<vec4<f32>, 3>,
    mins: vec4<f32>,
    maxs: vec4<f32>,
    fade: vec4<f32>,
    origin: vec4<f32>,
    tint: vec4<f32>,
    normalization: vec4<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> volumes: array<Volume>;
@group(0) @binding(2) var irradiance: texture_2d<f32>;
@group(0) @binding(3) var baked_shadows: texture_2d<f32>;
@group(0) @binding(4) var probes: texture_3d<f32>;
@group(0) @binding(5) var probe_shadows: texture_3d<f32>;
@group(0) @binding(6) var directional: texture_2d<f32>;
@group(0) @binding(7) var clamp_linear: sampler;
@group(0) @binding(8) var fog_sky: texture_cube<f32>;
@group(0) @binding(9) var reflection: texture_2d<f32>;
@group(0) @binding(10) var brdf_lut: texture_2d<f32>;
@group(0) @binding(11) var cubes: texture_cube_array<f32>;
@group(0) @binding(12) var<storage, read> env_maps: array<EnvMap>;
// The per-view water waves (`materials/dev/water_waves.vtex`): puddles' ripples and rain.
@group(0) @binding(13) var water_waves: texture_2d<f32>;
// csgo_foliage's wind noise (its `g_tNoiseMap`) and the trilinear wrap sampler its vertex
// program reads it with.
@group(0) @binding(14) var foliage_noise: texture_3d<f32>;
@group(0) @binding(15) var trilinear_wrap: sampler;

// A dynamic light of a GoldSrc map's engine (`dlights.rs`'s `DynamicLight`): xyz where, w how
// far it reaches; the level (`LightCurve`) of each unit of its reach, w the least it shows.
struct DynamicLight {
    origin: vec4<f32>,
    color: vec4<f32>,
}

// The frame's (`frame.view.z` of them), with `LightCurve`'s white.
struct DynamicLights {
    white: vec4<f32>,
    lights: array<DynamicLight, 32>,
}

@group(0) @binding(16) var<uniform> dynamic_lights: DynamicLights;

// The sky's light at each pixel (drawn by CS2's sky shader before the frame's pass).
@group(3) @binding(0) var sky_light: texture_2d<f32>;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    @location(6) row0: vec4<f32>,
    @location(7) row1: vec4<f32>,
    @location(8) row2: vec4<f32>,
    @location(9) tint: vec4<f32>,
    @location(10) env: u32,
    @location(11) uv2: vec2<f32>,
    @location(12) vcolor: vec4<f32>,
    // How far the instance's scrolling surfaces' textures have moved (uv2.x: the U for each
    // unit of it).
    @location(13) scroll: f32,
    // How much nearer than it is the instance is drawn (clip space z).
    @location(14) lift: f32,
}

// Each module declares its own `VertexOut` (its own varyings), with at least these, which the
// code here reads and `placed` fills: `@builtin(position) clip`, `world`, `normal` and `tangent`
// (the frame in the world), `lightmap` (centroid), `paint`, `color` (centroid), `normal_c` (the
// normal at the samples' centroid, read where the other overshoots under MSAA),
// `lightmap_hash` (centroid: a hash of the vertex's lightmap UV, equal across a triangle only
// where its UVs are) and `env` (flat: its environment map, none blending those the pixel is in).

// The instance's model → world (its rows in the vertex).
fn to_world(v: VertexIn) -> mat4x4<f32> {
    return mat4x4<f32>(
        vec4(v.row0.x, v.row1.x, v.row2.x, 0.0),
        vec4(v.row0.y, v.row1.y, v.row2.y, 0.0),
        vec4(v.row0.z, v.row1.z, v.row2.z, 0.0),
        vec4(v.row0.w, v.row1.w, v.row2.w, 1.0),
    );
}

// A vertex at `world` as the shaders' vertex programs place it: its frame in the world, its
// lightmap UV and the hash of it (each UV's bits xorshifted to a float in 0..65535), its
// environment map and paint.
fn placed(v: VertexIn, m: mat4x4<f32>, world: vec3<f32>) -> VertexOut {
    var out: VertexOut;
    out.clip = frame.view_proj * vec4(world, 1.0);
    out.clip.z -= v.lift;
    out.world = world;
    out.normal = normalize((m * vec4(v.normal, 0.0)).xyz);
    out.normal_c = out.normal;
    out.tangent = vec4(normalize((m * vec4(v.tangent.xyz, 0.0)).xyz), v.tangent.w);
    out.lightmap = v.lightmap * frame.counts.xy;
    let bits = bitcast<vec2<u32>>(v.lightmap);
    let a = bits ^ (bits << vec2(13u));
    let b = a ^ (a >> vec2(17u));
    out.lightmap_hash = (bitcast<vec2<f32>>(vec2(0x3F800000u) | ((b ^ (b << vec2(5u))) >> vec2(9u))) - 1.0) * 65535.0;
    out.env = v.env;
    out.paint = v.paint;
    return out;
}

// The 3D skybox's objects (scaled out around the map): drawn behind all else of the map, their
// depth squeezed into the far end of the range (never clipped by the far plane).
fn skyboxed(v: VertexOut) -> VertexOut {
    var out = v;
    let z = clamp(out.clip.z / out.clip.w, 0.0, 1.0);
    out.clip.z = (0.999 + 0.0009 * z) * out.clip.w;
    return out;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

// A normal map's octahedral RG (csgo's `NormalRoughness`) in tangent space.
fn decode_normal(rg: vec2<f32>) -> vec3<f32> {
    let a = rg.x + rg.y - 1.0039216;
    let b = rg.x - rg.y;
    return normalize(vec3(a, b, 1.0 - abs(a) - abs(b)));
}

// The light around a point from the probe volumes covering it (CS2's ambient cube: six
// directions' slices, weighted by the normal's squares), blended across their edges, and their
// baked shadows; the light around the map where none reaches.
struct Probed {
    light: vec3<f32>,
    shadows: vec4<f32>,
}

fn probe_light(p: vec3<f32>, n: vec3<f32>) -> Probed {
    var light = vec3(0.0);
    var shadows = vec4(0.0);
    var weight = 0.0;
    let count = u32(frame.counts.z);
    for (var i = 0u; i < count; i++) {
        let v = volumes[i];
        let local = vec3(dot(v.to_local[0], vec4(p, 1.0)), dot(v.to_local[1], vec4(p, 1.0)), dot(v.to_local[2], vec4(p, 1.0)));
        let a = clamp((local - v.mins.xyz) * v.fade.xyz, vec3(0.0), vec3(1.0));
        let b = clamp((v.maxs.xyz - local) * v.fade.xyz, vec3(0.0), vec3(1.0));
        let edge = min(min(a.x, min(a.y, a.z)), min(b.x, min(b.y, b.z)));
        if edge <= 0.0 {
            continue;
        }
        let share = edge * edge * (3.0 - 2.0 * edge) * (1.0 - weight);
        let boxed = vec3(dot(v.to_box[0], vec4(p, 1.0)), dot(v.to_box[1], vec4(p, 1.0)), dot(v.to_box[2], vec4(p, 1.0)));
        let inside = clamp(boxed, v.inset.xyz, vec3(1.0) - v.inset.xyz);
        var at = inside * v.scale.xyz + v.offset.xyz;
        at.z = at.z / 6.0;
        let slices = select(vec3(0.0, 1.0, 2.0), vec3(3.0, 4.0, 5.0), n <= vec3(0.0)) / 6.0;
        let n2 = n * n;
        let cube = textureSampleLevel(probes, clamp_linear, at + vec3(0.0, 0.0, slices.x), 0.0).rgb * n2.x
            + textureSampleLevel(probes, clamp_linear, at + vec3(0.0, 0.0, slices.y), 0.0).rgb * n2.y
            + textureSampleLevel(probes, clamp_linear, at + vec3(0.0, 0.0, slices.z), 0.0).rgb * n2.z;
        light += cube * share;
        shadows += textureSampleLevel(probe_shadows, clamp_linear, clamp(boxed, vec3(0.0), vec3(1.0)) * v.scale.xyz + v.offset.xyz, 0.0) * share;
        weight += share;
        if weight > 0.99 {
            break;
        }
    }
    if weight < 0.99 {
        let n1 = vec4(n, 1.0);
        light += vec3(dot(frame.ambient[0], n1), dot(frame.ambient[1], n1), dot(frame.ambient[2], n1)) * (1.0 - weight);
    }
    return Probed(light, shadows);
}

// The probe volumes' ambient cube at a point as csgo_foliage's transmissive programs read it:
// the six directions' light (+x, +y, +z, −x, −y, −z) blended across the volumes' edges, where
// none reaches each direction's light around the map; and the baked shadows.
struct Cube {
    faces: array<vec3<f32>, 6>,
    shadows: vec4<f32>,
}

fn probe_cube(p: vec3<f32>) -> Cube {
    var c: Cube;
    var weight = 0.0;
    let count = u32(frame.counts.z);
    for (var i = 0u; i < count; i++) {
        let v = volumes[i];
        let local = vec3(dot(v.to_local[0], vec4(p, 1.0)), dot(v.to_local[1], vec4(p, 1.0)), dot(v.to_local[2], vec4(p, 1.0)));
        let a = clamp((local - v.mins.xyz) * v.fade.xyz, vec3(0.0), vec3(1.0));
        let b = clamp((v.maxs.xyz - local) * v.fade.xyz, vec3(0.0), vec3(1.0));
        let edge = min(min(a.x, min(a.y, a.z)), min(b.x, min(b.y, b.z)));
        if edge <= 0.0 {
            continue;
        }
        let share = edge * edge * (3.0 - 2.0 * edge) * (1.0 - weight);
        let boxed = vec3(dot(v.to_box[0], vec4(p, 1.0)), dot(v.to_box[1], vec4(p, 1.0)), dot(v.to_box[2], vec4(p, 1.0)));
        let inside = clamp(boxed, v.inset.xyz, vec3(1.0) - v.inset.xyz);
        var at = inside * v.scale.xyz + v.offset.xyz;
        at.z = at.z / 6.0;
        for (var k = 0; k < 6; k++) {
            c.faces[k] += textureSampleLevel(probes, clamp_linear, at + vec3(0.0, 0.0, f32(k) / 6.0), 0.0).rgb * share;
        }
        c.shadows += textureSampleLevel(probe_shadows, clamp_linear, clamp(boxed, vec3(0.0), vec3(1.0)) * v.scale.xyz + v.offset.xyz, 0.0) * share;
        weight += share;
        if weight > 0.99 {
            break;
        }
    }
    if weight < 0.99 {
        for (var k = 0; k < 6; k++) {
            let d = vec4(vec3(f32(k % 3 == 0), f32(k % 3 == 1), f32(k % 3 == 2)) * select(1.0, -1.0, k > 2), 1.0);
            c.faces[k] += vec3(dot(frame.ambient[0], d), dot(frame.ambient[1], d), dot(frame.ambient[2], d)) * (1.0 - weight);
        }
    }
    return c;
}

// The cube's light along `n`: each direction's by the normal's square on its side.
fn cube_light(c: Cube, n: vec3<f32>) -> vec3<f32> {
    let pos = step(-n, vec3(0.0)) * n * n;
    let neg = step(n, vec3(0.0)) * n * n;
    return c.faces[0] * pos.x + c.faces[1] * pos.y + c.faces[2] * pos.z + c.faces[3] * neg.x + c.faces[4] * neg.y + c.faces[5] * neg.z;
}

// One channel of a baked shadow texel, 1 lit.
fn baked_visibility(texel: vec4<f32>, channel: f32) -> f32 {
    if channel < 0.0 {
        return 1.0;
    }
    let mask = vec4(f32(channel == 0.0), f32(channel == 1.0), f32(channel == 2.0), f32(channel == 3.0));
    return 1.0 - dot(texel, mask);
}

// The highlight of light arriving from `l` (its colour and n·l applied by the caller; `nl` the
// diffuse normal's): Schlick's Fresnel, the GGX distribution (without its 1/π) squared over
// Smith's visibility with k = (r + 1)² / 8.
fn ggx_highlight(n: vec3<f32>, nl: f32, l: vec3<f32>, v: vec3<f32>, f0: vec3<f32>, r: f32) -> vec3<f32> {
    let h = normalize(l + v);
    let nh = dot(h, n);
    let r2 = r * r;
    let d = r2 / (nh * nh * (r2 * r2 - 1.0) + 1.0);
    let k = (r + 1.0) * (r + 1.0) * 0.125;
    let nv = max(0.0, dot(n, v));
    let fresnel = f0 + (vec3(1.0) - f0) * pow(max(1e-6, 1.0 - max(0.0, dot(l, h))), 5.0);
    return fresnel * (d * d / (4.0 * (nl * (1.0 - k) + k) * (nv * (1.0 - k) + k)));
}

struct Lit {
    diffuse: vec3<f32>,
    specular: vec3<f32>,
    // The light passing through to the back (csgo_foliage's transmission).
    transmitted: vec3<f32>,
}

// How a surface takes direct light: its normal and its highlights' (a puddle's, a glint's), the
// eye, the reflectance, the highlights' roughness, whether it has them; csgo_environment's wet
// sheen (0 none) and microshadowing (its occlusion; negative: none); the normal light passes
// through to the back along (csgo_foliage's: its vertex normal turned round; 0 none).
struct Brdf {
    n: vec3<f32>,
    spec_n: vec3<f32>,
    v: vec3<f32>,
    f0: vec3<f32>,
    rough: f32,
    highlights: bool,
    sheen: f32,
    microshadow: f32,
    back: vec3<f32>,
}

// A light of unit colour arriving from `l` (its least roughness `least`): diffuse by n·l (the
// wet sheen wrapping it toward the puddle's normal), the highlight; both microshadowed (n·l over
// the occlusion's openness, eased).
fn direct(b: Brdf, l: vec3<f32>, least: f32) -> Lit {
    let nl = max(0.0, dot(b.n, l));
    var diffuse = vec3(nl);
    if b.sheen > 0.0 {
        let sl = dot(b.spec_n, l);
        let k = clamp(b.sheen, 0.0, 1.0);
        let wrapped = ((0.5 + nl * 0.5) + pow(1.0 - clamp(sl, 0.0, 1.0), 4.0)) * clamp((sl + 0.2) * 4.0, 0.0, 1.0) * clamp(mix(dot(mix(b.n, b.spec_n, vec3(10.0)), l), 1.0, k), 0.0, 1.0);
        diffuse = mix(diffuse, vec3(wrapped), vec3(k));
    }
    var specular = vec3(0.0);
    if b.highlights {
        specular = ggx_highlight(b.spec_n, nl, l, b.v, b.f0, max(b.rough, least)) * nl;
    }
    if b.microshadow >= 0.0 {
        let m = smoothstep(0.0, 1.0, clamp(dot(b.n, l) / sqrt(max(1.0 - b.microshadow, 1e-5)), 0.0, 1.0));
        diffuse *= m;
        specular *= m;
    }
    return Lit(diffuse, specular, vec3(0.0));
}

// The per-pixel lights at `p` (the shaders' loop at quality 1): each's box and bounds, its
// skirts and distance fade eased, the inverse-square falloff from where it starts, the angle
// fade off the nearest point of its tube, the baked shadow, the window's soft or rounded edges,
// its shadow in the atlas; its light taken as `b` takes it (roughness at least the light's).
fn lights_at(p: vec3<f32>, brdf: Brdf, shadow_texel: vec4<f32>) -> Lit {
    var out = Lit(vec3(0.0), vec3(0.0), vec3(0.0));
    let count = u32(light_params.x);
    let p1 = vec4(p, 1.0);
    for (var i = 0u; i < count; i++) {
        let l = lights[i];
        let h = vec4(dot(l.to_light[0], p1), dot(l.to_light[1], p1), dot(l.to_light[2], p1), dot(l.to_light[3], p1));
        let q = h.xyz / h.w;
        if !(all(q > vec3(-1.0, -1.0, 0.0)) && all(q < vec3(1.0))) {
            continue;
        }
        let b = vec3(dot(l.bounds[0], p1), dot(l.bounds[1], p1), dot(l.bounds[2], p1));
        if any(abs(b) > vec3(1.0)) {
            continue;
        }
        var fade = 1.0;
        if l.fades.z > 0.0 {
            fade = smoothstep(0.0, 1.0, q.z * l.fades.z);
        }
        if l.fades.w > 0.0 {
            fade *= smoothstep(0.0, 1.0, (1.0 - q.z) * l.fades.w);
        }
        var to: vec3<f32>;
        if l.position.w != 0.0 {
            let d = l.position.xyz - p;
            let d2 = dot(d, d);
            let dist = sqrt(d2);
            let line = l.line.xyz;
            let a = d - line;
            let e = (d + line) - a;
            let t = dot(-a, e);
            var near = a;
            if t > 0.0 {
                near = a + e * min(1.0, t / dot(e, e));
            }
            to = d / dist;
            fade *= l.position.w / max(d2, l.position.w) * smoothstep(0.0, 1.0, l.fades.x + l.fades.y * dist) * clamp(l.angle.x + l.angle.y * dot(l.axis.xyz, normalize(near)), 0.0, 1.0);
        } else {
            to = l.position.xyz;
        }
        var c = l.color.rgb * (1.0 - dot(shadow_texel, l.shadow_mask)) * fade;
        let w = abs(q.xy);
        var window: f32;
        if l.window.z == 0.0 {
            window = smoothstep(1.0, l.window.x, w.x) * smoothstep(1.0, l.window.y, w.y);
        } else {
            let e = 2.0 / l.window.z;
            let s = -0.5 * l.window.z;
            let inner = l.window.x * l.window.y * pow(max(pow(l.window.y * w.x, e) + pow(l.window.x * w.y, e), 1.1754944e-38), s);
            let outer = pow(max(pow(w.x, e) + pow(w.y, e), 1.1754944e-38), s);
            if inner < outer {
                window = smoothstep(outer, inner, 1.0);
            } else {
                window = f32(outer > 1.0);
            }
        }
        c *= window * light_shadow(l, q);
        let lit = direct(brdf, to, l.window.w);
        out.diffuse += lit.diffuse * c;
        out.specular += lit.specular * c;
        out.transmitted += max(0.0, dot(brdf.back, to)) * c;
    }
    return out;
}

// How far (units) a light on a surface, or behind it, is lifted off it for the surface's relief
// to stand out in its light, and how far behind it a light still shows on it (the engine's
// lights light both sides of a wall) [INFERENCE: both chosen by eye, as is how strongly the
// relief shows below].
const DYNAMIC_LIFT: f32 = 32.0;
const DYNAMIC_BEHIND: f32 = 16.0;

// What the engine's dynamic lights add at `p` of a surface (its vertex normal `vn`, its shading
// one `n`) where `there` is the light on it: each reaches as in `R_AddDynamicLights` (its radius
// less how far the surface's plane is from it and how far along the plane `p` is), the surface's
// relief facing it more or less; their levels summed with the light there as the engine sums
// them (`LightCurve::added`).
fn dynamic_light(p: vec3<f32>, vn: vec3<f32>, n: vec3<f32>, there: vec3<f32>) -> vec3<f32> {
    let count = u32(frame.view.z);
    if count == 0u {
        return vec3(0.0);
    }
    var level = vec3(0.0);
    for (var i = 0u; i < count; i++) {
        let l = dynamic_lights.lights[i];
        let to = l.origin.xyz - p;
        let off = dot(to, vn);
        let reach = l.origin.w - abs(off) - length(to - vn * off);
        if reach <= l.color.w || off <= -DYNAMIC_BEHIND {
            continue;
        }
        let towards = normalize(to + vn * max(DYNAMIC_LIFT - off, 0.0));
        let relief = clamp(dot(n, towards) / max(dot(vn, towards), 0.2), 0.0, 2.0);
        level += l.color.rgb * (reach * relief * smoothstep(-DYNAMIC_BEHIND, 0.0, off));
    }
    if all(level == vec3(0.0)) {
        return vec3(0.0);
    }
    let white = dynamic_lights.white.rgb;
    return max(curve_light(curve_level(there / white) + level) * white - there, vec3(0.0));
}

// A point or direction in environment map `e`'s own space.
fn env_point(e: EnvMap, p: vec4<f32>) -> vec3<f32> {
    return vec3(dot(e.to_local[0], p), dot(e.to_local[1], p), dot(e.to_local[2], p));
}

// Where along `d` from `q` the ray leaves the box (`mins`, `maxs`): the box-projected lookup.
fn box_exit(q: vec3<f32>, d: vec3<f32>, mins: vec3<f32>, maxs: vec3<f32>) -> vec3<f32> {
    let t = max((maxs - q) / d, (mins - q) / d);
    return q + d * abs(min(t.x, min(t.y, t.z)));
}

struct Environment {
    light: vec3<f32>,
    normalization: vec4<f32>,
}

// The environment's light reflected at `p` (normal `n`, towards the eye `v`, roughness `r`):
// with an environment map bound to the object (`D_SPECULAR_CUBE_MAP_STATIC`), its cube along the
// reflection bent toward the normal as the surface roughens, box-projected from `p` drawn toward
// the box's centre as it roughens, then toward the normal by the roughness's root; else the
// maps `p` is in blended in the binner's order, each faded at its edges and box-projected along
// the bent reflection in its own space, toward that by the roughness; the cubes' mip by the
// roughness's root, each tinted; with their normalizations.
fn environment(p: vec3<f32>, n: vec3<f32>, v: vec3<f32>, r: f32, bound: u32) -> Environment {
    let r2 = r * r;
    let k = clamp(1.0 - r2, 0.0, 1.0);
    let bent = mix(n, reflect(-v, n), vec3(k * (sqrt(k) + r2)));
    let lod = frame.env.z * sqrt(r);
    if bound != 0xFFFFFFFFu {
        let e = env_maps[bound];
        var d = bent;
        var q = p - e.origin.xyz;
        if (u32(e.origin.w) & 2u) != 0u {
            d = env_point(e, vec4(bent, 0.0));
            q = env_point(e, vec4(p, 1.0));
        }
        let dir = mix(box_exit(q * (1.0 - r2), d, e.mins.xyz, e.maxs.xyz), n, vec3(sqrt(r)));
        let light = textureSampleLevel(cubes, clamp_linear, dir, i32(e.mins.w), lod).rgb * e.tint.rgb;
        return Environment(light, e.normalization);
    }
    let reflected = normalize(bent);
    var light = vec3(0.0);
    var normalization = vec4(0.0);
    var total = 0.01;
    for (var i = 0u; i < u32(frame.env.w); i++) {
        let e = env_maps[i];
        let q = env_point(e, vec4(p, 1.0));
        let a = clamp((q - e.mins.xyz) * e.fade.xyz, vec3(0.0), vec3(1.0));
        let b = clamp((e.maxs.xyz - q) * e.fade.xyz, vec3(0.0), vec3(1.0));
        let f = min(min(a.x, min(a.y, a.z)), min(b.x, min(b.y, b.z)));
        if f == 0.0 {
            continue;
        }
        let d = env_point(e, vec4(reflected, 0.0));
        let dir = mix(box_exit(q, d, e.mins.xyz, e.maxs.xyz), d, vec3(r));
        let w = f * f * (3.0 - 2.0 * f) * (1.0 - total);
        light += textureSampleLevel(cubes, clamp_linear, dir, i32(e.mins.w), lod).rgb * e.tint.rgb * w;
        normalization += e.normalization * w;
        total += w;
        if total > 0.99 {
            break;
        }
    }
    return Environment(light / total, normalization / total);
}

// CS2's fogs over a surface's light at `world` (csgo_lightmappedgeneric's order): the gradient
// fog's colour by distance and height, then the cubemap fog.
fn fogged(light: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let g = frame.gradient_fog;
    let d = world - frame.eye.xyz;
    var out = light;
    if dot(d, d) > g[3].x && world.z * g[3].z < g[3].y {
        let t = clamp(g[0].xy + g[0].zw * vec2(length(d), world.z), vec2(0.0), vec2(1.0));
        let amount = pow(t.x, g[1].x) * pow(t.y, g[1].y) * g[2].w;
        out = mix(out, g[2].rgb, vec3(amount));
    }
    return cubemap_fog(out, world);
}

// CS2's cubemap fog over a surface's light at `world`: the sky's light along the view, blurred
// down its mips as the fog thins, by distance and height.
fn cubemap_fog(light: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let f0 = frame.fog[0];
    let f1 = frame.fog[1];
    let f2 = frame.fog[2];
    let f3 = frame.fog[3];
    let d = world - frame.eye.xyz;
    if f3.y == 0.0 || dot(d, d) <= f2.x || f2.z * world.z >= f2.y {
        return light;
    }
    let amount = clamp(pow(max(0.0, length(d) * f0.y + f0.x), f0.w), 0.0, 1.0) * clamp(pow(max(0.0, world.z * f1.y + f1.x), f1.z), 0.0, 1.0);
    let opacity = amount * f2.w;
    let sky = textureSampleLevel(fog_sky, clamp_linear, normalize(d), f1.w * clamp(1.0 - amount * f0.z, 0.0, 1.0)).rgb * f3.x;
    return mix(light, sky, vec3(opacity));
}

// The share of an additive surface's light CS2's fogs leave (csgo_complex's S_ADDITIVE_BLEND: its
// opacity by the gradient fog's and the cubemap fog's amounts, without their near and height
// limits).
fn fog_left(world: vec3<f32>) -> f32 {
    let d = world - frame.eye.xyz;
    var left = 1.0;
    let g = frame.gradient_fog;
    if g[2].w > 0.0 {
        let t = clamp(g[0].xy + g[0].zw * vec2(length(d), world.z), vec2(0.0), vec2(1.0));
        left *= 1.0 - pow(t.x, g[1].x) * pow(t.y, g[1].y) * g[2].w;
    }
    let f = frame.fog;
    if f[3].y != 0.0 {
        let amount = clamp(pow(max(0.0, length(d) * f[0].y + f[0].x), f[0].w), 0.0, 1.0) * clamp(pow(max(0.0, world.z * f[1].y + f[1].x), f[1].z), 0.0, 1.0);
        left *= 1.0 - clamp(amount, 0.0, 1.0) * f[2].w;
    }
    return left;
}

// csgo_lightmappedgeneric's baked light: the irradiance; with directional lightmaps, the share
// of it arriving along their direction (its tilt flattened where the surface curves sharply
// for how far it moves across the screen) re-lit by the normal map in the tangent frame, the
// rest (`r_directional_lightmaps`: none) as it is. With which way the AO proxies weigh their
// lights: the direction in the world (else against the vertex normal).
struct Lightmapped {
    light: vec3<f32>,
    towards: vec3<f32>,
}

fn lightmap_light(in: VertexOut, flip: bool, front: bool, vn: vec3<f32>, tn: vec3<f32>) -> Lightmapped {
    let b = baked_light(in.lightmap, vn, in.world, tn);
    if frame.lighting.z < 0.5 {
        return Lightmapped(b.light, -vn);
    }
    let towards = normalize(in.tangent.xyz * b.dir.x + frame_bitangent(in, flip, front) * b.dir.y + vn * b.dir.z);
    return Lightmapped(b.light, towards);
}

// The baked light at lightmap `uv` (at `world`, of vertex normal `vn`, tangent normal `tn`), and
// with directional lightmaps the direction it arrives along in the tangent frame.
struct Baked {
    light: vec3<f32>,
    dir: vec3<f32>,
}

// The baked light `light` at lightmap `uv` of a surface facing `n` under the map's light style 0
// (`frame.counts.w`): up to its normal, that share of it; past it, the style's value, which
// brightens it as the engine does the light on the surface with its sun, up to white.
fn style_lit(light: vec3<f32>, uv: vec2<f32>, n: vec3<f32>) -> vec3<f32> {
    let value = frame.counts.w;
    if value <= 1.0 {
        return light * value;
    }
    let reached = baked_visibility(textureSampleLevel(baked_shadows, clamp_linear, uv, 0.0), frame.sun_dir.w);
    let sun = frame.sun_color.rgb * (max(dot(n, frame.sun_dir.xyz), 0.0) * reached);
    let level = curve_level((light + sun) / dynamic_lights.white.rgb);
    return light * (curve_light(level * value) + 1e-6) / (curve_light(level) + 1e-6);
}

fn baked_light(uv: vec2<f32>, vn: vec3<f32>, world: vec3<f32>, tn: vec3<f32>) -> Baked {
    let irr = style_lit(textureSample(irradiance, clamp_linear, uv).rgb, uv, vn);
    if frame.lighting.z < 0.5 {
        return Baked(irr, vec3(0.0, 0.0, 1.0));
    }
    let d = textureSample(directional, clamp_linear, uv);
    var xy = d.xy * 2.0 - 1.0;
    xy *= 0.99619085 / max(0.99619085, length(xy));
    let z = sqrt(1.0 - dot(xy, xy));
    let curving = smoothstep(0.1, 0.01, length(fwidth(vn)) / length(fwidth(world)));
    let dir = normalize(vec3(xy, z * mix(1.0, mix(0.1, 2.0, clamp((1.0 - z) * 1.5, 0.0, 1.0)), curving * 0.8)));
    let flat = irr * clamp(d.z, 0.0, 1.0);
    return Baked(flat + (irr - flat) / dir.z * max(0.0, dot(dir, tn)), dir);
}

// The baked shadows' texel at the fragment: bicubic (four bilinear taps, half a texel early as
// CS2 has them) where the lightmaps are larger than the minimum spec's and the triangle's
// lightmap UVs differ (their hashes do), else bilinear.
fn baked_shadow_texel(in: VertexOut) -> vec4<f32> {
    return baked_shadow_texel_at(in.lightmap, in.lightmap_hash);
}

// The baked shadows' texel at lightmap `uv` (the triangle's lightmap UV hash `hash`).
fn baked_shadow_texel_at(uv: vec2<f32>, hash: vec2<f32>) -> vec4<f32> {
    let dx = dpdx(uv);
    let dy = dpdy(uv);
    let spread = fwidth(hash);
    if frame.lighting.x <= frame.lighting.y || min(spread.x, spread.y) <= 0.1 {
        return textureSampleGrad(baked_shadows, clamp_linear, uv, dx, dy);
    }
    let size = vec2<f32>(textureDimensions(baked_shadows));
    let texel = 1.0 / size;
    let st = uv * size - 0.5;
    let i = floor(st);
    let f = fract(st);
    let f2 = f * f;
    let f3 = f2 * f;
    let w1 = (f3 * 3.0 - f2 * 6.0 + 4.0) / 6.0;
    let w3 = f3 / 6.0;
    let g0 = (-f3 + (f2 - f) * 3.0 + 1.0) / 6.0 + w1;
    let g1 = ((f2 - f3 + f) * 3.0 + 1.0) / 6.0 + w3;
    let h0 = w1 / g0 - 1.0;
    let h1 = w3 / g1 + 1.0;
    let t00 = textureSampleGrad(baked_shadows, clamp_linear, (i + vec2(h0.x, h0.y) - 0.5) * texel, dx, dy);
    let t10 = textureSampleGrad(baked_shadows, clamp_linear, (i + vec2(h1.x, h0.y) - 0.5) * texel, dx, dy);
    let t01 = textureSampleGrad(baked_shadows, clamp_linear, (i + vec2(h0.x, h1.y) - 0.5) * texel, dx, dy);
    let t11 = textureSampleGrad(baked_shadows, clamp_linear, (i + vec2(h1.x, h1.y) - 0.5) * texel, dx, dy);
    return t00 * g0.x * g0.y + t10 * g1.x * g0.y + t01 * g0.x * g1.y + t11 * g1.x * g1.y;
}

// The tangent frame as csgo_lightmappedgeneric reads it. `flip`: the material lights a back
// face with its normal turned round (`g_bRenderBackfaceNormals` without
// `g_bDontFlipBackfaceNormals`).
fn flips(flip: bool, front: bool) -> bool {
    return flip && !front;
}

// A normal map's normal in the frame: its Y down the bitangent (as stored but on a flipped back
// face).
fn tangent_normal(t: vec3<f32>, flip: bool, front: bool) -> vec3<f32> {
    return vec3(t.x, select(-t.y, t.y, flips(flip, front)), t.z);
}

// The frame's normal (the interpolated vertex normal, turned round on a flipped back face) and
// bitangent.
fn frame_normal(in: VertexOut, flip: bool, front: bool) -> vec3<f32> {
    return in.normal * select(1.0, -1.0, flips(flip, front));
}

fn frame_bitangent(in: VertexOut, flip: bool, front: bool) -> vec3<f32> {
    return cross(frame_normal(in, flip, front), in.tangent.xyz) * select(-1.0, 1.0, in.tangent.w > 0.0);
}

fn to_world_normal(tn: vec3<f32>, in: VertexOut, flip: bool, front: bool) -> vec3<f32> {
    return normalize(in.tangent.xyz * tn.x + frame_bitangent(in, flip, front) * tn.y + frame_normal(in, flip, front) * tn.z);
}

// The vertex normal the lighting's geometry reads: the centroid's where the other overshoots
// (MSAA's samples outside the triangle), turned round on a flipping material's back face.
fn vertex_normal(in: VertexOut, flip: bool, front: bool) -> vec3<f32> {
    let n = select(in.normal, in.normal_c, dot(in.normal, in.normal) >= 1.01);
    return normalize(select(n, n * select(-1.0, 1.0, front), flip));
}

// A surface as the shading takes it: its reflectance, its normal, its highlights' and
// reflections' normal, the normal in the tangent frame (the directional lightmaps'), the
// roughness (the highlights', and with it averaged the reflections'), its occlusion,
// csgo_environment's wet sheen and the sun's facing below which its shadow is not looked up;
// whether the lightmaps light it (else the probe volumes), whether its back faces flip (and the
// directional lightmaps' frame with them), its direct and indirect specular,
// `F_NO_SPECULAR_AT_FULL_ROUGHNESS`, microshadowing; csgo_foliage's transmission
// (`S_TRANSMISSIVE_BACKFACE_NDOTL`) and whether the sun's cascades shadow it
// (`g_bTransmissiveShadows`); whether the AO proxies occlude it (a translucent one's programs
// leave them out).
struct Shaded {
    f0: vec3<f32>,
    normal: vec3<f32>,
    spec_normal: vec3<f32>,
    tangent_normal: vec3<f32>,
    rough: vec2<f32>,
    ao: f32,
    sheen: f32,
    sun_wrap: f32,
    lightmapped: bool,
    flip: bool,
    flip_frame: bool,
    highlights: bool,
    indirect: bool,
    no_specular_at_full_roughness: bool,
    microshadowing: bool,
    transmits: bool,
    transmitted_shadows: bool,
    proxies: bool,
}

// The light at the fragment (before the albedo and the fogs): the direct light's diffuse, the
// baked light (the diffuse share the indirect specular leaves, occluded), the highlights and the
// environment's reflection (occluded); the sun's shadow and how it faces; the light passing
// through to the back (unoccluded).
struct Shading {
    direct: vec3<f32>,
    baked: vec3<f32>,
    highlights: vec3<f32>,
    reflected: vec3<f32>,
    sun_shadow: f32,
    sun_facing: f32,
    transmitted: vec3<f32>,
}

// The shaders' light at the fragment: the baked light (the lightmaps' or the probes'), the sun
// where it faces and is not baked out under its cascades, the per-pixel lights, each with its
// highlight (the roughness at least its own); with the indirect specular, the environment
// through the BRDF lookup with the multiple scattering's energy (the diffuse left the rest, the
// highlights' own scattering), normalized to the baked light's (at most the roughness's limit);
// the occlusion the material's and the AO proxies'. A transmitting surface takes the light
// through its back too, along its vertex normal turned round: the probes' ambient cube that way
// (probe-lit), the sun's and the lights' by that normal's n·l; its cascades looked up facing
// either way (with the transmissive bias facing away), shadowing what passes through only with
// `transmitted_shadows`.
fn shade(in: VertexOut, front: bool, s: Shaded) -> Shading {
    let vn = vertex_normal(in, s.flip, front);
    var rough = s.rough;
    if s.no_specular_at_full_roughness {
        rough += smoothstep(vec2(0.9), vec2(1.0), rough) * 2.0;
    }
    // Rougher where the vertex normal turns fast across the screen.
    rough = max(rough, vec2(pow(clamp(max(dot(dpdx(vn), dpdx(vn)), dot(dpdy(vn), dpdy(vn))), 0.0, 1.0), 0.333)));
    let back = select(vec3(0.0), -vn, s.transmits);
    var baked: vec3<f32>;
    var shadow_texel: vec4<f32>;
    var towards = -vn;
    var out = Shading(vec3(0.0), vec3(0.0), vec3(0.0), vec3(0.0), 0.0, 0.0, vec3(0.0));
    if s.lightmapped {
        let lightmapped = lightmap_light(in, s.flip_frame, front, vn, s.tangent_normal);
        baked = lightmapped.light;
        towards = lightmapped.towards;
        shadow_texel = baked_shadow_texel(in);
    } else if s.transmits {
        let cube = probe_cube(in.world);
        baked = cube_light(cube, s.normal);
        out.transmitted = cube_light(cube, back);
        shadow_texel = cube.shadows;
    } else {
        let probed = probe_light(in.world, s.normal);
        baked = probed.light;
        shadow_texel = probed.shadows;
    }
    // None of the AO proxies in the water's mirrored view.
    var ao = s.ao;
    if frame.mirror.y < 0.5 && s.proxies {
        ao *= ao_proxy(towards, vn, in.clip);
    }
    let v = normalize(frame.eye.xyz - in.world);
    let b = Brdf(s.normal, s.spec_normal, v, s.f0, rough.x, s.highlights, s.sheen, select(-1.0, s.ao, s.microshadowing), back);
    let towards_sun = frame.sun_dir.xyz;
    let visible = baked_visibility(shadow_texel, frame.sun_dir.w);
    let facing = dot(towards_sun, s.normal);
    var cascades = 1.0;
    if (s.transmits || facing > s.sun_wrap) && visible > 0.0 {
        cascades = sun_shadow_at(in.world, s.transmits && facing <= 0.0);
    }
    let shadowed = cascades * visible;
    out.sun_shadow = shadowed;
    out.sun_facing = facing;
    if s.transmits {
        out.transmitted += max(0.0, dot(back, towards_sun)) * frame.sun_color.rgb * select(visible, shadowed, s.transmitted_shadows);
    }
    if facing * shadowed > 0.0 {
        let sun = direct(b, towards_sun, frame.lighting.w);
        out.direct += sun.diffuse * frame.sun_color.rgb * shadowed;
        out.highlights += sun.specular * frame.sun_color.rgb * shadowed;
    }
    let lit = lights_at(in.world, b, shadow_texel);
    out.direct += lit.diffuse;
    out.highlights += lit.specular;
    out.transmitted += lit.transmitted;
    out.direct += dynamic_light(in.world, vn, s.normal, baked + out.direct);
    if !s.indirect {
        out.baked = baked * ao;
        out.highlights = vec3(0.0);
        return out;
    }
    let r = (rough.x + rough.y) * 0.5;
    let lut = textureSampleLevel(brdf_lut, clamp_linear, vec2(r, sqrt(1.0 - max(0.0, dot(v, s.spec_normal)))) * 0.984375 + 0.0078125, 0.0);
    let ess = mix(vec3(lut.x), vec3(lut.y), s.f0);
    let ems = 1.0 - lut.y;
    let favg = s.f0 + (vec3(1.0) - s.f0) * 0.047619;
    let ms = ess * favg / (vec3(1.0) - favg * ems) * ems;
    out.baked = baked * (vec3(1.0) - (ess + ms)) * ao;
    let r2 = (rough.x + rough.y) * (rough.x + rough.y);
    out.highlights *= (vec3(1.0) + s.f0 * (0.125 * r2 * r2 * clamp(dot(s.spec_normal, v), 0.0, 1.0))) * ao;
    let env = environment(in.world, s.spec_normal, v, r, in.env);
    // Where no environment map reaches, none (its normalization's 0 left out of the ratio).
    if env.normalization.w > 0.0 {
        let scale = min(dot(baked, vec3(0.2125, 0.7154, 0.0721)) / dot(vec4(s.spec_normal, 1.0), env.normalization), max(r * frame.env.x + frame.env.y, 1.0));
        out.reflected = env.light * scale * (ess + ms) * ao;
    }
    return out;
}

// The light a surface of colour `base` and metalness `metal` gives back.
fn composed(l: Shading, base: vec3<f32>, metal: f32) -> vec3<f32> {
    return (l.direct + l.baked) * base * (1.0 - metal) + l.highlights + l.reflected;
}

