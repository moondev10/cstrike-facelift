//! Where Counter-Strike 2 is installed: `$CS2_DIR` (and only it when set), else every Steam
//! library.

use std::path::{Path, PathBuf};

/// The game's directory under a Steam library.
const GAME_FOLDER: &str = "steamapps/common/Counter-Strike Global Offensive";
/// The main content package, relative to the game folder.
const MAIN_PACKAGE: &str = "game/csgo/pak01_dir.vpk";

/// `game/csgo/pak01_dir.vpk` of the installed game: under `$CS2_DIR` (the `Counter-Strike
/// Global Offensive` folder, or a copy of it) when it is set — nothing else is looked at then,
/// the Steam install left untouched — else under the first Steam library that has it.
pub fn main_package() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CS2_DIR") {
        let path = Path::new(&dir).join(MAIN_PACKAGE);
        if path.is_file() {
            return Some(path);
        }
        log::warn!("CS2_DIR {}: no {MAIN_PACKAGE}", Path::new(&dir).display());
        return None;
    }
    steam_main_package()
}

/// `game/csgo/pak01_dir.vpk` under the first Steam library that has it, whatever `$CS2_DIR`
/// says (where a launcher looks for the game to offer it).
pub fn steam_main_package() -> Option<PathBuf> {
    steam_roots().iter().flat_map(|root| library_paths(root)).map(|lib| lib.join(GAME_FOLDER).join(MAIN_PACKAGE)).find(|p| p.is_file())
}

/// The shared package after it on the game's search path (`game/core/pak01_dir.vpk`): what the
/// main package does not have (some particle textures).
pub fn core_package(main: &Path) -> Option<PathBuf> {
    let path = main.parent()?.parent()?.join("core/pak01_dir.vpk");
    path.is_file().then_some(path)
}

/// The Vulkan shader packages in the game's search order: the main package's
/// (`game/csgo/shaders_vulkan_dir.vpk`), then the shared one (`game/core/…`, the engine's own:
/// `downsample_depth`, `msaa_resolve` …); those present.
pub fn shader_packages() -> Vec<PathBuf> {
    let Some(main) = main_package() else { return Vec::new() };
    let core = main.parent().and_then(Path::parent).map(|game| game.join("core/shaders_vulkan_dir.vpk"));
    std::iter::once(main.with_file_name("shaders_vulkan_dir.vpk")).chain(core).filter(|p| p.is_file()).collect()
}

/// The engine's material system library (`game/bin/<platform>/…materialsystem2…`), which holds
/// the dictionaries the compiled shaders are compressed with.
pub fn material_system() -> Option<PathBuf> {
    let game = main_package()?.parent()?.parent()?.to_owned();
    ["bin/win64/materialsystem2.dll", "bin/linuxsteamrt64/libmaterialsystem2.so"].iter().map(|p| game.join(p)).find(|p| p.is_file())
}

/// Panorama's font folder (`game/csgo/panorama/fonts`): its plain fonts and `.uifont` packages.
pub fn panorama_fonts() -> Option<PathBuf> {
    let path = main_package()?.parent()?.join("panorama/fonts");
    path.is_dir().then_some(path)
}

/// Panorama's text library (`game/bin/win64/panorama_text_pango.dll`), which holds the key
/// of the `.uifont` packages.
pub fn panorama_text_library() -> Option<PathBuf> {
    let game = main_package()?.parent()?.parent()?.to_owned();
    let path = game.join("bin/win64/panorama_text_pango.dll");
    path.is_file().then_some(path)
}

/// Steam Audio (`game/bin/win64/phonon.dll`), which renders CS2's positioned sounds.
pub fn steam_audio_library() -> Option<PathBuf> {
    let game = main_package()?.parent()?.parent()?.to_owned();
    let path = game.join("bin/win64/phonon.dll");
    path.is_file().then_some(path)
}

/// A loose file of the game's content folder (`game/csgo/<path>`: Panorama's videos are not in
/// the packages).
pub fn content_file(path: &str) -> Option<PathBuf> {
    let path = main_package()?.parent()?.join(path);
    path.is_file().then_some(path)
}

/// The FFmpeg libraries the game decodes its videos with (`game/bin/win64/libavutil-56.dll`,
/// `libavcodec-58.dll`), in the order they load.
pub fn video_libraries() -> Option<[PathBuf; 2]> {
    let bin = main_package()?.parent()?.parent()?.join("bin/win64");
    let paths = [bin.join("libavutil-56.dll"), bin.join("libavcodec-58.dll")];
    paths.iter().all(|p| p.is_file()).then_some(paths)
}

/// The Steam client's folders: the registry's `SteamPath` and the default places.
fn steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(windows)]
    if let Ok(path) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\Valve\Steam")
        .and_then(|k| k.get_value::<String, _>("SteamPath"))
    {
        roots.push(PathBuf::from(path));
    }
    if cfg!(windows) {
        roots.push(PathBuf::from("C:/Program Files (x86)/Steam"));
    } else if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        roots.extend([".steam/steam", ".local/share/Steam", "Library/Application Support/Steam"].iter().map(|r| home.join(r)));
    }
    roots
}

/// The library folders of `steamapps/libraryfolders.vdf` (`"path" "…"` values), the root itself
/// first.
fn library_paths(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_owned()];
    let Ok(text) = std::fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) else { return out };
    for line in text.lines() {
        let mut quoted = line.split('"').skip(1).step_by(2);
        if let (Some(key), Some(value)) = (quoted.next(), quoted.next())
            && key.eq_ignore_ascii_case("path")
        {
            out.push(PathBuf::from(value.replace("\\\\", "\\")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_folders_are_read_with_escaped_backslashes() {
        let dir = std::env::temp_dir().join(format!("cs2-assets-libs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("steamapps")).unwrap();
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"Z:\\\\Library\"\n\t\t\"label\"\t\t\"\"\n\t}\n}\n";
        std::fs::write(dir.join("steamapps/libraryfolders.vdf"), vdf).unwrap();
        let libs = library_paths(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(libs, [dir.clone(), PathBuf::from("Z:\\Library")]);
    }
}
