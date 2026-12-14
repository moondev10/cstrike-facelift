// CS2's depth of field (dof2.vfx's pixel shader's programs, decompiled from their SPIR-V):
// "DOF2 CoC" (D_WRITE_COC), how blurred each pixel is by how far its depth lies before or
// past the lens plane; "DOF2 Final" (D_COC_TEXTURE), the light gathered from the taps of a
// spiral, each taken where the tap's own blur reaches as far as the tap is.

struct Dof {
    // Clip space (x right, y up, depth 0..1) into the world.
    to_world: mat4x4<f32>,
    // g_vLensPlane: a world point's distance from the lens plane.
    lens_plane: vec4<f32>,
    // The blur's ramps over that distance: near (scale, bias), far (scale, bias).
    ramps: vec4<f32>,
    // r_dof2_maxblursize, the taps, 1 / the size.
    kernel: vec4<f32>,
    // Each tap's offset (xy, in the texture) and the blurs (pixels) it comes in between.
    taps: array<vec4<f32>, 256>,
}

@group(0) @binding(0) var<uniform> dof: Dof;
@group(0) @binding(1) var light: texture_2d<f32>;
@group(0) @binding(2) var blur: texture_2d<f32>;
@group(0) @binding(3) var scene_depth: DEPTH_TYPE;
@group(0) @binding(4) var clamp_linear: sampler;

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_coc(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = at.xy * dof.kernel.zw;
    let depth = textureLoad(scene_depth, vec2<i32>(at.xy), 0);
    let h = dof.to_world * vec4(uv.x * 2.0 - 1.0, (1.0 - uv.y) * 2.0 - 1.0, clamp(depth, 0.0, 1.0), 1.0);
    let off = dot(dof.lens_plane, vec4(h.xyz / h.w, 1.0));
    let coc = max(clamp(off * dof.ramps.x + dof.ramps.y, 0.0, 1.0), clamp(off * dof.ramps.z + dof.ramps.w, 0.0, 1.0));
    return vec4(coc);
}

@fragment
fn fs_dof(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = at.xy * dof.kernel.zw;
    let reach = textureSampleLevel(blur, clamp_linear, uv, 0.0).x * 2.0;
    var sum = textureSampleLevel(light, clamp_linear, uv, 0.0).xyz;
    var n = 1.0;
    let taps = i32(dof.kernel.y);
    for (var i = 0; i < taps; i++) {
        let tap = dof.taps[i];
        let to = uv + tap.xy;
        let c = textureSampleLevel(light, clamp_linear, to, 0.0).xyz;
        // A tap more blurred than twice this pixel is taken as blurred as that.
        let b = textureSampleLevel(blur, clamp_linear, to, 0.0).x;
        let taken = select(b, clamp(b, 0.0, reach), b > reach);
        sum = sum + mix(sum / n, c, vec3(smoothstep(tap.z, tap.w, taken * dof.kernel.x)));
        n = n + 1.0;
    }
    return vec4(sum / n, 1.0);
}
