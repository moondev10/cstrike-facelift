//! CS2's HUD: its health, armour and ammunition bar, money counter, team counter, radar,
//! scoreboard, buy menu, chat, kill feed, weapon selection, target ID and team select drawn from
//! the CS2 install by `cs2-hud` on a thread of its own, in place of the original's numbers,
//! timer, radar, scoreboard, buy menu, chat, death notices, weapon menu, player ID and team menu
//! (which the client skips through [`HudEngine::replaces`]). What they show is read from the client HUD ([`Hud`]) and the
//! engine; the radar's map is the level's original overview.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::buy::{Context, Cs2Buy, Owned, cs2_weapon};
use crate::chat_entry::Entry;
use crate::server_rules::ServerRules;
use crate::tally::{Death, Life, Match};
use crate::team::Cs2Team;
use cs_client::hud::{ChatPrint, Hud, HudEngine, HudLayer, HudSnapshot, MenuAction, MenuInput, Overview, PlayerInfo, decode_map_bmp};
use cs_client::weapons::id;
use cs_plugin::ChatEdit;
use cs2_hud::avatar::SteamAvatar;
use cs2_hud::chat::{Chat, ChatLine, HISTORY};
use cs2_hud::controllers::{Ammo, Bomb, CounterPlayer, HealthAmmo, Money, ReserveIcon, Team, TeamCounter, Watched};
use cs2_hud::deathnotice::{DeathNotices, Notice, Who};
use cs2_hud::econ::Dress;
use cs2_hud::radar::{MapImage, Radar, RadarBomb, RadarMap, RadarPlayer};
use cs2_hud::scoreboard::{ScorePlayer, Scoreboard, Status, TeamScore, Timeline, Voice};
use cs2_hud::weaponselection::{SLOTS, Weapon, WeaponSelection};
use cs2_panorama::style::Color;
use cs2_hud::targetid::TargetId;
use cs2_hud::teamselect::Teammate;
use cs2_hud::worker::{ELEMENTS, State, Worker};
use cs2_panorama::{LabelHits, TextHits};
use gs_draw::Screen;
use gs_fs::FileSystem;
use gs_render::Renderer;
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

/// The elements standing in for the viewport's panels (the original's VGUI2 menus and boards),
/// drawn where those draw, over the original's HUD text, in this order (the scoreboard over the
/// menus); the others stand in for HUD elements and draw under that text.
const VIEWPORT: [(&str, &str); 5] = [cs2_hud::BUY_MENU, cs2_hud::TEAM_SELECT, cs2_hud::CLASS_SELECT, cs2_hud::MOTD, cs2_hud::SCOREBOARD];

/// The elements the original's text (the server's messages, the status bar) keeps clear of:
/// those always in place on the screen where the original shows nothing (the radar, the scores,
/// the money, the health and ammo bar).
const FIXED: [(&str, &str); 4] = [cs2_hud::RADAR, cs2_hud::TEAM_COUNTER, cs2_hud::MONEY, cs2_hud::HEALTH_AMMO];

pub struct Cs2Hud {
    worker: Worker,
    /// The elements as last drawn.
    frames: cs2_screen::Shown,
    /// The overview last asked for, and its map (`None` when its image did not load).
    overview: Option<(Overview, Option<RadarMap>)>,
    buy: Cs2Buy,
    team: Cs2Team,
    /// The chat's lines by print, oldest first (its history, [`CHAT_KEPT`] at most), each with
    /// its text as last drawn in the history (what copying it gives); the number the next line
    /// takes.
    chat: VecDeque<(u32, ChatLine, Option<String>)>,
    next_line: u64,
    /// How many lines the open chat's history is scrolled back.
    chat_scroll: usize,
    /// The open chat's line as its entry edits it.
    entry: Entry,
    /// Where the entry's caret places are on the screen, as last drawn.
    entry_hits: Option<TextHits>,
    /// The open history's lines on the screen as last drawn, top first.
    history_hits: Vec<LabelHits>,
    /// The history's selection: where it started and where it ends (a line's number, a byte
    /// of its text); while the left button pressed in the history is held, moving moves its end.
    history_selection: Option<(Place, Place)>,
    selecting: bool,
    /// The left button went down in the entry and is held: moving selects.
    dragging: bool,
    /// The last click in the entry and where, for a double click.
    last_click: Option<(Instant, (i32, i32))>,
    /// The entry's last edit or caret move: the caret blinks from it.
    caret_moved: Instant,
    /// What the server's messages tell (the kills, headshots and rounds).
    tally: Match,
    /// The local player's kills since the spawn and a bomb defused this round.
    life: Life,
    /// The connected server's rules (the match's round count and win limit).
    rules: ServerRules,
    /// The last centre `TextMsg`: its token and arguments.
    centre: Option<(String, Vec<String>)>,
    /// The last hint (`HudTextPro` / `HudTextArgs` with the hint flag): its token and arguments.
    hint: Option<(String, Vec<String>)>,
    /// The local player plays in a team (T or CT): dead, the spectator bar does not open, as CS2
    /// has none.
    in_team: bool,
    /// The spectator bar as last sent, its menu open (choice, menu), its clickable panels.
    spec_bar: Option<cs2_hud::specbar::Bar>,
    spec_open: Option<(usize, usize)>,
    spec_buttons: Vec<cs2_panorama::Button>,
    /// The class menus and text windows.
    windows: crate::windows::Windows,
    /// The interface's sounds since they were last taken (the panels', the buy menu's).
    sounds: Vec<String>,
    /// The weapons owned and the one held as last seen, and the HUD time the list shows until.
    weapons_shown: (Vec<i32>, Option<i32>, f32),
    /// The scoreboard shows; the mouse is on it (`+attack2` while it shows), the wheel's notches
    /// turned since, the cursor (screen pixels).
    scoreboard_shown: bool,
    scoreboard_mouse: bool,
    scoreboard_wheel: i64,
    cursor: (i32, i32),
    /// Its clickable rows as last drawn; the players whose rows were clicked, and what that did
    /// to their voices (muted or not), until the client does it.
    scoreboard_rows: Vec<cs2_panorama::Button>,
    clicked: Vec<u8>,
    mutes: Vec<(i32, bool)>,
}

/// The lines the chat's history keeps to scroll back through.
const CHAT_KEPT: usize = 100;
/// Lines a wheel notch scrolls (Windows' default wheel step).
const CHAT_WHEEL_LINES: usize = 3;
/// Two clicks within this time and [`DOUBLE_CLICK_SIZE`] pixels make a double click (Windows'
/// defaults).
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
const DOUBLE_CLICK_SIZE: i32 = 4;
/// The history's selection, as the entry's (`CTextEntry`'s `0x9f00ffff`), over the text.
const HISTORY_SELECTION: [i32; 4] = [255, 255, 0, 159];
/// Players a side's team counter shows avatars for: more, and both sides show their counts.
const COUNTER_AVATARS: usize = 10;

/// A place in the chat's history: a line's number and a byte of its text.
type Place = (u64, usize);

/// What the layer needs from the engine besides the client HUD: the local player's weapon bits,
/// the keys bound to `rebuy` and `autobuy`, the original's labels, the chat line being typed.
pub struct Inputs<'a> {
    pub weapons: u32,
    /// The weapon held as the newest command leaves it ([`cs_plugin::HudInputs::weapon`]).
    pub weapon: Option<i32>,
    pub rebuy_key: String,
    pub autobuy_key: String,
    /// The keys bound to `buyammo1` and `buyammo2`.
    pub ammo_keys: [String; 2],
    pub localize: &'a dyn Fn(&str) -> String,
    pub localizer: &'a gs_draw::localize::Localize,
    /// The message mode: to the team, and what is typed.
    pub chat: Option<(bool, String)>,
    /// The CS2 layer's loadout (the local player's agent).
    pub loadout: Option<&'a cs2_items::Loadout>,
    /// The connected game server.
    pub server: Option<std::net::SocketAddrV4>,
    /// CS2's target ID shows (else the status bar's player ID does).
    pub target_id: bool,
    /// CS2's `cl_teamcounter_playercount_instead_of_avatars`.
    pub player_counts: bool,
    /// The fight with each player ([`cs_plugin::HudInputs::fight`]).
    pub fight: &'a dyn Fn(usize) -> cs_plugin::Fight,
    /// The players (entities) that are the game's own bots.
    pub ours: &'a [usize],
    /// The music kit chosen (its name), empty for none.
    pub music_kit: &'a str,
}

impl Cs2Hud {
    /// Starts the HUD's thread, which loads it from the CS2 install (text in `language`) and
    /// draws its elements with `device`.
    pub fn spawn(language: &str, device: &wgpu::Device, queue: &wgpu::Queue) -> Cs2Hud {
        Cs2Hud {
            worker: Worker::spawn(language, device, queue),
            frames: cs2_screen::Shown::new(ELEMENTS.len()),
            overview: None,
            buy: Cs2Buy::default(),
            team: Cs2Team::default(),
            chat: VecDeque::new(),
            next_line: 0,
            chat_scroll: 0,
            entry: Entry::default(),
            entry_hits: None,
            history_hits: Vec::new(),
            history_selection: None,
            selecting: false,
            dragging: false,
            last_click: None,
            caret_moved: Instant::now(),
            tally: Match::default(),
            life: Life::default(),
            rules: ServerRules::default(),
            centre: None,
            hint: None,
            in_team: false,
            spec_bar: None,
            spec_open: None,
            spec_buttons: Vec::new(),
            windows: crate::windows::Windows::default(),
            sounds: Vec::new(),
            weapons_shown: (Vec::new(), None, 0.0),
            scoreboard_shown: false,
            scoreboard_mouse: false,
            scoreboard_wheel: 0,
            cursor: (0, 0),
            scoreboard_rows: Vec::new(),
            clicked: Vec::new(),
            mutes: Vec::new(),
        }
    }

    /// An event while the scoreboard shows: the right button puts the mouse on it (CS2's
    /// `cl_scoreboard_mouse_enable_binding` default, `+attack2`), which then takes the buttons
    /// (the left one on a player's row mutes their voice, or lets it be heard again) and the
    /// wheel (its tables scroll). Whether it took the event.
    pub fn scoreboard_input(&mut self, event: &WindowEvent, cursor: (i32, i32)) -> bool {
        self.cursor = cursor;
        if !self.scoreboard_shown {
            return false;
        }
        match event {
            WindowEvent::MouseInput { button: MouseButton::Right, state: ElementState::Pressed, .. } if !self.scoreboard_mouse => {
                self.scoreboard_mouse = true;
                true
            }
            WindowEvent::MouseInput { button: MouseButton::Left, state: ElementState::Pressed, .. } if self.scoreboard_mouse => {
                self.clicked.extend(cs2_hud::scoreboard::row_at(&self.scoreboard_rows, cursor));
                true
            }
            WindowEvent::MouseInput { .. } => self.scoreboard_mouse,
            WindowEvent::MouseWheel { delta, .. } if self.scoreboard_mouse => {
                self.scoreboard_wheel += match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => y.round() as i64,
                    winit::event::MouseScrollDelta::PixelDelta(p) => p.y.signum() as i64,
                };
                true
            }
            _ => false,
        }
    }

    /// The scoreboard does not show (it hides, or GameUI covers the HUD, which then does not
    /// draw): the mouse is off it, its rows take no click and those taken do nothing.
    pub fn leave_scoreboard(&mut self) {
        (self.scoreboard_shown, self.scoreboard_mouse, self.scoreboard_wheel) = (false, false, 0);
        self.scoreboard_rows.clear();
        self.clicked.clear();
    }

    /// The players muted (`true`) or heard again by clicks on the scoreboard since the last call.
    pub fn take_mutes(&mut self) -> Vec<(i32, bool)> {
        std::mem::take(&mut self.mutes)
    }

    /// The mouse is on the scoreboard (the cursor shows).
    pub fn scoreboard_mouse(&self) -> bool {
        self.scoreboard_mouse && self.scoreboard_shown
    }

    /// A user message the server sent (`HudEngine::user_message`); `local` is the local
    /// player's number.
    pub fn message(&mut self, name: &str, data: &[u8], local: Option<usize>) {
        self.tally.message(name, data);
        self.life.message(name, data, local);
        self.team.message(name, data);
        if name == "TextMsg" {
            let mut r = cs_client::hud::MsgReader::new(data);
            if r.byte() == 4 {
                let token = r.string();
                let args = (0..4).map(|_| r.string()).take_while(|a| !a.is_empty()).collect();
                self.centre = Some((token.strip_prefix('#').unwrap_or(&token).trim_end().to_owned(), args));
            }
        }
        if matches!(name, "HudTextPro" | "HudTextArgs") {
            let mut r = cs_client::hud::MsgReader::new(data);
            let token = r.string();
            if r.byte() != 0 {
                let count = if name == "HudTextArgs" { r.byte().clamp(0, 4) } else { 0 };
                let args = (0..count).map(|_| r.string()).collect();
                self.hint = Some((token.strip_prefix('#').unwrap_or(&token).trim_end().to_owned(), args));
            }
        }
    }

    /// Sends what `hud` shows for a `width` × `height` screen; the radar's overview image and the
    /// buy menu's pages come from `fs`.
    pub fn send(&mut self, hud: &Hud, eng: &dyn HudEngine, fs: &FileSystem, (width, height): (u32, u32), inputs: &Inputs) {
        let map = self.radar_map(&hud.overview, fs);
        let shown = hud.snapshot(eng);
        self.in_team = matches!(shown.team, 1 | 2);
        let local = hud.local_index(eng);
        // The player watched in the chase and in-eye cameras (not the free ones or the map's).
        let watched = shown.spectating.filter(|s| matches!(s.mode, 1 | 2 | 4) && s.target > 0).and_then(|s| Some((s.target, eng.player_info(s.target as i32)?)));
        if watched.is_some() {
            // The kill flags are of the local player's life, which is over: none by another's
            // name, nor again between two players watched.
            self.life.kills.clear();
        }
        // CS2's `cl_hud_color`: 0 the team's.
        let mut state = hud_state(&shown, &self.life, eng.cvar("cl_hud_color") as i32, (width, height));
        state.radar = radar(hud, eng, local.filter(|_| shown.alive), map);
        // The spectator bar DUCK opens, its texts the original's.
        match &shown.spectator_menu {
            Some(menu) => {
                let item = |it: &cs_client::hud::SpectatorItem| cs2_hud::specbar::Item { text: (inputs.localize)(&it.label), checked: it.checked, cascade: it.cascade };
                let choice = |c: &cs_client::hud::SpectatorCombo| cs2_hud::specbar::Choice { text: c.text.clone(), menus: c.menus.iter().map(|m| m.iter().map(item).collect()).collect() };
                let bar = cs2_hud::specbar::Bar { choices: [choice(&menu.combos[0]), choice(&menu.combos[1]), choice(&menu.combos[2])], open: self.spec_open };
                state.health_ammo.bar = true;
                state.spec_bar = Some(bar.clone());
                self.spec_bar = Some(bar);
            }
            None => (self.spec_bar, self.spec_open) = (None, None),
        }
        // The player watched, in its team's colours.
        if let Some((target, info)) = watched {
            state.health_ammo.spectated = Some(Watched { name: info.name, health: (inputs.fight)(target).health });
            state.health_ammo.team = team_of(hud.players.get(target).map_or(0, |p| p.teamnumber));
        }
        // A slot without frags or deaths holds a new player, or one whose score was reset.
        for (n, p) in hud.players.iter().enumerate().skip(1) {
            if p.frags == 0 && p.deaths == 0 {
                self.tally.forget(n);
            }
        }
        self.rules.poll(inputs.server, &eng.level_name());
        self.tally.count_living(|| living(hud, eng));
        state.scoreboard = scoreboard(hud, eng, local, (&self.tally, &self.rules), inputs.loadout, inputs.ours);
        state.scoreboard.music_kit = Some(inputs.music_kit).filter(|k| !k.is_empty() && state.scoreboard.visible).map(str::to_owned);
        // The mouse on the scoreboard till it hides.
        self.scoreboard_shown = state.scoreboard.visible;
        if !self.scoreboard_shown {
            self.leave_scoreboard();
        }
        let units = 1.0 / cs2_panorama::unit_scale((width, height));
        state.scoreboard.mouse = self.scoreboard_mouse.then_some((self.cursor.0 as f32 * units, self.cursor.1 as f32 * units));
        state.scoreboard.wheel = self.scoreboard_wheel;
        state.scoreboard.hover = state.scoreboard.mouse.and_then(|_| cs2_hud::scoreboard::row_at(&self.scoreboard_rows, self.cursor));
        for player in self.clicked.drain(..).map(i32::from) {
            self.mutes.push((player, !hud.voice_muted(player, eng)));
        }
        let view = hud.view_state(eng);
        let me = local.and_then(|l| hud.players.get(l));
        let cx = Context {
            team: view.local_team,
            money: view.money,
            owned: Owned { weapons: inputs.weapons, armor: shown.armor > 0, helmet: shown.helmet, defuser: me.is_some_and(|p| p.has_defuse_kit) },
            level: &view.level_name,
            cursor: hud.viewport.cursor(),
            rebuy_key: inputs.rebuy_key.clone(),
            autobuy_key: inputs.autobuy_key.clone(),
            ammo_keys: inputs.ammo_keys.clone(),
            time_left: buy_time_left(hud, view.freeze_over, &self.rules),
        };
        let open = matches!(hud.viewport.open_menu(), Some(28 | 34)) && !hud.viewport.scoreboard_shown();
        state.buy_menu = self.buy.state(open, &cx, fs, inputs.localize);
        let team = || crate::team::Context { team: view.local_team, teams: teams(hud, eng, inputs.loadout), spectate: hud.viewport.can_spectate(&view), cursor: hud.viewport.cursor() };
        state.team_select = self.team.state(hud.viewport.open_menu() == Some(2), hud.viewport.scoreboard_shown(), team);
        state.class_select = self.windows.class_select(hud, eng, fs, inputs.localizer);
        state.text_window = self.windows.text_window(hud, eng, inputs.localizer);
        // Opened again, the history starts at its newest lines.
        match &inputs.chat {
            Some((_, typed)) => self.entry.sync(typed),
            None => {
                self.chat_scroll = 0;
                self.entry = Entry::default();
                self.dragging = false;
                self.history_selection = None;
                self.selecting = false;
            }
        }
        state.chat = self.chat_state(hud, inputs.chat.as_ref());
        // Who killed the local player, while dead, for 5 s.
        state.killer = local.filter(|&l| hud.players[l].dead).and_then(|l| self.tally.last_death_of(l as i32)).filter(|d| d.at.elapsed() < Duration::from_secs(5)).and_then(|d| {
            let k = usize::try_from(d.killer).ok().filter(|&k| k > 0 && k < hud.players.len());
            let suicide = d.killer == d.victim || k.is_none();
            let shown = if suicide { d.victim } else { d.killer };
            let info = eng.player_info(shown)?;
            let number = hud.players.get(shown as usize).map_or(0, |p| p.teamnumber);
            let side = side_of(number);
            let knife = cs2_items::team_knife(inputs.loadout, side);
            let item = death_item(&d.weapon, knife).to_owned();
            let fight = k.filter(|_| !suicide).map_or_else(cs_plugin::Fight::default, |k| (inputs.fight)(k));
            let damage = |d: cs_plugin::Damage| cs2_hud::deathpanel::Damage { total: d.total, health: d.health, hits: d.hits };
            Some(cs2_hud::deathpanel::Killer {
                name: info.name.clone(),
                team: team_of(number),
                agent: inputs.loadout.filter(|_| info.thisplayer).map(|l| l.teams[side].agent.clone()),
                avatar: steam_avatar(eng, &info),
                weapon: (d.weapon == "knife").then(|| knife.token.to_owned()),
                // (The user's own name tag and counter are not on another player's gun.)
                dress: Dress { finish: dress(inputs.loadout, side, &item).finish, ..Default::default() },
                item,
                health: k.map(|k| hud.players[k].health).filter(|&h| h > 0).or(fight.health),
                taken: damage(fight.taken),
                given: damage(fight.given),
                suicide,
            })
        });
        state.death_notices = death_notices(hud, eng, local, &mut self.tally, inputs.loadout);
        // The held weapon as the newest command leaves it, when the HUD knows it as owned: a
        // switch shows at once, as CS2's predicted one does, not with `CurWeapon` a tick or a
        // ping later (the old one selected again in between, once the menu's pick closed).
        let held = inputs.weapon.filter(|id| shown.weapons.iter().any(|w| w.id == *id)).or(shown.weapon.map(|(id, _, _)| id));
        state.weapon_selection = weapon_selection(&shown, held, eng, cx.owned.defuser, inputs.loadout);
        // The list shows a second after what is owned or held changes (client.dll's sync shows
        // it and hides it at the time plus 1 s, 0xed1970), as well as while the original's menu
        // is open; a HUD time gone back (a new map) shows it no longer.
        let owned: Vec<i32> = shown.weapons.iter().map(|w| w.id).collect();
        if (&owned, held) != (&self.weapons_shown.0, self.weapons_shown.1) {
            self.weapons_shown = (owned, held, hud.time + 1.0);
        }
        let until = self.weapons_shown.2;
        state.weapon_selection.open |= (until - 1.0..until).contains(&hud.time);
        state.pain = shown.pain;
        state.menu = shown.menu.as_deref().map(cs2_hud::radio::lines);
        state.speakers = shown.speaking.iter().filter_map(|&i| eng.player_info(i as i32).map(|p| p.name.clone())).collect();
        // CS2's team counter (`sub_180ECFBC0`): the players' avatars; the alive counts in their
        // place only with `cl_teamcounter_playercount_instead_of_avatars` while the round is
        // played (not over, not in its freeze time) and the local player lives. More than
        // [`COUNTER_AVATARS`] on a side run over the radar: the counts then, whatever the round
        // (not in CS2, whose servers hold ten a side at most).
        state.team_counter.players = counter_players(hud, eng, local, &self.tally, inputs.loadout, &shown);
        let crowded = [true, false].into_iter().any(|ct| state.team_counter.players.iter().filter(|p| p.ct == ct).count() > COUNTER_AVATARS);
        state.team_counter.counts = crowded || (inputs.player_counts && shown.alive && view.freeze_over && !self.tally.round_over());
        let localize_arg = |a: String| if a.starts_with('#') { ((inputs.localize)(&a), a) } else { (a.clone(), a) };
        state.hint = shown.hint.as_ref().map(|text| {
            let (token, args) = self.hint.clone().unwrap_or_default();
            cs2_hud::alerts::Alert { token, args: args.into_iter().map(|a| { let (l, raw) = localize_arg(a); (raw, l) }).collect(), text: text.clone() }
        });
        state.progress = shown.progress.map(|p| {
            use cs2_hud::progress::Kind;
            let kind = match me {
                Some(l) if l.teamnumber == 2 && l.has_defuse_kit => Kind::Defuse,
                Some(l) if l.teamnumber == 2 => Kind::DefuseNoKit,
                _ => Kind::Plant,
            };
            cs2_hud::progress::Progress { elapsed: p.elapsed, total: p.total, kind }
        });
        // The round's end shows in CS2's panel for the original's restart delay (5 s).
        let local_team = view.local_team;
        state.win = self.tally.ended().filter(|(_, at)| at.elapsed() < Duration::from_secs(5)).map(|(winner, _)| cs2_hud::winpanel::Win {
            winner,
            lost: matches!(local_team, 1 | 2) && winner.is_some_and(|w| w != team_of(local_team)),
        });
        let round_end = |t: &str| state.win.is_some() && crate::tally::round_end(&format!("#{t}")).is_some();
        // The defuse's centre print is the progress bar's title.
        let defusing = |t: &str| (state.progress.is_some() && t.starts_with("Defusing_Bomb_With")) || round_end(t);
        state.alert = shown.centre.as_ref().filter(|_| !self.centre.as_ref().is_some_and(|(t, _)| defusing(t))).map(|text| {
            let (token, mut args) = self.centre.clone().unwrap_or_default();
            // CS2's "the bomb explodes in %s1 s" where the original sends no argument: the
            // server's `mp_c4timer` (the server rules').
            if token == "Bomb_Planted"
                && args.is_empty()
                && let Some(seconds) = self.server_rule("mp_c4timer")
            {
                args.push((seconds.round() as i32).to_string());
            }
            let args = args.into_iter().map(|a| (a.clone(), if a.starts_with('#') { (inputs.localize)(&a) } else { a })).collect();
            cs2_hud::alerts::Alert { token, args, text: text.clone() }
        });
        state.target_id = TargetId { line: shown.status.as_ref().filter(|_| inputs.target_id).map(|s| (s.text.clone(), Color([s.color[0], s.color[1], s.color[2], 1.0]))) };
        self.worker.update(state);
    }

    /// The last round's winner (1 T, 2 CT, 0 a draw) and when it ended, and whether the next has
    /// not started since.
    pub fn round_ended(&self) -> (Option<(i32, Instant)>, bool) {
        let team = |winner| match winner {
            Some(Team::Terrorist) => 1,
            Some(Team::Ct) => 2,
            _ => 0,
        };
        (self.tally.ended().map(|(winner, at)| (team(winner), at)), self.tally.round_over())
    }

    /// The number the connected server's public cvar `name` holds, once the server told it.
    pub fn server_rule(&self, name: &str) -> Option<f32> {
        self.rules.get(name).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite())
    }

    /// A chat line the client printed (`HudEngine::chat_line`) into the history: CS2's text for
    /// it, else the original's.
    pub fn chat_line(&mut self, p: &ChatPrint) {
        // The characters of a line other than letters, digits and ASCII, logged as their code
        // points (what servers pad their lines with).
        let odd = |s: &str| s.chars().any(|c| !c.is_ascii() && !c.is_alphanumeric());
        if odd(p.format) || p.args.iter().any(|a| odd(a)) {
            let points = |s: &str| s.chars().map(|c| if (c.is_ascii() && !c.is_control()) || c.is_alphanumeric() { c.to_string() } else { format!("<U+{:04X}>", u32::from(c)) }).collect::<String>();
            log::info!("chat line: {} | {}", points(p.format), p.args.iter().map(|a| points(a)).collect::<Vec<_>>().join(" | "));
        }
        let line = ChatLine { id: self.next_line, formats: cs2_formats(p.format), args: p.args.to_vec(), team: team_of(p.team), original: runs(p.line) };
        self.next_line += 1;
        self.chat.push_back((p.print, line, None));
        while self.chat.len() > CHAT_KEPT {
            self.chat.pop_front();
        }
    }

    /// The mouse wheel over the open chat: `notches` up scroll its history back.
    pub fn chat_scroll(&mut self, notches: i32) {
        let most = self.chat.len().saturating_sub(HISTORY);
        let by = notches.unsigned_abs() as usize * CHAT_WHEEL_LINES;
        self.chat_scroll = if notches > 0 { (self.chat_scroll + by).min(most) } else { self.chat_scroll.saturating_sub(by) };
    }

    /// The chat: the message mode's line (`typing`: to the team) as its entry edits it with the
    /// history as scrolled, else the lines of the prints the original shows; the caret blinks
    /// every half second from the last edit.
    fn chat_state(&self, hud: &Hud, typing: Option<&(bool, String)>) -> Chat {
        let (mut history, mut shown) = (Vec::new(), Vec::new());
        if typing.is_some() {
            let end = self.chat.len() - self.chat_scroll.min(self.chat.len());
            history = self.chat.range(end.saturating_sub(HISTORY)..end).map(|(_, l, _)| l.clone()).collect();
        } else {
            let mut prints: Vec<u32> = hud.chat_shown().collect();
            prints.dedup();
            shown = self.chat.iter().filter(|(p, _, _)| prints.contains(p)).map(|(_, l, _)| l.clone()).collect();
        }
        let selection = self.entry.selection();
        Chat {
            open: typing.is_some(),
            team: typing.is_some_and(|(team, _)| *team),
            typed: self.entry.text().to_owned(),
            caret_at: self.entry.caret(),
            selection: (selection.start, selection.end),
            caret: typing.is_some() && (self.caret_moved.elapsed().as_millis() / 500).is_multiple_of(2),
            history,
            shown,
        }
    }

    /// A window event while the chat line is open (the cursor where it leaves it): CS2's entry
    /// edits the line with the keyboard, the clipboard and the mouse, and the mouse selects in
    /// the history (Ctrl+C copying it); whether it took the event. Enter and Escape are the
    /// engine's, which sends or drops the line.
    pub fn chat_event(&mut self, event: &WindowEvent, line: &mut ChatEdit, cursor: (i32, i32), mods: ModifiersState) -> bool {
        self.entry.sync(line.typed);
        let taken = match event {
            WindowEvent::KeyboardInput { event: key, .. } if key.state == ElementState::Pressed => self.chat_key(key, mods, line.max_len),
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => self.chat_click(*state == ElementState::Pressed, cursor, mods.shift_key()),
            WindowEvent::CursorMoved { .. } => {
                if self.dragging
                    && let Some(at) = self.entry_hits.as_ref().and_then(|h| h.nearest(cursor.0))
                {
                    self.entry.move_to(at, true);
                    self.caret_moved = Instant::now();
                }
                if self.selecting
                    && let Some((anchor, _)) = self.history_selection
                    && let Some(place) = self.history_place(cursor, false)
                {
                    self.history_selection = Some((anchor, place));
                }
                false
            }
            _ => false,
        };
        if taken {
            self.caret_moved = Instant::now();
        }
        if self.entry.text() != line.typed.as_str() {
            self.entry.text().clone_into(line.typed);
        }
        taken
    }

    /// A key pressed in the entry (Ctrl+C copying the history's selection where there is one);
    /// whether it was the entry's. Any other of its keys ends the history's selection.
    fn chat_key(&mut self, key: &KeyEvent, mods: ModifiersState, max: usize) -> bool {
        // Ctrl+Alt is AltGr, which types.
        let (shortcut, word, extend) = (mods.control_key() && !mods.alt_key(), mods.control_key(), mods.shift_key());
        let letter = |code: KeyCode| shortcut && key.physical_key == PhysicalKey::Code(code);
        if letter(KeyCode::KeyC)
            && let Some(text) = self.history_text()
        {
            set_clipboard(&text);
            return true;
        }
        let e = &mut self.entry;
        match &key.logical_key {
            Key::Named(NamedKey::ArrowLeft) => e.step(false, word, extend),
            Key::Named(NamedKey::ArrowRight) => e.step(true, word, extend),
            Key::Named(NamedKey::Home) => e.move_to(0, extend),
            Key::Named(NamedKey::End) => e.move_to(e.text().len(), extend),
            Key::Named(NamedKey::Backspace) => e.erase(false, word),
            Key::Named(NamedKey::Delete) => e.erase(true, word),
            _ if letter(KeyCode::KeyA) => e.select_all(),
            _ if letter(KeyCode::KeyC) => set_clipboard(e.selected()),
            _ if letter(KeyCode::KeyX) => set_clipboard(&e.cut()),
            _ if letter(KeyCode::KeyV) => {
                if let Some(text) = clipboard_text() {
                    e.insert(&text, max);
                }
            }
            // What the key types; Ctrl's control codes type nothing.
            _ => match key.text_with_all_modifiers().filter(|t| t.chars().any(|c| !c.is_control())) {
                Some(text) => e.insert(text, max),
                None => return false,
            },
        }
        self.history_selection = None;
        true
    }

    /// The left button: in the entry, down places the caret (Shift: grows the selection) and
    /// starts a drag, a second click there selects the word; in the history, down starts a
    /// selection there (Shift: moves the selection's end) and a drag, a second click selects the
    /// word; up ends the drag. Whether it was the chat's.
    fn chat_click(&mut self, down: bool, at: (i32, i32), extend: bool) -> bool {
        if !down {
            let (entry, history) = (std::mem::take(&mut self.dragging), std::mem::take(&mut self.selecting));
            return entry || history;
        }
        let double = self.last_click.is_some_and(|(t, p)| t.elapsed() < DOUBLE_CLICK && (p.0 - at.0).abs() <= DOUBLE_CLICK_SIZE && (p.1 - at.1).abs() <= DOUBLE_CLICK_SIZE);
        if let Some(place) = self.entry_hits.as_ref().filter(|h| h.contains(at.0, at.1)).and_then(|h| h.nearest(at.0)) {
            self.history_selection = None;
            if double {
                self.entry.select_word(place);
                self.last_click = None;
            } else {
                self.entry.move_to(place, extend);
                self.dragging = true;
                self.last_click = Some((Instant::now(), at));
            }
            return true;
        }
        let Some(place) = self.history_place(at, true) else { return false };
        let caret = self.entry.caret();
        self.entry.move_to(caret, false);
        if double {
            self.history_selection = Some(self.history_word(place).unwrap_or((place, place)));
            self.last_click = None;
        } else {
            let anchor = self.history_selection.filter(|_| extend).map_or(place, |(anchor, _)| anchor);
            self.history_selection = Some((anchor, place));
            self.selecting = true;
            self.last_click = Some((Instant::now(), at));
        }
        true
    }

    /// The history's place at `(x, y)` on the screen as last drawn: on a line there (`strict`),
    /// else on the line nearest it.
    fn history_place(&self, (x, y): (i32, i32), strict: bool) -> Option<Place> {
        let mut rows = self.history_hits.iter().flat_map(|h| h.rows.iter().map(move |r| (h.tag, r)));
        let (tag, row) = if strict {
            rows.find(|(_, r)| r.contains(x, y))?
        } else {
            rows.min_by_key(|(_, r)| if y < r.y { r.y - y } else { (y - (r.y + r.h - 1)).max(0) })?
        };
        Some((tag, row.nearest(x)?))
    }

    /// The word of a history line around `place` (characters but spaces).
    fn history_word(&self, (tag, at): Place) -> Option<(Place, Place)> {
        let text = &self.history_hits.iter().find(|h| h.tag == tag)?.text;
        let start = text.get(..at)?.char_indices().rev().take_while(|(_, c)| !c.is_whitespace()).last().map_or(at, |(i, _)| i);
        let end = text.get(at..)?.char_indices().find(|(_, c)| c.is_whitespace()).map_or(text.len(), |(i, _)| at + i);
        (start < end).then_some(((tag, start), (tag, end)))
    }

    /// The history's selection from its start to its end; none when empty.
    fn history_range(&self) -> Option<(Place, Place)> {
        let (a, b) = self.history_selection?;
        (a != b).then(|| if a < b { (a, b) } else { (b, a) })
    }

    /// The history's selected text: each line's part as drawn, a line apiece.
    fn history_text(&self) -> Option<String> {
        let (a, b) = self.history_range()?;
        let first = self.chat.front()?.1.id;
        let parts: Vec<&str> = (a.0..=b.0)
            .filter_map(|id| {
                let text = self.chat.get(usize::try_from(id.checked_sub(first)?).ok()?)?.2.as_deref()?;
                let (from, to) = (if id == a.0 { a.1 } else { 0 }, if id == b.0 { b.1 } else { text.len() });
                text.get(from..to)
            })
            .collect();
        Some(parts.join("\n")).filter(|t| !t.is_empty())
    }

    /// The history's selection over its lines as last drawn.
    fn draw_history_selection(&self, screen: &mut Screen) {
        let Some((a, b)) = self.history_range() else { return };
        let [r, g, bl, al] = HISTORY_SELECTION;
        for h in self.history_hits.iter().filter(|h| (a.0..=b.0).contains(&h.tag)) {
            let (from, to) = (if h.tag == a.0 { a.1 } else { 0 }, if h.tag == b.0 { b.1 } else { h.text.len() });
            for row in &h.rows {
                let (Some(&(start, _)), Some(&(end, _))) = (row.stops.first(), row.stops.last()) else { continue };
                let (lo, hi) = (from.max(start), to.min(end));
                let x_of = |at: usize| row.stops.iter().find(|&&(i, _)| i == at).map(|&(_, x)| x);
                if lo < hi
                    && let (Some(x0), Some(x1)) = (x_of(lo), x_of(hi))
                {
                    screen.fill_rgba_blend(x0, row.y, x1 - x0, row.h, r, g, bl, al);
                }
            }
        }
    }

    /// Input on the buy menu; its commands go to `send`. Whether it closes.
    pub fn buy_input(&mut self, input: &MenuInput, send: &mut dyn FnMut(&str)) -> bool {
        self.buy.input(input, send)
    }

    /// A click on the spectator bar: an arrow or an item picks (the original's bar acting on
    /// it), a choice opens or closes its menu, an item with a menu of its own opens that; a
    /// click elsewhere closes the open menu, or passes on.
    pub fn spec_input(&mut self, input: &MenuInput) -> MenuAction {
        use cs2_hud::specbar::{NEXT, OPEN, PREV};
        let MenuInput::Click(x, y) = *input else { return MenuAction::Pass };
        let Some(action) = self.spec_buttons.iter().find(|b| b.contains(x, y)).map(|b| b.action) else {
            return if self.spec_open.take().is_some() { MenuAction::Stay } else { MenuAction::Pass };
        };
        match action {
            PREV | NEXT => MenuAction::Press(if action == NEXT { "next" } else { "prev" }.to_owned()),
            a if a & !0xff == OPEN => {
                let c = (a & 0xff) as usize;
                self.spec_open = if self.spec_open.is_some_and(|(o, _)| o == c) { None } else { Some((c, 0)) };
                MenuAction::Stay
            }
            a => {
                let (c, m, i) = (((a >> 16) & 0xf) as usize, ((a >> 8) & 0xff) as usize, (a & 0xff) as usize);
                let cascade = self.spec_bar.as_ref().and_then(|b| b.choices.get(c)?.menus.get(m)?.get(i)?.cascade);
                match cascade {
                    Some(sub) => {
                        self.spec_open = Some((c, sub));
                        MenuAction::Stay
                    }
                    None => {
                        self.spec_open = None;
                        MenuAction::Press(format!("{c} {m} {i}"))
                    }
                }
            }
        }
    }

    /// The interface's sounds since the last call: the panels' and the buy menu's.
    /// The local player plays in a team (T or CT): dead, the spectator bar does not open, as
    /// CS2 has none.
    pub fn in_team(&self) -> bool {
        self.in_team
    }

    pub fn take_sounds(&mut self) -> Vec<String> {
        self.sounds.extend(self.buy.take_sounds().into_iter().map(str::to_owned));
        std::mem::take(&mut self.sounds)
    }

    /// Input on the team select menu: what it does.
    pub fn team_input(&self, input: &MenuInput) -> MenuAction {
        self.team.input(input)
    }

    /// Input on the class menu or a text window: what it does.
    pub fn window_input(&self, input: &MenuInput) -> MenuAction {
        self.windows.input(input)
    }

    /// Where the MOTD's page shows over its window, while it does.
    pub fn motd_page_rect(&self) -> Option<(i32, i32, i32, i32)> {
        self.windows.page_rect()
    }

    /// Shows what the HUD's thread drew since the last call.
    pub fn receive(&mut self, renderer: &mut Renderer) {
        let Some((mut update, painted)) = self.worker.take_drawn() else { return };
        self.sounds.append(&mut update.sounds);
        let (rows, buttons) = std::mem::take(&mut update.buttons).into_iter().partition(cs2_hud::scoreboard::is_row);
        self.scoreboard_rows = rows;
        self.spec_buttons = buttons.iter().filter(|b| (cs2_hud::specbar::PREV..cs2_hud::specbar::PICK + 0x00ff_ffff).contains(&b.action)).copied().collect();
        self.team.set_buttons(&buttons);
        self.windows.set_buttons(&buttons);
        self.buy.set_buttons(buttons);
        self.entry_hits = update.text_entry.take();
        // The history's lines as drawn, their text kept with them (to copy once scrolled away).
        self.history_hits = std::mem::take(&mut update.text_labels);
        if let Some(first) = self.chat.front().map(|(_, l, _)| l.id) {
            for h in &self.history_hits {
                if let Some((_, _, text)) = h.tag.checked_sub(first).and_then(|k| usize::try_from(k).ok()).and_then(|k| self.chat.get_mut(k))
                    && text.as_deref() != Some(h.text.as_str())
                {
                    *text = Some(h.text.clone());
                }
            }
        }
        self.frames.receive(renderer, painted);
    }

    /// The elements as last drawn at `layer`: those standing in for HUD elements under the
    /// original's text still drawn, in the order the HUD layout paints them (the chat over the
    /// voice status), with the chat history's selection over them; those standing in for the
    /// viewport's panels ([`VIEWPORT`]) over it — each the blurred world under it, then what
    /// blends, then what adds, both in linear light as Panorama blends.
    pub fn draw(&self, screen: &mut Screen, layer: HudLayer) {
        match layer {
            HudLayer::Elements => {
                self.frames.draw(screen, self.frames.order().iter().copied().filter(|&k| ELEMENTS.get(k).is_some_and(|e| !VIEWPORT.contains(e))));
                self.draw_history_selection(screen);
            }
            HudLayer::Viewport => self.frames.draw(screen, VIEWPORT.iter().filter_map(|v| ELEMENTS.iter().position(|e| e == v))),
        }
    }

    /// The boxes of the [`FIXED`] elements shown, as last drawn.
    pub fn boxes(&self) -> Vec<[i32; 4]> {
        FIXED.iter().filter_map(|f| ELEMENTS.iter().position(|e| e == f)).filter_map(|k| self.frames.bounds(k)).collect()
    }

    /// The death panel's box while it shows, as last drawn.
    pub fn death_panel(&self) -> Option<[i32; 4]> {
        self.frames.bounds(ELEMENTS.iter().position(|e| *e == cs2_hud::DEATH_PANEL)?)
    }

    /// The radar map of the level's overview `o`, its image loaded once (`cle_LoadMapSprite`'s
    /// formats: an 8-bit BMP or a TGA); `None` without one or when it does not load (logged
    /// once).
    fn radar_map(&mut self, o: &Overview, fs: &FileSystem) -> Option<RadarMap> {
        if self.overview.as_ref().is_none_or(|(seen, _)| seen != o) {
            let image = o.layer.as_ref().map(|(image, _)| image.to_ascii_lowercase()).filter(|i| !i.is_empty());
            let decoded = image.as_deref().and_then(|lower| {
                let decoded = if lower.ends_with(".bmp") {
                    fs.read(lower).ok().and_then(|d| decode_map_bmp(&d))
                } else if lower.ends_with(".tga") {
                    gs_assets::RgbaImage::load(fs, lower).ok().map(|i| (i.width, i.height, i.pixels))
                } else {
                    None
                };
                if decoded.is_none() {
                    log::warn!("CS2 radar: {lower} did not load");
                }
                decoded
            });
            let map = decoded.zip(image).map(|((width, height, rgba), name)| RadarMap {
                name,
                zoom: o.zoom,
                origin: [o.origin[0], o.origin[1]],
                rotated: o.rotated,
                image: Arc::new(MapImage { width, height, rgba }),
            });
            self.overview = Some((o.clone(), map));
        }
        self.overview.as_ref().and_then(|(_, map)| map.clone())
    }
}

/// A chat line as the original colours it, in runs of one colour (its control characters left
/// out).
fn runs(line: &[(char, [i32; 3])]) -> Vec<(String, Color)> {
    let mut runs: Vec<(String, Color)> = Vec::new();
    for &(c, rgb) in line.iter().filter(|(c, _)| *c as u32 >= 32) {
        let color = Color([rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0, 1.0]);
        match runs.last_mut() {
            Some((run, last)) if *last == color => run.push(c),
            _ => runs.push((c.to_string(), color)),
        }
    }
    runs
}

/// CS2's formats for a line whose message gave `format`: CS2's chat formats themselves
/// (`#Cstrike_Chat_All`), a team join as CS2 words it (`#Cstrike_game_join_ct`), the original's
/// other game texts as CS2 has them (`#Cstrike_TitlesTXT_Game_radio`); none for plain text.
fn cs2_formats(format: &str) -> Vec<String> {
    let Some(name) = format.trim_end_matches(['\r', '\n']).strip_prefix('#') else { return Vec::new() };
    let mut formats = Vec::new();
    if let Some(team) = name.strip_prefix("Game_join_") {
        formats.push(format!("#Cstrike_game_join_{team}"));
    }
    formats.push(if name.starts_with("Cstrike_") { format!("#{name}") } else { format!("#Cstrike_TitlesTXT_{name}") });
    formats
}

/// What CS2's radar shows when the original's would draw (`CHudHealth::Draw`'s conditions — the
/// health shown, in first person, with a suit — with `drawradar` and `DrawRadar`'s living local
/// player, `local`): the teammates and bomb `DrawRadar` shows, a teammate's view while its
/// entity is current (the last packet carried it, as it carried the local player).
fn radar(hud: &Hud, eng: &dyn HudEngine, local: Option<usize>, map: Option<RadarMap>) -> Radar {
    let Some(local) = local.filter(|_| hud.draw_radar) else { return Radar::default() };
    let me = &hud.players[local];
    if me.dead {
        return Radar::default();
    }
    let now = eng.entity(local as i32).map(|e| e.msg_time);
    let players = (1..33.min(hud.players.len()))
        .filter(|&i| i != local && !hud.players[i].dead && hud.players[i].teamname == me.teamname)
        .map(|i| {
            let p = &hud.players[i];
            let current = eng.entity(i as i32).filter(|e| e.player && now.is_some_and(|t| (t - e.msg_time).abs() < 0.2));
            match current {
                Some(e) => RadarPlayer { origin: e.origin, yaw: Some(e.angles[1]), team: team_of(p.teamnumber) },
                None => RadarPlayer { origin: p.origin, yaw: None, team: team_of(p.teamnumber) },
            }
        })
        .collect();
    // The bomb (slot 33) for Terrorists once `BombDrop` placed it; planted once it hid the timer.
    let bomb = hud.players.get(33).filter(|b| me.teamnumber == 1 && b.radarflashes > 0).map(|b| RadarBomb { origin: b.origin, planted: !hud.show_timer });
    Radar {
        visible: true,
        map,
        origin: hud.state.origin,
        yaw: hud.state.angles[1],
        team: team_of(me.teamnumber),
        players,
        bomb,
        location: me.location.clone(),
    }
}

/// The loadout's team index for team `number` (`TeamInfo`: 1 T, else CT).
fn side_of(number: i32) -> usize {
    if number == 1 { cs2_items::loadout::T } else { cs2_items::loadout::CT }
}

/// The finish, the counter and the name tag team `side` has on the CS2 item with equipment icon
/// `icon` (the item's name without `weapon_`) as `loadout` has it.
fn dress(loadout: Option<&cs2_items::Loadout>, side: usize, icon: &str) -> Dress {
    let Some(team) = loadout.and_then(|l| l.teams.get(side)) else { return Dress::default() };
    let item = format!("weapon_{icon}");
    Dress {
        finish: team.skins.get(&item).map(|s| s.paint.clone()),
        stat_trak: team.stat_trak.contains(&item),
        knife: cs2_items::KNIVES.iter().any(|k| k.item == item),
        name_tag: team.name_tags.get(&item).cloned(),
    }
}

/// The CS2 item standing in for a death message's weapon (`knife`: the killer's team's knife as
/// the loadout has it, the world's icon).
fn death_item<'a>(weapon: &'a str, knife: &'static cs2_items::Knife) -> &'a str {
    match weapon {
        "knife" => knife.icon(),
        "worldspawn" => "world",
        w => cs2_items::stand_in_item(w).unwrap_or(w),
    }
}

/// The kill feed from the deaths `tally` keeps: each shown for `huddeathnotice.css`'s lifetime
/// (longer for the local player's), then fading; names and teams from the client, the weapon as
/// the CS2 item standing in for it (the knife the killer's team carries in `loadout`). As
/// `CCSGO_HudDeathNotice` reads a death: none killing (the world) or oneself is a suicide, the
/// victim's name then in the killer's place in the killer's colour (none for the world).
fn death_notices(hud: &Hud, eng: &dyn HudEngine, local: Option<usize>, tally: &mut Match, loadout: Option<&cs2_items::Loadout>) -> DeathNotices {
    use cs2_hud::deathnotice::{FADE_OUT, LIFETIME, LOCAL_LIFETIME_MOD};
    let local = local.map(|l| l as i32);
    let lifetime = |d: &Death| if local.is_some_and(|l| d.killer == l || d.victim == l) { LIFETIME * LOCAL_LIFETIME_MOD } else { LIFETIME };
    let team = |n: i32| usize::try_from(n).ok().and_then(|n| hud.players.get(n)).map_or(0, |p| p.teamnumber);
    let who = |n: i32| {
        let info = eng.player_info(n)?;
        Some(Who { name: info.name, team: matches!(team(n), 1 | 2).then(|| team_of(team(n))), bot: info.bot })
    };
    let notices = tally
        .deaths(|d| d.at.elapsed().as_secs_f32() < lifetime(d) + FADE_OUT)
        .iter()
        .filter_map(|d| {
            let victim = who(d.victim)?;
            let killer = who(d.killer);
            let suicide = d.killer == d.victim || killer.is_none();
            let item = death_item(&d.weapon, cs2_items::team_knife(loadout, side_of(team(d.killer))));
            Some(Notice {
                id: d.id,
                attacker: if suicide { Some(Who { team: killer.and_then(|k| k.team), ..victim.clone() }) } else { killer },
                victim,
                weapon: Some(format!("panorama/images/icons/equipment/{item}.vsvg")),
                headshot: d.headshot,
                suicide,
                local_killer: !suicide && local == Some(d.killer),
                local_victim: local == Some(d.victim),
                fading: d.at.elapsed().as_secs_f32() >= lifetime(d),
            })
        })
        .collect();
    DeathNotices { notices }
}

/// The weapon selection: the weapons owned as the CS2 items standing in for them, dressed as
/// the shown player's team has them in `loadout` (the knife the team carries there), the one
/// `held`, the weapon menu's pick while it is open, the slots' keys (`slot1`…), the grenades
/// one can carry as pips, the defuse kit.
fn weapon_selection(shown: &HudSnapshot, held: Option<i32>, eng: &dyn HudEngine, kit: bool, loadout: Option<&cs2_items::Loadout>) -> WeaponSelection {
    let side = side_of(shown.team);
    let knife = cs2_items::team_knife(loadout, side);
    let picked = shown.weapon_menu.and_then(|m| m.selected);
    let weapons = shown
        .weapons
        .iter()
        .filter_map(|w| {
            let (icon, token) = cs2_weapon(w.id, knife)?;
            let dress = dress(loadout, side, icon);
            let icon = (!icon.is_empty()).then(|| format!("panorama/images/icons/equipment/{icon}.vsvg"));
            Some(Weapon { slot: w.slot, icon, name: token.to_owned(), dress, count: w.count, picked: picked == Some(w.id), held: held == Some(w.id) })
        })
        .collect();
    let bindings: [String; SLOTS] = std::array::from_fn(|k| eng.key_for_binding(&format!("slot{}", k + 1)).map(gs_console::keys::key_name).unwrap_or_default());
    WeaponSelection { weapons, open: shown.weapon_menu.is_some(), bindings, max_grenades: shown.grenade_capacity.max(0) as u32, kit, bomb_zone: shown.in_bomb_zone }
}

/// The seconds left to buy in, as the original's `CanPlayerBuy` counts them: `mp_buytime`
/// minutes from the round's start (the freeze time's end; the round timer counts down the
/// freeze time, then `mp_roundtime` minutes). `None` past it or before the server's rules came.
fn buy_time_left(hud: &Hud, freeze_over: bool, rules: &ServerRules) -> Option<u32> {
    let minutes = |name| rules.get(name).and_then(|v| v.trim().parse::<f32>().ok());
    let end = hud.round_time_end();
    let start = if freeze_over { end - minutes("mp_roundtime")? * 60.0 } else { end };
    let left = start + minutes("mp_buytime")? * 60.0 - hud.time;
    (left > 0.0).then(|| left.ceil() as u32)
}

/// The CTs and the Terrorists alive, as many as the timeline has pips for.
fn living(hud: &Hud, eng: &dyn HudEngine) -> (u8, u8) {
    let of = |team: i32| (1..hud.players.len().min(65)).filter(|&i| hud.players[i].teamnumber == team && !hud.players[i].dead && eng.player_info(i as i32).is_some()).count().min(5) as u8;
    (of(2), of(1))
}

/// The match's rounds for the scoreboard's timeline: the server's `mp_maxrounds` and
/// `mp_winlimit` (the original's round count and the wins that end the match early), the rounds
/// `tally` recorded.
fn timeline(tally: &Match, rules: &ServerRules) -> Timeline {
    let rule = |name| rules.get(name).and_then(|v| v.trim().parse::<f32>().ok()).map_or(0, |v| v.max(0.0) as u32);
    Timeline { max_rounds: rule("mp_maxrounds"), wins_to_clinch: rule("mp_winlimit"), rounds: tally.rounds().to_vec() }
}

/// What CS2's scoreboard shows while the original's would: its rows (`UpdatePlayerInfo`: the
/// attributes as the local team sees them; a VIP has no CS2 image), the local player's money and
/// a teammate's the server sends, the local player's agent from the `loadout`, the players'
/// Steam avatars, the headshot shares `tally` keeps, the teams' scores, the time since the level
/// started and the [`timeline`].
fn scoreboard(hud: &Hud, eng: &dyn HudEngine, local: Option<usize>, (tally, rules): (&Match, &ServerRules), loadout: Option<&cs2_items::Loadout>, ours: &[usize]) -> Scoreboard {
    if !hud.viewport.scoreboard_shown() {
        return Scoreboard::default();
    }
    let local_team = local.map_or(0, |l| hud.players[l].teamnumber);
    let local_dead = local.is_some_and(|l| hud.players[l].dead);
    let mut players = Vec::new();
    // Slot 64 is never shown.
    for i in 1..(eng.max_clients().clamp(0, 64) as usize).min(hud.players.len()) {
        let Some(info) = eng.player_info(i as i32) else { continue };
        let p = &hud.players[i];
        let status = if p.dead {
            Status::Dead
        } else if p.has_c4 && (local_team <= 1 || local_dead) {
            Status::Bomb
        } else if p.has_defuse_kit && (local_team == 0 || local_team == 2 || local_dead) {
            Status::Defuser
        } else {
            Status::None
        };
        let money = if info.thisplayer { Some(hud.view_state(eng).money) } else { (p.account >= 0 && p.teamnumber == local_team).then_some(p.account) };
        let team = matches!(p.teamnumber, 1 | 2).then(|| team_of(p.teamnumber));
        let agent = loadout.filter(|_| info.thisplayer && team.is_some()).map(|l| l.teams[if p.teamnumber == 1 { cs2_items::loadout::T } else { cs2_items::loadout::CT }].agent.clone());
        let headshots = Some(tally.headshots(i));
        let avatar = steam_avatar(eng, &info);
        let voice = (!info.thisplayer && !info.bot && eng.player_unique_id(i as i32).is_some()).then(|| Voice { player: i as u8, muted: hud.voice_muted(i as i32, eng) });
        players.push(ScorePlayer { name: info.name.clone(), team, kills: p.frags, deaths: p.deaths, ping: info.ping, bot: info.bot, status, money, local: info.thisplayer, ours: ours.contains(&i), agent, avatar, headshots, voice });
    }
    let count = |team: Team, alive: bool| players.iter().filter(|p| p.team == Some(team) && (!alive || p.status != Status::Dead)).count() as i32;
    let (t_score, ct_score) = hud.viewport.team_scores();
    let level = eng.level_name();
    Scoreboard {
        visible: true,
        ct: TeamScore { score: ct_score, alive: count(Team::Ct, true), total: count(Team::Ct, false) },
        t: TeamScore { score: t_score, alive: count(Team::Terrorist, true), total: count(Team::Terrorist, false) },
        players,
        server: hud.viewport.server_name().to_owned(),
        map: level.trim_start_matches("maps/").trim_end_matches(".bsp").to_owned(),
        game_time: {
            let seconds = hud.time.max(0.0) as u32;
            format!("{}:{:02}", seconds / 60, seconds % 60)
        },
        timeline: timeline(tally, rules),
        music_kit: None,
        mouse: None,
        wheel: 0,
        hover: None,
    }
}

/// The players of the Terrorists, then of the CTs, by slot (`AddToTeamSelectPlayerList`): the
/// local player's agent from the `loadout`, the players' Steam avatars.
fn teams(hud: &Hud, eng: &dyn HudEngine, loadout: Option<&cs2_items::Loadout>) -> [Vec<Teammate>; 2] {
    let mut teams: [Vec<Teammate>; 2] = Default::default();
    for i in 1..(eng.max_clients().clamp(0, 64) as usize).min(hud.players.len()) {
        let Some(info) = eng.player_info(i as i32) else { continue };
        let number = hud.players[i].teamnumber;
        if !matches!(number, 1 | 2) {
            continue;
        }
        let side = if number == 1 { cs2_items::loadout::T } else { cs2_items::loadout::CT };
        let agent = loadout.filter(|_| info.thisplayer).map(|l| l.teams[side].agent.clone());
        teams[(number - 1) as usize].push(Teammate { name: info.name.clone(), bot: info.bot, agent, avatar: steam_avatar(eng, &info) });
    }
    teams
}

/// The Steam avatar of the player `info` tells of, once Steam has it.
fn steam_avatar(eng: &dyn HudEngine, info: &PlayerInfo) -> Option<SteamAvatar> {
    eng.avatar(info.steam_id).map(|a| SteamAvatar { steam_id: info.steam_id, width: a.width, height: a.height, rgba: a.rgba })
}

/// The team counter's players, the CTs' and the Terrorists' by player number [the order an
/// assumption]: the local player (its health the only one known), dead, a bot, speaking, the
/// bomb and a defuse kit as the scoreboard shows them to the local side, the round's kills, on
/// the local player's side, the Steam avatar and the local player's agent from the `loadout`.
fn counter_players(hud: &Hud, eng: &dyn HudEngine, local: Option<usize>, tally: &Match, loadout: Option<&cs2_items::Loadout>, shown: &HudSnapshot) -> Vec<CounterPlayer> {
    let local_team = local.map_or(0, |l| hud.players[l].teamnumber);
    let local_dead = local.is_some_and(|l| hud.players[l].dead);
    let mut players = Vec::new();
    for i in 1..(eng.max_clients().clamp(0, 64) as usize).min(hud.players.len()) {
        let p = &hud.players[i];
        if !matches!(p.teamnumber, 1 | 2) {
            continue;
        }
        let Some(info) = eng.player_info(i as i32) else { continue };
        let ct = p.teamnumber == 2;
        let agent = loadout.filter(|_| info.thisplayer).map(|l| l.teams[if ct { cs2_items::loadout::CT } else { cs2_items::loadout::T }].agent.clone());
        players.push(CounterPlayer {
            ct,
            local: info.thisplayer,
            dead: p.dead,
            bot: info.bot,
            speaking: shown.speaking.contains(&i),
            c4: !p.dead && p.has_c4 && (local_team <= 1 || local_dead),
            defuser: !p.dead && p.has_defuse_kit && (local_team == 0 || local_team == 2 || local_dead),
            health: if info.thisplayer && !p.dead { shown.health } else { 0 },
            kills: tally.round_kills(i),
            ours: p.teamnumber == local_team,
            avatar: steam_avatar(eng, &info),
            agent,
        });
    }
    players
}

fn team_of(number: i32) -> Team {
    match number {
        1 => Team::Terrorist,
        2 => Team::Ct,
        _ => Team::None,
    }
}

/// The elements' state from the client HUD's (the radar and scoreboard left out); `life` gives
/// the kills since the spawn and a defused bomb, `hud_color` is CS2's `cl_hud_color`.
fn hud_state(state: &HudSnapshot, life: &Life, hud_color: i32, (width, height): (u32, u32)) -> State {
    let team = team_of(state.team);
    let health_ammo = HealthAmmo { active: state.alive, health: state.health, armor: state.armor, helmet: state.helmet, team, weapon: state.weapon.map_or(0, |w| w.0), ammo: ammo(state.weapon), kills: life.kills.clone(), spectated: None, bar: false };
    let money = Money { visible: state.money.is_some(), amount: state.money.unwrap_or(0), in_buy_zone: state.in_buy_zone };
    let team_counter = state.counter.map_or_else(TeamCounter::default, |c| TeamCounter {
        visible: true,
        time_left: c.time_left,
        ct_score: c.scores.0,
        t_score: c.scores.1,
        ct_alive: c.alive.0,
        t_alive: c.alive.1,
        bomb: match c.bomb_planted {
            _ if life.bomb_defused => Bomb::Defused,
            Some(interval) => Bomb::Planted { interval },
            None => Bomb::None,
        },
        // The players and the counts' mode: `Cs2Hud::send`'s.
        ..TeamCounter::default()
    });
    State { width, height, health_ammo, money, team_counter, hud_color: hud_color.clamp(0, 11) as u8, ..State::default() }
}

/// The counters: knives and the bomb show none, grenades their count, guns their clip of the
/// weapon's `max_clip` and reserve.
fn ammo(weapon: Option<(i32, i32, i32)>) -> Ammo {
    match weapon {
        None | Some((id::KNIFE | id::C4, _, _)) => Ammo::None,
        Some((id::HEGRENADE | id::FLASHBANG | id::SMOKEGRENADE, _, count)) => Ammo::Count(count),
        Some((weapon, clip, reserve)) => match cs_client::weapons::item(weapon).filter(|i| i.max_clip > 0) {
            Some(info) => Ammo::Clip { clip: clip.max(0), max_clip: info.max_clip, reserve, icon: reserve_icon(weapon) },
            None => Ammo::None,
        },
    }
}

/// The reserve icon CS2's client gives the weapon in its place (`client.dll`: shotguns whose
/// reserve is not counted in clips get shells; the M249 and Negev a box; the AK-47 and P90
/// their own magazines; the rest a magazine).
fn reserve_icon(weapon: i32) -> ReserveIcon {
    match weapon {
        id::M3 | id::XM1014 => ReserveIcon::ShotgunShell,
        id::M249 => ReserveIcon::Box,
        id::P90 => ReserveIcon::P90,
        id::AK47 => ReserveIcon::BananaMag,
        _ => ReserveIcon::Magazine,
    }
}

/// The clipboard's text set (an empty selection copies nothing).
fn set_clipboard(text: &str) {
    if text.is_empty() {
        return;
    }
    if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_text(text)) {
        log::warn!("CS2 chat: clipboard: {e}");
    }
}

/// The clipboard's text, when it holds text.
fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().and_then(|mut c| c.get_text()).map_err(|e| log::debug!("CS2 chat: clipboard: {e}")).ok()
}
