// csgo_foliage as CS2 draws it at the highest preset's shader quality (its compiled programs: the
// vertex animation's static combos, S_ALPHA_TEST, S_TINT_MASK and S_TRANSMISSIVE_BACKFACE_NDOTL
// in one module): the plant moved by the world's wind through its noise, its colour adjusted and
// tinted, lit as csgo_lightmappedgeneric lights with the light passing through its back
// coloured by its transmissive colour, its occlusion and height gradient from the vertex colour.

struct Material {
    // g_vColorTint (rgb), g_flModelTintAmount
    color_tint: vec4<f32>,
    // g_vTexCoordXform0, g_vTexCoordXform1: rows (xy, offset in w)
    xform0: vec4<f32>,
    xform1: vec4<f32>,
    // g_vTexCoordScrollSpeed (xy), 0, 0
    scroll: vec4<f32>,
    // S_VERTEX_ANIMATION 1: g_flSwayAmount, g_flSwayFalloff, g_flSwaySpeed, g_flSwayNoiseScale;
    // the flutter's
    sway: vec4<f32>,
    flutter: vec4<f32>,
    // S_VERTEX_ANIMATION 2: g_vNoise1Speed (xyz), g_flNoise1Strength; g_vNoise1Scale (xyz),
    // g_flNoise1MaskFalloff; the second noise's
    noise1: vec4<f32>,
    noise1_scale: vec4<f32>,
    noise2: vec4<f32>,
    noise2_scale: vec4<f32>,
    // g_mTextureColorAdjust, g_mTransmissiveTextureColorAdjust: colour → colour (w 1)
    color_adjust: mat4x4<f32>,
    transmissive_adjust: mat4x4<f32>,
    // g_fTextureRoughnessContrast, g_fTextureRoughnessBrightness, g_fTextureNormalContrast,
    // g_flReflectance
    surface: vec4<f32>,
    // g_flVertexAmbientOcclusionAmount, g_flVertexAmbientOcclusionPower,
    // g_flHeightGradientAmount, g_flHeightGradientPower
    occlusion: vec4<f32>,
    // g_flAlphaTestReference, g_flGrazingAngleMask, g_flAlphaBoostStrength,
    // g_flAlphaBoostDistance
    alpha: vec4<f32>,
    // S_VERTEX_ANIMATION, flags, 1 lightmapped (else probe-lit), 0. Flags: 1 the noise by the
    // world's wind, 2 alpha test, 4 back faces' normals, 8 not flipped, 16 fog, 32 transmissive,
    // 64 its sun shadow on the transmission, 128 the albedo transmitted, 256 the transmissive
    // colour adjusted
    modes: vec4<i32>,
}

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var color: texture_2d<f32>;
@group(1) @binding(2) var normal_map: texture_2d<f32>;
@group(1) @binding(3) var occlusion: texture_2d<f32>;
@group(1) @binding(4) var transmissive: texture_2d<f32>;
@group(1) @binding(5) var tint_mask: texture_2d<f32>;
@group(1) @binding(6) var wrap: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    // The object's colour (linear, the material's tint applied) and opacity.
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    // The unmoved vertex normal, at the samples' centroid (read where the other overshoots).
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
    // The vertex colour: the sway's mask (r), its phase (g), the flutter's mask (b), the
    // occlusion (a).
    @location(10) vcolor: vec4<f32>,
}

const ENV_WIND: i32 = 1;
const ALPHA_TEST: i32 = 2;
const BACKFACE_NORMALS: i32 = 4;
const DONT_FLIP: i32 = 8;
const FOG: i32 = 16;
const TRANSMISSIVE: i32 = 32;
const TRANSMISSIVE_SHADOWS: i32 = 64;
const ALBEDO_TRANSMITTED: i32 = 128;
const ADJUST_TRANSMISSIVE: i32 = 256;

fn has(flag: i32) -> bool {
    return (material.modes.y & flag) != 0;
}

fn noise_at(p: vec3<f32>) -> vec3<f32> {
    return textureSampleLevel(foliage_noise, trilinear_wrap, p, 0.0).xyz;
}

// S_VERTEX_ANIMATION 1: world point `q` blown by the world's wind through the noise, its
// gusts and swirl swaying the plant by the vertex colour's mask (r, by the falloff's power)
// and phase (g), its leaves fluttering by the other mask (b).
fn blown(q: vec3<f32>, c: vec4<f32>) -> vec3<f32> {
    let t = frame.eye.w;
    let s = material.sway;
    let f = material.flutter;
    let phase = 2.0 * c.y - 1.0;
    let strength = frame.wind.w;
    let at = (q + vec3(phase * 100.0, 0.0, phase * 50.0)) * (vec3(0.00075, 0.00075, 0.00005) * s.w) + vec3(-0.3, 0.0, -0.03) * s.z * t;
    let gust = clamp(pow(noise_at(at * vec3(0.4, 0.4, 0.125)).z, 2.0) * 1.5, 0.0, 1.0);
    let n = (noise_at(at) - 0.5) * 2.0;
    let swirl = vec3(n.xy, n.y * 0.5) * 0.5;
    let sway = (swirl * gust + frame.wind.xyz) * pow(c.x, s.y) * strength * 150.0 * s.x * gust;
    let fat = (q + vec3(phase * 10.0, phase * 5.0, phase * 5.0)) * (vec3(0.0025, 0.0025, 0.0005) * f.w) + vec3(-0.35, 0.0, 0.1) * f.z * t;
    let wobble = (noise_at(fat) - 0.5) * 2.0;
    let flutter = (wobble * frame.wind.xyz + wobble * swirl) * strength * 25.0 * f.x * pow(c.z, f.y);
    return q + sway - vec3(0.0, 0.0, length(sway.xy * 0.314)) + flutter - vec3(0.0, 0.0, length(flutter.xy) * 0.314);
}

// S_VERTEX_ANIMATION 2: world point `q` moved by two noises scrolling through it, each by its
// mask (the vertex colour's r, b by their falloffs' powers); with `g_bUseEnvWind` each scaled by
// the world's wind's strength, a third of it against the wind.
fn noised(q: vec3<f32>, c: vec4<f32>) -> vec3<f32> {
    let t = frame.eye.w;
    let n1 = (noise_at(q * material.noise1_scale.xyz * 0.001 + material.noise1.xyz * t) - 0.5) * 2.0;
    let n2 = (noise_at(q * material.noise2_scale.xyz * 0.001 + material.noise2.xyz * t) - 0.5) * 2.0;
    var w1 = 1.0;
    var w2 = 1.0;
    if has(ENV_WIND) {
        w1 = mix(0.33, 1.0, dot(n1, frame.wind.xyz)) * frame.wind.w;
        w2 = mix(0.33, 1.0, dot(n2, frame.wind.xyz)) * frame.wind.w;
    }
    return q + n1 * w1 * material.noise1.w * pow(c.x, material.noise1_scale.w) + n2 * w2 * material.noise2.w * pow(c.z, material.noise2_scale.w);
}

fn moved(q: vec3<f32>, c: vec4<f32>) -> vec3<f32> {
    if material.modes.x == 1 {
        return blown(q, c);
    }
    return noised(q, c);
}

// The vertex program: the plant moved (its frame with it: the tangent's end and the normal ×
// tangent's end moved too, the normal their cross product, all as they come out), the UV through
// the texture transform and scrolled, the model's tint (linear) by its amount times the colour
// tint.
fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    let world = (m * vec4(v.position, 1.0)).xyz;
    let c = clamp(v.vcolor, vec4(0.001), vec4(1.0));
    var out: VertexOut;
    if material.modes.x == 0 {
        out = placed(v, m, world);
    } else {
        let n = normalize((m * vec4(v.normal, 0.0)).xyz);
        let t = normalize((m * vec4(v.tangent.xyz, 0.0)).xyz);
        let p = moved(world, c);
        let moved_t = moved(world + t, c) - p;
        let moved_b = moved(world + cross(n, t), c) - p;
        out = placed(v, m, p);
        out.normal = cross(moved_t, moved_b);
        out.normal_c = n;
        out.tangent = vec4(moved_t, v.tangent.w);
    }
    out.uv = vec2(dot(v.uv, material.xform0.xy) + material.xform0.w, dot(v.uv, material.xform1.xy) + material.xform1.w) + material.scroll.xy * frame.eye.w;
    out.color = vec4(mix(vec3(1.0), srgb_to_linear(v.tint.rgb), vec3(material.color_tint.w)) * material.color_tint.rgb, v.tint.a);
    out.vcolor = v.vcolor;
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

// Its depth program's alpha: the colour's, faded where the face turns edge-on (by the grazing
// mask's power) and boosted with distance (up to the boost's strength at its distance).
fn alpha_of(in: VertexOut) -> f32 {
    let face = -normalize(cross(dpdx(in.world), dpdy(in.world)));
    let toward = -normalize(in.world - frame.eye.xyz);
    let boost = mix(1.0, material.alpha.z, clamp(length((in.world - frame.eye.xyz) / material.alpha.w), 0.0, 1.0));
    return textureSample(color, wrap, in.uv).w * pow(abs(dot(toward, face)), material.alpha.y) * boost;
}

// The depth prepass: the alpha-tested texels left out.
@fragment
fn fs_depth(in: VertexOut) {
    if has(ALPHA_TEST) && alpha_of(in) < material.alpha.x {
        discard;
    }
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if frame.mirror.y > 0.5 && in.world.z < frame.mirror.x - 1.0 {
        discard;
    }
    // CS2 draws an alpha-tested material where its depth prepass left depth (an equal depth
    // test); here the same test leaves the same texels out.
    if has(ALPHA_TEST) && alpha_of(in) < material.alpha.x {
        discard;
    }
    let flip = has(BACKFACE_NORMALS) && !has(DONT_FLIP);
    let c = clamp(in.vcolor, vec4(0.001), vec4(1.0));
    let tex = textureSample(color, wrap, in.uv);
    let nm = textureSample(normal_map, wrap, in.uv);
    var t = decode_normal(nm.xy);
    t = vec3(t.xy * material.surface.z, t.z);
    let tn = tangent_normal(t, flip, front);
    let n = to_world_normal(tn, in, flip, front);
    let rough = clamp(((nm.z - 0.5) * material.surface.x + 0.5) * material.surface.y, 0.0, 1.0);
    // The tint where the tint mask lets it (S_TINT_MASK; without one, white: everywhere).
    let tinted = mix(tex.rgb, tex.rgb * in.color.rgb, vec3(textureSample(tint_mask, wrap, in.uv).x));
    let albedo = max((material.color_adjust * vec4(tinted, 1.0)).xyz, vec3(0.0));
    var through = albedo;
    if !has(ALBEDO_TRANSMITTED) {
        var tc = textureSample(transmissive, wrap, in.uv).rgb;
        if has(ADJUST_TRANSMISSIVE) {
            tc = (material.transmissive_adjust * vec4(tc, 1.0)).xyz;
        }
        through = tc * in.color.rgb;
    }
    let o = material.occlusion;
    let ao = textureSample(occlusion, wrap, in.uv).x * mix(1.0, pow(c.w, o.y), o.x);
    let base = albedo * (mix(0.0, pow(c.x, o.w), o.z) + 1.0);
    let lightmapped = material.modes.z == 1;
    let l = shade(in, front, Shaded(vec3(material.surface.w), n, n, tn, vec2(rough), ao, 0.0, 0.0, lightmapped, flip, flip, true, true, false, false, has(TRANSMISSIVE), has(TRANSMISSIVE_SHADOWS), true));
    var light = composed(l, base, 0.0) + l.transmitted * through;
    if has(FOG) {
        light = fogged(light, in.world);
    }
    return vec4(light, 1.0);
}
