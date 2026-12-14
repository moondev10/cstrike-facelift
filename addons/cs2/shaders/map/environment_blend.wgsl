// csgo_environment_blend as CS2 draws it at the highest preset's shader quality (its compiled
// programs: S_ENABLE_LAYER_3, S_BLEND_EFFECTS_2/3, S_DETAIL_NORMAL, S_SHARED_COLOR_OVERLAY and
// S_ALPHA_TEST in one module, by flags): two or three csgo_environment surfaces (with the
// material reference's adjustments) blended by the paint and their heights (the blend softened
// with the distance by the height maps' mip), each later layer over what is under it with its
// borders and bevels, its colour, normal, roughness, metalness and occlusion combined or
// replacing; the shared colour overlay, the vertex colour; then `environment_lit.wgsl`'s
// wetness, snow and light.

// A layer's constants (the k-th layer's variables, `…k`).
struct Layer {
    // g_vTexCoordXform0_k, g_vTexCoordXform1_k and the detail's: rows (xy, offset in w)
    xform0: vec4<f32>,
    xform1: vec4<f32>,
    detail_xform0: vec4<f32>,
    detail_xform1: vec4<f32>,
    // g_nUVSetk, g_nDetailUVSetk, flags (below), 0
    sets: vec4<i32>,
    // g_vTexCoordScalek, g_vDetailTexCoordScalek
    scales: vec4<f32>,
    normal_xform: vec4<f32>,
    detail_normal_xform: vec4<f32>,
    // g_fTintMaskContrastk, g_fTintMaskBrightnessk, g_fTextureRoughnessContrastk,
    // g_fTextureRoughnessBrightnessk
    contrast: vec4<f32>,
    // g_fTextureNormalContrastk, g_fDetailTextureNormalContrastk, g_flHeightMapScalek,
    // g_flHeightMapZeroPointk
    normals: vec4<f32>,
    // g_vAmbientOcclusionLevelsk, g_flWetnessDarkeningStrengthk
    ao_levels: vec4<f32>,
    // g_mTextureColorAdjustk, g_mTextureAdjustk: colour → colour (w 1)
    color_adjust: mat4x4<f32>,
    texture_adjust: mat4x4<f32>,
    // g_flBlendSoftnessk, g_flMaskWithHeightk, g_flSnowGlintStrengthk, 0
    blend: vec4<f32>,
    // g_vFacingDirectionk, g_flFacingDirectionMaskSpreadk
    facing: vec4<f32>,
    // g_vFacingDirectionMaskNormalMapStrengthk, g_vFacingDirectionMaskSoftnessk,
    // g_fBorderRoughnessk, 0
    facing2: vec4<f32>,
    // g_flBorderSpreadk, g_flBorderSoftnessk, g_flBorderOffsetk, 0
    border: vec4<f32>,
    // g_vBorderTintk, 0
    border_tint: vec4<f32>,
    // g_vBorderLayerAmountk, g_vBevelLayerAmountk
    amounts: vec4<f32>,
    // g_flBevelSpreadk, g_flBevelSoftnessk, g_flBevelStrengthk, g_flBevelCurvek
    bevel: vec4<f32>,
    // g_flColorReplacek, g_flColorOverlayk, g_flNormalReplacek, g_flNormalCombinek
    combine: vec4<f32>,
    // g_flRoughnessReplacek, g_flRoughnessCombinek, g_flMetalnessReplacek,
    // g_flMetalnessCombinek
    combine2: vec4<f32>,
    // g_flAOReplacek, g_flAOCombinek, 0, 0
    combine3: vec4<f32>,
}

// Layer flags (`Layer::sets`'s third).
const L_SNOW: i32 = 1;
const L_ADJUST_BASE_COLOR: i32 = 2;
const L_METALNESS: i32 = 4;
const L_MODEL_TINT: i32 = 8;
const L_VERTEX_COLOR: i32 = 16;
const L_MASK_VERTEX_COLOR: i32 = 32;
const L_BORDER_TINT_MASK: i32 = 64;
const L_BORDER_ROUGHNESS: i32 = 128;
const L_COLORIZE: i32 = 256;
const L_REPLACE: i32 = 512;
const L_MOD2X: i32 = 1024;
const L_MULTIPLY: i32 = 2048;
const L_FACING: i32 = 4096;
const L_OVERLAY: i32 = 8192;
const L_OVERLAY_MASK: i32 = 16384;

struct Material {
    // g_vColorTint (rgb), g_flModelTintAmount
    color_tint: vec4<f32>,
    // g_vOverlayTexCoordXform0, g_vOverlayTexCoordXform1
    overlay_xform0: vec4<f32>,
    overlay_xform1: vec4<f32>,
    // g_vOverlayTexCoordScale, g_flOverlayDarknessContrast, g_flOverlayBrightnessContrast
    overlay: vec4<f32>,
    // g_nColorOverlayUVSet, 0, flags (`environment_lit.wgsl`'s, then the module's below),
    // 1 lightmapped (else probe-lit)
    sets: vec4<i32>,
    // g_vBiplanarTexCoordScale, g_flReflectance
    biplanar: vec4<f32>,
    // g_flBlendSoftnessDistanceModifierStrength, g_flAlphaTestReference,
    // g_flAntiAliasedEdgeStrength, 0
    misc: vec4<f32>,
    wetness: Wetness,
    layers: array<Layer, 3>,
}

const DETAIL: i32 = 128;
const LAYER_3: i32 = 256;
const EFFECTS_2: i32 = 512;
const EFFECTS_3: i32 = 1024;
const SHARED_OVERLAY: i32 = 2048;
const ALPHA_TEST: i32 = 4096;
const BIPLANAR_ANY: i32 = 8192;

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var color1: texture_2d<f32>;
@group(1) @binding(2) var normal1: texture_2d<f32>;
@group(1) @binding(3) var height1: texture_2d<f32>;
@group(1) @binding(4) var detail1: texture_2d<f32>;
@group(1) @binding(5) var color2: texture_2d<f32>;
@group(1) @binding(6) var normal2: texture_2d<f32>;
@group(1) @binding(7) var height2: texture_2d<f32>;
@group(1) @binding(8) var detail2: texture_2d<f32>;
@group(1) @binding(9) var color3: texture_2d<f32>;
@group(1) @binding(10) var normal3: texture_2d<f32>;
@group(1) @binding(11) var height3: texture_2d<f32>;
@group(1) @binding(12) var detail3: texture_2d<f32>;
@group(1) @binding(13) var overlay_tex: texture_2d<f32>;
@group(1) @binding(14) var wrap: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    // The first and second layers' UVs.
    @location(3) uv_a: vec4<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
    @location(10) model_tint: vec4<f32>,
    // The overlay's UV (else the first layer's) and the second layer's; the third layer's and its
    // detail's; the first and second layers' details'.
    @location(11) uv_b: vec4<f32>,
    @location(12) uv_c: vec4<f32>,
    @location(13) uv_d: vec4<f32>,
}

fn has_layer(k: i32, flag: i32) -> bool {
    return (material.layers[k].sets.z & flag) != 0;
}

// A UV set's coordinates through a transform (`set` > 0; else as they are).
fn uv_through(uv_set: i32, uv: vec2<f32>, uv2: vec2<f32>, x0: vec4<f32>, x1: vec4<f32>, keep: vec2<f32>) -> vec2<f32> {
    if uv_set <= 0 {
        return keep;
    }
    let src = select(uv, uv2, uv_set == 2);
    return vec2(dot(src, x0.xy) + x0.w, dot(src, x1.xy) + x1.w);
}

// The vertex program: each layer's UV set and its detail's through their transforms, the
// overlay's; the model's tint, the colour tint by the vertex colour, the paint.
fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    var out = placed(v, m, (m * vec4(v.position, 1.0)).xyz);
    let l = material.layers;
    let l1 = uv_through(l[0].sets.x, v.uv, v.uv2, l[0].xform0, l[0].xform1, v.uv);
    let l2 = uv_through(l[1].sets.x, v.uv, v.uv2, l[1].xform0, l[1].xform1, v.uv2);
    var l3 = vec2(v.uv);
    if l[2].sets.x != 0 {
        let src = select(v.uv, v.uv2, l[2].sets.x == 2);
        l3 = vec2(dot(src, l[2].xform0.xy) + l[2].xform0.w, dot(src, l[2].xform1.xy) + l[2].xform1.w);
    }
    let d1_set = select(l[0].sets.y, l[0].sets.x, l[0].sets.y == -1);
    let d2_set = select(l[1].sets.y, l[1].sets.x, l[1].sets.y == -1);
    let d3_set = select(l[2].sets.y, l[2].sets.x, l[2].sets.y == -1);
    let d1 = uv_through(d1_set, v.uv, v.uv2, l[0].detail_xform0, l[0].detail_xform1, vec2(0.0));
    let d2 = uv_through(d2_set, v.uv, v.uv2, l[1].detail_xform0, l[1].detail_xform1, vec2(0.0));
    var d3 = v.uv2;
    if d3_set != 0 {
        let src = select(v.uv, v.uv2, d3_set == 2);
        d3 = vec2(dot(src, l[2].detail_xform0.xy) + l[2].detail_xform0.w, dot(src, l[2].detail_xform1.xy) + l[2].detail_xform1.w);
    }
    let overlay = uv_through(material.sets.x, v.uv, v.uv2, material.overlay_xform0, material.overlay_xform1, l1);
    out.uv_a = vec4(l1, l2);
    out.uv_b = vec4(overlay, l2);
    out.uv_c = vec4(l3, d3);
    out.uv_d = vec4(d1, d2);
    let tint = srgb_to_linear(v.tint.rgb);
    out.model_tint = vec4(tint, material.color_tint.w * (1.0 - min(tint.r, min(tint.g, tint.b))));
    out.color = vec4(material.color_tint.rgb * mix(vec3(1.0), v.vcolor.rgb, vec3(v.vcolor.a)), v.tint.a);
    out.paint = v.paint;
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

// Layer `k`'s texture `which` (0 colour, 1 normal, 2 height, 3 detail normal) at `uv` with the
// derivatives given.
fn tex(k: i32, which: i32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    switch k * 4 + which {
        case 0: { return textureSampleGrad(color1, wrap, uv, dx, dy); }
        case 1: { return textureSampleGrad(normal1, wrap, uv, dx, dy); }
        case 2: { return textureSampleGrad(height1, wrap, uv, dx, dy); }
        case 3: { return textureSampleGrad(detail1, wrap, uv, dx, dy); }
        case 4: { return textureSampleGrad(color2, wrap, uv, dx, dy); }
        case 5: { return textureSampleGrad(normal2, wrap, uv, dx, dy); }
        case 6: { return textureSampleGrad(height2, wrap, uv, dx, dy); }
        case 7: { return textureSampleGrad(detail2, wrap, uv, dx, dy); }
        case 8: { return textureSampleGrad(color3, wrap, uv, dx, dy); }
        case 9: { return textureSampleGrad(normal3, wrap, uv, dx, dy); }
        case 10: { return textureSampleGrad(height3, wrap, uv, dx, dy); }
        default: { return textureSampleGrad(detail3, wrap, uv, dx, dy); }
    }
}

// Layer `k`'s height map's size and mips.
fn height_size(k: i32) -> vec3<f32> {
    switch k {
        case 0: { return vec3(vec2<f32>(textureDimensions(height1)), f32(textureNumLevels(height1))); }
        case 1: { return vec3(vec2<f32>(textureDimensions(height2)), f32(textureNumLevels(height2))); }
        default: { return vec3(vec2<f32>(textureDimensions(height3)), f32(textureNumLevels(height3))); }
    }
}

// The mip a texture of `size` (its mips in z) is read at for `uv` (the sampler's anisotropic
// rule, at most 8 taps) [INFERENCE: the hardware's own rule, which `calculate_clamped_lod`
// reports, varies by GPU].
fn clamped_lod(size: vec3<f32>, uv: vec2<f32>) -> f32 {
    let px = length(dpdx(uv) * size.xy);
    let py = length(dpdy(uv) * size.xy);
    let most = max(px, py);
    let taps = min(ceil(most / max(min(px, py), 1e-8)), 8.0);
    return clamp(log2(max(most / taps, 1e-8)), 0.0, size.z - 1.0);
}

fn tex_planar(k: i32, which: i32, b: Biplanar, axes: vec2<i32>, scale: vec2<f32>) -> vec4<f32> {
    return tex(k, which, plane(b.p, axes) * scale, plane(b.dx, axes) * scale, plane(b.dy, axes) * scale);
}

// Layer `k`'s normal map's normal on the planes (as `planar_normal`): the weighted planes' tangent
// directions by their normals; with `rough`, the normal map's roughness weighted.
fn tex_planar_normal(k: i32, which: i32, b: Biplanar, scale: vec2<f32>) -> vec4<f32> {
    let s1 = tex_planar(k, which, b, b.a, scale);
    let n1 = decode_normal(s1.xy) * b.w.x;
    var bent = axis_u(b.a.x) * n1.x + axis_v(b.a.y) * n1.y;
    var rough = s1.z * b.w.x;
    if b.w.y > 0.0 {
        let s2 = tex_planar(k, which, b, b.b, scale);
        let n2 = decode_normal(s2.xy) * b.w.y;
        bent += axis_u(b.b.x) * n2.x + axis_v(b.b.y) * n2.y;
        rough += s2.z * b.w.y;
    }
    return vec4(bent, rough);
}

// The shared frame: the vertex normal, its frame, the derivative frame of the last UV set past 1.
struct Basis {
    vn: vec3<f32>,
    n: vec3<f32>,
    t0: vec3<f32>,
    b0: vec3<f32>,
    t1: vec3<f32>,
    b1: vec3<f32>,
    bp: Biplanar,
}

fn basis_of(in: VertexOut, front: bool, flip: bool, vn: vec3<f32>) -> Basis {
    let l = material.layers;
    let inv_len = 1.0 / length(in.normal);
    let n = in.normal * inv_len * select(1.0, -1.0, flip && !front);
    let sign = select(-1.0, 1.0, in.tangent.w > 0.0);
    var uv = select(vec2(0.0), in.uv_a.xy, l[0].sets.x > 1);
    uv = select(uv, in.uv_a.zw, l[1].sets.x > 1);
    uv = select(uv, in.uv_c.xy, l[2].sets.x > 1);
    uv = select(uv, in.uv_d.xy, l[0].sets.y > 1);
    uv = select(uv, in.uv_d.zw, l[1].sets.y > 1);
    uv = select(uv, in.uv_c.zw, l[2].sets.y > 1);
    var t1 = vec3(0.0);
    var b1 = vec3(0.0);
    if l[0].sets.x > 1 || l[1].sets.x > 1 || l[2].sets.x > 1 || l[0].sets.y > 1 || l[1].sets.y > 1 || l[2].sets.y > 1 {
        let rel = in.world - frame.eye.xyz;
        let px = dpdx(rel);
        let py = dpdy(rel);
        let ux = dpdx(uv);
        let uy = dpdy(uv);
        let det = dot(ux, vec2(uy.y, -uy.x));
        let s = select(1.0, -1.0, det < 0.0);
        let w = vec2(uy.y, -ux.y) * s;
        let t = (px - n * dot(px, n)) * w.x + (py - n * dot(py, n)) * w.y;
        t1 = select(t, normalize(t), abs(det) > 0.0);
        b1 = cross(n, t1) * (s * select(1.0, -1.0, dot(py, cross(n, px)) < 0.0));
    }
    var bp = Biplanar(vec2(0), vec2(0), vec2(0.0), vec3(0.0), vec3(0.0), vec3(0.0));
    if has(BIPLANAR_ANY) {
        bp = biplanar(vn, in.world);
    }
    return Basis(vn, n, in.tangent.xyz * inv_len, cross(in.normal, in.tangent.xyz) * sign * inv_len, t1, b1, bp);
}

// Layer `k`'s UV, detail UV and their sets.
struct Uvs {
    uv: vec2<f32>,
    detail: vec2<f32>,
}

fn uvs(in: VertexOut, k: i32) -> Uvs {
    switch k {
        case 0: { return Uvs(in.uv_a.xy, in.uv_d.xy); }
        case 1: { return Uvs(in.uv_a.zw, in.uv_d.zw); }
        default: { return Uvs(in.uv_c.xy, in.uv_c.zw); }
    }
}

// Layer `k`'s height texel (the blend's) and the mip it is read at.
struct Height {
    h: vec4<f32>,
    lod: f32,
}

fn height_of(in: VertexOut, k: i32, f: Basis) -> Height {
    let l = material.layers[k];
    let uv = uvs(in, k).uv;
    var h: vec4<f32>;
    if l.sets.x == 0 {
        let s = l.scales.xy;
        h = tex_planar(k, 2, f.bp, f.bp.a, s) * f.bp.w.x + tex_planar(k, 2, f.bp, f.bp.b, s) * f.bp.w.y;
    } else {
        h = tex(k, 2, uv, dpdx(uv), dpdy(uv));
    }
    return Height(h, clamped_lod(height_size(k), uv));
}

// A layer's own surface: its colour (adjusted and tinted, by the model), its normal (contrasted,
// with its detail), roughness, occlusion, metalness and tint mask.
struct Read {
    color: vec3<f32>,
    normal: vec3<f32>,
    rough: f32,
    ao: f32,
    metal: f32,
    mask: f32,
}

// Layer `k` read (`colour`, `normals`: whether its colour and normal map are read at all, the
// later layers' only where their effects need them).
fn read_layer(in: VertexOut, k: i32, f: Basis, h: vec4<f32>, colour: bool, normals: bool) -> Read {
    let l = material.layers[k];
    let u = uvs(in, k);
    let vn = f.vn;
    let scale = l.scales.xy;
    var c = vec4(0.0);
    var rough = 0.0;
    var normal = vec3(0.0);
    if l.sets.x == 0 {
        if colour {
            c = tex_planar(k, 0, f.bp, f.bp.a, scale) * f.bp.w.x;
            if f.bp.w.y > 0.0 {
                c += tex_planar(k, 0, f.bp, f.bp.b, scale) * f.bp.w.y;
            }
        }
        if normals {
            let n = tex_planar_normal(k, 1, f.bp, scale);
            normal = normalize(n.xyz + vn);
            rough = n.w;
        } else {
            normal = normalize(vn + vn);
        }
    } else {
        let dx = dpdx(u.uv);
        let dy = dpdy(u.uv);
        if colour {
            c = tex(k, 0, u.uv, dx, dy);
        }
        if normals {
            let nm = tex(k, 1, u.uv, dx, dy);
            rough = nm.z;
            let derived = l.sets.x > 1;
            normal = gradient_normal(nm.xy, l.normal_xform, f.n, select(f.t0, f.t1, derived), select(f.b0, f.b1, derived));
        }
    }
    if k == 0 || normals {
        rough = clamp(((l.contrast.z * (rough - 0.5)) + 0.5) * l.contrast.w, 0.0, 1.0);
        normal = normalize(mix(vn, normal, vec3(l.normals.x)));
    }
    if has(DETAIL) && l.normals.y != 0.0 {
        let detail_set = select(l.sets.y, l.sets.x, l.sets.y == -1);
        var detail: vec3<f32>;
        if detail_set == 0 {
            let s = l.scales.zw * select(vec2(1.0), scale, l.sets.y == -1);
            let n = tex_planar_normal(k, 3, f.bp, s);
            detail = normalize(n.xyz + vn);
        } else {
            let uv = u.detail * select(vec2(1.0), scale, l.sets.y == -1);
            let d = tex(k, 3, uv, dpdx(uv), dpdy(uv));
            let derived = detail_set > 1;
            detail = gradient_normal(d.xy, l.detail_normal_xform, f.n, select(f.t0, f.t1, derived), select(f.b0, f.b1, derived));
        }
        normal = normalize(mix(vn, (normal + normalize(mix(vn, detail, vec3(l.normals.y)))) * 0.5, vec3(2.0)));
    }
    let lv = l.ao_levels;
    let ao = clamp(mix(lv.x, lv.z, pow(c.w, lv.y)), 0.0, 1.0);
    let metal = h.w * f32(has_layer(k, L_METALNESS));
    let mask = clamp(((l.contrast.x * (h.y - 0.5)) + 0.5) * l.contrast.y, 0.0, 1.0);
    let c1 = vec4(c.rgb, 1.0);
    var adjusted = c.rgb;
    if has_layer(k, L_ADJUST_BASE_COLOR) {
        adjusted = (l.texture_adjust * c1).xyz;
    }
    adjusted = mix(adjusted, (l.color_adjust * c1).xyz, vec3(mask));
    let strength = in.model_tint.w * mask * f32(has_layer(k, L_MODEL_TINT));
    return Read(model_tinted(adjusted, in.model_tint.rgb, strength), normal, rough, ao, metal, mask);
}

// csgo's luminance-keeping tint of `c` towards `tint`'s hue by `strength` (at most three times its
// brightness by the tint's greatest channel).
fn model_tinted(c: vec3<f32>, tint: vec3<f32>, strength: f32) -> vec3<f32> {
    let luma = dot(c, LUMA);
    let hue = normalize(max(tint, vec3(0.001)));
    let tinted = hue * min(luma / dot(hue, LUMA), 3.0 * luma * max(tint.r, max(tint.g, tint.b)));
    return clamp(mix(c, tinted, vec3(strength)), vec3(0.0), vec3(1.0));
}

// What the layers under one make together: colour, normal, roughness, occlusion, metalness, snow,
// height (the wetness's), tint mask; the blend's heights: the previous layers' heights above
// their zero points mixed, their scale, the blend offset, the mixed height (`Hacc`).
struct Acc {
    color: vec3<f32>,
    normal: vec3<f32>,
    rough: f32,
    ao: f32,
    metal: f32,
    snow: f32,
    height: f32,
    mask: f32,
    rel: f32,
    scale: f32,
    offset: f32,
    level: f32,
}

// csgo's sRGB encoding of a linear colour (the overlay's doubling reads it so).
fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(pow(c, vec3(0.41666666)) * 1.055 - 0.055, c * 12.92, c <= vec3(0.0031308));
}

// Layer `k` (1 or 2) over `acc`: its blend from the paint (`paint`), the heights (all the layers'
// blend heights so far in `heights`, the softness `soft`, the distance softening `dist`), its
// effects (`effects`: borders and bevel); what it leaves.
struct Blended {
    acc: Acc,
    blend: f32,
    mask: f32,
}

fn blend_layer(in: VertexOut, k: i32, f: Basis, acc: Acc, paint: f32, soft: f32, dist: f32, lo: f32, hi: f32, h1: f32, h2: f32, effects: bool) -> Blended {
    let l = material.layers[k];
    let vn = f.vn;
    let hk = height_of(in, k, f);
    let h = hk.h;
    let colour = !(l.combine.y == 0.0 && l.combine.x == 0.0 && l.combine3.y == 0.0 && l.combine3.x == 0.0);
    let normals = !(l.combine.w == 0.0 && l.combine.z == 0.0 && l.combine2.y == 0.0 && l.combine2.x == 0.0);
    let zero = l.normals.w + dist * 0.5;
    let s = l.normals.z + soft;
    var k_scale = s - soft * 2.0;
    k_scale = select(k_scale, 0.0001, k_scale == 0.0);
    let rel = h.x - zero;
    let own = rel * k_scale;
    var m = paint;
    if has_layer(k, L_FACING) {
        m = paint * clamp((((dot(l.facing.xyz, mix(vn, acc.normal, vec3(l.facing2.x))) - 1.0) + (l.facing.w * 2.0)) / (l.facing2.y * 2.0)) + 0.5, 0.0, 1.0);
    }
    let offset = mix((lo - (1.0 - zero) * s) - soft, hi - (-zero) * s, m);
    let height = own + offset;
    let hm = mix(0.5, h.x, l.blend.y);
    var blend: f32;
    if k == 1 {
        let v = max(vec2(h1, height) - vec2(max(h1, height)) + vec2(soft), vec2(0.0));
        blend = clamp((v.y / (v.x + 0.0001 + v.y)) * hm * 2.0, 0.0, 1.0);
    } else {
        let v = max(vec3(h1, h2, height) - vec3(max(acc.level, height)) + vec3(soft), vec3(0.0));
        blend = clamp((v.z / (v.x + 0.0001 + v.y + v.z)) * hm * 2.0, 0.0, 1.0);
    }
    let on = blend > 0.05;
    var r = Read(vec3(0.0), vec3(0.0), 0.0, 0.0, h.w, h.y);
    if on {
        r = read_layer(in, k, f, h, colour, normals);
    }
    var color = acc.color;
    var layer_color = r.color;
    var rough_acc = acc.rough;
    var rough_layer = r.rough;
    var normal = acc.normal;
    if effects {
        // The border about the layer's edge (its spread, softness and offset), tinting what is
        // under it and the layer by their amounts, where the tint mask lets it.
        let amount = clamp(l.amounts.xy * hm * 2.0, vec2(0.0), vec2(1.0));
        let under = acc.rel * (acc.scale + l.border.y) + acc.offset;
        let over = ((rel * (k_scale - l.border.y)) + offset) - l.border.y;
        let edge = clamp(m * 10.0, 0.0, 1.0) * clamp((1.0 - m) * 10.0, 0.0, 1.0);
        let over_spread = over + (l.border.x + l.border.z) * edge;
        let under_spread = under + (l.border.x - l.border.z) * edge;
        let a = max(vec2(0.0), vec2(under, over_spread) - vec2((max(under, over_spread) - soft) - l.border.y));
        let b = max(vec2(0.0), vec2(under_spread, over) - vec2((max(under_spread, over) - soft) - l.border.y));
        let shape = (a.y / (a.x + 0.001 + a.y)) * ((b.x + 0.001) / (b.x + 0.001 + b.y));
        var tint_mask = 1.0;
        if has_layer(k, L_BORDER_TINT_MASK) {
            tint_mask = mix(acc.mask, r.mask, blend);
        }
        let tint = l.border_tint.rgb;
        if has_layer(k, L_COLORIZE) {
            layer_color = mix(layer_color, model_tinted(layer_color, tint, tint_mask), vec3(shape * amount.y));
            color = mix(color, model_tinted(color, tint, tint_mask), vec3(shape * amount.x));
        }
        let t = shape * tint_mask;
        if has_layer(k, L_REPLACE) {
            layer_color = mix(layer_color, tint, vec3(t * amount.y));
            color = mix(color, tint, vec3(t * amount.x));
        } else if has_layer(k, L_MOD2X) {
            layer_color *= mix(vec3(1.0), tint * 2.0, vec3(t * amount.y));
            color *= mix(vec3(1.0), tint * 2.0, vec3(t * amount.x));
        } else if has_layer(k, L_MULTIPLY) {
            layer_color *= mix(vec3(1.0), tint, vec3(t * amount.y));
            color *= mix(vec3(1.0), tint, vec3(t * amount.x));
        }
        if has_layer(k, L_BORDER_ROUGHNESS) {
            rough_acc = mix(rough_acc, l.facing2.z, t * amount.x);
            rough_layer = mix(rough_layer, l.facing2.z, t * amount.y);
        }
        // The bevel along the edge: the surface pushed out along the vertex normal by the bevel's
        // curve, its screen-space normal blended in.
        if l.bevel.z != 0.0 && (l.amounts.z != 0.0 || l.amounts.w != 0.0) {
            let below = acc.rel * (acc.scale + l.bevel.y) + acc.offset;
            let above = ((rel * (k_scale - l.bevel.y)) + offset) + l.bevel.x;
            let v = max(vec2(0.0), vec2(below, above) - vec2((max(below, above) - soft) - l.bevel.y));
            let t2 = (v / (v.x + 0.001 + v.y)).y;
            let curve = max(0.2, l.bevel.w * 2.0);
            let up = pow(smoothstep(0.0, 0.5, t2), curve);
            let down = pow(smoothstep(1.0, 0.5, t2), curve);
            let p = in.world + vn * (((up + 1.0) - down) * l.bevel.z) * 100.0;
            let g = cross(dpdy(p), dpdx(p));
            if length(g) > 0.0 {
                let w = up * down * smoothstep(0.0, l.bevel.y, m) * edge * mix(1.0, l.amounts.z, blend) * mix(l.amounts.w, 1.0, blend);
                normal = normalize(mix(vn, (acc.normal + normalize(mix(vn, normalize(g), vec3(w)))) * 0.5, vec3(2.0)));
            }
        }
    }
    var out = acc;
    out.color = color;
    out.rough = rough_acc;
    out.normal = normal;
    if on {
        if colour {
            out.ao = mix(acc.ao * mix(1.0, r.ao, blend * l.combine3.y), r.ao, blend * l.combine3.x);
            out.color = mix(color * mix(vec3(1.0), to_srgb(layer_color) * 2.0, vec3(blend * l.combine.y)), layer_color, vec3(blend * l.combine.x));
        }
        if normals {
            out.rough = mix(rough_acc * (1.0 + ((rough_layer - rough_acc) * 2.0) * blend * l.combine2.y), rough_layer, blend * l.combine2.x);
            out.normal = mix(mix(normal, normalize(mix(vn, (normal + r.normal) * 0.5, vec3(2.0))), vec3(blend * l.combine.w)), r.normal, vec3(blend * clamp((height + zero) - acc.level, 0.0, 1.0) * l.combine.z));
        }
        out.metal = mix(acc.metal * mix(1.0, r.metal * 2.0, blend * l.combine2.w), r.metal, blend * l.combine2.z);
        out.snow = mix(acc.snow, f32(has_layer(k, L_SNOW)), blend);
        var adjusted = h.x;
        if has(WET_HEIGHT_ADJUST) {
            adjusted = max(0.0, ((h.x + 0.5) - l.normals.w) * l.normals.z);
        }
        out.height = mix(acc.height, adjusted, blend);
    }
    out.mask = mix(acc.mask, r.mask, blend);
    out.rel = mix(acc.rel, rel, blend);
    out.scale = mix(acc.scale, k_scale, blend);
    out.offset = mix(acc.offset, offset, blend);
    out.level = mix(acc.level, own, blend);
    return Blended(out, select(0.0, blend, on), r.mask);
}

// The paint's blends, the layers through each other; the overlay and the vertex colour.
fn surface(in: VertexOut, front: bool, flip: bool, vn: vec3<f32>) -> Surface {
    let f = basis_of(in, front, flip, vn);
    let l = material.layers;
    let b2 = clamp(in.paint.x * 1.1 - 0.05, 0.0, 1.0);
    let b3 = clamp(in.paint.y * 1.1 - 0.05, 0.0, 1.0);
    let w = normalize(vec3(clamp(1.0 - b2 - b3, 0.0, 1.0), b2, b3));
    // The first layer, and the blend's height space it sets.
    let hk1 = height_of(in, 0, f);
    let h1 = hk1.h;
    let r1 = read_layer(in, 0, f, h1, true, true);
    let strength = material.misc.x;
    let d1 = hk1.lod * hk1.lod * (0.0125 + fwidth(h1.x * l[0].normals.z)) * 0.02 * strength * w.x;
    let soft = max(min(in.paint.w + l[1].blend.x, 1.0), 0.0001) + d1;
    let zero1 = l[0].normals.w + d1 * 0.5;
    let s1 = l[0].normals.z + soft;
    let lo = -zero1 * s1;
    let hi = (1.0 - zero1) * s1;
    let rel1 = h1.x - zero1;
    let height1 = rel1 * s1;
    var height1_adj = h1.x;
    if has(WET_HEIGHT_ADJUST) {
        height1_adj = max(0.0, ((h1.x + 0.5) - l[0].normals.w) * l[0].normals.z);
    }
    var acc = Acc(r1.color, r1.normal, r1.rough, r1.ao, r1.metal, f32(has_layer(0, L_SNOW)), height1_adj, r1.mask, rel1, s1, 0.0, height1);
    // The second layer.
    let hk2 = height_of(in, 1, f);
    let d2 = d1 + hk2.lod * hk2.lod * (0.0125 + fwidth(hk2.h.x * l[1].normals.z)) * 0.02 * strength * w.y;
    let soft2 = soft + d2;
    let second = blend_layer(in, 1, f, acc, b2, soft2, d2, lo, hi, height1, 0.0, has(EFFECTS_2));
    acc = second.acc;
    var blend3 = 0.0;
    var mask3 = 0.0;
    if has(LAYER_3) {
        let hk3 = height_of(in, 2, f);
        let d3 = d2 + hk3.lod * hk3.lod * (0.0125 + fwidth(hk3.h.x * l[2].normals.z)) * 0.02 * strength * w.z;
        let soft3 = max(min(in.paint.w + l[2].blend.x, 1.0), 0.0001) + d3;
        // The second layer's blend height (its own plus its offset) for the three-way weights.
        let zero2 = l[1].normals.w + d2 * 0.5;
        let s2 = l[1].normals.z + soft2;
        var k2 = s2 - soft2 * 2.0;
        k2 = select(k2, 0.0001, k2 == 0.0);
        let h2_rel = hk2.h.x - zero2;
        var m2 = b2;
        if has_layer(1, L_FACING) {
            m2 = b2 * clamp((((dot(l[1].facing.xyz, mix(vn, r1.normal, vec3(l[1].facing2.x))) - 1.0) + (l[1].facing.w * 2.0)) / (l[1].facing2.y * 2.0)) + 0.5, 0.0, 1.0);
        }
        let height2 = h2_rel * k2 + mix((lo - (1.0 - zero2) * s2) - soft2, hi - (-zero2) * s2, m2);
        let third = blend_layer(in, 2, f, acc, b3, soft3, d3, lo, hi, height1, height2, has(EFFECTS_3));
        acc = third.acc;
        blend3 = third.blend;
        mask3 = third.mask;
    }
    let blend2 = second.blend;
    let w2 = blend2 * (1.0 - blend3);
    let w1 = clamp((1.0 - w2) - blend3, 0.0, 1.0);
    var color = acc.color;
    // The shared colour overlay over the layers it is on (where their tint masks let it).
    if has(SHARED_OVERLAY) {
        let on = select(1.0, r1.mask, has_layer(0, L_OVERLAY_MASK)) * f32(has_layer(0, L_OVERLAY)) * w1 + select(1.0, second.mask, has_layer(1, L_OVERLAY_MASK)) * f32(has_layer(1, L_OVERLAY)) * w2 + select(1.0, mask3, has_layer(2, L_OVERLAY_MASK)) * f32(has_layer(2, L_OVERLAY)) * blend3;
        if on > 0.0 {
            var o: vec4<f32>;
            if material.sets.x == 0 {
                let s = material.overlay.xy;
                o = tex_overlay(plane(f.bp.p, f.bp.a) * s, plane(f.bp.dx, f.bp.a) * s, plane(f.bp.dy, f.bp.a) * s) * f.bp.w.x;
                if f.bp.w.y > 0.0 {
                    o += tex_overlay(plane(f.bp.p, f.bp.b) * s, plane(f.bp.dx, f.bp.b) * s, plane(f.bp.dy, f.bp.b) * s) * f.bp.w.y;
                }
            } else {
                o = tex_overlay(in.uv_b.xy, dpdx(in.uv_b.xy), dpdy(in.uv_b.xy));
            }
            let e = (o * 2.0 - 1.0).xyz;
            let dark = material.overlay.z;
            let bright = material.overlay.w;
            let adjust = max(vec3(0.0), (vec3(1.0) - pow(vec3(1.0) - max(vec3(0.0), e), vec3(bright))) * bright + (pow(vec3(1.0) + min(vec3(0.0), e), vec3(dark)) - 1.0) * dark + 1.0);
            color *= mix(vec3(1.0), adjust, vec3(on));
        }
    }
    // The vertex colour where the layers take it (all of them, or their tint masks).
    let unmasked = f32(!has_layer(0, L_MASK_VERTEX_COLOR)) * w1 + f32(!has_layer(1, L_MASK_VERTEX_COLOR)) * w2 + f32(!has_layer(2, L_MASK_VERTEX_COLOR)) * blend3;
    let masks = r1.mask * w1 + second.mask * w2 + mask3 * blend3;
    let enabled = f32(has_layer(0, L_VERTEX_COLOR)) * w1 + f32(has_layer(1, L_VERTEX_COLOR)) * w2;
    let vertex = clamp(clamp(unmasked + masks, 0.0, 1.0) * enabled + f32(has_layer(2, L_VERTEX_COLOR)) * blend3, 0.0, 1.0);
    color *= mix(vec3(1.0), in.color.rgb, vec3(vertex));
    let glint = mix(mix(f32(has_layer(0, L_SNOW)) * l[0].blend.z, f32(has_layer(1, L_SNOW)) * l[1].blend.z, w2), f32(has_layer(2, L_SNOW)) * l[2].blend.z, blend3);
    let darkening = mix(mix(l[0].ao_levels.w, l[1].ao_levels.w, w2 * l[1].combine.x), l[2].ao_levels.w, blend3 * l[2].combine.x);
    return Surface(color, acc.ao, acc.rough, acc.normal, acc.height, acc.metal, acc.snow, glint, darkening, 1.0);
}

fn tex_overlay(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    return textureSampleGrad(overlay_tex, wrap, uv, dx, dy);
}

// The depth prepass: the alpha-tested texels left out (the first layer's colour's alpha against
// the reference).
@fragment
fn fs_depth(in: VertexOut, @builtin(front_facing) front: bool) {
    if !has(ALPHA_TEST) || alpha(in, front) - material.misc.y - 0.001 >= 0.0 {
        return;
    }
    discard;
}

fn alpha(in: VertexOut, front: bool) -> f32 {
    let l = material.layers[0];
    if l.sets.x == 0 {
        let flip = has(BACKFACE_NORMALS) && !has(DONT_FLIP);
        let bp = biplanar(vertex_normal(in, flip, front), in.world);
        return tex_planar(0, 0, bp, bp.a, l.scales.xy).w * bp.w.x + tex_planar(0, 0, bp, bp.b, l.scales.xy).w * bp.w.y;
    }
    return tex(0, 0, in.uv_a.xy, dpdx(in.uv_a.xy), dpdy(in.uv_a.xy)).w;
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if frame.mirror.y > 0.5 && in.world.z < frame.mirror.x - 1.0 {
        discard;
    }
    if has(ALPHA_TEST) && alpha(in, front) - material.misc.y - 0.001 < 0.0 {
        discard;
    }
    let flip = has(BACKFACE_NORMALS) && !has(DONT_FLIP);
    let vn = vertex_normal(in, flip, front);
    let s = surface(in, front, flip, vn);
    return vec4(finish(in, front, flip, vn, s), in.color.a);
}
