//! CS2's models in the world, in place of the engine's: the teams' agents on the players
//! (and, of the player the view looks out of, the legs and the shadow), CS2's weapons in the
//! players' hands, on the ground and in flight, CS2's hostage on the hostages (`cs2-models`), each
//! lit by the CS2 world where it is, or by the engine's light.

use std::sync::Arc;

use cs_plugin::{Host, RenderFrame, TintMaterial};
use cs2_render::models::{TintKind, TintLook};
use gs_render::LayerDraw;

use crate::Cs2;
use crate::switches::{GLOW_TEAMMATES, HOSTAGES, LEGS, OWN_SHADOW, PLAYER_MODELS, WORLD, WORLD_WEAPONS};

/// The teams' glow colours (T, CT; sRGB, how much they cover) [INFERENCE: CS:GO's teammate
/// glow colours, which CS2's spectator glow keeps].
const GLOW_COLORS: [[f32; 4]; 2] = [[0.878, 0.686, 0.337, 0.8], [0.447, 0.607, 0.866, 0.8]];

/// `c` (sRGB) as linear light.
fn linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

impl Cs2 {
    /// The teams' agents in place of the player models no plugin took yet, when switched on;
    /// and of the player the view looks out of, their legs ([`LEGS`]) and their shadow
    /// ([`OWN_SHADOW`]). Gives the glows around them, which CS2 draws after everything in the
    /// world.
    pub(crate) fn player_models(&mut self, host: &Host, frame: &mut RenderFrame) -> Option<Arc<dyn LayerDraw>> {
        let (agents, legs, own_shadow) = (host.cvar(PLAYER_MODELS.0) != 0.0, host.cvar(LEGS.0) != 0.0, self.own_shadow(host));
        if !(agents || legs || own_shadow) || frame.players.is_empty() {
            return None;
        }
        let layer = self.layer.as_mut()?;
        let scene = self.world.as_ref().filter(|_| host.cvar(WORLD.0) != 0.0);
        // Each in the CS2 world's light where its root bone is, else the engine's.
        let light = |m: &cs_plugin::PlayerModel| match (scene, m.bones.first()) {
            (Some(w), Some(b)) => w.model_light([b[0][3], b[1][3], b[2][3]]),
            _ => cs2_goldsrc::model_light(&m.light),
        };
        // The local player's teammates glow, switched on, in their team's colour.
        let teammates = self.local_team.filter(|t| matches!(t, 1 | 2) && host.cvar(GLOW_TEAMMATES.0) != 0.0);
        let glow = |m: &cs_plugin::PlayerModel| {
            let [r, g, b, a] = GLOW_COLORS[usize::from(m.team == 2)];
            (teammates == Some(m.team) && !m.unseen && m.player != frame.local_player).then(|| [linear(r), linear(g), linear(b), a])
        };
        // A player another plugin had drawn in one colour: the agent in it, the colour as the
        // frame's light the post-processing shows as it.
        let levels = std::cell::LazyCell::new(|| self.post.as_ref().map(|p| p.post.display_levels()));
        let tint = |i: usize| {
            frame.player_tint(i).map(|t| TintLook {
                color: t.color.map(|c| levels.as_ref().map_or(c, |l| l[(c.clamp(0.0, 1.0) * 255.0).round() as usize])),
                kind: match t.material {
                    TintMaterial::Lit => TintKind::Lit,
                    TintMaterial::Flat => TintKind::Flat,
                    TintMaterial::Glow => TintKind::Glow,
                    TintMaterial::Shell => TintKind::Shell,
                },
            })
        };
        // (Without the agents the own body alone is drawn: no light is worked out for the others.)
        let models: Vec<cs2_models::PlayerModel> = frame
            .players
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let light = if agents || m.unseen { light(m) } else { cs2_goldsrc::model_light(&m.light) };
                cs2_models::PlayerModel { team: m.team, model: m.model, bones: m.bones, light, unseen: m.unseen, opacity: m.opacity, glow: glow(m), tint: tint(i) }
            })
            .collect();
        let f = cs2_models::PlayersFrame { view: frame.view, width: frame.width, height: frame.height, models: &models, agents, legs, own_shadow };
        let mut taken: Vec<bool> = (0..frame.players.len()).map(|i| frame.player_taken(i)).collect();
        let before = taken.clone();
        let draws = layer.players(host.device, &f, &mut taken);
        for (i, _) in taken.iter().zip(&before).enumerate().filter(|(_, (now, was))| **now && !**was) {
            frame.take_player(i);
        }
        for (stage, draw) in draws.models {
            frame.draw(stage, draw);
        }
        draws.glow
    }

    /// CS2's hostages in place of the engine's no plugin took yet, when switched on.
    pub(crate) fn hostages(&mut self, host: &Host, frame: &mut RenderFrame) {
        if host.cvar(HOSTAGES.0) == 0.0 || frame.props.iter().all(|m| m.hostage.is_none()) {
            return;
        }
        let Some(layer) = self.layer.as_mut() else { return };
        let scene = self.world.as_ref().filter(|_| host.cvar(WORLD.0) != 0.0);
        // Each in the CS2 world's light where its root bone is, else the engine's.
        let light = |m: &cs_plugin::StudioProp| match (scene, m.bones.first()) {
            (Some(w), Some(b)) => w.model_light([b[0][3], b[1][3], b[2][3]]),
            _ => cs2_goldsrc::model_light(&m.light),
        };
        let (places, models): (Vec<usize>, Vec<cs2_models::HostageModel>) = frame
            .props
            .iter()
            .enumerate()
            .filter(|&(i, _)| !frame.prop_taken(i))
            .filter_map(|(i, m)| Some((i, cs2_models::HostageModel { entity: m.hostage?, model: m.model, bones: m.bones, light: light(m), opacity: m.opacity })))
            .unzip();
        let f = cs2_models::HostagesFrame { view: frame.view, width: frame.width, height: frame.height, models: &models };
        let mut taken = vec![false; models.len()];
        let draws = layer.hostages(host.device, &f, &mut taken);
        for (&i, _) in places.iter().zip(&taken).filter(|(_, taken)| **taken) {
            frame.take_prop(i);
        }
        for (stage, draw) in draws {
            frame.draw(stage, draw);
        }
    }

    /// The shadow of the player the view looks out of is cast: switched on, into the CS2
    /// world's shadow maps (the engine's world has none).
    pub(crate) fn own_shadow(&self, host: &Host) -> bool {
        host.cvar(OWN_SHADOW.0) != 0.0 && host.cvar(WORLD.0) != 0.0 && self.world.is_some()
    }

    /// CS2's weapons in place of the engine's models of them no plugin took yet (the guns in
    /// the players' hands, those on the ground, the grenades in flight, the bomb), when
    /// switched on.
    pub(crate) fn world_weapons(&mut self, host: &Host, frame: &mut RenderFrame) {
        let (seen, own_shadow) = (host.cvar(WORLD_WEAPONS.0) != 0.0, self.own_shadow(host));
        if !(seen || own_shadow) || frame.props.is_empty() {
            return;
        }
        let Some(layer) = self.layer.as_mut() else { return };
        let scene = self.world.as_ref().filter(|_| host.cvar(WORLD.0) != 0.0);
        // Each in the CS2 world's light where its first bone is, else the engine's.
        let light = |m: &cs_plugin::StudioProp| match (scene, m.bones.first()) {
            (Some(w), Some(b)) => w.model_light([b[0][3], b[1][3], b[2][3]]),
            _ => cs2_goldsrc::model_light(&m.light),
        };
        let models: Vec<cs2_models::WorldModel> = frame
            .props
            .iter()
            .map(|m| {
                let holder = m.held_by.and_then(|player| frame.players.iter().find(|p| p.player == player));
                let holder = holder.map(|p| cs2_models::Holder { team: p.team, own: p.player == frame.local_player });
                // (A hostage is no weapon.)
                let light = if m.hostage.is_none() { light(m) } else { cs2_goldsrc::model_light(&m.light) };
                cs2_models::WorldModel { model: m.model, bones: m.bones, light, holder, unseen: m.unseen, opacity: m.opacity }
            })
            .collect();
        let f = cs2_models::WorldFrame { view: frame.view, width: frame.width, height: frame.height, models: &models, seen, own_shadow, time: frame.time };
        let mut taken: Vec<bool> = (0..frame.props.len()).map(|i| frame.prop_taken(i)).collect();
        let before = taken.clone();
        let draws = layer.world_weapons(host.device, &f, &mut taken);
        for (i, _) in taken.iter().zip(&before).enumerate().filter(|(_, (now, was))| **now && !**was) {
            frame.take_prop(i);
        }
        for (stage, draw) in draws {
            frame.draw(stage, draw);
        }
    }
}
