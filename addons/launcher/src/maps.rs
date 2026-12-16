//! The maps' pictures the slide show shows: Counter-Strike 2's loading-screen screenshot of each
//! (`panorama/images/map_icons/screenshots/1080p/<map>_png.vtex`), read from its main package on
//! a thread of their own as the servers' maps become known. A map CS2 does not have has none.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eframe::egui;

/// The largest side of a screenshot read: its first mip level no larger (1080p's 960×540), sharp
/// in the slide show at twice its size.
const MAX_SIDE: u32 = 1024;

type Read = Arc<Mutex<HashMap<String, Option<egui::ColorImage>>>>;

fn lock(read: &Read) -> MutexGuard<'_, HashMap<String, Option<egui::ColorImage>>> {
    read.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Maps {
    /// CS2's main package (`game/csgo/pak01_dir.vpk`) they come from.
    package: PathBuf,
    /// The thread reading them, while CS2 is there.
    ask: Option<Sender<String>>,
    asked: HashSet<String>,
    read: Read,
    textures: HashMap<String, Option<egui::TextureHandle>>,
}

impl Maps {
    /// The screenshots of `package` (read once the first is asked for); `repaint` once each is.
    pub fn new(package: PathBuf, repaint: impl Fn() + Send + 'static) -> Maps {
        let read = Read::default();
        let ask = package.is_file().then(|| {
            let (ask, asked) = mpsc::channel::<String>();
            let (out, dir) = (Arc::clone(&read), package.clone());
            std::thread::spawn(move || {
                let Ok(first) = asked.recv() else { return };
                let vpk = cs2_assets::Vpk::open(&dir).ok();
                for map in std::iter::once(first).chain(asked.iter()) {
                    let image = vpk.as_ref().and_then(|vpk| screenshot(vpk, &map));
                    lock(&out).insert(map, image);
                    repaint();
                }
            });
            ask
        });
        Maps { package, ask, asked: HashSet::new(), read, textures: HashMap::new() }
    }

    pub fn package(&self) -> &Path {
        &self.package
    }

    /// `map`'s screenshot, once read (asked for the first time it is wanted); none while it is
    /// read, when CS2 has none, or without CS2.
    pub fn get(&mut self, ctx: &egui::Context, map: &str) -> Option<egui::TextureHandle> {
        if let Some(texture) = self.textures.get(map) {
            return texture.clone();
        }
        let ask = self.ask.as_ref()?;
        // A map's name goes into a path in the package.
        if map.is_empty() || !map.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
            return None;
        }
        let Some(image) = lock(&self.read).remove(map) else {
            if self.asked.insert(map.to_owned()) {
                let _ = ask.send(map.to_owned());
            }
            return None;
        };
        let texture = image.map(|i| ctx.load_texture(format!("map {map}"), i, egui::TextureOptions::LINEAR));
        self.textures.insert(map.to_owned(), texture.clone());
        texture
    }
}

/// `map`'s first loading-screen screenshot in `vpk`, as RGBA.
fn screenshot(vpk: &cs2_assets::Vpk, map: &str) -> Option<egui::ColorImage> {
    let res = cs2_assets::read_resource(vpk, &format!("panorama/images/map_icons/screenshots/1080p/{map}_png.vtex")).ok()?;
    let t = cs2_assets::texture::decode(&res, MAX_SIDE).ok()?;
    let size = [t.width as usize, t.height as usize];
    (t.rgba.len() == size[0] * size[1] * 4).then(|| egui::ColorImage::from_rgba_unmultiplied(size, &t.rgba))
}
