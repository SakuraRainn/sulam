//! The control server's only log output (G6).
//!
//! - No request is logged: no request line, no header, no body, no peer
//!   address. The HTTP servers never read the peer address at all
//!   (`server.rs` drops it at `accept`).
//! - As a second guard, every line that holds an IPv4 or IPv6 address is
//!   dropped before it is written (docs/design/protocol.md#what-crosses-and-what-is-stored-g6).
//! - Secrets are never passed in: `Secret` has no `Display`.

use std::io::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

type Sink = Arc<Mutex<Vec<u8>>>;

static CAPTURE: Mutex<Option<Sink>> = Mutex::new(None);

/// Text written in place of a line that held an address.
pub const DROPPED: &str = "(log line dropped: it held an IP address)";

/// Writes one line to stderr (or the test capture).
pub fn line(msg: &str) {
    let text = if holds_ip(msg) { DROPPED } else { msg };
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str("sulam-control: ");
    out.push_str(text);
    out.push('\n');
    let cap = CAPTURE.lock().ok().and_then(|c| c.clone());
    match cap {
        Some(buf) => {
            if let Ok(mut b) = buf.lock() {
                b.extend_from_slice(out.as_bytes());
            }
        }
        None => {
            let _ = std::io::stderr().write_all(out.as_bytes());
        }
    }
}

/// Sends every later line to a buffer as well as nowhere else (tests).
pub fn capture() -> Sink {
    let buf: Sink = Arc::new(Mutex::new(Vec::new()));
    if let Ok(mut c) = CAPTURE.lock() {
        *c = Some(buf.clone());
    }
    buf
}

/// Whether `s` holds something that reads as an IPv4 or IPv6 address,
/// alone or with a port.
pub fn holds_ip(s: &str) -> bool {
    s.split(|c: char| !(c.is_ascii_hexdigit() || c == '.' || c == ':' || c == '[' || c == ']'))
        .filter(|t| t.len() >= 2)
        .any(token_is_ip)
}

fn token_is_ip(t: &str) -> bool {
    let t = t.trim_matches(|c| c == '.' || c == ',');
    let bare = t.trim_start_matches('[').trim_end_matches(']');
    if bare.parse::<IpAddr>().is_ok() || t.parse::<SocketAddr>().is_ok() {
        return true;
    }
    // `[v6]:port` or `v4:port`, and v6 inside brackets followed by anything.
    if let Some((host, _)) = t.rsplit_once(':')
        && host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok()
    {
        return true;
    }
    if let Some(inner) = t.strip_prefix('[').and_then(|r| r.split(']').next())
        && inner.parse::<IpAddr>().is_ok()
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_addresses() {
        for s in [
            "from 127.0.0.1",
            "peer=10.1.2.3:5555",
            "v6 ::1 here",
            "[2001:db8::1]:443",
            "fe80::1%eth0",
            "x 2001:db8:0:0:0:0:0:1.",
        ] {
            assert!(holds_ip(s), "{s}");
        }
        for s in [
            "rev 42 at 2026-12-13T10:20:30",
            "node 3f2a9c1e-1b2c-4d5e-8f90-1234567890ab removed",
            "listening on port 9443",
            "version 1.2.3",
            "sha256:abcdef",
        ] {
            assert!(!holds_ip(s), "{s}");
        }
    }
}
