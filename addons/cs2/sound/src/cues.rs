//! Which CS2 sound plays in place of an original one: the original's samples as the server, the
//! client's events and the movement name them, and what of CS2's stands in for each.

use cs_plugin::SoundFrom;

use crate::hits::CRY;

/// The options the sounds fall under (`cs2_snd_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Opt {
    Shots,
    Steps,
    Knife,
    Grenades,
    Bomb,
    Hits,
    Impacts,
    Ui,
    Radio,
    Weapon,
    World,
}

/// What plays in place of an original sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Cue {
    /// A gun's shot (the weapon as the original names it, `ak47`), silenced or not.
    Shot { weapon: &'static str, silenced: bool },
    /// The movement's step on a CS2 surface (`Concrete`), at `base`, the movement's volume for a
    /// step there (a quieter one is crouched; a loud one a jump or a landing).
    Step { surface: &'static str, base: f32 },
    /// A hit on a player: where it struck, as CS2's events name it ([`crate::hits`]).
    Hit(&'static str),
    /// The knife's deploy, which CS2's view model plays itself for the local player.
    KnifeDeploy,
    /// The planted bomb's sample (0 to 4: `c4_beep1` to `c4_beep5`), for CS2's own beeps
    /// ([`crate::bomb`]).
    Beep(usize),
    /// One CS2 event as it is.
    Event(&'static str, Opt),
    /// Nothing: CS2 has no such sound.
    Silent(Opt),
    /// A radio command: what the sender's agent says for the concept (`Radio.CoverMe`).
    Radio(&'static str),
    /// A weapon picked up or bought, or ammunition (CS2's event for a gun's rounds is silent: only
    /// a grenade more has a sound of CS2's).
    Pickup,
    Ammo,
    /// A sniper rifle's scope in or out.
    Zoom,
    /// A door starting to move: what it is made of by the sample, where its texture does not
    /// tell; and one arriving, of any kind.
    Door(Door),
    DoorStop,
}

/// The doors CS2 has sounds for: its wooden ones (`Door.wood_*`) and its metal ones
/// (`Door.de_nuke_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Door {
    Wood,
    Metal,
}

impl Door {
    /// By the texture type of the door's surface: wood, or metal, a vent, a grate.
    pub(crate) fn of(texture_type: Option<u8>) -> Option<Door> {
        match texture_type? {
            b'W' => Some(Door::Wood),
            b'M' | b'V' | b'G' => Some(Door::Metal),
            _ => None,
        }
    }

    /// What it plays as it starts to open or to close (a metal one's handle before it opens).
    pub(crate) fn start(self, opening: bool) -> &'static [&'static str] {
        match (self, opening) {
            (Door::Wood, true) => &["Door.wood_start_open"],
            (Door::Wood, false) => &["Door.wood_start_close"],
            (Door::Metal, true) => &["Door.de_nuke_unlock_03", "Door.de_nuke_move_03"],
            (Door::Metal, false) => &["Door.de_nuke_move_03"],
        }
    }

    /// What it plays fully open or closed.
    pub(crate) fn arrive(self, closed: bool) -> &'static str {
        match (self, closed) {
            (Door::Wood, true) => "Door.wood_full_close",
            (Door::Wood, false) => "Door.wood_full_open",
            (Door::Metal, true) => "Door.de_nuke_full_close_03",
            (Door::Metal, false) => "Door.de_nuke_full_open_01",
        }
    }
}

/// The original's radio sentences (`sentences.txt`'s `MRAD_*`, as `SendAudio` names them) and
/// CS2's concept the agent speaks for each (its `scripts/talker` rules), or the announcer's
/// event (`game_sounds_cs2_classic`); the rest stay the original's.
const RADIO: &[(&str, Cue)] = &[
    ("mrad_coverme", Cue::Radio("Radio.CoverMe")),
    ("mrad_takepoint", Cue::Radio("Radio.YouTakeThePoint")),
    ("mrad_position", Cue::Radio("Radio.HoldPosition")),
    ("mrad_regroup", Cue::Radio("Radio.Regroup")),
    ("mrad_followme", Cue::Radio("Radio.FollowMe")),
    ("mrad_hitassist", Cue::Radio("radio.takingfire")),
    ("mrad_gogogo", Cue::Radio("Radio.GoGoGo")),
    ("mrad_go", Cue::Radio("Radio.GoGoGo")),
    ("mrad_stormfront", Cue::Radio("radio.go")),
    ("mrad_fallback", Cue::Radio("Radio.TeamFallBack")),
    ("mrad_sticktog", Cue::Radio("Radio.StickTogether")),
    ("mrad_getinpos", Cue::Radio("Radio.GetInPosition")),
    ("mrad_reportin", Cue::Radio("Radio.ReportInTeam")),
    ("mrad_affirm", Cue::Radio("Radio.Affirmitive")),
    ("mrad_roger", Cue::Radio("Radio.Roger")),
    ("mrad_enemyspot", Cue::Radio("Radio.EnemySpotted")),
    ("mrad_backup", Cue::Radio("Radio.NeedBackup")),
    ("mrad_clear", Cue::Radio("Radio.SectorClear")),
    ("mrad_inpos", Cue::Radio("Radio.InPosition")),
    ("mrad_reprtingin", Cue::Radio("Radio.ReportingIn")),
    ("mrad_blow", Cue::Radio("Radio.GetOutOfThere")),
    ("mrad_getout", Cue::Radio("Radio.GetOutOfThere")),
    ("mrad_negative", Cue::Radio("Radio.Negative")),
    ("mrad_enemydown", Cue::Radio("Radio.EnemyDown")),
    ("mrad_fireinhole", Cue::Radio("Radio.FireInTheHole")),
    ("mrad_letsgo", Cue::Radio("radio.letsgo")),
    ("mrad_locknload", Cue::Radio("radio.locknload")),
    ("mrad_moveout", Cue::Radio("radio.moveout")),
    ("mrad_bombpl", Cue::Event("Event.BombPlanted", Opt::Radio)),
    ("mrad_bombdef", Cue::Event("Event.BombDefused", Opt::Radio)),
    ("mrad_ctwin", Cue::Event("Event.CTWin", Opt::Radio)),
    ("mrad_terwin", Cue::Event("Event.TERWin", Opt::Radio)),
    ("mrad_rounddraw", Cue::Event("Event.RoundDraw", Opt::Radio)),
    ("mrad_rescued", Cue::Event("Event.HostageRescued", Opt::Radio)),
];

/// The original's shots: a sample's prefix, the weapon and whether it is the silenced shot
/// (more specific prefixes first).
const SHOTS: &[(&str, &str, bool)] = &[
    ("weapons/ak47-", "ak47", false),
    ("weapons/aug-", "aug", false),
    ("weapons/awp", "awp", false),
    ("weapons/deagle-", "deagle", false),
    ("weapons/elite_fire", "elite", false),
    ("weapons/famas-", "famas", false),
    ("weapons/fiveseven-", "fiveseven", false),
    ("weapons/g3sg1-", "g3sg1", false),
    ("weapons/galil-", "galil", false),
    ("weapons/glock18-", "glock18", false),
    ("weapons/m249-", "m249", false),
    ("weapons/m3-", "m3", false),
    ("weapons/m4a1_unsil-", "m4a1", false),
    ("weapons/m4a1-", "m4a1", true),
    ("weapons/mac10-", "mac10", false),
    ("weapons/mp5-", "mp5navy", false),
    ("weapons/p228-", "p228", false),
    ("weapons/p90-", "p90", false),
    ("weapons/scout_fire-", "scout", false),
    ("weapons/sg550-", "sg550", false),
    ("weapons/sg552-", "sg552", false),
    ("weapons/tmp-", "tmp", false),
    ("weapons/ump45-", "ump45", false),
    ("weapons/usp_unsil-", "usp", false),
    ("weapons/usp", "usp", true),
    ("weapons/xm1014-", "xm1014", false),
];

/// The movement's step samples (`PM_PlayStepSound`): the prefix, the CS2 surface and the
/// volume of a standing step there (`PM_UpdateStepSound`).
const STEPS: &[(&str, &str, f32)] = &[
    ("player/pl_step", "Concrete", 0.5),
    ("player/pl_metal", "SolidMetal", 0.5),
    ("player/pl_dirt", "Dirt", 0.55),
    ("player/pl_duct", "MetalVent", 0.7),
    ("player/pl_grate", "MetalGrate", 0.5),
    ("player/pl_tile", "Tile", 0.5),
    ("player/pl_slosh", "Water", 0.5),
    ("player/pl_snow", "Snow", 0.5),
    ("player/pl_ladder", "Ladder", 0.35),
    ("player/pl_wade", "wade", 0.65),
];

/// The client's bullet impacts (`EV_HLDM_PlayTextureSound`, ricochets): the prefix and the CS2
/// surface's impact. The steps' samples are among them, played on no entity.
const IMPACTS: &[(&str, &str)] = &[
    ("player/pl_step", "Concrete.BulletImpact"),
    ("player/pl_metal", "SolidMetal.BulletImpact"),
    ("player/pl_dirt", "Dirt.BulletImpact"),
    ("player/pl_duct", "SolidMetal.BulletImpact"),
    ("player/pl_grate", "MetalGrate.BulletImpact"),
    ("player/pl_tile", "Tile.BulletImpact"),
    ("player/pl_slosh", "Water.BulletImpact"),
    ("player/pl_snow", "Snow.BulletImpact"),
    ("debris/wood", "Wood.BulletImpact"),
    ("debris/glass", "Glass.BulletImpact"),
    ("debris/concrete", "Concrete.BulletImpact"),
    ("debris/metal", "SolidMetal.BulletImpact"),
    ("weapons/bullet_hit", "Flesh.BulletImpact"),
    ("weapons/ric_conc", "Concrete.BulletImpact"),
    ("weapons/ric_metal", "SolidMetal.BulletImpact"),
    ("weapons/ric", "Default.BulletImpact"),
];

/// Everything else: a sample's prefix, the CS2 event and its option.
const EVENTS: &[(&str, &str, Opt)] = &[
    ("weapons/dryfire_pistol", "Default.ClipEmpty_Pistol", Opt::Shots),
    ("weapons/dryfire_rifle", "Default.ClipEmpty_Rifle", Opt::Shots),
    ("weapons/knife_slash", "Weapon_Knife.Slash", Opt::Knife),
    ("weapons/knife_hitwall", "Weapon_Knife.HitWall", Opt::Knife),
    ("weapons/knife_hit", "Weapon_Knife.Hit", Opt::Knife),
    ("weapons/knife_stab", "Weapon_Knife.Stab", Opt::Knife),
    ("weapons/he_bounce", "HEGrenade.Bounce", Opt::Grenades),
    ("weapons/grenade_hit", "Flashbang.Bounce", Opt::Grenades),
    ("weapons/flashbang-", "Flashbang.Explode", Opt::Grenades),
    ("weapons/sg_explode", "BaseSmokeEffect.Sound", Opt::Grenades),
    ("weapons/explode", "BaseGrenade.Explode", Opt::Grenades),
    ("weapons/c4_plant", "c4.plant", Opt::Bomb),
    ("weapons/c4_disarmed", "c4.disarmfinish", Opt::Bomb),
    ("weapons/c4_disarm", "c4.disarmstart", Opt::Bomb),
    ("weapons/c4_explode", "c4.explode", Opt::Bomb),
    ("player/die", CRY, Opt::Hits),
    ("player/death", CRY, Opt::Hits),
    ("player/pl_fallpain", "Player.DamageFall", Opt::Hits),
    ("player/pl_shell", "Bounce.Shell", Opt::Impacts),
    ("weapons/sshell", "Bounce.ShotgunShell", Opt::Impacts),
];

/// The game's own samples of one name and its numbers (`debris/bustglass1`–`3`), whole: a
/// server's or a map's own sample, named much like them, stays. What a player picks up and what
/// the level has: each as CS2's server plays it for the like (`CItemKevlar`'s and the defuse
/// kit's `Player.PickupWeapon`; `CBreakable::Die`'s by the material). The machinery's, the
/// trains' and the lifts' have none.
const STOCK: &[(&str, Cue)] = &[
    ("items/gunpickup", Cue::Pickup),
    ("items/9mmclip", Cue::Ammo),
    ("items/ammopickup", Cue::Event("Player.PickupWeapon", Opt::Weapon)),
    ("items/kevlar", Cue::Event("Player.PickupWeapon", Opt::Weapon)),
    ("weapons/zoom", Cue::Zoom),
    ("debris/bustglass", Cue::Event("Breakable.Glass", Opt::World)),
    ("debris/bustcrate", Cue::Event("Breakable.Crate", Opt::World)),
    ("debris/bustmetal", Cue::Event("Breakable.Metal", Opt::World)),
    ("debris/bustflesh", Cue::Event("Breakable.Flesh", Opt::World)),
    ("debris/bustconcrete", Cue::Event("Breakable.Concrete", Opt::World)),
    ("debris/bustceiling", Cue::Event("Breakable.Ceiling", Opt::World)),
    ("buttons/latchlocked", Cue::Event("DoorHandles.Locked1", Opt::World)),
    ("buttons/spark", Cue::Event("Breakable.Spark", Opt::World)),
    ("hostage/hos", Cue::Event("Hostage.StartFollowCT", Opt::World)),
];

/// Hits on what breaks, as the server plays them on it (`CBreakable::DamageSound`; the same
/// samples from client code are bullets' impacts).
const DAMAGE: &[(&str, &str)] = &[
    ("debris/glass", "Breakable.MatGlass"),
    ("debris/wood", "Breakable.MatWood"),
    ("debris/metal", "Breakable.MatMetal"),
    ("debris/concrete", "Breakable.MatConcrete"),
];

/// The two buttons whose samples CS2 still has.
const BUTTONS: &[(&str, u32, &str)] = &[("buttons/button", 8, "Buttons.snd8"), ("buttons/button", 9, "Buttons.snd9")];

/// A numbered sample's name and number (`doors/doormove10.wav`: `doors/doormove`, 10; 0 without
/// one).
fn numbered(sample: &str) -> Option<(&str, u32)> {
    let stem = sample.strip_suffix(".wav")?;
    let name = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = &stem[name.len()..];
    Some((name, if number.is_empty() { 0 } else { number.parse().ok()? }))
}

/// What a door's sample says of it: the squeaky ones (`doormove9`, `10`) hang on hinges, as
/// wooden doors do, and the snappy one (`doormove8`) is metal [the samples' names in the game's
/// `.fgd`; INFERENCE: squeaky for wood]. The rest (hydraulics, chains, lifts: seconds long, two
/// of them looped) are machinery CS2 has no like of, whatever its texture. A stop is a door's
/// when its start was.
fn door(name: &str, number: u32) -> Option<Cue> {
    match (name, number) {
        ("doors/doormove", 8) => Some(Cue::Door(Door::Metal)),
        ("doors/doormove", 9 | 10) => Some(Cue::Door(Door::Wood)),
        ("doors/doorstop", 1..=8) => Some(Cue::DoorStop),
        _ => None,
    }
}

/// The stock samples that stand for one CS2 sound by their whole name.
fn stock(sample: &str, from: SoundFrom) -> Option<Cue> {
    let (name, number) = numbered(sample)?;
    if let Some(&(_, cue)) = STOCK.iter().find(|(n, _)| *n == name) {
        return Some(cue);
    }
    if from == SoundFrom::Server
        && let Some(&(_, event)) = DAMAGE.iter().find(|(n, _)| *n == name)
    {
        return Some(Cue::Event(event, Opt::World));
    }
    if let Some(&(_, _, event)) = BUTTONS.iter().find(|(n, k, _)| (*n, *k) == (name, number)) {
        return Some(Cue::Event(event, Opt::World));
    }
    door(name, number)
}

/// Hits on players (`bhit_*`, `headshot*`): what they struck.
pub(crate) const HITS: &[(&str, &str)] = &[
    ("player/bhit_flesh", "Body"),
    ("player/bhit_kevlar", "BodyArmor"),
    ("player/bhit_helmet", "HeadShotArmor"),
    ("player/headshot", "HeadShot"),
];

/// The weapon menu's sounds (`CHudAmmo`: open, move, pick, close), which CS2's weapon
/// selection does without.
const WEAPON_MENU: &str = "common/wpn_";

/// What stands in for `sample` (any case) started `from` on `entity`: a step's sample on no
/// entity from client code is a bullet's impact.
pub(crate) fn classify(sample: &str, from: SoundFrom, entity: i32) -> Option<Cue> {
    let s = sample.to_ascii_lowercase();
    let s = s.trim_start_matches(['*', '#', '!']);
    let has = |prefix: &str| s.starts_with(prefix);
    if from == SoundFrom::Hud && has(WEAPON_MENU) {
        return Some(Cue::Silent(Opt::Ui));
    }
    // A radio sentence as `SendAudio` plays it (`!MRAD_GO`).
    if from == SoundFrom::Hud
        && sample.starts_with('!')
        && let Some(&(_, cue)) = RADIO.iter().find(|(name, _)| *name == s)
    {
        return Some(cue);
    }
    if from == SoundFrom::Client && entity <= 0
        && let Some((_, e)) = IMPACTS.iter().find(|(p, _)| has(p))
    {
        return Some(Cue::Event(e, Opt::Impacts));
    }
    if let Some(&(_, weapon, silenced)) = SHOTS.iter().find(|(p, _, _)| has(p)) {
        return Some(Cue::Shot { weapon, silenced });
    }
    if let Some(&(_, surface, base)) = STEPS.iter().find(|(p, _, _)| has(p)) {
        return Some(Cue::Step { surface, base });
    }
    if let Some(&(_, e)) = HITS.iter().find(|(p, _)| has(p)) {
        return Some(Cue::Hit(e));
    }
    if has("weapons/knife_deploy") {
        return Some(Cue::KnifeDeploy);
    }
    if let Some(cue) = stock(s, from) {
        return Some(cue);
    }
    if let Some(n) = s.strip_prefix("weapons/c4_beep") {
        return n.bytes().next().filter(|c| (b'1'..=b'5').contains(c)).map(|c| Cue::Beep(usize::from(c - b'1')));
    }
    EVENTS.iter().find(|(p, _, _)| has(p)).map(|&(_, e, opt)| Cue::Event(e, opt))
}

/// The weapons whose shots CS2's stand in for, as the original names them.
pub(crate) fn shot_weapons() -> impl Iterator<Item = &'static str> {
    SHOTS.iter().map(|&(_, w, _)| w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples() {
        let c = |s: &str| classify(s, SoundFrom::Server, 3);
        assert_eq!(c("weapons/m4a1_unsil-1.wav"), Some(Cue::Shot { weapon: "m4a1", silenced: false }));
        assert_eq!(c("weapons/m4a1-1.wav"), Some(Cue::Shot { weapon: "m4a1", silenced: true }));
        assert_eq!(c("weapons/usp_unsil-1.wav"), Some(Cue::Shot { weapon: "usp", silenced: false }));
        assert_eq!(c("weapons/USP2.wav"), Some(Cue::Shot { weapon: "usp", silenced: true }));
        assert_eq!(c("player/pl_tile5.wav"), Some(Cue::Step { surface: "Tile", base: 0.5 }));
        assert_eq!(c("weapons/knife_hitwall1.wav"), Some(Cue::Event("Weapon_Knife.HitWall", Opt::Knife)));
        assert_eq!(c("weapons/knife_hit3.wav"), Some(Cue::Event("Weapon_Knife.Hit", Opt::Knife)));
        assert_eq!(c("weapons/c4_beep1.wav"), Some(Cue::Beep(0)));
        assert_eq!(c("weapons/c4_beep5.wav"), Some(Cue::Beep(4)));
        assert_eq!(c("weapons/c4_beep_custom.wav"), None, "a server's own sample");
        assert_eq!(c("weapons/c4_disarmed.wav"), Some(Cue::Event("c4.disarmfinish", Opt::Bomb)));
        assert_eq!(c("weapons/c4_disarm.wav"), Some(Cue::Event("c4.disarmstart", Opt::Bomb)));
        assert_eq!(c("player/headshot2.wav"), Some(Cue::Hit("HeadShot")));
        assert_eq!(c("radio/go.wav"), None);
        let hud = |s: &str| classify(s, SoundFrom::Hud, 1);
        assert_eq!(hud("!MRAD_COVERME"), Some(Cue::Radio("Radio.CoverMe")));
        assert_eq!(hud("!MRAD_terwin"), Some(Cue::Event("Event.TERWin", Opt::Radio)));
        assert_eq!(hud("!MRAD_VIP"), None, "no CS2 stand-in: the original's");
        assert_eq!(c("!MRAD_COVERME"), None, "only as the HUD plays it");
        assert_eq!(hud("common/wpn_moveselect.wav"), Some(Cue::Silent(Opt::Ui)));
        // A texture's sound where a bullet hit (client code, no entity) against a step.
        assert_eq!(classify("player/pl_metal2.wav", SoundFrom::Client, 0), Some(Cue::Event("SolidMetal.BulletImpact", Opt::Impacts)));
        assert_eq!(classify("weapons/ric_metal-2.wav", SoundFrom::Client, 0), Some(Cue::Event("SolidMetal.BulletImpact", Opt::Impacts)));
        assert_eq!(classify("player/pl_metal2.wav", SoundFrom::Movement, 1), Some(Cue::Step { surface: "SolidMetal", base: 0.5 }));
        assert_eq!(c("weapons/ric_metal-2.wav"), None);
    }

    #[test]
    fn what_is_picked_up_and_what_the_level_has() {
        let c = |s: &str| classify(s, SoundFrom::Server, 40);
        assert_eq!(c("items/gunpickup2.wav"), Some(Cue::Pickup));
        assert_eq!(c("items/9mmclip1.wav"), Some(Cue::Ammo));
        assert_eq!(c("items/kevlar.wav"), Some(Cue::Event("Player.PickupWeapon", Opt::Weapon)));
        assert_eq!(c("weapons/zoom.wav"), Some(Cue::Zoom));
        assert_eq!(c("debris/bustglass2.wav"), Some(Cue::Event("Breakable.Glass", Opt::World)));
        assert_eq!(c("debris/glass2.wav"), Some(Cue::Event("Breakable.MatGlass", Opt::World)), "a hit on what breaks");
        assert_eq!(classify("debris/glass2.wav", SoundFrom::Client, 0), Some(Cue::Event("Glass.BulletImpact", Opt::Impacts)), "a bullet's own impact");
        assert_eq!(c("hostage/hos3.wav"), Some(Cue::Event("Hostage.StartFollowCT", Opt::World)));
        assert_eq!(c("buttons/button9.wav"), Some(Cue::Event("Buttons.snd9", Opt::World)));
        assert_eq!(c("buttons/button3.wav"), None, "no such button in CS2");
        assert_eq!(c("doors/doormove10.wav"), Some(Cue::Door(Door::Wood)));
        assert_eq!(c("doors/doormove8.wav"), Some(Cue::Door(Door::Metal)));
        assert_eq!(c("doors/doormove7.wav"), None, "a lift's");
        assert_eq!(c("doors/doorstop8.wav"), Some(Cue::DoorStop));
        // A map's or a server's own, however alike the name, and what CS2 has nothing for.
        for own in ["de_custom/doormove1.wav", "doors/doormove_big1.wav", "doors/doormove11.wav", "items/kevlar_gold.wav", "weapons/zoom_v2.wav", "debris/bustglass_long.wav", "hostage/hostile1.wav", "plats/elevmove1.wav", "doors/aliendoor3.wav"] {
            assert_eq!(c(own), None, "{own}");
        }
    }
}
