// csgo_glass as CS2 draws it at the highest preset's shader quality (its compiled base program):
// a pane's dust and reflections over what is behind it, which it lets through tinted along the
// refracted path and less the Fresnel reflection; its output the light it gives and, in alpha,
// how much of what is behind passes (drawn by the glass pass: one, source alpha).

struct Material {
    // g_flTranslucencyRemap (xy), g_flModelTintAmount, g_flReflectance
    remap: vec4<f32>,
    // flags, 1 lightmapped (else probe-lit), 0, 0. Flags: 1 back faces' normals, 2 not flipped,
    // 4 fog
    modes: vec4<i32>,
}

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var tint_color: texture_2d<f32>;
@group(1) @binding(2) var normal_map: texture_2d<f32>;
@group(1) @binding(3) var dust: texture_2d<f32>;
@group(1) @binding(4) var wrap: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    // The object's tint (linear) and opacity.
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
}

const BACKFACE_NORMALS: i32 = 1;
const DONT_FLIP: i32 = 2;
const FOG: i32 = 4;

fn has(flag: i32) -> bool {
    return (material.modes.x & flag) != 0;
}

fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    var out = placed(v, m, (m * vec4(v.position, 1.0)).xyz);
    out.uv = v.uv;
    out.color = vec4(srgb_to_linear(v.tint.rgb), v.tint.a);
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
    let vn = vertex_normal(in, flip, front);
    let nm = textureSample(normal_map, wrap, in.uv);
    let tn = tangent_normal(decode_normal(nm.xy), flip, front);
    let n = to_world_normal(tn, in, flip, front);
    let v = normalize(frame.eye.xyz - in.world);
    // The dust's opacity remapped; the glass's tint by the object's.
    let d = textureSample(dust, wrap, in.uv);
    let r = material.remap;
    let opacity = clamp(d.w * in.color.a, 0.0, 1.0) * (r.y - r.x) + r.x;
    let tc = textureSample(tint_color, wrap, in.uv);
    let tint = tc.rgb * mix(vec3(1.0), in.color.rgb, vec3(r.z));
    let f0 = vec3(r.w);
    let lightmapped = material.modes.y == 1;
    let l = shade(in, front, Shaded(f0, n, n, tn, vec2(nm.z * in.color.a), 1.0, 0.0, 0.0, lightmapped, flip, flip, true, true, false, false, true, true, false));
    // The light the dust gives back: the direct, the baked share the indirect specular leaves,
    // and the light through the back by the tint's alpha and the opacity.
    let lit = l.direct + l.baked + l.transmitted * (tc.w * opacity);
    var light = opacity * d.rgb * lit + l.highlights + l.reflected;
    // What passes: past the Fresnel reflection, tinted along the refracted path (a 1.5 index),
    // past the dust; some of it scattered by the dust toward the eye.
    let nv = max(0.0, dot(v, vn));
    let cos_t = sqrt(1.0 - 0.44444445 * (1.0 - nv * nv));
    var through = (1.0 - mix(0.04, 1.0, pow(1.0 - max(0.0, dot(v, n)), 5.0))) * pow(tint, vec3(1.0 / max(0.01, cos_t))) * (1.0 - opacity);
    light += through * opacity * d.rgb * lit * pow(tint, vec3(1.6));
    if has(FOG) {
        let fogs = glass_fogged(light, through, in.world, 1.0 - opacity);
        light = fogs.light;
        through = fogs.through;
    }
    return vec4(light, dot(through, vec3(0.2125, 0.7154, 0.0721)));
}

struct Fogged {
    light: vec3<f32>,
    through: vec3<f32>,
}

// The fogs over a pane (without their near and height limits): each mixing its colour in by its
// amount where the pane is clear, and dimming what passes by it.
fn glass_fogged(light: vec3<f32>, through: vec3<f32>, world: vec3<f32>, clear: f32) -> Fogged {
    var out = Fogged(light, through);
    let d = world - frame.eye.xyz;
    let g = frame.gradient_fog;
    if g[2].w > 0.0 {
        let t = clamp(g[0].xy + g[0].zw * vec2(length(d), world.z), vec2(0.0), vec2(1.0));
        let amount = pow(t.x, g[1].x) * pow(t.y, g[1].y) * g[2].w;
        out.through *= 1.0 - amount;
        out.light = mix(out.light, g[2].rgb, vec3(amount * clear));
    }
    let f = frame.fog;
    if f[3].y != 0.0 {
        let amount = clamp(pow(max(0.0, length(d) * f[0].y + f[0].x), f[0].w), 0.0, 1.0) * clamp(pow(max(0.0, world.z * f[1].y + f[1].x), f[1].z), 0.0, 1.0);
        let opacity = clamp(amount, 0.0, 1.0) * f[2].w;
        let sky = textureSampleLevel(fog_sky, clamp_linear, normalize(d), f[1].w * clamp(1.0 - amount * f[0].z, 0.0, 1.0)).rgb * f[3].x;
        out.through *= 1.0 - opacity;
        out.light = mix(out.light, sky, vec3(opacity * clear));
    }
    return out;
}
