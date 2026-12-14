//! CS2's round end panel (`CSGOHudWinPanel`, `hudwinpanel.vxml`): who won the round, in the
//! winners' colour or the losing side's red, shown with `winpanel-basic-round-result-visible`.
//! The MVP and fun facts are left out (the original has neither).

use crate::controllers::Team;
use cs2_panorama::tree::Tree;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Win {
    /// `None` for a draw.
    pub winner: Option<Team>,
    /// The local player's team lost.
    pub lost: bool,
}

/// `win` into the panel under `root` (`None` hides it); whether anything changed.
pub fn apply(tree: &mut Tree, root: usize, win: Option<&Win>, localize: &dyn Fn(&str) -> Option<String>) -> bool {
    let mut changed = tree.set_class(root, "winpanel-basic-round-result-visible", win.is_some());
    if let Some(i) = tree.find(root, "Surrender") {
        changed |= tree.set_hidden(i, true);
    }
    let Some(w) = win else { return changed };
    changed |= tree.set_class(root, "WinPanelRoot--Win--CT", w.winner == Some(Team::Ct));
    changed |= tree.set_class(root, "WinPanelRoot--Win--T", w.winner == Some(Team::Terrorist));
    changed |= tree.set_class(root, "WinPanelRoot--Lost", w.lost);
    let token = match w.winner {
        Some(Team::Ct) => "winpanel_ct_win",
        Some(Team::Terrorist) => "winpanel_t_win",
        _ => "winpanel_draw",
    };
    changed |= tree.set_panel_var(root, "winpanel-title", localize(token).unwrap_or_default());
    changed
}
