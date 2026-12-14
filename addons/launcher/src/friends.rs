//! The user's Steam friends who are online, and what each plays: Counter-Strike 1.6 (app 10)
//! and the server it is on, when Steam knows it (`ISteamFriends::GetFriendGamePlayed`). Read
//! through the flat API of the `steam_api64.dll` beside the launcher, which `gs-steam` has
//! already started in this process (`SteamClient::init`); the game itself does not use this.

#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_void};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::Path;

use libloading::Library;

/// `k_EFriendFlagImmediate`: the user's own friends.
const IMMEDIATE: i32 = 0x04;
/// `EPersonaState`: offline (0) and the rest online in some way.
const OFFLINE: i32 = 0;
/// Counter-Strike's app id, the low 24 bits of a game id whose type (the next 8) is 0 (an app).
const COUNTER_STRIKE: u64 = 10;

/// `FriendGameInfo_t` (steam_api.h): the game id, the server's address (host order) and ports,
/// the lobby.
#[repr(C)]
#[derive(Default)]
struct FriendGameInfo {
    game_id: u64,
    ip: u32,
    game_port: u16,
    query_port: u16,
    lobby: u64,
}

type AccessorFn = unsafe extern "C" fn() -> *mut c_void;
type CountFn = unsafe extern "C" fn(*mut c_void, i32) -> i32;
type ByIndexFn = unsafe extern "C" fn(*mut c_void, i32, i32) -> u64;
type NameFn = unsafe extern "C" fn(*mut c_void, u64) -> *const c_char;
type StateFn = unsafe extern "C" fn(*mut c_void, u64) -> i32;
type GameFn = unsafe extern "C" fn(*mut c_void, u64, *mut FriendGameInfo) -> bool;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Friend {
    pub id: u64,
    pub name: String,
    pub playing: Playing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Playing {
    Nothing,
    /// Counter-Strike 1.6: its game port and its query port (A2S), when on a server.
    CounterStrike(Option<(SocketAddrV4, SocketAddrV4)>),
    Other,
}

/// `ISteamFriends` and the functions read.
pub struct Friends {
    friends: *mut c_void,
    count: CountFn,
    by_index: ByIndexFn,
    name: NameFn,
    state: StateFn,
    game: GameFn,
    /// Keeps the library (already loaded by `gs-steam`) and the pointers above alive.
    _lib: Library,
}

impl Friends {
    /// The interface of the running Steam API in `dll`; `None` when Steam is not started or the
    /// library has none of these.
    pub fn new(dll: &Path) -> Option<Friends> {
        // SAFETY: steam_api64.dll is the library `gs-steam` loaded and initialised already;
        // loading it again only takes another reference.
        let lib = unsafe { Library::new(dll) }.ok()?;
        // SAFETY: the signatures are steam_api_flat.h's (SDK 1.5x–1.6x), checked against the
        // shipped library's exports; the accessors take nothing and return the live interface.
        unsafe {
            let accessor = ["SteamAPI_SteamFriends_v018\0", "SteamAPI_SteamFriends_v017\0"].iter().find_map(|n| lib.get::<AccessorFn>(n.as_bytes()).ok().map(|s| *s))?;
            let friends = accessor();
            if friends.is_null() {
                return None;
            }
            Some(Friends {
                friends,
                count: *lib.get::<CountFn>(b"SteamAPI_ISteamFriends_GetFriendCount\0").ok()?,
                by_index: *lib.get::<ByIndexFn>(b"SteamAPI_ISteamFriends_GetFriendByIndex\0").ok()?,
                name: *lib.get::<NameFn>(b"SteamAPI_ISteamFriends_GetFriendPersonaName\0").ok()?,
                state: *lib.get::<StateFn>(b"SteamAPI_ISteamFriends_GetFriendPersonaState\0").ok()?,
                game: *lib.get::<GameFn>(b"SteamAPI_ISteamFriends_GetFriendGamePlayed\0").ok()?,
                _lib: lib,
            })
        }
    }

    /// The friends online, those in Counter-Strike first.
    pub fn online(&self) -> Vec<Friend> {
        // SAFETY: the interface is live while the API is (as long as the launcher runs); the
        // name is Steam's NUL-terminated string, copied at once.
        let mut out: Vec<Friend> = unsafe {
            let n = (self.count)(self.friends, IMMEDIATE).max(0);
            (0..n)
                .map(|i| (self.by_index)(self.friends, i, IMMEDIATE))
                .filter(|&id| (self.state)(self.friends, id) != OFFLINE)
                .map(|id| {
                    let name = (self.name)(self.friends, id);
                    let name = if name.is_null() { String::new() } else { CStr::from_ptr(name).to_string_lossy().into_owned() };
                    let mut info = FriendGameInfo::default();
                    let playing = if (self.game)(self.friends, id, &mut info) { playing(&info) } else { Playing::Nothing };
                    Friend { id, name, playing }
                })
                .collect()
        };
        out.sort_by_key(|f| (!matches!(f.playing, Playing::CounterStrike(_)), f.playing == Playing::Nothing, f.name.to_lowercase()));
        out
    }
}

/// What a friend's game info says it plays.
fn playing(info: &FriendGameInfo) -> Playing {
    if info.game_id == 0 {
        return Playing::Nothing;
    }
    if info.game_id & 0xFFFF_FFFF != COUNTER_STRIKE {
        return Playing::Other;
    }
    let ip = Ipv4Addr::from(info.ip);
    let server = (!ip.is_unspecified() && info.game_port != 0).then(|| {
        let query = if info.query_port != 0 { info.query_port } else { info.game_port };
        (SocketAddrV4::new(ip, info.game_port), SocketAddrV4::new(ip, query))
    });
    Playing::CounterStrike(server)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_friend_on_a_server_has_its_address_and_another_game_is_another() {
        let on = FriendGameInfo { game_id: 10, ip: u32::from(Ipv4Addr::new(203, 0, 113, 7)), game_port: 27015, query_port: 0, lobby: 0 };
        let addr = SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 7), 27015);
        assert_eq!(playing(&on), Playing::CounterStrike(Some((addr, addr))));
        assert_eq!(playing(&FriendGameInfo { ip: 0, ..on }), Playing::CounterStrike(None), "in the menus");
        assert_eq!(playing(&FriendGameInfo { game_id: 730, ..on }), Playing::Other);
        assert_eq!(playing(&FriendGameInfo::default()), Playing::Nothing);
    }
}
