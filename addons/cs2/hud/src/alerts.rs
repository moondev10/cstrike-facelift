//! CS2's alerts (`CSGOHudAlerts`, `hudalerts.vxml`): a centre message in its bar, shown with
//! `AlertVisible`, hidden with `AlertHidden` (the panel's own transitions); the bar fits its text
//! on one line (the game's code sizes it). And its hints (`CSGOHudHintText`, `hudhinttext.vxml`),
//! the low-priority kind (the info icon), shown with `hud-hint--visible`.

use cs2_panorama::tree::Tree;

/// A centre message: the original's token (`Bomb_Planted`) and arguments (as sent, and as the
/// original localizes them), and its whole text as the original shows it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Alert {
    pub token: String,
    pub args: Vec<(String, String)>,
    pub text: String,
}

/// `alert` into the panel under `root` (`None` hides it): CS2's text for the token
/// (`#Cstrike_TitlesTXT_…`, `%s1`… its arguments, theirs too where CS2 has them), else the
/// original's. Whether anything changed.
pub fn apply(tree: &mut Tree, root: usize, alert: Option<&Alert>, localize: &dyn Fn(&str) -> Option<String>) -> bool {
    let mut changed = tree.set_style(root, "width: fit-children;");
    changed |= tree.set_class(root, "AlertVisible", alert.is_some());
    changed |= tree.set_class(root, "AlertHidden", alert.is_none());
    if let (Some(label), Some(a)) = (tree.find(root, "AlertText"), alert) {
        changed |= tree.set_style(label, "width: fit-children;");
        changed |= tree.set_literal(label, &text(a, localize).replace(['\r', '\n'], " "));
    }
    changed
}

/// A hint (`None` hides it) into the panel under `root`; whether anything changed.
pub fn apply_hint(tree: &mut Tree, root: usize, hint: Option<&Alert>, localize: &dyn Fn(&str) -> Option<String>) -> bool {
    let mut changed = tree.set_class(root, "low-priority", true);
    changed |= tree.set_class(root, "hud-hint--visible", hint.is_some());
    if let (Some(label), Some(h)) = (tree.find(root, "JsHintLabel"), hint) {
        // An HTML label (`html="true"`): its line breaks are spaces, as HTML's are.
        changed |= tree.set_literal(label, &text(h, localize).replace('\r', "").replace('\n', " "));
    }
    changed
}

/// CS2's text for a message's token (`#Cstrike_TitlesTXT_…`, `%s1`… its arguments, theirs too
/// where CS2 has them), else the original's — also when CS2's asks for more arguments than the
/// message has.
fn text(a: &Alert, localize: &dyn Fn(&str) -> Option<String>) -> String {
    let cs2 = |token: &str| localize(&format!("Cstrike_TitlesTXT_{token}"));
    match cs2(&a.token) {
        Some(mut t) => {
            for (n, (raw, original)) in a.args.iter().enumerate() {
                let arg = raw.strip_prefix('#').and_then(cs2).unwrap_or_else(|| original.clone());
                t = t.replace(&format!("%s{}", n + 1), &arg);
            }
            if (1..=4).any(|n| t.contains(&format!("%s{n}"))) {
                return a.text.clone();
            }
            t.chars().filter(|&c| c == '\n' || !c.is_control()).collect()
        }
        None => a.text.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cs2_text_takes_the_arguments_or_gives_way_to_the_original() {
        let localize = |token: &str| (token == "Cstrike_TitlesTXT_Bomb_Planted").then(|| "Bomb planted. %s1 s until it explodes.".to_owned());
        let planted = |args: Vec<(String, String)>| Alert { token: "Bomb_Planted".into(), args, text: "The bomb has been planted!".into() };
        assert_eq!(text(&planted(vec![("45".into(), "45".into())]), &localize), "Bomb planted. 45 s until it explodes.");
        assert_eq!(text(&planted(vec![]), &localize), "The bomb has been planted!", "no argument for %s1");
    }
}
