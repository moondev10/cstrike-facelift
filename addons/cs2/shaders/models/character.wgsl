// csgo_character (its pixel shader's static combos, decompiled from its SPIR-V) over the shared
// model core (`model_core.wgsl`): the colour (sRGB) by the material's tint, the hemi-octahedral
// normal map with roughness in its B, ambient occlusion, the metalness texture's G metalness, B
// cloth mask and A rim mask. Cloth (g_bClothShading): a sheen reflectance from the colour and a
// Charlie sheen highlight in place of GGX where the mask says. Skin (S_SUBSURFACE_SCATTERING):
// where its mask says, each colour channel's light and irradiance off a normal softened toward
// the vertex's by its own amount, its diffuse falloff at the curvature its vertices carry. CS2's
// rain and frost on characters, the light's microshadowing (`r_csgo_microshadowing` 1) by the
// occlusion, the light as `weapon.wgsl` takes it (the engine's sun, its ambient cube, the light
// binner's lights, the environment cubemap), off the view model the rim light the ambient cube
// gives the silhouette, the stronger of it and the environment; past 400 units CS2's player
// visibility contrast.

struct Material {
    // g_vColorTint (rgb), 0
    tint: vec4<f32>,
    // g_flReflectance, g_flSheenScale, g_flAmbientOcclusionMasking, g_flAlphaTestReference
    surface: vec4<f32>,
    // g_flSheenTintColor (rgb), 0
    sheen: vec4<f32>,
    // g_vNormalSoftness (rgb), 0
    skin: vec4<f32>,
    // g_vSphericalAnisotropyPole (xyz), g_vSphericalAnisotropyAngle
    aniso: vec4<f32>,
    // g_flHairGlossShift, g_flHairGlossRoughnessScale, g_flHairTransmission, 0
    hair: vec4<f32>,
    // g_flEyeBallRadius1, g_flEyeIrisSize1, g_flEyePupilSize1, g_flEyeHueShift1
    eye: vec4<f32>,
    // g_flEyeSaturation1, 0, 0, 0
    eye_color: vec4<f32>,
    // g_vAvgAlbedo (rgb), g_fDistanceContrastExposure
    contrast: vec4<f32>,
    // Flags: 1 g_bClothShading, 2 g_bRenderBackfaceNormals, 4 g_bDontFlipBackfaceNormals,
    // 8 S_SUBSURFACE_SCATTERING, 16 S_ANISOTROPIC_GLOSS, 32
    // S_SPHERICAL_PROJECTED_ANISOTROPIC_TANGENTS, 64 S_ANISOTROPIC_HAIR, 128 S_RETRO_REFLECTIVE,
    // 256 S_ALPHA_TEST, 512 S_EYEBALLS, 1024 g_bDistanceContrastAdjustment
    modes: vec4<u32>,
};

@group(1) @binding(5) var<uniform> material: Material;
// S_SUBSURFACE_SCATTERING's mask (its G; S_ANISOTROPIC_HAIR's in its R) and diffuse falloff (by
// the light's cosine and the curvature); S_ANISOTROPIC_GLOSS's roughness along and across
// (g_tAnisoGloss).
@group(1) @binding(6) var sss_mask_tex: texture_2d<f32>;
@group(1) @binding(7) var falloff_tex: texture_2d<f32>;
@group(1) @binding(8) var aniso_tex: texture_2d<f32>;
// S_EYEBALLS: the iris (g_tEyeAlbedo1, its alpha where the iris is) and where the material is an
// eyeball (g_tEyeMask1's R).
@group(1) @binding(9) var eye_albedo_tex: texture_2d<f32>;
@group(1) @binding(10) var eye_mask_tex: texture_2d<f32>;

const CLOTH: u32 = 1u;
const BACKFACE_NORMALS: u32 = 2u;
const DONT_FLIP: u32 = 4u;
const SSS: u32 = 8u;
const ANISO: u32 = 16u;
const SPHERICAL: u32 = 32u;
const HAIR: u32 = 64u;
const RETRO: u32 = 128u;
const ALPHA_TEST: u32 = 256u;
const EYEBALLS: u32 = 512u;
const DISTANCE_CONTRAST: u32 = 1024u;
// Not CS2's: cloth that folds into itself (CS2's hostage stood up, closed where it had no cloth).
const FOLDS: u32 = 2048u;

// S_USE_PER_VERTEX_CURVATURE (on with S_SUBSURFACE_SCATTERING): the falloff's curvature
// coordinate, the vertex's flSSSCurvature (TEXCOORD2) by g_flCurvatureScale times 0.39767775,
// less 0.010101009. CS2's agent meshes carry no TEXCOORD2 (their one stream: POSITION,
// TEXCOORD0, NORMAL, BLENDINDICES), so the engine's zero for it (its vertex program tells
// COLOR0's zero for none the same way): the falloff's flattest row.
const CURVE: f32 = -0.010101009;

fn has(flag: u32) -> bool {
    return (material.modes.x & flag) != 0u;
}

// csgo_character's Charlie sheen distribution with its visibility, without the light's cosine:
// `alpha` the roughness squared, `nh` the half vector's cosine, `nl`/`nv` the light's and the
// eye's.
fn charlie(alpha: f32, nh: f32, nl: f32, nv: f32) -> f32 {
    let a = max(alpha, 1e-5);
    let v = clamp(nv + 0.001, 0.0, 1.0);
    return (2.0 + 1.0 / a) * pow(1.0 - nh * nh, 0.5 / a) / (nl + v - nl * v) * 0.12499992;
}

// The pixel as the lights shade it: the normal, the highlights' normal, towards the eye, the
// roughness pair, the reflectance, the cloth mask, the rain drops' light, the occlusion; the
// skin's mask and its normal map's normal as S_SUBSURFACE_SCATTERING reads it (the map's Y as
// stored); the anisotropic gloss's frame (along, across) and the pixel's own roughness pair
// (the lights' least roughness aside); the hair's second highlight's weight and reflectance.
struct Surf {
    n: vec3<f32>,
    spec_n: vec3<f32>,
    to_eye: vec3<f32>,
    rough: vec2<f32>,
    f0: vec3<f32>,
    cloth: f32,
    drop_light: f32,
    ao: f32,
    sss: f32,
    skin_n: vec3<f32>,
    along: vec3<f32>,
    across: vec3<f32>,
    pair: vec2<f32>,
    hair: f32,
    hair_f0: vec3<f32>,
    retro: f32,
};

// What a light does at the pixel: its diffuse (the cosine, the skin's per channel softened with
// its falloff, bent by rain drops) and its highlight (GGX, or where the cloth mask says Charlie's
// sheen), both under the microshadowing.
struct Lit {
    diffuse: vec3<f32>,
    spec: vec3<f32>,
};

fn light_at(towards: vec3<f32>, s: Surf) -> Lit {
    let n = s.n;
    let spec_n = s.spec_n;
    let nl = max(0.0, dot(n, towards));
    var lit = vec3<f32>(nl);
    if has(SSS) {
        let nd = dot(s.skin_n, towards);
        let w = clamp(1.0 - nd, 0.0, 1.0) * clamp(1.0 - nd, 0.0, 1.0);
        let soft = material.skin.rgb;
        let per = vec3<f32>(
            clamp(dot(normalize(mix(n, s.skin_n, vec3<f32>(soft.x + w * (1.0 - soft.x)))), towards), 0.0, 1.0),
            clamp(dot(normalize(mix(n, s.skin_n, vec3<f32>(soft.y + w * (1.0 - soft.y)))), towards), 0.0, 1.0),
            clamp(dot(normalize(mix(n, s.skin_n, vec3<f32>(soft.z + w * (1.0 - soft.z)))), towards), 0.0, 1.0),
        );
        let falloff = textureSampleLevel(falloff_tex, clamp_sampler, vec2<f32>(nd * 0.5 + 0.5, CURVE), 0.0).rgb * 0.5 - vec3<f32>(0.25);
        lit = mix(lit, clamp(per + falloff, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(s.sss));
    }
    if s.drop_light > 0.0 {
        let d = dot(spec_n, towards);
        let k = clamp(s.drop_light, 0.0, 1.0);
        lit = mix(lit, vec3<f32>((0.5 + nl * 0.5 + pow(1.0 - clamp(d, 0.0, 1.0), 4.0)) * clamp((d + 0.2) * 4.0, 0.0, 1.0) * clamp(mix(dot(mix(n, spec_n, vec3<f32>(10.0)), towards), 1.0, k), 0.0, 1.0)), vec3<f32>(k));
    }
    let h = normalize(towards + s.to_eye);
    let nh = dot(h, spec_n);
    let nv = max(0.0, dot(spec_n, s.to_eye));
    var brdf: f32;
    if has(ANISO) {
        // S_ANISOTROPIC_GLOSS: GGX stretched along and across by the roughness pair.
        let a2 = s.rough * s.rough;
        let hv = vec3<f32>(dot(h, s.along), dot(h, s.across), nh) / vec3<f32>(a2, 1.0);
        let d = dot(hv, hv);
        let r = max(s.rough.x, s.rough.y) + 1.0;
        let k = r * (r * 0.125);
        brdf = 1.0 / (d * (d * a2.x * a2.y) * (4.0 * (nl * (1.0 - k) + k) * (nv * (1.0 - k) + k)));
    } else {
        let a = s.rough.x * s.rough.x;
        let dd = a / (nh * nh * (a * a - 1.0) + 1.0);
        let k = (s.rough.x + 1.0) * (s.rough.x + 1.0) * 0.125;
        brdf = dd * dd / (4.0 * (nl * (1.0 - k) + k) * (nv * (1.0 - k) + k));
    }
    if has(CLOTH) {
        let avg = dot(s.rough, vec2<f32>(0.5));
        brdf = mix(brdf, charlie(avg * avg, nh, nl, nv) * nl, s.cloth);
    }
    let fresnel = s.f0 + (vec3<f32>(1.0) - s.f0) * pow(max(1e-6, 1.0 - max(0.0, dot(towards, h))), 5.0);
    var spec = fresnel * brdf;
    if has(RETRO) {
        // S_RETRO_REFLECTIVE: where its mask says, the highlight back toward the light (about the
        // half vector between the light and the eye's mirror image).
        let hr = normalize(towards - reflect(s.to_eye, n));
        let nhr = dot(hr, n);
        let a = s.rough.x * s.rough.x;
        let dr = a / (nhr * nhr * (a * a - 1.0) + 1.0);
        let k = (s.rough.x + 1.0) * (s.rough.x + 1.0) * 0.125;
        let back = (s.f0 + (vec3<f32>(1.0) - s.f0) * pow(max(0.0, dot(towards, hr)), 5.0)) * (dr * dr / (4.0 * (nl * (1.0 - k) + k) * (nv * (1.0 - k) + k)));
        spec = mix(spec, back, vec3<f32>(s.retro));
    }
    if has(HAIR) {
        // S_ANISOTROPIC_HAIR: a second stretched highlight, shifted along the normal by
        // g_flHairGlossShift on the stretch's own axis, rougher by g_flHairGlossRoughnessScale,
        // in the hair's reflectance; weighed in by its transmission.
        let shift = n * material.hair.x + vec3<f32>(1e-5);
        let ratio = s.pair / s.pair.yx;
        var hv = vec2<f32>(dot(h, normalize(s.along + shift)), dot(h, s.across));
        if ratio.x >= ratio.y {
            hv = vec2<f32>(dot(h, s.along), dot(h, normalize(s.across + shift)));
        }
        let r2 = clamp(s.rough * material.hair.y, vec2<f32>(0.0), vec2<f32>(1.0));
        let a2 = r2 * r2;
        let q = vec3<f32>(hv, nh) / vec3<f32>(a2, 1.0);
        let d = dot(q, q);
        let rr = max(r2.x, r2.y) + 1.0;
        let k = rr * (rr * 0.125);
        let second = (s.hair_f0 + (vec3<f32>(1.0) - s.hair_f0) * pow(1.0 - max(0.0, dot(towards, h)), 5.0)) * (1.0 / (d * (d * a2.x * a2.y) * (4.0 * (nl * (1.0 - k) + k) * (nv * (1.0 - k) + k))));
        spec = mix(spec, second, vec3<f32>(s.hair));
    }
    let micro = smoothstep(0.0, 1.0, clamp(dot(n, towards) / sqrt(max(1.0 - s.ao, 1e-5)), 0.0, 1.0));
    var out: Lit;
    out.diffuse = lit * micro;
    out.spec = spec * nl * micro;
    return out;
}

// The ambient cube's light from a direction (+X, −X, +Y, −Y, +Z, −Z).
fn around(k: u32) -> vec3<f32> {
    return frame.around[k].rgb;
}

// The ambient cube's light on a surface facing `n`.
fn irradiance_at(n: vec3<f32>) -> vec3<f32> {
    let n2 = n * n;
    return select(around(0u), around(1u), n.x < 0.0) * n2.x + select(around(2u), around(3u), n.y < 0.0) * n2.y + select(around(4u), around(5u), n.z < 0.0) * n2.z;
}

@fragment
fn fs_main(v: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    // The first-person legs: their layers' own near plane, the far plane they are pushed
    // past, and no back faces but of the materials that draw them (the view is inside the
    // body).
    if frame.params.y > 0.0 && (v.depth < frame.params.y || v.beyond > 0.0 || (!front && !has(BACKFACE_NORMALS))) {
        discard;
    }
    // Back faces turned round where the material draws them (g_bRenderBackfaceNormals) and lets
    // them (not g_bDontFlipBackfaceNormals); the normal map's Y then not.
    let flip = has(BACKFACE_NORMALS) && !has(DONT_FLIP) && !front;
    var n_in = v.normal * select(1.0, -1.0, flip);
    let to_eye = normalize(frame.eye.xyz - v.world);
    if has(FOLDS) {
        // A fold's corners face each other: between them the normal is no way or away from the
        // eye, and the cloth shone pale as if seen edge on. Where it is seen much more edge on
        // than the surface is, the cloth faces as the surface lies.
        let across = cross(dpdx(v.world), dpdy(v.world));
        let lies = across / max(length(across), 1e-12) * select(-1.0, 1.0, dot(across, to_eye) > 0.0);
        let share = dot(n_in, to_eye) / max(dot(lies, to_eye), 1e-3);
        n_in = mix(lies, n_in, smoothstep(0.2, 0.6, share));
    }
    let ng = normalize(n_in);
    let tangent = v.tangent.xyz;
    let b = cross(n_in, tangent) * select(-1.0, 1.0, v.tangent.w > 0.0);
    let sun = -frame.light_dir.xyz;

    // The rain on it: drops from CS2's rain ripples texture running down its upward faces,
    // bending the texture lookups, by its exposure (and the water it stood in, none) and the
    // rain's strength.
    let wet = clamp(frame.rain.x, 0.0, 1.0) * 1.1 * frame.rain.z;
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
        drop = clamp((wet * 0.25 - fract(phase + frame.rain.y * 0.1)) * 5.0 / (frame.rain.z + 0.001), 0.0, 1.0) * clamp((v.normal.z + 0.75) * 4.0, 0.0, 1.0);
        uv = v.uv + drop_n * -0.02 * drop * drop_mask;
    }

    let color_sample = textureSample(color_tex, tex_sampler, uv);
    // S_ALPHA_TEST: the colour's alpha less the reference, under 0.001, left out.
    if has(ALPHA_TEST) && color_sample.a - material.surface.w - 0.001 < 0.0 {
        discard;
    }
    let color = color_sample.rgb * material.tint.rgb;
    let ao = textureSample(ao_tex, tex_sampler, uv).x;
    let packed = textureSample(metal_tex, tex_sampler, uv);
    let metal = packed.y;
    var cloth = select(0.0, packed.z * (1.0 - metal), has(CLOTH));
    var rim_mask = packed.w;
    let normal_sample = textureSample(normal_tex, tex_sampler, uv);
    var tn = decode_hemi(normal_sample.xy);
    if !flip {
        tn.y = -tn.y;
    }
    let n_map = normalize(tangent * tn.x + b * tn.y + n_in * tn.z);
    // S_SUBSURFACE_SCATTERING: its mask, the normal map's normal with its Y as stored on the
    // vertex's own normal.
    let masks = textureSample(sss_mask_tex, tex_sampler, uv);
    let sss = select(0.0, masks.y, has(SSS));
    // S_ANISOTROPIC_HAIR: its second highlight's weight (g_flHairTransmission by the mask's R)
    // and reflectance (the colour's direction at g_flReflectance).
    let hair = select(0.0, material.hair.z * masks.x, has(HAIR));
    let hair_f0 = normalize(color + vec3<f32>(0.001)) * material.surface.x;
    // S_RETRO_REFLECTIVE's mask: the metalness texture's R.
    let retro = select(0.0, packed.x, has(RETRO));
    let stored = decode_hemi(normal_sample.xy);
    let skin_n = normalize(tangent * stored.x + b * stored.y + v.normal * stored.z);
    var diffuse = color * (1.0 - metal);
    var dielectric = vec3<f32>(material.surface.x);
    if has(CLOTH) {
        dielectric = mix(dielectric, clamp(material.sheen.rgb * sqrt(color) * material.surface.y, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(cloth));
    }
    var f0 = mix(dielectric, color, vec3<f32>(metal));
    // The roughness pair: the normal map's B, or S_ANISOTROPIC_GLOSS's along and across.
    let gloss = select(normal_sample.zz, textureSample(aniso_tex, tex_sampler, uv).xy, has(ANISO));
    var rough = gloss;
    // The normal for the highlights where the rain or the frost bends it (none: (1, 1, 1)).
    var spec_n = vec3<f32>(1.0);
    var drop_light = 0.0;
    if wet > 0.0 {
        let rough_wet = mix(clamp((gloss.y - 0.75) * 4.0, 0.0, 1.0), 1.0, cloth);
        let w1 = clamp(wet, 0.0, 1.0);
        let darken = clamp(drop * drop_mask + w1 * 0.5, 0.0, 1.0) * (rough_wet * 0.75 + 0.25) * w1;
        let dropw = drop * clamp(1.0 - rough_wet, 0.0, 1.0);
        let dm = dropw * drop_mask;
        diffuse = mix(diffuse, pow(diffuse, vec3<f32>(1.6)) * 0.6, vec3<f32>(darken));
        f0 *= mix(1.0, 0.15, rough_wet * wet);
        rough = mix(gloss, vec2<f32>(mix(0.1, 0.5, cloth)), vec2<f32>(ao * clamp(dm * 4.0 + (cos((phase + frame.rain.y * 0.2) * 6.283185) * 0.5 + 0.5) * w1 * 0.2 + wet * 0.4, 0.0, 1.0)));
        cloth *= 1.0 - darken;
        rim_mask *= 1.0 - wet * 0.75;
        spec_n = mix(normalize(mix(ng, n_map, vec3<f32>(1.0 + darken * 1.5))), normalize(tangent * drop_n.x + b * drop_n.y + ng * sqrt(1.0 - clamp(dot(drop_n, drop_n), 0.0, 1.0))), vec3<f32>(dropw));
        drop_light = clamp(dm * 2.0, 0.0, 1.0);
    }

    // S_EYEBALLS: where the mask says, the eyeball as a sphere about its bone the view's ray
    // meets, the iris looked up by where on it (off the way the eye looks), darkened to its
    // pupil and toward its rim; its normal the sphere's (the iris's dished in), smooth.
    var n = n_map;
    if has(EYEBALLS) {
        let eye_mask = textureSampleBias(eye_mask_tex, tex_sampler, uv, -0.5).x;
        // The eye the pixel is of: the nearer.
        let k = select(0, 4, distance(v.world, frame.eyes[4].xyz) < distance(v.world, frame.eyes[0].xyz));
        let centre = frame.eyes[k].xyz;
        let looks = normalize(frame.eyes[k + 1].xyz);
        let radius = material.eye.x * frame.eyes[k].w;
        let ray = normalize(v.world - frame.eye.xyz);
        let apart = frame.eye.xyz - centre;
        let along_ray = dot(apart, ray);
        let inside = along_ray * along_ray - (dot(apart, apart) - radius * radius);
        let hit = select(0.0, -along_ray - sqrt(max(inside, 0.0)), inside > 0.0);
        if eye_mask > 0.0 && hit > 0.0 {
            let ball = normalize(frame.eye.xyz + ray * hit - centre);
            let aside = vec2<f32>(dot(ball, normalize(frame.eyes[k + 2].xyz)), dot(ball, normalize(-frame.eyes[k + 3].xyz)));
            let far = length(aside);
            let spot = mix(aside * (2.0 - material.eye.y), aside, vec2<f32>(far));
            // The iris's texture mirrors past its edges (g_sEyeMirrorAniso).
            let iris_uv = vec2<f32>(1.0) - abs(vec2<f32>(1.0) - fract((spot * 0.5 + vec2<f32>(0.5)) * 0.5) * 2.0);
            let iris = textureSampleBias(eye_albedo_tex, tex_sampler, iris_uv, -0.5);
            let axis = vec3<f32>(0.57735002);
            let turn_cos = cos(material.eye.w);
            let hued = mix(iris.rgb, iris.rgb * turn_cos + cross(axis, iris.rgb) * sin(material.eye.w) + axis * dot(axis, iris.rgb) * (1.0 - turn_cos), vec3<f32>(iris.a));
            let facing = clamp(dot(looks, ball), 0.0, 1.0);
            let lum = dot(hued, vec3<f32>(0.2125, 0.7154, 0.0721));
            var shown = mix(hued, mix(vec3<f32>(lum), hued, vec3<f32>(material.eye_color.x)), vec3<f32>(iris.a)) * smoothstep(material.eye.z, material.eye.z + 0.03, far) * facing;
            // Too small to show its highlight: one painted on, past 100 units.
            if abs(dpdx(spot.x)) > 0.15 {
                let glint = smoothstep(0.1, 0.08, length(spot - vec2<f32>(material.eye.z, -material.eye.z)));
                shown = mix(shown, shown * 0.8 + vec3<f32>(glint), vec3<f32>(clamp((distance(frame.eye.xyz, v.world) - 100.0) * 0.005, 0.0, 1.0)));
            }
            let w = eye_mask * smoothstep(0.1, 0.3, facing);
            diffuse = mix(diffuse, shown, vec3<f32>(w));
            n = normalize(mix(n_map, normalize(mix(ball, normalize(ball - looks * 0.5), vec3<f32>(iris.a))), vec3<f32>(pow(w, 0.5))));
            rough = mix(rough, vec2<f32>(0.1), vec2<f32>(w));
        }
    }

    // The frost: ice from CS2's frost texture growing over it (the feet first), melting into
    // water that dries.
    var scatter = 0.0;
    let fx = frame.frost.x;
    let fy = frame.frost.y;
    let fz = frame.frost.z;
    if fx > 0.0 || fz > 0.0 {
        let dpx = dpdx(v.world);
        let dpy = dpdy(v.world);
        let dux = dpdx(uv);
        let duy = dpdy(uv);
        let rough_hi = clamp(max((rough.y - 0.75) * 4.0, cloth), 0.0, 1.0);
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
        let lack = clamp(1.0 - frost_now / max(fy, 1e-4), 0.0, 1.0);
        let water_frac = clamp(water / max(fy - frost_now, 0.001), 0.0, 1.0);
        let gscale = tscale * exp2(-0.25 + lack * mix(0.6, 1.0, 1.0 - water_frac) * 3.0);
        let rot = mat2x2<f32>(vec2<f32>(0.79863554, -0.60181499), vec2<f32>(0.60181499, 0.79863554));
        let par = (uv + vec2<f32>(dot(to_eye, tangent), dot(to_eye, b)) / max(dot(to_eye, ng), 0.25) * (-0.01 * texels)) * tscale;
        let fr = textureSampleGrad(frost_tex, tex_sampler, par * rot, (dux * gscale) * rot, (duy * gscale) * rot);
        let fn2 = rot * (fr.xy * 2.0 - vec2<f32>(1.0));
        let bend = clamp(length(n_map - ng), 0.0, 1.0);
        let fa = mix(clamp(mix(1.0, bend, 0.4) * pow(ao, 16.0) * mix(1.0, clamp(normalize(v.object_normal).z, 0.0, 1.0), 0.2) + 0.2, 0.0, 1.0), 1.0, 1.0 - smoothstep(0.0, 24.0, v.object.z));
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
        let detail = mix(mix(0.8, 1.0, metal), 1.0, cloth) * 0.5 + 1.8 * clamp(abs(blurred - dot(textureSampleLevel(color_tex, tex_sampler, uv, lod).rgb, LUMA)) / max(blurred, 0.001) * 2.0, 0.0, 1.0);
        let inv_rh = 1.0 - rough_hi;
        let fc = cover * detail;
        let present = smoothstep(0.0, 0.1, lack);
        let wetness = max(edge, fc * wetlook) * water_frac * detail * present;
        let dry = mix(1.0, mix(0.8, 0.55, rough_hi), wetness);
        var rough3 = mix(rough, vec2<f32>(0.08), vec2<f32>(wetness * (1.0 - rough_hi * 0.6)));
        var spec3 = spec_n;
        if wetness > 0.0 {
            let nb = select(spec_n, n_map, all(spec_n == vec3<f32>(1.0)));
            let wn = clamp((fr.z - 1.0 + water_frac) * 6.0, 0.0, 1.0) * wetness * inv_rh * present;
            let n15 = normalize(vec3<f32>(fn2 * 2.5, 1.0));
            spec3 = normalize(mix(normalize(mix(nb, ng, vec3<f32>(wetness * 0.5 * inv_rh))), normalize(tangent * n15.x + b * n15.y + ng * n15.z), vec3<f32>(wn)));
            rough3 = mix(rough3, vec2<f32>(0.05), vec2<f32>(wn));
        }
        let ice = clamp(cover * mix(mix(0.02, 0.0, rough_hi), 1.0, max(cov2 * cov2, mix(clamp(length(fn2) * 3.0, 0.0, 1.0), fr.w, rough_hi))) * mix(0.3, 2.7 * mix(0.5, 1.0, ao2), rough_hi) * (0.75 + pow(1.0 - clamp(dot(n_map, to_eye), 0.0, 1.0), 3.0)) * mix(1.0, clamp(fr.w * 0.5 + 0.5 - lack, 0.0, 1.0), rough_hi) * detail * mix(1.0, 0.35, wetlook * inv_rh), 0.0, 1.0);
        let iced_cloth = cloth * (1.0 - ice * 0.5 * inv_rh);
        // The ice's own relief: a bump by its thickness across the screen.
        let bump = ice * mix(0.01, 0.05, rough_hi);
        let dbx = dpdx(bump);
        let dby = dpdy(bump);
        let r1 = cross(dpy, n_map);
        let det = dot(dpx, r1);
        let nbump = normalize(n_map * abs(det) - (r1 * dbx + cross(n_map, dpx) * dby) * sign(det));
        let n10 = normalize(vec3<f32>(fn2, 1.0));
        scatter = max(0.0, ice * cov2 * 0.5);
        let frost_white = vec3<f32>(0.8, 0.86, 0.92);
        diffuse = mix(diffuse * dry, frost_white, vec3<f32>(ice));
        f0 = mix(mix(f0, vec3<f32>(0.02), vec3<f32>(ice * 0.6)), vec3<f32>(0.48, 0.516, 0.552), vec3<f32>(ice * rough_hi * iced_cloth));
        n = normalize(mix(nbump, normalize(tangent * n10.x + b * n10.y + nbump * n10.z), vec3<f32>(fc * (1.0 - rough_hi * 0.9))));
        rough = mix(rough3, vec2<f32>(mix(0.4, 0.12, wetlook)), vec2<f32>(fc * mix(0.5, 1.0, cov2)));
        cloth = iced_cloth;
        spec_n = spec3;
    }

    let spec_normal = select(spec_n, n, all(spec_n == vec3<f32>(1.0)));
    // The anisotropic gloss's frame round the highlights' normal: along the direction about
    // g_vSphericalAnisotropyPole (S_SPHERICAL_PROJECTED_ANISOTROPIC_TANGENTS: round the pole
    // from the vertex's object-space normal, the tangent where the normal is the pole, turned by
    // g_vSphericalAnisotropyAngle), else across the bitangent.
    var along = normalize(cross(b, spec_normal));
    var across = normalize(cross(spec_normal, tangent));
    if has(SPHERICAL) {
        let round = cross(material.aniso.xyz, v.object_normal);
        var d = select((frame.model * vec4<f32>(round, 0.0)).xyz, tangent, length(round) == 0.0);
        let angle = material.aniso.w;
        if angle != 0.0 {
            d = mix(mix(cross(v.normal, d), d, vec3<f32>(max(0.0, angle))), -d, vec3<f32>(max(0.0, -angle)));
        }
        along = normalize(cross(d, spec_normal));
        across = normalize(cross(spec_normal, along));
    }
    // Rougher where the normal turns fast across the screen (its highlights would alias).
    let turn = max(dot(dpdx(ng), dpdx(ng)), dot(dpdy(ng), dpdy(ng)));
    let r = max(rough, vec2<f32>(pow(clamp(turn, 0.0, 1.0), 0.333)));
    let shadowed = select(sun_shadow(v.world, normalize(v.normal)), sun_shadow_view_model(v.world, normalize(v.normal)), frame.params.x > 0.5);
    let sun_color = frame.light_color.rgb * shadowed;
    let nl_raw = dot(sun, n);
    var surf = Surf(n, spec_normal, to_eye, r, f0, cloth, drop_light, ao, sss, skin_n, along, across, r, hair, hair_f0, retro);
    var diffuse_light = vec3<f32>(0.0);
    var direct_spec = vec3<f32>(0.0);
    // (The skin lights past the terminator: its program takes the sun everywhere.)
    if nl_raw > 0.0 || has(SSS) {
        let l = light_at(sun, surf);
        diffuse_light = l.diffuse * sun_color;
        direct_spec = l.spec * sun_color;
    }
    // The per-pixel lights: each's reach (`light_reach`), its roughness at least the light's.
    for (var i = 0u; i < u32(light_params.x); i = i + 1u) {
        let lt = lights[i];
        let reach = light_reach(lt, v.world);
        if all(reach.lamp == vec3<f32>(0.0)) {
            continue;
        }
        surf.rough = max(r, vec2<f32>(lt.window.w));
        let l = light_at(reach.towards, surf);
        diffuse_light += l.diffuse * reach.lamp;
        direct_spec += l.spec * reach.lamp;
    }

    // The environment: along the reflection bent toward the normal as it roughens, its blur by
    // the roughness's root [INFERENCE: over the cubemap's mips], through CS2's BRDF lookup (the
    // cloth's Charlie sheen where the mask says) with the multiple scattering's energy (none on
    // cloth).
    let avg = dot(r, vec2<f32>(0.5));
    let g = avg * avg;
    let f = clamp(1.0 - g, 0.0, 1.0);
    // S_ANISOTROPIC_GLOSS reflects about a normal bent toward the stretch (the cloth's own).
    var env_n = spec_normal;
    if has(ANISO) {
        let ratio = r / r.yx;
        let stretch = select(along, across, ratio.x >= ratio.y);
        env_n = normalize(mix(spec_normal, normalize(cross(cross(to_eye, stretch), stretch)), vec3<f32>((1.0 - min(ratio.x, ratio.y)) * 0.5)));
        if has(CLOTH) {
            env_n = mix(env_n, spec_normal, vec3<f32>(cloth));
        }
    }
    // The retro-reflective reflects back toward the eye, at the cubemap's roughest.
    let refl = normalize(mix(mix(env_n, reflect(-to_eye, env_n), vec3<f32>(f * (sqrt(f) + g))), to_eye, vec3<f32>(retro)));
    var env = textureSampleLevel(env_tex, env_sampler, refl, mix(sqrt(avg), 1.0, retro) * f32(textureNumLevels(env_tex) - 1u)).rgb * frame.params.z;
    if has(HAIR) {
        // The hair's second reflection: about the normal shifted off the stretch's axis, rougher
        // by g_flHairGlossRoughnessScale; weighed in by its transmission.
        let ratio = r / r.yx;
        let axis = select(across, along, ratio.x >= ratio.y);
        let stretch = select(along, across, ratio.x >= ratio.y);
        let shifted = normalize(spec_normal - axis * material.hair.x);
        let hn = normalize(mix(shifted, normalize(cross(cross(to_eye, stretch), stretch)), vec3<f32>((1.0 - min(ratio.x, ratio.y)) * 0.5)));
        let hr = clamp(avg * material.hair.y, 0.0, 1.0);
        let g2 = hr * hr;
        let f2 = clamp(1.0 - g2, 0.0, 1.0);
        let refl2 = normalize(mix(hn, reflect(-to_eye, hn), vec3<f32>(f2 * (sqrt(f2) + g2))));
        let env2 = textureSampleLevel(env_tex, env_sampler, refl2, sqrt(hr) * f32(textureNumLevels(env_tex) - 1u)).rgb * frame.params.z;
        env = mix(env, env2, vec3<f32>(hair));
    }
    let nv = max(0.0, dot(to_eye, spec_normal));
    var lut = textureSampleLevel(brdf_lut, clamp_sampler, vec2<f32>(avg, sqrt(1.0 - nv)) * 0.984375 + 0.0078125, 0.0);
    if has(RETRO) {
        // Its own analytic split-sum terms where the mask says.
        let c = vec4<f32>(-1.0, -0.0275, -0.572, 0.022) * avg + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
        let ab = vec2<f32>(-1.04, 1.04) * (min(c.x * c.x, exp2(-9.28 * (1.0 - nv))) * c.x + c.y) + c.zw;
        lut = vec4<f32>(mix(lut.xy, vec2<f32>(ab.y, ab.x + ab.y), vec2<f32>(retro)), lut.zw);
    }
    var ess = mix(vec3<f32>(lut.x), vec3<f32>(lut.y), f0);
    var scattered = 1.0;
    if has(CLOTH) {
        let nh = dot(normalize(spec_normal + to_eye), spec_normal);
        let v1 = clamp(nv + 0.001, 0.0, 1.0);
        let a = max(g, 1e-5);
        ess = mix(ess, f0 * ((2.0 + 1.0 / a) * pow(1.0 - nh * nh, 0.5 / a) / ((1.0 + v1) - v1) * 0.12499992), vec3<f32>(cloth));
        scattered = 1.0 - cloth;
    }
    let ems = 1.0 - lut.y;
    let favg = f0 + (vec3<f32>(1.0) - f0) * 0.047619;
    let fms = ess * favg / (vec3<f32>(1.0) - favg * ems) * ems;
    var reflected = env * (ess + fms * scattered);

    // csgo_character's occlusion: the AO proxies (by the vertex normal) and the SSAO, times the
    // material's; on the indirect diffuse, the highlights and the reflections alike.
    let occlusion = ao * screen_occlusion(v.clip.xy) * ao_proxy(-ng, ng, v.clip);
    // The skin's irradiance: each channel's off the normal softened toward the vertex's by its
    // own amount where the mask says.
    var irradiance = irradiance_at(n);
    if has(SSS) {
        let soft = material.skin.rgb * sss;
        irradiance = vec3<f32>(irradiance_at(normalize(mix(n, ng, vec3<f32>(soft.x)))).x, irradiance_at(normalize(mix(n, ng, vec3<f32>(soft.y)))).y, irradiance_at(normalize(mix(n, ng, vec3<f32>(soft.z)))).z);
    }
    var indirect = irradiance * mix(vec3<f32>(1.0), vec3<f32>(1.0) - (ess + fms), vec3<f32>(scattered)) * occlusion;

    // Off the view model, the rim light: the ambient cube's light on the silhouette, toward the
    // view's right and up and toward where the cube is brightest, where the rim mask and the
    // occlusion past g_flAmbientOcclusionMasking say, fading where the normals turn fast; the
    // stronger of it and the reflections.
    if frame.params.x < 0.5 {
        let fade = smoothstep(0.0, 800.0, length(frame.eye.xyz - v.world));
        let light = irradiance_at(n);
        let half_turn = dot(normalize(spec_normal + to_eye), spec_normal);
        let sin2 = 1.0 - half_turn * half_turn;
        let v1 = clamp(nv + 0.001, 0.0, 1.0);
        let right = vec3<f32>(frame.view_proj[0].x, frame.view_proj[1].x, frame.view_proj[2].x);
        let toward_view = max(0.0, dot(spec_normal, normalize(vec3<f32>(normalize(right).xy, 1.0))));
        let lum = vec3<f32>(dot(around(1u), LUMA) - dot(around(0u), LUMA), dot(around(3u), LUMA) - dot(around(2u), LUMA), dot(around(4u), LUMA) - dot(around(5u), LUMA));
        let toward_light = max(0.0, dot(spec_normal, normalize(select(lum, vec3<f32>(0.0, 0.0, 1.0), length(lum) == 0.0))));
        let edge = fade * 0.123;
        let masking = material.surface.z;
        let rim_view = normalize(light + vec3<f32>(0.001)) * max(mix(0.025, 0.1, fade), length(light) * 0.4) * smoothstep(0.125 - edge, 0.3 - edge, sqrt(sin2) / (toward_view + v1 - toward_view * v1) * 0.37499976 * toward_view);
        let rim_light = light * (pow(sin2, 2.1701388) / (toward_light + v1 - toward_light * v1) * 0.7925341 * toward_light);
        let turn_s = max(dot(dpdx(spec_normal), dpdx(spec_normal)), dot(dpdy(spec_normal), dpdy(spec_normal)));
        let rim = max(rim_view, rim_light) * (rim_mask * (clamp(ao - masking, 0.0, 1.0) / (1.0 - masking))) * (1.0 - clamp(max(pow(clamp(turn, 0.0, 1.0), 0.333), turn_s), 0.0, 1.0));
        reflected = max(rim, reflected);
    }

    // Light through the ice: tinted, wrapped round past the terminator.
    if scatter > 0.0 {
        let nl = clamp(nl_raw, 0.0, 1.0);
        let wrap = clamp((nl_raw + 0.2) * 0.833333, 0.0, 1.0) * 0.833333;
        indirect = mix(indirect, mix(pow(indirect, vec3<f32>(1.4, 0.6, 0.45)), indirect, vec3<f32>(clamp(ao * 0.75, 0.0, 1.0))), vec3<f32>(scatter));
        let forward = mix(1.0, 0.64 * pow(1.36 + 1.2 * dot(to_eye, sun), -1.5) * (1.3268 + nl * (2.138 + nl * (1.6777 + nl * -0.3617))), 0.3);
        diffuse_light += sun_color * scatter * ((vec3<f32>(min(wrap, nl)) + vec3<f32>(0.5, 0.75, 1.0) * max(wrap - nl, 0.0)) * forward - vec3<f32>(nl));
    }
    let r2 = r.x + r.y;
    var boost = vec3<f32>(1.0) + f0 * (0.125 * r2 * r2 * r2 * r2 * clamp(dot(spec_normal, to_eye), 0.0, 1.0));
    if has(CLOTH) {
        boost = mix(boost, vec3<f32>(1.0), vec3<f32>(cloth));
    }
    var out = (diffuse_light + indirect) * diffuse;
    out += direct_spec * boost * occlusion;
    out += reflected * occlusion;
    // CS2's player visibility (`r_player_visibility_mode` 1): past 400 units, more toward 1400,
    // a player's colour brightened by how its albedo stands against its material's average
    // (g_vAvgAlbedo, at least g_fDistanceContrastExposure where g_bDistanceContrastAdjustment
    // says), twice as much where the light on it from the eye's side and from behind are alike
    // (it would melt into what is behind it), scaled by that average's hue where it is nearly
    // grey; by `r_player_visibility_strength` 1.1, at most 0.8 (a 1.6 map has no
    // `env_player_visibility` to set them), and the player's fog modification 1. Not on the
    // view model or the player's own legs (theirs 0).
    if frame.params.x < 0.5 && frame.params.y <= 0.0 && dot(material.contrast.rgb, LUMA) > 0.0 {
        out = distance_contrast(out, diffuse, distance(frame.eye.xyz, v.world), to_eye);
    }
    return vec4<f32>(out, frame.light_color.a);
}

// csgo_character's distance contrast of the lit colour `c` of a surface of albedo `albedo` at
// `d` units from the eye (`to_eye` toward it), as its program decompiles: the light on it from
// the eye's side and from behind it the ambient cube's (CS2's: the light probe volumes').
fn distance_contrast(c: vec3<f32>, albedo: vec3<f32>, d: f32, to_eye: vec3<f32>) -> vec3<f32> {
    if d <= 400.0 {
        return c;
    }
    let own = has(DISTANCE_CONTRAST);
    let avg = material.contrast.rgb;
    let avg_y = dot(avg, LUMA);
    let level = max(select(avg_y, max(material.contrast.w, avg_y), own), 0.001);
    let hue = avg / level;
    let hi = max(max(hue.x, hue.y), hue.z);
    let lo = min(min(hue.x, hue.y), hue.z);
    let y = dot(albedo, LUMA);
    let front = clamp(dot(irradiance_at(to_eye), LUMA), 0.0, 1.0);
    let back = clamp(dot(irradiance_at(-to_eye), LUMA), 0.0, 1.0);
    let gain = (smoothstep(0.0, level, y) * 0.5 + smoothstep(level, level + 0.15, y) * 0.5) * (2.0 + (1.0 - smoothstep(0.0, 0.5, abs(front * level - back))) * 2.0);
    let lifted = min(vec3<f32>(1.0), c * gain * mix(hue, vec3<f32>(1.0), vec3<f32>(smoothstep(0.45, 0.55, (hi - lo) / (hi + lo))))) + max(vec3<f32>(0.0), c - vec3<f32>(1.0)) * select(1.0, material.contrast.w, own);
    return mix(c, lifted, vec3<f32>(0.8 * smoothstep(400.0, 1400.0, d)));
}
