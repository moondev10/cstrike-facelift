//! Panorama's layout: sizes (`fit-children` by default, lengths, percentages of the parent,
//! `fill-parent-flow`, one dimension a percentage of the other, `min-*` / `max-*` bounds),
//! `flow-children` rows and columns (wrapping too) sharing what is left among their fill
//! children, alignment, margins, padding and `x` / `y` offsets; panels that scroll their
//! children (`overflow: … scroll`) with their scroll bar's thumb, and the parts of sliders and
//! text entries placed by their value and caret.

use crate::style::{Align, Flow, Len, Size, Style};
use crate::tree::{CARET, Rect, Tree};

/// Natural content sizes the layout needs from text and images.
pub trait Measure {
    /// A label's text: one line, or wrapped to `max_width` (the width it has) where longer.
    fn text(&mut self, tree: &Tree, i: usize, max_width: Option<f32>) -> (f32, f32);
    /// An image's size before scaling.
    fn image(&mut self, tree: &Tree, i: usize) -> Option<(f32, f32)>;
    /// Where, past the start of text entry `i`'s text, a caret before byte `at` stands.
    fn caret(&mut self, tree: &Tree, i: usize, at: usize) -> f32;
}

/// Lays the whole tree out from its root (panel 0) on a `width` × `height` screen.
pub fn layout(tree: &mut Tree, m: &mut dyn Measure, width: f32, height: f32) {
    let (w, h) = measure(tree, m, 0, width, height);
    let s = &tree.panels[0].style;
    let [mt, mr, mb, ml] = s.margins(width, height);
    let rect = Rect { x: place(s.halign, 0.0, width, w, ml, mr), y: place(s.valign, 0.0, height, h, mt, mb), w, h };
    arrange(tree, m, 0, rect);
}

/// A panel's margins along each axis, within the `width` × `height` its parent gives.
fn margin_sum(s: &Style, width: f32, height: f32) -> (f32, f32) {
    let [mt, mr, mb, ml] = s.margins(width, height);
    (mr + ml, mt + mb)
}

fn fixed(size: Size, avail: f32, margin: f32) -> Option<f32> {
    match size {
        Size::Len(l) => Some(l.of(avail)),
        Size::Fill(_) => Some((avail - margin).max(0.0)),
        Size::Fit | Size::OfOther(_) => None,
    }
}

/// `v` within a panel's `min-*` / `max-*` (percentages of `avail`).
fn bounded(v: f32, min: Option<Len>, max: Option<Len>, avail: f32) -> f32 {
    let v = max.map_or(v, |m| v.min(m.of(avail)));
    min.map_or(v, |m| v.max(m.of(avail)))
}

/// Whether panel `i` is a scroll bar, which lays out over its parent's scrolled children.
fn is_scroll_bar(tree: &Tree, i: usize) -> bool {
    tree.panels[i].kind == "VerticalScrollBar"
}

/// Panel `i`'s border box size within `avail_w` × `avail_h` (its parent's content box).
fn measure(tree: &Tree, m: &mut dyn Measure, i: usize, avail_w: f32, avail_h: f32) -> (f32, f32) {
    let s = &tree.panels[i].style;
    if !s.visible {
        return (0.0, 0.0);
    }
    let (mh, mv) = margin_sum(s, avail_w, avail_h);
    let inset = inset(s);
    let (ph, pv) = (inset[1] + inset[3], inset[0] + inset[2]);
    let mut w = fixed(s.width, avail_w, mh).map(|w| bounded(w, s.min_width, s.max_width, avail_w));
    let mut h = fixed(s.height, avail_h, mv).map(|h| bounded(h, s.min_height, s.max_height, avail_h));
    if let (Size::OfOther(f), Some(hh)) = (s.width, h) {
        w = Some(hh * f);
    }
    if let (Size::OfOther(f), Some(ww)) = (s.height, w) {
        h = Some(ww * f);
    }
    if w.is_none() || h.is_none() {
        let inner_w = w.map_or(avail_w - mh, |w| w) - ph;
        let inner_h = h.map_or(avail_h - mv, |h| h) - pv;
        let (mut cw, mut ch) = content(tree, m, i, inner_w.max(0.0), inner_h.max(0.0), w.is_some(), h.is_some());
        // Its content wider than its max-width lays out at that width (a label wraps there).
        if w.is_none()
            && let Some(max) = s.max_width.map(|mw| mw.of(avail_w))
            && cw + ph > max
        {
            (cw, ch) = content(tree, m, i, (max - ph).max(0.0), inner_h.max(0.0), true, h.is_some());
        }
        let (fw, fh) = (w.unwrap_or_else(|| bounded(cw + ph, s.min_width, s.max_width, avail_w)), h.unwrap_or_else(|| bounded(ch + pv, s.min_height, s.max_height, avail_h)));
        // A dimension given as a share of the other, once that one is known.
        w = Some(if let Size::OfOther(f) = s.width { fh * f } else { fw });
        h = Some(if let Size::OfOther(f) = s.height { w.unwrap_or(fw) * f } else { fh });
    }
    (w.unwrap_or(0.0).max(0.0), h.unwrap_or(0.0).max(0.0))
}

/// The natural size of panel `i`'s content: its text or image, or its children as they flow.
fn content(tree: &Tree, m: &mut dyn Measure, i: usize, inner_w: f32, inner_h: f32, width_known: bool, height_known: bool) -> (f32, f32) {
    let p = &tree.panels[i];
    let (cw, ch) = match p.kind.as_str() {
        // A label wraps at the width it has, its own or its parent's (Panorama's labels wrap
        // unless `white-space: nowrap`).
        kind if crate::tree::is_label(kind) => m.text(tree, i, (width_known || (inner_w > 0.0 && inner_w.is_finite())).then_some(inner_w)),
        kind if crate::tree::is_image(kind) => {
            let natural = m.image(tree, i).unwrap_or((0.0, 0.0));
            let (w, h) = match p.texture_size {
                (Some(tw), Some(th)) if tw > 0.0 && th > 0.0 => (tw, th),
                (Some(tw), _) if tw > 0.0 && natural.0 > 0.0 => (tw, tw * natural.1 / natural.0),
                (_, Some(th)) if th > 0.0 && natural.1 > 0.0 => (th * natural.0 / natural.1, th),
                _ => natural,
            };
            // An image keeping its aspect is no bigger than the space it has.
            if w > 0.0 && h > 0.0 && p.scaling.contains("preserve-aspect") {
                let k = (inner_w / w).min(inner_h / h).min(1.0);
                (w * k, h * k)
            } else {
                (w, h)
            }
        }
        _ => (0.0, 0.0),
    };
    // Percentage children size from their parent, so they add nothing to its natural size
    // when that comes from its children; a fill child there wants all the space there is,
    // which the parent then takes.
    let percent = |s: Size| matches!(s, Size::Len(Len::Percent(_)));
    let sizes: Vec<(usize, f32, f32)> = p
        .children
        .iter()
        .copied()
        .filter(|&c| tree.panels[c].style.visible && !tree.panels[c].style.ignore_flow && !is_scroll_bar(tree, c))
        .map(|c| {
            let cs = &tree.panels[c].style;
            let (mh, mv) = margin_sum(cs, inner_w, inner_h);
            let (w, h) = measure(tree, m, c, inner_w, inner_h);
            let w = if percent(cs.width) && !width_known { 0.0 } else { w };
            let h = if percent(cs.height) && !height_known { 0.0 } else { h };
            (c, w + mh, h + mv)
        })
        .collect();
    let (fw, fh) = match p.style.flow {
        Flow::Right | Flow::Left => (sizes.iter().map(|s| s.1).sum(), sizes.iter().map(|s| s.2).fold(0.0, f32::max)),
        Flow::Down | Flow::Up => (sizes.iter().map(|s| s.1).fold(0.0, f32::max), sizes.iter().map(|s| s.2).sum()),
        Flow::RightWrap => {
            let lines = wrap(sizes.iter().map(|s| (s.1, s.2)), width_known.then_some(inner_w));
            (lines.iter().map(|l| l.0).fold(0.0, f32::max), lines.iter().map(|l| l.1).sum())
        }
        Flow::DownWrap => {
            let lines = wrap(sizes.iter().map(|s| (s.2, s.1)), height_known.then_some(inner_h));
            (lines.iter().map(|l| l.1).sum(), lines.iter().map(|l| l.0).fold(0.0, f32::max))
        }
        Flow::None => sizes.iter().fold((0.0f32, 0.0f32), |(mw, mh), &(c, w, h)| {
            let s = &tree.panels[c].style;
            (mw.max(w + s.x.of(inner_w).max(0.0)), mh.max(h + s.y.of(inner_h).max(0.0)))
        }),
    };
    (cw.max(fw), ch.max(fh))
}

/// Boxes (`along`, `across`, margins included) broken into lines no longer than `limit` (one
/// line without a limit): each line's length along, its thickness across, and its first box.
fn wrap(boxes: impl Iterator<Item = (f32, f32)>, limit: Option<f32>) -> Vec<(f32, f32, usize)> {
    let mut lines: Vec<(f32, f32, usize)> = Vec::new();
    for (k, (along, across)) in boxes.enumerate() {
        match lines.last_mut() {
            Some(line) if limit.is_none_or(|l| line.0 + along <= l + 0.01) => {
                line.0 += along;
                line.1 = line.1.max(across);
            }
            _ => lines.push((along, across, k)),
        }
    }
    lines
}

/// What lies between a panel's edge and its children: its border, then its padding (top, right,
/// bottom, left).
fn inset(s: &Style) -> [f32; 4] {
    let border = s.border_widths();
    [0, 1, 2, 3].map(|k| s.padding[k] + border[k])
}

/// Where a box of `size` (with margins `before` / `after`) goes within `start..start + span`.
fn place(align: Align, start: f32, span: f32, size: f32, before: f32, after: f32) -> f32 {
    match align {
        Align::Start => start + before,
        Align::Center => start + before + (span - size - before - after) / 2.0,
        Align::End => start + span - size - after,
    }
}

/// Sets panel `i`'s box to `rect` and lays its children out in it.
fn arrange(tree: &mut Tree, m: &mut dyn Measure, i: usize, rect: Rect) {
    tree.panels[i].rect = rect;
    if !tree.panels[i].style.visible {
        return;
    }
    let s = &tree.panels[i].style;
    let inset = inset(s);
    let (cx, cy) = (rect.x + inset[3], rect.y + inset[0]);
    let (cw, ch) = ((rect.w - inset[1] - inset[3]).max(0.0), (rect.h - inset[0] - inset[2]).max(0.0));
    let (flow, scrolls) = (s.flow, s.scroll_y);
    let children: Vec<usize> = tree.panels[i].children.iter().copied().filter(|&c| tree.panels[c].style.visible).collect();
    let (bars, children): (Vec<usize>, Vec<usize>) = children.into_iter().partition(|&c| is_scroll_bar(tree, c));
    let (apart, children): (Vec<usize>, Vec<usize>) = children.into_iter().partition(|&c| tree.panels[c].style.ignore_flow);
    let mut sizes: Vec<(f32, f32)> = children.iter().map(|&c| measure(tree, m, c, cw, ch)).collect();
    for (k, &c) in children.iter().enumerate() {
        let (mh, mv) = margin_sum(&tree.panels[c].style, cw, ch);
        if s.squish[0] {
            sizes[k].0 = sizes[k].0.min((cw - mh).max(0.0));
        }
        if s.squish[1] {
            sizes[k].1 = sizes[k].1.min((ch - mv).max(0.0));
        }
    }
    let horizontal = matches!(flow, Flow::Right | Flow::Left);
    // Squished, a row's children sized by their content get no more than the room the ones before
    // them left (a label then shrinks or wraps there).
    if s.squish[0] && horizontal {
        let mut left = cw;
        for (k, &c) in children.iter().enumerate() {
            let cs = &tree.panels[c].style;
            let (mh, _) = margin_sum(cs, cw, ch);
            left -= mh;
            match cs.width {
                Size::Fill(_) => {}
                Size::Fit => {
                    sizes[k].0 = sizes[k].0.min(left.max(0.0));
                    left -= sizes[k].0;
                }
                _ => left -= sizes[k].0,
            }
        }
    }
    // A flow shares its leftover length among its fill children by weight.
    if matches!(flow, Flow::Right | Flow::Left | Flow::Down | Flow::Up) {
        let (mut used, mut weights) = (0.0f32, 0.0f32);
        for (k, &c) in children.iter().enumerate() {
            let cs = &tree.panels[c].style;
            let (mh, mv) = margin_sum(cs, cw, ch);
            let (size, margin) = if horizontal { (cs.width, mh) } else { (cs.height, mv) };
            used += margin;
            match size {
                Size::Fill(weight) => weights += weight,
                _ => used += if horizontal { sizes[k].0 } else { sizes[k].1 },
            }
        }
        let left = ((if horizontal { cw } else { ch }) - used).max(0.0);
        for (k, &c) in children.iter().enumerate() {
            let cs = &tree.panels[c].style;
            if let Size::Fill(weight) = if horizontal { cs.width } else { cs.height } {
                let share = if weights > 0.0 { left * weight / weights } else { 0.0 };
                if horizontal {
                    sizes[k].0 = share;
                    if let Size::OfOther(f) = cs.height {
                        sizes[k].1 = share * f;
                    }
                } else {
                    sizes[k].1 = share;
                    if let Size::OfOther(f) = cs.width {
                        sizes[k].0 = share * f;
                    }
                }
            }
        }
    }
    let places = positions(tree, &children, &sizes, flow, (cx, cy, cw, ch));
    // A scrolling panel: how tall its children are, its scroll kept within them and the part of
    // it that shows.
    let mut shift = 0.0;
    if scrolls {
        let bottom = (0..children.len()).map(|k| places[k].1 + sizes[k].1 + tree.panels[children[k]].style.margins(cw, ch)[2]).fold(cy, f32::max);
        let content = bottom - cy;
        let view = scroll_view(tree, cy, ch);
        let p = &mut tree.panels[i];
        p.content = content;
        p.scroll = p.scroll.clamp(0.0, (content - view).max(0.0));
        shift = p.scroll;
    }
    // `x` / `y` (`position`) place a panel only outside a flow ("must not be in a flowing
    // layout", Panorama's property reference).
    let offsets = flow == Flow::None;
    for (k, &c) in children.iter().enumerate() {
        let cs = &tree.panels[c].style;
        let (x, y) = places[k];
        let (w, h) = sizes[k];
        let (dx, dy) = if offsets { (cs.x.of(cw), cs.y.of(ch)) } else { (0.0, 0.0) };
        arrange(tree, m, c, Rect { x: x + dx, y: y + dy - shift, w, h });
    }
    for &c in &apart {
        let (w, h) = measure(tree, m, c, cw, ch);
        let cs = &tree.panels[c].style;
        let [mt, mr, mb, ml] = cs.margins(cw, ch);
        // Out of the flow, `x` / `y` place it too.
        let r = Rect { x: place(cs.halign, cx, cw, w, ml, mr) + cs.x.of(cw), y: place(cs.valign, cy, ch, h, mt, mb) + cs.y.of(ch) - shift, w, h };
        arrange(tree, m, c, r);
    }
    for &bar in &bars {
        let (w, h) = measure(tree, m, bar, cw, ch);
        let bs = &tree.panels[bar].style;
        let [mt, mr, mb, ml] = bs.margins(cw, ch);
        let y = place(bs.valign, cy, ch, h, mt, mb);
        let r = Rect { x: place(bs.halign, cx, cw, w, ml, mr), y, w, h: scroll_view(tree, y, h) };
        scroll_bar(tree, m, bar, r, i, scroll_view(tree, cy, ch));
    }
    match tree.panels[i].kind.as_str() {
        "Slider" => slider(tree, i),
        "TextEntry" => caret(tree, m, i),
        _ => {}
    }
}

/// Where each child of a flow goes (its margin box's inner corner), given their sizes.
fn positions(tree: &Tree, children: &[usize], sizes: &[(f32, f32)], flow: Flow, (cx, cy, cw, ch): (f32, f32, f32, f32)) -> Vec<(f32, f32)> {
    let style = |k: usize| &tree.panels[children[k]].style;
    let mut out = Vec::with_capacity(children.len());
    match flow {
        Flow::RightWrap | Flow::DownWrap => {
            let row = flow == Flow::RightWrap;
            let boxes: Vec<(f32, f32)> = (0..children.len())
                .map(|k| {
                    let (mh, mv) = margin_sum(style(k), cw, ch);
                    let (w, h) = (sizes[k].0 + mh, sizes[k].1 + mv);
                    if row { (w, h) } else { (h, w) }
                })
                .collect();
            let lines = wrap(boxes.iter().copied(), Some(if row { cw } else { ch }));
            let mut across = 0.0;
            for (n, line) in lines.iter().enumerate() {
                let end = lines.get(n + 1).map_or(boxes.len(), |l| l.2);
                let mut along = 0.0;
                for (k, b) in boxes.iter().enumerate().take(end).skip(line.2) {
                    let [mt, _, _, ml] = style(k).margins(cw, ch);
                    out.push(if row { (cx + along + ml, cy + across + mt) } else { (cx + across + ml, cy + along + mt) });
                    along += b.0;
                }
                across += line.1;
            }
        }
        _ => {
            let mut cursor = match flow {
                Flow::Right => cx,
                Flow::Left => cx + cw,
                Flow::Down => cy,
                Flow::Up => cy + ch,
                _ => 0.0,
            };
            // A right flow's room left over goes before its first child aligned right (it and
            // those after it end at the right edge).
            let mut spare = if flow == Flow::Right { (cw - sizes.iter().enumerate().map(|(k, s)| s.0 + margin_sum(style(k), cw, ch).0).sum::<f32>()).max(0.0) } else { 0.0 };
            for (k, &(w, h)) in sizes.iter().enumerate() {
                let cs = style(k);
                let [mt, mr, mb, ml] = cs.margins(cw, ch);
                out.push(match flow {
                    Flow::Right => {
                        if cs.halign == Align::End {
                            cursor += std::mem::take(&mut spare);
                        }
                        let x = cursor + ml;
                        cursor = x + w + mr;
                        (x, place(cs.valign, cy, ch, h, mt, mb))
                    }
                    Flow::Left => {
                        let x = cursor - mr - w;
                        cursor = x - ml;
                        (x, place(cs.valign, cy, ch, h, mt, mb))
                    }
                    Flow::Down => {
                        let y = cursor + mt;
                        cursor = y + h + mb;
                        (place(cs.halign, cx, cw, w, ml, mr), y)
                    }
                    Flow::Up => {
                        let y = cursor - mb - h;
                        cursor = y - mt;
                        (place(cs.halign, cx, cw, w, ml, mr), y)
                    }
                    _ => (place(cs.halign, cx, cw, w, ml, mr), place(cs.valign, cy, ch, h, mt, mb)),
                });
            }
        }
    }
    out
}

/// How much of a scrolling panel's content box (from `y`, `h` tall) shows: down to the bottom of
/// the document's root (the screen). A box hangs past it where the sizes of the panels it is in
/// add up to more than the screen (the settings pages' content, `height: 100%` under a
/// navigation bar); scrolled all the way, its last content still shows.
pub(crate) fn scroll_view(tree: &Tree, y: f32, h: f32) -> f32 {
    let root = tree.panels.first().map_or(Rect::default(), |p| p.rect);
    h.min(root.y + root.h - y).max(0.0)
}

/// Scroll bar `bar` of panel `owner` (`view` of its content box showing) at `r`: its thumb (a
/// child with class `ScrollThumb`) as long as the share of the content shown, where the scroll
/// is; nothing while everything shows.
fn scroll_bar(tree: &mut Tree, m: &mut dyn Measure, bar: usize, r: Rect, owner: usize, view: f32) {
    let (content, scroll) = (tree.panels[owner].content, tree.panels[owner].scroll);
    if content <= view + 0.5 {
        tree.panels[bar].rect = Rect { x: r.x, y: r.y, w: 0.0, h: 0.0 };
        for c in tree.panels[bar].children.clone() {
            tree.panels[c].rect = Rect::default();
        }
        return;
    }
    tree.panels[bar].rect = r;
    let Some(thumb) = tree.panels[bar].children.iter().copied().find(|&c| tree.panels[c].classes.iter().any(|k| k == "ScrollThumb")) else { return };
    let ts = &tree.panels[thumb].style;
    let w = fixed(ts.width, r.w, 0.0).unwrap_or(r.w);
    let min = ts.min_height.map_or(0.0, |l| l.of(r.h));
    let h = (r.h * view / content).max(min).min(r.h);
    let y = r.y + (r.h - h) * scroll / (content - view);
    arrange(tree, m, thumb, Rect { x: r.x + (r.w - w) / 2.0, y, w, h });
}

/// A slider's parts by its value (0–1): the progress over the track from its start, the thumb
/// centred on the value along it.
fn slider(tree: &mut Tree, i: usize) {
    let part = |tree: &Tree, id: &str| tree.panels[i].children.iter().copied().find(|&c| tree.panels[c].id.as_deref() == Some(id));
    let (Some(track), value) = (part(tree, "SliderTrack"), tree.panels[i].value.clamp(0.0, 1.0)) else { return };
    let t = tree.panels[track].rect;
    if let Some(progress) = part(tree, "SliderTrackProgress") {
        tree.panels[progress].rect = Rect { x: t.x, y: t.y, w: t.w * value, h: t.h };
    }
    if let Some(thumb) = part(tree, "SliderThumb") {
        let r = tree.panels[thumb].rect;
        let x = (t.x + t.w * value - r.w / 2.0).clamp(t.x, (t.x + t.w - r.w).max(t.x));
        tree.panels[thumb].rect = Rect { x, y: t.y + (t.h - r.h) / 2.0, ..r };
    }
}

/// A text entry's caret: a line as tall as its text where its caret is, none without one.
fn caret(tree: &mut Tree, m: &mut dyn Measure, i: usize) {
    let Some(c) = tree.panels[i].children.iter().copied().find(|&c| tree.panels[c].id.as_deref() == Some(CARET)) else { return };
    let Some(at) = tree.panels[i].caret else {
        tree.panels[c].rect = Rect::default();
        return;
    };
    let s = &tree.panels[i].style;
    let (r, inset) = (tree.panels[i].rect, inset(s));
    let line = s.font_size * 1.2;
    let x = r.x + inset[3] + m.caret(tree, i, at);
    tree.panels[c].rect = Rect { x: x.min(r.x + r.w - inset[1]), y: r.y + (r.h - line) / 2.0, w: 1.0, h: line };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Node;

    struct NoContent;
    impl Measure for NoContent {
        fn text(&mut self, _: &Tree, _: usize, _: Option<f32>) -> (f32, f32) {
            (30.0, 10.0)
        }
        fn image(&mut self, _: &Tree, _: usize) -> Option<(f32, f32)> {
            None
        }
        fn caret(&mut self, _: &Tree, _: usize, at: usize) -> f32 {
            at as f32 * 10.0
        }
    }

    fn node(kind: &str, class: &str, children: Vec<Node>) -> Node {
        Node { kind: kind.into(), attrs: vec![("class".into(), class.into())], children }
    }

    #[test]
    fn rows_share_their_leftover_align_across_and_squish() {
        let css = ".screen { width: 100%; height: 100%; }\
                   .bar { width: 300px; height: 40px; flow-children: right; horizontal-align: center; vertical-align: bottom; margin-bottom: 10px; }\
                   .a { width: 50px; height: 20px; vertical-align: center; }\
                   .big { width: 80px; height: 30px; }\
                   .b { width: fill-parent-flow(1); height: 100%; margin-left: 10px; }\
                   .c { width: fill-parent-flow(3); height: 10px; }";
        let sheet = crate::css::parse(css, &mut Default::default());
        let bar = node("Panel", "bar", vec![node("Panel", "a", vec![node("Panel", "big", vec![])]), node("Panel", "b", vec![]), node("Panel", "c", vec![node("Label", "", vec![])])]);
        let mut tree = Tree::new(&node("Panel", "screen", vec![bar]), &[sheet], Default::default());
        tree.restyle(0.0);
        tree.animate(0.0);
        layout(&mut tree, &mut NoContent, 1000.0, 500.0);
        let r = |i: usize| tree.panels[i].rect;
        assert_eq!(r(0), Rect { x: 0.0, y: 0.0, w: 1000.0, h: 500.0 });
        assert_eq!(r(1), Rect { x: 350.0, y: 450.0, w: 300.0, h: 40.0 }, "centred, on the bottom margin");
        assert_eq!(r(2), Rect { x: 350.0, y: 460.0, w: 50.0, h: 20.0 });
        assert_eq!(r(3), Rect { x: 350.0, y: 460.0, w: 50.0, h: 20.0 }, "squished into its parent");
        // 300 - 50 - 10 = 240 left: 60 and 180.
        assert_eq!(r(4), Rect { x: 410.0, y: 450.0, w: 60.0, h: 40.0 });
        assert_eq!(r(5), Rect { x: 470.0, y: 450.0, w: 180.0, h: 10.0 });
        assert_eq!(r(6), Rect { x: 470.0, y: 450.0, w: 30.0, h: 10.0 }, "a label fits its text");
    }

    #[test]
    fn a_squishing_row_gives_its_content_sized_child_only_the_room_left() {
        // A label wider than the room the fixed panel before it leaves (the progress bar's title
        // beside its circle).
        let css = ".screen { width: 100%; height: 100%; }\
                   .row { width: 100px; height: 20px; flow-children: right; }\
                   .fixed { width: 80px; height: 10px; }";
        let sheet = crate::css::parse(css, &mut Default::default());
        let row = node("Panel", "row", vec![node("Panel", "fixed", vec![]), node("Label", "", vec![])]);
        let mut tree = Tree::new(&node("Panel", "screen", vec![row]), &[sheet], Default::default());
        tree.restyle(0.0);
        tree.animate(0.0);
        layout(&mut tree, &mut NoContent, 1000.0, 500.0);
        assert_eq!(tree.panels[3].rect, Rect { x: 80.0, y: 0.0, w: 20.0, h: 10.0 }, "30 wide, 20 left");
    }

    #[test]
    fn a_wrapping_row_breaks_where_it_is_full_and_sizes_keep_their_bounds() {
        let css = ".screen { width: 100%; height: 100%; }\
                   .grid { width: 250px; flow-children: right-wrap; }\
                   .tile { width: 100px; height: 40px; margin-right: 10px; }\
                   .small { width: 10px; height: 10px; min-width: 30px; max-height: 5px; }";
        let tiles: Vec<Node> = (0..5).map(|_| node("Panel", "tile", vec![])).collect();
        let root = node("Panel", "screen", vec![node("Panel", "grid", tiles), node("Panel", "small", vec![])]);
        let mut tree = Tree::new(&root, &[crate::css::parse(css, &mut Default::default())], Default::default());
        tree.restyle(0.0);
        tree.animate(0.0);
        layout(&mut tree, &mut NoContent, 1000.0, 500.0);
        let r = |i: usize| tree.panels[i].rect;
        // Two tiles (110 each with the margin) to a row of 250: three rows.
        assert_eq!(r(1).h, 120.0);
        assert_eq!((r(2).x, r(2).y), (0.0, 0.0));
        assert_eq!((r(3).x, r(3).y), (110.0, 0.0));
        assert_eq!((r(4).x, r(4).y), (0.0, 40.0));
        assert_eq!((r(6).x, r(6).y), (0.0, 80.0));
        assert_eq!((r(7).w, r(7).h), (30.0, 5.0));
    }

    #[test]
    fn a_panel_its_flow_moves_slides_there_with_its_children_and_stays() {
        let css = ".screen { width: 100%; height: 100%; }\
                   .list { width: 100px; height: 100%; flow-children: down; }\
                   .row { width: 100px; height: 20px; transition-property: position; transition-duration: 1s; transition-timing-function: linear; }\
                   .row.wide { padding-top: 40px; margin-top: -40px; }\
                   .dot { width: 5px; height: 5px; }";
        let rows = vec![node("Panel", "row", vec![]), node("Panel", "row", vec![node("Panel", "dot", vec![])])];
        let mut tree = Tree::new(&node("Panel", "screen", vec![node("Panel", "list", rows)]), &[crate::css::parse(css, &mut Default::default())], Default::default());
        let frame = |tree: &mut Tree, now: f64| {
            tree.restyle(now);
            tree.animate(now);
            layout(tree, &mut NoContent, 1000.0, 500.0);
            tree.slide(now)
        };
        assert!(frame(&mut tree, 0.0).is_empty(), "a first place is no move");
        assert_eq!(tree.panels[3].rect.y, 20.0);
        // The first row goes: the second slides up from where it was, its dot with it.
        tree.set_hidden(2, true);
        assert_eq!(frame(&mut tree, 1.0), vec![3]);
        assert_eq!((tree.panels[3].rect.y, tree.panels[4].rect.y), (20.0, 20.0));
        frame(&mut tree, 1.5);
        assert_eq!((tree.panels[3].rect.y, tree.panels[4].rect.y), (10.0, 10.0));
        assert!(frame(&mut tree, 2.0).is_empty());
        assert_eq!(tree.panels[3].rect.y, 0.0);
        // Grown by padding over a negative margin (a selected weapon's hit area), it stays: its
        // content has not moved.
        tree.set_class(3, "wide", true);
        assert!(frame(&mut tree, 3.0).is_empty());
        assert_eq!((tree.panels[3].rect.y, tree.panels[4].rect.y), (-40.0, 0.0));
    }
}
