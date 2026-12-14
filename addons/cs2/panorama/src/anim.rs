//! Transitions and `@keyframes` animations: the animatable properties read from and written to
//! a computed [`Style`] as [`Value`]s, interpolated with the run's easing.

use crate::css::Decl;
use crate::style::{Animation, Color, Direction, Fill, Len, Op, Shadow, Size, Style, Timing, Transition};

/// An animatable property's value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Num(f32),
    Color(Color),
    Len(Len),
    Ops(Vec<Op>),
    Shadow(Option<Shadow>),
    /// `clip: radial(…)`; `None` shows the whole panel.
    Clip(Option<(Len, Len, f32, f32)>),
    /// The four sides' borders.
    Border([Option<(f32, Color)>; 4]),
}

/// The properties animations and transitions move (`position` is `x` and `y`).
pub(crate) const PROPERTIES: [&str; 13] = ["opacity", "brightness", "saturation", "blur", "wash-color", "color", "background-color", "transform", "pre-transform-scale2d", "x", "y", "width", "height"];

/// `name`'s animated properties (`position` → `x`, `y`; `all` → every one; a border's or the
/// margin's part → the whole).
pub(crate) fn expand(name: &str) -> &'static [&'static str] {
    match name {
        "position" => &["x", "y"],
        "all" => &PROPERTIES,
        "img-shadow" => &["img-shadow"],
        "text-shadow" => &["text-shadow"],
        "box-shadow" => &["box-shadow"],
        "clip" => &["clip"],
        "border" | "border-color" | "border-width" | "border-top" | "border-right" | "border-bottom" | "border-left" => &["border"],
        "letter-spacing" => &["letter-spacing"],
        "margin" => &["margin-top", "margin-right", "margin-bottom", "margin-left"],
        "margin-top" => &["margin-top"],
        "margin-right" => &["margin-right"],
        "margin-bottom" => &["margin-bottom"],
        "margin-left" => &["margin-left"],
        other => PROPERTIES.iter().position(|p| *p == other).map_or(&[], |i| &PROPERTIES[i..=i]),
    }
}

/// The properties a transition named `name` moves: those Panorama's own can
/// (`panorama.dll`: a style property's third virtual, asked before a transition is looked up
/// for it, `sub_180194D10`). The margins, the padding, the letter spacing, the font and the
/// rest of what lays text out cannot: they change at once whatever `transition-property` says.
pub(crate) fn transitions(name: &str) -> &'static [&'static str] {
    if name.starts_with("margin") || name == "letter-spacing" { &[] } else { expand(name) }
}

const MARGINS: [&str; 4] = ["margin-top", "margin-right", "margin-bottom", "margin-left"];

pub(crate) fn read(s: &Style, prop: &str) -> Option<Value> {
    Some(match prop {
        "opacity" => Value::Num(s.opacity),
        "brightness" => Value::Num(s.brightness),
        "saturation" => Value::Num(s.saturation),
        "blur" => Value::Num(s.blur),
        "wash-color" => Value::Color(s.wash.unwrap_or(Color::WHITE)),
        "color" => Value::Color(s.color),
        "background-color" => match &s.background {
            None => Value::Color(Color::TRANSPARENT),
            Some(Fill::Color(c)) => Value::Color(*c),
            Some(_) => return None,
        },
        "transform" => Value::Ops(s.transform.clone()),
        "pre-transform-scale2d" => Value::Ops(s.pre_transform.clone()),
        "x" => Value::Len(s.x),
        "y" => Value::Len(s.y),
        "width" | "height" => match if prop == "width" { s.width } else { s.height } {
            Size::Len(l) => Value::Len(l),
            _ => return None,
        },
        "img-shadow" => Value::Shadow(s.img_shadow),
        "text-shadow" => Value::Shadow(s.text_shadow),
        "box-shadow" => Value::Shadow(s.box_shadow),
        "clip" => Value::Clip(s.radial_clip),
        "border" => Value::Border(s.border),
        "letter-spacing" => Value::Num(s.letter_spacing),
        m => Value::Num(s.margin[MARGINS.iter().position(|n| *n == m)?]),
    })
}

pub(crate) fn write(s: &mut Style, prop: &str, v: &Value) {
    match (prop, v) {
        ("opacity", Value::Num(n)) => s.opacity = n.clamp(0.0, 1.0),
        ("brightness", Value::Num(n)) => s.brightness = n.max(0.0),
        ("saturation", Value::Num(n)) => s.saturation = n.max(0.0),
        ("blur", Value::Num(n)) => s.blur = n.max(0.0),
        ("wash-color", Value::Color(c)) => s.wash = (*c != Color::WHITE).then_some(*c),
        ("color", Value::Color(c)) => s.color = *c,
        ("background-color", Value::Color(c)) => s.background = Some(Fill::Color(*c)),
        ("transform", Value::Ops(o)) => s.transform.clone_from(o),
        ("pre-transform-scale2d", Value::Ops(o)) => s.pre_transform.clone_from(o),
        ("x", Value::Len(l)) => s.x = *l,
        ("y", Value::Len(l)) => s.y = *l,
        ("width", Value::Len(l)) => s.width = Size::Len(*l),
        ("height", Value::Len(l)) => s.height = Size::Len(*l),
        ("img-shadow", Value::Shadow(sh)) => s.img_shadow = *sh,
        ("text-shadow", Value::Shadow(sh)) => s.text_shadow = *sh,
        ("box-shadow", Value::Shadow(sh)) => s.box_shadow = *sh,
        ("clip", Value::Clip(c)) => s.radial_clip = *c,
        ("border", Value::Border(b)) => s.border = *b,
        ("letter-spacing", Value::Num(n)) => s.letter_spacing = *n,
        (m, Value::Num(n)) => {
            if let Some(k) = MARGINS.iter().position(|q| *q == m) {
                s.margin[k] = *n;
            }
        }
        _ => {}
    }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn mix_color(a: Color, b: Color, t: f32) -> Color {
    Color([0, 1, 2, 3].map(|i| mix(a.0[i], b.0[i], t)))
}

/// An operation that changes nothing, of `op`'s kind.
fn identity(op: &Op) -> Op {
    match op {
        Op::Translate(..) => Op::Translate(Len::Px(0.0), Len::Px(0.0)),
        Op::Scale(..) => Op::Scale(1.0, 1.0),
        Op::Rotate(_) => Op::Rotate(0.0),
    }
}

fn mix_len(a: Len, b: Len, t: f32) -> Option<Len> {
    match (a, b) {
        (Len::Px(x), Len::Px(y)) => Some(Len::Px(mix(x, y, t))),
        (Len::Percent(x), Len::Percent(y)) => Some(Len::Percent(mix(x, y, t))),
        // A zero mixes with either kind.
        (Len::Px(0.0), Len::Percent(y)) => Some(Len::Percent(mix(0.0, y, t))),
        (Len::Percent(x), Len::Px(0.0)) => Some(Len::Percent(mix(x, 0.0, t))),
        _ => None,
    }
}

fn mix_ops(a: &[Op], b: &[Op], t: f32) -> Option<Vec<Op>> {
    // A missing list is the other's identity.
    let ids_a;
    let ids_b;
    let (a, b) = match (a.is_empty(), b.is_empty()) {
        (true, false) => {
            ids_a = b.iter().map(identity).collect::<Vec<_>>();
            (&ids_a[..], b)
        }
        (false, true) => {
            ids_b = a.iter().map(identity).collect::<Vec<_>>();
            (a, &ids_b[..])
        }
        _ => (a, b),
    };
    if a.len() != b.len() {
        return None;
    }
    a.iter()
        .zip(b)
        .map(|(x, y)| match (x, y) {
            (Op::Translate(x1, y1), Op::Translate(x2, y2)) => Some(Op::Translate(mix_len(*x1, *x2, t)?, mix_len(*y1, *y2, t)?)),
            (Op::Scale(x1, y1), Op::Scale(x2, y2)) => Some(Op::Scale(mix(*x1, *x2, t), mix(*y1, *y2, t))),
            (Op::Rotate(r1), Op::Rotate(r2)) => Some(Op::Rotate(mix(*r1, *r2, t))),
            _ => None,
        })
        .collect()
}

/// `a` to `b` at `t` (0..1, more with overshooting easings); values that do not mix switch
/// halfway.
pub(crate) fn lerp(a: &Value, b: &Value, t: f32) -> Value {
    let step = || if t < 0.5 { a.clone() } else { b.clone() };
    match (a, b) {
        (Value::Num(x), Value::Num(y)) => Value::Num(mix(*x, *y, t)),
        (Value::Color(x), Value::Color(y)) => Value::Color(mix_color(*x, *y, t)),
        (Value::Len(x), Value::Len(y)) => mix_len(*x, *y, t).map_or_else(step, Value::Len),
        (Value::Ops(x), Value::Ops(y)) => mix_ops(x, y, t).map_or_else(step, Value::Ops),
        (Value::Shadow(x), Value::Shadow(y)) => {
            let none = |s: &Shadow| Shadow { color: Color([s.color.0[0], s.color.0[1], s.color.0[2], 0.0]), ..*s };
            match (x.or_else(|| y.map(|s| none(&s))), y.or_else(|| x.map(|s| none(&s)))) {
                (Some(p), Some(q)) => Value::Shadow(Some(Shadow {
                    x: mix(p.x, q.x, t),
                    y: mix(p.y, q.y, t),
                    blur: mix(p.blur, q.blur, t),
                    strength: mix(p.strength, q.strength, t),
                    spread: mix(p.spread, q.spread, t),
                    color: mix_color(p.color, q.color, t),
                    shape: q.shape,
                })),
                _ => Value::Shadow(None),
            }
        }
        (Value::Clip(x), Value::Clip(y)) => {
            // No clip is the whole turn from the other's start.
            let whole = |c: &(Len, Len, f32, f32)| (c.0, c.1, c.2, 360.0);
            match (x.or_else(|| y.as_ref().map(whole)), y.or_else(|| x.as_ref().map(whole))) {
                (Some(p), Some(q)) => match (mix_len(p.0, q.0, t), mix_len(p.1, q.1, t)) {
                    (Some(cx), Some(cy)) => Value::Clip(Some((cx, cy, mix(p.2, q.2, t), mix(p.3, q.3, t)))),
                    _ => step(),
                },
                _ => Value::Clip(None),
            }
        }
        (Value::Border(x), Value::Border(y)) => {
            // A side without a border is one of no width in the other's colour, unseen.
            let none = |(_, c): (f32, Color)| (0.0, Color([c.0[0], c.0[1], c.0[2], 0.0]));
            Value::Border([0, 1, 2, 3].map(|k| match (x[k].or_else(|| y[k].map(none)), y[k].or_else(|| x[k].map(none))) {
                (Some(p), Some(q)) => Some((mix(p.0, q.0, t), mix_color(p.1, q.1, t))),
                _ => None,
            }))
        }
        _ => step(),
    }
}

/// A `@keyframes` rule: stops in 0..1 with their declarations.
pub type Keyframes = Vec<(f32, Vec<Decl>)>;

/// Where `anim`, started at `start`, is at `now`: the iteration's progress in 0..1, or `None`
/// before its delay and after its last iteration (unless its fill mode holds its first or last
/// frame there).
pub(crate) fn progress(anim: &Animation, start: f64, now: f64) -> Option<f32> {
    if anim.duration <= 0.0 {
        return None;
    }
    let at = |iteration: f32, local: f32| {
        let odd = iteration as u64 % 2 == 1;
        match anim.direction {
            Direction::Normal => local,
            Direction::Reverse => 1.0 - local,
            Direction::Alternate => if odd { 1.0 - local } else { local },
            Direction::AlternateReverse => if odd { local } else { 1.0 - local },
        }
    };
    let elapsed = (now - start) as f32 - anim.delay;
    if elapsed < 0.0 {
        return anim.backwards.then(|| at(0.0, 0.0));
    }
    let runs = elapsed / anim.duration;
    if runs >= anim.iterations {
        // Where the last run stopped: its end, or partway for a fractional count.
        let (last, local) = if anim.iterations.fract() == 0.0 { (anim.iterations - 1.0, 1.0) } else { (anim.iterations.floor(), anim.iterations.fract()) };
        return anim.forwards.then(|| at(last.max(0.0), local));
    }
    Some(at(runs.floor(), runs.fract()))
}

/// The properties `frames` animate.
pub(crate) fn animated(frames: &Keyframes) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for d in frames.iter().flat_map(|(_, decls)| decls) {
        for p in expand(&d.name) {
            if !out.contains(p) {
                out.push(p);
            }
        }
    }
    out
}

/// `frames`' value of `prop` at progress `p` over `base` (stops without the property are
/// skipped; the ends default to `base`'s value), eased within each pair of stops.
pub(crate) fn keyframe_value(frames: &Keyframes, base: &Style, prop: &str, p: f32, timing: Timing) -> Option<Value> {
    let mut stops: Vec<(f32, Value)> = Vec::new();
    for (at, decls) in frames {
        if !decls.iter().any(|d| expand(&d.name).contains(&prop)) {
            continue;
        }
        let mut s = base.clone();
        for d in decls {
            s.apply(&d.name, &d.value);
        }
        stops.push((*at, read(&s, prop)?));
    }
    let base_value = read(base, prop)?;
    if stops.first().is_none_or(|(at, _)| *at > 0.0) {
        stops.insert(0, (0.0, base_value.clone()));
    }
    if stops.last().is_none_or(|(at, _)| *at < 1.0) {
        stops.push((1.0, base_value));
    }
    let k = stops.windows(2).position(|w| p <= w[1].0).unwrap_or(stops.len() - 2);
    let ((a_at, a), (b_at, b)) = (&stops[k], &stops[k + 1]);
    let span = b_at - a_at;
    let local = if span > 0.0 { ((p - a_at) / span).clamp(0.0, 1.0) } else { 1.0 };
    Some(lerp(a, b, timing.at(local)))
}

/// A running transition of one property.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Running {
    pub prop: &'static str,
    pub from: Value,
    pub to: Value,
    pub start: f64,
    pub spec: Transition,
}

impl Running {
    /// Its value at `now`; `None` once done.
    pub fn at(&self, now: f64) -> Option<Value> {
        let elapsed = (now - self.start) as f32 - self.spec.delay;
        if elapsed < 0.0 {
            return Some(self.from.clone());
        }
        if self.spec.duration <= 0.0 || elapsed >= self.spec.duration {
            return None;
        }
        Some(lerp(&self.from, &self.to, self.spec.timing.at(elapsed / self.spec.duration)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easings_and_keyframes_interpolate() {
        assert!((Timing::Bezier(0.42, 0.0, 0.58, 1.0).at(0.5) - 0.5).abs() < 1e-3);
        assert!(Timing::Bezier(0.42, 0.0, 1.0, 1.0).at(0.25) < 0.25, "ease-in starts slow");
        let frames: Keyframes = vec![
            (0.0, vec![Decl { name: "opacity".into(), value: "0".into() }, Decl { name: "transform".into(), value: "scale3d(2, 2, 1)".into() }]),
            (1.0, vec![Decl { name: "opacity".into(), value: "1".into() }]),
        ];
        let base = Style::compute(std::iter::empty(), None);
        assert_eq!(animated(&frames), ["opacity", "transform"]);
        assert_eq!(keyframe_value(&frames, &base, "opacity", 0.25, Timing::Linear), Some(Value::Num(0.25)));
        assert_eq!(keyframe_value(&frames, &base, "transform", 0.5, Timing::Linear), Some(Value::Ops(vec![Op::Scale(1.5, 1.5)])), "the end falls back to the base");
        let anim = Animation { name: "a".into(), duration: 1.0, timing: Timing::Linear, iterations: 2.0, direction: Direction::Alternate, delay: 0.5, forwards: false, backwards: false };
        assert_eq!(progress(&anim, 10.0, 10.25), None, "delayed");
        assert_eq!(progress(&anim, 10.0, 10.75), Some(0.25));
        assert_eq!(progress(&anim, 10.0, 11.75), Some(0.75), "the second run goes back");
        assert_eq!(progress(&anim, 10.0, 12.75), None, "done");
        let held = Animation { forwards: true, backwards: true, ..anim };
        assert_eq!(progress(&held, 10.0, 10.25), Some(0.0), "`backwards` holds the first frame through the delay");
        assert_eq!(progress(&held, 10.0, 12.75), Some(0.0), "`forwards` holds where the last (returning) run ended");
        // A progress circle's sweep: from none to the whole turn.
        let sweep = |deg: &str| Decl { name: "clip".into(), value: format!("radial(50% 50%, 0deg, {deg})") };
        let circle: Keyframes = vec![(0.0, vec![sweep("0deg")]), (1.0, vec![sweep("360deg")])];
        assert_eq!(keyframe_value(&circle, &base, "clip", 0.25, Timing::Linear), Some(Value::Clip(Some((Len::Percent(50.0), Len::Percent(50.0), 0.0, 90.0)))));
    }
}
