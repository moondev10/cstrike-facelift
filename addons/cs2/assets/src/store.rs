//! The installed CS2 as the whole game holds it: what several parts read from it is read once
//! and shared — the main package, the shader packages, a language's texts. A part asks here
//! for what it needs and holds its share; none opens the install for itself (a package's
//! directory read in is tens of megabytes, a language's texts ten).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::error::{Error, Result};
use crate::items::Localization;
use crate::{Vpk, install};

/// Something read once: the share of it, or why it could not be read (told to each asker).
type Once<T> = OnceLock<std::result::Result<Arc<T>, String>>;

fn once<T>(cell: &Once<T>, read: impl FnOnce() -> Result<T>) -> Result<Arc<T>> {
    cell.get_or_init(|| read().map(Arc::new).map_err(|e| e.to_string())).clone().map_err(Error::Unsupported)
}

/// CS2's main package (`install::main_package`), with the `core` package searched after it
/// as the game's search path has it.
pub fn package() -> Result<Arc<Vpk>> {
    static PACKAGE: Once<Vpk> = OnceLock::new();
    once(&PACKAGE, || {
        let path = install::main_package().ok_or_else(|| Error::NotFound("Counter-Strike 2 (set CS2_DIR)".to_owned()))?;
        log::info!("CS2: {}", path.display());
        let main = Vpk::open(&path)?;
        Ok(match install::core_package(&path).map(|core| Vpk::open(&core)) {
            Some(Ok(core)) => main.then(core),
            Some(Err(e)) => {
                log::warn!("CS2 core package: {e}");
                main
            }
            None => main,
        })
    })
}

/// CS2's Vulkan shader packages (`install::shader_packages`) as one, searched in the game's
/// order (a later one that does not open is left out, logged).
pub fn shaders() -> Result<Arc<Vpk>> {
    static SHADERS: Once<Vpk> = OnceLock::new();
    once(&SHADERS, || {
        let mut paths = install::shader_packages().into_iter();
        let first = paths.next().ok_or_else(|| Error::NotFound("shaders_vulkan_dir.vpk".to_owned()))?;
        Ok(paths.fold(Vpk::open(&first)?, |vpk, path| match Vpk::open(&path) {
            Ok(next) => vpk.then(next),
            Err(e) => {
                log::warn!("CS2 shaders {}: {e}", path.display());
                vpk
            }
        }))
    })
}

/// The game's texts in `language` (`russian`; [`Localization::load`] from the main package).
pub fn localization(language: &str) -> Result<Arc<Localization>> {
    static TEXTS: Mutex<Option<HashMap<String, Arc<Localization>>>> = Mutex::new(None);
    let held = |language: &str| TEXTS.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(HashMap::new).get(language).cloned();
    if let Some(texts) = held(language) {
        return Ok(texts);
    }
    let texts = Arc::new(Localization::load(&*package()?, language)?);
    Ok(Arc::clone(TEXTS.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(HashMap::new).entry(language.to_owned()).or_insert(texts)))
}
