//! The game in one library, which the program ([`run`]) and its plugins ([`plugin!`]) share: one
//! copy of all it is made of, so that what the game hands a plugin is to both the same thing. A
//! plugin's crate uses the engine's crates as any other's (`cs-plugin`, `gs-render`, …); linked
//! with this one, it takes them from here.

pub use cs_plugin;
pub use cs_plugin::prelude;
pub use cs_plugin_file as file;

/// The build of the game, in the library's file for the launcher to read
/// ([`file::engine_abi`]).
pub static BUILD: [u8; file::engine_len(cs_plugin::ABI)] = file::engine_text(cs_plugin::ABI);

/// The game as its command line asks.
pub fn run() -> anyhow::Result<()> {
    cstrike_game::run()
}

/// Makes the crate (a `cdylib`) a plugin of the game (`addons/frags` is a whole one):
///
/// ```ignore
/// use cstrike_engine::prelude::*;
///
/// #[derive(Default)]
/// struct Frags(u32);
///
/// cstrike_engine::plugin!(Frags, "Frag counter", "Shows how many you have");
///
/// impl Plugin for Frags {
///     fn on_kill(&mut self, game: &Game, kill: &Kill) {
///         self.0 += u32::from(kill.killer == game.me());
///     }
///
///     fn on_draw(&mut self, draw: &mut Draw) {
///         draw.text(20, 20, format!("Frags: {}", self.0));
///     }
/// }
/// ```
///
/// `Frags` a [`Plugin`](cs_plugin::Plugin) that is [`Default`]; or, of a function that gives
/// the plugin or says why there is none here (`fn load() -> Result<Box<dyn Plugin>, String>`),
/// `plugin!(load = load, …)`. The name and the line on it are what the player sees; its version
/// and its id are its package's.
#[macro_export]
macro_rules! plugin {
    (load = $load:expr, $name:expr, $about:expr $(,)?) => {
        const _: () = {
            const ABI: &str = $crate::cs_plugin::ABI;
            const ID: &str = env!("CARGO_PKG_NAME");
            const VERSION: &str = env!("CARGO_PKG_VERSION");
            const LEN: usize = $crate::file::len(ABI, ID, $name, VERSION, $about);

            #[allow(unsafe_code, reason = "the names the game finds it by")]
            #[unsafe(no_mangle)]
            pub static CSTRIKE_PLUGIN: [u8; LEN] = $crate::file::join(ABI, ID, $name, VERSION, $about);

            #[allow(unsafe_code, reason = "the names the game finds it by")]
            #[unsafe(no_mangle)]
            pub fn cstrike_plugin_load() -> Result<Box<dyn $crate::cs_plugin::Plugin>, String> {
                $load()
            }
        };
    };
    ($plugin:ty, $name:expr, $about:expr $(,)?) => {
        $crate::plugin!(load = || Ok(Box::new(<$plugin as Default>::default()) as Box<dyn $crate::cs_plugin::Plugin>), $name, $about);
    };
}
