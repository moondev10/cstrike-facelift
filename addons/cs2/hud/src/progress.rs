//! CS2's progress bar (`CSGOHudProgressBar`, `hudprogressbar.vxml`): planting or defusing the
//! bomb, its icon, title and time left; the sides and circle animated over the whole time. And
//! its damage indicator (`CSGOHudDamageIndicator`): the arcs towards where damage came from.

use cs2_panorama::tree::Tree;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Plant,
    Defuse,
    DefuseNoKit,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Progress {
    pub elapsed: f32,
    pub total: f32,
    pub kind: Kind,
}

/// `progress` into the panel under `root` (`None` hides it); whether anything changed.
pub fn apply(tree: &mut Tree, root: usize, progress: Option<&Progress>, localize: &dyn Fn(&str) -> Option<String>) -> bool {
    let mut changed = tree.set_class(root, "hud-progress-bar--visible", progress.is_some());
    // The animated parts run over the whole time from the start (`progress-animation`).
    let animated: Vec<usize> = (0..tree.panels.len()).filter(|&i| is_under(tree, i, root) && tree.attr(i, "progress-animation").is_some()).collect();
    for i in animated {
        let style = match (progress, tree.attr(i, "progress-animation")) {
            (Some(p), Some(name)) => format!("animation-name: {name}; animation-duration: {}s;", p.total),
            _ => String::new(),
        };
        changed |= tree.set_style(i, &style);
    }
    let Some(p) = progress else { return changed };
    changed |= tree.set_class(root, "hud-progress-bar__defuse", p.kind == Kind::Defuse);
    changed |= tree.set_class(root, "hud-progress-bar__defuse-nokit", p.kind == Kind::DefuseNoKit);
    let (icon, title) = match p.kind {
        Kind::Plant => ("c4", "Cstrike_TitlesTXT_Planting_Bomb"),
        Kind::Defuse => ("defuser", "Cstrike_TitlesTXT_Defusing_Bomb_With_Defuse_Kit"),
        Kind::DefuseNoKit => ("defuser", "Cstrike_TitlesTXT_Defusing_Bomb_Without_Defuse_Kit"),
    };
    if let Some(i) = tree.find(root, "ActionIcon") {
        changed |= tree.set_src(i, Some(&format!("panorama/images/icons/equipment/{icon}.vsvg")));
    }
    if let Some(i) = tree.find(root, "ActionLabel") {
        let text: String = localize(title).unwrap_or_default().chars().filter(|c| !c.is_control()).collect();
        changed |= tree.set_literal(i, text.trim());
    }
    let left = (p.total - p.elapsed).max(0.0);
    changed |= tree.set_panel_var(root, "duration", (left as u32).to_string());
    changed |= tree.set_panel_var(root, "milliseconds", format!("{:02}", ((left.fract()) * 100.0) as u32));
    changed
}

/// The damage arcs' strength (front, right, back, left; 0 none) into the indicator under `root`.
pub fn apply_damage(tree: &mut Tree, root: usize, pain: [f32; 4]) -> bool {
    let mut changed = false;
    if let Some(d) = tree.find(root, "Damage") {
        changed |= tree.set_class(d, "Damage--Hidden", pain.iter().all(|&v| v <= 0.0));
    }
    for (id, v) in ["DamageTop", "DamageRight", "DamageBottom", "DamageLeft"].into_iter().zip(pain) {
        if let Some(i) = tree.find(root, id) {
            changed |= tree.set_style(i, &format!("opacity: {:.2};", v.clamp(0.0, 1.0)));
        }
    }
    changed
}

fn is_under(tree: &Tree, i: usize, above: usize) -> bool {
    let mut at = Some(i);
    while let Some(p) = at {
        if p == above {
            return true;
        }
        at = tree.panels[p].parent;
    }
    false
}
