//! Panels as Panorama's renderer draws them ([`crate::display`]): each panel's box shadow,
//! background (a colour, a gradient, an image sized, placed and tiled), border, text and image
//! with their shadows as quads under its transform, a particle scene's sprites and ropes; a panel
//! whose `opacity`, `wash-color`, `brightness`, `saturation`, `blur` or `opacity-mask` applies to
//! it and its children together as a composition layer (a lone quad takes the effects itself,
//! Panorama's fast path); a clipping panel's subtree cut to its box.
//!
//! An element is drawn into three canvases: what blends normally, what adds onto the world
//! (`-s2-mix-blend-mode: additive`, drawn in a second pass under the effects of the panels above
//! it), and where the world shows blurred (`world-blur`).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use cs2_assets::Vpk;
use tiny_skia::{Pixmap, Point, Transform};

use crate::display::{Cmd, Composite, LayerBlend, Particles, Quad, TexId, kind};
use crate::images::{Image, Images};
use cs2_particles::system::Scene;
use crate::raster::{blur_channel, draw_image, premultiplied};
use crate::store::Store;
use crate::style::{Align, BgSize, Blend, Color, Fill, Len, Op, Shadow, ShadowShape, Style};
use crate::text::Fonts;
use crate::tree::{Rect, Tree};

pub(crate) struct Painter<'a> {
    pub tree: &'a Tree,
    pub fonts: &'a mut Fonts,
    pub images: &'a mut Images,
    pub store: &'a mut Store,
    pub vpk: &'a Vpk,
    pub localize: &'a dyn Fn(&str) -> Option<String>,
    /// Panels drawn as elements of their own, left out of the one drawn (they draw over it).
    pub skip: &'a [usize],
    /// The canvas, pixels: `x0 y0 x1 y1`.
    pub canvas: [f32; 4],
    /// The particle scenes, by panel.
    pub scenes: &'a HashMap<usize, Scene>,
}

/// What an element's canvases draw.
pub(crate) struct Lists {
    pub normal: Vec<Cmd>,
    pub additive: Vec<Cmd>,
    pub blur: Vec<Cmd>,
}

/// The effects of the panels above an additive one (its layer does not hold them), and what
/// clipping panels above leave of the canvas (`x0 y0 x1 y1`).
#[derive(Clone, Copy)]
struct Carry {
    opacity: f32,
    wash: [f32; 3],
    brightness: f32,
    clip: [f32; 4],
}

/// `t` applied to `(x, y)`.
fn map(t: &Transform, x: f32, y: f32) -> (f32, f32) {
    (t.sx * x + t.kx * y + t.tx, t.ky * x + t.sy * y + t.ty)
}

/// How many pixels a unit is under `t` (its vertical scale).
fn scale_of(t: &Transform) -> f32 {
    (t.kx * t.kx + t.sy * t.sy).sqrt()
}

/// The transform panel `r` (style `s`) draws itself and its children with under `parent`, in
/// the tree's (absolute) units: its `pre-transform-*` about its centre (a mirrored icon stays
/// in place), then its `transform` about its origin.
pub(crate) fn panel_transform(parent: Transform, s: &Style, r: Rect) -> Transform {
    if s.transform.is_empty() && s.pre_transform.is_empty() {
        return parent;
    }
    let apply = |abs: Transform, ops: &[Op], (px, py): (f32, f32)| {
        let mut abs = abs.pre_translate(px, py);
        for op in ops {
            abs = match *op {
                Op::Translate(x, y) => abs.pre_translate(x.of(r.w), y.of(r.h)),
                Op::Scale(sx, sy) => abs.pre_scale(sx, sy),
                Op::Rotate(deg) => abs.pre_rotate(deg),
            };
        }
        abs.pre_translate(-px, -py)
    };
    let origin = (r.x + s.origin.0.of(r.w), r.y + s.origin.1.of(r.h));
    let abs = apply(parent, &s.transform, origin);
    apply(abs, &s.pre_transform, (r.x + r.w / 2.0, r.y + r.h / 2.0))
}

/// Whether panel `i` draws anything itself (a background of some colour, a border, a shadow,
/// text, an image, a blurred world, a particle scene that runs: not `startActive="false"`).
pub(crate) fn draws(tree: &Tree, i: usize) -> bool {
    let p = &tree.panels[i];
    let s = &p.style;
    s.background.as_ref().is_some_and(|f| match f {
        Fill::Color(c) => c.0[3] > 0.0,
        Fill::Linear { stops, .. } | Fill::Radial { stops, .. } => stops.iter().any(|(_, c)| c.0[3] > 0.0),
    })
        || s.background_image.is_some()
        || s.border.iter().any(Option::is_some)
        || s.box_shadow.is_some()
        || s.world_blur
        || (crate::tree::is_label(&p.kind) && (p.text.is_some() || p.runs.is_some()))
        || (crate::tree::is_image(&p.kind) && p.src.is_some())
        || p.kind == "ParticleScenePanel"
}

/// How far a shadow reaches past what casts it.
fn reach(s: &Option<Shadow>) -> f32 {
    s.map_or(0.0, |s| s.x.abs().max(s.y.abs()) + s.blur * 2.0 + s.spread.max(0.0))
}

/// The bounds of what panel `i` and its shown descendants draw (empty containers left out,
/// shadows and blurs included), their transforms applied under `parent`, joined to `acc`.
pub(crate) fn bounds(tree: &Tree, i: usize, parent: Transform, acc: Option<Rect>, skip: &[usize]) -> Option<Rect> {
    bounds_of(tree, i, parent, acc, skip, true)
}

/// [`bounds`] without the particle scenes, which draw only while an effect plays (a kill's
/// flourish over the ammo): the box of what stays on the screen.
pub(crate) fn solid_bounds(tree: &Tree, i: usize, parent: Transform, acc: Option<Rect>, skip: &[usize]) -> Option<Rect> {
    bounds_of(tree, i, parent, acc, skip, false)
}

fn bounds_of(tree: &Tree, i: usize, parent: Transform, acc: Option<Rect>, skip: &[usize], particles: bool) -> Option<Rect> {
    let p = &tree.panels[i];
    if !p.style.visible || p.style.opacity <= 0.0 {
        return acc;
    }
    let s = &p.style;
    let abs = panel_transform(parent, s, p.rect);
    let mut acc = acc;
    let r = p.rect;
    let draws = draws(tree, i) && (particles || p.kind != "ParticleScenePanel");
    if draws && r.w > 0.0 && r.h > 0.0 {
        let m = reach(&s.text_shadow).max(reach(&s.img_shadow)).max(reach(&s.box_shadow));
        let mut corners = [(r.x - m, r.y - m), (r.x + r.w + m, r.y - m), (r.x - m, r.y + r.h + m), (r.x + r.w + m, r.y + r.h + m)].map(|(x, y)| Point::from_xy(x, y));
        abs.map_points(&mut corners);
        let (x0, y0) = corners.iter().fold((f32::MAX, f32::MAX), |(x, y), c| (x.min(c.x), y.min(c.y)));
        let (x1, y1) = corners.iter().fold((f32::MIN, f32::MIN), |(x, y), c| (x.max(c.x), y.max(c.y)));
        acc = Some(join(acc, Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }));
    }
    let before = acc;
    let mut children = None;
    for &c in p.children.iter().filter(|c| !skip.contains(c)) {
        children = bounds_of(tree, c, abs, children, skip, particles);
    }
    // A clipping panel's children show within its cut only.
    if let Some(cut) = s.cut(r)
        && let Some(b) = children
    {
        let mut corners = [(cut.x, cut.y), (cut.x + cut.w, cut.y), (cut.x, cut.y + cut.h), (cut.x + cut.w, cut.y + cut.h)].map(|(x, y)| Point::from_xy(x, y));
        abs.map_points(&mut corners);
        let (x0, y0) = corners.iter().fold((f32::MAX, f32::MAX), |(x, y), c| (x.min(c.x), y.min(c.y)));
        let (x1, y1) = corners.iter().fold((f32::MIN, f32::MIN), |(x, y), c| (x.max(c.x), y.max(c.y)));
        let (bx0, by0, bx1, by1) = (b.x.max(x0), b.y.max(y0), (b.x + b.w).min(x1), (b.y + b.h).min(y1));
        children = (bx1 > bx0 && by1 > by0).then_some(Rect { x: bx0, y: by0, w: bx1 - bx0, h: by1 - by0 });
    }
    if let Some(b) = children {
        acc = Some(join(acc, b));
    }
    // A blurred panel spreads what it and its children draw.
    if s.blur > 0.0
        && let Some(b) = acc.filter(|_| acc != before || draws)
    {
        let m = s.blur * 3.0 * scale_of(&abs);
        acc = Some(Rect { x: b.x - m, y: b.y - m, w: b.w + 2.0 * m, h: b.h + 2.0 * m });
    }
    acc
}

/// Whether `a` and `b` share any area.
fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

fn join(acc: Option<Rect>, r: Rect) -> Rect {
    match acc {
        None => r,
        Some(a) => {
            let (x, y) = (a.x.min(r.x), a.y.min(r.y));
            Rect { x, y, w: (a.x + a.w).max(r.x + r.w) - x, h: (a.y + a.h).max(r.y + r.h) - y }
        }
    }
}

/// Whether panel style `s` casts a shadow outside its box.
fn outer_shadow(s: &Style) -> bool {
    s.box_shadow.is_some_and(|sh| sh.shape != ShadowShape::Inset && sh.color.0[3] > 0.0)
}

/// Whether panel style `s` needs its subtree drawn as a layer.
fn layered(s: &Style) -> bool {
    s.opacity < 0.999 || s.wash.is_some() || (s.brightness - 1.0).abs() > 0.001 || (s.saturation - 1.0).abs() > 0.001 || s.blur > 0.0 || s.opacity_mask.is_some() || s.radial_clip.is_some()
}

/// The canvas pixel box (whole pixels, a pixel of margin) of `b` within `canvas`.
fn pixel_box(b: Rect, canvas: [f32; 4]) -> Option<[i32; 4]> {
    let x0 = (b.x.floor() - 1.0).max(canvas[0]);
    let y0 = (b.y.floor() - 1.0).max(canvas[1]);
    let x1 = ((b.x + b.w).ceil() + 1.0).min(canvas[2]);
    let y1 = ((b.y + b.h).ceil() + 1.0).min(canvas[3]);
    (x1 > x0 && y1 > y0).then_some([x0 as i32, y0 as i32, x1 as i32, y1 as i32])
}

/// `t`'s matrix as a quad takes it: `a b c d tx ty`.
fn matrix(t: &Transform) -> [f32; 6] {
    [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty]
}

/// The canvas box (`x0 y0 x1 y1`, whole pixels taking in those partly covered) of panel rect
/// `r` under `t`, as a clipping panel cuts.
fn clip_box(t: &Transform, r: Rect) -> [f32; 4] {
    let mut corners = [(r.x, r.y), (r.x + r.w, r.y), (r.x, r.y + r.h), (r.x + r.w, r.y + r.h)].map(|(x, y)| Point::from_xy(x, y));
    t.map_points(&mut corners);
    let b = corners.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, c| [b[0].min(c.x), b[1].min(c.y), b[2].max(c.x), b[3].max(c.y)]);
    [b[0].floor(), b[1].floor(), b[2].ceil(), b[3].ceil()]
}

fn intersect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

fn is_empty(c: [f32; 4]) -> bool {
    c[2] <= c[0] || c[3] <= c[1]
}

fn as_rect(c: [f32; 4]) -> Rect {
    Rect { x: c[0], y: c[1], w: c[2] - c[0], h: c[3] - c[1] }
}

/// `r` (`x0 y0 x1 y1`) grown by `m` on each side.
fn grow(r: [f32; 4], m: f32) -> [f32; 4] {
    [r[0] - m, r[1] - m, r[2] + m, r[3] + m]
}

fn color(c: Color) -> [f32; 4] {
    premultiplied(c)
}

/// An image's identity while it is kept (its decoded pixels' or paths' address).
fn image_id(image: &Image) -> usize {
    match image {
        Image::Raster(p) => Arc::as_ptr(p) as usize,
        Image::Vector(s) => Arc::as_ptr(s) as usize,
    }
}

/// `count` pixels of an image drawn at `units` units under scale `scale`: whole pixels, one at
/// least.
fn pixels(units: f32, scale: f32) -> u32 {
    (units * scale).ceil().max(1.0) as u32
}

impl Painter<'_> {
    /// Panel `i` and its children, the tree's units mapped to canvas pixels by `base`.
    pub fn paint(&mut self, i: usize, base: Transform) -> Lists {
        let full = self.canvas;
        let mut normal = Vec::new();
        self.panel(&mut normal, i, base, full, true);
        let mut additive = Vec::new();
        self.additive(&mut additive, i, base, Carry { opacity: 1.0, wash: [1.0; 3], brightness: 1.0, clip: full });
        let mut blur = Vec::new();
        self.blur_mask(&mut blur, i, base, 1.0);
        Lists { normal, additive, blur }
    }

    /// Panel `i` into `out` within `clip`; `normal_pass` leaves additive panels to
    /// [`Self::additive`].
    fn panel(&mut self, out: &mut Vec<Cmd>, i: usize, parent: Transform, clip: [f32; 4], normal_pass: bool) {
        let p = &self.tree.panels[i];
        let s = &p.style;
        if !s.visible || s.opacity <= 0.0 || (normal_pass && s.blend == Blend::Additive) {
            return;
        }
        if normal_pass && s.world_blur {
            self.world_shape(out, i, parent, s.opacity, clip, true);
        }
        if layered(s) {
            self.layer(out, i, parent, None, clip, normal_pass);
            return;
        }
        let abs = panel_transform(parent, s, p.rect);
        // A clipping panel's subtree shows within its cut; its own shadow lies outside it.
        let cut = s.cut(p.rect).map_or(clip, |cut| intersect(clip, clip_box(&abs, cut)));
        if !is_empty(cut) || (outer_shadow(s) && !is_empty(clip)) {
            self.contents(out, i, abs, cut, clip, normal_pass);
        }
    }

    /// The additive pass: each additive panel's subtree, under the effects of the panels above.
    fn additive(&mut self, out: &mut Vec<Cmd>, i: usize, parent: Transform, carry: Carry) {
        let p = &self.tree.panels[i];
        let s = &p.style;
        if !s.visible || s.opacity <= 0.0 {
            return;
        }
        if s.blend == Blend::Additive {
            self.layer(out, i, parent, Some(carry), carry.clip, false);
            return;
        }
        let abs = panel_transform(parent, s, p.rect);
        let wash = s.wash.map_or([1.0; 3], |c| [c.0[0], c.0[1], c.0[2]]);
        // A clipping panel cuts the additive panels under it too.
        let clip = s.cut(p.rect).map_or(carry.clip, |cut| intersect(carry.clip, clip_box(&abs, cut)));
        if is_empty(clip) {
            return;
        }
        let carry = Carry { opacity: carry.opacity * s.opacity, wash: [0, 1, 2].map(|k| carry.wash[k] * wash[k]), brightness: carry.brightness * s.brightness, clip };
        if s.world_blur {
            self.world_shape(out, i, parent, carry.opacity, clip, true);
        }
        for c in self.children(i) {
            self.additive(out, c, abs, carry);
        }
    }

    /// The blur pass: the shapes of `world-blur` panels, at their opacity down the tree.
    fn blur_mask(&mut self, out: &mut Vec<Cmd>, i: usize, parent: Transform, opacity: f32) {
        let p = &self.tree.panels[i];
        let s = &p.style;
        if !s.visible || s.opacity <= 0.0 {
            return;
        }
        let (abs, opacity) = (panel_transform(parent, s, p.rect), opacity * s.opacity);
        if s.world_blur {
            self.world_shape(out, i, parent, opacity, self.canvas, false);
        }
        for c in self.children(i) {
            self.blur_mask(out, c, abs, opacity);
        }
    }

    /// `world-blur` panel `i`'s shape (its box, rounded, under its opacity mask) at `opacity`
    /// within `clip`: in the blur pass, where the world shows blurred; `cut`, cutting away the
    /// panels under it, as CS2 shows the world under such a panel rather than them.
    fn world_shape(&mut self, out: &mut Vec<Cmd>, i: usize, parent: Transform, opacity: f32, clip: [f32; 4], cut: bool) {
        let tree = self.tree;
        let (s, r) = (&tree.panels[i].style, tree.panels[i].rect);
        if r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        let abs = panel_transform(parent, s, r);
        let local = abs.pre_translate(r.x, r.y);
        let px = 1.0 / scale_of(&local).max(1e-3);
        let shape = [0.0, 0.0, r.w, r.h];
        let mut q = Quad::new(kind::FILL, matrix(&local), grow(shape, px), [opacity; 4], clip);
        q.shape = shape;
        q.round(s.corner_radii(r.w, r.h));
        let mask = s.opacity_mask.clone().and_then(|src| self.mask(&src, r, abs));
        if mask.is_none() && !cut {
            out.push(Cmd::Quad(q, None));
        } else if let Some(b) = bounds(tree, i, parent, None, self.skip)
            && let Some(px) = pixel_box(b, self.canvas)
        {
            out.push(Cmd::Push(px));
            out.push(Cmd::Quad(q, None));
            out.push(Cmd::Pop(Composite { tint: [1.0; 4], saturation: 1.0, blur: 0.0, mask, clip, radial: None, blend: if cut { LayerBlend::Cut } else { LayerBlend::Over } }));
        }
    }

    /// Panel `i`'s children in drawing order (by `z-index`), but those drawn apart.
    fn children(&self, i: usize) -> Vec<usize> {
        let tree = self.tree;
        let mut children: Vec<usize> = tree.panels[i].children.iter().copied().filter(|c| !self.skip.contains(c)).collect();
        children.sort_by(|a, b| tree.panels[*a].style.z_index.total_cmp(&tree.panels[*b].style.z_index));
        children
    }

    /// Panel `i`'s subtree as a composition layer with its effects (and `carry`'s), within
    /// `clip` (cut to the panel's box too when it clips); a lone quad takes the effects itself.
    fn layer(&mut self, out: &mut Vec<Cmd>, i: usize, parent: Transform, carry: Option<Carry>, clip: [f32; 4], normal_pass: bool) {
        let tree = self.tree;
        let (s, r) = (&tree.panels[i].style, tree.panels[i].rect);
        let abs = panel_transform(parent, s, r);
        // Its own shadow lies outside its cut.
        let outer = clip;
        let clip = s.cut(r).map_or(clip, |cut| intersect(clip, clip_box(&abs, cut)));
        let shown = if outer_shadow(s) { outer } else { clip };
        if is_empty(shown) {
            return;
        }
        let Some(b) = bounds(tree, i, parent, None, self.skip) else { return };
        let b = intersect([b.x, b.y, b.x + b.w, b.y + b.h], shown);
        if is_empty(b) {
            return;
        }
        let Some(px) = pixel_box(as_rect(b), self.canvas) else { return };
        let mut inner = Vec::new();
        self.contents(&mut inner, i, abs, clip, outer, normal_pass);
        if inner.is_empty() {
            return;
        }
        // An additive panel's layer adds its light onto what holds it (the additive canvas
        // gathers every additive panel's); a lone quad of another takes the effects itself.
        let blend = if carry.is_some() { LayerBlend::Add } else { LayerBlend::Over };
        let carry = carry.unwrap_or(Carry { opacity: 1.0, wash: [1.0; 3], brightness: 1.0, clip: shown });
        let wash = s.wash.map_or([1.0; 3], |c| [c.0[0], c.0[1], c.0[2]]);
        let b = s.brightness * carry.brightness;
        let tint = [wash[0] * carry.wash[0] * b, wash[1] * carry.wash[1] * b, wash[2] * carry.wash[2] * b, (s.opacity * carry.opacity).clamp(0.0, 1.0)];
        let mask = s.opacity_mask.clone().and_then(|src| self.mask(&src, r, abs));
        let blur = s.blur * scale_of(&abs);
        // The cut sector round its point on the canvas, turned with the panel.
        let radial = s.radial_clip.map(|(x, y, start, sweep)| {
            let (cx, cy) = map(&abs, r.x + x.of(r.w), r.y + y.of(r.h));
            [cx, cy, start + abs.ky.atan2(abs.sx).to_degrees(), sweep]
        });
        if blend == LayerBlend::Over
            && blur <= 0.0
            && mask.is_none()
            && radial.is_none()
            && inner.len() == 1
            && let Some(Cmd::Quad(q, tex)) = inner.first_mut()
            && !q.has_effects()
        {
            q.tint = tint;
            q.params[3] = s.saturation;
            out.push(Cmd::Quad(*q, *tex));
            return;
        }
        out.push(Cmd::Push(px));
        out.append(&mut inner);
        out.push(Cmd::Pop(Composite { tint, saturation: s.saturation, blur, mask, clip: shown, radial, blend }));
    }

    /// Panel `i` and its children within `clip` (its own cut); its outer shadow within `outer`
    /// (what cuts the panel itself).
    fn contents(&mut self, out: &mut Vec<Cmd>, i: usize, abs: Transform, clip: [f32; 4], outer: [f32; 4], normal_pass: bool) {
        let tree = self.tree;
        let p = &tree.panels[i];
        let (s, r) = (&p.style, p.rect);
        let local = abs.pre_translate(r.x, r.y);
        let m = matrix(&local);
        let px = 1.0 / scale_of(&local).max(1e-3);
        let radius = s.corner_radii(r.w, r.h);
        let shape = [0.0, 0.0, r.w, r.h];
        let shadow = s.box_shadow.filter(|sh| sh.color.0[3] > 0.0 && r.w > 0.0 && r.h > 0.0).map(|sh| {
            // The box moved by the offset and spread (an inset shadow's inwards), blurred by
            // half the blur length (a negative one's edge hard).
            let spread = if sh.shape == ShadowShape::Inset { -sh.spread } else { sh.spread };
            let cast = [sh.x - spread, sh.y - spread, r.w + sh.x + spread, r.h + sh.y + spread];
            let sigma = sh.blur.max(0.0) / 2.0;
            let area = if sh.shape == ShadowShape::Inset { grow(shape, px) } else { grow(cast, sigma * 3.0 + 2.0 * px) };
            let mut q = Quad::new(kind::BOX_SHADOW, m, area, color(sh.color), if sh.shape == ShadowShape::Inset { clip } else { outer });
            q.shape = cast;
            q.gradient = shape;
            q.shadow = sh.shape as u32;
            q.round(radius);
            q.params = [spread, sigma, sh.strength, 1.0];
            (sh.shape, q)
        });
        // An outer shadow lies under the box, an inner one over its background.
        if let Some((_, q)) = shadow.filter(|(shape, _)| *shape != ShadowShape::Inset) {
            out.push(Cmd::Quad(q, None));
        }
        if let Some(fill) = s.background.as_ref().filter(|_| r.w > 0.0 && r.h > 0.0) {
            let (mut q, tex) = match fill {
                Fill::Color(c) => (Quad::new(kind::FILL, m, grow(shape, px), color(*c), clip), None),
                Fill::Linear { from, to, stops } => {
                    let mut q = Quad::new(kind::LINEAR, m, grow(shape, px), [1.0; 4], clip);
                    q.gradient = [from.0 * r.w, from.1 * r.h, to.0 * r.w, to.1 * r.h];
                    (q, self.store.gradient(stops))
                }
                Fill::Radial { center, radius: reach, stops } => {
                    let mut q = Quad::new(kind::RADIAL, m, grow(shape, px), [1.0; 4], clip);
                    q.gradient = [center.0 * r.w, center.1 * r.h, (reach.0 * r.w).max(reach.1 * r.h).max(1.0), 0.0];
                    (q, self.store.gradient(stops))
                }
            };
            q.shape = shape;
            q.round(radius);
            if q.kind == kind::FILL || tex.is_some() {
                out.push(Cmd::Quad(q, tex));
            }
        }
        if let Some(image) = s.background_image.as_deref().and_then(|src| self.images.get(self.vpk, src)) {
            self.background_image(out, &image, s, r, local, radius, clip);
        }
        if let Some((_, q)) = shadow.filter(|(shape, _)| *shape == ShadowShape::Inset) {
            out.push(Cmd::Quad(q, None));
        }
        match s.uniform_border() {
            Some((width, c)) => {
                if width > 0.0 && r.w > 0.0 && r.h > 0.0 {
                    let mut q = Quad::new(kind::FILL, m, grow(shape, px), color(c), clip);
                    q.shape = shape;
                    q.round(radius);
                    q.params[0] = width;
                    out.push(Cmd::Quad(q, None));
                }
            }
            // Sides of their own: each a strip along its edge.
            None => {
                let strip = |side: usize, w: f32| match side {
                    0 => [0.0, 0.0, r.w, w],
                    1 => [r.w - w, 0.0, r.w, r.h],
                    2 => [0.0, r.h - w, r.w, r.h],
                    _ => [0.0, 0.0, w, r.h],
                };
                for (side, border) in s.border.iter().enumerate() {
                    let Some((width, c)) = *border else { continue };
                    if width > 0.0 {
                        let area = strip(side, width);
                        let mut q = Quad::new(kind::FILL, m, grow(area, px), color(c), clip);
                        q.shape = area;
                        out.push(Cmd::Quad(q, None));
                    }
                }
            }
        }
        match p.kind.as_str() {
            kind if crate::tree::is_image(kind) => self.image(out, i, local, clip),
            kind if crate::tree::is_label(kind) => self.label(out, i, local, clip),
            "ParticleScenePanel" => self.particles(out, i, local, clip),
            "CSGOCrosshairPreview" => self.crosshair(out, i, local, clip),
            _ => {}
        }
        // What lies wholly outside the clip (a long list scrolled away) is not drawn.
        let shown = as_rect(clip);
        for c in self.children(i) {
            if bounds(tree, c, abs, None, self.skip).is_some_and(|b| overlaps(b, shown)) {
                self.panel(out, c, abs, clip, normal_pass);
            }
        }
    }

    /// A background image: sized by `background-size` (stretched over the panel without one),
    /// placed by `background-position`, tiled within the panel's rounded box unless
    /// `no-repeat`, at `background-img-opacity`.
    #[allow(clippy::too_many_arguments)]
    fn background_image(&mut self, out: &mut Vec<Cmd>, image: &Image, s: &Style, r: Rect, local: Transform, radius: [[f32; 2]; 4], clip: [f32; 4]) {
        let (nw, nh) = image.natural();
        let (tw, th) = match s.background_size {
            None => (r.w, r.h),
            Some((BgSize::Contain | BgSize::Cover, _)) if nw > 0.0 && nh > 0.0 => {
                let cover = matches!(s.background_size, Some((BgSize::Cover, _)));
                let k = if cover { (r.w / nw).max(r.h / nh) } else { (r.w / nw).min(r.h / nh) };
                (nw * k, nh * k)
            }
            Some((w, h)) => {
                let dim = |d: BgSize, of: f32| match d {
                    BgSize::Len(l) => Some(l.of(of)),
                    _ => None,
                };
                match (dim(w, r.w), dim(h, r.h)) {
                    (Some(w), Some(h)) => (w, h),
                    (Some(w), None) if nw > 0.0 => (w, w * nh / nw),
                    (None, Some(h)) if nh > 0.0 => (h * nw / nh, h),
                    _ => (nw, nh),
                }
            }
        };
        if tw <= 0.0 || th <= 0.0 {
            return;
        }
        let place = |p: Len, room: f32| match p {
            Len::Percent(q) => room * q / 100.0,
            Len::Px(x) => x,
        };
        let from = |p: Len, end: bool, room: f32| if end { room - place(p, room) } else { place(p, room) };
        let (x, y) = (from(s.background_position.0, s.background_from_end.0, r.w - tw), from(s.background_position.1, s.background_from_end.1, r.h - th));
        let opacity = s.background_img_opacity.clamp(0.0, 1.0);
        match image {
            Image::Raster(pixmap) if s.background_repeat && s.background_size.is_some() => {
                let Some(tex) = self.store.raster(pixmap) else { return };
                // Not anti-aliased, the panel's box tiled (a faint dot grid at
                // `background-img-opacity: 0.015` shows nothing at its edge).
                let shape = [0.0, 0.0, r.w, r.h];
                let mut q = Quad::new(kind::TILED, matrix(&local), shape, [opacity; 4], clip);
                q.round(radius);
                q.uv = [-x / tw, -y / th, (r.w - x) / tw, (r.h - y) / th];
                out.push(Cmd::Quad(q, Some(tex)));
            }
            // Not past the panel's box (`cover` overflows it).
            _ => {
                let inside = intersect(clip, clip_box(&local, Rect { x: 0.0, y: 0.0, w: r.w, h: r.h }));
                self.image_quad(out, image, Rect { x, y, w: tw, h: th }, local, opacity, inside);
            }
        }
    }

    /// `image` over `dest` (in the units `local` maps) at `opacity`.
    fn image_quad(&mut self, out: &mut Vec<Cmd>, image: &Image, dest: Rect, local: Transform, opacity: f32, clip: [f32; 4]) {
        if dest.w <= 0.0 || dest.h <= 0.0 {
            return;
        }
        let scale = scale_of(&local);
        let tex = match image {
            Image::Raster(pixmap) => self.store.raster(pixmap),
            Image::Vector(svg) => self.store.vector(svg, pixels(dest.w, scale), pixels(dest.h, scale)),
        };
        let Some(tex) = tex else { return };
        let q = Quad::new(kind::IMAGE, matrix(&local), [dest.x, dest.y, dest.x + dest.w, dest.y + dest.h], [opacity; 4], clip);
        out.push(Cmd::Quad(q, Some(tex)));
    }

    /// Panel `i`'s particle scene within its box: each renderer's batch drawn by CS2's
    /// `spritecard` over the box.
    fn particles(&mut self, out: &mut Vec<Cmd>, i: usize, local: Transform, clip: [f32; 4]) {
        let Some(scene) = self.scenes.get(&i) else { return };
        let r = self.tree.panels[i].rect;
        let panel = clip_box(&local, Rect { x: 0.0, y: 0.0, w: r.w, h: r.h });
        let clip = intersect(clip, panel);
        if is_empty(clip) {
            return;
        }
        let Some(view) = scene.view(r.w, r.h) else { return };
        for b in scene.draws() {
            let Some(textures) = b.textures.iter().map(|(name, t)| Some((*name, self.store.texels(t)?))).collect::<Option<Vec<_>>>() else { continue };
            out.push(Cmd::Particles(Arc::new(Particles {
                features: b.features,
                view: Arc::clone(&view),
                vertex: b.vertex,
                pixel: b.pixel,
                textures,
                instances: b.instances,
                count: b.count,
                viewport: [panel[0], panel[1], panel[2] - panel[0], panel[3] - panel[1]],
                scissor: clip,
            })));
        }
    }

    /// Panel `i`'s crosshair (`CCSGO_CrosshairPreview`): its shapes about the panel's centre
    /// pixel (`floor(w / 2)`, `floor(h / 2)` from its corner), within its box.
    fn crosshair(&mut self, out: &mut Vec<Cmd>, i: usize, local: Transform, clip: [f32; 4]) {
        let Some((_, params)) = self.tree.crosshair.as_ref().filter(|(p, _)| *p == i) else { return };
        let r = self.tree.panels[i].rect;
        let panel = clip_box(&local, Rect { x: 0.0, y: 0.0, w: r.w, h: r.h });
        let clip = intersect(clip, panel);
        if is_empty(clip) {
            return;
        }
        let origin = [(panel[0].floor() + ((panel[2] - panel[0]) * 0.5).floor()) as i32, (panel[1].floor() + ((panel[3] - panel[1]) * 0.5).floor()) as i32];
        let clip = [clip[0].floor() as i32, clip[1].floor() as i32, clip[2].ceil() as i32, clip[3].ceil() as i32];
        out.push(Cmd::Crosshair(Arc::new(crate::display::Crosshair { params: Arc::clone(params), origin, clip })));
    }

    fn label(&mut self, out: &mut Vec<Cmd>, i: usize, local: Transform, clip: [f32; 4]) {
        let tree = self.tree;
        let (s, r) = (&tree.panels[i].style, tree.panels[i].rect);
        let face = self.fonts.face(&s.font_family, s.font_weight, s.italic, s.condensed);
        let (cx, cy) = (s.padding[3], s.padding[0]);
        let cw = r.w - s.padding[1] - s.padding[3];
        let (mut size, mut spacing) = (s.font_size, s.letter_spacing);
        // Lines of runs: code's coloured runs (wrapped as the layout measured them), else the
        // text in the label's colour, wrapped when the label is too narrow for it (or shrunk).
        let lines: Vec<Vec<(String, Color)>> = match &tree.panels[i].runs {
            Some(runs) => self.fonts.wrap_runs(face, runs, size, s.letter_spacing, (cw > 0.0).then_some(cw + 0.5)),
            None => {
                let mut text = tree.label_text(i, self.localize);
                if s.uppercase {
                    text = crate::text::uppercase(&text);
                }
                if text.is_empty() {
                    return;
                }
                let ch = r.h - s.padding[0] - s.padding[2];
                // Wrapped where the label is narrower than its text (by more than rounding).
                let wrap = |size: f32, spacing: f32| {
                    if s.nowrap || cw <= 0.0 || self.fonts.width(face, &text, size, spacing) <= cw + 0.5 { vec![text.clone()] } else { self.fonts.wrap(face, &text, size, spacing, cw) }
                };
                if s.shrink && cw > 0.0 {
                    // "Lower the font size to fit" (Panorama's property reference): wrapped as any
                    // label, its size (and spacing) lowered until the lines fit its box, no lower
                    // than its minimum (the ellipsis cutting what still overflows).
                    let fits = |k: f32| {
                        let lines = wrap(size * k, spacing * k);
                        lines.len() as f32 * self.fonts.line(face, size * k).1 <= ch + 0.5 && lines.iter().all(|l| self.fonts.width(face, l, size * k, spacing * k) <= cw + 0.5)
                    };
                    if !fits(1.0) {
                        let (mut lo, mut hi) = ((s.shrink_min / size).clamp(0.05, 1.0), 1.0);
                        for _ in 0..12 {
                            let mid = (lo + hi) / 2.0;
                            if fits(mid) { lo = mid } else { hi = mid }
                        }
                        size *= lo;
                        spacing *= lo;
                    }
                }
                let mut lines = wrap(size, spacing);
                if s.ellipsis && cw > 0.0 {
                    // As many lines as the label holds, the last cut short with `…` when text
                    // is left over or it runs past the label.
                    let line = self.fonts.line(face, size).1;
                    let room = (((r.h - s.padding[0] - s.padding[2] + 0.5) / line).floor() as usize).max(1);
                    let cut = lines.len() > room;
                    lines.truncate(room);
                    if let Some(last) = lines.last_mut()
                        && (cut || self.fonts.width(face, last, size, spacing) > cw + 0.5)
                    {
                        let mut chars: Vec<char> = last.trim_end().chars().collect();
                        while !chars.is_empty() && self.fonts.width(face, &format!("{}…", chars.iter().collect::<String>()), size, spacing) > cw {
                            chars.pop();
                        }
                        *last = format!("{}…", chars.iter().collect::<String>().trim_end());
                    }
                }
                lines.into_iter().map(|l| vec![(l, s.color)]).collect()
            }
        };
        let (_, line_height) = self.fonts.line(face, size);
        // Shrunk text stays in the middle of the line its full size takes.
        let top = cy + (self.fonts.line(face, s.font_size).1 - line_height).max(0.0) / 2.0;
        let scale = scale_of(&local);
        // A line wider than the label (a word it cannot wrap) is cut at its sides, as Panorama's
        // squished labels are.
        let (left, _) = map(&local, 0.0, 0.0);
        let (right, _) = map(&local, r.w, 0.0);
        let sides = [left.min(right).floor(), f32::MIN, left.max(right).ceil(), f32::MAX];
        for (n, line) in lines.iter().enumerate() {
            let whole: String = line.iter().map(|(t, _)| t.as_str()).collect();
            let width = self.fonts.width(face, whole.trim_end(), size, spacing);
            let x = match s.text_align {
                Align::Start => cx,
                Align::Center => cx + (cw - width) / 2.0,
                Align::End => cx + cw - width,
            };
            let y = top + line_height * n as f32;
            let cut = width > cw + 0.5;
            // The glyphs of each run from where the last ended, at whole canvas pixels.
            let (fonts, store) = (&mut *self.fonts, &mut *self.store);
            let mut glyphs: Vec<(Quad, TexId)> = Vec::new();
            let mut placed: Vec<(crate::text::GlyphKey, i32, i32)> = Vec::new();
            let mut pen = x;
            for (run, c) in line {
                let (ox, oy) = map(&local, pen, y);
                let c = color(*c);
                for g in fonts.layout(face, run, size * scale, spacing * scale) {
                    let (gx, gy) = ((ox + g.x).round(), (oy + g.y).round());
                    placed.push((g.key, gx as i32, gy as i32));
                    let Some((page, uv)) = store.glyph(g.key, g.width, g.height, g.coverage) else { continue };
                    let mut q = Quad::new(kind::GLYPH, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], [gx, gy, gx + g.width as f32, gy + g.height as f32], c, if cut { intersect(clip, sides) } else { clip });
                    q.uv = uv;
                    glyphs.push((q, page));
                }
                pen += fonts.width(face, run, size, spacing) + spacing;
            }
            if let Some(sh) = s.text_shadow.filter(|sh| sh.color.0[3] > 0.0)
                && !glyphs.is_empty()
            {
                // The shadow of the line's glyphs: offset, blurred by half the blur length,
                // strengthened and coloured; cut where the line is, moved with it.
                let (dx, dy) = ((local.sx * sh.x + local.kx * sh.y).round(), (local.ky * sh.x + local.sy * sh.y).round());
                let sigma = sh.blur * scale / 2.0;
                let margin = (sigma * 3.0).ceil() + 1.0;
                let shifted = if cut { intersect(clip, [sides[0] + dx, sides[1], sides[2] + dx, sides[3]]) } else { clip };
                let runs: Vec<(String, f32, f32)> = {
                    let mut pen = x;
                    line.iter()
                        .map(|(run, _)| {
                            let (ox, oy) = map(&local, pen, y);
                            pen += fonts.width(face, run, size, spacing) + spacing;
                            (run.clone(), ox, oy)
                        })
                        .collect()
                };
                if let Some((tex, area)) = text_shadow(fonts, store, face, (size * scale, spacing * scale), &runs, &placed, sigma, margin) {
                    let area = [area[0] + dx, area[1] + dy, area[2] + dx, area[3] + dy];
                    let mut q = Quad::new(kind::SHADOW, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], area, color(sh.color), shifted);
                    q.params[2] = sh.strength;
                    out.push(Cmd::Quad(q, Some(tex)));
                }
            }
            out.extend(glyphs.into_iter().map(|(q, page)| Cmd::Quad(q, Some(page))));
        }
    }

    fn image(&mut self, out: &mut Vec<Cmd>, i: usize, local: Transform, clip: [f32; 4]) {
        let tree = self.tree;
        let p = &tree.panels[i];
        let Some(image) = p.src.as_deref().and_then(|src| self.images.get(self.vpk, src)) else { return };
        let (s, r) = (&p.style, p.rect);
        let natural = image.natural();
        let natural = match p.texture_size {
            (Some(tw), Some(th)) => (tw, th),
            (Some(tw), None) if natural.0 > 0.0 => (tw, tw * natural.1 / natural.0),
            (None, Some(th)) if natural.1 > 0.0 => (th * natural.0 / natural.1, th),
            _ => natural,
        };
        let (cx, cy, cw, ch) = (s.padding[3], s.padding[0], r.w - s.padding[1] - s.padding[3], r.h - s.padding[0] - s.padding[2]);
        let (w, h) = match p.scaling.as_str() {
            "none" => natural,
            "stretch" => (cw, ch),
            scaling if natural.0 > 0.0 && natural.1 > 0.0 => {
                let k = if scaling.contains("cover") { (cw / natural.0).max(ch / natural.1) } else { (cw / natural.0).min(ch / natural.1) };
                (natural.0 * k, natural.1 * k)
            }
            _ => (cw, ch),
        };
        let dest = Rect { x: cx + (cw - w) / 2.0, y: cy + (ch - h) / 2.0, w, h };
        if let Some(sh) = s.img_shadow.filter(|sh| sh.color.0[3] > 0.0)
            && dest.w > 0.0
            && dest.h > 0.0
        {
            // The image's alpha at its size on the canvas, blurred by half the blur length.
            let scale = scale_of(&local);
            let sigma = sh.blur * scale / 2.0;
            let margin = (sigma * 3.0).ceil() + 1.0;
            let (dw, dh) = (pixels(dest.w, scale), pixels(dest.h, scale));
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            ("image shadow", image_id(&image), dw, dh, sigma.to_bits()).hash(&mut hash);
            let made = self.store.shadow(hash.finish(), || {
                let m = margin as u32;
                let (w, h) = (dw + 2 * m, dh + 2 * m);
                let mut canvas = Pixmap::new(w, h)?;
                draw_image(&mut canvas, &image, Rect { x: margin, y: margin, w: dw as f32, h: dh as f32 }, Transform::identity(), 1.0);
                let mut alpha: Vec<u8> = canvas.data().chunks_exact(4).map(|px| px[3]).collect();
                blur_channel(&mut alpha, w as usize, h as usize, sigma);
                Some((w, h, alpha))
            });
            if let Some(tex) = made {
                // In the image's units: the blurred box around it, moved by the offset.
                let m = margin / scale.max(1e-3);
                let area = [dest.x + sh.x - m, dest.y + sh.y - m, dest.x + sh.x + dw as f32 / scale.max(1e-3) + m, dest.y + sh.y + dh as f32 / scale.max(1e-3) + m];
                let mut q = Quad::new(kind::SHADOW, matrix(&local), area, color(sh.color), clip);
                q.params[2] = sh.strength;
                out.push(Cmd::Quad(q, Some(tex)));
            }
        }
        self.image_quad(out, &image, dest, local, 1.0, clip);
    }

    /// The opacity mask `src` stretched over panel `r` (absolute units, drawn by `abs`): its
    /// texture and the map from canvas pixels into it.
    fn mask(&mut self, src: &str, r: Rect, abs: Transform) -> Option<(TexId, [f32; 6])> {
        let image = self.images.get(self.vpk, src)?;
        let unit = abs.pre_translate(r.x, r.y).pre_scale(r.w, r.h);
        let inv = unit.invert()?;
        let scale = scale_of(&abs);
        let tex = match &image {
            Image::Raster(pixmap) => self.store.raster(pixmap),
            Image::Vector(svg) => self.store.vector(svg, pixels(r.w, scale), pixels(r.h, scale)),
        }?;
        Some((tex, matrix(&inv)))
    }
}

/// The blurred coverage of a line's glyphs (`runs` from their canvas origins, `placed` where
/// each glyph lies), kept by what it shows; its texture and canvas box.
#[allow(clippy::too_many_arguments)]
fn text_shadow(fonts: &mut Fonts, store: &mut Store, face: crate::text::FaceRef, (size, spacing): (f32, f32), runs: &[(String, f32, f32)], placed: &[(crate::text::GlyphKey, i32, i32)], sigma: f32, margin: f32) -> Option<(TexId, [f32; 4])> {
    let (x0, y0) = placed.iter().fold((i32::MAX, i32::MAX), |(x, y), &(_, gx, gy)| (x.min(gx), y.min(gy)));
    if x0 == i32::MAX {
        return None;
    }
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    ("text shadow", sigma.to_bits(), margin.to_bits()).hash(&mut hash);
    for &(key, gx, gy) in placed {
        (key, gx - x0, gy - y0).hash(&mut hash);
    }
    // The line's extent, from the glyphs' boxes.
    let mut extent = (x0, y0, x0, y0);
    let mut glyphs: Vec<(i32, i32, usize, usize, Vec<u8>)> = Vec::new();
    for (run, ox, oy) in runs {
        for g in fonts.layout(face, run, size, spacing) {
            let (gx, gy) = ((ox + g.x).round() as i32, (oy + g.y).round() as i32);
            extent = (extent.0.min(gx), extent.1.min(gy), extent.2.max(gx + g.width as i32), extent.3.max(gy + g.height as i32));
            glyphs.push((gx, gy, g.width, g.height, g.coverage.to_vec()));
        }
    }
    let m = margin as i32;
    let (bx, by) = (extent.0 - m, extent.1 - m);
    let (w, h) = ((extent.2 - extent.0 + 2 * m).max(1) as u32, (extent.3 - extent.1 + 2 * m).max(1) as u32);
    let tex = store.shadow(hash.finish(), move || {
        let mut cov = vec![0u8; (w * h) as usize];
        for (gx, gy, gw, gh, coverage) in &glyphs {
            for row in 0..*gh {
                for col in 0..*gw {
                    let (px, py) = (gx - bx + col as i32, gy - by + row as i32);
                    if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
                        continue;
                    }
                    let at = (py as u32 * w + px as u32) as usize;
                    let (src, dst) = (f32::from(coverage[row * gw + col]) / 255.0, f32::from(cov[at]) / 255.0);
                    cov[at] = ((src + dst * (1.0 - src)) * 255.0).round() as u8;
                }
            }
        }
        blur_channel(&mut cov, w as usize, h as usize, sigma);
        Some((w, h, cov))
    })?;
    Some((tex, [bx as f32, by as f32, (bx + w as i32) as f32, (by + h as i32) as f32]))
}
