//! The player's chickens (`cs2-chickens`) in the level: whom they run after, what they stand on (the
//! level's solids, whichever world is drawn), the light they are in and where their sounds go.

use cs_plugin::{Host, RenderFrame, Stage};
use cs2_chickens::{Frame, Leader};
use cs2_sound::Placed;
use glam::Vec3;

use crate::Cs2;
use crate::switches::WORLD;

/// A player's origin over their feet and their eyes over that, standing and ducked.
const STANDING: [f32; 2] = [36.0, 17.0];
const DUCKED: [f32; 2] = [18.0, 12.0];
/// How high over its feet a chicken takes its light.
const LIT: Vec3 = Vec3::new(0.0, 0.0, 8.0);
/// The most of their sounds kept for the next update of the sounds.
const MOST_SOUNDS: usize = 64;

impl Cs2 {
    /// The frame's flock after the player, as many as the settings say.
    pub(crate) fn flock(&mut self, host: &Host, frame: &mut RenderFrame) {
        let (Some(layer), Some(world)) = (self.layer.as_mut(), self.world.as_ref()) else { return };
        let solids = world.solids();
        // Who plays and lives: as the newest prediction has them; in a demo as the view has them.
        let plays = matches!(self.local_team, Some(1 | 2)) && !self.sounds.borrow().local_dead;
        let own = if self.demo {
            frame.view_model().filter(|v| v.own).map(|v| {
                let (m, p) = (v.motion, v.motion.origin);
                // (A demo does not tell that they duck: the floor is nearer then.)
                let ducked = solids.trace(p, [p[0], p[1], p[2] - 1.5 * DUCKED[0]]).is_some();
                (p, m.velocity, m.onground, ducked)
            })
        } else {
            self.player.map(|p| (p.origin, p.velocity, p.on_ground, p.ducked))
        };
        let leader = own.filter(|_| plays).map(|(origin, velocity, on_ground, ducked)| {
            let [over_feet, eyes] = if ducked { DUCKED } else { STANDING };
            Leader { feet: Vec3::from(origin) - Vec3::Z * over_feet, eyes: over_feet + eyes, velocity: Vec3::from(velocity), on_ground, yaw: frame.view.angles.y }
        });
        let lit = host.cvar(WORLD.0) != 0.0;
        let engine = frame.light_at;
        let light = |at: Vec3| {
            let at = (at + LIT).to_array();
            if lit { world.model_light(at) } else { cs2_goldsrc::model_light(&engine(at)) }
        };
        let f = Frame { view: frame.view, width: frame.width, height: frame.height, time: frame.realtime, leader, ground: &solids, light: &light };
        if let Some(draw) = self.flock.frame(|name| host.cvars.string(name), host.device, layer, &f) {
            frame.draw(Stage::Opaque, draw);
        }
        let sounds = self.flock.take_sounds();
        let placed = &mut self.sounds.borrow_mut().placed;
        // (Those nothing has played by now, there being no sound device, are let go.)
        if placed.len() > MOST_SOUNDS {
            placed.clear();
        }
        placed.extend(sounds.into_iter().map(|s| Placed { event: s.event, who: s.bird as i32, origin: s.at, volume: s.volume }));
    }
}
