// What a GoldSrc map's engine shows for the light summed on a luxel (`dlights.rs`'s
// `LightCurve`): the light of each level and the level of each light, 256 places each, the light
// to the power 1 / 2.5.
struct Curve {
    light: array<vec4<f32>, 64>,
    level: array<vec4<f32>, 64>,
}

@group(0) @binding(17) var<uniform> curve: Curve;

const CURVE_POWER: f32 = 2.5;

fn curve_light1(level: f32) -> f32 {
    let at = clamp(level, 0.0, 1.0) * 255.0;
    let i = min(u32(at), 254u);
    let j = i + 1u;
    return mix(curve.light[i / 4u][i % 4u], curve.light[j / 4u][j % 4u], at - f32(i));
}

fn curve_level1(root: f32) -> f32 {
    let at = clamp(root, 0.0, 1.0) * 255.0;
    let i = min(u32(at), 254u);
    let j = i + 1u;
    return mix(curve.level[i / 4u][i % 4u], curve.level[j / 4u][j % 4u], at - f32(i));
}

// The light (linear, 1 the lightmap's white) of a level, and the level of a light.
fn curve_light(level: vec3<f32>) -> vec3<f32> {
    return pow(vec3(curve_light1(level.r), curve_light1(level.g), curve_light1(level.b)), vec3(CURVE_POWER));
}

fn curve_level(light: vec3<f32>) -> vec3<f32> {
    let root = pow(max(light, vec3(0.0)), vec3(1.0 / CURVE_POWER));
    return vec3(curve_level1(root.r), curve_level1(root.g), curve_level1(root.b));
}
