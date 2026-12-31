// A posed model into a cascade of the sun's shadow maps: depth alone. Its uniform as
// model_core.wgsl's `Frame` lays it out (only the placement, the camera it is about and the bones
// read).

struct Frame {
    view_proj: mat4x4<f32>,
    model: mat4x4<f32>,
    light_dir: vec4<f32>,
    light_color: vec4<f32>,
    params: vec4<f32>,
    eye: vec4<f32>,
    rain: vec4<f32>,
    frost: vec4<f32>,
    heat: vec4<f32>,
    around: array<vec4<f32>, 6>,
    eyes: array<vec4<f32>, 8>,
    bones: array<mat4x4<f32>, 128>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> cascade: mat4x4<f32>;

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(4) bones: vec4<u32>,
    @location(5) weights: vec4<f32>,
}

@vertex
fn vs_shadow(v: VertexIn) -> @builtin(position) vec4<f32> {
    let skin = frame.bones[v.bones.x] * v.weights.x + frame.bones[v.bones.y] * v.weights.y
        + frame.bones[v.bones.z] * v.weights.z + frame.bones[v.bones.w] * v.weights.w;
    return cascade * (frame.model * skin * vec4<f32>(v.pos, 1.0) + vec4<f32>(frame.eye.xyz, 0.0));
}

// The view model's depth prepass (CS2's "ViewModel Depth Prepass" into SSAODepth): the posed
// model through its own view.
@vertex
fn vs_depth(v: VertexIn) -> @builtin(position) vec4<f32> {
    let skin = frame.bones[v.bones.x] * v.weights.x + frame.bones[v.bones.y] * v.weights.y
        + frame.bones[v.bones.z] * v.weights.z + frame.bones[v.bones.w] * v.weights.w;
    return frame.view_proj * (frame.model * skin * vec4<f32>(v.pos, 1.0));
}
