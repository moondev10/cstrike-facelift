//! A CS2 pixel shader drawing into a frame of display values (the game's, gamma-encoded) where
//! it gives linear light: its module as wgpu would read it, its first colour output's RGB then
//! raised to 1 / [`GAMMA`] (held at 0 and over) before it returns. The shader itself is CS2's,
//! unchanged up to its output.

use wgpu::naga;
use wgpu::naga::{Expression, Literal, MathFunction, Span, Statement, SwizzleComponent, TypeInner, VectorSize};

/// The display's gamma, as the CS2 world layer encodes its own light.
pub const GAMMA: f32 = 2.2;

/// `source` (SPIR-V or WGSL) parsed as wgpu parses it, its fragment colour output encoded.
pub fn encoded(source: &wgpu::ShaderSource) -> Result<naga::Module, String> {
    let mut module = match source {
        wgpu::ShaderSource::SpirV(words) => {
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            let options = naga::front::spv::Options { adjust_coordinate_space: false, strict_capabilities: true, block_ctx_dump_prefix: None };
            naga::front::spv::parse_u8_slice(&bytes, &options).map_err(|e| format!("SPIR-V: {e}"))?
        }
        wgpu::ShaderSource::Wgsl(code) => naga::front::wgsl::parse_str(code).map_err(|e| format!("WGSL: {e}"))?,
        _ => return Err("a shader neither SPIR-V nor WGSL".into()),
    };
    let vec4 = module.types.insert(naga::Type { name: None, inner: TypeInner::Vector { size: VectorSize::Quad, scalar: naga::Scalar::F32 } }, Span::UNDEFINED);
    let mut done = false;
    for ep in module.entry_points.iter_mut().filter(|e| e.stage == naga::ShaderStage::Fragment) {
        let Some(result) = &ep.function.result else { continue };
        // The colour: the result itself, or the struct member at location 0.
        let colour = match (&result.binding, &module.types[result.ty].inner) {
            (Some(naga::Binding::Location { location: 0, .. }), TypeInner::Vector { size: VectorSize::Quad, .. }) => Some(None),
            (None, TypeInner::Struct { members, .. }) => members.iter().position(|m| matches!(m.binding, Some(naga::Binding::Location { location: 0, .. }))).map(|k| Some((k, members.len(), result.ty))),
            _ => None,
        };
        let Some(colour) = colour else { continue };
        let body = std::mem::take(&mut ep.function.body);
        ep.function.body = rewrite(body, &mut ep.function.expressions, colour, vec4);
        done = true;
    }
    if done { Ok(module) } else { Err("no fragment colour output to encode".into()) }
}

/// `block` with each return's colour encoded first; `colour` says where the colour is in the
/// returned value (the value itself, or member `k` of a struct of `n` members of type `ty`).
fn rewrite(block: naga::Block, exprs: &mut naga::Arena<Expression>, colour: Option<(usize, usize, naga::Handle<naga::Type>)>, vec4: naga::Handle<naga::Type>) -> naga::Block {
    let mut out = naga::Block::with_capacity(block.len());
    for (stmt, span) in block.span_into_iter() {
        match stmt {
            Statement::Return { value: Some(v) } => {
                // The literals stand outside the emitted range.
                let zero = exprs.append(Expression::Literal(Literal::F32(0.0)), span);
                let power = exprs.append(Expression::Literal(Literal::F32(1.0 / GAMMA)), span);
                let first = exprs.append(Expression::Splat { size: VectorSize::Tri, value: zero }, span);
                let c = match colour {
                    None => v,
                    Some((k, _, _)) => exprs.append(Expression::AccessIndex { base: v, index: k as u32 }, span),
                };
                let rgb = exprs.append(Expression::Swizzle { size: VectorSize::Tri, vector: c, pattern: [SwizzleComponent::X, SwizzleComponent::Y, SwizzleComponent::Z, SwizzleComponent::W] }, span);
                let held = exprs.append(Expression::Math { fun: MathFunction::Max, arg: rgb, arg1: Some(first), arg2: None, arg3: None }, span);
                let exponent = exprs.append(Expression::Splat { size: VectorSize::Tri, value: power }, span);
                let encoded = exprs.append(Expression::Math { fun: MathFunction::Pow, arg: held, arg1: Some(exponent), arg2: None, arg3: None }, span);
                let alpha = exprs.append(Expression::AccessIndex { base: c, index: 3 }, span);
                let mut last = exprs.append(Expression::Compose { ty: vec4, components: vec![encoded, alpha] }, span);
                if let Some((k, n, ty)) = colour {
                    let mut members = Vec::with_capacity(n);
                    for i in 0..n {
                        members.push(if i == k { last } else { exprs.append(Expression::AccessIndex { base: v, index: i as u32 }, span) });
                    }
                    last = exprs.append(Expression::Compose { ty, components: members }, span);
                }
                out.push(Statement::Emit(naga::Range::new_from_bounds(first, last)), span);
                out.push(Statement::Return { value: Some(last) }, span);
            }
            Statement::Block(inner) => out.push(Statement::Block(rewrite(inner, exprs, colour, vec4)), span),
            Statement::If { condition, accept, reject } => {
                let (accept, reject) = (rewrite(accept, exprs, colour, vec4), rewrite(reject, exprs, colour, vec4));
                out.push(Statement::If { condition, accept, reject }, span);
            }
            other => out.push(other, span),
        }
    }
    out
}
