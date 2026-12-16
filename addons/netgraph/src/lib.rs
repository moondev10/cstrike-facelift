//! The net graph as an addon of the game (a [`cs_plugin::Plugin`]), in place of the engine's:
//! the connection's readings and packets ([`graph`]) in a look of the addon's own
//! (`net_graphstyle`: a line of readings, a panel with the latency's line, latency bars). On
//! unless `CSGO_NETGRAPH=0` is in the environment.

mod graph;

use cs_plugin::{NetGraphView, Plugin};
use gs_console::Console;
use gs_console::cvar::{Cvars, flags};
use gs_draw::Screen;

/// The addon unless `CSGO_NETGRAPH=0`.
pub fn load() -> Option<Box<dyn Plugin>> {
    let off = std::env::var("CSGO_NETGRAPH").is_ok_and(|v| v.trim() == "0");
    (!off).then(|| Box::new(NetGraphAddon::default()) as Box<dyn Plugin>)
}

#[derive(Default)]
struct NetGraphAddon {
    panel: graph::NetGraphPanel,
}

impl Plugin for NetGraphAddon {
    fn name(&self) -> &'static str {
        "csgo_netgraph"
    }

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
