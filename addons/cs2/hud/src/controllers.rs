//! What the game's panel code and scripts do to their layouts, driven by plain state: the
//! classes, dialog variables, progress bar values, generated panels and triggered events
//! (`TriggerClass` on the `…--listener` panels) the style sheets expect.

use cs2_panorama::tree::Tree;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Team {
    #[default]
    None,
    Terrorist,
    Ct,
}

/// The icon beside a gun's reserve ammunition (`ammo_reserve_*.vsvg`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReserveIcon {
    #[default]
    Magazine,
    BananaMag,
    ShotgunShell,
    Box,
    RevolverLoader,
    BizonTube,
    P90,
    GenericBullet,
}

impl ReserveIcon {
    const ALL: [ReserveIcon; 8] = [
        ReserveIcon::Magazine,
        ReserveIcon::BananaMag,
        ReserveIcon::ShotgunShell,
        ReserveIcon::Box,
        ReserveIcon::RevolverLoader,
        ReserveIcon::BizonTube,
        ReserveIcon::P90,
        ReserveIcon::GenericBullet,
    ];

    fn class(self) -> &'static str {
        match self {
            ReserveIcon::Magazine => "HUD--ammo-reserve--magazine",
            ReserveIcon::BananaMag => "HUD--ammo-reserve--banana_mag",
            ReserveIcon::ShotgunShell => "HUD--ammo-reserve--shotgun_shell",
            ReserveIcon::Box => "HUD--ammo-reserve--box",
            ReserveIcon::RevolverLoader => "HUD--ammo-reserve--revolver_loader",
            ReserveIcon::BizonTube => "HUD--ammo-reserve--bizon_tube",
            ReserveIcon::P90 => "HUD--ammo-reserve--p90",
            ReserveIcon::GenericBullet => "HUD--ammo-reserve--generic_bullet",
        }
    }
}

/// What the held weapon's counters show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ammo {
    /// None (a knife, the bomb).
    #[default]
    None,
    /// How many there are (grenades).
    Count(i32),
    /// A gun's clip (of `max_clip`) and reserve.
    Clip { clip: i32, max_clip: i32, reserve: i32, icon: ReserveIcon },
}

/// How a kill was made, for its flag's pip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kill {
    Default,
    Headshot,
    Blast,
    Burn,
    Slash,
    Shock,
}

impl Kill {
    const ALL: [Kill; 6] = [Kill::Default, Kill::Headshot, Kill::Blast, Kill::Burn, Kill::Slash, Kill::Shock];

    fn name(self) -> &'static str {
        match self {
            Kill::Default => "default",
            Kill::Headshot => "headshot",
            Kill::Blast => "blast",
            Kill::Burn => "burn",
            Kill::Slash => "slash",
            Kill::Shock => "shock",
        }
    }
}

/// Below this share of the maximum, health and the clip are drawn as low (CS:GO's
/// `g_LowHealthPercent`; the clip's share is assumed to match).
const LOW_SHARE: f32 = 0.2;

/// The player watched while spectating: their name, and their health where the server told it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Watched {
    pub name: String,
    pub health: Option<i32>,
}

/// The health, armour and ammunition bar (`CSGOHudHealthAmmoCenter`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HealthAmmo {
    /// A live player to show it for.
    pub active: bool,
    pub health: i32,
    pub armor: i32,
    pub helmet: bool,
    pub team: Team,
    /// The held weapon (an id: a change plays the switch animation).
    pub weapon: i32,
    pub ammo: Ammo,
    /// This round's kills, in order (the flags over the centre).
    pub kills: Vec<Kill>,
    /// The player watched while spectating (their team is [`HealthAmmo::team`]).
    pub spectated: Option<Watched>,
    /// The spectator bar shows over it ([`crate::specbar`]).
    pub bar: bool,
}

/// `class` set or cleared on panel `i`; whether that changed it.
fn class(tree: &mut Tree, i: usize, name: &str, on: bool) -> bool {
    tree.set_class(i, name, on)
}

/// Every `event--listener` panel under `root` gets `event` again (its animation restarts).
fn trigger(tree: &mut Tree, root: usize, event: &str) {
    for i in tree.listeners(root, &format!("{event}--listener")) {
        tree.trigger(i, event);
    }
}

impl HealthAmmo {
    /// Sets the panel `root` loaded `hudhealthammocenter` up to show this, playing the events
    /// since `before` (damage, a shot, a reload, a weapon switch, armour picked up, a kill);
    /// whether it changed.
    pub fn apply(&self, tree: &mut Tree, root: usize, before: &HealthAmmo) -> bool {
        // Spectating, the panel shows for the player watched (`HudSpecplayerRoot--visible`): its
        // name, its team and its health where the server told it; its other numbers, which the
        // game does not have, are left out.
        let spectating = (self.spectated.is_some() || self.bar) && !self.active;
        let health = self.health_shown();
        let mut changed = class(tree, root, "HUD--HA--active", self.active || spectating);
        changed |= class(tree, root, "HUD--spectating-target", self.spectated.is_some());
        for p in tree.listeners(root, "hud-HA") {
            changed |= tree.set_hidden(p, spectating && self.spectated.is_none());
        }
        for p in tree.listeners(root, "hud-HA-main-container") {
            changed |= tree.set_hidden(p, health.is_none());
        }
        for p in tree.listeners(root, "hud-HA-armor").into_iter().chain(tree.find(root, "hud-WPN-main")) {
            changed |= tree.set_hidden(p, spectating);
        }
        if let Some(spec) = tree.find(root, "jsHudSpecplayer__Bg") {
            changed |= class(tree, spec, "HudSpecplayerRoot--visible", self.spectated.is_some() && !self.active);
            for id in ["jsHudSpecplayer__Bg__adr_container", "WeaponName", "jsHonorIcon"] {
                if let Some(p) = tree.find(spec, id) {
                    changed |= tree.set_hidden(p, true);
                }
            }
            let name = self.spectated.as_ref().map_or("", |w| w.name.as_str());
            for (class_name, text) in [("HudSpecplayer__player-name", name), ("HudSpecplayer__player-clan", "")] {
                for p in tree.listeners(spec, class_name) {
                    changed |= tree.set_literal(p, text);
                }
            }
        }
        changed |= class(tree, root, "HUD--team--terrorist", self.team == Team::Terrorist);
        changed |= class(tree, root, "HUD--team--ct", self.team == Team::Ct);
        let health = health.unwrap_or(self.health);
        let health_low = health as f32 <= 100.0 * LOW_SHARE;
        changed |= class(tree, root, "HUD--health--low", health_low);
        changed |= class(tree, root, "hud-HA--critical", health_low);
        if let Some(main) = tree.find(root, "hud-HA-main") {
            changed |= class(tree, main, "HUD--has-armor", self.armor > 0);
            changed |= class(tree, main, "HUD--has-helmet", self.armor > 0 && self.helmet);
        }
        changed |= class(tree, root, "HUD--holding-0ammo", matches!(self.ammo, Ammo::None));
        changed |= class(tree, root, "HUD--holding-1ammo", matches!(self.ammo, Ammo::Count(_)));
        let (clip, max_clip, reserve, icon) = match self.ammo {
            Ammo::None => (0, 0, 0, None),
            Ammo::Count(n) => (n, n.max(1), 0, None),
            Ammo::Clip { clip, max_clip, reserve, icon } => (clip, max_clip, reserve, Some(icon)),
        };
        for each in ReserveIcon::ALL {
            changed |= class(tree, root, each.class(), icon == Some(each));
        }
        let clip_low = max_clip > 0 && clip as f32 <= max_clip as f32 * LOW_SHARE;
        changed |= class(tree, root, "HUD--ammo-clip--low", clip_low && icon.is_some());
        changed |= class(tree, root, "HUD--ammo-reserve--low", icon.is_some() && reserve < max_clip);
        changed |= tree.set_var("health", health.max(0).to_string());
        changed |= tree.set_var("armor", self.armor.max(0).to_string());
        changed |= tree.set_var("ammo_clip", clip.max(0).to_string());
        changed |= tree.set_var("ammo_reserve", reserve.max(0).to_string());
        if let Some(bar) = tree.find(root, "HealthBar") {
            changed |= tree.set_value(bar, health as f32 / 100.0);
            // The panel code marks the health bar (`.hud-HA-bar--health`) and colours it with
            // the HUD (CS2 draws it in the HUD colour, the layout leaves it white).
            changed |= class(tree, bar, "hud-HA-bar--health", true);
            changed |= class(tree, bar, "hud-colorize-wash", true);
        }
        if let Some(bar) = tree.find(root, "AmmoClipBar") {
            changed |= tree.set_value(bar, if max_clip > 0 { clip as f32 / max_clip as f32 } else { 0.0 });
        }
        // The panel code washes the centre ring in the player's colour: the team's (T
        // `0xff54beea`, CT `0xfffac896`), white for neither (the competitive teammate colours
        // it prefers where they apply the original has none of).
        if let Some(circle) = tree.find(root, "JsCenterCircle") {
            let wash = match self.team {
                Team::Terrorist => "wash-color: rgb(234, 190, 84);",
                Team::Ct => "wash-color: rgb(150, 200, 250);",
                _ => "",
            };
            changed |= tree.set_style(circle, wash);
        }
        changed |= self.kill_flags(tree, root, before);
        self.kill_effects(tree, root, before);
        // The events, from what changed.
        let mut events = Vec::new();
        if self.same_player(before)
            && let (Some(health), Some(was)) = (self.health_shown(), before.health_shown())
            && health < was
        {
            events.push("HUD--health--on-damage");
        }
        if self.weapon != before.weapon && self.weapon != 0 {
            events.push("HUD--weapon--on-change");
        } else if let (Ammo::Clip { clip, .. }, Ammo::Clip { clip: was, .. }) = (self.ammo, before.ammo) {
            if clip < was {
                events.push("HUD--weapon--on-fired");
            } else if clip > was {
                events.push("HUD--on-reload");
            }
        }
        if self.armor > 0 && before.armor <= 0 && before.active {
            events.push("HUD--has-armor--on-pickup");
        }
        if self.kills.len() > before.kills.len() {
            events.push("HUD--on-kill");
        }
        for event in &events {
            trigger(tree, root, event);
        }
        changed || !events.is_empty()
    }

    /// Both show the same player: the local one, or the one watched.
    fn same_player(&self, other: &HealthAmmo) -> bool {
        fn watched(s: &HealthAmmo) -> Option<&str> {
            s.spectated.as_ref().map(|w| w.name.as_str())
        }
        self.active == other.active && watched(self) == watched(other)
    }

    /// The health the panel shows: the player's, or the one watched's where the server told it.
    fn health_shown(&self) -> Option<i32> {
        match &self.spectated {
            _ if self.active => Some(self.health),
            Some(watched) => watched.health,
            None => (!self.bar).then_some(self.health),
        }
    }

    /// The round's kill flags: one per kill up to five (each with its kind's pip), else the
    /// extra one with the count; none are shown without kills.
    fn kill_flags(&self, tree: &mut Tree, root: usize, before: &HealthAmmo) -> bool {
        let n = self.kills.len();
        let mut changed = false;
        if let Some(kills) = tree.find(root, "hud-HA__kills") {
            changed |= tree.set_hidden(kills, n == 0);
        }
        for k in 1..=5 {
            changed |= class(tree, root, &format!("HUD--NumKills--{k}"), n == k);
            for kind in Kill::ALL {
                changed |= class(tree, root, &format!("HUD--Kill{k}--{}", kind.name()), self.kills.get(k - 1) == Some(&kind));
            }
        }
        changed |= class(tree, root, "HUD--NumKills--extra", n > 5);
        changed |= tree.set_var("hud-HA-kill-count", n.to_string());
        // The flags past the count stay down behind the centre circle; they are not drawn.
        let flags: Vec<usize> = tree.listeners(root, "hud-HA__kill-flag");
        for (k, &flag) in flags.iter().enumerate() {
            let extra = tree.panels[flag].classes.iter().any(|c| c == "hud-HA__kill-flag-extra");
            let up = if extra { n > 5 } else { k < n.min(5) };
            changed |= tree.set_hidden(flag, !up);
            // The newest flag rises with its animation.
            if up && n > before.kills.len() && (if extra { true } else { k + 1 == n }) {
                tree.trigger(flag, "animate");
            }
        }
        changed
    }

    /// The kill effects over the centre (client.dll's health and ammo update `0xe8c0d0`, from
    /// `0xe8cae3`): the kills changed for the same player shown, `hud-HA__kills--fx` starts over
    /// (`SetParticleName`, `StartParticles`) with the streak's system by their count, and
    /// `hud-HA__Specialkills--fx` with the newest kill's kind's; another player shown stops
    /// both (`StopParticlesImmediately`).
    fn kill_effects(&self, tree: &mut Tree, root: usize, before: &HealthAmmo) {
        let (Some(streak_fx), Some(special_fx)) = (tree.find(root, "hud-HA__kills--fx"), tree.find(root, "hud-HA__Specialkills--fx")) else { return };
        if !self.same_player(before) {
            tree.stop_particles(streak_fx);
            tree.stop_particles(special_fx);
            return;
        }
        let n = self.kills.len();
        if n == before.kills.len() || n == 0 {
            return;
        }
        let start = |tree: &mut Tree, panel: usize, name: Option<String>| match name {
            Some(name) => tree.start_particles(panel, &name),
            None => tree.stop_particles(panel),
        };
        start(tree, streak_fx, streak(n, self.spectated.is_some() && !self.active));
        start(tree, special_fx, self.kills.last().copied().and_then(special).map(str::to_owned));
    }
}

/// The kill streak's system for `kills` this round (client.dll's tables at `0x2235fc8`, a
/// spectator's at `0x2235f90`, by the count): one to five kills theirs, the sixth `many`, none
/// past it (`particles/dev/empty.vpcf`).
fn streak(kills: usize, spectating: bool) -> Option<String> {
    let level = match kills {
        1..=5 => kills.to_string(),
        6 => "many".to_owned(),
        _ => return None,
    };
    let who = if spectating { "spectator_" } else { "" };
    Some(format!("particles/ui/ammohealthcenter/ui_hud_kill_streaks_{who}{level}.vpcf"))
}

/// The special kill's system for a kill of `kind` (client.dll's table at `0x2236000` by the
/// kill's type): an explosion's blast, a fire's burn, a shock's; none for the others.
fn special(kind: Kill) -> Option<&'static str> {
    match kind {
        Kill::Blast => Some("particles/ui/ammohealthcenter/ui_hud_kill_sc_blast.vpcf"),
        Kill::Burn => Some("particles/ui/ammohealthcenter/ui_hud_kill_sc_burn.vpcf"),
        Kill::Shock => Some("particles/ui/ammohealthcenter/ui_hud_kill_sc_shock.vpcf"),
        Kill::Default | Kill::Headshot | Kill::Slash => None,
    }
}

/// The HUD's root (`CSGOHud`, panel 0): the team, the HUD colour (`cl_hud_color`: 0 the
/// team's, as `.csgo-hud__color-0.HUD--team--ct .hud-colorize-wash` makes it; 1–11 the sheets'
/// `color-hud-N`), and whether the team or the class is being chosen; whether it changed.
pub fn hud_root(tree: &mut Tree, team: Team, color: u8, choosing: bool) -> bool {
    let color = color.min(11);
    let mut changed = false;
    for n in 0..=11u8 {
        changed |= class(tree, 0, &format!("csgo-hud__color-{n}"), n == color);
    }
    changed |= class(tree, 0, "HUD--team--ct", team == Team::Ct);
    changed |= class(tree, 0, "HUD--team--terrorist", team == Team::Terrorist);
    changed |= class(tree, 0, "HUD--team-select-menu-is-open", choosing);
    changed
}

/// The money counter (`CSGOMoneyPanel`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Money {
    pub visible: bool,
    pub amount: i32,
    pub in_buy_zone: bool,
}

impl Money {
    /// Sets the panel `root` loaded `hudmoney` up to show this, the way its script fills its
    /// digit panel (one cell per character of `#buymenu_money`, as wide as $16000 is, padded
    /// on the left); whether it changed. `localize` gives a token's text.
    pub fn apply(&self, tree: &mut Tree, root: usize, localize: &dyn Fn(&str) -> Option<String>) -> bool {
        let mut changed = tree.set_hidden(root, !self.visible);
        changed |= tree.set_class(root, "money__in-buy-zone", self.in_buy_zone);
        let Some(container) = tree.find(root, "jsRotaryMoney") else { return changed };
        let format = localize("buymenu_money").unwrap_or_else(|| "${d:money}".to_owned());
        let digits = match tree.find(container, "DigitPanel") {
            Some(panel) => panel,
            None => {
                tree.set_var("money", "16000");
                let cells = tree.substitute(&format).chars().count();
                let panel = tree.create(container, "Panel", Some("DigitPanel"), &[], "flow-children: right; overflow: clip; height: 100%;");
                for _ in 0..cells {
                    // The script sizes each numeral to the container's laid out height.
                    let cell = tree.create(panel, "Panel", None, &["digitpanel__digit"], "flow-children: down; height: 100%;");
                    tree.create(cell, "Label", None, &["digitpanel-font"], "text-align: center; letter-spacing: 0px; height: 100%; horizontal-align: center;");
                }
                changed = true;
                panel
            }
        };
        tree.set_var("money", self.amount.to_string());
        let text = tree.substitute(&format);
        let cells = tree.panels[digits].children.clone();
        let pad = cells.len().saturating_sub(text.chars().count());
        let symbols = std::iter::repeat_n(' ', pad).chain(text.chars());
        for (cell, symbol) in cells.into_iter().zip(symbols) {
            if let Some(&label) = tree.panels[cell].children.first() {
                changed |= tree.set_text(label, &symbol.to_string());
            }
        }
        changed
    }
}

/// The planted bomb in the team counter.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Bomb {
    #[default]
    None,
    /// Planted: its icon pulses faster as the blink interval (seconds) shortens.
    Planted { interval: f32 },
    Defused,
}

/// The team counter at the top (`CSGOHudTeamCounter`): the round timer, the scores, and the
/// players: their avatars, or how many are alive on each side (`PlayerCountInsteadOfAvatars`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TeamCounter {
    pub visible: bool,
    /// Seconds left in the round; `None` hides the timer.
    pub time_left: Option<i32>,
    pub ct_score: i32,
    pub t_score: i32,
    pub ct_alive: i32,
    pub t_alive: i32,
    pub bomb: Bomb,
    /// The counts in place of the avatars.
    pub counts: bool,
    /// The players of both sides, each side's in its order.
    pub players: Vec<CounterPlayer>,
}

/// A player's avatar in the team counter (`AvatarLargeSnippet` as `CCSGO_HudTeamCounter`
/// fills it, client.dll `sub_180ECD180`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CounterPlayer {
    /// On the CT side (left), else the Terrorists' (right).
    pub ct: bool,
    /// The local player: outlined in white while alive.
    pub local: bool,
    pub dead: bool,
    /// A bot: its icon over the picture, outlined in white while alive.
    pub bot: bool,
    pub speaking: bool,
    /// The bomb or a defuse kit, as the local player's side sees them.
    pub c4: bool,
    pub defuser: bool,
    /// Health while known (0 hides the bar).
    pub health: i32,
    /// Kills this round.
    pub kills: i32,
    /// On the local player's side: dead, its skull red (else in its side's colour).
    pub ours: bool,
    /// The Steam avatar, else the agent's portrait (the local player's chosen agent; else the
    /// side's default agent), as the scoreboard shows.
    pub avatar: Option<crate::avatar::SteamAvatar>,
    pub agent: Option<String>,
}

/// The round timer turns red from here (seconds) [assumed].
const TIMER_RED: i32 = 10;
/// `killattribute`'s classes by the round's kills (six and more: the count beside one flag).
const KILL_CLASSES: [&str; 6] = ["HTC__Avatar__1Kill", "HTC__Avatar__2Kills", "HTC__Avatar__3Kills", "HTC__Avatar__4Kills", "HTC__Avatar__5Kills", "HTC__Avatar__MoreKills"];

impl TeamCounter {
    /// Sets the panel `root` loaded `hudteamcounter` up to show this, avatars without a Steam
    /// one as `econ`'s portraits; whether it changed.
    pub fn apply(&self, tree: &mut Tree, root: usize, econ: &crate::econ::Econ) -> bool {
        let mut changed = tree.set_hidden(root, !self.visible);
        changed |= class(tree, root, "PlayerCountInsteadOfAvatars", self.counts);
        changed |= tree.set_var("left_side_alive", self.ct_alive.max(0).to_string());
        changed |= tree.set_var("right_side_alive", self.t_alive.max(0).to_string());
        for (side, ct) in [("TeamLargeCT", true), ("TeamLargeT", false)] {
            if let Some(container) = tree.find(root, side) {
                changed |= avatars(tree, container, ct, self.players.iter().filter(|p| p.ct == ct), econ);
            }
        }
        if let Some(score) = tree.find(root, "ScoreCT") {
            changed |= tree.set_text(score, &self.ct_score.to_string());
        }
        if let Some(score) = tree.find(root, "ScoreT") {
            changed |= tree.set_text(score, &self.t_score.to_string());
        }
        let planted = matches!(self.bomb, Bomb::Planted { .. });
        if let Some(timer) = tree.find(root, "Timer") {
            changed |= tree.set_hidden(timer, self.time_left.is_none() || planted);
        }
        if let Some(text) = tree.find(root, "TimerText") {
            let t = self.time_left.unwrap_or(0).max(0);
            changed |= tree.set_text(text, &format!("{}:{:02}", t / 60, t % 60));
            changed |= class(tree, text, "teamcounter_red_timer", self.time_left.is_some_and(|t| t <= TIMER_RED));
        }
        let pulse = match self.bomb {
            Bomb::Planted { interval } if interval <= 0.3 => "Fast",
            Bomb::Planted { interval } if interval <= 0.6 => "Medium",
            _ => "Slow",
        };
        for (id, prefix) in [("BombPlanted", "BombPlantedPulse__"), ("BombPlantedLines", "BombPlantedLines__")] {
            if let Some(icon) = tree.find(root, id) {
                changed |= tree.set_hidden(icon, !planted);
                for speed in ["Slow", "Medium", "Fast"] {
                    changed |= class(tree, icon, &format!("{prefix}{speed}"), planted && speed == pulse);
                }
            }
        }
        if let Some(icon) = tree.find(root, "BombDefused") {
            changed |= tree.set_hidden(icon, self.bomb != Bomb::Defused);
        }
        changed
    }
}

/// The avatars of one side under `container` (`TeamLargeCT` / `TeamLargeT`): an
/// `AvatarLargeSnippet` panel each, made as more are needed (its picture's background the
/// side's default), those past the side's players hidden.
fn avatars<'a>(tree: &mut Tree, container: usize, ct: bool, players: impl Iterator<Item = &'a CounterPlayer>, econ: &crate::econ::Econ) -> bool {
    let mut changed = false;
    let mut panels = tree.panels[container].children.clone();
    let mut shown = 0;
    for player in players {
        let panel = match panels.get(shown) {
            Some(&p) => p,
            None => {
                let p = tree.create(container, "Panel", None, &[], "");
                tree.load_snippet(p, "AvatarLargeSnippet");
                if let Some(bg) = tree.find(p, "AvatarL__ImageBG") {
                    tree.set_class(bg, if ct { "AvatarL__Default--CT" } else { "AvatarL__Default--T" }, true);
                }
                panels.push(p);
                changed = true;
                p
            }
        };
        changed |= tree.set_hidden(panel, false);
        changed |= fill_avatar(tree, panel, player, econ);
        shown += 1;
    }
    for &p in panels.iter().skip(shown) {
        changed |= tree.set_hidden(p, true);
    }
    changed
}

/// One of the classes `choices` on panel `i` (a class group, `SwitchClass`); none with `None`.
fn switch_class(tree: &mut Tree, i: usize, choices: &[&str], on: Option<&str>) -> bool {
    choices.iter().fold(false, |changed, c| class(tree, i, c, Some(*c) == on) | changed)
}

/// `player` into avatar `panel` as `sub_180ECD180` sets it: `dead`, the picture's side and
/// border (white around the local player and bots alive), the health bar while the health is
/// known, the overlays shown by moving them from `#Invisible` (collapsed) into `#Visible` over
/// the picture (a bot's icon; the speaker; the bomb; a defuse kit; a dead human's skull, red on
/// the local player's side, which CS2's style keeps collapsed even there), the round's kill
/// flags; no gun game progress. A player without a Steam avatar shows `econ`'s portrait.
fn fill_avatar(tree: &mut Tree, panel: usize, p: &CounterPlayer, econ: &crate::econ::Econ) -> bool {
    let mut changed = class(tree, panel, "dead", p.dead);
    if let Some(image) = tree.find(panel, "AvatarImage") {
        changed |= switch_class(tree, image, &["team--CT", "team--TERRORIST"], Some(if p.ct { "team--CT" } else { "team--TERRORIST" }));
        let steam = p.avatar.as_ref().map(crate::avatar::SteamAvatar::path);
        let src = steam.as_deref().or_else(|| econ.avatar(p.agent.as_deref(), Some(if p.ct { Team::Ct } else { Team::Terrorist })));
        changed |= tree.set_src(image, src);
        changed |= tree.set_hidden(image, src.is_none());
    }
    if let Some(bg) = tree.find(panel, "AvatarL__ImageBG") {
        let border = if !p.dead && (p.local || p.bot) { "Avatar__PlayerOutline--White" } else if p.ct { "Avatar__PlayerBorder--CT" } else { "Avatar__PlayerBorder--T" };
        changed |= switch_class(tree, bg, &["Avatar__PlayerBorder--CT", "Avatar__PlayerBorder--T", "Avatar__PlayerOutline--White"], Some(border));
    }
    if let Some(bar) = tree.find(panel, "HealthBar") {
        let kind = match p.health {
            100.. => "Avatar__HealthBar--Full",
            41..=99 => "Avatar__HealthBar--Normal",
            _ => "Avatar__HealthBar--Red",
        };
        changed |= switch_class(tree, bar, &["Avatar__HealthBar--Full", "Avatar__HealthBar--Normal", "Avatar__HealthBar--Red"], Some(kind));
        changed |= tree.set_style(bar, &format!("width: {}%;", p.health.clamp(0, 100)));
    }
    if let Some(container) = tree.find(panel, "HealthBarContainer") {
        changed |= tree.set_hidden(container, p.health <= 0);
    }
    changed |= tree.set_panel_var(panel, "health", p.health.max(0).to_string());
    let skull = p.dead && !p.bot;
    if let Some(icon) = tree.find(panel, "Skull") {
        let colour = if p.ours { "Avatar__Skull--Red" } else if p.ct { "Avatar__Skull--CT" } else { "Avatar__Skull--T" };
        changed |= switch_class(tree, icon, &["Avatar__Skull--Red", "Avatar__Skull--CT", "Avatar__Skull--T"], skull.then_some(colour));
    }
    if let Some(icon) = tree.find(panel, "Bot") {
        changed |= switch_class(tree, icon, &["Avatar__Bot--CT", "Avatar__Bot--T"], p.bot.then_some(if p.ct { "Avatar__Bot--CT" } else { "Avatar__Bot--T" }));
    }
    if let (Some(visible), Some(invisible)) = (tree.find(panel, "Visible"), tree.find(panel, "Invisible")) {
        let icons = [("Skull", skull), ("Bot", p.bot), ("Dominated", false), ("Nemesis", false), ("C4", p.c4), ("DefuseKit", p.defuser), ("Sound", p.speaking)].map(|(id, on)| (tree.find(panel, id), on));
        for (holder, shown) in [(visible, true), (invisible, false)] {
            changed |= tree.place_last(holder, icons.iter().filter(|(_, on)| *on == shown).filter_map(|(icon, _)| *icon));
        }
    }
    let kills = usize::try_from(p.kills).ok().filter(|&k| k > 0).map(|k| KILL_CLASSES[k.min(KILL_CLASSES.len()) - 1]);
    changed |= switch_class(tree, panel, &KILL_CLASSES, kills);
    changed |= tree.set_panel_var(panel, "HTC-kill-count", p.kills.max(0).to_string());
    if let Some(progress) = tree.find(panel, "ArsenalProgress") {
        changed |= tree.set_hidden(progress, true);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use cs2_panorama::layout::Node;

    fn panel(kind: &str, id: &str, class: &str, children: Vec<Node>) -> Node {
        let mut attrs = vec![("class".into(), class.into())];
        if !id.is_empty() {
            attrs.push(("id".into(), id.into()));
        }
        Node { kind: kind.into(), attrs, children }
    }

    #[test]
    fn money_fills_a_fixed_width_digit_panel_padded_on_the_left() {
        let root = panel("CSGOMoneyPanel", "", "", vec![panel("Panel", "jsRotaryMoney", "", vec![])]);
        let mut tree = Tree::new(&root, &[], Default::default());
        let localize = |t: &str| (t == "buymenu_money").then(|| "${d:r:money}".to_owned());
        let text = |tree: &Tree| {
            let digits = tree.find(0, "DigitPanel").expect("digit panel");
            tree.panels[digits].children.iter().map(|&c| tree.panels[tree.panels[c].children[0]].text.clone().unwrap_or_default()).collect::<String>()
        };
        assert!(Money { visible: true, amount: 800, in_buy_zone: true }.apply(&mut tree, 0, &localize));
        assert_eq!(text(&tree), "  $800");
        assert!(tree.panels[0].classes.iter().any(|c| c == "money__in-buy-zone"));
        assert!(Money { visible: true, amount: 16000, in_buy_zone: true }.apply(&mut tree, 0, &localize));
        assert_eq!(text(&tree), "$16000");
        assert!(!Money { visible: true, amount: 16000, in_buy_zone: true }.apply(&mut tree, 0, &localize), "nothing changed");
    }

    fn health_ammo_tree() -> Tree {
        let flag = |k: &str| panel("Panel", "", &format!("hud-HA__kill-flag hud-HA__kill-flag{k}"), vec![]);
        let root = panel(
            "CSGOHudHealthAmmoCenter",
            "",
            "",
            vec![
                panel("Panel", "hud-HA__kills", "", vec![flag("1"), flag("2"), flag("3"), flag("4"), flag("5"), flag("-extra")]),
                panel("Panel", "hud-HA-main", "", vec![]),
                panel("ProgressBar", "HealthBar", "HUD--health--on-damage--listener", vec![]),
                panel("ProgressBar", "AmmoClipBar", "", vec![]),
                panel("Panel", "", "hud-WPN-text HUD--weapon--on-fired--listener", vec![]),
                panel("ParticleScenePanel", "hud-HA__kills--fx", "", vec![]),
                panel("ParticleScenePanel", "hud-HA__Specialkills--fx", "", vec![]),
            ],
        );
        Tree::new(&root, &[], Default::default())
    }

    #[test]
    fn health_ammo_sets_classes_variables_and_bars() {
        let mut tree = health_ammo_tree();
        let state = HealthAmmo { active: true, health: 15, armor: 50, helmet: true, team: Team::Ct, weapon: 28, ammo: Ammo::Clip { clip: 5, max_clip: 30, reserve: 90, icon: ReserveIcon::BananaMag }, kills: vec![], spectated: None, bar: false };
        assert!(state.apply(&mut tree, 0, &HealthAmmo::default()));
        let has = |tree: &Tree, i: usize, c: &str| tree.panels[i].classes.iter().any(|x| x == c);
        for c in ["HUD--HA--active", "HUD--team--ct", "HUD--health--low", "HUD--ammo-clip--low", "HUD--ammo-reserve--banana_mag"] {
            assert!(has(&tree, 0, c), "{c}");
        }
        let main = tree.find(0, "hud-HA-main").expect("main");
        assert!(has(&tree, main, "HUD--has-armor") && has(&tree, main, "HUD--has-helmet"));
        assert_eq!(tree.vars.get("ammo_reserve").map(String::as_str), Some("90"));
        assert_eq!(tree.panels[tree.find(0, "HealthBar").expect("bar")].value, 0.15);
        assert!(tree.panels[tree.find(0, "hud-HA__kills").expect("kills")].hidden, "no kills, no flags");
        let knife = HealthAmmo { ammo: Ammo::None, health: 100, weapon: 29, ..state.clone() };
        assert!(knife.apply(&mut tree, 0, &state));
        assert!(has(&tree, 0, "HUD--holding-0ammo") && !has(&tree, 0, "HUD--health--low") && !has(&tree, 0, "HUD--ammo-reserve--banana_mag"));
    }

    #[test]
    fn events_trigger_their_listeners_and_kills_raise_flags() {
        let mut tree = health_ammo_tree();
        let ak = |clip: i32| Ammo::Clip { clip, max_clip: 30, reserve: 90, icon: ReserveIcon::BananaMag };
        let before = HealthAmmo { active: true, health: 100, weapon: 28, ammo: ak(30), ..HealthAmmo::default() };
        before.apply(&mut tree, 0, &HealthAmmo::default());
        let has = |tree: &Tree, i: usize, c: &str| tree.panels[i].classes.iter().any(|x| x == c);
        let bar = tree.find(0, "HealthBar").expect("bar");
        let text = tree.listeners(0, "hud-WPN-text")[0];
        let after = HealthAmmo { health: 73, ammo: ak(29), kills: vec![Kill::Headshot, Kill::Slash], ..before.clone() };
        assert!(after.apply(&mut tree, 0, &before));
        assert!(has(&tree, bar, "HUD--health--on-damage") && has(&tree, text, "HUD--weapon--on-fired"));
        for c in ["HUD--NumKills--2", "HUD--Kill1--headshot", "HUD--Kill2--slash"] {
            assert!(has(&tree, 0, c), "{c}");
        }
        let flags = tree.listeners(0, "hud-HA__kill-flag");
        assert_eq!(flags.iter().map(|&f| tree.panels[f].hidden).collect::<Vec<_>>(), [false, false, true, true, true, true]);
        assert!(has(&tree, flags[1], "animate"), "the new flag rises");
    }

    #[test]
    fn a_watched_players_health_shows_where_it_is_told() {
        let tree = |class: &str| panel("Panel", "", class, vec![]);
        let health = vec![panel("ProgressBar", "HealthBar", "HUD--health--on-damage--listener", vec![]), tree("hud-HA-armor")];
        let numbers = vec![panel("Panel", "", "hud-HA-main-container", health), panel("Panel", "hud-WPN-main", "", vec![])];
        let root = panel("CSGOHudHealthAmmoCenter", "", "", vec![panel("Panel", "", "hud-HA", numbers)]);
        let mut tree = Tree::new(&root, &[], Default::default());
        let hidden = |tree: &Tree| ["hud-HA", "hud-HA-main-container", "hud-HA-armor"].map(|class| tree.panels[tree.listeners(0, class)[0]].hidden);
        let alive = HealthAmmo { active: true, health: 100, armor: 100, ..HealthAmmo::default() };
        alive.apply(&mut tree, 0, &HealthAmmo::default());
        assert_eq!(hidden(&tree), [false; 3]);
        // Watched, their health not told yet; then told; then hit.
        let watching = |health| HealthAmmo { active: false, health: 0, spectated: Some(Watched { name: "Moe".into(), health }), ..HealthAmmo::default() };
        let mut before = alive;
        for (health, shown) in [(None, None), (Some(64), Some("64")), (Some(37), Some("37"))] {
            let now = watching(health);
            now.apply(&mut tree, 0, &before);
            assert_eq!(hidden(&tree), [false, shown.is_none(), true]);
            if let Some(shown) = shown {
                assert_eq!(tree.vars.get("health").map(String::as_str), Some(shown));
            }
            before = now;
        }
        let bar = tree.find(0, "HealthBar").expect("bar");
        assert_eq!(tree.panels[bar].value, 0.37);
        assert!(tree.panels[bar].classes.iter().any(|c| c == "HUD--health--on-damage"), "the hit shakes it");
    }

    #[test]
    fn a_kill_starts_its_streak_and_kind_effects_and_another_player_stops_them() {
        let mut tree = health_ammo_tree();
        let (streak, special) = (tree.find(0, "hud-HA__kills--fx").expect("streak"), tree.find(0, "hud-HA__Specialkills--fx").expect("special"));
        let before = HealthAmmo { active: true, kills: vec![Kill::Headshot], ..HealthAmmo::default() };
        before.apply(&mut tree, 0, &before);
        assert!(tree.particle_calls.is_empty(), "nothing changed");
        let calls = |tree: &mut Tree| std::mem::take(&mut tree.particle_calls);
        // The second kill, a grenade's: the second level's streak, the blast.
        let blast = HealthAmmo { kills: vec![Kill::Headshot, Kill::Blast], ..before.clone() };
        blast.apply(&mut tree, 0, &before);
        let streak_2 = Some("particles/ui/ammohealthcenter/ui_hud_kill_streaks_2.vpcf".to_owned());
        assert_eq!(calls(&mut tree), [(streak, streak_2), (special, Some("particles/ui/ammohealthcenter/ui_hud_kill_sc_blast.vpcf".to_owned()))]);
        // The seventh: past `many`, the streak's scene has nothing; a slash has no special one.
        let seventh = HealthAmmo { kills: vec![Kill::Slash; 7], ..before.clone() };
        seventh.apply(&mut tree, 0, &HealthAmmo { kills: vec![Kill::Slash; 6], ..before.clone() });
        assert_eq!(calls(&mut tree), [(streak, None), (special, None)]);
        // Dead and watching another: both stop, however the kills changed.
        let watching = HealthAmmo { active: false, spectated: Some(Watched { name: "Moe".into(), health: None }), kills: vec![Kill::Default; 3], ..before.clone() };
        watching.apply(&mut tree, 0, &before);
        assert_eq!(calls(&mut tree), [(streak, None), (special, None)]);
    }

    #[test]
    fn an_avatars_overlays_move_only_as_they_change() {
        let icons = ["Skull", "Bot", "Dominated", "Nemesis", "C4", "DefuseKit", "Sound"].map(|id| panel("Panel", id, "", vec![])).to_vec();
        let mut tree = Tree::new(&panel("Panel", "", "", vec![panel("Panel", "Visible", "", vec![]), panel("Panel", "Invisible", "", icons)]), &[], Default::default());
        let econ = crate::econ::Econ::default();
        let shown = |tree: &Tree| tree.panels[tree.find(0, "Visible").expect("visible")].children.iter().filter_map(|&c| tree.panels[c].id.clone()).collect::<Vec<_>>();
        let speaking = CounterPlayer { speaking: true, ..CounterPlayer::default() };
        assert!(fill_avatar(&mut tree, 0, &speaking, &econ));
        assert_eq!(shown(&tree), ["Sound"]);
        let carrying = CounterPlayer { c4: true, ..speaking };
        assert!(fill_avatar(&mut tree, 0, &carrying, &econ));
        assert_eq!(shown(&tree), ["C4", "Sound"], "in CS2's order, whichever came first");
        assert!(!fill_avatar(&mut tree, 0, &carrying, &econ), "nothing changed");
    }

    #[test]
    fn team_counter_shows_the_timer_or_the_planted_bomb() {
        let root = panel(
            "CSGOHudTeamCounter",
            "",
            "",
            vec![
                panel("Panel", "Timer", "", vec![panel("Label", "TimerText", "", vec![])]),
                panel("Label", "ScoreCT", "", vec![]),
                panel("Label", "ScoreT", "", vec![]),
                panel("Image", "BombPlanted", "", vec![]),
                panel("Image", "BombPlantedLines", "", vec![]),
                panel("Image", "BombDefused", "", vec![]),
            ],
        );
        let mut tree = Tree::new(&root, &[], Default::default());
        let state = TeamCounter { visible: true, time_left: Some(95), ct_score: 3, t_score: 7, ct_alive: 4, t_alive: 5, ..TeamCounter::default() };
        assert!(state.apply(&mut tree, 0, &crate::econ::Econ::default()));
        let text = |id: &str| tree.panels[tree.find(0, id).expect("panel")].text.clone();
        assert_eq!((text("TimerText"), text("ScoreCT"), text("ScoreT")), (Some("1:35".into()), Some("3".into()), Some("7".into())));
        assert_eq!(tree.vars.get("left_side_alive").map(String::as_str), Some("4"));
        let planted = TeamCounter { bomb: Bomb::Planted { interval: 0.2 }, ..state.clone() };
        assert!(planted.apply(&mut tree, 0, &crate::econ::Econ::default()));
        let p = |id: &str| &tree.panels[tree.find(0, id).expect("panel")];
        assert!(p("Timer").hidden && !p("BombPlanted").hidden && p("BombDefused").hidden);
        assert!(p("BombPlanted").classes.iter().any(|c| c == "BombPlantedPulse__Fast"));
    }
}
