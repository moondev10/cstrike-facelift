// csgo_environment as CS2 draws it at the highest preset's shader quality (its compiled
// programs: the base, S_DETAIL_NORMAL, S_MATERIAL_REFERENCE and S_ALPHA_TEST_LAYER static combos,
// one module with the reference's constants neutral without it): its surface mapped by UV or
// biplanar in the world, its normal by surface gradient, the colour adjusted, tinted by the model
// and the vertex; then `environment_lit.wgsl`'s wetness, snow and light.

struct Material {
    // g_vColorTint (rgb), g_flModelTintAmount
    color_tint: vec4<f32>,
    // g_vTexCoordXform0_1, g_vTexCoordXform1_1 and the detail's: rows (xy, offset in w)
    xform0: vec4<f32>,
    xform1: vec4<f32>,
    detail_xform0: vec4<f32>,
    detail_xform1: vec4<f32>,
    // g_nUVSet1, g_nDetailUVSet1, flags, 1 lightmapped (else probe-lit). Flags:
    // `environment_lit.wgsl`'s, then 1 snow layer, 128 base colour adjusted, 256 detail normal,
    // 512 alpha-test layer, 1024 alpha test, 2048 metalness, 4096 model tint
    sets: vec4<i32>,
    // g_vBiplanarTexCoordScale, g_flReflectance
    biplanar: vec4<f32>,
    // g_vTexCoordScale1, g_vDetailTexCoordScale1
    scales: vec4<f32>,
    normal_xform: vec4<f32>,
    detail_normal_xform: vec4<f32>,
    // g_fTintMaskContrast1, g_fTintMaskBrightness1, g_fTextureRoughnessContrast1,
    // g_fTextureRoughnessBrightness1
    contrast: vec4<f32>,
    // g_fTextureNormalContrast1, g_fDetailTextureNormalContrast1, g_flHeightMapScale1,
    // g_flHeightMapZeroPoint1
    normals: vec4<f32>,
    // g_vAmbientOcclusionLevels1, g_flWetnessDarkeningStrength1
    ao_levels: vec4<f32>,
    // g_mTextureColorAdjust1, g_mTextureAdjust1: colour → colour (w 1)
    color_adjust: mat4x4<f32>,
    texture_adjust: mat4x4<f32>,
    // g_flSnowGlintStrength1, 0, 0, 0
    glint: vec4<f32>,
    // 0, g_flAlphaTestReference, g_flAntiAliasedEdgeStrength, 0
    misc: vec4<f32>,
    wetness: Wetness,
}

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var color1: texture_2d<f32>;
@group(1) @binding(2) var normal1: texture_2d<f32>;
@group(1) @binding(3) var height1: texture_2d<f32>;
@group(1) @binding(4) var normal_detail1: texture_2d<f32>;
@group(1) @binding(5) var wrap: sampler;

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
    // The normal again, at the samples' centroid (read where the other overshoots under MSAA).
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    // A hash of the vertex's lightmap UV (equal across a triangle only where its UVs are).
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    // Its environment map (none: blend those the pixel is in).
    @location(9) @interpolate(flat) env: u32,
    // csgo_environment's second UV (the second set, or the detail's) and model tint (linear rgb,
    // its strength).
    @location(10) uv2: vec2<f32>,
    @location(11) model_tint: vec4<f32>,
}

const SNOW: i32 = 1;
const ADJUST_BASE_COLOR: i32 = 128;
const DETAIL: i32 = 256;
const ALPHA_LAYER: i32 = 512;
const ALPHA_TEST: i32 = 1024;
const METALNESS: i32 = 2048;
const MODEL_TINT: i32 = 4096;

// The vertex program: the UV set's coordinates through the texture transform (the second set's,
// or the detail's, after them), the model's tint (linear, its strength the tint amount less its
// least channel), the colour tint by the vertex colour, the paint (its softness at least 0.001).
fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    var out = placed(v, m, (m * vec4(v.position, 1.0)).xyz);
    var uv = vec4(v.uv, v.uv2);
    let uv_set = material.sets.x;
    if uv_set > 0 {
        let src = select(v.uv, v.uv2, uv_set == 2);
        uv.x = dot(src, material.xform0.xy) + material.xform0.w;
        uv.y = dot(src, material.xform1.xy) + material.xform1.w;
    }
    if has(DETAIL) {
        let detail = select(material.sets.y, uv_set, material.sets.y == -1);
        if detail > 0 {
            let src = select(v.uv, v.uv2, detail == 2);
            uv.z = dot(src, material.detail_xform0.xy) + material.detail_xform0.w;
            uv.w = dot(src, material.detail_xform1.xy) + material.detail_xform1.w;
        }
    }
    out.uv = uv.xy;
    out.uv2 = uv.zw;
    let tint = srgb_to_linear(v.tint.rgb);
    out.model_tint = vec4(tint, material.color_tint.w * (1.0 - min(tint.r, min(tint.g, tint.b))));
    out.color = vec4(material.color_tint.rgb * mix(vec3(1.0), v.vcolor.rgb, vec3(v.vcolor.a)), v.tint.a);
    out.paint = vec4(v.paint.xyz, clamp(v.paint.w, 0.001, 1.0));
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

fn surface(in: VertexOut, front: bool, flip: bool, vn: vec3<f32>) -> Surface {
    let uv_set = material.sets.x;
    let inv_len = 1.0 / length(in.normal);
    let n = in.normal * inv_len * select(1.0, -1.0, flip && !front);
    let sign = select(-1.0, 1.0, in.tangent.w > 0.0);
    let t0 = in.tangent.xyz * inv_len;
    let b0 = cross(in.normal, in.tangent.xyz) * sign * inv_len;
    // The tangent frame from the second UV's derivatives (the UV set or the detail's past 1).
    let detail_set = select(material.sets.y, uv_set, material.sets.y == -1);
    var t1 = vec3(0.0);
    var b1 = vec3(0.0);
    if uv_set > 1 || (has(DETAIL) && detail_set > 1) {
        let rel = in.world - frame.eye.xyz;
        let px = dpdx(rel);
        let py = dpdy(rel);
        let ux = dpdx(in.uv2);
        let uy = dpdy(in.uv2);
        let det = dot(ux, vec2(uy.y, -uy.x));
        let s = select(1.0, -1.0, det < 0.0);
        let w = vec2(uy.y, -ux.y) * s;
        let t = (px - n * dot(px, n)) * w.x + (py - n * dot(py, n)) * w.y;
        t1 = select(t, normalize(t), abs(det) > 0.0);
        b1 = cross(n, t1) * (s * select(1.0, -1.0, dot(py, cross(n, px)) < 0.0));
    }
    let scale = material.scales.xy;
    var h: vec4<f32>;
    var c: vec4<f32>;
    var rough: f32;
    var normal: vec3<f32>;
    let bp = biplanar(vn, in.world);
    if uv_set == 0 {
        h = planar(height1, bp, bp.a, scale) * bp.w.x + planar(height1, bp, bp.b, scale) * bp.w.y;
        c = planar(color1, bp, bp.a, scale) * bp.w.x;
        rough = planar(normal1, bp, bp.a, scale).z * bp.w.x;
        if bp.w.y > 0.0 {
            c += planar(color1, bp, bp.b, scale) * bp.w.y;
            rough += planar(normal1, bp, bp.b, scale).z * bp.w.y;
        }
        normal = planar_normal(normal1, bp, scale, vn);
    } else {
        h = textureSample(height1, wrap, in.uv);
        c = textureSample(color1, wrap, in.uv);
        let nm = textureSample(normal1, wrap, in.uv);
        rough = nm.z;
        let derived = uv_set > 1;
        normal = gradient_normal(nm.xy, material.normal_xform, n, select(t0, t1, derived), select(b0, b1, derived));
    }
    // S_MATERIAL_REFERENCE's contrasts (neutral without it).
    normal = normalize(mix(vn, normal, vec3(material.normals.x)));
    if has(DETAIL) && material.normals.y != 0.0 {
        var detail: vec3<f32>;
        if detail_set == 0 {
            let s = material.scales.zw * select(vec2(1.0), scale, material.sets.y == -1);
            detail = planar_normal(normal_detail1, bp, s, vn);
        } else {
            let uv = in.uv2 * select(vec2(1.0), scale, material.sets.y == -1);
            let d = textureSample(normal_detail1, wrap, uv);
            let derived = detail_set > 1;
            detail = gradient_normal(d.xy, material.detail_normal_xform, n, select(t0, t1, derived), select(b0, b1, derived));
        }
        normal = normalize(mix(vn, (normalize(normal) + normalize(mix(vn, detail, vec3(material.normals.y)))) * 0.5, vec3(2.0)));
    }
    var height = h.x;
    if has(WET_HEIGHT_ADJUST) {
        height = max(0.0, ((h.x + 0.5) - material.normals.w) * material.normals.z);
    }
    rough = clamp(((material.contrast.z * (rough - 0.5)) + 0.5) * material.contrast.w, 0.0, 1.0);
    // The occlusion: the colour's alpha, the height's blue in the alpha-test layer (whose colour's
    // alpha is its opacity).
    let occlusion = select(c.w, h.z, has(ALPHA_LAYER));
    let lv = material.ao_levels;
    let ao = clamp(mix(lv.x, lv.z, pow(occlusion, lv.y)), 0.0, 1.0);
    let metal = h.w * f32(has(METALNESS));
    let mask = clamp(((material.contrast.x * (h.y - 0.5)) + 0.5) * material.contrast.y, 0.0, 1.0);
    let c1 = vec4(c.rgb, 1.0);
    var adjusted = c.rgb;
    if has(ADJUST_BASE_COLOR) {
        adjusted = (material.texture_adjust * c1).xyz;
    }
    adjusted = mix(adjusted, (material.color_adjust * c1).xyz, vec3(mask));
    // The model's tint: its hue at the colour's brightness (at most three times it by the tint's
    // greatest channel), by its strength where the tint mask is.
    let luma = dot(adjusted, LUMA);
    let hue = normalize(max(in.model_tint.rgb, vec3(0.001)));
    let tinted = hue * min(luma / dot(hue, LUMA), 3.0 * luma * max(in.model_tint.r, max(in.model_tint.g, in.model_tint.b)));
    let strength = in.model_tint.w * mask * f32(has(MODEL_TINT));
    let base = clamp(mix(adjusted, tinted, vec3(strength)), vec3(0.0), vec3(1.0)) * mix(vec3(1.0), in.color.rgb, vec3(mask));
    let snow = f32(has(SNOW));
    return Surface(base, ao, rough, normal, height, metal, snow, snow * material.glint.x, material.ao_levels.w, c.a);
}

// The depth prepass: the alpha-tested texels left out (the colour's alpha against the
// reference).
@fragment
fn fs_depth(in: VertexOut, @builtin(front_facing) front: bool) {
    if !has(ALPHA_TEST) {
        return;
    }
    var alpha: f32;
    if material.sets.x == 0 {
        let flip = has(BACKFACE_NORMALS) && !has(DONT_FLIP);
        let bp = biplanar(vertex_normal(in, flip, front), in.world);
        let scale = material.scales.xy;
        alpha = planar(color1, bp, bp.a, scale).w * bp.w.x + planar(color1, bp, bp.b, scale).w * bp.w.y;
    } else {
        alpha = textureSample(color1, wrap, in.uv).w;
    }
    if alpha - material.misc.y - 0.001 < 0.0 {
        discard;
    }
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if frame.mirror.y > 0.5 && in.world.z < frame.mirror.x - 1.0 {
        discard;
    }
    let flip = has(BACKFACE_NORMALS) && !has(DONT_FLIP);
    let vn = vertex_normal(in, flip, front);
    let s = surface(in, front, flip, vn);
    // CS2 draws an alpha-tested material where its depth prepass left depth (an equal depth
    // test); here the same test leaves the same texels out.
    if has(ALPHA_TEST) && s.alpha - material.misc.y - 0.001 < 0.0 {
        discard;
    }
    return vec4(finish(in, front, flip, vn, s), select(in.color.a, 1.0, has(ALPHA_LAYER)));
}
