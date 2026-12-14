//! Shader dynamic expressions (`m_pCompiledExpression` of a shader variable): a stack machine
//! that derives a variable from material parameters, features and render attributes
//! (`SrgbGammaToLinear(this)`, `1-this`, the pattern placement transforms, colour adjustment
//! matrices). Names are referenced by their string token ([`crate::constraint::bone_hash`]).
//!
//! Values are 16 floats: vectors use the first four, matrices all sixteen, row by row, for a
//! row vector times the matrix (`float4(rgb, 1) * M`, the translation in the last row), which is
//! how the shaders read them.

/// A vector (first four) or a matrix (row-major).
pub type Value = [f32; 16];

/// What an expression reads.
pub trait Env {
    /// A material parameter or shader variable by its name's token (`this`: the variable the
    /// expression is for); a texture parameter reads as its average colour.
    fn param(&self, token: u32) -> Option<[f32; 4]>;
    /// Feature `index` of the shader's features file.
    fn feature(&self, index: usize) -> f32;
    /// A render attribute by its name's token.
    fn attribute(&self, token: u32) -> Option<[f32; 4]>;
}

/// The token of `this` (the variable the expression is for).
pub fn this_token() -> u32 {
    crate::constraint::bone_hash("this")
}

fn vector(v: [f32; 4]) -> Value {
    let mut out = [0.0; 16];
    out[..4].copy_from_slice(&v);
    out
}

fn splat(f: f32) -> Value {
    vector([f; 4])
}

/// The expression's value, or why it cannot be evaluated.
pub fn eval(code: &[u8], env: &dyn Env) -> Result<Value, String> {
    let mut stack: Vec<Value> = Vec::new();
    let mut locals = vec![[0.0f32; 16]; 256];
    let mut returns: Vec<usize> = Vec::new();
    let mut pc = 0usize;
    let mut steps = 0u32;
    let byte = |at: usize| code.get(at).copied().ok_or_else(|| format!("truncated at {at}"));
    let u16_at = |at: usize| Ok::<usize, String>(usize::from(u16::from_le_bytes([byte(at)?, byte(at + 1)?])));
    let u32_at = |at: usize| Ok::<u32, String>(u32::from_le_bytes([byte(at)?, byte(at + 1)?, byte(at + 2)?, byte(at + 3)?]));
    loop {
        steps += 1;
        if steps > 100_000 {
            return Err("does not terminate".into());
        }
        let op = byte(pc)?;
        pc += 1;
        let mut pop = || stack.pop().ok_or_else(|| "stack underflow".to_owned());
        match op {
            0x00 => return pop(),
            0x01 => {}
            0x02 => pc = u16_at(pc)?,
            // BRANCH: to the block the condition picks; v58 blocks are subroutines that RET.
            0x04 => {
                let (when_true, when_false) = (u16_at(pc)?, u16_at(pc + 2)?);
                let cond = pop()?;
                returns.push(pc + 4);
                pc = if cond[0] != 0.0 { when_true } else { when_false };
            }
            0x05 => pc = returns.pop().ok_or("RET without a call")?,
            0x06 => {
                let id = byte(pc)?;
                pc += 2;
                let value = function(id, &mut stack)?;
                stack.push(value);
            }
            0x07 => {
                let f = f32::from_bits(u32_at(pc)?);
                pc += 4;
                stack.push(splat(f));
            }
            0x08 => {
                let v = pop()?;
                locals[usize::from(byte(pc)?)] = v;
                pc += 1;
            }
            0x09 => {
                stack.push(locals[usize::from(byte(pc)?)]);
                pc += 1;
            }
            0x0C => {
                let a = pop()?;
                stack.push(splat(if a[0] == 0.0 { 1.0 } else { 0.0 }));
            }
            0x0D..=0x17 => {
                let b = pop()?;
                let a = pop()?;
                let truth = |t: bool| if t { 1.0 } else { 0.0 };
                stack.push(std::array::from_fn(|i| {
                    let (x, y) = (a[i], b[i]);
                    match op {
                        0x0D => truth(x == y),
                        0x0E => truth(x != y),
                        0x0F => truth(x > y),
                        0x10 => truth(x >= y),
                        0x11 => truth(x < y),
                        0x12 => truth(x <= y),
                        0x13 => x + y,
                        0x14 => x - y,
                        0x15 => x * y,
                        0x16 if y != 0.0 => x / y,
                        0x16 => 0.0,
                        _ => x % y,
                    }
                }));
            }
            0x18 => {
                let a = pop()?;
                stack.push(a.map(|x| -x));
            }
            0x19 | 0x1D | 0x1F => {
                let token = u32_at(pc)?;
                pc += 4;
                stack.push(match op {
                    0x19 => vector(env.attribute(token).unwrap_or_default()),
                    0x1D => vector(env.param(token).ok_or_else(|| format!("unknown parameter {token:08x}"))?),
                    _ => splat(if env.attribute(token).is_some() { 1.0 } else { 0.0 }),
                });
            }
            0x1A => {
                let f = env.feature(usize::from(byte(pc)?));
                pc += 1;
                stack.push(splat(f));
            }
            0x1E => {
                let a = pop()?;
                let s = byte(pc)?;
                pc += 1;
                stack.push(vector(std::array::from_fn(|i| a[usize::from((s >> (i * 2)) & 3)])));
            }
            // SYSTEM_VALUE: none the composite shaders need.
            0x22 => {
                pc += 1;
                stack.push(splat(0.0));
            }
            _ => return Err(format!("opcode {op:#04x} at {}", pc - 1)),
        }
    }
}

fn function(id: u8, stack: &mut Vec<Value>) -> Result<Value, String> {
    let args = match id {
        0x1B | 0x29 => 0,
        0x07 | 0x08 | 0x17 | 0x19 | 0x37 => 3,
        0x09..=0x0B | 0x15 | 0x16 | 0x1A | 0x1C | 0x1D | 0x20 | 0x25 | 0x2D | 0x2E | 0x30 | 0x36 => 2,
        0x18 => 4,
        0x38 | 0x39 => 5,
        _ => 1,
    };
    if stack.len() < args {
        return Err(format!("function {id:#04x}: stack underflow"));
    }
    let a: Vec<Value> = stack.split_off(stack.len() - args);
    let each = |f: fn(f32) -> f32| a[0].map(f);
    let zip = |f: fn(f32, f32) -> f32| std::array::from_fn(|i| f(a[0][i], a[1][i]));
    let dot = |n: usize| splat((0..n).map(|i| a[0][i] * a[1][i]).sum::<f32>());
    let xyz = |v: &Value| [v[0], v[1], v[2]];
    let srgb_to_linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let linear_to_srgb = |c: f32| if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    Ok(match id {
        0x00 => each(f32::sin),
        0x01 => each(f32::cos),
        0x02 => each(f32::tan),
        0x03 => each(f32::fract),
        0x04 => each(f32::floor),
        0x05 => each(f32::ceil),
        0x06 => each(|x| x.clamp(0.0, 1.0)),
        0x07 => std::array::from_fn(|i| a[0][i].max(a[1][i]).min(a[2][i])),
        0x08 => std::array::from_fn(|i| a[0][i] + (a[1][i] - a[0][i]) * a[2][i]),
        0x09 => dot(4),
        0x0A => dot(3),
        0x0B => dot(2),
        0x0C => each(f32::ln),
        0x0D => each(f32::log2),
        0x0E => each(f32::log10),
        0x0F => each(f32::exp),
        0x10 => each(f32::exp2),
        0x11 => each(f32::sqrt),
        0x12 => each(|x| 1.0 / x.sqrt()),
        0x13 => each(|x| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 }),
        0x14 => each(f32::abs),
        0x15 => zip(f32::powf),
        0x16 => zip(|edge, x| if x >= edge { 1.0 } else { 0.0 }),
        0x17 => std::array::from_fn(|i| {
            let t = ((a[2][i] - a[0][i]) / (a[1][i] - a[0][i])).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        }),
        0x18 => vector([a[0][0], a[1][0], a[2][0], a[3][0]]),
        0x19 => vector([a[0][0], a[1][0], a[2][0], 0.0]),
        0x1A => vector([a[0][0], a[1][0], 0.0, 0.0]),
        0x1B => splat(0.0),
        0x1C => zip(f32::min),
        0x1D => zip(f32::max),
        0x1E => vector([0, 1, 2, 3].map(|i| linear_to_srgb(a[0][i]))),
        0x1F => vector([0, 1, 2, 3].map(|i| srgb_to_linear(a[0][i]))),
        0x20 => a[0],
        0x21 | 0x32 => {
            let len = (a[0][0] * a[0][0] + a[0][1] * a[0][1] + a[0][2] * a[0][2]).sqrt();
            if len > 0.0 { a[0].map(|x| x / len) } else { a[0] }
        }
        0x22 => splat((a[0][0] * a[0][0] + a[0][1] * a[0][1] + a[0][2] * a[0][2]).sqrt()),
        0x23 => each(|x| x * x),
        0x24 => {
            let (s, c) = a[0][0].sin_cos();
            vector([c, -s, s, c])
        }
        0x25 => {
            let (s, c) = a[1][0].sin_cos();
            vector([a[0][0] * c - a[0][1] * s, a[0][0] * s + a[0][1] * c, 0.0, 0.0])
        }
        0x26 => {
            let (s, c) = a[0][0].sin_cos();
            vector([s, c, -s, -c])
        }
        // A texture parameter reads as its average colour (see `Env::param`).
        0x28 => a[0],
        0x29 => matrix::IDENTITY.flat(),
        0x2A => matrix::Mat::scale(xyz(&a[0])).flat(),
        0x2B => matrix::Mat::translate(xyz(&a[0])).flat(),
        0x2C => matrix::Mat::axis_angle(xyz(&a[0]), a[0][3].to_radians()).flat(),
        0x2D => matrix::axis_to_axis(xyz(&a[0]), xyz(&a[1])).flat(),
        // The second applied first (as the column vectors the material system computes for).
        0x2E => matrix::Mat::from(&a[1]).mul(&matrix::Mat::from(&a[0])).flat(),
        0x2F => matrix::color_correct2(xyz(&a[0]), [0.5; 3]).flat(),
        0x30 => matrix::color_correct2(xyz(&a[0]), xyz(&a[1])).flat(),
        0x31 => matrix::color_tint(xyz(&a[0])).flat(),
        0x33 => {
            let (lo, hi) = (a[0][0], a[0][1]);
            if hi == lo { vector([0.0, 1.0, 0.0, 0.0]) } else { vector([1.0 / (hi - lo), -lo / (hi - lo), 0.0, 0.0]) }
        }
        0x34 => each(f32::to_radians),
        0x35 => each(f32::to_degrees),
        0x36 => matrix::color_tint2(xyz(&a[0]), a[1][0]).flat(),
        0x37 => matrix::color_tint3(xyz(&a[0]), a[1][0], a[2][0] as i32).flat(),
        0x38 | 0x39 => std::array::from_fn(|i| {
            let (v, a0, a1, b0, b1) = (a[0][i], a[1][i], a[2][i], a[3][i], a[4][i]);
            let mut t = if a1 != a0 { (v - a0) / (a1 - a0) } else { 0.0 };
            if id == 0x39 {
                t = t.clamp(0.0, 1.0);
            }
            b0 + (b1 - b0) * t
        }),
        0x3A | 0x3B => {
            let [right, forward] = matrix::orthonormal(xyz(&a[0]));
            let v = if id == 0x3A { right } else { forward };
            vector([v[0], v[1], v[2], 0.0])
        }
        _ => return Err(format!("function {id:#04x} unsupported")),
    })
}

/// 4×4 matrices for a row vector times the matrix (`v * M`, as `System.Numerics`): the transposes
/// of the material system's (row-major, column vectors), as the shaders' constants hold them;
/// and the colour adjustments CS2's shaders derive (each checked against materialsystem2.dll's
/// own functions).
mod matrix {
    /// Rows.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub(super) struct Mat(pub(super) [[f32; 4]; 4]);

    pub(super) const IDENTITY: Mat = Mat([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]);

    /// Rec. 709 luminance.
    const LUMINANCE: [f32; 3] = [0.2125, 0.7154, 0.0721];

    impl Mat {
        pub(super) fn from(v: &super::Value) -> Self {
            Mat(std::array::from_fn(|r| std::array::from_fn(|c| v[r * 4 + c])))
        }

        pub(super) fn flat(&self) -> super::Value {
            std::array::from_fn(|i| self.0[i / 4][i % 4])
        }

        pub(super) fn mul(&self, o: &Mat) -> Mat {
            Mat(std::array::from_fn(|r| std::array::from_fn(|c| (0..4).map(|k| self.0[r][k] * o.0[k][c]).sum())))
        }

        pub(super) fn transpose(&self) -> Mat {
            Mat(std::array::from_fn(|r| std::array::from_fn(|c| self.0[c][r])))
        }

        pub(super) fn scale(s: [f32; 3]) -> Mat {
            let mut m = IDENTITY;
            for (i, v) in s.into_iter().enumerate() {
                m.0[i][i] = v;
            }
            m
        }

        pub(super) fn translate(t: [f32; 3]) -> Mat {
            let mut m = IDENTITY;
            m.0[3][..3].copy_from_slice(&t);
            m
        }

        /// A rotation by `angle` about `axis` (not normalised, as the material system takes it).
        pub(super) fn axis_angle([x, y, z]: [f32; 3], angle: f32) -> Mat {
            let (sa, ca) = angle.sin_cos();
            let (xx, yy, zz, xy, xz, yz) = (x * x, y * y, z * z, x * y, x * z, y * z);
            Mat([
                [xx + ca * (1.0 - xx), xy - ca * xy + sa * z, xz - ca * xz - sa * y, 0.0],
                [xy - ca * xy - sa * z, yy + ca * (1.0 - yy), yz - ca * yz + sa * x, 0.0],
                [xz - ca * xz + sa * y, yz - ca * yz - sa * x, zz + ca * (1.0 - zz), 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ])
        }

        fn apply(&self, v: [f32; 3]) -> [f32; 3] {
            std::array::from_fn(|c| v[0] * self.0[0][c] + v[1] * self.0[1][c] + v[2] * self.0[2][c] + self.0[3][c])
        }
    }

    fn normalize(v: [f32; 3]) -> [f32; 3] {
        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if len > 0.0 { v.map(|x| x / len) } else { v }
    }

    /// The rotation taking unit `from` onto unit `to` (`MatrixAxisToAxis`): about their cross
    /// product, by the angle between them turned back.
    pub(super) fn axis_to_axis(from: [f32; 3], to: [f32; 3]) -> Mat {
        let cross = [from[1] * to[2] - from[2] * to[1], from[2] * to[0] - from[0] * to[2], from[0] * to[1] - from[1] * to[0]];
        let cos = (from[0] * to[0] + from[1] * to[1] + from[2] * to[2]).clamp(-1.0, 1.0);
        Mat::axis_angle(normalize(cross), -cos.acos())
    }

    /// `MakeOrthonormalRight` and `MakeOrthonormalForward`: the basis about `n` of Duff et al.'s
    /// "Building an Orthonormal Basis, Revisited".
    pub(super) fn orthonormal([x, y, z]: [f32; 3]) -> [[f32; 3]; 2] {
        let sign = 1f32.copysign(z);
        let a = -1.0 / (sign + z);
        let b = x * y * a;
        [[1.0 + sign * x * x * a, sign * b, -sign * x], [b, sign + y * y * a, -y]]
    }

    /// `MatrixColorTint`: towards `rgb`'s hue by its saturation (`(max − min) / max`) about the
    /// luminance the material system's rotations leave (`l² / |l|²` per channel), scaled by its
    /// chroma (`max − min`) [fitted to materialsystem2.dll's results, exact to 1e-6].
    pub(super) fn color_tint(rgb: [f32; 3]) -> Mat {
        let max = rgb[0].max(rgb[1]).max(rgb[2]);
        let min = rgb[0].min(rgb[1]).min(rgb[2]);
        let saturation = if max == 0.0 { 0.0 } else { (max - min) / max };
        let chroma = max - min;
        let sum: f32 = LUMINANCE.iter().map(|l| l * l).sum();
        let w = LUMINANCE.map(|l| l * l / sum);
        let gray = rgb[0] * w[0] + rgb[1] * w[1] + rgb[2] * w[2];
        let mut m = IDENTITY;
        for j in 0..3 {
            for i in 0..3 {
                m.0[j][i] = chroma * w[j] + if i == j { 1.0 - saturation } else { 0.0 };
            }
            m.0[3][j] = saturation * (rgb[j] - gray);
        }
        m
    }

    /// The luminance axis, normalised, and the rotation taking it onto Z.
    fn luminance() -> ([f32; 3], Mat) {
        let l = normalize(LUMINANCE);
        let cross = [l[1], -l[0], 0.0];
        let len = (cross[0] * cross[0] + cross[1] * cross[1]).sqrt();
        (l, Mat::axis_angle(normalize(cross), len.atan2(l[2])))
    }

    /// Contrast (`csb.x`, about `offset`), saturation (`csb.y`) and brightness (`csb.z`).
    pub(super) fn color_correct2(csb: [f32; 3], offset: [f32; 3]) -> Mat {
        let (l, r) = luminance();
        Mat::translate(offset.map(|x| -x))
            .mul(&Mat::scale([csb[0]; 3]))
            .mul(&Mat::translate(offset))
            .mul(&Mat::scale([csb[2]; 3]))
            .mul(&Mat::scale(l))
            .mul(&r)
            .mul(&Mat::scale([csb[1], csb[1], 1.0]))
            .mul(&r.transpose())
            .mul(&Mat::scale(l.map(|x| 1.0 / x)))
    }

    /// A luminance-preserving saturation change towards `rgb`'s.
    pub(super) fn color_tint2(rgb: [f32; 3], strength: f32) -> Mat {
        let max = rgb[0].max(rgb[1]).max(rgb[2]);
        let min = rgb[0].min(rgb[1]).min(rgb[2]);
        let saturation = if max == 0.0 { 0.0 } else { (max - min) / max };
        let (l, r) = luminance();
        let lum = Mat::scale(l).mul(&r);
        let gray = lum.apply(rgb);
        let (desat, sat) = (1.0 - saturation, 1.0 - saturation * saturation * strength);
        lum.mul(&Mat::translate([-gray[0], -gray[1], 0.0]))
            .mul(&Mat::scale([desat, desat, sat]))
            .mul(&Mat::translate([gray[0], gray[1], (1.0 - sat) * gray[2]]))
            .mul(&r.transpose())
            .mul(&Mat::scale(l.map(|x| 1.0 / x)))
    }

    /// Multiply (0), luminance-preserving (1) or mod2x (2).
    pub(super) fn color_tint3(rgb: [f32; 3], strength: f32, mode: i32) -> Mat {
        match mode {
            1 => color_tint2(rgb, strength),
            2 => Mat::scale(rgb.map(|x| x * 2.0)),
            _ => Mat::scale(rgb),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Values;

    impl Env for Values {
        fn param(&self, token: u32) -> Option<[f32; 4]> {
            (token == this_token()).then_some([0.5, 0.25, 1.0, 1.0])
        }
        fn feature(&self, index: usize) -> f32 {
            index as f32
        }
        fn attribute(&self, _: u32) -> Option<[f32; 4]> {
            None
        }
    }

    fn float(f: f32) -> Vec<u8> {
        let mut v = vec![0x07];
        v.extend_from_slice(&f.to_le_bytes());
        v
    }

    #[test]
    fn evaluates_parameters_functions_and_branches() {
        let mut this = vec![0x1D];
        this.extend_from_slice(&this_token().to_le_bytes());
        // SrgbGammaToLinear(this)
        let code = [this.clone(), vec![0x06, 0x1F, 0x00, 0x00]].concat();
        let v = eval(&code, &Values).unwrap();
        assert!((v[0] - 0.214).abs() < 1e-3 && (v[2] - 1.0).abs() < 1e-6);
        // 1 - this.y
        let code = [float(1.0), this.clone(), vec![0x1E, 0b0101_0101, 0x14, 0x00]].concat();
        assert_eq!(eval(&code, &Values).unwrap()[0], 0.75);
        // FEATURE[3] ? 2 : 7, the v58 way: blocks as subroutines after the main code.
        let main_len = 2 + 5 + 1;
        let code = [
            vec![0x1A, 3, 0x04],
            (main_len as u16).to_le_bytes().to_vec(),
            ((main_len + 6) as u16).to_le_bytes().to_vec(),
            vec![0x00],
            float(2.0),
            vec![0x05],
            float(7.0),
            vec![0x05],
        ]
        .concat();
        assert_eq!(eval(&code, &Values).unwrap()[0], 2.0);
        assert!(eval(&[0x1D, 1, 2, 3, 4, 0x00], &Values).is_err());
    }

    #[test]
    fn colour_matrices_keep_grey_and_act_on_a_row_vector() {
        use matrix::{Mat, color_correct2, color_tint2};
        let apply = |m: &Mat, c: [f32; 3]| -> [f32; 3] { std::array::from_fn(|j| c[0] * m.0[0][j] + c[1] * m.0[1][j] + c[2] * m.0[2][j] + m.0[3][j]) };
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
        // Neutral settings change nothing.
        let neutral = color_correct2([1.0, 1.0, 1.0], [0.5; 3]);
        assert!(close(apply(&neutral, [0.2, 0.4, 0.9]), [0.2, 0.4, 0.9]));
        // Contrast 2 about 0.5 doubles the distance from 0.5 (the translation sits in row 3).
        assert!(close(apply(&color_correct2([2.0, 1.0, 1.0], [0.5; 3]), [0.6, 0.6, 0.6]), [0.7, 0.7, 0.7]));
        // No saturation makes every channel equal; grey stays grey whatever the saturation.
        let flat = apply(&color_correct2([1.0, 0.0, 1.0], [0.0; 3]), [1.0, 0.0, 0.0]);
        assert!(close(flat, [flat[0]; 3]) && flat[0] > 0.0);
        assert!(close(apply(&color_correct2([1.0, 0.3, 1.0], [0.0; 3]), [0.4; 3]), [0.4; 3]));
        // A grey tint (no saturation) is the identity.
        assert!(close(apply(&color_tint2([0.5, 0.5, 0.5], 1.0), [0.3, 0.6, 0.1]), [0.3, 0.6, 0.1]));
    }

    /// Calls `id` on the vectors `args` (each pushed as floats and packed by `float3`).
    fn call(args: &[[f32; 3]], id: u8) -> Value {
        let mut code = Vec::new();
        for a in args {
            for f in a {
                code.extend(float(*f));
            }
            code.extend([0x06, 0x19, 0x00]);
        }
        code.extend([0x06, id, 0x00, 0x00]);
        eval(&code, &Values).unwrap()
    }

    #[test]
    fn matrices_compose_and_tint_as_the_material_system() {
        // MatrixMultiply(MatrixTranslate(1, 2, 3), MatrixScale(2, 3, 4)): materialsystem2.dll
        // scales first, the translation left as it is (its last column, our last row).
        let mut code = Vec::new();
        for (v, id) in [([1.0, 2.0, 3.0], 0x2B), ([2.0, 3.0, 4.0], 0x2A)] {
            for f in v {
                code.extend(float(f));
            }
            code.extend([0x06, 0x19, 0x00, 0x06, id, 0x00]);
        }
        code.extend([0x06, 0x2E, 0x00, 0x00]);
        let m = eval(&code, &Values).unwrap();
        assert_eq!([m[0], m[5], m[10], m[12], m[13], m[14]], [2.0, 3.0, 4.0, 1.0, 2.0, 3.0]);
        // MatrixColorTint(0.9, 0.2, 0.4) as materialsystem2.dll gives it (its rows our columns).
        let dll = [0.2785, 0.6373, 0.0065, 0.4993, 0.0562, 0.8595, 0.0065, -0.0452, 0.0562, 0.6373, 0.2287, 0.1104];
        let t = call(&[[0.9, 0.2, 0.4]], 0x31);
        assert!((0..3).all(|r| (0..4).all(|c| (t[c * 4 + r] - dll[r * 4 + c]).abs() < 1e-3)));
        // MatrixColorCorrect: contrast about 0.5 (2 doubles the distance from it).
        let cc = call(&[[2.0, 1.0, 1.0]], 0x2F);
        assert!((cc[0] * 0.6 + cc[12] - 0.7).abs() < 1e-5);
    }
}
