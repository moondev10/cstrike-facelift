//! What the CS2 layer loads ahead of the frame that shows it, and when: the one list of it.
//! Everything else loads where a frame first needs it — asked of the loading thread there,
//! and drawn from the frame it is ready in (`cs2-models`' loader; a frame's own request goes
//! before anything asked here).
//!
//! - **The game starts** (the menu shows): both teams' agents, the arms, and what a player
//!   spawns with, in the hands and in the world ([`Precache::start`]).
//! - **The first level loads**: the grenades' bursts, the bomb's explosion, the hits' blood
//!   and every gun's muzzle flashes and shell casings — their systems, textures, debris and
//!   programs. Seconds of loading, so not at the game's start; a gun another player fires
//!   gives no warning, so every gun's ([`Precache::level`]).
//! - **Every level loads**: what those systems throw onto a world, read into the level's.
//! - **The local player gets a weapon**: its view model with its clips, before the frame
//!   that first draws it ([`Precache::held`]).
//!
//! The parts load what they are told to ([`Layer::precache`], [`Effects::precache`]); what
//! and when is said here alone.

use cs_plugin::Host;
use cs2_effects::Effects;
use cs2_items::{loadout, weapons};
use cs2_level::Scene;
use cs2_models::{Ahead, Layer};

/// What a player spawns with, by team: the knife, the team's pistol, the Terrorists' bomb.
const SPAWN: [&[&str]; 2] = [&[weapons::KNIFE, "v_glock18.mdl", "v_c4.mdl"], &[weapons::KNIFE, "v_usp.mdl"]];
/// How long a system is run ahead to load what it draws: a grenade's burst with its debris (the
/// bomb's too), a hit's blood with what its trails throw on the ground, a gun's muzzle flash
/// (over in a third of a second, its smoke in half).
const GRENADE_RUN: f32 = 2.0;
const BLOOD_RUN: f32 = 1.5;
const FLASH_RUN: f32 = 0.5;

/// What has been loaded ahead so far.
#[derive(Default)]
pub(crate) struct Precache {
    /// The effects are loaded (at the first level).
    effects: bool,
    /// The local player's team and weapons as last seen.
    held: Option<(usize, u32)>,
}

impl Precache {
    /// The game starts: both teams' agents; the local player's arms and spawn weapons on
    /// either team; then the other players' arms and everyone's spawn weapons in the world.
    pub(crate) fn start(layer: &mut Layer) {
        const TEAMS: [usize; 2] = [loadout::T, loadout::CT];
        let mut models: Vec<Ahead> = TEAMS.map(Ahead::Agent).to_vec();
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
            let (flashes, casings) = layer.all_shot_effects();
            for name in &flashes {
                effects.precache(host, layer, &[name], FLASH_RUN);
            }
            effects.precache_shells(host, layer, &casings);
            log::info!("CS2 precache: the grenades' bursts, the bomb's, the blood, {} muzzle flashes and {} shell casings in {} ms", flashes.len(), casings.len(), began.elapsed().as_millis());
        }
        if let Some(world) = world {
            effects.level(host, layer, world);
        }
    }

    /// The local player, on the game's team `team` (1 the Terrorists, 2 the CTs), holds
    /// `held` (the client data's weapon bits): the view models of what was just got.
    pub(crate) fn held(&mut self, layer: &mut Layer, team: i32, held: u32) {
        let team = match team {
            1 => loadout::T,
            2 => loadout::CT,
            _ => return,
        };
        if self.held == Some((team, held)) {
            return;
        }
        let had = self.held.filter(|(t, _)| *t == team).map_or(0, |(_, bits)| bits);
        self.held = Some((team, held));
        let models: Vec<Ahead> = got(had, held).filter_map(weapons::engine_model).map(|model| Ahead::ViewModel { team, model }).collect();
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
