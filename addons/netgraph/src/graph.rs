//! The net graph: what the client knows of its connection, taken each frame from its frame ring
//! (each packet's latency, whether it was choked, lost or never valid), its flows and the frame
//! times, and drawn in a look of [`styles`] (`net_graphstyle`).

mod styles;

use cs_plugin::NetGraphView;
use gs_console::cvar::Cvars;
use gs_draw::Screen;

/// The addon's cvar and its default: the look (`net_graphstyle`: 1 a line, 2 a panel, 3 bars;
/// another value the line). `net_graph` and `net_graphpos` are the engine's.
pub const CVARS: [(&str, &str); 1] = [("net_graphstyle", "1")];

/// The looks' fonts, proportional: Bahnschrift for the values and the smaller rows, Segoe UI
/// Semibold for the names.
const SCHEME: &str = r#"Scheme
{
	Fonts
	{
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
	}
}
"#;
const SCHEME_NAME: &str = "netgraph_looks";

/// The packets and frames kept, a power of two (indices are masked).
const TIMINGS: usize = 1024;
/// The share of the shown frame time the looks keep each frame.
const FPS_SMOOTHING: f32 = 0.9;
/// The frames the frame times' spread is taken over.
const SPREAD_FRAMES: usize = 50;
/// A packet's latency when it has none: lost on the way, or a frame that was never valid.
const DROPPED: i32 = -1;
const INVALID: i32 = -2;

/// A packet: its latency in milliseconds (or [`DROPPED`], [`INVALID`]) and whether the server
/// held it back (choke).
#[derive(Debug, Clone, Copy)]
struct Latency {
    latency: i32,
    choked: bool,
}

pub struct NetGraphPanel {
    /// The packets by sequence (masked by [`TIMINGS`]), the latest at `incoming`.
    latency: Vec<Latency>,
    incoming: u32,
    /// The smoothed frame time the frame rate is shown from.
    framerate: f32,
    /// Over the client's window: the received packets' mean latency (seconds), the shares lost
    /// and choked.
    avg_latency: f32,
    avg_loss: f32,
    avg_choke: f32,
    /// The flows in and out, kilobytes a second.
    incoming_kb: f32,
    outgoing_kb: f32,
    /// The spread (standard deviation) of the last [`SPREAD_FRAMES`] frame times, seconds.
    variability: f32,
    /// Every frame's time, the latest at `frame_head`.
    frames: Vec<f32>,
    frame_head: usize,
}

impl Default for NetGraphPanel {
    fn default() -> Self {
        Self {
            latency: vec![Latency { latency: INVALID, choked: false }; TIMINGS],
            incoming: 0,
            framerate: 0.0,
            avg_latency: 0.0,
            avg_loss: 0.0,
            avg_choke: 0.0,
            incoming_kb: 0.0,
            outgoing_kb: 0.0,
            variability: 0.0,
            frames: vec![0.0; TIMINGS],
            frame_head: 0,
        }
    }
}

impl NetGraphPanel {
    /// Notes the frame, then draws the net graph at `net_graph`'s level (1 while `+graph` is
    /// held and it is 0).
    pub fn paint(&mut self, view: &NetGraphView, cvars: &Cvars, screen: &mut Screen) {
        self.note_frame(view.frametime as f32);
        let level = match cvars.value("net_graph") as i32 {
            0 if view.graph_held => 1,
            level => level,
        };
        if level <= 0 {
            return;
        }
        screen.add_plugin_scheme(SCHEME_NAME, SCHEME);
        self.take_packets(view);
        let style = styles::Style::from_cvar(cvars.value("net_graphstyle")).unwrap_or(styles::Style::Line);
        self.paint_style(style, view, cvars, screen, level);
    }

    /// Keeps the frame's time and the spread of the last [`SPREAD_FRAMES`], each counted up to
    /// a quarter second so that one hitch does not swamp it; the spread stays while fewer than
    /// two frames have a time.
    fn note_frame(&mut self, frametime: f32) {
        self.frame_head = (self.frame_head + 1) & (TIMINGS - 1);
        self.frames[self.frame_head] = frametime;
        let (mut n, mut sum, mut squares) = (0u32, 0.0f64, 0.0f64);
        for back in 0..SPREAD_FRAMES {
            let t = self.frames[self.frame_head.wrapping_sub(back) & (TIMINGS - 1)];
            if t > 0.0 {
                let t = f64::from(t.min(0.25));
                n += 1;
                sum += t;
                squares += t * t;
            }
        }
        if n > 1 {
            let mean = sum / f64::from(n);
            self.variability = (squares / f64::from(n) - mean * mean).max(0.0).sqrt() as f32;
        }
    }

    /// Takes the client's window of packets (its frame ring, the newest at the incoming
    /// sequence): each one's latency, or that it was lost or never valid, and whether it was
    /// choked; the mean latency of those that came, the shares lost and choked; the flows.
    fn take_packets(&mut self, view: &NetGraphView) {
        let stats = view.stats;
        let n = stats.frames.len().min(stats.received.len()).min(stats.latency.len());
        if n == 0 {
            return;
        }
        self.incoming = stats.incoming_sequence;
        self.outgoing_kb = stats.flow_kbytes[0];
        self.incoming_kb = stats.flow_kbytes[1];
        let (mut lost, mut choked, mut came, mut total) = (0u32, 0u32, 0u32, 0.0f64);
        for back in 0..n as u32 {
            let seq = self.incoming.wrapping_sub(back);
            let slot = seq as usize % n;
            let frame = &stats.frames[slot];
            choked += u32::from(frame.choked);
            let latency = if !frame.valid {
                INVALID
            } else if stats.received[slot] == -1.0 {
                lost += 1;
                DROPPED
            } else {
                came += 1;
                total += stats.latency[slot];
                (stats.latency[slot] * 1000.0).max(0.0) as i32
            };
            self.latency[seq as usize & (TIMINGS - 1)] = Latency { latency, choked: frame.choked };
        }
        let window = n as f32;
        self.avg_loss = lost as f32 / window;
        self.avg_choke = choked as f32 / window;
        self.avg_latency = if came > 0 { (total / f64::from(came)) as f32 } else { 0.0 };
    }
}

/// Fills a rectangle blended by `c`'s alpha; nothing when it is empty.
fn fill(screen: &mut Screen, x: i32, y: i32, w: i32, h: i32, c: [u8; 4]) {
    if w > 0 && h > 0 {
        screen.fill_rgba_blend(x, y, w, h, i32::from(c[0]), i32::from(c[1]), i32::from(c[2]), i32::from(c[3]));
    }
}
