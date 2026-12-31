//! The light probes models are lit by ([`SceneLight`]) baked off the frame: each is some 770 rays,
//! a quarter of a millisecond, and a model where none has been yet wants up to eight. A thread of
//! the scene's bakes those asked for, and with them those about, so that a model seldom comes
//! where they are not yet.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

use cs2_render::models::Light;
use glam::{IVec3, Vec3};

use crate::{PROBE_SPACING, Place, SceneLight};

pub(crate) struct Ahead {
    ask: Sender<(Place, Vec3)>,
    /// The probes asked for so far, and the cells of their grid a model was in.
    asked: RefCell<HashSet<Place>>,
    cells: RefCell<HashSet<IVec3>>,
}

impl Ahead {
    /// The thread baking `light`'s probes, which ends with this or with `light`; `None` (logged)
    /// when it cannot be started.
    pub(crate) fn new(light: &Arc<SceneLight>) -> Option<Ahead> {
        let (ask, asked) = channel::<(Place, Vec3)>();
        let light = Arc::downgrade(light);
        let bake = move || {
            for (place, at) in asked {
                let Some(light) = light.upgrade() else { return };
                light.bake_unless_kept(place, at);
            }
        };
        std::thread::Builder::new().name("cs2 light probes".to_owned()).spawn(bake).map_err(|e| log::warn!("CS2 scene: no thread to bake light probes on: {e}")).ok()?;
        Some(Ahead { ask, asked: RefCell::default(), cells: RefCell::default() })
    }

    /// The light of a model at `at` by the probes there are by now; `None` when it takes one that
    /// is not there yet. Those are asked for, and after them those about the cell it is in.
    pub(crate) fn light(&self, light: &SceneLight, at: [f32; 3]) -> Option<Light> {
        let found = light.model_light_so_far(at, &mut |place, p| self.want(place, p));
        let cell = (Vec3::from(at) / PROBE_SPACING).floor().as_ivec3();
        if self.cells.borrow_mut().insert(cell) {
            for corner in 0..4 * 4 * 4 {
                let corner = cell + IVec3::new(corner % 4, corner / 4 % 4, corner / 16) - 1;
                self.want(Place::Corner(corner), corner.as_vec3() * PROBE_SPACING);
            }
        }
        found
    }

    fn want(&self, place: Place, at: Vec3) {
        if self.asked.borrow_mut().insert(place) {
            // (The thread outlives this.)
            let _ = self.ask.send((place, at));
        }
    }
}
