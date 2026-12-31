// csgo_projected_decals (its compiled programs at the highest preset, `D_MSAA_DEPTH_BUFFER`):
// a decal's box drawn over the frame, each sample of the scene's depth inside it taking the
// decal (the samples it covers its output's mask). The surface's normal from the depth around
// the pixel, the decal's texture coordinates from the box (shrunk toward its centre near the
// eye by `g_flDecalBoxGrowth`), cut off where the surface turns from the box's facing
// (`S_CUTOFF_ANGLE`), raised by its height map (`S_PARALLAX`), its normal map in a frame of the
// surface's normal and the box's axes (`S_NORMAL_MAP`); lit as the surface under it by the
// lightmap texel at the decal (`F_SAMPLE_LIGHTMAP`: an instance's UV) or the probes, the sun and
// the per-pixel lights; with `S_SPECULAR_DIRECT` the highlights, with `S_SPECULAR_INDIRECT`
// the environment; fogged a unit out along its normal.

struct DecalMaterial {
    // xy: g_vCutoffBiasScale; z: g_flDecalBoxGrowth; w: g_flHeightMapScale.
    surface: vec4<f32>,
    // x: g_nMinSamples, y: g_nMaxSamples, z: g_nLODThreshold, w: the flags below.
    modes: vec4<i32>,
    // g_vAlbedoLevels, g_vDarkMetallicAlbedoLevels, g_vMetallicAlbedoLevels.
    levels: array<vec4<f32>, 3>,
    // xy: g_vAlphaCutoffScaleAndBias (S_ALPHA_MODE 1); z: g_flDecalAgeTimer (S_BLOOD_AGING: the
    // age when over 0, else the decal's own).
    alpha: vec4<f32>,
}

const CUTOFF_ANGLE: i32 = 1;
const NORMAL_MAP: i32 = 2;
const PARALLAX: i32 = 4;
const ALPHA_CUTOFF: i32 = 8;
const FOG: i32 = 16;
const PBR_COLOR_FITTING: i32 = 32;
const SPECULAR_DIRECT: i32 = 64;
const SPECULAR_INDIRECT: i32 = 128;
const BLOOD_AGING: i32 = 256;

// The instance's flags: its texture mirrored across; lit by the lightmap's texel at it (its
// material `F_SAMPLE_LIGHTMAP`, the surface lightmapped), else by the probes.
const MIRRORED: u32 = 1u;
const LIGHTMAPPED: u32 = 2u;

@group(1) @binding(0) var<uniform> decal: DecalMaterial;
@group(1) @binding(1) var color_tex: texture_2d<f32>;
@group(1) @binding(2) var normal_tex: texture_2d<f32>;
@group(1) @binding(3) var ao_tex: texture_2d<f32>;
@group(1) @binding(4) var height_tex: texture_2d<f32>;
@group(1) @binding(5) var decal_sampler: sampler;

// [the view's field of view over its default (client.dll's csgo per-view constants +584), the
// frame's samples, 0, 0]
struct DecalView {
    params: vec4<f32>,
}

@group(3) @binding(0) var scene_depth: DEPTH_TYPE;
@group(3) @binding(1) var<uniform> decal_view: DecalView;

fn has(flag: i32) -> bool {
    return (decal.modes.w & flag) != 0;
}

// What `shading.wgsl` reads of a vertex (the decal's own varyings are `DecalOut`'s).
struct VertexOut {
    clip: vec4<f32>,
    world: vec3<f32>,
    normal: vec3<f32>,
    normal_c: vec3<f32>,
    tangent: vec4<f32>,
    lightmap: vec2<f32>,
    lightmap_hash: vec2<f32>,
    env: u32,
    paint: vec4<f32>,
}

struct DecalIn {
    @location(0) position: vec3<f32>,
    @location(1) row0: vec4<f32>,
    @location(2) row1: vec4<f32>,
    @location(3) row2: vec4<f32>,
    @location(4) tint: vec4<f32>,
    @location(5) lightmap: vec2<f32>,
    @location(6) flags: u32,
    @location(7) age: f32,
}

struct DecalOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) tint: vec4<f32>,
    @location(1) @interpolate(flat) row0: vec4<f32>,
    @location(2) @interpolate(flat) row1: vec4<f32>,
    @location(3) @interpolate(flat) row2: vec4<f32>,
    @location(4) @interpolate(flat) lightmap: vec2<f32>,
    @location(5) @interpolate(flat) flags: u32,
    @location(6) @interpolate(flat) age: f32,
}

// The box's corner (±0.5) placed by the instance's rows (its axes the decal's extents).
@vertex
fn vs_decal(v: DecalIn) -> DecalOut {
    var out: DecalOut;
    let p = vec4(v.position, 1.0);
    let world = vec3(dot(v.row0, p), dot(v.row1, p), dot(v.row2, p));
    out.clip = frame.view_proj * vec4(world, 1.0);
    out.tint = v.tint;
    out.row0 = v.row0;
    out.row1 = v.row1;
    out.row2 = v.row2;
    out.lightmap = v.lightmap * frame.counts.xy;
    out.flags = v.flags;
    out.age = v.age;
    return out;
}

struct DecalFrag {
    @location(0) color: vec4<f32>,
    @builtin(sample_mask) mask: u32,
}

// The scene's point under `pixel` at sample `s` of the frame's depth.
fn scene_point(pixel: vec2<f32>, s: i32) -> vec3<f32> {
    let ndc = pixel * frame.screen.xy * 2.0 - 1.0;
    let h = frame.to_world * vec4(ndc.x, -ndc.y, textureLoad(scene_depth, vec2<i32>(pixel), s), 1.0);
    return h.xyz / h.w;
}

@fragment
fn fs_decal(in: DecalOut) -> DecalFrag {
    let a0 = vec3(in.row0.x, in.row1.x, in.row2.x);
    let a1 = vec3(in.row0.y, in.row1.y, in.row2.y);
    let a2 = vec3(in.row0.z, in.row1.z, in.row2.z);
    let origin = vec3(in.row0.w, in.row1.w, in.row2.w);
    let i0 = a0 / dot(a0, a0);
    let i1 = a1 / dot(a1, a1);
    let i2 = a2 / dot(a2, a2);
    let growth = decal.surface.z;
    // Each sample of the depth in the box; the first's point, box coordinates, shrink and
    // distance taken on.
    var mask = 0u;
    var box = vec3(0.0);
    var world = vec3(0.0);
    var first = 0;
    var shrink = 1.0;
    var far = 0.0;
    for (var s = 0; s < i32(decal_view.params.y); s++) {
        let p = scene_point(in.clip.xy, s);
        let d = p - origin;
        var b = vec3(dot(d, i0), dot(d, i1), dot(d, i2)) + 0.5;
        b.y = 1.0 - b.y;
        var t = 0.0;
        var k = 1.0;
        if growth > 1.0 {
            t = clamp((length(frame.eye.xyz - p) / decal_view.params.x - 256.0) * 0.00078125, 0.0, 1.0);
            k = growth / mix(1.0, growth, t);
            b = vec3((b.xy - 0.5) * k + 0.5, b.z);
        }
        if mask == 0u {
            far = t;
            shrink = k;
            box = b;
            first = s;
            world = p;
        }
        if all(b >= vec3(0.0)) && all(b <= vec3(1.0)) {
            mask |= 1u << u32(s);
        }
    }
    // The surface's normal from the depth beside the pixel: across and down, each the nearer of
    // the two sides in height.
    let left = world - scene_point(in.clip.xy + vec2(-1.0, 0.0), first);
    let right = scene_point(in.clip.xy + vec2(1.0, 0.0), first) - world;
    let up = world - scene_point(in.clip.xy + vec2(0.0, -1.0), first);
    let down = scene_point(in.clip.xy + vec2(0.0, 1.0), first) - world;
    let across = select(right, left, abs(left.z) < abs(right.z));
    let downward = select(down, up, abs(up.z) < abs(down.z));
    let n = normalize(cross(downward, across));
    let size = vec2<f32>(textureDimensions(color_tex));
    let texels_x = dpdx(box.xy * size);
    let texels_y = dpdy(box.xy * size);
    let box_dx = dpdx(box.xy);
    let box_dy = dpdy(box.xy);
    let curving = pow(clamp(max(dot(dpdx(n), dpdx(n)), dot(dpdy(n), dpdy(n))), 0.0, 1.0), 0.333);
    if mask == 0u {
        discard;
    }
    var cutoff = 1.0;
    if has(CUTOFF_ANGLE) {
        cutoff = (dot(n, normalize(i2)) - decal.surface.x) * decal.surface.y;
        if cutoff < 0.0 {
            discard;
        }
    }
    // The height map's relief along the view (its colour texture's mip under the LOD threshold,
    // faded out over the last level before it).
    let to_point = world - frame.eye.xyz;
    let m = texels_x * texels_x + texels_y * texels_y;
    let lod = max(0.5 * log2(max(m.x, m.y)), 0.0);
    var uv = box.xy;
    if has(PARALLAX) && lod <= f32(decal.modes.z) {
        // The steps by the view's direction (`g_vCameraDirWs`) on the surface's normal as the
        // program takes them: the most where the surface faces the eye.
        let steps = i32(mix(f32(decal.modes.y), f32(decal.modes.x), clamp(dot(frame.forward.xyz, n), 0.0, 1.0)));
        let layer_step = 1.0 / f32(steps);
        let depth_along = dot(to_point, -i2);
        let offset = (vec3(dot(to_point, -i0), dot(to_point, i1), depth_along) / depth_along).xy * decal.surface.w;
        let uv_step = offset * layer_step;
        var at = box.xy;
        var before = 1.0;
        var layer = 1.0;
        var last = 0.0;
        var i = 0;
        loop {
            if i >= steps {
                break;
            }
            let h = textureSampleGrad(height_tex, decal_sampler, at, box_dx, box_dy).x;
            let hit = h > layer;
            if hit {
                i = steps + 1;
            } else {
                at -= uv_step;
                layer -= layer_step;
                i += 1;
                before = h;
            }
            last = h;
        }
        let below = layer - last;
        let above = layer + layer_step;
        let rise = above - before;
        let span = rise - below;
        var w = 0.0;
        if span != 0.0 {
            w = (layer * rise - above * below) / span;
        }
        let raised = box.xy - offset * (1.0 - w);
        if lod > f32(decal.modes.z - 1) {
            uv = mix(raised, box.xy, vec2(fract(lod)));
        } else {
            uv = raised;
        }
    }
    // The textures' gradients from the depth's steps across the pixel along the box's axes.
    let grad_x = vec2(dot(across, i0), dot(across, -i1)) * 0.5 * shrink;
    let grad_y = vec2(dot(downward, i0), dot(downward, -i1)) * 0.5 * shrink;
    var at = uv;
    if (in.flags & MIRRORED) != 0u {
        at.x = 1.0 - uv.x;
    }
    var color = textureSampleGrad(color_tex, decal_sampler, at, grad_x, grad_y);
    // Far off, the grown decal's middle darkened.
    if growth > 1.0 {
        let fw = fwidth(uv);
        let r = max(0.15, max(fw.x, fw.y));
        let c = uv - 0.5;
        color = vec4(color.rgb * (1.0 - 0.6 * far * (1.0 - smoothstep(r * r * 0.25, r * r, dot(c, c)))), color.a);
    }
    // S_ALPHA_MODE 1: the decal's alpha added to the texture's (scaled, biased) in place of
    // multiplying it.
    let shown = color.a * min(cutoff, 1.0);
    var alpha = select(in.tint.a * shown, min(decal.alpha.x * (shown + in.tint.a + decal.alpha.y), 1.0), has(ALPHA_CUTOFF));
    if alpha < 1.0 / 255.0 {
        discard;
    }
    // S_BLOOD_AGING: blood runs down where it is thick, sharply as it lands and less as it
    // settles (its normal and masks read where it ran to); spreads out over the first eighth of a
    // second and dries over ten (rougher, thinner, flatter).
    let blood = has(BLOOD_AGING);
    var age = in.age;
    if decal.alpha.z > 0.0 {
        age = decal.alpha.z;
    }
    let aged = age - 2.0;
    let fresh = aged < 8.0 || in.tint.a < 0.98;
    var surface_at = at;
    var ran = box.xy;
    if blood {
        let thick = clamp(color.r * shown, 0.0, 1.0) * (1.0 - length(box - 0.5));
        var run = thick * -60.0;
        if fresh {
            run = thick * ((clamp(sqrt(age * 0.1), 0.0, 1.0) - 0.5) * -60.0);
        }
        ran = ((box.xy + vec2(-i0.z, i1.z) * run) - 0.5) * (1.0 + run * 0.02) + 0.5;
        surface_at = ran;
        if (in.flags & MIRRORED) != 0u {
            surface_at.x = 1.0 - ran.x;
        }
    }
    // The normal map (its B the roughness).
    let t = textureSampleGrad(normal_tex, decal_sampler, surface_at, grad_x, grad_y);
    var normal = n;
    if has(NORMAL_MAP) {
        let x = t.x + t.y - 1.0039216;
        let y = t.x - t.y;
        let tn = normalize(vec3(x, y, 1.0 - abs(x) - abs(y)));
        let tangent = cross(n, -i1);
        normal = normalize(tangent) * tn.x + normalize(cross(tangent, n)) * -tn.y + n * tn.z;
    }
    var rough = max(vec2(t.z), vec2(curving));
    if blood {
        if fresh {
            let spread = clamp(age * 8.333334 + (pow(shown, 0.2) - 1.0) * 24.0 - length(vec2(0.5) - ran) * 2.0, 0.0, 1.0);
            let dry = smoothstep(0.0, 1.0, clamp(aged * 0.125 - shown + 1.0, 0.0, 1.0)) * (1.0 + (1.0 - in.tint.a) * 0.2);
            let thin = clamp(dry * 0.86, 0.0, 1.0);
            alpha = pow(clamp((mix(clamp((shown - 1.0 + spread) / (spread + 0.01), 0.0, 1.0), shown, spread) - thin) / (1.01 - clamp(dry * 0.85, 0.0, 1.0)), 0.0, 1.0), 2.0);
            rough = mix(vec2(t.z), vec2(0.6), vec2(dry));
        } else {
            alpha = pow(clamp((shown - 0.86) * 6.25, 0.0, 1.0), 2.0);
            rough = vec2(0.6);
        }
        normal = normalize(mix(n, normal, vec3(clamp((alpha - 0.75) * 4.0, 0.0, 1.0))));
    }
    let masks = textureSampleGrad(ao_tex, decal_sampler, surface_at, grad_x, grad_y);
    let ao = masks.x;
    let metal = masks.y;
    var albedo = in.tint.rgb * color.rgb;
    if has(PBR_COLOR_FITTING) {
        albedo = pbr_fitted(albedo, metal);
    }
    // The point the decal is shaded at: a unit out along its normal (the probes, the
    // environment, the eye's direction, the sun's distance fade, the fogs); the cascades and the
    // per-pixel lights at the surface.
    let shaded = world + normal;
    var light = decal_light(in, world, shaded, n, normal, albedo, metal, ao, rough);
    if has(FOG) {
        light = fogged(light, shaded);
    }
    var out: DecalFrag;
    out.color = vec4(light, alpha);
    out.mask = mask;
    return out;
}

// `bAutomaticPBRColorFitting`: the colour brought within the albedo levels (the metallic ones by
// the metalness, the dark ones for dark metal).
fn pbr_fitted(c: vec3<f32>, metal: f32) -> vec3<f32> {
    let lum_weights = vec3(0.2125, 0.7154, 0.0721);
    let dir = normalize(max(vec3(0.0003), c)) * 1.06;
    let lum = dot(clamp(c, vec3(0.0), vec3(1.0)), lum_weights);
    let levels = mix(decal.levels[0].xyz, mix(decal.levels[2].xyz, decal.levels[1].xyz, vec3(smoothstep(0.55, 0.0156, lum))), vec3(metal));
    let low = mix(decal.levels[0].x, decal.levels[1].x, metal);
    let brightest = max(c.x, max(c.y, c.z));
    let fitted = max(dir * low * 1.732 / length(dir) / dot(dir, lum_weights), dir * mix(levels.x, levels.z, clamp(pow(brightest, levels.y), 0.0, 1.0)));
    return mix(vec3(low), fitted, vec3(pow(smoothstep(0.0003, low, lum), 0.5)));
}

// The decal's light at `world`, on a surface facing `vn` (shaded at `shaded`, a unit out along
// its own `normal`): the baked light (the lightmap's texel at the decal, else the probes'), the
// sun where it faces and is not baked
// out under its cascades, the per-pixel lights, each diffuse; with the direct specular their
// highlights, with the indirect the environment through the BRDF lookup normalized to the baked
// light (the diffuse left the rest); the occlusion the decal's. Without either specular the
// colour is taken as it is (the fitted one already darkened by the metalness), with them the
// diffuse colour is the fitted one darkened by it and the reflectance takes it undarkened.
fn decal_light(in: DecalOut, world: vec3<f32>, shaded: vec3<f32>, vn: vec3<f32>, normal: vec3<f32>, albedo: vec3<f32>, metal: f32, ao: f32, rough: vec2<f32>) -> vec3<f32> {
    var baked: vec3<f32>;
    var shadow_texel: vec4<f32>;
    if (in.flags & LIGHTMAPPED) != 0u {
        baked = style_lit(textureSampleLevel(irradiance, clamp_linear, in.lightmap, 0.0).rgb, in.lightmap, vn);
        shadow_texel = textureSampleLevel(baked_shadows, clamp_linear, in.lightmap, 0.0);
    } else {
        let probed = probe_light(shaded, normal);
        baked = probed.light;
        shadow_texel = probed.shadows;
    }
    let v = normalize(frame.eye.xyz - shaded);
    let highlights = has(SPECULAR_DIRECT);
    let indirect = has(SPECULAR_INDIRECT);
    let specular = highlights || indirect;
    let f0 = mix(vec3(0.04), albedo, vec3(metal));
    let b = Brdf(normal, normal, v, f0, rough.x, highlights, 0.0, -1.0, vec3(0.0));
    let towards_sun = frame.sun_dir.xyz;
    let visible = baked_visibility(shadow_texel, frame.sun_dir.w);
    let facing = dot(towards_sun, normal);
    var shadowed = 0.0;
    if facing > 0.0 && visible > 0.0 {
        shadowed = sun_shadow_faded(world, shaded) * visible;
    }
    var diffuse = vec3(0.0);
    var spec = vec3(0.0);
    if facing * shadowed > 0.0 {
        let sun = direct(b, towards_sun, frame.lighting.w);
        diffuse += sun.diffuse * frame.sun_color.rgb * shadowed;
        spec += sun.specular * frame.sun_color.rgb * shadowed;
    }
    let lit = lights_at(world, b, shadow_texel);
    diffuse += lit.diffuse;
    spec += lit.specular;
    diffuse += dynamic_light(world, vn, normal, baked + diffuse);
    if !specular {
        let fitted = select(albedo, albedo * (1.0 - metal), has(PBR_COLOR_FITTING));
        return (diffuse + baked * ao) * fitted;
    }
    let r = (rough.x + rough.y) * 0.5;
    let r2 = (rough.x + rough.y) * (rough.x + rough.y);
    spec *= (vec3(1.0) + f0 * (0.125 * r2 * r2 * clamp(dot(normal, v), 0.0, 1.0))) * ao;
    if !indirect {
        return (diffuse + baked * ao) * albedo * (1.0 - metal) + spec;
    }
    let lut = textureSampleLevel(brdf_lut, clamp_linear, vec2(r, sqrt(1.0 - max(0.0, dot(v, normal)))) * 0.984375 + 0.0078125, 0.0);
    let ess = mix(vec3(lut.x), vec3(lut.y), f0);
    let ems = 1.0 - lut.y;
    let favg = f0 + (vec3(1.0) - f0) * 0.047619;
    let ms = ess * favg / (vec3(1.0) - favg * ems) * ems;
    var reflected = vec3(0.0);
    let env = environment(shaded, normal, v, r, 0xFFFFFFFFu);
    if env.normalization.w > 0.0 {
        let scale = min(dot(baked, vec3(0.2125, 0.7154, 0.0721)) / dot(vec4(normal, 1.0), env.normalization), max(r * frame.env.x + frame.env.y, 1.0));
        reflected = env.light * scale * (ess + ms) * ao;
    }
    return (diffuse + baked * (vec3(1.0) - (ess + ms)) * ao) * albedo * (1.0 - metal) + spec + reflected;
}
