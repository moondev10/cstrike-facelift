//! CS2's shaders translated on this PC ahead of the game: `cstrike-game cs2-shaders` run with
//! the game's environment (where CS2 is), its progress read from what it prints (`todo N`, then
//! `done K` after each module), for the launcher's progress window.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::config;

#[derive(Debug, Default)]
pub struct Progress {
    /// The modules not translated yet (`None`: not counted yet).
    pub todo: Option<usize>,
    pub done: usize,
    /// Set once the translation ends, whichever way.
    pub finished: bool,
}

impl Progress {
    /// Whether there is something to wait for: the count not in yet, or modules not all done.
    pub fn working(&self) -> bool {
        !self.finished && self.todo != Some(0)
    }
}

pub type Shared = Arc<Mutex<Progress>>;

pub fn lock(p: &Shared) -> MutexGuard<'_, Progress> {
    p.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The game in `game_dir` translating on a thread of its own, with environment `env`;
/// `repaint` is called as it goes.
pub fn start(game_dir: PathBuf, env: Vec<(&'static str, String)>, repaint: impl Fn() + Send + 'static) -> Shared {
    let progress: Shared = Arc::default();
    let shared = Arc::clone(&progress);
    let spawned = std::thread::Builder::new().name("shaders".into()).spawn(move || {
        let mut game = Command::new(game_dir.join(config::GAME));
        game.arg("cs2-shaders").current_dir(&game_dir).envs(env).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            game.creation_flags(CREATE_NO_WINDOW);
        }
        if let Ok(mut child) = game.spawn() {
            if let Some(out) = child.stdout.take() {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    match line.split_once(' ') {
                        Some(("todo", n)) => lock(&shared).todo = n.trim().parse().ok(),
                        Some(("done", k)) => lock(&shared).done = k.trim().parse().unwrap_or(0),
                        _ => continue,
                    }
                    repaint();
                }
            }
            let _ = child.wait();
        }
        lock(&shared).finished = true;
        repaint();
    });
    if spawned.is_err() {
        lock(&progress).finished = true;
    }
    progress
}
