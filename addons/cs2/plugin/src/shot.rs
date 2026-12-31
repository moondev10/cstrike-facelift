//! `cstrike-game cs2-shot`: the game's offline shot ([`cs_plugin::Program::shot`]) with the CS2
//! layer drawing into it — the 1.6 map as a CS2 scene (`--cs2-world`), or CS2's own map of a name
//! (`--cs2-map`) with its particle effects, CS2 models placed in it, CS2 decals, CS2 particle
//! systems, and CS2's hostage as a 1.6 animation poses it.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::Parser;
use cs_plugin::{Program, ShotLayers, ShotRequest, ViewSpec};
use glam::Vec3;
use gs_assets::MapAssets;
use gs_render::{Gpu, Renderer, StudioDraw, StudioLight, View};
use gs_studio::StudioModel;
use gs_studio::anim::Mat3x4;
use gs_studio::pose::{AnimState, PoseParams, entity_rotation, setup_bones};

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
    /// A dynamic light of the engine's, `X,Y,Z,RADIUS,R,G,B` (as `TE_DLIGHT`'s: its colour's
    /// bytes), on the engine's world or the CS2 scene; repeatable.
    #[arg(long = "dlight", allow_hyphen_values = true)]
    dlights: Vec<String>,
    /// A light style's value, `STYLE=VALUE` (264 its normal, 0 its lamps off), on the engine's
    /// world or the CS2 scene; repeatable.
    #[arg(long = "style", value_parser = parse_style)]
    styles: Vec<(usize, i32)>,
    /// A CS2 decal placed on the CS2 map or the CS2 scene, `GROUP@X,Y,Z,NX,NY,NZ` (its decal
    /// group, the point on the surface, the surface's normal); repeatable.
    #[arg(long = "cs2-decal")]
    cs2_decals: Vec<String>,
    /// Every brush entity's `frame` (not 0: a pressed button's look, the `+a` textures).
    #[arg(long)]
    brush_frame: Option<f32>,
    /// A smoke grenade's smoke in the CS2 scene, `X,Y,Z,AGE` or `X,Y,Z,AGE,LEFT` (where it went
    /// off, the seconds since, how much of it is left as it goes: 1 by default); repeatable.
    #[arg(long = "cs2-smoke", allow_hyphen_values = true)]
    cs2_smokes: Vec<String>,
    /// A saved loadout (`cs2_loadout.txt`) for the items below, and its StatTrak kills.
    #[arg(long)]
    cs2_loadout: Option<PathBuf>,
    #[arg(long)]
    cs2_counts: Option<PathBuf>,
    /// A gun or the knife of a team's loadout as the inspect popup shows it, in the CS2 scene,
    /// `TEAM,ITEM@X,Y,Z,YAW` (`t,weapon_ak47@0,0,64,90`, `ct,knife@…`).
    #[arg(long)]
    cs2_item: Option<String>,
    /// A team's gun held before the eye in the CS2 scene, by its engine view model
    /// (`t,v_ak47.mdl`; `t,v_ak47.mdl,left` in the left hand).
    #[arg(long)]
    cs2_gun: Option<String>,
    /// CS2's hostage on the CS2 scene as the engine's model poses it, the engine's own beside it
    /// (48 units to its left), `MODEL,SEQUENCE,FRAME@X,Y,Z,YAW`
    /// (`models/hostage.mdl,walk,64@0,0,0,90`; the frame of 0–256 over the sequence); repeatable,
    /// each in its next look.
    #[arg(long = "cs2-hostage")]
    cs2_hostages: Vec<String>,
    /// A CS2 particle system as it is AGE seconds after a bullet from the first view's eye
    /// started it on the CS2 map, the CS2 scene or the engine's world, `PATH@X,Y,Z,NX,NY,NZ,AGE`
    /// (`particles/impact_fx/impact_concrete.vpcf@0,0,0,0,0,1,0.1`: the point on the surface,
    /// the surface's normal; a gun's tracer: where it starts, and N all of its way);
    /// repeatable.
    #[arg(long = "cs2-particle")]
    cs2_particles: Vec<String>,
    /// How far those and the smokes are from CS2's look in the CS2 scene, 0 to 1
    /// (`cs2_effects_contrast`).
    #[arg(long = "cs2-effects-contrast", default_value_t = 0.0)]
    contrast: f32,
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

/// `"STYLE=VALUE"`.
fn parse_style(s: &str) -> Result<(usize, i32), String> {
    let (style, value) = s.split_once('=').ok_or("expected STYLE=VALUE")?;
    let style: usize = style.parse().map_err(|_| "bad style")?;
    if style >= gs_render::camera::NUM_LIGHTSTYLES {
        return Err("no such style".into());
    }
    Ok((style, value.parse().map_err(|_| "bad value")?))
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

/// `"X,Y,Z,RADIUS,R,G,B"` as the engine's dynamic light in slot `slot`.
fn parse_dlight(text: &str, slot: usize) -> Result<gs_render::DynamicLight> {
    let v: Vec<f32> = text.split(',').map(|s| s.trim().parse()).collect::<Result<_, _>>().with_context(|| format!("bad light {text:?}"))?;
    let [x, y, z, radius, r, g, b] = v[..] else { bail!("light {text:?}: expected X,Y,Z,RADIUS,R,G,B") };
    Ok(gs_render::DynamicLight { slot, origin: Vec3::new(x, y, z), radius, color: [r, g, b].map(|c| c as u8), minlight: 0.0 })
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

/// A smoke grenade's smoke `"X,Y,Z,AGE[,LEFT]"`: where it went off, the seconds since, how much
/// of it is left.
fn parse_smoke(text: &str) -> Result<(Vec3, f32, f32)> {
    let v: Vec<f32> = text.split(',').map(|s| s.trim().parse()).collect::<Result<_, _>>().with_context(|| format!("bad smoke {text:?}"))?;
    match v[..] {
        [x, y, z, age] => Ok((Vec3::new(x, y, z), age, 1.0)),
        [x, y, z, age, left] => Ok((Vec3::new(x, y, z), age, left)),
        _ => bail!("smoke {text:?}: expected X,Y,Z,AGE or X,Y,Z,AGE,LEFT"),
    }
}

/// An item of a team's loadout as the inspect popup shows it, and where.
struct ItemSpec {
    team: usize,
    item: cs2_models::InspectItem,
    transform: glam::Mat4,
}

/// The loadout team `name` (`t`, `ct`) names.
fn team(name: &str) -> Result<usize> {
    match name {
        "t" => Ok(cs2_items::loadout::T),
        "ct" => Ok(cs2_items::loadout::CT),
        _ => bail!("team {name:?}: expected t or ct"),
    }
}

impl ItemSpec {
    /// `"TEAM,ITEM@X,Y,Z,YAW"`.
    fn parse(text: &str) -> Result<Self> {
        let (side, rest) = text.split_once(',').with_context(|| format!("item {text:?}: expected TEAM,ITEM@X,Y,Z,YAW"))?;
        let PropSpec { model, transform } = PropSpec::parse(rest)?;
        let item = if model == "knife" { cs2_models::InspectItem::Knife } else { cs2_models::InspectItem::Gun(model) };
        Ok(Self { team: team(side)?, item, transform })
    }
}

/// A team's gun held before the eye: the engine's view model, in which hand.
struct GunSpec {
    team: usize,
    model: String,
    left: bool,
}

impl GunSpec {
    /// `"TEAM,MODEL[,left]"`.
    fn parse(text: &str) -> Result<Self> {
        let words: Vec<&str> = text.split(',').collect();
        let (&[side, model], left) = (match words[..] {
            [_, _] => (&words[..], false),
            [_, _, "left"] => (&words[..2], true),
            _ => bail!("gun {text:?}: expected TEAM,MODEL[,left]"),
        }) else {
            bail!("gun {text:?}: expected TEAM,MODEL[,left]");
        };
        Ok(Self { team: team(side)?, model: format!("models/{model}"), left })
    }
}

/// A 1.6 hostage model in a pose of one of its sequences, for CS2's to follow: the model, its
/// bones in the world, and the engine's own drawn beside it.
struct HostageSpec {
    model: Arc<StudioModel>,
    bones: Vec<Mat3x4>,
    beside: Vec<Mat3x4>,
}

impl HostageSpec {
    /// How far to its left the engine's own is drawn.
    const BESIDE: f32 = 48.0;

    /// `"MODEL,SEQUENCE,FRAME@X,Y,Z,YAW"`.
    fn parse(fs: &gs_fs::FileSystem, text: &str) -> Result<Self> {
        let expected = || format!("hostage {text:?}: expected MODEL,SEQUENCE,FRAME@X,Y,Z,YAW");
        let (what, at) = text.split_once('@').with_context(expected)?;
        let [path, label, frame] = what.split(',').collect::<Vec<_>>()[..] else { bail!(expected()) };
        let v: Vec<f32> = at.split(',').map(|s| s.trim().parse()).collect::<Result<_, _>>().with_context(expected)?;
        let [x, y, z, yaw] = v[..] else { bail!(expected()) };
        let model = gs_assets::load_studio(fs, path)?;
        let sequence = model.sequences.iter().position(|s| s.label.eq_ignore_ascii_case(label)).with_context(|| format!("{path}: no sequence {label}"))?;
        let state = AnimState { sequence: sequence as i32, prev_sequence: sequence as i32, frame: frame.trim().parse().with_context(expected)?, controller: [127; 4], prev_controller: [127; 4], ..AnimState::default() };
        let pose = |x: f32, y: f32| setup_bones(&model, &state, &entity_rotation([x, y, z], [0.0, yaw, 0.0]), &PoseParams { time: 0.0, interpolate: false, mirror: false }).bones;
        let (sin, cos) = yaw.to_radians().sin_cos();
        let (bones, beside) = (pose(x, y), pose(x - sin * Self::BESIDE, y + cos * Self::BESIDE));
        Ok(Self { model: Arc::new(model), bones, beside })
    }
}

/// A CS2 particle system for the shot: its path, where and which way it starts, and its age.
struct ParticleSpec {
    system: String,
    at: Vec3,
    way: Vec3,
    age: f32,
}

impl ParticleSpec {
    /// `"PATH@X,Y,Z,NX,NY,NZ,AGE"`.
    fn parse(text: &str) -> Result<Self> {
        let (system, at) = text.split_once('@').with_context(|| format!("particle {text:?}: expected PATH@X,Y,Z,NX,NY,NZ,AGE"))?;
        let v: Vec<f32> = at.split(',').map(|s| s.trim().parse()).collect::<Result<_, _>>().with_context(|| format!("bad particle place {at:?}"))?;
        let [x, y, z, nx, ny, nz, age] = v[..] else { bail!("particle {text:?}: expected X,Y,Z,NX,NY,NZ,AGE") };
        Ok(Self { system: system.to_owned(), at: Vec3::new(x, y, z), way: Vec3::new(nx, ny, nz), age })
    }
}

/// The command, `args` its command line from its name on.
pub fn run(program: &dyn Program, args: &[String]) -> Result<()> {
    let a = Args::parse_from(args);
    let fs = program.file_system(a.basedir, &a.game)?;
    let vec3 = |v: Option<Vec<f32>>| v.map(|v| Vec3::new(v[0], v[1], v[2]));
    let mut views = a.views.iter().map(|v| ViewSpec::parse(v)).collect::<Result<Vec<_>>>()?;
    if views.is_empty() {
        views.push(ViewSpec { pos: vec3(a.pos), angles: vec3(a.ang) });
    }
    let fog = gs_render::Fog { user: a.fog.as_deref().map(cs_plugin::parse_fog).transpose()?, underwater: a.underwater };
    let req = ShotRequest { map: a.map, views, yaws: a.yaws, fov: a.fov, size: a.size, time: a.time, out: a.out, fog };
    let mut layers = Cs2Layers {
        world: a.cs2_world,
        sky: a.cs2_sky,
        map_name: a.cs2_map,
        props: a.cs2_props.iter().map(|p| PropSpec::parse(p)).collect::<Result<Vec<_>>>()?,
        decals: a.cs2_decals.iter().map(|d| DecalSpec::parse(d)).collect::<Result<Vec<_>>>()?,
        dlights: a.dlights.iter().enumerate().map(|(slot, l)| parse_dlight(l, slot)).collect::<Result<Vec<_>>>()?,
        styles: a.styles,
        smokes: a.cs2_smokes.iter().map(|s| parse_smoke(s)).collect::<Result<Vec<_>>>()?,
        loadout: a.cs2_loadout.map(|p| std::fs::read_to_string(&p).with_context(|| p.display().to_string())).transpose()?.map_or_else(cs2_items::Loadout::default, |t| cs2_items::Loadout::parse(&t)),
        counts: a.cs2_counts,
        item: a.cs2_item.as_deref().map(ItemSpec::parse).transpose()?,
        gun: a.cs2_gun.as_deref().map(GunSpec::parse).transpose()?,
        hostages: a.cs2_hostages.iter().map(|h| HostageSpec::parse(&fs, h)).collect::<Result<Vec<_>>>()?,
        particles: a.cs2_particles.iter().map(|p| ParticleSpec::parse(p)).collect::<Result<Vec<_>>>()?,
        contrast: a.contrast.clamp(0.0, 1.0),
        eye: req.views.first().and_then(|v| v.pos).unwrap_or(Vec3::ZERO),
        time: a.time,
        brush_frame: a.brush_frame,
        drawn: None,
    };
    program.shot(&fs, &req, &mut layers)
}

/// What the shot asks of the CS2 layer, and what it made of it once the map is loaded.
struct Cs2Layers {
    world: bool,
    sky: String,
    map_name: Option<String>,
    props: Vec<PropSpec>,
    decals: Vec<DecalSpec>,
    dlights: Vec<gs_render::DynamicLight>,
    styles: Vec<(usize, i32)>,
    smokes: Vec<(Vec3, f32, f32)>,
    loadout: cs2_items::Loadout,
    counts: Option<PathBuf>,
    item: Option<ItemSpec>,
    gun: Option<GunSpec>,
    hostages: Vec<HostageSpec>,
    particles: Vec<ParticleSpec>,
    contrast: f32,
    /// The first view's eye.
    eye: Vec3,
    time: f64,
    brush_frame: Option<f32>,
    drawn: Option<Drawn>,
}

/// The CS2 scene or map, its effects and models, and its post-processing.
struct Drawn {
    scene: Option<cs2_level::Scene>,
    map: Option<cs2_render::map::Map>,
    effects: Vec<cs2_particles::world::Effect>,
    /// The systems asked for by themselves.
    particles: Vec<cs2_particles::world::Effect>,
    painter: Option<cs2_particles::world::Painter>,
    props: Option<cs2_models::Layer>,
    smokes: Option<cs2_effects::smokes::Smokes>,
    /// What draws the loadout's items and the hostages in the scene.
    dressed: Option<cs2_models::Layer>,
    /// The engine's own hostages (full bright).
    beside: Vec<StudioDraw>,
    post: Option<Arc<cs2_goldsrc::Post>>,
}

impl ShotLayers for Cs2Layers {
    /// The CS2 layer's: it draws on Vulkan alone (as the game takes it for the layer).
    fn backends(&self) -> &[wgpu::Backend] {
        &[wgpu::Backend::Vulkan]
    }

    fn prepare(&mut self, gpu: &Gpu, renderer: &mut Renderer, map: &MapAssets) -> Result<()> {
        let depth = renderer.depth_format();
        let models = |loadout: cs2_items::Loadout| cs2_models::Layer::new(&gpu.device, &gpu.queue, (cs2_render::post::FORMAT, depth), cs2_render::post::samples(), loadout, "english");
        let mut dressed = (self.world && (self.item.is_some() || self.gun.is_some() || !self.hostages.is_empty())).then(|| models(self.loadout.clone())).transpose()?;
        if let Some((layer, counts)) = dressed.as_mut().zip(self.counts.clone()) {
            layer.keep_counts(counts);
        }
        // The CS2 models placed in the map, and those the systems throw, draw with it, in its
        // shadows.
        let props = (!self.particles.is_empty() || !self.props.is_empty() && self.map_name.is_some()).then(|| models(cs2_items::Loadout::default())).transpose()?;
        let shadows = |of: Option<&cs2_models::Layer>| of.map_or_else(|| cs2_render::shadows::Shadows::new(&gpu.device), |l| l.shadows());
        let mut scene = if self.world { cs2_level::Scene::new(&gpu.device, &gpu.queue, renderer, map, shadows(dressed.as_ref().or(props.as_ref()))) } else { None };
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
        let cs2_map = self.map_name.as_deref().map(|name| cs2_render::map::Map::load(&gpu.device, &gpu.queue, cs2_goldsrc::targets(renderer), name, shadows(props.as_ref()))).transpose()?;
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
        let mut particles = Vec::new();
        if !self.particles.is_empty() {
            let vpk = cs2_assets::package()?;
            for p in &self.particles {
                match cs2_effects::alone(&vpk, &p.system, [p.at, p.way, self.eye], p.age, scene.as_ref(), self.contrast) {
                    Ok(effect) => {
                        log::info!("CS2 particles {}: {:?} a system, {} models", p.system, effect.counts(), effect.models().len());
                        particles.push(effect);
                    }
                    Err(e) => log::warn!("CS2 particles {}: {e}", p.system),
                }
            }
        }
        let painter = (!effects.is_empty() || !particles.is_empty()).then(|| cs2_particles::world::Painter::new(&gpu.device, &gpu.queue, cs2_render::post::FORMAT, Some(renderer.depth_format()), cs2_render::post::samples()));
        let shared = cs2_map.as_ref().map(|m| m.shadows()).or_else(|| scene.as_ref().map(|s| s.shadows())).or_else(|| props.as_ref().map(|p| p.shadows()));
        let post = shared.map(|s| Arc::new(cs2_goldsrc::Post { post: cs2_render::post::Post::new(&gpu.device, &gpu.queue, s), format: renderer.color_format() }));
        let smokes = if self.smokes.is_empty() || scene.is_none() { None } else { cs2_effects::smokes::Smokes::new(&gpu.device, &gpu.queue, renderer, &*cs2_assets::package()?) };
        let beside = self
            .hostages
            .iter()
            .map(|h| StudioDraw {
                model: renderer.upload_studio(Arc::clone(&h.model)),
                bones: h.beside.clone(),
                light: StudioLight::FULLBRIGHT,
                local_lights: Vec::new(),
                origin: h.beside.first().map_or([0.0; 3], |b| [b[0][3], b[1][3], b[2][3]]),
                body: 0,
                skin: 0,
                rendermode: gs_render::RenderMode::Normal,
                blend: 1.0,
                view_model: false,
                mirrored: false,
                shell: None,
                tint: None,
            })
            .collect();
        self.drawn = Some(Drawn { scene, map: cs2_map, effects, particles, painter, props, smokes, dressed, beside, post });
        Ok(())
    }

    fn view(&mut self, gpu: &Gpu, view: &mut View, size: (u32, u32), draw: &mut gs_render::Scene) {
        if let Some(frame) = self.brush_frame {
            draw.brushes.iter_mut().for_each(|b| b.frame = frame);
        }
        let Some(d) = self.drawn.as_mut() else { return };
        draw.dlights.clone_from(&self.dlights);
        for &(style, value) in &self.styles {
            view.light_styles[style] = value;
        }
        // What CS2's own map lights its world's particles with.
        let mut lighting = None;
        if let Some(map) = &d.map {
            // CS2's map alone, seen as far as it reaches.
            view.zfar = view.zfar.max(CS2_MAP_ZFAR);
            let draws = map.draw(&cs2_goldsrc::camera(view, size, view.time), &[], Vec::new());
            lighting = Some(Arc::clone(&draws.particles));
            // The map's water reads the frame drawn before it: after all else opaque, first of
            // the translucent layers.
            let layers = vec![
                (gs_render::Stage::World, cs2_goldsrc::layer(draws.opaque)),
                (gs_render::Stage::World, cs2_goldsrc::layer(draws.decals)),
                (gs_render::Stage::Opaque, cs2_goldsrc::layer(draws.blended)),
                (gs_render::Stage::Translucent, cs2_goldsrc::layer(draws.water)),
            ];
            *draw = gs_render::Scene { layers, skip_world: true, ..Default::default() };
            if let Some(painter) = d.painter.as_mut().filter(|_| !d.effects.is_empty()) {
                let all: Vec<&cs2_particles::world::Effect> = d.effects.iter().collect();
                painter.begin_frame();
                let drawn = painter.draw(&gpu.device, &gpu.queue, &all, &seen(view, size), Some(&draws.particles), cs2_particles::world::Look::CS2);
                draw.layers.push((gs_render::Stage::Translucent, Arc::new(Particles(drawn)) as Arc<dyn gs_render::LayerDraw>));
            }
            if let Some(layer) = d.props.as_mut() {
                let light = map.model_light();
                let placed: Vec<cs2_models::Prop> = self.props.iter().map(|p| cs2_models::Prop { model: &p.model, transform: p.transform, light }).collect();
                let camera = cs2_goldsrc::camera(view, size, view.time);
                let frame = cs2_models::PropsFrame { props: &placed, view_proj: camera.view_proj, eye: camera.eye };
                // One drawing, off the game's clock: the models are asked for and waited for.
                drop(layer.props(&gpu.device, &frame));
                layer.finish_loading();
                if let Some(drawn) = layer.props(&gpu.device, &frame) {
                    draw.layers.push((gs_render::Stage::Opaque, drawn));
                }
            }
        }
        if let Some(s) = d.scene.as_mut() {
            s.set_light_styles(&view.light_styles);
            s.set_dynamic_lights(&draw.dlights);
            let draws = s.draws(view, size, view.time, &draw.brushes);
            draw.brushes.iter_mut().filter(|b| cs2_level::draws_brush(b)).for_each(|b| b.elsewhere = true);
            draw.layers.push((gs_render::Stage::World, draws.surfaces));
            draw.layers.push((gs_render::Stage::World, draws.decals));
            draw.layers.push((gs_render::Stage::Opaque, draws.blended));
            draw.skip_world = true;
            if let Some(smokes) = d.smokes.as_mut() {
                let standing: Vec<cs_plugin::Smoke> = (1..).zip(&self.smokes).map(|(id, &(at, age, left))| cs_plugin::Smoke { id, origin: at.to_array(), age, left }).collect();
                let mut frame = cs_plugin::RenderFrame::new(view, size, self.time, None, &[], &[]);
                if let Some(post) = &d.post {
                    frame.draw_in_high_range(Arc::clone(post) as Arc<dyn gs_render::HdrResolve>);
                }
                frame.set_smokes(&standing);
                smokes.set_contrast(self.contrast);
                smokes.settle(s, &frame);
                smokes.draw(s, &mut frame);
                draw.layers.extend(frame.finish().layers);
            }
            if let Some(layer) = d.dressed.as_mut() {
                if let Some(i) = &self.item {
                    let frame = cs2_models::InspectFrame { view, width: size.0, height: size.1, transform: i.transform, light: s.model_light(i.transform.w_axis.truncate().to_array()), time: self.time };
                    draw.layers.extend(layer.inspected(&gpu.device, i.team, &i.item, &frame).map(|drawn| (gs_render::Stage::Opaque, drawn)));
                }
                if let Some(gun) = &self.gun {
                    draw.layers.extend(held_gun(layer, gun, view, size, s.model_light(view.origin.to_array())).map(|drawn| (gs_render::Stage::ViewModel, drawn)));
                }
                let models: Vec<cs2_models::HostageModel> = self
                    .hostages
                    .iter()
                    .enumerate()
                    .map(|(entity, h)| cs2_models::HostageModel { entity, model: &h.model, bones: &h.bones, light: s.model_light(h.bones.first().map_or([0.0; 3], |b| [b[0][3], b[1][3], b[2][3]])), opacity: 1.0 })
                    .collect();
                let frame = cs2_models::HostagesFrame { view, width: size.0, height: size.1, models: &models };
                // One drawing, off the game's clock: the looks are asked for and waited for.
                let mut taken = vec![false; models.len()];
                drop(layer.hostages(&gpu.device, &frame, &mut taken));
                layer.finish_loading();
                draw.layers.extend(layer.hostages(&gpu.device, &frame, &mut taken));
                draw.studios.extend_from_slice(&d.beside);
            }
        }
        if let (Some(post), None, None) = (&d.post, &d.map, &d.scene) {
            // Over the engine's world (`cs2_world 0`).
            draw.layers.push((gs_render::Stage::World, cs2_goldsrc::layer(post.post.without_volume())));
        }
        if let (Some(painter), false) = (d.painter.as_mut(), d.particles.is_empty()) {
            // As the game draws them (on CS2's own map as CS2 does), and the models they throw.
            let all: Vec<&cs2_particles::world::Effect> = d.particles.iter().collect();
            painter.begin_frame();
            let mut drawn = painter.draw(&gpu.device, &gpu.queue, &all, &seen(view, size), lighting.as_deref(), cs2_particles::world::Look::of(self.contrast));
            if let Some(post) = &d.post {
                post.post.set_glow(cs2_render::post::Glow { held: None, world: drawn.take_glow() });
            }
            draw.layers.push((gs_render::Stage::Translucent, Arc::new(Particles(drawn)) as Arc<dyn gs_render::LayerDraw>));
            let lit = |m: cs2_particles::world::ModelDraw| {
                let light = d.scene.as_ref().map_or_else(|| cs2_goldsrc::model_light(&gs_render::StudioLight::FULLBRIGHT), |s| s.model_light(m.pos));
                (m, light)
            };
            let models: Vec<_> = all.iter().flat_map(|e| e.models()).map(lit).collect();
            if let Some(layer) = d.props.as_mut().filter(|_| !models.is_empty()) {
                let placed = cs2_effects::thrown_props(&models);
                let camera = cs2_goldsrc::camera(view, size, view.time);
                let frame = cs2_models::PropsFrame { props: &placed, view_proj: camera.view_proj, eye: camera.eye };
                drop(layer.props(&gpu.device, &frame));
                layer.finish_loading();
                if let Some(drawn) = layer.props(&gpu.device, &frame) {
                    draw.layers.push((gs_render::Stage::Opaque, drawn));
                }
            }
        }
        if !draw.layers.is_empty() {
            draw.hdr = d.post.as_ref().map(|p| Arc::clone(p) as Arc<dyn gs_render::HdrResolve>);
        }
    }
}

/// `gun` held before the eye of `view`, its draw over: asked for and waited for, begun and then
/// drawn some seconds on.
fn held_gun(layer: &mut cs2_models::Layer, gun: &GunSpec, view: &View, size: (u32, u32), light: cs2_render::models::Light) -> Option<Arc<dyn gs_render::LayerDraw>> {
    const DRAWN: f64 = 3.0;
    let [fov, x, y, z] = cs2_models::VIEWMODEL_CVARS.map(|(_, default, _, _)| default);
    let knife = cs2_items::weapons::file_name(&gun.model).eq_ignore_ascii_case(cs2_items::weapons::KNIFE);
    let frame = |time: f64| cs2_models::ViewModelFrame {
        view,
        width: size.0,
        height: size.1,
        model: &gun.model,
        origin: view.origin.to_array(),
        angles: [-view.angles.x, view.angles.y, view.angles.z],
        motion: None,
        fov,
        offset: [x, y, z],
        light,
        action: None,
        action_age: 0.0,
        silenced: true,
        time,
        mirrored: gun.left == knife,
        own: true,
        team: if gun.team == cs2_items::loadout::T { 1 } else { 2 },
        ammo: Some((30, 90)),
        busy_for: None,
        in_time: false,
        weather: Default::default(),
        shadows: true,
    };
    drop(layer.frame(&frame(0.0)));
    layer.finish_loading();
    drop(layer.frame(&frame(0.0)));
    layer.frame(&frame(DRAWN))
}

/// What CS2's particle shaders take of `view` over `size`.
fn seen(view: &View, size: (u32, u32)) -> cs2_particles::world::View {
    let view_proj = gs_render::camera::view_projection(view, size.0, size.1);
    let (forward, right, up) = gs_render::camera::angle_vectors(view.angles);
    let focal = Vec3::new(view_proj.x_axis.x, view_proj.y_axis.x, view_proj.z_axis.x).length().max(1e-3);
    cs2_particles::world::View { origin: view.origin.to_array(), forward: forward.to_array(), right: right.to_array(), up: up.to_array(), fov: 2.0 * (1.0 / focal).atan().to_degrees(), world_to_clip: view_proj.to_cols_array(), size }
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
