//! The settings of the finish and the item picked, between the loadout menu's inventory bar and
//! its tiles (not CS2's own, whose items come with theirs): the finish's wear, its pattern, the
//! item's StatTrak™ counter and its name tag, a block each, its caption over its controls. A wear
//! is slid to over the exteriors' shares of the finish's range, typed, or picked by its exterior;
//! the wheel over the wear or the pattern moves it a step.

use super::*;

/// An exterior: CS2's name for a range of wear.
struct Exterior {
    /// The least wear it is of.
    from: f32,
    /// CS2's name for it, and the players' short one.
    name: &'static str,
    short: &'static str,
    /// Its colour on the wear's scale.
    color: &'static str,
}

const EXTERIORS: [Exterior; 5] = [
    Exterior { from: 0.0, name: "#SFUI_InvTooltip_Wear_Amount_0", short: "FN", color: "#58b368" },
    Exterior { from: 0.07, name: "#SFUI_InvTooltip_Wear_Amount_1", short: "MW", color: "#a3bf4b" },
    Exterior { from: 0.15, name: "#SFUI_InvTooltip_Wear_Amount_2", short: "FT", color: "#e3b94a" },
    Exterior { from: 0.38, name: "#SFUI_InvTooltip_Wear_Amount_3", short: "WW", color: "#dd8a3e" },
    Exterior { from: 0.45, name: "#SFUI_InvTooltip_Wear_Amount_4", short: "BS", color: "#cf5349" },
];

/// The last of a finish's patterns.
const LAST_PATTERN: u32 = 1000;

/// How far a wheel notch moves the wear.
const WEAR_STEP: f32 = 0.01;

/// The strip's look. (The world shows through the menu: the inventory's head is dark over it.)
pub(super) const CSS: &str = "
#InvHead { flow-children: down; width: 100%; background-color: #0d1015e6; }
#SkinBar { flow-children: right; height: 64px; margin: 0px 48px 8px 48px; width: fill-parent-flow( 1 ); }
#SkinBar Label { vertical-align: center; color: #ffffffb0; font-size: 16px; }
#InvHead TextEntry { background-color: #00000066; border: 1px solid #ffffff40; }
#InvHead TextEntry:hover { border: 1px solid #ffffff80; }
#InvHead TextEntry:focus { border: 1px solid #ffffff; }
#InvHead TextEntry #PlaceholderText { color: #ffffff60; }
#SkinBar TextEntry { height: 32px; padding: 4px 8px 4px 8px; }
.cs2menu-setting { flow-children: down; margin-right: 28px; }
.cs2menu-setting__head { flow-children: right; height: 28px; }
.cs2menu-setting__body { flow-children: right; height: 36px; }
#InvHead .cs2menu-button { height: 32px; vertical-align: center; margin-left: 6px; padding: 0px 12px; background-color: #ffffff1c; border-radius: 2px; }
#InvHead .cs2menu-button:hover { background-color: #ffffff40; }
#InvHead .cs2menu-button:active { background-color: #ffffff12; }
#InvHead .cs2menu-button Label { vertical-align: center; color: #ffffff; font-size: 15px; }
#InvHead .cs2menu-button Image { width: 14px; height: 14px; vertical-align: center; }
#WearBox { width: 488px; }
#WearBox .cs2menu-setting__head, #WearBox .cs2menu-setting__body { width: 100%; }
#SkinBar #WearName { color: #ffffff; margin-left: 10px; width: fill-parent-flow( 1 ); text-overflow: ellipsis; white-space: nowrap; }
#WearTrack { width: fill-parent-flow( 1 ); height: 30px; vertical-align: center; margin-right: 12px; }
#WearSlider { width: 100%; height: 22px; vertical-align: top; }
#WearScale { flow-children: right; width: 100%; height: 4px; vertical-align: bottom; }
#WearScale Panel { height: 100%; }
#WearValue { width: 76px; }
#SkinBar .cs2menu-exterior { width: 36px; height: 22px; vertical-align: center; margin-left: 4px; background-color: #ffffff1c; border-radius: 2px; tooltip-position: top; }
#SkinBar .cs2menu-exterior:hover { background-color: #ffffff40; }
#SkinBar .cs2menu-exterior:disabled { opacity: 0.25; }
#SkinBar .cs2menu-exterior Label { color: #ffffff; font-size: 13px; font-weight: bold; horizontal-align: center; }
#SkinBar .cs2menu-exterior.cs2menu-current { background-color: #ffffff; }
#SkinBar .cs2menu-exterior.cs2menu-current Label { color: #14171c; }
#SkinBar #SeedValue { width: 64px; margin-left: 6px; }
#SkinBar #SeedLess { margin-left: 0px; }
#WearTrack, #SeedValue, #TagRemove { tooltip-position: bottom; }
#StatTrak { height: 28px; vertical-align: center; }
#TagBox { margin-right: 0px; }
#TagName { width: 200px; }
#InvSearchClear { width: 28px; height: 28px; vertical-align: center; margin-left: 6px; border-radius: 2px; }
#InvSearchClear:hover { background-color: #ffffff30; }
#InvSearchClear Image { width: 14px; height: 14px; align: center center; }
";

/// The strip's panels: its blocks and their controls.
#[derive(Debug, Clone, Copy)]
pub(super) struct SkinBar {
    root: usize,
    wear: usize,
    wear_slider: usize,
    wear_value: usize,
    wear_name: usize,
    /// The exteriors' buttons, and their shares of the scale.
    exteriors: [usize; EXTERIORS.len()],
    shares: [usize; EXTERIORS.len()],
    pattern: usize,
    seed_value: usize,
    /// The pattern before, the one after, any one.
    seed_less: usize,
    seed_more: usize,
    seed_random: usize,
    /// The StatTrak™ switch, its kills, and the button back to zero, which asks once more before
    /// it does (`asked_reset`).
    stat_trak: usize,
    switch: usize,
    kills: usize,
    pub reset: usize,
    pub asked_reset: bool,
    tag: usize,
    tag_name: usize,
    tag_remove: usize,
}

impl SkinBar {
    /// The strip's panels in `tree`.
    pub(super) fn find(tree: &cs2_panorama::tree::Tree) -> SkinBar {
        let find = |id: &str| tree.find(0, id).unwrap_or(0);
        SkinBar {
            root: find("SkinBar"),
            wear: find("WearBox"),
            wear_slider: find("WearSlider"),
            wear_value: find("WearValue"),
            wear_name: find("WearName"),
            exteriors: std::array::from_fn(|k| find(&format!("WearExterior{k}"))),
            shares: std::array::from_fn(|k| find(&format!("WearShare{k}"))),
            pattern: find("SeedBox"),
            seed_value: find("SeedValue"),
            seed_less: find("SeedLess"),
            seed_more: find("SeedMore"),
            seed_random: find("SeedRandom"),
            stat_trak: find("StatTrakBox"),
            switch: find("StatTrak"),
            kills: find("StatTrakKills"),
            reset: find("StatTrakReset"),
            asked_reset: false,
            tag: find("TagBox"),
            tag_name: find("TagName"),
            tag_remove: find("TagRemove"),
        }
    }

    /// The entries whose text is taken when typing in them ends.
    pub(super) fn entries(&self) -> [usize; 3] {
        [self.wear_value, self.seed_value, self.tag_name]
    }

    /// Those of a number.
    pub(super) fn numbers(&self) -> [usize; 2] {
        [self.wear_value, self.seed_value]
    }
}

/// A button of the inventory's head, saying `text`.
pub(super) fn button(id: &str, text: &str) -> Node {
    kids(node("Button", id, "cs2menu-button"), vec![attr(node("Label", "", ""), "text", text)])
}

/// The strip's layout.
pub(super) fn skin_bar_node() -> Node {
    let caption = |token: &str| attr(node("Label", "", ""), "text", token);
    let head = |children: Vec<Node>| kids(node("Panel", "", "cs2menu-setting__head"), children);
    let body = |children: Vec<Node>| kids(node("Panel", "", "cs2menu-setting__body"), children);
    let block = |id: &str, h: Vec<Node>, b: Vec<Node>| kids(node("Panel", id, "cs2menu-setting"), vec![head(h), body(b)]);
    let number = |id: &str, letters: &str| attr(attr(attr(node("TextEntry", id, ""), "maxchars", letters), "textmode", "numeric"), "placeholder", "0");
    let exteriors = EXTERIORS.iter().enumerate().map(|(k, e)| {
        let id = format!("WearExterior{k}");
        let look = attr(node("Button", &id, "cs2menu-exterior"), "style", &format!("border-bottom: 3px solid {};", e.color));
        kids(tip(look, &id, e.name), vec![attr(node("Label", "", ""), "text", e.short)])
    });
    let wear_head = [caption("#Workshop_Preview_Wear"), node("Label", "WearName", "")].into_iter().chain(exteriors).collect();
    let shares = (0..EXTERIORS.len()).map(|k| node("Panel", &format!("WearShare{k}"), "")).collect();
    let track = kids(
        tip(node("Panel", "WearTrack", ""), "WearTrack", WHEEL_TIP),
        vec![node("Slider", "WearSlider", "HorizontalSlider"), kids(attr(node("Panel", "WearScale", ""), "hittest", "false"), shares)],
    );
    let icon = attr(attr(attr(node("Image", "", ""), "src", "panorama/images/icons/ui/cancel.vsvg"), "texturewidth", "20"), "textureheight", "20");
    kids(
        node("Panel", "SkinBar", ""),
        vec![
            block("WearBox", wear_head, vec![track, number("WearValue", "6")]),
            block(
                "SeedBox",
                vec![caption("#Workshop_Preview_Pattern")],
                vec![button("SeedLess", "−"), tip(number("SeedValue", "4"), "SeedValue", WHEEL_TIP), button("SeedMore", "+"), button("SeedRandom", "#CS2Port_Loadout_AnyPattern")],
            ),
            block("StatTrakBox", vec![node("Label", "StatTrakKills", "")], vec![attr(node("ToggleButton", "StatTrak", TOGGLE), "text", "#KillEaterRank0"), button("StatTrakReset", "")]),
            block(
                "TagBox",
                vec![caption("#CSGO_Tool_Name_Tag")],
                vec![
                    attr(attr(node("TextEntry", "TagName", ""), "maxchars", &loadout::NAME_TAG_CHARS.to_string()), "placeholder", "#nameable_textentry_placeholder"),
                    kids(tip(node("Button", "TagRemove", "cs2menu-button"), "TagRemove", "#SFUI_InvUse_Reset_nameable"), vec![icon]),
                ],
            ),
        ],
    )
}

/// The tooltip of what the wheel moves.
const WHEEL_TIP: &str = "#CS2Port_Loadout_Wheel";

/// `n` (its id `id`) with the tooltip `token`.
fn tip(n: Node, id: &str, token: &str) -> Node {
    attr(n, "onmouseover", &format!("UiToolkitAPI.ShowTextTooltip( '{id}', '{token}' );"))
}

/// The exterior of `wear`.
fn exterior(wear: f32) -> usize {
    EXTERIORS.iter().rposition(|e| wear >= e.from).unwrap_or(0)
}

/// CS2's wear name's token (`#SFUI_InvTooltip_Wear_Amount_0`: Factory New).
pub(super) fn wear_name(wear: f32) -> &'static str {
    EXTERIORS[exterior(wear)].name
}

/// The wears of exterior `k` that a finish of `range` has: the least, and where the next exterior
/// or the finish's end is.
fn of_exterior(k: usize, (least, greatest): (f32, f32)) -> Option<(f32, f32)> {
    let from = EXTERIORS[k].from.max(least);
    let to = EXTERIORS.get(k + 1).map_or(greatest, |next| next.from.min(greatest));
    (from <= greatest && exterior(from) == k).then_some((from, to))
}

/// How much of a finish's `range` is each exterior's, in percent.
fn shares(range: (f32, f32)) -> [f32; EXTERIORS.len()] {
    let whole = range.1 - range.0;
    std::array::from_fn(|k| match of_exterior(k, range) {
        Some((from, to)) if whole > 0.0 => (to - from) / whole * 100.0,
        Some(_) => 100.0,
        None => 0.0,
    })
}

/// `wear` as the strip writes it, to a thousandth, held in the finish's range.
fn written(wear: f32, (least, greatest): (f32, f32)) -> f32 {
    ((wear * 1000.0).round() / 1000.0).clamp(least, greatest)
}

/// The pattern `by` on from `seed`, the first after the last.
fn pattern(seed: u32, by: i64) -> u32 {
    (i64::from(seed) + by).rem_euclid(i64::from(LAST_PATTERN) + 1) as u32
}

impl MenuView {
    /// The slot's finish's least and greatest wear.
    fn wear_range(&self) -> (f32, f32) {
        let skin = self.item().and_then(|i| self.loadout.teams[self.team].skins.get(&i));
        skin.and_then(|s| self.catalog.kit(&s.paint)).map_or((0.0, 1.0), |k| (k.wear_min, k.wear_max.max(k.wear_min)))
    }

    /// The wear at slider value `v`.
    fn wear_of(&self, v: f32) -> f32 {
        let (least, greatest) = self.wear_range();
        written(least + (greatest - least) * v, (least, greatest))
    }

    /// Changes the slot's skin.
    fn edit_skin(&mut self, f: impl FnOnce(&mut Skin)) {
        if let Some(item) = self.item()
            && let Some(s) = self.loadout.teams[self.team].skins.get_mut(&item)
        {
            f(s);
        }
    }

    /// Event `e` when it is the strip's: what it changed in the loadout is there, the rest given
    /// back. (`asked`: the button back to zero was pressed just before.)
    pub(super) fn skin_event(&mut self, e: Event, asked: bool) -> Option<Vec<Change>> {
        let bar = self.skin;
        let typed = |view: &MenuView, p: usize| view.doc.tree.panels[p].text.as_deref().unwrap_or_default().trim().to_owned();
        match e {
            Event::Slid(p, v) if p == bar.wear_slider => {
                let wear = self.wear_of(v);
                self.show_wear(wear);
            }
            Event::SlideEnded(p, v) if p == bar.wear_slider => {
                let wear = self.wear_of(v);
                self.edit_skin(|s| s.wear = wear);
            }
            Event::Submitted(p) if p == bar.wear_value => {
                if let Ok(wear) = typed(self, p).parse::<f32>() {
                    let (least, greatest) = self.wear_range();
                    self.edit_skin(|s| s.wear = wear.clamp(least, greatest));
                }
            }
            Event::Submitted(p) if p == bar.seed_value => {
                if let Ok(seed) = typed(self, p).parse::<u32>() {
                    self.edit_skin(|s| s.seed = seed.min(LAST_PATTERN));
                }
            }
            Event::Submitted(p) if p == bar.tag_name => {
                if let Some(item) = self.item() {
                    let tag = loadout::name_tag(&typed(self, p));
                    let tags = &mut self.loadout.teams[self.team].name_tags;
                    match tag {
                        Some(tag) => tags.insert(item, tag),
                        None => tags.remove(&item),
                    };
                }
            }
            Event::Toggled(p, on) if p == bar.switch => {
                if let Some(item) = self.item() {
                    let counted = &mut self.loadout.teams[self.team].stat_trak;
                    if on { counted.insert(item) } else { counted.remove(&item) };
                }
            }
            Event::Activated(p) if p == bar.seed_less => self.edit_skin(|s| s.seed = pattern(s.seed, -1)),
            Event::Activated(p) if p == bar.seed_more => self.edit_skin(|s| s.seed = pattern(s.seed, 1)),
            Event::Activated(p) if p == bar.seed_random => {
                // (The clock's last digits: a press falls on any of them.)
                let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() / 100);
                self.edit_skin(|s| s.seed = at % (LAST_PATTERN + 1));
            }
            Event::Activated(p) if p == bar.reset => {
                if let Some(item) = self.item().filter(|_| asked) {
                    let finish = self.loadout.teams[self.team].skins.get(&item).map(|s| s.paint.clone());
                    return Some(vec![Change::ResetCount(item, finish)]);
                }
            }
            Event::Activated(p) if p == bar.tag_remove => {
                if let Some(item) = self.item() {
                    self.loadout.teams[self.team].name_tags.remove(&item);
                }
            }
            Event::Activated(p) => {
                let k = bar.exteriors.iter().position(|&b| b == p)?;
                if let Some((least, _)) = of_exterior(k, self.wear_range()) {
                    self.edit_skin(|s| s.wear = least);
                }
            }
            _ => return None,
        }
        Some(Vec::new())
    }

    /// The wheel turned `notches` (up positive) over the strip: the wear or the pattern under the
    /// pointer moved a step, worn and not saved yet; `None` elsewhere.
    pub(super) fn wheel_skin(&mut self, notches: f32) -> Option<Vec<Change>> {
        let over = |p: usize| self.ui.hovered().contains(&p);
        let (wear, seed) = (over(self.skin.wear), over(self.skin.pattern));
        if notches == 0.0 || !wear && !seed {
            return None;
        }
        let range = self.wear_range();
        let mut moved = false;
        self.edit_skin(|s| {
            let was = s.clone();
            if wear {
                s.wear = written(s.wear + WEAR_STEP.copysign(notches), range);
            } else {
                s.seed = pattern(s.seed, if notches > 0.0 { 1 } else { -1 });
            }
            moved = *s != was;
        });
        if !moved {
            return Some(Vec::new());
        }
        self.fill_skin_bar();
        Some(vec![Change::Preview(Box::new(self.loadout.clone()))])
    }

    /// The strip as the item picked has it; out where no finishes are.
    pub(super) fn fill_skin_bar(&mut self) {
        let bar = self.skin;
        let item = self.item().filter(|_| self.mode == Mode::Finish);
        set_hidden(&mut self.doc, bar.root, item.is_none());
        let Some(item) = item else { return };
        let catalog = Arc::clone(&self.catalog);
        let worn = &self.loadout.teams[self.team];
        let (skin, on, tag) = (worn.skins.get(&item).cloned(), worn.stat_trak.contains(&item), worn.name_tags.get(&item).cloned());
        set_hidden(&mut self.doc, bar.wear, skin.is_none());
        set_hidden(&mut self.doc, bar.pattern, skin.is_none());
        if let Some(s) = &skin {
            let range = self.wear_range();
            for (k, share) in shares(range).into_iter().enumerate() {
                self.set_enabled(bar.exteriors[k], of_exterior(k, range).is_some());
                set_style(&mut self.doc, bar.shares[k], &format!("width: {share}%; background-color: {};", EXTERIORS[k].color));
            }
            let whole = range.1 - range.0;
            self.set_slider(bar.wear_slider, if whole > 0.0 { (s.wear - range.0) / whole } else { 0.0 });
            self.show_wear(s.wear);
            self.set_number(bar.seed_value, &s.seed.to_string());
        }
        set_hidden(&mut self.doc, bar.stat_trak, !has_stat_trak(&item));
        cs2_panorama::ui::set_selected(&mut self.doc, bar.switch, on);
        let kills = self.counts.of(&item, skin.as_ref().map(|s| s.paint.as_str()));
        set_hidden(&mut self.doc, bar.kills, !on);
        set_text(&mut self.doc, bar.kills, &catalog.text("#CS2Port_Loadout_Kills").replace("%s1", &kills.to_string()));
        set_hidden(&mut self.doc, bar.reset, !on || kills == 0);
        if let Some(&label) = self.doc.tree.panels[bar.reset].children.first() {
            set_token(&mut self.doc, label, if bar.asked_reset { "#CS2Port_Loadout_ResetKillsSure" } else { "#CS2Port_Loadout_ResetKills" });
        }
        set_hidden(&mut self.doc, bar.tag, self.slot == Slot::Gloves);
        if self.ui.focus() != Some(bar.tag_name) {
            set_entry(&mut self.doc, bar.tag_name, tag.as_deref().unwrap_or_default());
        }
        set_hidden(&mut self.doc, bar.tag_remove, tag.is_none());
    }

    /// `wear` written, and its exterior told (as the slider passes it too).
    fn show_wear(&mut self, wear: f32) {
        let bar = self.skin;
        set_token(&mut self.doc, bar.wear_name, wear_name(wear));
        self.set_number(bar.wear_value, &format!("{wear:.3}"));
        for (k, &button) in bar.exteriors.iter().enumerate() {
            self.set_class(button, "cs2menu-current", k == exterior(wear));
        }
    }

    /// Number entry `e` at `text`; one being typed in keeps what is typed, over the old number.
    fn set_number(&mut self, e: usize, text: &str) {
        if let Some(under) = self.doc.tree.find(e, "PlaceholderText") {
            set_text(&mut self.doc, under, text);
        }
        if self.ui.focus() != Some(e) {
            set_entry(&mut self.doc, e, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wear_names_follow_cs2s_ranges() {
        let names: Vec<&str> = [0.0, 0.069, 0.07, 0.15, 0.38, 0.45, 1.0].map(wear_name).to_vec();
        let n = |k: usize| format!("#SFUI_InvTooltip_Wear_Amount_{k}");
        assert_eq!(names, [n(0), n(0), n(1), n(2), n(3), n(4), n(4)], "each range from its lower bound");
    }

    #[test]
    fn an_exteriors_button_gives_the_least_wear_of_it_the_finish_has() {
        let least = |range: (f32, f32)| (0..EXTERIORS.len()).map(|k| of_exterior(k, range).map(|(from, _)| from)).collect::<Vec<_>>();
        assert_eq!(least((0.0, 1.0)), [Some(0.0), Some(0.07), Some(0.15), Some(0.38), Some(0.45)]);
        assert_eq!(least((0.0, 0.08)), [Some(0.0), Some(0.07), None, None, None], "a Doppler's");
        assert_eq!(least((0.06, 0.8)), [Some(0.06), Some(0.07), Some(0.15), Some(0.38), Some(0.45)]);
        assert_eq!(least((0.1, 0.4)), [None, Some(0.1), Some(0.15), Some(0.38), None]);
        assert_eq!(least((0.2, 0.2)), [None, None, Some(0.2), None, None], "of one wear only");
        for (k, wear) in least((0.1, 0.4)).into_iter().enumerate().filter_map(|(k, wear)| Some((k, wear?))) {
            assert_eq!(exterior(wear), k);
        }
    }

    #[test]
    fn the_scale_under_the_slider_is_the_whole_of_the_finishs_range() {
        let near = |a: [f32; 5], b: [f32; 5]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
        assert!(near(shares((0.0, 1.0)), [7.0, 8.0, 23.0, 7.0, 55.0]));
        assert!(near(shares((0.0, 0.08)), [87.5, 12.5, 0.0, 0.0, 0.0]));
        assert!(near(shares((0.2, 0.2)), [0.0, 0.0, 100.0, 0.0, 0.0]));
        assert!([(0.06, 0.8), (0.1, 0.4), (0.0, 0.07)].iter().all(|&r| (shares(r).iter().sum::<f32>() - 100.0).abs() < 1e-3));
    }

    #[test]
    fn a_wear_slid_to_is_the_one_written_beside_it() {
        // 0.0697 reads 0.070: Minimal Wear, not a Factory New shown so.
        let wear = written(0.0697, (0.0, 1.0));
        assert_eq!((format!("{wear:.3}").as_str(), exterior(wear)), ("0.070", 1));
        assert_eq!([written(0.0804, (0.0, 0.08)), written(-0.01, (0.0, 1.0))], [0.08, 0.0]);
        assert_eq!(written(0.0, (0.0004, 1.0)), 0.0004, "the finish's own least, however fine");
    }

    #[test]
    fn the_patterns_go_round() {
        assert_eq!([pattern(0, 1), pattern(661, -1), pattern(0, -1), pattern(LAST_PATTERN, 1)], [1, 660, LAST_PATTERN, 0]);
    }
}
