// CS2's SSAO of the view model (scenesystem's SSAOManifest, core's dev shaders): its depth
// prepass made linear (ssao_convert_depth), a mip chain of it, each level a pixel of every
// 2×2 of the one above (ssao_downsample_depth), the scalable ambient obscurance
// (ssao_scalable_ambient_obscurance: 11 taps on a spiral) and the depth-aware blur
// (ssao_bilateral_blur), across then down. All but the obscurance (which takes its normal from
// its quad's derivatives) are compute dispatches, a thread a pixel of what they write: a
// render pass each costs more than its pixels.

struct Params {
    // The target's size (pixels).
    size: vec2<f32>,
    // The depth's range in the depth buffer (its viewport's min and max).
    depth_range: vec2<f32>,
    // The linear depth: x / (y × depth + z).
    linear: vec4<f32>,
    // A pixel to its view-space direction at depth 1: xy × pixel + zw.
    proj_info: vec4<f32>,
    // [radius, 0, 0, the radius in pixels at depth 1]
    radius: vec4<f32>,
    // [1 / radius², 0, 0, 0]
    inv_radius2: vec4<f32>,
    bias: f32,
    strength: f32,
    // The taps' turn (radians).
    rotation: f32,
    _pad: f32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var depth: texture_depth_2d;
@group(0) @binding(3) var linear_out: texture_storage_2d<r32float, write>;
@group(0) @binding(4) var ao_out: texture_storage_2d<rgba16float, write>;

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

@compute @workgroup_size(8, 8)
fn cs_convert(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(linear_out)) {
        return;
    }
    let d = textureLoad(depth, vec2<i32>(id.xy), 0);
    let t = clamp((d - params.depth_range.x) / (params.depth_range.y - params.depth_range.x), 0.0, 1.0);
    textureStore(linear_out, vec2<i32>(id.xy), vec4(params.linear.x / (params.linear.y * t + params.linear.z)));
}

@compute @workgroup_size(8, 8)
fn cs_downsample(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(linear_out)) {
        return;
    }
    let q = vec2<i32>(id.xy);
    let at = q * 2 + vec2((q.y & 1) ^ 1, (q.x & 1) ^ 1);
    textureStore(linear_out, q, vec4(textureLoad(source, at, 0).x));
}

fn position_at(pixel: vec2<f32>, z: f32) -> vec3<f32> {
    return vec3((pixel * params.proj_info.xy + params.proj_info.zw) * z, z);
}

@fragment
fn fs_sao(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let q = vec2<i32>(p.xy);
    let z = textureLoad(source, q, 0).x;
    let c = position_at(p.xy, z);
    let key = clamp(abs(z) * 0.0002, 0.0, 1.0);
    let angle = f32((3 * q.x) ^ (q.y + q.x * q.y)) * 8.0 + params.rotation;
    let n = normalize(cross(dpdx(c), dpdy(c)));
    // A quad all at the cleared depth (no view model): its normal faces the eye, so the taps at
    // that depth lie across it and the ones on the view model are past the radius; every tap
    // adds nothing and the obscurance is none.
    let far = params.linear.x / (params.linear.y + params.linear.z);
    let quad = q & vec2(-2);
    let cleared = vec4(textureLoad(source, quad, 0).x, textureLoad(source, quad + vec2(1, 0), 0).x, textureLoad(source, quad + vec2(0, 1), 0).x, textureLoad(source, quad + vec2(1, 1), 0).x);
    if all(cleared == vec4(far)) {
        return vec4(1.0, key, 0.0, 1.0);
    }
    let disk = abs(params.radius.w / z);
    var sum = 0.0;
    let size = vec2<i32>(params.size);
    for (var i = 0; i < 11; i++) {
        let alpha = (f32(i) + 0.5) * 0.09090909;
        let theta = (f32(i) + 0.5) * 3.9963641 + angle;
        let turn = theta - 6.2831855 * trunc(theta / 6.2831855);
        let r = alpha * disk;
        let mip = clamp(i32(floor(log2(r))) - 3, 0, 5);
        let at = vec2<i32>(vec2(cos(turn), sin(turn)) * r) + q;
        let texel = clamp(at >> vec2<u32>(u32(mip)), vec2(0), (size >> vec2<u32>(u32(mip))) - vec2(1));
        let sz = textureLoad(source, texel, mip).x;
        let v = position_at(vec2<f32>(at) + vec2(0.5), sz) - c;
        let vv = dot(v, v);
        let vn = dot(v, n);
        sum += 4.0 * max(1.0 - vv * params.inv_radius2.x, 0.0) * max(vn - params.bias, 0.0);
    }
    let a = clamp(1.0 - params.strength * sum / (11.0 * params.radius.x), 0.0, 1.0);
    return vec4(pow(a, 1.4), key, 0.0, 1.0);
}

const WEIGHTS = array<f32, 5>(0.15317, 0.144893, 0.122649, 0.092902, 0.06297);

fn blur(q: vec2<i32>, step: vec2<f32>) -> vec4<f32> {
    let here = textureLoad(source, q, 0);
    // Not the view model (cleared depth: no obscurance, the far plane's key): nothing reads it
    // but the blur, whose taps there weigh nothing on the view model (the keys differ), and the
    // nine taps would only average it with its like into the same 1. Most of the frame.
    let far = params.linear.x / (params.linear.y + params.linear.z);
    // (The key went through the half-float target: within its rounding.)
    if here.x == 1.0 && abs(here.y - clamp(abs(far) * 0.0002, 0.0, 1.0)) <= 0.002 {
        return here;
    }
    var sum = here.x * WEIGHTS[0];
    var total = WEIGHTS[0];
    for (var i = -4; i <= 4; i++) {
        if i != 0 {
            let tap = textureLoad(source, clamp(vec2<i32>(vec2<f32>(q) + step * f32(i * 2)), vec2(0), vec2<i32>(params.size) - vec2(1)), 0);
            let w = (0.3 + WEIGHTS[abs(i)]) * max(0.0, 1.0 - 2000.0 * abs(tap.y - here.y));
            sum += tap.x * w;
            total += w;
        }
    }
    return vec4(sum / (total + 0.0001), here.y, here.z, 1.0);
}

@compute @workgroup_size(8, 8)
fn cs_blur_across(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(ao_out)) {
        return;
    }
    textureStore(ao_out, vec2<i32>(id.xy), blur(vec2<i32>(id.xy), vec2(1.0, 0.0)));
}

@compute @workgroup_size(8, 8)
fn cs_blur_down(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(ao_out)) {
        return;
    }
    textureStore(ao_out, vec2<i32>(id.xy), blur(vec2<i32>(id.xy), vec2(0.0, 1.0)));
}
