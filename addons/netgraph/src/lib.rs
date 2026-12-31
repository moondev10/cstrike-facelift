//! The net graph as an addon of the game (a [`cs_plugin::Plugin`]), in place of the engine's:
//! the connection's readings and packets ([`graph`]) in a look of the addon's own
//! (`net_graphstyle`: a line of readings, a panel with the latency's line, latency bars).

mod graph;

use cs_plugin::{NetGraphView, Plugin};
use gs_console::Console;
use gs_console::cvar::{Cvars, flags};
use gs_draw::Screen;

cstrike_engine::plugin!(NetGraphAddon, "Net graph", "The connection's readings as a line, a panel or bars");

#[derive(Default)]
struct NetGraphAddon {
    panel: graph::NetGraphPanel,
}

impl Plugin for NetGraphAddon {
    /// The look's cvar (`net_graph` and `net_graphpos` are the engine's), archived and hidden
    /// from the server like the CS2 layer's.
    fn register(&self, console: &mut Console) {
        for (name, default) in graph::CVARS {
            console.register_cvar(name, default, flags::ARCHIVE | flags::PRIVILEGED | flags::HIDDEN);
        }
    }

    /// The net graph, the addon's in place of the engine's.
    fn net_graph(&mut self, view: &NetGraphView, cvars: &Cvars, screen: &mut Screen) -> bool {
        self.panel.paint(view, cvars, screen);
        true
    }
}
