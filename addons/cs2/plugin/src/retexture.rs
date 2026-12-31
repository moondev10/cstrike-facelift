//! The map's textures another plugin has the world drawn with instead
//! ([`cs_plugin::Plugin::world_images`]) made the CS2 scene's materials too, on a thread of their
//! own: a large image's colours, relief and mips take a while.

use std::sync::mpsc::{Sender, channel};

use cs_plugin::WorldImage;
use cs2_level::{Retexturer, Scene};
use gs_assets::RgbaImage;

struct Job {
    retexturer: Retexturer,
    index: usize,
    image: RgbaImage,
    relief: Option<RgbaImage>,
}

/// The way to the thread, made when first needed.
#[derive(Default)]
pub struct Retexturing(Option<Sender<Job>>);

impl Retexturing {
    /// `images`' textures to be made `scene`'s materials.
    pub fn take(&mut self, queue: &wgpu::Queue, scene: &Scene, images: &[WorldImage]) {
        let mut textures = images.iter().filter_map(|i| match i {
            WorldImage::Texture { index, image, relief } => Some((*index, image, relief.as_ref())),
            WorldImage::Sky(_) => None,
        });
        let Some(first) = textures.next() else { return };
        if self.0.is_none() {
            self.0 = spawn(queue.clone());
        }
        let Some(jobs) = &self.0 else { return };
        let retexturer = scene.retexturer();
        for (index, image, relief) in std::iter::once(first).chain(textures) {
            let _ = jobs.send(Job { retexturer: retexturer.clone(), index, image: image.clone(), relief: relief.cloned() });
        }
    }
}

fn spawn(queue: wgpu::Queue) -> Option<Sender<Job>> {
    let (jobs, take) = channel::<Job>();
    let make = move || {
        // (What was in hand for a level that is gone is passed over.)
        for job in take.into_iter().filter(|job| !job.retexturer.over()) {
            job.retexturer.replace(&queue, job.index, &job.image, job.relief.as_ref());
        }
    };
    match std::thread::Builder::new().name("cs2 retexture".into()).spawn(make) {
        Ok(_) => Some(jobs),
        Err(e) => {
            log::warn!("CS2 retexture: no thread: {e}");
            None
        }
    }
}
