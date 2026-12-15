//! CS2's smoke grenades in the CS2 world: each detonation (`EV_CreateSmoke`) grows CS2's voxel
//! smoke ([`cs2_render::smoke`]: its server's fill and its client's fluid, ten steps a second as
//! the server's `sub_1809CFDC0` runs them) in the GoldSrc world's solid, drawn by CS2's
//! programs ([`cs2_render::smoke_render`]) through MBOIT among the frame's translucent things,
//! lit by the scene's light where it stands.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use cs2_level::{Scene, SceneLight, Solids};
use cs2_particles::world::{Drawn, Painter};
use cs2_render::map::ProbeVolume;
use cs2_render::particle_scene::{self, ParticleScene, Probes, ViewFog};
use cs2_render::smoke::{self, Grid, Volume, World};
use cs2_render::smoke_render::{self, Instance, SmokeRender, Visible};
use cs2_render::vfx::Library;
use cs2_render::vfx::textures::Textures;
use cs_plugin::RenderFrame;
use glam::{Mat3, Vec3};
use gs_render::{LayerDraw, Renderer};

/// The simulation's step (`sub_1807C8270`).
const STEP: f64 = 0.1;
/// When a smoke stops emitting and fades twice as fast (the server's late flag), and when it is
/// gone (seconds after its detonation).
const LATE: f64 = 19.0;
const GONE: f64 = 21.05;
/// The light a smoke's light pass reads around it: a probe volume over its grid, probes this
/// many a side [INFERENCE: the GoldSrc world has no baked CS2 probes; the scene's own probes
/// stand in], as CS2's atlases keep them (six slices deep: +X, +Y, +Z, −X, −Y, −Z).
const PROBES: u32 = 8;
const SLICES: [usize; 6] = [0, 2, 4, 1, 3, 5];
/// How far about its grenade a smoke counts as standing for what asks whether a place is in
/// one [INFERENCE: CS:GO's `SmokeGrenadeRadius`; CS2's own is not read].
const RADIUS: f32 = 155.0;
/// Half the grid's span (units).
const HALF: f32 = smoke::VOXEL_SIZE * smoke::DIM as f32 * 0.5;

/// The GoldSrc world's solid as the smoke's fill meets it (its point hull).
struct Solid<'a> {
    scene: Solids<'a>,
    /// Points asked already (a voxel's corners are its neighbours' too), by place in half
    /// voxels.
    points: std::cell::RefCell<std::collections::HashMap<[i32; 3], bool>>,
}

impl Solid<'_> {
    fn point(&self, p: Vec3) -> bool {
        let key = (p * 2.0 / smoke::VOXEL_SIZE).round().as_ivec3().to_array();
        *self.points.borrow_mut().entry(key).or_insert_with(|| self.scene.in_solid(p.to_array()))
    }
}

impl World for Solid<'_> {
    /// The cube overlaps the solid where its centre or a corner is in it, or a line across it
    /// (its three axes, its four diagonals) meets it [INFERENCE: the server's box trace, which
    /// the GoldSrc hulls cannot take]. A GoldSrc trace starting in the solid sees no face, so
    /// the points come first: a floor through the cube puts its lower corners in.
    fn overlaps(&self, centre: Vec3, half: f32) -> bool {
        let h = half;
        if self.point(centre) {
            return true;
        }
        let corners = (0..8).map(|i| centre + Vec3::new(if i & 1 == 0 { -h } else { h }, if i & 2 == 0 { -h } else { h }, if i & 4 == 0 { -h } else { h }));
        if corners.into_iter().any(|c| self.point(c)) {
            return true;
        }
        let across = [Vec3::X, Vec3::Y, Vec3::Z, Vec3::new(1.0, 1.0, 1.0), Vec3::new(1.0, -1.0, 1.0), Vec3::new(-1.0, 1.0, 1.0), Vec3::new(-1.0, -1.0, 1.0)];
        across.iter().any(|&d| self.scene.trace((centre - d * h).to_array(), (centre + d * h).to_array()).is_some())
    }

    /// No solid between: none met along it, and neither end inside.
    fn clear(&self, from: Vec3, to: Vec3) -> bool {
        !self.scene.in_solid(from.to_array()) && !self.scene.in_solid(to.to_array()) && self.scene.trace(from.to_array(), to.to_array()).is_none()
    }
}

/// Every voxel's solidity about `centre`, by Morton index ([`Volume::new`]'s), the grid's
/// parts asked on the machine's threads: tens of milliseconds on one, in the frame the
/// grenade goes off.
fn solids(scene: Solids, centre: Vec3) -> Vec<bool> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    let part = smoke::VOXELS.div_ceil(threads);
    let mut solid = vec![false; smoke::VOXELS];
    std::thread::scope(|scope| {
        for (n, out) in solid.chunks_mut(part).enumerate() {
            scope.spawn(move || {
                let world = Solid { scene, points: Default::default() };
                let mut grid = Grid::new(&world, centre);
                for (i, s) in out.iter_mut().enumerate() {
                    *s = grid.solid(smoke::Voxel::from_morton(n * part + i));
                }
            });
        }
    });
    solid
}

/// A smoke's probes as they are taken: the scene's light on a grid over the smoke's, all the
/// light at its grenade to begin with, then each probe its own, the nearest the grenade first
/// (where the smoke is first), on a thread of its own: the scene bakes its light where it is
/// first asked, a quarter of a second for a smoke's whole grid, which the frame does not wait
/// for.
struct Lighting {
    /// The slot's texels in the atlas (six slices of the grid, RGBA32F).
    texels: Vec<u8>,
    /// The probes by their distance from the middle, and how many are taken.
    order: Vec<u16>,
    next: usize,
}

impl Lighting {
    fn new(world: &Scene, centre: Vec3) -> Lighting {
        let n = PROBES as usize;
        let mut lighting = Lighting { texels: vec![0u8; n * n * n * 6 * 16], order: (0..(n * n * n) as u16).collect(), next: 0 };
        let middle = (n as f32 - 1.0) * 0.5;
        let far = |p: u16| {
            let p = usize::from(p);
            (Vec3::new((p % n) as f32, (p / n % n) as f32, (p / (n * n)) as f32) - Vec3::splat(middle)).length_squared()
        };
        lighting.order.sort_by(|a, b| far(*a).total_cmp(&far(*b)));
        let around = world.model_light(centre.to_array()).around;
        for p in 0..n * n * n {
            lighting.set(p, &around);
        }
        lighting
    }

    /// The next probe in the order takes the scene's light where it stands.
    fn take(&mut self, world: &SceneLight, centre: Vec3) {
        let n = PROBES as usize;
        let p = usize::from(self.order[self.next]);
        self.next += 1;
        let at = centre + (Vec3::new((p % n) as f32, (p / n % n) as f32, (p / (n * n)) as f32) + 0.5) / n as f32 * 2.0 * HALF - Vec3::splat(HALF);
        let around = world.model_light(at.to_array()).around;
        self.set(p, &around);
    }

    /// Probe `p`'s six slices.
    fn set(&mut self, p: usize, around: &[[f32; 3]; 6]) {
        let n = PROBES as usize;
        for (slice, &axis) in SLICES.iter().enumerate() {
            let c = around[axis];
            let o = (slice * n * n * n + p) * 16;
            for (ch, v) in [c[0], c[1], c[2], 1.0].iter().enumerate() {
                self.texels[o + 4 * ch..o + 4 * ch + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
    }
}

/// Slot `slot`'s probes in the irradiance atlas.
fn write_probes(queue: &wgpu::Queue, irradiance: &wgpu::Texture, slot: usize, texels: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: irradiance, mip_level: 0, origin: wgpu::Origin3d { x: slot as u32 * PROBES, y: 0, z: 0 }, aspect: wgpu::TextureAspect::All },
        texels,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PROBES * 16), rows_per_image: Some(PROBES) },
        wgpu::Extent3d { width: PROBES, height: PROBES, depth_or_array_layers: PROBES * 6 },
    );
}

/// A smoke growing: its fluid, its slot in the atlases, where it went off, when, its last
/// step, and its probes while some are still to take.
struct Active {
    volume: Volume,
    slot: usize,
    centre: Vec3,
    born: f64,
    stepped: f64,
    /// Its probes all taken, once they are (on their thread).
    lighting: Option<Receiver<Vec<u8>>>,
}

pub(crate) struct Smokes {
    device: wgpu::Device,
    queue: wgpu::Queue,
    render: Arc<SmokeRender>,
    library: Library,
    painter: Painter,
    /// The frame's targets are made (the first frame of all makes them).
    warmed: bool,
    active: Vec<Active>,
    /// The probes' irradiance and shadows atlases (a volume a slot).
    irradiance: wgpu::Texture,
    irradiance_view: wgpu::TextureView,
    shadows_view: wgpu::TextureView,
    cull_bits: wgpu::Buffer,
    barn_lights: wgpu::Buffer,
    cookies: wgpu::TextureView,
    fog_cube: wgpu::TextureView,
}

impl Smokes {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue, renderer: &Renderer, vpk: &cs2_assets::Vpk) -> Option<Smokes> {
        let mut library = Library::new();
        let render = Arc::new(SmokeRender::new(device, queue, vpk, &mut library).map_err(|e| log::warn!("CS2 smokes: {e}")).ok()?);
        // The smokes' pipelines built ahead of the first smoke, beside the game.
        let warmed = Arc::clone(&render);
        if let Err(e) = std::thread::Builder::new().name("cs2 smoke pipelines".to_owned()).spawn(move || warmed.warm(&mut Library::new())) {
            log::warn!("CS2 smokes: no thread to build their pipelines ahead: {e}");
        }
        let mut painter = Painter::new(device, queue, cs2_render::post::FORMAT, Some(renderer.depth_format()), cs2_render::post::samples());
        painter.mboit_always = true;
        let atlas = |label: &str, format: wgpu::TextureFormat| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: PROBES * smoke_render::SLOTS as u32, height: PROBES, depth_or_array_layers: PROBES * 6 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let irradiance = atlas("cs2 smoke probes", wgpu::TextureFormat::Rgba32Float);
        let shadows = atlas("cs2 smoke probe shadows", wgpu::TextureFormat::Rgba8Unorm);
        // No lights of their own: zeroed, as long as the programs' records (a barn light 480 bytes).
        let buffer = |label: &str| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: 4096, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        let cookies = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cs2 smoke cookies"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let fog_cube = Textures::new(device).solid_cube(device, queue, [0; 4]);
        Some(Smokes {
            device: device.clone(),
            queue: queue.clone(),
            render,
            library,
            painter,
            warmed: false,
            active: Vec::new(),
            irradiance_view: irradiance.create_view(&Default::default()),
            irradiance,
            shadows_view: shadows.create_view(&Default::default()),
            cull_bits: buffer("cs2 smoke cull bits"),
            barn_lights: buffer("cs2 smoke barn lights"),
            cookies: cookies.create_view(&Default::default()),
            fog_cube,
        })
    }

    /// A smoke stands within `reach` of `at` (CS2's `IsInsideSmokeCloud`, server.dll
    /// `sub_180326FC0`: nearer a smoke's grenade than its radius and `reach` together).
    pub(crate) fn inside(&self, at: Vec3, reach: f32) -> bool {
        self.active.iter().any(|a| a.centre.distance(at) < reach + RADIUS)
    }

    /// The frame: its detonations start smokes in `world`, each grows to the frame's time, and
    /// those still there are drawn.
    pub(crate) fn frame(&mut self, world: &Scene, frame: &RenderFrame) -> Option<Arc<dyn LayerDraw>> {
        let now = frame.time;
        for s in frame.smokes {
            let Some(slot) = (0..smoke_render::SLOTS).find(|k| self.active.iter().all(|a| a.slot != *k)) else { break };
            let centre = Vec3::from(s.origin);
            let solid = Solid { scene: world.solids(), points: Default::default() };
            let mut grid = Grid::new(&solid, centre);
            let emitters = smoke::emitters(&mut grid, centre);
            let volume = Volume::new(solids(world.solids(), centre), centre, emitters);
            let mut lighting = Lighting::new(world, centre);
            write_probes(&self.queue, &self.irradiance, slot, &lighting.texels);
            let (taken, receive) = std::sync::mpsc::channel();
            let scene = world.light();
            let spawned = std::thread::Builder::new().name("cs2 smoke light".to_owned()).spawn(move || {
                while lighting.next < lighting.order.len() {
                    lighting.take(&scene, centre);
                }
                // (The smoke may be gone by then: nothing to tell.)
                drop(taken.send(lighting.texels));
            });
            let lighting = spawned.map_err(|e| log::warn!("CS2 smokes: no thread to light a smoke on ({e}): its grenade's light alone")).ok().map(|_| receive);
            self.active.push(Active { volume, slot, centre, born: s.time, stepped: s.time, lighting });
        }
        // Gone with time, or born later than now: the clock started over (a new level, a demo
        // played again), and a smoke of before would stay for as long as it had been.
        self.active.retain(|a| (0.0..GONE).contains(&(now - a.born)));
        if self.active.is_empty() && self.warmed {
            return None;
        }
        // The first frame of all goes on with no smoke: the draw below makes the frame's
        // targets (nothing comes of it), not the first smoke's frame.
        self.warmed = true;
        // The smokes' probes taken on their threads since.
        for a in &mut self.active {
            let Some(receive) = a.lighting.as_ref() else { continue };
            match receive.try_recv() {
                Ok(texels) => {
                    write_probes(&self.queue, &self.irradiance, a.slot, &texels);
                    a.lighting = None;
                }
                Err(TryRecvError::Disconnected) => a.lighting = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        for a in &mut self.active {
            let mut stepped = false;
            while a.stepped + STEP <= now {
                a.volume.late = a.stepped - a.born > LATE;
                a.volume.step();
                a.stepped += STEP;
                stepped = true;
            }
            if stepped {
                self.render.upload(&self.queue, a.slot, a.volume.texels());
            }
        }
        let visible: Vec<Visible> = self
            .active
            .iter()
            .filter_map(|a| {
                let (lo, hi) = a.volume.bounds()?;
                let to_world = |v: Vec3| (v - Vec3::splat(smoke::DIM as f32 * 0.5)) * smoke::VOXEL_SIZE + a.centre;
                Some(Visible {
                    instance: Instance { slot: a.slot, centre: a.centre },
                    mins: to_world(lo),
                    maxs: to_world(hi + Vec3::ONE),
                    age: (now - a.born) as f32,
                    between: ((now - a.stepped) / STEP).clamp(0.0, 1.0) as f32,
                    // [INFERENCE] GoldSrc's detonation names no thrower: no team's colour.
                    colour: Vec3::ONE,
                })
            })
            .collect();
        let view = frame.view;
        let size = (frame.width, frame.height);
        let view_proj = gs_render::camera::view_projection(view, size.0, size.1);
        let (forward, _, up) = gs_render::camera::angle_vectors(view.angles);
        let to_world = view_proj.inverse();
        let (near, far) = ((to_world.project_point3(Vec3::ZERO) - view.origin).length(), (to_world.project_point3(Vec3::Z) - view.origin).length());
        let scene = self.scene(world, near, far);
        self.painter.begin_frame();
        let mut drawn = self.painter.draw(&self.device, &self.queue, &[], &crate::flashes::seen(view, view_proj, size), Some(&scene));
        let targets = drawn.mboit_frame()?.clone();
        let at = |scale: u32| smoke_render::view_constants(view_proj, view.origin, forward, up, (size.0 / scale, size.1 / scale), now as f32);
        let (full, half, quarter) = (at(1), at(cs2_render::mboit::MIXED_SCALE), at(cs2_render::mboit::QUARTER_SCALE));
        let (fov_x, _) = gs_render::camera::field_of_view(view.fov, size.0, size.1);
        let eye = smoke_render::Eye { origin: view.origin, cot: 1.0 / (fov_x.to_radians() * 0.5).tan(), world_to_clip: view_proj };
        let prepared = self.render.prepare(&mut self.library, &scene, &eye, [&full, &half, &quarter], &targets, &visible, now as f32)?;
        drawn.set_smokes(prepared);
        Some(Arc::new(SmokeDraw(drawn)))
    }

    /// What CS2's programs read of the scene: the view's depth range, no fog, no lights of their
    /// own (the probes carry the scene's), the scene's shadows, a probe volume a smoke.
    fn scene(&self, world: &Scene, near: f32, far: f32) -> ParticleScene {
        let volumes: Vec<ProbeVolume> = self
            .active
            .iter()
            .map(|a| ProbeVolume {
                origin: a.centre,
                rotation: Mat3::IDENTITY,
                mins: Vec3::splat(-HALF),
                maxs: Vec3::splat(HALF),
                fade: Vec3::ZERO,
                size: Vec3::splat(PROBES as f32),
                atlas: Vec3::new((a.slot as u32 * PROBES) as f32, 0.0, 0.0),
            })
            .collect();
        let atlas = (PROBES * smoke_render::SLOTS as u32, PROBES, PROBES * 6);
        ParticleScene {
            csgo: particle_scene::csgo_constants(near, far, ViewFog::default()),
            lighting: particle_scene::lighting_constants([[0.0; 4]; 3], Vec3::ZERO, 0),
            cull_bits: self.cull_bits.clone(),
            barn_lights: self.barn_lights.clone(),
            shadow_depth: world.shadows().atlas(),
            cookies: self.cookies.clone(),
            fog_cube: self.fog_cube.clone(),
            probes: Probes::new(&volumes, atlas, self.irradiance_view.clone(), self.shadows_view.clone()),
        }
    }
}

/// The smokes' MBOIT passes and their light laid over the frame.
#[derive(Debug)]
struct SmokeDraw(Drawn);

impl LayerDraw for SmokeDraw {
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
