//! The scene of CS2's inspect popup (`inspect.ts`, its `MapItemPreviewPanel`, its
//! `MapPlayerPreviewPanel` for an agent): the item at the background map's place for it, seen
//! from its camera, a gun or a knife turned by the panel; gloves (`_InitGlovesScene`: `item7`,
//! `cam_gloves` at once) and an agent (`_InitCharScene`: `vanity_character5`,
//! `cam_char_inspect_wide`) stay as placed.
//!
//! The camera: the item's (`cam_<n>`, by the gun's own entry in `m_CameraSettingsPerWeapon`,
//! else by its loadout category; `cam_melee` for a knife), from its intro camera
//! (`cam_<n>_intro`) a quarter second in, over a second (`_TransitionCamera`), eased as the
//! map preview's camera manager eases a transition (client.dll `sub_18089FDA0`:
//! `(3 − 2t)·t²`).
//!
//! The wheel zooms a gun's or a knife's camera in by a degree of its field of view a notch, 20 at
//! most (`sub_180E49B30`, `sub_180E63E20`; `panzoom_enabled` with `mouse_rotate`); a drag with
//! the right or middle button pans it along its own left and up, 13.75 units a panel's width or
//! height, 5.5 at most each way (`sub_180E492C0`, its pan extents 5.5 [INFERENCE: which buttons
//! the press's `0x30` names]).
//!
//! The turn (client.dll `sub_180E5FA60`, `sub_180E46170`, `sub_180E492C0`): a drag across the
//! panel's width turns it a full turn — across about its yaw, up and down about its roll —
//! within `rotation_limit` of its place's angles; let go, it sways by itself, `auto_rotate`
//! degrees each way over `auto_rotate_period` seconds, its sway's clock eased back in over two
//! seconds after each drag.
//!
//! The action bar's views: a gun or a knife on an agent (`CharPreviewPanel`: made with the
//! popup, hidden, its camera moving with the item's; the main menu's agent, or the one chosen,
//! from its intro again), or looked at in first person (`StartWeaponLookat`: the arms holding it
//! at the item panel's camera, inspecting it). An inspected agent's camera goes close up or wide
//! over half a second from where it is (`ZoomCamera`), its weapon changes, its cheer or defeat
//! plays (`ApplyCheer`).

use std::f32::consts::PI;

use cs2_models::InspectItem;
use cs2_render::map::Map;
use glam::{EulerRot, Mat3, Mat4, Quat, Vec2, Vec3};

/// `m_CameraSettingsPerWeapon`'s cameras (`cam_<n>`) of the guns with their own.
const CAMERAS: &[(&str, &str)] = &[
    ("weapon_awp", "7"),
    ("weapon_aug", "3"),
    ("weapon_sg556", "4"),
    ("weapon_ssg08", "6"),
    ("weapon_ak47", "4"),
    ("weapon_m4a1_silencer", "6"),
    ("weapon_famas", "4"),
    ("weapon_g3sg1", "5"),
    ("weapon_galilar", "3"),
    ("weapon_m4a1", "4"),
    ("weapon_scar20", "5"),
    ("weapon_mp5sd", "3"),
    ("weapon_xm1014", "4"),
    ("weapon_m249", "6"),
    ("weapon_ump45", "3"),
    ("weapon_bizon", "3"),
    ("weapon_mag7", "3"),
    ("weapon_nova", "5"),
    ("weapon_sawedoff", "3"),
    ("weapon_negev", "5"),
    ("weapon_usp_silencer", "2"),
    ("weapon_elite", "2"),
    ("weapon_tec9", "2"),
    ("weapon_revolver", "2"),
    ("weapon_c4", "3"),
    ("weapon_taser", "0"),
];

/// The most zoom notches, the pan's reach each way and the drag over the panel giving it twice
/// and a half over.
const MAX_ZOOM: i32 = 20;
const PAN_REACH: f32 = 5.5;
const PAN_RATE: f32 = 2.5;

/// The intro camera's hold before the move to the item's camera, and the move's length.
const INTRO_HOLD: f64 = 0.25;
const MOVE: f64 = 1.0;

/// The field of view the item's panel takes while its weapon is looked at (client.dll
/// `sub_180E355B0`: 90 [INFERENCE: across a 4:3 view, as the game's]).
const LOOKAT_FOV: f32 = 90.0;

/// How a gun's and a knife's panel turns it (`_InitWeaponScene`, `_InitMeleeScene`): its
/// `rotation_limit`, `auto_rotate` (degrees: across, up and down) and `auto_rotate_period`
/// (seconds).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Spin {
    pub(crate) limit: Vec2,
    pub(crate) auto: Vec2,
    pub(crate) period: Vec2,
}

const SPIN: Spin = Spin { limit: Vec2::new(360.0, 90.0), auto: Vec2::new(35.0, 10.0), period: Vec2::new(15.0, 25.0) };

/// What a panel shows: an item of the loadout, or an agent — of team `team` (`agent`: an item
/// in place of the team's loadout agent) holding `weapon` (an engine view model) as team
/// `items`'s loadout paints it, playing `cheer` (an end-of-match celebration) or not.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Shown {
    Item(InspectItem),
    Agent { team: usize, agent: Option<String>, weapon: &'static str, items: usize, cheer: Option<String> },
}

/// Where a camera is: its place, the way it faces, its vertical field of view and depth of field.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pose {
    origin: Vec3,
    turn: Quat,
    fov: Option<f32>,
    lens: Option<cs2_render::dof::Lens>,
}

/// A camera's move (`TransitionToCamera`): from a camera of the map or from where the camera
/// was, when it starts (its panel's first frame after it is asked for), the hold before it and
/// its length (seconds).
#[derive(Debug, Clone, PartialEq)]
struct Move {
    from: From,
    start: Option<f64>,
    hold: f64,
    length: f64,
}

#[derive(Debug, Clone, PartialEq)]
enum From {
    Camera(String),
    Pose(Pose),
}

/// One of the popup's preview panels (`ItemPreviewPanel`, `CharPreviewPanel`): what it shows,
/// the map's place for it (the scene's `active_item_idx`: `item`, `item8` for a knife, `item7`
/// for gloves; `vanity_character5` for an agent), its camera (`cam_<name>`) and the move to it,
/// how the panel turns it (`None`: `mouse_rotate` off) and has turned it, its zoom notches and
/// pan (along the camera's left and up), and where its camera was last drawn.
struct Panel {
    shown: Shown,
    entity: &'static str,
    camera: String,
    to: Option<Move>,
    spin: Option<Spin>,
    turn: Turn,
    /// The scene's time it was last turned at.
    last: Option<f64>,
    zoom: i32,
    pan: Vec2,
    seen: Option<Pose>,
}

impl Panel {
    fn new(shown: Shown, entity: &'static str, camera: &str, intro: bool, spin: Option<Spin>) -> Panel {
        let camera = format!("cam_{camera}");
        let to = intro.then(|| Move { from: From::Camera(format!("{camera}_intro")), start: None, hold: INTRO_HOLD, length: MOVE });
        Panel { shown, entity, camera, to, spin, turn: Turn::default(), last: None, zoom: 0, pan: Vec2::ZERO, seen: None }
    }

    /// An agent's panel (`_InitCharScene`): `vanity_character5`, from `cam_char_inspect_wide`'s
    /// intro camera to it, not turned.
    fn agent(shown: Shown) -> Panel {
        Panel::new(shown, "vanity_character5", "char_inspect_wide", true, None)
    }

    /// Its camera at scene time `time` (its move's start, when not yet set, now).
    fn pose(&mut self, map: &Map, time: f64) -> Option<Pose> {
        let to = map.point(&self.camera)?;
        let target = Pose { origin: to.origin, turn: Quat::from_mat3(&rotation(to.angles)), fov: to.fov, lens: to.lens };
        let Some(m) = self.to.as_mut() else { return Some(target) };
        let start = *m.start.get_or_insert(time);
        let from = match &m.from {
            From::Camera(name) => map.point(name).map(|f| Pose { origin: f.origin, turn: Quat::from_mat3(&rotation(f.angles)), fov: f.fov, lens: f.lens }),
            From::Pose(pose) => Some(*pose),
        };
        let t = ((time - start - m.hold) / m.length).clamp(0.0, 1.0) as f32;
        let Some(from) = from.filter(|_| t < 1.0) else {
            self.to = None;
            return Some(target);
        };
        let w = (3.0 - 2.0 * t) * t * t;
        let fov = match (from.fov, target.fov) {
            (Some(a), Some(b)) => Some(a + (b - a) * w),
            (a, b) => b.or(a),
        };
        Some(Pose { origin: from.origin.lerp(target.origin, w), turn: from.turn.slerp(target.turn, w), fov, lens: from.lens.or(target.lens) })
    }

    /// A move to camera `camera` over `length` seconds from where the camera is now.
    fn move_to(&mut self, camera: &str, length: f64) {
        let from = self.seen.map_or_else(|| From::Camera(self.camera.clone()), From::Pose);
        self.camera = format!("cam_{camera}");
        self.to = Some(Move { from, start: None, hold: 0.0, length });
    }
}

/// The inspect popup's scene: whose loadout's item, the item's panel (or the agent's when an
/// agent is inspected), a gun's or a knife's agent panel (the character view: the main menu's
/// agent holding it, the popup's choice of agent after) and whether it shows; the gun's or the
/// knife's engine view model and whether it is looked at in first person (the look-at view:
/// the arms holding it at the item panel's camera, inspecting it).
pub(crate) struct Inspect {
    pub(crate) team: usize,
    item: Panel,
    on_agent: Option<Panel>,
    agent_shown: bool,
    weapon: Option<&'static str>,
    lookat: bool,
    /// The look-at's inspect not yet started (its view model still loading).
    pub(crate) lookat_press: bool,
    /// When its scene was first drawn (the scene's clock).
    opened: Option<f64>,
}

impl Inspect {
    /// `item` of `team`'s loadout: a gun of CS2 item `name` (`weapon_ak47`) and loadout category
    /// `category` (`secondary`, `smg`, …), the knife, or the gloves. A gun or a knife may be
    /// shown on an agent: `held` names its engine view model and the main menu's agent's team.
    pub(crate) fn item(team: usize, item: InspectItem, category: &str, held: Option<(&'static str, usize)>) -> Inspect {
        let panel = match &item {
            InspectItem::Knife => Panel::new(Shown::Item(item), "item8", "melee", true, Some(SPIN)),
            InspectItem::Gloves => Panel::new(Shown::Item(item), "item7", "gloves", false, None),
            InspectItem::Gun(name) => {
                let camera = CAMERAS.iter().find(|(gun, _)| gun == name).map_or(
                    match category {
                        "secondary" => "0",
                        "smg" => "2",
                        _ => "3",
                    },
                    |(_, camera)| camera,
                );
                Panel::new(Shown::Item(item), "item", camera, true, Some(SPIN))
            }
        };
        // `_InitCharScene` at the popup's start, hidden: its camera moves as the item's does.
        let on_agent = held.map(|(weapon, agent_team)| Panel::agent(Shown::Agent { team: agent_team, agent: None, weapon, items: team, cheer: None }));
        Inspect { team, item: panel, on_agent, agent_shown: false, weapon: held.map(|(weapon, _)| weapon), lookat: false, lookat_press: false, opened: None }
    }

    /// `team`'s agent holding `weapon` (an engine view model, `v_ak47.mdl`).
    pub(crate) fn agent(team: usize, weapon: &'static str) -> Inspect {
        let item = Panel::agent(Shown::Agent { team, agent: None, weapon, items: team, cheer: None });
        Inspect { team, item, on_agent: None, agent_shown: false, weapon: None, lookat: false, lookat_press: false, opened: None }
    }

    fn panel(&mut self) -> &mut Panel {
        match self.on_agent.as_mut() {
            Some(p) if self.agent_shown => p,
            _ => &mut self.item,
        }
    }

    /// What the panel showing shows, and the map's place for it.
    pub(crate) fn shown(&self) -> (&Shown, &'static str) {
        let p = match &self.on_agent {
            Some(p) if self.agent_shown => p,
            _ => &self.item,
        };
        (&p.shown, p.entity)
    }

    /// The camera at scene time `time`: where it is, the way it faces, its vertical field of
    /// view and its depth of field; `None` when the map has not the panel's camera.
    pub(crate) fn camera(&mut self, map: &Map, time: f64) -> Option<(Vec3, Vec3, Option<f32>, Option<cs2_render::dof::Lens>)> {
        // The popup's panels start their moves together.
        if self.opened.is_none() {
            self.opened = Some(time);
            for m in [Some(&mut self.item), self.on_agent.as_mut()].into_iter().flatten().filter_map(|p| p.to.as_mut()) {
                m.start = Some(time);
            }
        }
        let lookat = self.looked_at().is_some();
        let p = self.panel();
        let pose = p.pose(map, time)?;
        p.seen = Some(pose);
        // The pan along its left and up, the zoom off its field of view; looked at, the
        // look-at's field of view (made vertical).
        let origin = pose.origin + pose.turn * Vec3::Y * p.pan.x + pose.turn * Vec3::Z * p.pan.y;
        let fov = match lookat {
            true => Some(2.0 * ((LOOKAT_FOV.to_radians() / 2.0).tan() * 3.0 / 4.0).atan().to_degrees()),
            false => pose.fov.map(|f| f - (p.zoom as f32).min(f - 1.0)),
        };
        let (yaw, pitch, roll) = pose.turn.to_euler(EulerRot::ZYX);
        Some((origin, Vec3::new(pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees()), fov, pose.lens))
    }

    /// The wheel turned `notches` (towards the item positive): only where the panel turns it.
    pub(crate) fn zoom(&mut self, notches: i32) {
        let p = self.panel();
        if p.spin.is_some() {
            p.zoom = (p.zoom + notches).clamp(0, MAX_ZOOM);
        }
    }

    /// A pan drag of `share` of the panel's width and height (across, down).
    pub(crate) fn pan(&mut self, share: Vec2) {
        let p = self.panel();
        if p.spin.is_some() {
            p.pan = (p.pan + share * PAN_REACH * PAN_RATE).clamp(Vec2::splat(-PAN_REACH), Vec2::splat(PAN_REACH));
        }
    }

    /// Where the item is at scene time `time`: at its place, turned as the panel turns it (its
    /// sway stepped to now); `None` when the map has no place for it.
    pub(crate) fn place(&mut self, map: &Map, time: f64) -> Option<Mat4> {
        let p = self.panel();
        let at = map.point(p.entity)?;
        let dt = p.last.replace(time).map_or(0.0, |last| (time - last).clamp(0.0, 0.1)) as f32;
        let angles = match &p.spin {
            Some(spin) => {
                p.turn.step(dt, spin);
                p.turn.angles(at.angles, spin)
            }
            None => at.angles,
        };
        Some(Mat4::from_translation(at.origin) * Mat4::from_mat3(rotation(angles)))
    }

    /// A drag of `degrees` (across, up and down: the pointer's move over the panel's width,
    /// times a turn), turning the item about its place's angles (none where it does not turn).
    pub(crate) fn drag(&mut self, degrees: Vec2, map: &Map) {
        let p = self.panel();
        if let (Some(at), Some(spin)) = (map.point(p.entity), &p.spin) {
            p.turn.drag(degrees, at.angles, spin);
        }
    }

    /// The pointer pressed on the panel or let go: held, the item does not sway.
    pub(crate) fn hold(&mut self, held: bool) {
        self.panel().turn.held = held;
    }

    /// The action bar's view (`NavigateModelPanel`): the item's panel, the agent's, or the
    /// item's looked at (`LookatWeapon`: the item's panel, `StartWeaponLookat`: its inspect
    /// pressed till its view model is drawn).
    pub(crate) fn set_view(&mut self, agent: bool, lookat: bool) {
        self.agent_shown = agent && self.on_agent.is_some();
        self.lookat = lookat && !self.agent_shown && self.weapon.is_some();
        self.lookat_press = self.lookat;
    }

    /// The engine view model the item's panel shows in first person, while it does.
    pub(crate) fn looked_at(&self) -> Option<&'static str> {
        self.weapon.filter(|_| self.lookat && !self.agent_shown)
    }

    /// The item shown on agent `agent` of team `team` (`OnUpdateCharModel` → `_InitCharScene`:
    /// the agent anew, its camera from its intro again).
    pub(crate) fn set_agent(&mut self, agent: String, team: usize) {
        if let Some(p) = self.on_agent.as_mut()
            && let Shown::Agent { weapon, items, .. } = p.shown
        {
            *p = Panel::agent(Shown::Agent { team, agent: Some(agent), weapon, items, cheer: None });
        }
    }

    /// The inspected agent holding `weapon` instead (`_OnUpdateWeaponSelection`: its animation
    /// anew, no cheer).
    pub(crate) fn set_weapon(&mut self, held: &'static str) {
        if let Shown::Agent { weapon, cheer, .. } = &mut self.item.shown {
            *weapon = held;
            *cheer = None;
        }
    }

    /// The inspected agent's camera close up or wide, over half a second (`ZoomCamera`).
    pub(crate) fn char_zoom(&mut self, close: bool) {
        if matches!(self.item.shown, Shown::Agent { .. }) {
            self.item.move_to(if close { "char_inspect_closeup" } else { "char_inspect_wide" }, 0.5);
        }
    }

    /// The inspected agent plays `cheer` (`PlayCheer`, `PlayDefeat`: `ApplyCheer`); its camera
    /// stays.
    pub(crate) fn cheer(&mut self, name: String) {
        if let Shown::Agent { cheer, .. } = &mut self.item.shown {
            *cheer = Some(name);
        }
    }
}

/// An entity's angles (pitch, yaw, roll, degrees) as a rotation, as the map places entities.
fn rotation(angles: Vec3) -> Mat3 {
    Mat3::from_euler(EulerRot::ZYX, angles.y.to_radians(), angles.x.to_radians(), angles.z.to_radians())
}

/// How the panel has turned the item: by drags (degrees across and up), by its sway (now), the
/// sway's clock and how far it is eased back in, and whether the pointer holds it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Turn {
    user: Vec2,
    auto: Vec2,
    phase: f32,
    blend: f32,
    held: bool,
}

impl Turn {
    /// A frame of `dt` seconds: held, the sway stops and its easing starts over; else its
    /// easing comes back in at half a unit a second and its clock runs at the eased rate.
    pub(crate) fn step(&mut self, dt: f32, spin: &Spin) {
        if spin.auto == Vec2::ZERO {
            return;
        }
        if self.held {
            self.blend = 0.0;
            return;
        }
        self.blend = (self.blend + dt * 0.5).min(1.0);
        self.phase += (3.0 - 2.0 * self.blend) * self.blend * self.blend * dt;
        self.auto = Vec2::new((2.0 * self.phase * PI / spin.period.x).sin() * spin.auto.x, (2.0 * self.phase * PI / spin.period.y).sin() * spin.auto.y);
    }

    /// Its angles about `base` (pitch kept): across about the yaw, up and down about the roll,
    /// each within its limit of `base`'s.
    pub(crate) fn angles(&self, base: Vec3, spin: &Spin) -> Vec3 {
        let yaw = (base.y + self.auto.x + self.user.x).clamp(base.y - spin.limit.x, base.y + spin.limit.x);
        let roll = (base.z - (self.auto.y + self.user.y)).clamp(base.z - spin.limit.y, base.z + spin.limit.y);
        Vec3::new(base.x, yaw, roll)
    }

    /// A drag of `degrees`, kept so its angles stay within the limits.
    pub(crate) fn drag(&mut self, degrees: Vec2, base: Vec3, spin: &Spin) {
        let yaw = (base.y + degrees.x + self.user.x + self.auto.x).clamp(base.y - spin.limit.x, base.y + spin.limit.x);
        self.user.x = yaw - self.auto.x - base.y;
        let roll = (base.z - (degrees.y + self.user.y + self.auto.y)).clamp(base.z - spin.limit.y, base.z + spin.limit.y);
        self.user.y = base.z - roll - self.auto.y;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_turns_it_within_its_limits_and_holding_it_stops_the_sway() {
        let base = Vec3::new(0.0, 90.0, 0.0);
        let mut turn = Turn::default();
        turn.drag(Vec2::new(30.0, 200.0), base, &SPIN);
        assert_eq!(turn.angles(base, &SPIN), Vec3::new(0.0, 120.0, -90.0), "across freely, up and down to the limit");
        // Let go, it sways; held again, it stays where the sway left it.
        for _ in 0..100 {
            turn.step(0.05, &SPIN);
        }
        let swayed = turn.angles(base, &SPIN);
        assert_ne!(swayed, Vec3::new(0.0, 120.0, -90.0));
        turn.held = true;
        turn.step(0.05, &SPIN);
        assert_eq!(turn.angles(base, &SPIN), swayed);
    }
}
