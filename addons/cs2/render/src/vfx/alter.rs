//! CS2's pixel shaders altered at an end, the shader itself CS2's, as wgpu would read it: one
//! with nothing to draw under a mask's empty pixels leaves them before it starts ([`masked`]);
//! one whose colour is not to show just as CS2 has it puts it through a power and a share
//! before it returns ([`toned`]).

use cs2_assets::spirv::{Binding, BindingKind, Member};
use wgpu::naga;
use wgpu::naga::{Expression, Handle, Literal, MathFunction, Span, Statement, SwizzleComponent, TypeInner, VectorSize};

/// Where a toned program's constants bind in its first set: past all of its own.
pub const TONE_BINDING: u32 = 900;

const XYZ: [SwizzleComponent; 4] = [SwizzleComponent::X, SwizzleComponent::Y, SwizzleComponent::Z, SwizzleComponent::W];

/// `source` (SPIR-V or WGSL) parsed as wgpu parses it.
fn parsed(source: &wgpu::ShaderSource) -> Result<naga::Module, String> {
    match source {
        wgpu::ShaderSource::SpirV(words) => {
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            let options = naga::front::spv::Options { adjust_coordinate_space: false, strict_capabilities: true, block_ctx_dump_prefix: None };
            naga::front::spv::parse_u8_slice(&bytes, &options).map_err(|e| format!("SPIR-V: {e}"))
        }
        wgpu::ShaderSource::Wgsl(code) => naga::front::wgsl::parse_str(code).map_err(|e| format!("WGSL: {e}")),
        _ => Err("a shader neither SPIR-V nor WGSL".into()),
    }
}

/// `source`'s fragment program leaving at once each pixel whose texel of the texture at
/// `group`, `binding` holds 0 in `component`.
pub fn masked(source: &wgpu::ShaderSource, (group, binding): (u32, u32), component: u32) -> Result<naga::Module, String> {
    let mut module = parsed(source)?;
    let at = Some(naga::ResourceBinding { group, binding });
    let mask = module.global_variables.iter().find(|(_, v)| v.binding == at).map(|(h, _)| h).ok_or("no mask to read")?;
    let program = &mut module.entry_points.iter_mut().find(|e| e.stage == naga::ShaderStage::Fragment).ok_or("no fragment program")?.function;
    let position = program.arguments.iter().position(|a| matches!(a.binding, Some(naga::Binding::BuiltIn(naga::BuiltIn::Position { .. })))).ok_or("no pixel position")?;
    let mut push = |e: Expression| program.expressions.append(e, Span::UNDEFINED);
    // What stands outside the emitted range first.
    let position = push(Expression::FunctionArgument(position as u32));
    let image = push(Expression::GlobalVariable(mask));
    let level = push(Expression::Literal(Literal::I32(0)));
    let zero = push(Expression::Literal(Literal::F32(0.0)));
    let xy = push(Expression::Swizzle { size: VectorSize::Bi, vector: position, pattern: XYZ });
    let coordinate = push(Expression::As { expr: xy, kind: naga::ScalarKind::Sint, convert: Some(4) });
    let texel = push(Expression::ImageLoad { image, coordinate, array_index: None, sample: None, level: Some(level) });
    let value = push(Expression::AccessIndex { base: texel, index: component });
    let condition = push(Expression::Binary { op: naga::BinaryOperator::Equal, left: value, right: zero });
    let mut leave = naga::Block::new();
    leave.push(Statement::Kill, Span::UNDEFINED);
    let mut body = naga::Block::with_capacity(program.body.len() + 2);
    body.push(Statement::Emit(naga::Range::new_from_bounds(xy, condition)), Span::UNDEFINED);
    body.push(Statement::If { condition, accept: leave, reject: naga::Block::new() }, Span::UNDEFINED);
    for (statement, span) in std::mem::take(&mut program.body).span_into_iter() {
        body.push(statement, span);
    }
    program.body = body;
    Ok(module)
}

/// What a toned program reads besides its own: four floats, the power its colour is raised to,
/// the share of all of it that is drawn, two spare.
pub fn tone_binding() -> Binding {
    let tone = Member { name: "tone".to_owned(), offset: 0, aligned: 0, float: true, components: 4, columns: 1 };
    Binding { set: 0, binding: TONE_BINDING, name: "tone".to_owned(), kind: BindingKind::Uniform { size: 16, members: vec![tone] } }
}

/// What a return of the program is rewritten with.
struct Tone {
    constants: Handle<naga::GlobalVariable>,
    vec4: Handle<naga::Type>,
    /// Where the colour is in the returned value: the value itself, or member `k` of a struct of
    /// `n` members of a type.
    colour: Option<(usize, usize, Handle<naga::Type>)>,
}

/// `source`'s fragment program with its first colour output's RGB (held at 0 and over) raised to
/// a power and all of that output scaled by a share, both [`tone_binding`]'s.
pub fn toned(source: &wgpu::ShaderSource) -> Result<naga::Module, String> {
    let mut module = parsed(source)?;
    let vec4 = module.types.insert(naga::Type { name: None, inner: TypeInner::Vector { size: VectorSize::Quad, scalar: naga::Scalar::F32 } }, Span::UNDEFINED);
    let binding = Some(naga::ResourceBinding { group: 0, binding: TONE_BINDING });
    let constants = naga::GlobalVariable { name: Some("tone".to_owned()), space: naga::AddressSpace::Uniform, binding, ty: vec4, init: None, memory_decorations: naga::MemoryDecorations::empty() };
    let constants = module.global_variables.append(constants, Span::UNDEFINED);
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
        ep.function.body = rewrite(body, &mut ep.function.expressions, &Tone { constants, vec4, colour });
        done = true;
    }
    if done { Ok(module) } else { Err("no fragment colour output to tone".into()) }
}

/// `block` with each return's colour put through `tone` first.
fn rewrite(block: naga::Block, exprs: &mut naga::Arena<Expression>, tone: &Tone) -> naga::Block {
    let mut out = naga::Block::with_capacity(block.len());
    for (stmt, span) in block.span_into_iter() {
        match stmt {
            Statement::Return { value: Some(v) } => {
                let mut push = |e: Expression| exprs.append(e, span);
                // The literal and the variable stand outside the emitted range.
                let zero = push(Expression::Literal(Literal::F32(0.0)));
                let pointer = push(Expression::GlobalVariable(tone.constants));
                let constants = push(Expression::Load { pointer });
                let power = push(Expression::AccessIndex { base: constants, index: 0 });
                let share = push(Expression::AccessIndex { base: constants, index: 1 });
                let colour = match tone.colour {
                    None => v,
                    Some((k, ..)) => push(Expression::AccessIndex { base: v, index: k as u32 }),
                };
                let rgb = push(Expression::Swizzle { size: VectorSize::Tri, vector: colour, pattern: XYZ });
                let none = push(Expression::Splat { size: VectorSize::Tri, value: zero });
                let held = push(Expression::Math { fun: MathFunction::Max, arg: rgb, arg1: Some(none), arg2: None, arg3: None });
                let powers = push(Expression::Splat { size: VectorSize::Tri, value: power });
                let raised = push(Expression::Math { fun: MathFunction::Pow, arg: held, arg1: Some(powers), arg2: None, arg3: None });
                let alpha = push(Expression::AccessIndex { base: colour, index: 3 });
                let whole = push(Expression::Compose { ty: tone.vec4, components: vec![raised, alpha] });
                let mut last = push(Expression::Binary { op: naga::BinaryOperator::Multiply, left: whole, right: share });
                if let Some((k, n, ty)) = tone.colour {
                    let components = (0..n).map(|i| if i == k { last } else { push(Expression::AccessIndex { base: v, index: i as u32 }) }).collect();
                    last = push(Expression::Compose { ty, components });
                }
                out.push(Statement::Emit(naga::Range::new_from_bounds(constants, last)), span);
                out.push(Statement::Return { value: Some(last) }, span);
            }
            Statement::Block(inner) => out.push(Statement::Block(rewrite(inner, exprs, tone)), span),
            Statement::If { condition, accept, reject } => {
                let (accept, reject) = (rewrite(accept, exprs, tone), rewrite(reject, exprs, tone));
                out.push(Statement::If { condition, accept, reject }, span);
            }
            other => out.push(other, span),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid(module: &naga::Module) -> Result<(), String> {
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(module).map(drop).map_err(|e| format!("{e:?}"))
    }

    #[test]
    fn a_toned_program_is_a_valid_one_whatever_it_returns() {
        let bare = "@fragment fn main(@location(0) c: vec4<f32>) -> @location(0) vec4<f32> { if c.a == 0.0 { return vec4(0.0); } return c; }";
        let within = "struct Out { @builtin(frag_depth) depth: f32, @location(0) colour: vec4<f32> } @fragment fn main(@location(0) c: vec4<f32>) -> Out { return Out(0.5, c); }";
        for code in [bare, within] {
            let module = toned(&wgpu::ShaderSource::Wgsl(code.into())).expect("toned");
            assert_eq!(valid(&module), Ok(()), "{code}");
            assert!(module.global_variables.iter().any(|(_, v)| v.binding == Some(naga::ResourceBinding { group: 0, binding: TONE_BINDING })), "it reads the tone");
        }
        assert!(toned(&wgpu::ShaderSource::Wgsl("@fragment fn main() {}".into())).is_err(), "nothing to tone");
    }
}
