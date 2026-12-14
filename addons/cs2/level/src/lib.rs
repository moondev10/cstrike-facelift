//! A 1.6 map as a CS2 scene ([`cs2_render::map::Desc`]), drawn by CS2's map renderer: its
//! models' faces as lightmapped geometry and water, each texture a material (its colour as
//! CS2's albedo, and the relief its brightness suggests as CS2's octahedral normal), lit by a
//! bake of its sun and sky as CS2 bakes its maps' ([`bake`]). Under the lighting of CS2's map of
//! the same name when there is one (its sun, sky, fog and post-processing, its world's mean
//! brightness the textures are brought to), else of its own sun, the CS2 sky like its own and
//! CS2's usual post-processing.

mod bake;
mod lamps;
mod materials;
mod skybox;
mod sun;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use cs2_render::map::{self, Baking, Bloom, Curve, Desc, DrawCall, Fog, Image, ImageFormat, Instance, Kind, Lighting, Map, Material, Params, Placed, Post, Shader, Sun, Texture, Vertex};
use glam::{Mat4, Vec2, Vec3};
use gs_assets::{MapAssets, RgbaImage};
use gs_formats::miptex::MipTex;
use gs_render::camera::{NORMAL_STYLE, NUM_LIGHTSTYLES};
use gs_render::lightmap::Lightmaps;
use gs_render::world::{Batch, SurfaceKind, WorldMesh, entity_bottom};
use gs_render::{BrushInstance, LayerDraw, RenderMode, Renderer, View};
use gs_world::World;

pub use self::lamps::Lamp;
pub use self::skybox::{AUTO as SKY_DEFAULT, OPTIONS as SKY_OPTIONS};

/// A map without a CS2 counterpart, lit as CS2's de_dust2 [measured there]: its sun as bright
/// as de_dust2's (2.5) for as much light as de_dust2's sun adds to its own lightmaps (their
/// luminance 0.93), and the bounces' scales of de_dust2's `light_environment`.
const SUN: f32 = 2.5;
const SUN_IN_DUST2_LIGHTMAPS: f32 = 0.93;
const SUN_BOUNCE: f32 = 1.75;
/// Such a map's sun as wide in the sky as de_dust2's (its `angulardiameter`, degrees).
const SUN_ANGULAR_DIAMETER: f32 = 0.25;
const SKY_BOUNCE: f32 = 1.7;
/// The sky's light a map without a counterpart is baked with: its CS2 sky cube's average as the
/// sky shader draws it, times de_dust2's `skytexturescale` (which takes de_dust2's sky cube to
/// its `skycolor` at its `skyintensity`) [measured].
const SKY_TEXTURE_SCALE: f32 = 1.2;
/// The scene's exposure against CS2's: at 0.7 (de_dust2's sunlit views as CS2's own) the
/// player found it a third too dark, at 1 blinding on de_dust2; between them.
const EXPOSURE: f32 = 0.85;
/// A model's light probes' brightest side no darker than this times the light arriving at the
/// surfaces around.
const MODEL_FLOOR: f32 = 2.0;

/// A probe's `faces` brought up where its brightest is under `floor`: all by the one factor
/// that brings that one to it, so the light keeps where it comes from (a lamp overhead still
/// lights from above and leaves the underside dark: each face brought up to the floor by itself
/// left a model the same light from every side, no shade on it); `floor` itself where there is
/// no light.
fn raised(faces: [Vec3; 6], floor: Vec3) -> [Vec3; 6] {
    let brightest = faces.iter().copied().map(luminance).fold(0.0, f32::max);
    if brightest >= luminance(floor) {
        faces
    } else if brightest < 1e-6 {
        [floor; 6]
    } else {
        faces.map(|f| f * (luminance(floor) / brightest))
    }
}
/// CS2's usual post-processing (de_dust2's and de_train's `.vpost`: nearly linear to its white
/// point; de_dust2's bloom, screened, its five levels even and untinted).
const CURVE: Curve = Curve { shoulder: 0.0, linear: 0.0009, angle: 0.0009, toe: 1.0, toe_num: 1.0, toe_denom: 1.0, white: 1.648_926 };
const BLOOM: Bloom = Bloom { screen: 0.184, add: 0.0, blur: 0.0, threshold: 1.974, width: 2.364, skybox: 0.9994, weights: [0.2; 5], tints: [[1.0; 3]; 5] };
/// 1.6's textures as CS2's albedos ([`calibration`]): brought to the luminance of the CS2
/// counterpart's world's mean colour, or else of CS2 de_dust2's world's (0.43) [measured]; but
/// the bright texels of the brightest faces no brighter than 0.6 [measured: it brings
/// de_dust2's sunlit views' median (153) to CS2's (149–176); 0.8 burnt its sand out], as a dark
/// map's brought to a bright one's mean would.
const ALBEDO_LUMINANCE: f32 = 0.43;
const ALBEDO_BRIGHTEST_SHARE: f32 = 0.05;
const ALBEDO_CEILING: f32 = 0.6;
/// No single texture's bright texels (its tenth brightest) above this: a pale floor brought to
/// its map's mean burnt out in CS2's sun [measured over the stock maps' spawn views: de_nuke's
/// clipped share 12% → 3%, de_cbble's 3.7% → 0.4%].
const TEXTURE_CEILING: f32 = 0.4;
/// How much of a 1.6 texture's spread about its mean its CS2 albedo keeps: the dithered
/// palettes' speckle burns out in CS2's sun where its own textures' smoother detail does not
/// (the frame's luminance spread at the comparison views: ours 91, CS2's 58) [measured; the
/// value tuned to it].
const ALBEDO_CONTRAST: f32 = 0.6;
/// How steep the relief made from a texture's brightness is [INFERENCE: gentler than the old
/// world's, as CS2's surfaces' normal maps read beside 1.6's colours].
const RELIEF: f32 = 2.0;
/// The engine's water: its texels to a tile of its texture, and the sway of its texture as
/// `EmitWaterPolys` turns it (a sixteenth of a tile across, eight waves to a tile, a radian a
/// second); how bright its body is against its texture (which the original draws fullbright)
/// and how much of what is under it shows through seen straight down [INFERENCE: the old
/// world's look].
const WATER_TILE: f32 = 64.0;
const WATER_SWAY: [f32; 4] = [0.125, 8.0, 1.0, 0.0];
const WATER_BODY: f32 = 0.75;
const WATER_CLEAR: f32 = 0.3;

/// The sun's baked shadow against the light around: this many texels a luxel each way (2 units
/// a texel against the luxels' 16; CS2 bakes its maps' about a unit a luxel [measured:
/// de_dust2's 8192² lightmaps, a median 0.97 units a luxel over its world]), halved while the
/// texture would pass the device's largest or this many texels.
const SHADOW_FINE: u32 = 8;
const SHADOW_TEXELS: u64 = 2048 * 256 * 64;

/// How far apart the model light's probes are (units) [INFERENCE: CS2 bakes its probes on a
/// grid of about this spacing], and the rays each probe's direction takes in.
const PROBE_SPACING: f32 = 64.0;
const PROBE_RAYS: usize = 128;

/// A scene's solid (the world's point hull) by itself: its traces, free of the rest of the
/// scene (any thread may ask it).
#[derive(Clone, Copy)]
pub struct Solids<'a>(Option<gs_world::Hull<'a>>);

impl Solids<'_> {
    /// [`Scene::trace`].
    pub fn trace(&self, from: [f32; 3], to: [f32; 3]) -> Option<f32> {
        self.hit(from, to).map(|(f, _)| f)
    }

    /// [`Scene::hit`].
    pub fn hit(&self, from: [f32; 3], to: [f32; 3]) -> Option<(f32, [f32; 3])> {
        let tr = self.0?.trace(from, to, to, gs_world::Variant::Pm);
        (tr.fraction < 1.0 && !tr.allsolid).then_some((tr.fraction, tr.plane_normal))
    }

    /// [`Scene::in_solid`].
    pub fn in_solid(&self, p: [f32; 3]) -> bool {
        self.0.is_some_and(|hull| hull.trace(p, p, p, gs_world::Variant::Pm).startsolid)
    }
}

/// A 1.6 map drawn by CS2's map renderer, and what else it tells of the map: its solid's
/// traces, its lamps, its open sky.
pub struct Scene {
    map: Map,
    /// The CS2 sky the map is drawn under by default, what picks another, and the choice in
    /// force.
    sky: Option<String>,
    sky_of: SkyOf,
    sky_choice: String,
    /// The map's own 1.6 sky as a cube, for the original's choice.
    original_sky: Option<Image>,
    light: Arc<SceneLight>,
    retexturer: Retexturer,
}

/// A map texture's material in the scene ([`Retexturer`]): its index, the texture's name and
/// width, whether it is water.
struct Retexture {
    material: usize,
    name: String,
    width: u32,
    wet: bool,
}

/// What makes the scene's materials anew from other images of the map's textures, on any thread
/// ([`Scene::replace_material`] puts them in).
#[derive(Clone)]
pub struct Retexturer {
    /// Each map texture's material, `None` for one the scene does not draw.
    textures: Arc<Vec<Option<Retexture>>>,
    calibration: Calibration,
}

impl Retexturer {
    /// The material of the map's `index`th texture drawn from `image` (of any size, in its own
    /// colours, a clear texel alpha 0) as its own is made: with `relief`'s normals (X right, Y
    /// down the texture, `·0.5 + 0.5` bytes; of the image's size), else its brightness' slope as
    /// steep on the wall. Its index among the scene's materials and the material.
    pub fn material(&self, index: usize, image: &RgbaImage, relief: Option<&RgbaImage>) -> Option<(usize, Material)> {
        let r = self.textures.get(index)?.as_ref()?;
        if image.width == 0 || image.height == 0 || image.pixels.len() as u64 != u64::from(image.width) * u64::from(image.height) * 4 {
            return None;
        }
        let own = Some((image.width, image.height, image.pixels.as_slice()));
        let made = if r.wet {
            water(&r.name, own, self.calibration)
        } else {
            let relief = match relief.filter(|n| (n.width, n.height, n.pixels.len()) == (image.width, image.height, image.pixels.len())) {
                Some(normals) => Relief::Normals(&normals.pixels),
                None => Relief::Slope(RELIEF * image.width as f32 / r.width.max(1) as f32),
            };
            material(&r.name, own, relief, self.calibration)
        };
        Some((r.material, made))
    }
}

/// What a material's relief is made of.
enum Relief<'a> {
    /// The texture's brightness' slope, this steep per texel ([`materials::surface`]).
    Slope(f32),
    /// Normals given per texel: X right and Y down the texture, `·0.5 + 0.5` bytes (RGBA).
    Normals(&'a [u8]),
}

/// The world and what lights a model in it, which threads but the frame's ask too.
pub struct SceneLight {
    spatial: World,
    head: i32,
    /// What lights a model in the scene: the light each texel of the atlas sends off (the atlas's
    /// size) and where each face's luxels lie in it, the sky's light, the sun (towards it, its
    /// light).
    sent: Vec<Vec3>,
    /// The light arriving at each texel (the bake's irradiance): a model among those surfaces
    /// takes no less (as the old world lit a model by the lightmap under it).
    arriving: Vec<Vec3>,
    sky_light: Vec3,
    atlas_width: u32,
    atlas_height: u32,
    faces: Vec<Option<FaceLuxels>>,
    sun: Option<(Vec3, Vec3)>,
    /// The light probes baked so far, by grid corner ([`PROBE_SPACING`] apart).
    probes: Mutex<HashMap<[i32; 3], [Vec3; 6]>>,
    /// The lamps as they light the scene: a probe takes each one it sees directly.
    lamps: Vec<Lamp>,
}

/// Where a lit face's luxels lie: its plane, its texture axes, and its lightmap's corner (in
/// texture space), size and place in the atlas.
struct FaceLuxels {
    normal: Vec3,
    dist: f32,
    axes: [[f32; 4]; 2],
    mins: [i32; 2],
    size: (u32, u32),
    texel: (u32, u32),
}

impl FaceLuxels {
    fn new(bsp: &gs_formats::bsp::Bsp, lightmaps: &Lightmaps, f: usize) -> Option<FaceLuxels> {
        let lm = lightmaps.faces.get(f)?.as_ref()?;
        let face = bsp.faces.get(f)?;
        let plane = bsp.planes.get(usize::from(face.plane))?;
        let tex = bsp.texinfo.get(usize::from(face.texinfo))?;
        Some(FaceLuxels { normal: Vec3::from(plane.normal), dist: plane.dist, axes: tex.vecs, mins: lm.texture_mins, size: lm.size, texel: lm.texel })
    }

    /// The atlas texel where the line from `from` along `dir` meets the face's plane.
    fn texel(&self, from: Vec3, dir: Vec3, width: u32) -> Option<usize> {
        let along = self.normal.dot(dir);
        if along.abs() < 1e-6 {
            return None;
        }
        let p = from + dir * ((self.dist - self.normal.dot(from)) / along);
        let coord = |k: usize| p.dot(Vec3::new(self.axes[k][0], self.axes[k][1], self.axes[k][2])) + self.axes[k][3];
        let i = (((coord(0) - self.mins[0] as f32) / 16.0).round().max(0.0) as u32).min(self.size.0.saturating_sub(1));
        let j = (((coord(1) - self.mins[1] as f32) / 16.0).round().max(0.0) as u32).min(self.size.1.saturating_sub(1));
        Some((self.texel.1 + j) as usize * width as usize + (self.texel.0 + i) as usize)
    }

    /// The atlas UV (of an atlas `width` by `height` luxels) of `p` on the face, as the face's
    /// vertices have theirs (`Lightmaps::coords`).
    fn uv(&self, p: Vec3, (width, height): (u32, u32)) -> [f32; 2] {
        let coord = |k: usize| p.dot(Vec3::new(self.axes[k][0], self.axes[k][1], self.axes[k][2])) + self.axes[k][3];
        [
            (coord(0) - self.mins[0] as f32 + self.texel.0 as f32 * 16.0 + 8.0) / (width as f32 * 16.0),
            (coord(1) - self.mins[1] as f32 + self.texel.1 as f32 * 16.0 + 8.0) / (height as f32 * 16.0),
        ]
    }
}

/// What picks a CS2 sky for a map ([`skybox::choose`]): its name, its own sky's name, whether
/// that is a night's.
struct SkyOf {
    map: String,
    skyname: String,
    night: bool,
}

/// A frame's draws of the scene, both into the same frame.
pub struct Draws {
    /// Its sky and opaque surfaces, in place of the engine's world and brush entities
    /// ([`gs_render::Stage::World`]).
    pub surfaces: Arc<dyn LayerDraw>,
    /// CS2's decals over its opaque surfaces (after them, [`gs_render::Stage::World`]).
    pub decals: Arc<dyn LayerDraw>,
    /// Its water and see-through surfaces, over the opaque entities seen through them
    /// ([`gs_render::Stage::Opaque`]).
    pub blended: Arc<dyn LayerDraw>,
}

/// How a map's 1.6 colours become CS2 albedos: a gain per channel.
#[derive(Debug, Clone, Copy)]
struct Calibration {
    gain: Vec3,
}

impl Scene {
    /// `assets`' world as a CS2 scene drawn into `renderer`'s frame pass, the frame's sun
    /// shadows and lights shared with its models in `shadows`; `None` without a world or the
    /// installed CS2.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, renderer: &Renderer, assets: &MapAssets, shadows: Arc<cs2_render::shadows::Shadows>) -> Option<Scene> {
        let vpk = cs2_assets::package().map_err(|e| log::warn!("CS2 scene: {e}")).ok()?;
        // The map's lightmaps as the player's gamma and brightness show them in the old world:
        // what the scene learns from them (its sun's and lamps' brightness, the light of its dark
        // places) is what the player sees of the map (a brightness of 2 lifts as_oilrig's dark
        // rooms in the old world; at the engine's default gamma they stayed black here).
        let lightmaps = Lightmaps::build(&assets.bsp, renderer.gamma(), &[NORMAL_STYLE; NUM_LIGHTSTYLES]).ok()?;
        let mesh = WorldMesh::build(&assets.bsp, &lightmaps);
        let own = sun::sun(assets, &lightmaps);
        let sky_of = SkyOf {
            map: assets.name.clone(),
            skyname: assets.entities.iter().find(|e| e.classname() == "worldspawn").and_then(|w| w.get("skyname")).unwrap_or("").to_owned(),
            night: assets.sky.as_ref().is_some_and(|s| skybox::is_night(&s.faces)),
        };
        let (lighting, baking) = lighting(&vpk, &sky_of, own.as_ref());
        let started = std::time::Instant::now();
        // CS2's light per unit of the lightmaps': its sun's against what the map's own sun shows
        // in them (linear).
        let shown = own.and_then(|s| s.in_lightmaps).map_or(SUN_IN_DUST2_LIGHTMAPS, luminance);
        let units = lighting.sun.map_or(SUN, |s| luminance(s.color)) / shown.max(1e-3);
        let lamps = lamps::lamps(assets);
        let spatial = World::from_bsp(&assets.bsp);
        let lights = lighting.lights.clone();
        let compiled = own.as_ref().map(|s| (s.towards, s.in_lightmaps.unwrap_or(Vec3::splat(SUN_IN_DUST2_LIGHTMAPS))));
        // The sun's shadow as fine as the device's textures and the budget let it be.
        let side = device.limits().max_texture_dimension_2d / lightmaps.width.max(lightmaps.height).max(1);
        let fine = [SHADOW_FINE, SHADOW_FINE / 2, SHADOW_FINE / 4].into_iter().find(|&k| k <= side && u64::from(lightmaps.width * lightmaps.height) * u64::from(k * k) <= SHADOW_TEXELS).unwrap_or(1);
        let sun = lighting.sun.map(|s| bake::Sun { towards: s.towards, color: s.color, bounce: baking.sun_bounce, angular_diameter: s.angular_diameter, fine });
        let albedo_under = |calibration: Calibration| -> Vec<Vec3> { assets.textures.iter().map(|t| t.as_ref().map_or(Vec3::splat(0.5), |t| tone(t, calibration).0)).collect() };
        let bake = |albedo: &[Vec3], sun: Option<bake::Sun>| bake::bake(&assets.bsp, &spatial, &lightmaps, albedo, sun, bake::Sky { light: baking.sky, bounce: baking.sky_bounce }, bake::Lamps { lamps: &lamps, compiled, units, lights: &lights });
        // The colours by the sun and sky they will stand under: a first bake (the light around
        // alone, the map's colours as they are) tells their light's mean colour.
        let plain = calibration(assets, &mesh, baking.albedo, None);
        let light = bake(&albedo_under(plain), sun.map(|s| bake::Sun { fine: 1, ..s })).light;
        let calibration = calibration(assets, &mesh, baking.albedo, Some(light));
        let albedo = albedo_under(calibration);
        let baked = bake(&albedo, sun);
        log::info!("CS2 scene {}: light baked in {} ms ({}×{} luxels' atlas, the sun's shadow {} texels a luxel), mean light {}, colours {calibration:?}", assets.name, started.elapsed().as_millis(), lightmaps.width, lightmaps.height, baked.shadow_scale, baked.radiance);
        let (width, height) = (lightmaps.width, lightmaps.height);
        let irradiance = Image { width, height, depth: 1, format: ImageFormat::Rgba16Float, data: baked.irradiance.iter().flat_map(|c| [c.x, c.y, c.z, 1.0].map(half).into_iter().flat_map(u16::to_le_bytes)).collect(), mips: false };
        let baked_shadows = Image { width: width * baked.shadow_scale, height: height * baked.shadow_scale, depth: 1, format: ImageFormat::Rgba8 { srgb: false }, data: baked.shadow.concat(), mips: false };
        // The counterpart's per-pixel lights, shadowed by this map's faces in the bake's channels.
        let lights = lights.into_iter().zip(&baked.channels).map(|(l, &shadow_channel)| map::Light { shadow_channel, ..l }).collect();
        let lighting = Lighting { irradiance: Some(Texture::Image(irradiance)), shadows: Some(Texture::Image(baked_shadows)), sun: lighting.sun.map(|s| Sun { shadow_channel: Some(0), ..s }), lights, light_names: Vec::new(), ..lighting };
        let sky = lighting.sky.clone();
        let scene_sun = lighting.sun.map(|s| (s.towards, s.color));
        let (sent, sky_light, lit_lamps, arriving) = (baked.sent, baking.sky, baked.lamps, baked.irradiance);
        let (desc, textures) = describe(assets, &mesh, lighting, calibration);
        let map = Map::new(device, queue, cs2_goldsrc::targets(renderer), &vpk, desc, shadows);
        map.load_decals(queue, &vpk);
        let light = Arc::new(SceneLight {
            spatial,
            head: assets.bsp.models.first().map_or(0, |m| m.head_nodes[0]),
            sent,
            arriving,
            sky_light,
            atlas_width: width,
            atlas_height: height,
            faces: (0..assets.bsp.faces.len()).map(|f| FaceLuxels::new(&assets.bsp, &lightmaps, f)).collect(),
            sun: scene_sun,
            probes: Mutex::new(HashMap::new()),
            lamps: lit_lamps,
        });
        let retexturer = Retexturer { textures: Arc::new(textures), calibration };
        Some(Scene { map, sky, sky_of, sky_choice: skybox::AUTO.to_owned(), original_sky: assets.sky.as_ref().map(|s| original_cube(&s.faces)), light, retexturer })
    }

    /// What makes its materials anew from other images of the map's textures.
    pub fn retexturer(&self) -> Retexturer {
        self.retexturer.clone()
    }

    /// Material `index` ([`Retexturer::material`]'s) drawn as `material` from now on.
    pub fn replace_material(&self, queue: &wgpu::Queue, index: usize, material: &Material) {
        match cs2_assets::package() {
            Ok(vpk) => self.map.replace_material(queue, &vpk, index, material),
            Err(e) => log::warn!("CS2 scene: {e}"),
        }
    }

    /// The world and what lights a model in it, for another thread.
    pub fn light(&self) -> Arc<SceneLight> {
        Arc::clone(&self.light)
    }

    /// The sky `choice` picks ([`SKY_OPTIONS`]: the map's own CS2 sky by default, the original's
    /// (its 1.6 faces as the sky cube of that CS2 sky), or one of CS2's) drawn from now on; made
    /// only when the choice changes.
    pub fn set_sky(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, choice: &str) {
        if choice == self.sky_choice {
            return;
        }
        self.sky_choice = choice.to_owned();
        let s = &self.sky_of;
        let (material, cube) = match choice {
            skybox::AUTO => (self.sky.clone(), None),
            skybox::ORIGINAL => (self.sky.clone(), self.original_sky.as_ref()),
            _ => (skybox::choose(choice, &s.map, &s.skyname, s.night).map(str::to_owned), None),
        };
        self.map.set_sky(device, queue, material.as_deref(), cube);
    }

    /// The scene seen from `view` in a frame of `size`, with those of the brush entities the
    /// engine is about to draw (`brushes`) it draws ([`draws_brush`]), each where it is,
    /// see-through by its render mode and amount.
    pub fn draws(&self, view: &View, size: (u32, u32), brushes: &[BrushInstance]) -> Draws {
        let placed: Vec<Placed> = brushes
            .iter()
            .filter(|b| draws_brush(b))
            .map(|b| Placed { instance: b.model as u32, transform: b.transform(), opacity: if b.rendermode == RenderMode::Normal { 1.0 } else { b.blend } })
            .collect();
        let draws = self.map.draw(&cs2_goldsrc::camera(view, size), &placed);
        Draws { surfaces: cs2_goldsrc::layer(draws.opaque), decals: cs2_goldsrc::layer(draws.decals), blended: cs2_goldsrc::layer(draws.blended) }
    }

    /// A CS2 decal of `group` (`scripts/decalgroups.vdata`) where an impact met the world at
    /// `at`, the face's normal `normal` there: lit by the scene's lightmap at it, its random
    /// stream seeded `seed`, placed at `time` with the local player's eye at `player`. False
    /// without the group.
    pub fn place_decal(&self, group: &str, at: [f32; 3], normal: [f32; 3], seed: i32, time: f64, player: Option<[f32; 3]>) -> bool {
        let (p, n) = (Vec3::from(at), Vec3::from(normal));
        let l = &*self.light;
        let lightmap = l.spatial.surface_at(l.head, (p + n).to_array(), (p - n).to_array()).and_then(|f| l.faces.get(f)?.as_ref()).map(|face| face.uv(p, (l.atlas_width, l.atlas_height)));
        self.map.place_decal(&cs2_render::map::Impact { group, at: p, normal: n, lightmap, seed, time, player: player.map(Vec3::from) })
    }

    /// The materials particles throw onto the world from the next frame on (CS2's
    /// `C_OP_RenderProjected`: an explosion's scorch), read from `vpk` at their first use.
    pub fn project(&self, queue: &wgpu::Queue, vpk: &cs2_assets::Vpk, list: &[cs2_render::map::Projected]) {
        self.map.project(queue, vpk, list);
    }

    /// Every CS2 decal gone.
    pub fn clear_decals(&self) {
        self.map.clear_decals();
    }

    /// How far along the line from `from` to `to` (0..1) the world's solid first starts, if it
    /// does (its point hull).
    pub fn trace(&self, from: [f32; 3], to: [f32; 3]) -> Option<f32> {
        self.hit(from, to).map(|(f, _)| f)
    }

    /// [`Scene::trace`], with the normal of the face hit.
    pub fn hit(&self, from: [f32; 3], to: [f32; 3]) -> Option<(f32, [f32; 3])> {
        self.solids().hit(from, to)
    }

    /// `p` is inside the world's solid (its point hull).
    pub fn in_solid(&self, p: [f32; 3]) -> bool {
        self.solids().in_solid(p)
    }

    /// The world's solid alone, for what asks it from several threads.
    pub fn solids(&self) -> Solids<'_> {
        Solids(self.light.spatial.hull(0, 0))
    }

    /// The frame's shadows, lights and post-processing constants the scene fills.
    pub fn shadows(&self) -> Arc<cs2_render::shadows::Shadows> {
        self.map.shadows()
    }

    /// Nothing but the sky over `p`: straight up, the first surface met is the sky's (or none:
    /// over the sky's faces already).
    pub fn open_sky(&self, p: [f32; 3]) -> bool {
        const UP: f32 = 16384.0;
        let l = &*self.light;
        l.spatial.surface_at(l.head, p, [p[0], p[1], p[2] + UP]).is_none_or(|f| l.spatial.face_is_sky(f))
    }

    /// [`SceneLight::model_light`].
    pub fn model_light(&self, at: [f32; 3]) -> cs2_render::models::Light {
        self.light.model_light(at)
    }
}

impl SceneLight {
    /// The light a model at `at` stands in, as CS2's probes and sun light its models: per axis
    /// direction the light arriving over the half of the sky about it (the light the surfaces
    /// its rays meet send off, the sky's where they escape; cosine-weighted), and the sun's where
    /// it reaches `at`; in the scene's light, its post-processing the model shader's.
    pub fn model_light(&self, at: [f32; 3]) -> cs2_render::models::Light {
        const FAR: f32 = 16384.0;
        let p = Vec3::from(at);
        // Between the eight probes of the grid cell around it, each baked at its first use.
        let g = p / PROBE_SPACING;
        let base = g.floor();
        let t = g - base;
        let mut around = [Vec3::ZERO; 6];
        let mut total = 0.0;
        for corner in 0..8 {
            let o = Vec3::new((corner & 1) as f32, ((corner >> 1) & 1) as f32, ((corner >> 2) & 1) as f32);
            let w = (o.x * t.x + (1.0 - o.x) * (1.0 - t.x)) * (o.y * t.y + (1.0 - o.y) * (1.0 - t.y)) * (o.z * t.z + (1.0 - o.z) * (1.0 - t.z));
            let q = (base + o) * PROBE_SPACING;
            // A probe the model cannot see (in or behind a wall) lends it nothing.
            if w <= 0.0 || self.spatial.surface_at(self.head, at, q.to_array()).is_some() {
                continue;
            }
            // Baked outside the lock: another thread (a smoke's light) does not hold up this one
            // (two baking one probe both bake it, to the same light).
            let key = (base + o).as_ivec3().to_array();
            let cached = self.probes.lock().unwrap_or_else(PoisonError::into_inner).get(&key).copied();
            let probe = cached.unwrap_or_else(|| {
                let baked = self.probe(q);
                self.probes.lock().unwrap_or_else(PoisonError::into_inner).insert(key, baked);
                baked
            });
            for (a, c) in around.iter_mut().zip(probe) {
                *a += c * w;
            }
            total += w;
        }
        // None seen (a cell's corners all walled off): a probe where the model is.
        let around = if total > 0.0 { around.map(|c| (c / total).to_array()) } else { self.probe(p).map(|c| c.to_array()) };
        let sun = self.sun.filter(|(towards, _)| self.spatial.surface_at(self.head, at, (p + *towards * FAR).to_array()).is_none_or(|f| self.spatial.face_is_sky(f)));
        cs2_render::models::Light {
            around,
            sun: sun.map_or([0.0; 3], |(_, c)| c.to_array()),
            dir: self.sun.map_or([0.0, 0.0, -1.0], |(towards, _)| (-towards).to_array()),
        }
    }

    /// A probe at `p`: per axis direction the light arriving over the half of the sky about it
    /// (what the surfaces its rays meet send off, the sky's where they escape), cosine-weighted
    /// over [`PROBE_RAYS`] directions.
    fn probe(&self, p: Vec3) -> [Vec3; 6] {
        const FAR: f32 = 16384.0;
        let seen = |dir: Vec3| match self.spatial.surface_at(self.head, p.to_array(), (p + dir * FAR).to_array()) {
            None => self.sky_light,
            Some(f) if self.spatial.face_is_sky(f) => self.sky_light,
            Some(f) => self.faces.get(f).and_then(Option::as_ref).and_then(|face| face.texel(p, dir, self.atlas_width)).and_then(|t| self.sent.get(t).copied()).unwrap_or(Vec3::ZERO),
        };
        // Cosine-distributed directions over the hemisphere (a Fibonacci spiral of its disc).
        let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
        let disc: Vec<(f32, f32, f32)> = (0..PROBE_RAYS)
            .map(|k| {
                let r = ((k as f32 + 0.5) / PROBE_RAYS as f32).sqrt();
                let a = k as f32 * golden;
                (r * a.cos(), r * a.sin(), (1.0 - r * r).max(0.0).sqrt())
            })
            .collect();
        let mut faces = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z].map(|axis| {
            let side = axis.any_orthonormal_vector();
            let up = axis.cross(side);
            disc.iter().map(|&(x, y, z)| seen((side * x + up * y + axis * z).normalize())).sum::<Vec3>() / PROBE_RAYS as f32
        });
        // The lamps it sees, directly (as CS2 bakes its lights' direct light into its probes),
        // each on the faces turned to it.
        for m in &self.lamps {
            let to = Vec3::from(m.pos) - p;
            let d = to.length();
            if d >= m.reach || d < 1e-3 {
                continue;
            }
            let towards = to / d;
            let t = ((-towards.dot(Vec3::from(m.dir)) - m.cone[1]) / (m.cone[0] - m.cone[1])).clamp(0.0, 1.0);
            let spot = t * t * (3.0 - 2.0 * t);
            let r = ((d - m.reach) / (m.reach * 0.6 - m.reach)).clamp(0.0, 1.0);
            let falloff = m.size * m.size / (d * d).max(m.size * m.size) * r * r * (3.0 - 2.0 * r);
            if spot <= 0.0 || falloff <= 0.0 || self.spatial.surface_at(self.head, p.to_array(), (p + towards * (d - 2.0).max(0.0)).to_array()).is_some() {
                continue;
            }
            let light = Vec3::from(m.color) * falloff * spot;
            for (face, axis) in faces.iter_mut().zip([Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z]) {
                *face += light * axis.dot(towards).max(0.0);
            }
        }
        // Its brightest side no darker than twice the light arriving at the surfaces around: the lamps
        // the lamp model misses (one inside its fitting's brush, a texture's light the fit leaves
        // at 0) still lit those surfaces, and the old world lit a model by the lightmap under it
        // (as_oilrig's CT room: the view model at 1× of it a shade under the walls, 44.6 against
        // 46; at 2× 53, which the player's "the hands still poorly lit" asked for).
        let around: Vec<Vec3> = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z]
            .iter()
            .filter_map(|&dir| match self.spatial.surface_at(self.head, p.to_array(), (p + dir * FAR).to_array()) {
                Some(f) if !self.spatial.face_is_sky(f) => self.faces.get(f).and_then(Option::as_ref).and_then(|face| face.texel(p, dir, self.atlas_width)).and_then(|t| self.arriving.get(t).copied()),
                _ => None,
            })
            .collect();
        if !around.is_empty() {
            faces = raised(faces, around.iter().sum::<Vec3>() / around.len() as f32 * MODEL_FLOOR);
        }
        faces
    }
}

/// The lighting the map is drawn and baked in, and the mean colour its world is brought to: its
/// CS2 counterpart's, its sun from where the map's own stands (its shadows the ones its
/// lightmaps and its layout have: CS2 de_dust2's 50° against 1.6's 60° cast its walls' shadows
/// over floors its lightmaps light; its own sun where the counterpart's is dark); else its own
/// sun, the CS2 sky like its own and the light from it, CS2's usual curve, no colour.
fn lighting(vpk: &cs2_assets::Vpk, sky_of: &SkyOf, own: Option<&sun::Sun>) -> (Lighting, Baking) {
    let exposure = EXPOSURE;
    match map::lighting_of(&sky_of.map) {
        Ok((mut lighting, baking)) => {
            lighting.sun = lighting.sun.filter(|s| s.color.max_element() > 0.0).map(|s| Sun { towards: own.map_or(s.towards, |o| o.towards), ..s }).or_else(|| own.map(own_sun));
            lighting.post.exposure *= exposure;
            return (lighting, baking);
        }
        Err(e) => log::info!("CS2 scene {}: no CS2 map of its name ({e}); its own sun", sky_of.map),
    }
    let sky = skybox::choose(skybox::AUTO, &sky_of.map, &sky_of.skyname, sky_of.night).map(str::to_owned);
    let cube = sky.as_deref().and_then(|m| sky_cube(vpk, m));
    let sun = own.map(own_sun);
    let sky_light = cube.as_ref().map_or(Vec3::splat(0.6), |(_, brightness, average)| *average * *brightness * SKY_TEXTURE_SCALE);
    let lighting = Lighting {
        sun,
        ambient: [[0.0, 0.0, 0.0, sky_light.x], [0.0, 0.0, 0.0, sky_light.y], [0.0, 0.0, 0.0, sky_light.z]],
        lightmap_scale: [1.0, 1.0],
        irradiance: None,
        directional: None,
        shadows: None,
        probes: None,
        env_maps: None,
        lights: Vec::new(),
        light_names: Vec::new(),
        sun_brightness: 1.0,
        // No fog; its sky still for the water's reflections.
        fog: cube.map(|(sky, brightness, _)| Fog { start: 0.0, end: 1.0, falloff: 1.0, max_opacity: 0.0, lod_bias: 0.0, height: None, brightness, sky }),
        gradient_fog: None,
        post: Post { exposure, curve: CURVE, bloom: BLOOM, ..Post::default() },
        sky,
        // A 1.6 map has no env_wind: worldrenderer's own wind.
        wind: None,
    };
    (lighting, Baking { sun_bounce: SUN_BOUNCE, sky: sky_light, sky_bounce: SKY_BOUNCE, albedo: None })
}

/// The map's own sun as CS2's: its colour half faded (1.6's suns are far more saturated than
/// CS2's: de_dust2's yellow 255 255 128 is CS2's 255 222 189), as bright as it shows in its
/// lightmaps against de_dust2's.
fn own_sun(s: &sun::Sun) -> Sun {
    let shown = s.in_lightmaps.map_or(SUN_IN_DUST2_LIGHTMAPS, luminance);
    let colour = Vec3::from((s.color / s.color.max_element().max(1e-6)).to_array().map(srgb_to_linear));
    let colour = Vec3::splat(luminance(colour)).lerp(colour, 0.5);
    // light_environment's `minroughness` default.
    Sun { towards: s.towards, color: colour / colour.max_element().max(1e-6) * SUN * shown / SUN_IN_DUST2_LIGHTMAPS, shadow_channel: None, min_roughness: 0.0, angular_diameter: SUN_ANGULAR_DIAMETER }
}

/// A sky material's cube (`g_tSkyTexture`), its light's scale (2 to its
/// `g_flBrightnessExposureBias` [INFERENCE: as the sky shader draws it]) and the cube's average
/// colour (linear).
fn sky_cube(vpk: &cs2_assets::Vpk, material: &str) -> Option<(Texture, f32, Vec3)> {
    let m = cs2_assets::read_resource(vpk, material).and_then(|r| cs2_assets::Material::parse(&r)).ok()?;
    let bias = m.floats.iter().find(|(k, _)| k == "g_flBrightnessExposureBias").map_or(0.0, |(_, v)| *v);
    let path = m.texture("g_tSkyTexture")?;
    let average = cs2_assets::read_resource(vpk, path).and_then(|r| cs2_assets::texture::reflectivity(&r)).ok()?;
    Some((Texture::Resource { path: path.to_owned(), srgb: false }, 2f32.powf(bias), Vec3::new(average[0], average[1], average[2])))
}

fn luminance(c: Vec3) -> f32 {
    c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// How the map's colours become CS2's: the tint of `light` (the scene's sun's and sky's mean
/// light on its faces, when known) taken off them, and their mean (the map's own faces', by area) brought
/// to the luminance of `target` (the CS2 counterpart's world's mean colour), or else to CS2's
/// usual; no brighter than leaves the bright texels (each texture's tenth brightest) of its
/// brightest faces (the twentieth of their area) at CS2's bright albedos.
fn calibration(assets: &MapAssets, mesh: &WorldMesh, target: Option<Vec3>, light: Option<Vec3>) -> Calibration {
    let plain = Calibration { gain: Vec3::ONE };
    let tones: Vec<(Vec3, f32)> = assets.textures.iter().map(|t| t.as_ref().map_or((Vec3::splat(0.5), 0.5), |t| tone(t, plain))).collect();
    let colours: Vec<Vec3> = tones.iter().map(|(c, _)| *c).collect();
    let mut areas = vec![0.0f32; colours.len()];
    for b in mesh.models.first().into_iter().flatten().filter(|b| b.kind == SurfaceKind::Lit) {
        for tri in mesh.indices.get(b.indices.start as usize..b.indices.end as usize).unwrap_or_default().chunks_exact(3) {
            let [Some(p0), Some(p1), Some(p2)] = [tri[0], tri[1], tri[2]].map(|i| mesh.vertices.get(i as usize).map(|v| Vec3::from(v.pos))) else { continue };
            if let Some(a) = areas.get_mut(b.texture as usize) {
                *a += (p1 - p0).cross(p2 - p0).length() * 0.5;
            }
        }
    }
    let area: f32 = areas.iter().sum();
    if area <= 0.0 {
        return plain;
    }
    let mean = colours.iter().zip(&areas).map(|(c, a)| *c * *a).sum::<Vec3>() / area;
    let mut by_brightness: Vec<(f32, f32)> = tones.iter().zip(&areas).map(|((_, bright), a)| (*bright, *a)).collect();
    by_brightness.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut seen = 0.0;
    let brightest = by_brightness.iter().find(|(_, a)| {
        seen += a;
        seen >= area * ALBEDO_BRIGHTEST_SHARE
    });
    let ceiling = brightest.map_or(f32::INFINITY, |(l, _)| ALBEDO_CEILING / l.max(1e-3));
    let mean = mean.max(Vec3::splat(1e-3));
    let luma = target.map_or(ALBEDO_LUMINANCE, luminance);
    // The light's tint taken off: a 1.6 texture is its surface as the map's own sun shows it,
    // and under CS2's sun and sky (de_dust2's 255 222 189 and 211 226 248) shows that colour
    // again on the whole, warmer in the sun and cooler in the shade, not a sand twice as red
    // [measured on de_dust2's spawn views: the frame's mean hue 38° in the original, 25° with
    // the colours as they are, 39° with the tint off].
    let tint = light.filter(|c| c.min_element() > 0.0).map_or(Vec3::ONE, |c| Vec3::splat(luminance(c)) / c);
    Calibration { gain: tint * (luma / luminance(mean * tint)).min(ceiling) }
}

/// A texture's mean colour (linear) by `calibration` and the luminance its tenth brightest
/// texels reach.
fn tone(t: &MipTex, calibration: Calibration) -> (Vec3, f32) {
    let Some(rgba) = rgba(t, calibration) else { return (Vec3::splat(0.5), 0.5) };
    let texels: Vec<Vec3> = rgba.chunks_exact(4).filter(|p| p[3] > 0).map(|p| Vec3::from([p[0], p[1], p[2]].map(|v| srgb_to_linear(f32::from(v) / 255.0)))).collect();
    if texels.is_empty() {
        return (Vec3::splat(0.5), 0.5);
    }
    let mut lumas: Vec<f32> = texels.iter().map(|c| luminance(*c)).collect();
    let k = lumas.len() * 9 / 10;
    let (_, bright, _) = lumas.select_nth_unstable_by(k, f32::total_cmp);
    (texels.iter().copied().sum::<Vec3>() / texels.len() as f32, *bright)
}

/// Whether the scene draws brush entity `b`: those the engine lights (render mode normal, and
/// `kRenderTransAlpha`'s masked textures). The engine draws the others' textures unlit, tinted,
/// see-through or added (`kRenderTransTexture`, `kRenderGlow`, `kRenderTransColor`,
/// `kRenderTransAdd`: `world.wgsl`'s `fs_trans_texture`, `fs_trans_color`, `fs_additive`), which
/// a lit surface is not (bhop_ray's additive buttons: their black sides solid black, their sign
/// lit dark), so they stay the engine's.
pub fn draws_brush(b: &BrushInstance) -> bool {
    matches!(b.rendermode, RenderMode::Normal | RenderMode::TransAlpha)
}

/// The map's description: its models' lit faces (drawn by CS2's lightmapped shader) and water
/// faces (CS2's water over their texture), their triangles turned to CS2's winding, a material
/// per texture; instance `k` places model `k` (the world fixed, the brush entities moving). With
/// it, each texture's material ([`Retexture`]).
fn describe(assets: &MapAssets, mesh: &WorldMesh, lighting: Lighting, calibration: Calibration) -> (Desc, Vec<Option<Retexture>>) {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut draws = Vec::new();
    let mut by_texture: Vec<Option<Retexture>> = (0..assets.textures.len()).map(|_| None).collect();
    let mut materials = Vec::new();
    // A brush entity's water as `R_DrawBrushModel` draws it at its place in the map (its bottom
    // faces left out, `gs_render::world::Batch::level`).
    let drawn = |m: usize, b: &Batch| assets.bsp.models.get(m).is_none_or(|model| b.water_drawn(entity_bottom(model, 0.0, false)));
    for (model, batch) in mesh.models.iter().enumerate().flat_map(|(m, batches)| batches.iter().map(move |b| (m, b))).filter(|(m, b)| b.kind != SurfaceKind::Sky && drawn(*m, b)) {
        let wet = batch.kind == SurfaceKind::Water;
        let Some(slot) = by_texture.get_mut(batch.texture as usize) else { continue };
        let material = slot
            .get_or_insert_with(|| {
                let tex = assets.textures.get(batch.texture as usize).and_then(Option::as_ref);
                let name = tex.map_or("", |t| t.name.as_str());
                let own = tex.and_then(|t| Some((t.width, t.height, own_colours(t)?)));
                let own = own.as_ref().map(|(w, h, p)| (*w, *h, p.as_slice()));
                materials.push(if wet { water(name, own, calibration) } else { material(name, own, Relief::Slope(RELIEF), calibration) });
                Retexture { material: materials.len() - 1, name: name.to_owned(), width: tex.map_or(1, |t| t.width), wet }
            })
            .material;
        let first_index = indices.len() as u32;
        for tri in mesh.indices.get(batch.indices.start as usize..batch.indices.end as usize).unwrap_or_default().chunks_exact(3) {
            let [Some(a), Some(b), Some(c)] = [tri[0], tri[2], tri[1]].map(|i| mesh.vertices.get(i as usize).copied()) else { continue };
            let corners = [a, b, c];
            let p = corners.map(|v| Vec3::from(v.pos));
            // The water's texture coordinates are its texels' (the engine's 64 to a tile).
            let uv = corners.map(|v| Vec2::from(v.uv) / if wet { WATER_TILE } else { 1.0 });
            let normal = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
            let (tangent, sign) = tangent(p, uv, normal);
            for (v, uv) in corners.iter().zip(uv) {
                indices.push(vertices.len() as u32);
                vertices.push(Vertex { position: v.pos, normal: normal.to_array(), tangent: [tangent.x, tangent.y, tangent.z, sign], uv: uv.to_array(), lightmap: v.lm, paint: [255; 4], uv2: [0.0; 2], color: [255; 4] });
            }
        }
        draws.push(DrawCall { material, first_index, count: indices.len() as u32 - first_index, base_vertex: 0, instance: model as u32 });
    }
    let instances = (0..mesh.models.len()).map(|m| Instance { transform: Mat4::IDENTITY, tint: [1.0; 4], moving: m > 0, sky: false, casts_shadows: true, env: None }).collect();
    (Desc { vertices, indices, instances, materials, draws, lighting, effects: Vec::new(), spawns: Vec::new(), points: Vec::new() }, by_texture)
}

/// A triangle's tangent along U (in its plane) and the bitangent's sign.
fn tangent(p: [Vec3; 3], uv: [Vec2; 3], normal: Vec3) -> (Vec3, f32) {
    let (e1, e2) = (p[1] - p[0], p[2] - p[0]);
    let (d1, d2) = (uv[1] - uv[0], uv[2] - uv[0]);
    let det = d1.x * d2.y - d2.x * d1.y;
    if det.abs() < 1e-12 {
        return (normal.any_orthonormal_vector(), 1.0);
    }
    let r = 1.0 / det;
    let t = ((e1 * d2.y - e2 * d1.y) * r).reject_from(normal).normalize_or_zero();
    let b = (e2 * d1.x - e1 * d2.x) * r;
    (t, if normal.cross(t).dot(b) < 0.0 { -1.0 } else { 1.0 })
}

/// The 1.6 skybox's faces (`rt bk lf ft up dn`) as a cube (+X, −X, +Y, −Y, +Z, −Z faces, sRGB),
/// each cube texel the face texel the engine shows in its direction (its sky shader's mapping).
fn original_cube(faces: &[gs_assets::image::RgbaImage; 6]) -> Image {
    let size = faces[0].width.max(1);
    let mut data = Vec::with_capacity((size * size * 4 * 6) as usize);
    for face in 0..6 {
        for y in 0..size {
            for x in 0..size {
                let (s, t) = (2.0 * (x as f32 + 0.5) / size as f32 - 1.0, 2.0 * (y as f32 + 0.5) / size as f32 - 1.0);
                let d = match face {
                    0 => Vec3::new(1.0, -t, -s),
                    1 => Vec3::new(-1.0, -t, s),
                    2 => Vec3::new(s, 1.0, t),
                    3 => Vec3::new(s, -1.0, -t),
                    4 => Vec3::new(s, -t, 1.0),
                    _ => Vec3::new(-s, -t, -1.0),
                };
                data.extend_from_slice(&sky_texel(faces, d));
            }
        }
    }
    Image { width: size, height: size, depth: 6, format: ImageFormat::Rgba8 { srgb: true }, data, mips: false }
}

/// The 1.6 sky's texel in direction `d` (gs-render's `fs_sky`: the Quake skybox mapping).
fn sky_texel(faces: &[gs_assets::image::RgbaImage; 6], d: Vec3) -> [u8; 4] {
    let a = d.abs();
    let (layer, st) = if a.x >= a.y && a.x >= a.z {
        if d.x > 0.0 { (0, Vec2::new(-d.y, d.z) / a.x) } else { (2, Vec2::new(d.y, d.z) / a.x) }
    } else if a.y >= a.z {
        if d.y > 0.0 { (1, Vec2::new(d.x, d.z) / a.y) } else { (3, Vec2::new(-d.x, d.z) / a.y) }
    } else if d.z > 0.0 {
        (4, Vec2::new(-d.y, -d.x) / a.z)
    } else {
        (5, Vec2::new(-d.y, d.x) / a.z)
    };
    let f = &faces[layer];
    let u = ((st.x + 1.0) * 0.5).clamp(0.0, 1.0);
    let v = 1.0 - ((st.y + 1.0) * 0.5).clamp(0.0, 1.0);
    let (x, y) = (((u * f.width as f32) as u32).min(f.width.saturating_sub(1)), ((v * f.height as f32) as u32).min(f.height.saturating_sub(1)));
    let i = ((y * f.width + x) * 4) as usize;
    f.pixels.get(i..i + 4).and_then(|p| p.try_into().ok()).unwrap_or([0, 0, 0, 255])
}

fn solid(rgba: [u8; 4]) -> Texture {
    Texture::Solid { rgba, srgb: false }
}

/// A water texture's material: CS2's water ([`Kind::Water`]) over its colour, swaying as the
/// engine's; `own` the texture's size and own colours ([`albedo`]'s).
fn water(name: &str, own: Option<(u32, u32, &[u8])>, calibration: Calibration) -> Material {
    let (width, height, rgba) = own.map_or((1, 1, vec![64, 80, 96, 255]), |(w, h, p)| (w, h, albedo(name, p, calibration)));
    Material {
        kind: Kind::Water,
        translucent: true,
        address: [0, 0],
        shader: Shader::Generic {
            params: Box::new(Params { blend: WATER_SWAY, bevel: [WATER_BODY, WATER_CLEAR, 0.0, 0.0], ..Params::default() }),
            textures: Box::new([Texture::Image(Image { width, height, depth: 1, format: ImageFormat::Rgba8 { srgb: true }, data: rgba, mips: true }), solid([128, 128, 255, 255]), solid([255; 4]), solid([255; 4]), solid([128, 128, 255, 255]), solid([255; 4]), solid([0, 128, 0, 0]), solid([255; 4])]),
        },
    }
}

/// A texture's material: its colour (sRGB, a masked texture's clear texels tested), and its
/// `relief` as CS2's octahedral normal; `own` the texture's size and own colours ([`albedo`]'s).
fn material(name: &str, own: Option<(u32, u32, &[u8])>, relief: Relief, calibration: Calibration) -> Material {
    let (width, height, rgba) = own.map_or((1, 1, vec![128, 128, 128, 255]), |(w, h, p)| (w, h, albedo(name, p, calibration)));
    let masked = name.starts_with('{');
    let normal: Vec<u8> = match relief {
        Relief::Slope(steep) => materials::surface(name, width, height, &rgba, steep).chunks_exact(4).flat_map(|s| octahedral(s[0], s[1])).collect(),
        Relief::Normals(normals) => normals.chunks_exact(4).flat_map(|s| octahedral(s[0], s[1])).collect(),
    };
    let image = |data: Vec<u8>, srgb: bool| Texture::Image(Image { width, height, depth: 1, format: ImageFormat::Rgba8 { srgb }, data, mips: true });
    Material {
        kind: Kind::Lightmapped,
        translucent: false,
        address: [0, 0],
        shader: Shader::Generic {
            params: Box::new(Params { flags: if masked { map::ALPHA_TEST } else { 0 }, ..Params::default() }),
            textures: Box::new([image(rgba, true), image(normal, false), solid([255; 4]), solid([255; 4]), solid([128, 128, 255, 255]), solid([255; 4]), solid([0, 128, 0, 0]), solid([255; 4])]),
        },
    }
}

/// A tangent-space normal's X and Y (·0.5 + 0.5, Y down the texture) as CS2's octahedral RG,
/// whose Y runs up the texture: its decode's inverse (`a = r + g − 1.0039`, `b = r − g`,
/// `n = (a, b, 1 − |a| − |b|)`).
fn octahedral(x: u8, y: u8) -> [u8; 4] {
    let (nx, ny) = (f32::from(x) / 255.0 * 2.0 - 1.0, -(f32::from(y) / 255.0 * 2.0 - 1.0));
    let nz = (1.0 - nx * nx - ny * ny).max(0.0).sqrt();
    let l1 = (nx.abs() + ny.abs() + nz).max(1e-6);
    let (a, b) = (nx / l1, ny / l1);
    let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    [byte((a + b + 1.003_921_6) * 0.5), byte((a - b + 1.003_921_6) * 0.5), 255, 255]
}

/// A texture's first level in its palette's colours (RGBA, a masked texture's index 255 clear,
/// alpha 0).
fn own_colours(t: &MipTex) -> Option<Vec<u8>> {
    let data = t.data.as_ref()?;
    let masked = t.name.starts_with('{');
    Some(data.mips[0].iter().flat_map(|&i| if masked && i == 255 { [0; 4] } else { data.palette.get(usize::from(i)).map_or([0, 0, 0, 255], |&[r, g, b]| [r, g, b, 255]) }).collect())
}

/// A texture's first level as CS2's albedo ([`own_colours`]'s).
fn rgba(t: &MipTex, calibration: Calibration) -> Option<Vec<u8>> {
    Some(albedo(&t.name, &own_colours(t)?, calibration))
}

/// The colours `pixels` (sRGB, a clear texel alpha 0) of the texture named `name` as CS2's
/// albedo: their spread about the texture's mean narrowed to [`ALBEDO_CONTRAST`], by
/// `calibration`, sRGB; the clear texels clear.
fn albedo(name: &str, pixels: &[u8], calibration: Calibration) -> Vec<u8> {
    let to_linear: Vec<f32> = (0..=255u8).map(|v| srgb_to_linear(f32::from(v) / 255.0)).collect();
    let linear = |p: &[u8]| Vec3::new(to_linear[usize::from(p[0])], to_linear[usize::from(p[1])], to_linear[usize::from(p[2])]);
    let shown = || pixels.chunks_exact(4).filter(|p| p[3] != 0);
    let count = shown().count().max(1);
    let mean = shown().map(linear).sum::<Vec3>() / count as f32;
    // A light texture (`~`) keeps its colour whole: what it shines is its colour.
    let (contrast, mut calibration) = if name.contains('~') { (1.0, Calibration { gain: Vec3::splat(luminance(calibration.gain)) }) } else { (ALBEDO_CONTRAST, calibration) };
    // No texture's bright texels above [`TEXTURE_CEILING`]: a pale
    // texture brought to its map's mean would burn out in the sun (de_nuke's, de_inferno's
    // floors). Light textures shine and keep theirs.
    if !name.contains('~') {
        let mut lumas: Vec<f32> = shown().map(|p| luminance((mean + (linear(p) - mean) * contrast) * calibration.gain)).collect();
        if !lumas.is_empty() {
            let k = lumas.len() * 9 / 10;
            let (_, bright, _) = lumas.select_nth_unstable_by(k, f32::total_cmp);
            calibration.gain *= (TEXTURE_CEILING / bright.max(1e-3)).min(1.0);
        }
    }
    // Each colour worked out once (a palette's few, an upscaled image's many repeated).
    let mut done: HashMap<[u8; 3], [u8; 4]> = HashMap::new();
    pixels
        .chunks_exact(4)
        .flat_map(|p| if p[3] == 0 { [0; 4] } else { *done.entry([p[0], p[1], p[2]]).or_insert_with(|| calibrated(mean + (linear(p) - mean) * contrast, calibration)) })
        .collect()
}

/// A colour (linear) by `calibration`, sRGB.
fn calibrated(linear: Vec3, calibration: Calibration) -> [u8; 4] {
    let out = (linear * calibration.gain).clamp(Vec3::ZERO, Vec3::ONE);
    let byte = |v: f32| (linear_to_srgb(v) * 255.0).round() as u8;
    [byte(out.x), byte(out.y), byte(out.z), 255]
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// `f` as a half float (rounded; out of range to infinity, below it to zero).
fn half(f: f32) -> u16 {
    let bits = f.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x7f_ffff;
    if exp >= 31 {
        sign | 0x7c00
    } else if exp <= 0 {
        sign
    } else {
        let rounded = (mantissa + 0x1000) >> 13;
        // A carry out of the mantissa bumps the exponent, which the sum takes.
        sign | ((exp as u32) << 10).wrapping_add(rounded) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dim_probe_is_brought_up_whole_and_keeps_where_its_light_comes_from() {
        let grey = Vec3::splat;
        // A lamp overhead, a dark floor.
        let faces = [grey(1.0), grey(1.0), grey(1.0), grey(1.0), grey(3.0), grey(0.2)];
        let up = raised(faces, grey(3.6));
        assert!((luminance(up[4]) - luminance(grey(3.6))).abs() < 1e-4, "its brightest side at the floor's light");
        assert!((luminance(up[4]) / luminance(up[5]) - 15.0).abs() < 1e-3 && (luminance(up[4]) / luminance(up[0]) - 3.0).abs() < 1e-3, "the others as much darker as before");
        assert_eq!(raised(faces, grey(3.0)), faces, "one bright enough is left alone");
        assert_eq!(raised([Vec3::ZERO; 6], grey(2.0)), [grey(2.0); 6], "no light of its own: the floor's");
    }
}
