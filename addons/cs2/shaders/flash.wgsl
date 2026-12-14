// CS2's flashbang overlay (`csgo_flashbang_overlay.vfx`'s pixel program) over the frame.
//
// The program's own output is `pow(saturate(frame), 2.2) * linear(screenshot alpha) * 4 +
// linear(alpha)` with alpha 0, `frame` the frame grabbed as the flash began and `linear` the
// sRGB decoding. It is added to the frame's light: the frame here holds display values, so it
// is decoded, added to and encoded again [the layer's additive blend into an sRGB view of the
// output is inferred: the program writes no alpha and linear values].

struct Flash {
    // FlashbangAlpha, FlashbangScreenshotAlpha.
    alphas: vec4<f32>,
}

@group(0) @binding(0) var<uniform> flash: Flash;
@group(0) @binding(1) var frame: texture_2d<f32>;
@group(0) @binding(2) var grabbed: texture_2d<f32>;
@group(0) @binding(3) var frame_sampler: sampler;

struct Out {
    @builtin(position) pos: vec4<f32>,
}

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> Out {
    let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    return Out(vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0));
}

fn linear1(c: f32) -> f32 {
    if c <= 0.04045 {
        return c * 0.07739938;
    }
    return pow(c * 0.94786733 + 0.052132703, 2.4);
}

fn linear3(c: vec3<f32>) -> vec3<f32> {
    return vec3(linear1(c.x), linear1(c.y), linear1(c.z));
}

fn encoded1(c: f32) -> f32 {
    if c <= 0.0031308 {
        return c * 12.92;
    }
    return 1.055 * pow(c, 0.41666666) - 0.055;
}

@fragment
fn fs_flash(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = pos.xy / vec2<f32>(textureDimensions(frame));
    let now = textureSampleLevel(frame, frame_sampler, uv, 0.0);
    let then = textureSampleLevel(grabbed, frame_sampler, uv, 0.0);
    let screenshot = linear1(clamp(flash.alphas.y, 0.0, 1.0));
    let white = linear1(clamp(flash.alphas.x, 0.0, 1.0));
    let overlay = pow(clamp(then.rgb, vec3(0.0), vec3(1.0)), vec3(2.2)) * screenshot * 4.0 + vec3(white);
    let lit = clamp(linear3(clamp(now.rgb, vec3(0.0), vec3(1.0))) + overlay, vec3(0.0), vec3(1.0));
    return vec4(encoded1(lit.x), encoded1(lit.y), encoded1(lit.z), now.a);
}
