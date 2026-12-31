// What CS2's model shaders (csgo_weapon `weapon.wgsl`, csgo_character `character.wgsl`) share
// here: a model's uniform (its placement, light and bones), its material's textures, the
// environment (cubemap, BRDF lookup, rain ripples, frost, the view model's SSAO), meshes skinned
// up to four bones a vertex, the normal maps' decoding and a per-pixel light's reach.

struct Frame {
    // The world about the camera to clip space, and model space into it: far from the map's
    // middle the world's own coordinates are too coarse for what is a hair apart on a model
    // (the bomb's screen over its glass).
    view_proj: mat4x4<f32>,
    model: mat4x4<f32>,
    // Unit direction the light travels; for first-person legs drawn over the world, the depth
    // (0 near, 1 far) their own start at.
    light_dir: vec4<f32>,
    // The sun's light (rgb, linear), and how opaque the model is drawn (1, less faded).
    light_color: vec4<f32>,
    // 1 for the view model (its own cascade first), the near plane of CS2's first-person legs
    // (0 for what is not them), environment strength, handedness (-1 mirrored).
    params: vec4<f32>,
    // The camera, and how far down it looks (its forward's -Z) for the first-person legs.
    eye: vec4<f32>,
    // CS2's weather on the model: its exposure to the sky's rain
    // (g_flRainExposureToSkyWetness), its rain timer (g_flRainExposureLocalTimer), the rain's
    // strength, and how wide the depths of first-person legs drawn over the world are; its frost (g_vFrostState) and its barrel's heat (g_vFrostHeatPosOsAndAmount).
    rain: vec4<f32>,
    frost: vec4<f32>,
    heat: vec4<f32>,
    // The light arriving from around per direction (+X, -X, +Y, -Y, +Z, -Z); in the first's w
    // a StatTrak module's g_nStatTrakValue and 1 (0: no module), in the second's how far down
    // its detail texture the bomb's code is as typed so far, in the third's how bright its
    // light is.
    around: array<vec4<f32>, 6>,
    // csgo_character's eyeballs (S_EYEBALLS), the left then the right, in the world: where
    // the ball is (xyz) and the model's scale, the way it looks, its sideways and its up.
    eyes: array<vec4<f32>, 8>,
    // Bind pose to posed model space, per model bone (gpu.rs MAX_BONES).
    bones: array<mat4x4<f32>, 128>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var color_tex: texture_2d<f32>;
@group(1) @binding(1) var normal_tex: texture_2d<f32>;
@group(1) @binding(2) var metal_tex: texture_2d<f32>;
@group(1) @binding(3) var ao_tex: texture_2d<f32>;
@group(1) @binding(4) var tex_sampler: sampler;
@group(2) @binding(0) var env_tex: texture_cube<f32>;
@group(2) @binding(1) var env_sampler: sampler;
// CS2's BRDF lookup (textures/dev/brdf_lut's layer 1), rain ripples and frost (materials/dev).
@group(2) @binding(2) var brdf_lut: texture_2d<f32>;
@group(2) @binding(3) var rain_tex: texture_2d<f32>;
@group(2) @binding(4) var frost_tex: texture_2d<f32>;
@group(2) @binding(5) var clamp_sampler: sampler;
// The view model's SSAO (CS2's SSAO_Target: its ambient obscurance in .x), 1×1 white for the
// other models; as csgo_weapon reads it, at the pixel.
@group(2) @binding(6) var ssao_tex: texture_2d<f32>;

fn screen_occlusion(pixel: vec2<f32>) -> f32 {
    let size = textureDimensions(ssao_tex);
    if size.x <= 1u {
        return 1.0;
    }
    return textureLoad(ssao_tex, min(vec2<u32>(pixel), size - vec2(1u)), 0).x;
}

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) bones: vec4<u32>,
    @location(5) weights: vec4<f32>,
    @location(6) uv2: vec2<f32>,
};

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) uv2: vec2<f32>,
    // Model space as posed (skinned, before the model's placement).
    @location(5) object: vec3<f32>,
    @location(6) object_normal: vec3<f32>,
    // How far before the eye, along the view.
    @location(7) depth: f32,
    // How far past the far plane CS2's first-person legs put it (clip space; under 0: before).
    @location(8) beyond: f32,
};

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    let skin = frame.bones[v.bones.x] * v.weights.x + frame.bones[v.bones.y] * v.weights.y
        + frame.bones[v.bones.z] * v.weights.z + frame.bones[v.bones.w] * v.weights.w;
    let to_world = frame.model * skin;
    let placed = to_world * vec4<f32>(v.pos, 1.0);
    out.clip = frame.view_proj * placed;
    out.depth = out.clip.w;
    out.beyond = -1.0;
    out.world = placed.xyz + frame.eye.xyz;
    out.normal = (to_world * vec4<f32>(v.normal, 0.0)).xyz;
    // A mirrored view model flips the bitangent.
    out.tangent = vec4<f32>((to_world * vec4<f32>(v.tangent.xyz, 0.0)).xyz, v.tangent.w * frame.params.w);
    out.uv = v.uv;
    // csgo_weapon's S_STATTRAK: a digit's quad (V under 0) has its place in U's whole part, from
    // 1 for the hundred thousands to 6; its texture column goes to that digit's in the atlas's
    // sixteen, whose first is an unlit 0 for the places before the number, then 0 to 9.
    if frame.around[0].w > 0.0 && v.uv.y < 0.0 {
        let place = floor(v.uv.x) - 1.0;
        let i = clamp(i32(place), 0, 5);
        var above = u32(frame.around[0].w) - 1u;
        for (var k = i; k < 5; k = k + 1) {
            above = above / 10u;
        }
        let column = above % 10u + select(0u, 1u, above != 0u || i == 5);
        out.uv.x = v.uv.x + (f32(column) - place) * 0.0625;
    }
    out.uv2 = v.uv2;
    out.object = (skin * vec4<f32>(v.pos, 1.0)).xyz;
    out.object_normal = (skin * vec4<f32>(v.normal, 0.0)).xyz;
    // CS2's first-person legs (csgo_character's vertex shader where g_flFirstpersonLegsFade is
    // above 0 and g_bDisableFirstpersonLegsDistortion is not set): the higher a vertex is on
    // the model as bound and the further down the view looks, the more it goes from the
    // screen's middle, down the screen and back in depth.
    if frame.params.y > 0.0 {
        let f = pow(clamp((v.pos.z + 1.0) * 0.0125, 0.0, 1.0) * 0.5 * pow(clamp(frame.eye.w, 0.0, 1.0), 2.0), 1.5);
        let xy = out.clip.xy * (1.0 + 5.0 * f);
        // Theirs takes 40 f off a clip Z that is the near plane's distance at the eye and 0 at
        // the far plane (reversed depth): a vertex at depth w goes to w near / (near - 40 f),
        // past the far plane from 40 f = near on. The same depth in this projection.
        let back = 40.0 * f / frame.params.y;
        let pushed = out.clip.z + (out.clip.w - out.clip.z) * back;
        out.beyond = pushed - out.clip.w;
        // Over the world, within the depths given, by where it truly is: the push goes by the
        // height on the body as bound, not by how far it is, and would put a raised knee
        // behind the shoe under it (CS2 looks down a body its own animation stands under the
        // view, where what is pushed most is moved off the screen; the 1.6 legs stride
        // across it). The far plane's cut is the fragment shader's then.
        let z = select(pushed, out.clip.w * frame.light_dir.w + out.clip.z * frame.rain.w, frame.light_dir.w > 0.0);
        out.clip = vec4<f32>(xy.x, xy.y - 200.0 * f, z, out.clip.w);
        out.normal = normalize(normalize(out.normal) + vec3<f32>(0.0, 0.0, 0.5) * sign(f));
    }
    return out;
}

// CS2's two-channel normal maps: a hemi-octahedron.
fn decode_hemi(rg: vec2<f32>) -> vec3<f32> {
    let e = vec2<f32>(rg.x + rg.y - 1.003922, rg.x - rg.y);
    return normalize(vec3<f32>(e, 1.0 - abs(e.x) - abs(e.y)));
}

// A normal map's tangent-space normal (Y down).
fn decode_normal(rg: vec2<f32>) -> vec3<f32> {
    let n = decode_hemi(rg);
    return vec3<f32>(n.x, -n.y, n.z);
}

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    let low = c * 12.92;
    let high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, c <= vec3<f32>(0.0031308));
}

const LUMA: vec3<f32> = vec3<f32>(0.2125, 0.7154, 0.0721);

fn max3(c: vec3<f32>) -> f32 {
    return max(c.x, max(c.y, c.z));
}

fn min3(c: vec3<f32>) -> f32 {
    return min(c.x, min(c.y, c.z));
}

// A per-pixel light (`Light`, `shadows.rs`) at a point: towards it and its light there.
struct Reach {
    towards: vec3<f32>,
    lamp: vec3<f32>,
};

// The light binner's light `l` at `world` as CS2's model shaders reach it: in its box and bounds
// (else none), its skirts and distance fade eased, inverse-square falloff from where it starts,
// its angle fade off the nearest point of its tube, its window, its shadow in the atlas.
fn light_reach(l: Light, world: vec3<f32>) -> Reach {
    let p1 = vec4<f32>(world, 1.0);
    var none: Reach;
    none.towards = vec3<f32>(0.0, 0.0, 1.0);
    none.lamp = vec3<f32>(0.0);
    let hq = vec4<f32>(dot(l.to_light[0], p1), dot(l.to_light[1], p1), dot(l.to_light[2], p1), dot(l.to_light[3], p1));
    let q = hq.xyz / hq.w;
    if !(all(q > vec3<f32>(-1.0, -1.0, 0.0)) && all(q < vec3<f32>(1.0))) {
        return none;
    }
    if any(abs(vec3<f32>(dot(l.bounds[0], p1), dot(l.bounds[1], p1), dot(l.bounds[2], p1))) > vec3<f32>(1.0)) {
        return none;
    }
    var fade = 1.0;
    if l.fades.z > 0.0 {
        fade = smoothstep(0.0, 1.0, q.z * l.fades.z);
    }
    if l.fades.w > 0.0 {
        fade *= smoothstep(0.0, 1.0, (1.0 - q.z) * l.fades.w);
    }
    var ll: vec3<f32>;
    if l.position.w != 0.0 {
        let d = l.position.xyz - world;
        let d2 = dot(d, d);
        let dist = sqrt(d2);
        let line = l.line.xyz;
        let a0 = d - line;
        let e = (d + line) - a0;
        let t = dot(-a0, e);
        var near = a0;
        if t > 0.0 {
            near = a0 + e * min(1.0, t / dot(e, e));
        }
        ll = d / dist;
        fade *= l.position.w / max(d2, l.position.w) * smoothstep(0.0, 1.0, l.fades.x + l.fades.y * dist) * clamp(l.angle.x + l.angle.y * dot(l.axis.xyz, normalize(near)), 0.0, 1.0);
    } else {
        ll = l.position.xyz;
    }
    let w = abs(q.xy);
    var window: f32;
    if l.window.z == 0.0 {
        window = smoothstep(1.0, l.window.x, w.x) * smoothstep(1.0, l.window.y, w.y);
    } else {
        let e = 2.0 / l.window.z;
        let s = -0.5 * l.window.z;
        let inner = l.window.x * l.window.y * pow(max(pow(l.window.y * w.x, e) + pow(l.window.x * w.y, e), 1.1754944e-38), s);
        let outer = pow(max(pow(w.x, e) + pow(w.y, e), 1.1754944e-38), s);
        window = select(f32(outer > 1.0), smoothstep(outer, inner, 1.0), inner < outer);
    }
    var out: Reach;
    out.towards = ll;
    out.lamp = l.color.rgb * fade * window * light_shadow(l, q);
    return out;
}

