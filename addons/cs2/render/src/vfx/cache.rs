//! CS2's modules as WGSL, translated on this PC from the installed CS2's own SPIR-V (naga) and
//! kept beside the executable ([`DIR`]) by the hash of the module as CS2 compiled it
//! ([`super::source_hash`]): nothing of Valve's ships with the game. [`prepare`] translates
//! those the renderer has been tried with ahead (`cstrike-game cs2-shaders`, behind the
//! launcher's progress window); any other module is translated when it is first built.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use wgpu::naga;

use super::{Library, Stage, storage_formats, tested};

/// The folder beside the executable the translations are kept in.
pub const DIR: &str = "cs2_shaders";
/// The translation's own version: a file another one made is not read.
const VERSION: u32 = 1;

/// Where module `compiled` of shader `shader`'s `stage` (its storage images as format
/// `storage`, 0 where it sets none) is kept.
fn path(shader: &str, stage: &str, compiled: u64, storage: u32) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join(DIR).join(format!("{shader}_{stage}_{compiled:016x}_{storage}_v{VERSION}.wgsl")))
}

/// Module `words` (shader `shader`'s `stage`, compiled by CS2 as `compiled`, its storage images
/// as format `storage`) as WGSL: as kept, else translated now and kept.
pub fn wgsl(shader: &str, stage: &str, compiled: u64, storage: u32, words: &[u32]) -> Result<String, String> {
    let path = path(shader, stage, compiled, storage);
    if let Some(text) = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
        return Ok(text);
    }
    let text = translate(words)?;
    if let Some(p) = &path {
        keep(p, &text);
    }
    Ok(text)
}

/// `text` into `path` whole or not at all (written aside, then moved in: the launcher's
/// translation and the game's may make the same file).
fn keep(path: &Path, text: &str) {
    let Some(dir) = path.parent() else { return };
    let aside = path.with_extension(format!("{}.part", std::process::id()));
    let kept = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&aside, text)).and_then(|()| std::fs::rename(&aside, path));
    if let Err(e) = kept {
        log::warn!("CS2 shader cache {}: {e}", path.display());
        let _ = std::fs::remove_file(&aside);
    }
}

/// What the kept translations were made from: the translation's version, the tested list, and
/// each of CS2's shader packages (path, size, when written; an update rewrites them). `None`
/// without CS2's shaders.
fn stamp() -> Option<String> {
    let packages = cs2_assets::install::shader_packages();
    if packages.is_empty() {
        return None;
    }
    let list: Vec<u8> = tested::TESTED.iter().flat_map(|t| t.5.to_le_bytes()).collect();
    let mut stamp = format!("v{VERSION} {:016x}\n", super::source_hash(&list));
    for p in packages {
        let meta = std::fs::metadata(&p).ok()?;
        let written = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = writeln!(stamp, "{} {} {written}", p.display(), meta.len());
    }
    Some(stamp)
}

/// Where [`stamp`] is kept once every tested module is translated.
fn stamp_path() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join(DIR).join("translated.txt"))
}

/// Every module the renderer has been tried with ([`tested::TESTED`]), as the installed CS2 has
/// it, kept translated: `todo` told how many are not yet (0: nothing to do, at once when the
/// [`stamp`] kept is CS2's now), `done` the count translated after each.
pub fn prepare(mut todo: impl FnMut(usize), mut done: impl FnMut(usize)) {
    let (stamp, stamp_path) = (stamp(), stamp_path());
    if stamp.is_some() && stamp_path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) == stamp {
        todo(0);
        return;
    }
    let mut library = Library::new();
    let mut seen = HashSet::new();
    let mut missing = Vec::new();
    let mut whole = true;
    for &(shader, stage, combo, module, storage, _) in tested::TESTED {
        let Some((words, built)) = module_of(&mut library, shader, stage, (combo, module), storage) else {
            whole = false;
            continue;
        };
        let Some(path) = path(shader, stage, built.compiled, storage) else {
            todo(0);
            return;
        };
        if !path.exists() && seen.insert(path) {
            missing.push((shader, stage, built.compiled, storage, words));
        }
    }
    todo(missing.len());
    for (k, (shader, stage, compiled, storage, words)) in missing.into_iter().enumerate() {
        if let Err(e) = wgsl(shader, stage, compiled, storage, &words) {
            log::warn!("CS2 shader {shader} ({stage}, {compiled:016x}): not translated: {e}");
            whole = false;
        }
        done(k + 1);
    }
    if whole && let (Some(stamp), Some(path)) = (stamp, stamp_path) {
        keep(&path, &stamp);
    }
}

/// Shader `shader`'s `stage` program's static combo `combo`, module `module` as the renderer
/// builds it (a compute program's storage images as format `storage`).
fn module_of(library: &mut Library, shader: &str, stage: &str, (combo, module): (usize, usize), storage: u32) -> Option<(Vec<u32>, Stage)> {
    let (graphics, compute);
    let program = match stage {
        "cs" => {
            compute = library.compute(shader)?;
            &compute.cs
        }
        "vs" => {
            graphics = library.shader(shader)?;
            &graphics.vs
        }
        _ => {
            graphics = library.shader(shader)?;
            &graphics.ps
        }
    };
    let dynamic = (0..1 << 16).find(|&d| program.module_index(combo, d) == module)?;
    let (mut words, mut built) = library.module(program, (combo, dynamic)).map_err(|e| log::warn!("CS2 shader {shader} ({stage}, static combo {combo}): {e}")).ok()?;
    if stage == "cs" {
        storage_formats(&mut words, &mut built.reflection, storage);
    }
    Some((words, built))
}

/// SPIR-V `words` as WGSL: naga's module written out, its structs sized as the module lays them
/// out ([`sized`]), and read back to the same module's layout, else the reason it is not.
pub fn translate(words: &[u32]) -> Result<String, String> {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let options = naga::front::spv::Options { adjust_coordinate_space: false, strict_capabilities: true, block_ctx_dump_prefix: None };
    let m = naga::front::spv::parse_u8_slice(&bytes, &options).map_err(|e| format!("SPIR-V: {e}"))?;
    let validator = || naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
    let info = validator().validate(&m).map_err(|e| format!("module: {}", e.as_inner()))?;
    let written = naga::back::wgsl::write_string(&m, &info, naga::back::wgsl::WriterFlags::empty()).map_err(|e| format!("WGSL: {e}"))?;
    let text = sized(&m, &written)?;
    let back = naga::front::wgsl::parse_str(&text).map_err(|e| format!("read back: {}", e.message()))?;
    validator().validate(&back).map_err(|e| format!("read back: {}", e.as_inner()))?;
    same_layout(&m, &text, &back)?;
    Ok(text)
}

/// The structs naga writes, in the order it writes them: its own predeclared ones left out.
fn written_structs(m: &naga::Module) -> Vec<naga::Handle<naga::Type>> {
    let builtin = |h: naga::Handle<naga::Type>| m.special_types.predeclared_types.values().any(|t| *t == h) || Some(h) == m.special_types.external_texture_params || Some(h) == m.special_types.external_texture_transfer_function;
    m.types.iter().filter(|(h, t)| !builtin(*h) && matches!(t.inner, naga::TypeInner::Struct { .. })).map(|(h, _)| h).collect()
}

/// Each struct's span as WGSL must make it: its own, or an array's stride of it where wider.
fn spans(m: &naga::Module) -> HashMap<naga::Handle<naga::Type>, u32> {
    let mut spans: HashMap<_, _> = m
        .types
        .iter()
        .filter_map(|(h, t)| match t.inner {
            naga::TypeInner::Struct { span, .. } => Some((h, span)),
            _ => None,
        })
        .collect();
    for (_, t) in m.types.iter() {
        if let naga::TypeInner::Array { base, stride, .. } = t.inner
            && let Some(s) = spans.get_mut(&base)
        {
            *s = (*s).max(stride);
        }
    }
    spans
}

/// `wgsl` (`m` written out) with `@size` on the struct members WGSL's own layout would place
/// the next one elsewhere than `m` does (an aligned block's members each in a 16-byte slot):
/// such a member as large as the distance to the next (the last, to the struct's end, which
/// [`spans`] gives).
fn sized(m: &naga::Module, wgsl: &str) -> Result<String, String> {
    let mut layouter = naga::proc::Layouter::default();
    layouter.update(m.to_ctx()).map_err(|e| format!("layout: {e}"))?;
    let spans = spans(m);
    let size = |ty: naga::Handle<naga::Type>| spans.get(&ty).copied().unwrap_or(layouter[ty].size);
    let mut structs = written_structs(m).into_iter().map(|h| {
        let naga::TypeInner::Struct { members, span } = &m.types[h].inner else { return Vec::new() };
        (0..members.len())
            .map(|k| {
                let f = &members[k];
                let dynamic = matches!(m.types[f.ty].inner, naga::TypeInner::Array { size: naga::ArraySize::Dynamic, .. });
                if f.binding.is_some() || dynamic {
                    return None;
                }
                let end = f.offset + size(f.ty);
                let (next, natural) = match members.get(k + 1) {
                    Some(n) => (n.offset, layouter[n.ty].alignment.round_up(end)),
                    None => (spans.get(&h).copied().unwrap_or(*span), layouter[h].alignment.round_up(end)),
                };
                (next != natural).then_some(next - f.offset)
            })
            .collect::<Vec<_>>()
    });
    let mut out = String::with_capacity(wgsl.len());
    let mut current: Option<std::vec::IntoIter<Option<u32>>> = None;
    for line in wgsl.split_inclusive('\n') {
        if line.starts_with("struct ") {
            current = Some(structs.next().ok_or("more structs written than the module has")?.into_iter());
        } else if line.starts_with('}') {
            current = None;
        } else if let Some(sizes) = &mut current
            && let Some(member) = line.strip_prefix("    ")
            && let Some(Some(size)) = sizes.next()
        {
            let _ = write!(out, "    @size({size}) {member}");
            continue;
        }
        out.push_str(line);
    }
    if structs.next().is_some() {
        return Err("a struct of the module not written".into());
    }
    Ok(out)
}

/// Whether `back` (`text` read back) lays its structs out as `m` does (each by the name it was
/// written under) and strides its arrays of them the same.
fn same_layout(m: &naga::Module, text: &str, back: &naga::Module) -> Result<(), String> {
    let names = text.lines().filter_map(|l| l.strip_prefix("struct ")).map(|l| l.split([' ', '{']).next().unwrap_or_default());
    let written: Vec<(naga::Handle<naga::Type>, &str)> = written_structs(m).into_iter().zip(names).collect();
    let spans = spans(m);
    let offsets = |ms: &[naga::StructMember]| ms.iter().map(|f| f.offset).collect::<Vec<_>>();
    for &(h, name) in &written {
        let naga::TypeInner::Struct { members, .. } = &m.types[h].inner else { continue };
        let found = back.types.iter().find(|(_, b)| b.name.as_deref() == Some(name)).ok_or_else(|| format!("struct {name} not read back"))?;
        let naga::TypeInner::Struct { members: back_members, span: back_span } = &found.1.inner else { return Err(format!("{name} read back as no struct")) };
        if (offsets(members), spans.get(&h).copied()) != (offsets(back_members), Some(*back_span)) {
            return Err(format!("struct {name} laid out otherwise"));
        }
    }
    for (_, t) in m.types.iter() {
        let naga::TypeInner::Array { base, stride, .. } = t.inner else { continue };
        let Some(&(_, name)) = written.iter().find(|(h, _)| *h == base) else { continue };
        let back_stride = back.types.iter().find_map(|(_, b)| match b.inner {
            naga::TypeInner::Array { base: bb, stride, .. } if back.types[bb].name.as_deref() == Some(name) => Some(stride),
            _ => None,
        });
        if back_stride.is_some_and(|s| s != stride) {
            return Err(format!("array of {name} strided otherwise"));
        }
    }
    Ok(())
}
