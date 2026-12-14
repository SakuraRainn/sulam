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
//! Denial-of-service limits (`[limits]` in sulam.toml) keep no history of
//! who connected: there is no `log` and no `counter` anywhere in the table.
//! The SYN rate limit keeps, per source, only a token bucket in a set whose
//! elements expire 60 seconds after that source's last new connection. The
//! connection limit (`ct count`) keeps, per source, the number of its open
//! connections, which the kernel already holds in conntrack; an element is
//! removed when its count drops to zero (the kernel does not allow a timeout
//! on such sets). Both sets are capped in size, and loading the script again
//! empties them.

use std::fmt::Write;

use crate::config::Limits;
use crate::preflight::{Proto, Role};

/// How long a source's SYN rate state is kept after its last new connection.
const SYN_STATE_SECONDS: u32 = 60;
/// The most sources each limit set tracks at once.
const SET_SIZE: u32 = 65_536;

/// The table's family and name, as nft writes them.
pub const TABLE: &str = "inet sulam";

pub fn script(role: Role, limits: &Limits) -> String {
    let ports = |proto: Proto| -> Vec<String> {
        let mut v: Vec<u16> = role
            .ports()
            .iter()
            .filter(|p| p.proto == proto)
            .map(|p| p.num)
            .collect();
        v.sort_unstable();
        v.iter().map(u16::to_string).collect()
    };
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
    let (tcp, udp) = (ports(Proto::Tcp), ports(Proto::Udp));
    let syn_limit = limits.syn_per_second > 0 && !tcp.is_empty();
    let conn_limit = limits.connections_per_source > 0
        && role
            .ports()
            .iter()
            .any(|p| p.num == 443 && p.proto == Proto::Tcp);
    for (on, prefix, extra) in [
        (
            syn_limit,
            "syn",
            format!("flags dynamic, timeout; timeout {SYN_STATE_SECONDS}s; "),
        ),
        (conn_limit, "conn", "flags dynamic; ".to_string()),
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
    if syn_limit || conn_limit {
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
    if !tcp.is_empty() {
        let _ = writeln!(s, "\t\ttcp dport {} accept", set(tcp));
    }
    if !udp.is_empty() {
        let _ = writeln!(s, "\t\tudp dport {} accept", set(udp));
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
\t}
}
",
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let s = script(role, &Limits::default());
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
            let s = script(role, &Limits::default());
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
        let all = script(Role::All, &Limits::default());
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

        // A control server has no 443/tcp: no connection limit, but SYN limits.
        let control = script(Role::Control, &Limits::default());
        assert!(!control.contains("ct count"), "{control}");
        assert!(
            control.contains("tcp dport { 80, 8443 } tcp flags"),
            "{control}"
        );

        let custom = Limits {
            syn_per_second: 10,
            syn_burst: 20,
            connections_per_source: 0,
        };
        let node = script(Role::Node, &custom);
        assert!(
            node.contains("limit rate over 10/second burst 20 packets"),
            "{node}"
        );
        assert!(
            !node.contains("ct count") && !node.contains("set conn_"),
            "{node}"
        );

        let off = Limits {
            syn_per_second: 0,
            syn_burst: 1,
            connections_per_source: 0,
        };
        let node = script(Role::Node, &off);
        assert!(
            !node.contains("	set ") && !node.contains("limit rate"),
            "{node}"
        );
    }

    #[test]
    fn replaces_the_table_in_one_file() {
        let s = script(Role::All, &Limits::default());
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
        let all = code(&script(Role::All, &Limits::default())).join("\n");
        assert!(all.contains("tcp dport { 80, 443, 8443 } accept"), "{all}");
        assert!(all.contains("udp dport 443 accept"), "{all}");

        let node = code(&script(Role::Node, &Limits::default())).join("\n");
        assert!(node.contains("tcp dport 443 accept"), "{node}");
        assert!(node.contains("udp dport 443 accept"), "{node}");
        assert!(!node.contains("8443"));

        let control = code(&script(Role::Control, &Limits::default())).join("\n");
        assert!(
            control.contains("tcp dport { 80, 8443 } accept"),
            "{control}"
        );
        assert!(!control.contains("udp dport"), "{control}");
    }

    #[test]
    fn only_port_forwarded_traffic_is_dropped() {
        for role in [Role::All, Role::Control, Role::Node] {
            let s = script(role, &Limits::default());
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
            let s = script(role, &Limits::default());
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

    #[test]
    fn network_defaults_for_every_role() {
        for role in [Role::All, Role::Control, Role::Node] {
            let c = code(&script(role, &Limits::default())).join("\n");
            assert!(
                c.contains("type filter hook input priority filter; policy accept;"),
                "input must not lock out SSH: {c}"
            );
        }
    }
}
