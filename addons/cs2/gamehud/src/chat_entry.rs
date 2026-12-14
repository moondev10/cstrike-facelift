//! CS2's chat entry (Panorama's `TextEntry`) editing the message mode's line: a caret moved by
//! the arrows (by words with Ctrl), Home and End, a selection grown with Shift or the mouse,
//! a word selected by a double click, everything by Ctrl+A, and the clipboard's Ctrl+C, Ctrl+X
//! and Ctrl+V. The engine keeps the line ([`cs_plugin::ChatEdit`]); this keeps where the caret
//! and the selection are in it.

use std::ops::Range;

/// The line, its caret and the selection's other end (byte indices at characters).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Entry {
    text: String,
    caret: usize,
    anchor: usize,
}

impl Entry {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn caret(&self) -> usize {
        self.caret
    }

    /// The selected bytes; empty for none.
    pub(crate) fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub(crate) fn selected(&self) -> &str {
        self.text.get(self.selection()).unwrap_or("")
    }

    /// Follows the engine's line where it changed it (sent, cancelled, opened with text): the
    /// caret at its end, nothing selected.
    pub(crate) fn sync(&mut self, text: &str) {
        if self.text != text {
            text.clone_into(&mut self.text);
            self.caret = text.len();
            self.anchor = self.caret;
        }
    }

    /// `s` in place of the selection, as much of it as keeps the line within `max` bytes (cut
    /// at a character); line breaks and tabs become spaces, other control characters go.
    pub(crate) fn insert(&mut self, s: &str, max: usize) {
        let s: String = s.chars().filter_map(|c| if matches!(c, '\r' | '\n' | '\t') { Some(' ') } else { (!c.is_control()).then_some(c) }).collect();
        let selection = self.selection();
        let room = max.saturating_sub(self.text.len() - selection.len());
        let end = (0..=s.len().min(room)).rev().find(|&i| s.is_char_boundary(i)).unwrap_or(0);
        self.text.replace_range(selection.clone(), &s[..end]);
        self.caret = selection.start + end;
        self.anchor = self.caret;
    }

    /// The selection removed and returned.
    pub(crate) fn cut(&mut self) -> String {
        let selection = self.selection();
        let cut: String = self.text.drain(selection.clone()).collect();
        self.caret = selection.start;
        self.anchor = self.caret;
        cut
    }

    /// Backspace (`forward` false) or Delete: the selection, else the character (`word`: the
    /// word) before or after the caret.
    pub(crate) fn erase(&mut self, forward: bool, word: bool) {
        if self.selection().is_empty() {
            self.anchor = if forward { self.next(word) } else { self.prev(word) };
        }
        self.cut();
    }

    /// The caret to `at`; `extend` keeps the selection's other end where it is.
    pub(crate) fn move_to(&mut self, at: usize, extend: bool) {
        if self.text.is_char_boundary(at) {
            self.caret = at;
            if !extend {
                self.anchor = at;
            }
        }
    }

    /// An arrow: the caret a character (`word`: a word) back or `forward`; without `extend` a
    /// selection collapses to its end that way instead.
    pub(crate) fn step(&mut self, forward: bool, word: bool, extend: bool) {
        let selection = self.selection();
        let at = match (extend || word || selection.is_empty(), forward) {
            (false, false) => selection.start,
            (false, true) => selection.end,
            (true, true) => self.next(word),
            (true, false) => self.prev(word),
        };
        self.move_to(at, extend);
    }

    pub(crate) fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// The word at `at` (or the spaces there) selected.
    pub(crate) fn select_word(&mut self, at: usize) {
        let Some(after) = self.text.get(at..) else { return };
        let before = &self.text[..at];
        let Some(space) = after.chars().next().or_else(|| before.chars().next_back()).map(char::is_whitespace) else { return };
        let start = before.char_indices().rev().take_while(|(_, c)| c.is_whitespace() == space).last().map_or(at, |(i, _)| i);
        let end = at + after.char_indices().find(|(_, c)| c.is_whitespace() != space).map_or(after.len(), |(i, _)| i);
        self.anchor = start;
        self.caret = end;
    }

    /// Where the caret goes a character (`word`: past the spaces, then to the word's start)
    /// back.
    fn prev(&self, word: bool) -> usize {
        let mut chars = self.text[..self.caret].char_indices().rev().peekable();
        if !word {
            return chars.next().map_or(0, |(i, _)| i);
        }
        while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        let mut at = chars.peek().map_or(0, |&(i, _)| i);
        for (i, c) in chars {
            if c.is_whitespace() {
                break;
            }
            at = i;
        }
        at
    }

    /// Where the caret goes a character (`word`: past the word, then past the spaces) on.
    fn next(&self, word: bool) -> usize {
        let after = &self.text[self.caret..];
        let mut chars = after.char_indices().peekable();
        if !word {
            return self.caret + chars.nth(1).map_or(after.len(), |(i, _)| i);
        }
        while chars.next_if(|(_, c)| !c.is_whitespace()).is_some() {}
        while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        self.caret + chars.peek().map_or(after.len(), |&(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str, caret: usize) -> Entry {
        let mut e = Entry::default();
        e.sync(text);
        e.move_to(caret, false);
        e
    }

    #[test]
    fn typing_replaces_the_selection_within_the_byte_limit() {
        let mut e = entry("rush B now", 0);
        e.move_to(4, true);
        assert_eq!(e.selected(), "rush");
        e.insert("go\n\u{433}\u{43E}\u{443}", 12);
        assert_eq!(e.text(), "go \u{433} B now", "the line break a space, the rest past 12 bytes cut at a character");
        assert_eq!((e.caret(), e.selection().is_empty()), (5, true));
    }

    #[test]
    fn backspace_and_delete_take_a_character_a_word_or_the_selection() {
        // A Cyrillic word and letter: two bytes a character.
        let word = "\u{43F}\u{43B}\u{435}\u{43D}\u{442} \u{411}";
        let mut e = entry(word, word.len());
        e.erase(false, false);
        assert_eq!(e.text(), "\u{43F}\u{43B}\u{435}\u{43D}\u{442} ");
        e.erase(false, true);
        assert_eq!(e.text(), "", "the spaces, then the word");
        let mut e = entry("rush B now", 0);
        e.erase(true, true);
        assert_eq!(e.text(), "B now");
        e.move_to(1, false);
        e.move_to(4, true);
        e.erase(false, true);
        assert_eq!(e.text(), "Bw", "a selection goes whole, not a word");
    }

    #[test]
    fn arrows_collapse_a_selection_and_shift_grows_it() {
        let mut e = entry("rush B", 2);
        e.step(true, false, true);
        e.step(true, false, true);
        assert_eq!(e.selected(), "sh");
        e.step(false, false, false);
        assert_eq!((e.caret(), e.selection().is_empty()), (2, true), "to the selection's start");
        e.step(true, true, false);
        assert_eq!(e.caret(), 5, "past the word and the space");
        e.step(false, true, false);
        assert_eq!(e.caret(), 0);
    }

    #[test]
    fn a_double_click_selects_the_word_or_the_spaces() {
        let mut e = entry("rush  B", 0);
        e.select_word(2);
        assert_eq!(e.selected(), "rush");
        e.select_word(5);
        assert_eq!(e.selected(), "  ");
        e.select_word(7);
        assert_eq!(e.selected(), "B", "at the end, the word before");
    }

    #[test]
    fn a_line_the_engine_changed_puts_the_caret_at_its_end() {
        let mut e = entry("abc", 1);
        e.select_all();
        e.sync("abc");
        assert_eq!(e.selected(), "abc", "the same line keeps the selection");
        e.sync("");
        assert_eq!((e.text(), e.caret(), e.selected()), ("", 0, ""));
    }
}
