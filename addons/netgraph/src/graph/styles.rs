//! The net graph's looks of its own beside CS:GO's (`net_graphstyle`): the same readings (frame
//! rate, ping, loss and choke, the flows, the interpolation) and the same packets, drawn plainer:
//! - 1, a line: the readings in a row, each name muted and its value bright, coloured only when
//!   it is bad;
//! - 2, a panel: the readings over a card, the packets' latency a line over its own area with
//!   the lost and choked ones marked under it, then the flows and the frames' times;
//! - 3, bars: the packets' latency as bars (a lost one red, a choked one amber) between a line
//!   of the readings and one of the flows.
//!
//! Each follows `net_graph`'s level (2: the flows and the interpolation; 3: the frames' times)
//! and stands where `net_graphpos` puts it ([`place`]): at the bottom left, right or middle (0,
//! 1, 2, as CS:GO's), at the top left, right or middle (3, 4, 5), else at the bottom that many
//! 640ths of the width across; against the edge, clear of the HUD that stays in that place.

use cs_plugin::{NetGraphView, NetLink};
use gs_console::cvar::Cvars;
use gs_draw::{FontId, Screen};

use super::{DROPPED, FRAMERATE_AVG_FRAC, INVALID, NetGraphPanel, SCHEME_NAME, SKIPPED, TIMINGS, fill};

/// The looks: CS:GO's ([`super`]) and these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Style {
    CsGo,
    Line,
    Panel,
    Bars,
}

impl Style {
    pub(super) fn from_cvar(value: f32) -> Style {
        match value as i32 {
            1 => Style::Line,
            2 => Style::Panel,
            3 => Style::Bars,
            _ => Style::CsGo,
        }
    }
}

/// A value, a name or unit, a value off a little and one off a lot.
const VALUE: [u8; 4] = [238, 238, 240, 255];
const LABEL: [u8; 4] = [150, 154, 162, 255];
const WARN: [u8; 4] = [255, 196, 84, 255];
const BAD: [u8; 4] = [255, 96, 84, 255];
/// The panel's card and its edge, its guides, the latency line and the area under it, the
/// frames' bars.
const CARD: [u8; 4] = [12, 13, 16, 176];
const EDGE: [u8; 4] = [255, 255, 255, 22];
const GUIDE: [u8; 4] = [255, 255, 255, 18];
const LINE: [u8; 4] = [232, 234, 238, 255];
const AREA: [u8; 4] = [232, 234, 238, 28];
const FRAME: [u8; 4] = [150, 168, 255, 210];
/// The bars, their caps and their base line.
const BAR: [u8; 4] = [196, 202, 214, 190];
const CAP: [u8; 4] = [255, 255, 255, 235];
const BASE: [u8; 4] = [255, 255, 255, 56];
/// The frame time the frames' bars reach the top at, seconds (30 frames a second).
const FRAME_TOP: f32 = 1.0 / 30.0;
/// How far off the edge a look stands, at 1080 lines, at the bottom left, middle and right and
/// at the top left, middle and right: clear of the HUD always there (CS2's money, its health and
/// ammo bar, its weapon selection up to 240 over the bottom at the right as it comes and goes;
/// its radar, its scores), for the look not to move with it.
const BOTTOM_LEFT: f32 = 78.0;
const BOTTOM_MIDDLE: f32 = 96.0;
const BOTTOM_RIGHT: f32 = 252.0;
const TOP_LEFT: f32 = 340.0;
const TOP_MIDDLE: f32 = 124.0;
const TOP_RIGHT: f32 = 12.0;

/// What is read out.
struct Readings {
    fps: i32,
    var_ms: f32,
    ping: i32,
    loss: i32,
    choke: i32,
    in_kb: f32,
    out_kb: f32,
    lerp_ms: f32,
    up: f32,
    cmd: f32,
}

#[derive(Clone, Copy)]
struct Fonts {
    value: FontId,
    big: FontId,
    label: FontId,
    small: FontId,
}

/// A reading: its name, its value, its unit and the value's colour.
type Item = (&'static str, String, &'static str, [u8; 4]);

fn fps_color(fps: i32) -> [u8; 4] {
    if fps < 30 {
        BAD
    } else if fps < 60 {
        WARN
    } else {
        VALUE
    }
}

fn ping_color(ms: i32) -> [u8; 4] {
    if ms > 150 {
        BAD
    } else if ms > 80 {
        WARN
    } else {
        VALUE
    }
}

/// A share of packets (percent): off at any, bad from `bad` on.
fn share_color(percent: i32, bad: i32) -> [u8; 4] {
    if percent >= bad {
        BAD
    } else if percent > 0 {
        WARN
    } else {
        VALUE
    }
}

/// `v` pixels at 1080 lines, on this screen (`s` = its height / 1080); at least one.
fn px(s: f32, v: f32) -> i32 {
    ((v * s).round() as i32).max(1)
}

/// The latency the chart's top stands for: the highest of the packets shown, rounded up to a
/// step (50 ms up to 200, 100 above), at least 100 ms.
fn scale_ms(highest: i32) -> i32 {
    let m = highest.max(100);
    if m <= 200 { (m + 49) / 50 * 50 } else { (m + 99) / 100 * 100 }
}

/// Where a block `w` wide stands across a screen `sw` wide by CS:GO's `net_graphpos` (left,
/// right, centred, else 640ths of the width), `margin` off the sides.
fn block_x(sw: i32, w: i32, pos: i32, margin: i32) -> i32 {
    match pos {
        0 => margin,
        1 => sw - margin - w,
        2 => (sw - w) / 2,
        _ => ((pos as f32 * sw as f32 / 640.0) as i32).clamp(margin, (sw - w - margin).max(margin)),
    }
}

/// Where a look `w` by `h` stands on the screen by `net_graphpos` (0, 1, 2 the bottom's left,
/// right and middle; 3, 4, 5 the top's; else the bottom, that many 640ths across), against the
/// edge and clear of the HUD there; and whether at the top.
fn place(screen: &Screen, (w, h): (i32, i32), pos: i32) -> (i32, i32, bool) {
    let s = screen.height as f32 / 1080.0;
    let (sw, sh) = (screen.width as i32, screen.height as i32);
    let (top, across) = match pos {
        3..=5 => (true, pos - 3),
        _ => (false, pos),
    };
    let off = match (top, across) {
        (false, 0) => BOTTOM_LEFT,
        (false, 2) => BOTTOM_MIDDLE,
        (false, _) => BOTTOM_RIGHT,
        (true, 0) => TOP_LEFT,
        (true, 2) => TOP_MIDDLE,
        (true, _) => TOP_RIGHT,
    };
    let y = if top { px(s, off) } else { sh - px(s, off) - h };
    (block_x(sw, w, across, px(s, 12.0)), y, top)
}

/// How far below a `big` font's cell top a `small` font's cell starts for their baselines to
/// meet (the descent taken as a fifth of the cell).
fn baseline(screen: &Screen, big: FontId, small: FontId) -> i32 {
    ((screen.font_tall(big) - screen.font_tall(small)) as f32 * 0.8) as i32
}

/// The room before a unit: none before `%`, half a `space` before a word.
fn unit_gap(unit: &str, space: i32) -> i32 {
    if unit == "%" { 0 } else { space / 2 }
}

/// How wide `items` are in a row: each name, its value and unit, `gap` between items.
fn row_width(screen: &mut Screen, items: &[Item], name: FontId, value: FontId, gap: i32, space: i32) -> i32 {
    let mut w = 0;
    for (k, (label, v, unit, _)) in items.iter().enumerate() {
        if k > 0 {
            w += gap;
        }
        if !label.is_empty() {
            w += screen.text_width(name, label) + space;
        }
        w += screen.text_width(value, v);
        if !unit.is_empty() {
            w += unit_gap(unit, space) + screen.text_width(name, unit);
        }
    }
    w
}

/// `items` in a row from `(x, y)` (the value font's cell top): each name muted, its value in
/// its colour, its unit muted, their baselines met.
fn draw_row(screen: &mut Screen, items: &[Item], (x, y): (i32, i32), name: FontId, value: FontId, gap: i32, space: i32) {
    let dy = baseline(screen, value, name);
    let mut cx = x;
    for (k, (label, v, unit, color)) in items.iter().enumerate() {
        if k > 0 {
            cx += gap;
        }
        if !label.is_empty() {
            cx = screen.draw_text(name, cx, y + dy, label, LABEL) + space;
        }
        cx = screen.draw_text(value, cx, y, v, *color);
        if !unit.is_empty() {
            cx = screen.draw_text(name, cx + unit_gap(unit, space), y + dy, unit, LABEL);
        }
    }
}

impl NetGraphPanel {
    /// The net graph in `style` at `level` (`net_graph`), from the packets [`Self::frame_data`]
    /// and [`Self::command_info`] took in this frame.
    pub(super) fn paint_style(&mut self, style: Style, view: &NetGraphView, cvars: &Cvars, screen: &mut Screen, level: i32) {
        let font = |screen: &mut Screen, name: &str| screen.plugin_font(SCHEME_NAME, name, true);
        let (Some(value), Some(big), Some(label), Some(small)) = (font(screen, "NetStyleValue"), font(screen, "NetStyleBig"), font(screen, "NetStyleLabel"), font(screen, "NetStyleSmall")) else {
            return;
        };
        let fonts = Fonts { value, big, label, small };
        let readings = self.readings(view, cvars);
        let pos = cvars.value("net_graphpos") as i32;
        match style {
            Style::Line => self.paint_line(screen, fonts, &readings, level, pos),
            Style::Panel => self.paint_panel(screen, fonts, &readings, level, pos),
            Style::Bars => self.paint_bars(screen, fonts, &readings, level, pos),
            Style::CsGo => {}
        }
    }

    /// The readings: the frame rate smoothed as CS:GO's text does, the window's averages, the
    /// flows, the interpolation and the rates asked for.
    fn readings(&mut self, view: &NetGraphView, cvars: &Cvars) -> Readings {
        self.framerate = FRAMERATE_AVG_FRAC * self.framerate + (1.0 - FRAMERATE_AVG_FRAC) * view.frametime as f32;
        if self.framerate <= 0.0 {
            self.framerate = 1.0;
        }
        let ping = if view.link == NetLink::Demo { 0 } else { (self.avg_latency * 1000.0) as i32 };
        Readings {
            fps: (1.0 / self.framerate) as i32,
            var_ms: self.variability * 1000.0,
            ping,
            loss: (self.avg_loss * 100.0) as i32,
            choke: (self.avg_choke * 100.0) as i32,
            in_kb: self.incoming_kb,
            out_kb: self.outgoing_kb,
            lerp_ms: view.stats.interp as f32 * 1000.0,
            up: cvars.value("cl_updaterate"),
            cmd: cvars.value("cl_cmdrate"),
        }
    }

    /// The four readings that matter most.
    fn main_items(r: &Readings) -> [Item; 4] {
        [
            ("FPS", r.fps.to_string(), "", fps_color(r.fps)),
            ("PING", r.ping.to_string(), "ms", ping_color(r.ping)),
            ("LOSS", r.loss.to_string(), "%", share_color(r.loss, 5)),
            ("CHOKE", r.choke.to_string(), "%", share_color(r.choke, 10)),
        ]
    }

    /// The flows and the interpolation (level 2), and the frames' variability (level 3).
    fn detail_items(r: &Readings, level: i32) -> Vec<Item> {
        let mut items: Vec<Item> = vec![("IN", format!("{:.1}", r.in_kb), "k/s", VALUE), ("OUT", format!("{:.1}", r.out_kb), "k/s", VALUE)];
        // Below the interpolation the update rate wants.
        let lerp_color = if r.up > 0.0 && r.lerp_ms > 0.0 && r.lerp_ms < 2000.0 / r.up { WARN } else { VALUE };
        items.push(("LERP", format!("{:.1}", r.lerp_ms), "ms", lerp_color));
        items.push(("UP", format!("{:.0}", r.up), "", VALUE));
        items.push(("CMD", format!("{:.0}", r.cmd), "", VALUE));
        if level >= 3 {
            items.push(("VAR", format!("{:.1}", r.var_ms), "ms", if r.var_ms > 8.0 { BAD } else if r.var_ms > 3.0 { WARN } else { VALUE }));
        }
        items
    }

    /// The line: the readings in a row against the edge, the flows in a smaller one on its
    /// inner side (over it at the bottom, under it at the top), each row aligned as the look.
    fn paint_line(&self, screen: &mut Screen, f: Fonts, r: &Readings, level: i32, pos: i32) {
        let s = screen.height as f32 / 1080.0;
        let (gap, space, between) = (px(s, 18.0), px(s, 5.0), px(s, 3.0));
        let main = Self::main_items(r);
        let main_w = row_width(screen, &main, f.label, f.value, gap, space);
        let main_tall = screen.font_tall(f.value);
        let detail = if level >= 2 { Self::detail_items(r, level) } else { Vec::new() };
        let (dgap, dspace) = (px(s, 12.0), px(s, 4.0));
        let detail_w = row_width(screen, &detail, f.label, f.small, dgap, dspace);
        let detail_tall = if detail.is_empty() { 0 } else { screen.font_tall(f.small) + between };
        let w = main_w.max(detail_w);
        let (x, y, top) = place(screen, (w, main_tall + detail_tall), pos);
        // Each row placed in the block as the block is on the screen: left, right or centred.
        let row_x = |rw: i32| match pos % 3 {
            0 if pos < 6 => x,
            1 if pos < 6 => x + w - rw,
            _ => x + (w - rw) / 2,
        };
        let (main_y, detail_y) = if top { (y, y + main_tall + between) } else { (y + detail_tall, y) };
        draw_row(screen, &main, (row_x(main_w), main_y), f.label, f.value, gap, space);
        if !detail.is_empty() {
            draw_row(screen, &detail, (row_x(detail_w), detail_y), f.label, f.small, dgap, dspace);
        }
    }

    /// The latency of the packets `n` back from the newest, each `(back, latency, choked)`;
    /// `None` for one lost, skipped over for one without a latency.
    fn packets(&self, n: i32) -> impl Iterator<Item = (i32, Option<(i32, bool)>)> + '_ {
        (0..n).filter_map(move |a| {
            let p = self.latency[self.incoming.wrapping_sub(a as u32) as usize & (TIMINGS - 1)];
            match p.latency {
                DROPPED => Some((a, None)),
                INVALID | SKIPPED => None,
                ms => Some((a, Some((ms, p.choked)))),
            }
        })
    }

    /// The highest latency of the packets `n` back.
    fn highest(&self, n: i32) -> i32 {
        self.packets(n).filter_map(|(_, p)| p.map(|(ms, _)| ms)).max().unwrap_or(0)
    }

    /// The panel: a card with the readings in four cells, the packets' latency as a line over
    /// its area (lost packets red, choked ones amber at its foot), the flows (level 2) and the
    /// frames' times (level 3).
    fn paint_panel(&self, screen: &mut Screen, f: Fonts, r: &Readings, level: i32, pos: i32) {
        let s = screen.height as f32 / 1080.0;
        let (pad, w) = (px(s, 12.0), px(s, 312.0));
        let (label_tall, big_tall, small_tall) = (screen.font_tall(f.label), screen.font_tall(f.big), screen.font_tall(f.small));
        let cells_h = label_tall + px(s, 2.0) + big_tall;
        let chart_h = px(s, 56.0);
        let flows_h = if level >= 2 { px(s, 10.0) + small_tall } else { 0 };
        let frames_h = if level >= 3 { px(s, 12.0) + label_tall + px(s, 4.0) + px(s, 24.0) } else { 0 };
        let h = pad + cells_h + px(s, 12.0) + chart_h + flows_h + frames_h + pad;
        let (x, y, _) = place(screen, (w, h), pos);
        fill(screen, x, y, w, h, CARD);
        for (ex, ey, ew, eh) in [(x, y, w, 1), (x, y + h - 1, w, 1), (x, y + 1, 1, h - 2), (x + w - 1, y + 1, 1, h - 2)] {
            fill(screen, ex, ey, ew, eh, EDGE);
        }
        let (ix, iw) = (x + pad, w - 2 * pad);
        // The readings, a cell each.
        let cell = iw / 4;
        let space = px(s, 3.0);
        let dy = baseline(screen, f.big, f.label);
        for (k, (label, value, unit, color)) in Self::main_items(r).iter().enumerate() {
            let cx = ix + k as i32 * cell;
            screen.draw_text(f.label, cx, y + pad, label, LABEL);
            let vy = y + pad + label_tall + px(s, 2.0);
            let end = screen.draw_text(f.big, cx, vy, value, *color);
            if !unit.is_empty() {
                screen.draw_text(f.label, end + unit_gap(unit, 2 * space), vy + dy, unit, LABEL);
            }
        }
        // The packets' latency, newest at the right.
        let (cy, stride, thick) = (y + pad + cells_h + px(s, 12.0), px(s, 2.0), px(s, 1.5));
        let n = iw / stride;
        let top = scale_ms(self.highest(n));
        fill(screen, ix, cy, iw, 1, GUIDE);
        fill(screen, ix, cy + chart_h / 2, iw, 1, GUIDE);
        fill(screen, ix, cy + chart_h - 1, iw, 1, EDGE);
        let scale = format!("{top} ms");
        let sw_text = screen.text_width(f.label, &scale);
        screen.draw_text(f.label, ix + iw - sw_text, cy + px(s, 2.0), &scale, LABEL);
        let tick = px(s, 3.0);
        let mut newer: Option<i32> = None;
        for (a, packet) in self.packets(n) {
            let px_x = ix + iw - (a + 1) * stride;
            match packet {
                None => {
                    fill(screen, px_x, cy, stride, chart_h - 1, [BAD[0], BAD[1], BAD[2], 44]);
                    fill(screen, px_x, cy + chart_h - 1 - tick, stride, tick, BAD);
                }
                Some((ms, choked)) => {
                    let ly = cy + chart_h - 1 - thick - ((ms.min(top) as f32 / top as f32) * (chart_h - 1 - thick) as f32) as i32;
                    fill(screen, px_x, ly + thick, stride, cy + chart_h - 1 - ly - thick, AREA);
                    fill(screen, px_x, ly, stride, thick, LINE);
                    // Joined to the newer packet's height.
                    if let Some(ny) = newer {
                        let (lo, hi) = (ly.min(ny), ly.max(ny));
                        fill(screen, px_x + stride - thick, lo, thick, hi - lo + thick, LINE);
                    }
                    newer = Some(ly);
                    if choked {
                        fill(screen, px_x, cy + chart_h - 1 - tick, stride, tick, WARN);
                    }
                }
            }
        }
        let mut by = cy + chart_h;
        if level >= 2 {
            by += px(s, 10.0);
            let items = Self::detail_items(r, 2);
            let (gap, space) = (px(s, 10.0), px(s, 3.0));
            // As many as fit the card's width.
            let mut shown = items.len();
            while shown > 1 && row_width(screen, &items[..shown], f.label, f.small, gap, space) > iw {
                shown -= 1;
            }
            draw_row(screen, &items[..shown], (ix, by), f.label, f.small, gap, space);
            by += small_tall;
        }
        if level >= 3 {
            by += px(s, 12.0);
            screen.draw_text(f.label, ix, by, "FRAME TIME", LABEL);
            let var = format!("±{:.1} ms", r.var_ms);
            let vw = screen.text_width(f.label, &var);
            screen.draw_text(f.label, ix + iw - vw, by, &var, if r.var_ms > 8.0 { BAD } else if r.var_ms > 3.0 { WARN } else { LABEL });
            by += label_tall + px(s, 4.0);
            self.frame_bars(screen, (ix, by, iw, px(s, 24.0)), stride);
        }
    }

    /// The frames' times as bars in `(x, y, w, h)`, newest at the right, `stride` apart; a frame
    /// slower than 30 a second reaches the top, red.
    fn frame_bars(&self, screen: &mut Screen, (x, y, w, h): (i32, i32, i32, i32), stride: i32) {
        fill(screen, x, y + h - 1, w, 1, EDGE);
        let bar = (stride - 1).max(1);
        for a in 0..w / stride {
            let t = self.frames[self.frame_head.wrapping_sub(a as usize) & (TIMINGS - 1)];
            if t <= 0.0 {
                continue;
            }
            let bh = ((t / FRAME_TOP).min(1.0) * (h - 1) as f32).max(1.0) as i32;
            let color = if t > FRAME_TOP { BAD } else { FRAME };
            fill(screen, x + w - (a + 1) * stride, y + h - 1 - bh, bar, bh, color);
        }
    }

    /// The bars: the readings in a row, under it the packets' latency as bars (a lost packet a
    /// red one to the top, a choked one amber) under a dashed guide at the scale's top (its
    /// value at its end), the flows under them (level 2).
    fn paint_bars(&self, screen: &mut Screen, f: Fonts, r: &Readings, level: i32, pos: i32) {
        let s = screen.height as f32 / 1080.0;
        let (w, h, stride) = (px(s, 264.0), px(s, 40.0), px(s, 3.0));
        let bar = (stride * 2 / 3).max(1);
        let (gap, space) = (px(s, 14.0), px(s, 4.0));
        let main = Self::main_items(r);
        let small_tall = screen.font_tall(f.small);
        let detail = if level >= 2 { Self::detail_items(r, level) } else { Vec::new() };
        let below = if detail.is_empty() { 0 } else { px(s, 6.0) + small_tall };
        let total = small_tall + px(s, 6.0) + h + below;
        let (x, mut y, _) = place(screen, (w, total), pos);
        draw_row(screen, &main, (x, y), f.label, f.small, gap, space);
        y += small_tall + px(s, 6.0);
        let n = w / stride;
        let top = scale_ms(self.highest(n));
        // The scale's top, dashed, its value at its end.
        let dash = px(s, 2.0);
        let mut dx = x;
        while dx < x + w {
            fill(screen, dx, y, dash.min(x + w - dx), 1, GUIDE);
            dx += 2 * dash;
        }
        for (a, packet) in self.packets(n) {
            let bx = x + w - (a + 1) * stride;
            match packet {
                None => fill(screen, bx, y, bar, h, [BAD[0], BAD[1], BAD[2], 170]),
                Some((ms, choked)) => {
                    let bh = ((ms.min(top) as f32 / top as f32) * h as f32).max(1.0) as i32;
                    fill(screen, bx, y + h - bh, bar, bh, if choked { WARN } else { BAR });
                    if !choked {
                        fill(screen, bx, y + h - bh, bar, 1, CAP);
                    }
                }
            }
        }
        fill(screen, x, y + h, w, 1, BASE);
        let scale = format!("{top} ms");
        let tw = screen.text_width(f.label, &scale);
        screen.draw_text(f.label, x + w - tw, y + px(s, 2.0), &scale, LABEL);
        if !detail.is_empty() {
            let (gap, space) = (px(s, 10.0), px(s, 3.0));
            let mut shown = detail.len();
            while shown > 1 && row_width(screen, &detail[..shown], f.label, f.small, gap, space) > w + px(s, 40.0) {
                shown -= 1;
            }
            draw_row(screen, &detail[..shown], (x, y + h + px(s, 6.0)), f.label, f.small, gap, space);
        }
    }
}
