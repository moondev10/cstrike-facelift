//! Whether a newer release is out: GitHub's latest release of `moondev10/cstrike-facelift`,
//! asked once as the launcher opens. Nothing is downloaded or installed; the launcher only offers
//! the release's page, opened in the browser.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The repository's latest release (GitHub's REST API).
const LATEST: &str = "https://api.github.com/repos/moondev10/cstrike-facelift/releases/latest";
/// The address of a release's page, before its tag.
const PAGE: &str = "https://github.com/moondev10/cstrike-facelift/releases/tag/";
/// How long the question may take.
const TIMEOUT: Duration = Duration::from_secs(10);

/// A release newer than this build: its tag and page.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub tag: String,
    pub page: String,
}

/// The newer release, once known (`None` while asking, when there is none, or when GitHub could
/// not be asked).
pub type Shared = Arc<Mutex<Option<Release>>>;

pub fn lock(shared: &Shared) -> MutexGuard<'_, Option<Release>> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Asks in the background whether a release newer than version `current` is out; `repaint`
/// once one is.
pub fn check(current: &'static str, repaint: impl Fn() + Send + 'static) -> Shared {
    let shared = Shared::default();
    let found = Arc::clone(&shared);
    std::thread::spawn(move || {
        if let Some(tag) = latest_tag().filter(|tag| newer(tag, current)) {
            *lock(&found) = Some(Release { page: format!("{PAGE}{tag}"), tag });
            repaint();
        }
    });
    shared
}

/// The latest release's tag, as GitHub answers.
fn latest_tag() -> Option<String> {
    let mut response = ureq::get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "cstrike-launcher")
        .config()
        .timeout_global(Some(TIMEOUT))
        .build()
        .call()
        .ok()?;
    tag_name(&response.body_mut().read_to_string().ok()?)
}

/// The `tag_name` of GitHub's release JSON when it is a plain tag (ASCII letters, digits, `.`,
/// `-`, `_`; it goes into the page's address).
fn tag_name(json: &str) -> Option<String> {
    const KEY: &str = "\"tag_name\"";
    let rest = &json[json.find(KEY)? + KEY.len()..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let tag = &rest[..rest.find('"')?];
    let plain = !tag.is_empty() && tag.len() <= 32 && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    plain.then(|| tag.to_owned())
}

/// Whether release `tag` (`v1.2.3`) is a newer version than `current` (`1.2.2`): the numbers
/// compared in order; a tag that is not a version never is.
fn newer(tag: &str, current: &str) -> bool {
    let version = |s: &str| s.trim_start_matches(['v', 'V']).split('.').map(|n| n.parse::<u64>().ok()).collect::<Option<Vec<u64>>>();
    match (version(tag), version(current)) {
        (Some(tag), Some(current)) => tag > current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_their_numbers() {
        assert!(newer("v0.1.2", "0.1.1"));
        assert!(newer("v0.1.10", "0.1.9"), "numbers, not text");
        assert!(newer("v0.2", "0.1.5"));
        assert!(!newer("v0.1.1", "0.1.1"), "the same release");
        assert!(!newer("v0.1.0", "0.1.1"), "an older one");
        assert!(!newer("nightly", "0.1.1"), "not a version");
    }

    #[test]
    fn only_a_plain_tag_is_taken_from_the_answer() {
        let answer = r#"{"url":"https://api.github.com/x","tag_name" : "v0.1.2","name":"cstrike-facelift v0.1.2"}"#;
        assert_eq!(tag_name(answer), Some("v0.1.2".to_owned()));
        assert_eq!(tag_name(r#"{"tag_name":"v1/../evil"}"#), None, "it goes into an address");
        assert_eq!(tag_name(r#"{"tag_name":""}"#), None);
        assert_eq!(tag_name(r#"{"message":"Not Found"}"#), None);
    }
}
