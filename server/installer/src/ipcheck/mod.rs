//! `sulam ip-check` and step 0's IP check (docs/design/installer.md, "IP
//! check"): how the node's public IP looks to DNS blacklists and, after a
//! yes, to public IP databases; and links to test it from China.
//!
//! It is advice. It never stops an install, and nothing it finds is
//! stored. Sulam's authors run no part of it: the blacklists are asked
//! through the server's own resolver, the databases directly over HTTPS.
//! The China links are printed, never fetched.

pub mod databases;
pub mod dnsbl;

use std::fmt;
use std::net::IpAddr;

use crate::config::IpCheck;
use crate::site::library::Fetcher;
use crate::term::Term;
use databases::{DATABASES, Db, Said};
use dnsbl::{Answer, List, Lookup};

/// What the check talks to; the real ones are [`dnsbl::system_lookup`],
/// [`databases::HttpsFetcher`] and the terminal.
pub struct Deps<'a> {
    pub lookup: &'a (dyn Fn(&str) -> Lookup + Sync),
    pub fetcher: &'a mut dyn Fetcher,
    pub term: &'a mut dyn Term,
}

/// The blacklists' answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blacklists {
    Checked(Vec<(List, Answer)>),
    /// The lists are asked for IPv4 addresses only.
    Ipv6,
}

/// The result of one check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub ip: IpAddr,
    pub blacklists: Blacklists,
    /// `None`: the databases were not asked.
    pub databases: Option<Vec<(Db, Result<Said, String>)>>,
}

/// The node's public IP: `[node] ip`, else `[server] public_ip` (a server
/// behind 1:1 NAT, whose node shares it), else the first public address on
/// this server's interfaces (`found`, IPv4 first, as preflight finds them).
/// No outside service is asked.
pub fn node_ip(config: &crate::config::Config, found: &[IpAddr]) -> Option<IpAddr> {
    config
        .node
        .ip
        .or(config.server.public_ip)
        .or_else(|| found.first().copied())
}

/// The question before the databases are asked. It names them first.
pub fn databases_prompt() -> String {
    let names: Vec<&str> = DATABASES.iter().map(|d| d.name()).collect();
    format!(
        "Also ask the IP databases {} what they say about this IP? Asking tells \
         them this IP is being checked; nothing else is sent.",
        names.join(" and ")
    )
}

/// The blacklists, then the databases if `databases` is true.
pub fn check(ip: IpAddr, databases: bool, d: &mut Deps) -> Report {
    let blacklists = match ip {
        IpAddr::V4(v4) => Blacklists::Checked(dnsbl::check(v4, d.lookup)),
        IpAddr::V6(_) => Blacklists::Ipv6,
    };
    let databases = databases.then(|| databases::ask(ip, d.fetcher));
    Report {
        ip,
        blacklists,
        databases,
    }
}

/// `sulam ip-check`: the databases with `--databases`, or after a yes at
/// the terminal; never without one of the two.
/// The question comes first, so the whole report prints at the end.
pub fn command(ip: IpAddr, databases: bool, d: &mut Deps) -> Report {
    let ask = databases || (d.term.interactive() && d.term.yes(&databases_prompt()));
    check(ip, ask, d)
}

/// What step 0 did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InInstall {
    /// `[node] ip_check = "off"`.
    Off,
    /// Not run; the reason, in one line.
    Skipped(String),
    Ran(Report),
}

/// Step 0's offer, on `--role all` and `--role node`. `[node] ip_check`
/// answers it; without it, the blacklists run when someone is at the
/// terminal and the databases only after a yes. Without a terminal and
/// without the setting, the check is skipped.
pub fn in_install(ip: Option<IpAddr>, setting: Option<IpCheck>, d: &mut Deps) -> InInstall {
    if setting == Some(IpCheck::Off) {
        return InInstall::Off;
    }
    let Some(ip) = ip else {
        return InInstall::Skipped(
            "IP check skipped: no public address found on this server; set [node] ip, \
             or run `sulam ip-check --ip <addr>`."
                .into(),
        );
    };
    match setting {
        Some(IpCheck::Off) => InInstall::Off,
        Some(IpCheck::Blacklists) => InInstall::Ran(check(ip, false, d)),
        Some(IpCheck::All) => InInstall::Ran(check(ip, true, d)),
        None if !d.term.interactive() => InInstall::Skipped(
            "IP check skipped: no terminal, and no [node] ip_check in sulam.toml.".into(),
        ),
        None => InInstall::Ran(command(ip, false, d)),
    }
}

impl Report {
    /// One-line warnings: a blacklist listing, a database calling the IP
    /// residential or mobile, a database listing it as a VPN, proxy or
    /// Tor node.
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Blacklists::Checked(lists) = &self.blacklists {
            for (l, a) in lists {
                if let Answer::Listed(codes) = a {
                    out.push(format!(
                        "{} is on the {} list ({}: {}); see the list's site for why and \
                         how to be removed.",
                        self.ip,
                        l.name,
                        l.zone,
                        join(codes)
                    ));
                }
            }
        }
        for (db, said) in self.databases.iter().flatten() {
            let Ok(s) = said else { continue };
            for (what, v) in [("residential", s.residential), ("mobile", s.mobile)] {
                if v == Some(true) {
                    out.push(format!(
                        "{} calls this IP {what}. Sulam does not use residential exit IPs \
                         (docs/proposal/operator-duties.md, \"What Sulam can and cannot \
                         prevent\"); use a datacenter IP.",
                        db.name()
                    ));
                }
            }
            for (what, v) in [("a VPN", s.vpn), ("a proxy", s.proxy), ("Tor", s.tor)] {
                if v == Some(true) {
                    out.push(format!(
                        "{} already lists this IP as {what}; some sites may block it.",
                        db.name()
                    ));
                }
            }
        }
        out
    }

    fn blacklists_text(&self) -> String {
        let mut s = format!(
            "IP check for {} (advice only; nothing is stored)\n  Blacklists (DNS, through \
             this server's resolver):",
            self.ip
        );
        match &self.blacklists {
            Blacklists::Ipv6 => {
                s.push_str("\n    not checked: the lists are asked for IPv4 addresses only");
            }
            Blacklists::Checked(lists) => {
                for (l, a) in lists {
                    let (status, more) = match a {
                        Answer::Listed(codes) => ("LISTED", format!(": {}", join(codes))),
                        Answer::NotListed => ("not listed", String::new()),
                        Answer::CouldNotCheck(e) => ("could not check", format!(": {e}")),
                    };
                    s.push_str(&format!("\n    {status:<16} {} ({}){more}", l.name, l.zone));
                }
            }
        }
        s
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.blacklists_text())?;
        match &self.databases {
            None => writeln!(
                f,
                "  IP databases: not asked (`sulam ip-check --databases` asks them)"
            )?,
            Some(list) => {
                writeln!(f, "  IP databases (each answer as given):")?;
                for (db, said) in list {
                    match said {
                        Ok(s) => writeln!(f, "    {}: {}", db.name(), s.line())?,
                        Err(e) => writeln!(f, "    {}: could not ask: {e}", db.name())?,
                    }
                }
            }
        }
        writeln!(
            f,
            "  From China (open it yourself; this check does not fetch it):\n    \
             {}  ping, MTR and TCP tests from many places; run its TCP test on port 443\n    \
             A server cannot see from outside whether China blocks it; testers inside \
             China are the real check.",
            ping_pe(self.ip)
        )?;
        let w = self.warnings();
        if w.is_empty() {
            write!(f, "  No warnings.")
        } else {
            write!(f, "  Warnings:")?;
            for line in w {
                write!(f, "\n    - {line}")?;
            }
            Ok(())
        }
    }
}

/// ping.pe's page for the IP (its own URL form, `https://ping.pe/<ip>`).
/// The page also offers a TCP port test; its URL form for a port was not
/// found documented, so only the page is linked.
pub fn ping_pe(ip: IpAddr) -> String {
    format!("https://ping.pe/{ip}")
}

fn join(codes: &[std::net::Ipv4Addr]) -> String {
    codes
        .iter()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::site::library::Got;
    use crate::term::Scripted;

    /// Answers fixed bodies and records each URL asked.
    #[derive(Default)]
    struct FakeFetcher {
        urls: Vec<String>,
    }

    impl Fetcher for FakeFetcher {
        fn get(&mut self, url: &str, _max: u64) -> Result<Got, String> {
            self.urls.push(url.to_string());
            if url.contains("freeipapi") {
                Ok(Got::Body(
                    br#"{"ipAddress":"45.77.10.5","asn":"20473","asnOrganization":"The Constant Company, LLC","isProxy":true}"#.to_vec(),
                ))
            } else {
                Err("HTTP 429".into())
            }
        }
    }

    fn listed_on_psbl(name: &str) -> Lookup {
        if name.ends_with(".psbl.surriel.com.") {
            Lookup::Found(vec!["127.0.0.2".parse().unwrap()])
        } else {
            Lookup::NotFound
        }
    }

    fn ip() -> IpAddr {
        "45.77.10.5".parse().unwrap()
    }

    fn run(
        setting: Option<IpCheck>,
        term: &mut Scripted,
        fetcher: &mut FakeFetcher,
        asked: &std::sync::Mutex<usize>,
    ) -> InInstall {
        let lookup = |n: &str| {
            *asked.lock().unwrap() += 1;
            listed_on_psbl(n)
        };
        in_install(
            Some(ip()),
            setting,
            &mut Deps {
                lookup: &lookup,
                fetcher,
                term,
            },
        )
    }

    #[test]
    fn install_off_does_nothing() {
        let (mut t, mut f, n) = (
            Scripted::new(&[]),
            FakeFetcher::default(),
            Default::default(),
        );
        assert_eq!(run(Some(IpCheck::Off), &mut t, &mut f, &n), InInstall::Off);
        assert_eq!(*n.lock().unwrap(), 0);
        assert!(f.urls.is_empty());
        assert!(t.seen.borrow().asked.is_empty());
    }

    #[test]
    fn install_blacklists_never_asks_the_databases() {
        for mut t in [Scripted::new(&["y"]), Scripted::none()] {
            let (mut f, n) = (FakeFetcher::default(), Default::default());
            let InInstall::Ran(r) = run(Some(IpCheck::Blacklists), &mut t, &mut f, &n) else {
                panic!("not run");
            };
            assert_eq!(*n.lock().unwrap(), dnsbl::LISTS.len());
            assert!(f.urls.is_empty());
            assert!(t.seen.borrow().asked.is_empty());
            assert_eq!(r.databases, None);
        }
    }

    #[test]
    fn install_all_asks_the_databases_unprompted() {
        let (mut t, mut f, n) = (Scripted::none(), FakeFetcher::default(), Default::default());
        let InInstall::Ran(r) = run(Some(IpCheck::All), &mut t, &mut f, &n) else {
            panic!("not run");
        };
        assert_eq!(
            f.urls,
            [
                "https://free.freeipapi.com/api/v1/json/45.77.10.5",
                "https://ipwho.is/45.77.10.5"
            ]
        );
        let dbs = r.databases.unwrap();
        assert!(dbs[0].1.is_ok());
        assert_eq!(dbs[1].1, Err("HTTP 429".into()));
        assert!(t.seen.borrow().asked.is_empty());
    }

    #[test]
    fn install_without_setting_or_terminal_skips() {
        let (mut t, mut f, n) = (Scripted::none(), FakeFetcher::default(), Default::default());
        match run(None, &mut t, &mut f, &n) {
            InInstall::Skipped(line) => {
                assert!(line.contains("no terminal"), "{line}");
                assert!(!line.contains('\n'));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(*n.lock().unwrap(), 0);
        assert!(f.urls.is_empty());
    }

    #[test]
    fn install_at_a_terminal_runs_blacklists_and_asks_before_the_databases() {
        // No: blacklists only.
        let (mut t, mut f, n) = (
            Scripted::new(&["n"]),
            FakeFetcher::default(),
            Default::default(),
        );
        let InInstall::Ran(r) = run(None, &mut t, &mut f, &n) else {
            panic!("not run");
        };
        assert_eq!(*n.lock().unwrap(), dnsbl::LISTS.len());
        assert!(f.urls.is_empty());
        assert_eq!(r.databases, None);
        let asked = t.seen.borrow().asked.clone();
        assert_eq!(asked.len(), 1);
        // The databases are named before the question is answered.
        assert!(
            asked[0].contains("freeipapi.com and ipwho.is"),
            "{}",
            asked[0]
        );
        // Yes: both asked.
        let (mut t, mut f, n) = (
            Scripted::new(&["y"]),
            FakeFetcher::default(),
            Default::default(),
        );
        let InInstall::Ran(r) = run(None, &mut t, &mut f, &n) else {
            panic!("not run");
        };
        assert_eq!(f.urls.len(), 2);
        assert_eq!(r.databases.unwrap().len(), 2);
    }

    #[test]
    fn install_without_an_address_skips() {
        let mut t = Scripted::new(&[]);
        let mut f = FakeFetcher::default();
        let r = in_install(
            None,
            Some(IpCheck::All),
            &mut Deps {
                lookup: &listed_on_psbl,
                fetcher: &mut f,
                term: &mut t,
            },
        );
        assert!(matches!(r, InInstall::Skipped(_)));
        assert!(f.urls.is_empty());
    }

    #[test]
    fn the_command_asks_databases_only_with_the_flag_or_a_yes() {
        let ran = |databases: bool, mut t: Scripted| {
            let mut f = FakeFetcher::default();
            let r = command(
                ip(),
                databases,
                &mut Deps {
                    lookup: &listed_on_psbl,
                    fetcher: &mut f,
                    term: &mut t,
                },
            );
            let asked = t.seen.borrow().asked.len();
            (r.databases.is_some(), f.urls.len(), asked)
        };
        assert_eq!(ran(false, Scripted::none()), (false, 0, 0));
        assert_eq!(ran(false, Scripted::new(&["n"])), (false, 0, 1));
        assert_eq!(ran(false, Scripted::new(&[""])), (false, 0, 1));
        assert_eq!(ran(false, Scripted::new(&["yes"])), (true, 2, 1));
        // --databases: no question.
        assert_eq!(ran(true, Scripted::none()), (true, 2, 0));
        assert_eq!(ran(true, Scripted::new(&[])), (true, 2, 0));
    }

    #[test]
    fn the_node_ip_comes_from_the_config_then_the_interfaces() {
        use crate::config::Config;
        let found: Vec<IpAddr> = vec![ip(), "2a01:4f8::7".parse().unwrap()];
        assert_eq!(node_ip(&Config::default(), &found), Some(ip()));
        assert_eq!(node_ip(&Config::default(), &[]), None);
        let nat = Config::parse("[server]\npublic_ip = \"45.77.10.9\"\n").unwrap();
        assert_eq!(node_ip(&nat, &found), Some("45.77.10.9".parse().unwrap()));
        let two =
            Config::parse("[server]\nip = \"45.77.10.5\"\n[node]\nip = \"45.77.10.6\"\n").unwrap();
        assert_eq!(node_ip(&two, &found), Some("45.77.10.6".parse().unwrap()));
    }

    fn said(f: impl FnOnce(&mut Said)) -> Result<Said, String> {
        let mut s = Said::default();
        f(&mut s);
        Ok(s)
    }

    #[test]
    fn warnings() {
        let clean = Report {
            ip: ip(),
            blacklists: Blacklists::Checked(vec![
                (dnsbl::LISTS[0], Answer::NotListed),
                (dnsbl::LISTS[1], Answer::CouldNotCheck("refused".into())),
            ]),
            databases: Some(vec![
                // freeipapi's isProxy also covers hosting: never a warning.
                (Db::FreeIpApi, said(|s| s.proxy_vpn_or_hosting = Some(true))),
                (Db::IpWhoIs, said(|s| s.hosting = Some(true))),
            ]),
        };
        assert!(clean.warnings().is_empty());
        assert!(clean.to_string().ends_with("No warnings."));

        let bad = Report {
            ip: ip(),
            blacklists: Blacklists::Checked(vec![(
                dnsbl::LISTS[1],
                Answer::Listed(vec!["127.0.0.2".parse().unwrap()]),
            )]),
            databases: Some(vec![
                (Db::FreeIpApi, Err("timeout".into())),
                (
                    Db::IpWhoIs,
                    said(|s| {
                        s.mobile = Some(true);
                        s.vpn = Some(true);
                        s.proxy = Some(false);
                    }),
                ),
            ]),
        };
        let w = bad.warnings();
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(w[0].contains("on the PSBL list (psbl.surriel.com: 127.0.0.2)"));
        assert!(w[1].starts_with("ipwho.is calls this IP mobile"));
        assert!(w[1].contains("does not use residential exit IPs"));
        assert!(w[1].contains("What Sulam can and cannot prevent"));
        assert_eq!(
            w[2],
            "ipwho.is already lists this IP as a VPN; some sites may block it."
        );
        assert!(w.iter().all(|l| !l.contains('\n')));
        let residential = Report {
            databases: Some(vec![(Db::IpWhoIs, said(|s| s.residential = Some(true)))]),
            ..clean.clone()
        };
        assert!(residential.warnings()[0].contains("calls this IP residential"));
    }

    #[test]
    fn report_text() {
        let r = Report {
            ip: ip(),
            blacklists: Blacklists::Checked(vec![
                (dnsbl::LISTS[0], Answer::NotListed),
                (
                    dnsbl::LISTS[1],
                    Answer::Listed(vec!["127.0.0.2".parse().unwrap()]),
                ),
                (
                    dnsbl::LISTS[2],
                    Answer::CouldNotCheck("no answer within 5 s".into()),
                ),
            ]),
            databases: None,
        };
        let text = r.to_string();
        for line in [
            "IP check for 45.77.10.5",
            "    not listed       DroneBL (dnsbl.dronebl.org)",
            "    LISTED           PSBL (psbl.surriel.com): 127.0.0.2",
            "    could not check  dan.me.uk Tor nodes (tor.dan.me.uk): no answer within 5 s",
            "IP databases: not asked",
            "https://ping.pe/45.77.10.5",
            "port 443",
            "Warnings:",
        ] {
            assert!(text.contains(line), "{line}\n{text}");
        }
        let v6 = Report {
            ip: "2a01:4f8::7".parse().unwrap(),
            blacklists: Blacklists::Ipv6,
            databases: None,
        };
        assert!(v6.to_string().contains("IPv4 addresses only"));
        assert!(v6.to_string().contains("https://ping.pe/2a01:4f8::7"));
    }

    #[test]
    fn ipv6_asks_no_blacklist() {
        let n = std::sync::Mutex::new(0);
        let lookup = |_: &str| {
            *n.lock().unwrap() += 1;
            Lookup::NotFound
        };
        let (mut t, mut f) = (Scripted::none(), FakeFetcher::default());
        let r = check(
            "2a01:4f8::7".parse().unwrap(),
            true,
            &mut Deps {
                lookup: &lookup,
                fetcher: &mut f,
                term: &mut t,
            },
        );
        assert_eq!(r.blacklists, Blacklists::Ipv6);
        assert_eq!(*n.lock().unwrap(), 0);
        assert_eq!(f.urls[1], "https://ipwho.is/2a01:4f8::7");
    }
}
