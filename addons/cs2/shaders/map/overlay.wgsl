// csgo_static_overlay as CS2 draws it at the highest preset's shader quality (its compiled
// programs: S_BLEND_MODE's translucent, alpha-tested, mod2x and mod-then-add, S_LIT and
// S_TINT_MASK in one module; the vertex program's S_TEXTURE_ANIMATION and S_PAINT_VERTEX_COLORS):
// a decal over the surface behind it, drawn nearer by its lift, lit as csgo_lightmappedgeneric
// lights (its occlusion its texture's alone) or unlit, its colour adjusted (and fitted to the
// PBR albedo levels), blended by its mode.

struct Material {
    // g_vColorTint (rgb), g_flModelTintAmount
    color_tint: vec4<f32>,
    // g_vTexCoordXform0, g_vTexCoordXform1: rows (xy, offset in w)
    xform0: vec4<f32>,
    xform1: vec4<f32>,
    // g_vTexCoordScrollSpeed (xy), g_vAnimationInvGrid (zw)
    scroll: vec4<f32>,
    // g_vAnimationGrid's x, g_nNumAnimationCells, g_flAnimationFrame, g_nTextureAnimationMode
    animation: vec4<f32>,
    // g_flAnimationTimePerFrame, g_flAnimationTimeOffset, g_flOverlayLift, 0
    timing: vec4<f32>,
    // g_mTextureColorAdjust: colour → colour (w 1)
    color_adjust: mat4x4<f32>,
    // g_vSelfIllumTintScaled (rgb), g_flSelfIllumAlbedoFactor
    self_illum: vec4<f32>,
    // g_vSelfIllumScrollSpeed (xy), 0, 0
    self_illum_scroll: vec4<f32>,
    // g_vAlbedoLevels (xyz), g_flReflectance
    albedo_levels: vec4<f32>,
    // g_vMetallicAlbedoLevels (xyz), g_flOpacityScale
    metallic_levels: vec4<f32>,
    // g_vDarkMetallicAlbedoLevels (xyz), g_flAlphaTestReference
    dark_metallic_levels: vec4<f32>,
    // g_fTextureRoughnessContrast, g_fTextureRoughnessBrightness, g_fTextureNormalContrast, 0
    surface: vec4<f32>,
    // S_BLEND_MODE (1 translucent, 2 alpha test, 3 mod2x, 6 mod then add), flags, 1 lightmapped
    // (else probe-lit), 0. Flags: 1 lit, 2 tint mask, 4 the roughness adjustments by the tint
    // mask, 8 automatic PBR colour fitting, 16 snow, 32 fog, 64 the vertex colour painted, 128
    // texture animation
    modes: vec4<i32>,
}

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var color: texture_2d<f32>;
@group(1) @binding(2) var normal_map: texture_2d<f32>;
@group(1) @binding(3) var occlusion: texture_2d<f32>;
@group(1) @binding(4) var metalness: texture_2d<f32>;
@group(1) @binding(5) var self_illum_mask: texture_2d<f32>;
@group(1) @binding(6) var tint_mask: texture_2d<f32>;
@group(1) @binding(7) var wrap: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    // The object's colour (linear, the material's tint applied, painted by the vertex colour)
    // and opacity.
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
}

const LIT: i32 = 1;
const TINT_MASK: i32 = 2;
const MASK_ROUGHNESS: i32 = 4;
const PBR_FITTING: i32 = 8;
const SNOW: i32 = 16;
const FOG: i32 = 32;
const PAINT_VERTEX_COLORS: i32 = 64;
const TEXTURE_ANIMATION: i32 = 128;

fn has(flag: i32) -> bool {
    return (material.modes.y & flag) != 0;
}

// The vertex program: the UV through the texture transform onto its animation frame's cell,
// scrolled; the model's tint by its amount times the colour tint, painted by the vertex colour
// where any is; its depth that of the point moved toward the eye by the lift (more at grazing
// angles).
fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    let world = (m * vec4(v.position, 1.0)).xyz;
    var out = placed(v, m, world);
    let lift = material.timing.z;
    if lift > 0.0 {
        let toward = normalize(frame.eye.xyz - world);
        let n = normalize((m * vec4(v.normal, 0.0)).xyz);
        let lifted = frame.view_proj * vec4(world + toward * (lift * 1.5 / max(dot(n, toward), 0.3)), 1.0);
        out.clip.z = lifted.z / lifted.w * out.clip.w;
    }
    let t = frame.eye.w;
    var uv = vec2(dot(v.uv, material.xform0.xy) + material.xform0.w, dot(v.uv, material.xform1.xy) + material.xform1.w);
    if has(TEXTURE_ANIMATION) {
        let a = material.animation;
        let inv = material.scroll.zw;
        let cells = u32(a.y);
        let mode = u32(a.w);
        var cell: u32;
        if mode == 0u {
            cell = u32((t + material.timing.y) / material.timing.x) % cells;
        } else if mode == 1u {
            cell = u32(fract(sin(dot(vec2(f32(u32(a.z))), vec2(12.9898, 78.233))) * 43758.547) * f32(cells));
        } else {
            cell = u32(a.z);
        }
        uv = uv * inv + vec2<f32>(vec2(cell % u32(a.x), u32(f32(cell) * inv.x))) * inv;
    }
    out.uv = uv + material.scroll.xy * t;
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

// Overlays are blended: none of them is in the depth prepass.
@fragment
fn fs_depth(in: VertexOut) {
}

// `bAutomaticPBRColorFitting`: the colour's hue scaled to its brightness between the albedo
// levels (the metallic ones by the metalness, the dark metallic ones below a brightness of 0.55).
fn pbr_fitted(x: vec3<f32>, metal: f32) -> vec3<f32> {
    let n = normalize(max(vec3(0.0003), x)) * 1.06;
    let lum = dot(clamp(x, vec3(0.0), vec3(1.0)), LUMA);
    let levels = mix(material.albedo_levels.xyz, mix(material.metallic_levels.xyz, material.dark_metallic_levels.xyz, vec3(smoothstep(0.55, 0.0156, lum))), vec3(metal));
    let lo = mix(material.albedo_levels.x, material.dark_metallic_levels.x, metal);
    let fitted = max(n * lo * 1.732 / length(n) / dot(n, LUMA), n * mix(levels.x, levels.z, clamp(pow(max(x.r, max(x.g, x.b)), levels.y), 0.0, 1.0)));
    return mix(vec3(lo), fitted, vec3(pow(smoothstep(0.0003, lo, lum), 0.5)));
}

const LUMA: vec3<f32> = vec3(0.2125, 0.7154, 0.0721);

// A mod2x overlay's fogs (unlit): each fog's colour lightening it only as much as it is
// saturated (the colour ×2 then halved again, mod2x's grey neutral), its opacity faded by the
// fog's amount (to a power of up to 2 for dark fog colours).
fn mod2x_fogged(c: vec4<f32>, world: vec3<f32>) -> vec4<f32> {
    var out = c;
    let d = world - frame.eye.xyz;
    let g = frame.gradient_fog;
    if g[2].w > 0.0 {
        let t = clamp(g[0].xy + g[0].zw * vec2(length(d), world.z), vec2(0.0), vec2(1.0));
        out = mod2x_fog(out, g[2].rgb, pow(t.x, g[1].x) * pow(t.y, g[1].y) * g[2].w);
    }
    let f = frame.fog;
    if f[3].y != 0.0 {
        let amount = clamp(pow(max(0.0, length(d) * f[0].y + f[0].x), f[0].w), 0.0, 1.0) * clamp(pow(max(0.0, world.z * f[1].y + f[1].x), f[1].z), 0.0, 1.0);
        let sky = textureSampleLevel(fog_sky, clamp_linear, normalize(d), f[1].w * clamp(1.0 - amount * f[0].z, 0.0, 1.0)).rgb * f[3].x;
        out = mod2x_fog(out, sky, clamp(amount, 0.0, 1.0) * f[2].w);
    }
    return out;
}

fn mod2x_fog(c: vec4<f32>, fog: vec3<f32>, amount: f32) -> vec4<f32> {
    let lo = min(fog.r, min(fog.g, fog.b));
    let hi = max(fog.r, max(fog.g, fog.b));
    let saturation = select((hi - lo) / hi, 0.0, hi == 0.0);
    let alpha = c.a * (1.0 - pow(amount, mix(1.0, 2.0, pow(1.0 - clamp((lo + hi) * 0.5, 0.0, 1.0), 8.0))));
    let rgb = mix(c.rgb * 2.0, max(c.rgb, fog * normalize(max(vec3(0.0003), fog)) * 1.06), vec3(saturation * amount)) * 0.5;
    return vec4(rgb, alpha);
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if frame.mirror.y > 0.5 && in.world.z < frame.mirror.x - 1.0 {
        discard;
    }
    let tex = textureSample(color, wrap, in.uv);
    let mode = material.modes.x;
    let alpha = in.color.a * tex.w * material.metallic_levels.w;
    if mode == 2 && in.color.a * tex.w - material.dark_metallic_levels.w - 0.001 < 0.0 {
        discard;
    }
    if !has(LIT) {
        let c = vec4((material.color_adjust * vec4(tex.rgb, 1.0)).xyz * in.color.rgb, alpha);
        if mode == 3 {
            var m = c;
            if has(FOG) {
                m = mod2x_fogged(c, in.world);
            }
            return vec4(mix(vec3(0.5), m.rgb, vec3(m.a)), m.a);
        }
        if has(FOG) {
            return vec4(c.rgb, c.a * fog_left(in.world));
        }
        return c;
    }
    let mask = select(1.0, textureSample(tint_mask, wrap, in.uv).x, has(TINT_MASK));
    let metal = textureSample(metalness, wrap, in.uv).y;
    let nm = textureSample(normal_map, wrap, in.uv);
    let t = decode_normal(nm.xy);
    let tn = tangent_normal(t, false, true);
    let n = to_world_normal(vec3(tn.xy * material.surface.z, tn.z), in, false, true);
    let tinted = mix(tex.rgb, tex.rgb * in.color.rgb, vec3(mask));
    var albedo = mix(tinted, (material.color_adjust * vec4(tinted, 1.0)).xyz, vec3(mask));
    if has(PBR_FITTING) {
        albedo = pbr_fitted(albedo, metal);
    }
    var contrast = material.surface.x;
    var brightness = material.surface.y;
    if has(MASK_ROUGHNESS) {
        contrast = mix(1.0, contrast, mask);
        brightness = mix(1.0, brightness, mask);
    }
    let rough = clamp(((nm.z - 0.5) * contrast + 0.5) * brightness, 0.0, 1.0);
    let f0 = mix(vec3(material.albedo_levels.w), albedo, vec3(metal));
    let ao = textureSample(occlusion, wrap, in.uv).x;
    let lightmapped = material.modes.z == 1;
    var l = shade(in, front, Shaded(f0, n, n, tn, vec2(rough), ao, 0.0, 0.0, lightmapped, false, false, true, true, false, false, false, false, false));
    if has(SNOW) {
        l.baked = mix(pow(l.baked, vec3(1.4, 0.6, 0.45)), l.baked, vec3(clamp(ao * 0.75, 0.0, 1.0)));
    }
    var light = composed(l, albedo, metal);
    let si = textureSample(self_illum_mask, wrap, in.uv + fract(material.self_illum_scroll.xy * frame.eye.w)).rgb * material.self_illum.rgb;
    light += mix(si, si * tinted, vec3(material.self_illum.w));
    if has(FOG) {
        light = fogged(light, in.world);
    }
    return vec4(light, alpha);
}
