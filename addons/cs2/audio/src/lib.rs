//! Counter-Strike 2's audio, read from the installed CS2 and played as CS2 plays it; nothing
//! here knows the game it sounds in (the sounds' places, the listener and what starts them are
//! the caller's):
//!
//! - [`stack`]: a `csgo_mega` sound event as CS2's sound stack plays it;
//! - [`mixgroups`]: CS2's mixer, its groups, its layers and each group's reverb share;
//! - [`bank`]: the `.vsnd` files, decoded on a thread of their own;
//! - [`mix`]: the voices through CS2's voice graph (Steam Audio's HRTF from [`ffi`], the
//!   occlusion filter, the distance EQ), mixed into the stream;
//! - [`vmix`]: CS2's mix graphs run as vmix runs them (the main graph: the reverb presets, the
//!   deafening's filters, the final compressor);
//! - [`music`]: a music kit's cues as the `csgo_music` stack plays them;
//! - [`player`]: all of it together, CS2's sound events started by name and followed while
//!   they play.

pub mod bank;
pub mod ffi;
pub mod mix;
pub mod mixgroups;
pub mod music;
pub mod player;
pub mod stack;
pub mod vmix;
