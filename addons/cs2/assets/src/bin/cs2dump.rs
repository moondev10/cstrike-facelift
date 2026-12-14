//! Inspects CS2's installed files:
//! - `cs2dump list <substring>`: package paths containing the substring;
//! - `cs2dump blocks <path>`: a resource's blocks, its KV3 blocks as text (`file:<path>` reads a
//!   file on disk, e.g. one taken out of another package);
//! - `cs2dump preview <model> <out.png>`: the model drawn with its color textures (an orthographic
//!   view along its thinnest axis), to check meshes, normals, UVs and textures by eye;
//! - `cs2dump items <substring>`: items and paint kits whose name contains the substring, with
//!   their Russian names;
//! - `cs2dump shader <name> [F_FEATURE=value …]`: a compiled shader's features, the static
//!   combo those values pick per stage, its SPIR-V bindings and the constants it would get
//!   from a material with only those features set;
//! - `cs2dump png <texture> <out.png>`: a texture's largest level as a PNG;
//! - `cs2dump graph <path>`: an animation graph's variation, parameters, resources and the
//!   node kinds this runtime does not play.

use std::collections::HashMap;

use cs2_assets::items::{ItemsGame, Localization};
use cs2_assets::{Material, Model, Resource, Texture, install, kv3, package, read_resource, spirv, texture, vcs};

fn main() {
    if let Err(e) = run() {
        eprintln!("cs2dump: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let vpk = package()?;
    match args.as_slice() {
        [cmd, needle] if cmd == "list" => {
            let mut paths: Vec<&str> = vpk.paths().filter(|p| p.contains(needle.as_str())).collect();
            paths.sort_unstable();
            for p in paths {
                println!("{p}");
            }
        }
        [cmd, path] if cmd == "blocks" => {
            let bytes = match path.strip_prefix("file:") {
                Some(file) => std::fs::read(file)?,
                None => vpk.read(path)?,
            };
            let res = Resource::parse(bytes)?;
            println!("{path}: version {}, {} bytes", res.version, res.bytes().len());
            for b in &res.blocks {
                let data = res.block_data(b);
                println!("== {} at {} ({} bytes)", String::from_utf8_lossy(&b.tag), b.offset, b.size);
                if data.len() >= 4 && data[1..4] == *b"3VK" {
                    // `CS2DUMP_FULL` prints long arrays whole.
                    match kv3::parse(data) {
                        Ok(v) if std::env::var_os("CS2DUMP_FULL").is_some() => println!("{v:#}"),
                        Ok(v) => println!("{v}"),
                        Err(e) => println!("KV3 error: {e}"),
                    }
                }
            }
        }
        [cmd, path] if cmd == "graph" => {
            let graph = cs2_assets::nmgraph::Graph::parse(&read_resource(&vpk, path)?)?;
            println!("{path}: variation {}, {} nodes, root {}", graph.variation, graph.nodes.len(), graph.root);
            println!("parameters {:?}", graph.parameters);
            println!("virtual parameters {:?}", graph.virtual_parameters);
            println!("referenced graphs {:?}", graph.referenced_graphs.iter().map(|&s| graph.resource(Some(s))).collect::<Vec<_>>());
            let mut unsupported: Vec<&str> = graph.nodes.iter().filter_map(|n| if let cs2_assets::nmgraph::Node::Unsupported(c) = n { Some(c.as_str()) } else { None }).collect();
            unsupported.sort_unstable();
            unsupported.dedup();
            println!("unsupported {unsupported:?}");
        }
        [cmd, path, out] if cmd == "preview" => {
            let model = Model::parse(&read_resource(&vpk, path)?)?;
            let mut textures: HashMap<String, Option<Texture>> = HashMap::new();
            for mesh in &model.meshes {
                for d in &mesh.draws {
                    textures.entry(d.material.clone()).or_insert_with(|| {
                        let tex = read_resource(&vpk, &d.material).and_then(|r| Material::parse(&r)).and_then(|m| {
                            let color = m.texture("g_tColor").map(str::to_owned).ok_or_else(|| cs2_assets::Error::NotFound(format!("{}: g_tColor", d.material)))?;
                            texture::decode(&read_resource(&vpk, &color)?, 1024)
                        });
                        tex.map_err(|e| eprintln!("{}: {e}", d.material)).ok()
                    });
                }
                let verts: usize = mesh.vertex_buffers.iter().map(Vec::len).sum();
                let tris: usize = mesh.draws.iter().map(|d| d.index_count as usize / 3).sum();
                println!("mesh {}: {verts} vertices, {tris} triangles, {} draws", mesh.name, mesh.draws.len());
            }
            for (name, tex) in &textures {
                println!("material {name}: {}", tex.as_ref().map_or("no texture".to_owned(), |t| format!("{}x{}", t.width, t.height)));
            }
            preview(&model, &textures, 768)?.save(out)?;
            println!("wrote {out}");
        }
        [cmd, needle] if cmd == "items" => {
            let schema = ItemsGame::load(&vpk)?;
            let loc = Localization::load(&vpk, "english")?;
            let items = schema.items();
            let kits = schema.paint_kits();
            println!("{} items, {} paint kits", items.len(), kits.len());
            for i in items.iter().filter(|i| i.name.contains(needle.as_str())) {
                println!("item {} {} [{}] {:?} T={} CT={} {}", i.index, i.name, loc.text(&i.item_name), i.model_player, i.terrorists, i.counter_terrorists, i.prefabs.join(" "));
            }
            for k in kits.iter().filter(|k| k.name.contains(needle.as_str())) {
                println!("kit {} {} [{}] wear {}..{} legacy {}", k.index, k.name, loc.text(&k.tag), k.wear_min, k.wear_max, k.legacy);
            }
        }
        [cmd, name, rest @ ..] if cmd == "shader" => shader(name, rest)?,
        [cmd, path, out] if cmd == "png" => {
            let t = texture::decode(&read_resource(&vpk, path)?, 4096)?;
            image::RgbaImage::from_raw(t.width, t.height, t.rgba).ok_or("bad image size")?.save(out)?;
        }
        [cmd, path, rest @ ..] if cmd == "data" && rest.len() <= 1 => {
            // A resource's DATA block as text (Panorama styles and scripts keep their source
            // there), or as is into a file.
            let res = read_resource(&vpk, path)?;
            let block = res.find(b"DATA").ok_or("no DATA block")?;
            match rest.first() {
                Some(out) => std::fs::write(out, res.block_data(block))?,
                None => println!("{}", String::from_utf8_lossy(res.block_data(block))),
            }
        }
        [cmd, name] if cmd == "uifont" => {
            for f in cs2_assets::uifont::load_installed(name)? {
                println!("{} ({} bytes)", f.name, f.data.len());
            }
        }
        _ => return Err("usage: cs2dump list <substring> | blocks <path> | data <path> [out] | uifont <package> | preview <model> <out.png> | items <substring> | shader <name> [F_X=v …] | png <texture> <out.png>".into()),
    }
    Ok(())
}

fn shader(name: &str, features: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let package = cs2_assets::store::shaders()?;
    let dicts = vcs::Dictionaries::find(&std::fs::read(install::material_system().ok_or("no material system library")?)?);
    let load = |stage: &str| -> Result<vcs::Program, Box<dyn std::error::Error>> { Ok(vcs::Program::parse(Resource::parse(package.read(&format!("shaders/vfx/{name}_vulkan_50_{stage}.vcs"))?)?)?) };
    let feature_file = load("features")?;
    let values: Vec<i64> = feature_file.combos.iter().map(|f| features.iter().find_map(|a| a.strip_prefix(&format!("{}=", f.name))).and_then(|v| v.parse().ok()).unwrap_or(0)).collect();
    for (f, v) in feature_file.combos.iter().zip(&values) {
        println!("feature {} = {v} (max {})", f.name, f.max);
    }
    let params: Vec<(String, [f32; 4])> = feature_file.combos.iter().zip(&values).map(|(f, &v)| (f.name.clone(), [v as f32; 4])).collect();
    struct Defaults;
    impl cs2_assets::vfxeval::Env for Defaults {
        fn param(&self, _: u32) -> Option<[f32; 4]> {
            Some([0.5; 4])
        }
        fn feature(&self, _: usize) -> f32 {
            0.0
        }
        fn attribute(&self, _: u32) -> Option<[f32; 4]> {
            None
        }
    }
    for stage in ["vs", "ps"] {
        for v in load(stage)?.variables.iter().filter(|v| !v.expression.is_empty()) {
            if let Err(e) = cs2_assets::vfxeval::eval(&v.expression, &Defaults) {
                println!("{stage} expression {} (type {}): {e}", v.name, v.kind);
            }
        }
    }
    for stage in ["vs", "ps"] {
        let program = load(stage)?;
        for c in &program.combos {
            println!("  combo {} ×{} max {} feature {:?}", c.name, c.multiplier, c.max, c.feature);
        }
        // `S_X=v` sets a static combo no feature sets (`S_SHADER_QUALITY`).
        let statics: Vec<(&str, i64)> = features.iter().filter_map(|a| a.split_once('=').filter(|(k, _)| k.starts_with("S_")).and_then(|(k, v)| Some((k, v.parse().ok()?)))).collect();
        let combo = program.combo_with(&values, &statics).ok_or("no static combo for those features")?;
        let modules = program.spirv(combo, &dicts)?;
        println!("{stage}: static combo {combo}, {} dynamic combos", modules.len());
        // `CS2DUMP_SPIRV=<dir>` keeps the modules, to disassemble them.
        if let Some(dir) = std::env::var_os("CS2DUMP_SPIRV") {
            for (i, m) in modules.iter().enumerate() {
                std::fs::write(std::path::Path::new(&dir).join(format!("{name}_{stage}_{combo}_{i}.spv")), m)?;
            }
        }
        let reflection = spirv::reflect(modules.first().ok_or("no SPIR-V")?)?;
        for i in &reflection.inputs {
            println!("  input {} x{}", i.location, i.components);
        }
        println!("  signature {:?}", program.inputs);
        let textures: Vec<String> = program.variables.iter().filter(|v| v.name.starts_with("g_t")).map(|v| format!("{}:{}", v.name, v.color_space)).collect();
        println!("  texture color spaces {textures:?}");
        let values = program.values(&params, &values);
        let layout = program.layout(combo, 0);
        let name_of = |v: usize| program.variables.get(v).map_or("?", |x| x.name.as_str());
        for b in &reflection.bindings {
            let named: Vec<String> = layout
                .resources
                .iter()
                .filter(|r| r.set == b.set && (r.slot + 30 == b.binding || r.slot + 14 == b.binding))
                .map(|r| format!("{}#{}={:?}", name_of(r.variable), r.variable, values.get(r.variable).map(|v| v[0])))
                .collect();
            println!("  set {} binding {} {:?} {named:?}", b.set, b.binding, std::mem::discriminant(&b.kind));
            if let spirv::BindingKind::Uniform { size, members } = &b.kind {
                println!("    size {size}");
                for m in members {
                    let var = layout.constants.iter().find(|c| c.1 * 4 == m.offset).map(|c| c.0);
                    let value = var.and_then(|v| values.get(v));
                    println!("    {} @{} {}x{} = {value:?}", var.map_or("?", name_of), m.offset, if m.float { "f" } else { "i" }, m.components);
                }
            }
        }
    }
    Ok(())
}

/// A software-rasterized view of `model`: orthographic along its thinnest axis, textured, lit
/// by the normal's angle to the view.
fn preview(model: &Model, textures: &HashMap<String, Option<Texture>>, size: u32) -> Result<image::RgbaImage, Box<dyn std::error::Error>> {
    let all = model.meshes.iter().flat_map(|m| m.vertex_buffers.iter().flatten());
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for v in all {
        for k in 0..3 {
            lo[k] = lo[k].min(v.position[k]);
            hi[k] = hi[k].max(v.position[k]);
        }
    }
    let extent = [0, 1, 2].map(|k| hi[k] - lo[k]);
    let depth_axis = (0..3).min_by(|&a, &b| extent[a].total_cmp(&extent[b])).unwrap_or(2);
    let (ax, ay) = match depth_axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let scale = (size as f32 * 0.9) / extent[ax].max(extent[ay]).max(1e-3);
    let (cx, cy) = ((lo[ax] + hi[ax]) / 2.0, (lo[ay] + hi[ay]) / 2.0);
    let project = |p: [f32; 3]| [(p[ax] - cx) * scale + size as f32 / 2.0, size as f32 / 2.0 - (p[ay] - cy) * scale, p[depth_axis]];
    let mut img = image::RgbaImage::from_pixel(size, size, image::Rgba([40, 40, 48, 255]));
    let mut zbuf = vec![f32::MIN; (size * size) as usize];
    for mesh in &model.meshes {
        for d in &mesh.draws {
            let (Some(vb), Some(ib)) = (mesh.vertex_buffers.get(d.vertex_buffer), mesh.index_buffers.get(d.index_buffer)) else { continue };
            let tex = textures.get(&d.material).and_then(Option::as_ref);
            let range = d.start_index as usize..(d.start_index + d.index_count) as usize;
            for tri in ib.get(range).unwrap_or_default().chunks_exact(3) {
                let v: Vec<_> = tri.iter().filter_map(|&i| vb.get((i + d.base_vertex) as usize)).collect();
                if v.len() != 3 {
                    continue;
                }
                let p = [project(v[0].position), project(v[1].position), project(v[2].position)];
                let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
                if area.abs() < 1e-6 {
                    continue;
                }
                let x0 = p.iter().map(|q| q[0]).fold(f32::MAX, f32::min).max(0.0) as u32;
                let x1 = (p.iter().map(|q| q[0]).fold(f32::MIN, f32::max).min(size as f32 - 1.0)) as u32;
                let y0 = p.iter().map(|q| q[1]).fold(f32::MAX, f32::min).max(0.0) as u32;
                let y1 = (p.iter().map(|q| q[1]).fold(f32::MIN, f32::max).min(size as f32 - 1.0)) as u32;
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                        let w0 = ((p[1][0] - px) * (p[2][1] - py) - (p[2][0] - px) * (p[1][1] - py)) / area;
                        let w1 = ((p[2][0] - px) * (p[0][1] - py) - (p[0][0] - px) * (p[2][1] - py)) / area;
                        let w2 = 1.0 - w0 - w1;
                        if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                            continue;
                        }
                        let z = w0 * p[0][2] + w1 * p[1][2] + w2 * p[2][2];
                        let at = (y * size + x) as usize;
                        if z <= zbuf[at] {
                            continue;
                        }
                        zbuf[at] = z;
                        let n = [0, 1, 2].map(|k| w0 * v[0].normal[k] + w1 * v[1].normal[k] + w2 * v[2].normal[k]);
                        let light = (n[depth_axis].abs() * 0.75 + 0.25).min(1.0);
                        let color = tex.map_or([200, 200, 200], |t| {
                            let u = w0 * v[0].uv[0] + w1 * v[1].uv[0] + w2 * v[2].uv[0];
                            let vv = w0 * v[0].uv[1] + w1 * v[1].uv[1] + w2 * v[2].uv[1];
                            let tx = ((u.rem_euclid(1.0)) * t.width as f32) as usize % t.width as usize;
                            let ty = ((vv.rem_euclid(1.0)) * t.height as f32) as usize % t.height as usize;
                            let i = (ty * t.width as usize + tx) * 4;
                            [t.rgba[i], t.rgba[i + 1], t.rgba[i + 2]]
                        });
                        img.put_pixel(x, y, image::Rgba([0, 1, 2].map(|k| (f32::from(color[k]) * light) as u8).into_iter().chain([255]).collect::<Vec<_>>().try_into().unwrap_or([0, 0, 0, 255])));
                    }
                }
            }
        }
    }
    Ok(img)
}
