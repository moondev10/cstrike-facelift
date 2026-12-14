// cables (`cables.vfx`, C_OP_RenderCables' material) as CS2 draws it at the highest preset's
// shader quality: the rope's tube (its particles' Catmull-Rom path, `map/cs2.rs`' ropes) at least
// as thick as `r_csgo_cable_pixel_radius_clamp` pixels (S_CLAMP_MIN_RADIUS), its opacity the
// share of that its own radius is (at least a quarter); its colour by the particles' tint, metal
// in its alpha, its normal map's roughness, its occlusion, lit as csgo_lightmappedgeneric lights
// probe-lit surfaces. Drawn over the frame (source alpha, inverse source alpha) after its depth.

struct Material {
    // g_flReflectance, 0, 0, 0
    surface: vec4<f32>,
    // flags, 0, 0, 0. Flags: 1 the radius clamp, 2 fog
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
    // The particles' tint (linear) and the opacity.
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
}

const CLAMP_MIN_RADIUS: i32 = 1;
const FOG: i32 = 2;

fn has(flag: i32) -> bool {
    return (material.modes.x & flag) != 0;
}

// The vertex program: the tube's ring point (`position` its surface at the rope's own radius,
// `uv2.x` in its own units, along `normal` from the path) pushed out to the clamped radius,
// `frame.cables.x` of a unit per unit ahead of the eye (in the 3D skybox's units there, the same
// share); the tint (the particles' sRGB colour, made linear twice as `cables.vfx` makes it) with
// the opacity cut to the radius's share of the clamped one.
fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    let along = (m * vec4(v.normal, 0.0)).xyz;
    let scale = length(along);
    let n = along / max(scale, 1e-6);
    let radius = v.uv2.x * scale;
    let centre = (m * vec4(v.position, 1.0)).xyz - n * radius;
    var drawn = radius;
    if has(CLAMP_MIN_RADIUS) {
        drawn = max(radius, abs(dot(centre - frame.eye.xyz, frame.forward.xyz)) * frame.cables.x);
    }
    var out = placed(v, m, centre + n * drawn);
    out.uv = v.uv;
    let tint = srgb_to_linear(srgb_to_linear(v.vcolor.rgb));
    out.color = vec4(tint, v.vcolor.a * max(0.25, radius / max(drawn, 1e-6)));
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
    let nm = textureSample(normal_map, wrap, in.uv);
    let tn = tangent_normal(decode_normal(nm.xy), false, front);
    let n = to_world_normal(tn, in, false, front);
    let albedo = tex.rgb * in.color.rgb;
    let metal = tex.w;
    let f0 = mix(vec3(material.surface.x), albedo, vec3(metal));
    let ao = textureSample(occlusion, wrap, in.uv).x;
    let l = shade(in, front, Shaded(f0, n, n, tn, vec2(nm.z), ao, 0.0, 0.0, false, false, false, true, true, false, false, false, false, true));
    var light = composed(l, albedo, metal);
    if has(FOG) {
        light = fogged(light, in.world);
    }
    return vec4(light, in.color.a);
}
