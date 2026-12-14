//! The plugin's switches: its archived, hidden cvars (the CS2 layer's parts the settings turn
//! on and off, and CS2's own cvars the layer goes by), their rows in the main menu's settings,
//! and the commands and cvars the plugin registers.

use cs2_effects::weather;
use cs2_level::{SKY_DEFAULT, SKY_OPTIONS};
use cs2_menu::settings::{Choice, Switches};
use gs_console::cvar::flags;
use gs_console::{Console, cmd_flags};

use crate::{punch, quiet};

/// The switch of the CS2 agents on the players (an archived, hidden cvar; off by default) and
/// its label's token.
pub(crate) const PLAYER_MODELS: (&str, &str) = ("cs2_player_models", "#CS2Port_PlayerModels");
/// The switch of the status bar's player ID line drawn as CS2's target ID, under the crosshair
/// (an archived, hidden cvar; on by default).
pub(crate) const TARGET_ID: (&str, &str) = ("cs2_target_id", "#CS2Port_TargetId");
/// The switch of CS2's weapons in the world in place of the engine's models of them
/// (`cs2_models::WorldFrame`; an archived, hidden cvar; on by default).
pub(crate) const WORLD_WEAPONS: (&str, &str) = ("cs2_world_weapons", "#CS2Port_WorldWeapons");
/// The switch of CS2's first-person legs: the body of the player the view looks out of, drawn
/// as their team's agent the way CS2's legs layers draw it (CS2's `cl_firstperson_legs`; an
/// archived, hidden cvar; on by default).
pub(crate) const LEGS: (&str, &str) = ("cs2_legs", "#CS2Port_Legs");
/// The switch of that player's own shadow (their agent and what they hold, cast into the CS2
/// world's shadow maps; an archived, hidden cvar; on by default).
pub(crate) const OWN_SHADOW: (&str, &str) = ("cs2_own_shadow", "#CS2Port_OwnShadow");
/// The switch of CS2's glow around the local player's teammates' agents (an archived, hidden
/// cvar; off by default).
pub(crate) const GLOW_TEAMMATES: (&str, &str) = ("cs2_glow_teammates", "#CS2Port_GlowTeammates");
/// The switch of CS2's own view model motion off the eye in place of 1.6's gun bob
/// (`cs2_models::MotionInput`; an archived, hidden cvar; on by default).
pub(crate) const VIEWMODEL_MOTION: (&str, &str) = ("cs2_viewmodel_motion", "#CS2Port_ViewModelMotion");
/// The switch of CS2's sniper scope in place of 1.6's (`cs2_render::scope`; an archived, hidden
/// cvar; on by default), and CS2's own cvars it goes by: `cl_crosshair_sniper_width` (the
/// cross lines' width) and `cl_sniper_show_inaccuracy` (the spread's reach shown at the
/// lines' crossing), with CS2's defaults.
pub(crate) const SCOPE: (&str, &str) = ("cs2_scope", "#CS2Port_Scope");
pub(crate) const SCOPE_LINE_WIDTH: (&str, &str) = ("cl_crosshair_sniper_width", "1");
/// CS2's own cvar of the view model's shadows on itself (its gun's on its arms), with the
/// value of CS2's video presets but the lowest (client.dll's preset tables `sub_180DE93B0`,
/// `sub_180DE9D10`, `sub_180DEA1C0`: `setting.csm_viewmodel_shadows` 1; `sub_180DE9860`'s 0).
pub(crate) const VIEWMODEL_SHADOWS: (&str, &str) = ("csm_viewmodel_shadows", "1");
pub(crate) const SCOPE_SHOW_INACCURACY: (&str, &str) = ("cl_sniper_show_inaccuracy", "1");
/// The switch of CS2's grenade effects in place of the engine's (an HE grenade's explosion, a
/// flashbang's burst and its blinding of the view; an archived, hidden cvar; on by default).
pub(crate) const GRENADES: (&str, &str) = ("cs2_grenades", "#CS2Port_Grenades");
/// The switch of the world lit the CS2 way (`cs2_world`; an archived, hidden cvar; on by
/// default).
pub(crate) const WORLD: (&str, &str) = ("cs2_world", "#CS2Port_World");
/// The sky of the world lit the CS2 way (`cs2_sky`; an archived, hidden cvar): CS2's sky like
/// the map's by default, the original's, or one of CS2's ([`SKY_OPTIONS`]).
pub(crate) const SKY: (&str, &str) = ("cs2_sky", "#CS2Port_Sky");
/// The colours of the world lit the CS2 way (`cs2_world_colours`; an archived, hidden cvar; not
/// CS2's): CS2's own by default, or graded less faded ([`grade`]).
pub(crate) const COLOURS: (&str, &str) = ("cs2_world_colours", "#CS2Port_WorldColours");
const COLOURS_OPTIONS: &[(&str, &str)] = &[("#CS2Port_WorldColours_Cs2", "cs2"), ("#CS2Port_WorldColours_Vivid", "vivid"), ("#CS2Port_WorldColours_Classic", "classic")];

/// The grade of [`COLOURS`]' `value`: "classic" at 1.6's colours, "vivid" halfway to them; else
/// CS2's own. [measured on de_dust2's sunlit views: mean saturation 0.25–0.32 and darkest
/// percent of luminance 0.16–0.26 under CS2's colours, 0.37–0.43 and 0.02–0.09 in 1.6;
/// "classic" brings them to 0.40–0.51 and 0.08–0.14, "vivid" to 0.32–0.40 and 0.15–0.21.]
pub(crate) fn grade(value: &str) -> cs2_render::post::Grade {
    match value {
        "vivid" => cs2_render::post::Grade { saturation: 1.1, black: 0.07 },
        "classic" => cs2_render::post::Grade { saturation: 1.2, black: 0.14 },
        _ => cs2_render::post::Grade::NONE,
    }
}

/// CS2's own cvar of the team counter's alive counts in place of the players' avatars while a
/// round is played and the local player lives (`CCSGO_HudTeamCounter`; console only, off by
/// default as in CS2).
pub(crate) const PLAYER_COUNTS: (&str, &str) = ("cl_teamcounter_playercount_instead_of_avatars", "0");
/// The engine's switch of a fullscreen mode of another shape than the screen stretched over all
/// of it instead of letterboxed (`vid_stretch`), on the video tab.
pub(crate) const STRETCH: (&str, &str) = ("vid_stretch", "#CS2Port_Stretch");

/// The switches in the main menu's settings: CS2's sounds on the audio tab after its own audio
/// section, the players' look on the game tab after the HUD's, the view's after those, then the
/// loading's. Their texts are the port's own tokens (`addons/cs2/assets/resource/cs2port_<language>.txt`).
/// The audio tab's rows: CS2's sounds' switches, then the quiet join's.
const SOUND_ROWS: [(&str, &str); cs2_sound::CVARS.len() + 1] = {
    let mut rows = [quiet::SWITCH; cs2_sound::CVARS.len() + 1];
    let mut i = 0;
    while i < cs2_sound::CVARS.len() {
        rows[i] = cs2_sound::CVARS[i];
        i += 1;
    }
    rows
};

pub(crate) const SWITCHES: &[Switches] = &[
    Switches { after: "SettingsVideo", id: "SettingsCs2Screen", title: "#CS2Port_Screen", note: "#CS2Port_Screen_Note", rows: &[STRETCH], choices: &[] },
    Switches { after: "SettingsAudioSettings", id: "SettingsCs2Sounds", title: "#CS2Port_Sounds", note: "#CS2Port_Sounds_Note", rows: &SOUND_ROWS, choices: &[] },
    Switches { after: "SettingsHudSettings", id: "SettingsCs2Players", title: "#CS2Port_Players", note: "#CS2Port_Players_Note", rows: &[TARGET_ID, PLAYER_MODELS, WORLD_WEAPONS, LEGS, OWN_SHADOW, GLOW_TEAMMATES], choices: &[] },
    Switches {
        after: "SettingsCs2Players",
        id: "SettingsCs2View",
        title: "#CS2Port_View",
        note: "#CS2Port_View_Note",
        rows: &[punch::SWITCH, VIEWMODEL_MOTION, SCOPE, GRENADES, WORLD],
        choices: &[
            Choice { cvar: COLOURS.0, label: COLOURS.1, options: COLOURS_OPTIONS },
            Choice { cvar: SKY.0, label: SKY.1, options: SKY_OPTIONS },
            Choice { cvar: weather::SWITCH.0, label: weather::SWITCH.1, options: weather::OPTIONS },
        ],
    },
    Switches { after: "SettingsCs2View", id: "SettingsCs2Loading", title: "#CS2Port_Loading", note: "#CS2Port_Loading_Note", rows: &[cs2_frontend::SKIP_INTRO, cs2_frontend::MAP_LOADING], choices: &[] },
];

/// The inspect (as CS2's `+lookatweapon`), the loadout menu, the view model's placement, the
/// crosshair and the HUD colour: client-side only, hidden from the server.
pub(crate) fn register(console: &mut Console) {
    for name in ["+lookatweapon", "-lookatweapon", "cs2_menu", "cs2_where"] {
        console.register_command(name, cmd_flags::HUD | cmd_flags::PRIVILEGED | cmd_flags::HIDDEN);
    }
    for (name, default, _, _) in cs2_models::VIEWMODEL_CVARS {
        console.register_cvar(name, &format!("{default}"), flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    }
    for (name, default) in cs2_gamehud::crosshair::CVARS.into_iter().chain([cs2_gamehud::crosshair::SCREEN_HEIGHT]) {
        console.register_cvar(name, default, flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    }
    // CS2's `cl_hud_color`: 0 the team's, 1 grey, 2 white, 3–11 colours.
    console.register_cvar("cl_hud_color", "0", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    cs2_frontend::register(console);
    for (name, _) in cs2_sound::CVARS {
        console.register_cvar(name, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    }
    console.register_cvar(PLAYER_MODELS.0, "0", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(TARGET_ID.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(WORLD_WEAPONS.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(LEGS.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(OWN_SHADOW.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(GLOW_TEAMMATES.0, "0", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(punch::SWITCH.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(VIEWMODEL_MOTION.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(SCOPE.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(GRENADES.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(SCOPE_LINE_WIDTH.0, SCOPE_LINE_WIDTH.1, flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(VIEWMODEL_SHADOWS.0, VIEWMODEL_SHADOWS.1, flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(quiet::SWITCH.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(SCOPE_SHOW_INACCURACY.0, SCOPE_SHOW_INACCURACY.1, flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(WORLD.0, "1", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(SKY.0, SKY_DEFAULT, flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(COLOURS.0, "cs2", flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(weather::SWITCH.0, weather::MAP, flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
    console.register_cvar(PLAYER_COUNTS.0, PLAYER_COUNTS.1, flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
}

