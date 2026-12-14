//! Panorama's vector images (`.vsvg_c`: a 4-byte header, then the SVG text), read into filled
//! and stroked paths: `svg`, `g`, `path`, `rect`, `circle`, `ellipse`, `polygon`, `polyline` and
//! `line` with their `fill`, `stroke`, `opacity` and `transform` (attributes or `style`), solid
//! or by a `linearGradient` / `radialGradient`, cut to their `clip-path` (a `clipPath` of shapes,
//! or of `use`s of shapes defined by id). Masks are left out.

use std::collections::HashMap;

use kurbo::{BezPath, PathEl};
use tiny_skia::{FillRule, Path, PathBuilder, Transform};

use crate::style::{Color, color};

/// What a shape is painted with.
#[derive(Debug, Clone, PartialEq)]
pub enum Ink {
    Color(Color),
    /// End points in user units, or fractions of the shape's bounds (`bbox`).
    Linear { from: (f32, f32), to: (f32, f32), stops: Vec<(f32, Color)>, bbox: bool, transform: Transform },
    Radial { center: (f32, f32), radius: f32, stops: Vec<(f32, Color)>, bbox: bool, transform: Transform },
}

impl Ink {
    /// The same ink with its alpha scaled by `k`.
    pub fn faded(&self, k: f32) -> Ink {
        let fade = |c: &Color| Color([c.0[0], c.0[1], c.0[2], c.0[3] * k]);
        let stops = |s: &[(f32, Color)]| s.iter().map(|(t, c)| (*t, fade(c))).collect();
        match self {
            Ink::Color(c) => Ink::Color(fade(c)),
            Ink::Linear { from, to, stops: s, bbox, transform } => Ink::Linear { from: *from, to: *to, stops: stops(s), bbox: *bbox, transform: *transform },
            Ink::Radial { center, radius, stops: s, bbox, transform } => Ink::Radial { center: *center, radius: *radius, stops: stops(s), bbox: *bbox, transform: *transform },
        }
    }
}

#[derive(Debug, Clone)]
pub struct Shape {
    pub path: Path,
    pub fill: Option<(Ink, FillRule)>,
    pub stroke: Option<(Ink, f32)>,
    pub transform: Transform,
    /// What it is cut to, in its own units.
    pub clip: Option<Path>,
}

/// An SVG's view box and shapes.
#[derive(Debug, Clone)]
pub struct Svg {
    /// `x`, `y`, width, height.
    pub view: [f32; 4],
    pub shapes: Vec<Shape>,
}

/// A fill or stroke before gradients are known (they are often defined after their use).
#[derive(Debug, Clone)]
enum Paint {
    Color(Color),
    Url(String),
}

/// Inherited presentation state.
#[derive(Clone)]
struct State {
    fill: Option<Paint>,
    stroke: Option<Paint>,
    stroke_width: f32,
    opacity: f32,
    fill_opacity: f32,
    stroke_opacity: f32,
    evenodd: bool,
    transform: Transform,
    /// The `clip-path` (its id).
    clip: Option<String>,
}

/// A shape as read, its paints and clip unresolved.
struct Pending {
    path: Path,
    fill: Option<(Paint, f32, FillRule)>,
    stroke: Option<(Paint, f32, f32)>,
    transform: Transform,
    clip: Option<String>,
}

/// Elements whose content is not drawn.
const HIDDEN: [&str; 7] = ["defs", "mask", "clipPath", "pattern", "filter", "symbol", "style"];

/// The SVG of a `.vsvg_c` DATA block.
pub fn parse_block(data: &[u8]) -> Option<Svg> {
    let start = data.windows(4).position(|w| w == b"<svg" || w == b"<?xm")?;
    parse(std::str::from_utf8(&data[start..]).ok()?)
}

pub fn parse(text: &str) -> Option<Svg> {
    let mut view = None;
    let mut pending = Vec::new();
    let mut gradients: HashMap<String, Ink> = HashMap::new();
    // The gradient being read (its id) until its closing tag.
    let mut gradient: Option<(String, Ink)> = None;
    // Shapes not drawn but defined by id, the clip paths' shapes, and the clip path being read.
    let mut defined: HashMap<String, Path> = HashMap::new();
    let mut clips: HashMap<String, Vec<Path>> = HashMap::new();
    let mut clip_path: Option<String> = None;
    let initial = State {
        fill: Some(Paint::Color(Color([0.0, 0.0, 0.0, 1.0]))),
        stroke: None,
        stroke_width: 1.0,
        opacity: 1.0,
        fill_opacity: 1.0,
        stroke_opacity: 1.0,
        evenodd: false,
        transform: Transform::identity(),
        clip: None,
    };
    let mut stack = vec![initial];
    // How deep in elements whose content is not drawn.
    let mut hidden = 0usize;
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        if rest.starts_with("!--") {
            rest = rest.find("-->").map_or("", |e| &rest[e + 3..]);
            continue;
        }
        let Some(close) = rest.find('>') else { break };
        let tag = &rest[..close];
        rest = &rest[close + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            match name.trim() {
                "linearGradient" | "radialGradient" => {
                    if let Some((id, ink)) = gradient.take() {
                        gradients.insert(id, ink);
                    }
                }
                n if HIDDEN.contains(&n) => {
                    hidden = hidden.saturating_sub(1);
                    if n == "clipPath" {
                        clip_path = None;
                    }
                }
                "g" | "svg" if hidden == 0 && stack.len() > 1 => {
                    stack.pop();
                }
                _ => {}
            }
            continue;
        }
        let self_closing = tag.ends_with('/');
        let tag = tag.trim_end_matches('/');
        let name_end = tag.find(|c: char| c.is_whitespace()).unwrap_or(tag.len());
        let name = &tag[..name_end];
        let attrs = attributes(&tag[name_end..]);
        let get = |n: &str| attrs.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
        let num = |n: &str| get(n).and_then(|v| v.trim_end_matches("px").trim().parse::<f32>().ok());
        match name {
            "linearGradient" | "radialGradient" => {
                let bbox = get("gradientUnits") != Some("userSpaceOnUse");
                // A coordinate: a number, or a percentage (a fraction of the bounds).
                let at = |n: &str, default: f32| get(n).and_then(|v| v.strip_suffix('%').map_or_else(|| v.trim().parse().ok(), |p| p.trim().parse::<f32>().ok().map(|p| p / 100.0))).unwrap_or(default);
                let transform = get("gradientTransform").map_or_else(Transform::identity, transform);
                let ink = if name == "linearGradient" {
                    Ink::Linear { from: (at("x1", 0.0), at("y1", 0.0)), to: (at("x2", 1.0), at("y2", 0.0)), stops: Vec::new(), bbox, transform }
                } else {
                    Ink::Radial { center: (at("cx", 0.5), at("cy", 0.5)), radius: at("r", 0.5), stops: Vec::new(), bbox, transform }
                };
                let id = get("id").unwrap_or_default().to_owned();
                if self_closing {
                    gradients.insert(id, ink);
                } else {
                    gradient = Some((id, ink));
                }
                continue;
            }
            "stop" => {
                if let Some((_, Ink::Linear { stops, .. } | Ink::Radial { stops, .. })) = &mut gradient {
                    let offset = get("offset").and_then(|v| v.strip_suffix('%').map_or_else(|| v.trim().parse().ok(), |p| p.trim().parse::<f32>().ok().map(|p| p / 100.0))).unwrap_or(0.0);
                    let c = get("stop-color").and_then(color).unwrap_or(Color([0.0, 0.0, 0.0, 1.0]));
                    let a = get("stop-opacity").and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(1.0);
                    stops.push((offset.clamp(0.0, 1.0), Color([c.0[0], c.0[1], c.0[2], c.0[3] * a])));
                }
                continue;
            }
            n if HIDDEN.contains(&n) => {
                if !self_closing {
                    hidden += 1;
                    if n == "clipPath" {
                        clip_path = get("id").map(str::to_owned);
                    }
                }
                continue;
            }
            // Not drawn: a shape defined by id, or one of the clip path's.
            _ if hidden > 0 => {
                let path = match name {
                    "use" => get("xlink:href").or(get("href")).and_then(|h| defined.get(h.trim_start_matches('#'))).cloned(),
                    _ => shape_path(name, &attrs),
                };
                if let Some(path) = path {
                    if let Some(id) = get("id") {
                        defined.insert(id.to_owned(), path.clone());
                    }
                    if let Some(clip) = &clip_path {
                        clips.entry(clip.clone()).or_default().push(path);
                    }
                }
                continue;
            }
            _ => {}
        }
        let parent = stack.last().cloned()?;
        let state = inherit(&parent, &attrs);
        match name {
            "svg" => {
                if view.is_none() {
                    view = get("viewBox").and_then(|v| {
                        let n: Vec<f32> = v.split([' ', ',']).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
                        (n.len() == 4).then(|| [n[0], n[1], n[2], n[3]])
                    });
                    if view.is_none() {
                        view = Some([0.0, 0.0, num("width").unwrap_or(0.0), num("height").unwrap_or(0.0)]);
                    }
                }
                if !self_closing {
                    stack.push(state);
                }
            }
            "g" => {
                if !self_closing {
                    stack.push(state);
                }
            }
            _ => {
                let path = shape_path(name, &attrs);
                if let Some(path) = path {
                    let rule = if state.evenodd { FillRule::EvenOdd } else { FillRule::Winding };
                    pending.push(Pending {
                        path,
                        fill: state.fill.clone().map(|p| (p, state.opacity * state.fill_opacity, rule)),
                        stroke: state.stroke.clone().map(|p| (p, state.opacity * state.stroke_opacity, state.stroke_width)),
                        transform: state.transform,
                        clip: state.clip.clone(),
                    });
                }
            }
        }
    }
    let resolve = |p: Paint, alpha: f32| match p {
        Paint::Color(c) => Some(Ink::Color(c).faded(alpha)),
        Paint::Url(id) => gradients.get(&id).map(|g| g.faded(alpha)),
    };
    let shapes = pending
        .into_iter()
        .map(|p| Shape {
            fill: p.fill.and_then(|(paint, alpha, rule)| Some((resolve(paint, alpha)?, rule))),
            stroke: p.stroke.and_then(|(paint, alpha, width)| Some((resolve(paint, alpha)?, width))),
            path: p.path,
            transform: p.transform,
            clip: p.clip.and_then(|id| clips.get(&id)).and_then(|paths| {
                let mut b = PathBuilder::new();
                for path in paths {
                    b.push_path(path);
                }
                b.finish()
            }),
        })
        .collect();
    Some(Svg { view: view?, shapes })
}

/// `name="value"` pairs, with a `style` attribute's declarations after them.
fn attributes(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim().to_owned();
        let after = rest[eq + 1..].trim_start();
        let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else { break };
        let Some(end) = after[1..].find(quote) else { break };
        out.push((name, after[1..1 + end].to_owned()));
        rest = &after[1 + end + 1..];
    }
    if let Some(style) = out.iter().find(|(k, _)| k == "style").map(|(_, v)| v.clone()) {
        for decl in style.split(';') {
            if let Some((k, v)) = decl.split_once(':') {
                out.push((k.trim().to_owned(), v.trim().to_owned()));
            }
        }
    }
    out
}

/// The path of shape element `name` from its attributes; `None` for other elements.
fn shape_path(name: &str, attrs: &[(String, String)]) -> Option<Path> {
    let get = |n: &str| attrs.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
    let num = |n: &str| get(n).and_then(|v| v.trim_end_matches("px").trim().parse::<f32>().ok());
    match name {
        "path" => get("d").and_then(path_data),
        "rect" => {
            let (x, y, w, h) = (num("x").unwrap_or(0.0), num("y").unwrap_or(0.0), num("width").unwrap_or(0.0), num("height").unwrap_or(0.0));
            let r = num("rx").or(num("ry")).unwrap_or(0.0);
            crate::raster::rounded_rect(x, y, w, h, r)
        }
        "circle" => {
            let r = num("r").unwrap_or(0.0);
            PathBuilder::from_circle(num("cx").unwrap_or(0.0), num("cy").unwrap_or(0.0), r)
        }
        "ellipse" => {
            let (rx, ry) = (num("rx").unwrap_or(0.0), num("ry").unwrap_or(0.0));
            tiny_skia::Rect::from_xywh(num("cx").unwrap_or(0.0) - rx, num("cy").unwrap_or(0.0) - ry, 2.0 * rx, 2.0 * ry).and_then(PathBuilder::from_oval)
        }
        "polygon" | "polyline" => get("points").and_then(|p| points(p, name == "polygon")),
        "line" => {
            let mut b = PathBuilder::new();
            b.move_to(num("x1").unwrap_or(0.0), num("y1").unwrap_or(0.0));
            b.line_to(num("x2").unwrap_or(0.0), num("y2").unwrap_or(0.0));
            b.finish()
        }
        _ => None,
    }
}

/// A `fill` / `stroke` value: `none`, a colour, or `url(#id)`.
fn paint(v: &str) -> Option<Paint> {
    if v == "none" {
        return None;
    }
    if let Some(id) = v.trim().strip_prefix("url(").and_then(|r| r.strip_suffix(')')) {
        return Some(Paint::Url(id.trim().trim_matches(['\'', '"']).trim_start_matches('#').to_owned()));
    }
    Some(Paint::Color(color(v).unwrap_or(Color::WHITE)))
}

fn inherit(parent: &State, attrs: &[(String, String)]) -> State {
    let mut s = parent.clone();
    for (k, v) in attrs {
        match k.as_str() {
            "fill" => s.fill = paint(v),
            "stroke" => s.stroke = paint(v),
            "stroke-width" => s.stroke_width = v.trim_end_matches("px").parse().unwrap_or(s.stroke_width),
            "opacity" => s.opacity *= v.parse::<f32>().unwrap_or(1.0),
            "fill-opacity" => s.fill_opacity = v.parse().unwrap_or(1.0),
            "stroke-opacity" => s.stroke_opacity = v.parse().unwrap_or(1.0),
            "fill-rule" => s.evenodd = v == "evenodd",
            "transform" => s.transform = s.transform.pre_concat(transform(v)),
            "clip-path" => s.clip = v.trim().strip_prefix("url(").and_then(|r| r.strip_suffix(')')).map(|id| id.trim().trim_matches(['\'', '"']).trim_start_matches('#').to_owned()),
            _ => {}
        }
    }
    s
}

fn transform(v: &str) -> Transform {
    let mut t = Transform::identity();
    let mut rest = v;
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let Some(close) = rest[open..].find(')').map(|c| open + c) else { break };
        let n: Vec<f32> = rest[open + 1..close].split([' ', ',']).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
        let a = |i: usize, d: f32| n.get(i).copied().unwrap_or(d);
        let op = match name {
            "matrix" if n.len() == 6 => Transform::from_row(n[0], n[1], n[2], n[3], n[4], n[5]),
            "translate" => Transform::from_translate(a(0, 0.0), a(1, 0.0)),
            "scale" => Transform::from_scale(a(0, 1.0), a(1, a(0, 1.0))),
            "rotate" => Transform::from_translate(a(1, 0.0), a(2, 0.0)).pre_rotate(a(0, 0.0)).pre_translate(-a(1, 0.0), -a(2, 0.0)),
            _ => Transform::identity(),
        };
        t = t.pre_concat(op);
        rest = &rest[close + 1..];
    }
    t
}

fn path_data(d: &str) -> Option<Path> {
    let bez = BezPath::from_svg(d).ok()?;
    let mut b = PathBuilder::new();
    for el in bez.elements() {
        match *el {
            PathEl::MoveTo(p) => b.move_to(p.x as f32, p.y as f32),
            PathEl::LineTo(p) => b.line_to(p.x as f32, p.y as f32),
            PathEl::QuadTo(c, p) => b.quad_to(c.x as f32, c.y as f32, p.x as f32, p.y as f32),
            PathEl::CurveTo(c1, c2, p) => b.cubic_to(c1.x as f32, c1.y as f32, c2.x as f32, c2.y as f32, p.x as f32, p.y as f32),
            PathEl::ClosePath => b.close(),
        }
    }
    b.finish()
}

fn points(p: &str, close: bool) -> Option<Path> {
    let n: Vec<f32> = p.split([' ', ',', '\n', '\t']).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
    let mut b = PathBuilder::new();
    for (k, xy) in n.chunks_exact(2).enumerate() {
        if k == 0 {
            b.move_to(xy[0], xy[1]);
        } else {
            b.line_to(xy[0], xy[1]);
        }
    }
    if close {
        b.close();
    }
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_take_their_groups_paint_and_transform() {
        let svg = parse(
            r#"<svg width="32" height="16" viewBox="0 0 32 16" fill="none"><defs><mask id="m"><rect width="4" height="4"/></mask></defs>
               <g transform="translate(2 3)" fill="white"><path d="M0 0L10 0L10 10Z"/><circle cx="5" cy="5" r="2" style="fill:#ff0000;opacity:0.5"/></g>
               <rect x="1" y="1" width="3" height="3" stroke="white" stroke-width="2"/></svg>"#,
        )
        .expect("svg");
        assert_eq!(svg.view, [0.0, 0.0, 32.0, 16.0]);
        assert_eq!(svg.shapes.len(), 3, "the mask's rect is not drawn");
        assert_eq!(svg.shapes[0].fill.as_ref().map(|f| &f.0), Some(&Ink::Color(Color::WHITE)));
        assert_eq!(svg.shapes[0].transform, Transform::from_translate(2.0, 3.0));
        assert_eq!(svg.shapes[1].fill.as_ref().map(|f| &f.0), Some(&Ink::Color(Color([1.0, 0.0, 0.0, 0.5]))));
        assert!(svg.shapes[2].fill.is_none() && svg.shapes[2].stroke.as_ref().map(|s| (&s.0, s.1)) == Some((&Ink::Color(Color::WHITE), 2.0)));
    }

    #[test]
    fn gradients_defined_after_their_use_resolve() {
        // Panorama's player-count mask: a solid top, a bottom fading out.
        let svg = parse(
            r#"<svg width="106" height="130" viewBox="0 0 106 130" fill="none"><rect width="106" height="41" fill="white"/>
               <rect y="42" width="106" height="51" fill="url(#fade)" opacity="0.5"/>
               <defs><linearGradient id="fade" x1="53" y1="42" x2="53" y2="93" gradientUnits="userSpaceOnUse">
               <stop stop-color="white"/><stop offset="1" stop-color="white" stop-opacity="0"/></linearGradient></defs></svg>"#,
        )
        .expect("svg");
        assert_eq!(svg.shapes.len(), 2);
        let Some((Ink::Linear { from, to, stops, bbox, .. }, _)) = &svg.shapes[1].fill else { panic!("a gradient fill") };
        assert_eq!((*from, *to, *bbox), ((53.0, 42.0), (53.0, 93.0), false));
        assert_eq!(stops.as_slice(), [(0.0, Color([1.0, 1.0, 1.0, 0.5])), (1.0, Color([1.0, 1.0, 1.0, 0.0]))], "faded by the shape's opacity");
    }
}
