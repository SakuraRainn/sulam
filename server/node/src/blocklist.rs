//! Destinations neither proxy reaches: this host, private networks, link
//! local (cloud metadata), CGNAT, NAT64, multicast and reserved ranges, and
//! the node's own addresses. Hysteria refuses them in its ACL
//! ([`crate::hysteria`]), Xray in its freedom outbound's `finalRules`
//! ([`crate::xray`]).
//!
//! **IPv4-mapped IPv6** (`::ffff:a.b.c.d`) has no entry of its own. Go's
//! `net.IPNet` (used for CIDRs, checked with Go 1.27) turns a mapped address
//! into its IPv4 form, so `10.0.0.0/8` already holds `::ffff:10.1.2.3`; and
//! it reads `::ffff:0:0/96` as covering every IPv4 address, so that entry
//! would refuse all IPv4 traffic.
//!
//! **The node's own addresses.** sulam-node knows only what `node.toml` says:
//! `host` when it is an address literal, and `listen` when it is a specific
//! address. A host given as a DNS name is not resolved here, and an address
//! that is on an interface but in neither field is not known.

use std::net::IpAddr;

use crate::settings::NodeSettings;

pub const BLOCKED_CIDRS: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.168.0.0/16",
    "198.18.0.0/15",
    "224.0.0.0/4",
    "240.0.0.0/4",
    "::/128",
    "::1/128",
    "64:ff9b::/96",
    "64:ff9b:1::/48",
    "fc00::/7",
    "fe80::/10",
    "ff00::/8",
];

/// The node's own addresses from `node.toml`: `host` and `listen` when each
/// is a specific address literal (`[…]` around an IPv6 address is allowed).
pub fn own_addresses(s: &NodeSettings) -> Vec<IpAddr> {
    let mut out = Vec::new();
    for text in std::iter::once(s.host.as_str()).chain(s.listen.as_deref()) {
        let text = text.trim().trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = text.parse::<IpAddr>()
            && !ip.is_unspecified()
            && !out.contains(&ip)
        {
            out.push(ip);
        }
    }
    out
}

/// [`BLOCKED_CIDRS`] followed by the node's own addresses as `/32` or `/128`.
pub fn blocked_cidrs(s: &NodeSettings) -> Vec<String> {
    let mut v: Vec<String> = BLOCKED_CIDRS.iter().map(|c| c.to_string()).collect();
    for ip in own_addresses(s) {
        let bits = if ip.is_ipv4() { 32 } else { 128 };
        v.push(format!("{ip}/{bits}"));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::sample;

    #[test]
    fn own_addresses_are_literals_only() {
        assert!(own_addresses(&sample()).is_empty());
        let mut s = sample();
        s.host = "203.0.113.1".into();
        s.listen = Some("203.0.113.1".into());
        assert_eq!(
            own_addresses(&s),
            ["203.0.113.1".parse::<IpAddr>().unwrap()]
        );
        s.host = "[2001:db8::5]".into();
        s.listen = Some("0.0.0.0".into());
        assert_eq!(
            own_addresses(&s),
            ["2001:db8::5".parse::<IpAddr>().unwrap()]
        );
        let all = blocked_cidrs(&s);
        assert_eq!(all.len(), BLOCKED_CIDRS.len() + 1);
        assert_eq!(all.last().unwrap(), "2001:db8::5/128");
    }
}
