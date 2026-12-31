//! A CS2 map's own files as a [`Desc`]: its world node's models, each uploaded once and placed
//! per object; its materials as CS2's shaders take them; and its lighting from its baked
//! textures and its entities (the sun, the light probe volumes, the cubemap fog, the master
//! post-processing volume, the sky).

mod lights;

use std::collections::HashMap;
use std::path::PathBuf;

use cs2_assets::kv3::{self, Value};
use cs2_assets::{Material as Vmat, Model, Vpk, install, read_resource};
use glam::{EulerRot, Mat3, Mat4, Vec3, Vec4};

use super::scene::{Draws, NO_SHADOWS, STATIC_ENVMAP, Scene};
use super::{ALPHA_TEST, Bloom, Curve, DETAIL, DONT_FLIP, Desc, DrawCall, Effect, EnvMap, EnvMaps, EnvShape, Fog, GradientFog, Instance, Kind, LAYERS, Lighting, LocalContrast, Lut, Map, Material, NO_SPECULAR_AT_FULL_ROUGHNESS, OVERLAY, Params, Point, Post, ProbeVolume, Probes, SPECULAR_DIRECT, SPECULAR_INDIRECT, Shader, Sun, TINT_MASK, TWO_SIDED, Texture, Vertex, Vignette, cables, complex, effects, environment, environment_blend, foliage, glass, overlay, parallax, simple, vertexlit, water, wind};
use crate::{Targets, vfx};

use crate::shadows::AutoExposure;

impl Map {
    /// CS2's map `name` (`de_dust2`) from the installed CS2, drawn into `targets`, its shadows
    /// in `shadows` (shared with the models drawn in it).
    pub fn load(device: &wgpu::Device, queue: &wgpu::Queue, targets: Targets, name: &str, shadows: std::sync::Arc<crate::shadows::Shadows>) -> cs2_assets::Result<Self> {
        Self::load_without(device, queue, targets, name, shadows, &|_| false)
    }

    /// As [`Map::load`], the lights `off` names (by their entity's name) dark to begin with: the
    /// ones a screen's script turns off as it shows the map (the entity input `Disable`).
    pub fn load_without(device: &wgpu::Device, queue: &wgpu::Queue, targets: Targets, name: &str, shadows: std::sync::Arc<crate::shadows::Shadows>, off: &dyn Fn(&str) -> bool) -> cs2_assets::Result<Self> {
        let map = scene(name)?;
        let desc = read(&map.vpk, name, &map)?;
        let map = Map::new(device, queue, targets, &map.vpk, desc, shadows);
        map.set_lights(&|name, _| if off(name) { None } else { Some(1.0) });
        Ok(map)
    }
}

/// A sun's width in the sky where its `light_environment` names none [INFERENCE: de_dust2's and
/// de_inferno's name 0.25 and 0.3, de_ancient's 1; the entity's own default is not read].
pub(crate) const SUN_ANGULAR_DIAMETER: f32 = 0.25;

/// CS2's install's game folder (`game/csgo`).
fn game() -> cs2_assets::Result<PathBuf> {
    let main = install::main_package().ok_or_else(|| cs2_assets::Error::NotFound("Counter-Strike 2 (set CS2_DIR)".to_owned()))?;
    Ok(main.parent().map_or_else(PathBuf::new, |p| p.to_path_buf()))
}

/// A CS2 map read: its packages (its own, its prefabs', the game's), its scene with the entities
/// of the prefab maps it instances after its own (a skybox prefab holds a map's sun and sky),
/// and its 3D skybox: the skybox prefab's scene and where it puts it in the map (`sky_camera`'s
/// origin and scale: a point `p` of it shows at `(p − origin) × scale`), its entities' place among
/// the scene's.
struct Cs2Map {
    vpk: Vpk,
    scene: Scene,
    skybox: Option<(Scene, Mat4)>,
    sky_entities: std::ops::Range<usize>,
}

fn scene(name: &str) -> cs2_assets::Result<Cs2Map> {
    let game = game()?;
    let path = format!("maps/{name}");
    let mut vpk = Vpk::open(&game.join(format!("{path}.vpk")))?.then(cs2_assets::package()?);
    let mut scene = Scene::read(&vpk, &path)?;
    let mut skybox = None;
    let mut sky_entities = 0..0;
    for prefab in scene.prefabs.clone() {
        let path = prefab.trim_end_matches(".vmap");
        match Vpk::open(&game.join(format!("{path}.vpk"))) {
            Ok(own) => vpk = vpk.then(own),
            Err(e) => {
                log::warn!("CS2 map {name}: prefab {prefab}: {e}");
                continue;
            }
        }
        let p = match Scene::read(&vpk, path) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("CS2 map {name}: prefab {prefab}: {e}");
                continue;
            }
        };
        let camera = p.entity("sky_camera").map(|c| (vec3_of(c, "origin").unwrap_or(Vec3::ZERO), number(c, "scale").unwrap_or(16.0)));
        let first = scene.entities.len();
        scene.entities.extend(p.entities.iter().cloned());
        if let Some((origin, scale)) = camera.filter(|_| skybox.is_none()) {
            log::info!("CS2 map {name}: 3D skybox {prefab}, {} objects, ×{scale} from {origin}", p.objects.len());
            sky_entities = first..scene.entities.len();
            skybox = Some((p, Mat4::from_scale(Vec3::splat(scale)) * Mat4::from_translation(-origin)));
        }
    }
    Ok(Cs2Map { vpk, scene, skybox, sky_entities })
}

/// What CS2 bakes a map's light with besides its lighting: the sun's bounced light's scale
/// (`bouncescale`), the sky's light (`skycolor` at `skyintensity`, linear) and its bounced
/// light's scale (`skybouncescale`).
#[derive(Debug, Clone, Copy)]
pub struct Baking {
    pub sun_bounce: f32,
    pub sky: Vec3,
    pub sky_bounce: f32,
    /// The mean colour (linear) of the world's lightmapped materials: their colour textures'
    /// averages (`reflectivity`), over the materials the map refers to; `None` without any.
    pub albedo: Option<Vec3>,
}

/// The lighting of CS2's map `name` alone (its sun, light around, per-pixel lights, fog,
/// post-processing and sky; no baked textures, no probes) and what its light was baked with,
/// for a scene of the caller's standing in for it.
pub fn lighting_of(name: &str) -> cs2_assets::Result<(Lighting, Baking)> {
    let Cs2Map { vpk, scene, .. } = scene(name)?;
    let lighting = Lighting { irradiance: None, directional: None, shadows: None, probes: None, env_maps: None, ..entity_lighting(&scene, &vpk) };
    let sun = scene.entity("light_environment");
    let n = |k: &str, default: f32| sun.and_then(|s| number(s, k)).unwrap_or(default);
    let sky = sun.and_then(|s| vec3_of(s, "skycolor")).unwrap_or(Vec3::ZERO) / 255.0;
    let sky = Vec3::new(srgb_to_linear(sky.x), srgb_to_linear(sky.y), srgb_to_linear(sky.z)) * n("skyintensity", 1.0);
    Ok((lighting, Baking { sun_bounce: n("bouncescale", 1.0), sky, sky_bounce: n("skybouncescale", 1.0), albedo: world_albedo(&vpk, name)? }))
}

/// The mean colour of map `name`'s lightmapped materials (`csgo_lightmappedgeneric`'s colour
/// textures' averages, those that have one).
fn world_albedo(vpk: &Vpk, name: &str) -> cs2_assets::Result<Option<Vec3>> {
    let refs = read_resource(vpk, &format!("maps/{name}.vmap"))?.references()?;
    let colours: Vec<Vec3> = refs
        .iter()
        .filter(|r| r.ends_with(".vmat"))
        .filter_map(|r| read_resource(vpk, r).and_then(|res| Vmat::parse(&res)).ok())
        .filter(|m| m.shader == "csgo_lightmappedgeneric.vfx")
        .filter_map(|m| read_resource(vpk, m.texture("g_tColor")?).and_then(|r| cs2_assets::texture::reflectivity(&r)).ok())
        .map(|c| Vec3::new(c[0], c[1], c[2]))
        .filter(|c| c.max_element() > 0.0)
        .collect();
    Ok((!colours.is_empty()).then(|| colours.iter().copied().sum::<Vec3>() / colours.len() as f32))
}

/// A CS2 map's description from its files: its objects, and its 3D skybox's put where it shows
/// (drawn behind the map; lit by the probes' fallback, its own lightmaps not read).
fn read(vpk: &Vpk, name: &str, map: &Cs2Map) -> cs2_assets::Result<Desc> {
    let scene = &map.scene;
    let env_maps = env_maps(scene, vpk);
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    let mut models: HashMap<String, Option<Uploaded>> = HashMap::new();
    let mut instances: Vec<Instance> = Vec::new();
    let mut placed: Vec<(String, bool, u32, u32, i32, u32)> = Vec::new();
    let skybox = map.skybox.iter().flat_map(|(s, to_map)| s.objects.iter().map(move |o| (o, *to_map, true)));
    for (object, to_map, sky) in scene.objects.iter().map(|o| (o, Mat4::IDENTITY, false)).chain(skybox) {
        let model = models.entry(object.model.clone()).or_insert_with(|| model(vpk, &object.model, &mut vertices, &mut indices));
        let Some(model) = model else { continue };
        // Its environment map, when bound once (of the map's own objects): the one chosen at its
        // lighting origin, else at its world bounds' centre.
        let env = env_maps.as_ref().filter(|_| !sky && object.flags & STATIC_ENVMAP != 0).and_then(|e| {
            let union = |boxes: &mut dyn Iterator<Item = (Vec3, Vec3)>| boxes.filter(|(lo, hi)| lo.cmple(*hi).all()).fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(a, b), (lo, hi)| (a.min(lo), b.max(hi)));
            let (at, (lo, hi)) = match &object.draws {
                Draws::All(at) => (*at, placed_box(*at, union(&mut model.bounds.iter().copied()))),
                Draws::Some(list) => (Mat4::IDENTITY, union(&mut list.iter().filter_map(|&(d, at, ..)| Some(placed_box(at, *model.bounds.get(d)?))))),
            };
            let origin = object.lighting_origin.map_or((lo + hi) * 0.5, |o| at.transform_point3(o));
            choose_env_map(&e.maps, origin)
        });
        let mut place = |draw: usize, transform: Mat4, tint: [f32; 4], flags: u32| {
            let Some((material, first, count, base)) = model.draws.get(draw) else { return };
            instances.push(Instance { transform: to_map * transform, tint: [0, 1, 2, 3].map(|k| tint[k] * object.tint[k]), moving: false, sky, casts_shadows: flags & NO_SHADOWS == 0, env });
            placed.push((material.clone(), model.lightmapped && !sky, *first, *count, *base, instances.len() as u32 - 1));
        };
        match &object.draws {
            Draws::All(at) => (0..model.draws.len()).for_each(|d| place(d, *at, [1.0; 4], object.flags)),
            Draws::Some(list) => list.iter().for_each(|&(d, at, tint, flags)| place(d, at, tint, flags)),
        }
    }
    // The ropes: the map's (its skybox prefab's in its 3D skybox, as simulated there), cast into
    // the shadow maps (`r_particle_cables_cast_shadows` 1, the high preset's) [INFERENCE: as
    // drawn, not by `rope_shadowdepth.vmat`'s own program].
    let mut groups: Vec<(Vec<&Value>, Mat4, bool)> = vec![(scene.entities.iter().enumerate().filter(|(i, _)| !map.sky_entities.contains(i)).map(|(_, e)| e).collect(), Mat4::IDENTITY, false)];
    if let Some((sky, to_map)) = &map.skybox {
        groups.push((sky.entities.iter().collect(), *to_map, true));
    }
    for (entities, to_map, sky) in groups {
        let ropes = ropes(vpk, &entities, &mut vertices, &mut indices);
        if !ropes.is_empty() {
            instances.push(Instance { transform: to_map, tint: [1.0; 4], moving: false, sky, casts_shadows: true, env: None });
            let at = instances.len() as u32 - 1;
            placed.extend(ropes.into_iter().map(|(material, first, count)| (material, false, first, count, 0, at)));
        }
    }
    let mut materials: Vec<Material> = Vec::new();
    let mut by_path: HashMap<(String, bool), Option<usize>> = HashMap::new();
    let mut draws = Vec::new();
    let mut shaders = vfx::Library::new();
    for (path, lightmapped, first_index, count, base_vertex, instance) in placed {
        let material = *by_path.entry((path.clone(), lightmapped)).or_insert_with(|| {
            materials.push(material(vpk, &mut shaders, &path, lightmapped)?);
            Some(materials.len() - 1)
        });
        if let Some(material) = material {
            draws.push(DrawCall { material, first_index, count, base_vertex, instance, turns: None });
        }
    }
    log::info!("CS2 map {name}: {} objects, {} environment maps ({} instances bound to one)", scene.objects.len(), env_maps.as_ref().map_or(0, |e| e.maps.len()), instances.iter().filter(|i| i.env.is_some()).count());
    let lighting = Lighting {
        lightmap_scale: scene.baked.uv_scale,
        irradiance: scene.baked.irradiance.clone().map(|path| Texture::Resource { path, srgb: false }),
        directional: scene.baked.directional.clone().map(|path| Texture::Resource { path, srgb: false }),
        shadows: scene.baked.shadows.clone().map(|path| Texture::Resource { path, srgb: false }),
        probes: probes(scene),
        env_maps,
        ..entity_lighting(scene, vpk)
    };
    // The particle systems it places, those started with the map.
    let effects = scene
        .entities
        .iter()
        .filter(|e| e.str("classname") == Some("info_particle_system") && e.get("start_active").and_then(Value::as_bool) != Some(false))
        .filter_map(|e| Some(Effect { system: e.str("effect_name")?.to_owned(), origin: vec3_of(e, "origin")?, rotation: rotation(vec3_of(e, "angles").unwrap_or(Vec3::ZERO)) }))
        .collect();
    // Where players start (the spawns' places and angles).
    let spawns = scene
        .entities
        .iter()
        .filter(|e| matches!(e.str("classname"), Some("info_player_terrorist" | "info_player_counterterrorist" | "info_player_start")))
        .filter_map(|e| Some((vec3_of(e, "origin")?, vec3_of(e, "angles").unwrap_or(Vec3::ZERO))))
        .collect();
    // The cameras and the preview models (characters, items) a menu's scene names, and where it has
    // the pet, which has no name.
    let points = scene
        .entities
        .iter()
        .filter_map(|e| {
            let class = e.str("classname")?;
            let name = match class {
                "point_camera_vertical_fov" | "csgo_player_previewmodel" | "csgo_item_previewmodel" => e.str("targetname")?,
                "cs_pet_placement" => class,
                _ => return None,
            };
            Some(Point { name: name.strip_prefix("[PR#]").unwrap_or(name).to_owned(), origin: vec3_of(e, "origin")?, angles: vec3_of(e, "angles").unwrap_or(Vec3::ZERO), fov: number(e, "VerticalFOV"), lens: lens(e) })
        })
        .collect();
    Ok(Desc { vertices, indices, instances, materials, draws, lighting, effects, spawns, points })
}

/// A model's draws in the shared buffers (each with its vertices' bounds in model space), and
/// whether its vertices carry lightmap UVs.
struct Uploaded {
    draws: Vec<(String, u32, u32, i32)>,
    bounds: Vec<(Vec3, Vec3)>,
    lightmapped: bool,
}

/// A model's level-of-detail-0 draws appended to the shared buffers; `None` when it cannot be
/// read.
fn model(vpk: &Vpk, path: &str, vertices: &mut Vec<Vertex>, indices: &mut Vec<u32>) -> Option<Uploaded> {
    let model = read_resource(vpk, path).and_then(|r| Model::parse(&r)).map_err(|e| log::warn!("CS2 map model {path}: {e}")).ok()?;
    let mut draws = Vec::new();
    let mut bounds = Vec::new();
    let mut lightmapped = false;
    for mesh in model.meshes.iter().filter(|m| m.lod_mask & 1 != 0) {
        let mut starts = Vec::with_capacity(mesh.vertex_buffers.len());
        for set in &mesh.vertex_buffers {
            starts.push(vertices.len() as i32);
            lightmapped |= set.iter().any(|v| v.lightmap != [0.0, 0.0]);
            let unorm8 = |c: [f32; 4]| c.map(|c| (c * 255.0).round() as u8);
            vertices.extend(set.iter().map(|v| Vertex { position: v.position, normal: v.normal, tangent: v.tangent, uv: v.uv, lightmap: v.lightmap, paint: unorm8(v.paint), uv2: v.uv2, color: unorm8(v.color) }));
        }
        let mut index_starts = Vec::with_capacity(mesh.index_buffers.len());
        for ib in &mesh.index_buffers {
            index_starts.push(indices.len() as u32);
            indices.extend_from_slice(ib);
        }
        for d in &mesh.draws {
            let (Some(&base), Some(&first)) = (starts.get(d.vertex_buffer), index_starts.get(d.index_buffer)) else { continue };
            let (first, base) = (first + d.start_index, base + d.base_vertex as i32);
            draws.push((d.material.clone(), first, d.index_count, base));
            let used = indices.get(first as usize..(first + d.index_count) as usize).unwrap_or_default();
            let points = used.iter().filter_map(|&i| vertices.get((base + i as i32) as usize)).map(|v| Vec3::from(v.position));
            bounds.push(points.fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), p| (lo.min(p), hi.max(p))));
        }
    }
    Some(Uploaded { draws, bounds, lightmapped })
}

/// The world box of the model space box `(lo, hi)` placed by `at`.
fn placed_box(at: Mat4, (lo, hi): (Vec3, Vec3)) -> (Vec3, Vec3) {
    (0..8).map(|k| at.transform_point3(Vec3::new(if k & 1 == 0 { lo.x } else { hi.x }, if k & 2 == 0 { lo.y } else { hi.y }, if k & 4 == 0 { lo.z } else { hi.z }))).fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(a, b), p| (a.min(p), b.max(p)))
}

/// A material as CS2's shaders take it (its shader's own module where ported, its constants
/// from the shader's programs in `shaders`), or `None` for one the game never shows (tool
/// materials).
fn material(vpk: &Vpk, shaders: &mut vfx::Library, path: &str, lightmapped: bool) -> Option<Material> {
    let m = read_resource(vpk, path).and_then(|r| Vmat::parse(&r)).map_err(|e| log::warn!("CS2 map material {path}: {e}")).ok()?;
    let shader = m.shader.trim_end_matches(".vfx");
    let int = |name: &str| m.ints.iter().find(|(k, _)| k == name).map(|(_, v)| *v);
    let float = |name: &str, default: f32| m.floats.iter().find(|(k, _)| k == name).map_or(default, |(_, v)| *v);
    let vector = |name: &str, default: [f32; 4]| m.vectors.iter().find(|(k, _)| k == name).map_or(default, |(_, v)| *v);
    let translucent = int("F_TRANSLUCENT").unwrap_or(0) != 0 || int("F_BLEND_MODE").unwrap_or(0) != 0;
    let kind_lit = if lightmapped { Kind::Lightmapped } else { Kind::Probed };
    let address = ["g_nTextureAddressModeU", "g_nTextureAddressModeV"].map(|n| int(n).map_or(0, |v| v.clamp(0, 4) as u32));
    if !path.starts_with("materials/tools/") && matches!(shader, "csgo_environment" | "csgo_environment_blend" | "csgo_foliage" | "csgo_complex" | "csgo_static_overlay" | "csgo_vertexlitgeneric" | "csgo_simple" | "csgo_simple_3layer_parallax" | "csgo_glass" | "csgo_water_fancy" | "cables" | "csgo_effects" | "csgo_unlitgeneric") {
        let own = shaders.shader(shader).and_then(|s| match shader {
            "csgo_environment" => environment::Material::new(&s, &m, lightmapped, vpk).map(|e| Shader::Environment(Box::new(e))),
            "csgo_environment_blend" => environment_blend::Material::new(&s, &m, lightmapped, vpk).map(|e| Shader::EnvironmentBlend(Box::new(e))),
            "csgo_foliage" => foliage::Material::new(&s, &m, lightmapped, vpk).map(|e| Shader::Foliage(Box::new(e))),
            "csgo_complex" => complex::Material::new(&s, &m, lightmapped, vpk).map(|e| Shader::Complex(Box::new(e))),
            "csgo_static_overlay" => overlay::Material::new(&s, &m, lightmapped, vpk).map(|e| Shader::Overlay(Box::new(e))),
            "csgo_vertexlitgeneric" => vertexlit::Material::new(&s, &m, lightmapped, vpk).map(|e| Shader::VertexLit(Box::new(e))),
            "csgo_simple" => simple::Material::new(&s, &m, lightmapped, vpk).map(|e| Shader::Simple(Box::new(e))),
            "csgo_simple_3layer_parallax" => parallax::Material::new(&s, &m, lightmapped, vpk).map(|e| Shader::Parallax(Box::new(e))),
            "csgo_glass" => glass::Material::new(&s, &m, lightmapped, vpk).map(|e| Shader::Glass(Box::new(e))),
            "cables" => cables::Material::new(&s, &m, vpk).map(|e| Shader::Cables(Box::new(e))),
            "csgo_effects" => effects::Material::new(&s, &m, vpk).map(|e| Shader::Effects(Box::new(e))),
            "csgo_unlitgeneric" => effects::Unlit::new(&s, &m, vpk).map(|e| Shader::Unlit(Box::new(e))),
            _ => water::Material::new(&s, &m, lightmapped, vpk).map(|e| Shader::Water(Box::new(e))),
        });
        match own {
            Some(shader) => return Some(Material { kind: kind_lit, translucent, shader, address }),
            None => log::warn!("CS2 map material {path}: no {shader} program for it; drawn as the generic shader"),
        }
    }
    let kind = match shader {
        "generic" | "tools_sprite" => return None,
        _ if path.starts_with("materials/tools/") => return None,
        "csgo_black_unlit" => Kind::Black,
        "csgo_effects" | "csgo_unlitgeneric" => Kind::Unlit,
        _ if lightmapped => Kind::Lightmapped,
        _ => Kind::Probed,
    };
    let layers = int("F_LAYERS").unwrap_or(0) > 0 && shader == "csgo_lightmappedgeneric";
    let mut flags = 0;
    if int("F_ALPHA_TEST").unwrap_or(0) != 0 {
        flags |= ALPHA_TEST;
    }
    if int("F_TINT_MASK").unwrap_or(0) != 0 {
        flags |= TINT_MASK;
    }
    // csgo_lightmappedgeneric's rule: the direct specular requires the indirect.
    let indirect = int("F_SPECULAR_INDIRECT").unwrap_or(0) != 0;
    if indirect {
        flags |= SPECULAR_INDIRECT;
    }
    if indirect && int("F_SPECULAR_DIRECT").unwrap_or(0) != 0 {
        flags |= SPECULAR_DIRECT;
    }
    if int("F_DONT_FLIP_BACKFACE_NORMALS").unwrap_or(0) != 0 {
        flags |= DONT_FLIP;
    }
    if int("F_NO_SPECULAR_AT_FULL_ROUGHNESS").unwrap_or(0) != 0 {
        flags |= NO_SPECULAR_AT_FULL_ROUGHNESS;
    }
    if layers {
        flags |= LAYERS;
    }
    let overlay = shader == "csgo_static_overlay";
    // csgo_lightmappedgeneric's `F_OVERLAY` (its `S_OVERLAY` combo) is drawn with the overlays'
    // depth bias, blended only by its own `F_TRANSLUCENT`.
    if overlay || int("F_OVERLAY").unwrap_or(0) != 0 {
        flags |= OVERLAY;
    }
    if int("F_RENDER_BACKFACES").unwrap_or(0) != 0 {
        flags |= TWO_SIDED;
    }
    // The vertex program's expressions (the texture transforms from their scales, offsets and
    // rotations; the detail's; the overlay's lift) for csgo_lightmappedgeneric.
    let values = (shader == "csgo_lightmappedgeneric").then(|| shaders.shader(shader)).flatten().and_then(|s| environment::Values::new(&s, &m, vpk));
    let mut xforms = Params::default().xforms;
    let mut detail = Params::default().detail;
    let mut detail_scale = Params::default().detail_scale;
    if let Some(v) = &values {
        let names = ["g_vLayer1TexCoordXform", "g_vLayer1NormalTexCoordXform", "g_vLayer2TexCoordXform", "g_vLayer2NormalTexCoordXform", "g_vBlendModulateTexCoordXform"];
        if int("F_TEXTURETRANSFORMS").unwrap_or(0) != 0 {
            for (k, name) in names.iter().enumerate() {
                xforms[2 * k] = v.vs4(&format!("{name}0"));
                xforms[2 * k + 1] = v.vs4(&format!("{name}1"));
            }
        }
        if int("F_DETAILTEXTURE").unwrap_or(0) != 0 {
            flags |= DETAIL;
            detail = v.four("g_vLayer1DetailTintAndBlend");
            let s = v.vs4("g_vLayer1DetailScale");
            detail_scale = [s[0], s[1], 0.0, 0.0];
        }
        detail_scale[2] = v.vs4("g_flOverlayLift")[0];
    }
    let params = Params {
        flags,
        fancy: if layers { int("F_FANCY_BLENDING").unwrap_or(0) as i32 } else { 0 },
        tint1: vector("g_vLayer1Tint", [1.0; 4]),
        tint2: vector("g_vLayer2Tint", [1.0; 4]),
        color_tint: vector("g_vColorTint", [1.0; 4]),
        border_tint: vector("g_vLayerBorderTint", [1.0; 4]),
        blend: [float("g_flBlendSoftness", 0.0), float("g_flLayerBorderStrength", 0.0), float("g_flLayerBorderOffset", 0.0), float("g_flLayerBorderSoftness", 0.0)],
        bevel: [float("g_flBevelBlendWidth", 0.0), float("g_flBevelBlendSharpness", 0.0), float("g_flBevelBlendStrength", 0.0), float("g_flMetalness", 0.0)],
        misc: [float("g_flModelTintAmount", 1.0), float("g_flOpacityScale", 1.0), float("g_flAlphaTestReference", 0.5), float("g_flVertexColorOpacityScale", 1.0)],
        xforms,
        detail,
        detail_scale,
    };
    let tex = |names: &[&str], srgb: bool, fallback: [u8; 4]| {
        names.iter().find_map(|n| m.textures.iter().find(|(k, _)| k == n)).map_or(Texture::Solid { rgba: fallback, srgb }, |(_, path)| Texture::Resource { path: path.clone(), srgb })
    };
    let flat = [128, 128, 255, 255];
    Some(Material {
        kind,
        translucent: translucent || kind == Kind::Unlit || overlay,
        address,
        shader: Shader::Generic {
            params: Box::new(params),
            textures: Box::new([
                tex(&["g_tColor", "g_tLayer1Color", "g_tColor1"], true, [255; 4]),
                tex(&["g_tLayer1NormalRoughness", "g_tNormal", "g_tNormalRoughness"], false, flat),
                tex(&["g_tLayer1AmbientOcclusion", "g_tAmbientOcclusion"], false, [255; 4]),
                tex(&["g_tLayer2Color", "g_tColor2"], true, [255; 4]),
                tex(&["g_tLayer2NormalRoughness", "g_tNormal2"], false, flat),
                tex(&["g_tLayer2AmbientOcclusion"], false, [255; 4]),
                tex(&["g_tBlendModulation"], false, [0, 128, 0, 0]),
                tex(&["g_tLayer1Detail"], false, [128, 128, 128, 255]),
            ]),
        },
    })
}

/// A Source angle triple (`pitch yaw roll`, degrees) as a rotation.
/// A camera entity's depth of field (`dof_enabled` and its distances; a camera without them
/// has none).
fn lens(e: &Value) -> Option<crate::dof::Lens> {
    if e.get("dof_enabled").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    Some(crate::dof::Lens {
        near_blurry: number(e, "dof_near_blurry")?,
        near_crisp: number(e, "dof_near_crisp")?,
        far_crisp: number(e, "dof_far_crisp")?,
        far_blurry: number(e, "dof_far_blurry")?,
        tilt_to_ground: number(e, "dof_tilt_to_ground").unwrap_or(0.0),
    })
}

fn rotation(angles: Vec3) -> Mat3 {
    Mat3::from_euler(EulerRot::ZYX, angles.y.to_radians(), angles.x.to_radians(), angles.z.to_radians())
}

fn vec3_of(e: &Value, key: &str) -> Option<Vec3> {
    let v = e.get(key)?;
    let f: Vec<f32> = match v.as_str() {
        Some(s) => s.split_whitespace().filter_map(|x| x.parse().ok()).collect(),
        None => e.floats(key),
    };
    Some(Vec3::new(*f.first()?, *f.get(1)?, *f.get(2)?))
}

fn number(e: &Value, key: &str) -> Option<f32> {
    let v = e.get(key)?;
    v.as_f64().map(|f| f as f32).or_else(|| v.as_str()?.trim().parse().ok())
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// The lighting the map's entities give: the sun (`light_environment`), the light around where
/// no probe reaches, the cubemap fog, the master post-processing volume, the sky and the wind
/// (`env_wind`).
fn entity_lighting(scene: &Scene, vpk: &Vpk) -> Lighting {
    let mut l = Lighting {
        sun: None,
        ambient: [[0.0; 4]; 3],
        lightmap_scale: [1.0, 1.0],
        irradiance: None,
        directional: None,
        shadows: None,
        probes: None,
        env_maps: None,
        lights: Vec::new(),
        light_names: Vec::new(),
        sun_brightness: 1.0,
        fog: scene.entity("env_cubemap_fog").map(|e| fog(e, vpk)),
        gradient_fog: scene.entity("env_gradient_fog").filter(|e| e.get("StartDisabled").and_then(Value::as_bool) != Some(true)).and_then(gradient_fog),
        post: Post::default(),
        sky: scene.entity("env_sky").and_then(|e| e.str("skyname")).map(str::to_owned),
        wind: scene.entity("env_wind").map(env_wind),
    };
    // (The gradient fog at the map's own scale: [INFERENCE] client.dll's 1 / `sky_camera` scale
    // (`sub_180B184D0`) is for its fog in the 3D skybox's units.)
    for (name, brightness, light) in lights::lights(scene) {
        l.light_names.push((name, brightness));
        l.lights.push(light);
    }
    if let Some(sun) = scene.entity("light_environment") {
        let angles = vec3_of(sun, "angles").unwrap_or(Vec3::new(50.0, 0.0, 0.0));
        let color = vec3_of(sun, "color").unwrap_or(Vec3::splat(255.0)) / 255.0;
        l.sun_brightness = number(sun, "brightness").unwrap_or(1.0);
        let brightness = l.sun_brightness * number(sun, "brightnessscale").unwrap_or(1.0);
        l.sun = Some(Sun {
            towards: -(rotation(angles) * Vec3::X),
            color: Vec3::new(srgb_to_linear(color.x), srgb_to_linear(color.y), srgb_to_linear(color.z)) * brightness,
            shadow_channel: number(sun, "bakedshadowindex").filter(|c| *c >= 0.0).map(|c| c as u32),
            min_roughness: number(sun, "minroughness").unwrap_or(0.0),
            angular_diameter: number(sun, "angulardiameter").unwrap_or(SUN_ANGULAR_DIAMETER),
        });
        // [INFERENCE] the light around where no probe volume reaches: the sky's.
        let sky = vec3_of(sun, "skycolor").unwrap_or(Vec3::ZERO) / 255.0;
        let intensity = number(sun, "skyintensity").unwrap_or(1.0);
        l.ambient = [[0.0, 0.0, 0.0, srgb_to_linear(sky.x) * intensity], [0.0, 0.0, 0.0, srgb_to_linear(sky.y) * intensity], [0.0, 0.0, 0.0, srgb_to_linear(sky.z) * intensity]];
    }
    if let Some(post) = scene.entities.iter().find(|e| e.str("classname") == Some("post_processing_volume") && e.get("master").and_then(Value::as_bool) != Some(false) && e.get("StartDisabled").and_then(Value::as_bool) != Some(true)) {
        // C_PostProcessingVolume (sub_18029BF60): with its exposure control on, its limits (a
        // limit of 0 or less: 2 to its log limit), 2 to its compensation, its speeds and
        // smoothing range into the tonemap system; else CS2's defaults.
        let auto = if post.get("enableexposure").and_then(Value::as_bool) != Some(false) {
            let n = |k: &str, default: f32| number(post, k).unwrap_or(default);
            let limit = |k: &str, log: &str, default: f32| Some(n(k, default)).filter(|v| *v > 0.0).unwrap_or_else(|| 2f32.powf(n(log, 0.0)));
            AutoExposure {
                min: limit("minexposure", "minlogexposure", 1.0),
                max: limit("maxexposure", "maxlogexposure", 1.0),
                compensation: 2f32.powf(n("exposurecompensation", 0.0)),
                up: n("exposurespeedup", 1.0),
                down: n("exposurespeeddown", 1.0),
                smoothing: n("exposuresmoothingrange", 100.0),
            }
        } else {
            AutoExposure::default()
        };
        if let Some(data) = post.str("postprocessing").and_then(|p| read_resource(vpk, p).ok()).and_then(|r| kv3::parse(r.data(b"DATA")?).ok()) {
            l.post = post_processing(&data, auto);
        } else {
            l.post.auto = auto;
        }
    }
    l
}

/// An `env_wind`'s keys (C_EnvWind's networked `CEnvWindShared`; its yaw whole degrees, as
/// `sub_180B12DB0` hands it on).
fn env_wind(e: &Value) -> wind::EnvWind {
    let int = |k: &str| number(e, k).unwrap_or(0.0) as i32;
    wind::EnvWind {
        wind: (int("minwind"), int("maxwind")),
        gust: (int("mingust"), int("maxgust")),
        min_gust_delay: number(e, "mingustdelay").unwrap_or(0.0),
        max_gust_delay: number(e, "maxgustdelay").unwrap_or(0.0),
        gust_duration: number(e, "gustduration").unwrap_or(0.0),
        gust_dir_change: int("gustdirchange"),
        yaw: vec3_of(e, "angles").map_or(0.0, |a| a.y as i32 as f32),
    }
}

/// A `.vpost`'s post-processing (`PostProcessingResource_t`) under the volume's auto exposure
/// `auto`: each block where its `m_bHas…` flag is on (else the block's no-volume default).
fn post_processing(post: &Value, auto: AutoExposure) -> Post {
    let has = |k: &str| post.get(k).and_then(Value::as_bool) == Some(true);
    let block = |flag: &str, k: &str| post.get(k).filter(|_| has(flag));
    let t = block("m_bHasTonemapParams", "m_toneMapParams");
    let p = |k: &str, default: f32| t.and_then(|t| t.float(k)).map_or(default, |f| f as f32);
    let d = Curve::default();
    let curve = Curve {
        shoulder: p("m_flShoulderStrength", d.shoulder),
        linear: p("m_flLinearStrength", d.linear),
        angle: p("m_flLinearAngle", d.angle),
        toe: p("m_flToeStrength", d.toe),
        toe_num: p("m_flToeNum", d.toe_num),
        toe_denom: p("m_flToeDenom", d.toe_denom),
        white: p("m_flWhitePoint", d.white),
    };
    let lut = has("m_bHasColorCorrection").then(|| Some(Lut { size: post.int("m_nColorCorrectionVolumeDim")? as u32, rgba: post.get("m_colorCorrectionVolumeData")?.as_blob()?.to_vec(), weight: 0.0 })).flatten();
    let float = |v: &Value, k: &str| v.float(k).map_or(0.0, |f| f as f32);
    let bloom = block("m_bHasBloomParams", "m_bloomParams").map_or_else(Bloom::default, |b| {
        let weights = b.floats("m_flBlurWeight");
        let tints = b.array("m_vBlurTint");
        Bloom {
            screen: float(b, "m_flScreenBloomStrength"),
            add: float(b, "m_flBloomStrength"),
            blur: float(b, "m_flBlurBloomStrength"),
            threshold: float(b, "m_flBloomThreshold"),
            width: float(b, "m_flBloomThresholdWidth"),
            skybox: float(b, "m_flSkyboxBloomStrength"),
            weights: std::array::from_fn(|i| weights.get(i).copied().unwrap_or(0.0)),
            tints: std::array::from_fn(|i| {
                let t: Vec<f32> = tints.get(i).and_then(Value::as_array).unwrap_or_default().iter().filter_map(Value::as_f64).map(|f| f as f32).collect();
                [t.first().copied().unwrap_or(0.0), t.get(1).copied().unwrap_or(0.0), t.get(2).copied().unwrap_or(0.0)]
            }),
        }
    });
    let contrast = block("m_bHasLocalContrastParams", "m_localConstrastParams").map(|c| LocalContrast {
        strength: float(c, "m_flLocalContrastStrength"),
        edge: float(c, "m_flLocalContrastEdgeStrength"),
        start: float(c, "m_flLocalContrastVignetteStart"),
        end: float(c, "m_flLocalContrastVignetteEnd"),
        blur: float(c, "m_flLocalContrastVignetteBlur"),
    });
    let vignette = block("m_bHasVignetteParams", "m_vignetteParams").map(|v| {
        let center = v.floats("m_vCenter");
        let tint = v.floats("m_vColorTint");
        Vignette {
            strength: float(v, "m_flVignetteStrength"),
            center: [center.first().copied().unwrap_or(0.0), center.get(1).copied().unwrap_or(0.0)],
            radius: float(v, "m_flRadius"),
            roundness: float(v, "m_flRoundness"),
            feather: float(v, "m_flFeather"),
            tint: [tint.first().copied().unwrap_or(1.0), tint.get(1).copied().unwrap_or(1.0), tint.get(2).copied().unwrap_or(1.0)],
        }
    });
    Post { exposure: 2f32.powf(p("m_flExposureBias", 0.0)), auto, curve, bloom, contrast, vignette, lut }
}

/// An `env_gradient_fog`'s fog as `C_GradientFog` builds it (`sub_180275320`): its colour made
/// linear times its strength; its heights and vertical exponent only with height fog; `None`
/// missing a key it reads.
fn gradient_fog(e: &Value) -> Option<GradientFog> {
    let color = vec3_of(e, "fogcolor")? / 255.0;
    let height = e.get("heightfog").and_then(Value::as_bool) == Some(true);
    Some(GradientFog {
        start: number(e, "fogstart")?,
        end: number(e, "fogend")?,
        height: if height { Some([number(e, "fogstartheight")?, number(e, "fogendheight")?]) } else { None },
        max_opacity: number(e, "fogmaxopacity")?,
        falloff: number(e, "fogfalloffexponent")?,
        vertical: number(e, "fogverticalexponent")?,
        color: Vec3::new(srgb_to_linear(color.x.clamp(0.0, 1.0)), srgb_to_linear(color.y.clamp(0.0, 1.0)), srgb_to_linear(color.z.clamp(0.0, 1.0))) * number(e, "fogstrength")?,
    })
}

/// An `env_cubemap_fog`'s fog, towards its sky material's cube.
fn fog(e: &Value, vpk: &Vpk) -> Fog {
    let n = |k: &str, default: f32| number(e, k).unwrap_or(default);
    let sky = e.str("cubemapfogskymaterial").and_then(|m| read_resource(vpk, m).and_then(|r| Vmat::parse(&r)).ok());
    // [INFERENCE] the sky's light in the fog as the sky shader draws it: its exposure bias.
    let brightness = sky.as_ref().map_or(1.0, |m| 2f32.powf(m.floats.iter().find(|(k, _)| k == "g_flBrightnessExposureBias").map_or(0.0, |(_, v)| *v)));
    let cube = sky.as_ref().and_then(|m| m.texture("g_tSkyTexture")).map_or(Texture::Solid { rgba: [0; 4], srgb: false }, |path| Texture::Resource { path: path.to_owned(), srgb: false });
    Fog {
        start: n("cubemapfogstartdistance", 0.0),
        end: n("cubemapfogenddistance", 4000.0),
        falloff: n("cubemapfogfalloffexponent", 1.0),
        max_opacity: n("cubemapfogmaxopacity", 1.0),
        lod_bias: n("cubemapfoglodbiase", 0.0),
        height: (e.get("cubemapheightfog").and_then(Value::as_bool) == Some(true)).then(|| [n("cubemapfogheightstart", 0.0), n("cubemapfogheightend", 4000.0), n("cubemapfogheightexponent", 1.0)]),
        brightness,
        sky: cube,
    }
}

/// The light probe volumes (`env_combined_light_probe_volume`) and their atlases.
fn probes(scene: &Scene) -> Option<Probes> {
    let first = scene.entity("env_combined_light_probe_volume")?;
    let volumes = scene
        .entities
        .iter()
        .filter(|e| e.str("classname") == Some("env_combined_light_probe_volume"))
        .filter_map(|e| {
            // The atlas corner's Y and Z keys are written in capitals.
            let atlas = |axis: &str| number(e, &format!("light_probe_atlas_{axis}")).or_else(|| number(e, &format!("light_probe_atlas_{}", axis.to_uppercase())));
            Some(ProbeVolume {
                origin: vec3_of(e, "origin")?,
                rotation: rotation(vec3_of(e, "angles").unwrap_or(Vec3::ZERO)),
                mins: vec3_of(e, "box_mins")?,
                maxs: vec3_of(e, "box_maxs")?,
                fade: vec3_of(e, "edge_fade_dists").unwrap_or(Vec3::ZERO),
                size: Vec3::new(number(e, "light_probe_size_x")?, number(e, "light_probe_size_y")?, number(e, "light_probe_size_z")?),
                atlas: Vec3::new(atlas("x")?, atlas("y")?, atlas("z")?),
            })
        })
        .collect();
    Some(Probes {
        atlas: Texture::Resource { path: first.str("lightprobetexture")?.to_owned(), srgb: false },
        shadows: first.str("lightprobetexture_dlshd").map_or(Texture::Solid { rgba: [0; 4], srgb: false }, |p| Texture::Resource { path: p.to_owned(), srgb: false }),
        volumes,
    })
}

/// The environment maps' classes.
const ENV_MAP_CLASSES: [&str; 4] = ["env_combined_light_probe_volume", "func_combined_light_probe_volume", "env_cubemap_box", "env_cubemap"];

/// The map's environment maps in the light binner's order (priority, highest first, then
/// volume, smallest first: `sub_1801C78E0`), as the client sets them up (`sub_180231190`): a
/// sphere for `env_cubemap`, a box for the others (gameinfo's `LPVEdgeBlending` 0: not grown by
/// its fades); its normalization from its cube's radiance in the array (`CUBEMAP_RADIANCE_SH`).
fn env_maps(scene: &Scene, vpk: &Vpk) -> Option<EnvMaps> {
    let entities: Vec<&Value> = scene.entities.iter().filter(|e| e.str("classname").is_some_and(|c| ENV_MAP_CLASSES.contains(&c))).collect();
    let cubes = entities.iter().find_map(|e| e.str("cubemaptexture"))?.to_owned();
    let sh = read_resource(vpk, &cubes).and_then(|r| cs2_assets::texture::radiance_sh(&r)).map_err(|e| log::warn!("CS2 environment maps {cubes}: {e}")).unwrap_or_default();
    let mut maps: Vec<(EnvMap, f32)> = entities
        .iter()
        .filter_map(|e| {
            let turn = rotation(vec3_of(e, "angles").unwrap_or(Vec3::ZERO));
            let transform = Mat4::from_translation(vec3_of(e, "origin")?) * Mat4::from_mat3(turn);
            let (shape, volume) = if e.str("classname") == Some("env_cubemap") {
                let radius = number(e, "influenceradius")?;
                (EnvShape::Sphere { radius, fade: number(e, "edge_fade_dist").unwrap_or(0.0) }, radius * radius * radius * 4.188_790_3)
            } else {
                // The client's defaults (`sub_1802827E0`): ±72.
                let mins = vec3_of(e, "box_mins").unwrap_or(Vec3::splat(-72.0));
                let maxs = vec3_of(e, "box_maxs").unwrap_or(Vec3::splat(72.0));
                let size = maxs - mins;
                (EnvShape::Box { mins, maxs, fade: vec3_of(e, "edge_fade_dists").unwrap_or(Vec3::ZERO) }, size.x * size.y * size.z)
            };
            let slice = number(e, "array_index")? as u32;
            // [INFERENCE] untinted: no stock map's environment map sets a colour.
            let tint = Vec3::ONE;
            let normalization = normalization(sh.get(slice as usize), tint, turn);
            Some((EnvMap { transform, shape, slice, priority: number(e, "indoor_outdoor_level").unwrap_or(0.0) as i32, tint, normalization }, volume))
        })
        .collect();
    maps.sort_by(|(a, va), (b, vb)| b.priority.cmp(&a.priority).then(va.total_cmp(vb)));
    Some(EnvMaps { cubes: Texture::Resource { path: cubes, srgb: false }, maps: maps.into_iter().map(|(m, _)| m).collect() })
}

/// An environment map's normalization as the client computes it (`sub_180231190`): its cube's
/// radiance (red's, green's, blue's nine coefficients) to luminance under its tint, its L1
/// turned into the world (`turn`) as irradiance's (×2/3 × 0.488603, the stored order y, z, x
/// negated as Condon–Shortley has them) and its DC (× 0.282095); the L1 no longer than 0.99 of
/// the DC; none (0.01) without light.
fn normalization(sh: Option<&[f32; 27]>, tint: Vec3, turn: Mat3) -> Vec4 {
    const NONE: Vec4 = Vec4::new(0.0, 0.0, 0.0, 0.01);
    let Some(c) = sh else { return NONE };
    let lum = |k: usize| tint.x * 0.2126 * c[k] + tint.y * 0.7152 * c[9 + k] + tint.z * 0.0722 * c[18 + k];
    let w = lum(0) * 0.282_095;
    if w <= 0.0 {
        return NONE;
    }
    let l1 = turn * Vec3::new(lum(3), lum(1), -lum(2)) * -0.325_735;
    let limit = w * 0.99;
    let l1 = if l1.length() > limit { l1 * (limit / l1.length()) } else { l1 };
    l1.extend(w)
}

/// The environment map bound to an object lit at `p` (scenesystem's `ChooseEnvironmentMap`):
/// of those `p` is in, the highest priority's, then the nearest centre's; of the others, the
/// nearest's; `None` without any.
fn choose_env_map(maps: &[EnvMap], p: Vec3) -> Option<u32> {
    let (mut best, mut best_inside, mut best_priority, mut best_distance) = (None, false, i32::MIN, f32::MAX);
    for (i, m) in maps.iter().enumerate() {
        let local = m.transform.inverse().transform_point3(p);
        let mut distance = local.length_squared();
        let inside = match m.shape {
            EnvShape::Sphere { radius, .. } => {
                let inside = radius * radius > distance;
                if !inside {
                    distance = (distance.sqrt() - radius).powi(2);
                }
                inside
            }
            EnvShape::Box { mins, maxs, .. } => {
                let away = (mins - local).max(Vec3::ZERO) + (local - maxs).max(Vec3::ZERO);
                let outside = away.length_squared();
                if outside != 0.0 {
                    distance = outside;
                }
                outside == 0.0
            }
        };
        let take = if inside == best_inside {
            if !inside || m.priority == best_priority { distance <= best_distance } else { m.priority >= best_priority }
        } else {
            inside
        };
        if take {
            (best, best_inside, best_priority, best_distance) = (Some(i as u32), inside, m.priority, distance);
        }
    }
    best
}

/// The ropes (`path_particle_rope_clientside`) among `entities` appended to the shared buffers,
/// built as particles.dll's `C_OP_RenderCables` builds them over their cable particles as CS2
/// leaves them ([`rope_particles`]): each segment between two particles its tessellation
/// template's tube ([`cable_tube`]), as thick as their `radius` (each vertex's `uv2.x`, for
/// `cables.wgsl`'s clamp), their tint each vertex's colour, in their particle system's cable
/// material (`m_hMaterial`); each its material, first index and index count.
fn ropes(vpk: &Vpk, entities: &[&Value], vertices: &mut Vec<Vertex>, indices: &mut Vec<u32>) -> Vec<(String, u32, u32)> {
    let mut systems: HashMap<String, Option<(String, u32, RopeSim)>> = HashMap::new();
    let mut out = Vec::new();
    for e in entities.iter().filter(|e| e.str("classname") == Some("path_particle_rope_clientside")) {
        let effect = e.str("effect_name").unwrap_or("");
        let system = systems.entry(effect.to_owned()).or_insert_with(|| {
            let data = read_resource(vpk, effect).ok().and_then(|r| kv3::parse(r.data(b"DATA")?).ok())?;
            let renderer = data.get("m_Renderers")?.as_array()?.iter().find(|r| r.str("_class") == Some("C_OP_RenderCables"))?;
            let material = renderer.str("m_hMaterial")?.to_owned();
            // `m_nRoundness` (its constructor's 1; `r_particle_cables_dynamic_roundness` 0 keeps
            // it), 0..3.
            let roundness = renderer.get("m_nRoundness").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.0, 3.0) as u32;
            Some((material, roundness, RopeSim::of(&data)))
        });
        let Some((material, roundness, sim)) = system.clone() else { continue };
        let numbers: Vec<f32> = e.str("pathNodes").unwrap_or("").split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e')).filter_map(|t| t.parse().ok()).collect();
        let to_world = Mat4::from_translation(vec3_of(e, "origin").unwrap_or(Vec3::ZERO)) * Mat4::from_mat3(rotation(vec3_of(e, "angles").unwrap_or(Vec3::ZERO)));
        let nodes: Vec<[Vec3; 3]> = numbers.chunks_exact(9).map(|n| [Vec3::new(n[0], n[1], n[2]), Vec3::new(n[3], n[4], n[5]), Vec3::new(n[6], n[7], n[8])]).collect();
        let curves: Vec<[Vec3; 4]> = nodes.windows(2).map(|pair| [pair[0][0], pair[0][0] + pair[0][2], pair[1][0] + pair[1][1], pair[1][0]].map(|p| to_world.transform_point3(p))).collect();
        let radius = number(e, "radius").unwrap_or(0.5);
        // The particles' colour: the entity's tint (client.dll +1596) [INFERENCE: as it is].
        let tint = vec3_of(e, "color_tint").unwrap_or(Vec3::splat(255.0)).clamp(Vec3::ZERO, Vec3::splat(255.0));
        let color = [tint.x as u8, tint.y as u8, tint.z as u8, 255];
        // The entity's control point 1 (client.dll `sub_180A51600`): its radius, its slack.
        let control = [radius, number(e, "slack").unwrap_or(0.5), 0.0];
        let points = rope_particles(&curves, number(e, "particle_spacing").unwrap_or(30.0), &sim, control);
        if points.len() < 2 {
            continue;
        }
        let ups = cable_ups(&points);
        let first = indices.len() as u32;
        cable_tube(&points, &ups, radius, roundness, color, vertices, indices);
        out.push((material, first, indices.len() as u32 - first));
    }
    out
}

/// Each cable particle's up vector as particles.dll carries it along the path (`sub_1800C46E0`,
/// `sub_1800C4FE0`): the first a perpendicular of the first direction (`sub_18035EB40`; straight
/// up when the particles meet), each next the last turned by the turn from the last direction to
/// its own (when they part by more than a cosine of 0.999) and made square to it, the last the
/// one before it.
fn cable_ups(points: &[Vec3]) -> Vec<Vec3> {
    // `1.0 / sqrt(|v|² + FLT_EPSILON)` as particles.dll normalizes.
    let normalized = |v: Vec3| v * (1.0 / (v.length_squared() + f32::EPSILON).sqrt());
    let dirs: Vec<Vec3> = points.windows(2).map(|p| normalized(p[1] - p[0])).collect();
    let mut ups: Vec<Vec3> = Vec::with_capacity(points.len());
    for (i, &b) in dirs.iter().enumerate() {
        let up = match ups.last() {
            None if b == Vec3::ZERO => Vec3::Z,
            None => {
                let p = Vec3::new((1.0 - b.z) * (b.y * b.y) + b.z, 0.0, -b.x).normalize_or_zero();
                (p - b * p.dot(b)).normalize_or_zero()
            }
            Some(&u) if b == Vec3::ZERO => u,
            Some(&u) => {
                let a = dirs[i - 1];
                let c = a.dot(b).clamp(-1.0, 1.0);
                let axis = a.cross(b);
                let s = axis.length();
                let turned = if c.abs() <= 0.999 && s != 0.0 {
                    let k = axis / s;
                    u * c + k.cross(u) * s + k * (k.dot(u) * (1.0 - c))
                } else {
                    u
                };
                normalized(turned - b * b.dot(turned))
            }
        };
        ups.push(up);
    }
    if let Some(&last) = ups.last() {
        ups.push(last);
    }
    ups
}

/// A cable appended as `C_OP_RenderCables` draws it (`cables.vfx`'s vertex program over
/// particles.dll's tessellation templates, `sub_1800C2580`), each segment between two particles
/// in one piece (`sub_1800C71F0`'s level for a segment smaller on the screen than the renderer's
/// tessellation scale subdivides [INFERENCE: every segment from a few dozen units off]): its two
/// rings of 4, 8, 16 or 31 sides by `roundness` at its particles (the ends' neighbours their
/// own), each side at `2π (1 − u)` round the path's direction there (the neighbours' difference)
/// from the particle's up vector; `u` round it and a quarter (`m_flTextureRepeatsPerSegment`) per
/// segment along it [INFERENCE: the renderer's `g_vColorMapParams`].
fn cable_tube(points: &[Vec3], ups: &[Vec3], radius: f32, roundness: u32, color: [u8; 4], vertices: &mut Vec<Vertex>, indices: &mut Vec<u32>) {
    const REPEATS_PER_SEGMENT: f32 = 0.25;
    let sides = (4u32 << roundness).min(31);
    let p = |k: isize| points[k.clamp(0, points.len() as isize - 1) as usize];
    for i in 0..points.len() - 1 {
        let k = i as isize;
        let base = vertices.len() as u32;
        for (t, at, along, up) in [(0.0, p(k), p(k + 1) - p(k - 1), ups[i]), (1.0, p(k + 1), p(k + 2) - p(k), ups[i + 1])] {
            let side = up.cross(along).normalize_or_zero();
            let over = along.cross(side).normalize_or_zero();
            for j in 0..=sides {
                let u = j as f32 / sides as f32;
                let angle = std::f32::consts::TAU * (1.0 - u);
                let n = side * angle.sin() + over * angle.cos();
                let tangent = along.cross(n).normalize_or_zero();
                vertices.push(Vertex { position: (at + n * radius).to_array(), normal: n.to_array(), tangent: [tangent.x, tangent.y, tangent.z, 1.0], uv: [u, (i as f32 + t) * REPEATS_PER_SEGMENT], lightmap: [0.0; 2], paint: [255; 4], uv2: [radius, 0.0], color });
            }
        }
        for j in 0..sides {
            let (a, b) = (base + j, base + sides + 1 + j);
            indices.extend_from_slice(&[a, a + 1, b, a + 1, b + 1, b]);
        }
    }
}

/// A cubic Bézier's point at `t`.
fn bezier([p0, p1, p2, p3]: [Vec3; 4], t: f32) -> Vec3 {
    p0 * (1.0 - t).powi(3) + p1 * (3.0 * (1.0 - t).powi(2) * t) + p2 * (3.0 * (1.0 - t) * t * t) + p3 * t.powi(3)
}

/// A Bézier's length as client.dll measures it (`sub_1817583A0`): its polyline through 2, 4, …
/// 128 evenly spaced points until it changes by less than 1%.
fn bezier_length(curve: [Vec3; 4]) -> f32 {
    let mut n = 2;
    let mut length = 0.0;
    loop {
        let previous = length;
        length = (1..n).map(|k| bezier(curve, k as f32 / (n - 1) as f32).distance(bezier(curve, (k - 1) as f32 / (n - 1) as f32))).sum::<f32>();
        if 0.01 > (length - previous).abs() / length {
            return length;
        }
        n *= 2;
        if n > 128 {
            return length;
        }
    }
}

/// A rope's cable particles as CS2 leaves them. client.dll's snapshot of its path
/// (`sub_180A51670`): each Bézier segment's points evenly in `t`, as many as its length over
/// `spacing` (rounded up, at least four), the segments sharing their ends; every node pinned (its
/// default). Then its particle system's simulation ([`RopeSim`]) run as particles.dll runs it:
/// `C_OP_BasicMovement` (`sub_1801C0B40`: the velocity kept by (1 − drag)^(30 dt), the gravity
/// pulling the free particles) and within it `C_OP_RopeSpringConstraint` (`sub_1800F0B40`: the
/// rest length the particles' first average spacing times its rest length input, kept within
/// its distance factors of it by one pass along the rope moving each pair by dt × its adjustment
/// scale of the error, all on the free one of a pinned pair); each while it has not faded out.
/// `control` is the entity's control point 1 (its radius, its slack).
fn rope_particles(curves: &[[Vec3; 4]], spacing: f32, sim: &RopeSim, control: [f32; 3]) -> Vec<Vec3> {
    let mut points: Vec<Vec3> = Vec::new();
    let mut pinned = Vec::new();
    for (i, curve) in curves.iter().enumerate() {
        let count = ((bezier_length(*curve) / spacing.max(1e-3)).ceil() as i32).max(4) as usize;
        if i > 0 {
            points.pop();
        }
        pinned.push(points.len());
        points.extend((0..count).map(|k| bezier(*curve, k as f32 / (count - 1) as f32)));
    }
    if points.len() < 2 {
        return points;
    }
    pinned.push(points.len() - 1);
    let mut weight = vec![1.0f32; points.len()];
    for &i in &pinned {
        weight[i] = 0.0;
    }
    let mut previous = points.clone();
    let dt = sim.step;
    let keep = (1.0 - sim.drag.clamp(0.0, 0.999_999_9)).powf(30.0 * dt);
    let rest_scale = match sim.rest_length {
        FloatInput::Literal(v) => v,
        FloatInput::Control(k) => control.get(k).copied().unwrap_or(0.0),
    };
    let mut rest = None;
    let steps = (sim.duration / dt).round() as usize;
    for step in 1..=steps {
        let t = step as f32 * dt;
        if sim.movement_end > 0.0 && t >= sim.movement_end {
            break;
        }
        for ((p, prev), w) in points.iter_mut().zip(previous.iter_mut()).zip(&weight) {
            let moved = *p + (*p - *prev) * keep + sim.gravity * (dt * dt * w);
            *prev = *p;
            *p = moved;
        }
        if sim.constraint_end > 0.0 && t >= sim.constraint_end {
            continue;
        }
        let base = *rest.get_or_insert_with(|| if sim.initial_rest >= 0.0 { sim.initial_rest } else { points.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>() / points.len() as f32 });
        let length = base * rest_scale;
        let (min, max, scale) = (length * sim.min_distance, length * sim.max_distance, dt * sim.adjustment);
        let mut last = 0.0;
        for i in 0..points.len() {
            let j = i.saturating_sub(1);
            let d = points[i] - points[j];
            let distance = d.length();
            let target = if distance > max { max } else if distance < min { min } else { distance };
            let mut fix = d / distance.max(f32::EPSILON) * (target - distance) * scale;
            if weight[i] == 0.0 {
                if last != 0.0 {
                    points[j] -= fix;
                }
            } else if last == 0.0 {
                if i == 0 {
                    fix = -fix;
                }
                points[i] += fix;
            } else {
                points[i] += fix * 0.5;
                points[j] -= fix * 0.5;
            }
            last = weight[i];
        }
    }
    points
}

/// A literal float input or one of control point 1's components.
#[derive(Debug, Clone, Copy)]
enum FloatInput {
    Literal(f32),
    Control(usize),
}

/// What a rope's particle system simulates (its `C_OP_BasicMovement` and
/// `C_OP_RopeSpringConstraint`): how long and in what steps (its pre-simulation, else
/// [INFERENCE] ten seconds of 1/64 s frames to rest), the gravity and drag (its other forces —
/// curl noise wind, game impulses — left out: the rope drawn at rest), each operator's fade-out
/// end (0 none), the rest length's input and the distance factors, the adjustment scale, the
/// initial resting length (negative: the first average spacing).
#[derive(Debug, Clone)]
struct RopeSim {
    duration: f32,
    step: f32,
    gravity: Vec3,
    drag: f32,
    movement_end: f32,
    constraint_end: f32,
    rest_length: FloatInput,
    min_distance: f32,
    max_distance: f32,
    adjustment: f32,
    initial_rest: f32,
}

impl RopeSim {
    /// From a particle system's definition, its fields' defaults where it leaves them out
    /// (`C_OP_RopeSpringConstraint`'s adjustment scale 15, `sub_1800FA870`; its initial resting
    /// length [INFERENCE] −1).
    fn of(def: &Value) -> RopeSim {
        let find = |list: &str, class: &str| def.get(list).and_then(Value::as_array).and_then(|a| a.iter().find(|o| o.str("_class") == Some(class)));
        let movement = find("m_Operators", "C_OP_BasicMovement");
        let constraint = find("m_Constraints", "C_OP_RopeSpringConstraint");
        let float = |o: Option<&Value>, key: &str, default: f32| o.and_then(|o| o.float(key)).map_or(default, |v| v as f32);
        let input = |o: Option<&Value>, key: &str, default: f32| match o.and_then(|o| o.get(key)) {
            Some(i) if i.str("m_nType") == Some("PF_TYPE_CONTROL_POINT_COMPONENT") && i.int("m_nControlPoint") == Some(1) => FloatInput::Control(i.int("m_nVectorComponent").unwrap_or(0).clamp(0, 2) as usize),
            Some(i) => FloatInput::Literal(i.float("m_flLiteralValue").map_or(default, |v| v as f32)),
            None => FloatInput::Literal(default),
        };
        let literal = |o: Option<&Value>, key: &str, default: f32| match input(o, key, default) {
            FloatInput::Literal(v) => v,
            FloatInput::Control(_) => default,
        };
        let presim = float(Some(def), "m_flPreSimulationTime", 0.0);
        let gravity = movement.map(|m| m.floats("m_Gravity")).filter(|g| g.len() == 3).map_or(Vec3::ZERO, |g| Vec3::new(g[0], g[1], g[2]));
        RopeSim {
            duration: if presim > 0.0 { presim } else { 10.0 },
            step: if presim > 0.0 { float(Some(def), "m_flMaximumTimeStep", 0.1) } else { 1.0 / 64.0 },
            gravity,
            drag: float(movement, "m_fDrag", 0.0),
            movement_end: float(movement, "m_flOpEndFadeOutTime", 0.0),
            constraint_end: float(constraint, "m_flOpEndFadeOutTime", 0.0),
            rest_length: input(constraint, "m_flRestLength", 1.0),
            min_distance: literal(constraint, "m_flMinDistance", 1.0),
            max_distance: literal(constraint, "m_flMaxDistance", 1.0),
            adjustment: float(constraint, "m_flAdjustmentScale", 15.0),
            initial_rest: literal(constraint, "m_flInitialRestingLength", -1.0),
        }
    }
}
