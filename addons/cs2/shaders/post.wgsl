// CS2's post-processing of a frame (client.dll's `CRenderingPipelineCsgo`, `sub_1811E4110`), its
// passes as the shaders it runs decompile at the highest preset:
// - `cs_resolve`: the MSAA resolve merged with the histogram (`histogram_cs`, D_HISTOGRAM_MODE 0,
//   D_TONEMAP_BLEND 3, D_DITHER_NOISE 2): each sample exposed and weighted by 1 / (1 + its
//   greatest channel) (the colour buffer's tonemap space), blue noise dither, into R11G11B10;
//   the plain average's luminance counted into the histogram, as `histogram_cs` counts it: in
//   its 16×16 group's own bins, each bin then added once to the frame's.
// - `fs_threshold[_contrast]`: `downsample_bloomthreshold` (D_COLORBUFFER_TONEMAPSPACE 2,
//   D_THRESHOLD_ALL_SAMPLES 1, D_DOWNSAMPLE_JIMENEZ 1, D_LOCAL_CONTRAST): the quarter-size bright
//   light, thirteen taps each thresholded; with the local contrast, the unthresholded light too.
// - `fs_post`: `post_process` (D_BLOOM 1, D_BLOOM_MODE 0, D_COLORBUFFER_TONEMAPSPACE 2,
//   D_VIGNETTE, D_LOCAL_CONTRAST, D_COLOR_CORRECTION_LUT by the frame's constants).
// The bloom's blur between them is `bloom.wgsl`.

struct FramePost {
    tonemap: array<vec4<f32>, 3>,
    bloom: vec4<f32>,
    threshold: vec4<f32>,
    tints: array<vec4<f32>, 5>,
    contrast: array<vec4<f32>, 2>,
    vignette: array<vec4<f32>, 3>,
    correction: vec4<f32>,
}

// The view's constants: [`g_flToneMapScalarLinear` (the auto exposure's scale), 1 / width,
// 1 / height, 0]; `g_vBlueNoiseDitherParams` [random x, random y, 1 / the noise's size,
// amount]; the histogram [log2 low end, 1 / range, 0, 0]; `g_vBloomUvScaleClamp` (as
// `g_vQuarterResBlurredUnthresholdedScaleClamp`: the two quarter-size textures alike);
// `g_vViewFadeColor`; [`g_flFadeMode`, `g_flFullScreenGamma`, `g_vNormalizedUvToColorBufferUv`];
// not CS2's: the player's grade ([saturation, black point, 1 / (1 − black point), 0]), and
// [1 / the frame's width, 1 / its height, 0, 0] (the light may be drawn at a share of the frame:
// the render scale).
struct View {
    screen: vec4<f32>,
    dither: vec4<f32>,
    histogram: vec4<f32>,
    quarter: vec4<f32>,
    fade: vec4<f32>,
    misc: vec4<f32>,
    grade: vec4<f32>,
    frame: vec4<f32>,
}

struct Constants {
    post: FramePost,
    view: View,
}

@group(0) @binding(0) var<uniform> c: Constants;

struct Out {
    @builtin(position) clip: vec4<f32>,
}

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> Out {
    let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    return Out(vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0));
}

const LUMINANCE: vec3<f32> = vec3(0.2125, 0.7154, 0.0721);

// The colour buffer's tonemap space back to light.
fn decode(c: vec3<f32>) -> vec3<f32> {
    return c * (1.0 / (1.0 - max(c.x, max(c.y, c.z))));
}

// ---- resolve -------------------------------------------------------------------------------

@group(1) @binding(0) var source: SOURCE_TYPE;
@group(1) @binding(1) var blue_noise: texture_2d<f32>;
@group(1) @binding(2) var wrap_point: sampler;
@group(1) @binding(3) var<storage, read_write> bins: array<atomic<u32>, 256>;
@group(1) @binding(4) var resolved: texture_storage_2d<RESOLVED_FORMAT, write>;

var<workgroup> group_bins: array<atomic<u32>, 256>;

@compute @workgroup_size(16, 16)
fn cs_resolve(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) bin: u32) {
    atomicStore(&group_bins[bin], 0u);
    workgroupBarrier();
    if all(id.xy < textureDimensions(resolved)) {
        let p = vec2<i32>(id.xy);
        let scale = c.view.screen.x * c.post.tonemap[0].x;
        var plain = vec3(0.0);
        var sum = vec4(0.0);
        for (var s = 0; s < SAMPLES; s++) {
            let x = SOURCE_LOAD;
            plain += x.rgb * (1.0 / f32(SAMPLES));
            let v = clamp(x.rgb, vec3(0.0), vec3(65504.0)) * scale;
            sum += vec4(v * ((1.0 / f32(SAMPLES)) / (max(v.x, max(v.y, v.z)) + 1.0)), x.a * (1.0 / f32(SAMPLES)));
        }
        let luminance = max(dot(plain, LUMINANCE), 0.005);
        atomicAdd(&group_bins[u32(clamp((log2(luminance) - c.view.histogram.x) * c.view.histogram.y, 0.0, 1.0) * 255.0)], 1u);
        let d = c.view.dither;
        let noise = textureSampleLevel(blue_noise, wrap_point, vec2<f32>(p) * d.z + d.xy, 0.0).rgb;
        textureStore(resolved, p, vec4(clamp(sum.rgb + (noise * d.w + d.w * -0.5), vec3(0.0), vec3(0.99)), sum.a));
    }
    workgroupBarrier();
    let count = atomicLoad(&group_bins[bin]);
    if count > 0u {
        atomicAdd(&bins[bin], count);
    }
}

// ---- downsample and bloom threshold --------------------------------------------------------

@group(1) @binding(0) var colour: texture_2d<f32>;
@group(1) @binding(1) var effects: texture_2d<f32>;
@group(1) @binding(2) var clamp_linear: sampler;

// A tap's light past the threshold (`g_vThresholdParams`), by its luminance as exposed again.
fn bright(raw: vec4<f32>) -> vec3<f32> {
    let l = decode(raw.rgb);
    let t = c.post.threshold;
    return l * clamp(c.view.screen.x * dot(l, vec3(0.3, 0.59, 0.11)) * t.y + t.x, 0.0, 1.0);
}

struct Taps {
    bright: vec3<f32>,
    unthresholded: vec3<f32>,
}

// Jimenez's thirteen taps (each the bilinear mean of a 2×2 block of the full-size colour), each
// thresholded: the inner four by half, the four corner boxes by an eighth each; times
// `g_flBloomScale`; the quarter-size effects added. And the inner four's mean, unthresholded.
fn taps(clip: vec2<f32>) -> Taps {
    let uv = clip * (c.view.screen.yz * 4.0);
    let a = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(-2, -2));
    let b = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(0, -2));
    let d = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(2, -2));
    let e = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(-1, -1));
    let f = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(1, -1));
    let g = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(-2, 0));
    let h = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(0, 0));
    let i = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(2, 0));
    let j = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(-1, 1));
    let k = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(1, 1));
    let l = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(-2, 2));
    let m = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(0, 2));
    let n = textureSampleLevel(colour, clamp_linear, uv, 0.0, vec2(2, 2));
    let ta = bright(a);
    let tb = bright(b);
    let td = bright(d);
    let te = bright(e);
    let tf = bright(f);
    let tg = bright(g);
    let th = bright(h);
    let ti = bright(i);
    let tj = bright(j);
    let tk = bright(k);
    let tl = bright(l);
    let tm = bright(m);
    let tn = bright(n);
    let sum = (te + tf + tj + tk) * 0.25 * 0.5 + (ta + tb + tg + th) * 0.25 * 0.125 + (tb + td + th + ti) * 0.25 * 0.125 + (tg + th + tl + tm) * 0.25 * 0.125
        + (th + ti + tm + tn) * 0.25 * 0.125;
    let added = textureLoad(effects, vec2<i32>(clip), 0).rgb;
    return Taps(sum * c.post.threshold.w + added, decode(((e + f + j + k) * 0.25).rgb));
}

@fragment
fn fs_threshold(in: Out) -> @location(0) vec4<f32> {
    return vec4(taps(in.clip.xy).bright, 1.0);
}

struct Pair {
    @location(0) bright: vec4<f32>,
    @location(1) unthresholded: vec4<f32>,
}

@fragment
fn fs_threshold_contrast(in: Out) -> Pair {
    let t = taps(in.clip.xy);
    return Pair(vec4(t.bright, 1.0), vec4(t.unthresholded, 1.0));
}

// ---- post_process --------------------------------------------------------------------------

@group(1) @binding(0) var colour_buffer: texture_2d<f32>;
@group(1) @binding(1) var bloom: texture_2d<f32>;
@group(1) @binding(2) var blurred: texture_2d<f32>;
@group(1) @binding(3) var correction: texture_3d<f32>;
@group(1) @binding(4) var post_linear: sampler;

fn srgb(c: f32) -> f32 {
    if c <= 0.0031308 {
        return c * 12.92;
    }
    return pow(c, 0.41666666) * 1.055 - 0.055;
}

@fragment
fn fs_post(in: Out) -> @location(0) vec4<f32> {
    let p = c.post;
    let v = c.view;
    let uv = in.clip.xy * v.frame.xy;
    let raw = textureSampleLevel(colour_buffer, post_linear, uv * v.misc.zw, 0.0);
    var hdr = decode(raw.rgb);
    let b = textureSampleLevel(bloom, post_linear, min(uv, v.quarter.zw) * v.quarter.xy, 0.0).rgb;
    // The bloom blended in and added (D_BLOOM_MODE 0).
    hdr = hdr * (1.0 - p.bloom.w) + b * p.bloom.z;
    hdr += b * p.bloom.x;
    // The local contrast.
    if p.contrast[1].y > 0.5 {
        let edge = smoothstep(p.contrast[0].z, p.contrast[0].w, length(uv * 2.0 - vec2(1.0)));
        let s = mix(p.contrast[0].x, p.contrast[0].y, edge);
        let around = dot(textureSampleLevel(blurred, post_linear, min(uv, v.quarter.zw) * v.quarter.xy, 0.0).rgb, LUMINANCE);
        hdr += vec3(max(s * (dot(hdr, LUMINANCE) - around), -1.0 + step(0.0, s)));
        hdr = mix(hdr, vec3(around), vec3(edge * p.contrast[1].x));
    }
    // Hable's curve to the white point.
    let t0 = p.tonemap[0];
    let t1 = p.tonemap[1];
    let x = min(hdr * 2.8, vec3(t1.w));
    let ax = x * t0.y;
    let curve = ((x * (ax + vec3(t0.w * t0.z)) + vec3(t1.x * t1.y)) / (x * (ax + vec3(t0.z)) + vec3(t1.x * t1.z)) - vec3(t1.y / t1.z)) * p.tonemap[2].x;
    var o = vec3(srgb(curve.x), srgb(curve.y), srgb(curve.z));
    // The bloom screened over, exposed again.
    let e = b * (v.screen.x * t0.x);
    let screen = clamp(e / (e + vec3(0.187)) * 1.035, vec3(0.0), vec3(1.0)) * p.bloom.y;
    o = o + screen - o * screen;
    // The colour correction volume.
    if p.correction.y > 0.5 {
        o = mix(textureSampleLevel(correction, post_linear, clamp(o, vec3(0.0), vec3(1.0)) * 0.96875 + vec3(0.015625), 0.0).rgb, o, vec3(p.correction.x));
    }
    // The vignette (`VignetteConstantBuffer_t`: centre, its darkening and lightening, tint,
    // feather × 2, radius, roundness's exponents; D_VIGNETTE 1 by its roundness, 2 round).
    let mode = p.vignette[2].w;
    if mode > 0.5 {
        let g = p.vignette;
        let radius = g[2].x;
        let outer = g[2].x + g[1].w;
        let d = abs(2.0 * uv - vec2(1.0) - g[0].xy);
        var inside: f32;
        if mode < 1.5 {
            let k = vec2(g[2].y);
            let r = pow(vec2(radius) * d, k);
            let q = pow(vec2(outer) * d, k);
            inside = 1.0 - smoothstep(radius * radius * pow(r.x + r.y, g[2].z), outer * outer * pow(q.x + q.y, g[2].z), 1.0);
        } else {
            let r = vec2(radius) * d;
            let q = vec2(outer) * d;
            inside = 1.0 - smoothstep(radius * radius * inverseSqrt(dot(r, r)), outer * outer * inverseSqrt(dot(q, q)), 1.0);
        }
        o = mix(g[1].xyz * o, o, vec3(inside)) * mix(g[0].z, 1.0, inside) + vec3(-g[0].w * inside + g[0].w);
    }
    // Not CS2's: the player's grade, the saturation scaled about the luminance, then the black
    // point pulled down to black.
    o = max(mix(vec3(dot(o, LUMINANCE)), o, vec3(v.grade.x)), vec3(0.0));
    o = max(o - vec3(v.grade.y), vec3(0.0)) * v.grade.z;
    // The view's fade, then the fullscreen gamma.
    o = mix(o, mix(v.fade.xyz, v.fade.xyz * o, vec3(v.misc.x)), vec3(v.fade.w));
    return vec4(pow(o, vec3(v.misc.y * 0.45454544)), raw.a);
}
