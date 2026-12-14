// csgo_simple_3layer_parallax as CS2 draws it at the highest preset's shader quality (its
// compiled programs: the base and S_TINT_MASK static combos): a window's glass over two layers
// behind it, each shifted by the view across its depth (refracted by the glass's normal, blurred
// by its roughness), lit as csgo_lightmappedgeneric lights, the layers glowing where the glass
// lets them through.

struct Material {
    // g_vColorTint (rgb), 0
    color_tint: vec4<f32>,
    // g_vTexCoordXform0, g_vTexCoordXform1: rows (xy, offset in w)
    xform0: vec4<f32>,
    xform1: vec4<f32>,
    // g_vTexCoordScrollSpeed (xy), g_flMetalness, g_flReflectance
    scroll: vec4<f32>,
    // Each layer's g_vLayerNEmissiveTint (rgb), g_flLayerNEmissiveLevel; its
    // g_flLayerNRefractionAmount, g_flLayerNRoughnessBlurMin, …Max, g_flLayerNOffset
    layer1: vec4<f32>,
    layer1_shift: vec4<f32>,
    layer2: vec4<f32>,
    layer2_shift: vec4<f32>,
    // g_flLayer2EmissiveFresnel, 0, 0, 0
    fresnel: vec4<f32>,
    // flags, 1 lightmapped (else probe-lit), 0, 0. Flags: 1 tint mask, 2 back faces' normals,
    // 4 not flipped, 8 fog
    modes: vec4<i32>,
}

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var color: texture_2d<f32>;
@group(1) @binding(2) var layer0_mask: texture_2d<f32>;
@group(1) @binding(3) var layer1_color: texture_2d<f32>;
@group(1) @binding(4) var layer2_color: texture_2d<f32>;
@group(1) @binding(5) var normal_map: texture_2d<f32>;
@group(1) @binding(6) var tint_mask: texture_2d<f32>;
@group(1) @binding(7) var occlusion: texture_2d<f32>;
@group(1) @binding(8) var wrap: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    // The object's colour (linear, the colour tint applied) and opacity.
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
}

const TINT_MASK: i32 = 1;
const BACKFACE_NORMALS: i32 = 2;
const DONT_FLIP: i32 = 4;
const FOG: i32 = 8;

fn has(flag: i32) -> bool {
    return (material.modes.x & flag) != 0;
}

// The vertex program: the UV through the texture transform, scrolled; the object's tint (linear)
// times the colour tint.
fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    var out = placed(v, m, (m * vec4(v.position, 1.0)).xyz);
    out.uv = vec2(dot(v.uv, material.xform0.xy) + material.xform0.w, dot(v.uv, material.xform1.xy) + material.xform1.w) + material.scroll.xy * frame.eye.w;
    out.color = vec4(srgb_to_linear(v.tint.rgb) * material.color_tint.rgb, v.tint.a);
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
    let flip = has(BACKFACE_NORMALS) && !has(DONT_FLIP);
    // The view in the vertex frame: each layer shifted along it by its depth over the view's
    // slant (facing to the 0.7th power).
    let view = normalize(in.world - frame.eye.xyz);
    let slant = 1.0 / dot(view, in.normal);
    let facing = clamp(dot(-view, in.normal), 0.0, 1.0);
    let depth = clamp(pow(facing, 0.7), 0.0, 1.0);
    let sign = select(-1.0, 1.0, in.tangent.w > 0.0);
    let across = vec2(dot(view, in.tangent.xyz), dot(view, cross(in.normal, in.tangent.xyz) * sign));
    let nm = textureSample(normal_map, wrap, in.uv);
    let t = decode_normal(nm.xy);
    let tn = tangent_normal(t, flip, front);
    let n = to_world_normal(tn, in, flip, front);
    let rough = nm.z;
    let s1 = material.layer1_shift;
    let s2 = material.layer2_shift;
    let l1 = textureSampleBias(layer1_color, wrap, t.xy * s1.x + in.uv + across * (s1.w * depth * slant), mix(s1.y, s1.z, rough));
    let l2 = textureSampleBias(layer2_color, wrap, t.xy * s2.x + in.uv + across * (s2.w * depth * slant), mix(s2.y, s2.z, rough)).rgb;
    let mask0 = textureSample(layer0_mask, wrap, in.uv).x;
    let c = mix(mix(l2, l1.rgb, vec3(l1.w)), textureSample(color, wrap, in.uv).rgb, vec3(mask0));
    let mask = select(1.0, textureSample(tint_mask, wrap, in.uv).x, has(TINT_MASK));
    let tint = mix(vec3(1.0), in.color.rgb, vec3(mask));
    let albedo = mix(c, c * in.color.rgb, vec3(mask));
    let metal = material.scroll.z * mask0;
    let f0 = mix(vec3(material.scroll.w), albedo, vec3(metal));
    let ao = textureSample(occlusion, wrap, in.uv).x;
    let lightmapped = material.modes.y == 1;
    let l = shade(in, front, Shaded(f0, n, n, tn, vec2(rough), ao, 0.0, 0.0, lightmapped, flip, flip, true, true, false, false, false, false, true));
    var light = composed(l, albedo, metal);
    // The layers' glow where the glass lets them through (the back one's by the facing's power).
    let glow2 = l2 * clamp(pow(facing, material.fresnel.x), 0.0, 1.0) * material.layer2.rgb * material.layer2.w * tint;
    let glow1 = l1.rgb * material.layer1.rgb * material.layer1.w * tint;
    light += mix(glow2, glow1, vec3(l1.w)) * (1.0 - mask0);
    if has(FOG) {
        light = fogged(light, in.world);
    }
    return vec4(light, in.color.a);
}
