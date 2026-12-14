// What csgo_environment and csgo_environment_blend share past their surfaces (their compiled
// programs at the highest preset's shader quality): biplanar mapping and surface-gradient normal
// maps, the painted puddles with their ripples and rain drops, the wet darkening and sheen, the
// snow's glints, and the light through `shade` with microshadowing. Each module's `material`
// has `sets` (z: the flags below and its own above them), `biplanar` (the biplanar scale, w the
// reflectance) and `wetness`; and a `wrap` sampler.

// The wetness and snow constants: [g_fPuddleStrength, g_fPuddleSedimentHeight,
// g_fPuddleSedimentOpacity, g_fPuddleRoughness] [g_fPuddleBlendSoftness, g_fWetEdgeStrength,
// g_fWetEdgeSpread, g_fWetnessStrength] [g_vPuddleSedimentColor, g_fRainStrength]
// [g_fRippleStrength, g_flSnowGlintIntensity, g_flSnowGlintSparkle, g_flSnowGlintTwinkleAmount]
// [g_flSnowGlintTwinkleSpeed, 0, 0, 0]
struct Wetness {
    puddle: vec4<f32>,
    wet: vec4<f32>,
    sediment: vec4<f32>,
    ripple: vec4<f32>,
    glint: vec4<f32>,
}

const WETNESS: i32 = 2;
const PUDDLES_ON_VERTICAL: i32 = 4;
const WET_HEIGHT_ADJUST: i32 = 8;
const FOG: i32 = 16;
const DONT_FLIP: i32 = 32;
const BACKFACE_NORMALS: i32 = 64;
const TAU: f32 = 6.2831855;
const LUMA: vec3<f32> = vec3(0.2125, 0.7154, 0.0721);

fn has(flag: i32) -> bool {
    return (material.sets.z & flag) != 0;
}

// What the pixel programs read of the surface for its light: its colour (adjusted and tinted, by
// the vertex colour where the tint mask is), occlusion, roughness, normal, height, metalness;
// the snow on it, its glints' strength, how wetness darkens it; its opacity.
struct Surface {
    base: vec3<f32>,
    ao: f32,
    rough: f32,
    normal: vec3<f32>,
    height: f32,
    metal: f32,
    snow: f32,
    glint: f32,
    darkening: f32,
    alpha: f32,
}

// Biplanar mapping's tangent axes per dominant axis.
fn axis_u(i: i32) -> vec3<f32> {
    return select(vec3(-1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0), i == 1);
}

fn axis_v(i: i32) -> vec3<f32> {
    return select(vec3(0.0, 0.0, 1.0), vec3(0.0, -1.0, 0.0), i == 1);
}

// The two planes biplanar mapping reads (the normal's largest and middle axes, by its
// components past 1/√3), each's coordinates and their derivatives, and their weights.
struct Biplanar {
    a: vec2<i32>,
    b: vec2<i32>,
    w: vec2<f32>,
    p: vec3<f32>,
    dx: vec3<f32>,
    dy: vec3<f32>,
}

fn biplanar(n: vec3<f32>, world: vec3<f32>) -> Biplanar {
    let a = abs(n);
    var major = select(vec3(2, 0, 1), vec3(1, 2, 0), vec3(a.y > a.z));
    if a.x > a.y && a.x > a.z {
        major = vec3(0, 1, 2);
    }
    var minor = select(vec3(2, 0, 1), vec3(1, 2, 0), vec3(a.y < a.z));
    if a.x < a.y && a.x < a.z {
        minor = vec3(0, 1, 2);
    }
    let middle = vec3(3) - minor - major;
    let ua = select(major.yz, major.zy, major.x == 1);
    let ub = select(middle.yz, middle.zy, middle.x == 1);
    let w = clamp((vec2(a[major.x], a[middle.x]) - 0.5773) * 2.365744, vec2(0.0), vec2(1.0));
    let p = world * material.biplanar.xyz;
    return Biplanar(ua, ub, w / (w.x + w.y), p, dpdx(p), dpdy(p));
}

fn plane(p: vec3<f32>, axes: vec2<i32>) -> vec2<f32> {
    return vec2(p[axes.x], p[axes.y]);
}

// A texture read on one of the planes at `scale`.
fn planar(t: texture_2d<f32>, b: Biplanar, axes: vec2<i32>, scale: vec2<f32>) -> vec4<f32> {
    return textureSampleGrad(t, wrap, plane(b.p, axes) * scale, plane(b.dx, axes) * scale, plane(b.dy, axes) * scale);
}

// A normal map's normal on the planes: each plane's tangent directions by its normal, weighted,
// about the surface's.
fn planar_normal(t: texture_2d<f32>, b: Biplanar, scale: vec2<f32>, vn: vec3<f32>) -> vec3<f32> {
    let n1 = decode_normal(planar(t, b, b.a, scale).xy) * b.w.x;
    var bent = axis_u(b.a.x) * n1.x + axis_v(b.a.y) * n1.y;
    if b.w.y > 0.0 {
        let n2 = decode_normal(planar(t, b, b.b, scale).xy) * b.w.y;
        bent += axis_u(b.b.x) * n2.x + axis_v(b.b.y) * n2.y;
    }
    return normalize(bent + vn);
}

// A normal map's normal (rotated by `xform`) as a surface gradient off the normal `n` along the
// frame (`t`, `b`).
fn gradient_normal(rg: vec2<f32>, xform: vec4<f32>, n: vec3<f32>, t: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    let d = decode_normal(rg);
    let r = vec3(dot(d.xy, xform.xy), dot(d.xy, xform.zw), d.z);
    let a = abs(r);
    let g = -vec2(r.x, -r.y) / max(a.z, 0.0078125 * max(a.x, a.y));
    return normalize(n - (t * g.x + b * g.y));
}

// The wet surface: its colour darkened, the puddles' sediment; its occlusion; the wet sheen;
// the reflectance; the roughness (the highlights', the reflections'); the shading normal and the
// puddle's (none: all ones).
struct Wet {
    base: vec3<f32>,
    ao: f32,
    sheen: f32,
    reflectance: f32,
    rough: vec2<f32>,
    normal: vec3<f32>,
    spec_normal: vec3<f32>,
}

// csgo_environment's wetness where the paint puts it (its blue, softened by its alpha): the
// puddles up to the height map's level, their ripples (two scrolling reads of the water waves
// across the ripples' direction) and rain drops (three layers of rings in cells, each its own
// phase), the wet edges, the darkening; the sediment in the puddles.
fn wet(in: VertexOut, s: Surface, vn: vec3<f32>) -> Wet {
    let c = material.wetness;
    let none = Wet(s.base, s.ao, 0.0, material.biplanar.w, vec2(s.rough), s.normal, vec3(1.0));
    if !has(WETNESS) || c.puddle.x + c.wet.w <= 0.0 || in.paint.z <= 0.0 {
        return none;
    }
    let time = frame.eye.w;
    let world = in.world;
    let height = s.height;
    let waves = textureSample(water_waves, wrap, world.xy * 0.006);
    let flat = pow(max(0.0, vn.z), 32.0);
    let amount = min(min(in.paint.z, clamp(frame.weather.w, 0.0, 1.0)), 1.0 - clamp(frame.view.x - 0.5, 0.0, 1.0) * 2.0);
    let over = clamp(amount - 0.75, 0.0, 1.0);
    let level = amount + 4.0 * over * over;
    let edge = level - c.wet.z;
    let on = clamp(level * 20.0, 0.0, 1.0);
    var puddle_n = vec4(0.0, 0.0, 1.0, 0.0);
    var floor_level: f32;
    if has(PUDDLES_ON_VERTICAL) {
        puddle_n = vec4(vn, 0.0);
        floor_level = max(0.0, edge);
    } else {
        floor_level = max(0.0, level * flat - c.wet.z);
    }
    let soft = max(0.001, c.wet.x);
    let puddle = smoothstep(floor_level + soft, floor_level - (in.paint.w + soft * 2.0), height) * on;
    let wetness = max(smoothstep(amount, edge - 0.2 * level, height) * c.wet.y * on, puddle) * c.puddle.x;
    let sunk = (amount - 1.0) - height;
    let sediment = clamp(sunk + c.puddle.y, 0.0, 1.0) * c.puddle.z * puddle;
    let damp = clamp(clamp(level * 2.0 - mix(0.5, waves.w, clamp(flat * 20.0, 0.0, 1.0)) * 0.5 - height * 0.5 + 0.25, 0.0, 1.0) * c.wet.w * on + puddle, 0.0, 1.0);
    var bright = 0.0;
    var rough_add = 0.0;
    var n4 = puddle_n;
    if damp > 0.5 {
        let ripples = c.ripple.x * frame.weather.y;
        let at = world.xy;
        if ripples > 0.0 {
            let base_dir = normalize(vec3(-1.0, 0.2, 0.0));
            let turn = frame.weather.z * TAU;
            let sn = sin(turn);
            let cs = cos(turn);
            let dir = vec3(base_dir.xy * mat2x2<f32>(vec2(cs, -sn), vec2(sn, cs)), base_dir.z);
            let side = -cross(dir, vn);
            let across = dot(world, side);
            let dry = 1.0 - in.paint.z;
            let f = vec2(dot(world, dir)) + vec2(0.1, -0.1) * across + vec2(8.0, 5.0) * world.z + vec2(dry * dry * -80.0);
            let uv1 = vec2(f.x, across) * vec2(0.02, 0.011);
            let w1 = textureSample(water_waves, wrap, uv1 + vec2(0.2, 0.0) * time);
            let n1 = w1.xy * 2.0 - 1.0;
            let fade1 = clamp(length(fwidth(uv1)) * 10.0, 0.0, 1.0);
            let r1 = n1 * vec2(0.1, 0.05) * in.paint.z * mix(1.0, 0.3, fade1);
            var tilt = vec2(dot(dir.xy, r1), dot(side.xy, r1));
            let uv2 = vec2(f.y, across) * vec2(0.036, 0.0162) + n1 * 0.05;
            let w2 = textureSample(water_waves, wrap, uv2 + vec2(0.15, 0.0) * time);
            var r2 = (w2.xy * 2.0 - 1.0) * 0.052 * in.paint.z;
            r2.y *= 0.5;
            let fade2 = clamp(length(fwidth(uv2)) * 10.0, 0.0, 1.0);
            r2 *= mix(1.0, 0.3, fade2);
            tilt += vec2(dot(dir.xy, r2), dot(side.xy, r2));
            let ripple = vec4(tilt, 0.0, in.paint.z * (w1.z + w2.z));
            rough_add = ripples * (0.04 * (fade1 + fade2));
            n4 = puddle_n + ripple * flat * ripples;
        }
        let rain = c.sediment.w * frame.weather.x * frame.weather.x;
        if rain > 0.0 {
            let st = at * 0.12;
            var seeds = vec3(time * 6.5) + vec3(0.0, 0.3167, 0.6334);
            var drops = vec3(0.0);
            let cs = vec3(0.9713, 0.7518, 0.3624);
            let sn = vec3(0.2377, 0.6594, 0.932);
            let scales = vec3(0.6, 0.6661, 0.7322);
            let rain2 = rain * rain;
            for (var k = 0; k < 3; k++) {
                let m = mat2x2<f32>(vec2(cs[k], -sn[k]), vec2(sn[k], cs[k]));
                let cell = (m * st) * scales[k] + vec2(seeds[k] * 0.02);
                let local = m * (fract(cell) * 2.0 - 1.0);
                let len = length(local);
                let ring = clamp(1.0 - len * mix(3.0, 1.0, puddle), 0.0, 1.0);
                let dot_ring = clamp(1.0 - len * 6.0, 0.0, 1.0);
                let fx = floor(fract(cell.x * 0.1) * 10.0);
                let seed = seeds[k] + (fx + floor(fract(cell.y * 0.1) * 10.0) * (0.2 + fx)) * 8.0;
                seeds[k] = seed;
                let wave = -(local / len * cos(mix(1.0, ring * 40.0 + time * 65.0, puddle)) * ring * ring * mix(2.0, 0.25, clamp(fwidth(ring) * 20.0, 0.0, 1.0)));
                let pulse = clamp((sin((ring * mix(1.0, 4.0, puddle) + seed) * rain) - (1.0 - 0.2 * rain2 * mix(0.25, 1.0, puddle))) * 2.0, 0.0, 1.0) * ring / rain2;
                let splash = clamp((sin((dot_ring + seed + 4.0 + sin(height * 60.0) * 0.25) * rain) - (1.0 - rain2 * 0.02)) * 2.0, 0.0, 1.0) * dot_ring / rain2 * 28.0;
                drops = vec3(drops.xy + wave * pulse * mix(16.0, 2.0, puddle), drops.z + splash);
            }
            let d = drops * flat;
            n4 = vec4(n4.xy + d.xy, n4.zw);
            bright = d.z;
        }
        n4 = vec4(normalize(n4.xyz), n4.w);
    }
    let sheen_amount = puddle * c.puddle.x;
    let silt = vec3(wetness * sediment);
    let wet_n = normalize(mix(s.normal, n4.xyz, vec3(clamp(sheen_amount * 4.0, 0.0, 1.0))));
    let dark = max(damp * (1.0 - clamp(frame.view.x * 2.0, 0.0, 1.0)), wetness);
    let darkened = mix(s.base, pow(s.base, vec3(1.3)) * 0.8, clamp(pow(s.base, vec3(0.25)) * (dark * s.rough) * 8.0, vec3(0.0), vec3(1.0)) * s.darkening);
    let soaked = mix(darkened, darkened * 0.5, vec3(clamp(puddle * 1.5, 0.0, 1.0))) * mix(1.0, s.ao, wetness) * mix(1.0, 1.0 - sunk, sediment);
    let base = mix(soaked, c.sediment.rgb, silt) * (1.0 + bright) + vec3(bright * 0.1);
    let sheen = sheen_amount * (0.2 + 0.15 * n4.w * n4.w * n4.w);
    let rough = clamp(mix(vec2(s.rough), vec2(c.puddle.w), vec2(dark)) + vec2(rough_add + length(fwidth(wet_n)) * 0.5), vec2(0.0), vec2(1.0));
    let reflectance = mix(material.biplanar.w, 0.035, dark);
    return Wet(base, mix(s.ao, 1.0, wetness), sheen, reflectance, rough, mix(s.normal, n4.xyz, silt), wet_n);
}

// PCG's 3D hash round (Jarzynski and Olano): one step of the generator, the lanes mixed.
fn pcg3d(v: vec3<u32>) -> vec3<u32> {
    var u = v * 1664525u + 1013904223u;
    u.x += u.y * u.z;
    u.y += u.z * u.x;
    u.z += u.x * u.y;
    u ^= u >> vec3(16u);
    u.x += u.y * u.z;
    u.y += u.z * u.x;
    u.z += u.x * u.y;
    return u;
}

// The snow's glints: per world unit cell a sparkle (its size, place and facing hashed from the
// cell, twinkling), lit as a tiny mirror with its own roughness and reflectance; what it gives
// for the glint terms: its spot, the pixel's world size, its facing.
struct Glint {
    spot: f32,
    size: f32,
    n: vec3<f32>,
    sparkle: f32,
}

fn glint(world: vec3<f32>, normal: vec3<f32>, strength: f32) -> Glint {
    let size = length(fwidth(world));
    let h1 = pcg3d(vec3<u32>(vec3<i32>(floor(world))));
    let h2 = pcg3d(h1);
    let r2 = vec3<f32>(h2 & vec3(65535u)) * 1.5259022e-5;
    let r1 = vec3<f32>(h1 >> vec3(16u)) * 1.5259022e-5;
    let grain = 0.1 + 0.15 * r1.y;
    let m = min(grain, size);
    let spot = (1.0 - smoothstep(m - size, m + size, length(fract(world) - (vec3(0.25) + r2 * 0.5)))) * min(4.0, grain * grain / (m * m));
    let twinkle = frame.eye.w * material.wetness.glint.x * (0.75 + 0.5 * r2.x);
    let jitter = vec3<f32>(h1 & vec3(65535u)) * 1.5259022e-5 * 2.0 - 1.0;
    let wobble = vec2(sin(twinkle + r1.z * TAU), sin(twinkle * 1.37 + r1.z * 13.194689)) * material.wetness.ripple.w;
    let facing = normalize(normal + (jitter + vec3(wobble, 0.0)) * 0.9);
    let n = normalize(facing + normal * max(0.0, 0.1 - dot(facing, normal)));
    let sparkle = clamp(spot, 0.0, 1.0) * clamp(1.0 / max(size, 1e-6), 0.0, 1.0) * clamp(strength * material.wetness.ripple.y * 0.75, 0.0, 1.0) * clamp(dot(reflect(normalize(world - frame.eye.xyz), n), normal) * 4.0, 0.0, 1.0);
    return Glint(spot, size, n, sparkle);
}

// The light of surface `s` (its vertex normal `vn`, its back faces flipping by `flip`) before the
// opacity: its wetness, its snow's glints and scattering, lit by `shade` with microshadowing,
// fogged when the material has it.
fn finish(in: VertexOut, front: bool, flip: bool, vn: vec3<f32>, s: Surface) -> vec3<f32> {
    let w = wet(in, s, vn);
    let snow = s.snow;
    let strength = s.glint;
    let c = material.wetness;
    let ao = max(w.ao, 0.0);
    var g = Glint(0.0, 1.0, vec3(0.0, 0.0, 1.0), 0.0);
    var rough = w.rough;
    var reflectance = w.reflectance;
    var spec_n = w.spec_normal;
    if strength > 0.0 {
        g = glint(in.world, w.normal, strength);
        let h2 = pcg3d(pcg3d(vec3<u32>(vec3<i32>(floor(in.world)))));
        rough = mix(rough, vec2(mix(0.3, 0.5, f32(h2.x >> 16u) * 1.5259022e-5)), vec2(g.sparkle));
        reflectance = mix(reflectance, min(0.3 * max(g.spot, 1.0) * strength * c.ripple.y * 0.75, 0.9), g.sparkle);
        let toward = select(spec_n, w.normal, all(spec_n == vec3(1.0)));
        spec_n = normalize(mix(toward, g.n, vec3(g.sparkle)));
    }
    let f0 = mix(vec3(reflectance), w.base, vec3(s.metal));
    spec_n = select(spec_n, w.normal, all(spec_n == vec3(1.0)));
    // The directional lightmaps' normal: the shading normal in the vertex frame.
    let sign = select(-1.0, 1.0, in.tangent.w > 0.0);
    let bt = cross(in.normal, in.tangent.xyz) * sign;
    let tn = normalize(vec3(dot(w.normal, in.tangent.xyz), dot(w.normal, bt), dot(w.normal, vn)));
    let lightmapped = material.sets.w == 1;
    let l = shade(in, front, Shaded(f0, w.normal, spec_n, tn, rough, ao, w.sheen, select(0.0, -0.25, snow > 0.0), lightmapped, flip, false, true, true, false, frame.view.y > 0.5, false, false, true));
    var baked = l.baked;
    var direct = l.direct;
    var highlights = l.highlights;
    let v = normalize(frame.eye.xyz - in.world);
    if strength > 0.0 {
        let nv = 1.0 - clamp(dot(w.normal, v), 0.0, 1.0);
        let a2 = nv * nv;
        let angle = radians(5.0 * mix(1.0, 3.0, a2 * a2));
        let aa = angle * angle;
        let cone = (1.0 - aa * 0.5) + aa * aa * 0.041666668;
        let span = max(1.0 - cone, 1e-6);
        let inv = 1.0 / max(g.size, 1e-6);
        let k = g.spot * clamp(inv, 0.0, 1.0);
        let sun = frame.sun_color.rgb * frame.sun_color.rgb * smoothstep(0.9, 1.0, clamp((dot(g.n, normalize(frame.sun_dir.xyz + v)) - cone) / span, 0.0, 1.0)) * k * smoothstep(1.0, 2.0, inv) * 20000.0 * c.ripple.z * l.sun_shadow * clamp(l.sun_facing, 0.0, 1.0);
        let sky = baked * (1.5 * smoothstep(0.0, 0.3, clamp((dot(g.n, normalize(vec3(0.0, 0.0, 1.0) + v)) - cone) / span, 0.0, 1.0)) * k * c.ripple.y);
        highlights += (sun + sky) * strength;
    }
    if snow > 0.0 {
        let nl = clamp(l.sun_facing, 0.0, 1.0);
        let wrap_l = clamp((l.sun_facing + 0.25) * 0.8, 0.0, 1.0) * 0.8;
        baked = mix(baked, mix(pow(baked, vec3(1.4, 0.6, 0.45)), baked, vec3(clamp(ao * 0.75, 0.0, 1.0))), vec3(snow));
        let scatter = mix(1.0, 0.64 * pow(1.36 + 1.2 * dot(v, frame.sun_dir.xyz), -1.5) * (1.3268 + nl * (2.138 + nl * (1.6777 + nl * -0.3617))), 0.3);
        direct += frame.sun_color.rgb * (l.sun_shadow * snow) * ((vec3(min(wrap_l, nl)) + vec3(0.6, 1.0, 4.0) * max(wrap_l - nl, 0.0)) * scatter - vec3(nl));
    }
    var light = (direct + baked) * (w.base * (1.0 - s.metal)) + highlights + l.reflected;
    if has(FOG) {
        light = fogged(light, in.world);
    }
    return light;
}

