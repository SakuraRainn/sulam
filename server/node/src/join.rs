//! `sulam-node join`: register with the control server using a one-time
//! token (docs/design/protocol.md#join).
//!
//! Safe to run again: the node key and its certificate request are kept
//! until the join succeeds, so a repeat after a crash sends the same request
//! (which the control server answers with the same result); after a
//! successful join it only says so.

use sulam_core::protocol::{JoinRequest, JoinToken, format_fingerprint};

use crate::control::{self, CallError};
use crate::keys::{self, RealityKey};
use crate::paths::{self, Root};
use crate::settings::{self, ControlSettings, NodeSettings, Site};
use crate::{fsutil, info, tlsconf, util};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What the operator (or the installer) chooses at join.
#[derive(Debug, Clone)]
pub struct JoinArgs {
    pub host: String,
    pub name: String,
    pub reality_target: String,
    pub reality_server_name: String,
    pub vless_port: u16,
    pub hy2_port: u16,
    /// The one address VLESS, Hysteria and port 80 listen on (`--listen`),
    /// for a server whose shop has an address of its own
    /// (docs/design/node.md, "Shop and nodes on separate IPs"). `None`: all
    /// addresses. Tests use 127.0.0.1.
    pub listen: Option<String>,
    /// The node's own domain and site (docs/design/node.md, "Looking like
    /// an ordinary website"); `None` for a node without one.
    pub site: Option<Site>,
}

/// The site options of `join` and `configure`, as given on the command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SiteFlags {
    pub domain: Option<String>,
    pub folder: Option<String>,
    pub target: Option<String>,
    pub name: Option<String>,
    pub acme_directory: Option<String>,
    pub acme_agreed: bool,
}

impl SiteFlags {
    /// The flags this takes without a value.
    pub const SWITCHES: &[&str] = &["--acme-agreed"];

    /// The flags this takes with a value.
    pub const FLAGS: &[&str] = &[
        "--domain",
        "--site",
        "--site-target",
        "--site-name",
        "--acme-directory",
    ];

    /// Takes `flag` with its value; false if it is not a site flag.
    pub fn take(
        &mut self,
        flag: &str,
        value: impl FnOnce() -> Option<String>,
    ) -> Result<bool, String> {
        if Self::SWITCHES.contains(&flag) {
            self.acme_agreed = true;
            return Ok(true);
        }
        if !Self::FLAGS.contains(&flag) {
            return Ok(false);
        }
        let v = value()
            .filter(|v| !v.is_empty() && !v.starts_with("--"))
            .ok_or_else(|| format!("{flag} needs a value"))?;
        let slot = match flag {
            "--domain" => &mut self.domain,
            "--site" => &mut self.folder,
            "--site-target" => &mut self.target,
            "--site-name" => &mut self.name,
            _ => &mut self.acme_directory,
        };
        *slot = Some(v);
        Ok(true)
    }

    /// The node's site; `None` without `--domain`.
    pub fn site(self) -> Result<Option<Site>, String> {
        let Some(domain) = self.domain else {
            if self != SiteFlags::default() {
                return Err("the site options need --domain".into());
            }
            return Ok(None);
        };
        if self.folder.is_some() && self.target.is_some() {
            return Err("give --site or --site-target, not both".into());
        }
        if let Some(t) = &self.target {
            let addr: std::net::SocketAddr = t
                .parse()
                .map_err(|_| format!("--site-target {t}: not a host:port address"))?;
            if !addr.ip().is_loopback() || addr.port() == 0 {
                return Err(format!(
                    "--site-target {t}: must be a loopback address with a port"
                ));
            }
        }
        if let Some(f) = &self.folder
            && !f.starts_with('/')
        {
            return Err(format!("--site {f}: must be an absolute path"));
        }
        let directory = self
            .acme_directory
            .unwrap_or_else(|| settings::LETS_ENCRYPT.into());
        if !directory.starts_with("https://") {
            return Err("--acme-directory must be an https:// URL".into());
        }
        Ok(Some(Site {
            domain: domain.trim().trim_end_matches('.').to_ascii_lowercase(),
            folder: self.folder,
            target: self.target,
            name: self.name,
            port: settings::DEFAULT_SITE_PORT,
            http_port: settings::DEFAULT_HTTP_PORT,
            acme_directory: directory,
            acme_terms_agreed: self.acme_agreed,
        }))
    }
}

/// `--listen ADDR`: an IP address, written the way the proxies' configs
/// take it.
pub fn listen_arg(v: &str) -> Result<String, String> {
    let ip: std::net::IpAddr = v
        .parse()
        .map_err(|_| format!("--listen {v}: not an IP address"))?;
    if ip.is_unspecified() || ip.is_multicast() {
        return Err(format!("--listen {v}: give one address of this server"));
    }
    Ok(ip.to_string())
}

/// `sulam-node configure`: sets the public host, the listen address and the
/// site in `node.toml` of a node that has joined, so a changed `sulam.toml`
/// reaches it. `listen` and `site` replace what was there (`None` clears
/// it). Keys, ports and the Reality short ID stay. Returns true if anything
/// changed; sulam-node reads `node.toml` when it starts.
pub fn configure(
    root: &Root,
    host: &str,
    listen: Option<String>,
    site: Option<Site>,
) -> Result<bool, String> {
    let mut s = settings::load_node(root)?
        .ok_or("node.toml is missing; this node has not joined yet (`sulam-node join`)")?;
    let before = s.clone();
    if !host.is_empty() {
        if !sulam_core::protocol::is_host(host) {
            return Err("--host is not a DNS name or an IP address".into());
        }
        // The control server keeps the host the node joined with: a new
        // one is shown in its console and needs the node added again.
        s.host = host.to_owned();
    }
    s.listen = listen;
    s.site = site;
    if s == before {
        return Ok(false);
    }
    settings::save_node(root, &s)?;
    Ok(true)
}

/// Proposed default Reality target (needs the user's decision).
pub const DEFAULT_REALITY_TARGET: &str = "www.microsoft.com:443";
pub const DEFAULT_REALITY_SERVER_NAME: &str = "www.microsoft.com";

#[derive(Debug, PartialEq, Eq)]
pub enum Joined {
    New { node_id: String },
    Already { node_id: String },
}

pub async fn join(root: &Root, token: &str, args: &JoinArgs) -> Result<Joined, String> {
    if let Some(c) = settings::load_control(root)?
        && root.path(paths::NODE_CRT).exists()
    {
        return Ok(Joined::Already { node_id: c.node_id });
    }
    let token = JoinToken::decode(token.trim()).map_err(|e| e.to_string())?;
    fsutil::ensure_private_dir(&root.path(paths::ETC_NODE))
        .map_err(|e| format!("cannot make {}: {e}", paths::ETC_NODE))?;

    let node = ensure_node_settings(root, args)?;
    let reality = ensure_reality_key(root)?;
    let hy2_pin = ensure_hy2_cert(root, &node.host)?;
    let (key_pem, csr) = ensure_key_and_csr(root)?;

    let req = JoinRequest {
        secret: token.secret.clone(),
        csr,
        name: node.name.clone(),
        version: VERSION.to_owned(),
        endpoints: node.endpoints(&reality.public, &hy2_pin),
    };
    // The control server refuses these too; saying it here names the field.
    req.endpoints
        .check()
        .map_err(|e| format!("{e}: check --host and the Reality settings"))?;
    let tls = tlsconf::join_config(token.ca_fingerprint)?;
    let resp = control::join(&token.addr, tls, &req)
        .await
        .map_err(|e| match e {
            CallError::Refused { status, code } => {
                format!("the control server refused the join token ({status} {code})")
            }
            other => other.to_string(),
        })?;

    // The CA must be the one the token named.
    let ca_fps = keys::pem_fingerprints(&resp.ca_cert);
    if ca_fps.first() != Some(&token.ca_fingerprint) {
        return Err("the CA certificate in the answer does not match the join token".into());
    }
    check_node_cert(&resp.cert, &resp.node_id, &key_pem)?;
    // The new certificate works with the key and the CA before anything is kept.
    tlsconf::mtls_config(&resp.ca_cert, &resp.cert, &key_pem)?;

    let write = |abs: &str, text: &str| {
        fsutil::write_private(&root.path(abs), text.as_bytes())
            .map_err(|e| format!("cannot write {abs}: {e}"))
    };
    write(paths::CA_CRT, &resp.ca_cert)?;
    settings::save_control(
        root,
        &ControlSettings {
            addr: token.addr.clone(),
            ca_fingerprint: format_fingerprint(&token.ca_fingerprint),
            node_id: resp.node_id.clone(),
        },
    )?;
    // The certificate last: its presence marks the join as done.
    write(paths::NODE_CRT, &resp.cert)?;
    fsutil::remove(&root.path(paths::JOIN_CSR)).map_err(|e| e.to_string())?;
    info!("joined the control server as node {}", resp.node_id);
    Ok(Joined::New {
        node_id: resp.node_id,
    })
}

/// The certificate names the node only by `urn:sulam:node:<node_id>`, and
/// is for our key.
pub fn check_node_cert(cert_pem: &str, node_id: &str, key_pem: &str) -> Result<(), String> {
    let info = keys::cert_info(cert_pem).map_err(|e| format!("node certificate: {e}"))?;
    let want = format!("urn:sulam:node:{node_id}");
    if info.uri_sans != [want] {
        return Err("the node certificate does not name this node".into());
    }
    let key = keys::load_key(key_pem)?;
    let (_, cert) = x509_parser::parse_x509_certificate(&info.der)
        .map_err(|_| "node certificate is not valid".to_string())?;
    let cert_pk: &[u8] = &cert.tbs_certificate.subject_pki.subject_public_key.data;
    if cert_pk != rcgen::PublicKeyData::der_bytes(&key) {
        return Err("the node certificate is not for this node's key".into());
    }
    Ok(())
}

fn ensure_node_settings(root: &Root, a: &JoinArgs) -> Result<NodeSettings, String> {
    if let Some(s) = settings::load_node(root)? {
        return Ok(s);
    }
    if a.host.is_empty() {
        return Err("--host is needed: the node's public host name or address".into());
    }
    // Checked before anything is saved: the control server refuses
    // endpoints that are not well formed (docs/design/protocol.md#messages).
    if !sulam_core::protocol::is_host(&a.host) {
        return Err("--host is not a DNS name or an IP address".into());
    }
    let s = NodeSettings {
        name: a.name.clone(),
        host: a.host.clone(),
        vless_port: a.vless_port,
        hy2_port: a.hy2_port,
        reality_target: a.reality_target.clone(),
        reality_server_name: a.reality_server_name.clone(),
        reality_short_id: keys::new_short_id(),
        hysteria_stats_port: settings::DEFAULT_HYSTERIA_STATS_PORT,
        auth_port: settings::DEFAULT_AUTH_PORT,
        offline_limit_days: settings::DEFAULT_OFFLINE_LIMIT_DAYS,
        listen: a.listen.clone(),
        site: a.site.clone(),
    };
    settings::save_node(root, &s)?;
    Ok(s)
}

pub fn load_reality_key(root: &Root) -> Result<Option<RealityKey>, String> {
    match fsutil::read_opt(&root.path(paths::REALITY_KEY))
        .map_err(|e| format!("cannot read reality.key: {e}"))?
    {
        Some(text) => RealityKey::from_private(&text).map(Some),
        None => Ok(None),
    }
}

fn ensure_reality_key(root: &Root) -> Result<RealityKey, String> {
    if let Some(k) = load_reality_key(root)? {
        return Ok(k);
    }
    let k = RealityKey::generate()?;
    fsutil::write_private(&root.path(paths::REALITY_KEY), k.private.as_bytes())
        .map_err(|e| format!("cannot write reality.key: {e}"))?;
    Ok(k)
}

/// SHA-256 (lowercase hex) of Hysteria's certificate in `hy2.crt`, the pin
/// clients check.
pub fn hy2_pin(root: &Root) -> Result<String, String> {
    let pem = fsutil::read_opt(&root.path(paths::HY2_CRT))
        .map_err(|e| format!("cannot read hy2.crt: {e}"))?
        .ok_or("hy2.crt is missing")?;
    Ok(keys::cert_info(&pem)
        .map_err(|e| format!("hy2.crt: {e}"))?
        .sha256_hex())
}

/// Makes Hysteria's certificate once; returns its pin.
fn ensure_hy2_cert(root: &Root, host: &str) -> Result<String, String> {
    if !(root.path(paths::HY2_CRT).exists() && root.path(paths::HY2_KEY).exists()) {
        let (cert, key) = keys::hy2_cert(host, util::now_unix())?;
        fsutil::write_private(&root.path(paths::HY2_KEY), key.as_bytes())
            .map_err(|e| format!("cannot write hy2.key: {e}"))?;
        fsutil::write_private(&root.path(paths::HY2_CRT), cert.as_bytes())
            .map_err(|e| format!("cannot write hy2.crt: {e}"))?;
    }
    hy2_pin(root)
}

/// The node key and the request for it, made once and kept until the join
/// is done.
fn ensure_key_and_csr(root: &Root) -> Result<(String, String), String> {
    let key_path = root.path(paths::NODE_KEY);
    let csr_path = root.path(paths::JOIN_CSR);
    let key = fsutil::read_opt(&key_path).map_err(|e| format!("cannot read node.key: {e}"))?;
    let csr = fsutil::read_opt(&csr_path).map_err(|e| format!("cannot read join.csr: {e}"))?;
    if let (Some(k), Some(c)) = (&key, &csr) {
        return Ok((k.clone(), c.clone()));
    }
    let kp = keys::new_node_key()?;
    let key_pem = kp.serialize_pem();
    let csr = keys::csr_pem(&kp)?;
    fsutil::write_private(&key_path, key_pem.as_bytes())
        .map_err(|e| format!("cannot write node.key: {e}"))?;
    fsutil::write_private(&csr_path, csr.as_bytes())
        .map_err(|e| format!("cannot write join.csr: {e}"))?;
    Ok((key_pem, csr))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Site>, String> {
        let mut f = SiteFlags::default();
        let mut it = args.iter().map(|s| s.to_string());
        while let Some(a) = it.next() {
            if !f.take(&a, || it.next())? {
                return Err(format!("not a site flag: {a}"));
            }
        }
        f.site()
    }

    #[test]
    fn site_flags() {
        assert_eq!(parse(&[]).unwrap(), None);
        let s = parse(&[
            "--domain",
            "N1.Example.org.",
            "--site",
            "/srv/www",
            "--acme-agreed",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(s.domain, "n1.example.org");
        assert_eq!(s.folder.as_deref(), Some("/srv/www"));
        assert!(s.acme_terms_agreed);
        assert_eq!(s.acme_directory, settings::LETS_ENCRYPT);
        assert_eq!(s.port, settings::DEFAULT_SITE_PORT);
        let t = parse(&["--domain", "n.example", "--site-target", "[::1]:8444"])
            .unwrap()
            .unwrap();
        assert_eq!(t.target.as_deref(), Some("[::1]:8444"));
        assert!(!t.acme_terms_agreed);
        for bad in [
            &["--site", "/srv"][..],
            &[
                "--domain",
                "n.example",
                "--site",
                "/a",
                "--site-target",
                "127.0.0.1:1",
            ],
            &["--domain", "n.example", "--site-target", "203.0.113.1:443"],
            &["--domain", "n.example", "--site-target", "127.0.0.1:0"],
            &["--domain", "n.example", "--site", "relative"],
            &["--domain", "n.example", "--acme-directory", "http://x/dir"],
            &["--domain"],
            &["--domain", "--site"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn listen_takes_one_ip_address() {
        assert_eq!(listen_arg("203.0.113.9").unwrap(), "203.0.113.9");
        assert_eq!(listen_arg("2001:DB8::9").unwrap(), "2001:db8::9");
        for bad in [
            "0.0.0.0",
            "::",
            "node.example",
            "203.0.113.9:443",
            "",
            "224.0.0.1",
        ] {
            assert!(listen_arg(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn configure_sets_host_and_site_and_says_when_nothing_changed() {
        let root = crate::testutil::temp_root("configure");
        assert!(configure(&root, "h", None, None).is_err());
        settings::save_node(&root, &settings::tests::sample()).unwrap();
        let before = settings::load_node(&root).unwrap().unwrap();
        let site = settings::tests::site_sample().site;
        assert!(configure(&root, "n1.example.org", None, site.clone()).unwrap());
        assert!(!configure(&root, "n1.example.org", None, site.clone()).unwrap());
        let after = settings::load_node(&root).unwrap().unwrap();
        assert_eq!(after.host, "n1.example.org");
        assert_eq!(after.site, site);
        assert_eq!(after.listen, None);
        // A listen address is set, then cleared.
        let ip = Some("203.0.113.9".to_string());
        assert!(configure(&root, "n1.example.org", ip.clone(), site.clone()).unwrap());
        assert!(!configure(&root, "n1.example.org", ip.clone(), site.clone()).unwrap());
        assert_eq!(settings::load_node(&root).unwrap().unwrap().listen, ip);
        assert!(configure(&root, "n1.example.org", None, site.clone()).unwrap());
        assert_eq!(settings::load_node(&root).unwrap().unwrap().listen, None);
        // A host that would break a subscription link is refused, and nothing changes.
        for bad in ["n1.example.org?x#y", "n1.example.org:443", "a b"] {
            assert!(configure(&root, bad, None, site.clone()).is_err(), "{bad}");
        }
        assert_eq!(
            settings::load_node(&root).unwrap().unwrap().host,
            "n1.example.org"
        );
        // Keys and the Reality short ID stay.
        assert_eq!(after.reality_short_id, before.reality_short_id);
        assert_eq!(after.vless_port, before.vless_port);
        let _ = std::fs::remove_dir_all(root.path("/"));
    }
}
