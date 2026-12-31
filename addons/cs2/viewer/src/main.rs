//! A camera flown around a CS2 map from the installed CS2 (`CS2_DIR`), drawn by the CS2
//! renderer: the map's surfaces, decals, blended surfaces, water, its particle effects, its sun
//! shadows, lights and post-processing.
//!
//! `cs2-viewer [MAP] [--pos X Y Z] [--ang PITCH YAW ROLL] [--fov DEG] [--size WxH]
//! [--shot PATH --after SECONDS]` (a shot is taken with the window hidden)
//!
//! Controls: click to capture the mouse, WASD move, Space/Ctrl up/down, Shift fast, Alt slow,
//! F12 screenshot (`screenshots/`), P print the place, Esc release the mouse / quit.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use clap::Parser;
use glam::Vec3;
use gs_render::camera::angle_vectors;
use gs_render::{Gpu, LayerDraw, Renderer, Stage, View, capture};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

/// Degrees a mouse count turns the view (1.6's `m_yaw` 0.022 at a sensitivity of 3).
const MOUSE_DEGREES_PER_COUNT: f32 = 0.022 * 3.0;
/// Units a second, and its faster and slower pace.
const SPEED: f32 = 400.0;
const FAST: f32 = 4.0;
const SLOW: f32 = 0.25;
/// How far the map is seen.
const ZFAR: f32 = 32768.0;
/// The eye's height over a spawn.
const EYE: f32 = 64.0;

#[derive(Parser)]
#[command(about = "Fly a camera around a CS2 map (from CS2_DIR)")]
struct Args {
    /// The map (`de_dust2`, `de_inferno`, …).
    #[arg(default_value = "de_dust2")]
    map: String,
    /// Where the camera starts (else a player spawn).
    #[arg(long, num_args = 3, allow_hyphen_values = true)]
    pos: Option<Vec<f32>>,
    /// The camera's angles (pitch, yaw, roll).
    #[arg(long, num_args = 3, allow_hyphen_values = true)]
    ang: Option<Vec<f32>>,
    #[arg(long, default_value_t = 90.0)]
    fov: f32,
    /// The window's size, `WxH`.
    #[arg(long, default_value = "1600x900")]
    size: String,
    /// Saves the view to this PNG `--after` seconds in, then quits.
    #[arg(long)]
    shot: Option<PathBuf>,
    #[arg(long, default_value_t = 3.0)]
    after: f32,
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = Args::parse();
    let (w, h) = args.size.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).ok_or_else(|| anyhow!("--size: WxH"))?;
    let event_loop = EventLoop::new().context("creating the event loop")?;
    let mut app = App { args, size: (w, h), state: None, error: None };
    event_loop.run_app(&mut app).context("event loop")?;
    app.error.map_or(Ok(()), Err)
}

struct App {
    args: Args,
    size: (u32, u32),
    state: Option<Running>,
    error: Option<anyhow::Error>,
}

/// The map's particle effects and what draws them.
struct Effects {
    effects: Vec<cs2_particles::world::Effect>,
    painter: cs2_particles::world::Painter,
}

struct Running {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    gpu: Gpu,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    name: String,
    map: cs2_render::map::Map,
    post: Arc<cs2_goldsrc::Post>,
    effects: Option<Effects>,
    view: View,
    keys: HashSet<KeyCode>,
    grabbed: bool,
    start: Instant,
    last: Instant,
    fps: (Instant, u32),
}

impl App {
    fn start(&self, event_loop: &ActiveEventLoop) -> Result<Running> {
        let attrs = Window::default_attributes().with_title(format!("cs2-viewer - {}", self.args.map)).with_inner_size(PhysicalSize::new(self.size.0, self.size.1)).with_visible(self.args.shot.is_none());
        let window = Arc::new(event_loop.create_window(attrs).context("creating the window")?);
        let instance = Gpu::new_instance();
        let surface = instance.create_surface(window.clone()).context("creating the surface")?;
        // The CS2 renderer's maps and models bind more textures a stage than OpenGL gives.
        let gpu = pollster::block_on(Gpu::new(instance, Some(&surface), &[wgpu::Backend::Vulkan, wgpu::Backend::Dx12]))?;
        let size = window.inner_size();
        let mut config = surface.get_default_config(&gpu.adapter, size.width.max(1), size.height.max(1)).ok_or_else(|| anyhow!("the surface does not take this adapter"))?;
        let formats = surface.get_capabilities(&gpu.adapter).formats;
        config.format = formats
            .iter()
            .copied()
            .find(|f| matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm))
            .ok_or_else(|| anyhow!("no 8-bit linear surface format in {formats:?}"))?;
        config.present_mode = wgpu::PresentMode::AutoNoVsync;
        surface.configure(&gpu.device, &config);

        let renderer = Renderer::new(&gpu.device, &gpu.queue, config.format, 4);
        let shadows = cs2_render::shadows::Shadows::new(&gpu.device);
        let map = cs2_render::map::Map::load(&gpu.device, &gpu.queue, cs2_goldsrc::targets(&renderer), &self.args.map, shadows)?;
        let post = Arc::new(cs2_goldsrc::Post { post: cs2_render::post::Post::new(&gpu.device, &gpu.queue, map.shadows()), format: renderer.color_format() });
        let effects = effects(&gpu, &renderer, &map);

        let spawn = map.spawns().first().copied();
        let origin = self.args.pos.as_deref().map(|p| Vec3::new(p[0], p[1], p[2])).or_else(|| spawn.map(|(p, _)| p + Vec3::Z * EYE)).unwrap_or(Vec3::Z * EYE);
        let angles = self.args.ang.as_deref().map(|a| Vec3::new(a[0], a[1], a[2])).or_else(|| spawn.map(|(_, a)| Vec3::new(0.0, a.y, 0.0))).unwrap_or(Vec3::ZERO);
        let mut view = View::new(origin, angles);
        view.fov = self.args.fov;
        view.zfar = view.zfar.max(ZFAR);
        let now = Instant::now();
        Ok(Running { window, surface, gpu, config, renderer, name: self.args.map.clone(), map, post, effects, view, keys: HashSet::new(), grabbed: false, start: now, last: now, fps: (now, 0) })
    }
}

/// The map's particle effects (`info_particle_system`) placed where it puts them.
fn effects(gpu: &Gpu, renderer: &Renderer, map: &cs2_render::map::Map) -> Option<Effects> {
    let vpk = cs2_assets::package().map_err(|e| log::warn!("CS2 package: {e}")).ok()?;
    let effects: Vec<cs2_particles::world::Effect> = map
        .effects()
        .iter()
        .filter_map(|e| {
            let definition = cs2_particles::world::Definition::load(&vpk, &e.system).map_err(|err| log::warn!("CS2 map effect {}: {err}", e.system)).ok()?;
            let mut effect = cs2_particles::world::Effect::new(&definition, "", 1);
            effect.place(0, e.origin.to_array(), [e.rotation.x_axis.to_array(), e.rotation.y_axis.to_array(), e.rotation.z_axis.to_array()]);
            Some(effect)
        })
        .collect();
    if effects.is_empty() {
        return None;
    }
    let painter = cs2_particles::world::Painter::new(&gpu.device, &gpu.queue, cs2_render::post::FORMAT, Some(renderer.depth_format()), cs2_render::post::samples());
    Some(Effects { effects, painter })
}

/// Particles drawn in the frame's pass.
#[derive(Debug)]
struct Particles(cs2_particles::world::Drawn);

impl LayerDraw for Particles {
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

fn save_png(width: u32, height: u32, pixels: Vec<u8>, path: &Path) -> Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let buf = image::RgbaImage::from_raw(width, height, pixels).context("capture buffer size mismatch")?;
    buf.save(path).with_context(|| format!("writing {}", path.display()))
}

impl Running {
    fn set_grab(&mut self, grab: bool) {
        let mode = if grab { CursorGrabMode::Locked } else { CursorGrabMode::None };
        if let Err(e) = self.window.set_cursor_grab(mode).or_else(|_| self.window.set_cursor_grab(if grab { CursorGrabMode::Confined } else { CursorGrabMode::None })) {
            log::warn!("cursor grab: {e}");
        }
        self.window.set_cursor_visible(!grab);
        self.grabbed = grab;
    }

    fn update(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.1);
        self.last = now;
        let (forward, right, _) = angle_vectors(self.view.angles);
        let held = |k| self.keys.contains(&k);
        let mut wish = Vec3::ZERO;
        for (key, dir) in [(KeyCode::KeyW, forward), (KeyCode::KeyS, -forward), (KeyCode::KeyD, right), (KeyCode::KeyA, -right), (KeyCode::Space, Vec3::Z), (KeyCode::ControlLeft, -Vec3::Z)] {
            if held(key) {
                wish += dir;
            }
        }
        let pace = if held(KeyCode::ShiftLeft) {
            FAST
        } else if held(KeyCode::AltLeft) {
            SLOW
        } else {
            1.0
        };
        self.view.origin += wish.normalize_or_zero() * SPEED * pace * dt;
        self.view.time = (now - self.start).as_secs_f64();
        if let Some(e) = self.effects.as_mut() {
            e.effects.iter_mut().for_each(|effect| effect.step(dt, None));
        }
        self.fps.1 += 1;
        let elapsed = (now - self.fps.0).as_secs_f32();
        if elapsed >= 0.5 {
            let o = self.view.origin;
            self.window.set_title(&format!("cs2-viewer - {} | {:.0} fps | {:.0} {:.0} {:.0}", self.name, self.fps.1 as f32 / elapsed, o.x, o.y, o.z));
            self.fps = (now, 0);
        }
    }

    /// The frame's layers: the map's, then its particles.
    fn scene(&mut self, size: (u32, u32)) -> gs_render::Scene {
        let camera = cs2_goldsrc::camera(&self.view, size, self.view.time);
        let draws = self.map.draw(&camera, &[], Vec::new());
        // The water reads the frame drawn before it: after all else opaque, first of the
        // translucent layers.
        let mut layers: Vec<(Stage, Arc<dyn LayerDraw>)> = vec![
            (Stage::World, cs2_goldsrc::layer(draws.opaque)),
            (Stage::World, cs2_goldsrc::layer(draws.decals)),
            (Stage::Opaque, cs2_goldsrc::layer(draws.blended)),
            (Stage::Translucent, cs2_goldsrc::layer(draws.water)),
        ];
        if let Some(e) = self.effects.as_mut() {
            let view_proj = gs_render::camera::view_projection(&self.view, size.0, size.1);
            let (forward, right, up) = angle_vectors(self.view.angles);
            let focal = Vec3::new(view_proj.x_axis.x, view_proj.y_axis.x, view_proj.z_axis.x).length().max(1e-3);
            let seen = cs2_particles::world::View {
                origin: self.view.origin.to_array(),
                forward: forward.to_array(),
                right: right.to_array(),
                up: up.to_array(),
                fov: 2.0 * (1.0 / focal).atan().to_degrees(),
                world_to_clip: view_proj.to_cols_array(),
                size,
            };
            let all: Vec<&cs2_particles::world::Effect> = e.effects.iter().collect();
            e.painter.begin_frame();
            let mut drawn = e.painter.draw(&self.gpu.device, &self.gpu.queue, &all, &seen, Some(&draws.particles), cs2_particles::world::Look::CS2);
            self.post.post.set_glow(cs2_render::post::Glow { held: None, world: drawn.take_glow() });
            layers.push((Stage::Translucent, Arc::new(Particles(drawn))));
        }
        gs_render::Scene { layers, skip_world: true, hdr: Some(Arc::clone(&self.post) as Arc<dyn gs_render::HdrResolve>), ..Default::default() }
    }

    fn draw(&mut self) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.gpu.device, &self.config);
                return;
            }
            other => {
                log::debug!("skipping a frame: {other:?}");
                return;
            }
        };
        let size = (self.config.width, self.config.height);
        let scene = self.scene(size);
        let target = frame.texture.create_view(&Default::default());
        self.renderer.render(&target, size, &self.view, &scene, None);
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
    }

    /// The view as drawn now, saved to `path`.
    fn screenshot(&mut self, path: &Path) -> Result<()> {
        let size = (self.config.width, self.config.height);
        let scene = self.scene(size);
        let image = capture::capture(&mut self.renderer, size, &self.view, &scene, None)?;
        save_png(image.width, image.height, image.pixels, path)?;
        println!("screenshot {}", path.display());
        Ok(())
    }

    fn print_place(&self) {
        let (o, a) = (self.view.origin, self.view.angles);
        println!("--pos {:.1} {:.1} {:.1} --ang {:.1} {:.1} {:.1}", o.x, o.y, o.z, a.x, a.y, a.z);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        match self.start(event_loop) {
            Ok(state) => self.state = Some(state),
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(state) = self.state.as_mut() else { return };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                state.config.width = size.width;
                state.config.height = size.height;
                state.surface.configure(&state.gpu.device, &state.config);
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } if !state.grabbed => state.set_grab(true),
            WindowEvent::Focused(false) if state.grabbed => state.set_grab(false),
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else { return };
                if event.state == ElementState::Released {
                    state.keys.remove(&code);
                    return;
                }
                state.keys.insert(code);
                if event.repeat {
                    return;
                }
                match code {
                    KeyCode::Escape if state.grabbed => state.set_grab(false),
                    KeyCode::Escape => event_loop.exit(),
                    KeyCode::KeyP => state.print_place(),
                    KeyCode::F12 => {
                        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
                        let path = PathBuf::from("screenshots").join(format!("{}_{stamp}.png", state.name));
                        if let Err(e) = state.screenshot(&path) {
                            log::error!("screenshot: {e:#}");
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => {
                state.update();
                state.draw();
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        let Some(state) = self.state.as_mut().filter(|s| s.grabbed) else { return };
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event {
            let a = &mut state.view.angles;
            a.y -= dx as f32 * MOUSE_DEGREES_PER_COUNT;
            a.x = (a.x + dy as f32 * MOUSE_DEGREES_PER_COUNT).clamp(-89.0, 89.0);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(state) = self.state.as_mut() else { return };
        // A shot is taken with the window hidden, which is not asked to redraw.
        let Some(path) = self.args.shot.as_deref() else { return state.window.request_redraw() };
        event_loop.set_control_flow(winit::event_loop::ControlFlow::Poll);
        state.update();
        if state.start.elapsed().as_secs_f32() >= self.args.after {
            if let Err(e) = state.screenshot(path) {
                self.error = Some(e);
            }
            event_loop.exit();
        }
    }
}
