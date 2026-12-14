// csgo_unlitgeneric as CS2 draws the stock maps' (S_TWOTEXTURE, `F_BLEND_MODE` 4: its features
// leave blending off, depth written and its alpha its coverage of the samples): its two textures
// (each through its own texture transform, the first scrolling) by the object's colour, unlit.
// Its programs fog only the alpha: the coverage thins with the fog.

struct Material {
    // g_vTexCoordXform0, g_vTexCoordXform1, g_vTex2CoordXform0, g_vTex2CoordXform1: rows (xy,
    // offset in w)
    xform0: vec4<f32>,
    xform1: vec4<f32>,
    xform2_0: vec4<f32>,
    xform2_1: vec4<f32>,
    // g_vTexCoordScrollSpeed (xy), g_bFogEnabled
    scroll: vec4<f32>,
    // g_vColorTint (rgb), g_flModelTintAmount
    color_tint: vec4<f32>,
}

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var color1: texture_2d<f32>;
@group(1) @binding(2) var color2: texture_2d<f32>;
@group(1) @binding(3) var wrap: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(perspective, centroid) lightmap: vec2<f32>,
    @location(5) paint: vec4<f32>,
    // The object's colour (linear, mixed in by the model tint amount, by the colour tint) and
    // opacity.
    @location(6) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) normal_c: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) lightmap_hash: vec2<f32>,
    @location(9) @interpolate(flat) env: u32,
    // The second texture's UV (its transform of the mesh's UV, not scrolling).
    @location(10) uv2: vec2<f32>,
}

fn transformed(v: VertexIn) -> VertexOut {
    let m = to_world(v);
    var out = placed(v, m, (m * vec4(v.position, 1.0)).xyz);
    out.uv = vec2(dot(v.uv, material.xform0.xy) + material.xform0.w, dot(v.uv, material.xform1.xy) + material.xform1.w) + material.scroll.xy * frame.eye.w;
    out.uv2 = vec2(dot(v.uv, material.xform2_0.xy) + material.xform2_0.w, dot(v.uv, material.xform2_1.xy) + material.xform2_1.w);
    out.color = vec4(mix(vec3(1.0), srgb_to_linear(v.tint.rgb), material.color_tint.w) * material.color_tint.rgb, v.tint.a);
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
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    if frame.mirror.y > 0.5 && in.world.z < frame.mirror.x - 1.0 {
        discard;
    }
    var out = textureSample(color1, wrap, in.uv) * textureSample(color2, wrap, in.uv2) * in.color;
    // g_bFogEnabled: the gradient fog and the cubemap fog thin its alpha.
    if material.scroll.z != 0.0 {
        out.a *= fog_left(in.world);
    }
    // The water's reflection has one sample: covered where the alpha reaches half of it.
    if frame.mirror.y > 0.5 && out.a < 0.5 {
        discard;
    }
    return out;
}
