//! The bullets' tracers, which the original has none of: each gun's own system and how many of
//! its shots show one (`m_szTracerParticle` and `m_nTracerFrequency` of the CS2 gun standing in
//! for it, `scripts/weapons.vdata`), from the gun's muzzle to the first thing the bullet meets
//! (client.dll's `sub_1808FCC20`).

use std::collections::HashMap;

use cs_plugin::{RenderFrame, Shot};
use cs2_items::weapons;
use cs2_models::Layer;
use glam::Vec3;

use crate::blood::vectors;
use crate::flashes::{Placed, focal};
use crate::shells::into_world_fov;

/// A tracer's longest way, and the farthest its gun's muzzle may be from where the bullet is
/// fired (it starts there past that), as in CS2.
const LONGEST: f32 = 16000.0;
const MUZZLE_REACH: f32 = 100.0;

/// A gun's tracers: the system; one shot in how many shows it, without the silencer and with it
/// (0: none); whether it is a sniper rifle.
struct Gun {
    system: String,
    every: [u32; 2],
    sniper: bool,
}

/// The guns' tracers and what of the frames before they go by.
#[derive(Default)]
pub(crate) struct Tracers {
    /// By the name of the engine's view model (`ak47`).
    guns: HashMap<&'static str, Gun>,
    /// Each player's shots with the gun they fire. (CS2 goes by the rounds left in the clip,
    /// which the client knows of its own gun alone.)
    fired: HashMap<usize, (String, u32)>,
    /// The local player's gun as it aimed last frame, before the shots of this one: the
    /// inaccuracy, and whether it was zoomed in.
    aimed: (f32, bool),
    /// Where the muzzle of the view model drawn last stood, by the eye (right, up, forward), and
    /// its projection's scale: where a shot starts that is fired zoomed in, no gun shown.
    muzzle: Option<(Vec3, f32)>,
}

impl Tracers {
    /// The guns' tracers read from the installed CS2.
    pub(crate) fn load(&mut self, vpk: &cs2_assets::Vpk) {
        let read = || -> cs2_assets::Result<cs2_assets::kv3::Value> {
            let r = cs2_assets::read_resource(vpk, "scripts/weapons.vdata")?;
            cs2_assets::kv3::parse(r.data(b"DATA").ok_or_else(|| cs2_assets::Error::NotFound("weapons.vdata DATA".into()))?)
        };
        let table = match read() {
            Ok(table) => table,
            Err(e) => {
                log::warn!("CS2 tracers: weapons.vdata: {e}");
                return;
            }
        };
        for w in weapons::WEAPONS {
            let Some(entry) = table.members().iter().map(|(_, e)| e).find(|e| e.str("m_szWorldModel").is_some_and(|m| m.eq_ignore_ascii_case(w.model))) else { continue };
            let Some(system) = entry.str("m_szTracerParticle").filter(|s| !s.is_empty()) else { continue };
            // One number for a gun of one mode.
            let every = match (entry.int("m_nTracerFrequency"), &entry.floats("m_nTracerFrequency")[..]) {
                (Some(n), _) => [n as u32; 2],
                (None, [first, second, ..]) => [*first as u32, *second as u32],
                _ => continue,
            };
            if every != [0; 2] {
                let name = w.engine.trim_start_matches("v_").trim_end_matches(".mdl");
                self.guns.insert(name, Gun { system: system.to_owned(), every, sniper: w.category == weapons::SNIPER });
            }
        }
    }

    /// Every system a shot may start, each once.
    pub(crate) fn systems(&self) -> Vec<String> {
        let mut systems: Vec<String> = self.guns.values().map(|g| g.system.clone()).collect();
        systems.sort_unstable();
        systems.dedup();
        systems
    }

    /// The tracers the frame's shots start: each its system and control points.
    pub(crate) fn frame(&mut self, layer: &Layer, frame: &RenderFrame) -> Vec<(&str, [Placed; 3])> {
        let (forward, right, up) = gs_render::camera::angle_vectors(frame.view.angles);
        let world = focal(gs_render::camera::view_projection(frame.view, frame.width, frame.height));
        // The gun as this frame drew it: the layer goes on telling of the last one drawn while
        // there is none (zoomed in).
        let drawn = layer.view_proj().filter(|_| frame.view_model().is_some());
        if let (Some(gun), Some(muzzle)) = (drawn, layer.attachment_frame("muzzle_flash")) {
            let d = muzzle.w_axis.truncate() - frame.view.origin;
            self.muzzle = Some((Vec3::new(d.dot(right), d.dot(up), d.dot(forward)), focal(gun)));
        }
        let (inaccuracy, zoomed) = self.aimed;
        self.aimed = (frame.aim.map_or(0.0, |a| a.spread + a.penalty), frame.scope.is_some());
        let mut started = Vec::new();
        for shot in &frame.happened.shots {
            if !due(&self.guns, &mut self.fired, shot) {
                continue;
            }
            let Some(gun) = self.guns.get(shot.weapon.as_str()) else { continue };
            let muzzle = if !shot.viewed {
                held_muzzle(frame, shot)
            } else if let (true, Some(proj)) = (shot.left, drawn) {
                layer.attachment_frame("muzzle_flash2").map(|m| into_world_fov(m.w_axis.truncate(), frame.view, focal(proj) / world))
            } else {
                self.muzzle.map(|(m, gun)| into_world_fov(frame.view.origin + right * m.x + up * m.y + forward * m.z, frame.view, gun / world))
            };
            // The local player's own shot is the one whose inaccuracy is known here.
            let own = shot.viewed && frame.aim.is_some();
            let inaccuracy = if own { inaccuracy } else { 0.0 };
            // A sniper rifle fired wide without its scope shows but the start of the way.
            let longest = if own && gun.sniper && !zoomed && inaccuracy > 0.03 { 28.0 / inaccuracy.min(0.08) } else { LONGEST };
            for &(source, hit) in &shot.bullets {
                let source = Vec3::from(source);
                let start = muzzle.filter(|m| m.distance(source) <= MUZZLE_REACH).unwrap_or(source);
                started.push((gun.system.as_str(), control_points(start, Vec3::from(hit), longest, shot.viewed, inaccuracy)));
            }
        }
        started
    }
}

/// A tracer's control points: 0 where it starts, turned its way; 1 where it ends, at most
/// `longest` on; 3 whether the view looks out of the shooter, and their inaccuracy.
pub(crate) fn control_points(start: Vec3, end: Vec3, longest: f32, viewed: bool, inaccuracy: f32) -> [Placed; 3] {
    let still = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let way = (end - start).normalize_or(Vec3::X);
    let (right, up) = vectors(way);
    let end = start + (end - start).clamp_length_max(longest);
    [
        (0, start.to_array(), [way.to_array(), (-right).to_array(), up.to_array()]),
        (1, end.to_array(), still),
        (3, [f32::from(u8::from(viewed)), inaccuracy, 0.0], still),
    ]
}

/// `shot` counted among its player's with its gun: whether it shows its tracer, the first of a
/// gun's every so many.
fn due(guns: &HashMap<&'static str, Gun>, fired: &mut HashMap<usize, (String, u32)>, shot: &Shot) -> bool {
    let every = guns.get(shot.weapon.as_str()).map_or(0, |g| g.every[usize::from(shot.silenced)]);
    let (gun, count) = fired.entry(shot.entity).or_default();
    if *gun != shot.weapon {
        gun.clone_from(&shot.weapon);
        *count = 0;
    }
    let nth = *count;
    *count = nth.wrapping_add(1);
    every != 0 && nth.is_multiple_of(every)
}

/// The muzzle of the gun in the hands of `shot`'s player as the engine posed it (its model's
/// first attachment, the right one of the elites its second [INFERENCE: the order their view
/// model's have]), when they are in view.
fn held_muzzle(frame: &RenderFrame, shot: &Shot) -> Option<Vec3> {
    let gun = frame.props.iter().find(|p| p.held_by == Some(shot.entity))?;
    let right = shot.weapon == "elite" && !shot.left;
    let at = gun.model.attachments.get(usize::from(right)).or(gun.model.attachments.first())?;
    let bone = gun.bones.get(usize::try_from(at.bone).ok()?)?;
    let p = Vec3::from(at.org);
    Some(Vec3::from(bone.map(|r| Vec3::new(r[0], r[1], r[2]).dot(p) + r[3])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gun_shows_the_tracers_of_as_many_of_its_shots_as_cs2_s() {
        let gun = |every| Gun { system: String::new(), every, sniper: false };
        let guns = HashMap::from([("m4a1", gun([3, 0])), ("glock18", gun([1, 1]))]);
        let mut fired = HashMap::new();
        let mut shoot = |entity, weapon: &str, silenced| {
            let shot = Shot { entity, viewed: false, weapon: weapon.to_owned(), silenced, left: false, bullets: Vec::new() };
            due(&guns, &mut fired, &shot)
        };
        let burst: Vec<bool> = (0..7).map(|_| shoot(1, "m4a1", false)).collect();
        assert_eq!(burst, [true, false, false, true, false, false, true]);
        assert!(shoot(2, "m4a1", false), "another player's burst is its own");
        assert!(!(0..4).any(|_| shoot(3, "m4a1", true)), "none with the silencer on");
        assert!((0..4).all(|_| shoot(1, "glock18", false)));
        assert!(shoot(1, "m4a1", false), "a gun taken again starts over");
        assert!(!shoot(1, "knife", false), "what has no tracers");
    }

    #[test]
    fn a_tracer_goes_the_bullet_s_way_no_farther_than_it_may() {
        let [(_, start, axes), (_, end, _), _] = control_points(Vec3::new(0.0, 0.0, 10.0), Vec3::new(0.0, 1000.0, 10.0), 350.0, true, 0.0);
        assert_eq!((start, end), ([0.0, 0.0, 10.0], [0.0, 350.0, 10.0]));
        assert_eq!(axes, [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
    }
}
