// The map's opaque surfaces into a cascade of the sun's shadow maps: depth alone.

@group(0) @binding(0) var<uniform> cascade: mat4x4<f32>;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(6) row0: vec4<f32>,
    @location(7) row1: vec4<f32>,
    @location(8) row2: vec4<f32>,
}

@vertex
fn vs_shadow(v: VertexIn) -> @builtin(position) vec4<f32> {
    let p = vec4(v.position, 1.0);
    let world = vec3(dot(v.row0, p), dot(v.row1, p), dot(v.row2, p));
    return cascade * vec4(world, 1.0);
}
