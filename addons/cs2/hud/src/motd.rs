//! The original's text windows (the MOTD, `CClientMOTD`; the map briefing and the spectator
//! help, `CVGUITextWindow`), which CS2 lacks, as CS2's news popup (`popup_news.vxml`, its own
//! element): the title (the server's name, the map's), the text in its page's place, or the
//! page itself where the game's browser shows it over the popup, and its close button for the
//! original's OK. The news' date and link button are left out.

use cs2_panorama::tree::Tree;

/// The actions: the close button (OK), and the page's place (not clicked: the browser is over
/// it), whose box the game reads.
pub const OK: u32 = 4000;
pub const PAGE: u32 = 4001;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextWindow {
    pub title: String,
    pub text: String,
    /// The game's browser shows the page over the popup (its text then stays out).
    pub page: bool,
    /// The close button is hovered.
    pub hover: bool,
}

pub struct TextWindowView {
    title: Option<usize>,
    page: Option<usize>,
    text: Option<usize>,
    close: Option<usize>,
}

impl TextWindowView {
    /// The popup under `root` without the news' date, link button, spinner and browser, its
    /// text in their place.
    pub fn new(tree: &mut Tree, root: usize) -> TextWindowView {
        for id in ["id-date", "id-news-url-button", "spinner", "BlogHTML"] {
            if let Some(p) = tree.find(root, id) {
                tree.set_hidden(p, true);
            }
        }
        let page = tree.find(root, "HTMLContainer");
        let text = page.map(|p| {
            let scroll = tree.create(p, "Panel", Some("MotdText"), &[], "width: 100%; height: 100%; padding: 0px 28px; overflow: squish squish;");
            tree.create(scroll, "Label", None, &["PopupMessage"], "width: 100%; padding: 0px; vertical-align: top; font-size: 16px;")
        });
        TextWindowView { title: tree.find(root, "id-title"), page, text, close: tree.find(root, "id-close-button") }
    }

    /// `window` into the popup at `root` (`None`: hidden, as its `Hidden` class slides it out);
    /// whether anything changed. `buttons` gets the close button and the page's place.
    pub fn apply(&self, tree: &mut Tree, root: usize, window: Option<&TextWindow>, buttons: &mut Vec<(usize, u32)>) -> bool {
        let mut changed = tree.set_class(root, "Hidden", window.is_none());
        let Some(w) = window else { return changed };
        if let Some(title) = self.title {
            changed |= tree.set_literal(title, &w.title);
        }
        if let Some(text) = self.text {
            changed |= tree.set_literal(text, &w.text);
            changed |= tree.set_hidden(text, w.page);
        }
        if let Some(close) = self.close {
            changed |= tree.set_state(close, cs2_panorama::css::PanelState::Hover, w.hover);
            buttons.push((close, OK));
        }
        if let Some(page) = self.page.filter(|_| w.page) {
            buttons.push((page, PAGE));
        }
        changed
    }
}
