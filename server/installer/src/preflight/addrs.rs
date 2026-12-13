//! Public address check.
//!
//! Preflight looks only at the server's own interfaces. It does not ask an
//! outside service for the address (AGENTS.md §5.3: nothing phones out). A
//! server behind 1:1 NAT (some clouds) has no public address on its
//! interfaces, so a missing one is a warning, not a failure; steps 3 and 10
//! of the setup flow find out whether the server can be reached.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::{Check, Status};

pub fn check_public_ip(fib_trie: &str, if_inet6: &str) -> Check {
    let name = "Address";
    let v4: Vec<Ipv4Addr> = local_ipv4(fib_trie)
        .into_iter()
        .filter(|a| is_public_v4(*a))
        .collect();
    let v6: Vec<Ipv6Addr> = global_ipv6(if_inet6)
        .into_iter()
        .filter(|a| is_public_v6(*a))
        .collect();
    let list = |v: &[String]| v.join(", ");
    let v4s: Vec<String> = v4.iter().map(|a| a.to_string()).collect();
    let v6s: Vec<String> = v6.iter().map(|a| a.to_string()).collect();
    match (v4.is_empty(), v6.is_empty()) {
        (false, _) => Check::new(name, Status::Ok, list(&[v4s, v6s].concat())),
        (true, false) => Check::new(
            name,
            Status::Warn,
            format!(
                "only IPv6 ({}); many buyers can only reach IPv4",
                list(&v6s)
            ),
        ),
        (true, true) => Check::new(
            name,
            Status::Warn,
            "no public address on this server's interfaces; if the provider maps one \
             to it (1:1 NAT), open the ports below in the provider's firewall too \
             (security list, security group)",
        ),
    }
}

/// The public addresses on this server's interfaces, IPv4 first.
pub fn public_addrs(fib_trie: &str, if_inet6: &str) -> Vec<IpAddr> {
    let v4 = local_ipv4(fib_trie)
        .into_iter()
        .filter(|a| is_public_v4(*a))
        .map(IpAddr::V4);
    let v6 = global_ipv6(if_inet6)
        .into_iter()
        .filter(|a| is_public_v6(*a))
        .map(IpAddr::V6);
    v4.chain(v6).collect()
}

/// The addresses of this host in `/proc/net/fib_trie`: each `|-- <addr>` line
/// followed by a `/32 host LOCAL` line.
fn local_ipv4(fib_trie: &str) -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    let mut last: Option<Ipv4Addr> = None;
    for line in fib_trie.lines() {
        let line = line.trim();
        if let Some(addr) = line.strip_prefix("|-- ") {
            last = addr.parse().ok();
        } else if line == "/32 host LOCAL"
            && let Some(a) = last.take()
            && !out.contains(&a)
        {
            out.push(a);
        }
    }
    out
}

/// The global-scope addresses in `/proc/net/if_inet6`. Each line holds the
/// address as 32 hex digits, then index, prefix length, scope and flags.
fn global_ipv6(if_inet6: &str) -> Vec<Ipv6Addr> {
    if_inet6
        .lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let hex = f.next()?;
            let scope = f.nth(2)?;
            if scope != "00" || hex.len() != 32 {
                return None;
            }
            u128::from_str_radix(hex, 16).ok().map(Ipv6Addr::from)
        })
        .collect()
}

fn is_public_v4(a: Ipv4Addr) -> bool {
    let [b0, b1, ..] = a.octets();
    let shared = b0 == 100 && (64..128).contains(&b1); // 100.64.0.0/10, carrier-grade NAT
    !(a.is_private()
        || a.is_loopback()
        || a.is_link_local()
        || a.is_unspecified()
        || a.is_broadcast()
        || a.is_documentation()
        || a.is_multicast()
        || shared
        || b0 >= 240)
}

fn is_public_v6(a: Ipv6Addr) -> bool {
    let s = a.segments();
    let global_unicast = s[0] & 0xe000 == 0x2000; // 2000::/3
    let documentation = s[0] == 0x2001 && s[1] == 0x0db8; // 2001:db8::/32
    global_unicast && !documentation
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shortened from a laptop with Docker and Tailscale: only CGNAT and private addresses.
    const TRIE_PRIVATE: &str = "\
Main:
  +-- 0.0.0.0/0 3 0 5
     |-- 0.0.0.0
        /0 universe UNICAST
     |-- 192.168.1.0
        /24 link UNICAST
Local:
  +-- 0.0.0.0/0 3 1 5
     +-- 96.0.0.0/3 2 0 2
        |-- 100.72.98.118
           /32 host LOCAL
     |-- 127.0.0.1
        /32 host LOCAL
     |-- 192.168.1.23
        /32 host LOCAL
     |-- 192.168.1.255
        /32 link BROADCAST
";

    /// A VPS with a public address. The documentation ranges (203.0.113.0/24 …)
    /// count as not public, so a routable range stands in here.
    const TRIE_VPS: &str = "\
Main:
  +-- 0.0.0.0/0 3 0 5
     |-- 0.0.0.0
        /0 universe UNICAST
     |-- 45.77.10.0
        /23 link UNICAST
Local:
  +-- 0.0.0.0/0 3 0 5
     |-- 45.77.10.5
        /32 host LOCAL
     |-- 127.0.0.1
        /32 host LOCAL
Main:
     |-- 45.77.10.5
        /32 host LOCAL
";

    const INET6_LOCAL: &str = "\
fe800000000000000ebe6278c6e25b40 02 40 20 80 tailscale0
00000000000000000000000000000001 01 80 10 80       lo
fd7a115ca1e0000000000000d0396277 02 80 00 80 tailscale0
";

    const INET6_PUBLIC: &str = "\
2a0100003e1000000000000000000001 02 40 00 00     eth0
fe800000000000005400004ffe1a2b3c 02 40 20 80     eth0
";

    #[test]
    fn reads_local_ipv4() {
        assert_eq!(
            local_ipv4(TRIE_PRIVATE),
            ["100.72.98.118", "127.0.0.1", "192.168.1.23"].map(|s| s.parse::<Ipv4Addr>().unwrap())
        );
        assert_eq!(
            local_ipv4(TRIE_VPS),
            ["45.77.10.5", "127.0.0.1"].map(|s| s.parse::<Ipv4Addr>().unwrap())
        );
    }

    #[test]
    fn reads_global_ipv6() {
        assert_eq!(
            global_ipv6(INET6_LOCAL),
            ["fd7a:115c:a1e0::d039:6277".parse::<Ipv6Addr>().unwrap()]
        );
        assert_eq!(
            global_ipv6(INET6_PUBLIC),
            ["2a01:0:3e10::1".parse::<Ipv6Addr>().unwrap()]
        );
    }

    #[test]
    fn public_ranges() {
        for a in ["45.77.10.5", "8.8.8.8"] {
            assert!(is_public_v4(a.parse().unwrap()), "{a}");
        }
        for a in [
            "10.0.0.1",
            "172.16.5.4",
            "192.168.1.1",
            "100.64.0.1",
            "100.127.255.1",
            "127.0.0.1",
            "169.254.1.1",
            "203.0.113.9",
            "0.0.0.0",
            "250.0.0.1",
        ] {
            assert!(!is_public_v4(a.parse().unwrap()), "{a}");
        }
        assert!(is_public_v6("2a01:0:3e10::1".parse().unwrap()));
        for a in ["fd7a:115c:a1e0::1", "fe80::1", "::1", "2001:db8::1"] {
            assert!(!is_public_v6(a.parse().unwrap()), "{a}");
        }
    }

    #[test]
    fn public_addrs_ipv4_first() {
        assert_eq!(
            public_addrs(TRIE_VPS, INET6_PUBLIC),
            ["45.77.10.5", "2a01:0:3e10::1"].map(|s| s.parse::<IpAddr>().unwrap())
        );
        assert!(public_addrs(TRIE_PRIVATE, INET6_LOCAL).is_empty());
    }

    #[test]
    fn check() {
        let c = check_public_ip(TRIE_VPS, INET6_PUBLIC);
        assert_eq!(
            (c.status, c.detail.as_str()),
            (Status::Ok, "45.77.10.5, 2a01:0:3e10::1")
        );
        let c = check_public_ip(TRIE_PRIVATE, INET6_PUBLIC);
        assert_eq!(c.status, Status::Warn);
        assert!(c.detail.starts_with("only IPv6"));
        assert_eq!(
            check_public_ip(TRIE_PRIVATE, INET6_LOCAL).status,
            Status::Warn
        );
        assert_eq!(check_public_ip("", "").status, Status::Warn);
    }
}
