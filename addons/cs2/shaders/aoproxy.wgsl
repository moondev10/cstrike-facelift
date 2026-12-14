// CS2's AO proxies' passes (client.dll's `sub_1811CCD70`):
// - `fs_downsample`: "Ambient Occlusion Proxies Downsample Depth" (`downsample_depth`,
//   D_MINMAX_CHECKER_2X2, g_nDownsampleRatio 2): of the depth prepass's 2×2 texels (their first
//   sample), the farthest where x + y is odd, else the nearest (CS2's reverse depth's min and
//   max as this standard depth's max and min).
// - `vs_splat` / `fs_splat`: "Ambient Occlusion Proxies" (`aoproxy_splat`): each object's box,
//   its back faces behind the scene (GREATER), multiplying into the buffer its proxies'
//   occlusion of each of the four lights at the scene's point there, faded towards the box's
//   edge.
// - `fs_scene_depth`: the depth prepass resolved for the water's refraction (its first sample;
//   `crate::refraction`).

struct Out {
    @builtin(position) clip: vec4<f32>,
}

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> Out {
    let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    return Out(vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0));
}

@group(0) @binding(7) var prepass: PREPASS_TYPE;

@fragment
fn fs_downsample(in: Out) -> @builtin(frag_depth) f32 {
    let p = vec2<i32>(in.clip.xy);
    let q = p * 2;
    let a = textureLoad(prepass, q, 0);
    let b = textureLoad(prepass, q + vec2(1, 0), 0);
    let c = textureLoad(prepass, q + vec2(1, 1), 0);
    let d = textureLoad(prepass, q + vec2(0, 1), 0);
    if ((p.x + p.y) & 1) == 1 {
        return max(max(d, c), max(b, a));
    }
    return min(min(d, c), min(b, a));
}

@fragment
fn fs_scene_depth(in: Out) -> @location(0) f32 {
    return textureLoad(prepass, vec2<i32>(in.clip.xy), 0);
}

// The view: world → clip, clip → world, the eye.
struct View {
    view_proj: mat4x4<f32>,
    inverse: mat4x4<f32>,
    eye: vec4<f32>,
    // [the AO buffer's width, height, 0, 0]
    size: vec4<f32>,
}

// `AoProxyConstantBuffer_t`'s lights: their directions and their cones (the LUT's third axis).
struct Lights {
    dirs: array<vec4<f32>, 4>,
    cones: vec4<f32>,
}

// An object: its box (the max's w its fade), [its opacity, 0, 0, 0], its capsules' and boxes'
// ranges in the proxies.
struct Object {
    min: vec4<f32>,
    max: vec4<f32>,
    alpha: vec4<f32>,
    ranges: vec4<u32>,
}

// A proxy: world → its space (rows), its box's half extents (boxes').
struct Proxy {
    rows: array<vec4<f32>, 3>,
    half: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<uniform> lights: Lights;
@group(0) @binding(2) var<storage, read> objects: array<Object>;
@group(0) @binding(3) var<storage, read> proxies: array<Proxy>;
@group(0) @binding(4) var scene_depth: texture_depth_2d;
@group(0) @binding(5) var cone_lut: texture_3d<f32>;
@group(0) @binding(6) var lut_sampler: sampler;

struct SplatOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) object: u32,
}

@vertex
fn vs_splat(@location(0) corner: vec3<f32>, @builtin(instance_index) i: u32) -> SplatOut {
    let o = objects[i];
    let p = mix(o.min.xyz, o.max.xyz, corner * 2.0);
    return SplatOut(view.view_proj * vec4(p, 1.0), i);
}

fn local(r: Proxy, p: vec4<f32>) -> vec3<f32> {
    return vec3(dot(r.rows[0], p), dot(r.rows[1], p), dot(r.rows[2], p));
}

fn local_dir(r: Proxy, d: vec3<f32>) -> vec3<f32> {
    return normalize(vec3(dot(r.rows[0].xyz, d), dot(r.rows[1].xyz, d), dot(r.rows[2].xyz, d)));
}

// The four lights' occlusion by a proxy towards `towards` (its space) at nearness `near`.
fn occlusion(r: Proxy, towards: vec3<f32>, near: f32) -> vec4<f32> {
    var o: vec4<f32>;
    for (var k = 0; k < 4; k++) {
        let c = dot(local_dir(r, lights.dirs[k].xyz), towards) * 0.5 + 0.5;
        o[k] = textureSampleLevel(cone_lut, lut_sampler, vec3(c, near, lights.cones[k]), 0.0).x;
    }
    return o;
}

@fragment
fn fs_splat(in: SplatOut) -> @location(0) vec4<f32> {
    let o = objects[in.object];
    let depth = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0);
    let ndc = vec2(in.clip.x / view.size.x * 2.0 - 1.0, 1.0 - in.clip.y / view.size.y * 2.0);
    let h = view.inverse * vec4(ndc, depth, 1.0);
    let world = h.xyz / h.w;
    let scale = vec3(2.0) / (o.max.xyz - o.min.xyz);
    let c = (world - (o.min.xyz + o.max.xyz) * 0.5) * scale;
    let edge = vec3(1.0) - abs(c);
    let fade = clamp(3.0 * min(edge.x, min(edge.y, edge.z)), 0.0, 1.0) * clamp(2.8 - 2.0 * length(c), 0.0, 1.0);
    if fade - 0.01 < 0.0 {
        discard;
    }
    let p = vec4(world, 1.0);
    var ao = vec4(1.0);
    for (var i = o.ranges.x; i < o.ranges.y; i++) {
        let r = proxies[i];
        let l = local(r, p);
        let near = inverseSqrt(dot(l, l));
        ao *= occlusion(r, l * -near, near);
    }
    for (var i = o.ranges.y; i < o.ranges.z; i++) {
        let r = proxies[i];
        let l = local(r, p);
        let v = clamp(l, -r.half.xyz, r.half.xyz) * 0.9 - l;
        let a = abs(v);
        let near = 1.0 / (1.0 + dot(a / vec3((a.x + a.y) + a.z), vec3(3.1415927) / (r.half.yzx * r.half.zxy)) * length(v));
        ao *= occlusion(r, normalize(v), near);
    }
    return mix(vec4(1.0), ao, vec4(fade * o.alpha.x * o.max.w));
}
