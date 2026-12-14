//! Counter-Strike 2's look for the original's game UI (VGUI2: the main menu, the options, the
//! server browser, the console). The controls' behaviour, layout and text stay the original's;
//! what changes is what they are drawn with:
//! - the engine scheme ([`SCHEME`]) rewritten from the game's own text: CS2's colours, Stratum2
//!   (from the installed CS2, [`fonts`]) for its sans-serif fonts;
//! - the control icons (check and radio boxes, arrows, frame buttons) drawn anew, the title
//!   bars' Steam logo CS2's;
//! - a skin ([`Cs2Skin`]) of flat rounded faces under or in place of the controls' 3D ones.
//!
//! The scheme and icons are files the engine reads in place of the game's ([`files`]), so the
//! scheme takes effect from the next start.

mod icons;
mod scheme;
mod shapes;
mod skin;

use gs_fs::FileSystem;

pub use skin::Cs2Skin;

/// The engine scheme GameUI and the HUD's VGUI read.
pub const SCHEME: &str = "resource/TrackerScheme.res";

/// The Stratum2 faces the scheme names: regular and bold (`Stratum2`), medium, light, and the
/// mono family (`Stratum2 Mono`).
const FACES: &[&str] = &["stratum2-regular.otf", "stratum2-bold.otf", "stratum2-medium.otf", "stratum2-light.otf", "stratum2mono-regular.otf", "stratum2mono-bold.otf"];

/// The files read in place of the game's: its scheme with CS2's look, and the icons.
pub fn files(fs: &FileSystem) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    match fs.read(SCHEME) {
        Ok(data) => out.push((SCHEME.to_owned(), scheme::rewrite(&String::from_utf8_lossy(&data)).into_bytes())),
        Err(e) => log::warn!("cs2 vgui: {SCHEME}: {e}; the game's scheme stays"),
    }
    out.extend(icons::all());
    match title_logo() {
        Some(logo) => out.extend(icons::title(&logo)),
        None => log::warn!("cs2 vgui: no CS2 Steam logo; the title bars keep the game's"),
    }
    out
}

/// CS2's Steam logo drawn at the title bars' icon size.
fn title_logo() -> Option<tiny_skia::Pixmap> {
    let vpk = cs2_assets::package().map_err(|e| log::warn!("cs2 vgui: {e}")).ok()?;
    let image = cs2_panorama::images::Images::default().get(&vpk, icons::TITLE_LOGO)?;
    cs2_panorama::raster::rasterize(&image, icons::TITLE_SIZE, icons::TITLE_SIZE)
}

/// Stratum2 from the installed CS2's `stratum2.uifont`; none without it (the scheme's fonts then
/// fall back to the system's).
pub fn fonts() -> Vec<Vec<u8>> {
    match cs2_assets::uifont::load_installed("stratum2.uifont") {
        Ok(files) => {
            let faces: Vec<Vec<u8>> = files.into_iter().filter(|f| FACES.contains(&f.name.as_str())).map(|f| f.data).collect();
            log::info!("cs2 vgui: {} Stratum2 faces", faces.len());
            faces
        }
        Err(e) => {
            log::warn!("cs2 vgui: Stratum2: {e}");
            Vec::new()
        }
    }
}
