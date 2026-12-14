//! CS2's radio panel (`CSGOHudRadio`, `hudradio.vxml`) showing the original's text menus (the
//! radio menus, votes): the title as its heading, each line as an option, shown with
//! `ShowHudRadio`. And its voice status (`CSGOHudVoiceStatus`): a `VoiceNotice` per player
//! speaking, with their name.

use cs2_panorama::tree::Tree;

/// The voice status's notices under `root`, one per name in `speakers` (made as needed, the
/// rest hidden); whether anything changed.
pub fn apply_voice(tree: &mut Tree, root: usize, speakers: &[String]) -> bool {
    let Some(list) = tree.find(root, "VoicePanel") else { return false };
    let mut changed = false;
    while tree.panels[list].children.len() < speakers.len() {
        let panel = tree.create(list, "Panel", None, &[], "");
        if !tree.load_snippet(panel, "VoiceNotice") {
            return changed;
        }
        changed = true;
    }
    for (n, panel) in tree.panels[list].children.clone().into_iter().enumerate() {
        let name = speakers.get(n);
        changed |= tree.set_class(panel, "Hidden", name.is_none());
        changed |= tree.set_class(panel, "Looping", name.is_some());
        if let (Some(label), Some(name)) = (tree.find_class(panel, "VoiceText"), name) {
            changed |= tree.set_literal(label, name);
        }
    }
    changed
}

/// A menu's lines, its title first, into the panel under `root` (`None` hides it); whether
/// anything changed.
pub fn apply(tree: &mut Tree, root: usize, lines: Option<&[String]>) -> bool {
    let mut changed = tree.set_class(root, "ShowHudRadio", lines.is_some());
    let (Some(panel), Some(lines)) = (tree.find(root, "RadioPanel"), lines) else { return changed };
    while tree.panels[panel].children.len() < lines.len() {
        tree.create(panel, "Label", None, &["RadioTextOptions"], "");
        changed = true;
    }
    for (n, label) in tree.panels[panel].children.clone().into_iter().enumerate() {
        changed |= tree.set_hidden(label, n >= lines.len());
        if let Some(line) = lines.get(n) {
            changed |= tree.set_class(label, "RadioTextHeading", n == 0);
            changed |= tree.set_class(label, "RadioTextOptions", n > 0);
            changed |= tree.set_class(label, "RadioTextOptionsExit", n > 0 && n + 1 == lines.len() && line.starts_with('0'));
            changed |= tree.set_literal(label, line);
        }
    }
    changed
}

/// A text menu's lines as shown: its colour escapes (`\y` `\w` `\r` `\d` `\R`) out, the empty
/// lines dropped.
pub fn lines(text: &str) -> Vec<String> {
    text.split('\n')
        .map(|l| {
            let mut out = String::new();
            let mut chars = l.chars();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    chars.next();
                } else {
                    out.push(c);
                }
            }
            out.trim().to_owned()
        })
        .filter(|l| !l.is_empty())
        .collect()
}
