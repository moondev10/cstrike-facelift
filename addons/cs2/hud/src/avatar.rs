//! Players' Steam avatars (CS2's `CAvatarImage`): the game hands one in with the player a panel
//! shows, the HUD's thread puts it among the document's images once, under its SteamID, and
//! the scoreboard, the team select and the death panel show it in place of the agent's
//! portrait they show a player without one.

use std::collections::HashSet;
use std::sync::Arc;

use cs2_panorama::Panorama;
use cs2_panorama::images::Image;
use tiny_skia::{IntSize, Pixmap};

/// A player's Steam avatar: `width × height` RGBA pixels, alpha not premultiplied.
#[derive(Clone)]
pub struct SteamAvatar {
    pub steam_id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

impl PartialEq for SteamAvatar {
    /// The same player's same pixels (Steam's avatars are kept, so the same `Arc`).
    fn eq(&self, other: &Self) -> bool {
        self.steam_id == other.steam_id && Arc::ptr_eq(&self.rgba, &other.rgba)
    }
}

impl std::fmt::Debug for SteamAvatar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SteamAvatar({} {}×{})", self.steam_id, self.width, self.height)
    }
}

impl SteamAvatar {
    /// The image's name among the document's.
    pub fn path(&self) -> String {
        format!("steam/avatars/{}", self.steam_id)
    }
}

/// The avatars put among the document's images, by SteamID.
#[derive(Default)]
pub struct Avatars(HashSet<u64>);

impl Avatars {
    /// Puts each of `avatars` not put yet among `hud`'s images.
    pub fn upload<'a>(&mut self, hud: &mut Panorama, avatars: impl IntoIterator<Item = &'a SteamAvatar>) {
        for avatar in avatars {
            if !self.0.contains(&avatar.steam_id)
                && let Some(pixmap) = premultiplied(&avatar.rgba, avatar.width, avatar.height)
            {
                hud.set_image(&avatar.path(), Image::Raster(Arc::new(pixmap)));
                self.0.insert(avatar.steam_id);
            }
        }
    }
}

/// `rgba` (`width × height`, straight alpha) premultiplied, as tiny-skia keeps it.
pub(crate) fn premultiplied(rgba: &[u8], width: u32, height: u32) -> Option<Pixmap> {
    if rgba.len() != (width as usize) * (height as usize) * 4 {
        return None;
    }
    let mut rgba = rgba.to_vec();
    for px in rgba.chunks_exact_mut(4) {
        let a = u16::from(px[3]);
        for c in &mut px[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
    Pixmap::from_vec(rgba, IntSize::from_wh(width, height)?)
}
