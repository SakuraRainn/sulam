//! The dashboard's domain: the operator's own, or a free sslip.io name for
//! testing (docs/design/installer.md, "Setup flow", step 3).
//!
//! sslip.io answers a name that holds an IP address with that address. Its
//! site (https://sslip.io, the examples table, read 2026-12-13) documents
//! these forms: dots (`64.176.22.9.sslip.io`), dashes (`64-176-22-9.sslip.io`),
//! a prefix (`www-10-9-8-1.sslip.io`), and for IPv6 dashes only, never dots,
//! with no dash at the end (`2001-19f0-c800-2315--0.sslip.io` for
//! `2001:19f0:c800:2315::`). Sulam uses the dash form: one label under
//! sslip.io for either address family.

use std::net::IpAddr;

use crate::config::Server;

/// Where the domain came from, for the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Config,
    /// From `server.public_ip` in the config.
    ConfigIp,
    /// From `server.ip`, the shop's own address.
    ShopIp,
    /// From the public address on this server's interfaces.
    Interface,
}

impl Source {
    pub fn describe(self) -> &'static str {
        match self {
            Source::Config => "from the config",
            Source::ConfigIp => "sslip.io name for server.public_ip, for testing",
            Source::ShopIp => "sslip.io name for server.ip, for testing",
            Source::Interface => "sslip.io name for this server's public address, for testing",
        }
    }
}

/// The domain to use: `server.domain`, else an sslip.io name for
/// `server.ip` (the shop's own address), else for `server.public_ip`, else
/// for the first public address on the interfaces (IPv4 before IPv6).
pub fn choose(server: &Server, interface_addrs: &[IpAddr]) -> Result<(String, Source), String> {
    if let Some(d) = &server.domain {
        return Ok((check(d)?, Source::Config));
    }
    if let Some(ip) = server.ip {
        return Ok((sslip_name(ip), Source::ShopIp));
    }
    if let Some(ip) = server.public_ip {
        return Ok((sslip_name(ip), Source::ConfigIp));
    }
    match interface_addrs.first() {
        Some(ip) => Ok((sslip_name(*ip), Source::Interface)),
        None => Err(
            "no public address on this server's interfaces; set server.domain \
             (or server.public_ip, behind 1:1 NAT) in a config file and pass it with --config"
                .into(),
        ),
    }
}

/// The dash form of an sslip.io name for `ip`.
pub fn sslip_name(ip: IpAddr) -> String {
    let label = match ip {
        IpAddr::V4(v4) => v4.to_string().replace('.', "-"),
        IpAddr::V6(v6) => {
            let mut s = v6.to_string().replace(':', "-");
            // sslip.io: no dash at the end of a name; `::` at the end becomes `--0`.
            if s.ends_with('-') {
                s.push('0');
            }
            // And none at the start (`::1` is written `--1`, which only some tools accept).
            if s.starts_with('-') {
                s.insert(0, '0');
            }
            s
        }
    };
    format!("{label}.sslip.io")
}

/// A DNS name Let's Encrypt can issue for: lower case, at least two labels,
/// each 1–63 letters, digits or inner dashes; not an IP address.
pub fn check(domain: &str) -> Result<String, String> {
    let d = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    let bad = |why: &str| Err(format!("server.domain {domain:?}: {why}"));
    if d.parse::<IpAddr>().is_ok() {
        return bad(
            "is an IP address; Eravon returns buyers only to https:// addresses with a domain name",
        );
    }
    if d.len() > 253 {
        return bad("is longer than 253 characters");
    }
    let labels: Vec<&str> = d.split('.').collect();
    if labels.len() < 2 {
        return bad("needs at least two labels (like vpn.example.com)");
    }
    for l in &labels {
        let ok_chars = l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if l.is_empty() || l.len() > 63 || !ok_chars || l.starts_with('-') || l.ends_with('-') {
            return bad(&format!("label {l:?} is not a valid DNS label"));
        }
    }
    if labels
        .last()
        .is_some_and(|tld| tld.bytes().all(|b| b.is_ascii_digit()))
    {
        return bad("the last label is all digits");
    }
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn sslip_names_follow_the_documented_examples() {
        // The examples on https://sslip.io.
        assert_eq!(sslip_name(ip("64.176.22.9")), "64-176-22-9.sslip.io");
        assert_eq!(
            sslip_name(ip("2001:19f0:c800:2315::")),
            "2001-19f0-c800-2315--0.sslip.io"
        );
        assert_eq!(sslip_name(ip("2a01:0:3e10::1")), "2a01-0-3e10--1.sslip.io");
        for n in [sslip_name(ip("45.77.10.5")), sslip_name(ip("2a01::"))] {
            assert_eq!(check(&n).as_ref(), Ok(&n));
        }
    }

    #[test]
    fn chooses_config_then_config_ip_then_interfaces() {
        let addrs = [ip("45.77.10.5"), ip("2a01:0:3e10::1")];
        let mut s = Server::default();
        assert_eq!(
            choose(&s, &addrs),
            Ok(("45-77-10-5.sslip.io".into(), Source::Interface))
        );
        s.public_ip = Some(ip("8.8.4.4"));
        assert_eq!(
            choose(&s, &addrs),
            Ok(("8-8-4-4.sslip.io".into(), Source::ConfigIp))
        );
        // The shop's own address comes first (config parsing refuses it
        // together with public_ip; here both only show the order).
        s.ip = Some(ip("45.77.10.6"));
        assert_eq!(
            choose(&s, &addrs),
            Ok(("45-77-10-6.sslip.io".into(), Source::ShopIp))
        );
        s.domain = Some("VPN.Example.com.".into());
        assert_eq!(
            choose(&s, &addrs),
            Ok(("vpn.example.com".into(), Source::Config))
        );
        let e = choose(&Server::default(), &[]).unwrap_err();
        assert!(e.contains("server.domain"), "{e}");
    }

    #[test]
    fn refuses_bad_domains() {
        for d in [
            "localhost",
            "1.2.3.4",
            "::1",
            "-a.example.com",
            "a-.example.com",
            "a..example.com",
            "a_b.example.com",
            "example.123",
            &format!("{}.com", "a".repeat(64)),
        ] {
            assert!(check(d).is_err(), "{d}");
        }
        assert_eq!(
            check("xn--bcher-kva.example"),
            Ok("xn--bcher-kva.example".into())
        );
    }
}
