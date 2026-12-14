//! The `.vsnd` files the voices play: read and decoded on a thread of their own the first time
//! one is asked for, then kept.

use std::collections::HashMap;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, OnceLock};

use cs2_assets::sound::{Pcm, decode_vsnd};

/// One file's audio: unset while it loads, then the samples or `None` when it failed.
#[derive(Default)]
pub struct Slot(OnceLock<Option<Pcm>>);

impl Slot {
    /// `None` while it loads; `Some(None)` when it failed.
    pub fn get(&self) -> Option<Option<&Pcm>> {
        self.0.get().map(Option::as_ref)
    }

    /// Sets the samples, as the loading thread does.
    #[cfg(test)]
    pub fn set_for_test(&self, pcm: Pcm) {
        let _ = self.0.set(Some(pcm));
    }
}

/// The files asked for so far, by compiled path.
pub struct Bank {
    slots: HashMap<String, Arc<Slot>>,
    /// The loading thread's queue; `None` when it did not start (nothing then loads).
    queue: Option<Sender<(String, Arc<Slot>)>>,
}

impl Bank {
    /// Starts the loading thread, which reads CS2's main package on its own.
    pub fn start() -> Self {
        let (queue, jobs) = channel::<(String, Arc<Slot>)>();
        let started = std::thread::Builder::new().name("cs2 sounds".to_owned()).spawn(move || {
            let vpk = match cs2_assets::package() {
                Ok(vpk) => Some(vpk),
                Err(e) => {
                    log::warn!("CS2 sounds: {e}");
                    None
                }
            };
            for (path, slot) in jobs {
                let pcm = vpk.as_ref().and_then(|vpk| match cs2_assets::read_resource(vpk, &path).and_then(|res| decode_vsnd(&res)) {
                    Ok(pcm) => Some(pcm),
                    Err(e) => {
                        log::warn!("CS2 sound {path}: {e}");
                        None
                    }
                });
                // The slot is only ever set here, once.
                let _ = slot.0.set(pcm);
            }
        });
        let queue = match started {
            Ok(_) => Some(queue),
            Err(e) => {
                log::warn!("CS2 sounds: no loading thread: {e}");
                None
            }
        };
        Self { slots: HashMap::new(), queue }
    }

    /// The file at `path` (`sounds/…/x.vsnd`, compiled or not), queued on its first ask.
    pub fn get(&mut self, path: &str) -> Arc<Slot> {
        let compiled = if path.ends_with("_c") { path.to_ascii_lowercase() } else { format!("{}_c", path.to_ascii_lowercase()) };
        if let Some(slot) = self.slots.get(&compiled) {
            return Arc::clone(slot);
        }
        let slot = Arc::new(Slot::default());
        if let Some(queue) = &self.queue {
            // A closed queue (the thread ended) leaves the slot unset, as if still loading.
            let _ = queue.send((compiled.clone(), Arc::clone(&slot)));
        }
        self.slots.insert(compiled, Arc::clone(&slot));
        slot
    }
}
