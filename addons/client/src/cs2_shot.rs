//! `cstrike-game cs2-shot`: the game's offline shot ([`game::shot`]) with the CS2 layer drawing
//! into it — the 1.6 map as a CS2 scene (`--cs2-world`), or CS2's own map of a name
//! (`--cs2-map`) with its particle effects, CS2 models placed in it and CS2 decals.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::Parser;
use glam::Vec3;
use gs_assets::MapAssets;
use gs_render::{Gpu, Renderer, View};

/// The command's name, the first argument.
pub const COMMAND: &str = "cs2-shot";

/// How far a CS2 map is drawn (its worlds span tens of thousands of units).
const CS2_MAP_ZFAR: f32 = 32768.0;

#[derive(Parser)]
#[command(about = "Render views of a map offscreen with the CS2 layer and save a PNG")]
struct Args {
    /// Half-Life install directory (default: $GS_BASEDIR or the Steam default path).
    #[arg(long)]
    basedir: Option<PathBuf>,
    /// Mod directory.
    #[arg(long, default_value = "cstrike")]
    game: String,
    /// Map name, e.g. `de_dust2`.
    #[arg(long)]
    map: String,
    /// Eye position `x y z` (default: first spawn point).
    #[arg(long, num_args = 3, allow_negative_numbers = true)]
    pos: Option<Vec<f32>>,
    /// View angles `pitch yaw roll` in degrees.
    #[arg(long, num_args = 3, allow_negative_numbers = true)]
    ang: Option<Vec<f32>>,
    /// Horizontal field of view at 4:3.
    #[arg(long, default_value_t = 90.0)]
    fov: f32,
    /// Extra view `"x y z pitch yaw roll"`; repeatable. Replaces --pos/--ang.
    #[arg(long = "view", allow_hyphen_values = true)]
    views: Vec<String>,
    /// Repeat every view rotated by 360/N degrees of yaw.
    #[arg(long, default_value_t = 1)]
    yaws: u32,
    /// Size of each view, `WxH`.
    #[arg(long, default_value = "1280x720", value_parser = parse_size)]
    size: (u32, u32),
    /// Seconds since map start (light style / water animation phase).
    #[arg(long, default_value_t = 0.0)]
    time: f64,
    /// Output PNG path.
    #[arg(long, short)]
    out: PathBuf,
    /// Map fog as the `Fog` message sets it, `R,G,B,DENSITY` (e.g. `128,128,140,0.002`).
    #[arg(long)]
    fog: Option<String>,
    /// Render with the engine's underwater fog (`cl.waterlevel > 2`).
    #[arg(long)]
    underwater: bool,
    /// Draw the world as a CS2 scene (`cs2_world`).
    #[arg(long)]
    cs2_world: bool,
    /// The CS2 scene's sky, as the `cs2_sky` switch takes it (`dust2`, …; CS2's sky like the
    /// map's by default).
    #[arg(long, default_value = "")]
    cs2_sky: String,
    /// Draw CS2's own map of this name (`de_dust2`) in place of the world, from the view's
    /// position in its coordinates.
    #[arg(long)]
    cs2_map: Option<String>,
    /// A CS2 model drawn still (its bind pose) in the CS2 map, `PATH@X,Y,Z,YAW`
    /// (`agents/models/ctm_sas/ctm_sas.vmdl@0,0,0,90`); repeatable.
    #[arg(long = "cs2-prop")]
    cs2_props: Vec<String>,
    /// A CS2 decal placed on the CS2 map or the CS2 scene, `GROUP@X,Y,Z,NX,NY,NZ` (its decal
    /// group, the point on the surface, the surface's normal); repeatable.
    #[arg(long = "cs2-decal")]
    cs2_decals: Vec<String>,
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once('x').ok_or("expected WxH")?;
    let w: u32 = w.parse().map_err(|_| "bad width")?;
    let h: u32 = h.parse().map_err(|_| "bad height")?;
    if w == 0 || h == 0 {
        return Err("size must be positive".into());
    }
    Ok((w, h))
}

/// A CS2 model drawn still in the CS2 map: its path and where (its origin, its yaw).
struct PropSpec {
    model: String,
    transform: glam::Mat4,
}

impl PropSpec {
    /// `"PATH@X,Y,Z,YAW"`.
    fn parse(text: &str) -> Result<Self> {
        let (model, at) = text.split_once('@').with_context(|| format!("prop {text:?}: expected PATH@X,Y,Z,YAW"))?;
        let v: Vec<f32> = at.split(',').map(|s| s.trim().parse()).collect::<Result<_, _>>().with_context(|| format!("bad prop place {at:?}"))?;
        let [x, y, z, yaw] = v[..] else { bail!("prop {text:?}: expected X,Y,Z,YAW") };
        Ok(Self { model: model.to_owned(), transform: glam::Mat4::from_translation(Vec3::new(x, y, z)) * glam::Mat4::from_rotation_z(yaw.to_radians()) })
    }
}

/// A CS2 decal placed for the shot: its group, the point on the surface and the surface's
/// normal.
struct DecalSpec {
    group: String,
    at: Vec3,
    normal: Vec3,
}

impl DecalSpec {
    /// `"GROUP@X,Y,Z,NX,NY,NZ"`.
    fn parse(text: &str) -> Result<Self> {
        let (group, at) = text.split_once('@').with_context(|| format!("decal {text:?}: expected GROUP@X,Y,Z,NX,NY,NZ"))?;
        let v: Vec<f32> = at.split(',').map(|s| s.trim().parse()).collect::<Result<_, _>>().with_context(|| format!("bad decal place {at:?}"))?;
        let [x, y, z, nx, ny, nz] = v[..] else { bail!("decal {text:?}: expected X,Y,Z,NX,NY,NZ") };
        Ok(Self { group: group.to_owned(), at: Vec3::new(x, y, z), normal: Vec3::new(nx, ny, nz) })
    }
}

/// The command, `args` its command line from its name on.
pub fn run(args: impl Iterator<Item = String>) -> Result<()> {
    let a = Args::parse_from(args);
    let fs = game::file_system(a.basedir, &a.game)?;
    let vec3 = |v: Option<Vec<f32>>| v.map(|v| Vec3::new(v[0], v[1], v[2]));
    let mut views = a.views.iter().map(|v| game::shot::ViewSpec::parse(v)).collect::<Result<Vec<_>>>()?;
    if views.is_empty() {
        views.push(game::shot::ViewSpec { pos: vec3(a.pos), angles: vec3(a.ang) });
    }
    let fog = gs_render::Fog { user: a.fog.as_deref().map(game::shot::parse_fog).transpose()?, underwater: a.underwater };
    let req = game::shot::ShotRequest { map: a.map, views, yaws: a.yaws, fov: a.fov, size: a.size, time: a.time, out: a.out, fog };
    let mut layers = Cs2Layers {
        world: a.cs2_world,
        sky: a.cs2_sky,
        map_name: a.cs2_map,
        props: a.cs2_props.iter().map(|p| PropSpec::parse(p)).collect::<Result<Vec<_>>>()?,
        decals: a.cs2_decals.iter().map(|d| DecalSpec::parse(d)).collect::<Result<Vec<_>>>()?,
        time: a.time,
        drawn: None,
    };
    game::shot::run(&fs, &req, Some(&mut layers))
}

/// What the shot asks of the CS2 layer, and what it made of it once the map is loaded.
struct Cs2Layers {
    world: bool,
    sky: String,
    map_name: Option<String>,
    props: Vec<PropSpec>,
    decals: Vec<DecalSpec>,
    time: f64,
    drawn: Option<Drawn>,
}

/// The CS2 scene or map, its effects and models, and its post-processing.
struct Drawn {
    scene: Option<cs2_level::Scene>,
    map: Option<cs2_render::map::Map>,
    effects: Vec<cs2_particles::world::Effect>,
    painter: Option<cs2_particles::world::Painter>,
    props: Option<cs2_models::Layer>,
    post: Option<Arc<dyn gs_render::HdrResolve>>,
}

impl game::shot::ShotLayers for Cs2Layers {
    /// The CS2 layer's: it draws on Vulkan alone (as the game takes it for the layer).
    fn backends(&self) -> &[wgpu::Backend] {
        &[wgpu::Backend::Vulkan]
    }

    fn prepare(&mut self, gpu: &Gpu, renderer: &Renderer, map: &MapAssets) -> Result<()> {
        let mut scene = if self.world { cs2_level::Scene::new(&gpu.device, &gpu.queue, renderer, map, cs2_render::shadows::Shadows::new(&gpu.device)) } else { None };
        if let Some(s) = scene.as_mut().filter(|_| !self.sky.is_empty()) {
            s.set_sky(&gpu.device, &gpu.queue, &self.sky);
        }
        if let Some(s) = scene.as_ref() {
            for (k, d) in self.decals.iter().enumerate() {
                if !s.place_decal(&d.group, d.at.to_array(), d.normal.to_array(), k as i32 + 1, self.time, None) {
                    log::warn!("CS2 decal {}: no such group", d.group);
                }
            }
        }
        // The CS2 models placed in the map draw with it, in its shadows.
        let props = (!self.props.is_empty() && self.map_name.is_some())
            .then(|| cs2_models::Layer::new(&gpu.device, &gpu.queue, (cs2_render::post::FORMAT, renderer.depth_format()), cs2_render::post::samples(), cs2_items::Loadout::default(), "english"))
            .transpose()?;
        let map_shadows = props.as_ref().map_or_else(|| cs2_render::shadows::Shadows::new(&gpu.device), |l| l.shadows());
        let cs2_map = self.map_name.as_deref().map(|name| cs2_render::map::Map::load(&gpu.device, &gpu.queue, cs2_goldsrc::targets(renderer), name, map_shadows)).transpose()?;
        let effects = cs2_map.as_ref().map(|m| map_effects(m, self.time)).unwrap_or_default();
        if let Some(map) = cs2_map.as_ref().filter(|_| !self.decals.is_empty()) {
            let vpk = cs2_assets::package()?;
            map.load_decals(&gpu.queue, &vpk);
            for (k, d) in self.decals.iter().enumerate() {
                let impact = cs2_render::map::Impact { group: &d.group, at: d.at, normal: d.normal, lightmap: None, seed: k as i32 + 1, time: self.time, player: None };
                if !map.place_decal(&impact) {
                    log::warn!("CS2 decal {}: no such group", d.group);
                }
            }
        }
        let painter = (!effects.is_empty()).then(|| cs2_particles::world::Painter::new(&gpu.device, &gpu.queue, cs2_render::post::FORMAT, Some(renderer.depth_format()), cs2_render::post::samples()));
        let shared = cs2_map.as_ref().map(|m| m.shadows()).or_else(|| scene.as_ref().map(|s| s.shadows()));
        let post = shared.map(|s| Arc::new(cs2_goldsrc::Post { post: cs2_render::post::Post::new(&gpu.device, &gpu.queue, s), format: renderer.color_format() }) as Arc<dyn gs_render::HdrResolve>);
        self.drawn = Some(Drawn { scene, map: cs2_map, effects, painter, props, post });
        Ok(())
    }

    fn view(&mut self, gpu: &Gpu, view: &mut View, size: (u32, u32), draw: &mut gs_render::Scene) {
        let Some(d) = self.drawn.as_mut() else { return };
        if let Some(map) = &d.map {
            // CS2's map alone, seen as far as it reaches.
            view.zfar = view.zfar.max(CS2_MAP_ZFAR);
            let draws = map.draw(&cs2_goldsrc::camera(view, size), &[]);
            // The map's water reads the frame drawn before it: after all else opaque, first of
            // the translucent layers.
            let layers = vec![
                (gs_render::Stage::World, cs2_goldsrc::layer(draws.opaque)),
                (gs_render::Stage::World, cs2_goldsrc::layer(draws.decals)),
                (gs_render::Stage::Opaque, cs2_goldsrc::layer(draws.blended)),
                (gs_render::Stage::Translucent, cs2_goldsrc::layer(draws.water)),
            ];
            *draw = gs_render::Scene { layers, skip_world: true, ..Default::default() };
            if let Some(painter) = d.painter.as_mut() {
                let view_proj = gs_render::camera::view_projection(view, size.0, size.1);
                let (forward, right, up) = gs_render::camera::angle_vectors(view.angles);
                let focal = Vec3::new(view_proj.x_axis.x, view_proj.y_axis.x, view_proj.z_axis.x).length().max(1e-3);
                let seen = cs2_particles::world::View { origin: view.origin.to_array(), forward: forward.to_array(), right: right.to_array(), up: up.to_array(), fov: 2.0 * (1.0 / focal).atan().to_degrees(), world_to_clip: view_proj.to_cols_array(), size };
                let all: Vec<&cs2_particles::world::Effect> = d.effects.iter().collect();
                painter.begin_frame();
                let drawn = painter.draw(&gpu.device, &gpu.queue, &all, &seen, Some(&draws.particles));
                draw.layers.push((gs_render::Stage::Translucent, Arc::new(Particles(drawn)) as Arc<dyn gs_render::LayerDraw>));
            }
            if let Some(layer) = d.props.as_mut() {
                let placed: Vec<cs2_models::Prop> = self.props.iter().map(|p| cs2_models::Prop { model: &p.model, transform: p.transform }).collect();
                let camera = cs2_goldsrc::camera(view, size);
                let frame = cs2_models::PropsFrame { props: &placed, view_proj: camera.view_proj, eye: camera.eye, light: map.model_light() };
                // One drawing, off the game's clock: the models are asked for and waited for.
                drop(layer.props(&gpu.device, &frame));
                layer.finish_loading();
                if let Some(drawn) = layer.props(&gpu.device, &frame) {
                    draw.layers.push((gs_render::Stage::Opaque, drawn));
                }
            }
        }
        if let Some(s) = &d.scene {
            let draws = s.draws(view, size, &draw.brushes);
            draw.brushes.iter_mut().filter(|b| cs2_level::draws_brush(b)).for_each(|b| b.elsewhere = true);
            draw.layers.push((gs_render::Stage::World, draws.surfaces));
            draw.layers.push((gs_render::Stage::World, draws.decals));
            draw.layers.push((gs_render::Stage::Opaque, draws.blended));
            draw.skip_world = true;
        }
        if !draw.layers.is_empty() {
            draw.hdr.clone_from(&d.post);
        }
    }
}

/// The CS2 map's particle effects (`info_particle_system`), each placed where the map puts it
/// and run for `time` seconds (at least three, as they would be some way into play).
fn map_effects(map: &cs2_render::map::Map, time: f64) -> Vec<cs2_particles::world::Effect> {
    const STEP: f32 = 1.0 / 30.0;
    let Ok(vpk) = cs2_assets::package() else { return Vec::new() };
    let mut effects: Vec<cs2_particles::world::Effect> = map
        .effects()
        .iter()
        .filter_map(|e| {
            let definition = cs2_particles::world::Definition::load(&vpk, &e.system).map_err(|err| log::warn!("CS2 map effect {}: {err}", e.system)).ok()?;
            let mut effect = cs2_particles::world::Effect::new(&definition, "", 1);
            effect.place(0, e.origin.to_array(), [e.rotation.x_axis.to_array(), e.rotation.y_axis.to_array(), e.rotation.z_axis.to_array()]);
            Some(effect)
        })
        .collect();
    for _ in 0..(time.max(3.0) as f32 / STEP) as u32 {
        effects.iter_mut().for_each(|e| e.step(STEP, None));
    }
    log::info!("CS2 map effects: {} run ({:?})", effects.len(), map.effects().iter().map(|e| (e.system.as_str(), e.origin)).collect::<Vec<_>>());
    effects
}

/// Particles drawn in the frame's pass.
#[derive(Debug)]
struct Particles(cs2_particles::world::Drawn);

impl gs_render::LayerDraw for Particles {
    fn upload(&self, _write: &mut dyn FnMut(&wgpu::Buffer, u64, &[u8])) {}

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.0.record(pass);
    }

    fn reads_depth(&self) -> bool {
        self.0.reads_depth()
    }

    fn passes(&self, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView) {
        self.0.passes(encoder, depth);
    }
}
