//! CS2's crosshair in place of the original's: client.dll's layout of it (`sub_180D98840` and
//! the builders of its ten styles) from CS2's cvars, drawn by CS2's own program
//! ([`cs2_render::crosshair`]).
//!
//! The settings are read anew each frame (`sub_180DA8530`); the sizes are pixels of a screen
//! `cl_crosshair_screen_height` high, and on another they are rescaled to it and written back
//! (`sub_180DB4D70`, `sub_180DB32B0`). The dynamic styles open by the weapon's inaccuracy and
//! spread as their reach on the screen (`sub_180D96790`), softly held within
//! `cl_crosshair_dynamic_spread_limit` past 64 pixels (`sub_180D969A0`), and fade as the
//! inaccuracy that is no shot's grows; `cl_crosshair_recoil` moves the crosshair to where the
//! shots go. The game's weapons are 1.6's: their next shot's spread stands in for CS2's
//! inaccuracy, what the shots since the draw added to it for CS2's accuracy penalty
//! ([`cs_plugin::Aim`]).

use cs2_render::crosshair::{Item, Params, Pass, kind};
use gs_draw::{Image, Screen};
use gs_render::Renderer;

/// CS2's crosshair cvars and their defaults (client.dll's registrations).
pub const CVARS: [(&str, &str); 21] = [
    ("cl_crosshairstyle", "7"),
    ("cl_crosshair_recoil", "1"),
    ("cl_crosshair_drawoutline", "1"),
    ("cl_crosshairdot", "0"),
    ("cl_crosshair_t", "0"),
    ("cl_crosshair_gap", "4"),
    ("cl_crosshair_thickness", "2"),
    ("cl_crosshair_length", "8"),
    ("cl_crosshair_dynamic_spread_limit", "255"),
    ("cl_crosshaircolor_r", "0"),
    ("cl_crosshaircolor_g", "255"),
    ("cl_crosshaircolor_b", "0"),
    ("cl_crosshaircolor_a", "255"),
    ("cl_crosshairoutline_r", "0"),
    ("cl_crosshairoutline_g", "0"),
    ("cl_crosshairoutline_b", "0"),
    ("cl_crosshairoutline_a", "255"),
    ("cl_crosshair_dynamic_splitdist", "3"),
    ("cl_crosshair_dynamic_splitalpha_innermod", "0"),
    ("cl_crosshair_dynamic_splitalpha_outermod", "1"),
    ("cl_crosshair_dynamic_maxdist_splitratio", "1"),
];
/// The height the sizes are pixels of; set to the screen's when they are rescaled to it.
pub const SCREEN_HEIGHT: (&str, &str) = ("cl_crosshair_screen_height", "1080");

/// The settings the layout reads (`sub_180DA8530`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub screen_height: f32,
    /// 0–9 (see `cl_crosshairstyle`'s help).
    pub style: i32,
    pub recoil: bool,
    /// 0 none, 1 all around, 2 before the shapes only (left and top).
    pub outline: i32,
    pub dot: bool,
    pub t: bool,
    pub gap: f32,
    pub thickness: f32,
    pub length: f32,
    pub spread_limit: f32,
    /// RGBA.
    pub color: [u8; 4],
    pub outline_color: [u8; 4],
    pub split_distance: f32,
    pub inner_alpha: f32,
    pub outer_alpha: f32,
    pub split_ratio: f32,
}

impl Settings {
    /// From the cvars (`value` reads one): the whole ones as whole numbers, the colours' low
    /// bytes, the style and the outline within their ranges.
    pub fn read(value: &dyn Fn(&str) -> f32) -> Settings {
        let int = |name: &str| value(name) as i32;
        let byte = |name: &str| int(name) as u8;
        Settings {
            screen_height: int(SCREEN_HEIGHT.0) as f32,
            style: int("cl_crosshairstyle").clamp(0, 9),
            recoil: value("cl_crosshair_recoil") != 0.0,
            outline: int("cl_crosshair_drawoutline").clamp(0, 2),
            dot: value("cl_crosshairdot") != 0.0,
            t: value("cl_crosshair_t") != 0.0,
            gap: int("cl_crosshair_gap") as f32,
            thickness: int("cl_crosshair_thickness") as f32,
            length: int("cl_crosshair_length") as f32,
            spread_limit: int("cl_crosshair_dynamic_spread_limit") as f32,
            color: ["cl_crosshaircolor_r", "cl_crosshaircolor_g", "cl_crosshaircolor_b", "cl_crosshaircolor_a"].map(byte),
            outline_color: ["cl_crosshairoutline_r", "cl_crosshairoutline_g", "cl_crosshairoutline_b", "cl_crosshairoutline_a"].map(byte),
            split_distance: int("cl_crosshair_dynamic_splitdist") as f32,
            inner_alpha: value("cl_crosshair_dynamic_splitalpha_innermod"),
            outer_alpha: value("cl_crosshair_dynamic_splitalpha_outermod"),
            split_ratio: value("cl_crosshair_dynamic_maxdist_splitratio"),
        }
    }

    /// `sub_180DB4D70`: on a screen `height` pixels high other than the one the sizes are of,
    /// the gap, the thickness, the length, the spread limit and the split distance are scaled
    /// to it (rounded, a size kept at least one pixel, the gap off zero kept so), and the
    /// height becomes the screen's. Whether they changed.
    pub fn rescale(&mut self, height: u32) -> bool {
        let h = height as f32;
        if self.screen_height == h {
            return false;
        }
        if self.screen_height > 0.0 {
            let k = h / self.screen_height;
            let gap = (k * self.gap).round();
            if self.gap > 0.0 {
                self.gap = gap.max(1.0);
            } else if self.gap < 0.0 {
                self.gap = gap.min(-1.0);
            }
            for size in [&mut self.length, &mut self.thickness, &mut self.spread_limit, &mut self.split_distance] {
                if *size > 0.0 {
                    *size = (*size * k).round().max(1.0);
                }
            }
        }
        self.screen_height = h;
        true
    }

    /// `sub_180DB32B0`'s writes of what [`Settings::rescale`] changes: the cvars and their
    /// values.
    pub fn rescaled(&self) -> [(&'static str, String); 6] {
        [
            (SCREEN_HEIGHT.0, format!("{}", self.screen_height as i32)),
            ("cl_crosshair_gap", format!("{}", self.gap as i32)),
            ("cl_crosshair_thickness", format!("{}", self.thickness as i32)),
            ("cl_crosshair_length", format!("{}", self.length as i32)),
            ("cl_crosshair_dynamic_spread_limit", format!("{}", self.spread_limit as i32)),
            ("cl_crosshair_dynamic_splitdist", format!("{}", self.split_distance as i32)),
        ]
    }
}

/// The console text setting an imported crosshair (`values`: its variables and their values) on
/// a screen `height` pixels high: brought to it first, as CS2 imports one (`sub_180DBAF40`). One
/// text, so that no frame falls between its variables and rescales half of it.
pub fn import(values: &[(&'static str, String)], height: u32) -> String {
    let mut settings = Settings::read(&|name| values.iter().find(|(n, _)| *n == name).and_then(|(_, v)| v.parse().ok()).unwrap_or(0.0));
    settings.rescale(height);
    let sizes = settings.rescaled();
    let line = |(name, value): &(&'static str, String)| {
        let value = sizes.iter().find(|(n, _)| n == name).map_or(value, |(_, scaled)| scaled);
        format!("{name} \"{value}\"\n")
    };
    values.iter().map(line).collect()
}

/// The player's weapon and view, as the layout reads them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aim {
    /// The pawn's inaccuracy (`m_flInterpolatedInaccuracy`), the weapon's spread
    /// (`GetSpread()`) and its accuracy penalty (`m_fAccuracyPenalty`).
    pub inaccuracy: f32,
    pub spread: f32,
    pub penalty: f32,
    /// The screen's pixels a direction's offset of one across the view reaches (the
    /// projection's), and the view's field of view (degrees).
    pub focal: f32,
    pub fov: f32,
    /// Where on the screen the shots go (pixels).
    pub recoil: [f32; 2],
    /// On the ground, ducking, the speed.
    pub on_ground: bool,
    pub ducking: bool,
    pub speed: f32,
    /// `m_iShotsFired`; the weapon just drawn; its `m_flRecoilMagnitude` in the mode it is in
    /// (style 5's opening by each shot, whole).
    pub shots: i32,
    pub drawing: bool,
    pub recoil_magnitude: f32,
}

/// What a frame's crosshair is laid out by besides the settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// Its centre: the screen's (`floor(x + w / 2)`, `floor(y + h / 2)`), or (0, 0) for a
    /// preview placed by its panel.
    pub center: [f32; 2],
    /// The screen's height (pixels).
    pub screen_height: f32,
    /// The HUD's scale (the screen's height over 1080; a preview panel's).
    pub scale: f32,
    /// Aiming at a teammate (`cl_crosshair_friendly_warning` on): the warning icon shows.
    pub friendly: bool,
    /// The settings' preview (`CCSGO_CrosshairPreview`), its dynamic preview on.
    pub preview: bool,
    pub animate: bool,
    /// `Plat_FloatTime` and the frame's length (seconds).
    pub time: f64,
    pub frametime: f32,
    /// The player's weapon and view; `None` without a player (a preview in the main menu).
    pub aim: Option<Aim>,
}

/// What the layout keeps from frame to frame (the layer's and the preview's own): style 5's
/// opening by the shots and the shots counted, the preview's next pretend shot.
#[derive(Debug, Clone, Default)]
pub struct State {
    feedback: f32,
    shots: i32,
    next_shot: f32,
    seed: u32,
}

impl State {
    /// `RandomFloat(lo, hi)`.
    fn random(&mut self, lo: f32, hi: f32) -> f32 {
        self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        lo + (hi - lo) * (self.seed >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// A colour of the settings with another alpha.
fn with_alpha([r, g, b, _]: [u8; 4], a: i32) -> [u8; 4] {
    [r, g, b, a as u8]
}

/// `sub_181742ED0`: a byte's sRGB value as linear light.
fn linear(c: u8) -> f32 {
    let c = (f32::from(c) * 0.003_921_569).clamp(0.0, 1.0);
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// A colour as the shapes carry it: linear light, and its alpha.
fn shade([r, g, b, a]: [u8; 4]) -> [f32; 4] {
    [linear(r), linear(g), linear(b), f32::from(a) / 255.0]
}

/// `sub_180D992F0`: a thickness (whole pixels, at least one) split about the centre line: the
/// half before it, the half after it, and whether they are even.
fn split(thickness: f32) -> (f32, f32, bool) {
    let n = (thickness as i32).max(1);
    let before = (n + 1) / 2;
    (before as f32, (n - before) as f32, before == n - before)
}

/// `sub_180D969A0`: `x` held under `max`, eased in past `knee`.
fn soft_limit(x: f32, knee: f32, max: f32) -> f32 {
    if knee < x { max - (-(x - knee) / (max - knee)).exp() * (max - knee) } else { x }
}

/// The shapes being laid out.
struct Layout<'a> {
    s: Settings,
    out: &'a mut Params,
    /// The centre's whole pixels (`+164`, `+168`).
    center: [f32; 2],
    /// The outline's reach before and after the shapes.
    reach: [f32; 2],
}

impl Layout<'_> {
    /// The outline's colour: the settings', or none without one.
    fn edge(&self) -> [u8; 4] {
        if self.s.outline != 0 { self.s.outline_color } else { [0; 4] }
    }

    /// `sub_180DA0640`: pixels `x0..x1`, `y0..y1`.
    fn rect(&mut self, [x0, y0, x1, y1]: [f32; 4], fill: [u8; 4], edge: [u8; 4]) {
        self.out.push(Item { area: [x0, y0, x1 - 1.0, y1 - 1.0], param: 0.0, kind: kind::RECT, outline: self.reach, fill: shade(fill), edge: shade(edge) });
    }

    /// `sub_180D9E2B0` and `sub_180D9E3F0`: a ring about `(x, y)` out to `radius`, `width`
    /// wide, cut into quarters `cut` degrees apart (none for a whole ring).
    fn ring_shape(&mut self, [x, y]: [f32; 2], radius: f32, width: f32, cut: Option<f32>, fill: [u8; 4], edge: [u8; 4]) {
        let (kind, param) = cut.map_or((kind::CIRCLE, 0.0), |deg| (kind::QUAD, deg * 0.017_453_292));
        self.out.push(Item { area: [x - 0.5, y - 0.5, radius, width], param, kind, outline: self.reach, fill: shade(fill), edge: shade(edge) });
    }

    /// `sub_180D9E620`: the four bars (no top one T-style), `gap` off the centre.
    fn cross(&mut self, t: bool, gap: f32, length: f32, thickness: f32, fill: [u8; 4], edge: [u8; 4]) {
        if length <= 0.0 || thickness <= 0.0 {
            return;
        }
        let gap = gap.max(0.0);
        let (before, after, even) = split(thickness);
        let odd = if even { 0.0 } else { -1.0 };
        let [cx, cy] = self.center;
        let left = (cx - gap).floor();
        let right = (cx + gap).ceil() + odd;
        self.rect([left - length, cy - before, left, cy + after], fill, edge);
        self.rect([right, cy - before, right + length, cy + after], fill, edge);
        let top = (cy - gap - length).floor();
        let bottom = (cy + gap).ceil() + odd;
        if !t {
            self.rect([cx - before, top, cx + after, top + length], fill, edge);
        }
        self.rect([cx - before, bottom, cx + after, bottom + length], fill, edge);
    }

    /// `sub_180D9E4C0`: a ring `thickness` wide from `radius` out.
    fn circle(&mut self, radius: f32, thickness: f32, fill: [u8; 4], edge: [u8; 4]) {
        if radius < 0.0 || thickness <= 0.0 {
            return;
        }
        let half = if split(thickness).2 { 0.0 } else { 0.5 };
        let [cx, cy] = self.center;
        self.ring_shape([cx - half, cy - half], radius + thickness, (thickness - 1.0).max(1.0), None, fill, edge);
    }

    /// `sub_180D9F740`: a square `size` across on the centre.
    fn dot(&mut self, size: f32, fill: [u8; 4], edge: [u8; 4]) {
        if size <= 0.0 {
            return;
        }
        let (before, after, _) = split(size);
        let [cx, cy] = self.center;
        self.rect([cx - before, cy - before, cx + after, cy + after], fill, edge);
    }
}

/// `sub_180D98840`: the crosshair's shapes for frame `f` with settings `s` (read and rescaled),
/// into `out`.
pub fn build(s: &Settings, f: &Frame, state: &mut State, out: &mut Params) {
    out.clear();
    if f.friendly {
        let size = (f.scale * 28.0).round();
        let [x, y] = f.center;
        let half = size * 0.5;
        out.push(Item { area: [x - half, y - half, half + x - 1.0, half + y - 1.0], kind: kind::FRIENDLY, fill: shade([255, 0, 0, 0x33]), ..Item::default() });
    }
    let (inaccuracy, spread, penalty) = f.aim.map_or((0.0, 0.0, 0.0), |a| (a.inaccuracy, a.spread, a.penalty));
    // A direction's offset across the view, as pixels on the screen (none without a view).
    let reach = |offset: f32| f.aim.map_or(0.0, |a| (offset * a.focal).round());
    // The dynamic styles' opening, the quads' shots' share of it, their distance and alpha.
    let (mut opening, mut shots_opening, mut distance, mut alpha) = (0.0, 0.0, 0.0, 1.0);
    if s.style <= 1 || s.style == 7 {
        let total = if f.preview && f.animate { (f.time as f32).sin().abs() * 0.1 } else { spread + inaccuracy };
        opening = reach(total);
        if s.style == 7 {
            shots_opening = reach(spread + penalty);
        }
        let least = if s.dot { s.thickness } else { 0.0 };
        let limit = s.spread_limit + 64.0;
        distance = soft_limit(opening, limit * 0.75, limit).min(limit).max(least).trunc();
        let base = spread + penalty;
        alpha = if base == 0.25 {
            if total - 0.25 < 0.0 { 1.0 } else { 0.2 }
        } else {
            1.0 - ((total - base) / (0.25 - base)).clamp(0.0, 1.0) * 0.8
        };
    }
    let mut center = [f.center[0].trunc(), f.center[1].trunc()];
    if let Some(a) = f.aim.filter(|_| s.recoil && !f.preview) {
        for ((c, aimed), screen) in center.iter_mut().zip(a.recoil).zip(f.center) {
            let at = aimed.ceil();
            if (at - screen).abs() > 1.0 {
                *c = at.trunc();
            }
        }
    }
    let reach_of = match s.outline {
        1 => [1.0, 1.0],
        2 => [1.0, 0.0],
        _ => [0.0, 0.0],
    };
    let mut l = Layout { s: *s, out, center, reach: reach_of };
    let edge = l.edge();
    if s.dot {
        l.dot(s.thickness, s.color, edge);
    }
    // The dynamic styles' colours, faded.
    let faded = |c: [u8; 4]| with_alpha(c, (f32::from(c[3]) * alpha).round() as i32);
    match s.style {
        0 => l.cross(s.t, distance, s.length, s.thickness, faded(s.color), faded(edge)),
        1 => l.circle(distance, s.thickness, faded(s.color), faded(edge)),
        2 => legacy(&mut l, f),
        3 => l.circle(s.gap.max(1.0), s.thickness, s.color, edge),
        4 => l.cross(s.t, s.gap, s.length, s.thickness, s.color, edge),
        5 => shot_feedback(&mut l, f, state),
        6 => {
            if !s.dot {
                l.dot(s.thickness, s.color, edge);
            }
        }
        7 => {
            if opening > 0.0 {
                let width = s.thickness;
                let n = (width as i32).max(1);
                let half = if width < 1.0 || (n + 1) / 2 == n - (n + 1) / 2 { 0.0 } else { 0.5 };
                let at = [l.center[0] - half, l.center[1] - half];
                // Mostly the shots' opening, near the centre: a ring; else quarters cut wider
                // as the inaccuracy that is no shot's grows.
                if opening < 100.0 && shots_opening + 10.0 >= opening {
                    let w = (width - 1.0).max(1.0);
                    l.ring_shape(at, w + distance, w, None, faded(s.color), faded(edge));
                } else {
                    let cut = if penalty == 0.2 {
                        if inaccuracy - 0.2 < 0.0 { 45.0 } else { 5.0 }
                    } else {
                        45.0 - ((inaccuracy - penalty) / (0.2 - penalty)).clamp(0.0, 1.0) * 40.0
                    };
                    l.ring_shape(at, width + distance, width, Some(cut), faded(s.color), faded(edge));
                }
            }
            l.cross(s.t, s.gap, s.length, s.thickness, s.color, edge);
        }
        8 => square(&mut l),
        _ => {
            let width = s.thickness;
            let half = if width >= 1.0 && !split(width).2 { 0.5 } else { 0.0 };
            let at = [l.center[0] - half, l.center[1] - half];
            l.ring_shape(at, s.gap.max(1.0) + width, width, Some(s.split_ratio.clamp(0.0, 1.0) * 90.0), s.color, edge);
        }
    }
}

/// Style 2 (`sub_180D9E8F0`): CS:GO's split cross, opened by the inaccuracy as CS:GO's reached
/// a 480-line screen; past the split distance its outer bars go on at their own alpha and the
/// inner ones stay.
fn legacy(l: &mut Layout, f: &Frame) {
    let s = l.s;
    let inaccuracy = f.aim.map_or(0.0, |a| a.inaccuracy);
    let mut spread = f.aim.map_or(0.0, |a| a.spread);
    if f.preview {
        spread = if f.animate { (f.time as f32).sin() * 0.15 } else { 0.0 }.max(0.0);
    }
    let fov = f.aim.map_or(90.0, |a| a.fov);
    let opening = (inaccuracy + spread) * 320.0 / (fov * 0.017_453_292 * 0.5).tan();
    let held = if opening > s.split_distance { s.split_distance } else { opening };
    let full = (f.screen_height / 480.0 * opening).round();
    let inner = (f.screen_height / 480.0 * held).round();
    let (inner_gap, gap) = if full <= 0.0 {
        // At rest: CS:GO's gap by the footing.
        let rest = match f.aim {
            Some(a) if !a.on_ground => 8.0,
            Some(a) if a.ducking => 2.0,
            Some(a) if a.speed > 100.0 => 6.0,
            _ => 4.0,
        };
        (s.gap, (rest + s.gap - 4.0).trunc())
    } else {
        (s.gap + inner, s.gap + full)
    };
    let (mut fill, mut edge) = (s.color, l.edge());
    let (mut at, mut length) = (gap, s.length);
    if opening > s.split_distance {
        at = inner_gap.max(0.0);
        length = ((1.0 - s.split_ratio) * s.length).ceil();
        let outer = |c: [u8; 4]| with_alpha(c, (f32::from(c[3]) * s.outer_alpha) as i32);
        l.cross(s.t, length + gap, (s.length * s.split_ratio).floor(), s.thickness, outer(fill), outer(edge));
        let inner = |c: [u8; 4]| with_alpha(c, (f32::from(c[3]) * s.inner_alpha) as i32);
        (fill, edge) = (inner(fill), inner(edge));
    }
    l.cross(s.t, at, length, s.thickness, fill, edge);
}

/// Style 5 (`sub_180D9ED90`): the static cross opened by each shot (its weapon's recoil
/// magnitude over 3.5, at most 30 in all) and closing at 42 a second; the preview shoots every
/// 0.2–0.6 seconds.
fn shot_feedback(l: &mut Layout, f: &Frame, state: &mut State) {
    if !f.preview {
        if let Some(a) = f.aim {
            if a.drawing && a.shots == 0 {
                state.feedback = 0.0;
                state.shots = 0;
            } else {
                if a.shots > state.shots {
                    state.feedback += (a.recoil_magnitude as i32) as f32 / 3.5;
                }
                state.shots = a.shots;
            }
        }
    } else if f.animate {
        state.next_shot -= f.frametime;
        if state.next_shot < 0.0 {
            state.feedback += 15.0;
            state.next_shot = state.random(0.2, 0.6);
        }
    }
    state.feedback = state.feedback.clamp(0.0, 30.0);
    state.feedback = if state.feedback > 0.0 { state.feedback - f.frametime * 42.0 } else { 0.0 };
    let s = l.s;
    let gap = (s.gap.max(0.0) + f.screen_height * state.feedback / 1200.0).round();
    let edge = l.edge();
    l.cross(s.t, gap, s.length, s.thickness, s.color, edge);
}

/// Style 8 (`sub_180D9F340`): a square's sides `gap` off the centre, a pixel further on an odd
/// thickness about a dot.
fn square(l: &mut Layout) {
    let s = l.s;
    let width = s.thickness;
    if width <= 0.0 {
        return;
    }
    let edge = l.edge();
    let off = if s.dot && !split(width).2 { -1.0 } else { 0.0 };
    let gap = s.gap.max(0.0);
    let [cx, cy] = l.center;
    let (x0, x1) = ((cx - gap - width + off).floor(), (cx + gap).floor());
    let (y0, y1) = ((cy - gap - width + off).floor(), (cy + gap).floor());
    l.rect([x0, y0, x1, y0 + width], s.color, edge);
    l.rect([x0, y1, x1, y1 + width], s.color, edge);
    l.rect([x0, y0, x0 + width, y1 + width], s.color, edge);
    l.rect([x1, y0, x1 + width, y1 + width], s.color, edge);
}

/// The HUD's crosshair: laid out each frame and, when that changed it, drawn by CS2's program
/// into a texture of its own, which the screen shows over the HUD's pixels it covers.
pub struct Drawer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pass: Pass,
    /// The texture (grown as needed), its view, its size, and its overlay slot.
    canvas: Option<(wgpu::Texture, wgpu::TextureView, (u32, u32), u32)>,
    /// What the texture holds: the shapes, and the screen (its box) they were clipped to.
    drawn: Option<(Vec<Item>, [i32; 4])>,
    params: Params,
    state: State,
    /// [`recoil_magnitudes`].
    recoil: Vec<(i32, [f32; 2])>,
}

/// CS2's `m_flRecoilMagnitude` (its two modes) of the CS2 gun standing in for each 1.6 weapon
/// (`m_iId`): `weapons.vdata`'s entry of the stand-in's model.
fn recoil_magnitudes() -> Vec<(i32, [f32; 2])> {
    let read = || -> cs2_assets::Result<cs2_assets::kv3::Value> {
        let vpk = cs2_assets::package()?;
        let r = cs2_assets::read_resource(&vpk, "scripts/weapons.vdata")?;
        cs2_assets::kv3::parse(r.data(b"DATA").ok_or_else(|| cs2_assets::Error::NotFound("weapons.vdata DATA".into()))?)
    };
    let weapons = match read() {
        Ok(w) => w,
        Err(e) => {
            log::warn!("CS2 crosshair: weapons.vdata: {e}");
            return Vec::new();
        }
    };
    (1..=30)
        .filter_map(|id| {
            let model = cs2_items::weapons::weapon(cs2_items::weapons::engine_model(id)?)?.model;
            let entry = weapons.members().iter().map(|(_, e)| e).find(|e| e.str("m_szWorldModel").is_some_and(|m| m.eq_ignore_ascii_case(model)))?;
            let m = entry.floats("m_flRecoilMagnitude");
            Some((id, [*m.first()?, *m.get(1).or(m.first())?]))
        })
        .collect()
}

/// The texture's format: linear light kept in sRGB bytes, as Panorama's canvases.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

impl Drawer {
    /// `None` (logged) when the installed CS2's program cannot be built.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Drawer> {
        let pass = Pass::new(device, queue, FORMAT)?;
        Some(Drawer { device: device.clone(), queue: queue.clone(), pass, canvas: None, drawn: None, params: Params::default(), state: State::default(), recoil: recoil_magnitudes() })
    }

    /// The recoil magnitude of weapon `weapon` (`m_iId`) in its first or second mode (0
    /// without a CS2 gun standing in).
    pub fn recoil_magnitude(&self, weapon: i32, second: bool) -> f32 {
        self.recoil.iter().find(|(id, _)| *id == weapon).map_or(0.0, |(_, m)| m[usize::from(second)])
    }

    /// Lays out the crosshair of `settings` for `frame` and shows it on `screen`.
    pub fn draw(&mut self, renderer: &mut Renderer, screen: &mut Screen, settings: &Settings, frame: &Frame) {
        build(settings, frame, &mut self.state, &mut self.params);
        let clip = [0, 0, screen.width as i32, screen.height as i32];
        let Some([x0, y0, x1, y1]) = self.params.bounds().map(|b| [b[0].max(clip[0]), b[1].max(clip[1]), b[2].min(clip[2]), b[3].min(clip[3])]) else { return };
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
        if self.canvas.as_ref().is_none_or(|(_, _, size, _)| size.0 < w || size.1 < h) {
            let size = (w.next_power_of_two().max(64), h.next_power_of_two().max(64));
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("cs2 crosshair"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let slot = renderer.replace_overlay_view(self.canvas.as_ref().map_or(u32::MAX, |c| c.3), &view);
            self.canvas = Some((texture, view, size, slot));
            self.drawn = None;
        }
        let Some((_, view, size, slot)) = &self.canvas else { return };
        if !self.drawn.as_ref().is_some_and(|(shapes, within)| shapes == self.params.items() && *within == clip) {
            self.drawn = None;
            if self.pass.prepare(&self.queue, &self.params, *size, [x0, y0], clip).is_none() {
                return;
            }
            let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("cs2 crosshair") });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("cs2 crosshair"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                self.pass.draw(&mut pass);
            }
            self.queue.submit([encoder.finish()]);
            self.drawn = Some((self.params.items().to_vec(), clip));
        }
        screen.draw_linear_part(Image { texture: *slot, width: size.0, height: size.1 }, [0, 0, w, h], (x0, y0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings::read(&|name| CVARS.iter().chain([&SCREEN_HEIGHT]).find(|(n, _)| *n == name).and_then(|(_, v)| v.parse().ok()).unwrap_or(0.0))
    }

    fn frame() -> Frame {
        Frame { center: [960.0, 540.0], screen_height: 1080.0, scale: 1.0, friendly: false, preview: false, animate: false, time: 0.0, frametime: 0.01, aim: None }
    }

    fn rects(s: &Settings, f: &Frame) -> Vec<[f32; 4]> {
        let mut out = Params::default();
        build(s, f, &mut State::default(), &mut out);
        out.items().iter().filter(|i| i.kind == kind::RECT).map(|i| i.area).collect()
    }

    #[test]
    fn the_static_cross_puts_its_bars_gap_off_the_centre_an_odd_width_one_pixel_nearer_after() {
        let s = Settings { style: 4, thickness: 3.0, gap: 4.0, length: 8.0, ..settings() };
        // Three pixels thick: two above the centre line, one below; the right and bottom bars
        // start a pixel nearer for the odd width.
        assert_eq!(
            rects(&s, &frame()),
            vec![[948.0, 538.0, 955.0, 540.0], [963.0, 538.0, 970.0, 540.0], [958.0, 528.0, 960.0, 535.0], [958.0, 543.0, 960.0, 550.0]]
        );
        let t = rects(&Settings { t: true, thickness: 2.0, ..s }, &frame());
        assert_eq!(t, vec![[948.0, 539.0, 955.0, 540.0], [964.0, 539.0, 971.0, 540.0], [959.0, 544.0, 960.0, 551.0]], "T-style: no top bar");
    }

    #[test]
    fn sizes_authored_for_another_height_scale_to_the_screens_and_keep_a_pixel() {
        let mut s = Settings { screen_height: 1080.0, gap: -1.0, thickness: 1.0, length: 3.0, spread_limit: 0.0, split_distance: 7.0, ..settings() };
        assert!(s.rescale(540));
        assert_eq!((s.gap, s.thickness, s.length, s.spread_limit, s.split_distance, s.screen_height), (-1.0, 1.0, 2.0, 0.0, 4.0, 540.0));
        assert!(!s.rescale(540), "once rescaled, as written back");
    }

    #[test]
    fn an_imported_crosshair_is_set_at_the_screens_size_in_one_text() {
        let values = [("cl_crosshair_screen_height", "768"), ("cl_crosshairstyle", "2"), ("cl_crosshair_gap", "0"), ("cl_crosshair_length", "5")].map(|(n, v)| (n, v.to_owned()));
        assert_eq!(import(&values, 1080), "cl_crosshair_screen_height \"1080\"\ncl_crosshairstyle \"2\"\ncl_crosshair_gap \"0\"\ncl_crosshair_length \"7\"\n");
    }

    #[test]
    fn the_dynamic_cross_opens_by_the_spreads_reach_held_softly_under_its_limit() {
        let s = Settings { style: 0, thickness: 2.0, length: 8.0, spread_limit: 0.0, ..settings() };
        let aim = |inaccuracy| Aim { inaccuracy, spread: 0.0, penalty: 0.0, focal: 1000.0, fov: 90.0, recoil: [960.0, 540.0], on_ground: true, ducking: false, speed: 0.0, shots: 0, drawing: false, recoil_magnitude: 0.0 };
        let left_end = |a: f32| rects(&s, &Frame { aim: Some(aim(a)), ..frame() })[0][2];
        // The left bar's last pixel, the one before the opening.
        assert_eq!(left_end(0.02), 960.0 - 20.0 - 1.0, "20 pixels: under the knee at 48");
        let far = left_end(1.0);
        assert!((960.0 - 64.0 - 1.0..960.0 - 48.0 - 1.0).contains(&far), "past the knee, held under 64: {far}");
    }

    #[test]
    fn the_shots_move_the_crosshair_where_they_go_past_a_pixel() {
        let s = Settings { style: 4, thickness: 1.0, gap: 0.0, length: 1.0, outline: 0, ..settings() };
        let aim = |recoil| Aim { inaccuracy: 0.0, spread: 0.0, penalty: 0.0, focal: 1000.0, fov: 90.0, recoil, on_ground: true, ducking: false, speed: 0.0, shots: 0, drawing: false, recoil_magnitude: 0.0 };
        let top = |recoil| rects(&s, &Frame { aim: Some(aim(recoil)), ..frame() })[2];
        // A pixel thick: the column and the row before the centre's.
        assert_eq!(top([960.4, 540.6]), [959.0, 539.0, 959.0, 539.0], "within a pixel: centred");
        assert_eq!(top([960.0, 520.2]), [959.0, 520.0, 959.0, 520.0], "up where the punch throws the shots");
    }

    #[test]
    fn the_half_outline_reaches_only_before_the_shapes() {
        let mut out = Params::default();
        build(&Settings { style: 4, outline: 2, ..settings() }, &frame(), &mut State::default(), &mut out);
        assert!(out.items().iter().all(|i| i.outline == [1.0, 0.0]));
    }
}
