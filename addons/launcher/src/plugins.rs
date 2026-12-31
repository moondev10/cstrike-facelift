//! The game's plugins as the launcher has them: the files in the `plugins` folder beside it, each
//! asked by its bytes alone what it is ([`cs_plugin_file`]; no plugin's code runs here), and the
//! player's list of those that may run, which the game goes by.

use std::path::{Path, PathBuf};

use cs_plugin_file::settings::{self, Setting};
use cs_plugin_file::{List, Manifest, PluginFile, Refusal};

/// The game's library, which says what build of it plugins have to be made for.
const ENGINE: &str = if cfg!(windows) { "cstrike_engine.dll" } else { "libcstrike_engine.so" };

/// A file in the plugins' folder.
pub struct Found {
    pub file: String,
    /// What it says of itself, or why it cannot run.
    pub plugin: Result<Manifest, Refusal>,
    /// Its settings, once it ran, each at the player's value.
    pub settings: Vec<(Setting, String)>,
    digest: String,
}

#[derive(Default)]
pub struct Plugins {
    dir: PathBuf,
    list: List,
    pub found: Vec<Found>,
}

/// How it is with a plugin's file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    On,
    Off,
    /// It has come since the player last looked, or is not the file they let run any more.
    New,
    Changed,
    CannotRun,
}

impl Plugins {
    /// The plugins beside the game in `game_dir`, those of the player's list first, in its order.
    pub fn read(game_dir: &Path) -> Plugins {
        let dir = game_dir.join(cs_plugin_file::DIR);
        let list = List::load(&dir);
        let abi = cs_plugin_file::engine_abi(&game_dir.join(ENGINE)).unwrap_or_default();
        let mut found: Vec<Found> = cs_plugin_file::files(&dir)
            .iter()
            .map(|path| {
                let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                match PluginFile::read(path, &abi) {
                    Ok(p) => Found { file, settings: settings_in(&dir.join(&p.manifest.id)), plugin: Ok(p.manifest), digest: p.digest },
                    Err(e) => Found { file, plugin: Err(e), settings: Vec::new(), digest: String::new() },
                }
            })
            .collect();
        found.sort_by_key(|f| list.0.iter().position(|e| e.file.eq_ignore_ascii_case(&f.file)).unwrap_or(usize::MAX));
        Plugins { dir, list, found }
    }

    pub fn said(&self, f: &Found) -> Said {
        match self.list.get(&f.file) {
            _ if f.plugin.is_err() => Said::CannotRun,
            None => Said::New,
            Some(e) if !e.on => Said::Off,
            Some(e) if e.digest == f.digest => Said::On,
            Some(_) => Said::Changed,
        }
    }

    /// The plugin named `id` is there and runs.
    pub fn runs(&self, id: &str) -> bool {
        self.named(id).is_some_and(|f| self.said(f) == Said::On)
    }

    /// The plugin named `id`, when it can run.
    fn named(&self, id: &str) -> Option<&Found> {
        self.found.iter().find(|f| f.plugin.as_ref().is_ok_and(|m| m.id == id))
    }

    /// The player's word on `file` as it is now, kept.
    pub fn set(&mut self, file: &str, on: bool) -> std::io::Result<()> {
        let Some(f) = self.found.iter().find(|f| f.file == file) else { return Ok(()) };
        self.list.set(file, &f.digest, on);
        self.list.save(&self.dir)
    }

    /// Setting `cvar` of plugin `id` kept at `value` for the game's next start.
    pub fn set_value(&mut self, id: &str, cvar: &str, value: &str) -> std::io::Result<()> {
        settings::set(&self.dir.join(id), cvar, value)
    }
}

/// The settings of the plugin whose files are in `folder`, each at the player's value.
fn settings_in(folder: &Path) -> Vec<(Setting, String)> {
    let values = settings::values(folder);
    let value = |s: &Setting| values.iter().find(|(name, _)| name.eq_ignore_ascii_case(&s.cvar)).map_or_else(|| s.default.clone(), |(_, v)| v.clone());
    settings::declared(folder).into_iter().map(|s| (value(&s), s)).map(|(v, s)| (s, v)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_runs_as_the_player_let_it_and_waits_once_it_is_another() {
        let manifest = |id: &str| Ok(Manifest { id: id.to_owned(), name: id.to_owned(), ..Manifest::default() });
        let found = |file: &str, plugin, digest: &str| Found { file: file.to_owned(), plugin, settings: Vec::new(), digest: digest.repeat(64) };
        let dir = std::env::temp_dir().join(format!("launcher-plugins-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files = vec![found("cs2.dll", manifest("cs2-plugin"), "a"), found("new.dll", manifest("new"), "b"), found("old.dll", Err(Refusal::OtherBuild), "")];
        let mut plugins = Plugins { dir: dir.clone(), list: List::default(), found: files };
        assert_eq!(plugins.found.iter().map(|f| plugins.said(f)).collect::<Vec<_>>(), [Said::New, Said::New, Said::CannotRun]);
        assert!(!plugins.runs("cs2-plugin"));
        plugins.set("cs2.dll", true).unwrap();
        assert!(plugins.runs("cs2-plugin") && !plugins.runs("new"));
        assert!(List::load(&dir).allows("cs2.dll", &"a".repeat(64)), "the game reads it");
        plugins.found[0].digest = "c".repeat(64);
        assert_eq!(plugins.said(&plugins.found[0]), Said::Changed);
        plugins.set("cs2.dll", false).unwrap();
        assert_eq!(plugins.said(&plugins.found[0]), Said::Off);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
