//! CS2's kill feed (`CSGOHudDeathNotice`, `huddeathnotice.vxml`) as its panel code fills it: a
//! `DeathNotice` snippet per kill under `#VisibleNotices`, newest last, with the attacker and the
//! victim in their teams' colours (`DeathNoticeCTColor`, `DeathNoticeTColor`; a bot after CS2's
//! `[BOT]` clan tag), the weapon's icon, the headshot or suicide icon, the local player's kills
//! outlined (`DeathNotice_Killer`) and deaths in red (`DeathNotice_Victim`). As
//! `CCSGO_HudDeathNotice` keeps them: fifteen panels wait `Available` (unseen); a kill takes the
//! first (fading in as the class goes), one past its life fades out (`FadeOut`) and goes, the
//! ones under it sliding up (`.DeathNotice`'s `position` transition), a fresh `Available` panel
//! taking its place at the end.

use crate::controllers::Team;
use cs2_panorama::tree::Tree;

/// How long a notice shows (`DeathNoticeLifetime`), longer for the local player's kills and
/// deaths (`DeathNoticeLocalPlayerLifetimeMod`), then fades (`DeathNoticeFadeOutTime`):
/// `huddeathnotice.css`'s values, in seconds.
pub const LIFETIME: f32 = 5.0;
pub const LOCAL_LIFETIME_MOD: f32 = 1.5;
pub const FADE_OUT: f32 = 1.0;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DeathNotices {
    /// Oldest first.
    pub notices: Vec<Notice>,
}

/// The panels `CCSGO_HudDeathNotice` keeps waiting (its tick tops them up to fifteen).
const POOL: usize = 15;

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// The kill's own number: its panel stays its own while it shows.
    pub id: u64,
    /// Who killed: on a suicide (none killed, or oneself) the victim's name in the killer's
    /// team colour (none for the world), as CS2 fills it.
    pub attacker: Option<Who>,
    pub victim: Who,
    /// The weapon's icon (`panorama/images/icons/equipment/ak47.vsvg`).
    pub weapon: Option<String>,
    pub headshot: bool,
    pub suicide: bool,
    /// The local player killed, or died.
    pub local_killer: bool,
    pub local_victim: bool,
    /// Past its life: fading out.
    pub fading: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Who {
    pub name: String,
    pub team: Option<Team>,
    pub bot: bool,
}

/// The notices' panels, in their order under the list.
pub struct DeathNoticeView {
    list: usize,
    rows: Vec<Row>,
}

struct Row {
    panel: usize,
    /// The notice it shows; none while `Available`.
    id: Option<u64>,
    attacker: Option<usize>,
    victim: Option<usize>,
    weapon: Option<usize>,
}

impl DeathNoticeView {
    /// The view of `CSGOHudDeathNotice` panel `root`, its waiting panels made; `None` when its
    /// layout lacks the list.
    pub fn new(tree: &mut Tree, root: usize) -> Option<DeathNoticeView> {
        let mut view = DeathNoticeView { list: tree.find(root, "VisibleNotices")?, rows: Vec::new() };
        for _ in 0..POOL {
            let row = view.add(tree)?;
            tree.set_class(row.panel, "Available", true);
            view.rows.push(row);
        }
        Some(view)
    }

    /// A notice's panel at the end of the list.
    fn add(&self, tree: &mut Tree) -> Option<Row> {
        let panel = tree.create(self.list, "Panel", None, &[], "");
        if !tree.load_snippet(panel, "DeathNotice") {
            return None;
        }
        Some(Row { panel, id: None, attacker: tree.find(panel, "Attacker"), victim: tree.find(panel, "Victim"), weapon: tree.find(panel, "Weapon") })
    }

    /// `feed` into the panels, a bot's name tagged with `localize`'s clan tag; whether anything
    /// changed.
    pub fn apply(&mut self, tree: &mut Tree, feed: &DeathNotices, localize: &dyn Fn(&str) -> Option<String>) -> bool {
        let mut changed = false;
        // A notice gone: its panel waits again at the end (CS2 deletes it and makes another).
        let mut k = 0;
        while k < self.rows.len() {
            match self.rows[k].id {
                Some(id) if !feed.notices.iter().any(|n| n.id == id) => {
                    let mut row = self.rows.remove(k);
                    let last = self.rows.last().map(|r| r.panel);
                    tree.reparent(row.panel, self.list, last);
                    tree.set_class(row.panel, "Available", true);
                    row.id = None;
                    self.rows.push(row);
                    changed = true;
                }
                _ => k += 1,
            }
        }
        // A new one takes the first waiting panel, or one made when none waits.
        for n in &feed.notices {
            if self.rows.iter().any(|r| r.id == Some(n.id)) {
                continue;
            }
            let k = match self.rows.iter().position(|r| r.id.is_none()) {
                Some(k) => k,
                None => {
                    let Some(row) = self.add(tree) else { return changed };
                    self.rows.push(row);
                    self.rows.len() - 1
                }
            };
            self.rows[k].id = Some(n.id);
            changed = true;
        }
        let tag = localize("SFUI_scoreboard_lbl_bot");
        for row in &self.rows {
            let Some(n) = row.id.and_then(|id| feed.notices.iter().find(|n| n.id == id)) else { continue };
            for (class, on) in [
                ("Available", false),
                ("DeathNotice_Killer", n.local_killer),
                ("DeathNotice_Victim", n.local_victim && !n.local_killer),
                ("DeathNoticeHeadShot", n.headshot),
                ("DeathNoticeSuicide", n.suicide),
                ("FadeOut", n.fading),
            ] {
                changed |= tree.set_class(row.panel, class, on);
            }
            if let Some(label) = row.attacker {
                changed |= tree.set_hidden(label, n.attacker.is_none());
                if let Some(who) = &n.attacker {
                    changed |= name(tree, label, who, tag.as_deref());
                }
            }
            if let Some(label) = row.victim {
                changed |= name(tree, label, &n.victim, tag.as_deref());
            }
            if let Some(image) = row.weapon {
                changed |= tree.set_src(image, n.weapon.as_deref());
            }
        }
        changed
    }
}

/// `who`'s name into `label` in their team's colour, a bot's after `tag`.
fn name(tree: &mut Tree, label: usize, who: &Who, tag: Option<&str>) -> bool {
    let text = match tag.filter(|_| who.bot) {
        Some(tag) => format!("[{tag}] {}", who.name),
        None => who.name.clone(),
    };
    let mut changed = tree.set_literal(label, &text);
    changed |= tree.set_class(label, "DeathNoticeCTColor", who.team == Some(Team::Ct));
    changed |= tree.set_class(label, "DeathNoticeTColor", who.team == Some(Team::Terrorist));
    changed
}
