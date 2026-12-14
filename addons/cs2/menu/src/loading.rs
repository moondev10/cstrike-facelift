//! CS2's loading screen (`loadingscreen.vxml`) as `CSGOLoadingScreen` and `loadingscreen.ts`
//! fill it: the map's screenshots (`map_icons/screenshots/1080p`) in turn under its blur when it
//! has more than one, else the default picture; the map's icon and name; the game mode line at
//! the text the screen starts with (`#SFUI_LOADING`: the game names no mode); the status line
//! and the progress bar, and the secondary ones while a download runs.

use cs2_panorama::layout::Node;
use cs2_panorama::{Document, Panorama};

pub const LAYOUT: &str = "panorama/layout/loadingscreen.vxml";
/// The panel id the screen's root takes (`base_loadingscreen.vxml`'s).
pub const ROOT: &str = "LoadingScreen";
const SLIDE: &str = "snippet-loadingscreen-slide";
/// The screenshots looked for (`MAX_SLIDES`), how long each shows (`SLIDE_DURATION`) and when the
/// one before hides.
const MAX_SLIDES: usize = 10;
const SLIDE_DURATION: f64 = 4.0;
const HIDE_AFTER: f64 = 0.25;

/// A level loading ([`crate::game::Game::loading`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Loading {
    /// The map (`de_dust2`), empty until the server names it.
    pub map: String,
    pub fraction: f32,
    pub status: String,
    pub secondary: Option<(f32, String)>,
}

pub struct LoadingView {
    pub root: usize,
    slide: Option<Node>,
    slideshow: Option<usize>,
    slides: Vec<usize>,
    icon: Option<usize>,
    map_name: Option<usize>,
    status: Option<usize>,
    bar: Option<usize>,
    secondary: Option<usize>,
    secondary_text: Option<usize>,
    secondary_bar: Option<usize>,
    map: Option<String>,
    /// The slide showing and since when, the one before it while it waits to hide.
    showing: Option<(usize, f64)>,
    before: Option<usize>,
}

/// The screen's root as `node` holds it, with the slide snippet; `None` when it is not there.
pub fn node(layout: cs2_panorama::layout::Layout) -> (Node, Option<Node>) {
    let mut root = layout.root;
    root.attrs.retain(|(k, _)| k != "id");
    root.attrs.push(("id".to_owned(), ROOT.to_owned()));
    let slide = layout.snippets.into_iter().find_map(|(name, n)| (name == SLIDE).then_some(n));
    (root, slide)
}

impl LoadingView {
    /// The screen at `root`, as `_Init` leaves it (no map, the mode line loading, its icon and
    /// the map's hidden, the secondary progress too), hidden.
    pub fn new(doc: &mut Document, root: usize, slide: Option<Node>) -> LoadingView {
        let tree = &mut doc.tree;
        let (mode, mode_icon) = (tree.find(root, "LoadingScreenGameMode"), tree.find(root, "LoadingScreenGameModeIcon"));
        let view = LoadingView {
            root,
            slide,
            slideshow: tree.find(root, "LoadingScreenSlideShow"),
            slides: Vec::new(),
            icon: tree.find(root, "LoadingScreenIcon"),
            map_name: tree.find(root, "LoadingScreenMapName"),
            status: tree.find(root, "ProgressStatusText"),
            bar: tree.find(root, "ProgressBar"),
            secondary: tree.find(root, "LoadingSecondaryProgressContainer"),
            secondary_text: tree.find(root, "ProgressSecondaryStatusText"),
            secondary_bar: tree.find(root, "ProgressBarSecondary"),
            map: None,
            showing: None,
            before: None,
        };
        if let Some(mode) = mode {
            tree.set_text(mode, "#SFUI_LOADING");
        }
        for p in [mode_icon, view.icon].into_iter().flatten() {
            tree.set_style(p, "visibility: collapse;");
        }
        if let Some(s) = view.secondary {
            tree.set_hidden(s, true);
        }
        if let Some(b) = view.bar {
            tree.set_value(b, 0.0);
        }
        tree.set_hidden(root, true);
        view
    }

    /// `loading` shown (`None`: the screen hidden), the slides stepped on at `now` (seconds).
    pub fn apply(&mut self, pano: &Panorama, doc: &mut Document, loading: Option<&Loading>, now: f64) {
        let tree = &mut doc.tree;
        tree.set_hidden(self.root, loading.is_none());
        let Some(l) = loading else {
            self.map = None;
            return;
        };
        if !l.map.is_empty() && self.map.as_deref() != Some(l.map.as_str()) {
            self.set_map(pano, doc, &l.map, now);
        }
        let tree = &mut doc.tree;
        if let Some(bar) = self.bar {
            tree.set_value(bar, l.fraction.clamp(0.0, 1.0));
        }
        if let Some(status) = self.status {
            if l.status.is_empty() {
                tree.set_text(status, "#SFUI_LOADING");
            } else {
                tree.set_literal(status, &l.status);
            }
        }
        if let Some(s) = self.secondary {
            tree.set_hidden(s, l.secondary.is_none());
        }
        if let Some((fraction, text)) = &l.secondary {
            if let Some(bar) = self.secondary_bar {
                tree.set_value(bar, fraction.clamp(0.0, 1.0));
            }
            if let Some(label) = self.secondary_text {
                tree.set_literal(label, text);
            }
        }
        self.tick(doc, now);
        doc.touch(self.root);
    }

    /// `_UpdateLoadingScreenInfo` for `map`: its icon, its name (`#SFUI_Map_…`, else the map's
    /// own), its screenshots.
    fn set_map(&mut self, pano: &Panorama, doc: &mut Document, map: &str, now: f64) {
        self.map = Some(map.to_owned());
        let tree = &mut doc.tree;
        let exists = |path: &str| pano.vpk().contains(&format!("{path}_c"));
        if let Some(icon) = self.icon {
            let path = format!("panorama/images/map_icons/map_icon_{map}.vsvg");
            let found = exists(&path);
            tree.set_src(icon, found.then_some(path.as_str()));
            tree.set_style(icon, if found { "visibility: visible;" } else { "visibility: collapse;" });
            tree.set_class(icon, "show", found);
        }
        if let Some(name) = self.map_name {
            let token = format!("SFUI_Map_{map}");
            match pano.text(&token) {
                Some(_) => tree.set_text(name, &format!("#{token}")),
                None => tree.set_literal(name, map),
            };
            tree.set_class(name, "loading-screen-content__info__text-title-short", true);
        }
        // The slides of the map before go.
        for &s in &self.slides {
            tree.set_hidden(s, true);
        }
        self.slides.clear();
        (self.showing, self.before) = (None, None);
        let (Some(show), Some(slide)) = (self.slideshow, self.slide.as_ref()) else { return };
        for n in 0..MAX_SLIDES {
            let suffix = if n == 0 { String::new() } else { format!("_{n}") };
            let path = format!("panorama/images/map_icons/screenshots/1080p/{map}{suffix}_png.vtex");
            if !exists(&path) {
                continue;
            }
            let p = tree.insert(show, slide);
            tree.set_src(p, Some(&path));
            tree.set_class(p, "hide", true);
            // `#loadingscreen_title_<map>`: none in the installed tables, so no title.
            if let Some(title) = tree.find(p, "LoadingScreenTitle") {
                tree.set_literal(title, "");
            }
            self.slides.push(p);
        }
        // `_StartSlideShow`: from a random one; a single slide never shows.
        if self.slides.len() > 1 {
            let first = (now * 1000.0) as usize % self.slides.len();
            self.show(doc, first, true, now);
        }
    }

    /// `_NextSlide`: slide `k` shows, the one before hides a moment later.
    fn show(&mut self, doc: &mut Document, k: usize, first: bool, now: f64) {
        let tree = &mut doc.tree;
        let Some(&p) = self.slides.get(k) else { return };
        for class in ["hide", "show", "show-first"] {
            tree.set_class(p, class, false);
        }
        tree.set_class(p, if first { "show-first" } else { "show" }, true);
        let before = (k + self.slides.len() - 1) % self.slides.len();
        self.before = (before != k).then_some(before);
        self.showing = Some((k, now));
    }

    /// The slide show at `now`: the one before hidden after its moment, the next one due.
    pub fn tick(&mut self, doc: &mut Document, now: f64) {
        let Some((k, since)) = self.showing else { return };
        if let Some(b) = self.before
            && now - since >= HIDE_AFTER
            && let Some(&p) = self.slides.get(b)
        {
            let tree = &mut doc.tree;
            for class in ["show", "show-first"] {
                tree.set_class(p, class, false);
            }
            tree.set_class(p, "hide", true);
            self.before = None;
        }
        if now - since >= SLIDE_DURATION {
            self.show(doc, (k + 1) % self.slides.len(), false, now);
        }
    }

    /// Shown: the menu waits under it.
    pub fn shown(&self, doc: &Document) -> bool {
        !doc.tree.panels[self.root].hidden
    }
}
