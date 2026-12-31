//! The level drawn the CS2 way: the 1.6 map as a CS2 scene (`cs2-level`) in place of
//! the engine's world, the bullets' impacts as CS2's decals on it, and CS2's post-processing of
//! the CS2 layers' frame, with its sniper scope and its flashbang blinding.

use std::sync::Arc;

use cs_plugin::{Host, RenderFrame, Stage};

use crate::Cs2;
use crate::switches::{COLOURS, SCOPE_LINE_WIDTH, SCOPE_SHOW_INACCURACY, SKY};

/// The field of view of the sniper rifles' first zoom (1.6's `SecondaryAttack`: 40, then 10
/// or 15): under it the rifle is at its second.
const FIRST_ZOOM: f32 = 40.0;

/// The CS2 decal group (`scripts/decalgroups.vdata`) of a bullet's impact on a surface of 1.6
/// texture type `t` (`materials.txt`): the `impactDecalName` of the CS2 surface property it is
/// (`scripts/surfaceproperties_impact_effects.txt`); none for flesh, liquid and snow (CS2's
/// `wet` has none; its snow decals' blend mode is not ported).
fn impact_group(t: u8) -> Option<&'static str> {
    match t {
        b'M' | b'G' => Some("Impact.Metal"),
        b'V' => Some("Impact.Vent"),
        b'D' => Some("Impact.Dirt"),
        b'T' => Some("Impact.Tile"),
        b'W' => Some("Impact.Wood"),
        b'P' => Some("Impact.Computer"),
        b'Y' => Some("Impact.Glass"),
        b'F' | b'S' | b'N' => None,
        _ => Some("Impact.Concrete"),
    }
}

impl Cs2 {
    /// CS2's post-processing of the frame's high-range light, with CS2's scope and blinding
    /// when switched on; where the CS2 world is not drawn (`lit`), its light over the
    /// engine's world.
    pub(crate) fn post_process(&mut self, host: &Host, frame: &mut RenderFrame, lit: bool) {
        if let Some(post) = &self.post {
            // (The menu's scene has a depth of field: a level's view none.)
            post.post.set_dof(None);
            // CS2's scope over the post-processed frame while the HUD would show its own, the
            // second zoom as its second level. Not CS2's: the scope shows the rifle as it is
            // standing still, never blurred nor its lines spread by the spread moving, jumping
            // or shooting adds (an injury still blurs it).
            let scope = frame.scope.filter(|_| self.scope).map(|s| {
                let scoped = cs2_render::scope::Scoped {
                    spread: s.steady,
                    steady: s.steady,
                    second_zoom: s.fov < FIRST_ZOOM,
                    fov: s.fov,
                    hurt_for: s.hurt_for,
                    line_width: host.cvar(SCOPE_LINE_WIDTH.0) as i32,
                    show_inaccuracy: host.cvar(SCOPE_SHOW_INACCURACY.0) != 0.0,
                };
                cs2_render::scope::Params::of(&scoped, frame.height)
            });
            post.post.set_scope(scope);
            // CS2's blinding in the white fade's place: grabbed anew as a flash begins.
            let flash = frame.flash.filter(|_| self.grenades);
            let began = flash.is_some_and(|f| self.flash_age.is_none_or(|age| f.age < age));
            self.flash_age = flash.map(|f| f.age);
            post.post.set_flash(flash.map(|f| cs2_render::flash::Params::of(&cs2_render::flash::Flashed { age: f.age, length: f.length, max_alpha: f.max_alpha, alpha: f.alpha }, began)));
            // The player's colours of the CS2 world; CS2's over the engine's.
            post.post.set_grade(if lit { crate::switches::grade(host.cvars.string(COLOURS.0)) } else { cs2_render::post::Grade::NONE });
            // The night vision's light brightens the frame: the exposure must not take it back.
            post.post.hold_exposure(frame.night_vision);
            // The player's share of the screen the world is drawn at.
            post.post.set_render_scale(crate::switches::render_scale(host.cvars.string(crate::switches::RENDER_SCALE.0)));
            frame.draw_in_high_range(Arc::clone(post) as Arc<dyn gs_render::HdrResolve>);
            if !lit {
                frame.draw(Stage::World, cs2_goldsrc::layer(post.post.without_volume()));
            }
        }
    }

    /// The level's CS2 scene in place of the engine's world and its lit brush entities
    /// ([`cs2_level::draws_brush`]; the engine keeps the unlit ones), when switched on (`lit`),
    /// with the frame's impacts as CS2's decals.
    pub(crate) fn draw_world(&mut self, host: &Host, frame: &mut RenderFrame, lit: bool) {
        self.world_drawn = lit;
        if let Some(world) = self.world.as_mut() {
            world.set_solids(frame.physents);
        }
        if let Some(world) = self.world.as_mut().filter(|_| lit) {
            world.set_sky(host.device, host.queue, host.cvars.string(SKY.0));
            world.set_light_styles(&frame.view.light_styles);
            world.set_dynamic_lights(frame.dlights);
            if frame.happened.decals_removed {
                world.clear_decals();
            }
            // The local player's origin the decals' distance scale is measured from (the pawn's
            // GetAbsOrigin, sub_1802199A0); none without one in play.
            let player = frame.view_model().map(|v| v.motion.origin);
            for impact in &frame.happened.impacts {
                let Some(group) = impact_group(impact.texture_type) else { continue };
                // The decal's random stream seeded by where it lands [INFERENCE: CS2's caller
                // seeds it per impact].
                let seed = (impact.origin[0].to_bits() ^ impact.origin[1].to_bits().rotate_left(11) ^ impact.origin[2].to_bits().rotate_left(22)) as i32;
                world.place_decal(group, impact.origin, impact.normal, seed, frame.realtime, player);
            }
            let draws = world.draws(frame.view, (frame.width, frame.height), frame.realtime, frame.brushes);
            frame.take_world();
            for i in 0..frame.brushes.len() {
                if frame.brushes.get(i).is_some_and(cs2_level::draws_brush) {
                    frame.take_brush(i);
                }
            }
            frame.draw(Stage::World, draws.surfaces);
            frame.draw(Stage::World, draws.decals);
            frame.draw(Stage::Opaque, draws.blended);
        }
    }
}
