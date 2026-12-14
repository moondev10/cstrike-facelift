// csgo_water_fancy as CS2 draws it at the highest preset's shader quality (its compiled programs
// with screen-space reflections, refraction, caustics and interaction effects): the surface
// lifted by its plane offset and seen through the frame behind it (`crate::refraction`, the
// opaque frame's light and depth), its waves' normals and heights summed over iterations, rain
// rings, foam and floating debris; what lies under it refracted along the waves, lit by caustics
// and fogged by the water's depth; the sun's and the lights' light on the surface, the
// environment maps' and the screen's reflections. Its output replaces what is behind it.
//
// The interaction effects map (client.dll's "WaterEffects" target) holds its clear value
// (0.5, 0.5, 0.5, 0: `xmmword_181D264E0`) with nothing drawn into it, which leaves its terms
// at zero; the MBOIT moments (`g_tZerothMoment`, `g_tMoitFinal`) likewise hold none.

struct Material {
    // [g_flWaterPlaneOffset, g_flRainStrength, g_flEdgeHardness, g_flEdgeShapeEffect]
    surface: vec4<f32>,
    // [g_vMapUVMin, g_vMapUVMax]
    map_uv: vec4<f32>,
    // [g_flSkyBoxFadeRange, g_flReflectionDistanceEffect, g_flEnvironmentMapBrightness,
    // g_flReflectance]
    reflect: vec4<f32>,
    // [g_vRoughness, g_flWaterRoughnessMin, g_flWaterRoughnessMax]
    rough: vec4<f32>,
    // [g_flFoamMin, g_flFoamMax, g_flFoamScale, g_flFoamWobble]
    foam: vec4<f32>,
    // g_vFoamColor
    foam_color: vec4<f32>,
    // [g_flDebrisMin, g_flDebrisMax, g_flDebrisScale, g_flDebrisWobble]
    debris: vec4<f32>,
    // g_vDebrisTint, g_flDebrisReflectance
    debris_tint: vec4<f32>,
    // [g_flDebrisOilyness, g_flDebrisNormalStrength, g_flDebrisEdgeSharpness, 0]
    debris_misc: vec4<f32>,
    // [g_vWaveScale, g_flWaterInitialDirection, g_flWavesSpeed]
    waves: vec4<f32>,
    // [g_flWavesHeightOffset, g_flWavesSharpness, g_flWavesNormalStrength, g_flWavesNormalJitter]
    wave_shape: vec4<f32>,
    // [g_flLowFreqWeight, g_flMedFreqWeight, g_flHighFreqWeight, g_flWavesPhaseOffset]
    wave_weights: vec4<f32>,
    // g_vWaterFogColor, g_flWaterFogStrength
    fog: vec4<f32>,
    // g_vWaterDecayColor, g_flWaterDecayStrength
    decay: vec4<f32>,
    // [g_flWaterMaxDepth, g_flWaterFogShadowStrength, g_flUnderwaterDarkening,
    // g_flRefractionLimit]
    depth: vec4<f32>,
    // [g_flFresnelExponent, g_flSpecularPower, g_flSpecularNormalMultiple, 0]
    specular: vec4<f32>,
    // [g_flSpecularBloomBoostStrength, g_flSpecularBloomBoostThreshold, g_flSSRBoostThreshold,
    // g_flSSRBoost]
    boost: vec4<f32>,
    // g_vCausticsTint, g_flCausticsStrength
    caustics_tint: vec4<f32>,
    // [g_flCausticUVScaleMultiple, g_flCausticDistortion, g_flCausticSharpness,
    // g_flCausticDepthFallOffDistance]
    caustics: vec4<f32>,
    // [g_flSSRStepSize, g_flSSRSampleJitter, g_flSSRMaxThickness, g_flSSRBrightness]
    ssr: vec4<f32>,
    // [g_flCausticShadowCutOff, 0, 0, 0]
    misc: vec4<f32>,
    // [flags, g_nWaveIterations, g_nSSRMaxForwardSteps, 1 lightmapped (else the light around
    // the map)]. Flags: 1 back faces' normals, 2 not flipped, 4 fog, 8 triplanar caustics.
    modes: vec4<i32>,
}

@group(1) @binding(0) var<uniform> material: Material;
// g_tWavesNormalHeight (normal xy, height z), g_tFoam (normal xy, foam z), g_tDebris (colour,
// height in alpha), g_tDebrisNormal, g_tBlueNoise.
@group(1) @binding(1) var waves_map: texture_2d<f32>;
@group(1) @binding(2) var foam_map: texture_2d<f32>;
@group(1) @binding(3) var debris_map: texture_2d<f32>;
@group(1) @binding(4) var debris_normal_map: texture_2d<f32>;
@group(1) @binding(5) var blue_noise: texture_2d<f32>;
@group(1) @binding(6) var wrap: sampler;

// The frame behind the water (`crate::refraction`): its light and its depth.
@group(3) @binding(0) var refraction: texture_2d<f32>;
@group(3) @binding(1) var scene_depth_map: texture_2d<f32>;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
}

const BACKFACE_NORMALS: i32 = 1;
const DONT_FLIP: i32 = 2;
const FOG: i32 = 4;
const TRIPLANAR_CAUSTICS: i32 = 8;

fn has(flag: i32) -> bool {
    return (material.modes.x & flag) != 0;
}

fn lum(c: vec3<f32>) -> f32 {
    return dot(c, vec3(0.2125, 0.7154, 0.0721));
}

// The vertex program: the surface lifted along its normal by the plane offset and slid against
// the view across it (by its slope from the eye, at most 20 units' worth) by as much.
@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    let p = (m * vec4(v.position, 1.0)).xyz;
    let n = normalize((m * vec4(v.normal, 0.0)).xyz);
    let towards = -normalize(p - frame.eye.xyz);
    let slide = (-towards.xy / towards.z) * 0.7;
    let offset = material.surface.x;
    let lifted = p + n * offset;
    return placed(v, m, vec3(lifted.xy - normalize(slide) * clamp(length(slide), 0.0, 20.0) * offset, lifted.z));
}

// The 3D skybox's view draws it unlifted.
@vertex
fn vs_skybox(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    return skyboxed(placed(v, m, (m * vec4(v.position, 1.0)).xyz));
}

@fragment
fn fs_depth(in: VertexOut) {
}

// The frame's depth behind the water at screen `uv` (its texel).
fn scene_depth(uv: vec2<f32>) -> f32 {
    let size = vec2<i32>(textureDimensions(scene_depth_map));
    return textureLoad(scene_depth_map, clamp(vec2<i32>(floor(uv * vec2<f32>(size))), vec2(0), size - 1), 0).r;
}

// The point at screen `uv` and depth `d`.
fn scene_at(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let p = frame.to_world * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    return p.xyz / p.w;
}

// How far ahead of the eye `p` is (the view's depth, CS2's view space's −z).
fn ahead(p: vec3<f32>) -> f32 {
    return dot(p - frame.eye.xyz, frame.forward.xyz);
}

// Where `p` is on the screen.
fn on_screen(p: vec3<f32>) -> vec2<f32> {
    let c = frame.view_proj * vec4(p, 1.0);
    let ndc = c.xy / c.w;
    return vec2(ndc.x, -ndc.y) * 0.5 + 0.5;
}

// A normal with its view space's up and depth components doubled (CS2's view space: x right, y
// up, z back).
fn squashed(n: vec3<f32>) -> vec3<f32> {
    let f = frame.forward.xyz;
    let u = frame.up.xyz;
    let r = cross(f, u);
    return normalize(r * dot(n, r) + u * (2.0 * dot(n, u)) + f * (2.0 * dot(n, f)));
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let m = material;
    let flip = has(BACKFACE_NORMALS) && !has(DONT_FLIP);
    let vn = normalize(select(in.normal, in.normal * select(-1.0, 1.0, front), flip));
    let world = in.world;
    let eye = frame.eye.xyz;
    let time = frame.eye.w;
    let noise_size = vec2<i32>(textureDimensions(blue_noise));
    let noise = textureLoad(blue_noise, vec2<i32>(in.clip.xy) & (noise_size - 1), 0);
    let jitter = noise.xy - 0.5;
    let screen = in.clip.xy * frame.screen.xy;
    let to = world - eye;
    let dir = normalize(to);
    let v = -dir;
    let dist = length(to);
    // Down through the surface's plane per unit of height, toward the eye.
    let parallax = vec3(v.xy / v.z, sqrt(v.z));
    let slope = -v.xy / (v.z + 0.25);

    // What lies under it straight behind: its depth, light and place; how deep the water is
    // there along the view (hundreds of units), a little less where it is bright.
    let under_d = scene_depth(screen);
    let under = textureSample(refraction, clamp_linear, screen);
    let glow = clamp(lum(under.rgb), 0.0, 0.4) * -0.03;
    let under_at = scene_at(screen, under_d);
    let deep0 = max(ahead(under_at) - ahead(world), 0.0) * 0.01 + glow;
    let shallow = max(0.0, deep0 - 0.02);
    let slant = deep0 * v.z;

    var map_uv = (world.xy - m.map_uv.xy) / (m.map_uv.zw - m.map_uv.xy);
    map_uv.y = 1.0 - map_uv.y;
    let rough = max(0.0, mix(m.rough.z, m.rough.w, in.paint.x));
    let debris_amount = max(0.0, mix(m.debris.x, m.debris.y, in.paint.z));
    let foam_amount = max(0.0, mix(m.foam.x, m.foam.y, in.paint.y));

    // The waves: each iteration's normal and height read twice (the second time moved by the
    // first's height along the view and pushed along its slope), scaled by its frequency's
    // weight, its scale and drift turning and shrinking each time.
    let wave_uv = (world + parallax * (0.5 - m.surface.x)).xy * 0.033333335;
    let du = dpdx(wave_uv);
    let dv = dpdy(wave_uv);
    let far = 0.5 * pow(max(dot(du, du), dot(dv, dv)), 0.1) * m.reflect.y;
    let bias = -clamp(far, 0.0, 0.5);
    let iterations = u32(m.modes.y);
    var shift = vec2(0.0);
    var scale = m.waves.xy;
    var wave_n = vec3(0.0, 0.0, 1.0);
    var height = 0.0;
    var push = vec2(0.0);
    var angle = m.waves.z;
    for (var i = 0u; i < iterations; i++) {
        let t = f32(i) / (f32(iterations) - 1.0) * 2.0;
        let w = mix(mix(m.wave_weights.x, m.wave_weights.y, clamp(t, 0.0, 1.0)), m.wave_weights.z * rough, clamp(t - 1.0, 0.0, 1.0));
        let drift = vec2(sin(angle), cos(angle)) * (time * m.waves.w * 0.5) * sqrt(vec2(1.0) / scale);
        let s1 = textureSampleBias(waves_map, wrap, (wave_uv + shift * 3.0 + push) / scale + drift, bias).xyz - 0.5;
        let len = length(scale);
        let ratio = vec2(min(1.0, scale.y / scale.x), min(1.0, scale.x / scale.y));
        let w01 = w * 0.1;
        let dshift = -slope * (s1.z * w * len * 0.01) * m.wave_shape.x * rough;
        let dpush = s1.xy * 2.0 * ratio * w01 * m.wave_shape.y * scale * m.wave_weights.w;
        let s2 = textureSampleBias(waves_map, wrap, (wave_uv + (shift + dshift) * 3.0 + push + dpush) / scale + drift, bias).xyz - 0.5;
        shift += dshift;
        push += dpush;
        height += s2.z * w * len * 0.01;
        wave_n = vec3(wave_n.xy + s2.xy * 2.0 * ratio * w01, wave_n.z);
        scale *= m.wave_weights.w;
        angle += 3.5 / f32(i + 1u);
    }
    let wobble = push * 0.1;
    let waves = wave_n * rough;

    // The bed's normal (from the place under it across the screen), jittered; how much the
    // waves' lift follows the shore.
    let lifted = under_at + parallax * clamp(lum(under.rgb), 0.0, 0.4);
    let bed = -normalize(cross(dpdx(lifted), dpdy(lifted)));
    let bed_n = vec3(bed.xy + jitter * 0.05, bed.z);
    let shape = m.surface.w * clamp(1.2 - bed.z * (1.0 - clamp(slant * 8.0, 0.0, 1.0)), 0.0, 1.0);
    let lift = height * rough * 60.0;
    let rippled = world + parallax * (mix(0.5, lift, shape) - m.surface.x);

    // Rain: two layers of rings in cells, each ring's slope and the drops' splash.
    let rain = m.surface.y * frame.weather.x;
    var drops = vec2(0.0);
    var rings = 0.0;
    var at = world;
    if rain > 0.0 {
        let t6 = time * 6.5;
        let r2 = rain * rain;
        for (var k = 0; k < 2; k++) {
            let kf = f32(k);
            let a = 0.48 * (kf + 0.5);
            let rot = mat2x2<f32>(vec2(cos(a), -sin(a)), vec2(sin(a), cos(a)));
            let tt = t6 + kf * 0.3167;
            let p = rot * (rippled.xy * 0.12) * (0.6 + kf * 0.0661) + vec2(tt * 0.02);
            let q = rot * (fract(p) * 2.0 - 1.0);
            let r = length(q);
            let ring = clamp(1.0 - r, 0.0, 1.0);
            let drop = clamp(1.0 - r * 2.0, 0.0, 1.0);
            let cell = floor(fract(p.x * 0.1) * 10.0);
            let phase = tt + (cell + floor(fract(p.y * 0.1) * 10.0) * (0.2 + cell)) * 8.0;
            let wave = normalize(q) * cos(ring * 40.0 + time * 65.0) * pow(ring, 2.0) * mix(2.0, 0.25, clamp(fwidth(ring) * 20.0, 0.0, 1.0));
            drops += -wave * (clamp((sin((ring * 4.0 + phase) * rain) - (1.0 - 0.2 * r2)) * 2.0, 0.0, 1.0) * ring / r2) * 2.0;
            rings += clamp((sin((drop * 0.25 + phase * 0.5 + 4.0) * rain) - (1.0 - r2 * 0.02)) * 2.0, 0.0, 1.0) * drop / r2 * 0.05;
        }
        at = vec3(world.xy + drops * 0.5, world.z);
    }
    let splash = rings * 400.0;

    // Foam: two reads drifting with the waves and swaying, where the water is not too shallow.
    let foam_at = at + parallax * (mix(0.5, lift, shape * 0.5) - m.surface.x);
    let sway_t = time * 3.0 + sin(time * 0.5) * 0.1;
    let sway = vec2(sin(sway_t + rippled.y * 0.07), cos(sway_t + rippled.x * 0.07));
    let surf = foam_at.xy;
    let foam_uv = surf / m.foam.z;
    let foam_moved = foam_uv + wobble * m.foam.w * 0.5 * (1.0 - foam_amount);
    let stir = 0.05 + splash;
    let into = vec2(clamp(shallow * 10.0, 0.0, 1.0));
    let foam1 = textureSample(foam_map, wrap, mix(foam_uv, foam_moved + sway * stir * 0.03, into));
    let foam2 = textureSample(foam_map, wrap, mix(foam_uv.yx * 0.731, foam_moved.yx * 0.731 + vec2(sin(sway_t + rippled.y * 0.06), cos(sway_t + rippled.x * 0.06)) * stir * 0.02, into));
    let foam_peak = clamp(max(foam1.z, foam2.z) + sin(noise.x) * 0.125, 0.0, 1.0);
    let foam_level = clamp(foam_amount * (1.0 + lift * 0.008), 0.0, 1.0);

    // Debris floating on it: its height against the paint's amount, sunk by the splashes.
    let sunk = pow(splash, 1.5);
    let debris_uv = surf / m.debris.z;
    let debris_wobble = wobble * m.debris.w;
    let into4 = vec2(clamp(shallow * 4.0, 0.0, 1.0));
    let debris_at = mix(debris_uv, debris_uv + debris_wobble * (1.0 - debris_amount) + slope * ((1.0 + sin(splash * 50.0) * 4.0 * clamp(0.1 - sunk, 0.0, 1.0)) * sunk) * 0.1 + sway * (0.1 + splash) * 0.02, into4);
    let deb = textureSampleBias(debris_map, wrap, debris_at, sunk * 3.0);
    let deb_h = (deb.w - 0.5) * 2.0;
    let deb_cut = 1.0 - debris_amount * clamp(1.4 - splash / mix(1.0, 0.4, deb.w), 0.0, 1.0);
    let deb_edge = clamp((deb.w - deb_cut) * m.debris_misc.z, 0.0, 1.0);
    let drowned = max(0.0, 2.0 * sunk - deb_h);
    let floating = clamp(1.0 - drowned * 10.0, 0.0, 1.0) * deb_edge;
    var dn = textureSample(debris_normal_map, wrap, debris_at).xyz - 0.5;
    dn.y = -dn.y;
    let deb_slope = dn.xy * m.debris_misc.y;
    let foam = clamp(foam_level * foam_peak * 0.25 + clamp(foam_level - (1.0 - foam_peak), 0.0, 1.0) * 0.75 - floating, 0.0, 1.0);
    let lift2 = mix(lift, lift * 0.5 + deb_h, floating);
    let surface_at = at + parallax * (mix(0.5, lift2, shape) - m.surface.x);
    let deep1 = max(ahead(under_at) - ahead(surface_at), 0.0) * 0.01 + glow;
    let covered = clamp(deb_edge + foam, 0.0, 1.0);

    // The surface's normal: the waves' (steeper where shallow), the debris', the foam's, the
    // drops'; jittered; bent to the bed's where the water thins to the shore.
    var nxy = waves.xy * 2.0 * m.wave_shape.z * mix(1.0, 2.0, far);
    nxy *= 1.0 + clamp(0.2 - deep1, 0.0, 1.0) * 8.0;
    nxy += deb_slope * floating * 1.5;
    nxy += select(foam1.xy - 0.5, foam2.xy - 0.5, foam2.z > foam1.z) * foam;
    nxy += drops * 0.5;
    nxy *= vec2(1.0) + jitter * 2.0 * m.wave_shape.w;
    let n0 = vec3(nxy, sqrt(1.0 - clamp(dot(nxy, nxy), 0.0, 1.0)));
    let n3xy = n0.xy * 3.0;
    let n3 = vec3(n3xy, sqrt(1.0 - clamp(dot(n3xy, n3xy), 0.0, 1.0)));
    let shore_k = mix(60.0, 120.0, bed_n.z);
    let shore = clamp(clamp((1.0 / shore_k - deep1) * shore_k, 0.0, 1.0) + clamp((0.025 - deep1) * 8.0, 0.0, 1.0) - fwidth(under_d) * 1000.0, 0.0, 1.0) / (1.0 + dist * 0.002) * 0.6;
    let n = normalize(mix(n0, bed_n, vec3(shore)));
    let ns = normalize(mix(n3, bed_n, vec3(shore)));
    let nv = clamp(dot(v, ns), 0.0, 1.0);
    let fresnel = pow(1.0 - nv, m.specular.x);
    let foam_color = m.foam_color.rgb * (1.0 + foam * 0.5);

    // What is seen through it: the screen offset by the surface's slope (as far as the depth
    // allows, less where the bed is near), darkened.
    let across = cross(v, vec3(0.0, 0.0, -1.0));
    let bend = (vec2(dot(ns.xy, across.xy), dot(ns.xy, v.xy)) + jitter * 0.002 * m.fog.w) * min(m.depth.w, deep1);
    let surface_ahead = ahead(surface_at);
    let d1 = scene_depth(screen + bend);
    let offset = bend * clamp((max(ahead(scene_at(screen + bend, d1)) - surface_ahead, 0.0) * 0.01 + glow) * 10.0, 0.0, 1.0);
    let d2 = scene_depth(screen + offset);
    let bed_at = scene_at(screen + offset, d2);
    let extents = vec4(frame.screen.xy * 0.5, vec2(1.0) - frame.screen.xy * 0.5);
    let seen = textureSample(refraction, clamp_linear, clamp(screen + offset, extents.xy, extents.zw));
    let below = pow(seen.rgb, vec3(1.1)) * m.depth.z;

    // Caustics on what is under it where it is bright enough: the waves' heights at the bed
    // (where the sun's ray down through the water lands), distorted, sharpened, over the
    // distance the light travels in the water; their edges split into colours.
    let caustic_light = clamp((lum(below) - m.misc.x) * (2.0 + m.misc.x), 0.0, 1.0);
    let side = cross(frame.forward.xyz, frame.up.xyz);
    let ray = -normalize(frame.up.xyz * offset.y * 2.0 - dir + side * (-offset.x) * 2.0);
    let bottom = eye + ray * (ahead(bed_at) / dot(frame.forward.xyz, ray));
    var sun_way = frame.sun_dir.xyz;
    if has(TRIPLANAR_CAUSTICS) {
        let a = abs(bed_n);
        sun_way = mix(frame.sun_dir.xyz, select(select(vec3(0.0, 1.0, 1.0), vec3(1.0, 0.0, 1.0), a.y < a.x), vec3(0.0, 0.0, 1.0), a.z > max(a.x, a.y)), vec3(0.65));
    }
    let over = foam_at.z - bottom.z;
    let lit_at = mix(bottom + sun_way * sun_way.z * over, surface_at, vec3(clamp(pow(noise.x, 2.0) * m.fog.w * 0.0125, 0.0, 1.0)));
    let travel = distance(lit_at, bottom);
    let floor_uv = lit_at.xy / m.debris.z;
    let silt_tex = textureSampleBias(debris_map, wrap, mix(floor_uv, floor_uv + debris_wobble * deb_cut + slope * drowned * 0.1 + sway * 0.1 * 0.04, into4), over * 0.05);
    let silt_v = clamp((silt_tex.w - deb_cut * 0.9 - deb_edge) * 1.1, 0.0, 1.0);
    let fall = travel / m.caustics.w;
    let near_fall = clamp(1.0 - fall, 0.0, 1.0);
    let reach = caustic_light * clamp(travel * 0.05, 0.0, 1.0) * near_fall;
    let facing_caustics = select(reach * clamp(dot(bed_n, sun_way), 0.0, 1.0), reach, has(TRIPLANAR_CAUSTICS));
    let cuv = lit_at.xy * 0.033333335 * m.caustics.x;
    let sharp = m.caustics.z * (1.0 - clamp(fall, 0.0, 1.0));
    let cbias = (1.0 - sharp) * 6.0;
    var cscale = m.waves.xy;
    var cshift = vec2(0.0);
    var cangle = m.waves.z;
    for (var i = 0u; i < 3u; i++) {
        let c = textureSampleBias(waves_map, wrap, (cuv + cshift) / cscale + vec2(sin(cangle), cos(cangle)) * (time * m.waves.w * 0.5) * sqrt(vec2(1.0) / cscale), cbias).xyz - 0.5;
        cshift += c.xy * 0.5 * m.caustics.y * (vec2(1.0) + cscale) * (0.25 + fall);
        cscale *= m.wave_weights.w;
        cangle += 3.5 / f32(i + 1u);
    }
    cscale = m.waves.xy;
    cangle = m.waves.z;
    var glints = vec3(0.0);
    for (var i = 0u; i < 3u; i++) {
        let t = f32(i) / (f32(iterations) - 1.0) * 2.0;
        let h = textureSampleBias(waves_map, wrap, (cuv + cshift) / cscale + vec2(sin(cangle), cos(cangle)) * (time * m.waves.w * 0.5) * sqrt(vec2(1.0) / cscale), cbias).z;
        let w = clamp(mix(mix(m.wave_weights.x, m.wave_weights.y, clamp(t, 0.0, 1.0)), m.wave_weights.z * rough, clamp(t - 1.0, 0.0, 1.0)), 0.1, 0.4);
        glints += pow(vec3(h), vec3(sharp * 5.0)) * w * (vec3(1.0) + glints * 2.0) * near_fall * sharp * 2.0;
        cscale *= m.wave_weights.w;
        cangle += 3.5 / f32(i + 1u);
    }
    let cg = glints * (1.0 - clamp(silt_v * 2.0, 0.0, 1.0));
    let caustic = pow(max(cg * (vec3(1.0) + vec3(1.25, -0.25, -1.0) * (clamp(dpdx(cg.x) * 200.0, -1.0, 1.0) * clamp(1.0 - cg.x * 3.0, 0.0, 1.0))), vec3(0.001)) * 8.0, vec3(2.5));
    let lit_c = below * (vec3(1.0) + caustic * facing_caustics * frame.sun_color.rgb * m.caustics_tint.rgb * m.caustics_tint.w * 0.1);
    let lum_c = pow(lum(lit_c), 0.2);
    let edge_c = clamp(dpdx(lum_c), -1.0, 1.0) + clamp(dpdy(lum_c), -1.0, 1.0);
    let fringe = f32(i32(sign(edge_c * clamp(abs(edge_c) - 0.1, 0.0, 1.0))));
    let lit_below = select(below, mix(lit_c, lit_c * (vec3(1.0) + vec3(2.5, 0.0, -2.0) * fringe), vec3(clamp(200.0 / dist, 0.0, 1.0) * 0.1)), caustic_light > 0.0);
    let silt = select(0.0, silt_v, caustic_light > 0.0);

    // The water's depth there, its decay and its fog.
    let water_depth = min(m.depth.x, max(ahead(bed_at) - surface_ahead, 0.0) * 0.01 + glow);
    let decay = exp((m.decay.rgb - 1.0) * m.decay.w * water_depth);
    let thick = max(m.fog.w, 0.0);
    let murk = (1.0 - exp(-water_depth * thick)) + (foam_level - clamp(noise.x, 0.0, 1.0) * 0.25) * 0.1;
    let fog_c = mix(m.fog.rgb, foam_color, vec3(foam_level * 0.1)) * mix(decay, vec3(1.0), vec3(clamp(thick * 0.04, 0.0, 1.0)));
    let glint = clamp(dot(-frame.sun_dir.xyz, reflect(-normalize(surface_at - eye), normalize(mix(vn, ns, vec3(m.specular.z * (1.0 + dist * 0.0005)))))), 0.0, 1.0);
    let power = mix(m.specular.y, m.debris_tint.w * 8.0, deb_edge) * mix(2.0, 0.2, clamp(rough, 0.0, 1.0));
    let spec = pow(glint, power) * 0.1 + pow(glint, power * 10.0);
    let clear = 1.0 - murk;
    let open = clamp((1.0 - deb_edge) + drowned, 0.0, 1.0) * clamp(1.0 - foam * 4.0, 0.0, 1.0) * clear;
    let open2 = open * open;
    let sink = mix(1.0, water_depth * 2.0, 0.75);

    // Lit below the surface by as much as it is clear: the baked light, the sun's and the
    // lights' there.
    let shade_at = world - parallax * (vec3(-lift2) + mix(noise.xxx, vec3(noise.xy, 0.0), vec3(0.1)) * 90.0 * open2 + vec3(m.surface.x)) * sink;
    let lm = in.lightmap;
    let lm_at = lm + fwidth(lm) * 1200.0 / dist * nv * -slope * vec2(-1.0, 1.0) * (vec2(lift2 * -2.0) + mix(noise.yy, noise.yx, vec2(0.1)) * 20.0 * open2) * sink;
    var baked: vec3<f32>;
    var texel = vec4(0.0);
    if m.modes.w == 1 {
        baked = baked_light(lm_at, vn, at, n).light;
        texel = baked_shadow_texel_at(lm_at, in.lightmap_hash);
    } else {
        let n1 = vec4(n, 1.0);
        baked = vec3(dot(frame.ambient[0], n1), dot(frame.ambient[1], n1), dot(frame.ambient[2], n1));
    }
    let facing_sun = dot(frame.sun_dir.xyz, n);
    let visible = baked_visibility(texel, frame.sun_dir.w);
    var shadow = 1.0;
    if facing_sun > 0.0 && visible > 0.0 {
        shadow = sun_shadow_at(shade_at, false);
    }
    let sunlit = mix(shadow * visible, visible, open * 0.5);
    var direct = vec3(0.0);
    if facing_sun * sunlit > 0.0 {
        direct = max(0.0, dot(n, frame.sun_dir.xyz)) * frame.sun_color.rgb * sunlit;
    }
    direct += lights_at(shade_at, Brdf(n, n, v, vec3(0.0), 1.0, false, 0.0, -1.0, vec3(0.0)), texel).diffuse;
    let body = (direct + baked) * mix(mix(fog_c * murk * m.depth.y, foam_color, vec3(foam)), deb.rgb * (0.5 + floating * 0.5) * m.debris_tint.rgb, vec3(clamp(deb_edge - drowned, 0.0, 1.0)));
    var color = mix(body, lit_below * decay, vec3(open));
    color = mix(color, fog_c * 4.0 * baked, vec3(murk * clamp((1.0 - covered) + drowned, 0.0, 1.0) * (1.0 - m.depth.y)));

    // The environment maps' reflection along the normal with its view's up and depth doubled,
    // normalized by their own light alone.
    let rn = squashed(normalize(vec3(n.xy * 6.0, n.z)));
    let r = dot(mix(m.rough.xy, vec2(1.0), vec2(clamp(far, 0.0, 0.35))), vec2(0.5));
    let env = environment(at, rn, normalize(eye - at), r, in.env);
    let env_light = env.light * min(1.0 / dot(vec4(rn, 1.0), env.normalization), max(r * frame.env.x + frame.env.y, 1.0)) * m.reflect.z;

    // The screen's reflection: a march from the surface along the reflected view, four steps
    // at a time each 15% longer, hitting where it passes behind the frame's depth within the
    // thickness; faded by how far it went, toward the screen's top, and as the view looks down;
    // the frame read there in four taps (none in a quad that has none), its bright parts
    // boosted.
    let tilt = clamp((frame.forward.z + 0.75) * 4.0, 0.0, 1.0);
    let steps = u32(f32(m.modes.z) * tilt);
    var reflected = env_light;
    if steps > 0u {
        let jit = (noise.x - 0.5) * 2.0 * m.ssr.y;
        let thickness = m.ssr.z + jit;
        let rd = normalize(reflect(normalize(surface_at - eye), rn));
        var step = (m.ssr.x + jit) / (1.0 + far * 2.0) * mix(20.0, 1.0, nv);
        var pos = surface_at;
        var hit_uv = on_screen(surface_at);
        var prev_diff = 0.0;
        var last_t = 0.0;
        var hit_at = 0u;
        var hit = false;
        for (var i = 1u; i <= steps; i += 4u) {
            for (var j = 0u; j < 4u; j++) {
                step *= 1.15;
                pos += rd * step;
                if !hit && i + j <= steps {
                    let uv = on_screen(pos);
                    let diff = ahead(pos) - ahead(scene_at(uv, scene_depth(uv)));
                    let t = clamp(diff / (diff - prev_diff), 0.0, 1.0);
                    if diff >= 0.0 && diff < thickness * step {
                        hit_uv = mix(uv, hit_uv, vec2(t));
                        hit_at = i + j;
                        hit = true;
                    } else {
                        hit_uv = uv;
                    }
                    last_t = t;
                    prev_diff = diff;
                }
            }
            if hit {
                break;
            }
        }
        let along = (f32(select(steps + 1u, hit_at, hit)) - last_t) / f32(steps);
        let strength = clamp(1.0 - pow(along, 4.0), 0.0, 1.0) * clamp(hit_uv.y * 8.0, 0.0, 1.0) * clamp(tilt * 2.0, 0.0, 1.0);
        let none = f32(strength <= 0.0);
        let qx = min(none, none + dpdx(none) * select(1.0, -1.0, (u32(in.clip.x) & 1u) != 0u));
        let qy = min(qx, qx + dpdy(qx) * select(1.0, -1.0, (u32(in.clip.y) & 1u) != 0u));
        var screen_light = vec3(0.0);
        if !(qy > 0.5) {
            let o = along * -0.00390625;
            let c = textureSampleLevel(refraction, clamp_linear, clamp(hit_uv - vec2(along * 0.00390625), vec2(0.0), vec2(1.0)), 0.0).rgb * 0.44444439
                + textureSampleLevel(refraction, clamp_linear, clamp(hit_uv + vec2(0.001953125, o), vec2(0.0), vec2(1.0)), 0.0).rgb * 0.2222222
                + textureSampleLevel(refraction, clamp_linear, clamp(hit_uv + vec2(o, 0.001953125), vec2(0.0), vec2(1.0)), 0.0).rgb * 0.2222222
                + textureSampleLevel(refraction, clamp_linear, clamp(hit_uv + vec2(0.001953125), vec2(0.0), vec2(1.0)), 0.0).rgb * 0.1111111;
            screen_light = (c + normalize(c + 0.001) * max(0.0, lum(c) - m.boost.z) * m.boost.w) * m.ssr.w;
        }
        reflected = mix(env_light, screen_light, vec3(strength));
    }

    // The sun's glint, the reflections by the Fresnel (less over foam and debris), oily debris'
    // shimmer.
    let refl = mix(m.reflect.w, m.debris_tint.w, floating);
    let amount = (fresnel * (1.0 - refl) + refl) * ((1.0 - covered * 0.75) - foam * 2.0) * 1.5;
    color += direct * ((spec + max(0.0, spec - (1.0 - m.boost.y)) * m.boost.x) * mix(1.0, m.debris_tint.w * 0.05, deb_edge)) * amount * frame.sun_color.rgb;
    let hue = fract(fresnel * 20.0 + (deb.w - 0.5) * 8.0 + time * 0.1) * 6.0;
    let sector = floor(hue);
    let fall_h = 0.75 * (1.0 - (hue - sector));
    let rise_h = 0.75 * (hue - sector);
    var oil = vec3(0.75, 0.0, fall_h);
    if sector == 0.0 {
        oil = vec3(0.75, rise_h, 0.0);
    } else if sector == 1.0 {
        oil = vec3(fall_h, 0.75, 0.0);
    } else if sector == 2.0 {
        oil = vec3(0.0, 0.75, rise_h);
    } else if sector == 3.0 {
        oil = vec3(0.0, fall_h, 0.75);
    } else if sector == 4.0 {
        oil = vec3(rise_h, 0.0, 0.75);
    }
    color *= mix(vec3(1.0), baked * 0.75, vec3(clamp(silt * 4.0, 0.0, 1.0) * clear));
    color = mix(color, mix(reflected, reflected * oil, vec3(clamp(drowned * 20.0, 0.0, 1.0) * m.debris_misc.x / (1.0 + dist * 0.005) * clamp(1.0 - slant * 5.0, 0.0, 1.0))), vec3(clamp(amount, 0.0, 1.0)));
    if has(FOG) {
        color = fogged(color, at);
    }
    // Faded out (dithered) toward the map's edges.
    let edge = abs(vec2(0.5) - map_uv) * 2.0;
    if clamp(1.0 - clamp((max(edge.x, edge.y) - (1.0 - m.reflect.x)) / m.reflect.x, 0.0, 1.0), 0.0, 1.0) - noise.x < 0.0 {
        discard;
    }
    // Over what is behind it by how deep it is there, the foam and the debris.
    let shore_dim = mix(1.0, 0.6, clamp(slant * 60.0, 0.0, 1.0) / (1.0 + dist * 0.002));
    let opacity = clamp(m.surface.z * water_depth + foam + (deb_h - 0.5), 0.0, 1.0);
    return vec4(mix(under.rgb * shore_dim, color, vec3(opacity)), 1.0);
}
