// csgo_simple as CS2 draws it at the highest preset's shader quality (its compiled programs: the
// S_METALNESS_TEXTURE and S_AMBIENT_OCCLUSION_TEXTURE static combos and the vertex program's
// S_PAINT_VERTEX_COLORS in one module): its colour tinted, its metalness the colour's alpha (else
// the material's), lit as csgo_lightmappedgeneric lights.

struct Material {
    // g_vColorTint (rgb), g_flModelTintAmount
    color_tint: vec4<f32>,
    // g_vTexCoordXform0, g_vTexCoordXform1: rows (xy, offset in w)
    xform0: vec4<f32>,
    xform1: vec4<f32>,
    // g_vTexCoordScrollSpeed (xy), g_flMetalness, g_flReflectance
    scroll: vec4<f32>,
    // g_vTexCoordScaleByModelU, g_vTexCoordScaleByModelV: the model's per-axis scale (and 1)
    // weighting the UV's scale
    scale_u: vec4<f32>,
    scale_v: vec4<f32>,
    // flags, 1 lightmapped (else probe-lit), 0, 0. Flags: 1 metalness from the colour's alpha,
    // 2 the vertex colour painted, 4 the UV scaled by the model's scale, 8 back faces' normals,
    // 16 not flipped, 32 fog
    modes: vec4<i32>,
}

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var color: texture_2d<f32>;
@group(1) @binding(2) var normal_map: texture_2d<f32>;
@group(1) @binding(3) var occlusion: texture_2d<f32>;
@group(1) @binding(4) var wrap: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    // The object's colour (linear, the material's tint applied, painted by the vertex colour)
    // and opacity.
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
}

const METALNESS_TEXTURE: i32 = 1;
const PAINT_VERTEX_COLORS: i32 = 2;
const SCALE_BY_MODEL: i32 = 4;
const BACKFACE_NORMALS: i32 = 8;
const DONT_FLIP: i32 = 16;
const FOG: i32 = 32;

fn has(flag: i32) -> bool {
    return (material.modes.x & flag) != 0;
}

// The vertex program: with `g_bTexCoordScaleByModel` the UV (its V from the bottom) scaled by
// the model's scale along its axes; then through the texture transform, scrolled; the model's
// tint by its amount times the colour tint, painted by the vertex colour where any is.
fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    var out = placed(v, m, (m * vec4(v.position, 1.0)).xyz);
    var uv = v.uv;
    if has(SCALE_BY_MODEL) {
        let up = 1.0 - uv.y;
        if uv.x >= 0.0 || up >= 0.0 {
            let s = vec4(length(m[0].xyz), length(m[1].xyz), length(m[2].xyz), 1.0);
            uv = vec2(uv.x * dot(s, material.scale_u), 1.0 - up * dot(s, material.scale_v));
        }
    }
    out.uv = vec2(dot(uv, material.xform0.xy) + material.xform0.w, dot(uv, material.xform1.xy) + material.xform1.w) + material.scroll.xy * frame.eye.w;
    var c = vec4(mix(vec3(1.0), srgb_to_linear(v.tint.rgb), vec3(material.color_tint.w)) * material.color_tint.rgb, v.tint.a);
    if has(PAINT_VERTEX_COLORS) && any(v.vcolor != vec4(0.0)) {
        c *= v.vcolor;
    }
    out.color = c;
    return out;
}

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    return transformed(v);
}

@vertex
fn vs_skybox(v: VertexIn) -> VertexOut {
    return skyboxed(transformed(v));
}

@fragment
fn fs_depth(in: VertexOut) {
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if frame.mirror.y > 0.5 && in.world.z < frame.mirror.x - 1.0 {
        discard;
    }
    let tex = textureSample(color, wrap, in.uv);
    let flip = has(BACKFACE_NORMALS) && !has(DONT_FLIP);
    let nm = textureSample(normal_map, wrap, in.uv);
    let tn = tangent_normal(decode_normal(nm.xy), flip, front);
    let n = to_world_normal(tn, in, flip, front);
    let albedo = tex.rgb * in.color.rgb;
    let metal = select(material.scroll.z, tex.w, has(METALNESS_TEXTURE));
    let f0 = mix(vec3(material.scroll.w), albedo, vec3(metal));
    let ao = textureSample(occlusion, wrap, in.uv).x;
    let lightmapped = material.modes.y == 1;
    let l = shade(in, front, Shaded(f0, n, n, tn, vec2(nm.z), ao, 0.0, 0.0, lightmapped, flip, flip, true, true, false, false, false, false, true));
    var light = composed(l, albedo, metal);
    if has(FOG) {
        light = fogged(light, in.world);
    }
    return vec4(light, in.color.a);
}
