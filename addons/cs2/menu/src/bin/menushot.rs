//! Draws the loadout menu offline from the CS2 install into a PNG, after a list of input
//! actions: `menushot <out.png> [width height] [--bg=<image>] [--move=x,y] [--click=x,y] [--rclick=x,y]
//! [--wheel=n] [--type=text] [--key=enter|backspace|escape] [--settle=s] [--tree] [--panel=id]`;
//! with `--game` (`--pause`) the main menu (the pause menu) instead, clicks printing what they do
//! and the sounds they play, and `--bindkey=<key>` pressing a key for a waiting binding; `--loading=<map>` shows its
//! loading screen halfway, `--download` with a download running, `--vanity` with the scene's
//! drop-downs (the T agent's guns, the AWP held), `--spray=<kit>` with CS2's graffiti picked
//! (`spray_std_heart`; the logo `lambda` else), `--panels` with a plugin's panel on the pause
//! menu (`--type=`, `--paste=`, `--key=` typing in it). Text is in `--language=` (`russian`; English by
//! default). `--loadout=<file>` shows a saved loadout, `--counts=<file>` its StatTrak kills.

use std::process::ExitCode;

use cs2_menu::view::{Input, MenuView};
use cs2_panorama::tree::Tree;
use cs2_panorama::ui::Key;
use cs2_panorama::Panorama;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let plain: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let Some(out) = plain.first() else {
        eprintln!("usage: menushot <out.png> [width height] [--bg=<image>] [--move=x,y] [--click=x,y] [--wheel=n] [--type=text] [--key=enter] [--settle=s] [--tree]");
        return ExitCode::FAILURE;
    };
    let width = plain.get(1).and_then(|a| a.parse().ok()).unwrap_or(1920u32);
    let height = plain.get(2).and_then(|a| a.parse().ok()).unwrap_or(1080u32);
    match run(out, (width, height), &args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("menushot: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The language of `args`' `--language=`, English by default.
fn language(args: &[String]) -> &str {
    args.iter().find_map(|a| a.strip_prefix("--language=")).unwrap_or("english")
}

fn run(out: &str, (width, height): (u32, u32), args: &[String]) -> Result<(), String> {
    let pause = args.iter().any(|a| a == "--pause");
    if pause || args.iter().any(|a| a == "--game") {
        return game(out, (width, height), args, pause);
    }
    let mut pano = Panorama::load(language(args)).map_err(|e| e.to_string())?;
    pano.set_image_limit(256);
    let catalog = cs2_items::Catalog::shared(language(args)).ok_or("no item schema")?;
    let started = std::time::Instant::now();
    let file = |option: &str| args.iter().find_map(|a| a.strip_prefix(option)).map(|path| std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))).transpose();
    let loadout = file("--loadout=")?.map_or_else(cs2_items::Loadout::default, |text| cs2_items::Loadout::parse(&text));
    let mut view = MenuView::new(&pano, catalog, loadout, Some(cs2_items::loadout::CT));
    println!("built in {} ms", started.elapsed().as_millis());
    if let Some(text) = file("--counts=")? {
        view.set_counts(std::sync::Arc::new(cs2_items::stattrak::Counts::parse(&text)));
    }
    view.ui.set_screen((width, height));
    let mut gpu = cs2_panorama::gpu::Offline::new().ok_or("no GPU")?;
    let mut now = 0.0;
    let mut render = |view: &mut MenuView, now: f64, gpu: &mut cs2_panorama::gpu::Offline| {
        let t = std::time::Instant::now();
        if let Some(d) = pano.render(&mut view.doc, width, height, now) {
            gpu.update(d);
        }
        t.elapsed().as_millis()
    };
    println!("first render: {} ms", render(&mut view, now, &mut gpu));
    let pair = |v: &str| v.split_once(',').and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?)));
    for a in args {
        let inputs: Vec<Input> = if let Some((x, y)) = a.strip_prefix("--move=").and_then(pair) {
            vec![Input::Pointer(x, y)]
        } else if let Some((x, y)) = a.strip_prefix("--click=").and_then(pair) {
            vec![Input::Pointer(x, y), Input::Button(true), Input::Button(false)]
        } else if let Some((x, y)) = a.strip_prefix("--rclick=").and_then(pair) {
            vec![Input::Pointer(x, y), Input::Context(true), Input::Context(false)]
        } else if let Some(n) = a.strip_prefix("--wheel=").and_then(|n| n.parse().ok()) {
            vec![Input::Wheel(n)]
        } else if let Some(t) = a.strip_prefix("--type=") {
            vec![Input::Text(t.to_owned())]
        } else if let Some(k) = a.strip_prefix("--key=") {
            let key = match k {
                "enter" => Key::Enter,
                "backspace" => Key::Backspace,
                "escape" => Key::Escape,
                _ => return Err(format!("unknown key {k}")),
            };
            vec![Input::Key(key)]
        } else {
            continue;
        };
        for input in inputs {
            for change in view.input(input) {
                println!("change: {}", match change {
                    cs2_menu::Change::Loadout(_) => "loadout".to_owned(),
                    cs2_menu::Change::Preview(_) => "preview".to_owned(),
                    other => format!("{other:?}"),
                });
            }
        }
        now += 0.05;
        println!("{a}: {} ms", render(&mut view, now, &mut gpu));
    }
    let settle = args.iter().find_map(|a| a.strip_prefix("--settle=")).and_then(|s| s.parse::<f64>().ok()).unwrap_or(1.0);
    println!("settled: {} ms", render(&mut view, now + settle, &mut gpu));
    for id in args.iter().filter_map(|a| a.strip_prefix("--panel=")) {
        match view.doc.tree.find(0, id) {
            Some(p) => {
                let q = &view.doc.tree.panels[p];
                println!("{id}: {} visible {} hidden {} opacity {} rect {:?} classes {:?} parent {:?}", q.kind, q.style.visible, q.hidden, q.style.opacity, q.rect, q.classes, q.parent.map(|r| view.doc.tree.panels[r].kind.clone()));
            }
            None => println!("{id}: none"),
        }
    }
    if args.iter().any(|a| a == "--tree") {
        dump(&view.doc.tree, 0, 0);
    }
    let mut image = match args.iter().find_map(|a| a.strip_prefix("--bg=")) {
        Some(bg) => image::open(bg).map_err(|e| format!("{bg}: {e}"))?.resize_exact(width, height, image::imageops::FilterType::Triangle).to_rgba8(),
        None => image::RgbaImage::from_pixel(width, height, image::Rgba([90, 96, 100, 255])),
    };
    gpu.composite(&mut image, width, height);
    image.save(out).map_err(|e| format!("{out}: {e}"))
}

/// Switches as the plugin's, for settings.
const SWITCHES: &[cs2_menu::settings::Switches] = &[
    cs2_menu::settings::Switches { after: "SettingsVideo", id: "SettingsCs2Screen", title: "#CS2Port_Screen", note: "#CS2Port_Screen_Note", rows: &[("vid_stretch", "#CS2Port_Stretch")], choices: &[], sliders: &[] },
    cs2_menu::settings::Switches {
        after: "SettingsCs2Screen",
        id: "SettingsCs2Performance",
        title: "#CS2Port_Performance",
        note: "#CS2Port_Performance_Note",
        rows: &[],
        choices: &[
            cs2_menu::settings::Choice { cvar: "cs2_render_scale", label: "#CS2Port_RenderScale", options: &[("#CS2Port_RenderScale_100", "100"), ("#CS2Port_RenderScale_75", "75"), ("#CS2Port_RenderScale_50", "50")] },
            cs2_menu::settings::Choice { cvar: "cs2_msaa", label: "#CS2Port_Msaa", options: &[("#CS2Port_Msaa_4", "4"), ("#CS2Port_Msaa_Off", "0")] },
            cs2_menu::settings::Choice { cvar: "cs2_shadows", label: "#CS2Port_Shadows", options: &[("#CS2Port_Shadows_High", "high"), ("#CS2Port_Shadows_Medium", "medium"), ("#CS2Port_Shadows_Low", "low")] },
        ],
        sliders: &[],
    },
    cs2_menu::settings::Switches { after: "SettingsAudioSettings", id: "SettingsCs2Sounds", title: "#CS2Port_Sounds", note: "#CS2Port_Sounds_Note", rows: &[("cs2_snd_shots", "#CS2Port_Snd_Shots"), ("cs2_snd_steps", "#CS2Port_Snd_Steps")], choices: &[], sliders: &[] },
    cs2_menu::settings::Switches { after: "SettingsHudSettings", id: "SettingsCs2Players", title: "#CS2Port_Players", note: "#CS2Port_Players_Note", rows: &[("cs2_target_id", "#CS2Port_TargetId"), ("cs2_player_models", "#CS2Port_PlayerModels"), ("cs2_hostages", "#CS2Port_Hostages"), ("cs2_world_weapons", "#CS2Port_WorldWeapons"), ("cs2_legs", "#CS2Port_Legs"), ("cs2_own_shadow", "#CS2Port_OwnShadow")], choices: &[cs2_menu::settings::Choice { cvar: "cs2_overhead_icons", label: "#CS2Port_OverheadIcons", options: &[("#CS2Port_OverheadIcons_Cs2", "1"), ("#CS2Port_OverheadIcons_Original", "2"), ("#CS2Port_OverheadIcons_Off", "0")] }], sliders: &[] },
    cs2_menu::settings::Switches {
        after: "SettingsCs2Players",
        id: "SettingsCs2View",
        title: "#CS2Port_View",
        note: "#CS2Port_View_Note",
        rows: &[("cs2_punch_smooth", "#CS2Port_PunchSmooth"), ("cs2_viewmodel_motion", "#CS2Port_ViewModelMotion"), ("cs2_viewmodel_sync", "#CS2Port_ViewModelSync"), ("cs2_scope", "#CS2Port_Scope"), ("cs2_grenades", "#CS2Port_Grenades"), ("cs2_impacts", "#CS2Port_Impacts"), ("cs2_tracers", "#CS2Port_Tracers"), ("cs2_sparks", "#CS2Port_Sparks"), ("cs2_step_effects", "#CS2Port_StepEffects"), ("cs2_world", "#CS2Port_World")],
        choices: &[
            cs2_menu::settings::Choice { cvar: "cs2_sky", label: "#CS2Port_Sky", options: &[("#CS2Port_Sky_Map", "auto"), ("#CS2Port_Sky_Original", "original"), ("Dust II", "dust2")] },
            cs2_menu::settings::Choice { cvar: "cs2_weather", label: "#CS2Port_Weather", options: &[("#CS2Port_Weather_Map", "map"), ("#CS2Port_Weather_None", "none"), ("#CS2Port_Weather_Rain", "rain"), ("#CS2Port_Weather_Snow", "snow")] },
        ],
        sliders: &[cs2_menu::settings::Slider { cvar: "cs2_effects_contrast", label: "#CS2Port_EffectsContrast", min: 0.0, max: 1.0, decimals: 2 }],
    },
    cs2_menu::settings::Switches { after: "SettingsCs2View", id: "SettingsCs2Loading", title: "#CS2Port_Loading", note: "#CS2Port_Loading_Note", rows: &[("cl_skip_loading_screen", "#CS2Port_SkipIntro"), ("map_loading_screen", "#CS2Port_MapLoadingScreen")], choices: &[], sliders: &[] },
];

/// The main menu (`pause`: the pause menu) after the clicks of `args`.
fn game(out: &str, (width, height): (u32, u32), args: &[String], pause: bool) -> Result<(), String> {
    let mut pano = Panorama::load(language(args)).map_err(|e| e.to_string())?;
    // The original's files for the spray's logos (`GS_BASEDIR`, else Steam's).
    let fs = gs_fs::default_base_dir().map(|dir| gs_fs::FileSystem::from_layout(&gs_fs::GameLayout::new(dir, "cstrike")));
    let mut view = cs2_menu::game::GameView::new(&pano, SWITCHES, language(args), fs)?;
    let scene = args.iter().any(|a| a == "--vanity");
    view.set_state(cs2_menu::game::State { in_game: pause, scene, never_warn: false, size: (width, height) });
    if scene {
        let guns = [("deagle", "Desert Eagle | Printstream"), ("glock18", "Glock-18 | Shinobu"), ("ak47", "AK-47 | The Empress"), ("awp", "AWP"), ("knife", "M9 Bayonet | Gamma Doppler")];
        let weapons = guns.iter().map(|(v, n)| ((*v).to_owned(), (*n).to_owned())).collect();
        view.set_vanity(Some(cs2_menu::game::Vanity { team: 0, weapons, weapon: 3 }));
    }
    // Some of the game's variables, for settings' rows.
    let known = [("cs2_music_kit", "skog_01"), ("snd_musicvolume", "1"), ("snd_menumusic_volume", "0.04"), ("snd_roundstart_volume", "0"), ("snd_roundend_volume", "0.16"), ("brightness", "1"), ("gamma", "2.5"), ("gl_vsync", "0"), ("m_filter", "0"), ("m_pitch", "0.022"), ("name", "Player"), ("hisound", "1"), ("mp3volume", "0.8"), ("cl_righthand", "1"), ("sensitivity", "2.5"), ("zoom_sensitivity_ratio", "1.2"), ("volume", "0.8"), ("cl_hud_color", "0"), ("fps_max", "100"), ("cl_crosshairstyle", "4"), ("cl_crosshair_length", "8"), ("cl_crosshair_gap", "4"), ("cl_crosshair_thickness", "2"), ("cl_crosshairdot", "0"), ("cl_crosshair_drawoutline", "1"), ("cl_crosshair_t", "0"), ("cl_crosshair_recoil", "1"), ("cl_crosshair_screen_height", "1080"), ("cl_crosshaircolor_a", "255"), ("cl_crosshairoutline_a", "255"), ("cl_crosshair_dynamic_spread_limit", "255"), ("cl_crosshair_dynamic_splitdist", "3"), ("cl_crosshair_dynamic_splitalpha_innermod", "0"), ("cl_crosshair_dynamic_splitalpha_outermod", "1"), ("cl_crosshair_dynamic_maxdist_splitratio", "1"), ("cl_crosshaircolor_r", "0"), ("cl_crosshaircolor_g", "255"), ("cl_crosshaircolor_b", "0"), ("cl_crosshairoutline_r", "0"), ("cl_crosshairoutline_g", "0"), ("cl_crosshairoutline_b", "0"), ("cs2_snd_shots", "1"), ("cl_skip_loading_screen", "1"), ("map_loading_screen", "1"), ("cs2_snd_steps", "0"), ("cs2_target_id", "1"), ("cs2_player_models", "0"), ("cs2_world_weapons", "1"), ("cs2_legs", "1"), ("cs2_own_shadow", "1"), ("cs2_punch_smooth", "1"), ("cs2_viewmodel_motion", "1"), ("cs2_scope", "1"), ("cs2_grenades", "1"), ("cs2_world", "1"), ("cs2_sky", "auto"), ("cs2_weather", "map"), ("vid_stretch", "0"), ("cs2_render_scale", "100"), ("cs2_msaa", "4"), ("cs2_shadows", "high")];
    let spray = args.iter().find_map(|a| a.strip_prefix("--spray=")).unwrap_or_default();
    let sprayed = [("cl_logofile", "lambda"), ("cl_logocolor", "#Valve_Red"), (cs2_menu::spray::GRAFFITI, spray), (cs2_menu::spray::TINT.0, "2")];
    let values = view.settings.as_ref().map(|s| s.cvars.iter().map(|c| known.iter().chain(&sprayed).find(|(k, _)| k == c).map(|(_, v)| (*v).to_owned())).collect()).unwrap_or_default();
    view.set_values(values);
    if let Some(catalog) = cs2_items::Catalog::shared(language(args)) {
        view.set_music_kits(&catalog.music_kits());
    }
    let bound = [("+forward", "w"), ("+back", "s"), ("+moveleft", "a"), ("+moveright", "d"), ("+jump", "SPACE"), ("+duck", "CTRL"), ("+attack", "MOUSE1"), ("+attack2", "MOUSE2"), ("+reload", "r"), ("buymenu", "b")];
    let keys = view.settings.as_ref().map(|s| s.binds.iter().map(|b| bound.iter().filter(|(c, _)| c == b).map(|(_, k)| (*k).to_owned()).collect()).collect()).unwrap_or_default();
    view.set_keys(keys);
    // CS2's static cross with its defaults (length 8, gap 4, thickness 2, outlined, green).
    let mut xhair = cs2_panorama::display::CrosshairParams::default();
    for area in [[-12.0, -1.0, -5.0, 0.0], [4.0, -1.0, 11.0, 0.0], [-1.0, -12.0, 0.0, -5.0], [-1.0, 4.0, 0.0, 11.0]] {
        xhair.push(cs2_panorama::display::crosshair::Item { area, kind: cs2_panorama::display::crosshair::kind::RECT, outline: [1.0, 1.0], fill: [0.0, 1.0, 0.0, 1.0], edge: [0.0, 0.0, 0.0, 1.0], ..Default::default() });
    }
    view.set_crosshair(std::sync::Arc::new(xhair));
    view.set_video(cs2_menu::settings::Video { modes: vec![(1280, 720), (1920, 1080), (2560, 1440)], mode: (1920, 1080), windowed: false, renderer: "dx12".into(), renderers: vec![("dx12".into(), "DirectX 12".into()), ("vulkan".into(), "Vulkan".into())] });
    if let Some(map) = args.iter().find_map(|a| a.strip_prefix("--loading=")) {
        let secondary = args.iter().any(|a| a == "--download").then(|| (0.3, "Downloading maps/de_prodigy.bsp".to_owned()));
        let loading = cs2_menu::loading::Loading { map: map.to_owned(), fraction: 0.45, status: "Parsing game info…".to_owned(), secondary };
        view.set_loading(&pano, Some(&loading), 0.0);
    }
    if args.iter().any(|a| a == "--panels") {
        use cs_plugin::{PanelButton, PanelField, PanelSection, PausePanel, Setting, SettingKind};
        let button = |label: &str, command: &str| PanelButton { label: label.to_owned(), command: command.to_owned(), clears: true };
        let names = |n: &[&str]| PanelField::Choice { options: n.iter().map(|s| (*s).to_owned()).collect() };
        let text = |p: &str| PanelField::Text { placeholder: p.to_owned() };
        let section = |title: &str, fields, buttons, list| PanelSection { title: title.to_owned(), fields, buttons, list };
        let setting = |label: &str, kind, value: &str| PanelField::Setting { setting: Setting { cvar: label.to_owned(), label: label.to_owned(), kind, default: String::new() }, value: value.to_owned() };
        view.set_panels(vec![
            PausePanel {
                title: "Frag counter".to_owned(),
                sections: vec![section(
                    "",
                    vec![
                        setting("Show the counter", SettingKind::Switch, "1"),
                        setting("Text size", SettingKind::Slider { from: 14.0, to: 48.0, step: 1.0 }, "22"),
                        setting("Place", SettingKind::Choice(vec!["Left".to_owned(), "Right".to_owned()]), "1"),
                        setting("Label", SettingKind::Text, "Frags"),
                    ],
                    Vec::new(),
                    false,
                )],
            },
            PausePanel {
                title: "Example".to_owned(),
                sections: vec![
                    section("Fields", vec![text("Text"), names(&["First", "Second", "Third"]), PanelField::Toggle { label: "A switch".to_owned() }, names(&["One", "Two"])], vec![button("Run", "echo {0} {1} {2} {3}")], false),
                    section("Two buttons", vec![names(&["First", "Second"]), text("Text")], vec![button("Run", "echo {0} {1}"), button("Stop", "echo {0}")], false),
                    section("Buttons alone", Vec::new(), vec![button("Run", "echo a"), button("Stop", "echo b"), button("Something longer", "echo c")], false),
                    section("List (5)", Vec::new(), ["alpha", "bravo", "charlie", "delta", "> echo"].iter().map(|n| button(n, "echo x")).collect(), true),
                ],
            },
        ]);
    }
    let mut gpu = cs2_panorama::gpu::Offline::new().ok_or("no GPU")?;
    if let Some(d) = pano.render(&mut view.doc, width, height, 0.0) {
        gpu.update(d);
    }
    let pair = |v: &str| v.split_once(',').and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?)));
    let mut now = 0.0;
    for a in args {
        // Each step drawn, as frames come between them; each click's transitions run out before
        // the next.
        let steps = if let Some((x, y)) = a.strip_prefix("--move=").and_then(pair) {
            vec![(Input::Pointer(x, y), 0.05)]
        } else if let Some((x, y)) = a.strip_prefix("--click=").and_then(pair) {
            vec![(Input::Pointer(x, y), 0.05), (Input::Button(true), 0.05), (Input::Button(false), 0.5), (Input::Pointer(x, y), 0.5)]
        } else {
            Vec::new()
        };
        for (input, wait) in steps {
            for action in view.input(input) {
                println!("{a}: {action:?}");
            }
            now += wait;
            refresh(&mut view, &mut pano);
            if let Some(d) = pano.render(&mut view.doc, width, height, now) {
                if !d.sounds.is_empty() {
                    println!("{a}: sounds {:?}", d.sounds);
                }
                gpu.update(d);
            }
        }
        if let Some(key) = a.strip_prefix("--bindkey=") {
            for action in view.key(key) {
                println!("{a}: {action:?}");
            }
        } else if let Some(n) = a.strip_prefix("--wheel=").and_then(|n| n.parse().ok()) {
            view.input(Input::Wheel(n));
        } else if let Some(text) = a.strip_prefix("--type=") {
            view.input(Input::Text(text.to_owned()));
        } else if let Some(text) = a.strip_prefix("--paste=") {
            view.input(Input::Paste(text.to_owned()));
        } else if let Some(key) = a.strip_prefix("--key=") {
            let key = match key {
                "enter" => Key::Enter,
                "escape" => Key::Escape,
                _ => Key::Backspace,
            };
            for action in view.input(Input::Key(key)) {
                println!("{a}: {action:?}");
            }
        }
    }
    refresh(&mut view, &mut pano);
    if let Some(d) = pano.render(&mut view.doc, width, height, now + 1.0) {
        gpu.update(d);
    }
    for id in args.iter().filter_map(|a| a.strip_prefix("--panel=")) {
        if let Some(p) = view.doc.tree.find(0, id) {
            dump(&view.doc.tree, p, 0);
        }
    }
    let mut image = image::RgbaImage::from_pixel(width, height, image::Rgba([90, 96, 100, 255]));
    gpu.composite(&mut image, width, height);
    image.save(out).map_err(|e| format!("{out}: {e}"))
}

/// What the settings read of the games' files; the size of a spray's file they make.
fn refresh(view: &mut cs2_menu::game::GameView, pano: &mut Panorama) {
    match view.refresh(pano) {
        Some(cs2_menu::game::Action::Spray(wad)) => println!("spray: {} bytes", wad.len()),
        Some(action) => println!("{action:?}"),
        None => {}
    }
}

fn dump(tree: &Tree, i: usize, depth: usize) {
    let p = &tree.panels[i];
    if !p.style.visible || p.hidden {
        return;
    }
    let r = p.rect;
    println!("{}{} #{} .{} [{:.0} {:.0} {:.0}x{:.0}] {}", "  ".repeat(depth), p.kind, p.id.as_deref().unwrap_or(""), p.classes.join("."), r.x, r.y, r.w, r.h, p.text.as_deref().unwrap_or(""));
    for &c in &p.children {
        dump(tree, c, depth + 1);
    }
}
