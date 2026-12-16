//! What the launcher remembers (`cstrike-launcher.cfg` beside it, `key=value` lines) and the
//! game's command line and environment it makes of it.

use std::path::{Path, PathBuf};

use texture_upscale::names::{CVAR, DEFAULT_RELIEF, RELIEF_CVAR};

pub const FILE: &str = "cstrike-launcher.cfg";
/// The game beside the launcher.
pub const GAME: &str = "cstrike-game.exe";
/// What the game prints, started from the launcher (without a console), each start anew.
pub const LOG: &str = "cstrike-game.log";
/// Below the Counter-Strike 2 folder: what tells it is one.
const CS2_PACKAGE: &str = "game/csgo/pak01_dir.vpk";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The Half-Life folder (with `cstrike` in it).
    pub half_life: String,
    /// The Counter-Strike 2 folder (`Counter-Strike Global Offensive`).
    pub cs2: String,
    /// The CS2 layer: its models, HUD, menus and world.
    pub cs2_look: bool,
    /// The map's textures upscaled, and the relief the CS2 world takes from them.
    pub upscale: bool,
    pub relief: bool,
    /// Connect tickets from the running Steam client (`--steam_auth`); off, the game's own
    /// non-Steam ticket.
    pub steam_auth: bool,
    /// More engine parameters (`-windowed -w 1920`), split at spaces.
    pub extra: String,
}

impl Config {
    /// Where the games are found, both switches of the upscaler on, the CS2 look on where CS2 is.
    pub fn detected() -> Config {
        let half_life = gs_fs::default_base_dir().map(|p| shown(&p)).unwrap_or_default();
        // `game/csgo/pak01_dir.vpk` three folders below the game's; Steam's when `$CS2_DIR`
        // names none.
        let package = cs2_assets::install::main_package().or_else(cs2_assets::install::steam_main_package);
        let cs2 = package.and_then(|p| Some(shown(p.parent()?.parent()?.parent()?))).unwrap_or_default();
        let cs2_look = cs2_found(&cs2);
        Config { half_life, cs2, cs2_look, upscale: true, relief: true, steam_auth: false, extra: String::new() }
    }

    /// The saved settings over `defaults` (each key it has).
    pub fn parse(text: &str, defaults: Config) -> Config {
        let mut c = defaults;
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let on = value.trim() == "1";
            match key.trim() {
                "half_life" => c.half_life = value.trim().to_owned(),
                "cs2" => c.cs2 = value.trim().to_owned(),
                "cs2_look" => c.cs2_look = on,
                "upscale" => c.upscale = on,
                "relief" => c.relief = on,
                "steam_auth" => c.steam_auth = on,
                "extra" => c.extra = value.trim().to_owned(),
                _ => {}
            }
        }
        c
    }

    pub fn text(&self) -> String {
        let b = |v: bool| u8::from(v);
        format!(
            "half_life={}\ncs2={}\ncs2_look={}\nupscale={}\nrelief={}\nsteam_auth={}\nextra={}\n",
            self.half_life,
            self.cs2,
            b(self.cs2_look),
            b(self.upscale),
            b(self.relief),
            b(self.steam_auth),
            self.extra
        )
    }

    /// The game's arguments: its Half-Life folder, the window (straight to `server` when
    /// given, as `nick` when one is given; Steam's tickets when asked and `steam` runs), and
    /// after `--` the engine's parameters (the upscaler's cvars as `+` commands, which the
    /// engine runs at start).
    pub fn arguments(&self, server: Option<&str>, steam: bool, nick: Option<&str>) -> Vec<String> {
        let relief = if self.relief { DEFAULT_RELIEF } else { "0" };
        let mut args = vec!["--basedir".to_owned(), self.half_life.clone(), "play".to_owned()];
        args.extend(server.map(str::to_owned));
        if let Some(nick) = nick {
            args.extend(["--nick".to_owned(), nick.to_owned()]);
        }
        if self.steam_auth && steam {
            args.push("--steam_auth".to_owned());
        }
        args.push("--".to_owned());
        args.extend([format!("+{CVAR}"), u8::from(self.upscale).to_string(), format!("+{RELIEF_CVAR}"), relief.to_owned()]);
        args.extend(self.extra.split_whitespace().map(str::to_owned));
        args
    }

    /// The game's environment: the CS2 layer on or off, and where CS2 is.
    pub fn environment(&self) -> Vec<(&'static str, String)> {
        let mut env = vec![("CS2_MODELS", u8::from(self.cs2_look).to_string())];
        if self.cs2_look && !self.cs2.is_empty() {
            env.push(("CS2_DIR", self.cs2.clone()));
        }
        env
    }
}

/// The name the game plays under: `name` in `cstrike/config.cfg` of the Half-Life folder `dir`.
pub fn game_name(dir: &str) -> Option<String> {
    name_in(&std::fs::read_to_string(Path::new(dir).join("cstrike").join("config.cfg")).ok()?)
}

/// `name "…"` among a config's lines, its quotes off.
fn name_in(config: &str) -> Option<String> {
    let value = config.lines().find_map(|l| l.trim().strip_prefix("name "))?.trim();
    let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
    (!value.is_empty()).then(|| value.to_owned())
}

/// A path as the system writes it (Steam's registry and defaults mix `/` into Windows paths).
fn shown(path: &Path) -> String {
    let text = path.display().to_string();
    if cfg!(windows) { text.replace('/', "\\") } else { text }
}

pub fn half_life_found(dir: &str) -> bool {
    !dir.is_empty() && Path::new(dir).join("cstrike").is_dir()
}

pub fn cs2_found(dir: &str) -> bool {
    !dir.is_empty() && cs2_package(dir).is_file()
}

/// The main package of the Counter-Strike 2 in `dir`.
pub fn cs2_package(dir: &str) -> PathBuf {
    PathBuf::from(dir).join(CS2_PACKAGE)
}

/// The Half-Life folder a folder picked is or is under (`cstrike` picked, its parent), as the
/// system writes it.
pub fn half_life_in(picked: &Path) -> Option<String> {
    picked.ancestors().take(3).find(|p| half_life_found(&p.to_string_lossy())).map(shown)
}

/// The Counter-Strike 2 folder a folder picked is or is under (`game` or `game/csgo` picked).
pub fn cs2_in(picked: &Path) -> Option<String> {
    picked.ancestors().take(4).find(|p| cs2_found(&p.to_string_lossy())).map(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config { half_life: "Z:/Half-Life".into(), cs2: "Z:/CS2".into(), cs2_look: true, upscale: false, relief: true, steam_auth: true, extra: "-windowed  -w 1600".into() }
    }

    #[test]
    fn what_is_saved_comes_back_and_a_missing_key_keeps_its_default() {
        let c = config();
        let other = Config { half_life: String::new(), cs2: String::new(), cs2_look: false, upscale: true, relief: false, steam_auth: false, extra: String::new() };
        assert_eq!(Config::parse(&c.text(), other), c);
        let partial = Config::parse("upscale=1\nunknown=x\n", c.clone());
        assert_eq!(partial, Config { upscale: true, ..c });
    }

    #[test]
    fn the_folder_goes_before_the_subcommand_and_the_cvars_after_the_separator() {
        let args = config().arguments(None, false, None);
        let want: Vec<&str> = ["--basedir", "Z:/Half-Life", "play", "--", "+upscale", "0", "+upscale_relief", "deepbump256.onnx", "-windowed", "-w", "1600"].into();
        assert_eq!(args, want, "no Steam tickets without Steam running");
        assert_eq!(config().arguments(Some("203.0.113.5:27015"), true, Some("Gordon Freeman"))[..8], ["--basedir", "Z:/Half-Life", "play", "203.0.113.5:27015", "--nick", "Gordon Freeman", "--steam_auth", "--"]);
        assert!(!Config { steam_auth: false, ..config() }.arguments(None, true, None).contains(&"--steam_auth".to_owned()));
        let env = Config { cs2_look: false, ..config() }.environment();
        assert_eq!(env, [("CS2_MODELS", "0".to_owned())], "no CS2 folder without the CS2 look");
    }

    #[test]
    fn the_name_is_the_configs_name_line_without_its_quotes() {
        assert_eq!(name_in("unbind \"x\"\nname \"Gordon Freeman\"\nrate \"25000\"\n").as_deref(), Some("Gordon Freeman"));
        assert_eq!(name_in("  name   player\n").as_deref(), Some("player"));
        assert_eq!(name_in("name \"\"\n"), None);
        assert_eq!(name_in("names \"x\"\n"), None, "another cvar");
    }

    #[test]
    fn a_folder_picked_under_the_games_finds_them() {
        let root = std::env::temp_dir().join(format!("launcher-pick-{}", std::process::id()));
        let (hl, cs2) = (root.join("Half-Life"), root.join("CS2"));
        std::fs::create_dir_all(hl.join("cstrike").join("maps")).expect("dirs");
        std::fs::create_dir_all(cs2.join("game").join("csgo")).expect("dirs");
        std::fs::write(cs2.join(CS2_PACKAGE), b"").expect("package");
        assert_eq!(half_life_in(&hl).map(PathBuf::from), Some(hl.clone()));
        assert_eq!(half_life_in(&hl.join("cstrike").join("maps")).map(PathBuf::from), Some(hl.clone()), "two folders down");
        assert_eq!(half_life_in(&root), None, "the folder above holds no cstrike");
        assert_eq!(cs2_in(&cs2.join("game").join("csgo")).map(PathBuf::from), Some(cs2.clone()));
        assert_eq!(cs2_in(&hl), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
