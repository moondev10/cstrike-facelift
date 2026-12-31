//! The kills the StatTrak™ counters count (CS2's item server counts them; here the game's own
//! `DeathMsg`): the local player's with a weapon that has a counter in their loadout, on an
//! enemy, a bot's too — none of themself, nor any while a demo plays. One on the player's own
//! team counts when the server scores it as a kill (a free-for-all's), which it tells next: the
//! `ScoreInfo` after the death has their frags up, where a teammate's death takes one off.

use cs_client::hud::MsgReader;
use cs2_items::Loadout;
use cs2_items::loadout::{CT, T};

/// What the server's messages tell of the local player's kills.
#[derive(Default)]
pub(crate) struct Kills {
    /// The last kill, one on the player's own team not scored yet: its loadout team and item,
    /// and the player's frags before it.
    unscored: Option<(usize, String, i32)>,
}

impl Kills {
    /// The loadout team ([`T`], [`CT`]) and the item whose counter goes up with the message
    /// `name`; `player` gives a player's team (`TeamInfo`: 1 T, 2 CT) and frags as they were
    /// before it, `local` is the local player's number.
    pub(crate) fn message(&mut self, name: &str, data: &[u8], local: usize, player: impl Fn(usize) -> (i32, i32), loadout: &Loadout) -> Option<(usize, String)> {
        let mut r = MsgReader::new(data);
        match name {
            "DeathMsg" => {
                let (killer, victim, _headshot) = (usize::try_from(r.byte()).ok()?, usize::try_from(r.byte()).ok()?, r.byte());
                let weapon = r.string();
                if killer != local {
                    return None;
                }
                self.unscored = None;
                if victim == local {
                    return None;
                }
                let (number, frags) = player(local);
                let team = match number {
                    1 => T,
                    2 => CT,
                    _ => return None,
                };
                let item = cs2_items::stattrak::counted(&loadout.teams[team], &weapon)?;
                if player(victim).0 == number {
                    self.unscored = Some((team, item, frags));
                    return None;
                }
                Some((team, item))
            }
            "ScoreInfo" if usize::try_from(r.byte()).is_ok_and(|p| p == local) => {
                let frags = r.short();
                self.unscored.take().filter(|&(_, _, before)| frags > before).map(|(team, item, _)| (team, item))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Players 1 and 2 are terrorists, 3 and 4 counter-terrorists, all with 5 frags.
    fn player(n: usize) -> (i32, i32) {
        (if n <= 2 { 1 } else { 2 }, 5)
    }

    fn loadout() -> Loadout {
        let mut loadout = Loadout::default();
        loadout.teams[T].stat_trak.insert("weapon_ak47".to_owned());
        loadout.teams[CT].stat_trak.insert("weapon_awp".to_owned());
        loadout
    }

    fn death(killer: u8, victim: u8, weapon: &str) -> Vec<u8> {
        [&[killer, victim, 0], weapon.as_bytes(), &[0]].concat()
    }

    #[test]
    fn the_local_player_s_kills_of_enemies_count() {
        let loadout = loadout();
        let local = |local: usize, message: &[u8]| Kills::default().message("DeathMsg", message, local, player, &loadout);
        assert_eq!(local(1, &death(1, 3, "ak47")), Some((T, "weapon_ak47".to_owned())));
        assert_eq!(local(3, &death(3, 1, "awp")), Some((CT, "weapon_awp".to_owned())));
        assert_eq!(local(1, &death(1, 1, "ak47")), None, "oneself");
        assert_eq!(local(1, &death(2, 3, "ak47")), None, "another player's kill");
        assert_eq!(local(1, &death(0, 1, "worldspawn")), None);
        assert_eq!(local(1, &death(1, 3, "awp")), None, "the other team's has the counter");
        assert_eq!(local(1, &[1]), None, "a message cut short");
    }

    #[test]
    fn a_kill_on_one_s_own_team_counts_once_it_scores() {
        let loadout = loadout();
        let score = |who: u8, frags: i16| [&[who][..], &frags.to_le_bytes(), &[0; 6]].concat();
        let mut kills = Kills::default();
        let mut told = |name: &str, data: &[u8]| kills.message(name, data, 1, player, &loadout);
        assert_eq!(told("DeathMsg", &death(1, 2, "ak47")), None, "not known yet");
        assert_eq!(told("ScoreInfo", &score(2, 5)), None, "the victim's");
        assert_eq!(told("ScoreInfo", &score(1, 6)), Some((T, "weapon_ak47".to_owned())), "a free-for-all's kill");
        assert_eq!(told("ScoreInfo", &score(1, 7)), None, "counted once");
        assert_eq!(told("DeathMsg", &death(1, 2, "ak47")), None);
        assert_eq!(told("ScoreInfo", &score(1, 4)), None, "a teammate's costs one");
        assert_eq!(told("ScoreInfo", &score(1, 6)), None, "a later score is not this one's");
    }
}
