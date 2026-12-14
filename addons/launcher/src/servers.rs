//! The servers last played on (the server browser's history,
//! `platform/config/serverbrowser_hist.vdf` in the Half-Life folder), each asked how it is now
//! (A2S_INFO, its challenge answered) on a thread of its own.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use gs_serverquery::a2s::{self, Reply};

const HISTORY: &str = "platform/config/serverbrowser_hist.vdf";
/// How long the answers are waited for, and how often a server not answered yet is asked again
/// (a lost datagram, or a server dropping a first query of its limiter's).
const WAIT: Duration = Duration::from_millis(3000);
const ASK_AGAIN: Duration = Duration::from_millis(700);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub address: SocketAddrV4,
    pub state: State,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Asking,
    Silent,
    Up { name: String, map: String, players: i32, max_players: i32 },
}

pub type Shared = Arc<Mutex<Vec<Server>>>;

pub fn lock(s: &Shared) -> MutexGuard<'_, Vec<Server>> {
    s.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The `most` servers of the history in `text` played on last, the latest first.
pub fn recent(text: &str, most: usize) -> Vec<SocketAddrV4> {
    let mut entries: Vec<(SocketAddrV4, u64)> = Vec::new();
    let (mut address, mut played) = (None, 0u64);
    for line in text.lines() {
        let mut quoted = line.split('"').skip(1).step_by(2);
        match (quoted.next(), quoted.next()) {
            (Some(key), Some(value)) if key.eq_ignore_ascii_case("address") => address = value.parse::<SocketAddrV4>().ok(),
            (Some(key), Some(value)) if key.eq_ignore_ascii_case("LastPlayed") => played = value.parse().unwrap_or(0),
            _ if line.trim() == "}" => {
                if let Some(a) = address.take() {
                    match entries.iter_mut().find(|(e, _)| *e == a) {
                        Some(e) => e.1 = e.1.max(played),
                        None => entries.push((a, played)),
                    }
                }
                played = 0;
            }
            _ => {}
        }
    }
    entries.sort_by_key(|&(_, played)| std::cmp::Reverse(played));
    entries.into_iter().filter(|(a, _)| !a.ip().is_unspecified()).take(most).map(|(a, _)| a).collect()
}

/// The history's latest servers under `half_life`, asked on a thread; `repaint` called as
/// answers come.
pub fn ask(half_life: &Path, most: usize, repaint: impl Fn() + Send + 'static) -> Shared {
    let addresses = std::fs::read_to_string(half_life.join(HISTORY)).map(|t| recent(&t, most)).unwrap_or_default();
    ask_all(addresses, repaint)
}

/// `addresses` (A2S ports) asked on a thread; `repaint` called as answers come.
pub fn ask_all(addresses: Vec<SocketAddrV4>, repaint: impl Fn() + Send + 'static) -> Shared {
    let shared: Shared = Arc::new(Mutex::new(addresses.iter().map(|&address| Server { address, state: State::Asking }).collect()));
    let list = Arc::clone(&shared);
    let _ = std::thread::Builder::new().name("servers".into()).spawn(move || {
        query(&list, &repaint);
        for s in lock(&list).iter_mut().filter(|s| s.state == State::Asking) {
            s.state = State::Silent;
        }
        repaint();
    });
    shared
}

fn query(list: &Shared, repaint: &impl Fn()) {
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else { return };
    if socket.set_read_timeout(Some(Duration::from_millis(100))).is_err() {
        return;
    }
    let start = Instant::now();
    let mut asked: Option<Instant> = None;
    let mut buf = [0u8; 1400];
    while start.elapsed() < WAIT && lock(list).iter().any(|s| s.state == State::Asking) {
        if asked.is_none_or(|at| at.elapsed() >= ASK_AGAIN) {
            asked = Some(Instant::now());
            let silent: Vec<SocketAddrV4> = lock(list).iter().filter(|s| s.state == State::Asking).map(|s| s.address).collect();
            for a in &silent {
                let _ = socket.send_to(&a2s::info_request(None), a);
            }
        }
        let Ok((n, SocketAddr::V4(from))) = socket.recv_from(&mut buf) else { continue };
        match a2s::parse(&buf[..n], from) {
            Some(Reply::Challenge(c)) => {
                let _ = socket.send_to(&a2s::info_request(Some(c)), from);
            }
            Some(Reply::Info { item, .. }) => {
                if let Some(s) = lock(list).iter_mut().find(|s| s.address == from) {
                    s.state = State::Up { name: item.server_name, map: item.map, players: item.players, max_players: item.max_players };
                }
                repaint();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_played_come_first_once_each() {
        let text = "\"Filters\"\n{\n\t\"history\"\n\t{\n\t\t\"1\"\n\t\t{\n\t\t\t\"address\"\t\t\"203.0.113.1:27015\"\n\t\t\t\"LastPlayed\"\t\t\"100\"\n\t\t}\n\t\t\"2\"\n\t\t{\n\t\t\t\"address\"\t\t\"203.0.113.2:27016\"\n\t\t\t\"LastPlayed\"\t\t\"300\"\n\t\t}\n\t\t\"3\"\n\t\t{\n\t\t\t\"address\"\t\t\"203.0.113.1:27015\"\n\t\t\t\"LastPlayed\"\t\t\"500\"\n\t\t}\n\t\t\"4\"\n\t\t{\n\t\t\t\"address\"\t\t\"203.0.113.3:27015\"\n\t\t\t\"LastPlayed\"\t\t\"200\"\n\t\t}\n\t}\n}\n";
        let a = |s: &str| s.parse::<SocketAddrV4>().unwrap();
        assert_eq!(recent(text, 2), [a("203.0.113.1:27015"), a("203.0.113.2:27016")]);
        assert_eq!(recent(text, 10).len(), 3);
    }
}
