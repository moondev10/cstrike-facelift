//! The game as a program: all of it is in the engine's library beside it, which its plugins
//! share ([`cstrike_engine`]).

fn main() -> anyhow::Result<()> {
    cstrike_engine::run()
}
