// CS2's glowing objects (client.dll's glow passes, `sub_1811FE690`): a posed model in its glow
// colour into the glow target ("Glows: Render Objects Solid Color", `materials/dev/
// glowproperty.vmat`: solidcolor with F_PREMULTIPLY_BY_ALPHA_AND_ACCUMULATE_ONE_MINUS_ALPHA,
// F_WRITE_TO_DESTALPHA, no depth), and into the mask of where it is, seen or not ("Glows: Render
// Objects into Stencil"). Its uniform as model.wgsl's `Frame` lays it out
// (only the placement and the bones read).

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
// Each glowing object's colour (linear, its alpha how much it covers), by the draw's instance.
@group(1) @binding(0) var<uniform> colors: array<vec4<f32>, 64>;

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(4) bones: vec4<u32>,
    @location(5) weights: vec4<f32>,
}

struct Posed {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
}

@vertex
fn vs_object(v: VertexIn, @builtin(instance_index) k: u32) -> Posed {
    let skin = frame.bones[v.bones.x] * v.weights.x + frame.bones[v.bones.y] * v.weights.y
        + frame.bones[v.bones.z] * v.weights.z + frame.bones[v.bones.w] * v.weights.w;
    var out: Posed;
    out.clip = frame.view_proj * (frame.model * skin * vec4<f32>(v.pos, 1.0));
    out.color = colors[k];
    return out;
}

// The colour premultiplied by its alpha (added), the alpha left to accumulate what the target
// lets through (`1 - a` of it).
@fragment
fn fs_solid(in: Posed) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color.rgb * in.color.a, in.color.a);
}

@fragment
fn fs_mask() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}
