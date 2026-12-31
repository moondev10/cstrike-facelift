// The baked light of a GoldSrc map's faces under the frame's light styles (`styles.rs`), drawn
// into the lightmap the map's shaders read: a quad over each face's texels, the light baked at
// each by what the engine shows there now against what it shows with every style at normal.

struct Values {
    // Each style's value, 1 its normal.
    levels: array<vec4<f32>, 16>,
    // x: what style 0's light around comes to.
    plain: vec4<f32>,
}

// [the atlas's width, its height, the level of a sample of 255 at normal, the layers]
@group(0) @binding(0) var<uniform> atlas: vec4<f32>;
@group(0) @binding(1) var<uniform> values: Values;
// The light as baked; its alpha the share of it no lamp gives.
@group(0) @binding(2) var baked: texture_2d<f32>;
// The lighting lump's samples, a layer for each of a face's styles.
@group(0) @binding(3) var samples: texture_2d_array<f32>;

const LUMINANCE: vec3<f32> = vec3(0.2126, 0.7152, 0.0722);
const LEAST: f32 = 1e-5;
const MOST: f32 = 8.0;

struct Face {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) levels: vec4<f32>,
}

fn value(style: u32) -> f32 {
    if style == 255u {
        return 0.0;
    }
    let s = style % 64u;
    return values.levels[s / 4u][s % 4u];
}

@vertex
fn vs_relight(@builtin(vertex_index) i: u32, @location(0) rect: vec4<u32>, @location(1) styles: vec4<u32>) -> Face {
    let corner = vec2(f32(i & 1u), f32(i >> 1u));
    let uv = (vec2<f32>(rect.xy) + corner * vec2<f32>(rect.zw)) / atlas.xy;
    let levels = vec4(value(styles.x), value(styles.y), value(styles.z), value(styles.w));
    return Face(vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), levels);
}

// `styles.rs`'s `relit`.
fn relit(light: vec3<f32>, open: f32, was: vec3<f32>, now: vec3<f32>, plain: f32) -> vec3<f32> {
    let before = dot(was, LUMINANCE);
    let after = dot(now, LUMINANCE);
    let ratio = min((after + LEAST * plain) / (before + LEAST), MOST);
    let coloured = 1.0 - min(was.r, min(was.g, was.b)) / max(max(was.r, max(was.g, was.b)), LEAST);
    let turned = (now - was * (after / max(before, LEAST))) * (min(dot(light, LUMINANCE) / max(before, LEAST), MOST) * coloured * coloured);
    let lit = max(light * ratio + turned, vec3(0.0));
    let least = light * (open * plain);
    return select(lit, least, dot(lit, LUMINANCE) < dot(least, LUMINANCE));
}

@fragment
fn fs_relight(in: Face) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(in.clip.xy);
    let light = textureLoad(baked, texel, 0);
    var was = vec3(0.0);
    var now = vec3(0.0);
    for (var k = 0; k < i32(atlas.w); k++) {
        let s = textureLoad(samples, texel, k, 0).rgb * atlas.z;
        was += s;
        now += s * in.levels[k];
    }
    // (A sum under none is white: the engine's wraps.)
    now = select(now, vec3(1.0), now < vec3(0.0));
    return vec4(relit(light.rgb, light.a, curve_light(was), curve_light(now), values.plain.x), light.a);
}
