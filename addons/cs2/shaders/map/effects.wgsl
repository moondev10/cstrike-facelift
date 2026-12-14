// csgo_effects as CS2 draws it (its compiled programs: S_DEPTH_FEATHER, S_ADDITIVE_BLEND): an
// unlit card of a colour texture under three panning masks, faded by its facing (a Fresnel
// term), by how near the scene behind it is (the depth feather, over the frame's depth copy:
// `crate::refraction`), and by its distance from the eye; blended over the frame by its alpha or
// added (source alpha, one), the fogs over its colour or, added, taking from its alpha.

struct Material {
    // g_vTexCoordXform0, g_vTexCoordXform1: rows (xy, offset in w)
    xform0: vec4<f32>,
    xform1: vec4<f32>,
    // g_vTexCoordScrollSpeed (xy)
    scroll: vec4<f32>,
    // g_vColorTint (rgb), g_flColorBoost
    color_tint: vec4<f32>,
    // g_flOpacityScale, g_flFresnelExponent, g_flFresnelFalloff, g_flFresnelMin
    opacity: vec4<f32>,
    // g_flFresnelMax, g_flFeatherDistance, g_flFeatherFalloff, g_flFadeDistance
    fresnel: vec4<f32>,
    // g_flFadeFalloff, g_flFadeMin, g_flFadeMax, 0
    fade: vec4<f32>,
    // Each mask's g_vMask<N>Scale (xy) and g_vMask<N>PanSpeed (zw).
    masks: array<vec4<f32>, 3>,
    // x: 1 the depth feather, 2 added (S_ADDITIVE_BLEND), 4 back faces' normals turned round,
    // 8 fogged (g_bFogEnabled).
    flags: vec4<u32>,
}

const FEATHER: u32 = 1u;
const ADDITIVE: u32 = 2u;
const FLIP: u32 = 4u;
const FOG: u32 = 8u;

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var color1: texture_2d<f32>;
@group(1) @binding(2) var mask1: texture_2d<f32>;
@group(1) @binding(3) var mask2: texture_2d<f32>;
@group(1) @binding(4) var mask3: texture_2d<f32>;
@group(1) @binding(5) var wrap: sampler;

// The frame behind (`crate::refraction`): its light (unread) and its depth.
@group(3) @binding(0) var scene_light: texture_2d<f32>;
@group(3) @binding(1) var scene_depth_map: texture_2d<f32>;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    // The object's colour (linear, the colour tint applied, by the vertex colour) and opacity.
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
}

// The vertex program: the UV through the texture transform, scrolling; the object's colour
// (linear) by the colour tint, its opacity, both by the vertex colour where the mesh has one
// (none: all its channels 0).
fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    var out = placed(v, m, (m * vec4(v.position, 1.0)).xyz);
    let t = frame.eye.w;
    out.uv = vec2(dot(v.uv, material.xform0.xy) + material.xform0.w, dot(v.uv, material.xform1.xy) + material.xform1.w) + material.scroll.xy * t;
    var color = vec4(srgb_to_linear(v.tint.rgb) * material.color_tint.rgb, v.tint.a);
    if any(v.vcolor != vec4(0.0)) {
        color *= v.vcolor;
    }
    out.color = color;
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

@fragment
fn fs_depth(in: VertexOut) {
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let flags = material.flags.x;
    let t = frame.eye.w;
    let c = textureSample(color1, wrap, in.uv);
    let d = in.world - frame.eye.xyz;
    let m = material.masks;
    let masks = textureSample(mask1, wrap, in.uv * m[0].xy + m[0].zw * t).x * textureSample(mask2, wrap, in.uv * m[1].xy + m[1].zw * t).x * textureSample(mask3, wrap, in.uv * m[2].xy + m[2].zw * t).x;
    let n = normalize(select(in.normal, in.normal * select(-1.0, 1.0, front), (flags & FLIP) != 0u));
    let o = material.opacity;
    let fresnel = mix(o.w, material.fresnel.x, clamp(pow(clamp(dot(-normalize(d), n), 0.0, 1.0), o.y) * o.z, 0.0, 1.0));
    // The depth feather: the scene's point along the ray through this one, at the scene's depth
    // ahead of the eye there.
    var feather = 1.0;
    if (flags & FEATHER) != 0u {
        let size = vec2<i32>(textureDimensions(scene_depth_map));
        let depth = textureLoad(scene_depth_map, clamp(vec2<i32>(in.clip.xy), vec2(0), size - 1), 0).r;
        let uv = in.clip.xy * frame.screen.xy;
        let s = frame.to_world * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
        let ahead = dot(s.xyz / s.w - frame.eye.xyz, frame.forward.xyz);
        let behind = frame.eye.xyz + d * (ahead / dot(frame.forward.xyz, d));
        feather = pow(clamp(distance(in.world, behind) / material.fresnel.y, 0.0, 1.0), material.fresnel.z);
    }
    let f = material.fade;
    let fade = pow(mix(f.y, f.z, clamp(length(d / material.fresnel.w), 0.0, 1.0)), f.x);
    let alpha = in.color.a * (c.a * o.x) * masks * fresnel * feather * fade;
    let color = c.rgb * in.color.rgb * material.color_tint.w;
    if (flags & FOG) == 0u {
        return vec4(color, alpha);
    }
    if (flags & ADDITIVE) != 0u {
        return vec4(color, alpha * fog_left(in.world));
    }
    return vec4(fogged(color, in.world), alpha);
}
