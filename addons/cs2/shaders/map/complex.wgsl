// csgo_complex as CS2 draws it at the highest preset's shader quality (its compiled programs: the
// S_DETAIL_TEXTURE, S_SECONDARY_UV, S_ALPHA_TEST, S_TRANSLUCENT, S_ADDITIVE_BLEND, S_SELF_ILLUM,
// S_TINT_MASK, S_METALNESS_TEXTURE and S_TRANSMISSIVE_BACKFACE_NDOTL static combos and the vertex
// program's S_TEXTURE_ANIMATION and S_PAINT_VERTEX_COLORS in one module): its colour tinted where
// the tint mask lets it, its detail texture and normal, metalness, self-illumination and the
// light through its back, lit as csgo_lightmappedgeneric lights; its alpha test
// csgo_depth_only's.

struct Material {
    // g_vColorTint (rgb), g_flModelTintAmount
    color_tint: vec4<f32>,
    // g_vTexCoordXform0, g_vTexCoordXform1: rows (xy, offset in w)
    xform0: vec4<f32>,
    xform1: vec4<f32>,
    // g_vTexCoordScrollSpeed (xy), g_vAnimationInvGrid (zw)
    scroll: vec4<f32>,
    // g_vDetailTexCoordXform: rows (xy, zw)
    detail_xform: vec4<f32>,
    // g_vDetailTexCoordOffset (xy), g_flAnimationTimePerFrame, g_flAnimationTimeOffset
    detail_offset: vec4<f32>,
    // g_vAnimationGrid's x, g_nNumAnimationCells, g_flAnimationFrame, g_nTextureAnimationMode
    animation: vec4<f32>,
    // g_vSelfIllumTintScaled (rgb), g_flSelfIllumAlbedoFactor
    self_illum: vec4<f32>,
    // g_vSelfIllumScrollSpeed (xy), g_flDetailBlendFactor, g_flDetailBlendToFull
    self_illum_scroll: vec4<f32>,
    // g_vDetailNormalStrengthOffsetScale
    detail_normal: vec4<f32>,
    // g_flReflectance, g_flMetalness, g_flOpacityScale, g_flAlphaTestReference
    surface: vec4<f32>,
    // S_DETAIL_TEXTURE (1 mod2x, 2 overlay, 3 normal, 4 normal and overlay), flags, 1 lightmapped
    // (else probe-lit), 0. Flags: 1 alpha test, 2 translucent, 4 additive, 8 self-illuminated,
    // 16 metalness texture, 32 transmissive, 64 its sun shadow on the transmission, 128 the albedo
    // transmitted, 256 back faces' normals, 512 not flipped, 1024 fog, 2048 the vertex colour
    // painted, 4096 the occlusion by the second UV, 8192 the detail by the second UV, 16384
    // texture animation, 32768 the tint mask by the second UV, 65536 the self-illumination by it
    modes: vec4<i32>,
}

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var color: texture_2d<f32>;
@group(1) @binding(2) var normal_map: texture_2d<f32>;
@group(1) @binding(3) var occlusion: texture_2d<f32>;
@group(1) @binding(4) var tint_mask: texture_2d<f32>;
@group(1) @binding(5) var metalness: texture_2d<f32>;
@group(1) @binding(6) var self_illum_mask: texture_2d<f32>;
@group(1) @binding(7) var detail: texture_2d<f32>;
@group(1) @binding(8) var detail_mask: texture_2d<f32>;
@group(1) @binding(9) var normal_detail: texture_2d<f32>;
@group(1) @binding(10) var transmissive: texture_2d<f32>;
@group(1) @binding(11) var wrap: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    // The texture's UV (animated, scrolled) and the second UV.
    @location(3) uv: vec4<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    // The object's colour (linear, the material's tint applied, painted by the vertex colour)
    // and opacity.
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
    // The detail texture's UV.
    @location(10) detail_uv: vec2<f32>,
}

const ALPHA_TEST: i32 = 1;
const TRANSLUCENT: i32 = 2;
const ADDITIVE: i32 = 4;
const SELF_ILLUM: i32 = 8;
const METALNESS_TEXTURE: i32 = 16;
const TRANSMISSIVE: i32 = 32;
const TRANSMISSIVE_SHADOWS: i32 = 64;
const ALBEDO_TRANSMITTED: i32 = 128;
const BACKFACE_NORMALS: i32 = 256;
const DONT_FLIP: i32 = 512;
const FOG: i32 = 1024;
const PAINT_VERTEX_COLORS: i32 = 2048;
const SECONDARY_UV_AO: i32 = 4096;
const SECONDARY_UV_DETAIL: i32 = 8192;
const TEXTURE_ANIMATION: i32 = 16384;
const SECONDARY_UV_TINT_MASK: i32 = 32768;
const SECONDARY_UV_SELF_ILLUM: i32 = 65536;

fn has(flag: i32) -> bool {
    return (material.modes.y & flag) != 0;
}

// The vertex program: the UV through the texture transform, onto its animation frame's cell
// (S_TEXTURE_ANIMATION: by time, a random cell by the frame, or the frame), scrolled; the detail
// UV through its transform (of the second UV with `g_bUseSecondaryUvForDetailTexture`); the
// model's tint (linear) by its amount times the colour tint, times the vertex colour where any
// is painted (S_PAINT_VERTEX_COLORS).
fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    var out = placed(v, m, (m * vec4(v.position, 1.0)).xyz);
    let t = frame.eye.w;
    var uv = vec2(dot(v.uv, material.xform0.xy) + material.xform0.w, dot(v.uv, material.xform1.xy) + material.xform1.w);
    if has(TEXTURE_ANIMATION) {
        let a = material.animation;
        let inv = material.scroll.zw;
        let cells = u32(a.y);
        let mode = u32(a.w);
        var cell: u32;
        if mode == 0u {
            cell = u32((t + material.detail_offset.w) / material.detail_offset.z) % cells;
        } else if mode == 1u {
            cell = u32(fract(sin(dot(vec2(f32(u32(a.z))), vec2(12.9898, 78.233))) * 43758.547) * f32(cells));
        } else {
            cell = u32(a.z);
        }
        uv = uv * inv + vec2<f32>(vec2(cell % u32(a.x), u32(f32(cell) * inv.x))) * inv;
    }
    out.uv = vec4(uv + material.scroll.xy * t, v.uv2);
    let src = select(v.uv, v.uv2, has(SECONDARY_UV_DETAIL));
    out.detail_uv = vec2(dot(material.detail_xform.xy, src), dot(material.detail_xform.zw, src)) + material.detail_offset.xy;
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

// csgo_depth_only's alpha test: the colour's alpha under the reference left out.
@fragment
fn fs_depth(in: VertexOut) {
    if has(ALPHA_TEST) && textureSample(color, wrap, in.uv.xy).w < material.surface.w {
        discard;
    }
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if frame.mirror.y > 0.5 && in.world.z < frame.mirror.x - 1.0 {
        discard;
    }
    let tex = textureSample(color, wrap, in.uv.xy);
    // CS2 draws an alpha-tested material where its depth prepass left depth (an equal depth
    // test); here the same test leaves the same texels out.
    if has(ALPHA_TEST) && tex.w < material.surface.w {
        discard;
    }
    let flip = has(BACKFACE_NORMALS) && !has(DONT_FLIP);
    let mode = material.modes.x;
    let blend = vec3(max(textureSample(detail_mask, wrap, in.uv.xy).x, material.self_illum_scroll.w) * material.self_illum_scroll.z);
    let nm = textureSample(normal_map, wrap, in.uv.xy);
    var t = decode_normal(nm.xy);
    if mode >= 3 {
        // The detail normal: offset and scaled, by the blend toward it; the normal leant along it.
        let d = material.detail_normal;
        let dn = mix(vec3(0.0, 0.0, 1.0), d.xyz + d.w * decode_normal(textureSample(normal_detail, wrap, in.detail_uv).xy), blend);
        let s = t * dn.z;
        t = normalize(vec3(s.xy + dn.xy * s.z, s.z));
    }
    let tn = tangent_normal(t, flip, front);
    let n = to_world_normal(tn, in, flip, front);
    var albedo = mix(tex.rgb, tex.rgb * in.color.rgb, vec3(textureSample(tint_mask, wrap, select(in.uv.xy, in.uv.zw, has(SECONDARY_UV_TINT_MASK))).x));
    if mode == 1 {
        albedo *= mix(vec3(1.0), textureSample(detail, wrap, in.detail_uv).rgb * 1.9921569, blend);
    } else if mode == 2 || mode == 4 {
        // Overlay in gamma space.
        let g = pow(albedo, vec3(0.45454544));
        let d = textureSample(detail, wrap, in.detail_uv).rgb * 0.99607843;
        let overlaid = mix(vec3(1.0) - (vec3(1.0) - g) * (vec3(1.0) - d) * 2.0, g * 2.0 * d, step(g, vec3(0.5)));
        albedo = mix(albedo, pow(overlaid, vec3(2.2)), blend);
    }
    var metal = material.surface.y;
    if has(METALNESS_TEXTURE) {
        metal = textureSample(metalness, wrap, in.uv.xy).y;
    }
    var through = albedo;
    if !has(ALBEDO_TRANSMITTED) {
        through = textureSample(transmissive, wrap, in.uv.xy).rgb * in.color.rgb;
    }
    let ao = textureSample(occlusion, wrap, select(in.uv.xy, in.uv.zw, has(SECONDARY_UV_AO))).x;
    let f0 = mix(vec3(material.surface.x), albedo, vec3(metal));
    let lightmapped = material.modes.z == 1;
    let translucent = has(TRANSLUCENT);
    let l = shade(in, front, Shaded(f0, n, n, tn, vec2(nm.z), ao, 0.0, 0.0, lightmapped, flip, flip, true, true, false, false, has(TRANSMISSIVE), has(TRANSMISSIVE_SHADOWS), !translucent));
    var light = composed(l, albedo, metal) + l.transmitted * through;
    if has(SELF_ILLUM) {
        let si = textureSample(self_illum_mask, wrap, select(in.uv.xy, in.uv.zw, has(SECONDARY_UV_SELF_ILLUM)) + fract(material.self_illum_scroll.xy * frame.eye.w)).rgb * material.self_illum.rgb;
        light += mix(si, si * albedo, vec3(material.self_illum.w));
    }
    var alpha = 1.0;
    if translucent {
        alpha = in.color.a * tex.w * material.surface.z;
    }
    if has(FOG) {
        if has(ADDITIVE) {
            alpha *= fog_left(in.world);
        } else {
            light = fogged(light, in.world);
        }
    }
    return vec4(light, alpha);
}
