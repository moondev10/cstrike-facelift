// Panorama's quads, composition layers and their blur, drawn into premultiplied RGBA canvases
// in linear light, as Panorama blends: colours and textures are sRGB, decoded here; the
// canvases are sRGB textures, blended and sampled in linear light.

struct Pass {
    // The canvas pixel at the target's corner, and the target's size in pixels.
    origin: vec2<f32>,
    size: vec2<f32>,
    // A blur pass: direction, deviation and taps each side.
    blur: vec4<f32>,
    // One over the sampled texture's size.
    texel: vec4<f32>,
};

@group(0) @binding(0) var<uniform> pass_: Pass;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;
@group(2) @binding(0) var mask_tex: texture_2d<f32>;
@group(2) @binding(1) var mask_samp: sampler;

fn to_clip(p: vec2<f32>) -> vec4<f32> {
    let n = (p - pass_.origin) / pass_.size * 2.0 - 1.0;
    return vec4<f32>(n.x, -n.y, 0.0, 1.0);
}

// A corner of a triangle strip's quad.
fn corner(vi: u32) -> vec2<f32> {
    return vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
}

// Whether canvas pixel `p` (its centre) lies in `clip` (x0 y0 x1 y1).
fn inside(p: vec2<f32>, clip: vec4<f32>) -> f32 {
    return select(0.0, 1.0, p.x >= clip.x && p.y >= clip.y && p.x < clip.z && p.y < clip.w);
}

// A premultiplied sRGB colour as premultiplied linear light.
fn lin(c: vec4<f32>) -> vec4<f32> {
    if (c.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    let s = clamp(c.rgb / c.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = s / 12.92;
    let hi = pow((s + 0.055) / 1.055, vec3<f32>(2.4));
    return vec4<f32>(select(hi, lo, s <= vec3<f32>(0.04045)) * c.a, c.a);
}

// `wash-color` and `brightness` (`tint.rgb`, multipliers of the sRGB colour, so their power in
// linear light) and `saturation` on a linear colour.
fn tinted(c: vec4<f32>, tint: vec4<f32>, saturation: f32) -> vec3<f32> {
    var rgb = c.rgb * pow(max(tint.rgb, vec3<f32>(0.0)), vec3<f32>(2.2));
    if (saturation != 1.0) {
        let g = dot(rgb, vec3<f32>(0.299, 0.587, 0.114));
        rgb = vec3<f32>(g) + (rgb - vec3<f32>(g)) * saturation;
    }
    return rgb;
}

// The effects and the opacity (`tint.a`) on a premultiplied linear colour.
fn effects(c: vec4<f32>, tint: vec4<f32>, saturation: f32) -> vec4<f32> {
    let rgb = clamp(tinted(c, tint, saturation), vec3<f32>(0.0), vec3<f32>(c.a));
    return vec4<f32>(rgb, c.a) * tint.a;
}

// Light that adds (an additive particle's, an additive panel's layer): the effects on it, at
// `strength`, no alpha bounding it or left by it.
fn light(c: vec4<f32>, tint: vec4<f32>, saturation: f32, strength: f32) -> vec4<f32> {
    return vec4<f32>(max(tinted(c, tint, saturation), vec3<f32>(0.0)) * strength, 0.0);
}

struct QuadIn {
    @location(0) m: vec4<f32>,
    @location(1) t: vec2<f32>,
    @location(2) kind: u32,
    @location(3) shadow: u32,
    @location(4) area: vec4<f32>,
    @location(5) shape: vec4<f32>,
    @location(6) params: vec4<f32>,
    @location(7) color: vec4<f32>,
    @location(8) tint: vec4<f32>,
    @location(9) gradient: vec4<f32>,
    @location(10) uv: vec4<f32>,
    @location(11) clip: vec4<f32>,
    @location(12) rx: vec4<f32>,
    @location(13) ry: vec4<f32>,
};

struct QuadOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) kind: u32,
    @location(3) @interpolate(flat) shadow: u32,
    @location(4) @interpolate(flat) shape: vec4<f32>,
    @location(5) @interpolate(flat) params: vec4<f32>,
    @location(6) @interpolate(flat) color: vec4<f32>,
    @location(7) @interpolate(flat) tint: vec4<f32>,
    @location(8) @interpolate(flat) gradient: vec4<f32>,
    @location(9) @interpolate(flat) clip: vec4<f32>,
    @location(10) @interpolate(flat) rx: vec4<f32>,
    @location(11) @interpolate(flat) ry: vec4<f32>,
};

@vertex
fn vs_quad(@builtin(vertex_index) vi: u32, q: QuadIn) -> QuadOut {
    let c = corner(vi);
    let local = mix(q.area.xy, q.area.zw, c);
    let p = vec2<f32>(q.m.x * local.x + q.m.z * local.y + q.t.x, q.m.y * local.x + q.m.w * local.y + q.t.y);
    var out: QuadOut;
    out.pos = to_clip(p);
    out.local = local;
    out.uv = mix(q.uv.xy, q.uv.zw, c);
    out.kind = q.kind;
    out.shadow = q.shadow;
    out.rx = q.rx;
    out.ry = q.ry;
    out.shape = q.shape;
    out.params = q.params;
    out.color = q.color;
    out.tint = q.tint;
    out.gradient = q.gradient;
    out.clip = q.clip;
    return out;
}

// The signed distance from `p` to the rectangle `r` (x0 y0 x1 y1) whose corners (top left, top
// right, bottom right, bottom left) are quarter ellipses of radii `rx`, `ry` (to the first
// order off a corner that is no circle's).
fn rounded(p: vec2<f32>, r: vec4<f32>, rx: vec4<f32>, ry: vec4<f32>) -> f32 {
    let c = (r.xy + r.zw) * 0.5;
    let h = max((r.zw - r.xy) * 0.5, vec2<f32>(0.0));
    let q = p - c;
    let i = select(select(0, 1, q.x > 0.0), select(3, 2, q.x > 0.0), q.y > 0.0);
    let rad = min(max(vec2<f32>(rx[i], ry[i]), vec2<f32>(0.0)), h);
    let d = abs(q) - h;
    let a = d + rad;
    if (rad.x > 0.0 && rad.y > 0.0 && a.x > 0.0 && a.y > 0.0) {
        let k = length(a / rad);
        return k * (k - 1.0) / max(length(a / (rad * rad)), 1e-6);
    }
    return length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0);
}

// The coverage of a pixel `px` units wide whose centre lies `d` from an edge.
fn cover(d: f32, px: f32) -> f32 {
    return clamp(0.5 - d / px, 0.0, 1.0);
}

fn gaussian(x: f32, sigma: f32) -> f32 {
    return exp(-(x * x) / (2.0 * sigma * sigma)) / (2.5066283 * sigma);
}

fn erf2(x: vec2<f32>) -> vec2<f32> {
    let s = sign(x);
    let a = abs(x);
    var r = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    r = r * r;
    return s - s / (r * r);
}

// How far from its centre line a rounded rectangle's row `ay` off its middle reaches, on a side
// whose corner there has radii `rad`.
fn row_reach(ay: f32, half: vec2<f32>, rad: vec2<f32>) -> f32 {
    let r = min(max(rad, vec2<f32>(0.0)), half);
    if (r.x <= 0.0 || r.y <= 0.0) {
        return half.x;
    }
    let delta = min(half.y - r.y - ay, 0.0) / r.y;
    return half.x - r.x + r.x * sqrt(max(0.0, 1.0 - delta * delta));
}

// A rounded rectangle blurred by a gaussian along one row (Evan Wallace's closed form across,
// sampled down).
fn shadow_row(x: f32, y: f32, sigma: f32, half: vec2<f32>, rx: vec4<f32>, ry: vec4<f32>) -> f32 {
    let top = y < 0.0;
    let left = row_reach(abs(y), half, vec2<f32>(select(rx.w, rx.x, top), select(ry.w, ry.x, top)));
    let right = row_reach(abs(y), half, vec2<f32>(select(rx.z, rx.y, top), select(ry.z, ry.y, top)));
    let integral = 0.5 + 0.5 * erf2((vec2<f32>(x) + vec2<f32>(-right, left)) * (0.70710678 / sigma));
    return integral.y - integral.x;
}

fn box_shadow(p: vec2<f32>, r: vec4<f32>, rx: vec4<f32>, ry: vec4<f32>, sigma: f32, px: f32) -> f32 {
    if (sigma < 0.01) {
        return cover(rounded(p, r, rx, ry), px);
    }
    let center = (r.xy + r.zw) * 0.5;
    let half = max((r.zw - r.xy) * 0.5, vec2<f32>(0.0));
    let q = p - center;
    let low = q.y - half.y;
    let high = q.y + half.y;
    let start = clamp(-3.0 * sigma, low, high);
    let end = clamp(3.0 * sigma, low, high);
    let step = (end - start) / 4.0;
    var y = start + step * 0.5;
    var value = 0.0;
    for (var i = 0; i < 4; i++) {
        value += shadow_row(q.x, q.y - y, sigma, half, rx, ry) * gaussian(y, sigma) * step;
        y += step;
    }
    return value;
}

@fragment
fn fs_quad(in: QuadOut) -> @location(0) vec4<f32> {
    // Units a pixel spans.
    let px = max(length(fwidth(in.local)) * 0.70710678, 1e-4);
    var t = 0.0;
    if (in.kind == 1u) {
        let d = in.gradient.zw - in.gradient.xy;
        t = dot(in.local - in.gradient.xy, d) / max(dot(d, d), 1e-6);
    } else if (in.kind == 2u) {
        t = length(in.local - in.gradient.xy) / max(in.gradient.z, 1e-6);
    }
    var uv = in.uv;
    if (in.kind == 1u || in.kind == 2u) {
        uv = vec2<f32>(clamp(t, 0.0, 1.0) * (255.0 / 256.0) + 0.5 / 256.0, 0.5);
    } else if (in.kind == 4u) {
        uv = fract(in.uv);
    }
    let texel = textureSampleLevel(tex, samp, uv, 0.0);
    let color = lin(in.color);
    var c = color;
    var shaped = true;
    switch in.kind {
        case 1u, 2u, 3u, 4u: {
            c = lin(texel * in.color);
        }
        case 5u: {
            c = color * texel.r;
            shaped = false;
        }
        case 6u: {
            c = color * min(1.0, texel.r * in.params.z);
            shaped = false;
        }
        case 7u: {
            // The shape cast (`shape`: the box moved and spread by `params.x`, its corners
            // with it) blurred; of an inset shadow what it leaves bare within the box
            // (`gradient`), of a hollow one what lies outside the box.
            let spread = vec4<f32>(in.params.x);
            var a = box_shadow(in.local, in.shape, max(in.rx + spread, vec4<f32>(0.0)), max(in.ry + spread, vec4<f32>(0.0)), in.params.y, px);
            if (in.shadow == 1u) {
                a = (1.0 - a) * cover(rounded(in.local, in.gradient, in.rx, in.ry), px);
            } else if (in.shadow == 2u) {
                a *= 1.0 - cover(rounded(in.local, in.gradient, in.rx, in.ry), px);
            }
            c = color * min(1.0, a * in.params.z);
            shaped = false;
        }
        default: {}
    }
    var coverage = 1.0;
    if (shaped) {
        coverage = cover(rounded(in.local, in.shape, in.rx, in.ry), px);
        let border = in.params.x;
        if (border > 0.0) {
            let inner = in.shape + vec4<f32>(border, border, -border, -border);
            coverage *= 1.0 - cover(rounded(in.local, inner, max(in.rx - vec4<f32>(border), vec4<f32>(0.0)), max(in.ry - vec4<f32>(border), vec4<f32>(0.0))), px);
        }
    }
    let p = in.pos.xy + pass_.origin;
    // A positive `params.y` on an image: light added at that strength (its colour's alpha 1).
    if (in.params.y > 0.0 && (in.kind == 3u || in.kind == 4u)) {
        return light(c, in.tint, in.params.w, in.params.y) * (coverage * inside(p, in.clip));
    }
    return effects(c, in.tint, in.params.w) * (coverage * inside(p, in.clip));
}

struct CompositeIn {
    @location(0) rect: vec4<f32>,
    @location(1) tint: vec4<f32>,
    // Saturation, whether there is a mask, the layer texture's size.
    @location(2) params: vec4<f32>,
    @location(3) mask_m: vec4<f32>,
    @location(4) mask_t: vec4<f32>,
    @location(5) clip: vec4<f32>,
    @location(6) radial: vec4<f32>,
};

struct CompositeOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) tint: vec4<f32>,
    @location(2) @interpolate(flat) params: vec4<f32>,
    @location(3) @interpolate(flat) mask_m: vec4<f32>,
    @location(4) @interpolate(flat) mask_t: vec4<f32>,
    @location(5) @interpolate(flat) clip: vec4<f32>,
    @location(6) @interpolate(flat) radial: vec4<f32>,
};

@vertex
fn vs_composite(@builtin(vertex_index) vi: u32, c: CompositeIn) -> CompositeOut {
    let p = mix(c.rect.xy, c.rect.zw, corner(vi));
    var out: CompositeOut;
    out.pos = to_clip(p);
    out.uv = (p - c.rect.xy) / c.params.zw;
    out.tint = c.tint;
    out.params = c.params;
    out.mask_m = c.mask_m;
    out.mask_t = c.mask_t;
    out.clip = c.clip;
    out.radial = c.radial;
    return out;
}

// Whether `p` lies in the sector `r` keeps (centre, start, sweep; degrees from up, clockwise;
// a negative sweep keeps all).
fn uncut(p: vec2<f32>, r: vec4<f32>) -> f32 {
    if (r.w < 0.0 || r.w >= 360.0) {
        return 1.0;
    }
    let a = degrees(atan2(p.x - r.x, r.y - p.y));
    let from_start = ((a - r.z) % 360.0 + 360.0) % 360.0;
    return select(0.0, 1.0, from_start < r.w);
}

@fragment
fn fs_composite(in: CompositeOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy + pass_.origin;
    let layer = textureSampleLevel(tex, samp, in.uv, 0.0);
    let muv = vec2<f32>(in.mask_m.x * p.x + in.mask_m.z * p.y + in.mask_t.x, in.mask_m.y * p.x + in.mask_m.w * p.y + in.mask_t.y);
    let m = textureSampleLevel(mask_tex, mask_samp, muv, 0.0).a;
    let on = all(muv >= vec2<f32>(0.0)) && all(muv <= vec2<f32>(1.0));
    let mask = select(1.0, select(0.0, m, on), in.params.y > 0.5);
    return effects(layer, in.tint, in.params.x) * (mask * inside(p, in.clip) * uncut(p, in.radial));
}

// An additive panel's layer: its light added, at its opacity.
@fragment
fn fs_composite_add(in: CompositeOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy + pass_.origin;
    let layer = textureSampleLevel(tex, samp, in.uv, 0.0);
    let muv = vec2<f32>(in.mask_m.x * p.x + in.mask_m.z * p.y + in.mask_t.x, in.mask_m.y * p.x + in.mask_m.w * p.y + in.mask_t.y);
    let m = textureSampleLevel(mask_tex, mask_samp, muv, 0.0).a;
    let on = all(muv >= vec2<f32>(0.0)) && all(muv <= vec2<f32>(1.0));
    let mask = select(1.0, select(0.0, m, on), in.params.y > 0.5);
    return light(layer, in.tint, in.params.x, in.tint.a) * (mask * inside(p, in.clip) * uncut(p, in.radial));
}

@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
}

// One direction of a gaussian blur.
@fragment
fn fs_blur(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let step = pass_.blur.xy * pass_.texel.xy;
    let sigma = pass_.blur.z;
    let taps = i32(pass_.blur.w);
    let uv = pos.xy * pass_.texel.xy;
    var sum = textureSampleLevel(tex, samp, uv, 0.0);
    var total = 1.0;
    for (var i = 1; i <= taps; i++) {
        let w = exp(-f32(i * i) / (2.0 * sigma * sigma));
        sum += (textureSampleLevel(tex, samp, uv + step * f32(i), 0.0) + textureSampleLevel(tex, samp, uv - step * f32(i), 0.0)) * w;
        total += 2.0 * w;
    }
    return sum / total;
}
