//! Computed panel styles: Panorama's properties parsed from the cascaded declarations, with
//! the text properties inherited.

use crate::css::{Decl, split_top};

/// A colour, straight RGBA in 0..1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color(pub [f32; 4]);

impl Color {
    pub const WHITE: Color = Color([1.0; 4]);
    pub const TRANSPARENT: Color = Color([0.0; 4]);
}

/// A length: pixels or a percentage of a reference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Len {
    Px(f32),
    Percent(f32),
}

impl Len {
    pub fn of(self, reference: f32) -> f32 {
        match self {
            Len::Px(v) => v,
            Len::Percent(p) => reference * p / 100.0,
        }
    }
}

/// A panel's width or height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Size {
    /// `fit-children` (the default): its content.
    Fit,
    Len(Len),
    /// `fill-parent-flow(weight)`: a share of what the parent's flow leaves, else the parent.
    Fill(f32),
    /// `width-percentage(p)` / `height-percentage(p)`: of its own other dimension.
    OfOther(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    None,
    Right,
    Left,
    Down,
    Up,
    /// `right-wrap`: rows left to right, a new row below when one is full.
    RightWrap,
    /// `down-wrap`: columns top to bottom, a new column to the right when one is full.
    DownWrap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

/// A background: a colour or a gradient (end points as fractions of the panel).
#[derive(Debug, Clone, PartialEq)]
pub enum Fill {
    Color(Color),
    Linear { from: (f32, f32), to: (f32, f32), stops: Vec<(f32, Color)> },
    Radial { center: (f32, f32), radius: (f32, f32), stops: Vec<(f32, Color)> },
}

/// One transform function.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    Translate(Len, Len),
    Scale(f32, f32),
    Rotate(f32),
}

/// A transition or animation's easing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Timing {
    Linear,
    /// `cubic-bezier(x1, y1, x2, y2)` (`ease`, `ease-in`, `ease-out`, `ease-in-out` are ones).
    Bezier(f32, f32, f32, f32),
}

/// One `transition-property` with its duration, easing and delay.
#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    pub property: String,
    pub duration: f32,
    pub timing: Timing,
    pub delay: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

/// `animation-*`: a `@keyframes` run.
#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    pub name: String,
    pub duration: f32,
    pub timing: Timing,
    /// `infinite` is `f32::INFINITY`.
    pub iterations: f32,
    pub direction: Direction,
    pub delay: f32,
    /// `animation-fill-mode`: its last frame holds once it ends (`forwards`), its first while it
    /// waits for its delay (`backwards`); `both` for both.
    pub forwards: bool,
    pub backwards: bool,
}

/// `text-shadow` / `img-shadow` (`x y blur strength colour`) and `box-shadow` (its shape, then
/// `colour x y blur spread`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub strength: f32,
    pub spread: f32,
    pub color: Color,
    pub shape: ShadowShape,
}

/// A `box-shadow`'s shape, as `panorama.dll`'s parser numbers them (`CStylePropertyBoxShadow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowShape {
    /// Behind the whole box (the default).
    Fill = 0,
    /// Within the box: an inner shadow or glow.
    Inset = 1,
    /// Outside the box only.
    Hollow = 2,
}

/// `-s2-mix-blend-mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blend {
    Normal,
    /// `additive` (and `screen`, close to it over the dark world).
    Additive,
}

/// One dimension of `background-size`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BgSize {
    Auto,
    Len(Len),
    Contain,
    Cover,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    pub width: Size,
    pub height: Size,
    /// `min-width` / `min-height` / `max-width` / `max-height`.
    pub min_width: Option<Len>,
    pub min_height: Option<Len>,
    pub max_width: Option<Len>,
    pub max_height: Option<Len>,
    /// Top, right, bottom, left.
    pub margin: [f32; 4],
    /// The sides of the margin given in percent (of the room the parent gives: its width for
    /// left and right, its height for top and bottom), their `margin` then 0.
    pub margin_percent: [f32; 4],
    pub padding: [f32; 4],
    pub flow: Flow,
    pub halign: Align,
    pub valign: Align,
    pub x: Len,
    pub y: Len,
    pub visible: bool,
    pub opacity: f32,
    pub wash: Option<Color>,
    pub brightness: f32,
    pub saturation: f32,
    /// `blur: gaussian(…)`'s deviation: the panel and its children blurred.
    pub blur: f32,
    pub background: Option<Fill>,
    pub background_image: Option<String>,
    /// `background-size` (none given: stretched over the panel).
    pub background_size: Option<(BgSize, BgSize)>,
    pub background_position: (Len, Len),
    /// Each of `background_position`'s offsets is from the far edge (`right 32px`).
    pub background_from_end: (bool, bool),
    pub background_repeat: bool,
    pub background_img_opacity: f32,
    /// Each side's border (top, right, bottom, left): width and colour.
    pub border: [Option<(f32, Color)>; 4],
    /// Each corner's horizontal and vertical radius (of the box's width and height where in
    /// percent): top left, top right, bottom right, bottom left.
    pub radii: [[Len; 2]; 4],
    pub transform: Vec<Op>,
    /// `pre-transform-scale2d` / `pre-transform-rotate2d`, before `transform`.
    pub pre_transform: Vec<Op>,
    pub origin: (Len, Len),
    pub z_index: f32,
    pub opacity_mask: Option<String>,
    /// `overflow: squish` (the default), across and down: children bigger than the panel are
    /// sized down to it.
    pub squish: [bool; 2],
    /// `overflow: clip` / `scroll`, across and down: what the children draw is cut at the
    /// panel's sides there.
    pub clip: [bool; 2],
    /// `clip: radial(x y, start, sweep)`: only the sector from `start` degrees (0 up, clockwise)
    /// `sweep` degrees round the point shows of the panel and its children.
    pub radial_clip: Option<(Len, Len, f32, f32)>,
    /// `clip: rect(top, right, bottom, left)`: only that box of the panel (its edges from the
    /// panel's top left) shows, its children's drawing too.
    pub rect_clip: Option<[Len; 4]>,
    /// `ignore-parent-flow: true`: placed in the parent by its alignment alone, outside its
    /// flow (and its size).
    pub ignore_flow: bool,
    /// `overflow: … scroll` (the second value, vertical): the children lay out as tall as they
    /// are and scroll within the panel.
    pub scroll_y: bool,
    pub blend: Blend,
    /// `tooltip-position`: the sides of the panel its tooltip is tried at, in order (1 left,
    /// 2 top, 3 right, 4 bottom; 0 none given: [`Style::tooltip_sides`]).
    pub tooltip_position: [u8; 4],
    /// `tooltip-body-position`, `tooltip-arrow-position`: where along the panel the tooltip's
    /// body and its arrow go (across, down).
    pub tooltip_body: [Len; 2],
    pub tooltip_arrow: [Len; 2],
    /// `world-blur`: the world behind it shows blurred.
    pub world_blur: bool,
    pub img_shadow: Option<Shadow>,
    pub box_shadow: Option<Shadow>,
    pub transitions: Vec<Transition>,
    /// `animation-name`'s runs, each with the other lists' values at its index.
    pub animations: Vec<Animation>,
    // Inherited.
    pub color: Color,
    pub font_family: String,
    pub font_size: f32,
    pub font_weight: u16,
    pub italic: bool,
    /// `font-stretch: condensed`: the condensed face of the family.
    pub condensed: bool,
    pub text_align: Align,
    pub letter_spacing: f32,
    pub uppercase: bool,
    pub shrink: bool,
    /// `text-overflow: shrink min( 14px )`: the smallest size it shrinks to.
    pub shrink_min: f32,
    /// `text-overflow: ellipsis`, a label's default ("We default to ellipsis, which is contrary
    /// to the normal CSS spec", `panorama.dll`'s property reference): text too long for the
    /// label ends in `…` (after shrinking as far as it may, with `shrink min( … ) ellipsis`).
    pub ellipsis: bool,
    /// `white-space: nowrap`: the text stays on one line.
    pub nowrap: bool,
    pub text_shadow: Option<Shadow>,
}

impl Style {
    /// The border all four sides share (drawn as one rounded outline), if they share one.
    pub fn uniform_border(&self) -> Option<(f32, Color)> {
        let first = self.border[0]?;
        self.border.iter().all(|b| *b == Some(first)).then_some(first)
    }

    /// Each side's border width (top, right, bottom, left).
    pub fn border_widths(&self) -> [f32; 4] {
        self.border.map(|b| b.map_or(0.0, |(w, _)| w))
    }

    /// What its children draw is cut at its box: `overflow: clip` / `scroll`, or rounded corners
    /// (`border-radius` "clipping background image/color and contents", Panorama's property
    /// reference in `panorama.dll` says; cut to the box here, its corners left square).
    pub fn clips(&self) -> bool {
        self.clip != [false; 2] || self.rounded()
    }

    /// The sides its tooltip is tried at, those not given filled in as `panorama.dll` fills
    /// them (`sub_180180CC0`): the right first, then the side across, then the others.
    pub fn tooltip_sides(&self) -> [u8; 4] {
        let across = |side: u8| match side {
            1 => 3,
            3 => 1,
            2 => 4,
            _ => 2,
        };
        let [mut a, mut b, mut c, mut d] = self.tooltip_position;
        if a == 0 {
            a = 3;
        }
        if b == 0 || b == a {
            b = across(a);
        }
        if c == 0 || c == a || c == b {
            c = match (a, b) {
                (1, 3) | (3, 1) => 4,
                (2, 4) | (4, 2) => 3,
                _ => across(a),
            };
        }
        if d == 0 || d == a || d == b || d == c {
            // What is left of 1 2 3 4 with those taken out, each by the last put in its place.
            let (mut left, mut n) = ([1u8, 2, 3, 4], 4);
            for taken in [a, b, c] {
                if let Some(k) = left[..n].iter().position(|s| *s == taken) {
                    n -= 1;
                    left[k] = left[n];
                }
            }
            d = left[0];
        }
        [a, b, c, d]
    }

    fn rounded(&self) -> bool {
        self.radii.iter().flatten().any(|r| r.of(1.0) > 0.0)
    }

    /// The margins (top, right, bottom, left) within the `width` × `height` its parent gives.
    pub fn margins(&self, width: f32, height: f32) -> [f32; 4] {
        [0, 1, 2, 3].map(|k| self.margin[k] + self.margin_percent[k] * if k % 2 == 0 { height } else { width } / 100.0)
    }

    /// The corners' radii (`[horizontal, vertical]`: top left, top right, bottom right, bottom
    /// left) on a box of `w` × `h`, shrunk together where two on a side are longer than it.
    pub fn corner_radii(&self, w: f32, h: f32) -> [[f32; 2]; 4] {
        let mut r = self.radii.map(|[x, y]| [x.of(w).max(0.0), y.of(h).max(0.0)]);
        let fit = |side: f32, a: f32, b: f32| if a + b > side && a + b > 0.0 { side / (a + b) } else { 1.0 };
        let f = fit(w, r[0][0], r[1][0]).min(fit(w, r[3][0], r[2][0])).min(fit(h, r[0][1], r[3][1])).min(fit(h, r[1][1], r[2][1]));
        if f < 1.0 {
            for c in &mut r {
                *c = [c[0] * f.max(0.0), c[1] * f.max(0.0)];
            }
        }
        r
    }

    /// The box of `r` (the panel's) that it and its children's drawing show within, if they are
    /// cut: its own box where it [`clips`](Style::clips), within that its `clip: rect(…)`.
    pub fn cut(&self, r: crate::tree::Rect) -> Option<crate::tree::Rect> {
        let Some([t, right, b, l]) = self.rect_clip else {
            // Cut across only, or down only (`overflow: clip noclip`): unbounded the other way.
            const FAR: f32 = 1.0e7;
            return self.clips().then(|| match (self.rounded(), self.clip) {
                (false, [true, false]) => crate::tree::Rect { y: r.y - FAR, h: r.h + 2.0 * FAR, ..r },
                (false, [false, true]) => crate::tree::Rect { x: r.x - FAR, w: r.w + 2.0 * FAR, ..r },
                _ => r,
            });
        };
        let (x0, y0) = (r.x + l.of(r.w), r.y + t.of(r.h));
        let (x1, y1) = (r.x + right.of(r.w), r.y + b.of(r.h));
        Some(crate::tree::Rect { x: x0.max(r.x), y: y0.max(r.y), w: (x1.min(r.x + r.w) - x0.max(r.x)).max(0.0), h: (y1.min(r.y + r.h) - y0.max(r.y)).max(0.0) })
    }

    /// The style of a panel whose parent's is `parent`, before its own declarations.
    fn initial(parent: Option<&Style>) -> Style {
        let p = parent.cloned().unwrap_or_else(Style::initial_box);
        Style {
            color: p.color,
            font_family: p.font_family,
            font_size: p.font_size,
            font_weight: p.font_weight,
            italic: p.italic,
            condensed: p.condensed,
            text_align: p.text_align,
            letter_spacing: p.letter_spacing,
            uppercase: p.uppercase,
            nowrap: p.nowrap,
            text_shadow: p.text_shadow,
            ..Style::initial_box()
        }
    }

    fn initial_box() -> Style {
        Style {
            width: Size::Fit,
            height: Size::Fit,
            min_width: None,
            min_height: None,
            max_width: None,
            max_height: None,
            margin: [0.0; 4],
            margin_percent: [0.0; 4],
            padding: [0.0; 4],
            flow: Flow::None,
            halign: Align::Start,
            valign: Align::Start,
            x: Len::Px(0.0),
            y: Len::Px(0.0),
            visible: true,
            opacity: 1.0,
            wash: None,
            brightness: 1.0,
            saturation: 1.0,
            blur: 0.0,
            background: None,
            background_image: None,
            background_size: None,
            background_position: (Len::Percent(0.0), Len::Percent(0.0)),
            background_from_end: (false, false),
            background_repeat: true,
            background_img_opacity: 1.0,
            border: [None; 4],
            radii: [[Len::Px(0.0); 2]; 4],
            transform: Vec::new(),
            pre_transform: Vec::new(),
            origin: (Len::Percent(50.0), Len::Percent(50.0)),
            z_index: 0.0,
            opacity_mask: None,
            squish: [true; 2],
            clip: [false; 2],
            radial_clip: None,
            rect_clip: None,
            ignore_flow: false,
            scroll_y: false,
            blend: Blend::Normal,
            tooltip_position: [0; 4],
            tooltip_body: [Len::Percent(50.0); 2],
            tooltip_arrow: [Len::Percent(50.0); 2],
            world_blur: false,
            img_shadow: None,
            box_shadow: None,
            transitions: Vec::new(),
            animations: Vec::new(),
            color: Color::WHITE,
            font_family: "Stratum2".to_owned(),
            font_size: 16.0,
            font_weight: 400,
            italic: false,
            condensed: false,
            text_align: Align::Start,
            letter_spacing: 0.0,
            uppercase: false,
            shrink: false,
            shrink_min: 0.0,
            ellipsis: true,
            nowrap: false,
            text_shadow: None,
        }
    }

    /// The computed style from the cascaded declarations, in order (later wins).
    pub fn compute<'a>(decls: impl Iterator<Item = &'a Decl>, parent: Option<&Style>) -> Style {
        let mut s = Style::initial(parent);
        // The transition lists pair up by index, whichever rule set each; so do the animation
        // lists, their names giving how many runs there are.
        let (mut props, mut durations, mut timings, mut delays) = (Vec::new(), vec![0.0], vec![Timing::EASE], vec![0.0]);
        let mut names: Vec<String> = Vec::new();
        let (mut a_durations, mut a_timings, mut a_iterations, mut a_delays) = (vec![0.0], vec![Timing::EASE], vec![1.0], vec![0.0]);
        let (mut a_directions, mut a_fills) = (vec![Direction::Normal], vec![(false, false)]);
        for d in decls {
            let v = d.value.trim();
            match d.name.as_str() {
                "transition-property" => props = split_top(v, ',').into_iter().map(|p| p.trim().to_owned()).filter(|p| !p.is_empty() && p != "none").collect(),
                "transition-duration" => durations = split_top(v, ',').into_iter().filter_map(seconds).collect(),
                "transition-timing-function" => timings = split_top(v, ',').into_iter().filter_map(timing).collect(),
                "transition-delay" => delays = split_top(v, ',').into_iter().filter_map(seconds).collect(),
                "animation-name" => names = split_top(v, ',').into_iter().map(|n| n.trim().trim_matches(['"', '\'']).to_owned()).collect(),
                "animation-duration" => replace(&mut a_durations, v, seconds),
                "animation-timing-function" => replace(&mut a_timings, v, timing),
                "animation-iteration-count" => replace(&mut a_iterations, v, |n| if n.trim() == "infinite" { Some(f32::INFINITY) } else { number(n) }),
                "animation-delay" => replace(&mut a_delays, v, seconds),
                "animation-direction" => replace(&mut a_directions, v, direction),
                "animation-fill-mode" => replace(&mut a_fills, v, fill_mode),
                name => s.apply(name, v),
            }
        }
        let at = |list: &[f32], i: usize| if list.is_empty() { 0.0 } else { list[i % list.len()] };
        s.transitions = props
            .into_iter()
            .enumerate()
            .map(|(i, property)| Transition { property, duration: at(&durations, i), timing: if timings.is_empty() { Timing::EASE } else { timings[i % timings.len()] }, delay: at(&delays, i) })
            .collect();
        s.animations = names
            .into_iter()
            .enumerate()
            .filter(|(_, name)| !name.is_empty() && name != "none")
            .map(|(i, name)| {
                let (forwards, backwards) = a_fills[i % a_fills.len()];
                let (duration, timing, iterations) = (a_durations[i % a_durations.len()], a_timings[i % a_timings.len()], a_iterations[i % a_iterations.len()]);
                Animation { name, duration, timing, iterations, direction: a_directions[i % a_directions.len()], delay: a_delays[i % a_delays.len()], forwards, backwards }
            })
            .filter(|a| a.duration > 0.0)
            .collect();
        s
    }

    /// One declaration; unknown properties and values are left alone.
    pub fn apply(&mut self, name: &str, value: &str) {
        let v = value.trim();
        match name {
            "width" => self.width = size(v, "height-percentage").unwrap_or(self.width),
            "height" => self.height = size(v, "width-percentage").unwrap_or(self.height),
            "min-width" => self.min_width = len(v).or(self.min_width),
            "min-height" => self.min_height = len(v).or(self.min_height),
            "max-width" => self.max_width = len(v).or(self.max_width),
            "max-height" => self.max_height = len(v).or(self.max_height),
            "margin" => {
                if let Some(sides) = dimensions(v) {
                    for (k, side) in sides.into_iter().enumerate() {
                        self.set_margin(k, side);
                    }
                }
            }
            "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
                if let Some((side, _)) = ui_length(v) {
                    self.set_margin(["margin-top", "margin-right", "margin-bottom", "margin-left"].iter().position(|n| *n == name).unwrap_or(0), side);
                }
            }
            // A side in percent (of the panel's own box, `panorama.dll` `sub_18019FCA0`) is
            // not laid out here: none.
            "padding" => {
                if let Some(sides) = dimensions(v) {
                    self.padding = sides.map(|side| if let Len::Px(p) = side { p } else { 0.0 });
                }
            }
            "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
                if let Some((side, _)) = ui_length(v) {
                    let k = ["padding-top", "padding-right", "padding-bottom", "padding-left"].iter().position(|n| *n == name).unwrap_or(0);
                    self.padding[k] = if let Len::Px(p) = side { p } else { 0.0 };
                }
            }
            "flow-children" => {
                self.flow = match v {
                    "right" => Flow::Right,
                    "right-wrap" => Flow::RightWrap,
                    "left" | "left-wrap" => Flow::Left,
                    "down" => Flow::Down,
                    "down-wrap" => Flow::DownWrap,
                    "up" | "up-wrap" => Flow::Up,
                    _ => Flow::None,
                }
            }
            "horizontal-align" => self.halign = align(v).unwrap_or(self.halign),
            "vertical-align" => self.valign = align(v).unwrap_or(self.valign),
            // `align: <horizontal> <vertical>`.
            "align" => {
                let mut parts = v.split_whitespace();
                if let (Some(h), Some(vv)) = (parts.next().and_then(align), parts.next().and_then(align)) {
                    (self.halign, self.valign) = (h, vv);
                }
            }
            "x" => self.x = len(v).unwrap_or(self.x),
            "y" => self.y = len(v).unwrap_or(self.y),
            "position" => {
                let parts: Vec<&str> = v.split_whitespace().collect();
                if let (Some(x), Some(y)) = (parts.first().and_then(|p| len(p)), parts.get(1).and_then(|p| len(p))) {
                    (self.x, self.y) = (x, y);
                }
            }
            "visibility" => self.visible = v != "collapse",
            "opacity" => set(&mut self.opacity, v.parse::<f32>().ok().map(|o| o.clamp(0.0, 1.0))),
            "wash-color" => self.wash = if v == "none" { None } else { color(v).or(self.wash) },
            "brightness" => set(&mut self.brightness, v.parse().ok()),
            "background-color" => self.background = fill(v),
            "background-image" => self.background_image = url(v),
            "border" => self.border = [border(v); 4],
            "border-top" => self.border[0] = border(v),
            "border-right" => self.border[1] = border(v),
            "border-bottom" => self.border[2] = border(v),
            "border-left" => self.border[3] = border(v),
            // The longhands set every side's part, the others kept (a colour without a border
            // yet is a border of no width, a width without a colour the text's colour's).
            "border-width" => {
                if let Some(w) = dimensions(v).map(|w| w.map(|w| if let Len::Px(p) = w { p } else { 0.0 })) {
                    for (side, w) in self.border.iter_mut().zip(w) {
                        *side = Some((w, side.map_or(self.color, |(_, c)| c)));
                    }
                }
            }
            "border-color" => {
                if let Some(c) = color(v) {
                    for side in &mut self.border {
                        *side = Some((side.map_or(0.0, |(w, _)| w), c));
                    }
                }
            }
            "border-style" => {
                if matches!(v, "none" | "hidden") {
                    self.border = [None; 4];
                }
            }
            "border-radius" => self.radii = radii(v).unwrap_or(self.radii),
            // `horizontal [vertical]`.
            "border-top-left-radius" | "border-top-right-radius" | "border-bottom-right-radius" | "border-bottom-left-radius" => {
                if let Some((x, rest)) = ui_length(v) {
                    let k = ["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius"].iter().position(|n| *n == name).unwrap_or(0);
                    self.radii[k] = [x, ui_length(rest).map_or(x, |(y, _)| y)];
                }
            }
            "transform" => self.transform = transform(v),
            "transform-origin" => {
                let parts: Vec<&str> = v.split_whitespace().collect();
                if let (Some(x), Some(y)) = (parts.first().and_then(|p| len(p)), parts.get(1).and_then(|p| len(p))) {
                    self.origin = (x, y);
                }
            }
            "z-index" => set(&mut self.z_index, v.parse().ok()),
            "ignore-parent-flow" => self.ignore_flow = v == "true",
            "clip" => {
                self.radial_clip = call(v, "radial").and_then(|a| {
                    let parts: Vec<&str> = a.split(',').map(str::trim).collect();
                    let mut at = parts.first()?.split_whitespace().map(len);
                    let (x, y) = (at.next()??, at.next()??);
                    let deg = |s: &&str| number(s.trim_end_matches("deg"));
                    Some((x, y, deg(parts.get(1)?)?, deg(parts.get(2)?)?))
                });
                self.rect_clip = call(v, "rect").and_then(|a| a.split(',').map(len).collect::<Option<Vec<Len>>>()?.try_into().ok());
            }
            "opacity-mask" => self.opacity_mask = url(v),
            "overflow" => {
                // One value for both directions, else across then down (`panorama.dll`
                // `sub_18018DB90`).
                let mut axes = v.split_whitespace();
                let x = axes.next().unwrap_or_default();
                let y = axes.next().unwrap_or(x);
                if [x, y].iter().all(|a| matches!(*a, "squish" | "clip" | "scroll" | "noclip")) {
                    self.squish = [x == "squish", y == "squish"];
                    self.clip = [matches!(x, "clip" | "scroll"), matches!(y, "clip" | "scroll")];
                    self.scroll_y = y == "scroll";
                }
            }
            "color" => self.color = color(v).unwrap_or(self.color),
            "font-family" => self.font_family = v.to_owned(),
            "font-size" => set(&mut self.font_size, px(v)),
            // The font's words are looked for anywhere in the value, in `panorama.dll`'s order
            // (`CStylePropertyFont`): `lighter` is light, `italics` italic.
            "font-weight" => set(&mut self.font_weight, font_weight(v)),
            "font-style" => {
                let v = v.to_ascii_lowercase();
                self.italic = if v.contains("normal") { false } else if v.contains("italic") { true } else { self.italic };
            }
            "font-stretch" => {
                let v = v.to_ascii_lowercase();
                self.condensed = if v.contains("normal") { false } else if v.contains("condensed") { true } else { self.condensed && !v.contains("expanded") };
            }
            "text-align" => self.text_align = align(v).unwrap_or(self.text_align),
            "letter-spacing" => set(&mut self.letter_spacing, px(v)),
            "text-transform" => self.uppercase = v == "uppercase",
            // `clip`, `noclip`, `ellipsis`, `shrink`, or `shrink min( 14px ) ellipsis`: shrunk no
            // smaller, then cut.
            "text-overflow" => {
                (self.shrink, self.ellipsis) = (v.starts_with("shrink"), v.ends_with("ellipsis"));
                self.shrink_min = v.find("min(").and_then(|at| v[at + 4..].split(')').next()).and_then(px).unwrap_or(0.0);
            }
            "white-space" => self.nowrap = v == "nowrap",
            "saturation" => set(&mut self.saturation, number(v)),
            "blur" => self.blur = call(v, "gaussian").or_else(|| call(v, "mipmapgaussian")).and_then(|a| a.split(',').next().and_then(number)).unwrap_or(0.0),
            "background-size" => {
                let parts: Vec<BgSize> = v
                    .split_whitespace()
                    .filter_map(|p| match p {
                        "auto" => Some(BgSize::Auto),
                        "contain" => Some(BgSize::Contain),
                        "cover" => Some(BgSize::Cover),
                        p => len(p).map(BgSize::Len),
                    })
                    .collect();
                self.background_size = match parts.as_slice() {
                    [BgSize::Contain | BgSize::Cover] => Some((parts[0], parts[0])),
                    [w] => Some((*w, BgSize::Auto)),
                    [w, h, ..] => Some((*w, *h)),
                    [] => self.background_size,
                };
            }
            "background-position" => {
                if let Some((x, y)) = background_position(v) {
                    (self.background_position, self.background_from_end) = ((x.0, y.0), (x.1, y.1));
                }
            }
            "background-repeat" => self.background_repeat = v != "no-repeat",
            "background-img-opacity" => set(&mut self.background_img_opacity, number(v)),
            "pre-transform-scale2d" => {
                let n: Vec<f32> = v.split(',').filter_map(number).collect();
                self.pre_transform.retain(|op| !matches!(op, Op::Scale(..)));
                if let Some(&sx) = n.first() {
                    self.pre_transform.push(Op::Scale(sx, n.get(1).copied().unwrap_or(sx)));
                }
            }
            "pre-transform-rotate2d" => {
                self.pre_transform.retain(|op| !matches!(op, Op::Rotate(..)));
                if let Some(deg) = number(v.trim_end_matches("deg")) {
                    self.pre_transform.push(Op::Rotate(deg));
                }
            }
            "-s2-mix-blend-mode" => self.blend = if matches!(v, "additive" | "screen") { Blend::Additive } else { Blend::Normal },
            "world-blur" => self.world_blur = v != "none",
            "text-shadow" => self.text_shadow = shadow(v),
            "img-shadow" => self.img_shadow = shadow(v),
            "box-shadow" => self.box_shadow = shadow(v),
            // Up to four of `left`, `top`, `right`, `bottom` (`panorama.dll` `sub_180180A50`).
            "tooltip-position" => {
                let sides: Option<Vec<u8>> = v.split([' ', ',', ')', '(', ';']).filter(|t| !t.is_empty()).map(|t| ["left", "top", "right", "bottom"].iter().position(|s| t.eq_ignore_ascii_case(s)).map(|k| k as u8 + 1)).collect();
                if let Some(sides) = sides.filter(|s| s.len() <= 4) {
                    self.tooltip_position = [0, 1, 2, 3].map(|k| sides.get(k).copied().unwrap_or(0));
                }
            }
            // `across [down]` (`sub_180180860`).
            "tooltip-body-position" | "tooltip-arrow-position" => {
                if let Some((x, rest)) = ui_length(v) {
                    let at = [x, ui_length(rest).map_or(x, |(y, _)| y)];
                    if name == "tooltip-body-position" { self.tooltip_body = at } else { self.tooltip_arrow = at }
                }
            }
            _ => {}
        }
    }

    fn set_margin(&mut self, side: usize, v: Len) {
        (self.margin[side], self.margin_percent[side]) = match v {
            Len::Px(p) => (p, 0.0),
            Len::Percent(p) => (0.0, p),
        };
    }
}

impl Timing {
    pub const EASE: Timing = Timing::Bezier(0.25, 0.1, 0.25, 1.0);

    /// The eased progress at `t` in 0..1.
    pub fn at(self, t: f32) -> f32 {
        let Timing::Bezier(x1, y1, x2, y2) = self else { return t };
        // x(s) = t for s by bisection (x is monotonic), then y(s).
        let bez = |a: f32, b: f32, s: f32| 3.0 * a * s * (1.0 - s) * (1.0 - s) + 3.0 * b * s * s * (1.0 - s) + s * s * s;
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..24 {
            let mid = (lo + hi) / 2.0;
            if bez(x1, x2, mid) < t {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        bez(y1, y2, (lo + hi) / 2.0)
    }
}

/// `0.2s`, `.25s`, `150ms`.
fn seconds(v: &str) -> Option<f32> {
    let v = v.trim();
    match v.strip_suffix("ms") {
        Some(ms) => number(ms).map(|m| m / 1000.0),
        None => number(v.trim_end_matches('s')),
    }
}

fn timing(v: &str) -> Option<Timing> {
    Some(match v.trim() {
        "linear" => Timing::Linear,
        "ease" => Timing::EASE,
        "ease-in" => Timing::Bezier(0.42, 0.0, 1.0, 1.0),
        "ease-out" => Timing::Bezier(0.0, 0.0, 0.58, 1.0),
        "ease-in-out" => Timing::Bezier(0.42, 0.0, 0.58, 1.0),
        v => {
            let n: Vec<f32> = call(v, "cubic-bezier")?.split(',').filter_map(number).collect();
            match n.as_slice() {
                [a, b, c, d] => Timing::Bezier(*a, *b, *c, *d),
                _ => return None,
            }
        }
    })
}

fn direction(v: &str) -> Option<Direction> {
    Some(match v.trim() {
        "normal" => Direction::Normal,
        "reverse" => Direction::Reverse,
        "alternate" => Direction::Alternate,
        "alternate-reverse" => Direction::AlternateReverse,
        _ => return None,
    })
}

/// `animation-fill-mode`: whether the run holds its end, and its start.
fn fill_mode(v: &str) -> Option<(bool, bool)> {
    Some(match v.trim() {
        "none" => (false, false),
        "forwards" => (true, false),
        "backwards" => (false, true),
        "both" => (true, true),
        _ => return None,
    })
}

/// `v`'s comma list, each item read with `read`, into `list`; left as it was when none reads.
fn replace<T>(list: &mut Vec<T>, v: &str, read: impl Fn(&str) -> Option<T>) {
    let items: Vec<T> = split_top(v, ',').into_iter().filter_map(read).collect();
    if !items.is_empty() {
        *list = items;
    }
}

/// A shadow: lengths are `x y blur spread`, a bare number the strength, then a colour (in any
/// order), a box shadow's shape (`fill`, `inset`, `hollow`) too; `none` for none.
fn shadow(v: &str) -> Option<Shadow> {
    if v == "none" {
        return None;
    }
    let (mut lens, mut strength, mut c, mut shape) = (Vec::new(), 1.0, None, ShadowShape::Fill);
    for part in split_top(v, ' ').into_iter().map(str::trim).filter(|p| !p.is_empty()) {
        if let Some(named) = [("fill", ShadowShape::Fill), ("inset", ShadowShape::Inset), ("hollow", ShadowShape::Hollow)].iter().find(|(n, _)| part.eq_ignore_ascii_case(n)) {
            shape = named.1;
        } else if let Some(px) = part.strip_suffix("px").and_then(number) {
            lens.push(px);
        } else if let Some(n) = number(part) {
            strength = n;
        } else if let Some(col) = color(part) {
            c = Some(col);
        }
    }
    let at = |i: usize| lens.get(i).copied().unwrap_or(0.0);
    Some(Shadow { x: at(0), y: at(1), blur: at(2), strength, spread: at(3), color: c.unwrap_or(Color([0.0, 0.0, 0.0, 1.0])), shape })
}

/// `font-weight` as `panorama.dll` reads it: the first of its words found in the value.
fn font_weight(v: &str) -> Option<u16> {
    let v = v.to_ascii_lowercase();
    [("normal", 400), ("medium", 500), ("semi-bold", 600), ("bold", 700), ("black", 900), ("thin", 100), ("light", 300)].into_iter().find(|(word, _)| v.contains(word)).map(|(_, weight)| weight)
}

fn set<T>(slot: &mut T, value: Option<T>) {
    if let Some(v) = value {
        *slot = v;
    }
}

fn number(v: &str) -> Option<f32> {
    v.trim().parse().ok()
}

pub(crate) fn len(v: &str) -> Option<Len> {
    let v = v.trim();
    if let Some(p) = v.strip_suffix('%') {
        number(p).map(Len::Percent)
    } else if let Some(p) = v.strip_suffix("px") {
        number(p).map(Len::Px)
    } else {
        number(v).map(Len::Px)
    }
}

fn px(v: &str) -> Option<f32> {
    match len(v)? {
        Len::Px(p) => Some(p),
        Len::Percent(_) => None,
    }
}

/// `name( args )`'s arguments.
fn call<'a>(v: &'a str, name: &str) -> Option<&'a str> {
    let rest = v.trim().strip_prefix(name)?.trim_start().strip_prefix('(')?;
    rest.strip_suffix(')').map(str::trim)
}

/// A width or a height as `panorama.dll` reads one (`sub_18014D000`): a length, `fit-children`,
/// `fill-parent-flow( weight )`, or a share of the other dimension — `of_other`
/// (`height-percentage` for a width), its share in percent (`height-percentage( 100 )`, the
/// progress bar's icon's, is read and changes nothing).
fn size(v: &str, of_other: &str) -> Option<Size> {
    if v == "fit-children" {
        return Some(Size::Fit);
    }
    if let Some(args) = call(v, "fill-parent-flow") {
        return Some(Size::Fill(number(args).unwrap_or(1.0)));
    }
    if let Some(args) = call(v, of_other) {
        return args.trim().strip_suffix('%').and_then(number).map(|percent| Size::OfOther(percent / 100.0));
    }
    len(v).map(Size::Len)
}

/// An offset, and whether it is from the far edge.
type Edge = (Len, bool);

/// `background-position`: each axis's offset and whether it is from the far edge — keywords
/// (`left`, `center`, `right`, `top`, `bottom`), each maybe followed by an offset from that edge
/// (`right 32px 50%`), or lengths (horizontal, then vertical).
fn background_position(v: &str) -> Option<(Edge, Edge)> {
    let tokens: Vec<&str> = v.split_whitespace().collect();
    let (mut x, mut y): (Option<Edge>, Option<Edge>) = (None, None);
    let mut k = 0;
    while k < tokens.len() {
        let t = tokens[k];
        let offset = tokens.get(k + 1).and_then(|n| len(n)).filter(|_| matches!(t, "left" | "right" | "top" | "bottom"));
        let edge = |from_end: bool| offset.map_or(if from_end { (Len::Percent(100.0), false) } else { (Len::Percent(0.0), false) }, |o| (o, from_end));
        match t {
            "left" => x = Some(edge(false)),
            "right" => x = Some(edge(true)),
            "top" => y = Some(edge(false)),
            "bottom" => y = Some(edge(true)),
            "center" if x.is_none() => x = Some((Len::Percent(50.0), false)),
            "center" => y = Some((Len::Percent(50.0), false)),
            t => {
                let l = (len(t)?, false);
                if x.is_none() { x = Some(l) } else { y = Some(l) }
            }
        }
        k += if offset.is_some() { 2 } else { 1 };
    }
    let x = x?;
    Some((x, y.unwrap_or(if tokens.len() == 1 { x } else { (Len::Percent(50.0), false) })))
}

/// A length as `panorama.dll`'s parser reads one (`sub_18014D400`), and what follows it: past
/// white space, up to the next space, `,`, `)` or `;` — `N%`, `Npx` or a lone `0`.
pub(crate) fn ui_length(v: &str) -> Option<(Len, &str)> {
    let v = v.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (token, rest) = v.split_at(v.find([' ', ',', ')', ';']).unwrap_or(v.len()));
    let plain = |n: &str| {
        let digits = n.strip_prefix('-').unwrap_or(n);
        (!n.is_empty() && digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') && digits.matches('.').count() <= 1).then(|| n.parse::<f32>().ok()).flatten()
    };
    let l = match (token.strip_suffix('%'), token.strip_suffix("px")) {
        (Some(n), _) => Len::Percent(plain(n)?),
        (_, Some(n)) => Len::Px(plain(n)?),
        _ if token == "0" => Len::Px(0.0),
        _ => return None,
    };
    Some((l, rest))
}

/// `margin` / `padding` (top, right, bottom, left) as `panorama.dll` reads them
/// (`CStylePropertyDimensionsBase`): one to four lengths, those missing — or past one that does
/// not read, a `,` after one too — taken from the side across (all four from the first alone).
fn dimensions(v: &str) -> Option<[Len; 4]> {
    let (top, rest) = ui_length(v)?;
    let Some((right, rest)) = ui_length(rest) else { return Some([top; 4]) };
    let Some((bottom, rest)) = ui_length(rest) else { return Some([top, right, top, right]) };
    Some([top, right, bottom, ui_length(rest).map_or(right, |(left, _)| left)])
}

/// `border-radius` as `panorama.dll` reads it (`CStylePropertyBorderRadius`): one to four
/// horizontal radii (top left, top right, bottom right, bottom left; those missing from the
/// corner across, all from the first alone), then after a `/` the vertical ones likewise,
/// else the horizontal ones'.
fn radii(v: &str) -> Option<[[Len; 2]; 4]> {
    fn four(v: &str) -> Option<([Len; 4], &str)> {
        let (a, rest) = ui_length(v)?;
        let Some((b, rest)) = ui_length(rest) else { return Some(([a; 4], rest)) };
        let Some((c, rest)) = ui_length(rest) else { return Some(([a, b, a, b], rest)) };
        Some(match ui_length(rest) {
            Some((d, rest)) => ([a, b, c, d], rest),
            None => ([a, b, c, b], rest),
        })
    }
    let (x, rest) = four(v)?;
    let y = rest.trim_start().strip_prefix('/').and_then(four).map_or(x, |(y, _)| y);
    Some([0, 1, 2, 3].map(|k| [x[k], y[k]]))
}

fn align(v: &str) -> Option<Align> {
    // Sheets write `Left` too, and `center_nopixelsnap` (the place not rounded to whole pixels,
    // as none is here).
    Some(match v.to_ascii_lowercase().trim_end_matches("_nopixelsnap") {
        "left" | "top" => Align::Start,
        "center" | "middle" => Align::Center,
        "right" | "bottom" => Align::End,
        _ => return None,
    })
}

fn url(v: &str) -> Option<String> {
    let inner = call(v, "url")?.trim_matches(['"', '\'']);
    Some(inner.strip_prefix("s2r://").unwrap_or(inner).trim_end_matches("_c").to_owned())
}

fn border(v: &str) -> Option<(f32, Color)> {
    let mut width = None;
    let mut c = None;
    for part in split_top(v, ' ').into_iter().filter(|p| !p.is_empty()) {
        if let Some(w) = px(part) {
            width = Some(w);
        } else if let Some(col) = color(part) {
            c = Some(col);
        }
    }
    let width = width?;
    (width > 0.0).then_some((width, c.unwrap_or(Color::WHITE)))
}

pub(crate) fn color(v: &str) -> Option<Color> {
    let v = v.trim();
    if let Some(hex) = v.strip_prefix('#') {
        let digits: Vec<f32> = hex.chars().map(|c| c.to_digit(16).map(|d| d as f32)).collect::<Option<_>>()?;
        let byte = |i: usize| (digits[i] * 16.0 + digits[i + 1]) / 255.0;
        return Some(Color(match digits.len() {
            3 => [digits[0] / 15.0, digits[1] / 15.0, digits[2] / 15.0, 1.0],
            4 => [digits[0] / 15.0, digits[1] / 15.0, digits[2] / 15.0, digits[3] / 15.0],
            6 => [byte(0), byte(2), byte(4), 1.0],
            8 => [byte(0), byte(2), byte(4), byte(6)],
            _ => return None,
        }));
    }
    if let Some(args) = call(v, "hsv-transform") {
        let parts = split_top(args, ',');
        let [c, h, s, v] = parts.as_slice() else { return None };
        return hsv_transform(color(c)?, number(h)?, number(s)?, number(v)?);
    }
    for (name, alpha) in [("rgba", true), ("rgb", false)] {
        if let Some(args) = call(v, name) {
            let n: Vec<f32> = args.split(',').map(number).collect::<Option<_>>()?;
            let a = if alpha { *n.get(3)? } else { 1.0 };
            return Some(Color([n.first()? / 255.0, n.get(1)? / 255.0, n.get(2)? / 255.0, a.clamp(0.0, 1.0)]));
        }
    }
    Some(Color(match v.to_ascii_lowercase().as_str() {
        "white" => [1.0, 1.0, 1.0, 1.0],
        "black" => [0.0, 0.0, 0.0, 1.0],
        "red" => [1.0, 0.0, 0.0, 1.0],
        "green" => [0.0, 0.5, 0.0, 1.0],
        "blue" => [0.0, 0.0, 1.0, 1.0],
        "yellow" => [1.0, 1.0, 0.0, 1.0],
        "orange" => [1.0, 0.65, 0.0, 1.0],
        "gray" | "grey" => [0.5, 0.5, 0.5, 1.0],
        "lightgreen" => [144.0 / 255.0, 238.0 / 255.0, 144.0 / 255.0, 1.0],
        "lime" => [0.0, 1.0, 0.0, 1.0],
        "lightgray" | "lightgrey" => [211.0 / 255.0, 211.0 / 255.0, 211.0 / 255.0, 1.0],
        "darkgray" | "darkgrey" => [169.0 / 255.0, 169.0 / 255.0, 169.0 / 255.0, 1.0],
        "silver" => [192.0 / 255.0, 192.0 / 255.0, 192.0 / 255.0, 1.0],
        "gold" => [1.0, 215.0 / 255.0, 0.0, 1.0],
        "darkred" => [139.0 / 255.0, 0.0, 0.0, 1.0],
        "lightblue" => [173.0 / 255.0, 216.0 / 255.0, 230.0 / 255.0, 1.0],
        "cyan" | "aqua" => [0.0, 1.0, 1.0, 1.0],
        "magenta" | "fuchsia" => [1.0, 0.0, 1.0, 1.0],
        "transparent" | "none" => [0.0; 4],
        _ => return None,
    }))
}

/// `hsv-transform( c, hue, saturation, value )` as Panorama's parser makes it: `c`'s linear
/// channels in HSV, the hue turned by `hue` degrees, the saturation and value scaled (at most
/// 1), back to sRGB bytes; the alpha kept. `None` past its limits (`|hue|` over 360, a negative
/// scale).
fn hsv_transform(c: Color, hue: f32, saturation: f32, value: f32) -> Option<Color> {
    if hue.abs() > 360.0 || saturation < 0.0 || value < 0.0 {
        return None;
    }
    let lin = |x: f32| if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
    let srgb = |x: f32| if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
    let [r, g, b] = [lin(c.0[0]), lin(c.0[1]), lin(c.0[2])];
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let delta = max - min;
    let h = match () {
        _ if delta <= 0.0 => 0.0,
        _ if max == r => 60.0 * ((g - b) / delta).rem_euclid(6.0),
        _ if max == g => 60.0 * ((b - r) / delta + 2.0),
        _ => 60.0 * ((r - g) / delta + 4.0),
    };
    let s = if max > 0.0 { delta / max } else { 0.0 };
    let h = (h + hue) % 360.0;
    let h = if h < 0.0 { h + 360.0 } else { h };
    let (s, v) = ((s * saturation).min(1.0), (max * value).min(1.0));
    let chroma = v * s;
    let x = chroma * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = v - chroma;
    let byte = |x: f32| (srgb(x + m) * 255.0).trunc().clamp(0.0, 255.0) / 255.0;
    Some(Color([byte(r), byte(g), byte(b), c.0[3]]))
}

fn point(v: &str) -> Option<(f32, f32)> {
    let mut parts = v.split_whitespace().map(|p| len(p).map(|l| l.of(1.0)));
    Some((parts.next()??, parts.next()??))
}

/// `v` with the brackets it leaves open closed (a sheet's `to(rgba(…)` short of one).
fn closed(v: &str) -> String {
    let open = v.matches('(').count().saturating_sub(v.matches(')').count());
    format!("{v}{}", ")".repeat(open))
}

/// A colour, or `gradient( linear|radial, … from(c), color-stop(t, c), to(c) )`.
fn fill(v: &str) -> Option<Fill> {
    let Some(args) = call(v, "gradient") else { return color(v).map(Fill::Color) };
    let parts: Vec<&str> = split_top(args, ',').into_iter().map(str::trim).collect();
    let mut stops = Vec::new();
    let mut queue: Vec<&str> = parts.iter().skip(3).copied().collect();
    queue.reverse();
    while let Some(p) = queue.pop() {
        if let Some(c) = call(p, "from") {
            // Sheets write `from( c, to( c ) )` too: the stops after the colour are read on.
            let inner = split_top(c, ',');
            stops.push((0.0, color(inner.first()?)?));
            queue.extend(inner.iter().skip(1).rev().map(|s| s.trim()));
        } else if let Some(c) = call(p, "to") {
            stops.push((1.0, color(&closed(c))?));
        } else if let Some(a) = call(p, "color-stop") {
            let (t, c) = a.split_once(',')?;
            stops.push((number(t)?, color(c)?));
        }
    }
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    match *parts.first()? {
        "linear" => Some(Fill::Linear { from: point(parts.get(1)?)?, to: point(parts.get(2)?)?, stops }),
        "radial" => Some(Fill::Radial { center: point(parts.get(1)?)?, radius: point(parts.get(3).unwrap_or(&"50% 50%"))?, stops }),
        _ => None,
    }
}

fn transform(v: &str) -> Vec<Op> {
    let mut ops = Vec::new();
    let mut rest = v.trim();
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim().to_ascii_lowercase();
        let Some(close) = rest[open..].find(')').map(|c| open + c) else { break };
        let args: Vec<&str> = rest[open + 1..close].split(',').map(str::trim).collect();
        let l = |i: usize| args.get(i).and_then(|a| len(a)).unwrap_or(Len::Px(0.0));
        let n = |i: usize, d: f32| args.get(i).and_then(|a| number(a)).unwrap_or(d);
        match name.as_str() {
            "translate3d" | "translate" => ops.push(Op::Translate(l(0), l(1))),
            "translatex" => ops.push(Op::Translate(l(0), Len::Px(0.0))),
            "translatey" => ops.push(Op::Translate(Len::Px(0.0), l(0))),
            "scale3d" | "scale2d" | "scale" => ops.push(Op::Scale(n(0, 1.0), n(1, n(0, 1.0)))),
            "scalex" => ops.push(Op::Scale(n(0, 1.0), 1.0)),
            "scaley" => ops.push(Op::Scale(1.0, n(0, 1.0))),
            "rotatez" | "rotate" => ops.push(Op::Rotate(args.first().and_then(|a| number(a.trim_end_matches("deg"))).unwrap_or(0.0))),
            // Turned about the panel's own axis, seen flat (no `perspective`): squeezed by the
            // cosine, mirrored past 90°.
            "rotatex" | "rotatey" => {
                let c = args.first().and_then(|a| number(a.trim_end_matches("deg"))).unwrap_or(0.0).to_radians().cos();
                ops.push(if name == "rotatex" { Op::Scale(1.0, c) } else { Op::Scale(c, 1.0) });
            }
            _ => {}
        }
        rest = &rest[close + 1..];
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margins_read_as_panoramas_parser_reads_them() {
        let px = Len::Px;
        assert_eq!(dimensions("0px 4px 0px 0px"), Some([px(0.0), px(4.0), px(0.0), px(0.0)]));
        assert_eq!(dimensions("1px 2px"), Some([px(1.0), px(2.0), px(1.0), px(2.0)]));
        assert_eq!(dimensions("1px 2px 3px"), Some([px(1.0), px(2.0), px(3.0), px(2.0)]));
        assert_eq!(dimensions("5% 0px"), Some([Len::Percent(5.0), px(0.0), Len::Percent(5.0), px(0.0)]));
        // A comma ends the first length and nothing reads past it (`csgostyles.css`'s scroll
        // bar: 4px all round); a number of no unit is none but a lone 0.
        assert_eq!(dimensions("4px, 8px, 4px 8px"), Some([px(4.0); 4]));
        assert_eq!((dimensions("0"), dimensions("4")), (Some([px(0.0); 4]), None));
        let mut s = Style::compute(std::iter::empty(), None);
        s.apply("margin", "10px");
        s.apply("margin-left", "6%");
        s.apply("margin-top", "62px 0px");
        assert_eq!(s.margins(200.0, 100.0), [62.0, 10.0, 10.0, 12.0], "left of the width; a longhand reads its first length");
    }

    #[test]
    fn corner_radii_are_each_corners_own() {
        let mut s = Style::compute(std::iter::empty(), None);
        s.apply("border-radius", "3px 3px 0px 0px");
        assert_eq!(s.corner_radii(100.0, 40.0), [[3.0, 3.0], [3.0, 3.0], [0.0, 0.0], [0.0, 0.0]]);
        s.apply("border-radius", "50% / 50%");
        assert_eq!(s.corner_radii(100.0, 40.0), [[50.0, 20.0]; 4], "an ellipse on a box that is no square");
        s.apply("border-radius", "2px 4px");
        s.apply("border-bottom-left-radius", "10px");
        assert_eq!(s.corner_radii(100.0, 40.0), [[2.0, 2.0], [4.0, 4.0], [2.0, 2.0], [10.0, 10.0]]);
        s.apply("border-radius", "30px");
        assert_eq!(s.corner_radii(100.0, 40.0), [[20.0, 20.0]; 4], "two on a side no longer than it");
    }

    #[test]
    fn a_tooltips_sides_are_those_given_then_the_rest() {
        let sides = |v: &str| {
            let mut s = Style::compute(std::iter::empty(), None);
            s.apply("tooltip-position", v);
            s.tooltip_sides()
        };
        assert_eq!(Style::compute(std::iter::empty(), None).tooltip_sides(), [3, 1, 4, 2], "right, left, bottom, top");
        assert_eq!(sides("bottom"), [4, 2, 3, 1]);
        assert_eq!(sides("left top"), [1, 2, 3, 4]);
        assert_eq!(sides("top, top"), [2, 4, 3, 1], "one given twice counts once");
        assert_eq!(sides("under"), [3, 1, 4, 2], "a word that is no side: nothing set");
    }

    #[test]
    fn a_box_shadow_has_its_shape() {
        let shape = |v: &str| shadow(v).map(|s| (s.shape, s.x, s.blur, s.spread));
        assert_eq!(shape("#ffffff80 4px 4px 8px 0px"), Some((ShadowShape::Fill, 4.0, 8.0, 0.0)));
        assert_eq!(shape("inset black -2px 1px 3px 0px"), Some((ShadowShape::Inset, -2.0, 3.0, 0.0)));
        assert_eq!(shape("rgba(0, 0, 0, 0.1) fill 0px 1px 4px 2px"), Some((ShadowShape::Fill, 0.0, 4.0, 2.0)));
        assert_eq!(shape("hollow #ffffff80 4px 4px 8px 0px").map(|s| s.0), Some(ShadowShape::Hollow));
    }

    #[test]
    fn panorama_values_parse() {
        assert_eq!(size("fill-parent-flow( 2 )", "height-percentage"), Some(Size::Fill(2.0)));
        assert_eq!(size("height-percentage(100%)", "height-percentage"), Some(Size::OfOther(1.0)));
        assert_eq!(size("height-percentage(100)", "height-percentage"), None, "a share with no `%` is none");
        assert_eq!(size("width-percentage(100%)", "height-percentage"), None, "a width is no share of itself");
        assert_eq!(size("50%", "height-percentage"), Some(Size::Len(Len::Percent(50.0))));
        assert_eq!(color("#ff000080").map(|c| (c.0[0], (c.0[3] * 255.0).round())), Some((1.0, 128.0)));
        assert_eq!(color("rgba(255,0,0,0.5)"), Some(Color([1.0, 0.0, 0.0, 0.5])));
        assert_eq!(border("1px solid #000000"), Some((1.0, Color([0.0, 0.0, 0.0, 1.0]))));
        let Some(Fill::Linear { from, to, stops }) = fill("gradient( linear, 100% 0%, 0% 0%, from( rgba(255,0,0,0.1) ),color-stop(0.5, rgba(255,0,0,1)), to( rgba(255,0,0,1)) )") else {
            panic!("a gradient")
        };
        assert_eq!((from, to, stops.len()), ((1.0, 0.0), (0.0, 0.0), 3));
        // `to` written inside `from`, as `itemtile.css` has it.
        let Some(Fill::Linear { stops, .. }) = fill("gradient( linear, 0% 0%, 0% 100%, from( rgba(75, 75, 75, 0.75), to(rgba(175, 175, 175, .75) ) )") else { panic!("a gradient") };
        assert_eq!(stops.iter().map(|s| s.0).collect::<Vec<_>>(), [0.0, 1.0]);
        assert_eq!(transform("scale3D( 1.15, 1.15, 1 ) translate3d( -2px, 2px, 0px)"), [Op::Scale(1.15, 1.15), Op::Translate(Len::Px(-2.0), Len::Px(2.0))]);
        assert_eq!(url("url(\"s2r://panorama/images/masks/circle_png.vtex\")").as_deref(), Some("panorama/images/masks/circle_png.vtex"));
        assert_eq!(background_position("right 32px 50%"), Some(((Len::Px(32.0), true), (Len::Percent(50.0), false))));
        assert_eq!(background_position("50% 50%"), Some(((Len::Percent(50.0), false), (Len::Percent(50.0), false))));
        assert_eq!(background_position("center"), Some(((Len::Percent(50.0), false), (Len::Percent(50.0), false))));
    }

    #[test]
    fn hsv_transform_works_on_linear_channels() {
        // Bytes truncated as Panorama's: sRGB 1.0 comes back as 0.99999994, so 254.
        assert_eq!(color("hsv-transform(#ff0000, 120, 1, 1)"), Some(Color([0.0, 254.0 / 255.0, 0.0, 1.0])));
        // Half the linear value: 187, where halving the sRGB byte would give 127.
        assert_eq!(color("hsv-transform(rgba(255,255,255,0.5), 0, 1, 0.5)"), Some(Color([187.0 / 255.0, 187.0 / 255.0, 187.0 / 255.0, 0.5])));
        assert_eq!(color("hsv-transform(#ffffff, 400, 1, 1)"), None, "past its limits");
    }

    #[test]
    fn text_properties_inherit_and_box_properties_do_not() {
        let parent = Style::compute([Decl { name: "color".into(), value: "red".into() }, Decl { name: "width".into(), value: "10px".into() }].iter(), None);
        let child = Style::compute(std::iter::empty(), Some(&parent));
        assert_eq!((child.color, child.width), (Color([1.0, 0.0, 0.0, 1.0]), Size::Fit));
    }

    fn styled(css: &str) -> Style {
        let decls: Vec<Decl> = css.split(';').filter_map(|d| d.split_once(':')).map(|(n, v)| Decl { name: n.trim().into(), value: v.trim().into() }).collect();
        Style::compute(decls.iter(), None)
    }

    #[test]
    fn the_hud_sheets_values_parse() {
        // The radar's ring: a border in longhands, in any order.
        let ring = styled("border-color: #ff0000; border-width: 1px; border-style: solid");
        assert_eq!(ring.uniform_border(), Some((1.0, Color([1.0, 0.0, 0.0, 1.0]))));
        assert_eq!(styled("border: 2px solid #ffffff; border-style: none").border, [None; 4]);
        // `#Radar`'s cut, its right and bottom edges from the top left.
        let r = crate::tree::Rect { x: 10.0, y: 10.0, w: 300.0, h: 300.0 };
        assert_eq!(styled("clip: rect(4px,295px,295px,4px)").cut(r), Some(crate::tree::Rect { x: 14.0, y: 14.0, w: 291.0, h: 291.0 }));
        let name = styled("text-overflow: shrink min( 20px ) ellipsis");
        assert_eq!((name.shrink, name.shrink_min, name.ellipsis), (true, 20.0, true));
        assert_eq!(styled("horizontal-align: center_nopixelsnap").halign, Align::Center);
        assert_eq!(transform("rotateX(180deg)"), [Op::Scale(1.0, -1.0)], "flipped over, seen flat");
        // The bomb zone arrow's three runs, the shorter lists repeating.
        let runs = styled("animation-name: enter, bounce, glow; animation-duration: 0.5s, 1.5s; animation-iteration-count: 1, infinite; animation-fill-mode: forwards");
        let summary: Vec<(&str, f32, f32, bool)> = runs.animations.iter().map(|a| (a.name.as_str(), a.duration, a.iterations, a.forwards)).collect();
        assert_eq!(summary, [("enter", 0.5, 1.0, true), ("bounce", 1.5, f32::INFINITY, true), ("glow", 0.5, 1.0, true)]);
    }
}
