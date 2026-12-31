// A CS2 map's surfaces as CS2's own shaders light them (formulas from their compiled programs
// at the highest preset's shader quality): csgo_lightmappedgeneric's layers over the baked
// lightmaps (with their directions, the baked shadows read bicubically), the props' light probe
// volumes, the sun and the per-pixel lights with GGX highlights, the environment maps through
// the BRDF lookup, normalized to the baked light, the AO proxies, and the cubemap fog.

struct Material {
    // 0 lightmapped, 1 probe-lit, 2 unlit black, 3 unlit (effects), 4 water
    kind: u32,
    // bit 0 alpha test, 1 tint mask, 2 two layers, 3 indirect specular, 4 overlay, 5 two-sided,
    // 7 direct specular, 8 back faces' normals not flipped, 9 no specular at full roughness
    flags: u32,
    fancy: i32,
    pad: u32,
    tint1: vec4<f32>,
    tint2: vec4<f32>,
    color_tint: vec4<f32>,
    border_tint: vec4<f32>,
    // softness, border strength, border offset, border softness
    blend: vec4<f32>,
    // bevel width, bevel sharpness, bevel strength, metalness
    bevel: vec4<f32>,
    // model tint amount, opacity scale, alpha test reference, vertex opacity scale
    misc: vec4<f32>,
    // The vertex program's texture coordinate transforms (row pairs: dot(uv, xy) + w): the
    // first layer's colour (of the UV), then of that its normal, the second layer's colour and
    // normal, the blend modulation.
    xforms: array<vec4<f32>, 10>,
    // g_vLayer1DetailTintAndBlend
    detail: vec4<f32>,
    // g_vLayer1DetailScale (xy), g_flOverlayLift
    detail_scale: vec4<f32>,
}

const DETAIL: u32 = 1024u;

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var color1: texture_2d<f32>;
@group(1) @binding(2) var normal1: texture_2d<f32>;
@group(1) @binding(3) var ao1: texture_2d<f32>;
@group(1) @binding(4) var color2: texture_2d<f32>;
@group(1) @binding(5) var normal2: texture_2d<f32>;
@group(1) @binding(6) var ao2: texture_2d<f32>;
@group(1) @binding(7) var blend_mod: texture_2d<f32>;
@group(1) @binding(8) var detail1: texture_2d<f32>;
@group(1) @binding(9) var wrap: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    // The first layer's colour UV.
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    // The object's colour (linear, the material's tint applied) and opacity.
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
    // The first layer's normal UV; the second layer's colour and normal UVs; the blend
    // modulation's and the detail's.
    @location(10) uv_normal1: vec2<f32>,
    @location(11) uv_layer2: vec4<f32>,
    @location(12) uv_blend: vec4<f32>,
}

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    return transformed(v);
}

@vertex
fn vs_skybox(v: VertexIn) -> VertexOut {
    return skyboxed(transformed(v));
}

// A texture coordinate transform's row pair `k`.
fn xform(uv: vec2<f32>, k: u32) -> vec2<f32> {
    let a = material.xforms[2u * k];
    let b = material.xforms[2u * k + 1u];
    return vec2(dot(uv, a.xy) + a.w, dot(uv, b.xy) + b.w);
}

fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    let world = (m * vec4(v.position, 1.0)).xyz;
    var out = placed(v, m, world);
    // csgo_lightmappedgeneric's overlay lift (`g_flOverlayLift`): the depth of the point moved
    // toward the eye by 1.5 lifts over its facing (at least 0.3).
    let lift = material.detail_scale.z;
    if lift > 0.0 {
        let to_eye = normalize(frame.eye.xyz - world);
        let lifted = frame.view_proj * vec4(world + to_eye * (lift * 1.5 / max(dot(out.normal, to_eye), 0.3)), 1.0);
        out.clip.z = lifted.z / lifted.w * out.clip.w;
    }
    // The texture transforms (`F_TEXTURETRANSFORMS`; identity without), each layer's off the
    // first's colour UV; a scrolling surface's textures moved along U together.
    let uv = xform(v.uv + vec2(fract(v.scroll * v.uv2.x), 0.0), 0u);
    out.uv = uv;
    out.uv_normal1 = xform(uv, 1u);
    out.uv_layer2 = vec4(xform(uv, 2u), xform(uv, 3u));
    out.uv_blend = vec4(xform(uv, 4u), uv * material.detail_scale.xy);
    // As csgo_lightmappedgeneric's vertex program: the object's sRGB tint made linear, mixed in
    // by the model tint amount, times the material's colour tint.
    let tint = mix(vec3(1.0), srgb_to_linear(v.tint.rgb), material.misc.x) * material.color_tint.rgb;
    out.color = vec4(tint, v.tint.a * material.misc.w);
    return out;
}

struct Surface {
    albedo: vec3<f32>,
    normal: vec3<f32>,
    // The normal in the tangent frame as the shading reads it (the directional lightmaps').
    tangent_normal: vec3<f32>,
    ao: f32,
    alpha: f32,
    // The normal map's roughness (its B).
    rough: f32,
}

// csgo_lightmappedgeneric's surface: one layer, or two blended by the vertex paint (its
// fancy blending: the blend modulation's softened edge, the border tint, the bevel), each
// texture at its own UV; the first layer's detail over the colour (mod 2×). The occlusion
// textures are read through the trilinear wrap sampler, as CS2 reads them.
fn lightmapped_surface(in: VertexOut, front: bool) -> Surface {
    let c1 = textureSample(color1, wrap, in.uv);
    let n1 = textureSample(normal1, wrap, in.uv_normal1);
    let o1 = textureSample(ao1, trilinear_wrap, in.uv).r;
    var albedo = c1.rgb * material.tint1.rgb;
    var normal_sample = n1;
    var ao = o1;
    let flip = backface_flip();
    var bevel = vec2(0.0);
    if (material.flags & 4u) != 0u {
        let paint = in.paint.x;
        var mod_sample = vec4(0.0);
        if material.fancy > 0 {
            mod_sample = textureSample(blend_mod, wrap, in.uv_blend.xy);
        }
        var blend = paint;
        if material.fancy == 1 {
            blend = smoothstep(max(0.0, mod_sample.y - mod_sample.x), min(1.0, mod_sample.y + mod_sample.x), paint);
        } else if material.fancy > 1 {
            let edge = select(mod_sample.y, mod_sample.w, material.fancy == 3);
            blend = smoothstep(max(0.0, edge - material.blend.x), min(1.0, edge + material.blend.x), paint);
            let border = 1.0 - abs(smoothstep(max(0.0, edge - material.blend.w), min(1.0, edge + material.blend.w), clamp(paint - material.blend.z, 0.0, 1.0)) * 2.0 - 1.0);
            albedo = albedo * mix(vec3(1.0), material.border_tint.rgb, vec3(border * material.blend.y));
            // The bevel's blend: the edge softened by the softness times the bevel's width.
            let width = material.blend.x * material.bevel.x;
            bevel = vec2(smoothstep(max(0.0, edge - width), min(1.0, edge + width), paint), 1.0);
        }
        let c2 = textureSample(color2, wrap, in.uv_layer2.xy).rgb * material.tint2.rgb;
        albedo = mix(albedo, c2, vec3(blend));
        normal_sample = mix(n1, textureSample(normal2, wrap, in.uv_layer2.zw), vec4(blend));
        ao = mix(o1, textureSample(ao2, trilinear_wrap, in.uv_layer2.xy).r, blend);
    }
    if (material.flags & DETAIL) != 0u {
        let d = textureSample(detail1, wrap, in.uv_blend.zw).rgb * material.detail.rgb;
        albedo *= mix(vec3(1.0), d * 2.0, vec3(material.detail.w));
    }
    let tn = tangent_normal(decode_normal(normal_sample.rg), flip, front);
    var n = to_world_normal(tn, in, flip, front);
    if bevel.y > 0.0 {
        // The bevel: the normal bent toward the face of the surface raised along its vertex
        // normal by the blend (the bevel's strength), most at the blend's middle.
        let raised = in.world + in.normal * bevel.x * material.bevel.z;
        n = normalize(n + normalize(cross(dpdy(raised), dpdx(raised))) * clamp((1.0 - 2.0 * abs(0.5 - bevel.x)) * material.bevel.y, 0.0, 1.0));
    }
    return Surface(albedo, n, tn, ao, c1.a, normal_sample.b);
}

// The props' surface (csgo_vertexlitgeneric, csgo_complex, csgo_foliage): colour, its tint
// mask, the octahedral normal, occlusion.
fn prop_surface(in: VertexOut, front: bool) -> Surface {
    let c = textureSample(color1, wrap, in.uv);
    let n = textureSample(normal1, wrap, in.uv);
    let flip = backface_flip();
    let tn = tangent_normal(decode_normal(n.rg), flip, front);
    let ao = textureSample(ao1, wrap, in.uv).r;
    return Surface(c.rgb, to_world_normal(tn, in, flip, front), tn, ao, c.a, n.b);
}

// Whether the material lights a back face with its normal turned round (two-sided, unless it
// keeps its front's).
fn backface_flip() -> bool {
    return (material.flags & 32u) != 0u && (material.flags & 256u) == 0u;
}

const PI: f32 = 3.141592653589793;

fn ggx(nh: f32, a: f32) -> f32 {
    let a2 = a * a;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

fn smith(nv: f32, nl: f32, a: f32) -> f32 {
    let k = a * 0.5;
    return 1.0 / ((nv * (1.0 - k) + k) * (nl * (1.0 - k) + k) * 4.0);
}

// Four waves running over a water's surface, each a fiftieth of its length high: the slope of
// the surface at `p` at time `t`.
fn ripples(p: vec2<f32>, t: f32) -> vec2<f32> {
    let waves = array<vec4<f32>, 4>(
        vec4(0.8, 0.6, 180.0, 1.6),
        vec4(-0.5, 0.86, 110.0, 1.3),
        vec4(0.2, -0.98, 64.0, 2.1),
        vec4(-0.94, -0.33, 37.0, 2.9),
    );
    var slope = vec2(0.0);
    for (var i = 0; i < 4; i++) {
        let w = waves[i];
        let k = 2.0 * PI / w.z;
        let height = w.z * 0.02 / (2.0 * PI);
        slope += w.xy * k * height * cos(dot(w.xy, p) * k + t * w.w);
    }
    return slope;
}

// A water surface: its texture swaying (the material's `blend`: the sway, across the texture,
// its frequency along the other axis and its speed) as its body (`bevel.x` its brightness)
// under the sky reflected by Fresnel off its ripples and the sun's glint, showing what is under
// it (`bevel.y` of it seen straight down).
fn water(in: VertexOut) -> vec4<f32> {
    let t = frame.eye.w;
    let sway = material.blend;
    let uv = in.uv + sway.x * sin(in.uv.yx * sway.y + t * sway.z);
    let tex = textureSample(color1, wrap, uv);
    let below = frame.eye.z < in.world.z;
    let slope = ripples(in.world.xy, t);
    let n = normalize(vec3(-slope, 1.0)) * select(1.0, -1.0, below);
    let v = normalize(frame.eye.xyz - in.world);
    let nv = max(dot(n, v), 1e-3);
    let fresnel = 0.02 + 0.98 * pow(1.0 - nv, 5.0);
    var sky = textureSampleLevel(fog_sky, clamp_linear, reflect(-v, n), 0.0).rgb * frame.fog[3].z;
    if frame.mirror.z > 0.5 && !below && abs(in.world.z - frame.mirror.x) < 2.0 {
        // The mirrored map where this is on the screen, shifted by the ripples.
        sky = textureSampleLevel(reflection, clamp_linear, in.clip.xy * frame.screen.xy + slope * 0.02, 0.0).rgb;
    }
    var light = mix(tex.rgb * in.color.rgb * material.bevel.x, sky, fresnel);
    if !below {
        let l = frame.sun_dir.xyz;
        let nl = max(dot(n, l), 0.0);
        let h = normalize(l + v);
        light += ggx(max(dot(n, h), 0.0), 0.06) * smith(nv, nl, 0.06) * fresnel * frame.sun_color.rgb * nl * PI;
    }
    let alpha = mix(1.0 - material.bevel.y, 1.0, fresnel);
    return vec4(fogged(light, in.world), alpha);
}

// Whether an alpha-tested surface leaves this texel out: csgo_lightmappedgeneric's test (its
// colour's alpha by the vertex opacity twice, less the reference, under 0.001); a prop's alpha
// against the reference.
fn cut(s: Surface, in: VertexOut) -> bool {
    if material.kind == 0u {
        return s.alpha * in.color.a * in.color.a - material.misc.z - 0.001 < 0.0;
    }
    return s.alpha < material.misc.z;
}

// The depth prepass (CS2's "Depth Prepass", its alpha-tested materials' with their test): the
// texels an alpha-tested material leaves out are left out.
@fragment
fn fs_depth(in: VertexOut, @builtin(front_facing) front: bool) {
    if (material.flags & 1u) == 0u || material.kind == 2u {
        return;
    }
    var s: Surface;
    if material.kind == 0u {
        s = lightmapped_surface(in, front);
    } else {
        s = prop_surface(in, front);
    }
    if cut(s, in) {
        discard;
    }
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if frame.mirror.y > 0.5 && in.world.z < frame.mirror.x - 1.0 {
        discard;
    }
    // csgo_black_unlit: black under the fogs.
    if material.kind == 2u {
        return vec4(fogged(vec3(0.0), in.world), 1.0);
    }
    if material.kind == 4u {
        return water(in);
    }
    var s: Surface;
    if material.kind == 0u {
        s = lightmapped_surface(in, front);
    } else {
        s = prop_surface(in, front);
    }
    if (material.flags & 1u) != 0u && cut(s, in) {
        discard;
    }
    let base = s.albedo * in.color.rgb;
    if material.kind == 3u {
        return vec4(fogged(base, in.world), s.alpha * in.color.a * material.misc.y);
    }
    let f = material.flags;
    let metal = material.bevel.w;
    // g_flReflectance's expression: ((1.5 − 1) / (1.5 + 1))².
    let f0 = mix(vec3(0.04), base, vec3(metal));
    let flip = backface_flip();
    let light = shade(in, front, Shaded(f0, s.normal, s.normal, s.tangent_normal, vec2(s.rough), s.ao, 0.0, 0.0, material.kind == 0u, flip, flip, (f & 128u) != 0u, (f & 8u) != 0u, (f & 512u) != 0u, false, false, false, true));
    return vec4(fogged(composed(light, base, metal), in.world), s.alpha * in.color.a);
}

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
}

// The sky behind everything: a triangle over the screen at the far plane.
@vertex
fn vs_sky(@builtin(vertex_index) i: u32) -> SkyOut {
    let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    return SkyOut(vec4(uv * 2.0 - 1.0, 1.0, 1.0));
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let light = textureLoad(sky_light, vec2<i32>(in.clip.xy), 0).rgb;
    return vec4(light, 1.0);
}
