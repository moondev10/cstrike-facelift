// csgo_vertexlitgeneric as CS2 draws it at the highest preset's shader quality (its compiled
// programs: S_SPECULAR_DIRECT/INDIRECT, S_FORCE_UV2, S_DECAL_TEXTURE, S_DETAIL_TEXTURE,
// S_ALPHA_TEST, S_TRANSLUCENT, S_TINT_MASK and S_SELF_ILLUM in one module): its colour tinted
// where its tint mask (else its alpha) lets it, its decal and detail, metalness and
// self-illumination, lit as csgo_lightmappedgeneric lights; its alpha test csgo_depth_only's.

struct Material {
    // g_vColorTint (rgb), g_flModelTintAmount
    color_tint: vec4<f32>,
    // g_vTexCoordXform0, g_vTexCoordXform1, g_vNormalTexCoordXform0 and 1: rows (xy, offset in w)
    xform0: vec4<f32>,
    xform1: vec4<f32>,
    normal_xform0: vec4<f32>,
    normal_xform1: vec4<f32>,
    // g_vTexCoordScrollSpeed (xy), g_flAmbientOcclusionScale, g_flInverseBlendTint
    scroll: vec4<f32>,
    // g_vDetailTexCoordXform: rows (xy, zw)
    detail_xform: vec4<f32>,
    // g_vDetailTexCoordOffset (xy), g_flDetailBlendFactor, g_flDetailBlendToFull
    detail: vec4<f32>,
    // g_vSelfIllumTintScaled (rgb), g_flSelfIllumAlbedoFactor
    self_illum: vec4<f32>,
    // g_vSelfIllumScrollSpeed (xy), g_flReflectance, g_flOpacityScale
    surface: vec4<f32>,
    // g_flAlphaTestReference, 0, 0, 0
    misc: vec4<f32>,
    // g_nDecalBlendMode, flags, 1 lightmapped (else probe-lit), 0.
    // Flags: 1 alpha test, 2 translucent, 4 tint mask, 8 self-illuminated, 16 decal, 32 detail,
    // 64 direct specular, 128 indirect specular, 256 the second UV (S_FORCE_UV2 or the decal's),
    // 512 back faces' normals, 1024 not flipped, 2048 fog; by the second UV: 4096 the
    // self-illumination, 8192 the tint mask, 16384 the detail mask, 32768 the decal, 65536 the
    // detail
    modes: vec4<i32>,
}

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var color: texture_2d<f32>;
@group(1) @binding(2) var normal_map: texture_2d<f32>;
@group(1) @binding(3) var occlusion: texture_2d<f32>;
@group(1) @binding(4) var metalness: texture_2d<f32>;
@group(1) @binding(5) var tint_mask: texture_2d<f32>;
@group(1) @binding(6) var self_illum_mask: texture_2d<f32>;
@group(1) @binding(7) var decal: texture_2d<f32>;
@group(1) @binding(8) var detail_texture: texture_2d<f32>;
@group(1) @binding(9) var detail_mask: texture_2d<f32>;
@group(1) @binding(10) var wrap: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    // The texture's UV (scrolled), and the second UV (else the first as it is).
    @location(3) uv: vec4<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    // The object's colour (linear, the material's tint applied) and opacity.
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
    // The normal map's UV and the detail's.
    @location(10) normal_uv: vec2<f32>,
    @location(11) detail_uv: vec2<f32>,
}

const ALPHA_TEST: i32 = 1;
const TRANSLUCENT: i32 = 2;
const TINT_MASK: i32 = 4;
const SELF_ILLUM: i32 = 8;
const DECAL: i32 = 16;
const DETAIL: i32 = 32;
const SPECULAR_DIRECT: i32 = 64;
const SPECULAR_INDIRECT: i32 = 128;
const UV2: i32 = 256;
const BACKFACE_NORMALS: i32 = 512;
const DONT_FLIP: i32 = 1024;
const FOG: i32 = 2048;
const UV2_SELF_ILLUM: i32 = 4096;
const UV2_TINT_MASK: i32 = 8192;
const UV2_DETAIL_MASK: i32 = 16384;
const UV2_DECAL: i32 = 32768;
const UV2_DETAIL: i32 = 65536;

fn has(flag: i32) -> bool {
    return (material.modes.y & flag) != 0;
}

fn alpha_reference() -> f32 {
    return material.misc.x;
}

// The vertex program: the UV through the texture transform, scrolled; the second UV (or the
// first as it is); the normal map's UV through its own transform, the detail's through its
// (of the second UV with `g_bUseSecondaryUvForDetailTexture`); the model's tint by its amount
// times the colour tint.
fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    var out = placed(v, m, (m * vec4(v.position, 1.0)).xyz);
    let uv = vec2(dot(v.uv, material.xform0.xy) + material.xform0.w, dot(v.uv, material.xform1.xy) + material.xform1.w);
    out.uv = vec4(uv + material.scroll.xy * frame.eye.w, select(v.uv, v.uv2, has(UV2)));
    out.normal_uv = vec2(dot(v.uv, material.normal_xform0.xy) + material.normal_xform0.w, dot(v.uv, material.normal_xform1.xy) + material.normal_xform1.w);
    let src = select(v.uv, v.uv2, has(UV2_DETAIL));
    out.detail_uv = vec2(dot(material.detail_xform.xy, src), dot(material.detail_xform.zw, src)) + material.detail.xy;
    out.color = vec4(mix(vec3(1.0), srgb_to_linear(v.tint.rgb), vec3(material.color_tint.w)) * material.color_tint.rgb, v.tint.a);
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

// csgo_depth_only's alpha test: the colour's alpha under the reference left out.
@fragment
fn fs_depth(in: VertexOut) {
    if has(ALPHA_TEST) && textureSample(color, wrap, in.uv.xy).w < alpha_reference() {
        discard;
    }
}

fn uv_by(flag: i32, in: VertexOut) -> vec2<f32> {
    return select(in.uv.xy, in.uv.zw, has(flag));
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if frame.mirror.y > 0.5 && in.world.z < frame.mirror.x - 1.0 {
        discard;
    }
    let tex = textureSample(color, wrap, in.uv.xy);
    // CS2 draws an alpha-tested material where its depth prepass left depth (an equal depth
    // test); here the same test leaves the same texels out.
    if has(ALPHA_TEST) && tex.w < alpha_reference() {
        discard;
    }
    let flip = has(BACKFACE_NORMALS) && !has(DONT_FLIP);
    let nm = textureSample(normal_map, wrap, in.normal_uv);
    let tn = tangent_normal(decode_normal(nm.xy), flip, front);
    let n = to_world_normal(tn, in, flip, front);
    // The tint mask: its own texture's, else the colour's alpha; less the inverse blend.
    let mask = select(tex.w, textureSample(tint_mask, wrap, uv_by(UV2_TINT_MASK, in)).x, has(TINT_MASK));
    let tinted = mix(tex.rgb, tex.rgb * in.color.rgb, vec3(clamp(mask + material.scroll.w, 0.0, 1.0)));
    var albedo = tinted;
    if has(DECAL) {
        let d = textureSample(decal, wrap, uv_by(UV2_DECAL, in));
        albedo = select(albedo * d.rgb, d.rgb * d.w + albedo * (1.0 - d.w), material.modes.x == 0);
    }
    if has(DETAIL) {
        let blend = max(textureSample(detail_mask, wrap, uv_by(UV2_DETAIL_MASK, in)).x, material.detail.w) * material.detail.z;
        albedo *= mix(vec3(1.0), textureSample(detail_texture, wrap, in.detail_uv).rgb * 1.9921569, vec3(blend));
    }
    let metal = textureSample(metalness, wrap, in.uv.xy).y;
    var ao = textureSample(occlusion, wrap, in.uv.zw).x;
    if material.scroll.z > 0.0 {
        ao = min(mix(1.0, 2.0 * ao, material.scroll.z), 1.0);
    }
    let f0 = mix(vec3(material.surface.z), albedo, vec3(metal));
    let lightmapped = material.modes.z == 1;
    let translucent = has(TRANSLUCENT);
    let l = shade(in, front, Shaded(f0, n, n, tn, vec2(nm.z), ao, 0.0, 0.0, lightmapped, flip, flip, has(SPECULAR_DIRECT), has(SPECULAR_INDIRECT), false, false, false, false, !translucent));
    var light = composed(l, albedo, metal);
    if has(SELF_ILLUM) {
        let si = textureSample(self_illum_mask, wrap, uv_by(UV2_SELF_ILLUM, in) + fract(material.surface.xy * frame.eye.w)).rgb * material.self_illum.rgb;
        light += mix(si, si * tinted, vec3(material.self_illum.w));
    }
    if has(FOG) {
        light = fogged(light, in.world);
    }
    var alpha = in.color.a;
    if translucent {
        alpha = in.color.a * tex.w * material.surface.w;
    }
    return vec4(light, alpha);
}
