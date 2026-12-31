// csgo_weapon (its own pixel shader's formulas, decompiled from its SPIR-V) over the shared
// model core (`model_core.wgsl`): the colour texture (sRGB), a hemi-octahedral normal map,
// ambient occlusion, roughness in the metalness texture's R, metalness in its G (remapped) and
// the pearlescent mask in its B. CS2's rain on the surface (its rain ripples texture), its
// pearlescence and iridescence, its frost (its frost texture, melting by the barrel's heat), a
// GGX sun with Schlick's visibility, the environment through CS2's own BRDF lookup with multiple
// scattering. The light is the engine's at the view model (its directional part as CS2's sun,
// its ambient as the irradiance) and a CS2 environment cubemap scaled by it. Stickers follow
// csgo_weapon's F_STICKERS pass (`apply_sticker`).
struct Material {
    // g_vMetalnessRemapRange (x, y), g_flMetalnessTransitionBias, g_flAlphaTestReference.
    metal: vec4<f32>,
    tint: vec4<f32>,
    // g_flPearlescentScale, bIridescence, g_flIridescentScale, g_flIridescentStrength.
    pearl: vec4<f32>,
    // g_flIridescentHueShift.
    iridescence: vec4<f32>,
    // g_vSelfIllumTintScaled, g_flSelfIllumAlbedoFactor (0 without S_SELF_ILLUM).
    glow: vec4<f32>,
    // g_fDetailBlendFactor (0 without a detail texture), g_bMaskDetailTextureByTintMask,
    // g_nDetailBlendMode (1: in the colour's place, else darkening it).
    detail: vec4<f32>,
    // g_vDetailTexCoordXform, g_vDetailTexCoordOffset.
    detail_xform: vec4<f32>,
    detail_offset: vec4<f32>,
    // 1 in x: the glow is as bright as the frame has the bomb's light.
    shown: vec4<f32>,
};

@group(1) @binding(5) var<uniform> material: Material;
// g_tSelfIllumMask (sRGB).
@group(1) @binding(6) var self_illum_tex: texture_2d<f32>;
// g_tDetail (sRGB) and g_tTintMask, for a material with a detail texture.
@group(1) @binding(7) var detail_tex: texture_2d<f32>;
@group(1) @binding(8) var tint_mask_tex: texture_2d<f32>;

// S_ALPHA_TEST, in a program of its own.
override alpha_test: bool = false;
// A sticker slot (csgo_weapon's `…Sticker<N>` parameters, the sticker material's `…Sticker0`).
struct StickerSlot {
    // g_vSticker<N>Offset (x, y), g_vSticker<N>Scale.x, g_flSticker<N>Rotation (turns).
    place: vec4<f32>,
    // g_flSticker<N>Wear, g_fWearScratchesSticker0, g_vWearBiasSticker0 (x, y).
    wear: vec4<f32>,
    // g_vColorTintSticker0, g_flTintSaturateSticker0.
    tint: vec4<f32>,
    // g_flColorBoostSticker0, g_flSfxColorBoostSticker0, g_flGlitterScaleSticker0, 1 when the
    // slot holds a sticker.
    boost: vec4<f32>,
    // STICKER_* in x.
    flags: vec4<u32>,
};

struct Stickers {
    slots: array<StickerSlot, 5>,
};

const STICKER_HOLOGRAPHIC: u32 = 1u;
const STICKER_GLITTER: u32 = 2u;
const STICKER_PAPER_BACKING: u32 = 4u;
const STICKER_METALLIC: u32 = 8u;
const STICKER_PBR_FITTING: u32 = 16u;
const STICKER_LEGACY_TINT: u32 = 32u;
const STICKER_CLAMP_SPECTRUM_V: u32 = 64u;
const STICKER_SELF_ILLUM: u32 = 128u;
const STICKER_PRESERVE_ROUGHNESS: u32 = 256u;

// csgo_weapon's colour-fitting ranges (dark floor, curve, bright ceiling).
const ALBEDO_LEVELS: vec3<f32> = vec3<f32>(0.045, 0.7369681, 0.85);
const METALLIC_ALBEDO_LEVELS: vec3<f32> = vec3<f32>(0.45, 0.7369681, 0.92);
const DARK_METALLIC_ALBEDO_LEVELS: vec3<f32> = vec3<f32>(0.1, 0.7369681, 0.92);
const HOLO_ALBEDO_LEVELS: vec3<f32> = vec3<f32>(0.05, 0.62149054, 0.85);
const COLOR_BOOST_FACTOR: f32 = 63.0;

@group(3) @binding(0) var<uniform> stickers: Stickers;
@group(3) @binding(1) var point_sampler: sampler;
@group(3) @binding(2) var clamp_v_sampler: sampler;
// g_tStickerWepInputs: where stickers may go (R) and the wear's variation (G).
@group(3) @binding(3) var sticker_wep_inputs: texture_2d<f32>;
@group(3) @binding(4) var sticker_scratches: texture_2d<f32>;
// Per slot: colour (sRGB), normal and roughness, effect mask, holographic spectrum (sRGB),
// glitter normals.
@group(3) @binding(5) var sticker0_color: texture_2d<f32>;
@group(3) @binding(6) var sticker0_normal: texture_2d<f32>;
@group(3) @binding(7) var sticker0_sfx: texture_2d<f32>;
@group(3) @binding(8) var sticker0_holo: texture_2d<f32>;
@group(3) @binding(9) var sticker0_glitter: texture_2d<f32>;
@group(3) @binding(10) var sticker1_color: texture_2d<f32>;
@group(3) @binding(11) var sticker1_normal: texture_2d<f32>;
@group(3) @binding(12) var sticker1_sfx: texture_2d<f32>;
@group(3) @binding(13) var sticker1_holo: texture_2d<f32>;
@group(3) @binding(14) var sticker1_glitter: texture_2d<f32>;
@group(3) @binding(15) var sticker2_color: texture_2d<f32>;
@group(3) @binding(16) var sticker2_normal: texture_2d<f32>;
@group(3) @binding(17) var sticker2_sfx: texture_2d<f32>;
@group(3) @binding(18) var sticker2_holo: texture_2d<f32>;
@group(3) @binding(19) var sticker2_glitter: texture_2d<f32>;
@group(3) @binding(20) var sticker3_color: texture_2d<f32>;
@group(3) @binding(21) var sticker3_normal: texture_2d<f32>;
@group(3) @binding(22) var sticker3_sfx: texture_2d<f32>;
@group(3) @binding(23) var sticker3_holo: texture_2d<f32>;
@group(3) @binding(24) var sticker3_glitter: texture_2d<f32>;
@group(3) @binding(25) var sticker4_color: texture_2d<f32>;
@group(3) @binding(26) var sticker4_normal: texture_2d<f32>;
@group(3) @binding(27) var sticker4_sfx: texture_2d<f32>;
@group(3) @binding(28) var sticker4_holo: texture_2d<f32>;
@group(3) @binding(29) var sticker4_glitter: texture_2d<f32>;

// What the lighting takes, as the stickers change it.
struct Surface {
    albedo: vec3<f32>,
    roughness: f32,
    metalness: f32,
    // Tangent space.
    normal: vec3<f32>,
    ao: f32,
    emissive: vec3<f32>,
};

// The pixel's frame: UV sets, world tangent frame, directions to the eye and the light, and the
// gun's sticker inputs there.
struct Pixel {
    uv: vec2<f32>,
    uv2: vec2<f32>,
    t: vec3<f32>,
    b: vec3<f32>,
    n: vec3<f32>,
    view: vec3<f32>,
    light: vec3<f32>,
    wep: vec4<f32>,
};

// csgo_weapon's automatic PBR colour fitting: `n` (the colour's normalised direction · 1.06)
// scaled into `levels` above the floor `lo`; `lum` and `peak` are the colour's boosted luminance
// and brightest channel, `add` what a boost above 1 adds.
fn fit_levels(n: vec3<f32>, lo: f32, levels: vec3<f32>, lum: f32, add: f32, peak: f32, boost: f32) -> vec3<f32> {
    let fitted = max(n * lo * 1.732 / length(n) / dot(n, LUMA), n * mix(levels.x, levels.z, clamp(pow(peak, levels.y), 0.0, 1.0)));
    let boosted = mix(fitted, min(vec3<f32>(levels.z), fitted + vec3<f32>(add)), vec3<f32>(max(0.0, boost - 1.0) / COLOR_BOOST_FACTOR));
    return mix(vec3<f32>(lo), boosted, vec3<f32>(pow(smoothstep(0.0003, lo, lum), 0.5)));
}

fn fit_direction(c: vec3<f32>) -> vec3<f32> {
    return normalize(max(vec3<f32>(0.0003), c)) * 1.06;
}

// Glitter's sparkle for one reflected direction's sines.
fn sparkle(r: vec3<f32>) -> vec3<f32> {
    let s = max(vec3<f32>(0.0), r - vec3<f32>(0.99)) * 100.0001;
    return vec3<f32>(pow(dot(clamp(-r, vec3<f32>(0.0), vec3<f32>(1.0)), LUMA), 4.0)) + vec3<f32>(dot(clamp(vec3<f32>(0.15) - r, vec3<f32>(0.0), vec3<f32>(1.0)), LUMA) * 0.25)
        + (s + pow(s.yzx, vec3<f32>(4.0))) * 3.0;
}

// One slot of csgo_weapon's F_STICKERS pass over the surface: the sticker in the slot's place on
// the second UV set, masked by the gun's sticker mask, its colour fitted, glitter and holographic
// effects, scraped by its wear, blended over the gun by its alpha.
fn apply_sticker(s: ptr<function, Surface>, p: Pixel, slot: StickerSlot, color_t: texture_2d<f32>, normal_t: texture_2d<f32>, sfx_t: texture_2d<f32>, holo_t: texture_2d<f32>, glitter_t: texture_2d<f32>) {
    let flags = slot.flags.x;
    let metallic = (flags & STICKER_METALLIC) != 0u;
    let mask = p.wep.x;
    let centred = ((p.uv2 - vec2<f32>(0.5)) - slot.place.xy) * abs(slot.place.z);
    let angle = slot.place.w * 6.28318;
    let co = cos(angle);
    let si = sin(angle);
    let uv_s = vec2<f32>(centred.x * co - centred.y * si, centred.x * si + centred.y * co) + vec2<f32>(0.5);
    let outside = any(uv_s != clamp(uv_s, vec2<f32>(0.0), vec2<f32>(1.0)));
    let uv = clamp(uv_s, vec2<f32>(0.0), vec2<f32>(1.0));
    let tex = textureSampleBias(color_t, tex_sampler, uv, -1.0);
    let raw_alpha = tex.a;
    let base_alpha = clamp(raw_alpha * 12.75, 0.0, 1.0) * mask;
    // Far off (the sticker's mip past 3) the edge thickening fades and the gun's normal and
    // occlusion under it are read blurred to that mip.
    let size = vec2<f32>(textureDimensions(color_t));
    let lod = max(0.0, log2(max(length(dpdx(uv_s) * size), length(dpdy(uv_s) * size))));
    let fade = 1.0 - clamp(lod - 3.0, 0.0, 1.0);
    let lean = vec2<f32>(dot(p.light, p.t), dot(p.light, p.b));
    let lean_turned = vec2<f32>(lean.x * co - lean.y * si, lean.x * si + lean.y * co) * 0.01;
    let shifted = clamp(textureSampleBias(color_t, tex_sampler, clamp(uv - lean_turned, vec2<f32>(0.0), vec2<f32>(1.0)), -1.0).a * 12.75, 0.0, 1.0) * mask;
    let alpha = select(base_alpha, mix(base_alpha, max(base_alpha, shifted * 0.7), fade), fade > 0.0);
    let edge = select(1.0, base_alpha, fade > 0.0);

    let nr = textureSampleBias(normal_t, tex_sampler, uv, -1.0);
    let blur = max(lod, 3.0);
    let under = decode_normal(textureSampleLevel(normal_tex, tex_sampler, p.uv, blur).rg);
    var n = normalize(under + decode_normal(nr.rg) * alpha * 2.0);
    let ao = min(pow(textureSampleLevel(ao_tex, tex_sampler, p.uv, blur).r, 0.75), edge * 0.5 + 0.5);
    let pbr_fitting = (flags & STICKER_PBR_FITTING) != 0u;
    var metal = select(0.0, 1.0, metallic);
    var glitter = vec3<f32>(0.0);
    if (flags & STICKER_GLITTER) != 0u {
        let g = 1.0 - textureSampleBias(sfx_t, tex_sampler, uv, -1.0).a;
        let scale = slot.boost.z * 1.75;
        let guv = vec4<f32>(uv * scale, (vec2<f32>(0.5) + uv) * scale);
        let d = max(dpdx(guv.xy), dpdy(guv.xy));
        let fine = textureSample(glitter_t, point_sampler, guv.xy);
        let f = decode_hemi(fine.rg);
        let w = f * f.z;
        let sparkle_fine = sparkle(sin(reflect(p.view, normalize(p.t * w.x + p.b * w.y + p.n * w.z)) * 12.0));
        let k = 0.04 * g * clamp(1.0 - min(d.x, d.y) * 40.0, 0.0, 1.0);
        let coarse = textureSampleLevel(glitter_t, tex_sampler, guv.zw, 0.0);
        let c = decode_hemi(coarse.rg);
        let sparkle_coarse = sparkle(sin(reflect(p.view, normalize(p.t * c.x + p.b * c.y + p.n * c.z)) * 12.0));
        var under_glitter = tex.rgb;
        if pbr_fitting {
            let lum = dot(clamp(tex.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), LUMA);
            under_glitter = fit_levels(fit_direction(tex.rgb), ALBEDO_LEVELS.x, ALBEDO_LEVELS, lum, lum, max3(tex.rgb), 1.0);
        }
        n = vec3<f32>(n.xy + w.xy * k + c.xy * k * coarse.a, n.z);
        glitter = max(sparkle_fine * fine.a, sparkle_coarse * coarse.a) * (under_glitter * slot.boost.y) * g;
        metal = max(metal, g * 0.5);
    }

    var color = tex.rgb;
    let boost = slot.boost.x;
    let legacy_tint = (flags & STICKER_LEGACY_TINT) != 0u;
    if pbr_fitting {
        let tint = mix(vec3<f32>(1.0), slot.tint.rgb, vec3<f32>(metal));
        let saturate = mix(0.0, slot.tint.w, metal);
        var dir: vec3<f32>;
        var lum: f32;
        var peak: f32;
        if legacy_tint {
            let c = clamp(mix(color, vec3<f32>(dot(color, LUMA)), vec3<f32>(saturate)) * tint, vec3<f32>(0.0), vec3<f32>(1.0));
            dir = fit_direction(c);
            lum = dot(clamp(c * boost, vec3<f32>(0.0), vec3<f32>(1.0)), LUMA);
            peak = max3(c) * boost;
        } else {
            dir = fit_direction(mix(tint * color, tint, vec3<f32>(saturate)));
            lum = dot(clamp(color * boost, vec3<f32>(0.0), vec3<f32>(1.0)), LUMA);
            peak = max3(color) * boost;
        }
        let levels = mix(ALBEDO_LEVELS, mix(METALLIC_ALBEDO_LEVELS, DARK_METALLIC_ALBEDO_LEVELS, vec3<f32>(smoothstep(0.55, 0.0156, lum))), vec3<f32>(metal));
        let lo = mix(ALBEDO_LEVELS.x, DARK_METALLIC_ALBEDO_LEVELS.x, metal);
        color = fit_levels(dir, lo, levels, lum, lum, peak, boost);
    } else if metallic {
        color = mix(color, vec3<f32>(dot(color, LUMA)), vec3<f32>(slot.tint.w)) * slot.tint.rgb * select(1.0, boost, legacy_tint);
    }
    var emissive = glitter;
    if (flags & STICKER_SELF_ILLUM) != 0u {
        emissive += color * nr.a * 2.0;
    }
    if (flags & STICKER_HOLOGRAPHIC) != 0u {
        let point = textureSampleBias(sfx_t, point_sampler, uv, -1.0);
        let smooth_mask = textureSampleBias(sfx_t, tex_sampler, uv, -1.0);
        let m = mix(point.rgb, smooth_mask.rgb, vec3<f32>(point.a));
        let huv = vec2<f32>(m.y + dot(p.view, p.n) + dot(p.view, p.light), m.z);
        let wrapped = textureSampleBias(holo_t, tex_sampler, huv, -1.0).rgb;
        let clamped = textureSampleBias(holo_t, clamp_v_sampler, huv, -1.0).rgb;
        let spectrum = mix(textureSampleLevel(holo_t, point_sampler, huv, 0.0).rgb, select(wrapped, clamped, (flags & STICKER_CLAMP_SPECTRUM_V) != 0u), vec3<f32>(point.a));
        let sfx_boost = slot.boost.y;
        let lum = dot(clamp(spectrum * sfx_boost, vec3<f32>(0.0), vec3<f32>(1.0)), LUMA);
        let holo = fit_levels(fit_direction(spectrum), HOLO_ALBEDO_LEVELS.x, HOLO_ALBEDO_LEVELS, lum, lum * sfx_boost, max3(spectrum) * sfx_boost, sfx_boost);
        let amount = max(m.x, 0.0);
        color = mix(color, holo, vec3<f32>(amount));
        metal *= 1.0 - amount;
    }

    var final_alpha = alpha;
    var roughness = nr.b;
    let wear = slot.wear.x;
    if wear > 0.0 {
        let scratch = 1.0 - min(slot.wear.y, textureSampleBias(sticker_scratches, tex_sampler, uv, -1.0).r);
        let scraped = mix(scratch, scratch * 0.5, wear);
        let worn = clamp(mix(wear, wear + 2.0 * (p.wep.y - 0.5) * smoothstep(1.0, 0.85, wear), wear), 0.0, 1.0);
        let paper = (flags & STICKER_PAPER_BACKING) != 0u;
        let bias = slot.wear.zw;
        let threshold = select(((bias.y * select(0.25, 0.5, bias.y > 0.0)) + 0.5) * 0.5, 0.5, paper);
        let eaten = clamp(worn - pow(clamp((raw_alpha - 0.078431375) * 1.0851064, 0.0, 1.0), bias.x * bias.x), 0.0, 1.0);
        if paper {
            let backing = clamp(eaten * 2.0, 0.0, 1.0) + bias.y * worn;
            color = mix(vec3<f32>(mix(0.7, 0.2 + 0.4 * scraped, worn)), color, vec3<f32>(smoothstep(backing, backing + 0.1, scraped)));
        }
        let cut = clamp(eaten * (1.0 + threshold) - threshold, 0.0, 1.0);
        if !(metallic || (flags & STICKER_PRESERVE_ROUGHNESS) != 0u) {
            roughness = mix(roughness, 0.8, step(scraped, smoothstep(0.0, 0.35, worn)));
        }
        color = mix(color, color * scraped, vec3<f32>(worn * 0.3));
        final_alpha *= smoothstep(cut, cut + 0.1, scraped);
    }
    let normal = vec3<f32>(mix(uv - vec2<f32>(0.5), n.xy, vec2<f32>(final_alpha)), n.z);
    let drawn = !(final_alpha <= 0.0 || outside);
    let weight = select(0.0, edge * final_alpha, drawn);
    (*s).albedo = mix((*s).albedo, clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(weight));
    (*s).roughness = mix((*s).roughness, roughness, weight);
    (*s).metalness = mix((*s).metalness, metal, weight);
    (*s).normal = normalize(mix((*s).normal, normal, vec3<f32>(weight)));
    (*s).ao = mix((*s).ao, ao, select(0.0, final_alpha, drawn));
    (*s).emissive = mix((*s).emissive, emissive, vec3<f32>(weight));
}

// A hue around the colour wheel, `h6` in sixths (iridescence's).
fn hue(h6: f32) -> vec3<f32> {
    let k = floor(h6);
    let f = h6 - k;
    if k == 0.0 {
        return vec3<f32>(1.0, f, 0.0);
    } else if k == 1.0 {
        return vec3<f32>(1.0 - f, 1.0, 0.0);
    } else if k == 2.0 {
        return vec3<f32>(0.0, 1.0, f);
    } else if k == 3.0 {
        return vec3<f32>(0.0, 1.0 - f, 1.0);
    } else if k == 4.0 {
        return vec3<f32>(f, 0.0, 1.0);
    }
    return vec3<f32>(1.0, 0.0, 1.0 - f);
}

@fragment
fn fs_main(v: VertexOut) -> @location(0) vec4<f32> {
    let n_in = v.normal;
    let ng = normalize(n_in);
    let tangent = v.tangent.xyz;
    let b = cross(n_in, tangent) * select(-1.0, 1.0, v.tangent.w > 0.0);
    let to_eye = normalize(frame.eye.xyz - v.world);
    let sun = -frame.light_dir.xyz;

    // The rain on it: drops from CS2's rain ripples texture running down its upward faces,
    // bending the texture lookups, by its exposure and the rain's strength.
    let wet = frame.rain.x * frame.rain.z;
    var uv = v.uv;
    var drop = 0.0;
    var drop_mask = 0.0;
    var phase = 0.0;
    var drop_n = vec2<f32>(0.0);
    if wet > 0.0 {
        let density = length(cross(vec3<f32>(dpdx(v.uv), 0.0), vec3<f32>(dpdy(v.uv), 0.0))) / max(1e-4, length(cross(dpdx(v.world), dpdy(v.world))));
        let ripples = textureSample(rain_tex, tex_sampler, v.uv * 2.5 * select(1.0, 3.0, density < 0.002) + v.world.xy * 1e-4);
        drop_n = vec2<f32>(ripples.x * 2.0 - 1.0, 1.0 - ripples.y * 2.0);
        drop_mask = ripples.w;
        phase = ripples.z + v.object.x * 0.01;
        drop = clamp((wet * 0.25 - fract(phase + frame.rain.y * 0.1)) * 5.0 / (frame.rain.z + 0.001), 0.0, 1.0) * clamp((n_in.z + 0.75) * 4.0, 0.0, 1.0);
        uv = v.uv + drop_n * -0.02 * drop * drop_mask;
    }

    let packed = textureSample(metal_tex, tex_sampler, uv);
    let normal_sample = textureSample(normal_tex, tex_sampler, uv);
    var s: Surface;
    let texel = textureSample(color_tex, tex_sampler, uv);
    if alpha_test && texel.a - material.metal.w - 0.001 < 0.0 {
        discard;
    }
    s.albedo = texel.rgb * material.tint.rgb;
    var glow = vec3<f32>(0.0);
    if any(material.glow.rgb > vec3<f32>(0.0)) {
        glow = textureSample(self_illum_tex, tex_sampler, uv).rgb * material.glow.rgb * select(1.0, frame.around[2].w, material.shown.x > 0.0);
        glow = mix(glow, glow * s.albedo, vec3<f32>(material.glow.w));
    }
    if material.detail.x > 0.0 {
        let at = vec2<f32>(dot(uv, material.detail_xform.xy), dot(uv, material.detail_xform.zw)) + material.detail_offset.xy + vec2<f32>(0.0, frame.around[1].w);
        let detail = textureSample(detail_tex, tex_sampler, at).rgb;
        let shows = material.detail.x * select(1.0, textureSample(tint_mask_tex, tex_sampler, uv).r, material.detail.y > 0.0);
        s.albedo = mix(s.albedo, select(s.albedo * detail, detail, material.detail.z > 0.5), vec3<f32>(shows));
    }
    s.roughness = packed.r;
    s.metalness = mix(material.metal.x, material.metal.y, packed.g);
    s.normal = decode_normal(normal_sample.rg);
    s.ao = textureSample(ao_tex, tex_sampler, uv).r;
    s.emissive = vec3<f32>(0.0);
    let pearl_mask = packed.b;
    let t = normalize(tangent - ng * dot(ng, tangent));
    let p = Pixel(uv, v.uv2, t, cross(ng, t) * v.tangent.w, ng, to_eye, sun, textureSample(sticker_wep_inputs, tex_sampler, uv));
    if stickers.slots[0].boost.w > 0.5 {
        apply_sticker(&s, p, stickers.slots[0], sticker0_color, sticker0_normal, sticker0_sfx, sticker0_holo, sticker0_glitter);
    }
    if stickers.slots[1].boost.w > 0.5 {
        apply_sticker(&s, p, stickers.slots[1], sticker1_color, sticker1_normal, sticker1_sfx, sticker1_holo, sticker1_glitter);
    }
    if stickers.slots[2].boost.w > 0.5 {
        apply_sticker(&s, p, stickers.slots[2], sticker2_color, sticker2_normal, sticker2_sfx, sticker2_holo, sticker2_glitter);
    }
    if stickers.slots[3].boost.w > 0.5 {
        apply_sticker(&s, p, stickers.slots[3], sticker3_color, sticker3_normal, sticker3_sfx, sticker3_holo, sticker3_glitter);
    }
    if stickers.slots[4].boost.w > 0.5 {
        apply_sticker(&s, p, stickers.slots[4], sticker4_color, sticker4_normal, sticker4_sfx, sticker4_holo, sticker4_glitter);
    }
    let metal = s.metalness;
    let ao = s.ao;
    var rough = s.roughness;
    var color = s.albedo;
    // The normal for the highlights where the rain or the frost bends it (none: (1, 1, 1)).
    var spec_n = vec3<f32>(1.0);
    var drop_light = 0.0;
    var nt = s.normal;
    let n_map = normalize(tangent * nt.x + b * nt.y + n_in * nt.z);
    if wet > 0.0 {
        let rough_wet = clamp((rough - 0.75) * 4.0, 0.0, 1.0);
        let rz = sqrt(1.0 - clamp(dot(drop_n, drop_n), 0.0, 1.0));
        let w1 = clamp(wet, 0.0, 1.0);
        let darken = clamp(drop * drop_mask + w1 * 0.5, 0.0, 1.0) * (rough_wet * 0.75 + 0.25) * w1;
        let dropw = drop * clamp(1.0 - rough_wet, 0.0, 1.0);
        let dm = dropw * drop_mask;
        color = mix(color, pow(color, vec3<f32>(1.6)) * 0.6, vec3<f32>(darken));
        rough = mix(rough, 0.1, ao * clamp(dm * 4.0 + (cos((phase + frame.rain.y * 0.2) * 6.283185) * 0.5 + 0.5) * w1 * 0.2 + wet * 0.4, 0.0, 1.0));
        spec_n = mix(normalize(mix(ng, n_map, vec3<f32>(1.0 + darken * 1.5))), normalize(tangent * drop_n.x + b * drop_n.y + ng * rz), vec3<f32>(dropw));
        drop_light = clamp(dm * 2.0, 0.0, 1.0);
        nt = mix(nt, vec3<f32>(-drop_n.x, -drop_n.y, rz), vec3<f32>(dropw * 0.25));
    }
    // Pearlescence: the hue turned about grey by the view's angle, where the mask says.
    if material.pearl.x != 0.0 {
        let angle = material.pearl.x * (1.0 - dot(to_eye, n_map)) * pearl_mask;
        let hi = max3(color);
        let sat = select((hi - min3(color)) / hi, 0.0, hi == 0.0);
        let k = vec3<f32>(0.57735);
        let turned = color * cos(angle) + cross(k, color) * sin(angle) + k * dot(k, color) * (1.0 - cos(angle));
        color = mix(vec3<f32>(dot(color, LUMA)), turned, vec3<f32>(pow(sat, 0.125)));
    }
    let n_final = normalize(tangent * nt.x + b * nt.y + n_in * nt.z);
    var diffuse = color * pow(1.0 - metal, material.metal.z);
    var f0 = mix(vec3<f32>(0.02), color, metal);
    // Iridescence: the reflectance's hue by the view's angle to the surface and the sun.
    if material.pearl.y != 0.0 {
        let shade = hue(fract((dot(to_eye, ng) + dot(to_eye, sun)) * material.pearl.z + material.iridescence.x) * 6.0);
        let lum = dot(f0, LUMA);
        let dir = normalize(max(shade, vec3<f32>(0.001)));
        f0 = clamp(mix(f0, dir * min(lum / dot(dir, LUMA), 3.0 * lum * max3(shade)), vec3<f32>(material.pearl.w * pearl_mask)), vec3<f32>(0.0), vec3<f32>(1.0));
    }

    // The frost: ice from CS2's frost texture growing over it, melting (from where the barrel is
    // hot first) into water that dries.
    var n = n_final;
    var scatter = 0.0;
    let fx = frame.frost.x;
    let fy = frame.frost.y;
    let fz = frame.frost.z;
    if fx > 0.0 || fz > 0.0 {
        let dpx = dpdx(v.world);
        let dpy = dpdy(v.world);
        let dux = dpdx(uv);
        let duy = dpdy(uv);
        let rough_hi = clamp(max((rough - 0.75) * 4.0, 0.0), 0.0, 1.0);
        let texels = sqrt(abs(dux.x * duy.y - dux.y * duy.x) / max(length(cross(dpx, dpy)), 1e-8));
        let tscale = exp2(round(log2(0.25 / max(texels, 1e-6))));
        let s8 = tscale * 0.125;
        let noise = textureSampleGrad(frost_tex, tex_sampler, uv * s8 + vec2<f32>(0.37), dux * s8, duy * s8).z;
        var water = fz;
        var wetlook = frame.frost.w;
        var frost_now = fx;
        if fx < fy {
            let a = clamp(noise * 0.7 + (1.0 - metal) * 0.3, 0.0, 1.0);
            let melt = clamp((clamp(1.0 - fx / max(fy, 1e-4), 0.0, 1.0) - a * 0.6) * 2.5, 0.0, 1.0);
            frost_now = fy * (1.0 - melt);
            water = (1.0 - clamp(((1.0 - clamp(fz / max(fy - fx, 0.001), 0.0, 1.0)) - clamp(a + rough_hi * 0.4, 0.0, 1.0) * 0.6) * 2.5, 0.0, 1.0)) * (fy - frost_now);
            wetlook = clamp(melt * 3.0, 0.0, 1.0);
        }
        let heat = select(0.0, frame.heat.w * (1.0 - smoothstep(0.0, 20.0 * mix(0.25, 1.0, frame.heat.w), distance(v.object, frame.heat.xyz))) * mix(0.5, 1.0, metal), frame.heat.w > 0.0);
        if heat > 0.0 && fy > 0.0 {
            let hot = clamp(heat * 20.0, 0.0, 1.0);
            let left = min(frost_now, fy * (1.0 - hot));
            wetlook = max(wetlook, clamp(hot * 3.0, 0.0, 1.0));
            water = max(water, fy - left) * (1.0 - smoothstep(0.2, 0.4, heat));
            frost_now = left;
        }
        let lack = clamp(1.0 - frost_now / max(fy, 1e-4), 0.0, 1.0);
        let water_frac = clamp(water / max(fy - frost_now, 0.001), 0.0, 1.0);
        let gscale = tscale * exp2(-0.25 + lack * mix(0.6, 1.0, 1.0 - water_frac) * 3.0);
        let rot = mat2x2<f32>(vec2<f32>(0.79863554, -0.60181499), vec2<f32>(0.60181499, 0.79863554));
        let par = (uv + vec2<f32>(dot(to_eye, tangent), dot(to_eye, b)) / max(dot(to_eye, ng), 0.25) * (-0.01 * texels)) * tscale;
        let fr = textureSampleGrad(frost_tex, tex_sampler, par * rot, (dux * gscale) * rot, (duy * gscale) * rot);
        let fn2 = rot * (fr.xy * 2.0 - vec2<f32>(1.0));
        let bend = clamp(length(n_final - ng), 0.0, 1.0);
        let fa = clamp(mix(1.0, bend, 0.4) * pow(ao, 16.0) * mix(1.0, clamp(normalize(v.object_normal).z, 0.0, 1.0), 0.2) + 0.2, 0.0, 1.0);
        let ao2 = ao * ao * (1.0 - bend);
        let base = mix(clamp(mix(fa, fa * fr.z, 0.6) + (noise - 0.5) * 0.3, 0.0, 1.0), clamp(fa * mix(1.0, noise, 0.2) * mix(0.7, 1.0, ao2), 0.0, 1.0), rough_hi) - 1.0;
        let t1 = base + frost_now * 0.46;
        let t2 = base + fy * 0.46;
        let cov = clamp(t1 * mix(8.0, 2.5, rough_hi), 0.0, 1.0);
        let cover = mix(cov, max(cov, clamp(t2 * 2.5, 0.0, 1.0)), rough_hi);
        let cov2 = clamp(t1 * 2.5, 0.0, 1.0);
        let edge = select(0.0, clamp(clamp(t2 * 4.0, 0.0, 1.0) - clamp(t1 * 4.0, 0.0, 1.0), 0.0, 1.0), water > 0.0);
        // Where the colour texture has detail the frost shows more.
        let tsize = vec2<f32>(textureDimensions(color_tex, 0));
        let lod = log2(max(max(length(dux * tsize), length(duy * tsize)), 1e-6));
        let blurred = dot(textureSampleLevel(color_tex, tex_sampler, uv, max(log2(max(tsize.x, tsize.y) * 0.015625), lod + 2.0)).rgb, LUMA);
        let detail = mix(0.8, 1.0, metal) * 0.5 + 1.8 * clamp(abs(blurred - dot(textureSampleLevel(color_tex, tex_sampler, uv, lod).rgb, LUMA)) / max(blurred, 0.001) * 2.0, 0.0, 1.0);
        let inv_rh = 1.0 - rough_hi;
        let fc = cover * detail;
        let present = smoothstep(0.0, 0.1, lack);
        let wetness = max(edge, fc * wetlook) * water_frac * detail * present;
        var rough3 = mix(rough, 0.08, wetness * (1.0 - rough_hi * 0.6));
        var spec3 = spec_n;
        if wetness > 0.0 {
            let nb = select(spec_n, n_final, all(spec_n == vec3<f32>(1.0)));
            let wn = clamp((fr.z - 1.0 + water_frac) * 6.0, 0.0, 1.0) * wetness * inv_rh * present;
            let n15 = normalize(vec3<f32>(fn2 * 2.5, 1.0));
            spec3 = normalize(mix(normalize(mix(nb, ng, vec3<f32>(wetness * 0.5 * inv_rh))), normalize(tangent * n15.x + b * n15.y + ng * n15.z), vec3<f32>(wn)));
            rough3 = mix(rough3, 0.05, wn);
        }
        let ice = clamp(cover * mix(mix(0.02, 0.0, rough_hi), 1.0, max(cov2 * cov2, mix(clamp(length(fn2) * 3.0, 0.0, 1.0), fr.w, rough_hi))) * mix(0.3, 2.7 * mix(0.5, 1.0, ao2), rough_hi) * (0.75 + pow(1.0 - clamp(dot(n_final, to_eye), 0.0, 1.0), 3.0)) * mix(1.0, clamp(fr.w * 0.5 + 0.5 - lack, 0.0, 1.0), rough_hi) * detail * mix(1.0, 0.35, wetlook * inv_rh), 0.0, 1.0);
        // The ice's own relief: a bump by its thickness across the screen.
        let bump = ice * mix(0.01, 0.05, rough_hi);
        let dbx = dpdx(bump);
        let dby = dpdy(bump);
        let r1 = cross(dpy, n_final);
        let det = dot(dpx, r1);
        let nbump = normalize(n_final * abs(det) - (r1 * dbx + cross(n_final, dpx) * dby) * sign(det));
        let n10 = normalize(vec3<f32>(fn2, 1.0));
        scatter = max(0.0, ice * cov2 * 0.5);
        glow *= 1.0 - ice;
        diffuse = mix(diffuse * mix(1.0, mix(0.8, 0.55, rough_hi), wetness), vec3<f32>(0.8, 0.86, 0.92), vec3<f32>(ice));
        f0 = mix(f0, vec3<f32>(0.02), vec3<f32>(ice * 0.6));
        n = normalize(mix(nbump, normalize(tangent * n10.x + b * n10.y + nbump * n10.z), vec3<f32>(fc * (1.0 - rough_hi * 0.9))));
        rough = mix(rough3, mix(0.4, 0.12, wetlook), fc * mix(0.5, 1.0, cov2));
        spec_n = spec3;
    }

    // The light: the engine's directional light as CS2's sun, its ambient as the irradiance.
    let spec_normal = select(spec_n, n, all(spec_n == vec3<f32>(1.0)));
    // Rougher where the normal turns fast across the screen (its highlights would alias).
    let turn = max(dot(dpdx(ng), dpdx(ng)), dot(dpdy(ng), dpdy(ng)));
    let r = max(rough, pow(clamp(turn, 0.0, 1.0), 0.333));
    let shadowed = select(sun_shadow(v.world, normalize(v.normal)), sun_shadow_view_model(v.world, normalize(v.normal)), frame.params.x > 0.5);
    let sun_color = frame.light_color.rgb * shadowed;
    // CS2's ambient cube: each axis's side the normal faces, by the square of its component.
    let n2 = n * n;
    let irradiance = select(frame.around[0], frame.around[1], n.x < 0.0).rgb * n2.x
        + select(frame.around[2], frame.around[3], n.y < 0.0).rgb * n2.y
        + select(frame.around[4], frame.around[5], n.z < 0.0).rgb * n2.z;
    let nl_raw = dot(sun, n);
    var diffuse_light = vec3<f32>(0.0);
    var direct_spec = vec3<f32>(0.0);
    if nl_raw > 0.0 {
        let nl = max(0.0, dot(n, sun));
        var lit = vec3<f32>(nl);
        if drop_light > 0.0 {
            let d = dot(spec_normal, sun);
            let k = clamp(drop_light, 0.0, 1.0);
            lit = mix(lit, vec3<f32>((0.5 + nl * 0.5 + pow(1.0 - clamp(d, 0.0, 1.0), 4.0)) * clamp((d + 0.2) * 4.0, 0.0, 1.0) * clamp(mix(dot(mix(n, spec_normal, vec3<f32>(10.0)), sun), 1.0, k), 0.0, 1.0)), vec3<f32>(k));
        }
        let h = normalize(sun + to_eye);
        let nh = dot(h, spec_normal);
        let a = r * r;
        let dd = a / (nh * nh * (a * a - 1.0) + 1.0);
        let k = (r + 1.0) * (r + 1.0) * 0.125;
        let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(max(1e-6, 1.0 - max(0.0, dot(sun, h))), 5.0);
        direct_spec = fresnel * (dd * dd / (4.0 * (nl * (1.0 - k) + k) * (max(0.0, dot(spec_normal, to_eye)) * (1.0 - k) + k))) * nl * sun_color;
        diffuse_light = lit * sun_color;
    }
    // The per-pixel lights (csgo_weapon's loop): each's reach (`light_reach`); shaded as the
    // sun, its roughness at least the light's.
    for (var i = 0u; i < u32(light_params.x); i = i + 1u) {
        let l = lights[i];
        let reach = light_reach(l, v.world);
        let ll = reach.towards;
        let lamp = reach.lamp;
        if all(lamp == vec3<f32>(0.0)) {
            continue;
        }
        let nl = max(0.0, dot(n, ll));
        var lit = vec3<f32>(nl);
        if drop_light > 0.0 {
            let d = dot(spec_normal, ll);
            let k = clamp(drop_light, 0.0, 1.0);
            lit = mix(lit, vec3<f32>((0.5 + nl * 0.5 + pow(1.0 - clamp(d, 0.0, 1.0), 4.0)) * clamp((d + 0.2) * 4.0, 0.0, 1.0) * clamp(mix(dot(mix(n, spec_normal, vec3<f32>(10.0)), ll), 1.0, k), 0.0, 1.0)), vec3<f32>(k));
        }
        let rl = max(r, l.window.w);
        let h = normalize(ll + to_eye);
        let nh = dot(h, spec_normal);
        let a = rl * rl;
        let dd = a / (nh * nh * (a * a - 1.0) + 1.0);
        let k = (rl + 1.0) * (rl + 1.0) * 0.125;
        let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(max(1e-6, 1.0 - max(0.0, dot(ll, h))), 5.0);
        direct_spec += fresnel * (dd * dd / (4.0 * (nl * (1.0 - k) + k) * (max(0.0, dot(spec_normal, to_eye)) * (1.0 - k) + k))) * nl * lamp;
        diffuse_light += lit * lamp;
    }
    // The environment: along the reflection bent toward the normal as it roughens, its blur by
    // the roughness's root [INFERENCE: over the cubemap's mips], through CS2's BRDF lookup with
    // the multiple scattering's energy.
    let g = r * r;
    let f = clamp(1.0 - g, 0.0, 1.0);
    let refl = normalize(mix(spec_normal, reflect(-to_eye, spec_normal), vec3<f32>(f * (sqrt(f) + g))));
    let env = textureSampleLevel(env_tex, env_sampler, refl, sqrt(r) * f32(textureNumLevels(env_tex) - 1u)).rgb * frame.params.z;
    let lut = textureSampleLevel(brdf_lut, clamp_sampler, vec2<f32>(r, sqrt(1.0 - max(0.0, dot(to_eye, spec_normal)))) * 0.984375 + 0.0078125, 0.0);
    let ess = mix(vec3<f32>(lut.x), vec3<f32>(lut.y), f0);
    let ems = 1.0 - lut.y;
    let favg = f0 + (vec3<f32>(1.0) - f0) * 0.047619;
    let fms = ess * favg / (vec3<f32>(1.0) - favg * ems) * ems;
    // csgo_weapon's occlusion: the material's times the SSAO's; the indirect diffuse besides
    // under the AO proxies, by the vertex normal (csgo_weapon carries
    // csgo_lightmappedgeneric's reading of them, its four `normalize(vec3(dir.xy, 0.25))`
    // weights; the term it scales [INFERENCE: the indirect diffuse, as in csgo_lightmappedgeneric]).
    let occlusion = ao * screen_occlusion(v.clip.xy);
    let vertex_normal = normalize(v.normal);
    var indirect = irradiance * (vec3<f32>(1.0) - (ess + fms)) * occlusion * ao_proxy(-vertex_normal, vertex_normal, v.clip);
    // Light through the ice: tinted, wrapped round past the terminator.
    if scatter > 0.0 {
        let nl = clamp(nl_raw, 0.0, 1.0);
        let wrap = clamp((nl_raw + 0.2) * 0.833333, 0.0, 1.0) * 0.833333;
        indirect = mix(indirect, mix(pow(indirect, vec3<f32>(1.4, 0.6, 0.45)), indirect, vec3<f32>(clamp(ao * 0.75, 0.0, 1.0))), vec3<f32>(scatter));
        let forward = mix(1.0, 0.64 * pow(1.36 + 1.2 * dot(to_eye, sun), -1.5) * (1.3268 + nl * (2.138 + nl * (1.6777 + nl * -0.3617))), 0.3);
        diffuse_light += sun_color * scatter * ((vec3<f32>(min(wrap, nl)) + vec3<f32>(0.5, 0.75, 1.0) * max(wrap - nl, 0.0)) * forward - vec3<f32>(nl));
    }
    let r2 = r + r;
    var out = (diffuse_light + indirect) * diffuse;
    out += direct_spec * (vec3<f32>(1.0) + f0 * (0.125 * r2 * r2 * r2 * r2 * clamp(dot(spec_normal, to_eye), 0.0, 1.0))) * occlusion;
    out += env * (ess + fms) * occlusion;
    // Glitter and self-illuminated stickers, lit by the view model's light.
    out += s.emissive * (irradiance + sun_color);
    // What lights itself (S_SELF_ILLUM), whatever light it stands in.
    out += glow;
    return vec4<f32>(out, frame.light_color.a);
}
