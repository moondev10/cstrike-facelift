// CS2's `gaussian_bloom_blur` (client.dll's `CGaussianBloomBlurRenderer`, `sub_1811F2E40` and
// `sub_1811F88A0`) as its passes decompile with D_FRAMEBUFFER_IS_LINEAR 1, each a dispatch of
// one compute pass (a render pass each costs more than its pixels), a thread a pixel of the
// pass's viewport (`blur.extent`), at its centre:
// - `cs_down` (D_BLUR_PASS 0): a bilinear tap at twice the pixel (`g_vTexelSize`: the source's
//   texel; the first level copies its quarter-size source at its texel halved).
// - `cs_blur_h`, `cs_blur_v` (D_BLUR_PASS 1, 2): four bilinear taps at −2.196, −0.430, 1 and 2.196
//   texels, weighted 0.1216, 0.5292, 0.2276 and 0.1216, kept inside the viewport.
// - `cs_combine` (D_BLUR_PASS 3, D_TENT_FILTER 1): the smaller level tent filtered over
//   `g_flTentFilterRadius` texels times `g_vPrevMipBlurTint`, plus the level itself (`source2`)
//   times `g_vCurrMipBlurTint` (the shader's second output, CS2's blend factor), into the
//   combined level.
// - `cs_final` (D_BLUR_PASS 4): the smaller level box filtered plus the first level times
//   `g_vCurrMipBlurTint`.
// Its sampler is bilinear with a transparent black border (AddressU/V 3, BorderColor 0).

struct Blur {
    // `g_vTexelSize`: [1 / the source's width, 1 / its height, the viewport's last pixel x, y].
    texel: vec4<f32>,
    // `g_vCombineUVScaleAndClamp`: [1 / the target's width, 1 / its height, the source's last
    // texel in the viewport, normalized].
    combine: vec4<f32>,
    // `g_vCombineUVScaleAndClamp2`: the same for the first level the final pass adds.
    combine2: vec4<f32>,
    prev_tint: vec4<f32>,
    curr_tint: vec4<f32>,
    // [`g_flTentFilterRadius`, 0, 0, 0]
    radius: vec4<f32>,
    // [the viewport's width, height, 0, 0]
    extent: vec4<u32>,
}

@group(0) @binding(0) var<uniform> blur: Blur;
@group(1) @binding(0) var source: texture_2d<f32>;
@group(1) @binding(1) var source2: texture_2d<f32>;
@group(1) @binding(2) var written: texture_storage_2d<BLOOM_FORMAT, write>;

fn texel(t: texture_2d<f32>, p: vec2<i32>) -> vec3<f32> {
    let size = vec2<i32>(textureDimensions(t));
    if any(p < vec2(0)) || any(p >= size) {
        return vec3(0.0);
    }
    return textureLoad(t, p, 0).rgb;
}

// Bilinear filtering of `t` at `uv` with a transparent black border.
fn bordered(t: texture_2d<f32>, uv: vec2<f32>) -> vec3<f32> {
    let at = uv * vec2<f32>(textureDimensions(t)) - 0.5;
    let base = floor(at);
    let f = at - base;
    let p = vec2<i32>(base);
    let top = mix(texel(t, p), texel(t, p + vec2(1, 0)), f.x);
    let bottom = mix(texel(t, p + vec2(0, 1)), texel(t, p + vec2(1, 1)), f.x);
    return mix(top, bottom, f.y);
}

// The pixel's centre.
fn centre(id: vec3<u32>) -> vec2<f32> {
    return vec2<f32>(id.xy) + 0.5;
}

// The pixel is in the pass's viewport.
fn inside(id: vec3<u32>) -> bool {
    return all(id.xy < blur.extent.xy);
}

fn put(id: vec3<u32>, c: vec3<f32>) {
    textureStore(written, vec2<i32>(id.xy), vec4(c, 1.0));
}

@compute @workgroup_size(8, 8)
fn cs_down(@builtin(global_invocation_id) id: vec3<u32>) {
    if !inside(id) {
        return;
    }
    put(id, clamp(bordered(source, centre(id) * 2.0 * blur.texel.xy), vec3(0.0), vec3(65504.0)));
}

fn tap(clip: vec2<f32>, offset: vec2<f32>, weight: f32) -> vec3<f32> {
    return bordered(source, min(clip + offset, blur.texel.zw) * blur.texel.xy) * weight;
}

fn gaussian(clip: vec2<f32>, along: vec2<f32>) -> vec3<f32> {
    var c = tap(clip, along * -2.196197, 0.121597);
    c += tap(clip, along * -0.43006313, 0.529213);
    c += tap(clip, along, 0.227595);
    c += tap(clip, along * 2.196197, 0.121597);
    return c;
}

@compute @workgroup_size(8, 8)
fn cs_blur_h(@builtin(global_invocation_id) id: vec3<u32>) {
    if !inside(id) {
        return;
    }
    put(id, gaussian(centre(id), vec2(1.0, 0.0)));
}

@compute @workgroup_size(8, 8)
fn cs_blur_v(@builtin(global_invocation_id) id: vec3<u32>) {
    if !inside(id) {
        return;
    }
    put(id, gaussian(centre(id), vec2(0.0, 1.0)));
}

@compute @workgroup_size(8, 8)
fn cs_combine(@builtin(global_invocation_id) id: vec3<u32>) {
    if !inside(id) {
        return;
    }
    let clip = centre(id);
    let r = vec2(blur.radius.x);
    let m = blur.combine;
    let corners = min(vec4(m.xy * (clip - r), m.xy * (clip + r)), m.zwzw);
    let middle = min(m.xy * clip, m.zw);
    var c = bordered(source, middle) * 0.25;
    c += bordered(source, corners.xy) * 0.0625;
    c += bordered(source, corners.xw) * 0.0625;
    c += bordered(source, corners.zw) * 0.0625;
    c += bordered(source, corners.zy) * 0.0625;
    c += bordered(source, vec2(middle.x, corners.y)) * 0.125;
    c += bordered(source, vec2(middle.x, corners.w)) * 0.125;
    c += bordered(source, vec2(corners.x, middle.y)) * 0.125;
    c += bordered(source, vec2(corners.z, middle.y)) * 0.125;
    put(id, c * blur.prev_tint.xyz + textureLoad(source2, vec2<i32>(id.xy), 0).rgb * blur.curr_tint.xyz);
}

@compute @workgroup_size(8, 8)
fn cs_final(@builtin(global_invocation_id) id: vec3<u32>) {
    if !inside(id) {
        return;
    }
    let clip = centre(id);
    let m = blur.combine;
    let corners = min(vec4(m.xy * (clip - vec2(1.0)), m.xy * (clip + vec2(1.0))), m.zwzw);
    var c = bordered(source, corners.xy);
    c += bordered(source, corners.xw);
    c += bordered(source, corners.zw);
    c += bordered(source, corners.zy);
    let first = bordered(source2, min(m.xy * clip, blur.combine2.zw));
    put(id, c * 0.25 + blur.curr_tint.xyz * first);
}
