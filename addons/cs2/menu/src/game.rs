//! CS2's main menu and pause menu (`mainmenu.vxml`, as `mainmenu.ts` shows them) in place of
//! GameUI's game menu: the top bar's home, settings and quit buttons and its loadout and play
//! tabs; in a level the pause bar (resume, choose a team, the original's player list, leave)
//! over the world, blurred. The settings button slides CS2's settings in ([`crate::settings`]),
//! home slides them out. The right column's vanity controls (`mainmenu_right_column.vxml`'s
//! `VanityControls`) are two drop-downs, the agent's team and the weapon it holds, in place of
//! the button that opens CS2's context menu for them (`context_menu_mainmenu_vanity`). What
//! CS2 has and the game lacks (the store, the news, the inventory, matches to watch, the
//! friends' bar, votes, reports) is left out. A map's screenshot stands in for the main menu's
//! map scene. While a level loads, CS2's loading screen shows in its place
//! ([`crate::loading`]). Laid out and drawn on a thread of its own.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use std::sync::Arc;

use cs2_panorama::display::CrosshairParams;
use cs2_panorama::tree::STYLES_ATTR;
use cs2_panorama::ui::{Event, Ui};
use cs2_panorama::{Document, Drawn, Panorama};
use gs_fs::FileSystem;
use winit::event::WindowEvent;
use winit::keyboard::ModifiersState;

use crate::Input;
use crate::code_popup::{self, CodePopup, Did};
use crate::loading::{Loading, LoadingView};
use crate::settings::{self, Settings};

const LAYOUT: &str = "panorama/layout/mainmenu.vxml";
/// The right column's layout (`JsRightColumn`'s), with the vanity controls.
const RIGHT_COLUMN: &str = "panorama/layout/mainmenu_right_column.vxml";
/// The vanity drop-downs' labels (the context menu's weapon item's, CS2's team label) and the
/// teams' names (the inventory's team filter's), T then CT.
const PICKER_TEAM: &str = "#SFUI_Team";
const PICKER_WEAPON: &str = "#mainmenu_change_vanity_weapon";
const PICKER_TEAMS: [&str; 2] = ["#inv_filter_t", "#inv_filter_ct"];
/// The settings' values of the teams (`ui_vanitysetting_team`) and the settings of each team's
/// weapon.
const TEAM_SETTING: &str = "ui_vanitysetting_team";
const TEAM_VALUES: [&str; 2] = ["t", "ct"];
const WEAPON_SETTINGS: [&str; 2] = ["ui_vanitysetting_loadoutslot_t", "ui_vanitysetting_loadoutslot_ct"];
/// The panels drawn apart, bottom first: the menu, the content sliding over it, the popups, the
/// loading screen.
pub const ELEMENTS: [&str; 5] = ["MainMenuContainerPanel", "JsMainMenuContent", "PopupManager", TOOLTIPS, crate::loading::ROOT];
/// The layout's `CSGOTooltipManager`, which tooltips show under.
const TOOLTIPS: &str = "TooltipManager";

/// The play tab's warning before the server browser (`mainmenu_play.ts`'s
/// `OnPressServerBrowser`): CS2 then opens Steam's, the game GameUI's.
const BROWSER_POPUP: &str = "panorama/layout/popups/popup_serverbrowser.vxml";
/// The variable its toggle sets for good.
pub const NEVER_SHOW: &str = "player_nevershow_communityservermessage";
/// The most frames a second drawn while something moves.
const FRAME_RATE: u32 = 60;
/// How long a loading step waits for its drawing at most.
const LOADING_WAIT: Duration = Duration::from_millis(100);
/// How long a loading beginning waits for its screen's first drawing at most.
const LOADING_BEGIN_WAIT: Duration = Duration::from_millis(1500);
/// How often the loading screen's slides are looked at while nothing else wakes the thread.
const LOADING_TICK: Duration = Duration::from_millis(250);

/// The main menu's map scene: a CS2 map's screenshot.
const BACKGROUND: &str = "s2r://panorama/images/map_icons/screenshots/1080p/de_dust2_png.vtex";

/// What the screen's code sets that its sheets leave (`mainmenu.ts` shows the container, the
/// map scene is a picture here, a popup's panels flow down as `CPopupCustomLayout`'s do — the
/// sheets set `flow-children: none` where one must not), the blur targets drawn plain (CS2
/// blurs them only under the bars over them), a settings drop-down's choice kept clear of its
/// arrow (`DropDown`'s `expand.vsvg`, 32 px in from its right) and a waiting binding's key
/// centred in its box (`text-align: center`) [INFERENCE: CS2's code places both], the open
/// page blurred under a popup as the menu holding it is (it is drawn apart, [`ELEMENTS`]), and
/// the crosshair preview's buttons side by side where a language's names are long (CS2 draws
/// the Russian ones over each other).
const CSS: &str = "
#MainMenuCore, #MainMenuBackground { blur: none; }
#PauseMenuBackground { world-blur: mipmapgaussian( 4, 4, 4 ); }
CSGOMainMenu.PopupBackgroundBlur #JsMainMenuContent { blur: mipmapgaussian( 4, 4, 4 ); }
PopupCustomLayout { flow-children: down; }
.SettingsMenuDropdownContainer DropDown.PopupButton > Label, .SettingsMenuDropdownContainer DropDown.PopupButton:focus > Label { margin-right: 60px; }
#BindingLabelContainer.ActiveBindButton .BindingRowButton { width: 100%; }
.crosshair-preview-crontrols { flow-children: left; }
.crosshair-preview-crontrols Label { font-size: 16px; white-space: nowrap; text-overflow: shrink; }
.dynamic-xhair-buttons { width: fill-parent-flow( 1 ); }
#VanityPicker { flow-children: down; width: 480px; margin-top: 8px; }
.vanity-picker__row { flow-children: right; width: 100%; margin-bottom: 8px; }
.vanity-picker__row > Label { width: 180px; vertical-align: center; font-size: 18px; color: #ffffffcc; }
.vanity-picker__row DropDown { width: fill-parent-flow( 1 ); vertical-align: center; }
#VanityPicker DropDown.PopupButton > Label, #VanityPicker DropDown.PopupButton:focus > Label { margin-right: 60px; }
";

/// CS2's parts the game has nothing for.
const LEFT_OUT: &[&str] = &[
    "MainMenuNavBarWatch",
    "MainMenuNavBarOverwatch",
    "VacNet",
    "id-notifications-container",
    "MainMenuNavBarInventory",
    "MainMenuNavBarStore",
    "MainMenuNavBarNews",
    "JsMainMenuSidebar",
    "party-search-particles",
    "PartyChat",
    "MatchmakingReconnectPanel",
    "MainMenuVanityInfo",
    "JsActiveMissionPanel",
    "id-play-menu-pausemenu-annotations",
    "MainMenuNavBarVote",
    "MainMenuNavBarReportServer",
    "Scoreboard",
    "id-pausemenu-mission-panel",
    // The screen's managers, over it all (their code passes the pointer through; the popups'
    // shows while one does).
    "ContextMenuManager",
    "ItemPreviewDebugManager",
    "SteamNotificationsPlaceholder",
    "IntroMovie",
    "MainMenuVanityOverlay",
    "MainMenuVanityCapture",
    // The right column's streams, and its button to the vanity context menu (the drop-downs
    // stand in for it).
    "id-mainmenu-stream-panel",
    "VanityPanelGoToCharacterLoadout",
];

/// What a button does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A game menu command, run as GameUI's menu item runs it (`ResumeGame`).
    Menu(&'static str),
    /// Console text.
    Console(&'static str),
    /// The loadout menu opens.
    Loadout,
    /// Settings slid in.
    Settings,
    /// Home: settings slid out.
    Home,
    /// Settings' console text (a variable set, keys bound).
    Run(String),
    /// The crosshair preview's dynamic preview turned on or off.
    DynamicPreview(bool),
    /// A spray picked: its file, to be written as [`crate::spray::TEMPDECAL`].
    Spray(Vec<u8>),
    /// A code's crosshair imported: its variables and their values, the sizes still of the
    /// code's screen height, to be set all at once.
    Crosshair(Vec<(&'static str, String)>),
    /// Text for the clipboard (the crosshair's code).
    Copy(String),
}

/// The pause bar's button of the original's player list (its voices muted there), which CS2's
/// menu has none of: the id of the button it is made like and follows, its own, its icon and
/// label.
const PLAYERS_AFTER: &str = "MainMenuNavBarSwitchTeams";
const PLAYERS: &str = "MainMenuNavBarPlayers";
const PLAYERS_ICON: &str = "panorama/images/icons/ui/lobby.vsvg";
const PLAYERS_LABEL: &str = "#CS2Port_PlayerList";

/// The buttons, by id, and what they do.
const BUTTONS: &[(&str, Action)] = &[
    ("MainMenuNavBarHome", Action::Home),
    ("MainMenuNavBarSettings", Action::Settings),
    ("MainMenuNavBarQuit", Action::Menu("Quit")),
    ("MainMenuNavBarLoadout", Action::Loadout),
    ("MainMenuNavBarPlay", Action::Menu("OpenServerBrowser")),
    ("BrowserPopupOk", Action::Menu("OpenServerBrowser")),
    ("MainMenuNavBarResumeGame", Action::Menu("ResumeGame")),
    (PLAYERS_AFTER, Action::Console("chooseteam")),
    (PLAYERS, Action::Menu("OpenPlayerListDialog")),
    ("MainMenuNavBarExitGame", Action::Menu("Disconnect")),
];

/// The main menu scene's agent and weapon as the vanity drop-downs show them: the team
/// ([`cs2_items::loadout::T`], `CT`), its weapons (each its setting's value, `ak47`, and its
/// name as the loadout paints it, `AK-47 | Asiimov`), the one held.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Vanity {
    pub team: usize,
    pub weapons: Vec<(String, String)>,
    pub weapon: usize,
}

/// The vanity drop-downs: their panel, the team's and the weapon's, and what they show.
struct Picker {
    panel: usize,
    team: usize,
    weapon: usize,
    shown: Option<Vanity>,
}

/// The game as the menu shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    /// A level is loaded: the pause menu.
    pub in_game: bool,
    /// The game draws the main menu's scene behind it (CS2's `MapVanityPreviewPanel`); else a
    /// screenshot of the map stands in for it.
    pub scene: bool,
    /// The server browser's warning is not to show again ([`NEVER_SHOW`]).
    pub never_warn: bool,
    /// The screen, pixels.
    pub size: (u32, u32),
}

/// The menu's document and its input.
pub struct GameView {
    pub doc: Document,
    pub ui: Ui,
    pub settings: Option<Settings>,
    buttons: Vec<(usize, Action)>,
    background: Option<usize>,
    /// The navigation bar's radio buttons (none stays picked: each opens something else).
    tabs: Vec<usize>,
    /// What it was last laid out for: a level loaded, a scene behind it.
    in_game: Option<(bool, bool)>,
    never_warn: bool,
    /// The popups' panel, the server browser's warning and its buttons and toggle.
    popups: Option<usize>,
    warning: Option<BrowserWarning>,
    /// The crosshair's code's popup.
    code: Option<CodePopup>,
    /// The loading screen over the menu while a level loads.
    loading: Option<LoadingView>,
    /// The top bar's particles and the tabs they follow.
    top_bar: Option<TopBar>,
    /// The vanity drop-downs.
    picker: Option<Picker>,
    /// The plugins' panels.
    panels: Option<crate::panels::Panels>,
}

/// The top bar's particles (`MainMenuNavigateParticles`), the tabs' container and the tabs
/// they follow with their labels (`ParticleControls.UpdateMainMenuTopBar`'s lookup: the loadout
/// and play tabs, those the game has).
struct TopBar {
    fx: usize,
    container: usize,
    tabs: Vec<(usize, Option<usize>)>,
}

/// The top bar's particles' colours (`UpdateMainMenuTopBar`'s `Color` and `HColor`) and how many
/// of the scene's units its width is (32 × 35).
const TOP_BAR_COLOR: [f32; 3] = [85.0, 212.0, 238.0];
const TOP_BAR_HIGHLIGHT: [f32; 3] = [0.0, 255.0, 212.0];
const TOP_BAR_UNITS: f32 = 32.0 * 35.0;

#[derive(Clone, Copy)]
struct BrowserWarning {
    popup: usize,
    play: usize,
    ok: usize,
    cancel: usize,
    toggle: usize,
}

impl GameView {
    /// The menu, its settings with the plugin's `switches`; CS2's names in `language`, the
    /// original's files (the spray's logos) in `fs`.
    pub fn new(pano: &Panorama, switches: &[settings::Switches], language: &str, fs: Option<FileSystem>) -> Result<GameView, String> {
        let load = |path: &str| pano.layout(path).map_err(|e| format!("{path}: {e}"));
        let layout = load(LAYOUT)?;
        let mut styles = layout.styles.clone();
        let mut root = layout.root;
        // Settings in the content panel, with its tabs and its controls' layouts.
        let settings = load(settings::LAYOUT)?;
        styles.extend(settings.styles);
        let mut tabs = Vec::new();
        for (_, path) in settings::TABS {
            let tab = load(path)?;
            styles.extend(tab.styles);
            tabs.push(tab.root);
        }
        // The server browser's warning among the popups.
        let warning = load(BROWSER_POPUP)?;
        styles.extend(warning.styles);
        if let Some(popups) = find_node(&mut root, "PopupManager") {
            let mut popup = warning.root;
            popup.attrs.push(("id".to_owned(), "BrowserPopup".to_owned()));
            let mut buttons = popup.children.iter_mut().filter(|c| c.kind == "Panel").flat_map(|row| row.children.iter_mut()).filter(|b| b.kind == "TextButton");
            for id in ["BrowserPopupOk", "BrowserPopupCancel"] {
                if let Some(b) = buttons.next() {
                    b.attrs.push(("id".to_owned(), id.to_owned()));
                    // `#OK` is in none of the installed tables; `#UI_OK` is its text.
                    if let Some((_, text)) = b.attrs.iter_mut().find(|(k, v)| k == "text" && v == "#OK") {
                        "#UI_OK".clone_into(text);
                    }
                }
            }
            popups.children.push(popup);
        }
        // The crosshair's code's popup beside it: its own style sheets are its alone (one of
        // them changes every popup).
        let code = load(code_popup::LAYOUT)?;
        if let Some(popups) = find_node(&mut root, "PopupManager") {
            let mut popup = code_popup::node(code.root);
            popup.attrs.push((STYLES_ATTR.to_owned(), scope(&code.styles)));
            popups.children.push(popup);
        }
        let slider = load(settings::CONTROLS[0])?;
        let binder = load(settings::CONTROLS[1])?;
        let preview_controls = load(settings::CONTROLS[2])?;
        styles.extend(slider.styles);
        styles.extend(binder.styles);
        styles.extend(preview_controls.styles);
        if let Some(content) = root.children.iter_mut().find_map(|c| find_node(c, "JsMainMenuContent")) {
            content.children.push(settings::node(settings.root, tabs, &slider.root, &binder.root, &preview_controls.root, switches));
        }
        // The right column, its vanity controls the drop-downs.
        let right = load(RIGHT_COLUMN)?;
        styles.extend(right.styles);
        if let Some(column) = find_node(&mut root, "JsRightColumn") {
            column.load(right.root);
            if let Some(controls) = find_node(column, "VanityControls") {
                controls.children.push(picker_node());
            }
        }
        // The original's player list among the pause bar's buttons.
        if let Some(bar) = find_node(&mut root, "JsMainMenuNavBar")
            && let Some(k) = bar.children.iter().position(|c| c.attr("id") == Some(PLAYERS_AFTER))
        {
            let button = players_node(&bar.children[k]);
            bar.children.insert(k + 1, button);
        }
        // The plugins' panels in the pause menu.
        if let Some(input) = find_node(&mut root, "MainMenuInput") {
            input.children.push(crate::panels::Panels::node());
        }
        // The loading screen over it all.
        let loading = load(crate::loading::LAYOUT)?;
        styles.extend(loading.styles.iter().cloned());
        styles.extend(cs2_panorama::ui::TOOLTIP_STYLES.iter().map(|s| (*s).to_owned()));
        let (loading, slide) = crate::loading::node(loading);
        root.children.push(loading);
        let mut seen = std::collections::HashSet::new();
        styles.retain(|s| seen.insert(s.clone()));
        root.attrs.push((STYLES_ATTR.to_owned(), scope(&styles)));
        styles.extend(code.styles.into_iter().filter(|s| !seen.contains(s)));
        let styles: Vec<&str> = styles.iter().map(String::as_str).collect();
        let mut doc = pano.build(&root, &styles, &format!("{CSS}{}", crate::panels::CSS), &ELEMENTS);
        let loading = doc.tree.find(0, crate::loading::ROOT).map(|r| LoadingView::new(&mut doc, r, slide));
        let settings = doc.tree.find(0, "JsMainMenuContent").map(|content| Settings::new(&mut doc, content, fs, language));
        // Drop-downs open their menus over the content they are in.
        let mut ui = Ui::new();
        if let Some(content) = doc.tree.find(0, "JsMainMenuContent") {
            ui.add_popups(content);
        }
        // The vanity drop-downs' menus over the menu they are in (its panels lie over each
        // other there; the container flows them down).
        if let Some(input) = doc.tree.find(0, "MainMenuInput") {
            ui.add_popups(input);
        }
        if let Some(tooltips) = doc.tree.find(0, TOOLTIPS) {
            ui.set_tooltips(tooltips);
        }
        let tree = &mut doc.tree;
        for id in LEFT_OUT {
            if let Some(p) = tree.find(0, id) {
                tree.set_hidden(p, true);
            }
        }
        // The separators of the tabs left out.
        for p in tree.listeners(0, "mainmenu-top-navbar__play_seperator--small") {
            tree.set_hidden(p, true);
        }
        if let Some(c) = tree.find(0, "MainMenuContainerPanel") {
            tree.set_class(c, "show", true);
        }
        let buttons = BUTTONS.iter().filter_map(|(id, a)| tree.find(0, id).map(|p| (p, a.clone()))).collect();
        // The top bar's radio buttons (settings' tabs stay picked).
        let bar = tree.find(0, "MainMenuContainerPanel").unwrap_or(0);
        let content = tree.find(0, "JsMainMenuContent");
        let tabs = (0..tree.panels.len()).filter(|&i| tree.panels[i].kind == "RadioButton" && Some(i) != content && !content.is_some_and(|c| under(tree, i, c)) && under(tree, i, bar)).collect();
        let background = tree.find(0, "MainMenuMovieParent");
        let popups = tree.find(0, "PopupManager");
        if let Some(p) = popups {
            tree.set_hidden(p, true);
        }
        let warning = (|| {
            Some(BrowserWarning { popup: tree.find(0, "BrowserPopup")?, play: tree.find(0, "MainMenuNavBarPlay")?, ok: tree.find(0, "BrowserPopupOk")?, cancel: tree.find(0, "BrowserPopupCancel")?, toggle: tree.find(0, "NeverShowToggle")? })
        })();
        let top_bar = (|| {
            let tabs = ["MainMenuNavBarLoadout", "MainMenuNavBarPlay"].iter().filter_map(|id| tree.find(0, id)).map(|b| (b, tree.listeners(b, "mainmenu-top-navbar__radio-btn__label").first().copied())).collect();
            Some(TopBar { fx: tree.find(0, "MainMenuNavigateParticles")?, container: tree.find(0, "MainMenuNavBarCenterContainer")?, tabs })
        })();
        let picker = (|| Some(Picker { panel: tree.find(0, "VanityPicker")?, team: tree.find(0, "VanityTeam")?, weapon: tree.find(0, "VanityWeapon")?, shown: None }))();
        let panels = tree.find(0, crate::panels::ROOT).map(crate::panels::Panels::new);
        let code = content.and_then(|content| CodePopup::new(tree, content));
        if let Some(p) = &picker {
            tree.set_hidden(p.panel, true);
        }
        let mut view = GameView { doc, ui, settings, buttons, background, tabs, in_game: None, never_warn: false, popups, warning, code, loading, top_bar, picker, panels };
        view.update_top_bar(None);
        Ok(view)
    }

    /// `ParticleControls.UpdateMainMenuTopBar`: the top bar's particles gather under `tab` (one of
    /// [`TopBar::tabs`]) as it is picked, flashing; with none, in the middle. A control point set
    /// a step off first counts as changed even where it was.
    fn update_top_bar(&mut self, tab: Option<usize>) {
        let Some(bar) = &self.top_bar else { return };
        let tree = &self.doc.tree;
        let rect = |i: usize| tree.panels[i].rect;
        let picked = tab.and_then(|t| bar.tabs.iter().find(|(b, _)| *b == t)).filter(|_| rect(bar.fx).w > 0.0);
        let fx = bar.fx;
        let mut points: Vec<(usize, [f32; 3])> = Vec::new();
        match picked {
            Some(&(button, label)) => {
                let scalar = TOP_BAR_UNITS / rect(fx).w;
                let (c, b) = (rect(bar.container), rect(button));
                let center = (c.w * 0.5 - (b.x - c.x + b.w * 0.5)) * scalar;
                let width = (label.map_or(b.w, |l| rect(l).w) * 0.5 + 20.0) * scalar;
                points.extend([(1, [center + 1.0, 0.0, 0.0]), (1, [center, 0.0, 0.0]), (2, [width, 0.1, 0.25])]);
            }
            None => points.extend([(1, [1.0; 3]), (1, [0.0; 3]), (2, [96.0, 0.0, 0.75]), (16, TOP_BAR_COLOR), (17, TOP_BAR_HIGHLIGHT)]),
        }
        for (cp, pos) in points {
            self.doc.set_control_point(fx, cp, pos);
        }
    }

    /// The main menu, or the pause menu in a level.
    pub fn set_state(&mut self, state: State) {
        self.ui.set_screen(state.size);
        self.never_warn = state.never_warn;
        if self.in_game == Some((state.in_game, state.scene)) {
            return;
        }
        self.in_game = Some((state.in_game, state.scene));
        let tree = &mut self.doc.tree;
        tree.set_class(0, "MainMenuRootPanel--PauseMenuMode", state.in_game);
        if let Some(b) = self.background {
            let style = format!("width: 100%; height: 100%; background-image: url(\"{BACKGROUND}\"); background-size: cover; background-position: center;");
            tree.set_style(b, if state.in_game || state.scene { "" } else { &style });
        }
        for k in 0..ELEMENTS.len() {
            self.doc.changed(k);
        }
    }

    /// A level loading (`None`: done): the loading screen in place of the menu, at `now`.
    pub fn set_loading(&mut self, pano: &Panorama, loading: Option<&Loading>, now: f64) {
        let Some(view) = self.loading.as_mut() else { return };
        let was = view.shown(&self.doc);
        view.apply(pano, &mut self.doc, loading, now);
        if was != loading.is_some() {
            for id in ["MainMenuContainerPanel", "JsMainMenuContent"] {
                if let Some(p) = self.doc.tree.find(0, id) {
                    self.doc.tree.set_hidden(p, loading.is_some());
                }
            }
            for k in 0..ELEMENTS.len() {
                self.doc.changed(k);
            }
        }
    }

    /// The loading screen's slides at `now`.
    pub fn tick(&mut self, now: f64) {
        if let Some(view) = self.loading.as_mut()
            && view.shown(&self.doc)
        {
            view.tick(&mut self.doc, now);
        }
    }

    /// After input: what settings show of the game's files read as it is needed; a spray picked,
    /// made.
    pub fn refresh(&mut self, pano: &mut Panorama) -> Option<Action> {
        self.settings.as_mut()?.refresh(&mut self.doc, pano).map(Action::Spray)
    }

    /// The loading screen shows.
    pub fn loading_shown(&self) -> bool {
        self.loading.as_ref().is_some_and(|v| v.shown(&self.doc))
    }

    /// The game's values of the variables settings shows ([`Settings::cvars`]).
    pub fn set_values(&mut self, values: Vec<Option<String>>) {
        if let Some(s) = self.settings.as_mut() {
            s.set_values(&mut self.doc, values);
        }
    }

    /// The keys bound to each of settings' commands ([`Settings::binds`]).
    pub fn set_keys(&mut self, keys: Vec<Vec<String>>) {
        if let Some(s) = self.settings.as_mut() {
            s.set_keys(&mut self.doc, keys);
        }
    }

    /// The music kits settings offers ([`cs2_items::Catalog::music_kits`]).
    pub fn set_music_kits(&mut self, kits: &[(String, String)]) {
        if let Some(s) = self.settings.as_mut() {
            s.set_music_kits(&mut self.doc, kits);
        }
    }

    /// The video setup settings offers.
    pub fn set_video(&mut self, video: settings::Video) {
        if let Some(s) = self.settings.as_mut() {
            s.set_video(&mut self.doc, video);
        }
    }

    /// The crosshair settings' preview draws.
    pub fn set_crosshair(&mut self, params: Arc<CrosshairParams>) {
        if let Some(s) = self.settings.as_mut() {
            s.set_crosshair(&mut self.doc, params);
        }
    }

    /// The vanity drop-downs to show `vanity` (`None`: hidden, there being no scene).
    pub fn set_vanity(&mut self, vanity: Option<Vanity>) {
        let Some(p) = self.picker.as_mut() else { return };
        if p.shown == vanity {
            return;
        }
        self.doc.tree.set_hidden(p.panel, vanity.is_none());
        if let Some(v) = &vanity {
            cs2_panorama::ui::choose(&mut self.doc, p.team, v.team);
            let names: Vec<String> = v.weapons.iter().map(|(_, name)| name.clone()).collect();
            settings::fill_options(&mut self.doc, p.weapon, &names);
            cs2_panorama::ui::choose(&mut self.doc, p.weapon, v.weapon);
        }
        self.doc.touch(p.panel);
        p.shown = vanity;
        self.doc.changed(0);
    }

    /// The plugins' panels on the pause menu.
    pub fn set_panels(&mut self, panels: Vec<cs_plugin::PausePanel>) {
        if let Some(p) = self.panels.as_mut() {
            p.set(&mut self.doc, panels);
        }
    }

    /// The original's text for its tokens the labels show (those CS2 has none for).
    pub fn set_texts(&mut self, texts: &[(String, String)]) {
        let tree = &mut self.doc.tree;
        for i in 0..tree.panels.len() {
            let Some(token) = tree.panels[i].text.as_deref().filter(|t| t.starts_with('#') && !tree.panels[i].literal) else { continue };
            if let Some((_, text)) = texts.iter().find(|(t, _)| t == token) {
                let text = text.clone();
                tree.set_literal(i, &text);
            }
        }
        for k in 0..ELEMENTS.len() {
            self.doc.changed(k);
        }
    }

    /// Whether a page (settings) is open over the menu: it then takes the keys.
    pub fn page_open(&self) -> bool {
        self.settings.as_ref().is_some_and(Settings::is_open)
    }

    /// Whether it takes the keys: a page is open, or a text entry has the keyboard.
    pub fn takes_keys(&self) -> bool {
        self.page_open() || self.ui.focus().is_some()
    }

    /// Whether a binding waits for a key: the next key goes to [`GameView::key`].
    pub fn waiting(&self) -> bool {
        self.settings.as_ref().is_some_and(Settings::waiting)
    }

    /// The key a waiting binding takes (as `bind` names it).
    pub fn key(&mut self, key: &str) -> Vec<Action> {
        let mut run = Vec::new();
        if let Some(s) = self.settings.as_mut() {
            s.key(&mut self.doc, key, &mut run);
        }
        run.into_iter().map(Action::Run).collect()
    }

    pub fn input(&mut self, input: Input) -> Vec<Action> {
        let events = match input {
            // Esc leaves the crosshair's code, its entry having the keyboard or not.
            Input::Key(cs2_panorama::ui::Key::Escape) if self.code_open() => {
                self.close_code();
                return Vec::new();
            }
            // A code pasted takes the place of what its entry has, wherever the keyboard is.
            Input::Paste(t) if self.code_open() => {
                if let Some(code) = self.code {
                    code.paste(&mut self.doc, &mut self.ui, &t);
                }
                Vec::new()
            }
            Input::Pointer(x, y) => self.ui.pointer_move(&mut self.doc, x, y),
            Input::Button(down) => self.ui.pointer_button(&mut self.doc, down),
            Input::Context(_) | Input::Middle(_) => Vec::new(),
            Input::Wheel(n) => {
                self.ui.wheel(&mut self.doc, n);
                Vec::new()
            }
            Input::Text(t) | Input::Paste(t) => self.ui.text(&mut self.doc, &t),
            // Esc leaves a page (a text entry or a drop-down's menu first).
            Input::Key(cs2_panorama::ui::Key::Escape) if self.ui.focus().is_none() && !self.ui.menu_open() => {
                self.show_popup(None);
                self.set_page(false);
                self.update_top_bar(None);
                return vec![Action::Home];
            }
            Input::Key(k) => self.ui.key(&mut self.doc, k).1,
        };
        let mut out = Vec::new();
        let dynamic = self.settings.as_ref().map(Settings::dynamic_preview);
        for e in events {
            if self.code_event(e, &mut out) {
                continue;
            }
            let mut run = Vec::new();
            if let Some(s) = self.settings.as_mut()
                && s.event(&mut self.doc, e, &mut run)
            {
                out.extend(run.into_iter().map(Action::Run));
                continue;
            }
            if let Some(p) = self.panels.as_mut()
                && p.event(&mut self.doc, e, &mut run)
            {
                out.extend(run.into_iter().map(Action::Run));
                continue;
            }
            // A vanity drop-down's choice sets the scene's setting (`_SwitchVanity`, the weapon
            // context menu's item); the game then shows it.
            if let (Some(p), Event::Chose(d, k)) = (&self.picker, e)
                && let Some(v) = &p.shown
            {
                if d == p.team && let Some(team) = TEAM_VALUES.get(k) {
                    out.push(Action::Run(format!("{TEAM_SETTING} {team}")));
                    continue;
                }
                if d == p.weapon && let (Some((weapon, _)), Some(setting)) = (v.weapons.get(k), WEAPON_SETTINGS.get(v.team)) {
                    out.push(Action::Run(format!("{setting} {weapon}")));
                    continue;
                }
            }
            let p = match e {
                Event::Activated(p) | Event::Toggled(p, true) => p,
                _ => continue,
            };
            // None stays picked: one that did would not answer its next press.
            if self.tabs.contains(&p) {
                cs2_panorama::ui::set_selected(&mut self.doc, p, false);
            }
            if self.top_bar.as_ref().is_some_and(|b| b.tabs.iter().any(|(t, _)| *t == p)) {
                self.update_top_bar(Some(p));
            }
            if let Some(w) = self.warning {
                // Play warns first, as CS2 does; its toggle keeps it from warning again. Its tab
                // sounds as `MainMenu.NavigateToTab` sounds it (`tab_` and the tab's layout).
                if p == w.play {
                    self.doc.tree.sounds.push("tab_mainmenu_play".to_owned());
                }
                if p == w.play && !self.never_warn {
                    self.show_popup(Some(w.popup));
                    continue;
                }
                if p == w.ok || p == w.cancel {
                    self.show_popup(None);
                    if self.doc.tree.has_state(w.toggle, cs2_panorama::css::PanelState::Selected) {
                        out.push(Action::Run(format!("{NEVER_SHOW} 1")));
                    }
                }
            }
            if let Some(action) = self.buttons.iter().find(|(b, _)| *b == p).map(|(_, a)| a.clone()) {
                match action {
                    Action::Settings => {
                        if !self.page_open() {
                            self.doc.tree.sounds.push("tab_settings_settings".to_owned());
                        }
                        self.set_page(true);
                        self.update_top_bar(None);
                    }
                    Action::Home => {
                        self.set_page(false);
                        self.update_top_bar(None);
                    }
                    Action::Loadout => self.doc.tree.sounds.push("UIPanorama.tab_mainmenu_loadout".to_owned()),
                    _ => {}
                }
                out.push(action);
            }
        }
        if let Some(now) = self.settings.as_ref().map(Settings::dynamic_preview).filter(|now| Some(*now) != dynamic) {
            out.push(Action::DynamicPreview(now));
        }
        out
    }

    /// The crosshair's code's popup shows.
    fn code_open(&self) -> bool {
        self.code.is_some_and(|c| !self.doc.tree.panels[c.popup].classes.iter().any(|k| k == "Hidden"))
    }

    fn close_code(&mut self) {
        self.ui.blur(&mut self.doc);
        self.show_popup(None);
    }

    /// An event on the crosshair's code's popup, or the button that opens it; whether it was one.
    fn code_event(&mut self, e: Event, out: &mut Vec<Action>) -> bool {
        let (Some(code), Some(settings)) = (self.code, self.settings.as_ref()) else { return false };
        match code.event(&mut self.doc, &mut self.ui, e, || settings.crosshair_code()) {
            Some(Did::Open) => self.show_popup(Some(code.popup)),
            Some(Did::Close) => self.close_code(),
            Some(Did::Import(crosshair)) => {
                out.push(Action::Crosshair(settings.import(&crosshair)));
                self.close_code();
            }
            Some(Did::Copy(text)) => out.push(Action::Copy(text)),
            Some(Did::Checked) => {}
            None => return false,
        }
        true
    }

    /// Shows `popup` over the menu (`None`: none).
    fn show_popup(&mut self, popup: Option<usize>) {
        let Some(popups) = self.popups else { return };
        self.doc.tree.set_hidden(popups, popup.is_none());
        for p in [self.warning.map(|w| w.popup), self.code.map(|c| c.popup)].into_iter().flatten() {
            self.doc.tree.set_class(p, "Hidden", popup != Some(p));
        }
        // `popupbackground="dim"`: the menu blurs under it (SetPopupBackgroundBlur).
        self.doc.tree.set_class(0, "PopupBackgroundBlur", popup.is_some());
        self.doc.touch(popups);
        self.doc.touch(0);
    }

    fn set_page(&mut self, open: bool) {
        if let Some(s) = self.settings.as_mut() {
            s.set_open(&mut self.doc, open);
        }
        if let Some(p) = self.panels.as_mut() {
            p.set_hidden(&mut self.doc, open);
        }
    }
}

/// Style sheets `styles`, and the menu's own rules, as a panel's scope ([`STYLES_ATTR`]).
fn scope(styles: &[String]) -> String {
    format!("{}|{}", styles.join("|"), cs2_panorama::OWN_STYLES)
}

/// The vanity drop-downs' panel: a row each, its label and its drop-down (the teams' options
/// here, the weapons' filled by the game).
fn picker_node() -> cs2_panorama::layout::Node {
    use cs2_panorama::layout::Node;
    let node = |kind: &str, attrs: &[(&str, &str)], children: Vec<Node>| Node { kind: kind.to_owned(), attrs: attrs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(), children };
    let row = |text: &str, id: &str, options: Vec<Node>| {
        node("Panel", &[("class", "vanity-picker__row")], vec![node("Label", &[("text", text)], Vec::new()), node("DropDown", &[("id", id), ("class", "PopupButton White")], options)])
    };
    let teams = PICKER_TEAMS.iter().map(|t| node("Label", &[("text", t)], Vec::new())).collect();
    node("Panel", &[("id", "VanityPicker")], vec![row(PICKER_TEAM, "VanityTeam", teams), row(PICKER_WEAPON, "VanityWeapon", Vec::new())])
}

/// The player list's button, made like pause bar button `like`.
fn players_node(like: &cs2_panorama::layout::Node) -> cs2_panorama::layout::Node {
    let mut button = like.clone();
    let set = |n: &mut cs2_panorama::layout::Node, name: &str, value: &str| {
        if let Some((_, v)) = n.attrs.iter_mut().find(|(k, _)| k == name) {
            value.clone_into(v);
        }
    };
    set(&mut button, "id", PLAYERS);
    set(&mut button, "onactivate", "");
    for part in &mut button.children {
        set(part, "src", PLAYERS_ICON);
        set(part, "text", PLAYERS_LABEL);
    }
    button
}

fn find_node<'a>(n: &'a mut cs2_panorama::layout::Node, id: &str) -> Option<&'a mut cs2_panorama::layout::Node> {
    if n.attr("id") == Some(id) {
        return Some(n);
    }
    n.children.iter_mut().find_map(|c| find_node(c, id))
}

fn under(tree: &cs2_panorama::tree::Tree, mut i: usize, above: usize) -> bool {
    loop {
        if i == above {
            return true;
        }
        match tree.panels[i].parent {
            Some(p) => i = p,
            None => return false,
        }
    }
}

enum ToGame {
    State(State),
    Input(Input),
    /// The game's values of the variables settings shows.
    Values(Vec<Option<String>>),
    /// The keys bound to settings' commands.
    Keys(Vec<Vec<String>>),
    /// The key pressed while a binding waits.
    Key(String),
    /// The original's text for the tokens settings shows of its options.
    Texts(Vec<(String, String)>),
    /// The video setup.
    Video(settings::Video),
    /// The crosshair the preview draws.
    Crosshair(Arc<CrosshairParams>),
    /// A level loading, or done.
    Loading(Option<Loading>),
    /// The vanity drop-downs' contents, or none.
    Vanity(Option<Vanity>),
    /// The plugins' panels.
    Panels(Vec<cs_plugin::PausePanel>),
    /// The game took a drawing: the next may follow. The game takes them only while the menu
    /// shows, which the thread does not know; one drawn while it is hidden waits for it alone.
    Taken,
}

enum FromGame {
    Drawn(Drawn),
    Action(Action),
    /// The variables and commands settings shows.
    Settings { cvars: Vec<String>, binds: Vec<String> },
    /// A page opened or closed over the menu (or a text entry took the keyboard or let it go), a
    /// binding waits for a key or no longer.
    Page(bool),
    Waiting(bool),
    /// What was just drawn shows the loading screen, or not.
    LoadingShown(bool),
}

/// What the game tells the menu each frame besides its [`State`]: a variable's value (`None`
/// without it), the keys bound to a command, the original's text for a token, the video setup,
/// the crosshair as the settings' preview draws it, a level loading, the scene's agent and
/// weapon (none without the scene), the plugins' panels on the pause menu.
#[derive(Clone, Copy)]
pub struct Game<'a> {
    pub cvar: &'a dyn Fn(&str) -> Option<String>,
    pub keys: &'a dyn Fn(&str) -> Vec<String>,
    pub text: &'a dyn Fn(&str) -> String,
    pub video: &'a settings::Video,
    pub crosshair: &'a Arc<CrosshairParams>,
    pub loading: Option<&'a Loading>,
    pub vanity: Option<&'a Vanity>,
    pub panels: &'a [cs_plugin::PausePanel],
}

/// The menu's thread and what it last drew.
pub struct GameMenu {
    language: String,
    /// The plugin's switches settings shows.
    switches: &'static [settings::Switches],
    /// The original's files.
    fs: FileSystem,
    thread: Option<(Sender<ToGame>, Receiver<FromGame>, JoinHandle<()>)>,
    sent: Option<State>,
    drawn: Option<Drawn>,
    /// The variables settings shows, and their values as last told; its commands and their keys.
    cvars: Vec<String>,
    values: Vec<Option<String>>,
    binds: Vec<String>,
    keys: Vec<Vec<String>>,
    /// A page is open over the menu: it takes the keys; a binding waits for one.
    page: bool,
    waiting: bool,
    /// The video setup, the crosshair and the loading as last told; what it last drew shows
    /// the loading screen.
    video: Option<settings::Video>,
    crosshair: Option<Arc<CrosshairParams>>,
    loading: Option<Loading>,
    loading_shown: bool,
    /// The vanity drop-downs' contents and the plugins' panels as last told.
    vanity: Option<Vanity>,
    panels: Vec<cs_plugin::PausePanel>,
}

impl GameMenu {
    /// The menu, with text in `language` and the plugin's `switches` in settings, which read the
    /// original's files in `fs`; its thread starts when it first shows.
    pub fn new(language: &str, switches: &'static [settings::Switches], fs: &FileSystem) -> GameMenu {
        GameMenu { language: language.to_owned(), switches, fs: fs.clone(), thread: None, sent: None, drawn: None, cvars: Vec::new(), values: Vec::new(), binds: Vec::new(), keys: Vec::new(), page: false, waiting: false, video: None, crosshair: None, loading: None, loading_shown: false, vanity: None, panels: Vec::new() }
    }

    /// Once a frame while it shows: tells it the game's state, the values of the variables
    /// settings shows (`cvar`: a variable's value, `None` without it) and the keys bound to its
    /// commands (`keys`), and takes what it drew and what its buttons did.
    pub fn sync(&mut self, state: State, game: &Game) -> Vec<Action> {
        let Game { cvar, keys, text, video, crosshair, loading, vanity, panels } = *game;
        if self.thread.is_none() {
            self.thread = spawn(&self.language, self.switches, self.fs.clone());
            // The original's text for its options' labels.
            self.send(ToGame::Texts(settings::tokens().into_iter().map(|t| (t.to_owned(), text(t))).collect()));
        }
        if self.video.as_ref() != Some(video) {
            self.video = Some(video.clone());
            self.send(ToGame::Video(video.clone()));
        }
        if self.crosshair.as_ref() != Some(crosshair) {
            self.crosshair = Some(Arc::clone(crosshair));
            self.send(ToGame::Crosshair(Arc::clone(crosshair)));
        }
        if self.sent != Some(state) {
            self.sent = Some(state);
            self.send(ToGame::State(state));
        }
        if self.vanity.as_ref() != vanity {
            self.vanity = vanity.cloned();
            self.send(ToGame::Vanity(self.vanity.clone()));
        }
        if self.panels != panels {
            self.panels = panels.to_vec();
            self.send(ToGame::Panels(self.panels.clone()));
        }
        // A loading step: the screen waits a moment for its drawing (the level's loading holds
        // the frames back), once the loading screen shows.
        let mut received = Vec::new();
        if self.loading.as_ref() != loading {
            // A loading beginning waits for its screen itself: the game's own loading dialog
            // would show till it is drawn, and the first of the loading holds that frame.
            let begins = self.loading.is_none() && loading.is_some();
            self.loading = loading.cloned();
            self.send(ToGame::Loading(self.loading.clone()));
            // (A loading that is over waits for nothing: the frame goes on.)
            if self.loading.is_some()
                && (self.loading_shown || begins)
                && let Some((_, rx, _)) = &self.thread
            {
                let until = Instant::now() + if begins { LOADING_BEGIN_WAIT } else { LOADING_WAIT };
                let mut shows = !begins;
                while let Ok(m) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    shows |= matches!(m, FromGame::LoadingShown(true));
                    let drawn = matches!(m, FromGame::Drawn(_));
                    if drawn {
                        self.send(ToGame::Taken);
                    }
                    received.push(m);
                    if drawn && shows {
                        break;
                    }
                }
            }
        }
        let waited = received.len();
        received.extend(self.thread.as_ref().map(|(_, rx, _)| rx.try_iter().collect::<Vec<_>>()).unwrap_or_default());
        for _ in received[waited..].iter().filter(|m| matches!(m, FromGame::Drawn(_))) {
            self.send(ToGame::Taken);
        }
        let mut actions = Vec::new();
        for m in received {
            match m {
                FromGame::Drawn(d) => match self.drawn.as_mut() {
                    Some(have) => have.merge(d),
                    None => self.drawn = Some(d),
                },
                FromGame::Action(a) => actions.push(a),
                FromGame::Settings { cvars, binds } => {
                    (self.cvars, self.binds) = (cvars, binds);
                    self.values.clear();
                    self.keys.clear();
                }
                FromGame::Page(open) => self.page = open,
                FromGame::Waiting(on) => self.waiting = on,
                FromGame::LoadingShown(on) => self.loading_shown = on,
            }
        }
        let values: Vec<Option<String>> = self.cvars.iter().map(|c| cvar(c)).collect();
        if values != self.values {
            self.values.clone_from(&values);
            self.send(ToGame::Values(values));
        }
        // Read while settings show.
        if self.page {
            let bound: Vec<Vec<String>> = self.binds.iter().map(|b| settings::keys_of(b, keys)).collect();
            if bound != self.keys {
                self.keys.clone_from(&bound);
                self.send(ToGame::Keys(bound));
            }
        }
        actions
    }

    /// A window event while it shows and has the mouse, `cursor` where it leaves the pointer on
    /// the screen (the video mode's pixels, which it is laid out in), `modifiers` the modifier
    /// keys held (Ctrl+V pastes): whether it took it (the buttons and the wheel; the pointer's
    /// moves go on to the game's cursor too, the keys to the game, Esc resuming as GameUI's
    /// does).
    pub fn on_event(&mut self, event: &WindowEvent, key: Option<&str>, cursor: (i32, i32), modifiers: ModifiersState) -> bool {
        // A waiting binding takes the next key or button (`key`: as `bind` names it).
        if self.waiting {
            if let Some(k) = key {
                self.waiting = false;
                self.send(ToGame::Key(k.to_owned()));
                return true;
            }
            if matches!(event, WindowEvent::KeyboardInput { .. } | WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. }) {
                return true;
            }
        }
        // A page takes the keys too (Esc closes it).
        if self.page && matches!(event, WindowEvent::KeyboardInput { .. } | WindowEvent::Ime(_)) {
            if let Some(input) = crate::input_of(event, cursor, modifiers) {
                self.send(ToGame::Input(input));
            }
            return true;
        }
        if !matches!(event, WindowEvent::CursorMoved { .. } | WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. }) {
            return false;
        }
        if let Some(input) = crate::input_of(event, cursor, modifiers) {
            self.send(ToGame::Input(input));
        }
        !matches!(event, WindowEvent::CursorMoved { .. })
    }

    /// What it last drew shows the loading screen (the game's loading dialog may then hide).
    pub fn loading_shown(&self) -> bool {
        self.loading_shown && self.loading.is_some()
    }

    /// What was drawn since the last call.
    pub fn take_drawn(&mut self) -> Option<Drawn> {
        self.drawn.take()
    }

    fn send(&self, m: ToGame) {
        if let Some((tx, _, _)) = &self.thread {
            let _ = tx.send(m);
        }
    }
}

impl Drop for GameMenu {
    fn drop(&mut self) {
        if let Some((tx, rx, thread)) = self.thread.take() {
            drop(tx);
            drop(rx);
            let _ = thread.join();
        }
    }
}

fn spawn(language: &str, switches: &'static [settings::Switches], fs: FileSystem) -> Option<(Sender<ToGame>, Receiver<FromGame>, JoinHandle<()>)> {
    let (tx, to_game) = mpsc::channel();
    let (from_game, rx) = mpsc::channel();
    let language = language.to_owned();
    let thread = std::thread::Builder::new().name("cs2-gamemenu".to_owned()).spawn(move || run(&language, switches, fs, &to_game, &from_game)).map_err(|e| log::warn!("CS2 game menu thread: {e}")).ok()?;
    Some((tx, rx, thread))
}

/// The menu's thread: Panorama and the document loaded once, the state and input applied, what
/// changed drawn at most [`FRAME_RATE`] times a second, each drawing once the game took the one
/// before ([`ToGame::Taken`]: a hidden menu's drawings would pile up in the channel).
fn run(language: &str, switches: &[settings::Switches], fs: FileSystem, rx: &Receiver<ToGame>, tx: &Sender<FromGame>) {
    let started = Instant::now();
    let mut pano = match Panorama::load(language) {
        Ok(p) => p,
        Err(e) => return log::warn!("CS2 game menu: {e}"),
    };
    let mut view = match GameView::new(&pano, switches, language, Some(fs)) {
        Ok(v) => v,
        Err(e) => return log::warn!("CS2 game menu: {e}"),
    };
    if let Some(s) = &view.settings
        && tx.send(FromGame::Settings { cvars: s.cvars.clone(), binds: s.binds.clone() }).is_err()
    {
        return;
    }
    let mut size = (0u32, 0u32);
    let frame = Duration::from_secs(1) / FRAME_RATE;
    let mut last_draw: Option<Instant> = None;
    let mut untaken = false;
    let mut kits_read = false;
    loop {
        let due = last_draw.map_or_else(Instant::now, |t| t + frame);
        let first = if !untaken && (view.doc.busy() || view.loading_shown()) {
            let wait = if view.doc.busy() { due.saturating_duration_since(Instant::now()) } else { LOADING_TICK };
            match rx.recv_timeout(wait) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            }
        };
        let mut messages: Vec<ToGame> = first.into_iter().collect();
        loop {
            match rx.try_recv() {
                Ok(m) => messages.push(m),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        for m in messages {
            match m {
                ToGame::State(state) => {
                    size = state.size;
                    view.set_state(state);
                }
                ToGame::Input(input) => {
                    let (page, waiting) = (view.takes_keys(), view.waiting());
                    for a in view.input(input) {
                        if tx.send(FromGame::Action(a)).is_err() {
                            return;
                        }
                    }
                    if view.takes_keys() != page && tx.send(FromGame::Page(view.takes_keys())).is_err() {
                        return;
                    }
                    if view.waiting() != waiting && tx.send(FromGame::Waiting(view.waiting())).is_err() {
                        return;
                    }
                }
                ToGame::Values(values) => view.set_values(values),
                ToGame::Keys(keys) => view.set_keys(keys),
                // Only where CS2 has no text of its own.
                ToGame::Texts(texts) => {
                    let texts: Vec<(String, String)> = texts.into_iter().filter(|(t, _)| pano.text(t).is_none()).collect();
                    view.set_texts(&texts);
                }
                ToGame::Video(video) => view.set_video(video),
                ToGame::Crosshair(params) => view.set_crosshair(params),
                ToGame::Loading(loading) => view.set_loading(&pano, loading.as_ref(), started.elapsed().as_secs_f64()),
                ToGame::Vanity(vanity) => view.set_vanity(vanity),
                ToGame::Panels(panels) => view.set_panels(panels),
                ToGame::Key(key) => {
                    for a in view.key(&key) {
                        if tx.send(FromGame::Action(a)).is_err() {
                            return;
                        }
                    }
                }
                ToGame::Taken => untaken = false,
            }
        }
        if let Some(a) = view.refresh(&mut pano)
            && tx.send(FromGame::Action(a)).is_err()
        {
            return;
        }
        // The music kits' names, once settings first open.
        if !kits_read && view.settings.as_ref().is_some_and(Settings::is_open) {
            kits_read = true;
            if let Some(catalog) = cs2_items::Catalog::shared(language) {
                view.set_music_kits(&catalog.music_kits());
            }
        }
        view.tick(started.elapsed().as_secs_f64());
        if untaken || size.0 == 0 || Instant::now() < due {
            continue;
        }
        if let Some(drawn) = pano.render(&mut view.doc, size.0, size.1, started.elapsed().as_secs_f64()) {
            last_draw = Some(Instant::now());
            if tx.send(FromGame::LoadingShown(view.loading_shown())).is_err() || tx.send(FromGame::Drawn(drawn)).is_err() {
                return;
            }
            untaken = true;
        }
    }
}
