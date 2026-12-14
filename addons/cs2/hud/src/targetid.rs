//! CS2's target ID (`CSGOHudReticle`'s `#TargetID`, `hudreticle.vxml`): the line under the
//! crosshair naming what is aimed at, here the status bar's player ID line as the server made it
//! (its own words and the original's colour), faded out with `targetid--hidden` when there is
//! none, its last text kept while it fades.

use cs2_panorama::style::Color;
use cs2_panorama::tree::Tree;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TargetId {
    /// The line and its colour.
    pub line: Option<(String, Color)>,
}

/// The target ID's label.
pub struct TargetIdView {
    label: usize,
}

impl TargetIdView {
    /// The label under `root` (the `CSGOHudReticle` panel); `None` when the layout lacks it.
    pub fn new(tree: &mut Tree, root: usize) -> Option<TargetIdView> {
        let label = tree.find(root, "TargetID")?;
        tree.set_class(label, "targetid--hidden", true);
        Some(TargetIdView { label })
    }

    /// `state` into the label; whether anything changed.
    pub fn apply(&mut self, tree: &mut Tree, state: &TargetId) -> bool {
        let mut changed = tree.set_class(self.label, "targetid--hidden", state.line.is_none());
        if let Some(line) = &state.line {
            changed |= tree.set_runs(self.label, vec![line.clone()]);
        }
        changed
    }
}
