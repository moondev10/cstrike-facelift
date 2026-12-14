//! The map's textures and its sky upscaled by a neural network, as an addon of the game (a
//! [`cs_plugin::Plugin`]; not in the original).
//!
//! When a level loads its textures and sky faces go to a thread ([`worker`]) that gives each
//! back upscaled ([`upscale`]), each texture with the relief another network sees in it: out of
//! the cache when it has been done before, else through the networks, and then kept in the cache.
//! The game draws the original until its upscaled one comes, a couple a frame
//! ([`cs_plugin::Plugin::world_images`]; the sky once all six faces have come); a surface keeps
//! its size on the wall. The relief is for a plugin lighting the world per texel.
//!
//! Everything is in `upscale/` beside the executable: ONNX Runtime 1.24's `onnxruntime.dll`
//! with its `DirectML.dll` (the `Microsoft.ML.OnnxRuntime.DirectML` and `Microsoft.AI.DirectML`
//! packages), the models in `models/` (ONNX, `[1, c, h, w]` in 0..1: an upscaler's RGB, the
//! relief's grey, DeepBump's `deepbump256.onnx`), the cache in `cache/`. Without the runtime or
//! a model the textures stay as they are.
//!
//! `upscale 0|1` turns it off and on (off puts the originals back), `upscale_model` names the
//! upscaler's file, `upscale_relief` the relief's (empty or `0` for none), `upscale_relief_scale`
//! makes the relief that many times steeper. All are hidden from the server and privileged.

mod upscale;
mod worker;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use cs_client::hud::HudLayer;
use cs_plugin::{Host, Plugin, WorldImage};
use gs_assets::{MapAssets, RgbaImage};
use gs_console::Console;
use gs_console::cvar::{Cvars, flags};
use gs_draw::Screen;
use gs_render::Renderer;

use names::{CVAR, DEFAULT_MODEL, DEFAULT_RELIEF, DIR, MODEL_CVAR, MODELS, RELIEF_CVAR, RELIEF_SCALE_CVAR};
use worker::{Order, Report, Target, Worker};

/// Where the addon keeps its files and what its cvars are called: for what installs those files
/// and starts the game with the cvars set (a launcher).
pub mod names {
    /// The addon's directory beside the executable, and its models' in it.
    pub const DIR: &str = "upscale";
    pub const MODELS: &str = "models";
    /// ONNX Runtime and the DirectML it runs on, in [`DIR`].
    pub const RUNTIME: &str = "onnxruntime.dll";
    pub const DIRECTML: &str = "DirectML.dll";
    /// Of the upscalers tried on the game's textures, the one that makes up the least: the first
    /// UltraSharp drew carvings and letters into dust walls, the others grain or blur; its full
    /// version looks the same at six times the cost.
    pub const DEFAULT_MODEL: &str = "4x-UltraSharpV2_Lite.onnx";
    /// DeepBump's: the shapes it sees make stones stand out and letters stand up, where the
    /// brightness' slope roughens every speck.
    pub const DEFAULT_RELIEF: &str = "deepbump256.onnx";
    pub const CVAR: &str = "upscale";
    pub const MODEL_CVAR: &str = "upscale_model";
    pub const RELIEF_CVAR: &str = "upscale_relief";
    pub const RELIEF_SCALE_CVAR: &str = "upscale_relief_scale";
}

/// DeepBump's normals lean 0.1 to 0.2 on 1.6's textures (the brightness' slope 0.25 to 0.65),
/// too little to see in the sun: twice that.
const DEFAULT_RELIEF_SCALE: &str = "2";
/// The upscaled images given to the game a frame (each is converted and uploaded at once).
const PER_FRAME: usize = 2;
/// How long the line at the top stays once the work is over.
const LINGER: Duration = Duration::from_secs(3);

pub fn load() -> Option<Box<dyn Plugin>> {
    let dir = std::env::current_exe().ok()?.parent()?.join(DIR);
    Some(Box::new(Upscale { dir, worker: None, generation: 0, level: Vec::new(), replaced: Vec::new(), sky: Default::default(), sky_replaced: false, ordered: None, progress: Progress::default() }))
}

struct Upscale {
    dir: PathBuf,
    /// Made when first needed.
    worker: Option<Worker>,
    /// Counts the orders: what comes back of an older one is dropped.
    generation: u64,
    /// The level's textures and sky faces as they are, in their own colours.
    level: Vec<(Target, RgbaImage)>,
    /// The textures the game draws upscaled.
    replaced: Vec<usize>,
    /// The sky's upscaled faces come so far, and whether the game draws them.
    sky: [Option<RgbaImage>; 6],
    sky_replaced: bool,
    /// What the level's images were last ordered with; `None` while off.
    ordered: Option<Wanted>,
    /// How the last order goes, shown at the top of the screen.
    progress: Progress,
}

/// An order's images, how many have come back (made or not), why it stopped, and when it was
/// over.
#[derive(Debug, Default)]
struct Progress {
    total: usize,
    finished: usize,
    stopped: Option<String>,
    over: Option<Instant>,
}

impl Progress {
    /// The line at the top of the screen, and how far along it is; `None` once it has been
    /// over a while (or there is nothing to do).
    fn line(&self) -> Option<(String, f32)> {
        if self.total == 0 || self.over.is_some_and(|t| t.elapsed() > LINGER) {
            return None;
        }
        let done = self.finished as f32 / self.total as f32;
        Some(match &self.stopped {
            Some(reason) if reason.ends_with("is missing") => ("AI textures: files are missing (the launcher downloads them)".to_owned(), done),
            Some(reason) => (format!("AI textures stopped: {}", reason.chars().take(90).collect::<String>()), done),
            None if self.finished >= self.total => (format!("Textures upscaled  {}/{}", self.total, self.total), 1.0),
            None => (format!("Upscaling textures with AI  {}/{}", self.finished, self.total), done),
        })
    }
}

/// The models the cvars name, and the relief's steepness.
#[derive(Debug, Clone, PartialEq)]
struct Wanted {
    model: String,
    relief: Option<String>,
    relief_scale: f32,
}

impl Upscale {
    /// The models wanted, `None` while off.
    fn wanted(cvars: &Cvars) -> Option<Wanted> {
        let relief = Some(cvars.string(RELIEF_CVAR)).filter(|r| !r.is_empty() && *r != "0").map(str::to_owned);
        let relief_scale = cvars.value(RELIEF_SCALE_CVAR).clamp(0.0, 16.0);
        (cvars.value(CVAR) != 0.0).then(|| Wanted { model: cvars.string(MODEL_CVAR).to_owned(), relief, relief_scale })
    }

    /// The level's images to the thread with the model wanted, or it stopped.
    fn order(&mut self) {
        self.generation += 1;
        self.sky = Default::default();
        let jobs = if self.ordered.is_some() { self.level.clone() } else { Vec::new() };
        self.progress = Progress { total: jobs.len(), ..Progress::default() };
        if self.worker.is_none() {
            if jobs.is_empty() {
                return;
            }
            self.worker = Worker::spawn(self.dir.clone());
        }
        let models = self.dir.join(MODELS);
        let model = models.join(self.ordered.as_ref().map_or("", |w| w.model.as_str()));
        let relief = self.ordered.as_ref().and_then(|w| w.relief.as_deref()).map(|r| models.join(r));
        let relief_scale = self.ordered.as_ref().map_or(1.0, |w| w.relief_scale);
        if let Some(worker) = &self.worker {
            worker.order(Order { generation: self.generation, model, relief, relief_scale, jobs });
        }
    }

    /// The level's own images in place of the upscaled ones the game draws.
    fn originals(&mut self) -> Vec<WorldImage> {
        let mut out = Vec::new();
        for index in self.replaced.drain(..) {
            if let Some((_, image)) = self.level.iter().find(|(t, _)| *t == Target::Texture(index)) {
                out.push(WorldImage::Texture { index, image: image.clone(), relief: None });
            }
        }
        if std::mem::take(&mut self.sky_replaced) {
            let face = |n: usize| self.level.iter().find(|(t, _)| *t == Target::Sky(n)).map(|(_, image)| image.clone());
            if let [Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)] = std::array::from_fn(face) {
                out.push(WorldImage::Sky(Box::new([a, b, c, d, e, f])));
            }
        }
        out
    }
}

impl Plugin for Upscale {
    fn name(&self) -> &'static str {
        "texture_upscale"
    }

    fn register(&self, console: &mut Console) {
        console.register_cvar(CVAR, "1", flags::HIDDEN | flags::PRIVILEGED);
        console.register_cvar(MODEL_CVAR, DEFAULT_MODEL, flags::HIDDEN | flags::PRIVILEGED);
        console.register_cvar(RELIEF_CVAR, DEFAULT_RELIEF, flags::HIDDEN | flags::PRIVILEGED);
        console.register_cvar(RELIEF_SCALE_CVAR, DEFAULT_RELIEF_SCALE, flags::HIDDEN | flags::PRIVILEGED);
    }

    fn level(&mut self, host: &Host, map: &MapAssets, _renderer: &Renderer) {
        let textures = map
            .textures
            .iter()
            .enumerate()
            // The sky's surfaces (`Mod_LoadTextures`: a name starting `sky`) show the skybox.
            .filter_map(|(i, t)| Some((i, t.as_ref().filter(|t| !t.name.to_ascii_lowercase().starts_with("sky"))?)))
            .filter_map(|(i, t)| {
                let data = t.data.as_ref()?;
                let masked = t.is_masked();
                let pixels = data.mips[0]
                    .iter()
                    .flat_map(|&p| match data.palette.get(usize::from(p)) {
                        _ if masked && p == 255 => [0; 4],
                        Some(&[r, g, b]) => [r, g, b, 255],
                        None => [0, 0, 0, 255],
                    })
                    .collect();
                Some((Target::Texture(i), RgbaImage { width: t.width, height: t.height, pixels }))
            });
        // The sky's faces opaque throughout (as the sky draws them).
        let sky = map.sky.iter().flat_map(|s| s.faces.iter().enumerate()).map(|(n, face)| {
            let mut face = face.clone();
            face.pixels.chunks_exact_mut(4).for_each(|p| p[3] = 255);
            (Target::Sky(n), face)
        });
        self.level = textures.chain(sky).collect();
        self.replaced.clear();
        self.sky_replaced = false;
        self.ordered = Self::wanted(host.cvars);
        self.order();
    }

    fn world_images(&mut self, cvars: &Cvars) -> Vec<WorldImage> {
        let mut out = Vec::new();
        let wanted = Self::wanted(cvars);
        if wanted != self.ordered {
            if wanted.is_none() {
                out = self.originals();
            }
            self.ordered = wanted;
            self.order();
        }
        let Some(worker) = &self.worker else { return out };
        let mut given = 0;
        while given < PER_FRAME {
            let Some(report) = worker.report() else { break };
            let done = match report {
                Report::Done(done) if done.generation == self.generation => done,
                Report::Skipped { generation } if generation == self.generation => {
                    self.progress.finished += 1;
                    continue;
                }
                Report::Stopped { generation, reason } if generation == self.generation => {
                    self.progress.stopped = Some(reason);
                    self.progress.over = Some(Instant::now());
                    continue;
                }
                _ => continue,
            };
            self.progress.finished += 1;
            match done.target {
                Target::Texture(index) => {
                    if !self.replaced.contains(&index) {
                        self.replaced.push(index);
                    }
                    out.push(WorldImage::Texture { index, image: done.image, relief: done.relief });
                    given += 1;
                }
                Target::Sky(n) => {
                    if let Some(slot) = self.sky.get_mut(n) {
                        *slot = Some(done.image);
                    }
                    if let [Some(_), Some(_), Some(_), Some(_), Some(_), Some(_)] = &self.sky
                        && let [Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)] = std::mem::take(&mut self.sky)
                    {
                        let faces = [a, b, c, d, e, f];
                        if faces.iter().all(|f| (f.width, f.height) == (faces[0].width, faces[0].height)) {
                            self.sky_replaced = true;
                            out.push(WorldImage::Sky(Box::new(faces)));
                            given += 1;
                        }
                    }
                }
            }
        }
        if self.progress.total > 0 && self.progress.finished >= self.progress.total && self.progress.over.is_none() {
            self.progress.over = Some(Instant::now());
        }
        out
    }

    /// How the upscaling goes, at the top of the screen in the middle (under CS2's scores):
    /// a line and a bar.
    fn draw_hud(&mut self, _renderer: &mut Renderer, screen: &mut Screen, layer: HudLayer) {
        let Some((text, done)) = self.progress.line().filter(|_| layer == HudLayer::Elements) else { return };
        let (w, h) = (screen.width as i32, screen.height as i32);
        // `draw_string`'s own font (CreditsFont), not the console's: the box fits the text.
        let font = screen.credits_font();
        let (wide, tall) = (screen.text_width(font, &text), screen.font_tall(font));
        let bar = 260.max(wide);
        let (x, y) = (w / 2 - bar / 2, h * 11 / 100);
        screen.fill_rgba_blend(x - 12, y - 8, bar + 24, tall + 26, 0, 0, 0, 140);
        let (r, g, b) = if self.progress.stopped.is_some() { (235, 110, 95) } else { (240, 240, 240) };
        screen.draw_string(w / 2 - wide / 2, y, &text, r, g, b);
        let bar_y = y + tall + 6;
        screen.fill_rgba_blend(x, bar_y, bar, 4, 255, 255, 255, 40);
        screen.fill_rgba_blend(x, bar_y, (bar as f32 * done.clamp(0.0, 1.0)) as i32, 4, 232, 160, 48, 230);
    }
}
