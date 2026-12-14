//! The map's textures another plugin has the world drawn with instead
//! ([`cs_plugin::Plugin::world_images`]) made the CS2 scene's materials too: made on a thread of
//! their own (a large image's colours and relief take a while), put in at a frame.

use std::sync::mpsc::{Receiver, Sender, channel};

use cs_plugin::WorldImage;
use cs2_level::{Retexturer, Scene};
use cs2_render::map::Material;
use gs_assets::RgbaImage;

/// The materials put in a frame (each is uploaded at once).
const PER_FRAME: usize = 2;

struct Job {
    level: u64,
    retexturer: Retexturer,
    index: usize,
    image: RgbaImage,
    relief: Option<RgbaImage>,
}

struct Made {
    level: u64,
    material: usize,
    made: Material,
}

/// The thread, made when first needed, and the level whose scene it makes materials for.
#[derive(Default)]
pub struct Retexturing {
    thread: Option<(Sender<Job>, Receiver<Made>)>,
    level: u64,
}

impl Retexturing {
    /// A new level's scene: what is in hand for the last one is dropped.
    pub fn level(&mut self) {
        self.level += 1;
    }

    /// `images`' textures to be made `scene`'s materials.
    pub fn take(&mut self, scene: &Scene, images: &[WorldImage]) {
        let mut textures = images.iter().filter_map(|i| match i {
            WorldImage::Texture { index, image, relief } => Some((*index, image, relief.as_ref())),
            WorldImage::Sky(_) => None,
        });
        let Some(first) = textures.next() else { return };
        if self.thread.is_none() {
            self.thread = spawn();
        }
        let Some((jobs, _)) = &self.thread else { return };
        let retexturer = scene.retexturer();
        for (index, image, relief) in std::iter::once(first).chain(textures) {
            let _ = jobs.send(Job { level: self.level, retexturer: retexturer.clone(), index, image: image.clone(), relief: relief.cloned() });
        }
    }

    /// The materials made since into `scene`, a couple a frame.
    pub fn put(&self, scene: &Scene, queue: &wgpu::Queue) {
        let Some((_, made)) = &self.thread else { return };
        let mut put = 0;
        while put < PER_FRAME {
            let Ok(m) = made.try_recv() else { return };
            if m.level == self.level {
                scene.replace_material(queue, m.material, &m.made);
                put += 1;
            }
        }
    }
}

fn spawn() -> Option<(Sender<Job>, Receiver<Made>)> {
    let (jobs, take) = channel::<Job>();
    let (give, made) = channel();
    let thread = std::thread::Builder::new().name("cs2 retexture".into()).spawn(move || {
        for job in take {
            if let Some((material, made)) = job.retexturer.material(job.index, &job.image, job.relief.as_ref())
                && give.send(Made { level: job.level, material, made }).is_err()
            {
                return;
            }
        }
    });
    match thread {
        Ok(_) => Some((jobs, made)),
        Err(e) => {
            log::warn!("CS2 retexture: no thread: {e}");
            None
        }
    }
}
