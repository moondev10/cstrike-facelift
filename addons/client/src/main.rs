//! The game with the plugins built in ([`cs_plugin::Plugin`]): the only place that names them.
//! Each says itself whether it runs. `cstrike-game cs2-shot …` is the CS2 layer's offline shot
//! ([`cs2_shot`]); `cstrike-game cs2-shaders` translates CS2's shaders on this PC ahead
//! ([`cs2_render::vfx::cache::prepare`]); everything else is the game's own command line.

mod cs2_shot;

use cs_plugin::Plugins;

/// The plugins that run this session, in the order their hooks run and their pause-menu panels
/// stack.
fn plugins() -> Plugins {
    Plugins::new([cs2_plugin::load(), csgo_netgraph::load(), texture_upscale::load()].into_iter().flatten().collect())
}

/// `cstrike-game cs2-shaders`: what the launcher runs behind its progress window.
const SHADERS: &str = "cs2-shaders";

fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some(cs2_shot::COMMAND) => {
            game::init_logging();
            return cs2_shot::run(std::env::args().skip(1));
        }
        // `todo N` (the modules not translated yet), then `done K` after each.
        Some(SHADERS) => {
            game::init_logging();
            cs2_render::vfx::cache::prepare(|n| println!("todo {n}"), |k| println!("done {k}"));
            return Ok(());
        }
        _ => {}
    }
    crash_window();
    game::run(plugins)
}

/// A panic, on any thread, stops the game with a window saying why: the launcher starts it with
/// no console, and a half-dead game (a renderer thread gone) is worse than none. The message
/// still goes to the log first.
fn crash_window() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        let payload = info.payload();
        let what = payload.downcast_ref::<&str>().map(|s| (*s).to_owned()).or_else(|| payload.downcast_ref::<String>().cloned()).unwrap_or_else(|| "unknown panic".to_owned());
        let at = info.location().map(|l| format!("\n\nAt {}:{}", l.file(), l.line())).unwrap_or_default();
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("Counter-Strike 1.6 crashed").set_description(format!("{what}{at}")).set_buttons(rfd::MessageButtons::Ok).show();
        std::process::exit(101);
    }));
}
