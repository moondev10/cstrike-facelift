//! The game side of the view model's animation graph: what CS2's weapon code sets on the graph
//! (its control parameters) from what the game's weapon code starts ([`WeaponAction`]), the
//! HUD's ammo and the player's inspect and reload keys, and how it reads the graph's events back
//! (an action's `WPN_ACTION_COMPLETE` returns the gun to its idle).
//!
//! Each of the game's actions starts its CS2 action (`action` with `action_reset` for one
//! update, so a repeated shot or swing starts over); its idles start nothing, since CS2's graph
//! goes back to its idle when an action completes.
//!
//! The inspect follows client.dll's `C_CSWeaponBase` (its weapon states `WPN_ANIMSTATE_INSPECT`
//! and `_INSPECT_OUTRO`) and `CCS2WeaponGraphController`: the look-at key, pressed or held,
//! starts an inspect when the gun may fire and is not reloading; pressed during one it does
//! nothing until the inspect reaches its outro (`WPN_INSPECT_OUTRO`) with the key up, and from
//! there starts it over (`action_reset`). Held, the inspect loops (`inspect_extra_info` =
//! `inspect_should_loop`: knives that spin keep spinning). A press the graph's
//! `WPN_BLOCK_INSPECT` holds back waits for the next update. The reload key with nothing to load
//! ends an inspect 0.3 s later unless the look-at key is down; a press before then starts it
//! over. The outro's `WPN_ACTION_COMPLETE` ends it.

use std::sync::LazyLock;

use cs2_assets::nmgraph::Id;

use cs_client::weapons::WeaponAction;

use crate::animgraph::{Params, Val};

/// The graph's action IDs.
struct Ids {
    idle: Id,
    deploy: Id,
    attack: Id,
    reload: Id,
    inspect: Id,
    silencer_attach: Id,
    silencer_detach: Id,
    c4_plant: Id,
    stage_outro: Id,
    inspect_should_loop: Id,
    none: Id,
}

static IDS: LazyLock<Ids> = LazyLock::new(|| Ids {
    idle: Id::from("action_idle"),
    deploy: Id::from("action_deploy"),
    attack: Id::from("action_attack"),
    reload: Id::from("action_reload"),
    inspect: Id::from("action_inspect"),
    silencer_attach: Id::from("action_silencer_attach"),
    silencer_detach: Id::from("action_silencer_detach"),
    c4_plant: Id::from("action_c4_plant"),
    stage_outro: Id::from("stage_outro"),
    inspect_should_loop: Id::from("inspect_should_loop"),
    none: Id::from(""),
});

/// What one of the game's weapon actions starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Start {
    /// An action (its ID), with an attack type.
    Action(Action, Option<&'static str>),
    /// The shotgun's next shell: the reload goes on.
    ReloadLoop,
    /// The shotgun's last shell: the reload plays its outro.
    ReloadOutro,
    /// Nothing (the idles, what CS2 has no counterpart for).
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Idle,
    Deploy,
    Attack,
    Reload,
    Inspect,
    SilencerAttach,
    SilencerDetach,
    C4Plant,
}

impl Action {
    fn id(self) -> &'static Id {
        let ids = &*IDS;
        match self {
            Action::Idle => &ids.idle,
            Action::Deploy => &ids.deploy,
            Action::Attack => &ids.attack,
            Action::Reload => &ids.reload,
            Action::Inspect => &ids.inspect,
            Action::SilencerAttach => &ids.silencer_attach,
            Action::SilencerDetach => &ids.silencer_detach,
            Action::C4Plant => &ids.c4_plant,
        }
    }
}

/// What one of the game's weapon actions starts. The knife's swing hits or misses as the code
/// that traced it says: not traced here (another player's view, the server's own animation),
/// it plays as a miss, whose swing follows through where a hit's stops short and springs back.
pub(crate) fn start(action: WeaponAction) -> Start {
    use WeaponAction as W;
    let attack = |kind| Start::Action(Action::Attack, Some(kind));
    match action {
        W::Idle | W::Other => Start::Nothing,
        W::Deploy => Start::Action(Action::Deploy, None),
        W::Fire => attack("attack_gun_primaryfire"),
        W::Slash { hit: Some(true) } => attack("attack_knife_lighthit"),
        W::Slash { .. } => attack("attack_knife_lightmiss"),
        W::Stab { hit: true } => attack("attack_knife_heavyhit"),
        W::Stab { hit: false } => attack("attack_knife_heavymiss"),
        W::Reload | W::ReloadStart => Start::Action(Action::Reload, None),
        W::ReloadInsert => Start::ReloadLoop,
        W::ReloadEnd => Start::ReloadOutro,
        W::SilencerOn => Start::Action(Action::SilencerAttach, None),
        W::SilencerOff => Start::Action(Action::SilencerDetach, None),
        W::PinPull => attack(GRENADE_CHARGE),
        W::Throw => attack("attack_grenade_throw"),
        W::C4Arm => Start::Action(Action::C4Plant, None),
    }
}

/// The parameters of one view model's graph and what set them.
pub(crate) struct Driver {
    params: Params,
    action: Action,
    attack: Option<&'static str>,
    outro: bool,
    reset: bool,
    /// The action that ended since the graph's last update: the graph is in its state still
    /// (it leaves it at an update that gives it the idle), so the same action started before
    /// that update starts over, like one repeated while it plays.
    ended: Option<Action>,
    /// When the game's draw for the deploy playing started (`None`: not seen yet).
    deploy_at: Option<f64>,
    /// The hand the gun is in is the left one ([`Driver::hold_in`]; `None`: not told yet).
    left_handed: Option<bool>,
    /// The silencer is on (`weapon_is_silenced`), and what it will be once the silencer change
    /// playing gets to its clip's `WPN_SILENCER_ATTACH`/`WPN_SILENCER_DETACH`, where CS2 turns it
    /// (`WPN_SHOW_SILENCER` shows it in the hand around that).
    silenced: bool,
    silenced_after: Option<bool>,
    /// The random draw behind the variation parameters.
    seed: u32,
    /// `weapon_action_speedscale`: the action playing at the pace that ends it with the
    /// engine's (1 for the others), and whether that pace holds to the action's end (else the
    /// action's own takes over at its ready moment).
    speed: f32,
    speed_through: bool,
    /// An action the engine times (a draw, a magazine's reload, a silencer change) has just
    /// started: its pace is to be matched ([`Driver::take_timed`]).
    timed: bool,
    /// `weapon_ammo_max`.
    max_clip: i32,
    /// The look-at key is down (`IN_LOOK_AT_WEAPON`).
    look_held: bool,
    /// The gun may start an inspect (CS2's `CanInspect`: ready to fire, not reloading), as of the
    /// last [`Driver::look_at`].
    can_inspect: bool,
    /// `WPN_ANIMSTATE_INSPECT_OUTRO`: the inspect got to its outro with the key up.
    inspect_outro: bool,
    /// `m_bInspectPending`: a press the graph's `WPN_BLOCK_INSPECT` held back.
    inspect_pending: bool,
    /// `m_bBlockInspectUntilNextGraphUpdate`: the last update's `WPN_BLOCK_INSPECT`.
    inspect_blocked: bool,
    /// `m_flInspectCancelCompleteTime`: when a cancelled inspect gives way to the idle.
    cancel_at: Option<f64>,
    /// An inspect started over this update: `inspect_extra_info` is cleared for it, as the
    /// graph controller's `SetInspect` does.
    loop_cleared: bool,
    /// The reload playing goes shell by shell (the shotguns').
    shell_reload: bool,
    /// The magazine's reload playing has added its ammo.
    ammo_added: bool,
    /// The HUD's ammo as of the last update.
    hud_ammo: Option<(i32, i32)>,
    /// The ammo the graph sees since a reload's `WPN_RELOAD_ADD_AMMO`, where CS2 fills the clip,
    /// until the HUD's own changes (the engine fills it at the reload's end, and the HUD hears
    /// of it a round trip later; until then the graph would show the empty gun's pose over it).
    added: Option<AddedAmmo>,
}

/// Ammo a reload added before the HUD shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AddedAmmo {
    /// The HUD's (clip, reserve) when it was added.
    hud: (i32, i32),
    /// What the graph sees meanwhile.
    shown: (i32, i32),
}

/// Seconds from the reload key to a cancelled inspect's end (`CancelInspect`'s 0.3).
const INSPECT_CANCEL: f64 = 0.3;

/// The look-at and reload keys in a frame: down, and pressed since the last frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Keys {
    pub(crate) look_held: bool,
    pub(crate) look_pressed: bool,
    pub(crate) reload_held: bool,
    pub(crate) reload_pressed: bool,
}

/// Seconds within which the game's draws are one deploy: a gun's draw arrives predicted and
/// again from the server (`draw2`, then `draw`).
const SAME_DEPLOY: f64 = 0.5;

/// A grenade's attack kinds in CS2's graph: the pin pull (its `Charge`), then held ready to
/// throw (`ReadyToThrow`).
const GRENADE_CHARGE: &str = "attack_grenade_charge";
const GRENADE_READY: &str = "attack_grenade_ready";

impl Driver {
    /// A gun just taken at `now`: its draw plays at once (the game's own may come a round trip
    /// later and is taken as this one).
    pub(crate) fn new(weapon_type: &str, category: &str, clip: i32, legacy: bool, now: f64) -> Self {
        let mut params = Params::default();
        params.id("weapon_type", &Id::from(weapon_type));
        params.id("weapon_category", &Id::from(category));
        params.set("weapon_ammo_max", Val::Float(clip as f32));
        params.set("weapon_action_speedscale", Val::Float(1.0));
        params.set("weapon_is_legacy_model", Val::Bool(legacy));
        // A grenade's throw strength (CS2's `m_flThrowStrength`): the original only throws
        // overhand, as CS2's primary throw (1; 0.33 or less is the underhand throw). Not a
        // grenade: 0.
        params.set("attack_throw_strength", Val::Float(if category == crate::weapons::GRENADE { 1.0 } else { 0.0 }));
        let mut d = Self {
            params,
            action: Action::Deploy,
            attack: None,
            outro: false,
            reset: true,
            ended: None,
            deploy_at: None,
            left_handed: None,
            silenced: true,
            silenced_after: None,
            seed: now.to_bits() as u32 | 1,
            speed: 1.0,
            speed_through: false,
            timed: true,
            max_clip: clip,
            look_held: false,
            can_inspect: false,
            inspect_outro: false,
            inspect_pending: false,
            inspect_blocked: false,
            cancel_at: None,
            loop_cleared: false,
            shell_reload: false,
            ammo_added: false,
            hud_ammo: None,
            added: None,
        };
        d.vary();
        d
    }

    /// A new random draw for the variation parameters (xorshift).
    fn vary(&mut self) {
        for id in ["deploy_variation", "idle_variation", "inspect_variation", "attack_variation"] {
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 17;
            self.seed ^= self.seed << 5;
            self.params.set(id, Val::Float((self.seed % 1000) as f32));
        }
    }

    /// Starts `action`; `action_reset` only when it starts over (a repeated shot or swing, an
    /// inspect again, or one whose end the graph has not been updated past): the graph enters
    /// another action without it.
    fn begin(&mut self, action: Action, attack: Option<&'static str>) {
        self.reset = self.action == action || self.ended.take() == Some(action);
        self.action = action;
        self.attack = attack;
        self.outro = false;
        self.speed = 1.0;
        self.speed_through = false;
        self.timed = false;
        self.inspect_outro = false;
        self.ammo_added = false;
        self.vary();
    }

    /// Back to the idle (CS2's `WPN_ANIMSTATE_IDLE`).
    fn idle(&mut self) {
        if self.action != Action::Idle {
            self.ended = Some(self.action);
        }
        self.action = Action::Idle;
        self.attack = None;
        self.outro = false;
        self.speed = 1.0;
        self.speed_through = false;
        self.inspect_outro = false;
    }

    /// The game's weapon code started `action` at `now`; `silenced`: the gun's silencer is on
    /// once that has played.
    pub(crate) fn weapon_action(&mut self, action: WeaponAction, silenced: bool, now: f64) {
        match action {
            WeaponAction::SilencerOn => self.silenced_after = Some(true),
            WeaponAction::SilencerOff => self.silenced_after = Some(false),
            // The idle the game starts at the change's end carries the new state already.
            WeaponAction::Idle | WeaponAction::Other if self.silenced_after.is_some() => {}
            _ => {
                self.silenced = silenced;
                self.silenced_after = None;
            }
        }
        log::debug!("CS2 view model: the game's {action:?} at {now:.3}: {:?}", start(action));
        match start(action) {
            // The game's draws for the deploy playing (the gun just taken: its draw plays
            // already).
            Start::Action(Action::Deploy, _) if self.action == Action::Deploy && self.deploy_at.is_none_or(|at| now - at < SAME_DEPLOY) => {
                self.deploy_at.get_or_insert(now);
            }
            Start::Action(Action::Deploy, _) => {
                self.begin(Action::Deploy, None);
                self.deploy_at = Some(now);
                self.timed = true;
            }
            Start::Action(started, attack) => {
                self.begin(started, attack);
                // A shotgun's reload goes shell by shell, each the game's own (not timed as one).
                self.shell_reload = action == WeaponAction::ReloadStart;
                self.timed = matches!(action, WeaponAction::SilencerOn | WeaponAction::SilencerOff | WeaponAction::Reload);
            }
            Start::ReloadLoop => {
                if self.action != Action::Reload {
                    self.begin(Action::Reload, None);
                }
                self.shell_reload = true;
            }
            Start::ReloadOutro => {
                if self.action != Action::Reload {
                    self.begin(Action::Reload, None);
                }
                self.shell_reload = true;
                self.outro = true;
                // The outro at its own pace: the game lets the player fire through it.
                self.speed = 1.0;
                self.speed_through = false;
            }
            Start::Nothing => {}
        }
    }

    /// The gun is in the left hand or the right one from `now` on. Changing hands as the player
    /// `asked`, CS2 holsters the gun and draws it again in the other (client.dll
    /// `sub_1808E2540`): its deploy plays, at its own pace, a shot cutting it short — the game
    /// knows nothing of it and lets the player shoot. What the game does with the gun just then
    /// plays on in the other hand: a reload, a silencer's change, a bomb's planting, a grenade
    /// held ready. Changed otherwise (the settings, a server's own `cl_righthand`), it is in the
    /// other hand at once, as in 1.6.
    pub(crate) fn hold_in(&mut self, left: bool, asked: bool, now: f64) {
        let changed = self.left_handed.replace(left).is_some_and(|was| was != left);
        let doing = matches!(self.action, Action::Reload | Action::SilencerAttach | Action::SilencerDetach | Action::C4Plant) || matches!(self.attack, Some(GRENADE_CHARGE | GRENADE_READY));
        if changed && asked && !doing {
            self.begin(Action::Deploy, None);
            self.deploy_at = Some(now);
            self.cancel_at = None;
        }
    }

    /// The keys this frame, as `C_CSWeaponBase::ItemPostFrame` reads its buttons each tick (down
    /// or pressed since the last): the reload key with nothing to load cancels an inspect unless
    /// the look-at key is down; the look-at key tries an inspect. `busy`: the gun may not fire
    /// yet (a draw, a shot). Then a cancelled inspect whose time is up gives way to the idle.
    pub(crate) fn keys(&mut self, keys: Keys, busy: bool, now: f64, ammo: Option<(i32, i32)>) {
        self.look_held = keys.look_held;
        self.can_inspect = !busy && self.action != Action::Reload;
        if keys.reload_held || keys.reload_pressed {
            let before = self.cancel_at;
            self.cancel_inspect(now, ammo);
            if keys.reload_pressed || self.cancel_at != before {
                log::debug!("CS2 reload key at {now:.3}{}: {:?}, ammo {ammo:?}, look-at key {}, cancel at {:?}", if keys.reload_pressed { "" } else { " (held)" }, self.action, if self.look_held { "down" } else { "up" }, self.cancel_at);
            }
        }
        if keys.look_held || keys.look_pressed {
            let before = (self.action, self.inspect_outro, self.cancel_at, self.inspect_blocked);
            let started = self.try_inspect();
            if keys.look_pressed || started {
                let (action, outro, cancel_at, blocked) = before;
                log::debug!(
                    "CS2 inspect key at {now:.3}{}: {action:?} (outro {outro}, cancel at {cancel_at:?}, blocked {blocked}, busy {busy}) → {:?}{}{}",
                    if keys.look_pressed { "" } else { " (held)" },
                    self.action,
                    if started && action == Action::Inspect { ", started over" } else { "" },
                    if self.inspect_pending { ", pending" } else { "" }
                );
            }
        }
        if self.action == Action::Inspect && self.cancel_at.is_some_and(|at| now >= at) {
            self.cancel_at = None;
            self.idle();
        }
    }

    /// CS2's `TryInspect`: an inspect playing (and not cancelled) goes on until its outro; a
    /// press the graph blocks waits for its next update. Whether an inspect started.
    fn try_inspect(&mut self) -> bool {
        if !self.can_inspect || (self.action == Action::Inspect && !self.inspect_outro && self.cancel_at.is_none()) {
            return false;
        }
        if self.inspect_blocked {
            self.inspect_pending = true;
            return false;
        }
        // The graph controller's `SetInspect`: an inspect already set starts over, its loop
        // flag cleared for that update.
        self.loop_cleared = self.action == Action::Inspect;
        self.begin(Action::Inspect, None);
        self.cancel_at = None;
        true
    }

    /// CS2's `CancelInspect` from the reload key with nothing to load (else the engine's reload
    /// replaces the inspect): the inspect ends `INSPECT_CANCEL` seconds on, unless the look-at
    /// key is down.
    fn cancel_inspect(&mut self, now: f64, ammo: Option<(i32, i32)>) {
        let to_load = ammo.map_or(0, |(clip, reserve)| reserve.min(self.max_clip - clip).max(0));
        if to_load == 0 && self.action == Action::Inspect && !self.look_held && self.cancel_at.is_none() {
            self.cancel_at = Some(now + INSPECT_CANCEL);
        }
    }

    /// Whether an action the engine times has just started (once).
    pub(crate) fn take_timed(&mut self) -> bool {
        std::mem::take(&mut self.timed)
    }

    /// Plays the action playing `speed` times its own pace, until its ready moment
    /// ([`Driver::ready_event`]), or to its end when `through`.
    pub(crate) fn set_speed(&mut self, speed: f32, through: bool) {
        self.speed = speed;
        self.speed_through = through;
    }

    /// The graph event at which the action playing leaves the gun ready: as CS2 times it, a
    /// silencer change's turn of the silencer (the hand's return after it is cut by any shot),
    /// else the action's end (a draw's, a reload's: CS2's own draw and reload times); played
    /// `whole`, the action's end.
    pub(crate) fn ready_event(&self, whole: bool) -> &'static str {
        match self.action {
            Action::SilencerAttach if !whole => "WPN_SILENCER_ATTACH",
            Action::SilencerDetach if !whole => "WPN_SILENCER_DETACH",
            _ => "WPN_ACTION_COMPLETE",
        }
    }

    /// The parameters the next update takes, at the action's own pace, and those of the updates
    /// after it (no reset): for measuring the action.
    pub(crate) fn upcoming_params(&self, ammo: Option<(i32, i32)>) -> (Params, Params) {
        let mut copy = Self { params: self.params.clone(), speed: 1.0, ..*self };
        let first = copy.params(ammo).clone();
        let then = copy.params(ammo).clone();
        (first, then)
    }

    /// The parameters for this update; `action_reset` holds for this one only.
    pub(crate) fn params(&mut self, ammo: Option<(i32, i32)>) -> &Params {
        self.params.id("action", self.action.id());
        self.params.set("action_reset", Val::Bool(std::mem::take(&mut self.reset)));
        self.params.set("weapon_action_speedscale", Val::Float(self.speed));
        self.params.id("attack_type", &self.attack.map_or_else(|| IDS.none.clone(), Id::from));
        self.params.id("reload_stage", if self.outro { &IDS.stage_outro } else { &IDS.none });
        self.params.set("weapon_is_silenced", Val::Bool(self.silenced));
        let looping = !std::mem::take(&mut self.loop_cleared) && self.action == Action::Inspect && self.look_held;
        self.params.id("inspect_extra_info", if looping { &IDS.inspect_should_loop } else { &IDS.none });
        self.hud_ammo = ammo;
        if let Some(hud) = ammo {
            let (clip, reserve) = match self.added {
                Some(a) if a.hud == hud => a.shown,
                _ => {
                    self.added = None;
                    hud
                }
            };
            self.params.set("weapon_ammo", Val::Float(clip.max(0) as f32));
            self.params.set("weapon_ammo_reserve", Val::Float(reserve.max(0) as f32));
        }
        // This update gives the graph the idle: it leaves the action that ended.
        if self.action == Action::Idle {
            self.ended = None;
        }
        &self.params
    }

    /// The graph's events of the update just made: a completed action goes back to the idle (an
    /// inspect once at its outro; a grenade's pin pull to its ready pose instead); an inspect at
    /// its outro with the look-at key up is in its outro; a reload adds its ammo; a silencer
    /// change turns the silencer at its event.
    pub(crate) fn events<'a>(&mut self, events: impl Iterator<Item = (&'a str, f32)>) {
        let (mut complete, mut outro_stage, mut turned, mut blocked, mut add_ammo) = (false, false, false, false, false);
        for (id, _) in events {
            match id {
                "WPN_ACTION_COMPLETE" => complete = true,
                "WPN_INSPECT_OUTRO" => outro_stage = true,
                "WPN_SILENCER_ATTACH" | "WPN_SILENCER_DETACH" => turned = true,
                "WPN_BLOCK_INSPECT" => blocked = true,
                "WPN_RELOAD_ADD_AMMO" => add_ammo = true,
                _ => {}
            }
        }
        if self.action == Action::Inspect && outro_stage && !self.look_held {
            self.inspect_outro = true;
        }
        self.inspect_blocked = blocked;
        if add_ammo && self.action == Action::Reload {
            self.add_ammo();
        }
        if std::mem::take(&mut self.inspect_pending) {
            self.try_inspect();
        }
        let done = match self.action {
            Action::Idle => false,
            Action::Inspect => complete && self.inspect_outro,
            _ => complete,
        };
        if (turned || done)
            && let Some(s) = self.silenced_after.take()
        {
            self.silenced = s;
        }
        // Past its ready moment an action plays on at its own pace, unless paced to its end.
        if turned && !self.speed_through {
            self.speed = 1.0;
        }
        // CS2's grenade (`C_BaseCSGrenade`): once its pin is out it is held ready to throw
        // (`attack_grenade_ready`: the graph's ReadyToThrow, posed by the throw strength) until
        // the game throws it; its draw is not played again in between.
        if done && self.action == Action::Attack && self.attack == Some(GRENADE_CHARGE) {
            self.attack = Some(GRENADE_READY);
        } else if done {
            self.idle();
        }
    }

    /// `WPN_RELOAD_ADD_AMMO` (CS2's `ReloadAddAmmo`): a magazine fills the clip from the
    /// reserve, once; a shotgun's shell adds one.
    fn add_ammo(&mut self) {
        let Some(hud) = self.hud_ammo else { return };
        if !self.shell_reload && std::mem::replace(&mut self.ammo_added, true) {
            return;
        }
        let (clip, reserve) = self.added.filter(|a| a.hud == hud).map_or(hud, |a| a.shown);
        let space = (self.max_clip - clip).max(0);
        let n = if self.shell_reload { 1 } else { space }.min(space).min(reserve.max(0));
        if n > 0 {
            self.added = Some(AddedAmmo { hud, shown: (clip + n, reserve - n) });
        }
    }

    pub(crate) fn action(&self) -> Action {
        self.action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use WeaponAction as W;

    #[test]
    fn the_games_actions_start_cs2s() {
        assert_eq!(start(W::Idle), Start::Nothing);
        assert_eq!(start(W::Deploy), Start::Action(Action::Deploy, None));
        assert_eq!(start(W::Fire), Start::Action(Action::Attack, Some("attack_gun_primaryfire")));
        assert_eq!(start(W::Slash { hit: Some(true) }), Start::Action(Action::Attack, Some("attack_knife_lighthit")));
        assert_eq!(start(W::Slash { hit: Some(false) }), Start::Action(Action::Attack, Some("attack_knife_lightmiss")));
        assert_eq!(start(W::Slash { hit: None }), Start::Action(Action::Attack, Some("attack_knife_lightmiss")), "a swing nobody traced plays as a miss");
        assert_eq!(start(W::Stab { hit: false }), Start::Action(Action::Attack, Some("attack_knife_heavymiss")));
        assert_eq!((start(W::ReloadInsert), start(W::ReloadEnd)), (Start::ReloadLoop, Start::ReloadOutro));
    }

    fn action(d: &mut Driver) -> Option<(String, bool)> {
        let p = d.params(None);
        match (p.get("action"), p.get("action_reset")) {
            (Some(Val::Id(a)), Some(Val::Bool(r))) => Some((a.to_string(), *r)),
            _ => None,
        }
    }

    #[test]
    fn actions_start_once_and_end_on_the_graphs_events() {
        let mut d = Driver::new("weapon_ak47", "weapon_category_rifle", 30, false, 5.0);
        assert_eq!(action(&mut d), Some(("action_deploy".into(), true)));
        assert_eq!(action(&mut d), Some(("action_deploy".into(), false)), "the reset lasts one update");
        // The game's own draw is the deploy playing.
        d.weapon_action(W::Deploy, true, 5.4);
        assert_eq!(action(&mut d), Some(("action_deploy".into(), false)));
        d.weapon_action(W::Fire, true, 6.0);
        assert_eq!(action(&mut d), Some(("action_attack".into(), false)), "another action starts without a reset");
        d.weapon_action(W::Fire, true, 6.1);
        assert_eq!(action(&mut d), Some(("action_attack".into(), true)), "a repeated shot starts over");
        d.weapon_action(W::Idle, true, 6.2);
        assert_eq!(d.action(), Action::Attack, "the game's idle does not cut the shot");
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        assert_eq!(d.action(), Action::Idle);
    }

    #[test]
    fn a_gun_changing_hands_is_drawn_again_unless_something_is_done_with_it() {
        let mut d = Driver::new("weapon_ak47", "weapon_category_rifle", 30, false, 5.0);
        d.hold_in(false, false, 5.0);
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        d.hold_in(false, true, 6.0);
        assert_eq!(d.action(), Action::Idle, "the hand it is in already");
        d.hold_in(true, false, 6.5);
        assert_eq!(d.action(), Action::Idle, "changed by a server: mirrored alone");
        d.hold_in(false, true, 7.0);
        assert_eq!(d.action(), Action::Deploy);
        d.weapon_action(W::Fire, true, 7.1);
        assert_eq!(d.action(), Action::Attack, "the game lets the player shoot");
        d.weapon_action(W::Reload, true, 8.0);
        d.hold_in(true, true, 8.1);
        assert_eq!(d.action(), Action::Reload);
        d.hold_in(true, true, 11.0);
        assert_eq!(d.action(), Action::Reload, "nor once it is over");
        d.weapon_action(W::PinPull, true, 12.0);
        d.hold_in(false, true, 12.1);
        assert_eq!(d.action(), Action::Attack);
    }

    #[test]
    fn a_shot_right_at_the_last_ones_end_starts_over() {
        let mut d = Driver::new("weapon_awp", "weapon_category_rifle", 10, false, 5.0);
        d.weapon_action(W::Fire, true, 6.0);
        assert_eq!(action(&mut d), Some(("action_attack".into(), false)));
        // The shot ends and the next comes before the graph is updated with the idle (the gun
        // not drawn in between, both in one frame's catching up): the graph is at the first
        // one's end still, and without a reset would stay there.
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        d.weapon_action(W::Fire, true, 7.5);
        assert_eq!(action(&mut d), Some(("action_attack".into(), true)));
        // Once the graph has been given the idle, a shot starts from it as any action does.
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        assert_eq!(action(&mut d), Some(("action_idle".into(), false)));
        d.weapon_action(W::Fire, true, 9.0);
        assert_eq!(action(&mut d), Some(("action_attack".into(), false)));
    }

    /// A grenade whose pin is out is held ready to throw for as long as the player holds it,
    /// not put back to its idle (pin in) when the pull ends; thrown, it ends as any action.
    #[test]
    fn a_pulled_grenade_is_held_ready_until_thrown() {
        let attack = |d: &mut Driver| match d.params(None).get("attack_type") {
            Some(Val::Id(a)) => a.to_string(),
            _ => String::new(),
        };
        let mut d = Driver::new("weapon_hegrenade", "weapon_category_grenade", 1, false, 0.0);
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        d.weapon_action(W::PinPull, true, 1.0);
        assert_eq!(attack(&mut d), GRENADE_CHARGE);
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        assert_eq!((d.action(), attack(&mut d)), (Action::Attack, GRENADE_READY.to_owned()), "held, not idle");
        d.events(std::iter::empty());
        assert_eq!(attack(&mut d), GRENADE_READY, "for as long as it is held");
        d.weapon_action(W::Throw, true, 4.0);
        assert_eq!(attack(&mut d), "attack_grenade_throw");
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        assert_eq!(d.action(), Action::Idle);
    }

    /// The update's action, reset and loop flag.
    fn inspect_update(d: &mut Driver) -> (String, bool, String) {
        let p = d.params(None);
        let id = |name| match p.get(name) {
            Some(Val::Id(a)) => a.to_string(),
            _ => String::new(),
        };
        (id("action"), matches!(p.get("action_reset"), Some(Val::Bool(true))), id("inspect_extra_info"))
    }

    fn look(d: &mut Driver, held: bool, pressed: bool, busy: bool, now: f64) {
        d.keys(Keys { look_held: held, look_pressed: pressed, ..Keys::default() }, busy, now, None);
    }

    #[test]
    fn inspect_runs_as_cs2s_presses_and_holds_say() {
        let mut d = Driver::new("weapon_knife_flip", "weapon_category_knife", 0, false, 0.0);
        look(&mut d, false, true, true, 0.1);
        assert_eq!(d.action(), Action::Deploy, "not while the gun may not fire yet");
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        look(&mut d, false, true, false, 1.0);
        assert_eq!(action(&mut d), Some(("action_inspect".into(), false)));
        look(&mut d, false, true, false, 1.5);
        assert_eq!(action(&mut d), Some(("action_inspect".into(), false)), "pressed again before its outro: nothing");
        d.events([("WPN_INSPECT_OUTRO", 0.2)].into_iter());
        look(&mut d, true, true, false, 3.0);
        assert_eq!(inspect_update(&mut d), ("action_inspect".into(), true, String::new()), "pressed in its outro it starts over, not looping yet");
        // Held, it loops and never gets to its outro; let go, its outro's end ends it.
        look(&mut d, true, false, false, 3.1);
        assert_eq!(inspect_update(&mut d), ("action_inspect".into(), false, "inspect_should_loop".into()));
        d.events([("WPN_INSPECT_OUTRO", 1.0), ("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        assert_eq!(d.action(), Action::Inspect);
        look(&mut d, false, false, false, 4.0);
        d.events([("WPN_INSPECT_OUTRO", 1.0), ("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        assert_eq!(d.action(), Action::Idle);
        // A press the graph blocks waits for its next update.
        d.events([("WPN_BLOCK_INSPECT", 0.5)].into_iter());
        look(&mut d, false, true, false, 5.0);
        assert_eq!(d.action(), Action::Idle);
        d.events(std::iter::empty());
        assert_eq!(d.action(), Action::Inspect);
    }

    #[test]
    fn the_reload_key_ends_an_inspect_shortly_after_with_nothing_to_load() {
        let reload = |d: &mut Driver, look_held, pressed, now, ammo| d.keys(Keys { look_held, reload_held: true, reload_pressed: pressed, ..Keys::default() }, false, now, Some(ammo));
        let mut d = Driver::new("weapon_ak47", "weapon_category_rifle", 30, false, 0.0);
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        look(&mut d, false, true, false, 1.0);
        reload(&mut d, false, true, 2.0, (25, 90));
        look(&mut d, false, false, false, 2.5);
        assert_eq!(d.action(), Action::Inspect, "the game's reload replaces it");
        reload(&mut d, false, true, 2.0, (30, 90));
        look(&mut d, false, false, false, 2.2);
        assert_eq!(d.action(), Action::Inspect, "{INSPECT_CANCEL} s after the key");
        look(&mut d, false, true, false, 2.25);
        assert_eq!(action(&mut d), Some(("action_inspect".into(), true)), "a press before then starts it over");
        reload(&mut d, false, true, 3.0, (30, 0));
        look(&mut d, false, false, false, 3.0 + INSPECT_CANCEL);
        assert_eq!(action(&mut d), Some(("action_idle".into(), false)));
        // Pressed with the look-at key still down it waits; held on, it cancels once that is up.
        look(&mut d, true, true, false, 4.0);
        reload(&mut d, true, true, 4.1, (30, 0));
        look(&mut d, true, false, false, 4.5);
        assert_eq!(d.action(), Action::Inspect, "not while the look-at key is down");
        reload(&mut d, false, false, 4.6, (30, 0));
        look(&mut d, false, false, false, 4.6 + INSPECT_CANCEL);
        assert_eq!(d.action(), Action::Idle);
    }

    #[test]
    fn a_reload_fills_the_clip_at_its_add_ammo_event_until_the_hud_does() {
        let ammo = |d: &mut Driver, hud| {
            let p = d.params(Some(hud));
            match (p.get("weapon_ammo"), p.get("weapon_ammo_reserve")) {
                (Some(Val::Float(c)), Some(Val::Float(r))) => (*c, *r),
                _ => (f32::NAN, f32::NAN),
            }
        };
        let mut d = Driver::new("weapon_ak47", "weapon_category_rifle", 30, false, 0.0);
        d.weapon_action(W::Reload, true, 1.0);
        assert_eq!(ammo(&mut d, (0, 50)), (0.0, 50.0));
        d.events([("WPN_RELOAD_ADD_AMMO", 1.0)].into_iter());
        d.events([("WPN_RELOAD_ADD_AMMO", 1.0)].into_iter());
        assert_eq!(ammo(&mut d, (0, 50)), (30.0, 20.0), "once, from the reserve");
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        assert_eq!(ammo(&mut d, (0, 50)), (30.0, 20.0), "past the reload until the HUD hears of it");
        assert_eq!(ammo(&mut d, (29, 20)), (29.0, 20.0));
        assert_eq!(ammo(&mut d, (0, 50)), (0.0, 50.0), "then the HUD's own");
        // A shotgun's shells one at a time, short of the reserve.
        let mut s = Driver::new("weapon_nova", "weapon_category_shotgun", 8, false, 0.0);
        s.weapon_action(W::ReloadStart, true, 1.0);
        assert_eq!(ammo(&mut s, (6, 1)), (6.0, 1.0));
        s.events([("WPN_RELOAD_ADD_AMMO", 1.0)].into_iter());
        s.events([("WPN_RELOAD_ADD_AMMO", 1.0)].into_iter());
        assert_eq!(ammo(&mut s, (6, 1)), (7.0, 0.0));
    }

    #[test]
    fn grenades_throw_overhand() {
        let strength = |category| match Driver::new("weapon_hegrenade", category, 0, false, 0.0).params(None).get("attack_throw_strength") {
            Some(Val::Float(s)) => *s,
            _ => f32::NAN,
        };
        assert_eq!((strength(crate::weapons::GRENADE), strength(crate::weapons::RIFLE)), (1.0, 0.0));
    }

    #[test]
    fn the_silencer_turns_at_its_clips_event() {
        let silenced = |d: &mut Driver| matches!(d.params(None).get("weapon_is_silenced"), Some(Val::Bool(true)));
        let mut d = Driver::new("weapon_usp_silencer", "weapon_category_pistol", 12, false, 0.0);
        d.weapon_action(W::Deploy, true, 1.0);
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        // The game turns it off as the detach starts; the silencer stays on the gun until the
        // hand takes it, past the game's idle.
        d.weapon_action(W::SilencerOff, false, 2.0);
        assert!(silenced(&mut d));
        d.weapon_action(W::Idle, false, 4.0);
        d.events([("WPN_SHOW_SILENCER", 0.5)].into_iter());
        assert!(silenced(&mut d));
        d.events([("WPN_SILENCER_DETACH", 1.0)].into_iter());
        assert!(!silenced(&mut d));
        // A change cut short by another action takes that action's state.
        d.weapon_action(W::SilencerOn, true, 5.0);
        d.weapon_action(W::Fire, true, 6.0);
        assert!(silenced(&mut d));
    }

    #[test]
    fn draws_reloads_and_silencer_changes_are_timed_and_paced_until_ready() {
        let pace = |d: &mut Driver| match d.params(None).get("weapon_action_speedscale") {
            Some(Val::Float(s)) => *s,
            _ => f32::NAN,
        };
        let mut d = Driver::new("weapon_m4a1_silencer", "weapon_category_rifle", 30, false, 0.0);
        assert!(d.take_timed() && !d.take_timed(), "a gun just taken draws, once");
        d.set_speed(1.25, false);
        assert_eq!(pace(&mut d), 1.25);
        d.events([("WPN_ACTION_COMPLETE", 1.0)].into_iter());
        assert_eq!(pace(&mut d), 1.0, "back at the own pace once done");
        for (k, (started, timed)) in [(W::Fire, false), (W::Reload, true), (W::SilencerOff, true), (W::SilencerOn, true), (W::Deploy, true), (W::ReloadStart, false), (W::ReloadInsert, false)].into_iter().enumerate() {
            d.weapon_action(started, true, 2.0 + k as f64);
            assert_eq!(d.take_timed(), timed, "{started:?}");
        }
        d.weapon_action(W::Reload, true, 20.0);
        d.set_speed(0.8, false);
        d.weapon_action(W::Fire, true, 21.0);
        assert_eq!(pace(&mut d), 1.0, "an action cut short leaves its pace");
        let (first, then) = d.upcoming_params(None);
        assert!(matches!((first.get("action_reset"), then.get("action_reset")), (Some(Val::Bool(false)), Some(Val::Bool(false)))));
        assert!(matches!(first.get("weapon_action_speedscale"), Some(Val::Float(s)) if *s == 1.0), "measured at the own pace");
        assert_eq!(d.ready_event(false), "WPN_ACTION_COMPLETE", "a draw or reload is ready at its end");
        d.weapon_action(W::SilencerOn, true, 22.0);
        assert_eq!(d.ready_event(false), "WPN_SILENCER_ATTACH", "a silencer change at the silencer's turn");
        d.set_speed(1.1, false);
        d.events([("WPN_SILENCER_ATTACH", 1.0)].into_iter());
        assert_eq!((d.action(), pace(&mut d)), (Action::SilencerAttach, 1.0), "the hand's return after it at the own pace");
        d.weapon_action(W::SilencerOff, true, 23.0);
        assert_eq!(d.ready_event(true), "WPN_ACTION_COMPLETE", "played whole: ready at its end");
        d.set_speed(1.7, true);
        d.events([("WPN_SILENCER_DETACH", 1.0)].into_iter());
        assert_eq!((d.action(), pace(&mut d)), (Action::SilencerDetach, 1.7), "paced whole, the pace holds past the turn");
    }
}

