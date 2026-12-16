//! `CNetGraphPanel` (cstrike15 `game/client/vgui_netgraphpanel.cpp`) over the GoldSrc client's
//! connection: the same text fields, latency and choke line, per-category byte stacks, hatches,
//! large-packet labels, interpolation graph and legend, in the same fonts and colours. What the
//! GoldSrc client knows stands in for Source's `INetChannelInfo`:
//! - a frame's latency, choke and validity (`cl.frames`), its bytes by category (`frame_t`'s
//!   counters: client data as `localplayer`, player deltas as `otherplayers`, packet entities,
//!   temp entities, sounds, events, user messages, voice; Source's entity messages, string
//!   commands, string tables and paint map have no GoldSrc counterpart and stay empty);
//! - the loss and choke over the 64-frame window, the average latency of its received frames;
//! - the flows' `avgkbytespersec`, packets a second counted from the frames received and the
//!   commands sent in the last second;
//! - `ex_interp` as the interpolation amount.
//!
//! The server's tick rate and frame rate are not known to a GoldSrc client: the `tick`/`sv`
//! line and the rate colours compared with the tick rate are left out (the update rate's
//! comparison with the interpolation stays).
//!
//! `net_graphstyle` (not CS:GO's) draws the same readings and packets in looks of the port's
//! own ([`styles`]).

mod styles;

use cs_plugin::{NetGraphView, NetLink};
use gs_console::cvar::Cvars;
use gs_draw::{FontId, Screen};

/// CS:GO's own cvars, with their defaults (`net_graph`, `net_graphpos` and `net_scale` are the
/// engine's), and the look (`net_graphstyle`, the port's: 0 CS:GO's, 1 a line, 2 a panel, 3
/// bars).
pub const CVARS: [(&str, &str); 8] = [
    ("net_graphheight", "64"),
    ("net_graphsolid", "1"),
    ("net_graphtext", "1"),
    ("net_graphmsecs", "400"),
    ("net_graphshowlatency", "1"),
    ("net_graphshowinterp", "1"),
    ("net_graphproportionalfont", "1"),
    ("net_graphstyle", "0"),
];

/// The fonts the panel asks its scheme for (`ApplySchemeSettings`).
///
/// `DefaultVerySmall` is CS2's `resource/clientscheme.res` entry (the CS:GO scheme it comes
/// from is not on this disk). `DefaultFixedOutline` is Source's outlined console font, Lucida
/// Console at 14 [INFERENCE: CS:GO's ClientScheme.res is not on this disk; the face, size and
/// outline are those of the Source schemes the panel was written against], antialiased: the
/// outlines here are not hinted, so an aliased one loses its thin strokes (GDI's hinting keeps
/// them in the original). Its proportional size (`net_graphproportionalfont`) is a font of its
/// own, 7 at the 480-line base: 15 at 1080 lines, 21 at 1440 [INFERENCE: the guessed 14 scaled
/// by `SH / 480` outgrows the screen's text].
///
/// The `NetStyle` fonts are the port's looks' ([`styles`]), proportional: Bahnschrift for the
/// values and the smaller rows, Segoe UI Semibold for the names.
const SCHEME: &str = r#"Scheme
{
	Fonts
	{
		"DefaultFixedOutline"
		{
			"1"
			{
				"name"		"Lucida Console"
				"tall"		"14"
				"weight"	"0"
				"outline"	"1"
				"antialias"	"1"
			}
		}
		"DefaultFixedOutlineProportional"
		{
			"1"
			{
				"name"		"Lucida Console"
				"tall"		"7"
				"weight"	"0"
				"outline"	"1"
				"antialias"	"1"
			}
		}
		"NetStyleValue"
		{
			"1"
			{
				"name"		"Bahnschrift"
				"tall"		"8"
				"weight"	"0"
				"antialias"	"1"
				"dropshadow"	"1"
			}
		}
		"NetStyleBig"
		{
			"1"
			{
				"name"		"Bahnschrift"
				"tall"		"10"
				"weight"	"0"
				"antialias"	"1"
			}
		}
		"NetStyleLabel"
		{
			"1"
			{
				"name"		"Segoe UI Semibold"
				"tall"		"6"
				"weight"	"600"
				"antialias"	"1"
				"dropshadow"	"1"
			}
		}
		"NetStyleSmall"
		{
			"1"
			{
				"name"		"Bahnschrift"
				"tall"		"6"
				"weight"	"0"
				"antialias"	"1"
				"dropshadow"	"1"
			}
		}
		"DefaultVerySmall"
		{
			"1"
			{
				"name"		"Verdana"
				"tall"		"12"
				"weight"	"0"
				"yres"	"480 599"
			}
			"2"
			{
				"name"		"Verdana"
				"tall"		"13"
				"weight"	"0"
				"yres"	"600 767"
			}
			"3"
			{
				"name"		"Verdana"
				"tall"		"14"
				"weight"	"0"
				"yres"	"768 1023"
				"antialias"	"1"
			}
			"4"
			{
				"name"		"Verdana"
				"tall"		"20"
				"weight"	"0"
				"yres"	"1024 1199"
				"antialias"	"1"
			}
			"5"
			{
				"name"		"Verdana"
				"tall"		"24"
				"weight"	"0"
				"yres"	"1200 6000"
				"antialias"	"1"
			}
			"6"
			{
				"name"		"Verdana"
				"tall"		"12"
				"weight"	"0"
			}
		}
	}
}
"#;
const SCHEME_NAME: &str = "csgo_netgraph";

/// Values tracked (`TIMINGS`, a power of two: indices are masked).
const TIMINGS: usize = 1024;
const FRAMERATE_AVG_FRAC: f32 = 0.9;
const LERP_HEIGHT: i32 = 24;
/// `sv_max_allowed_net_graph`'s default: the level `+graph` shows.
const MAX_ALLOWED_NET_GRAPH: i32 = 1;
/// Frames the frame-start variability is taken over (`CFrameTimer::FRAME_HISTORY_COUNT`).
const FRAME_HISTORY: usize = 50;

/// Packet states above any latency (`GetPacketResponseLatency`).
const DROPPED: i32 = 9999;
const INVALID: i32 = 9998;
const SKIPPED: i32 = 9997;

/// `textColorDefault` (`GRAPH_RED/GREEN/BLUE`: 0.9, 0.9, 0.7 × 255, truncated) and the warnings.
const TEXT: [u8; 4] = [229, 229, 178, 255];
const WARN1: [u8; 4] = [255, 255, 31, 255];
const WARN2: [u8; 4] = [255, 125, 31, 255];
const WARN3: [u8; 4] = [255, 31, 31, 255];

/// `netcolors`: dropped, invalid, skipped, choked, normal.
const DROPPED_COLOR: [u8; 4] = [255, 0, 0, 255];
const INVALID_COLOR: [u8; 4] = [0, 0, 255, 255];
const SKIPPED_COLOR: [u8; 4] = [240, 127, 63, 255];
const CHOKED_COLOR: [u8; 4] = [225, 225, 0, 255];
const NORMAL_COLOR: [u8; 4] = [63, 255, 63, 232];

/// The byte stack's colours in drawing order, bottom up (`PaintLineArt`): local player, other
/// players, entities, sounds, events, temp entities, user messages, entity messages, string
/// commands, string tables, voice, paint map.
const CATEGORIES: [[u8; 3]; 12] = [[0, 0, 255], [0, 255, 0], [255, 0, 0], [255, 255, 0], [0, 255, 255], [255, 0, 255], [128, 128, 0], [0, 128, 128], [128, 0, 0], [0, 128, 0], [0, 0, 128], [64, 0, 0]];

/// The legend, top down from where it starts (`DrawTextFields`): every category but the paint
/// map, in the legend's own order.
const LEGEND: [(&str, [u8; 3]); 11] = [
    ("localplayer", [0, 0, 255]),
    ("otherplayers", [0, 255, 0]),
    ("entities", [255, 0, 0]),
    ("sounds", [255, 255, 0]),
    ("events", [0, 255, 255]),
    ("tempents", [255, 0, 255]),
    ("usermessages", [128, 128, 0]),
    ("entmessages", [0, 128, 128]),
    ("stringcmds", [128, 0, 0]),
    ("stringtables", [0, 128, 0]),
    ("voice", [0, 0, 128]),
];

/// The width the panel takes, measured in its proportional font (`OnFontChanged`).
const WIDTH_SAMPLE: &str = "fps:  435  var: 4.091 ms  ping: 533 ms lerp 112.3 ms   0/0 offline";

#[derive(Debug, Clone, Copy, Default)]
struct Latency {
    latency: i32,
    choked: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct Bandwidth {
    /// Bytes by [`CATEGORIES`], then the packet's total.
    bytes: [u16; 13],
    sample_y: i32,
}

#[derive(Debug, Clone, Copy, Default)]
struct CmdInfo {
    lerp: f32,
    size: i32,
    sent: bool,
}

/// A line of the batch (`CLineSegment`): from `(x1, y1)` to `(x2, y2)`, colour at each end.
#[derive(Debug, Clone, Copy)]
struct Segment {
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    c1: [u8; 4],
    c2: [u8; 4],
}

/// `vrect_t`.
#[derive(Debug, Clone, Copy, Default)]
struct Rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

/// The panel's fonts this frame.
#[derive(Clone, Copy)]
struct Fonts {
    fixed: FontId,
    proportional: FontId,
    small: FontId,
}

pub struct NetGraphPanel {
    latency: Vec<Latency>,
    cmdinfo: Vec<CmdInfo>,
    graph: Vec<Bandwidth>,
    /// `colors`: the interpolation graph's ramp (`InitColors`).
    ramp: [[u8; 3]; LERP_HEIGHT as usize],
    framerate: f32,
    avg_latency: f32,
    avg_loss: f32,
    avg_choke: f32,
    incoming: u32,
    outgoing: u32,
    incoming_kb: f32,
    outgoing_kb: f32,
    packets_in: f32,
    packets_out: f32,
    /// `DrawTextFields`' static `lastout`.
    last_out: i32,
    /// The frame times the variability is taken from, and the last variability.
    frame_times: [f32; FRAME_HISTORY],
    frame_index: usize,
    variability: f32,
    /// Every frame's time, the latest at `frame_head` (the looks' frame bars).
    frames: Vec<f32>,
    frame_head: usize,
    lines: Vec<Segment>,
    netgraph_height: i32,
}

impl Default for NetGraphPanel {
    fn default() -> Self {
        Self {
            latency: vec![Latency::default(); TIMINGS],
            cmdinfo: vec![CmdInfo::default(); TIMINGS],
            graph: vec![Bandwidth::default(); TIMINGS],
            ramp: ramp(),
            framerate: 0.0,
            avg_latency: 0.0,
            avg_loss: 0.0,
            avg_choke: 0.0,
            incoming: 0,
            outgoing: 0,
            incoming_kb: 0.0,
            outgoing_kb: 0.0,
            packets_in: 0.0,
            packets_out: 0.0,
            last_out: 0,
            frame_times: [0.0; FRAME_HISTORY],
            frame_index: 0,
            variability: 0.0,
            frames: vec![0.0; TIMINGS],
            frame_head: 0,
            lines: Vec::new(),
            netgraph_height: 100,
        }
    }
}

/// `InitColors`: blue to purple up to a third of the height, then orange to red (bytes
/// truncated from floats).
fn ramp() -> [[u8; 3]; LERP_HEIGHT as usize] {
    let (min0, max0) = ([63.0f32, 0.0, 100.0], [0.0f32, 63.0, 255.0]);
    let (min1, max1) = ([255.0f32, 127.0, 0.0], [250.0f32, 0.0, 0.0]);
    let hfrac = LERP_HEIGHT / 3;
    std::array::from_fn(|i| {
        let i = i as i32;
        std::array::from_fn(|j| {
            if i < hfrac {
                let f = i as f32 / hfrac as f32;
                (min0[j] + f * (max0[j] - min0[j])) as u8
            } else {
                let f = (i - hfrac) as f32 / (LERP_HEIGHT - hfrac) as f32;
                (min1[j] + f * (max1[j] - min1[j])) as u8
            }
        })
    })
}

/// `GetColorFromVariance`.
fn color_from_variance(value: f32, base: f32, v1: f32, v2: f32, v3: f32) -> [u8; 4] {
    if base == 0.0 {
        return TEXT;
    }
    let fraction = (base - value).abs() / base;
    if fraction > v3 {
        WARN3
    } else if fraction > v2 {
        WARN2
    } else if fraction > v1 {
        WARN1
    } else {
        TEXT
    }
}

fn rgba(c: [u8; 3], a: u8) -> [u8; 4] {
    [c[0], c[1], c[2], a]
}

impl NetGraphPanel {
    /// `Paint`.
    pub fn paint(&mut self, view: &NetGraphView, cvars: &Cvars, screen: &mut Screen) {
        self.frame_variability(view.frametime as f32);
        let graphtype = graph_value(cvars, view.graph_held);
        if graphtype == 0 {
            return;
        }
        screen.add_plugin_scheme(SCHEME_NAME, SCHEME);
        let style = styles::Style::from_cvar(cvars.value("net_graphstyle"));
        if style != styles::Style::CsGo {
            self.frame_data(view, cvars);
            self.command_info(view);
            self.paint_style(style, view, cvars, screen, graphtype);
            return;
        }
        let (Some(fixed), Some(proportional), Some(small)) = (
            screen.plugin_font(SCHEME_NAME, "DefaultFixedOutline", false),
            screen.plugin_font(SCHEME_NAME, "DefaultFixedOutlineProportional", true),
            screen.plugin_font(SCHEME_NAME, "DefaultVerySmall", false),
        ) else {
            return;
        };
        let fonts = Fonts { fixed, proportional, small };
        let font = if cvars.value("net_graphproportionalfont") != 0.0 { proportional } else { fixed };
        // ComputeNetgraphHeight.
        let lines = if cvars.value("net_graph") as i32 > 1 { 6 } else { 4 };
        self.netgraph_height = (lines * screen.font_tall(font)).max(cvars.value("net_graphheight") as i32);
        // Since it divides by the scale, a sensible one.
        let scale = if cvars.value("net_scale") <= 0.0 { 0.1 } else { cvars.value("net_scale") };
        let (sw, sh) = (screen.width as i32, screen.height as i32);
        let vrect = Rect { x: 0, y: 0, width: sw, height: sh };
        let estimated = screen.text_width(fonts.proportional, WIDTH_SAMPLE).max(1);
        let mut w = (TIMINGS as i32).min(estimated);
        if vrect.width < w + 10 {
            w = vrect.width - 10;
        }
        let (maxmsgbytes, warning_threshold) = self.frame_data(view, cvars);
        self.command_info(view);
        let (x, y) = graph_xy(&vrect, w, cvars.value("net_graphpos") as i32);
        if graphtype >= 3 {
            self.paint_line_art(screen, cvars, (x, y, w), graphtype, maxmsgbytes, scale);
            self.draw_large_packet_sizes(screen, fonts.fixed, x, w, warning_threshold);
        }
        self.draw_times(screen, cvars, &vrect, x, w, graphtype);
        self.draw_text_fields(screen, cvars, view, (graphtype, x, y, w), font, fonts.small);
    }

    /// `CFrameTimer::ComputeFrameVariability`'s deviation of the frame times over the last
    /// [`FRAME_HISTORY`] frames (each at most a quarter second); kept while fewer than two.
    fn frame_variability(&mut self, frametime: f32) {
        self.frame_head = (self.frame_head + 1) & (TIMINGS - 1);
        self.frames[self.frame_head] = frametime;
        self.frame_times[self.frame_index] = frametime;
        self.frame_index = (self.frame_index + 1) % FRAME_HISTORY;
        let times: Vec<f64> = self.frame_times.iter().filter(|&&t| t != 0.0).map(|&t| f64::from(t).min(0.25)).collect();
        if times.len() <= 1 {
            return;
        }
        let n = times.len() as f64;
        let avg = times.iter().sum::<f64>() / n;
        let variance = times.iter().map(|t| (t - avg) * (t - avg)).sum::<f64>() / n;
        self.variability = variance.sqrt() as f32;
    }

    /// `GetFrameData`: the incoming window's latency, choke and bytes, the averages; the
    /// biggest message (at most 1000) and the 95th-percentile size.
    fn frame_data(&mut self, view: &NetGraphView, cvars: &Cvars) -> (i32, f32) {
        let stats = view.stats;
        let window = stats.frames.len().min(stats.received.len()).min(stats.latency.len());
        if window == 0 {
            return (0, 0.0);
        }
        self.incoming = stats.incoming_sequence;
        self.outgoing = stats.outgoing_sequence;
        self.incoming_kb = stats.flow_kbytes[1];
        self.outgoing_kb = stats.flow_kbytes[0];
        let incoming = self.incoming;
        let seqs = || (0..window as u32).map(move |k| incoming.wrapping_sub(window as u32 - 1).wrapping_add(k));
        let (mut lost, mut choked, mut rtt, mut rtt_count) = (0, 0, 0.0f64, 0);
        let mut arrivals = Vec::with_capacity(window);
        for seq in seqs() {
            let slot = seq as usize % window;
            let frame = &stats.frames[slot];
            choked += i32::from(frame.choked);
            let received = stats.received[slot];
            if frame.valid && received == -1.0 {
                lost += 1;
            } else if frame.valid {
                rtt += stats.latency[slot];
                rtt_count += 1;
                arrivals.push(received);
            }
        }
        self.avg_loss = lost as f32 / window as f32;
        self.avg_choke = choked as f32 / window as f32;
        self.avg_latency = if rtt_count > 0 { (rtt / f64::from(rtt_count)) as f32 } else { 0.0 };
        self.packets_in = rate(&arrivals);
        let updaterate = cvars.value("cl_updaterate");
        let mut adjust = 0.0f32;
        if updaterate > 0.001 {
            adjust = -0.5 / updaterate;
            self.avg_latency += adjust;
        }
        self.avg_latency = self.avg_latency.max(0.0);
        let adjust = adjust * 1000.0;
        let (mut biggest, mut sum, mut count) = (0i32, 0.0f32, 0);
        for seq in seqs() {
            let slot = seq as usize % window;
            let ring = seq as usize & (TIMINGS - 1);
            let frame = &stats.frames[slot];
            let latency = if !frame.valid {
                INVALID
            } else if stats.received[slot] == -1.0 {
                DROPPED
            } else {
                // Milliseconds, the half update interval taken off (`flAdjust`).
                (((stats.latency[slot] * 1000.0) as i32) as f32 + adjust).max(0.0) as i32
            };
            self.latency[ring] = Latency { latency, choked: frame.choked };
            let b = frame.bytes;
            let bytes = [b.client, b.playerinfo, b.packetentities, b.sound, b.event, b.tentity, b.usr, 0, 0, 0, b.voice, 0, b.msgbytes];
            self.graph[ring].bytes = bytes;
            biggest = biggest.max(i32::from(b.msgbytes));
            sum += f32::from(b.msgbytes);
            count += 1;
        }
        let biggest = biggest.min(1000);
        let mut f95 = 0.0;
        if count >= 2 {
            let avg = sum / count as f32;
            let deviation: i32 = seqs()
                .map(|seq| {
                    let d = (f32::from(self.graph[seq as usize & (TIMINGS - 1)].bytes[12]) - avg) as i32;
                    d * d
                })
                .sum();
            f95 = avg + 2.0 * (deviation as f32 / (count - 1) as f32).sqrt();
        }
        (biggest, f95)
    }

    /// `GetCommandInfo`: the outgoing window's interpolation, size and whether it was sent; the
    /// commands sent in the last second.
    fn command_info(&mut self, view: &NetGraphView) {
        let stats = view.stats;
        let window = stats.commands.len();
        if window == 0 {
            return;
        }
        let mut sent = Vec::with_capacity(window);
        for k in 0..window as u32 {
            let seq = self.outgoing.wrapping_sub(window as u32 - 1).wrapping_add(k);
            let c = &stats.commands[seq as usize % window];
            self.cmdinfo[seq as usize & (TIMINGS - 1)] = CmdInfo { lerp: c.frame_lerp, size: c.sendsize, sent: !c.heldback };
            if !c.heldback && c.senttime > 0.0 {
                sent.push(f64::from(c.senttime));
            }
        }
        self.packets_out = rate(&sent);
    }

    /// `ColorForHeight`: the packet's colour and alpha, and whether it has a latency.
    fn color_for(&self, p: Latency) -> ([u8; 3], u8, bool) {
        let c = match p.latency {
            DROPPED => DROPPED_COLOR,
            INVALID => INVALID_COLOR,
            SKIPPED => SKIPPED_COLOR,
            _ if p.choked => CHOKED_COLOR,
            _ => NORMAL_COLOR,
        };
        ([c[0], c[1], c[2]], c[3], !matches!(p.latency, DROPPED | INVALID | SKIPPED))
    }

    /// `DrawLine2`: a one-pixel-wide or one-pixel-high rect as a line, its colour going from
    /// `c1` to `c2`; any other rect is dropped.
    fn line2(&mut self, r: Rect, c1: [u8; 4], c2: [u8; 4]) {
        let (x2, y2) = if r.width == 1 {
            (r.x, r.y + r.height)
        } else if r.height == 1 {
            (r.x + r.width, r.y)
        } else {
            return;
        };
        self.lines.push(Segment { x1: r.x, y1: r.y, x2, y2, c1, c2 });
    }

    fn line(&mut self, r: Rect, c: [u8; 3], alpha: u8) {
        self.line2(r, rgba(c, alpha), rgba(c, alpha));
    }

    /// `DrawLineSegments`: the batch, as the white material's alpha-blended lines; a line's
    /// pixels from its start up to its end.
    fn flush_lines(&mut self, screen: &mut Screen) {
        for s in std::mem::take(&mut self.lines) {
            if s.y1 == s.y2 {
                let (x0, x1) = (s.x1.min(s.x2), s.x1.max(s.x2));
                fill(screen, x0, s.y1, x1 - x0, 1, s.c1);
                continue;
            }
            let (y0, y1) = (s.y1.min(s.y2), s.y1.max(s.y2));
            let h = y1 - y0;
            if s.c1 == s.c2 {
                fill(screen, s.x1, y0, 1, h, s.c1);
                continue;
            }
            // A gradient: each row its colour along the line.
            for row in 0..h {
                let t = (row as f32 + 0.5) / h as f32;
                let t = if s.y1 <= s.y2 { t } else { 1.0 - t };
                let c: [u8; 4] = std::array::from_fn(|k| (f32::from(s.c1[k]) + (f32::from(s.c2[k]) - f32::from(s.c1[k])) * t) as u8);
                fill(screen, s.x1, y0 + row, 1, 1, c);
            }
        }
    }

    /// `PaintLineArt`: the latency line and, above the net graph's height, the byte stacks.
    fn paint_line_art(&mut self, screen: &mut Screen, cvars: &Cvars, (x, y, w): (i32, i32, i32), graphtype: i32, maxmsgbytes: i32, scale: f32) {
        let pingheight = self.netgraph_height - LERP_HEIGHT - 2;
        let msecs = cvars.value("net_graphmsecs").max(50.0);
        let show_latency = cvars.value("net_graphshowlatency") != 0.0 && graphtype >= 3;
        let mut lastvalid = 0;
        for a in 0..w {
            let i = self.incoming.wrapping_sub(a as u32) as usize & (TIMINGS - 1);
            let packet = self.latency[i];
            let mut h = if show_latency { packet.latency } else { 0 };
            let (color, alpha, ping) = self.color_for(packet);
            if ping {
                h = (pingheight as f32 * h as f32 / msecs) as i32;
                lastvalid = h;
            } else {
                // Re-use the last latency.
                h = lastvalid;
            }
            h = h.min(pingheight);
            let mut r = Rect { x: x + w - a - 1, y: y - h, width: 1, height: h };
            if ping {
                r.height = if packet.choked { 2 } else { 1 };
                self.line(r, color, alpha);
            } else {
                self.line2(r, rgba(color, alpha), rgba(color, 31));
            }
            r.y = y;
            r.height = 1;
            self.line(r, [0, 255, 0], 160);
            if graphtype < 3 {
                continue;
            }
            // A separator.
            r.y = y - self.netgraph_height - 1;
            r.height = 1;
            self.line(r, [255, 255, 255], 255);
            r.y -= 1;
            // A packet without real data.
            if packet.latency > 9995 {
                continue;
            }
            let bytes = self.graph[i].bytes;
            let mut stacked = true;
            for (k, c) in CATEGORIES.iter().enumerate() {
                // DrawDataSegment.
                let h = (f32::from(bytes[k]) / scale) as i32;
                r.height = h;
                r.y -= h;
                if r.y < 2 {
                    stacked = false;
                    break;
                }
                self.line(r, *c, 255);
            }
            if !stacked {
                continue;
            }
            // The total, a pixel at its height.
            let h = (f32::from(bytes[12]) / scale) as i32;
            r.height = 1;
            r.y = y - self.netgraph_height - 1 - h;
            if r.y < 2 {
                continue;
            }
            self.line(r, [240, 240, 240], 128);
            self.graph[i].sample_y = r.y;
        }
        // Hatches on the far side (DrawHatches); no stream progress without streams.
        self.hatches(x, y - self.netgraph_height - 1, maxmsgbytes, scale);
        self.flush_lines(screen);
    }

    /// `DrawHatches`: a mark every 50 bytes up to the biggest message, minor ones between.
    fn hatches(&mut self, x: i32, y: i32, maxmsgbytes: i32, scale: f32) {
        let ystep = ((10.0 / scale) as i32).max(1);
        let mut r = Rect { x, y, width: 4, height: 1 };
        let start = r.y;
        while r.y > 0 && ((start - r.y) as f32 * scale) < (maxmsgbytes + 50) as f32 {
            if ((start - r.y) as f32 * scale) as i32 % 50 == 0 {
                self.line(r, [0, 200, 0], 255);
            } else if ystep > 5 {
                self.line(r, [63, 63, 0], 200);
            }
            r.y -= ystep;
        }
    }

    /// `DrawLargePacketSizes`: the size over a packet bigger than the 95th percentile (and 300).
    fn draw_large_packet_sizes(&mut self, screen: &mut Screen, font: FontId, x: i32, w: i32, warning_threshold: f32) {
        if warning_threshold == 0.0 {
            return;
        }
        for a in 0..w {
            let i = self.incoming.wrapping_sub(a as u32) as usize & (TIMINGS - 1);
            let total = i32::from(self.graph[i].bytes[12]);
            if total as f32 > warning_threshold.max(300.0) {
                let s = total.to_string();
                let len = screen.text_width(font, &s);
                let tx = x + w - a - 1 - len / 2;
                let ty = (self.graph[i].sample_y - 11).max(0);
                screen.draw_text(font, tx, ty, &s, [255, 255, 255, 255]);
            }
        }
    }

    /// `DrawTimes`: each command's interpolation as the ramp's colours, the extrapolation base
    /// line, and whether it was sent or held back.
    fn draw_times(&mut self, screen: &mut Screen, cvars: &Cvars, vrect: &Rect, x: i32, w: i32, graphtype: i32) {
        if cvars.value("net_graphshowinterp") == 0.0 || graphtype < 3 {
            return;
        }
        let solid = cvars.value("net_graphsolid") as i32 != 0;
        let extrap = LERP_HEIGHT / 3;
        let bottom = vrect.y + vrect.height;
        for a in 0..w {
            let i = self.outgoing.wrapping_sub(a as u32) as usize & (TIMINGS - 1);
            let info = self.cmdinfo[i];
            let mut h = ((f64::from(info.lerp) / 3.0) * f64::from(LERP_HEIGHT)).min(f64::from(LERP_HEIGHT)) as i32;
            if h < 0 {
                h = LERP_HEIGHT;
            }
            let mut r = Rect { x: x + w - a - 1, y: bottom - 4, width: 1, height: 1 };
            if h >= extrap {
                let mut start = 0;
                h -= extrap;
                r.y -= extrap;
                if !solid {
                    r.y -= h - 1;
                    start = h - 1;
                }
                for j in start..h {
                    self.line(r, self.ramp[(j + extrap) as usize], 255);
                    r.y -= 1;
                }
            } else {
                let old = h;
                r.y -= h;
                let n = if solid { extrap - h } else { 1 };
                for j in 0..n {
                    self.line(r, self.ramp[(j + old) as usize], 255);
                    r.y -= 1;
                }
            }
            r.y = bottom - 4 - extrap;
            self.line(r, [255, 255, 255], 255);
            r.y = bottom - 3;
            if info.sent {
                self.line(r, [255, 255, 0], 255);
            } else {
                self.line(r, [0, 0, 0], 200);
            }
        }
        self.flush_lines(screen);
    }

    /// `DrawTextFields`: frame rate, variability and ping with the update rate; in/out bytes,
    /// rates and interpolation (level 2 and up); loss and choke with the command rate and the
    /// connection; the legend at level 3.
    fn draw_text_fields(&mut self, screen: &mut Screen, cvars: &Cvars, view: &NetGraphView, (graphvalue, x, y, w): (i32, i32, i32, i32), font: FontId, small: FontId) {
        if cvars.value("net_graphtext") == 0.0 {
            return;
        }
        self.framerate = FRAMERATE_AVG_FRAC * self.framerate + (1.0 - FRAMERATE_AVG_FRAC) * view.frametime as f32;
        let mut y = y - self.netgraph_height;
        let save_y = y;
        if self.framerate <= 0.0 {
            self.framerate = 1.0;
        }
        if view.link == NetLink::Demo {
            self.avg_latency = 0.0;
        }
        let tall = screen.font_tall(font);
        let updaterate = cvars.value("cl_updaterate");
        let right = |screen: &mut Screen, s: &str, y: i32, c: [u8; 4]| {
            let tw = screen.text_width(font, s);
            screen.draw_text(font, x + w - tw - 1, y, s, c);
        };
        let s = format!("fps: {:5}  var: {:4.1} ms  ping: {} ms", (1.0 / self.framerate) as i32, self.variability * 1000.0, (self.avg_latency * 1000.0) as i32);
        screen.draw_text(font, x, y, &s, TEXT);
        right(screen, &format!("up:{updaterate:5.1}/s"), y, TEXT);
        y += tall;
        if graphvalue >= 2 {
            let mut out = self.cmdinfo[self.outgoing.wrapping_sub(1) as usize & (TIMINGS - 1)].size;
            if out == 0 {
                out = self.last_out;
            } else {
                self.last_out = out;
            }
            let total = self.graph[self.incoming as usize & (TIMINGS - 1)].bytes[12];
            let s = format!("in:  {total:5}  {:5.2}k/s ", self.incoming_kb);
            screen.draw_text(font, x, y, &s, TEXT);
            let width = screen.text_width(font, &s);
            let interp = view.stats.interp as f32;
            let mut interp_color = TEXT;
            // Below the recommended interpolation for the update rate.
            if interp > 0.001 && updaterate > 0.0 && interp < 2.0 / updaterate {
                interp_color = color_from_variance(interp, 2.0 / updaterate, 0.0, 0.2, 0.5);
            }
            screen.draw_text(font, x + width, y, &format!("lerp: {:4.1}ms", interp * 1000.0), interp_color);
            right(screen, &format!("{:3.1}/s", self.packets_in), y, TEXT);
            y += tall;
            screen.draw_text(font, x, y, &format!("out: {out:5}  {:5.2}k/s", self.outgoing_kb), TEXT);
            right(screen, &format!("{:3.1}/s", self.packets_out), y, TEXT);
            y += tall;
        }
        right(screen, &format!("cmd:{:5.1}/s", cvars.value("cl_cmdrate")), y, TEXT);
        // DrawServerType.
        let link = match view.link {
            NetLink::Demo => "demo",
            NetLink::Loading => "loading",
            NetLink::Online => "online",
        };
        right(screen, link, y + tall, TEXT);
        let s = format!("loss: {:3}%  choke: {:2}%", (self.avg_loss * 100.0) as i32, (self.avg_choke * 100.0) as i32);
        screen.draw_text(font, x, y, &s, TEXT);
        if graphvalue >= 3 {
            let small_tall = screen.font_tall(small);
            let mut ly = save_y - small_tall - 5;
            let cw = screen.text_width(small, "otherplayersWWW");
            let lx = if x - cw < 0 { x + w + 5 } else { x - cw };
            for (name, c) in LEGEND {
                screen.draw_text(small, lx, ly, name, rgba(c, 255));
                ly -= small_tall;
            }
        }
    }
}

/// `GraphValue`: `net_graph`, or with `+graph` held the level the server allows.
fn graph_value(cvars: &Cvars, graph_held: bool) -> i32 {
    let graphtype = cvars.value("net_graph") as i32;
    if graphtype == 0 {
        return if graph_held { MAX_ALLOWED_NET_GRAPH.min(3) } else { 0 };
    }
    graphtype
}

/// `GraphGetXY`: by `net_graphpos` (0 left, 1 right, 2 centred, else that many 640ths of the
/// width), above the interpolation graph.
fn graph_xy(r: &Rect, width: i32, pos: i32) -> (i32, i32) {
    let x = match pos {
        0 => r.x + 5,
        1 => r.x + r.width - 5 - width,
        2 => r.x + (r.width - 10 - width) / 2,
        _ => {
            // XRES, then Source's clamp (the upper bound wins when the bounds cross).
            let xres = pos as f32 * (r.width as f32 / 640.0);
            let (lo, hi) = (5.0, (r.width - width - 5) as f32);
            let x = if hi < lo { hi } else { xres.clamp(lo, hi) };
            r.x + x as i32
        }
    };
    (x, r.y + r.height - LERP_HEIGHT - 5)
}

/// Packets a second over `times` (receive or send times, seconds): one fewer than their count
/// over the time they span (`GetAvgPackets`' rate).
fn rate(times: &[f64]) -> f32 {
    let (lo, hi) = times.iter().fold((f64::MAX, f64::MIN), |(lo, hi), &t| (lo.min(t), hi.max(t)));
    if times.len() < 2 || hi <= lo { 0.0 } else { ((times.len() - 1) as f64 / (hi - lo)) as f32 }
}

fn fill(screen: &mut Screen, x: i32, y: i32, w: i32, h: i32, c: [u8; 4]) {
    if w > 0 && h > 0 {
        screen.fill_rgba_blend(x, y, w, h, i32::from(c[0]), i32::from(c[1]), i32::from(c[2]), i32::from(c[3]));
    }
}
