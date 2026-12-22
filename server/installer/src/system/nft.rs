//! Sulam's own nftables table, `inet sulam` (docs/design/installer.md, "Setup
//! flow", step 2; docs/proposal/operator-duties.md, "Network defaults (in
//! sulam-node)").
//!
//! The script is loaded with `nft -f`, which applies a file as one
//! transaction. It first makes sure the table exists, then deletes it, then
//! defines it again, so loading it any number of times replaces Sulam's table
//! and nothing else. It never flushes the ruleset and never names another
//! table: some providers' own rules must stay (Oracle's `InstanceServices`
//! chain protects the boot volume and the metadata service).
//!
//! When the shop and the node each have an address of their own (`[server]
//! ip`, `[node] ip`), the input chain opens the shop's ports (80/tcp,
//! 8443/tcp) on the shop's address and the node's (443/tcp, 443/udp,
//! 80/tcp) on the node's; the services themselves listen only there.
//!
//! Denial-of-service limits (`[limits]` in sulam.toml) keep no history of
//! who connected: there is no `log` and no `counter` anywhere in the table.
//! The SYN rate limit keeps, per source, only a token bucket in a set whose
//! elements expire 60 seconds after that source's last new connection. The
//! connection limit (`ct count`) keeps, per source, the number of its open
//! connections, which the kernel already holds in conntrack; an element is
//! removed when its count drops to zero (the kernel does not allow a timeout
//! on such sets). The limit applies to the node's 443/tcp and to the shop's
//! 8443/tcp, each with sets of its own: a set element holds one count, so a
//! shared set would count both ports together, and a source busy on one
//! port (many buyers behind one carrier-grade NAT) would lose the other.
//! Every set is capped in size, and loading the script again empties them.
//!
//! **Buyers' traffic does not reach this server.** Xray and Hysteria are
//! child processes of sulam-node, in its unit's cgroup and with its user, so
//! neither a cgroup nor the `sulam` user tells them from sulam-node; and a
//! cgroupv2 match is resolved to the cgroup's id when the rule is loaded, so
//! it would fail at boot (the firewall loads before sulam-node starts) and
//! stop matching after sulam-node restarts. Instead sulam-node.service runs
//! with a group of its own, [`NODE_GROUP`], which nothing else Sulam runs
//! has (sulam-control, the payout and the sanctions fetch keep the `sulam`
//! group). The output chain refuses new connections from that group to any
//! address of this host (`fib daddr type local`: every interface's
//! addresses and all of loopback), IPv4 and IPv6, whatever name or address
//! the buyer gave. It lets through only what sulam-node and the proxies
//! need on loopback: Hysteria's auth call to sulam-node and sulam-node's
//! call to Hysteria's traffic stats (127.0.0.1), the node's own site, which
//! Reality and Hysteria pass probes to (127.0.0.1:62792, or the operator's
//! `[node] site_target`; docs/design/node.md, "Looking like an ordinary
//! website"), DNS to a local resolver (systemd-resolved's 127.0.0.53), and
//! with `--role all` sulam-node's connection to the control server's
//! management port on 127.0.0.1. The rules match only on the socket's group
//! and the destination: no `log`, no `counter`, no set.

use std::fmt::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use crate::config::Limits;
use crate::preflight::{Proto, Role};
use crate::service::{MGMT_PORT, WEB_PORT as SHOP_PORT};

/// The group sulam-node.service, and so Xray and Hysteria, run as.
pub const NODE_GROUP: &str = "sulam-node";
/// sulam-node's defaults (server/node/src/settings.rs): Hysteria's traffic
/// stats API and sulam-node's Hysteria auth endpoint, both on 127.0.0.1.
/// The installer does not change them.
const HYSTERIA_STATS_PORT: u16 = 62790;
const HYSTERIA_AUTH_PORT: u16 = 62791;

/// How long a source's SYN rate state is kept after its last new connection.
const SYN_STATE_SECONDS: u32 = 60;
/// The most sources each limit set tracks at once.
const SET_SIZE: u32 = 65_536;

/// The table's family and name, as nft writes them.
pub const TABLE: &str = "inet sulam";

/// The addresses the shop and the node listen on, when each has its own
/// (`[server] ip`, `[node] ip`; docs/design/node.md, "Shop and nodes on
/// separate IPs"). `None`: every address of this server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Listen {
    pub shop: Option<IpAddr>,
    pub node: Option<IpAddr>,
}

impl Listen {
    pub fn of(config: &crate::config::Config) -> Listen {
        Listen {
            shop: config.server.ip,
            node: config.node.ip,
        }
    }
}

/// The ports of `role`, of `proto`, sorted, as text.
fn ports_of(role: Role, proto: Proto) -> Vec<String> {
    let mut v: Vec<u16> = role
        .ports()
        .iter()
        .filter(|p| p.proto == proto)
        .map(|p| p.num)
        .collect();
    v.sort_unstable();
    v.dedup();
    v.iter().map(u16::to_string).collect()
}

/// The script for `role`. `site` is the loopback address of the node's own
/// site (`127.0.0.1:62792`, or `[node] site_target`), which the proxies
/// may reach; it is not used for the control role. With `listen`, the
/// ports of the shop and of the node are each opened on their own address
/// only.
pub fn script(role: Role, limits: &Limits, site: SocketAddr, listen: Listen) -> String {
    let ports = |proto: Proto| ports_of(role, proto);
    let set = |v: Vec<String>| match v.len() {
        1 => v[0].clone(),
        _ => format!("{{ {} }}", v.join(", ")),
    };

    let mut s = String::new();
    s.push_str(
        "#!/usr/sbin/nft -f
# Sulam's own nftables table, written by `sulam install` (step 2).
# Loading this file replaces table inet sulam and nothing else: it makes sure
# the table exists, deletes it and defines it again, all in one transaction.
# It never flushes the ruleset and never touches another table.

table inet sulam
delete table inet sulam

table inet sulam {
",
    );
    let tcp = ports(Proto::Tcp);
    let syn_limit = limits.syn_per_second > 0 && !tcp.is_empty();
    let has_tcp = |port: u16| {
        role.ports()
            .iter()
            .any(|p| p.num == port && p.proto == Proto::Tcp)
    };
    let conn_limit = limits.connections_per_source > 0 && has_tcp(443);
    let shop_limit = limits.connections_per_source > 0 && has_tcp(SHOP_PORT);
    for (on, prefix, extra) in [
        (
            syn_limit,
            "syn",
            format!("flags dynamic, timeout; timeout {SYN_STATE_SECONDS}s; "),
        ),
        (conn_limit, "conn", "flags dynamic; ".to_string()),
        (shop_limit, "shop_conn", "flags dynamic; ".to_string()),
    ] {
        if on {
            for (v, ty) in [("v4", "ipv4_addr"), ("v6", "ipv6_addr")] {
                let _ = writeln!(
                    s,
                    "\tset {prefix}_{v} {{ type {ty}; {extra}size {SET_SIZE}; }}"
                );
            }
        }
    }
    if syn_limit || conn_limit || shop_limit {
        s.push('\n');
    }
    s.push_str(
        "\tchain input {
\t\t# The ports this server's role serves. The policy stays accept, so SSH and
\t\t# the provider's own rules are untouched. An accept here does not undo a
\t\t# drop in another table; preflight warns when other rules would reject
\t\t# these ports.
\t\ttype filter hook input priority filter; policy accept;
",
    );
    if syn_limit {
        let _ = writeln!(
            s,
            "\t\t# At most {} new TCP connections per second per source (burst {}).",
            limits.syn_per_second, limits.syn_burst
        );
        for (v, saddr) in [("v4", "ip saddr"), ("v6", "ip6 saddr")] {
            let _ = writeln!(
                s,
                "\t\ttcp dport {} tcp flags & (fin | syn | rst | ack) == syn add @syn_{v} {{ {saddr} limit rate over {}/second burst {} packets }} drop",
                set(tcp.clone()),
                limits.syn_per_second,
                limits.syn_burst
            );
        }
    }
    if conn_limit {
        let _ = writeln!(
            s,
            "\t\t# At most {} open connections to 443/tcp per source.",
            limits.connections_per_source
        );
        for (v, saddr) in [("v4", "ip saddr"), ("v6", "ip6 saddr")] {
            let _ = writeln!(
                s,
                "\t\ttcp dport 443 ct state new add @conn_{v} {{ {saddr} ct count over {} }} drop",
                limits.connections_per_source
            );
        }
    }
    if shop_limit {
        let _ = writeln!(
            s,
            "\t\t# At most {} open connections to the shop ({SHOP_PORT}/tcp) per source,
\t\t# counted apart from 443/tcp.",
            limits.connections_per_source
        );
        for (v, saddr) in [("v4", "ip saddr"), ("v6", "ip6 saddr")] {
            let _ = writeln!(
                s,
                "\t\ttcp dport {SHOP_PORT} ct state new add @shop_conn_{v} {{ {saddr} ct count over {} }} drop",
                limits.connections_per_source
            );
        }
    }
    // Each service's ports, on its own address when it has one.
    let services: Vec<(Role, Option<IpAddr>)> = match role {
        Role::All if listen.shop.is_some() || listen.node.is_some() => {
            vec![(Role::Control, listen.shop), (Role::Node, listen.node)]
        }
        Role::All => vec![(Role::All, None)],
        Role::Control => vec![(Role::Control, listen.shop)],
        Role::Node => vec![(Role::Node, listen.node)],
    };
    for (service, addr) in services {
        let daddr = match addr {
            Some(IpAddr::V4(a)) => format!("ip daddr {a} "),
            Some(IpAddr::V6(a)) => format!("ip6 daddr {a} "),
            None => String::new(),
        };
        if let Some(a) = addr {
            let what = if service == Role::Control {
                "shop"
            } else {
                "node"
            };
            let _ = writeln!(s, "\t\t# The {what} listens on {a} only.");
        }
        for (proto, name) in [(Proto::Tcp, "tcp"), (Proto::Udp, "udp")] {
            let p = ports_of(service, proto);
            if !p.is_empty() {
                let _ = writeln!(s, "\t\t{daddr}{name} dport {} accept", set(p));
            }
        }
    }
    s.push_str(
        "\t}

\tchain forward {
\t\t# No inbound port forwarding: packets that were port-forwarded (DNAT) to
\t\t# another host or container are dropped. Everything else routed through
\t\t# this server is left alone, so Docker, WireGuard and LXD routing keep
\t\t# working. A drop here drops the packet whatever other tables say.
\t\ttype filter hook forward priority filter; policy accept;
\t\tct status dnat drop
\t}

\tchain output {
\t\ttype filter hook output priority filter; policy accept;
\t\t# Outbound SMTP is blocked.
\t\ttcp dport 25 reject with tcp reset
",
    );
    if matches!(role, Role::All | Role::Node) {
        s.push_str(&no_self(role, site));
    }
    s.push_str("\t}\n}\n");
    s
}

/// The output rules that keep the proxies' traffic off this host (see the
/// module docs). Only new connections are matched: replies to connections
/// made to sulam-node are left alone.
fn no_self(role: Role, site: SocketAddr) -> String {
    let g = format!("meta skgid \"{NODE_GROUP}\" ct state new");
    let mut loopback = Vec::new();
    if role == Role::All {
        loopback.push(MGMT_PORT);
    }
    loopback.extend([HYSTERIA_STATS_PORT, HYSTERIA_AUTH_PORT]);
    // The site on 127.0.0.1 joins the set; elsewhere on loopback it gets a
    // rule of its own.
    let site_v4 = site.ip() == IpAddr::V4(Ipv4Addr::LOCALHOST);
    if site_v4 && !loopback.contains(&site.port()) {
        loopback.push(site.port());
        loopback.sort_unstable();
    }
    let ports = loopback
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let mut s = String::new();
    let _ = writeln!(
        s,
        "\t\t# Buyers' traffic leaves through Xray and Hysteria, which run in group
\t\t# {NODE_GROUP} with sulam-node. New connections from that group to an
\t\t# address of this server are refused, whatever name or address the buyer
\t\t# gave; only these loopback ports are allowed: sulam-node and Hysteria
\t\t# talking to each other, the node's own site (Reality's target and
\t\t# Hysteria's masquerade), DNS to a local resolver{}.",
        if role == Role::All {
            ", and the control\n\t\t# server's management port"
        } else {
            ""
        }
    );
    let _ = writeln!(
        s,
        "\t\t{g} ip daddr 127.0.0.1 tcp dport {{ {ports} }} accept"
    );
    if !site_v4 {
        let family = if site.is_ipv4() { "ip" } else { "ip6" };
        let _ = writeln!(
            s,
            "\t\t{g} {family} daddr {} tcp dport {} accept",
            site.ip(),
            site.port()
        );
    }
    let _ = writeln!(
        s,
        "\t\t{g} ip daddr 127.0.0.0/8 meta l4proto {{ tcp, udp }} th dport 53 accept"
    );
    let _ = writeln!(
        s,
        "\t\t{g} ip6 daddr ::1 meta l4proto {{ tcp, udp }} th dport 53 accept"
    );
    let _ = writeln!(s, "\t\t{g} fib daddr type local reject");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The local site of sulam-node.
    fn site() -> SocketAddr {
        crate::nodesite::upstream(&Default::default())
    }

    #[test]
    fn the_proxies_may_reach_the_nodes_own_site_only() {
        let g = "meta skgid \"sulam-node\" ct state new";
        let node = script(Role::Node, &Limits::default(), site(), Listen::default());
        assert!(
            output_chain(&node).contains(
                &format!("{g} ip daddr 127.0.0.1 tcp dport {{ 62790, 62791, 62792 }} accept")
                    .as_str()
            ),
            "{node}"
        );
        // The operator's own web server on another loopback address.
        let v6 = script(
            Role::All,
            &Limits::default(),
            "[::1]:8444".parse().unwrap(),
            Listen::default(),
        );
        let out = output_chain(&v6);
        assert!(
            out.contains(
                &format!("{g} ip daddr 127.0.0.1 tcp dport {{ 9443, 62790, 62791 }} accept")
                    .as_str()
            ),
            "{v6}"
        );
        assert!(
            out.contains(&format!("{g} ip6 daddr ::1 tcp dport 8444 accept").as_str()),
            "{v6}"
        );
        let v4 = script(
            Role::Node,
            &Limits::default(),
            "127.0.0.2:8444".parse().unwrap(),
            Listen::default(),
        );
        assert!(
            output_chain(&v4)
                .contains(&format!("{g} ip daddr 127.0.0.2 tcp dport 8444 accept").as_str()),
            "{v4}"
        );
        let same = script(
            Role::Node,
            &Limits::default(),
            "127.0.0.1:8444".parse().unwrap(),
            Listen::default(),
        );
        assert!(
            output_chain(&same).contains(
                &format!("{g} ip daddr 127.0.0.1 tcp dport {{ 8444, 62790, 62791 }} accept")
                    .as_str()
            ),
            "{same}"
        );
        // Every exception comes before the refusal, which stays last.
        for s in [node, v6, v4, same] {
            let out = output_chain(&s);
            assert_eq!(
                out[out.len() - 1],
                format!("{g} fib daddr type local reject")
            );
        }
        // A control server runs no proxy: no exception at all.
        let control = script(Role::Control, &Limits::default(), site(), Listen::default());
        assert!(!control.contains("62792"), "{control}");
    }

    /// Lines that are not comments.
    fn code(s: &str) -> Vec<&str> {
        s.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    }

    #[test]
    fn never_flushes_and_names_no_other_table() {
        for role in [Role::All, Role::Control, Role::Node] {
            let s = script(role, &Limits::default(), site(), Listen::default());
            for line in code(&s) {
                assert!(!line.contains("flush"), "{role:?}: {line}");
                assert!(!line.contains("ruleset"), "{role:?}: {line}");
                assert!(!line.contains("InstanceServices"), "{role:?}: {line}");
                if line.split_whitespace().any(|w| w == "table") {
                    assert!(
                        line.contains(TABLE),
                        "{role:?}: names another table: {line}"
                    );
                }
                // Only our own chains, and no jumps into other chains.
                assert!(!line.contains("jump") && !line.contains("goto"), "{line}");
            }
            assert!(!s.contains("flush ruleset"));
        }
    }

    #[test]
    fn dos_limits_keep_no_history() {
        for role in [Role::All, Role::Control, Role::Node] {
            let s = script(role, &Limits::default(), site(), Listen::default());
            let c = code(&s);
            for line in &c {
                let words: Vec<&str> = line.split_whitespace().collect();
                assert!(!words.contains(&"log"), "{role:?}: {line}");
                assert!(!words.contains(&"counter"), "{role:?}: {line}");
                assert!(!words.contains(&"meter"), "{role:?}: {line}");
                assert!(!words.contains(&"quota"), "{role:?}: {line}");
            }
            // Every per-source set either expires its elements, or is used
            // only with ct count (whose elements go when the count is zero).
            for decl in c.iter().filter(|l| l.starts_with("set ")) {
                let name = decl.split_whitespace().nth(1).unwrap();
                assert!(decl.contains("size 65536"), "{decl}");
                if decl.contains("timeout 60s") {
                    continue;
                }
                let uses: Vec<&&str> = c
                    .iter()
                    .filter(|l| l.contains(&format!("@{name}")))
                    .collect();
                assert!(!uses.is_empty(), "{name} unused");
                for u in uses {
                    assert!(
                        u.contains("ct count over"),
                        "{name} used without ct count: {u}"
                    );
                }
            }
        }
    }

    #[test]
    fn dos_limits_follow_the_role_and_config() {
        let all = script(Role::All, &Limits::default(), site(), Listen::default());
        assert!(all.contains("tcp dport { 80, 443, 8443 } tcp flags & (fin | syn | rst | ack) == syn add @syn_v4 { ip saddr limit rate over 50/second burst 200 packets } drop"), "{all}");
        assert!(
            all.contains(
                "add @syn_v6 { ip6 saddr limit rate over 50/second burst 200 packets } drop"
            ),
            "{all}"
        );
        assert!(
            all.contains(
                "tcp dport 443 ct state new add @conn_v4 { ip saddr ct count over 512 } drop"
            ),
            "{all}"
        );
        assert!(
            all.contains(
                "tcp dport 443 ct state new add @conn_v6 { ip6 saddr ct count over 512 } drop"
            ),
            "{all}"
        );
        // The limits come before the accepts.
        assert!(
            all.find("@conn_v6").unwrap() < all.find("tcp dport { 80, 443, 8443 } accept").unwrap()
        );

        // The shop's port has a cap of its own, counted in sets of its own,
        // also before the accepts.
        for (v, saddr) in [("v4", "ip saddr"), ("v6", "ip6 saddr")] {
            let rule = format!(
                "tcp dport 8443 ct state new add @shop_conn_{v} {{ {saddr} ct count over 512 }} drop"
            );
            assert!(all.contains(&rule), "{all}");
            assert!(
                all.contains(&format!(
                    "set shop_conn_{v} {{ type {}_addr; flags dynamic; size 65536; }}",
                    if v == "v4" { "ipv4" } else { "ipv6" }
                )),
                "{all}"
            );
        }
        assert!(
            all.find("@shop_conn_v6").unwrap()
                < all.find("tcp dport { 80, 443, 8443 } accept").unwrap()
        );
        // The node's sets count 443/tcp only, the shop's 8443/tcp only.
        for line in code(&all) {
            if line.contains("@conn_") {
                assert!(line.starts_with("tcp dport 443 "), "{line}");
            }
            if line.contains("@shop_conn_") {
                assert!(line.starts_with("tcp dport 8443 "), "{line}");
            }
        }

        // A control server has no 443/tcp: only the shop's connection limit,
        // and SYN limits.
        let control = script(Role::Control, &Limits::default(), site(), Listen::default());
        assert!(!control.contains("@conn_"), "{control}");
        assert!(!control.contains("set conn_"), "{control}");
        for v in ["v4", "v6"] {
            assert!(
                control.contains(&format!("tcp dport 8443 ct state new add @shop_conn_{v} ")),
                "{control}"
            );
        }
        assert!(
            control.find("@shop_conn_v6").unwrap()
                < control.find("tcp dport { 80, 8443 } accept").unwrap()
        );
        assert!(
            control.contains("tcp dport { 80, 8443 } tcp flags"),
            "{control}"
        );

        // A node alone does not open 8443: no shop limit there, and its own
        // limit is unchanged.
        let node = script(Role::Node, &Limits::default(), site(), Listen::default());
        assert!(
            !node.contains("8443") && !node.contains("shop_conn"),
            "{node}"
        );
        assert!(
            node.contains(
                "tcp dport 443 ct state new add @conn_v4 { ip saddr ct count over 512 } drop"
            ),
            "{node}"
        );

        // With two addresses the cap still keys on the source only.
        let two = Listen {
            shop: Some("45.77.10.5".parse().unwrap()),
            node: Some("2a01:4f8::7".parse().unwrap()),
        };
        let split = script(Role::All, &Limits::default(), site(), two);
        assert!(
            split.contains(
                "tcp dport 8443 ct state new add @shop_conn_v4 { ip saddr ct count over 512 } drop"
            ),
            "{split}"
        );
        assert!(
            split.find("@shop_conn_v6").unwrap()
                < split
                    .find("ip daddr 45.77.10.5 tcp dport { 80, 8443 } accept")
                    .unwrap()
        );

        // The limit follows the config, on both ports.
        let small = Limits {
            connections_per_source: 64,
            ..Limits::default()
        };
        let all64 = script(Role::All, &small, site(), Listen::default());
        assert!(
            all64.contains("add @conn_v4 { ip saddr ct count over 64 } drop")
                && all64.contains("add @shop_conn_v4 { ip saddr ct count over 64 } drop"),
            "{all64}"
        );

        let custom = Limits {
            syn_per_second: 10,
            syn_burst: 20,
            connections_per_source: 0,
        };
        let node = script(Role::Node, &custom, site(), Listen::default());
        assert!(
            node.contains("limit rate over 10/second burst 20 packets"),
            "{node}"
        );
        assert!(
            !node.contains("ct count") && !node.contains("set conn_"),
            "{node}"
        );
        let control = script(Role::Control, &custom, site(), Listen::default());
        assert!(
            !control.contains("ct count") && !control.contains("set shop_conn_"),
            "{control}"
        );

        let off = Limits {
            syn_per_second: 0,
            syn_burst: 1,
            connections_per_source: 0,
        };
        let node = script(Role::Node, &off, site(), Listen::default());
        assert!(
            !node.contains("	set ") && !node.contains("limit rate"),
            "{node}"
        );
    }

    #[test]
    fn replaces_the_table_in_one_file() {
        let s = script(Role::All, &Limits::default(), site(), Listen::default());
        let c = code(&s);
        assert_eq!(
            &c[..3],
            [
                "table inet sulam",
                "delete table inet sulam",
                "table inet sulam {"
            ]
        );
    }

    #[test]
    fn opens_the_role_ports() {
        let all = code(&script(
            Role::All,
            &Limits::default(),
            site(),
            Listen::default(),
        ))
        .join("\n");
        assert!(all.contains("tcp dport { 80, 443, 8443 } accept"), "{all}");
        assert!(all.contains("udp dport 443 accept"), "{all}");

        let node = code(&script(
            Role::Node,
            &Limits::default(),
            site(),
            Listen::default(),
        ))
        .join("\n");
        assert!(node.contains("tcp dport { 80, 443 } accept"), "{node}");
        assert!(node.contains("udp dport 443 accept"), "{node}");
        assert!(!node.contains("8443"));

        let control = code(&script(
            Role::Control,
            &Limits::default(),
            site(),
            Listen::default(),
        ))
        .join("\n");
        assert!(
            control.contains("tcp dport { 80, 8443 } accept"),
            "{control}"
        );
        assert!(!control.contains("udp dport"), "{control}");
    }

    #[test]
    fn with_two_ips_each_service_is_opened_on_its_own_address() {
        let two = Listen {
            shop: Some("45.77.10.5".parse().unwrap()),
            node: Some("2a01:4f8::7".parse().unwrap()),
        };
        let text = script(Role::All, &Limits::default(), site(), two);
        let all = code(&text);
        let accepts: Vec<&str> = all
            .iter()
            .copied()
            .filter(|l| l.ends_with("accept") && !l.contains("skgid"))
            .collect();
        assert_eq!(
            accepts,
            [
                "ip daddr 45.77.10.5 tcp dport { 80, 8443 } accept",
                "ip6 daddr 2a01:4f8::7 tcp dport { 80, 443 } accept",
                "ip6 daddr 2a01:4f8::7 udp dport 443 accept",
            ]
        );
        assert!(text.contains("# The shop listens on 45.77.10.5 only."));
        assert!(text.contains("# The node listens on 2a01:4f8::7 only."));
        // The limits stay as they are: they key on the source.
        assert!(
            all.iter()
                .any(|l| l.starts_with("tcp dport { 80, 443, 8443 } tcp flags"))
        );
        // A node alone, or a control server alone, with its own address.
        let node = code(&script(Role::Node, &Limits::default(), site(), two)).join("\n");
        assert!(node.contains("ip6 daddr 2a01:4f8::7 tcp dport { 80, 443 } accept"));
        assert!(!node.contains("45.77.10.5"), "{node}");
        let control = code(&script(Role::Control, &Limits::default(), site(), two)).join("\n");
        assert!(control.contains("ip daddr 45.77.10.5 tcp dport { 80, 8443 } accept"));
        assert!(!control.contains("2a01"), "{control}");
    }

    #[test]
    fn only_port_forwarded_traffic_is_dropped() {
        for role in [Role::All, Role::Control, Role::Node] {
            let s = script(role, &Limits::default(), site(), Listen::default());
            let c = code(&s);
            assert!(
                c.contains(&"type filter hook forward priority filter; policy accept;"),
                "{c:?}"
            );
            assert!(c.contains(&"ct status dnat drop"), "{c:?}");
            // No chain may drop by policy: that would stop Docker, WireGuard
            // and LXD routing, and SSH on input.
            assert!(!c.iter().any(|l| l.contains("policy drop")), "{c:?}");
        }
    }

    #[test]
    fn outbound_smtp_is_rejected_for_control_node_and_all() {
        // Decided by the user: port 25 stays blocked on every role, the
        // control server included.
        for role in [Role::Control, Role::Node, Role::All] {
            let s = script(role, &Limits::default(), site(), Listen::default());
            let output = s
                .split("chain output {")
                .nth(1)
                .and_then(|rest| rest.split('}').next())
                .unwrap_or_else(|| panic!("{role:?}: no output chain"));
            let c = code(output);
            assert!(
                c.contains(&"type filter hook output priority filter; policy accept;"),
                "{role:?}: {c:?}"
            );
            assert!(
                c.contains(&"tcp dport 25 reject with tcp reset"),
                "{role:?}: {c:?}"
            );
        }
    }

    /// The non-comment lines of the output chain.
    fn output_chain(s: &str) -> Vec<&str> {
        code(s.split("chain output {").nth(1).expect("output chain"))
            .into_iter()
            .filter(|l| *l != "}")
            .collect()
    }

    #[test]
    fn the_proxies_cannot_reach_this_server() {
        let g = "meta skgid \"sulam-node\" ct state new";
        for role in [Role::All, Role::Node] {
            let s = script(role, &Limits::default(), site(), Listen::default());
            let out = output_chain(&s);
            // Any address of this host, IPv4 and IPv6, loopback included.
            let last = format!("{g} fib daddr type local reject");
            assert!(out.contains(&last.as_str()), "{role:?}: {out:?}");
            // The refusal comes after the few allowed loopback ports and is
            // the chain's last rule; port 25 stays first.
            assert_eq!(out[out.len() - 1], last, "{role:?}");
            assert_eq!(out[1], "tcp dport 25 reject with tcp reset");
            for want in [
                format!("{g} ip daddr 127.0.0.0/8 meta l4proto {{ tcp, udp }} th dport 53 accept"),
                format!("{g} ip6 daddr ::1 meta l4proto {{ tcp, udp }} th dport 53 accept"),
            ] {
                assert!(out.contains(&want.as_str()), "{role:?}: {out:?}");
            }
        }
        // sulam-node reaches the control server on 127.0.0.1:9443 only when
        // both run on this server.
        let all = script(Role::All, &Limits::default(), site(), Listen::default());
        assert!(
            output_chain(&all).contains(
                &format!("{g} ip daddr 127.0.0.1 tcp dport {{ 9443, 62790, 62791, 62792 }} accept")
                    .as_str()
            ),
            "{all}"
        );
        let node = script(Role::Node, &Limits::default(), site(), Listen::default());
        assert!(
            output_chain(&node).contains(
                &format!("{g} ip daddr 127.0.0.1 tcp dport {{ 62790, 62791, 62792 }} accept")
                    .as_str()
            ),
            "{node}"
        );
        // A control server runs no proxy.
        let control = script(Role::Control, &Limits::default(), site(), Listen::default());
        assert!(
            !control.contains("skgid") && !control.contains("fib"),
            "{control}"
        );
    }

    #[test]
    fn only_the_node_group_is_matched() {
        // Every rule that allows or refuses traffic to this host names the
        // node's group and only new connections: sulam-control, the payout
        // and the sanctions fetch (group sulam), replies to connections made
        // to sulam-node, and other programs on the server are not touched.
        for role in [Role::All, Role::Node] {
            let s = script(role, &Limits::default(), site(), Listen::default());
            for line in code(&s) {
                if line.contains("daddr 127.")
                    || line.contains("daddr ::1")
                    || line.contains("fib ")
                {
                    assert!(
                        line.starts_with("meta skgid \"sulam-node\" ct state new "),
                        "{role:?}: {line}"
                    );
                }
                assert!(!line.contains("skuid"), "{line}");
                assert!(!line.contains("cgroup"), "{line}");
            }
            assert!(!s.contains("skgid \"sulam\""));
        }
    }

    #[test]
    fn the_loopback_ports_are_sulam_nodes_defaults() {
        let node = include_str!("../../../node/src/settings.rs");
        assert!(node.contains(&format!(
            "DEFAULT_HYSTERIA_STATS_PORT: u16 = {HYSTERIA_STATS_PORT};"
        )));
        assert!(node.contains(&format!("DEFAULT_AUTH_PORT: u16 = {HYSTERIA_AUTH_PORT};")));
    }

    #[test]
    fn the_script_is_the_same_each_time() {
        for role in [Role::All, Role::Control, Role::Node] {
            let a = script(role, &Limits::default(), site(), Listen::default());
            assert_eq!(
                a,
                script(role, &Limits::default(), site(), Listen::default())
            );
            // Braces balance, so the output chain and the table are closed.
            assert_eq!(a.matches('{').count(), a.matches('}').count(), "{a}");
        }
    }

    #[test]
    fn network_defaults_for_every_role() {
        for role in [Role::All, Role::Control, Role::Node] {
            let c = code(&script(role, &Limits::default(), site(), Listen::default())).join("\n");
            assert!(
                c.contains("type filter hook input priority filter; policy accept;"),
                "input must not lock out SSH: {c}"
            );
        }
    }
}
