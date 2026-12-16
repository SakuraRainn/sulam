//! The node's own domain and site, `[node]` in sulam.toml
//! (docs/design/node.md, "Looking like an ordinary website").
//!
//! - **Domain.** Required on mainnet. On Sepolia the default is the sslip.io
//!   name of the server's public address, and only there is an sslip.io
//!   name accepted. On mainnet it must not be the shop's domain or a name
//!   under it: every Let's Encrypt certificate is public in Certificate
//!   Transparency logs. The installer warns when the two share a registered
//!   domain. It compares the last two labels only (no public suffix list,
//!   which would be a new dependency): so it also warns for two unrelated
//!   names under a two-label public suffix such as `co.uk`, but it never
//!   misses two names that do share one.
//! - **Site.** A folder of static files (`site`), or the loopback address
//!   of the operator's own HTTPS server (`site_target`), which then serves
//!   port 80 too. On mainnet one of the two is required. On Sepolia the node
//!   shows a plain placeholder page when neither is set.
//!   `site = "library"` (a mirror of GNU manuals) is not built yet: on
//!   Sepolia the placeholder is used and the installer says so; on mainnet
//!   it stops.
//!
//! The installer hands these to sulam-node as `sulam-node join` or
//! `sulam-node configure` options (step 10, [`NodeSite::args`]).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;

use sulam_core::Network;

use crate::config::{self, NAME_MAX};
use crate::tls::domain;

/// sulam-node's site port on 127.0.0.1 (server/node/src/settings.rs,
/// `DEFAULT_SITE_PORT`): Reality's target and Hysteria's masquerade.
pub const SITE_PORT: u16 = 62792;
/// `site = "library"`: the GNU manual mirror, built by another installer
/// module (not yet).
pub const LIBRARY: &str = "library";
/// Loopback ports a `site_target` may not use: sulam-node's and Hysteria's
/// own, and the control server's management port.
const RESERVED: &[u16] = &[62790, 62791, SITE_PORT, crate::service::MGMT_PORT];
/// Folders the node's service cannot see (its unit has `ProtectHome=yes`).
const HIDDEN: &[&str] = &["/home", "/root", "/run/user"];

/// What the node serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// The operator's folder (absolute path).
    Folder(String),
    /// The operator's own HTTPS server on loopback.
    Target(SocketAddr),
    /// The placeholder page (Sepolia only).
    Placeholder,
}

/// The node's site, checked for this install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeSite {
    pub domain: String,
    pub content: Content,
    pub name: Option<String>,
    /// Warnings and notes for the operator, one line each.
    pub notes: Vec<String>,
}

impl NodeSite {
    /// The site options of `sulam-node join` and `configure`.
    pub fn args(&self, acme_directory: &str, agreed: bool) -> Vec<String> {
        let mut v = vec!["--domain".to_string(), self.domain.clone()];
        match &self.content {
            Content::Folder(f) => v.extend(["--site".into(), f.clone()]),
            Content::Target(t) => v.extend(["--site-target".into(), t.to_string()]),
            Content::Placeholder => {}
        }
        if let Some(n) = &self.name {
            v.extend(["--site-name".into(), n.clone()]);
        }
        v.extend(["--acme-directory".into(), acme_directory.to_string()]);
        if agreed {
            v.push("--acme-agreed".into());
        }
        v
    }
}

fn local_site() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, SITE_PORT))
}

/// The loopback address the proxies must reach, for the firewall (step 2):
/// `site_target`, or the local site. [`check_static`] has checked it.
pub fn upstream(n: &config::Node) -> SocketAddr {
    n.site_target
        .as_deref()
        .and_then(|t| t.parse().ok())
        .unwrap_or_else(local_site)
}

/// The checks that need neither the network nor the shop's domain; run
/// when sulam.toml is read.
pub fn check_static(n: &config::Node) -> Result<(), String> {
    if let Some(d) = &n.domain {
        node_domain(d)?;
    }
    if n.site.is_some() && n.site_target.is_some() {
        return Err("[node] site and site_target are both set: keep one".into());
    }
    if let Some(t) = &n.site_target {
        target(t)?;
    }
    if let Some(s) = &n.site
        && s != LIBRARY
        && !s.starts_with('/')
    {
        return Err(format!(
            "node.site {s:?}: an absolute path to a folder, or \"{LIBRARY}\""
        ));
    }
    if let Some(name) = &n.site_name
        && (name.trim().is_empty()
            || name.chars().count() > NAME_MAX
            || name.chars().any(char::is_control))
    {
        return Err(format!(
            "node.site_name: one line of 1 to {NAME_MAX} characters, no control characters"
        ));
    }
    Ok(())
}

fn node_domain(d: &str) -> Result<String, String> {
    domain::check(d).map_err(|e| e.replacen("server.domain", "node.domain", 1))
}

fn target(t: &str) -> Result<SocketAddr, String> {
    let a: SocketAddr = t.parse().map_err(|_| {
        format!("node.site_target {t:?}: a loopback address and port, e.g. 127.0.0.1:8444")
    })?;
    if !a.ip().is_loopback() || a.port() == 0 {
        return Err(format!(
            "node.site_target {t:?}: must be a loopback address (127.0.0.1 or [::1]) with a port"
        ));
    }
    if RESERVED.contains(&a.port()) {
        return Err(format!(
            "node.site_target {t:?}: port {} is Sulam's own; use another",
            a.port()
        ));
    }
    Ok(a)
}

/// The last two labels of a DNS name: its registered domain when the
/// public suffix has one label (`.com`, `.org`), a public suffix when it
/// has two (`co.uk`). See the module docs.
pub fn last_two_labels(d: &str) -> String {
    let labels: Vec<&str> = d.trim_end_matches('.').split('.').collect();
    labels[labels.len().saturating_sub(2)..].join(".")
}

fn is_sslip(d: &str) -> bool {
    d == "sslip.io" || d.ends_with(".sslip.io")
}

/// The node's site for this install. `public_ip` gives the Sepolia default
/// domain; `shop` is the shop's domain (`--role all`), if any; `folder`
/// checks the operator's folder and answers a warning, if any.
pub fn plan(
    n: &config::Node,
    network: Network,
    shop: Option<&str>,
    public_ip: Option<IpAddr>,
    folder: impl Fn(&Path) -> Result<Option<String>, String>,
) -> Result<NodeSite, String> {
    check_static(n)?;
    let mainnet = network != Network::Sepolia;
    let mut notes = Vec::new();
    let domain = match (&n.domain, mainnet) {
        (Some(d), _) => node_domain(d)?,
        (None, true) => {
            return Err(format!(
                "[node] domain is needed on {}: the node's own domain, pointing at this \
                 server, not a name under the shop's domain (docs/design/node.md)",
                network.name()
            ));
        }
        (None, false) => match public_ip {
            Some(ip) => domain::sslip_name(ip),
            None => {
                return Err("no public address to name the node by; set [node] domain \
                            (or server.public_ip, behind 1:1 NAT)"
                    .into());
            }
        },
    };
    if mainnet && is_sslip(&domain) {
        return Err(format!(
            "node.domain {domain}: sslip.io names are for Sepolia only; give the node a \
             domain of its own"
        ));
    }
    if let Some(shop) = shop {
        let under = domain == shop || domain.ends_with(&format!(".{shop}"));
        if under && mainnet {
            return Err(format!(
                "node.domain {domain} is the shop's domain or a name under it. Every Let's \
                 Encrypt certificate is public in Certificate Transparency logs, so it would \
                 tie the node to the shop. Give the node an unrelated domain"
            ));
        }
        if under || last_two_labels(&domain) == last_two_labels(shop) {
            notes.push(format!(
                "warning: the node's domain ({domain}) and the shop's ({shop}) share a \
                 registered domain ({}). Certificate Transparency logs show both, which \
                 ties the node to the shop{}. (Only the last two labels are compared, so \
                 names under a suffix like co.uk may be flagged though unrelated.)",
                last_two_labels(&domain),
                if mainnet {
                    ""
                } else {
                    "; fine for a Sepolia test"
                }
            ));
        }
    }
    let content = match (&n.site, &n.site_target) {
        (_, Some(t)) => Content::Target(target(t)?),
        (Some(s), None) if s == LIBRARY => {
            if mainnet {
                return Err(format!(
                    "node.site = \"{LIBRARY}\": the library mirror is not available yet. On \
                     {} give a folder of your own (site = \"/srv/www\") or your web server \
                     (site_target)",
                    network.name()
                ));
            }
            notes.push(
                "note: the library mirror is not built yet; the node shows a plain \
                 placeholder page for now."
                    .into(),
            );
            Content::Placeholder
        }
        (Some(s), None) => {
            if HIDDEN
                .iter()
                .any(|h| s == h || s.starts_with(&format!("{h}/")))
            {
                return Err(format!(
                    "node.site {s}: sulam-node cannot see folders under {} (its service runs \
                     with ProtectHome=yes); move the site to /srv or /var/www",
                    HIDDEN.join(", ")
                ));
            }
            if let Some(w) = folder(Path::new(s))? {
                notes.push(w);
            }
            Content::Folder(s.clone())
        }
        (None, None) => {
            if mainnet {
                return Err(format!(
                    "[node] needs site (a folder of your own pages) or site_target (your own \
                     web server) on {}: a page shipped with Sulam would be the same on every \
                     node (docs/design/node.md)",
                    network.name()
                ));
            }
            notes.push(
                "note: no [node] site: the node shows a plain placeholder page (Sepolia only)."
                    .into(),
            );
            Content::Placeholder
        }
    };
    Ok(NodeSite {
        domain,
        content,
        name: n.site_name.clone(),
        notes,
    })
}

/// What step 2 can check before anything is set up: everything but the
/// shop's domain (step 3 picks it) and the Sepolia default name (step 10).
pub fn check_early(n: &config::Node, network: Network) -> Result<(), String> {
    // Only names the Sepolia default domain, which is not used here.
    let any_ip = Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)));
    plan(n, network, None, any_ip, check_folder).map(|_| ())
}

/// The check of the operator's folder on this server: it is a folder; a
/// warning if it has no `index.html`.
pub fn check_folder(p: &Path) -> Result<Option<String>, String> {
    let meta = std::fs::metadata(p)
        .map_err(|e| format!("node.site {}: cannot read it: {e}", p.display()))?;
    if !meta.is_dir() {
        return Err(format!("node.site {}: not a folder", p.display()));
    }
    Ok((!p.join("index.html").is_file()).then(|| {
        format!(
            "warning: {} has no index.html; the site's front page will be a 404. The \
             folder and its files must be readable by the sulam user.",
            p.display()
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(domain: Option<&str>, site: Option<&str>, target: Option<&str>) -> config::Node {
        config::Node {
            domain: domain.map(Into::into),
            site: site.map(Into::into),
            site_target: target.map(Into::into),
            site_name: None,
        }
    }

    fn ok_folder(_: &Path) -> Result<Option<String>, String> {
        Ok(None)
    }

    const IP: Option<IpAddr> = Some(IpAddr::V4(Ipv4Addr::new(45, 77, 10, 5)));

    #[test]
    fn sepolia_defaults_to_sslip_and_a_placeholder() {
        let p = plan(
            &node(None, None, None),
            Network::Sepolia,
            None,
            IP,
            ok_folder,
        )
        .unwrap();
        assert_eq!(p.domain, "45-77-10-5.sslip.io");
        assert_eq!(p.content, Content::Placeholder);
        assert_eq!(
            upstream(&node(None, None, None)),
            "127.0.0.1:62792".parse().unwrap()
        );
        assert!(p.notes[0].contains("placeholder"), "{:?}", p.notes);
        // No address to name it by.
        assert!(
            plan(
                &node(None, None, None),
                Network::Sepolia,
                None,
                None,
                ok_folder
            )
            .is_err()
        );
    }

    #[test]
    fn mainnet_needs_a_domain_of_its_own_and_a_site() {
        let m = Network::OpMainnet;
        let e = plan(&node(None, Some("/srv/www"), None), m, None, IP, ok_folder).unwrap_err();
        assert!(e.contains("[node] domain is needed"), "{e}");
        let e = plan(
            &node(Some("notes.example.net"), None, None),
            m,
            None,
            IP,
            ok_folder,
        )
        .unwrap_err();
        assert!(e.contains("needs site") && e.contains("site_target"), "{e}");
        let e = plan(
            &node(Some("1-2-3-4.sslip.io"), Some("/srv/www"), None),
            m,
            None,
            IP,
            ok_folder,
        )
        .unwrap_err();
        assert!(e.contains("Sepolia only"), "{e}");
        let p = plan(
            &node(Some("Notes.Example.net"), Some("/srv/www"), None),
            m,
            Some("shop.example.com"),
            IP,
            ok_folder,
        )
        .unwrap();
        assert_eq!(p.domain, "notes.example.net");
        assert_eq!(p.content, Content::Folder("/srv/www".into()));
        assert!(p.notes.is_empty(), "{:?}", p.notes);
        let p = plan(
            &node(Some("notes.example.net"), None, Some("127.0.0.1:8444")),
            m,
            None,
            IP,
            ok_folder,
        )
        .unwrap();
        assert_eq!(
            p.content,
            Content::Target("127.0.0.1:8444".parse().unwrap())
        );
        assert_eq!(
            upstream(&node(None, None, Some("127.0.0.1:8444"))),
            "127.0.0.1:8444".parse().unwrap()
        );
    }

    #[test]
    fn the_node_is_not_under_the_shop_and_a_shared_registered_domain_warns() {
        let shop = Some("shop.example.com");
        let n = |d: &str| node(Some(d), Some("/srv/www"), None);
        for under in ["shop.example.com", "node1.shop.example.com"] {
            let e = plan(&n(under), Network::OpMainnet, shop, IP, ok_folder).unwrap_err();
            assert!(e.contains("Certificate Transparency"), "{e}");
            // Allowed on Sepolia, with a warning.
            let p = plan(&n(under), Network::Sepolia, shop, IP, ok_folder).unwrap();
            assert!(p.notes[0].starts_with("warning:"), "{:?}", p.notes);
        }
        let p = plan(
            &n("notes.example.com"),
            Network::OpMainnet,
            shop,
            IP,
            ok_folder,
        )
        .unwrap();
        assert!(p.notes[0].contains("share a registered domain (example.com)"));
        assert!(p.notes[0].contains("last two labels"));
        // The limitation: two unrelated names under co.uk are flagged too.
        let p = plan(
            &n("notes.other.co.uk"),
            Network::OpMainnet,
            Some("shop.example.co.uk"),
            IP,
            ok_folder,
        )
        .unwrap();
        assert!(p.notes[0].contains("(co.uk)"), "{:?}", p.notes);
        assert_eq!(last_two_labels("a.b.example.org."), "example.org");
        assert_eq!(last_two_labels("localhost"), "localhost");
        // On Sepolia two sslip.io names share sslip.io.
        let p = plan(
            &node(None, None, None),
            Network::Sepolia,
            Some("45-77-10-5.sslip.io"),
            IP,
            ok_folder,
        )
        .unwrap();
        assert!(
            p.notes.iter().any(|n| n.contains("Sepolia test")),
            "{:?}",
            p.notes
        );
    }

    #[test]
    fn the_library_is_not_available_yet() {
        let n = node(Some("notes.example.net"), Some("library"), None);
        let e = plan(&n, Network::EthereumMainnet, None, IP, ok_folder).unwrap_err();
        assert!(e.contains("not available yet"), "{e}");
        let p = plan(&n, Network::Sepolia, None, IP, ok_folder).unwrap();
        assert_eq!(p.content, Content::Placeholder);
        assert_eq!(p.notes.len(), 1);
        assert!(p.notes[0].contains("library mirror is not built yet"));
    }

    #[test]
    fn static_checks() {
        let bad = [
            node(Some("not a domain"), None, None),
            node(None, Some("/srv"), Some("127.0.0.1:8444")),
            node(None, None, Some("203.0.113.5:443")),
            node(None, None, Some("127.0.0.1:0")),
            node(None, None, Some("127.0.0.1:62792")),
            node(None, None, Some("127.0.0.1:9443")),
            node(None, None, Some("localhost:8444")),
            node(None, Some("srv/www"), None),
        ];
        for n in bad {
            assert!(check_static(&n).is_err(), "{n:?}");
        }
        let mut n = node(None, None, Some("[::1]:8444"));
        check_static(&n).unwrap();
        assert_eq!(upstream(&n), "[::1]:8444".parse().unwrap());
        n.site_name = Some("two\nlines".into());
        assert!(check_static(&n).is_err());
        assert_eq!(upstream(&config::Node::default()), local_site());
        let e = check_static(&node(Some("bad_domain!"), None, None)).unwrap_err();
        assert!(e.starts_with("node.domain"), "{e}");
    }

    #[test]
    fn folders_the_service_cannot_see_are_refused() {
        for f in ["/home/me/site", "/root/www", "/run/user/1000/x"] {
            let e = plan(
                &node(Some("n.example.net"), Some(f), None),
                Network::Sepolia,
                None,
                IP,
                ok_folder,
            )
            .unwrap_err();
            assert!(e.contains("ProtectHome"), "{e}");
        }
        let t = std::env::temp_dir().join(format!("sulam-nodesite-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        assert!(check_folder(&t).unwrap().unwrap().contains("no index.html"));
        std::fs::write(t.join("index.html"), "x").unwrap();
        assert_eq!(check_folder(&t).unwrap(), None);
        assert!(check_folder(&t.join("index.html")).is_err());
        assert!(check_folder(&t.join("missing")).is_err());
        std::fs::remove_dir_all(t).unwrap();
    }

    #[test]
    fn node_args() {
        let p = plan(
            &config::Node {
                site_name: Some("Field Notes".into()),
                ..node(Some("n.example.net"), Some("/srv/www"), None)
            },
            Network::Sepolia,
            None,
            IP,
            ok_folder,
        )
        .unwrap();
        assert_eq!(
            p.args("https://acme.test/dir", true),
            [
                "--domain",
                "n.example.net",
                "--site",
                "/srv/www",
                "--site-name",
                "Field Notes",
                "--acme-directory",
                "https://acme.test/dir",
                "--acme-agreed"
            ]
        );
        let p = plan(
            &node(Some("n.example.net"), None, Some("127.0.0.1:8444")),
            Network::Sepolia,
            None,
            IP,
            ok_folder,
        )
        .unwrap();
        assert_eq!(
            p.args("https://acme.test/dir", false),
            [
                "--domain",
                "n.example.net",
                "--site-target",
                "127.0.0.1:8444",
                "--acme-directory",
                "https://acme.test/dir"
            ]
        );
    }

    #[test]
    fn the_site_port_is_sulam_nodes_default() {
        let node = include_str!("../../node/src/settings.rs");
        assert!(node.contains(&format!("DEFAULT_SITE_PORT: u16 = {SITE_PORT};")));
    }
}
