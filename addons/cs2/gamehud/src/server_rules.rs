//! The connected server's public cvars (A2S_RULES, as the server browser's info dialog reads
//! them): asked once a level from a socket of the layer's own, through the server's `A`
//! challenge, a reply split over datagrams put back together. The CS2 layer reads the match's
//! rules from them (`mp_maxrounds`, `mp_winlimit`, `mp_buytime`, `mp_freezetime`).

use std::collections::HashMap;
use std::net::{SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use gs_serverquery::a2s::{self, Reply};

/// How long a request waits for its reply before it is sent again, and how often.
const RETRY: Duration = Duration::from_secs(2);
const TRIES: u32 = 3;

#[derive(Default)]
pub(crate) struct ServerRules {
    socket: Option<UdpSocket>,
    /// The server and level asked about.
    asked: Option<(SocketAddrV4, String)>,
    sent: Option<Instant>,
    tries: u32,
    /// The parts of a split reply so far: its ID and the payloads by number.
    parts: Option<(i32, Vec<Option<Vec<u8>>>)>,
    rules: HashMap<String, String>,
}

impl ServerRules {
    /// Asks `server` (on level `level`) when it was not yet, reads what came back.
    pub(crate) fn poll(&mut self, server: Option<SocketAddrV4>, level: &str) {
        let Some(server) = server else {
            *self = ServerRules { socket: self.socket.take(), ..ServerRules::default() };
            return;
        };
        if self.asked.as_ref().is_none_or(|(s, l)| *s != server || l != level) {
            self.asked = Some((server, level.to_owned()));
            self.rules.clear();
            self.parts = None;
            self.tries = 0;
            self.send(server, [0xFF; 4]);
        } else if self.rules.is_empty() && self.tries < TRIES && self.sent.is_some_and(|t| t.elapsed() >= RETRY) {
            self.send(server, [0xFF; 4]);
        }
        let mut buf = [0u8; 1400];
        while let Some(n) = self.socket.as_ref().and_then(|s| s.recv_from(&mut buf).ok()).filter(|(_, from)| *from == std::net::SocketAddr::V4(server)).map(|(n, _)| n) {
            let datagram = &buf[..n];
            let whole = match a2s::split_part(datagram) {
                Some((id, number, count, payload)) => self.join(id, number, count, payload),
                None => Some(datagram.to_vec()),
            };
            match whole.and_then(|d| a2s::parse(&d, server)) {
                Some(Reply::Challenge(c)) => self.send(server, c),
                Some(Reply::Rules(rules)) => {
                    log::info!("server rules: {} from {server}", rules.len());
                    self.rules = rules.into_iter().collect();
                }
                _ => {}
            }
        }
    }

    /// A rule's value; `None` before the reply or without the rule.
    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.rules.get(name).map(String::as_str)
    }

    fn send(&mut self, server: SocketAddrV4, challenge: [u8; 4]) {
        if self.socket.is_none() {
            self.socket = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.set_nonblocking(true).map(|()| s)).map_err(|e| log::warn!("server rules: socket: {e}")).ok();
        }
        if let Some(socket) = &self.socket
            && let Err(e) = socket.send_to(&a2s::rules_request(challenge), server)
        {
            log::warn!("server rules: {e}");
        }
        self.sent = Some(Instant::now());
        self.tries += 1;
    }

    /// Part `number` of `count` of reply `id`; the whole reply once every part came.
    fn join(&mut self, id: i32, number: u8, count: u8, payload: &[u8]) -> Option<Vec<u8>> {
        if self.parts.as_ref().is_none_or(|(have, parts)| *have != id || parts.len() != usize::from(count)) {
            self.parts = Some((id, vec![None; usize::from(count)]));
        }
        let (_, parts) = self.parts.as_mut()?;
        *parts.get_mut(usize::from(number))? = Some(payload.to_vec());
        if parts.iter().any(Option::is_none) {
            return None;
        }
        let whole = parts.iter().flatten().flatten().copied().collect();
        self.parts = None;
        Some(whole)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_parts_join_in_order_whatever_order_they_come() {
        let mut r = ServerRules::default();
        assert_eq!(r.join(5, 1, 2, b"def"), None);
        assert_eq!(r.join(5, 0, 2, b"abc"), Some(b"abcdef".to_vec()));
        assert_eq!(r.join(6, 0, 1, b"x"), Some(b"x".to_vec()), "a reply of one part");
    }
}
