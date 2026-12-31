// Not CS2's: a posed model in one colour over its own drawing (a plugin's tint). Drawn
// again in the frame's pass where it was drawn (its own depth, a hair nearer: never where
// anything nearer hides it), the colour shaded by the model's light or flat; or as a shell, the
// model pushed out along its normals and added, as the engine's glow shell. Its uniform as
// model.wgsl's `Frame` lays it out (the placement, the light and the bones read).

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

// Each tinted object's colour (the frame's light) and [shaded (1) or flat (0), the shell's push
// (units, read by the shell alone), 0, 0], by the draw's instance.
struct Tint {
    color: vec4<f32>,
    look: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> tints: array<Tint, 64>;

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(4) bones: vec4<u32>,
    @location(5) weights: vec4<f32>,
}

struct Posed {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) @interpolate(flat) k: u32,
}

fn posed(v: VertexIn, k: u32, push: f32) -> Posed {
    let skin = frame.bones[v.bones.x] * v.weights.x + frame.bones[v.bones.y] * v.weights.y
        + frame.bones[v.bones.z] * v.weights.z + frame.bones[v.bones.w] * v.weights.w;
    let place = frame.model * skin;
    let normal = normalize((place * vec4<f32>(v.normal, 0.0)).xyz);
    var out: Posed;
    out.clip = frame.view_proj * (place * vec4<f32>(v.pos, 1.0) + vec4<f32>(normal * push, 0.0));
    out.normal = normal;
    out.k = k;
    return out;
}

// Over the model: where it is.
@vertex
fn vs_object(v: VertexIn, @builtin(instance_index) k: u32) -> Posed {
    return posed(v, k, 0.0);
}

// The shell: pushed out along the normals.
@vertex
fn vs_shell(v: VertexIn, @builtin(instance_index) k: u32) -> Posed {
    return posed(v, k, tints[k].look.y);
}

// Over the model: the colour, shaded by the model's light (never under 0.4 of it) or flat.
@fragment
fn fs_tint(in: Posed) -> @location(0) vec4<f32> {
    let t = tints[in.k];
    let lit = 0.4 + 0.6 * max(dot(normalize(in.normal), -frame.light_dir.xyz), 0.0);
    return vec4<f32>(t.color.rgb * mix(1.0, lit, t.look.x), 1.0);
}

// The shell: the colour added.
@fragment
fn fs_shell(in: Posed) -> @location(0) vec4<f32> {
    return vec4<f32>(tints[in.k].color.rgb, 0.0);
}
