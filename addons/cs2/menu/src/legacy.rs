//! The original's options that CS2's settings lack (its multiplayer, keyboard, mouse, audio,
//! voice and video pages and `user.scr`'s advanced options), as rows of CS2's own controls in
//! its tabs' sections, labelled with the original's text. Left out: the voice mixer's transmit
//! volume and boost, the content lock, the player model and colours (Counter-Strike has none),
//! the original's crosshair and radar type (CS2's draw in their place).

use cs2_panorama::layout::Node;

use crate::spray;

/// A row's control.
pub enum Kind {
    /// A variable on a slider: its range and the decimals it shows.
    Slider(&'static str, f32, f32, usize),
    /// A variable picked from options (their text, their value).
    Choice(&'static str, &'static [(&'static str, &'static str)]),
    /// A variable typed in.
    Text(&'static str),
    /// A command's key binding.
    Bind(&'static str),
    /// The spray's list and its picture ([`crate::spray`]).
    Spray,
    /// A line of text on the rows before it (its label).
    Note,
}

pub struct Row {
    /// The CS2 section (its panel's id) the row goes in, at its end.
    pub section: &'static str,
    pub label: &'static str,
    pub kind: Kind,
}

pub(crate) const YES_NO: &[(&str, &str)] = &[("#GameUI_Yes", "1"), ("#GameUI_No", "0")];

/// The original's colours of a spray's logo, as `cl_logocolor` names them.
pub(crate) const LOGO_COLORS: &[(&str, &str)] = &[
    ("#Valve_Orange", "#Valve_Orange"),
    ("#Valve_Yellow", "#Valve_Yellow"),
    ("#Valve_Blue", "#Valve_Blue"),
    ("#Valve_Ltblue", "#Valve_Ltblue"),
    ("#Valve_Green", "#Valve_Green"),
    ("#Valve_Red", "#Valve_Red"),
    ("#Valve_Brown", "#Valve_Brown"),
    ("#Valve_Ltgray", "#Valve_Ltgray"),
    ("#Valve_Dkgray", "#Valve_Dkgray"),
];

const fn bind(section: &'static str, label: &'static str, command: &'static str) -> Row {
    Row { section, label, kind: Kind::Bind(command) }
}

const fn yes_no(section: &'static str, label: &'static str, cvar: &'static str) -> Row {
    Row { section, label, kind: Kind::Choice(cvar, YES_NO) }
}

pub const ROWS: &[Row] = &[
    // The video page (the mode, the window and the backend are CS2's rows, filled by settings).
    Row { section: "SettingsVideo", label: "#GameUI_Brightness", kind: Kind::Slider("brightness", 0.0, 2.0, 2) },
    Row { section: "SettingsVideo", label: "#GameUI_Gamma", kind: Kind::Slider("gamma", 1.0, 3.0, 2) },
    yes_no("SettingsVideo", "#GameUI_VSync", "gl_vsync"),
    yes_no("SettingsVideo", "#GameUI_DetailTextures", "r_detailtextures"),
    yes_no("SettingsVideo", "#GameUI_WidescreenFOV", "gl_widescreen_yfov"),
    yes_no("SettingsVideo", "#GameUI_TextureFiltering", "r_prefertexturefiltering"),
    yes_no("SettingsVideo", "#GameUI_UseShaders", "gl_use_shaders"),
    // The mouse page (its reversal is CS2's row).
    yes_no("SettingsKeyboardMouse", "#GameUI_MouseFilter", "m_filter"),
    yes_no("SettingsKeyboardMouse", "#GameUI_RawInput", "m_rawinput"),
    yes_no("SettingsKeyboardMouse", "#GameUI_LowLatency", "gl_lowlatency"),
    yes_no("SettingsKeyboardMouse", "#GameUI_AutoAim", "sv_aim"),
    // The keyboard page's actions CS2 has none for (`gfx/shell/kb_act.lst`).
    bind("SettingsMovementBinds", "#Valve_Turn_Left", "+left"),
    bind("SettingsMovementBinds", "#Valve_Turn_Right", "+right"),
    bind("SettingsMovementBinds", "#Valve_Swim_Up", "+moveup"),
    bind("SettingsMovementBinds", "#Valve_Swim_Down", "+movedown"),
    bind("SettingsMovementBinds", "#Valve_Look_Up", "+lookup"),
    bind("SettingsMovementBinds", "#Valve_Look_Down", "+lookdown"),
    bind("SettingsMovementBinds", "#Cstrike_Reset_View", "force_centerview"),
    bind("SettingsMovementBinds", "#Valve_Strafe_Modifier", "+strafe"),
    bind("SettingsMovementBinds", "#Cstrike_Mouse_Look", "+mlook"),
    bind("SettingsMovementBinds", "#Cstrike_Keyboard_Look", "+klook"),
    bind("SettingsWeaponBinds", "#Cstrike_Nightvision", "nightvision"),
    // (With the layer on, `impulse 100` alone inspects the gun, and is CS2's own row's; the word
    // after it, which the game does not read, lets it through: a flashlight with the layer or
    // without.)
    bind("SettingsWeaponBinds", "#Valve_Flashlight", "impulse 100 flashlight"),
    bind("SettingsUiBinds", "#Cstrike_Buy_Primary_Ammo", "buyammo1"),
    bind("SettingsUiBinds", "#Cstrike_Buy_Secondary_Ammo", "buyammo2"),
    bind("SettingsUiBinds", "#Cstrike_Buy_Equip_Menu", "buyequip"),
    bind("SettingsUiBinds", "#Cstrike_Menu_Item_6", "slot6"),
    bind("SettingsUiBinds", "#Cstrike_Menu_Item_7", "slot7"),
    bind("SettingsUiBinds", "#Cstrike_Menu_Item_8", "slot8"),
    bind("SettingsUiBinds", "#Cstrike_Menu_Item_9", "slot9"),
    bind("SettingsUiBinds", "#Cstrike_Menu_Item_0", "slot10"),
    bind("SettingsUiBinds", "#Cstrike_Mission_Briefing", "showbriefing"),
    bind("SettingsUiBinds", "#Valve_Take_Screen_Shot", "snapshot"),
    bind("SettingsUiBinds", "#Valve_Quit_Game", "quit"),
    bind("SettingsCommBinds", "#Valve_Activate_In_Game_GUI", "+commandmenu"),
    // The audio page.
    Row { section: "SettingsAudioSettings", label: "#GameUI_HEVSuitVolume", kind: Kind::Slider("suitvolume", 0.0, 2.0, 2) },
    Row { section: "SettingsAudioSettings", label: "#GameUI_MP3Volume", kind: Kind::Slider("mp3volume", 0.0, 1.0, 2) },
    Row { section: "SettingsAudioSettings", label: "#GameUI_SoundQuality", kind: Kind::Choice("hisound", &[("#GameUI_High", "1"), ("#GameUI_Low", "0")]) },
    // The voice page.
    yes_no("SettingsVoiceSettings", "#GameUI_EnableVoice", "voice_modenable"),
    Row { section: "SettingsVoiceSettings", label: "#GameUI_VoiceReceiveVolume", kind: Kind::Slider("voice_scale", 0.0, 1.0, 2) },
    // The multiplayer page and its advanced options (`user.scr`).
    Row { section: "SettingsGameSettings", label: "#GameUI_PlayerName", kind: Kind::Text("name") },
    // The spray; its colour is the logos' or the graffiti's, one of the two showing (the
    // original's colour box has no label of its own: CS2's).
    Row { section: "SettingsGameSettings", label: "#GameUI_SpraypaintImage", kind: Kind::Spray },
    Row { section: "SettingsGameSettings", label: "#Attrib_SprayTintID", kind: Kind::Choice(spray::LOGO_COLOR, LOGO_COLORS) },
    Row { section: "SettingsGameSettings", label: "#Attrib_SprayTintID", kind: Kind::Choice(spray::TINT.0, spray::TINTS) },
    Row { section: "SettingsGameSettings", label: "#CS2Port_Spray_Note", kind: Kind::Note },
    Row { section: "SettingsGameSettings", label: "#Cstrike_Corpse_Stay", kind: Kind::Slider("cl_corpsestay", 0.0, 600.0, 0) },
    Row { section: "SettingsGameSettings", label: "#Valve_Multiplayer_Decal_Limit", kind: Kind::Slider("mp_decals", 0.0, 4096.0, 0) },
    Row { section: "SettingsGameSettings", label: "#Cstrike_Max_Shells", kind: Kind::Text("max_shells") },
    Row { section: "SettingsGameSettings", label: "#Cstrike_Max_Smoke_Puffs", kind: Kind::Text("max_smokepuffs") },
    Row { section: "SettingsGameSettings", label: "#Cstrike_Smoke_Quality", kind: Kind::Choice("fastsprites", &[("#Cstrike_Smoke_Best", "0"), ("#Cstrike_Smoke_Medium", "1"), ("#Cstrike_Smoke_Worst", "2")]) },
    Row { section: "SettingsGameSettings", label: "#Cstrike_Weapon_Alignment", kind: Kind::Choice("cl_righthand", &[("#Cstrike_Left_Handed", "0"), ("#Cstrike_Right_Handed", "1")]) },
    Row { section: "SettingsGameSettings", label: "#Cstrike_Buy_Menu_Type", kind: Kind::Choice("_vgui_menus", &[("#Cstrike_Old_Style_Menus", "0"), ("#Cstrike_VGUI_Menus", "1")]) },
    yes_no("SettingsGameSettings", "#Cstrike_Automatic_Weapon_Switch", "_cl_autowepswitch"),
    yes_no("SettingsGameSettings", "#Valve_Center_Player_Names", "hud_centerid"),
    yes_no("SettingsGameSettings", "#Cstrike_AutoHelp", "_ah"),
    yes_no("SettingsGameSettings", "#Valve_Automatic_Screenshots", "hud_takesshots"),
    yes_no("SettingsGameSettings", "#Valve_Observer_Crosshair", "cl_observercrosshair"),
];

pub(crate) fn node(kind: &str, attrs: &[(&str, &str)], children: Vec<Node>) -> Node {
    Node { kind: kind.to_owned(), attrs: attrs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(), children }
}

/// The spray's picture: on the grey of a wall, for its dark lines to show.
const PICTURE: &str = "width: 80px; height: 80px; margin: 4px 12px 4px 0px; vertical-align: center; background-color: #8a8d90;";

/// `row`'s panels as CS2's layouts have them (before their controls' layouts load), and the
/// separator after it.
pub fn nodes(row: &Row) -> [Node; 2] {
    let title = || node("Label", &[("text", row.label), ("class", "half-width")], Vec::new());
    let control = match row.kind {
        Kind::Slider(cvar, min, max, precision) => node("CSGOSettingsSlider", &[("text", row.label), ("min", &min.to_string()), ("max", &max.to_string()), ("displayprecision", &precision.to_string()), ("convar", cvar)], Vec::new()),
        Kind::Choice(cvar, options) => {
            let options = options.iter().map(|(text, value)| node("Label", &[("text", text), ("value", value)], Vec::new())).collect();
            node("Panel", &[("class", "SettingsMenuDropdownContainer")], vec![title(), node("CSGOSettingsEnumDropDown", &[("class", "PopupButton White"), ("convar", cvar)], options)])
        }
        Kind::Text(cvar) => node("Panel", &[("class", "SettingsMenuDropdownContainer")], vec![title(), node("TextEntry", &[("class", "SettingsTextEntry"), ("convar", cvar), ("maxchars", "31")], Vec::new())]),
        Kind::Bind(command) => node("CSGOSettingsKeyBinder", &[("text", row.label), ("bind", command), ("legacy", "1")], Vec::new()),
        Kind::Spray => node(
            "Panel",
            &[("class", "SettingsMenuDropdownContainer")],
            vec![title(), node("Image", &[("id", spray::PICTURE), ("scaling", "stretch-to-fit-preserve-aspect"), ("style", PICTURE)], Vec::new()), node("DropDown", &[("id", spray::LIST), ("class", "PopupButton White")], Vec::new())],
        ),
        Kind::Note => node("Label", &[("text", row.label), ("class", crate::settings::NOTE), ("style", "width: 100%; padding-top: 8px; padding-bottom: 16px;")], Vec::new()),
    };
    [control, node("Panel", &[("class", "horizontal-separator")], Vec::new())]
}

/// The original's tokens the rows show, for its text.
pub fn tokens() -> Vec<&'static str> {
    let mut out = Vec::new();
    for row in ROWS {
        out.push(row.label);
        if let Kind::Choice(_, options) = row.kind {
            out.extend(options.iter().map(|(text, _)| *text));
        }
    }
    out.retain(|t| t.starts_with('#'));
    out.sort_unstable();
    out.dedup();
    out
}
