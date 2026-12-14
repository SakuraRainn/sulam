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

use std::fmt::Write;

use crate::preflight::{Proto, Role};

/// The table's family and name, as nft writes them.
pub const TABLE: &str = "inet sulam";

pub fn script(role: Role) -> String {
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
    s.push_str(
        "\tchain input {
\t\t# The ports this server's role serves. The policy stays accept, so SSH and
\t\t# the provider's own rules are untouched. An accept here does not undo a
\t\t# drop in another table; preflight warns when other rules would reject
\t\t# these ports.
\t\ttype filter hook input priority filter; policy accept;
",
    );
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
            let s = script(role);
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
    fn replaces_the_table_in_one_file() {
        let s = script(Role::All);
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
        let all = code(&script(Role::All)).join("\n");
        assert!(all.contains("tcp dport { 80, 443, 8443 } accept"), "{all}");
        assert!(all.contains("udp dport 443 accept"), "{all}");

        let node = code(&script(Role::Node)).join("\n");
        assert!(node.contains("tcp dport 443 accept"), "{node}");
        assert!(node.contains("udp dport 443 accept"), "{node}");
        assert!(!node.contains("8443"));

        let control = code(&script(Role::Control)).join("\n");
        assert!(
            control.contains("tcp dport { 80, 8443 } accept"),
            "{control}"
        );
        assert!(!control.contains("udp dport"), "{control}");
    }

    #[test]
    fn only_port_forwarded_traffic_is_dropped() {
        for role in [Role::All, Role::Control, Role::Node] {
            let s = script(role);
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
            let s = script(role);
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
            let c = code(&script(role)).join("\n");
            assert!(
                c.contains("type filter hook input priority filter; policy accept;"),
                "input must not lock out SSH: {c}"
            );
        }
    }
}
