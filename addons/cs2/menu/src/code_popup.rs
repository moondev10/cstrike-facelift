//! CS2's popup of the crosshair's code (`popup_crosshair_code.vxml`), opened by the button on the
//! crosshair's preview, as its script (`popup_crosshair_code.ts`) runs it: a code typed or
//! pasted is checked as it changes (a wrong one says so and cannot be imported), Import makes
//! the crosshair the code's and closes it, Copy puts the crosshair's own code in the clipboard
//! and the entry.

use cs2_panorama::Document;
use cs2_panorama::layout::Node;
use cs2_panorama::tree::Tree;
use cs2_panorama::ui::{Event, Ui, set_enabled};

use crate::crosshair_code::Crosshair;

pub const LAYOUT: &str = "panorama/layout/popups/popup_crosshair_code.vxml";
/// The layout's ids (its cancel button has none) and those they get among the menu's own.
const ENTRY: (&str, &str) = ("Code", "CrosshairCode");
const INVALID: (&str, &str) = ("InvalidCode", "CrosshairCodeInvalid");
const APPLY: (&str, &str) = ("ApplyCode", "CrosshairCodeApply");
const COPY: (&str, &str) = ("Copy", "CrosshairCodeCopy");
const CANCEL: &str = "CrosshairCodeCancel";
const ROOT: &str = "CrosshairCodePopup";
/// The preview's button that opens it.
const SHARE: &str = "Copy";
/// The copy button's tooltip once it copied.
const COPIED: &str = "#CS2Port_CodeCopied";

/// The popup `layout` with the menu's ids.
pub fn node(mut layout: Node) -> Node {
    fn name(n: &mut Node) {
        match n.attrs.iter_mut().find(|(k, _)| k == "id") {
            Some((_, id)) => {
                if let Some((_, own)) = [ENTRY, INVALID, APPLY, COPY].iter().find(|(theirs, _)| theirs == id) {
                    (*own).clone_into(id);
                }
            }
            None if n.kind == "TextButton" => n.attrs.push(("id".to_owned(), CANCEL.to_owned())),
            None => {}
        }
        n.children.iter_mut().for_each(name);
    }
    name(&mut layout);
    layout.attrs.push(("id".to_owned(), ROOT.to_owned()));
    layout
}

/// What an event on it does.
pub enum Did {
    /// It is to show, or to go.
    Open,
    Close,
    /// Its code's crosshair is to be the game's (it goes).
    Import(Crosshair),
    /// A code for the clipboard.
    Copy(String),
    /// Nothing more.
    Checked,
}

#[derive(Debug, Clone, Copy)]
pub struct CodePopup {
    pub popup: usize,
    share: usize,
    entry: usize,
    invalid: usize,
    apply: usize,
    copy: usize,
    cancel: usize,
}

impl CodePopup {
    /// The popup in `tree`, opened by the button under the settings' `content`.
    pub fn new(tree: &Tree, content: usize) -> Option<CodePopup> {
        let popup = tree.find(0, ROOT)?;
        let part = |id: &str| tree.find(popup, id);
        Some(CodePopup { popup, share: tree.find(content, SHARE)?, entry: part(ENTRY.1)?, invalid: part(INVALID.1)?, apply: part(APPLY.1)?, copy: part(COPY.1)?, cancel: part(CANCEL)? })
    }

    /// `Init`: an empty entry with the keyboard [INFERENCE: Panorama gives a popup's first panel
    /// that takes it the focus], nothing to import, the copy button's tooltip the crosshair's
    /// `code`.
    pub fn open(&self, doc: &mut Document, ui: &mut Ui, code: &str) {
        self.set_text(doc, "");
        doc.tree.set_hidden(self.invalid, true);
        set_enabled(doc, self.apply, false);
        self.set_tooltip(doc, code);
        ui.focus_entry(doc, self.entry);
    }

    /// `text` pasted: in the entry in place of what it has, the keyboard on it.
    pub fn paste(&self, doc: &mut Document, ui: &mut Ui, text: &str) {
        self.set_text(doc, text.trim());
        ui.focus_entry(doc, self.entry);
        self.check(doc);
    }

    fn set_text(&self, doc: &mut Document, text: &str) {
        doc.tree.set_literal(self.entry, text);
        doc.tree.set_class(self.entry, "HasInput", !text.is_empty());
        doc.touch(self.entry);
    }

    /// `ValidateCode`: the entry's crosshair; without one its text says so and Import is off.
    fn check(&self, doc: &mut Document) -> Option<Crosshair> {
        let crosshair = Crosshair::decode(doc.tree.panels[self.entry].text.as_deref().unwrap_or_default());
        doc.tree.set_hidden(self.invalid, crosshair.is_some());
        set_enabled(doc, self.apply, crosshair.is_some());
        doc.touch(self.popup);
        crosshair
    }

    /// Import: the entry's crosshair; a refused code leaves the keyboard on the entry, for
    /// another.
    fn import(&self, doc: &mut Document, ui: &mut Ui) -> Did {
        match self.check(doc) {
            Some(crosshair) => Did::Import(crosshair),
            None => {
                ui.focus_entry(doc, self.entry);
                Did::Checked
            }
        }
    }

    /// What `e` on it, or on the button opening it, does; `None` for another panel's. `code`:
    /// the crosshair's.
    pub fn event(&self, doc: &mut Document, ui: &mut Ui, e: Event, code: impl FnOnce() -> String) -> Option<Did> {
        match e {
            Event::Activated(p) if p == self.share => {
                self.open(doc, ui, &code());
                Some(Did::Open)
            }
            Event::Typed(p) if p == self.entry => {
                self.check(doc);
                Some(Did::Checked)
            }
            Event::Activated(p) if p == self.apply => Some(self.import(doc, ui)),
            Event::Submitted(p) if p == self.entry => Some(self.import(doc, ui)),
            Event::Activated(p) if p == self.copy => {
                let code = code();
                self.paste(doc, ui, &code);
                // Its tooltip says so until it is hovered anew.
                self.set_tooltip(doc, COPIED);
                ui.show_tooltip_again(doc);
                self.set_tooltip(doc, &code);
                Some(Did::Copy(code))
            }
            Event::Activated(p) if p == self.cancel => Some(Did::Close),
            _ => None,
        }
    }

    fn set_tooltip(&self, doc: &mut Document, text: &str) {
        let script = format!("UiToolkitAPI.ShowTextTooltip( '{}', '{text}' );", COPY.1);
        let attrs = &mut doc.tree.panels[self.copy].attrs;
        match attrs.iter_mut().find(|(k, _)| k == "onmouseover") {
            Some((_, v)) => *v = script,
            None => attrs.push(("onmouseover".to_owned(), script)),
        }
    }
}
