//! Public address check.
//!
//! Preflight looks only at the server's own interfaces. It does not ask an
//! outside service for the address (AGENTS.md §5.3: nothing phones out). A
//! server behind 1:1 NAT (some clouds) has no public address on its
//! interfaces, so a missing one is a warning, not a failure; steps 3 and 10
//! of the setup flow find out whether the server can be reached.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use sulam_core::Network;

use super::{Check, Role, Status};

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

/// Every address on this server's interfaces: IPv4 (loopback and private
/// ones included) and global IPv6.
pub fn local_addrs(fib_trie: &str, if_inet6: &str) -> Vec<IpAddr> {
    let v4 = local_ipv4(fib_trie).into_iter().map(IpAddr::V4);
    v4.chain(global_ipv6(if_inet6).into_iter().map(IpAddr::V6))
        .collect()
}

/// What the install's preflight knows from sulam.toml about the addresses
/// the shop and the node listen on (docs/design/node.md, "Shop and nodes on
/// separate IPs"). `sulam preflight` alone has no network or sulam.toml:
/// then nothing is set and no check below is made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Addresses {
    pub network: Option<Network>,
    /// `[server] ip`.
    pub shop: Option<IpAddr>,
    /// `[node] ip`.
    pub node: Option<IpAddr>,
    /// `[server] domain`, if set.
    pub shop_domain: Option<String>,
    /// `[node] domain`, if set.
    pub node_domain: Option<String>,
}

/// The checks of the shop's and the node's own addresses:
///
/// - `--role all` on mainnet needs both, so the shop (8443/tcp) does not
///   name the service on the node's IP; on Sepolia one shared IP is still
///   allowed. One without the other is refused on any network.
/// - Each address set must be on this server (`local`); a private one is
///   only a warning.
/// - Each domain set should resolve to its own address: a warning if not.
///   This asks the system's resolver (`resolve`), which is the only lookup
///   preflight makes, and only for a domain sulam.toml names next to an
///   address.
pub fn check_addresses(
    role: Role,
    a: &Addresses,
    local: &[IpAddr],
    resolve: &mut dyn FnMut(&str) -> Option<Vec<IpAddr>>,
) -> Vec<Check> {
    let name = "Two IPs";
    let (shop, node) = match role {
        Role::All => (a.shop, a.node),
        Role::Control => (a.shop, None),
        Role::Node => (None, a.node),
    };
    let mut out = Vec::new();
    if role == Role::All {
        match (shop, node, a.network) {
            (None, None, Some(Network::Sepolia)) => out.push(Check::new(
                name,
                Status::Ok,
                "the shop and the node share this server's address (Sepolia only)",
            )),
            (None, None, Some(net)) => out.push(Check::new(
                name,
                Status::Fail,
                format!(
                    "on {} the shop and the node must not share a public IP: anyone who \
                     scans the node would find the shop's 8443/tcp. Give this server a \
                     second public IP and set [server] ip and [node] ip in sulam.toml \
                     (docs/design/node.md, \"Shop and nodes on separate IPs\"). One IP is \
                     allowed on Sepolia only",
                    net.name()
                ),
            )),
            (Some(_), None, _) | (None, Some(_), _) => out.push(Check::new(
                name,
                Status::Fail,
                "set both [server] ip and [node] ip in sulam.toml, or neither",
            )),
            _ => {}
        }
    }
    for (what, setting, ip, domain) in [
        ("shop", "server.ip", shop, &a.shop_domain),
        ("node", "node.ip", node, &a.node_domain),
    ] {
        let Some(ip) = ip else { continue };
        let public = match ip {
            IpAddr::V4(v4) => is_public_v4(v4),
            IpAddr::V6(v6) => is_public_v6(v6),
        };
        out.push(if !local.contains(&ip) {
            Check::new(
                name,
                Status::Fail,
                format!(
                    "{setting} {ip} is not an address of this server; the {what} must \
                     listen on it"
                ),
            )
        } else if !public {
            Check::new(
                name,
                Status::Warn,
                format!("{setting} {ip} is not a public address; buyers may not reach the {what}"),
            )
        } else {
            Check::new(name, Status::Ok, format!("the {what} listens on {ip} only"))
        });
        let Some(d) = domain else { continue };
        match resolve(d) {
            Some(r) if r.contains(&ip) => {}
            Some(r) => out.push(Check::new(
                "DNS",
                Status::Warn,
                format!(
                    "{d} resolves to {}, not to the {what}'s address {ip} ({setting})",
                    if r.is_empty() {
                        "nothing".to_string()
                    } else {
                        r.iter()
                            .map(IpAddr::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                ),
            )),
            None => out.push(Check::new(
                "DNS",
                Status::Warn,
                format!("{d} does not resolve yet; point it at {ip} ({setting})"),
            )),
        }
    }
    out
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

/// True for an address that can be reached from the internet (the same
/// rule as the address check).
pub fn is_public(a: IpAddr) -> bool {
    match a {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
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
    fn local_addrs_include_private_and_loopback() {
        assert_eq!(
            local_addrs(TRIE_VPS, INET6_PUBLIC),
            ["45.77.10.5", "127.0.0.1", "2a01:0:3e10::1"].map(|s| s.parse::<IpAddr>().unwrap())
        );
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    /// What the system resolver answers in these tests.
    fn dns(name: &str) -> Option<Vec<IpAddr>> {
        match name {
            "shop.example.com" => Some(vec![ip("45.77.10.5")]),
            "notes.example.net" => Some(vec![ip("45.77.10.6")]),
            "wrong.example.net" => Some(vec![ip("45.77.10.5")]),
            _ => None,
        }
    }

    const LOCAL: [&str; 4] = ["45.77.10.5", "45.77.10.6", "10.0.0.2", "127.0.0.1"];

    fn run(role: Role, a: &Addresses) -> Vec<(Status, String)> {
        let local: Vec<IpAddr> = LOCAL.iter().map(|s| ip(s)).collect();
        let mut asked = Vec::new();
        let out = check_addresses(role, a, &local, &mut |d| {
            asked.push(d.to_string());
            dns(d)
        });
        if a.shop_domain.is_none() && a.node_domain.is_none() {
            assert!(asked.is_empty());
        }
        out.into_iter().map(|c| (c.status, c.detail)).collect()
    }

    #[test]
    fn one_ip_for_shop_and_node_is_refused_on_mainnet_only() {
        for net in [Network::Base, Network::OpMainnet, Network::EthereumMainnet] {
            let a = Addresses {
                network: Some(net),
                ..Addresses::default()
            };
            let c = run(Role::All, &a);
            assert_eq!(c.len(), 1);
            assert_eq!(c[0].0, Status::Fail);
            assert!(c[0].1.contains("must not share a public IP"), "{}", c[0].1);
            assert!(c[0].1.contains("[server] ip and [node] ip"), "{}", c[0].1);
            // A control server or a node alone has no such rule.
            assert!(run(Role::Control, &a).is_empty());
            assert!(run(Role::Node, &a).is_empty());
        }
        let sepolia = Addresses {
            network: Some(Network::Sepolia),
            ..Addresses::default()
        };
        assert_eq!(run(Role::All, &sepolia)[0].0, Status::Ok);
        // `sulam preflight` alone: nothing known, nothing said.
        assert!(run(Role::All, &Addresses::default()).is_empty());
    }

    #[test]
    fn two_ips_must_both_be_on_this_server() {
        let two = Addresses {
            network: Some(Network::OpMainnet),
            shop: Some(ip("45.77.10.5")),
            node: Some(ip("45.77.10.6")),
            ..Addresses::default()
        };
        let c = run(Role::All, &two);
        assert_eq!(
            c,
            [
                (Status::Ok, "the shop listens on 45.77.10.5 only".into()),
                (Status::Ok, "the node listens on 45.77.10.6 only".into())
            ]
        );
        let half = Addresses {
            node: None,
            ..two.clone()
        };
        let c = run(Role::All, &half);
        assert_eq!(c[0].0, Status::Fail);
        assert!(c[0].1.contains("or neither"));
        let away = Addresses {
            node: Some(ip("45.77.10.9")),
            ..two.clone()
        };
        let c = run(Role::All, &away);
        assert_eq!(c[1].0, Status::Fail);
        assert!(
            c[1].1
                .contains("node.ip 45.77.10.9 is not an address of this server")
        );
        let private = Addresses {
            shop: Some(ip("10.0.0.2")),
            ..two.clone()
        };
        assert_eq!(run(Role::All, &private)[0].0, Status::Warn);
        // A node alone checks only its own; the control server only the shop's.
        assert_eq!(run(Role::Node, &away).len(), 1);
        assert_eq!(run(Role::Node, &away)[0].0, Status::Fail);
        assert_eq!(run(Role::Control, &away)[0].0, Status::Ok);
    }

    #[test]
    fn each_domain_should_point_at_its_own_address() {
        let a = Addresses {
            network: Some(Network::OpMainnet),
            shop: Some(ip("45.77.10.5")),
            node: Some(ip("45.77.10.6")),
            shop_domain: Some("shop.example.com".into()),
            node_domain: Some("notes.example.net".into()),
        };
        assert!(run(Role::All, &a).iter().all(|(s, _)| *s == Status::Ok));
        let wrong = Addresses {
            node_domain: Some("wrong.example.net".into()),
            ..a.clone()
        };
        let c = run(Role::All, &wrong);
        assert_eq!(c.len(), 3);
        assert_eq!(c[2].0, Status::Warn);
        assert_eq!(
            c[2].1,
            "wrong.example.net resolves to 45.77.10.5, not to the node's address 45.77.10.6 (node.ip)"
        );
        let missing = Addresses {
            shop_domain: Some("new.example.org".into()),
            ..a
        };
        let c = run(Role::All, &missing);
        assert_eq!(c[1].0, Status::Warn);
        assert!(
            c[1].1
                .contains("does not resolve yet; point it at 45.77.10.5")
        );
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
