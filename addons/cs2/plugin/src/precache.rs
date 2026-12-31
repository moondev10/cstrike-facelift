//! What the CS2 layer loads ahead of the frame that shows it, and when: the one list of it.
//! Everything else loads where a frame first needs it — asked of the loading thread there,
//! and drawn from the frame it is ready in (`cs2-models`' loader; a frame's own request goes
//! before anything asked here).
//!
//! - **The game starts** (the menu shows): both teams' agents, the arms, and what a player
//!   spawns with, in the hands and in the world ([`Precache::start`]).
//! - **The first level loads**: the grenades' bursts, the bomb's explosion, the hits' blood,
//!   every surface's bullet impacts, the electric sparks, what the steps throw up, the icons
//!   over the players and every gun's muzzle flashes, tracers and shell casings — their
//!   systems, textures, debris and programs. Seconds of loading, so not at the game's start; a
//!   gun another player fires gives no warning, so every gun's ([`Precache::level`]).
//! - **Every level loads**: what those systems throw onto a world, read into the level's.
//! - **A level with hostages loads**: CS2's hostage, in as many looks as it has hostages
//!   and the light where they stand ([`Precache::hostages`]).
//! - **The local player gets a weapon**: its view model with its clips, before the frame
//!   that first draws it ([`Precache::held`]).
//!
//! The parts load what they are told to ([`Layer::precache`], [`Effects::precache`]); what
//! and when is said here alone.

use cs_plugin::Host;
use cs2_effects::Effects;
use cs2_items::{loadout, weapons};
use cs2_level::Scene;
use cs2_models::{Ahead, HOSTAGE_LOOKS, Layer};
use gs_assets::MapAssets;

use crate::switches::HOSTAGES;

/// What a player spawns with, by team: the knife, the team's pistol, the Terrorists' bomb.
const SPAWN: [&[&str]; 2] = [&[weapons::KNIFE, "v_glock18.mdl", "v_c4.mdl"], &[weapons::KNIFE, "v_usp.mdl"]];
/// How high over its feet a 1.6 hostage's root bone stands (`hostage.mdl`, `scientist.mdl`), where
/// it takes its light.
const HOSTAGE_ROOT: f32 = 36.8;
/// How long a system is run ahead to load what it draws: a grenade's burst with its debris (the
/// bomb's too), a hit's blood with what its trails throw on the ground, a gun's muzzle flash
/// (over in a third of a second, its smoke in half).
const GRENADE_RUN: f32 = 2.0;
const BLOOD_RUN: f32 = 1.5;
const FLASH_RUN: f32 = 0.5;
/// A bullet's impact: its chips and dust show from its start.
const IMPACT_RUN: f32 = 0.5;

/// A standing player's eyes over their origin.
const EYES_OVER: f32 = 17.0;

/// What has been loaded ahead so far.
#[derive(Default)]
pub(crate) struct Precache {
    /// The effects are loaded (at the first level).
    effects: bool,
    /// The local player's team and weapons as last seen.
    held: Option<(usize, u32)>,
}

impl Precache {
    /// The game starts: both teams' agents when the players are to be drawn as them (`agents`),
    /// else the local player's own once in a team ([`Precache::held`]); the local player's arms
    /// and spawn weapons on either team; then the other players' arms and everyone's spawn weapons
    /// in the world.
    pub(crate) fn start(layer: &mut Layer, agents: bool) {
        const TEAMS: [usize; 2] = [loadout::T, loadout::CT];
        let mut models: Vec<Ahead> = if agents { TEAMS.map(Ahead::Agent).to_vec() } else { Vec::new() };
        for team in TEAMS {
            models.push(Ahead::Arms { team, own: true });
            models.extend(SPAWN[team].iter().map(|model| Ahead::ViewModel { team, model }));
        }
        for team in TEAMS {
            models.push(Ahead::Arms { team, own: false });
            for own in [true, false] {
                models.extend(SPAWN[team].iter().map(|model| Ahead::World { team, own, model }));
            }
        }
        // (A weapon on the ground is drawn as another CT's: the first dropped are the dead's.)
        models.extend(SPAWN[loadout::T].iter().map(|model| Ahead::World { team: loadout::CT, own: false, model }));
        layer.precache(&models);
    }

    /// A level loaded, `world` its CS2 scene: at the first, the grenades' and the guns'
    /// effects; at each, what they throw onto a world.
    pub(crate) fn level(&mut self, host: &Host, layer: &mut Layer, effects: &mut Effects, world: Option<&Scene>) {
        if !self.effects {
            self.effects = true;
            let began = std::time::Instant::now();
            effects.precache(host, layer, &cs2_effects::HE_EXPLOSIONS, GRENADE_RUN);
            effects.precache(host, layer, &[cs2_effects::FLASHBANG_BURST], GRENADE_RUN);
            effects.precache(host, layer, &[cs2_effects::BOMB], GRENADE_RUN);
            for spray in cs2_effects::BLOOD {
                effects.precache(host, layer, &[spray], BLOOD_RUN);
            }
            for system in cs2_effects::IMPACTS {
                effects.precache(host, layer, &[system], IMPACT_RUN);
            }
            effects.precache_tracers(host, layer);
            effects.precache_rest(host, layer);
            let (flashes, casings) = layer.all_shot_effects();
            for name in &flashes {
                effects.precache(host, layer, &[name], FLASH_RUN);
            }
            effects.precache_shells(host, layer, &casings);
            log::info!("CS2 precache: the grenades' bursts, the bomb's, the blood, the impacts, the tracers, the sparks, the steps, the icons, {} muzzle flashes and {} shell casings in {} ms", flashes.len(), casings.len(), began.elapsed().as_millis());
        }
        if let Some(world) = world {
            effects.level(host, layer, world);
        }
    }

    /// A level loaded, its entities `map`'s: `world`'s light where its players start is asked for,
    /// for it to be there when they are.
    pub(crate) fn light(map: &MapAssets, world: &Scene) {
        let starts = map.entities.iter().filter(|e| matches!(e.classname(), "info_player_start" | "info_player_deathmatch"));
        for [x, y, z] in starts.filter_map(|e| e.vec3("origin")) {
            world.model_light([x, y, z + EYES_OVER]);
        }
    }

    /// A level loaded, its entities `map`'s: the weather it has, or the settings pick, before its
    /// first drop.
    pub(crate) fn weather(host: &Host, layer: &Layer, effects: &mut Effects, map: &MapAssets) {
        let own = map.entities.iter().find_map(|e| match e.classname() {
            "env_rain" => Some(1),
            "env_snow" => Some(2),
            _ => None,
        });
        effects.precache_weather(host, layer, own.unwrap_or(0));
    }

    /// A level loaded, its entities `map`'s: CS2's hostage for the hostages it has (the game makes
    /// one of a `monster_scientist` too) and `world`'s light probes about them, while it is switched
    /// on.
    pub(crate) fn hostages(host: &Host, layer: &mut Layer, map: &MapAssets, world: Option<&Scene>) {
        layer.forget_hostages();
        if host.cvar(HOSTAGES.0) == 0.0 {
            return;
        }
        let hostages: Vec<[f32; 3]> = map.entities.iter().filter(|e| matches!(e.classname(), "hostage_entity" | "monster_scientist")).filter_map(|e| e.vec3("origin")).collect();
        let looks: Vec<Ahead> = (0..hostages.len().min(HOSTAGE_LOOKS)).map(Ahead::Hostage).collect();
        layer.precache(&looks);
        if let Some(light) = world.map(Scene::light).filter(|_| !hostages.is_empty()) {
            layer.do_ahead(move || hostages.iter().for_each(|&origin| light.bake_around(origin, HOSTAGE_ROOT)));
        }
    }

    /// The local player, on the game's team `team` (1 the Terrorists, 2 the CTs), holds
    /// `held` (the client data's weapon bits): the view models of what was just got, and in a team
    /// just joined the agent, for its legs and its shadow.
    pub(crate) fn held(&mut self, layer: &mut Layer, team: i32, held: u32) {
        let team = match team {
            1 => loadout::T,
            2 => loadout::CT,
            _ => return,
        };
        if self.held == Some((team, held)) {
            return;
        }
        let before = self.held.filter(|(t, _)| *t == team).map(|(_, bits)| bits);
        self.held = Some((team, held));
        let own = before.is_none().then_some(Ahead::Agent(team));
        let models: Vec<Ahead> = own.into_iter().chain(got(before.unwrap_or(0), held).filter_map(weapons::engine_model).map(|model| Ahead::ViewModel { team, model })).collect();
        layer.precache(&models);
    }
}

/// The weapons (`m_iId`) in the bits `held` that `had` lacks.
fn got(had: u32, held: u32) -> impl Iterator<Item = i32> {
    (0..32).filter(move |id| (held & !had) >> id & 1 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_just_got_is_asked_for() {
        let (usp, ak47, knife) = (16, 28, 29);
        let bits = |ids: &[i32]| ids.iter().fold(0u32, |b, id| b | 1 << id);
        // Spawned with the knife and the pistol, then bought a rifle: the rifle alone.
        assert_eq!(got(0, bits(&[knife, usp])).collect::<Vec<_>>(), [usp, knife]);
        assert_eq!(got(bits(&[knife, usp]), bits(&[knife, usp, ak47])).collect::<Vec<_>>(), [ak47]);
        // Dropped the pistol: nothing to load.
        assert_eq!(got(bits(&[knife, usp, ak47]), bits(&[knife, ak47])).count(), 0);
    }
}
