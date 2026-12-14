// CS2's glows over the screen (client.dll's glow passes, `sub_1811FE690`): the glow target down
// to a quarter ("Glows: DownsampleToQuarter", `downsample_outlineglows` with D_DOWNSAMPLE_MODE 1),
// blurred across then down ("Glows: Blur X" / "Blur Y", `csgo_glow_blur`: blur.vfx with
// S_GAUSSIAN_KERNEL 1), then over the frame where the mask is clear ("Glows: Stencil To Screen",
// `bicubicfilter_invalphablended`: sampletexture_bicubic with F_ALPHA_BLEND and F_INVERT_ALPHA,
// blended as the colour plus the frame times the alpha).

struct Pass {
    // One over the size of what is read (the composite: of the frame).
    inv_dim: vec2<f32>,
    // blur.vfx's g_flOverbrightAmount.
    overbright: f32,
    pad: f32,
};

@group(0) @binding(0) var input: texture_2d<f32>;
@group(0) @binding(1) var bilinear: sampler;
@group(0) @binding(2) var<uniform> p: Pass;

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// Each quarter-size texel: four bilinear taps a texel off the middle of its 4×4 block.
@fragment
fn fs_downsample(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = pos.xy * (p.inv_dim * 4.0);
    let a = textureSampleLevel(input, bilinear, uv, 0.0, vec2<i32>(-1, -1));
    let b = textureSampleLevel(input, bilinear, uv, 0.0, vec2<i32>(-1, 1));
    let c = textureSampleLevel(input, bilinear, uv, 0.0, vec2<i32>(1, 1));
    let d = textureSampleLevel(input, bilinear, uv, 0.0, vec2<i32>(1, -1));
    return (a + b + c + d) * 0.25;
}

// blur.vfx's gaussian (S_GAUSSIAN_KERNEL 1): five bilinear taps, kept within the target (its far
// edge a texel and a half in).
const OFFSETS = array<f32, 5>(-3.0, -1.182425, 0.0, 1.182425, 3.0);
const WEIGHTS = array<f32, 5>(0.004433, 0.296042, 0.39905, 0.296042, 0.004433);

fn blur(pos: vec2<f32>, axis: vec2<f32>) -> vec4<f32> {
    let uv = pos * p.inv_dim;
    let far = vec2<f32>(1.0) - p.inv_dim * 1.5;
    var sum = vec4<f32>(0.0);
    for (var k = 0; k < 5; k++) {
        sum += textureSampleLevel(input, bilinear, clamp(uv + axis * (OFFSETS[k] * p.inv_dim), vec2<f32>(0.0), far), 0.0) * WEIGHTS[k];
    }
    return sum * p.overbright;
}

@fragment
fn fs_blur_x(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return blur(pos.xy, vec2<f32>(1.0, 0.0));
}

@fragment
fn fs_blur_y(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return blur(pos.xy, vec2<f32>(0.0, 1.0));
}

// The mask of where the glowing objects are seen (the composite's own group).
@group(1) @binding(0) var mask: texture_2d<f32>;

fn tap(i: vec2<f32>, o: vec2<f32>, texel: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(input, bilinear, (i + o + 0.5) * texel, 0.0);
}

// sampletexture_bicubic: a cubic B-spline through four bilinear taps; nothing where the mask is
// set (the stencil test).
@fragment
fn fs_composite(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    if textureLoad(mask, vec2<i32>(pos.xy), 0).r > 0.5 {
        discard;
    }
    let size = vec2<f32>(textureDimensions(input));
    let texel = 1.0 / size;
    let at = pos.xy * p.inv_dim * size - 0.5;
    let i = floor(at);
    let f = at - i;
    let f2 = f * f;
    let f3 = f2 * f;
    let w0 = -f3 / 6.0 + f2 * 0.5 - f * 0.5 + 1.0 / 6.0;
    let w1 = f3 * 0.5 - f2 + 2.0 / 3.0;
    let w2 = -f3 * 0.5 + f2 * 0.5 + f * 0.5 + 1.0 / 6.0;
    let w3 = f3 / 6.0;
    let g0 = w0 + w1;
    let h0 = w1 / g0 - 1.0;
    let h1 = w3 / (w2 + w3) + 1.0;
    let near = mix(tap(i, h1, texel), tap(i, vec2<f32>(h1.x, h0.y), texel), g0.y);
    let far = mix(tap(i, vec2<f32>(h0.x, h1.y), texel), tap(i, h0, texel), g0.y);
    return mix(near, far, g0.x);
}
