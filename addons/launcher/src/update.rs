//! The releases of `moondev10/cstrike-facelift` on GitHub, asked once as the launcher opens: the
//! panel's news (each release, its date and what is new in it) and whether one is newer than
//! this build. Nothing is downloaded or installed; the launcher only offers the release's page,
//! opened in the browser.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The repository's latest releases (GitHub's REST API), newest first.
const LIST: &str = "https://api.github.com/repos/moondev10/cstrike-facelift/releases?per_page=10";
/// The address of a release's page, before its tag.
const PAGE: &str = "https://github.com/moondev10/cstrike-facelift/releases/tag/";
/// The page of them all.
pub const RELEASES: &str = "https://github.com/moondev10/cstrike-facelift/releases";
/// How long the question may take.
const TIMEOUT: Duration = Duration::from_secs(10);

/// A release: its tag, page, day (`12/16`) and what is new in it (the heads of its notes' "What's
/// new" points, else its name).
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub tag: String,
    pub page: String,
    pub date: String,
    pub news: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum News {
    Asking,
    /// GitHub could not be asked, or did not answer with releases.
    Failed,
    Got(Vec<Release>),
}

pub type Shared = Arc<Mutex<News>>;

pub fn lock(shared: &Shared) -> MutexGuard<'_, News> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Asks GitHub for the releases in the background; `repaint` once it has answered.
pub fn check(repaint: impl Fn() + Send + 'static) -> Shared {
    let shared = Arc::new(Mutex::new(News::Asking));
    let found = Arc::clone(&shared);
    std::thread::spawn(move || {
        *lock(&found) = ask().map_or(News::Failed, News::Got);
        repaint();
    });
    shared
}

/// The newest release when it is newer than version `current`.
pub fn newer<'a>(news: &'a News, current: &str) -> Option<&'a Release> {
    match news {
        News::Got(list) => list.first().filter(|r| newer_version(&r.tag, current)),
        _ => None,
    }
}

fn ask() -> Option<Vec<Release>> {
    let mut response = ureq::get(LIST)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "cstrike-launcher")
        .config()
        .timeout_global(Some(TIMEOUT))
        .build()
        .call()
        .ok()?;
    releases(&response.body_mut().read_to_string().ok()?)
}

/// The published releases in GitHub's answer whose tag is plain (ASCII letters, digits, `.`, `-`,
/// `_`: it goes into the page's address).
fn releases(json: &str) -> Option<Vec<Release>> {
    let serde_json::Value::Array(list) = serde_json::from_str(json).ok()? else { return None };
    let release = |r: &serde_json::Value| {
        let tag = r["tag_name"].as_str()?;
        let plain = !tag.is_empty() && tag.len() <= 32 && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        if !plain || r["draft"].as_bool() == Some(true) || r["prerelease"].as_bool() == Some(true) {
            return None;
        }
        let date = r["published_at"].as_str().and_then(|d| d.get(5..10)).map(|d| d.replace('-', "/")).unwrap_or_default();
        let news = r["body"].as_str().and_then(heads).or_else(|| r["name"].as_str().map(str::to_owned)).unwrap_or_default();
        Some(Release { page: format!("{PAGE}{tag}"), tag: tag.to_owned(), date, news })
    };
    Some(list.iter().filter_map(release).collect())
}

/// The heads of the notes' "What's new" points (each point's words before its colon), one after
/// another, without Markdown's marks.
fn heads(notes: &str) -> Option<String> {
    let (_, list) = notes.split_once("**What's new**")?;
    let heads: Vec<&str> = list.lines().map(str::trim).skip_while(|l| l.is_empty()).map_while(|l| l.strip_prefix("- ")).map(|point| point.split_once(": ").map_or(point, |(head, _)| head)).collect();
    (!heads.is_empty()).then(|| heads.join(", ").replace(['*', '`'], ""))
}

/// Whether release `tag` (`v1.2.3`) is a newer version than `current` (`1.2.2`): the numbers
/// compared in order; a tag that is not a version never is.
fn newer_version(tag: &str, current: &str) -> bool {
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
        assert!(newer_version("v0.1.2", "0.1.1"));
        assert!(newer_version("v0.1.10", "0.1.9"), "numbers, not text");
        assert!(newer_version("v0.2", "0.1.5"));
        assert!(!newer_version("v0.1.1", "0.1.1"), "the same release");
        assert!(!newer_version("v0.1.0", "0.1.1"), "an older one");
        assert!(!newer_version("nightly", "0.1.1"), "not a version");
    }

    #[test]
    fn releases_come_with_their_day_and_what_is_new() {
        let answer = r#"[
            {"tag_name":"v0.1.2","name":"cstrike-facelift v0.1.2","draft":false,"prerelease":false,"published_at":"2026-12-16T10:00:00Z",
             "assets":[{"name":"cstrike-facelift-abc.zip"}],
             "body":"**What's new**\r\n- CS2 sounds: no longer doubled.\r\n- *Follow recoil* for `cl_crosshair`: the front pair.\r\n- A point with no colon\r\n\r\n**Install**\r\n- Unpack: anywhere."},
            {"tag_name":"v1/../evil","name":"x","published_at":"2026-12-15T10:00:00Z","body":""},
            {"tag_name":"v0.1.1","name":"cstrike-facelift v0.1.1","published_at":"2026-12-01T10:00:00Z","body":"Plain notes."}
        ]"#;
        let list = releases(answer).unwrap_or_default();
        let tags: Vec<&str> = list.iter().map(|r| r.tag.as_str()).collect();
        assert_eq!(tags, ["v0.1.2", "v0.1.1"], "a tag that is not plain goes into no address");
        assert_eq!(list[0].date, "12/16");
        assert_eq!(list[0].news, "CS2 sounds, Follow recoil for cl_crosshair, A point with no colon", "no marks; the install steps are no news");
        assert_eq!(list[0].page, "https://github.com/moondev10/cstrike-facelift/releases/tag/v0.1.2");
        assert_eq!(list[1].news, "cstrike-facelift v0.1.1", "notes without a list: the name");
        assert_eq!(newer(&News::Got(list.clone()), "0.1.1").map(|r| r.tag.as_str()), Some("v0.1.2"));
        assert_eq!(newer(&News::Got(list), "0.1.2"), None);
        assert_eq!(releases(r#"{"message":"Not Found"}"#), None);
    }
}
