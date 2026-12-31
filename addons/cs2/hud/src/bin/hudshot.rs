//! Draws the CS2 HUD elements into a PNG the size of a screen, to compare with the game.
//!
//! `hudshot <out.png> [width height] [--tree] [--kills=N] [--at=SECONDS] [--radar=OVERVIEW]`
//! (`--spectate`: watching a player, `--health=N`: theirs told; `--specbar`: the spectator bar
//! open; `--death`: killed by one, `--given=N`: hit by the player for that):
//! a player with a rifle, then a moment later hit, firing and with `N` kills this round, drawn
//! `SECONDS` after that (mid-animation; 1 by default). `--tree` prints the elements' panels as
//! laid out. `--radar` shows the radar over an original overview (`.../overviews/<map>.txt`)
//! with a few teammates and a planted bomb. `--teamselect` shows the team select menu with a
//! few players, the CTs hovered and a failed join. `--win`, `--alert` and `--hint=TEXT` (`--hint`:
//! a short one) come with the hit, so the win panel, the alert and the hint animate in.
//! `--scoreboard` shows the scoreboard, a player muted; with `--mouse=N` the mouse is on it, the
//! row of player `N` (1 to 7) hovered. Text is in `--language=` (`russian`; English by default).

use std::process::ExitCode;
use std::sync::Arc;

use cs2_hud::controllers::{Ammo, HealthAmmo, Kill, Money, ReserveIcon, Team, TeamCounter, Watched};
use cs2_hud::buymenu::{BuyItem, BuyMenu, ItemState};
use cs2_hud::chat::{Chat, ChatLine};
use cs2_hud::radar::{MapImage, Radar, RadarBomb, RadarMap, RadarPlayer};
use cs2_hud::scoreboard::{ScorePlayer, Scoreboard, Status, TeamScore, Voice};
use cs2_panorama::tree::Tree;
use cs2_hud::worker::{ELEMENTS, State, Views, apply};
use cs2_panorama::Panorama;

/// Warnings and errors to the standard error (a scene's system that did not load, …).
struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
    }

    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("{}: {}", r.level(), r.args());
        }
    }

    fn flush(&self) {}
}

fn main() -> ExitCode {
    if log::set_logger(&Stderr).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().find_map(|a| a.strip_prefix(&format!("--{name}="))).and_then(|v| v.parse::<f64>().ok());
    let tree = args.iter().any(|a| a == "--tree");
    let kills = flag("kills").unwrap_or(0.0) as usize;
    let at = flag("at").unwrap_or(1.0);
    let args: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let Some(out) = args.first() else {
        eprintln!("usage: hudshot <out.png> [width height] [--tree] [--kills=N] [--at=SECONDS]");
        return ExitCode::FAILURE;
    };
    let width = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(1920u32);
    let height = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1080u32);
    match run(out, (width, height), kills, at, tree) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hudshot: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(out: &str, (width, height): (u32, u32), kills: usize, at: f64, print: bool) -> Result<(), String> {
    let language = std::env::args().find_map(|a| a.strip_prefix("--language=").map(str::to_owned)).unwrap_or_else(|| "english".to_owned());
    let number = |name: &str| std::env::args().find_map(|a| a.strip_prefix(&format!("--{name}=")).and_then(|v| v.parse::<i32>().ok()));
    let mut hud = Panorama::load(&language).map_err(|e| e.to_string())?;
    for token in std::env::args().filter_map(|a| a.strip_prefix("--token=").map(str::to_owned)) {
        println!("#{token} = {:?}", hud.text(&token));
    }
    let mut screen = hud.document(cs2_hud::HUD_LAYOUT, &ELEMENTS, &cs2_hud::SNIPPET_LAYOUTS, cs2_hud::CSS).map_err(|e| e.to_string())?;
    if screen.elements.iter().any(Option::is_none) {
        return Err("the HUD layout lacks an element's panel".to_owned());
    }
    let mut views = Views::new(&mut screen, cs2_hud::econ::Econ::load(hud.vpk()));
    let rifle = |clip| Ammo::Clip { clip, max_clip: 30, reserve: 90, icon: ReserveIcon::BananaMag };
    // `--swap`: the AK-47 picked half a second before the event, the USP-S drawn then.
    let swap = std::env::args().any(|a| a == "--swap");
    let pickup = swap || std::env::args().any(|a| a == "--pickup");
    let calm = State {
        width,
        height,
        health_ammo: HealthAmmo { active: true, health: 100, armor: 100, helmet: true, team: Team::Ct, weapon: 28, ammo: rifle(30), kills: vec![], spectated: None, bar: false },
        money: Money { visible: true, amount: 800, in_buy_zone: true },
        team_counter: TeamCounter { visible: true, time_left: Some(95), ct_score: 3, t_score: 7, ct_alive: 5, t_alive: 4, players: counter_players(), counts: std::env::args().any(|a| a == "--counts"), ..TeamCounter::default() },
        radar: match std::env::args().find_map(|a| a.strip_prefix("--radar=").map(str::to_owned)) {
            Some(path) => radar(&path)?,
            None => Radar::default(),
        },
        scoreboard: if std::env::args().any(|a| a == "--scoreboard") { scoreboard() } else { Scoreboard::default() },
        buy_menu: if std::env::args().any(|a| a == "--buymenu") { buy_menu() } else { BuyMenu::default() },
        chat: std::env::args().find_map(|a| a.strip_prefix("--chat=").map(chat)).unwrap_or_default(),
        death_notices: if std::env::args().any(|a| a == "--deathnotice") { death_notices() } else { Default::default() },
        weapon_selection: weapon_selection(std::env::args().any(|a| a == "--weapons"), pickup),
        target_id: cs2_hud::targetid::TargetId {
            line: std::env::args().any(|a| a == "--targetid").then(|| ("Player: Gordon | 08:22.10 [91 cp 101 gc]".to_owned(), cs2_panorama::style::Color([0.6, 0.8, 1.0, 1.0]))),
        },
        team_select: if std::env::args().any(|a| a == "--teamselect") { team_select() } else { Default::default() },
        class_select: std::env::args().find_map(|a| a.strip_prefix("--classes=").map(class_select)).unwrap_or_default(),
        text_window: std::env::args().any(|a| a == "--motd").then(text_window),
        pain: if std::env::args().any(|a| a == "--pain") { [0.0, 0.9, 0.0, 0.6] } else { [0.0; 4] },
        progress: std::env::args().any(|a| a == "--progress").then_some(cs2_hud::progress::Progress { elapsed: 2.3, total: 10.0, kind: cs2_hud::progress::Kind::Defuse }),
        spec_bar: std::env::args().any(|a| a == "--specbar").then(spec_bar),
        killer: std::env::args().any(|a| a == "--death").then(|| cs2_hud::deathpanel::Killer { name: "Leet".into(), team: Team::Terrorist, agent: None, avatar: Some(steam_avatar(76561197960287930)), item: "ak47".into(), weapon: None, dress: Default::default(), health: Some(54), taken: cs2_hud::deathpanel::Damage { total: 108, health: 100, hits: 4 }, given: number("given").map_or_else(Default::default, |n| cs2_hud::deathpanel::Damage { total: n, health: n, hits: 3 }), suicide: false }),
        win: None,
        speakers: if std::env::args().any(|a| a == "--voice") { vec!["Gordon".into()] } else { Vec::new() },
        menu: std::env::args().any(|a| a == "--radio").then(|| cs2_hud::radio::lines("\\yRadio Commands\\w\n\n1. \"Cover Me\"\n2. \"You Take the Point\"\n3. \"Hold This Position\"\n\n0. Exit")),
        hint: None,
        alert: None,
        hud_color: 0,
    };
    apply(&mut hud, &mut screen, &mut views, &calm, &State::default());
    let mut gpu = cs2_panorama::gpu::Offline::new().ok_or("no GPU")?;
    let started = std::time::Instant::now();
    if let Some(drawn) = hud.render(&mut screen, width, height, 0.0) {
        gpu.update(drawn);
    }
    println!("first render: {} ms", started.elapsed().as_millis());
    let kinds = [Kill::Headshot, Kill::Default, Kill::Slash, Kill::Blast, Kill::Default, Kill::Headshot];
    let mut hit = HealthAmmo { health: 73, armor: 92, ammo: rifle(29), kills: kinds.iter().copied().cycle().take(kills).collect(), ..calm.health_ammo.clone() };
    // Spectating a player (`--spectate`): dead, its name and team instead.
    if std::env::args().any(|a| a == "--spectate") {
        hit = HealthAmmo { active: false, team: Team::Terrorist, spectated: Some(Watched { name: "Leet".into(), health: number("health") }), ..hit };
    }
    // The round's end, a hint, an alert and a pickup come as the event, so they animate in
    // (`--win`, `--hint`, `--alert`, `--pickup`: the AK-47, the list showing as the game shows it
    // then).
    let win = std::env::args().any(|a| a == "--win").then_some(cs2_hud::winpanel::Win { winner: Some(Team::Ct), lost: false });
    let hint = std::env::args().find_map(|a| match a.strip_prefix("--hint") {
        Some("") => Some(cs2_hud::alerts::Alert { token: "Hint_spotted_an_enemy".into(), args: vec![], text: "You have spotted an enemy.".into() }),
        Some(text) => text.strip_prefix('=').map(|t| cs2_hud::alerts::Alert { token: String::new(), args: vec![], text: t.to_owned() }),
        None => None,
    });
    let alert = std::env::args().any(|a| a == "--alert").then(|| cs2_hud::alerts::Alert { token: "Bomb_Planted".into(), args: vec![("35".into(), "35".into())], text: "The bomb has been planted.".into() });
    let weapons = match (swap, pickup) {
        (true, _) => {
            let mut drawn = cs2_hud::weaponselection::WeaponSelection { open: true, ..weapon_selection(false, false) };
            for w in &mut drawn.weapons {
                (w.picked, w.held) = (w.slot == 1, w.slot == 1);
            }
            drawn
        }
        (false, true) => cs2_hud::weaponselection::WeaponSelection { open: true, ..weapon_selection(false, false) },
        _ => calm.weapon_selection.clone(),
    };
    let mut before = calm.clone();
    if swap {
        let picked = State { weapon_selection: cs2_hud::weaponselection::WeaponSelection { open: true, ..weapon_selection(false, false) }, ..calm.clone() };
        apply(&mut hud, &mut screen, &mut views, &picked, &calm);
        if let Some(drawn) = hud.render(&mut screen, width, height, 0.5) {
            gpu.update(drawn);
        }
        before = picked;
    }
    let hit = State { health_ammo: hit, win, hint, alert, weapon_selection: weapons, ..calm.clone() };
    apply(&mut hud, &mut screen, &mut views, &hit, &before);
    let started = std::time::Instant::now();
    if let Some(drawn) = hud.render(&mut screen, width, height, 1.0) {
        gpu.update(drawn);
    }
    println!("event redraw: {} ms (busy: {})", started.elapsed().as_millis(), screen.busy());
    // The frames up to the moment shown, a thirtieth of a second apart (a particle scene runs on
    // by the frames' steps).
    let mut t = 1.0;
    while t < 1.0 + at {
        t = (t + 1.0 / 30.0).min(1.0 + at);
        if let Some(drawn) = hud.render(&mut screen, width, height, t) {
            gpu.update(drawn);
        }
    }
    if print {
        for &i in screen.elements.iter().flatten() {
            dump(&screen.tree, i, 0);
        }
    }
    // A mid grey, like a map behind the HUD.
    let mut image = image::RgbaImage::from_pixel(width, height, image::Rgba([90, 96, 100, 255]));
    gpu.composite(&mut image, width, height);
    image.save(out).map_err(|e| format!("{out}: {e}"))
}

/// The spectator bar with its camera menu open.
fn spec_bar() -> cs2_hud::specbar::Bar {
    use cs2_hud::specbar::{Bar, Choice, Item};
    let item = |t: &str, checked: Option<bool>| Item { text: t.into(), checked, cascade: None };
    let camera = vec![item("Free Map Overview", None), item("First Person", None), item("Free Look", None), item("Picture-in-Picture", Some(true))];
    Bar {
        choices: [Choice { text: "Options".into(), menus: vec![vec![item("Chat Messages", Some(true))]] }, Choice { text: "Leet (100)".into(), menus: vec![vec![item("Leet", None)]] }, Choice { text: "First Person".into(), menus: vec![camera] }],
        open: Some((2, 0)),
    }
}

/// A radar over the original overview `txt` (`overviews/<map>.txt`, its image beside the game
/// directory's `overviews`): the local player at the map's centre facing 30°, teammates near,
/// far off and higher, a planted bomb.
fn radar(txt: &str) -> Result<Radar, String> {
    let text = std::fs::read_to_string(txt).map_err(|e| format!("{txt}: {e}"))?;
    let tokens: Vec<&str> = text.split_whitespace().map(|t| t.trim_matches('"')).collect();
    let after = |key: &str, n: usize| tokens.iter().position(|t| t.eq_ignore_ascii_case(key)).map(|i| tokens[i + 1..].iter().take(n).filter_map(|t| t.parse::<f32>().ok()).collect::<Vec<_>>()).unwrap_or_default();
    let zoom = after("zoom", 1).first().copied().unwrap_or(1.0);
    let origin = after("origin", 3);
    let rotated = after("rotated", 1).first().is_some_and(|&r| r != 0.0);
    let image = tokens.iter().position(|t| t.eq_ignore_ascii_case("image")).and_then(|i| tokens.get(i + 1)).ok_or("no layer image")?;
    let game = std::path::Path::new(txt).parent().and_then(|p| p.parent()).ok_or("no game directory")?;
    let rgba = image::open(game.join(image)).map_err(|e| format!("{image}: {e}"))?.to_rgba8();
    let (width, height) = rgba.dimensions();
    let [ox, oy] = [origin.first().copied().unwrap_or(0.0), origin.get(1).copied().unwrap_or(0.0)];
    let map = RadarMap { name: txt.to_owned(), zoom, origin: [ox, oy], rotated, image: Arc::new(MapImage { width, height, rgba: rgba.into_raw() }) };
    let at = |dx: f32, dy: f32, dz: f32| [ox + dx, oy + dy, dz];
    Ok(Radar {
        visible: true,
        map: Some(map),
        origin: at(0.0, 0.0, 0.0),
        yaw: 30.0,
        team: Team::Ct,
        players: vec![
            RadarPlayer { origin: at(400.0, 300.0, 0.0), yaw: Some(120.0), team: Team::Ct },
            RadarPlayer { origin: at(-700.0, 200.0, 300.0), yaw: None, team: Team::Ct },
            RadarPlayer { origin: at(3000.0, -500.0, 0.0), yaw: None, team: Team::Ct },
        ],
        bomb: Some(RadarBomb { origin: at(200.0, -500.0, 0.0), planted: true }),
        location: String::new(),
    })
}

/// Two teams of a few players each (the local player with a chosen agent, one with a Steam
/// avatar, a bot, a dead one, the bomb and a kit, one muted) and a spectator; a music kit chosen.
fn scoreboard() -> Scoreboard {
    let hover = std::env::args().find_map(|a| a.strip_prefix("--mouse=").and_then(|n| n.parse().ok()));
    let p = |name: &str, team: Option<Team>, kills, deaths, ping, status| ScorePlayer { name: name.to_owned(), team, kills, deaths, ping, bot: false, status, money: None, local: false, ours: false, agent: None, avatar: None, headshots: Some(if kills > 0 { 100 * (kills / 3) / kills } else { 0 }), voice: None };
    let voice = |player, muted| Some(Voice { player, muted });
    let mut players = vec![
        ScorePlayer { local: true, money: Some(4350), agent: Some("customplayer_ctm_st6_variante".to_owned()), ..p("Player", Some(Team::Ct), 12, 4, 23, Status::None) },
        ScorePlayer { ours: true, avatar: Some(steam_avatar(76561197960287930)), voice: voice(2, false), ..p("Gordon", Some(Team::Ct), 7, 8, 41, Status::Defuser) },
        ScorePlayer { voice: voice(3, false), ..p("Barney <3", Some(Team::Ct), 3, 9, 77, Status::Dead) },
        ScorePlayer { voice: voice(4, true), ..p("Leet", Some(Team::Terrorist), 15, 6, 52, Status::Bomb) },
        ScorePlayer { voice: voice(5, false), ..p("Phoenix", Some(Team::Terrorist), 5, 10, 33, Status::None) },
        p("Guerilla", Some(Team::Terrorist), 0, 2, 102, Status::Dead),
        p("HLTV", None, 0, 0, 5, Status::None),
    ];
    players.push(ScorePlayer { bot: true, ..p("Kevin", Some(Team::Terrorist), 9, 7, 0, Status::None) });
    Scoreboard {
        visible: true,
        players,
        ct: TeamScore { score: 3, alive: 2, total: 3 },
        t: TeamScore { score: 7, alive: 3, total: 4 },
        server: "Counter-Strike 1.6 Server".to_owned(),
        map: "de_dust2".to_owned(),
        game_time: "12:34".to_owned(),
        music_kit: Some("skog_01".to_owned()),
        mouse: hover.map(|_| (0.0, 0.0)),
        wheel: 0,
        hover,
        timeline: {
            use cs2_hud::scoreboard::{RoundEnd, RoundResult, Timeline};
            let ends = [RoundEnd::Elimination, RoundEnd::Bomb, RoundEnd::Defuse, RoundEnd::Time, RoundEnd::Rescue];
            let rounds = (0..10u8)
                .map(|k| RoundResult { winner: Some(if k % 3 == 0 { Team::Ct } else { Team::Terrorist }), end: ends[usize::from(k) % ends.len()], alive: (k % 4, (k + 2) % 5) })
                .collect();
            Timeline { max_rounds: 30, wins_to_clinch: 16, rounds }
        },
    }
}

/// The team select menu over two teams (a bot each, the local player with a chosen agent, one
/// with a Steam avatar), the CTs hovered, a failed join shown, the wash gone.
fn team_select() -> cs2_hud::teamselect::TeamSelect {
    use cs2_hud::teamselect::{JOIN_CT, TeamSelect, Teammate};
    let p = |name: &str, bot: bool| Teammate { name: name.to_owned(), bot, agent: None, avatar: None };
    TeamSelect {
        visible: true,
        wash: false,
        teams: [vec![p("Leet", false), p("Phoenix", false), p("Kevin", true)], vec![Teammate { agent: Some("customplayer_ctm_st6_variante".to_owned()), ..p("Player", false) }, Teammate { avatar: Some(steam_avatar(76561197960287930)), ..p("Gordon", false) }, p("Barney <3", true)]],
        cancel: true,
        spectate: true,
        error: Some("#Cstrike_TitlesTXT_Terrorists_Full".to_owned()),
        hover: Some(JOIN_CT),
    }
}

/// A made-up Steam avatar for `steam_id`: 64×64, a diagonal blend with a light square.
fn steam_avatar(steam_id: u64) -> cs2_hud::avatar::SteamAvatar {
    let size = 64u32;
    let rgba: Vec<u8> = (0..size * size)
        .flat_map(|i| {
            let (x, y) = (i % size, i / size);
            let inside = (20..44).contains(&x) && (16..40).contains(&y);
            if inside { [235, 220, 190, 255] } else { [(40 + 3 * x) as u8, (60 + 2 * y) as u8, 150, 255] }
        })
        .collect();
    cs2_hud::avatar::SteamAvatar { steam_id, width: size, height: size, rgba: rgba.into() }
}

/// The team counter's players (`--counts`: the alive counts instead): the local CT with a
/// Steam avatar, two kills and a hurt bar, a bot, a dead teammate; a Terrorist with the bomb, a
/// speaking one with seven kills, a dead one.
fn counter_players() -> Vec<cs2_hud::controllers::CounterPlayer> {
    use cs2_hud::controllers::CounterPlayer;
    let ct = CounterPlayer { ct: true, ours: true, ..CounterPlayer::default() };
    let t = CounterPlayer::default();
    vec![
        CounterPlayer { local: true, health: 76, kills: 2, avatar: Some(steam_avatar(76561197960287930)), ..ct.clone() },
        CounterPlayer { bot: true, ..ct.clone() },
        CounterPlayer { dead: true, ..ct },
        CounterPlayer { c4: true, ..t.clone() },
        CounterPlayer { speaking: true, kills: 7, ..t.clone() },
        CounterPlayer { dead: true, ..t },
    ]
}

/// An AK-47 picked over a USP-S and a knife, two flashbangs, a grenade and the bomb, the list open
/// with `open` (`--bombzone`: the bomb in a bomb zone), the AK-47 not yet owned `before_pickup`.
fn weapon_selection(open: bool, before_pickup: bool) -> cs2_hud::weaponselection::WeaponSelection {
    use cs2_hud::weaponselection::{Weapon, WeaponSelection};
    let weapon = |slot, icon: &str, name: &str, count, picked| Weapon { slot, icon: Some(format!("panorama/images/icons/equipment/{icon}.vsvg")), name: name.to_owned(), dress: Default::default(), count, picked, held: picked };
    WeaponSelection {
        weapons: vec![
            weapon(0, "ak47", "#SFUI_WPNHUD_AK47", if before_pickup { 0 } else { 1 }, !before_pickup),
            weapon(1, "usp_silencer", "#SFUI_WPNHUD_USP_Silencer", 1, false),
            weapon(2, "knife", "#SFUI_WPNHUD_Knife", 1, false),
            weapon(3, "hegrenade", "#SFUI_WPNHUD_HE_Grenade", 1, false),
            weapon(3, "flashbang", "#SFUI_WPNHUD_FLASHBANG", 2, false),
            weapon(4, "c4", "#SFUI_WPNHUD_C4", 1, false),
        ]
        .into_iter()
        .filter(|w| w.count > 0)
        .collect(),
        open,
        bindings: ["1", "2", "3", "4", "5"].map(str::to_owned),
        max_grenades: 4,
        kit: false,
        bomb_zone: std::env::args().any(|a| a == "--bombzone"),
    }
}

/// The class menu of `team` (`t`, `ct`), the portraits from `--portraits=<gfx/vgui dir>` (the
/// game's), the second class hovered.
fn class_select(team: &str) -> cs2_hud::classselect::ClassSelect {
    use cs2_hud::classselect::{CLASS, Class, ClassSelect, Portrait};
    let dir = std::env::args().find_map(|a| a.strip_prefix("--portraits=").map(str::to_owned));
    let portrait = |name: &str| {
        let image = image::open(format!("{}/{name}.tga", dir.as_deref()?)).ok()?.to_rgba8();
        Some(std::sync::Arc::new(Portrait { name: format!("cs2hud/class-{name}"), width: image.width(), height: image.height(), rgba: image.into_raw() }))
    };
    let ct = team == "ct";
    let names: [(&str, &str); 4] = if ct {
        [("urban", "SEAL TEAM 6"), ("gsg9", "GSG-9"), ("sas", "SAS"), ("gign", "GIGN")]
    } else {
        [("terror", "PHOENIX CONNEXION"), ("leet", "ELITE CREW"), ("arctic", "ARCTIC AVENGERS"), ("guerilla", "GUERILLA WARFARE")]
    };
    let info = "Having established a reputation for killing anyone that gets in their way, the Phoenix Faction is one of the most feared terrorist groups in Eastern Europe.";
    let classes = names.iter().enumerate().map(|(n, (file, name))| Class { name: (*name).to_owned(), key: char::from_digit(n as u32 + 1, 10), info: info.to_owned(), portrait: portrait(file) }).collect();
    ClassSelect { visible: true, team: if ct { Team::Ct } else { Team::Terrorist }, classes, auto: true, hover: Some(CLASS + 1) }
}

/// The game's MOTD as the text window shows it without a browser.
fn text_window() -> cs2_hud::motd::TextWindow {
    let text = "You are playing Counter-Strike v1.6\nVisit the official CS web site @\nwww.counter-strike.net".to_owned();
    cs2_hud::motd::TextWindow { title: "Counter-Strike 1.6 Server".to_owned(), text, page: false, hover: false }
}

/// A few kills: a bot's headshot, the local player's kill and death, a fall (the victim's name
/// in the killer's place, uncoloured: the world killed).
fn death_notices() -> cs2_hud::deathnotice::DeathNotices {
    use cs2_hud::deathnotice::{DeathNotices, Notice, Who};
    let who = |name: &str, team, bot| Who { name: name.to_owned(), team: Some(team), bot };
    let icon = |w: &str| Some(format!("panorama/images/icons/equipment/{w}.vsvg"));
    let kill = |a: Who, v: Who, w: &str| Notice { id: 0, attacker: Some(a), victim: v, weapon: icon(w), headshot: false, suicide: false, local_killer: false, local_victim: false, fading: false };
    DeathNotices {
        notices: vec![
            Notice { id: 1, headshot: true, ..kill(who("Kurt", Team::Terrorist, true), who("Moe", Team::Ct, true), "ak47") },
            Notice { id: 2, local_killer: true, ..kill(who("Player", Team::Ct, false), who("Leet", Team::Terrorist, false), "m4a1_silencer") },
            Notice { id: 3, local_victim: true, ..kill(who("Phoenix", Team::Terrorist, false), who("Player", Team::Ct, false), "hegrenade") },
            Notice { id: 4, suicide: true, ..kill(Who { team: None, ..who("Barney", Team::Ct, false) }, who("Barney", Team::Ct, false), "world") },
        ],
    }
}

/// Lines in CS2's formats (both teams, the dead, a join, a radio call), the last two still
/// shown closed; `mode` `open`: typing to the team, a word selected; `full`: open with more
/// lines than the box holds and more typed than the entry shows.
fn chat(mode: &str) -> Chat {
    let line = |format: &str, args: &[&str], team| ChatLine { id: 0, formats: vec![format.to_owned()], args: args.iter().map(|a| (*a).to_owned()).collect(), team, original: Vec::new() };
    let mut history = vec![
        line("#Cstrike_Chat_All", &["Leet", "gl hf"], Team::Terrorist),
        line("#Cstrike_Chat_CT", &["Gordon", "planting B, I have two nades and a smoke, going through mid, cover long"], Team::Ct),
        line("#Cstrike_TitlesTXT_Game_radio", &["Gordon", "#Fire_in_the_hole"], Team::Ct),
        line("#Cstrike_Chat_AllDead", &["Barney", "nt"], Team::Ct),
        line("#Cstrike_game_join_ct", &["Barney"], Team::None),
    ];
    let full = mode == "full";
    if full {
        let long = "[STATS] You shot at Moe 3 times, 0 hits and 0 damage >> no hits at all this round";
        history = (0..12).map(|n| line("#Cstrike_Chat_All", &["Leet", if n % 2 == 0 { long } else { "ok" }], Team::Terrorist)).chain(history).skip(5).collect();
    }
    let typed = match mode {
        "open" => "rush B".to_owned(),
        "full" => "planting B, I have two nades and a smoke, going through mid, cover long, then everyone to B".to_owned(),
        _ => String::new(),
    };
    let (caret_at, selection) = if mode == "open" { (4, (0, 4)) } else { (typed.len(), (0, 0)) };
    Chat {
        open: mode != "closed",
        team: true,
        typed,
        caret_at,
        selection,
        caret: true,
        shown: history[history.len() - 2..].to_vec(),
        history,
    }
}

/// A CT's buy menu with $3100: items of every state, the rifles picked, an item hovered.
fn buy_menu() -> BuyMenu {
    let item = |name: &str, icon: Option<&str>, price, state| BuyItem { name: name.to_owned(), icon: icon.map(|i| format!("panorama/images/icons/equipment/{i}.vsvg")), description: None, price, state };
    BuyMenu {
        visible: true,
        money: 3100,
        categories: [
            vec![
                BuyItem { description: Some("#BuyMenu_InfoDescription_kevlar".to_owned()), ..item("#SFUI_WPNHUD_KEVLAR", Some("kevlar"), 650, ItemState::Owned) },
                item("#SFUI_WPNHUD_ASSAULTSUIT", Some("assaultsuit"), 1000, ItemState::Buyable),
                item("#SFUI_WPNHUD_DEFUSER", Some("defuser"), 200, ItemState::CantBuy),
                item("Night Vision Goggles", None, 1250, ItemState::Buyable),
                item("#SFUI_WPNHUD_Shield", None, 2200, ItemState::Buyable),
            ],
            vec![item("#SFUI_WPNHUD_USP_Silencer", Some("usp_silencer"), 500, ItemState::Owned), item("#SFUI_WPNHUD_P250", Some("p250"), 600, ItemState::Buyable), item("#SFUI_WPNHUD_DesertEagle", Some("deagle"), 650, ItemState::Buyable), item("#SFUI_WPNHUD_FiveSeven", Some("fiveseven"), 750, ItemState::Buyable)],
            vec![item("#SFUI_WPNHUD_Nova", Some("nova"), 1700, ItemState::Buyable), item("#SFUI_WPNHUD_xm1014", Some("xm1014"), 3000, ItemState::Buyable), item("#SFUI_WPNHUD_MP9", Some("mp9"), 1250, ItemState::Buyable), item("#SFUI_WPNHUD_MP5SD", Some("mp5sd"), 1500, ItemState::Buyable), item("#SFUI_WPNHUD_M249", Some("m249"), 5750, ItemState::CantAfford)],
            vec![item("#SFUI_WPNHUD_Famas", Some("famas"), 2250, ItemState::Buyable), item("#SFUI_WPNHUD_M4_SILENCER", Some("m4a1_silencer"), 3100, ItemState::Buyable), item("#SFUI_WPNHUD_Aug", Some("aug"), 3500, ItemState::CantAfford), item("#SFUI_WPNHUD_SSG08", Some("ssg08"), 2750, ItemState::Buyable), item("#SFUI_WPNHUD_AWP", Some("awp"), 4750, ItemState::CantAfford)],
            vec![item("#SFUI_WPNHUD_FLASHBANG", Some("flashbang"), 200, ItemState::Buyable), item("#SFUI_WPNHUD_HE_Grenade", Some("hegrenade"), 300, ItemState::Buyable), item("#SFUI_WPNHUD_Smoke_Grenade", Some("smokegrenade"), 300, ItemState::Buyable)],
        ],
        selected: Some(3),
        hover: Some(cs2_hud::buymenu::item_action(3, 1)),
        rebuy_key: "F3".to_owned(),
        autobuy_key: "F1".to_owned(),
        time_left: Some(31),
        ammo: ["[,] PRIMARY AMMO".to_owned(), "[.] SECONDARY AMMO".to_owned()],
    }
}

fn dump(tree: &Tree, i: usize, depth: usize) {
    let p = &tree.panels[i];
    let r = p.rect;
    let mut line = format!("{:indent$}{}", "", p.kind, indent = depth * 2);
    if let Some(id) = &p.id {
        line += &format!(" #{id}");
    }
    for c in &p.classes {
        line += &format!(" .{c}");
    }
    if let Some(t) = &p.text {
        line += &format!(" text={t:?}");
    }
    if let Some(s) = &p.src {
        line += &format!(" src={s}");
    }
    let s = &p.style;
    line += &format!("  [{:.0},{:.0} {:.0}x{:.0}]", r.x, r.y, r.w, r.h);
    if !s.visible {
        line += " collapsed";
    }
    if s.opacity < 1.0 {
        line += &format!(" opacity={:.2}", s.opacity);
    }
    println!("{line}");
    if s.visible {
        for &c in &p.children {
            dump(tree, c, depth + 1);
        }
    }
}
