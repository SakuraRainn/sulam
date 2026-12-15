//! Existing firewall rules.
//!
//! Reads `nft list ruleset` (iptables-nft rules show up there too) and works
//! out, for each port the role needs, whether an input chain lets it in. This
//! is a reading of common rule shapes, not a full nftables evaluator: a chain
//! that jumps to another chain makes the answer "unknown", and a port is
//! counted as allowed if any accept rule names it, whatever else the rule
//! matches.

use super::{Check, Port, Proto, Status};

/// One `hook input` chain.
#[derive(Debug, Default, PartialEq, Eq)]
struct Chain {
    name: String,
    /// A base chain on the input hook.
    input: bool,
    policy_drop: bool,
    rules: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Allowed,
    Blocked,
    Unknown,
}

/// `ruleset` is the output of `nft list ruleset`, or `None` if it could not be
/// read. `loaders` are the active units that load rules at boot.
pub fn check_rules(ruleset: Option<&str>, wanted: &[Port], loaders: &[&str]) -> Check {
    let name = "Rules";
    let Some(ruleset) = ruleset else {
        return Check::new(
            name,
            Status::Warn,
            "cannot read the firewall rules (nft list ruleset)",
        );
    };
    let chains = input_chains(ruleset);
    let by = if loaders.is_empty() {
        String::new()
    } else {
        format!(" (loaded at boot by {})", loaders.join(", "))
    };
    let mut blocked = Vec::new();
    let mut unknown = Vec::new();
    for port in wanted {
        match chains
            .iter()
            .map(|c| verdict(c, *port))
            .fold(Verdict::Allowed, worse)
        {
            Verdict::Allowed => {}
            Verdict::Blocked => blocked.push(port.to_string()),
            Verdict::Unknown => unknown.push(port.to_string()),
        }
    }
    if !blocked.is_empty() {
        return Check::new(
            name,
            Status::Warn,
            format!(
                "existing firewall rules{by} reject {}; allow these ports, but do not flush all rules: \
                 some providers need their own (Oracle's InstanceServices chain, for one)",
                blocked.join(", ")
            ),
        );
    }
    if !unknown.is_empty() {
        return Check::new(
            name,
            Status::Warn,
            format!(
                "existing firewall rules{by} jump to other chains; check that {} are allowed",
                unknown.join(", ")
            ),
        );
    }
    if chains.is_empty() {
        Check::new(name, Status::Ok, "no rules filter inbound traffic")
    } else {
        Check::new(
            name,
            Status::Ok,
            format!("existing rules{by} allow the ports"),
        )
    }
}

/// Blocked beats Unknown beats Allowed: every input chain must let a packet through.
fn worse(a: Verdict, b: Verdict) -> Verdict {
    match (a, b) {
        (Verdict::Blocked, _) | (_, Verdict::Blocked) => Verdict::Blocked,
        (Verdict::Unknown, _) | (_, Verdict::Unknown) => Verdict::Unknown,
        _ => Verdict::Allowed,
    }
}

/// What one chain does to new traffic to `port`.
fn verdict(chain: &Chain, port: Port) -> Verdict {
    for rule in &chain.rules {
        let words = significant_words(rule);
        if words.iter().any(|w| *w == "jump" || *w == "goto") {
            return Verdict::Unknown;
        }
        let blocks = words.iter().any(|w| *w == "drop" || *w == "reject");
        let accepts = words.contains(&"accept");
        let names_port = names_port(&words, port);
        if accepts && names_port {
            return Verdict::Allowed;
        }
        let unconditional = words
            .first()
            .is_some_and(|w| *w == "drop" || *w == "reject");
        if blocks && (unconditional || names_port) {
            return Verdict::Blocked;
        }
    }
    if chain.policy_drop {
        Verdict::Blocked
    } else {
        Verdict::Allowed
    }
}

/// The words of a rule without its counters (`counter packets 12 bytes 345`)
/// and comments.
fn significant_words(rule: &str) -> Vec<&str> {
    let rule = rule.split('#').next().unwrap_or_default();
    let mut out = Vec::new();
    let mut words = rule.split_whitespace();
    while let Some(w) = words.next() {
        match w {
            "counter" => {}
            "packets" | "bytes" => {
                words.next();
            }
            _ => out.push(w),
        }
    }
    out
}

/// Whether the rule matches `<proto> dport <port>`, as a single port, a range
/// (`8000-9000`) or a set (`{ 80, 443 }`).
fn names_port(words: &[&str], port: Port) -> bool {
    let proto = match port.proto {
        Proto::Tcp => "tcp",
        Proto::Udp => "udp",
    };
    let Some(i) = words
        .windows(2)
        .position(|w| w[0] == proto && w[1] == "dport")
    else {
        return false;
    };
    let rest = &words[i + 2..];
    let values: Vec<&str> = if rest.first() == Some(&"{") {
        rest[1..]
            .iter()
            .take_while(|w| **w != "}")
            .map(|w| w.trim_end_matches(','))
            .collect()
    } else {
        rest.first().copied().into_iter().collect()
    };
    values.iter().any(|v| port_in(v, port.num))
}

fn port_in(value: &str, port: u16) -> bool {
    match value.split_once('-') {
        Some((lo, hi)) => {
            matches!((lo.parse::<u16>(), hi.parse::<u16>()), (Ok(lo), Ok(hi)) if (lo..=hi).contains(&port))
        }
        None => value.parse() == Ok(port),
    }
}

/// The chains with `hook input` in an `nft list ruleset` listing.
fn input_chains(ruleset: &str) -> Vec<Chain> {
    let mut out = Vec::new();
    let mut current: Option<Chain> = None;
    let mut skip = 0; // depth inside set, map or other non-chain blocks
    // Inside Sulam's own table (`table inet sulam`). Its chains are not
    // judged: step 2 replaces the table, and its rate limits drop some
    // traffic to 443 and 8443, which would read as blocked (seen on
    // `--resume`).
    let mut ours = false;
    let own = format!("table {} {{", crate::system::nft::TABLE);
    for line in ruleset.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line == "}" {
            if skip > 0 {
                skip -= 1;
            } else if let Some(c) = current.take() {
                if !ours {
                    out.push(c);
                }
            } else {
                ours = false; // the table's own closing brace
            }
            continue;
        }
        if line.ends_with('{') {
            if line.starts_with("table ") {
                ours = line == own;
            }
            if let Some(name) = line.strip_prefix("chain ") {
                current = Some(Chain {
                    name: name.trim_end_matches('{').trim().to_string(),
                    ..Chain::default()
                });
            } else if !line.starts_with("table ") {
                skip += 1;
            }
            continue;
        }
        if skip > 0 {
            continue;
        }
        if let Some(c) = current.as_mut() {
            if line.starts_with("type ") {
                c.input = line.contains("hook input");
                c.policy_drop = line.contains("policy drop");
            } else {
                c.rules.push(line.to_string());
            }
        }
    }
    out.retain(|c| c.input);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sulam's own table, as loaded on the Sepolia test server: its rate
    /// limits drop some traffic to 80, 443 and 8443. Not judged.
    const SULAM_OWN: &str = "table inet sulam {
	set syn_v4 {
		type ipv4_addr
		size 65536
		flags dynamic,timeout
		timeout 1m
	}

	chain input {
		type filter hook input priority filter; policy accept;
		tcp dport { 80, 443, 8443 } tcp flags syn / fin,syn,rst,ack add @syn_v4 { ip saddr limit rate over 50/second burst 200 packets } drop
		tcp dport 443 ct state new add @conn_v4 { ip saddr ct count over 512 } drop
		tcp dport { 80, 443, 8443 } accept
		udp dport 443 accept
	}
}
table ip filter {
	chain INPUT {
		type filter hook input priority filter; policy accept;
		tcp dport 25 drop
	}
}";

    #[test]
    fn sulams_own_table_is_not_judged() {
        let chains = input_chains(SULAM_OWN);
        assert_eq!(chains.len(), 1, "only the other table's chain");
        assert_eq!(chains[0].name, "INPUT");
        let c = check_rules(Some(SULAM_OWN), &ports(&ALL), &[]);
        assert_eq!(c.status, Status::Ok, "{}", c.detail);
    }

    /// From an Oracle Cloud Ubuntu 24.04 image (iptables-nft, netfilter-persistent).
    const ORACLE: &str = "table ip filter {
	chain INPUT {
		type filter hook input priority filter; policy accept;
		ct state related,established counter packets 105692929 bytes 19797257710 accept
		ip protocol # Warning: table ip filter is managed by iptables-nft, do not touch!
icmp counter packets 35 bytes 2839 accept
		iifname \"lo\" counter packets 1502565 bytes 132704304 accept
		ip protocol tcp ct state new tcp dport 22 counter packets 964286 bytes 50256751 accept
		udp dport 443 counter packets 0 bytes 0 accept
		tcp dport 443 counter packets 655235 bytes 44565059 accept
		counter packets 41388 bytes 17389918 reject with icmp type host-prohibited
	}

	chain FORWARD {
		type filter hook forward priority filter; policy accept;
		counter packets 0 bytes 0 reject with icmp type host-prohibited
	}

	chain OUTPUT {
		type filter hook output priority filter; policy accept;
		ip daddr 169.254.0.0/16 counter packets 4050660 bytes 328127880 jump InstanceServices
	}

	chain InstanceServices {
		ip daddr 169.254.0.2 tcp dport 80  counter packets 0 bytes 0 accept
		ip daddr 169.254.0.0/16 ip protocol tcp   counter packets 0 bytes 0 reject with tcp reset
	}
}
table ip6 filter {
	chain INPUT {
		type filter hook input priority filter; policy accept;
	}
}
";

    const POLICY_DROP: &str = "table inet filter {
	set web {
		type inet_service
		elements = { 80, 443 }
	}

	chain input {
		type filter hook input priority filter; policy drop;
		ct state established,related accept
		tcp dport { 22, 80, 443 } accept
		udp dport 400-500 accept
	}
}
";

    const UFW_LIKE: &str = "table ip filter {
	chain INPUT {
		type filter hook input priority filter; policy drop;
		counter packets 1 bytes 2 jump ufw-before-input
	}
}
";

    fn ports(list: &[(u16, Proto)]) -> Vec<Port> {
        list.iter().map(|(n, p)| Port::new(*n, *p)).collect()
    }

    const ALL: [(u16, Proto); 4] = [
        (443, Proto::Tcp),
        (443, Proto::Udp),
        (80, Proto::Tcp),
        (8443, Proto::Tcp),
    ];

    #[test]
    fn finds_only_input_chains() {
        let chains = input_chains(ORACLE);
        assert_eq!(
            chains.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["INPUT", "INPUT"]
        );
        assert_eq!(chains[0].rules.len(), 8);
        assert!(chains[1].rules.is_empty());

        let chains = input_chains(POLICY_DROP);
        assert_eq!(chains.len(), 1);
        assert!(chains[0].policy_drop);
        assert_eq!(chains[0].rules.len(), 3);
    }

    #[test]
    fn words_without_counters() {
        assert_eq!(
            significant_words("tcp dport 443 counter packets 655235 bytes 44565059 accept"),
            ["tcp", "dport", "443", "accept"]
        );
        assert_eq!(
            significant_words(
                "counter packets 41388 bytes 17389918 reject with icmp type host-prohibited"
            ),
            ["reject", "with", "icmp", "type", "host-prohibited"]
        );
    }

    #[test]
    fn port_matching() {
        let w = |s| significant_words(s);
        assert!(names_port(
            &w("tcp dport 443 accept"),
            Port::new(443, Proto::Tcp)
        ));
        assert!(!names_port(
            &w("tcp dport 443 accept"),
            Port::new(443, Proto::Udp)
        ));
        assert!(!names_port(
            &w("tcp dport 4430 accept"),
            Port::new(443, Proto::Tcp)
        ));
        assert!(names_port(
            &w("tcp dport { 22, 80, 443 } accept"),
            Port::new(80, Proto::Tcp)
        ));
        assert!(!names_port(
            &w("tcp dport { 22, 80, 443 } accept"),
            Port::new(8443, Proto::Tcp)
        ));
        assert!(names_port(
            &w("udp dport 400-500 accept"),
            Port::new(443, Proto::Udp)
        ));
    }

    #[test]
    fn oracle_rejects_80_and_8443() {
        let c = check_rules(
            Some(ORACLE),
            &ports(&ALL),
            &["netfilter-persistent.service"],
        );
        assert_eq!(c.status, Status::Warn);
        assert!(
            c.detail.starts_with(
                "existing firewall rules (loaded at boot by netfilter-persistent.service) reject 80/tcp, 8443/tcp;"
            ),
            "{}",
            c.detail
        );
        // A node alone needs only 443, which the image already allows.
        let c = check_rules(
            Some(ORACLE),
            &ports(&ALL[..2]),
            &["netfilter-persistent.service"],
        );
        assert_eq!(c.status, Status::Ok);
    }

    #[test]
    fn policy_drop_and_sets() {
        let c = check_rules(Some(POLICY_DROP), &ports(&ALL), &[]);
        assert_eq!(c.status, Status::Warn);
        assert!(c.detail.contains("reject 8443/tcp;"), "{}", c.detail);
        assert_eq!(
            check_rules(Some(POLICY_DROP), &ports(&ALL[..3]), &[]).status,
            Status::Ok
        );
    }

    #[test]
    fn jumps_are_unknown() {
        let c = check_rules(Some(UFW_LIKE), &ports(&ALL), &[]);
        assert_eq!(c.status, Status::Warn);
        assert!(c.detail.contains("jump to other chains"), "{}", c.detail);
    }

    #[test]
    fn empty_and_unreadable() {
        let c = check_rules(Some(""), &ports(&ALL), &[]);
        assert_eq!(
            (c.status, c.detail.as_str()),
            (Status::Ok, "no rules filter inbound traffic")
        );
        assert_eq!(check_rules(None, &ports(&ALL), &[]).status, Status::Warn);
    }
}
