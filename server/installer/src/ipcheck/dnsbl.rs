//! DNS blacklists (docs/design/installer.md, "IP check").
//!
//! An IPv4 address a.b.c.d is looked up as `d.c.b.a.<zone>.` through the
//! system's resolver. An A record in 127.0.0.0/8 means listed; "no such
//! name" means not listed. The lookup goes through `getaddrinfo` (std's
//! `ToSocketAddrs`), so no resolver library is needed and the server's own
//! resolver settings apply.
//!
//! The lists were chosen by their published terms (checked 2026-12-17):
//! only lists whose terms let anyone, a paid service included, query them
//! now and then through whatever resolver the server has.
//!
//! - DroneBL, `dnsbl.dronebl.org` (open proxies, drones, abused VPNs).
//!   <https://dronebl.org/docs/howtouse>: "You may use the DroneBL DNSBL
//!   service free of charge for both commercial and non-commercial
//!   purposes."
//! - PSBL, `psbl.surriel.com` (spam sources). <https://psbl.org/usage/>:
//!   "Anybody is free to use PSBL."
//! - dan.me.uk Tor list, `tor.dan.me.uk` (Tor nodes).
//!   <https://www.dan.me.uk/dnsbl>: the lists are "available for anyone to
//!   use", and "There are no query limits on this service".
//!
//! Left out: Spamhaus (its public mirrors are "free of charge for
//! non-commercial use", and use by companies "will require a subscription",
//! <https://www.spamhaus.org/blocklists/dnsbl-fair-use-policy/>); SpamRATS
//! (non-commercial only, and needs an API key, <https://www.spamrats.com/tos.php>);
//! Barracuda (needs registration); SpamCop, Mailspike, EFnet RBL,
//! UCEPROTECT, blocklist.de and s5h.net (no published terms found that
//! allow this use); SORBS and NiX Spam (shut down).

use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};
use std::sync::mpsc;
use std::time::Duration;

/// How long one lookup may take.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// One DNS blacklist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct List {
    pub name: &'static str,
    pub zone: &'static str,
}

/// The lists asked, in report order. See the module comment for why each
/// was chosen.
pub const LISTS: [List; 3] = [
    List {
        name: "DroneBL",
        zone: "dnsbl.dronebl.org",
    },
    List {
        name: "PSBL",
        zone: "psbl.surriel.com",
    },
    List {
        name: "dan.me.uk Tor nodes",
        zone: "tor.dan.me.uk",
    },
];

/// What the resolver said about one name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Found(Vec<IpAddr>),
    /// No such name (NXDOMAIN) or no address for it.
    NotFound,
    /// The resolver failed or timed out.
    Failed(String),
}

/// What one list says about the IP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Listed, with the list's return codes.
    Listed(Vec<Ipv4Addr>),
    NotListed,
    CouldNotCheck(String),
}

/// The name to look up: the address's bytes reversed, then the zone, with a
/// final dot so the resolver's search domains are never added.
pub fn query_name(ip: Ipv4Addr, zone: &str) -> String {
    let [a, b, c, d] = ip.octets();
    format!("{d}.{c}.{b}.{a}.{zone}.")
}

/// Reads one lookup. 127.255.255.x is the refusal Spamhaus-style lists
/// give public or unidentified resolvers (and over-limit queries), and
/// 127.0.0.1 is not a listing code on any list: both mean the list did not
/// answer. An address outside 127.0.0.0/8 is not a list's answer at all,
/// most often a resolver that rewrites "no such name" (an ISP's search
/// page).
pub fn classify(lookup: Lookup) -> Answer {
    let found = match lookup {
        Lookup::NotFound => return Answer::NotListed,
        Lookup::Failed(e) => return Answer::CouldNotCheck(e),
        Lookup::Found(found) => found,
    };
    let v4: Vec<Ipv4Addr> = found
        .iter()
        .filter_map(|a| match a {
            IpAddr::V4(v4) => Some(*v4),
            IpAddr::V6(_) => None,
        })
        .collect();
    if v4.is_empty() {
        return Answer::NotListed;
    }
    if let Some(r) = v4.iter().find(|a| a.octets()[..3] == [127, 255, 255]) {
        return Answer::CouldNotCheck(format!(
            "the list refused the query ({r}); it may not answer this server's resolver"
        ));
    }
    if let Some(odd) = v4
        .iter()
        .find(|a| a.octets()[0] != 127 || **a == Ipv4Addr::LOCALHOST)
    {
        return Answer::CouldNotCheck(format!(
            "unexpected answer {odd}; the resolver may rewrite answers"
        ));
    }
    let mut codes = v4;
    codes.sort();
    codes.dedup();
    Answer::Listed(codes)
}

/// Asks every list about `ip` at once, through `lookup`.
pub fn check(ip: Ipv4Addr, lookup: &(dyn Fn(&str) -> Lookup + Sync)) -> Vec<(List, Answer)> {
    std::thread::scope(|s| {
        let handles: Vec<_> = LISTS
            .iter()
            .map(|l| {
                let name = query_name(ip, l.zone);
                s.spawn(move || (*l, classify(lookup(&name))))
            })
            .collect();
        handles
            .into_iter()
            .zip(LISTS)
            .map(|(h, l)| {
                h.join()
                    .unwrap_or_else(|_| (l, Answer::CouldNotCheck("lookup failed".into())))
            })
            .collect()
    })
}

/// The system resolver, with [`TIMEOUT`]. `getaddrinfo` has no timeout of
/// its own, so it runs on a thread of its own; one that outlasts the
/// timeout is left to finish by itself.
pub fn system_lookup(name: &str) -> Lookup {
    let (tx, rx) = mpsc::channel();
    let owned = name.to_string();
    let spawned = std::thread::Builder::new().spawn(move || {
        let r = (owned.as_str(), 0)
            .to_socket_addrs()
            .map(|it| it.map(|a| a.ip()).collect::<Vec<_>>());
        let _ = tx.send(r);
    });
    if let Err(e) = spawned {
        return Lookup::Failed(format!("cannot start the lookup: {e}"));
    }
    match rx.recv_timeout(TIMEOUT) {
        Ok(Ok(found)) => Lookup::Found(found),
        Ok(Err(e)) => from_error(&e.to_string()),
        Err(_) => Lookup::Failed(format!("no answer within {} s", TIMEOUT.as_secs())),
    }
}

/// std reports a failed `getaddrinfo` as "failed to lookup address
/// information: <gai_strerror text>". These texts mean the name has no
/// address (EAI_NONAME, EAI_NODATA), in musl (the release builds) and
/// glibc. Anything else (EAI_AGAIN, EAI_FAIL, …) is a failure.
fn from_error(e: &str) -> Lookup {
    const NO_NAME: [&str; 4] = [
        "Name does not resolve",
        "Name has no usable address",
        "Name or service not known",
        "No address associated with hostname",
    ];
    if NO_NAME.iter().any(|n| e.contains(n)) {
        Lookup::NotFound
    } else {
        Lookup::Failed(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v4(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn query_names_reverse_the_address() {
        let ip = Ipv4Addr::new(45, 77, 10, 5);
        assert_eq!(
            query_name(ip, "dnsbl.dronebl.org"),
            "5.10.77.45.dnsbl.dronebl.org."
        );
        assert_eq!(
            query_name(Ipv4Addr::new(127, 0, 0, 2), "psbl.surriel.com"),
            "2.0.0.127.psbl.surriel.com."
        );
    }

    #[test]
    fn listed_not_listed_and_refused() {
        assert_eq!(classify(Lookup::NotFound), Answer::NotListed);
        assert_eq!(
            classify(Lookup::Found(vec![v4("127.0.0.2")])),
            Answer::Listed(vec![Ipv4Addr::new(127, 0, 0, 2)])
        );
        assert_eq!(
            classify(Lookup::Found(vec![
                v4("127.0.0.100"),
                v4("127.0.0.3"),
                v4("127.0.0.100")
            ])),
            Answer::Listed(vec![
                Ipv4Addr::new(127, 0, 0, 3),
                Ipv4Addr::new(127, 0, 0, 100)
            ])
        );
        // Spamhaus-style refusals: 127.255.255.252 (typo), .254 (public
        // resolver), .255 (over the limit).
        for r in ["127.255.255.252", "127.255.255.254", "127.255.255.255"] {
            match classify(Lookup::Found(vec![v4(r)])) {
                Answer::CouldNotCheck(e) => assert!(e.contains("refused"), "{e}"),
                other => panic!("{r}: {other:?}"),
            }
        }
        // A rewritten NXDOMAIN, or 127.0.0.1.
        for odd in ["198.51.100.7", "127.0.0.1"] {
            match classify(Lookup::Found(vec![v4(odd)])) {
                Answer::CouldNotCheck(e) => assert!(e.contains("unexpected"), "{e}"),
                other => panic!("{odd}: {other:?}"),
            }
        }
        // Only an AAAA record: no listing.
        assert_eq!(
            classify(Lookup::Found(vec!["::1".parse().unwrap()])),
            Answer::NotListed
        );
        assert_eq!(
            classify(Lookup::Failed("timeout".into())),
            Answer::CouldNotCheck("timeout".into())
        );
    }

    #[test]
    fn resolver_errors() {
        for nx in [
            "failed to lookup address information: Name does not resolve",
            "failed to lookup address information: Name or service not known",
            "failed to lookup address information: No address associated with hostname",
        ] {
            assert_eq!(from_error(nx), Lookup::NotFound, "{nx}");
        }
        for fail in [
            "failed to lookup address information: Try again",
            "failed to lookup address information: Temporary failure in name resolution",
        ] {
            assert!(matches!(from_error(fail), Lookup::Failed(_)), "{fail}");
        }
    }

    #[test]
    fn asks_every_list_with_the_reversed_name() {
        let asked = std::sync::Mutex::new(Vec::new());
        let out = check(Ipv4Addr::new(45, 77, 10, 5), &|name: &str| {
            asked.lock().unwrap().push(name.to_string());
            match name {
                "5.10.77.45.psbl.surriel.com." => Lookup::Found(vec![v4("127.0.0.2")]),
                "5.10.77.45.tor.dan.me.uk." => Lookup::Failed("no answer".into()),
                _ => Lookup::NotFound,
            }
        });
        let mut asked = asked.into_inner().unwrap();
        asked.sort();
        assert_eq!(
            asked,
            [
                "5.10.77.45.dnsbl.dronebl.org.",
                "5.10.77.45.psbl.surriel.com.",
                "5.10.77.45.tor.dan.me.uk."
            ]
        );
        assert_eq!(
            out,
            [
                (LISTS[0], Answer::NotListed),
                (LISTS[1], Answer::Listed(vec![Ipv4Addr::new(127, 0, 0, 2)])),
                (LISTS[2], Answer::CouldNotCheck("no answer".into())),
            ]
        );
    }
}
