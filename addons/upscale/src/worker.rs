//! The thread that upscales a level's textures: each looked up in the cache first, the rest
//! through the network (ONNX Runtime on the GPU through DirectML, else its CPU) and kept in the
//! cache. A newer order cuts the one in hand short.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use gs_assets::RgbaImage;
use ort::ep::DirectML;
use ort::session::Session;
use ort::value::Tensor;

use addon_names::upscale::{DIRECTML, RUNTIME};
use crate::upscale::{self, Edges, Network};

const CACHE: &str = "cache";
/// Part of every cache key: a change to how the textures are upscaled makes them anew.
const VERSION: u32 = 1;

/// What an image is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The level's `n`th texture.
    Texture(usize),
    /// The sky's face `n` (`rt bk lf ft up dn`).
    Sky(usize),
}

impl Target {
    fn edges(self) -> Edges {
        match self {
            Target::Texture(_) => Edges::Repeat,
            Target::Sky(_) => Edges::Clamp,
        }
    }
}

/// A level's images to upscale (and the textures' relief to make with `relief`), or none to stop.
pub struct Order {
    pub generation: u64,
    /// The upscalers in turn ([`upscaled`]).
    pub models: Vec<PathBuf>,
    pub relief: Option<PathBuf>,
    /// How much steeper the relief is given than the network sees it ([`upscale::steepened`]).
    pub relief_scale: f32,
    pub jobs: Vec<(Target, RgbaImage)>,
}

pub struct Done {
    pub generation: u64,
    pub target: Target,
    pub image: RgbaImage,
    /// A texture's relief ([`upscale::relief`]) when one was asked for and made.
    pub relief: Option<RgbaImage>,
}

/// What the thread says of an order.
pub enum Report {
    Done(Done),
    /// One of its images could not be made.
    Skipped { generation: u64 },
    /// It stopped: the runtime or the model could not be loaded (why).
    Stopped { generation: u64, reason: String },
}

pub struct Worker {
    orders: Sender<Order>,
    reports: Receiver<Report>,
}

impl Worker {
    /// The thread, with the runtime and the cache in `dir`.
    pub fn spawn(dir: PathBuf) -> Option<Worker> {
        let (orders, take) = channel();
        let (give, reports) = channel();
        match std::thread::Builder::new().name("upscale".into()).spawn(move || run(&dir, &take, &give)) {
            Ok(_) => Some(Worker { orders, reports }),
            Err(e) => {
                log::error!("upscale: no thread: {e}");
                None
            }
        }
    }

    pub fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }

    pub fn report(&self) -> Option<Report> {
        self.reports.try_recv().ok()
    }
}

fn run(dir: &Path, orders: &Receiver<Order>, done: &Sender<Report>) {
    let mut runtime = Runtime { dir: dir.to_owned(), loaded: false, nets: Vec::new() };
    let mut next = None;
    loop {
        let order = match next.take() {
            Some(order) => order,
            None => match orders.recv() {
                Ok(order) => order,
                Err(_) => return,
            },
        };
        match work(&mut runtime, order, orders, done) {
            Ok(newer) => next = newer,
            Err(Gone) => return,
        }
    }
}

/// The plugin is gone.
struct Gone;

/// An image not all in the cache: the original, its upscaled one's file and image if it is
/// there, its relief's file if one is asked for.
struct Miss {
    target: Target,
    image: RgbaImage,
    path: PathBuf,
    colour: Option<RgbaImage>,
    relief_path: Option<PathBuf>,
}

/// `order` done, or the newer order that cut it short.
fn work(runtime: &mut Runtime, order: Order, orders: &Receiver<Order>, done: &Sender<Report>) -> Result<Option<Order>, Gone> {
    let newer = || orders.try_iter().last();
    let wanted: Vec<&Path> = order.models.iter().map(PathBuf::as_path).chain(order.relief.as_deref()).collect();
    runtime.keep(&wanted);
    // One model's id alone, so that its images made before stay in the cache.
    let upscaler_id = order.models.iter().map(|m| model_id(m)).collect::<Vec<_>>().join("+");
    let relief_id = order.relief.as_deref().map(model_id);
    let cache = runtime.dir.join(CACHE);
    let mut misses = Vec::new();
    for (target, image) in order.jobs {
        if let Some(newer) = newer() {
            return Ok(Some(newer));
        }
        let key = key(&upscaler_id, target.edges(), &image);
        let path = cache.join(format!("{key:016x}.png"));
        let relief_path = relief_id.as_deref().filter(|_| matches!(target, Target::Texture(_))).map(|id| cache.join(format!("{:016x}.png", relief_key(key, id))));
        let colour = load(&path);
        let relief = relief_path.as_deref().and_then(load);
        match colour {
            Some(image) if relief_path.is_none() || relief.is_some() => {
                done.send(Report::Done(Done { generation: order.generation, target, image, relief: relief.map(|r| upscale::steepened(r, order.relief_scale)) })).map_err(|_| Gone)?;
            }
            colour => misses.push(Miss { target, image, path, colour, relief_path }),
        }
    }
    if misses.is_empty() {
        return Ok(None);
    }
    let (started, count) = (Instant::now(), misses.len());
    let mut relief_failed = false;
    for miss in misses {
        if let Some(newer) = newer() {
            return Ok(Some(newer));
        }
        let colour = match miss.colour {
            Some(colour) => colour,
            None => match upscaled(runtime, &order.models, &miss.image, miss.target.edges()) {
                Ok(colour) => {
                    save(&miss.path, &colour);
                    colour
                }
                Err(Failed::Model(e)) => {
                    log::warn!("upscale: {e}");
                    done.send(Report::Stopped { generation: order.generation, reason: e }).map_err(|_| Gone)?;
                    return Ok(None);
                }
                Err(Failed::Image(e)) => {
                    log::warn!("upscale: {:?}: {e}", miss.target);
                    done.send(Report::Skipped { generation: order.generation }).map_err(|_| Gone)?;
                    continue;
                }
            },
        };
        let mut relief = None;
        if let (Some(path), Some(model)) = (&miss.relief_path, &order.relief)
            && !relief_failed
        {
            match runtime.network(model) {
                Ok(net) => match upscale::relief(&colour, miss.target.edges(), net) {
                    Ok(made) => {
                        save(path, &made);
                        relief = Some(made);
                    }
                    Err(e) => log::warn!("upscale: {:?}'s relief: {e}", miss.target),
                },
                Err(e) => {
                    log::warn!("upscale: {e}");
                    relief_failed = true;
                }
            }
        }
        done.send(Report::Done(Done { generation: order.generation, target: miss.target, image: colour, relief: relief.map(|r| upscale::steepened(r, order.relief_scale)) })).map_err(|_| Gone)?;
    }
    log::info!("upscale: {count} images in {:.1} s", started.elapsed().as_secs_f32());
    Ok(None)
}

/// Why an image was not upscaled: a model could not be loaded (the order stops), or the image
/// could not be made (it is skipped).
enum Failed {
    Model(String),
    Image(String),
}

/// `image` through `models` in turn, each upscaling what the one before gave; a later one only
/// while the image is at most half the longest side kept, since more would be halved away.
fn upscaled(runtime: &mut Runtime, models: &[PathBuf], image: &RgbaImage, edges: Edges) -> Result<RgbaImage, Failed> {
    let Some((first, later)) = models.split_first() else {
        return Err(Failed::Model("no upscaler named".to_owned()));
    };
    let mut image = upscale::upscale(image, edges, runtime.network(first).map_err(Failed::Model)?).map_err(Failed::Image)?;
    for model in later {
        if image.width.max(image.height) > upscale::MAX_SIDE / 2 {
            break;
        }
        image = upscale::upscale(&image, edges, runtime.network(model).map_err(Failed::Model)?).map_err(Failed::Image)?;
    }
    Ok(image)
}

/// The model as its cache keys know it: its file's name and size.
fn model_id(model: &Path) -> String {
    let name = model.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{name}:{}", fs::metadata(model).map(|m| m.len()).unwrap_or(0))
}

/// FNV-1a over what makes the upscaled image: how, the model, what lies past its edges, and the
/// image.
fn key(model_id: &str, edges: Edges, image: &RgbaImage) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let parts: [&[u8]; 6] = [&VERSION.to_le_bytes(), model_id.as_bytes(), &[u8::from(edges == Edges::Clamp)], &image.width.to_le_bytes(), &image.height.to_le_bytes(), &image.pixels];
    for byte in parts.into_iter().flatten() {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// FNV-1a over what makes a texture's relief: its upscaled image's key and the relief's model.
fn relief_key(colour_key: u64, relief_id: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in colour_key.to_le_bytes().iter().chain(b"relief").chain(relief_id.as_bytes()) {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn load(path: &Path) -> Option<RgbaImage> {
    let image = image::open(path).ok()?.into_rgba8();
    Some(RgbaImage { width: image.width(), height: image.height(), pixels: image.into_raw() })
}

/// Written whole or not at all (a file of its own renamed over).
fn save(path: &Path, image: &RgbaImage) {
    let part = path.with_extension("part");
    let result = path
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .map_err(|e| e.to_string())
        .and_then(|()| image::save_buffer_with_format(&part, &image.pixels, image.width, image.height, image::ExtendedColorType::Rgba8, image::ImageFormat::Png).map_err(|e| e.to_string()))
        .and_then(|()| fs::rename(&part, path).map_err(|e| e.to_string()));
    if let Err(e) = result {
        log::warn!("upscale: {}: {e}", path.display());
    }
}

/// ONNX Runtime, loaded once, and its networks' sessions by model.
struct Runtime {
    dir: PathBuf,
    loaded: bool,
    nets: Vec<(PathBuf, Onnx)>,
}

impl Runtime {
    /// Lets go of the networks of models other than `wanted`.
    fn keep(&mut self, wanted: &[&Path]) {
        self.nets.retain(|(path, _)| wanted.contains(&path.as_path()));
    }

    /// `model`'s network, loaded when it is not yet.
    fn network(&mut self, model: &Path) -> Result<&mut Onnx, String> {
        if !self.loaded {
            let runtime = self.dir.join(RUNTIME);
            if !runtime.is_file() {
                return Err(format!("{} is missing", runtime.display()));
            }
            // Its DirectML ahead of the older one Windows has: the runtime then takes it.
            let directml = self.dir.join(DIRECTML);
            if let Err(e) = ort::util::preload_dylib(&directml) {
                log::warn!("upscale: {}: {e}", directml.display());
            }
            let _ = ort::init_from(&runtime).map_err(|e| e.to_string())?.commit();
            self.loaded = true;
        }
        if let Some(at) = self.nets.iter().position(|(path, _)| path == model) {
            return Ok(&mut self.nets[at].1);
        }
        if !model.is_file() {
            return Err(format!("{} is missing", model.display()));
        }
        let started = Instant::now();
        // The CPU's half when there is no DirectML, so the game keeps the rest.
        let threads = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1));
        let session = Session::builder()
            .and_then(|b| Ok(b.with_execution_providers([DirectML::default().build()])?))
            .and_then(|b| Ok(b.with_memory_pattern(false)?))
            .and_then(|b| Ok(b.with_parallel_execution(false)?))
            .and_then(|b| Ok(b.with_intra_threads(threads)?))
            .and_then(|mut b| b.commit_from_file(model))
            .map_err(|e| format!("{}: {e}", model.display()))?;
        // `[1, channels, side, side]`, its side fixed or any (-1).
        let dims: Vec<i64> = session.inputs().first().and_then(|i| i.dtype().tensor_shape()).map(|s| s.to_vec()).unwrap_or_default();
        let (channels, side) = match dims[..] {
            [_, c, h, w] if c > 0 => (c as usize, (h > 0 && h == w).then_some(h as usize)),
            _ => (3, None),
        };
        log::info!("upscale: {} ({channels} channels, side {side:?}) loaded in {:.1} s", model.display(), started.elapsed().as_secs_f32());
        self.nets.push((model.to_owned(), Onnx { session, channels, side }));
        self.nets.last_mut().map(|(_, net)| net).ok_or_else(|| "no model".to_owned())
    }
}

/// A model taking `[1, channels, side, side]` in 0..1 and giving `[1, 3, side′, side′]`.
struct Onnx {
    session: Session,
    channels: usize,
    side: Option<usize>,
}

impl Network for Onnx {
    fn side(&self) -> Option<usize> {
        self.side
    }

    fn run(&mut self, input: &[f32], channels: usize, side: usize) -> Result<(Vec<f32>, usize), String> {
        if channels != self.channels {
            return Err(format!("the model takes {} channels, not {channels}", self.channels));
        }
        let tensor = Tensor::from_array(([1usize, channels, side, side], input.to_vec())).map_err(|e| e.to_string())?;
        let outputs = self.session.run(ort::inputs![tensor]).map_err(|e| e.to_string())?;
        let (shape, data) = outputs[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        match **shape {
            [1, 3, h, w] if h == w && h > 0 => Ok((data.to_vec(), h as usize)),
            _ => Err(format!("the model gave a {shape:?} tensor")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_has_one_key_per_model_and_edges_and_another_image_model_or_edges_another() {
        let image = |v: u8| RgbaImage { width: 2, height: 1, pixels: vec![v; 8] };
        let wall = |model: &str, image: &RgbaImage| key(model, Edges::Repeat, image);
        assert_eq!(wall("a.onnx:10", &image(1)), wall("a.onnx:10", &image(1)));
        assert_ne!(wall("a.onnx:10", &image(1)), wall("a.onnx:10", &image(2)));
        assert_ne!(wall("a.onnx:10", &image(1)), wall("b.onnx:10", &image(1)));
        assert_ne!(wall("a.onnx:10", &image(1)), wall("a.onnx:11", &image(1)));
        assert_ne!(wall("a.onnx:10", &image(1)), key("a.onnx:10", Edges::Clamp, &image(1)));
        let tall = RgbaImage { width: 1, height: 2, pixels: vec![1; 8] };
        assert_ne!(wall("a.onnx:10", &image(1)), wall("a.onnx:10", &tall));
    }

    #[test]
    fn the_cache_gives_back_what_it_kept() {
        let dir = std::env::temp_dir().join(format!("upscale-cache-{}", std::process::id()));
        let path = dir.join("x.png");
        let image = RgbaImage { width: 3, height: 2, pixels: (0..24).map(|i| (i * 10) as u8).collect() };
        save(&path, &image);
        let back = load(&path);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(back, Some(image));
    }
}
