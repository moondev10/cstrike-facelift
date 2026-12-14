//! CS2's HUD in the game, in place of the original's: what the 1.6 client's HUD knows and the
//! server's messages tell, fed to CS2's own HUD document (`cs2-hud`, laid out and drawn on a
//! thread of its own) and drawn on the engine's screen.
//!
//! - [`Cs2Hud`]: the HUD's elements (health and ammunition, money, the teams' counter, the
//!   radar, the scoreboard, the kill feed, the weapon selection, the target ID, the chat), and
//!   CS2's panels for the original's menus, which take those menus' input: the buy menu
//!   (`buy`), the team menu (`team`), the class menus and text windows (`windows`);
//! - what it keeps besides the client's HUD: the kills and rounds from the server's messages
//!   (`tally`), the server's public cvars (`server_rules`), the chat line as CS2's entry edits
//!   it (`chat_entry`);
//! - [`crosshair`]: CS2's crosshair, drawn in the original's place, and its settings' preview.

mod buy;
mod chat_entry;
pub mod crosshair;
mod hud;
mod server_rules;
mod tally;
mod team;
mod windows;

pub use hud::{Cs2Hud, Inputs};
