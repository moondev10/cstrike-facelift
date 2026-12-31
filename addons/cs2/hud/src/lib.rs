//! Counter-Strike 2's HUD as a Panorama document (`cs2-panorama`) of the installed game's HUD
//! layouts: the game's panel code and scripts are replaced by controllers fed from the engine's
//! HUD state.

pub mod alerts;
pub mod avatar;
pub mod buymenu;
pub mod chat;
pub mod classselect;
pub mod controllers;
pub mod deathpanel;
pub mod deathnotice;
pub mod econ;
pub mod motd;
pub mod progress;
pub mod radio;
pub mod radar;
pub mod scoreboard;
pub mod specbar;
pub mod targetid;
pub mod teamselect;
pub mod weaponselection;
pub mod winpanel;
pub mod worker;

/// The game's HUD layout; its panels (`CSGOMoneyPanel`, …) load the elements' layouts.
pub const HUD_LAYOUT: &str = "panorama/layout/hud/hud.vxml";

/// The health, armour and ammunition bar: its panel type and layout.
pub const HEALTH_AMMO: (&str, &str) = ("CSGOHudHealthAmmoCenter", "panorama/layout/hud/hudhealthammocenter.vxml");
/// The money counter: its panel type and layout.
pub const MONEY: (&str, &str) = ("CSGOMoneyPanel", "panorama/layout/hud/hudmoney.vxml");
/// The scores, round timer and players alive at the top: its panel type and layout.
pub const TEAM_COUNTER: (&str, &str) = ("CSGOHudTeamCounter", "panorama/layout/hud/hudteamcounter.vxml");
/// The radar: its panel type and layout.
pub const RADAR: (&str, &str) = ("CSGOHudRadar", "panorama/layout/hud/hudradar.vxml");
/// The scoreboard: the HUD's container and the layout it loads.
pub const SCOREBOARD: (&str, &str) = ("CSGOScoreboardContainer", "panorama/layout/scoreboard.vxml");
/// The buy menu: its panel type and layout.
pub const BUY_MENU: (&str, &str) = ("CSGOBuyMenu", "panorama/layout/buymenu.vxml");
/// The chat: its panel type and layout.
pub const CHAT: (&str, &str) = ("CSGOHudChat", "panorama/layout/hud/hudchat.vxml");
/// The kill feed.
pub const DEATH_NOTICE: (&str, &str) = ("CSGOHudDeathNotice", "panorama/layout/hud/huddeathnotice.vxml");
/// The reticle: the target ID under the crosshair (CS2's crosshair itself is drawn apart).
pub const RETICLE: (&str, &str) = ("CSGOHudReticle", "panorama/layout/hud/hudreticle.vxml");
/// The weapon selection (the buy menu's embedded one loads it too).
pub const WEAPON_SELECTION: (&str, &str) = ("CSGOHudWeaponSelection", "panorama/layout/hud/hudweaponselection.vxml");
/// The team select menu: its panel type and layout.
pub const TEAM_SELECT: (&str, &str) = ("CSGOTeamSelectMenu", "panorama/layout/teamselectmenu.vxml");
/// The original's class menu, which CS2 lacks: CS2's team select menu made over
/// ([`classselect`]), a panel of its own at the HUD's end.
pub const CLASS_SELECT: (&str, &str) = ("CSGOClassSelectMenu", "panorama/layout/teamselectmenu.vxml");
/// The original's text windows (the MOTD, the map briefing, the spectator help), which CS2
/// lacks: CS2's news popup ([`motd`]), a panel of its own at the HUD's end.
pub const MOTD: (&str, &str) = ("PopupCustomLayout", "panorama/layout/popups/popup_news.vxml");
/// The centre messages.
pub const ALERTS: (&str, &str) = ("CSGOHudAlerts", "panorama/layout/hud/hudalerts.vxml");
/// Where damage came from.
pub const DAMAGE_INDICATOR: (&str, &str) = ("CSGOHudDamageIndicator", "panorama/layout/hud/huddamageindicator.vxml");
/// Who killed the local player.
pub const DEATH_PANEL: (&str, &str) = ("CSGOHudDeathPanel", "panorama/layout/hud/huddeathpanel.vxml");
/// Who won the round.
pub const WIN_PANEL: (&str, &str) = ("CSGOHudWinPanel", "panorama/layout/hud/hudwinpanel.vxml");
/// Who is speaking.
pub const VOICE: (&str, &str) = ("CSGOHudVoiceStatus", "panorama/layout/hud/hudvoicestatus.vxml");
/// The text menus (radio).
pub const RADIO: (&str, &str) = ("CSGOHudRadio", "panorama/layout/hud/hudradio.vxml");
/// The hints.
pub const HINT: (&str, &str) = ("CSGOHudHintText", "panorama/layout/hud/hudhinttext.vxml");
/// The bomb's plant and defuse bar.
pub const PROGRESS_BAR: (&str, &str) = ("CSGOHudProgressBar", "panorama/layout/hud/hudprogressbar.vxml");
/// What the HUD's sheets leave: the HUD's bottom line (the money, the health and ammunition, the
/// grenades) goes while the team and class menus have their buttons there, and the buy menu's
/// description of an item is over the weapons held on a 4:3 screen, where CS2 has it on them.
pub const CSS: &str = "
.HUD--team-select-menu-is-open CSGOMoneyPanel, .HUD--team-select-menu-is-open CSGOHudHealthAmmoCenter, .HUD--team-select-menu-is-open CSGOHudWeaponSelection { visibility: collapse; }
.AspectRatio4x3 .buymenu-item-info { y: 604px; }
";
/// Layouts whose snippets the elements' code loads: the team select's avatars; and those whose
/// style sheets it needs: the text tooltip's (the scoreboard's).
pub const SNIPPET_LAYOUTS: [&str; 3] = ["panorama/layout/avatar.vxml", "panorama/layout/tooltips/tooltip_base.vxml", "panorama/layout/tooltips/tooltip_text.vxml"];
