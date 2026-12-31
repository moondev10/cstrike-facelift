//! What a SPIR-V module binds and reads: its descriptor bindings (uniform buffers with their
//! members' offsets, textures, samplers) and its stage inputs, with the names the module
//! carries (`OpName`, `OpMemberName`; CS2 strips them). CS2's uniform blocks are laid out
//! tightly (a `float4` at byte 40); [`align_uniforms`] moves every member to its own 16-byte
//! slot, which every backend takes.

use std::collections::HashMap;

use crate::error::{Result, malformed};

const WHAT: &str = "SPIR-V";
const MAGIC: u32 = 0x0723_0203;

#[derive(Debug, Clone, PartialEq)]
pub struct Reflection {
    pub bindings: Vec<Binding>,
    pub inputs: Vec<Input>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub set: u32,
    pub binding: u32,
    /// The variable's name (`g_tColor`, `_Globals_`).
    pub name: String,
    pub kind: BindingKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BindingKind {
    /// A uniform buffer: its size in the aligned layout (16 bytes per member) and members.
    Uniform { size: u32, members: Vec<Member> },
    /// A sampled image: SPIR-V `Dim` (1 2D, 2 3D, 3 cube), whether it is an array, whether it
    /// is a depth image (read by comparison), and whether it is multisampled.
    Texture { dim: u32, arrayed: bool, depth: bool, multisampled: bool },
    /// A sampler: whether a sample through it compares depth (`Dref`), and the images (set,
    /// binding) sampled through it.
    Sampler { comparison: bool, images: Vec<(u32, u32)> },
    /// A storage buffer (read as the module lays it out).
    Storage,
    /// A storage image: SPIR-V `Dim`, its `ImageFormat` (2 Rgba16f …), and whether the module
    /// only writes it (`NonReadable`).
    StorageTexture { dim: u32, format: u32, write_only: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub name: String,
    /// The member's offset as compiled, and in the aligned layout.
    pub offset: u32,
    pub aligned: u32,
    /// Floats, else 32-bit integers; how many (a matrix's per column), and the columns (1 for
    /// a vector), each 16 bytes apart.
    pub float: bool,
    pub components: u32,
    pub columns: u32,
}

/// A stage input (not a built-in).
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub location: u32,
    pub name: String,
    pub components: u32,
}

#[derive(Debug, Clone, Copy)]
enum Type {
    Scalar { float: bool },
    Vector { float: bool, count: u32 },
    Matrix { float: bool, count: u32, columns: u32 },
    Image { dim: u32, arrayed: bool, depth: bool, multisampled: bool, storage: bool, format: u32 },
    Sampler,
    SampledImage(u32),
    Struct,
    Pointer(u32),
    Other,
}

impl Type {
    /// Scalar kind and component count of a number type.
    fn number(self) -> Option<(bool, u32)> {
        match self {
            Type::Scalar { float } => Some((float, 1)),
            Type::Vector { float, count } | Type::Matrix { float, count, .. } => Some((float, count)),
            _ => None,
        }
    }

    /// Bytes the type takes in the aligned layout: a 16-byte slot, a matrix one per column.
    fn slots(self) -> u32 {
        match self {
            Type::Matrix { columns, .. } => 16 * columns,
            _ => 16,
        }
    }
}

pub fn reflect(module: &[u8]) -> Result<Reflection> {
    Ok(scan(module)?.0)
}

/// The module with its uniform blocks' members moved to the aligned layout
/// ([`Member::aligned`]) and its non-square row-major matrices made column-major
/// ([`retype_row_major`]), its samplers split ([`split_comparison_samplers`]), its base
/// instance zero ([`zero_base_instance`]), its loop exits hoisted ([`hoist_loop_exits`]) and
/// its early fragment tests dropped ([`drop_early_fragment_tests`]) for naga, and its
/// reflection.
pub fn align_uniforms(module: &[u8]) -> Result<(Vec<u8>, Reflection)> {
    let words: Vec<u32> = module.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let words = drop_early_fragment_tests(&words);
    let split: Vec<u8> = nan_bits(&hoist_loop_exits(&zero_base_instance(&split_depth_samplers(&split_comparison_samplers(&words))))).iter().flat_map(|w| w.to_le_bytes()).collect();
    let (reflection, mut words, moves) = scan(&split)?;
    for (at, offset) in moves {
        if let Some(w) = words.get_mut(at) {
            *w = offset;
        }
    }
    Ok((retype_row_major(&words).iter().flat_map(|w| w.to_le_bytes()).collect(), reflection))
}

/// `words` without `OpExecutionMode EarlyFragmentTests`. The programs that ask for it
/// (`smoke_volume`) neither test nor write depth in their passes, so it changes nothing they
/// compute; through naga and wgpu's Vulkan backend `smoke_volume` with it drew nothing at all
/// (every fragment dropped, observed with the same program without it drawing its smokes).
pub fn drop_early_fragment_tests(words: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(words.len());
    out.extend_from_slice(words.get(..5).unwrap_or(words));
    let mut at = 5;
    while at < words.len() {
        let n = (words[at] >> 16) as usize;
        let Some(i) = words.get(at..at + n).filter(|_| n > 0) else { return words.to_vec() };
        if !(i[0] & 0xFFFF == 16 && i.get(2) == Some(&9)) {
            out.extend_from_slice(i);
        }
        at += n;
    }
    out
}

/// `words` with the base instance (`BuiltIn BaseInstance`, behind the `DrawParameters`
/// capability naga does not take) read as 0: every draw here starts at instance 0
/// (`smoke_volume_mask`'s boxes, instance less base: the smoke's index).
pub fn zero_base_instance(words: &[u32]) -> Vec<u32> {
    let Some(header) = words.get(..5) else { return words.to_vec() };
    let mut ins: Vec<Vec<u32>> = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let n = (words[at] >> 16) as usize;
        let Some(i) = words.get(at..at + n).filter(|_| n > 0) else { return words.to_vec() };
        ins.push(i.to_vec());
        at += n;
    }
    let op = |i: &[u32]| i[0] & 0xFFFF;
    // OpDecorate %var BuiltIn BaseInstance (4425).
    let Some(var) = ins.iter().find(|i| op(i) == 71 && i.get(2) == Some(&11) && i.get(3) == Some(&4425)).map(|i| i[1]) else { return words.to_vec() };
    // The loads' type: an integer; a zero of it.
    let Some(ty) = ins.iter().find(|i| op(i) == 61 && i[3] == var).map(|i| i[1]) else { return words.to_vec() };
    let mut bound = header[3];
    let zero = match ins.iter().find(|i| op(i) == 43 && i[1] == ty && i.get(3) == Some(&0)) {
        Some(c) => c[2],
        None => {
            bound += 1;
            bound - 1
        }
    };
    let mut out: Vec<Vec<u32>> = Vec::new();
    let mut declared = ins.iter().any(|i| op(i) == 43 && i[2] == zero);
    for i in ins {
        match op(&i) {
            // The capability and its extension.
            17 if i[1] == 4427 => {}
            10 if String::from_utf8_lossy(&i[1..].iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()).starts_with("SPV_KHR_shader_draw_parameters") => {}
            // Its names, decorations and declaration gone; the zero declared after its type.
            5 | 71 if i[1] == var => {}
            59 if i[2] == var => {}
            21 if i[1] == ty && !declared => {
                out.push(i);
                out.push(vec![(4 << 16) | 43, ty, zero, 0]);
                declared = true;
            }
            15 => {
                let mut e: Vec<u32> = i.clone();
                // The interface after the name (a nul-terminated string from word 3).
                let name_end = 3 + i[3..].iter().position(|w| w.to_le_bytes().contains(&0)).unwrap_or(0) + 1;
                e.truncate(name_end.min(i.len()));
                e.extend(i[name_end.min(i.len())..].iter().filter(|&&w| w != var));
                e[0] = ((e.len() as u32) << 16) | 15;
                out.push(e);
            }
            // Each load of it the zero.
            61 if i[3] == var => out.push(vec![(4 << 16) | 83, i[1], i[2], zero]),
            _ => out.push(i),
        }
    }
    let mut result = header.to_vec();
    result[3] = bound;
    result.extend(out.into_iter().flatten());
    result
}

/// `words` with each `OpIsNan` (`cs_compress_bc7`'s, of an axis it could not normalize) a test
/// of the numbers' bits: WGSL has no such function, and a number compared with itself is what a
/// compiler may take for always equal.
pub fn nan_bits(words: &[u32]) -> Vec<u32> {
    let Some(header) = words.get(..5) else { return words.to_vec() };
    let mut ins: Vec<&[u32]> = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let n = (words[at] >> 16) as usize;
        let Some(i) = words.get(at..at + n).filter(|_| n > 0) else { return words.to_vec() };
        ins.push(i);
        at += n;
    }
    let op = |i: &[u32]| i[0] & 0xFFFF;
    // Each test's width: its result's, a vector of booleans or one.
    let width = |ty: u32| ins.iter().find(|i| op(i) == 23 && i[1] == ty).map_or(1, |i| i[3]);
    let mut widths: Vec<u32> = ins.iter().filter(|i| op(i) == 156).map(|i| width(i[1])).collect();
    widths.sort_unstable();
    widths.dedup();
    if widths.is_empty() {
        return words.to_vec();
    }
    let mut bound = header[3];
    let mut id = || {
        bound += 1;
        bound - 1
    };
    // The 32-bit unsigned type and its vectors, the module's own where it has them, and in each
    // width the bits but the sign and an infinity's.
    let mut declared: Vec<u32> = Vec::new();
    let uint = ins.iter().find(|i| op(i) == 21 && i[2] == 32 && i[3] == 0).map_or_else(
        || {
            let t = id();
            declared.extend([(4 << 16) | 21, t, 32, 0]);
            t
        },
        |i| i[1],
    );
    let scalars = [0x7FFF_FFFF, 0x7F80_0000].map(|bits| {
        let c = id();
        declared.extend([(4 << 16) | 43, uint, c, bits]);
        c
    });
    let by_width: HashMap<u32, (u32, [u32; 2])> = widths
        .iter()
        .map(|&n| {
            if n == 1 {
                return (n, (uint, scalars));
            }
            let vector = ins.iter().find(|i| op(i) == 23 && i[2] == uint && i[3] == n).map_or_else(
                || {
                    let t = id();
                    declared.extend([(4 << 16) | 23, t, uint, n]);
                    t
                },
                |i| i[1],
            );
            let filled = scalars.map(|c| {
                let v = id();
                declared.extend([((3 + n) << 16) | 44, vector, v]);
                declared.extend(std::iter::repeat_n(c, n as usize));
                v
            });
            (n, (vector, filled))
        })
        .collect();
    let mut out = header.to_vec();
    for i in &ins {
        // (Before the first function: after every type.)
        if op(i) == 54 {
            out.append(&mut declared);
        }
        if op(i) != 156 {
            out.extend_from_slice(i);
            continue;
        }
        let (unsigned, [sign_off, infinity]) = by_width[&width(i[1])];
        let (bits, magnitude) = (id(), id());
        // OpBitcast, OpBitwiseAnd, OpUGreaterThan.
        out.extend([(4 << 16) | 124, unsigned, bits, i[3]]);
        out.extend([(5 << 16) | 199, unsigned, magnitude, bits, sign_off]);
        out.extend([(5 << 16) | 172, i[1], i[2], magnitude, infinity]);
    }
    out[3] = bound;
    out
}

/// `words` with each branch out of a loop from inside a switch construct nested in it (DXC's
/// `switch 0 { default: }` blocks) taken through the switch's end instead: there a new
/// selection branches to the loop's merge if the switch was left that way (a phi of the
/// edges), the loop merge's phis fed through it. naga reads such a branch as a `break` and
/// WGSL's `break` leaves the switch only: the loop would go on (CS2's smoke programs spin
/// forever). Innermost switches first, until none is left.
pub fn hoist_loop_exits(words: &[u32]) -> Vec<u32> {
    let mut words = words.to_vec();
    // Each round lifts a switch's exits one switch out; the programs nest a few deep.
    for _ in 0..256 {
        match hoist_one(&words) {
            Some(w) => words = w,
            None => break,
        }
    }
    words
}

/// A function's basic block: its label and its instructions after the label, the terminator
/// last.
struct CfgBlock {
    label: u32,
    body: Vec<Vec<u32>>,
}

impl CfgBlock {
    fn terminator(&self) -> Option<&Vec<u32>> {
        self.body.last()
    }

    fn successors(&self) -> Vec<u32> {
        let Some(t) = self.terminator() else { return Vec::new() };
        match t[0] & 0xFFFF {
            249 => vec![t[1]],
            250 => vec![t[2], t[3]],
            // The default, then (literal, label) pairs (32-bit selectors).
            251 => std::iter::once(t[2]).chain(t[3..].chunks(2).filter_map(|p| p.get(1).copied())).collect(),
            _ => Vec::new(),
        }
    }

    /// Its merge instruction's (merge, continue) if it heads a construct, and whether it is a
    /// loop's.
    fn merge(&self) -> Option<(u32, bool)> {
        self.body.iter().rev().nth(1).and_then(|m| match m[0] & 0xFFFF {
            246 => Some((m[1], true)),
            247 => Some((m[1], false)),
            _ => None,
        })
    }

    fn retarget(&mut self, from: u32, to: u32) {
        let Some(t) = self.body.last_mut() else { return };
        let targets: Vec<usize> = match t[0] & 0xFFFF {
            249 => vec![1],
            250 => vec![2, 3],
            251 => std::iter::once(2).chain((4..t.len()).step_by(2)).collect(),
            _ => Vec::new(),
        };
        for at in targets {
            if t[at] == from {
                t[at] = to;
            }
        }
    }
}

/// Immediate dominators (block indices; the entry its own) of `blocks`, entry first.
fn dominators(blocks: &[CfgBlock], index: &HashMap<u32, usize>) -> Vec<usize> {
    let n = blocks.len();
    let succ: Vec<Vec<usize>> = blocks.iter().map(|b| b.successors().iter().filter_map(|l| index.get(l).copied()).collect()).collect();
    // Reverse postorder.
    let (mut order, mut seen, mut stack) = (Vec::with_capacity(n), vec![false; n], vec![(0usize, 0usize)]);
    seen[0] = true;
    while let Some((b, k)) = stack.pop() {
        if let Some(&s) = succ[b].get(k) {
            stack.push((b, k + 1));
            if !seen[s] {
                seen[s] = true;
                stack.push((s, 0));
            }
        } else {
            order.push(b);
        }
    }
    order.reverse();
    let mut rank = vec![usize::MAX; n];
    for (r, &b) in order.iter().enumerate() {
        rank[b] = r;
    }
    let mut pred: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (b, s) in succ.iter().enumerate() {
        for &t in s {
            pred[t].push(b);
        }
    }
    let mut idom = vec![usize::MAX; n];
    idom[0] = 0;
    let mut changed = true;
    while changed {
        changed = false;
        for &b in order.iter().skip(1) {
            let mut new = usize::MAX;
            for &p in pred[b].iter().filter(|&&p| idom[p] != usize::MAX) {
                new = if new == usize::MAX {
                    p
                } else {
                    let (mut x, mut y) = (p, new);
                    while x != y {
                        while rank[x] > rank[y] {
                            x = idom[x];
                        }
                        while rank[y] > rank[x] {
                            y = idom[y];
                        }
                    }
                    x
                };
            }
            if new != usize::MAX && idom[b] != new {
                idom[b] = new;
                changed = true;
            }
        }
    }
    idom
}

/// One switch's loop exits hoisted (see [`hoist_loop_exits`]), if any is left.
fn hoist_one(words: &[u32]) -> Option<Vec<u32>> {
    let header = words.get(..5)?;
    let mut ins: Vec<Vec<u32>> = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let n = (words[at] >> 16) as usize;
        ins.push(words.get(at..at + n).filter(|_| n > 0)?.to_vec());
        at += n;
    }
    let op = |i: &[u32]| i[0] & 0xFFFF;
    let first_function = ins.iter().position(|i| op(i) == 54)?;
    // Each function: its start (OpFunction and parameters), its blocks, its end.
    let mut functions: Vec<(Vec<Vec<u32>>, Vec<CfgBlock>)> = Vec::new();
    for i in &ins[first_function..] {
        match op(i) {
            54 => functions.push((vec![i.clone()], Vec::new())),
            248 => functions.last_mut()?.1.push(CfgBlock { label: i[1], body: Vec::new() }),
            56 => {}
            _ => match functions.last_mut()? {
                (_, blocks) if !blocks.is_empty() => blocks.last_mut()?.body.push(i.clone()),
                (start, _) => start.push(i.clone()),
            },
        }
    }
    let mut preamble: Vec<Vec<u32>> = ins[..first_function].to_vec();
    let mut bound = header[3];
    let mut done = false;
    'functions: for (_, blocks) in functions.iter_mut() {
        if blocks.is_empty() {
            continue;
        }
        let index: HashMap<u32, usize> = blocks.iter().enumerate().map(|(k, b)| (b.label, k)).collect();
        let idom = dominators(blocks, &index);
        let dominates = |a: usize, mut b: usize| loop {
            if a == b {
                return true;
            }
            if idom[b] == b || idom[b] == usize::MAX {
                return false;
            }
            b = idom[b];
        };
        // A block in a construct: dominated by its header, not by its merge, and laid out
        // between them (DXC's order; the new blocks go just before the merges they replace):
        // past a nested loop's merge, a block that only the loop's exits reach stays outside
        // the switches inside the loop that it is dominated by.
        let inside = |head: usize, merge: Option<usize>, b: usize| head <= b && dominates(head, b) && merge.is_none_or(|m| b < m && !dominates(m, b));
        // Exits of a loop from inside a switch nested in it: the innermost such switch, its
        // blocks, the exits and the switch's own breaks (none of them both).
        let candidate = (|| {
            for (hl, l) in blocks.iter().enumerate() {
                let Some((lm_label, true)) = l.merge() else { continue };
                let Some(&lm) = index.get(&lm_label) else { continue };
                for (b, block) in blocks.iter().enumerate() {
                    if b == hl || !block.successors().contains(&lm_label) || !inside(hl, Some(lm), b) {
                        continue;
                    }
                    let switches = blocks.iter().enumerate().filter(|(hs, s)| {
                        *hs != hl && s.terminator().is_some_and(|t| op(t) == 251) && matches!(s.merge(), Some((_, false))) && inside(hl, Some(lm), *hs) && inside(*hs, s.merge().and_then(|(m, _)| index.get(&m).copied()), b)
                    });
                    let Some(hs) = switches.map(|(hs, _)| hs).fold(None::<usize>, |best, hs| match best {
                        Some(h) if dominates(hs, h) => best,
                        _ => Some(hs),
                    }) else {
                        continue;
                    };
                    let Some((ms_label, _)) = blocks[hs].merge() else { continue };
                    let Some(&ms) = index.get(&ms_label) else { continue };
                    // The switch's blocks (none past the loop's end), its exits; every block
                    // reaching its end (the new block takes them all).
                    let in_s: Vec<usize> = (0..blocks.len()).filter(|&b| inside(hs, Some(ms), b) && !dominates(lm, b)).collect();
                    let exits: Vec<usize> = in_s.iter().copied().filter(|&b| blocks[b].successors().contains(&lm_label)).collect();
                    let breaks: Vec<usize> = (0..blocks.len()).filter(|&b| blocks[b].successors().contains(&ms_label)).collect();
                    if exits.iter().any(|e| breaks.contains(e)) {
                        continue;
                    }
                    return Some((lm_label, lm, hs, ms_label, ms, exits, breaks));
                }
            }
            None
        })();
        {
            let Some((lm_label, lm, hs, ms_label, ms, exits, breaks)) = candidate else { continue };
            // Ids: the new block, the flag, carried values, undefs, bool and its constants.
            let mut fresh = || {
                bound += 1;
                bound - 1
            };
            let find = |o: u32, ty: Option<u32>| preamble.iter().find(|i| op(i) == o && ty.is_none_or(|t| i[1] == t)).map(|i| if o == 20 { i[1] } else { i[2] });
            let bool_ty = match find(20, None) {
                Some(t) => t,
                None => {
                    let t = fresh();
                    preamble.push(vec![(2 << 16) | 20, t]);
                    t
                }
            };
            let constant = |o: u32, preamble: &mut Vec<Vec<u32>>, fresh: &mut dyn FnMut() -> u32| match preamble.iter().find(|i| op(i) == o && i[1] == bool_ty) {
                Some(i) => i[2],
                None => {
                    let c = fresh();
                    preamble.push(vec![(3 << 16) | o, bool_ty, c]);
                    c
                }
            };
            let yes = constant(41, &mut preamble, &mut fresh);
            let no = constant(42, &mut preamble, &mut fresh);
            let mut undefs: HashMap<u32, u32> = HashMap::new();
            let mut undef = |ty: u32, preamble: &mut Vec<Vec<u32>>, fresh: &mut dyn FnMut() -> u32| {
                *undefs.entry(ty).or_insert_with(|| {
                    let u = fresh();
                    preamble.push(vec![(3 << 16) | 1, ty, u]);
                    u
                })
            };
            let new_label = fresh();
            let flag = fresh();
            let exit_labels: Vec<u32> = exits.iter().map(|&e| blocks[e].label).collect();
            let break_labels: Vec<u32> = breaks.iter().map(|&b| blocks[b].label).collect();
            let mut body: Vec<Vec<u32>> = Vec::new();
            // The switch end's phis move up, the exits giving undefined values.
            let phis: Vec<Vec<u32>> = blocks[ms].body.iter().take_while(|i| op(i) == 245).cloned().collect();
            for mut p in phis.iter().cloned() {
                let u = undef(p[1], &mut preamble, &mut fresh);
                for &e in &exit_labels {
                    p.extend([u, e]);
                }
                p[0] = ((p.len() as u32) << 16) | 245;
                body.push(p);
            }
            let mut f = vec![0, bool_ty, flag];
            for &e in &exit_labels {
                f.extend([yes, e]);
            }
            for &b in &break_labels {
                f.extend([no, b]);
            }
            f[0] = ((f.len() as u32) << 16) | 245;
            body.push(f);
            // The loop merge's values from the exits, carried through.
            let mut lm_phis: Vec<Vec<u32>> = Vec::new();
            for q in blocks[lm].body.iter().take_while(|i| op(i) == 245) {
                let carried = fresh();
                let u = undef(q[1], &mut preamble, &mut fresh);
                let mut c = vec![0, q[1], carried];
                let mut kept = vec![q[0], q[1], q[2]];
                for pair in q[3..].chunks(2) {
                    if exit_labels.contains(&pair[1]) {
                        c.extend([pair[0], pair[1]]);
                    } else {
                        kept.extend_from_slice(pair);
                    }
                }
                for &b in &break_labels {
                    c.extend([u, b]);
                }
                c[0] = ((c.len() as u32) << 16) | 245;
                kept.extend([carried, new_label]);
                kept[0] = ((kept.len() as u32) << 16) | 245;
                body.push(c);
                lm_phis.push(kept);
            }
            body.push(vec![(3 << 16) | 247, ms_label, 0]);
            body.push(vec![(4 << 16) | 250, flag, lm_label, ms_label]);
            // Rewire: the switch ends at the new block, the exits go there.
            for &b in &breaks {
                blocks[b].retarget(ms_label, new_label);
            }
            for &b in &exits {
                blocks[b].retarget(lm_label, new_label);
            }
            if let Some(m) = blocks[hs].body.iter_mut().rev().nth(1) {
                m[1] = new_label;
            }
            let n_phis = phis.len();
            blocks[ms].body.drain(..n_phis);
            let n_lm = lm_phis.len();
            blocks[lm].body.splice(..n_lm, lm_phis);
            blocks.insert(ms, CfgBlock { label: new_label, body });
            // (The function's blocks changed: one switch a round.)
            done = true;
            break 'functions;
        }
    }
    if !done {
        return None;
    }
    let mut out = header.to_vec();
    out[3] = bound;
    out.extend(preamble.into_iter().flatten());
    for (start, blocks) in functions {
        out.extend(start.into_iter().flatten());
        for b in blocks {
            out.extend([(2 << 16) | 248, b.label]);
            out.extend(b.body.into_iter().flatten());
        }
        out.push((1 << 16) | 56);
    }
    Some(out)
}

/// Where a sampler split off for its comparing samples is bound: its own binding plus this.
pub const COMPARISON_SPLIT: u32 = 500;
/// Where a sampler split off for its plain samples of depth textures is bound: its own binding
/// plus this.
pub const DEPTH_SPLIT: u32 = 250;

/// The binding of the resource a split one (see [`split_comparison_samplers`],
/// [`split_depth_samplers`]) stands for.
pub fn unsplit(binding: u32) -> u32 {
    if binding >= COMPARISON_SPLIT {
        binding - COMPARISON_SPLIT
    } else if binding >= DEPTH_SPLIT {
        binding - DEPTH_SPLIT
    } else {
        binding
    }
}

/// `words` with each sampler that samples plainly both depth textures (those
/// [`split_comparison_samplers`] split: read as numbers, so only by a non-filtering sampler)
/// and others given a twin for the depth textures' samples (bound at its binding +
/// [`DEPTH_SPLIT`]): the others keep their filtering (`smoke_volume`'s fluid atlas shares its
/// sampler with the shadow depth's plain reads).
pub fn split_depth_samplers(words: &[u32]) -> Vec<u32> {
    let Some(header) = words.get(..5) else { return words.to_vec() };
    let mut ins: Vec<Vec<u32>> = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let n = (words[at] >> 16) as usize;
        let Some(i) = words.get(at..at + n).filter(|_| n > 0) else { return words.to_vec() };
        ins.push(i.to_vec());
        at += n;
    }
    let op = |i: &[u32]| i[0] & 0xFFFF;
    // Bindings (set, binding) by variable; the depth images: those with a comparing twin.
    let mut sets: HashMap<u32, u32> = HashMap::new();
    let mut bindings: HashMap<u32, u32> = HashMap::new();
    for i in ins.iter().filter(|i| op(i) == 71 && i.len() >= 4) {
        match i[2] {
            34 => drop(sets.insert(i[1], i[3])),
            33 => drop(bindings.insert(i[1], i[3])),
            _ => {}
        }
    }
    let place = |v: u32| Some((*sets.get(&v)?, *bindings.get(&v)?));
    let places: Vec<(u32, u32)> = bindings.keys().filter_map(|&v| place(v)).collect();
    let depth: Vec<u32> = bindings.keys().copied().filter(|&v| place(v).is_some_and(|(s, b)| b < COMPARISON_SPLIT && places.contains(&(s, b + COMPARISON_SPLIT)))).collect();
    if depth.is_empty() {
        return words.to_vec();
    }
    let mut loads: HashMap<u32, u32> = HashMap::new();
    let mut sampled: Vec<(u32, u32, u32)> = Vec::new();
    for i in &ins {
        match op(i) {
            61 => drop(loads.insert(i[2], i[3])),
            86 => sampled.push((i[2], i[3], i[4])),
            _ => {}
        }
    }
    // Each sampler load's images: depth ones, others.
    let mut uses: HashMap<u32, (bool, bool)> = HashMap::new();
    for &(_, image, sampler) in &sampled {
        let Some(&var) = loads.get(&image) else { continue };
        let e = uses.entry(sampler).or_default();
        if depth.contains(&var) {
            e.0 = true;
        } else {
            e.1 = true;
        }
    }
    let mut by_var: HashMap<u32, (bool, bool)> = HashMap::new();
    for (load, (d, o)) in &uses {
        let Some(&var) = loads.get(load) else { continue };
        let e = by_var.entry(var).or_default();
        e.0 |= *d;
        e.1 |= *o;
    }
    let mut bound = header[3];
    let mut split: Vec<u32> = by_var.iter().filter(|(_, (d, o))| *d && *o).map(|(v, _)| *v).collect();
    split.sort_unstable();
    let mut twins: HashMap<u32, u32> = HashMap::new();
    for var in split {
        twins.insert(var, bound);
        bound += 1;
    }
    if twins.is_empty() {
        return words.to_vec();
    }
    let mut out: Vec<Vec<u32>> = Vec::new();
    for i in ins {
        match op(&i) {
            // Loads sampling only depth images read the twin.
            61 if twins.contains_key(&i[3]) && uses.get(&i[2]).is_some_and(|&(d, o)| d && !o) => {
                let mut i = i;
                i[3] = twins[&i[3]];
                out.push(i);
            }
            71 if twins.contains_key(&i[1]) && (i[2] == 33 || i[2] == 34) => {
                let twin = vec![(4 << 16) | 71, twins[&i[1]], i[2], if i[2] == 33 { i[3] + DEPTH_SPLIT } else { i[3] }];
                out.push(i);
                out.push(twin);
            }
            59 if twins.contains_key(&i[2]) => {
                let twin = vec![i[0], i[1], twins[&i[2]], i[3]];
                out.push(i);
                out.push(twin);
            }
            15 if header[1] >= 0x0001_0400 => {
                let mut i = i;
                let mut extra: Vec<u32> = twins.iter().filter(|(v, _)| i[3..].contains(v)).map(|(_, t)| *t).collect();
                extra.sort_unstable();
                i.extend(extra);
                i[0] = ((i.len() as u32) << 16) | 15;
                out.push(i);
            }
            _ => out.push(i),
        }
    }
    let mut result = header.to_vec();
    result[3] = bound;
    result.extend(out.into_iter().flatten());
    result
}

/// `words` with each sampler variable that both compares depth (`Dref`) and samples plainly
/// given a twin for the comparing samples (bound at its binding + [`COMPARISON_SPLIT`]): naga
/// takes a sampler one way only, CS2's programs use some both ways. Loads feeding both kinds
/// stay with the original.
pub fn split_comparison_samplers(words: &[u32]) -> Vec<u32> {
    let Some(header) = words.get(..5) else { return words.to_vec() };
    let mut ins: Vec<Vec<u32>> = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let n = (words[at] >> 16) as usize;
        let Some(i) = words.get(at..at + n).filter(|_| n > 0) else { return words.to_vec() };
        ins.push(i.to_vec());
        at += n;
    }
    let op = |i: &[u32]| i[0] & 0xFFFF;
    let mut loads: HashMap<u32, u32> = HashMap::new();
    // A sampled image's sampler load and image load.
    let mut sampled: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut handles: HashMap<u32, u32> = HashMap::new();
    let mut handle_types: Vec<u32> = Vec::new();
    let mut pointers: HashMap<u32, u32> = HashMap::new();
    for i in &ins {
        match op(i) {
            25 | 26 => handle_types.push(i[1]),
            32 => drop(pointers.insert(i[1], i[3])),
            59 if pointers.get(&i[1]).is_some_and(|t| handle_types.contains(t)) => drop(handles.insert(i[2], i[1])),
            61 => drop(loads.insert(i[2], i[3])),
            86 => drop(sampled.insert(i[2], (i[4], i[3]))),
            _ => {}
        }
    }
    // Each sampler and image load's uses: comparing, plain.
    let mut uses: HashMap<u32, (bool, bool)> = HashMap::new();
    for i in &ins {
        let o = op(i);
        if !((87..=98).contains(&o) || o == 100) || i.len() < 4 {
            continue;
        }
        let Some(&(sampler, image)) = sampled.get(&i[3]) else { continue };
        for load in [sampler, image] {
            let e = uses.entry(load).or_default();
            if matches!(o, 89..=92 | 97) {
                e.0 = true;
            } else {
                e.1 = true;
            }
        }
    }
    let mut by_var: HashMap<u32, (bool, bool)> = HashMap::new();
    for (load, (c, p)) in &uses {
        let Some(var) = loads.get(load).filter(|v| handles.contains_key(v)) else { continue };
        let e = by_var.entry(*var).or_default();
        e.0 |= *c;
        e.1 |= *p;
    }
    let mut bound = header[3];
    let mut twins: HashMap<u32, u32> = HashMap::new();
    let mut split: Vec<u32> = by_var.iter().filter(|(_, (c, p))| *c && *p).map(|(v, _)| *v).collect();
    split.sort_unstable();
    for var in split {
        twins.insert(var, bound);
        bound += 1;
    }
    if twins.is_empty() {
        return words.to_vec();
    }
    let mut out: Vec<Vec<u32>> = Vec::new();
    for i in ins {
        match op(&i) {
            // Comparing-only loads read the twin.
            61 if twins.contains_key(&i[3]) && uses.get(&i[2]).is_some_and(|&(c, p)| c && !p) => {
                let mut i = i;
                i[3] = twins[&i[3]];
                out.push(i);
            }
            // The twin's set and binding.
            71 if twins.contains_key(&i[1]) && (i[2] == 33 || i[2] == 34) => {
                let twin = vec![(4 << 16) | 71, twins[&i[1]], i[2], if i[2] == 33 { i[3] + COMPARISON_SPLIT } else { i[3] }];
                out.push(i);
                out.push(twin);
            }
            // The twin declared beside it.
            59 if twins.contains_key(&i[2]) => {
                let twin = vec![i[0], i[1], twins[&i[2]], i[3]];
                out.push(i);
                out.push(twin);
            }
            // Entry points list every global they use (SPIR-V 1.4 on).
            15 if header[1] >= 0x0001_0400 => {
                let mut i = i;
                let mut extra: Vec<u32> = twins.iter().filter(|(v, _)| i[3..].contains(v)).map(|(_, t)| *t).collect();
                extra.sort_unstable();
                i.extend(extra);
                i[0] = ((i.len() as u32) << 16) | 15;
                out.push(i);
            }
            _ => out.push(i),
        }
    }
    let mut result = header.to_vec();
    result[3] = bound;
    result.extend(out.into_iter().flatten());
    result
}

/// `words` with each non-square row-major matrix member of a block (CS2's barn light bounds, a
/// row-major 4×3 matrix) declared column-major in the transposed shape, and each load of it
/// transposed back: the same bytes read, the same values computed, but laid out as naga lays
/// out every matrix (column by column; it would give the row-major 4×3 matrix 64 bytes, not its
/// 48). Unchanged when such a member is reached otherwise than loaded whole.
pub fn retype_row_major(words: &[u32]) -> Vec<u32> {
    let Some(header) = words.get(..5) else { return words.to_vec() };
    let mut ins: Vec<Vec<u32>> = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let n = (words[at] >> 16) as usize;
        let Some(i) = words.get(at..at + n).filter(|_| n > 0) else { return words.to_vec() };
        ins.push(i.to_vec());
        at += n;
    }
    let op = |i: &[u32]| i[0] & 0xFFFF;
    let arg = |i: &[u32], k: usize| i.get(k).copied().unwrap_or(0);
    let mut vectors: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut matrices: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut structs: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut arrays: HashMap<u32, u32> = HashMap::new();
    let mut pointers: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut constants: HashMap<u32, u32> = HashMap::new();
    let mut row_major: Vec<(u32, u32)> = Vec::new();
    for i in &ins {
        match op(i) {
            23 => drop(vectors.insert(arg(i, 1), (arg(i, 2), arg(i, 3)))),
            24 => drop(matrices.insert(arg(i, 1), (arg(i, 2), arg(i, 3)))),
            28 | 29 => drop(arrays.insert(arg(i, 1), arg(i, 2))),
            30 => drop(structs.insert(arg(i, 1), i[2..].to_vec())),
            32 => drop(pointers.insert(arg(i, 1), (arg(i, 2), arg(i, 3)))),
            43 => drop(constants.insert(arg(i, 2), arg(i, 3))),
            72 if arg(i, 3) == 4 => row_major.push((arg(i, 1), arg(i, 2))),
            _ => {}
        }
    }
    // The members to retype, and their matrices' shapes: (column type, columns, its component
    // type, its rows).
    let targets: Vec<(u32, u32, u32)> = row_major
        .iter()
        .filter_map(|&(s, m)| {
            let t = *structs.get(&s)?.get(m as usize)?;
            let (column, columns) = *matrices.get(&t)?;
            let (_, rows) = *vectors.get(&column)?;
            (rows != columns).then_some((s, m, t))
        })
        .collect();
    if targets.is_empty() {
        return words.to_vec();
    }
    let mut bound = header[3];
    let mut fresh = || {
        bound += 1;
        bound - 1
    };
    // Per retyped matrix type: its transposed type, and a pointer to it per storage class.
    let mut transposed: HashMap<u32, u32> = HashMap::new();
    let mut new_pointers: HashMap<(u32, u32), u32> = HashMap::new();
    let mut declarations: HashMap<u32, Vec<Vec<u32>>> = HashMap::new();
    for &(_, _, t) in &targets {
        if transposed.contains_key(&t) {
            continue;
        }
        let (column, columns) = matrices[&t];
        let (component, rows) = vectors[&column];
        let mut decl = Vec::new();
        let vector = match vectors.iter().find(|(_, v)| **v == (component, columns)) {
            Some((&id, _)) => id,
            None => {
                let id = fresh();
                decl.push(vec![(4 << 16) | 23, id, component, columns]);
                id
            }
        };
        let t2 = fresh();
        decl.push(vec![(4 << 16) | 24, t2, vector, rows]);
        for (&p, &(class, pointee)) in &pointers {
            if pointee == t {
                let id = fresh();
                decl.push(vec![(4 << 16) | 32, id, class, t2]);
                new_pointers.insert((p, class), id);
            }
        }
        transposed.insert(t, t2);
        declarations.insert(t, decl);
    }
    let target = |s: u32, m: u32| targets.iter().any(|&(ts, tm, _)| ts == s && tm == m);
    // The pointers to the retyped members, by access chain.
    let mut pointee: HashMap<u32, u32> = HashMap::new();
    let mut retyped: HashMap<u32, u32> = HashMap::new();
    let mut out: Vec<Vec<u32>> = Vec::with_capacity(ins.len() + 8);
    for mut i in ins {
        match op(&i) {
            24 => {
                let t = arg(&i, 1);
                out.push(i);
                out.extend(declarations.remove(&t).unwrap_or_default());
                continue;
            }
            30 => {
                let s = arg(&i, 1);
                for (m, ty) in i[2..].iter_mut().enumerate() {
                    if target(s, m as u32) {
                        *ty = transposed.get(ty).copied().unwrap_or(*ty);
                    }
                }
            }
            72 if arg(&i, 3) == 4 && target(arg(&i, 1), arg(&i, 2)) => i[3] = 5,
            59 => {
                if let Some(&(_, p)) = pointers.get(&arg(&i, 1)) {
                    pointee.insert(arg(&i, 2), p);
                }
            }
            65 | 66 => {
                let Some(&base) = pointee.get(&arg(&i, 3)) else {
                    out.push(i);
                    continue;
                };
                let (mut ty, mut hit) = (base, false);
                for &index in i.get(4..).unwrap_or_default() {
                    if hit {
                        return words.to_vec();
                    }
                    if let Some(members) = structs.get(&ty) {
                        let Some(&m) = constants.get(&index) else { return words.to_vec() };
                        hit = target(ty, m);
                        ty = members.get(m as usize).copied().unwrap_or(0);
                    } else if let Some(&element) = arrays.get(&ty) {
                        ty = element;
                    } else {
                        ty = 0;
                    }
                }
                pointee.insert(arg(&i, 2), ty);
                if hit {
                    let class = pointers.get(&arg(&i, 1)).map_or(0, |p| p.0);
                    let Some(&p) = new_pointers.get(&(arg(&i, 1), class)) else { return words.to_vec() };
                    i[1] = p;
                    retyped.insert(arg(&i, 2), ty);
                }
            }
            61 if retyped.contains_key(&arg(&i, 3)) => {
                let t = retyped[&arg(&i, 3)];
                let (result, loaded) = (arg(&i, 2), fresh());
                i[1] = transposed[&t];
                i[2] = loaded;
                out.push(i);
                out.push(vec![(4 << 16) | 84, t, result, loaded]);
                continue;
            }
            _ => {
                // A retyped pointer used otherwise than loaded.
                if op(&i) != 61 && i.iter().skip(1).any(|w| retyped.contains_key(w)) && !matches!(op(&i), 71 | 72 | 5 | 6) {
                    return words.to_vec();
                }
            }
        }
        out.push(i);
    }
    let mut result = header.to_vec();
    result[3] = bound;
    result.extend(out.into_iter().flatten());
    result
}

/// Where a uniform member's offset literal is in the module's words, and its aligned value.
type Move = (usize, u32);

/// The reflection, the module's words, and the moves to the aligned layout.
fn scan(module: &[u8]) -> Result<(Reflection, Vec<u32>, Vec<Move>)> {
    let words: Vec<u32> = module.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    if words.first() != Some(&MAGIC) || words.len() < 5 {
        return Err(malformed(WHAT, "no SPIR-V header"));
    }
    let mut names: HashMap<u32, String> = HashMap::new();
    let mut member_names: HashMap<(u32, u32), String> = HashMap::new();
    let mut decorations: HashMap<(u32, u32), u32> = HashMap::new();
    let mut builtins: Vec<u32> = Vec::new();
    let mut offsets: HashMap<(u32, u32), (u32, usize)> = HashMap::new();
    let mut types: HashMap<u32, Type> = HashMap::new();
    let mut struct_members: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut variables: Vec<(u32, u32, u32)> = Vec::new();
    let mut loads: HashMap<u32, u32> = HashMap::new();
    let mut sampled: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut compared: Vec<u32> = Vec::new();
    let mut arrays: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut consts: HashMap<u32, u32> = HashMap::new();
    let mut at = 5;
    while let Some(&w) = words.get(at) {
        let (count, op) = ((w >> 16) as usize, w & 0xFFFF);
        let ins = words.get(at..at + count).filter(|_| count > 0).ok_or_else(|| malformed(WHAT, "truncated instruction"))?;
        let arg = |i: usize| ins.get(i).copied().unwrap_or(0);
        match op {
            5 => {
                names.insert(arg(1), string(&ins[2..]));
            }
            6 => {
                member_names.insert((arg(1), arg(2)), string(&ins[3..]));
            }
            // OpDecorate: Location 30, Binding 33, DescriptorSet 34; BuiltIn 11.
            71 if arg(2) == 11 => builtins.push(arg(1)),
            71 => {
                decorations.insert((arg(1), arg(2)), arg(3));
            }
            // OpMemberDecorate Offset.
            72 if arg(3) == 35 => {
                offsets.insert((arg(1), arg(2)), (arg(4), at + 4));
            }
            72 if arg(3) == 11 => builtins.push(arg(1)),
            20 => {
                types.insert(arg(1), Type::Scalar { float: false });
            }
            21 => {
                types.insert(arg(1), Type::Scalar { float: false });
            }
            22 => {
                types.insert(arg(1), Type::Scalar { float: true });
            }
            23 => {
                let float = matches!(types.get(&arg(2)), Some(Type::Scalar { float: true }));
                types.insert(arg(1), Type::Vector { float, count: arg(3) });
            }
            24 => {
                let (float, rows) = types.get(&arg(2)).and_then(|t| t.number()).unwrap_or((true, 4));
                types.insert(arg(1), Type::Matrix { float, count: rows * arg(3), columns: arg(3) });
            }
            25 => {
                types.insert(arg(1), Type::Image { dim: arg(3), arrayed: arg(5) != 0, depth: arg(4) == 1, multisampled: arg(6) != 0, storage: arg(7) == 2, format: arg(8) });
            }
            26 => {
                types.insert(arg(1), Type::Sampler);
            }
            27 => {
                types.insert(arg(1), Type::SampledImage(arg(2)));
            }
            30 => {
                types.insert(arg(1), Type::Struct);
                struct_members.insert(arg(1), ins[2..].to_vec());
            }
            32 => {
                types.insert(arg(1), Type::Pointer(arg(3)));
            }
            59 => variables.push((arg(1), arg(2), arg(3))),
            // Types not otherwise read (void, arrays, functions …); an array's element and
            // length kept for sizes.
            19 | 28 | 29 | 33 => {
                types.insert(arg(1), Type::Other);
                if op == 28 {
                    arrays.insert(arg(1), (arg(2), arg(3)));
                }
            }
            43 => {
                consts.insert(arg(2), arg(3));
            }
            // OpLoad, OpSampledImage, and the depth-comparing samples (`Dref`): which images
            // and samplers compare.
            61 => {
                loads.insert(arg(2), arg(3));
            }
            86 => {
                sampled.insert(arg(2), (arg(3), arg(4)));
            }
            // OpImageSample{Proj}Dref{Implicit,Explicit}Lod, OpImageDrefGather.
            89..=92 | 97 => compared.push(arg(3)),
            _ => {}
        }
        at += count;
    }
    // The image and sampler variables a comparing sample reads (through its sampled image's
    // loads): depth images, comparison samplers, whatever the image type declares.
    let comparing: Vec<u32> = compared.iter().filter_map(|s| sampled.get(s)).flat_map(|&(image, sampler)| [loads.get(&image), loads.get(&sampler)]).flatten().copied().collect();
    // Each sampler variable's image variables, through the sampled images' loads.
    let pairs: Vec<(u32, u32)> = sampled.values().filter_map(|(image, sampler)| Some((*loads.get(sampler)?, *loads.get(image)?))).collect();
    let place = |id: u32| Some((*decorations.get(&(id, 34))?, *decorations.get(&(id, 33))?));
    let mut bindings = Vec::new();
    let mut inputs = Vec::new();
    let mut moves = Vec::new();
    let mut moved: Vec<u32> = Vec::new();
    for &(pointer, id, class) in &variables {
        let Some(&Type::Pointer(pointee)) = types.get(&pointer) else { continue };
        let name = names.get(&id).cloned().unwrap_or_default();
        match class {
            // Input.
            1 if !builtins.contains(&id) => {
                let Some(&location) = decorations.get(&(id, 30)) else { continue };
                let components = types.get(&pointee).and_then(|t| t.number()).map_or(4, |(_, n)| n);
                inputs.push(Input { location, name, components });
            }
            // UniformConstant (textures, samplers), Uniform (uniform buffers) and StorageBuffer.
            0 | 2 | 12 => {
                let (Some(&set), Some(&binding)) = (decorations.get(&(id, 34)), decorations.get(&(id, 33))) else { continue };
                let kind = match types.get(&pointee) {
                    _ if class == 12 => BindingKind::Storage,
                    Some(&Type::Image { dim, storage: true, format, .. }) => BindingKind::StorageTexture { dim, format, write_only: decorations.contains_key(&(id, 25)) },
                    Some(&Type::Image { dim, arrayed, depth, multisampled, .. }) => BindingKind::Texture { dim, arrayed, depth: depth || comparing.contains(&id), multisampled },
                    Some(&Type::SampledImage(image)) => match types.get(&image) {
                        Some(&Type::Image { dim, arrayed, depth, multisampled, .. }) => BindingKind::Texture { dim, arrayed, depth: depth || comparing.contains(&id), multisampled },
                        _ => continue,
                    },
                    Some(Type::Sampler) => {
                        let mut images: Vec<(u32, u32)> = pairs.iter().filter(|(s, _)| *s == id).filter_map(|&(_, image)| place(image)).collect();
                        images.sort_unstable();
                        images.dedup();
                        BindingKind::Sampler { comparison: comparing.contains(&id), images }
                    }
                    Some(Type::Struct) => {
                        let mut members = Vec::new();
                        let mut aligned = 0;
                        let first = !moved.contains(&pointee);
                        moved.push(pointee);
                        let list = struct_members.get(&pointee).map(Vec::as_slice).unwrap_or_default();
                        for (i, member_type) in list.iter().enumerate() {
                            let i = i as u32;
                            let Some(ty) = types.get(member_type).copied() else { continue };
                            let (offset, at) = offsets.get(&(pointee, i)).copied().unwrap_or((0, 0));
                            if first && at != 0 {
                                moves.push((at, aligned));
                            }
                            let name = member_names.get(&(pointee, i)).cloned().unwrap_or_default();
                            if let Some((float, components)) = ty.number() {
                                let columns = if let Type::Matrix { columns, .. } = ty { columns } else { 1 };
                                members.push(Member { name, offset, aligned, float, components, columns });
                                aligned += ty.slots();
                            } else {
                                // An array or a struct: kept whole (its own layout) up to the
                                // next member, its bytes moved as rows of four words.
                                // The last member's own size (an array's length by its
                                // stride, a struct's to its last member's end).
                                let next = offsets.get(&(pointee, i + 1)).map(|&(o, _)| o).or_else(|| size_of(*member_type, &Sizes { types: &types, arrays: &arrays, consts: &consts, decorations: &decorations, struct_members: &struct_members, offsets: &offsets }, 0).map(|s| offset + s)).unwrap_or(offset + 16);
                                let span = next.saturating_sub(offset).div_ceil(16) * 16;
                                members.push(Member { name, offset, aligned, float: true, components: 4, columns: span / 16 });
                                aligned += span.max(16);
                            }
                        }
                        BindingKind::Uniform { size: aligned.max(16), members }
                    }
                    _ => continue,
                };
                bindings.push(Binding { set, binding, name, kind });
            }
            _ => {}
        }
    }
    bindings.sort_by_key(|b| (b.set, b.binding));
    inputs.sort_by_key(|i| i.location);
    Ok((Reflection { bindings, inputs }, words, moves))
}

/// What [`size_of`] reads of a module.
struct Sizes<'a> {
    types: &'a HashMap<u32, Type>,
    arrays: &'a HashMap<u32, (u32, u32)>,
    consts: &'a HashMap<u32, u32>,
    decorations: &'a HashMap<(u32, u32), u32>,
    struct_members: &'a HashMap<u32, Vec<u32>>,
    offsets: &'a HashMap<(u32, u32), (u32, usize)>,
}

/// A type's size in a uniform block as compiled: a number's, an array's length times its
/// stride (`ArrayStride`), a struct's last member's end.
fn size_of(t: u32, s: &Sizes, depth: u32) -> Option<u32> {
    if depth > 8 {
        return None;
    }
    if let Some(&(element, length)) = s.arrays.get(&t) {
        let stride = match s.decorations.get(&(t, 6)) {
            Some(&stride) => stride,
            None => size_of(element, s, depth + 1)?,
        };
        return Some(s.consts.get(&length)? * stride);
    }
    match s.types.get(&t)? {
        Type::Scalar { .. } => Some(4),
        Type::Vector { count, .. } => Some(4 * count),
        Type::Matrix { columns, .. } => Some(16 * columns),
        Type::Struct => {
            let members = s.struct_members.get(&t)?;
            let last = members.len().checked_sub(1)?;
            let &(offset, _) = s.offsets.get(&(t, last as u32))?;
            Some(offset + size_of(members[last], s, depth + 1)?)
        }
        _ => None,
    }
}

/// A literal string: UTF-8 bytes, NUL-terminated, padded to whole words.
fn string(words: &[u32]) -> String {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).take_while(|&b| b != 0).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(code: u32, args: &[u32]) -> Vec<u32> {
        let mut v = vec![((args.len() as u32 + 1) << 16) | code];
        v.extend_from_slice(args);
        v
    }

    fn text(s: &str) -> Vec<u32> {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        while !b.len().is_multiple_of(4) {
            b.push(0);
        }
        b.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
    }

    #[test]
    fn reflects_uniform_members_textures_and_inputs() {
        let mut w = vec![MAGIC, 0x0001_0000, 0, 100, 0];
        // %1 float, %2 vec4, %3 int, %4 struct { vec4 a; int b; }, %5 ptr Uniform %4, %6 var.
        w.extend(op(22, &[1, 32]));
        w.extend(op(23, &[2, 1, 4]));
        w.extend(op(21, &[3, 32, 1]));
        w.extend(op(30, &[4, 2, 3]));
        w.extend(op(32, &[5, 2, 4]));
        w.extend(op(59, &[5, 6, 2]));
        w.extend(op(5, &[6].iter().copied().chain(text("_Globals_")).collect::<Vec<_>>()));
        w.extend(op(6, &[4, 0].iter().copied().chain(text("g_vColor0")).collect::<Vec<_>>()));
        w.extend(op(6, &[4, 1].iter().copied().chain(text("g_nMode")).collect::<Vec<_>>()));
        w.extend(op(72, &[4, 0, 35, 0]));
        w.extend(op(72, &[4, 1, 35, 20]));
        w.extend(op(71, &[6, 34, 1]));
        w.extend(op(71, &[6, 33, 0]));
        // %7 image 2D, %8 ptr UniformConstant %7, %9 var g_tColor at set 1 binding 30.
        w.extend(op(25, &[7, 1, 1, 0, 0, 0, 1, 0]));
        w.extend(op(32, &[8, 0, 7]));
        w.extend(op(59, &[8, 9, 0]));
        w.extend(op(5, &[9].iter().copied().chain(text("g_tColor")).collect::<Vec<_>>()));
        w.extend(op(71, &[9, 34, 1]));
        w.extend(op(71, &[9, 33, 30]));
        // %10 vec2, %11 ptr Input %10, %12 var at location 2; %13 a built-in input.
        w.extend(op(23, &[10, 1, 2]));
        w.extend(op(32, &[11, 1, 10]));
        w.extend(op(59, &[11, 12, 1]));
        w.extend(op(5, &[12].iter().copied().chain(text("vTexCoord")).collect::<Vec<_>>()));
        w.extend(op(71, &[12, 30, 2]));
        w.extend(op(59, &[11, 13, 1]));
        w.extend(op(71, &[13, 11, 42]));
        let bytes: Vec<u8> = w.iter().flat_map(|x| x.to_le_bytes()).collect();
        let r = reflect(&bytes).unwrap();
        assert_eq!(r.bindings.len(), 2);
        assert_eq!(
            r.bindings[0].kind,
            BindingKind::Uniform {
                size: 32,
                members: vec![
                    Member { name: "g_vColor0".into(), offset: 0, aligned: 0, float: true, components: 4, columns: 1 },
                    Member { name: "g_nMode".into(), offset: 20, aligned: 16, float: false, components: 1, columns: 1 },
                ]
            }
        );
        // The aligned module carries the new offset where the compiled one was.
        let (aligned, again) = align_uniforms(&bytes).unwrap();
        assert_eq!(again, r);
        let words: Vec<u32> = aligned.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        assert!(words.windows(5).any(|w| w == [(5 << 16) | 72, 4, 1, 35, 16]));
        assert!(!words.windows(5).any(|w| w == [(5 << 16) | 72, 4, 1, 35, 20]));
        assert_eq!((r.bindings[1].set, r.bindings[1].binding, r.bindings[1].name.as_str()), (1, 30, "g_tColor"));
        assert_eq!(r.bindings[1].kind, BindingKind::Texture { dim: 1, arrayed: false, depth: false, multisampled: false });
        assert_eq!(r.inputs, vec![Input { location: 2, name: "vTexCoord".into(), components: 2 }]);
    }

    /// The compressor's test for an axis that is no number, as its bits tell it: above an
    /// infinity's, whatever the sign, in the vector the test was in, everything declared first.
    #[test]
    fn a_test_for_nan_reads_the_bits() {
        let mut w = vec![MAGIC, 0x0001_0500, 0, 20, 0];
        // %1 bool, %2 bool4, %3 float, %4 float4, %5 uint; the function; %11 = IsNan %10.
        w.extend(op(20, &[1]));
        w.extend(op(23, &[2, 1, 4]));
        w.extend(op(22, &[3, 32]));
        w.extend(op(23, &[4, 3, 4]));
        w.extend(op(21, &[5, 32, 0]));
        w.extend(op(54, &[6, 7, 0, 8]));
        w.extend(op(156, &[2, 11, 10]));
        w.extend(op(253, &[]));
        let out = nan_bits(&w);
        let mut expected = vec![MAGIC, 0x0001_0500, 0, 27, 0];
        expected.extend_from_slice(&w[5..w.len() - 5 - 4 - 1]);
        // %20, %21 the scalars, %22 uint4, %23, %24 the vectors of them.
        expected.extend(op(43, &[5, 20, 0x7FFF_FFFF]));
        expected.extend(op(43, &[5, 21, 0x7F80_0000]));
        expected.extend(op(23, &[22, 5, 4]));
        expected.extend(op(44, &[22, 23, 20, 20, 20, 20]));
        expected.extend(op(44, &[22, 24, 21, 21, 21, 21]));
        expected.extend(op(54, &[6, 7, 0, 8]));
        expected.extend(op(124, &[22, 25, 10]));
        expected.extend(op(199, &[22, 26, 25, 23]));
        expected.extend(op(172, &[2, 11, 26, 24]));
        expected.extend(op(253, &[]));
        assert_eq!(out, expected);
        // A module without one is left as it is.
        assert_eq!(nan_bits(&expected), expected);
    }
}
