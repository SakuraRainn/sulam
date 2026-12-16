//! `control.toml` and `node.toml` in `/etc/sulam/node`.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use sulam_core::protocol::{Endpoints, Hy2Endpoint, VlessEndpoint};

use crate::fsutil;
use crate::paths::{self, Root};

/// Where the control server is and how to recognise it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlSettings {
    /// Management address, `<host>:<port>`, from the join token.
    pub addr: String,
    /// `sha256:<hex>` of the management CA certificate (DER), from the token.
    pub ca_fingerprint: String,
    /// The node's ID, chosen by the control server at join.
    pub node_id: String,
}

/// Port of Hysteria's traffic stats API on `127.0.0.1`.
pub const DEFAULT_HYSTERIA_STATS_PORT: u16 = 62790;
/// Port of sulam-node's Hysteria auth endpoint on `127.0.0.1`.
pub const DEFAULT_AUTH_PORT: u16 = 62791;
/// Port of the node's own site (HTTPS) on `127.0.0.1`: Reality's target and
/// Hysteria's masquerade (docs/design/node.md, "Looking like an ordinary
/// website"). Next to the two ports above.
pub const DEFAULT_SITE_PORT: u16 = 62792;
/// Public port of the plain HTTP server: ACME challenges and the redirect
/// to `https://`.
pub const DEFAULT_HTTP_PORT: u16 = 80;
/// Decision 3 of docs/design/protocol.md#decisions.
pub const DEFAULT_OFFLINE_LIMIT_DAYS: u32 = 7;

/// The node's own settings, written at join.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeSettings {
    /// Label shown in the console.
    pub name: String,
    /// The node's public host name or address, for subscription configs.
    pub host: String,
    #[serde(default = "default_443")]
    pub vless_port: u16,
    #[serde(default = "default_443")]
    pub hy2_port: u16,
    /// Reality's target: a real TLS 1.3 site, `<host>:<port>`, that probes
    /// without a valid client key are passed to.
    pub reality_target: String,
    /// The server name clients send in Reality's TLS hello (one the target serves).
    pub reality_server_name: String,
    /// Reality short ID, hex.
    pub reality_short_id: String,
    #[serde(default = "default_hysteria_stats_port")]
    pub hysteria_stats_port: u16,
    #[serde(default = "default_auth_port")]
    pub auth_port: u16,
    /// Days without reaching the control server after which every credential
    /// is turned off (docs/design/protocol.md#decisions, 3).
    #[serde(default = "default_offline_limit_days")]
    pub offline_limit_days: u32,
    /// The one address VLESS, Hysteria and port 80 bind to (`--listen`),
    /// when the shop has another address on the same server; all addresses
    /// when unset. Tests use `127.0.0.1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<String>,
    /// The node's own site (docs/design/node.md, "Looking like an ordinary
    /// website"). Absent in a node set up before it: Reality then imitates
    /// `reality_target` and Hysteria keeps its self-signed certificate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<Site>,
}

/// The node's own domain and the site it serves there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    /// The node's own domain. One Let's Encrypt certificate for it serves
    /// the local site and Hysteria; it is Reality's server name.
    pub domain: String,
    /// A folder of static files to serve. Neither this nor `target`: a
    /// plain placeholder page (the installer allows that on Sepolia only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The loopback `host:port` of the operator's own HTTPS server, instead
    /// of `folder`. sulam-node then serves no site and leaves port 80 to
    /// that server, which must serve [`crate::paths::ACME_CHALLENGE_DIR`]
    /// at `/.well-known/acme-challenge/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The site's name on the placeholder page; default the domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The local site's port on `127.0.0.1`.
    #[serde(default = "default_site_port")]
    pub port: u16,
    /// The public plain HTTP port (80; tests change it).
    #[serde(default = "default_http_port")]
    pub http_port: u16,
    /// The ACME directory URL (Let's Encrypt production by default).
    #[serde(default = "default_acme_directory")]
    pub acme_directory: String,
    /// The operator agreed to the ACME server's terms (Let's Encrypt's
    /// Subscriber Agreement) when the installer asked. Without it no
    /// certificate is requested and the proxies do not start.
    #[serde(default)]
    pub acme_terms_agreed: bool,
}

/// Let's Encrypt's production directory, the installer's default too.
pub const LETS_ENCRYPT: &str = "https://acme-v02.api.letsencrypt.org/directory";

fn default_site_port() -> u16 {
    DEFAULT_SITE_PORT
}
fn default_http_port() -> u16 {
    DEFAULT_HTTP_PORT
}
fn default_acme_directory() -> String {
    LETS_ENCRYPT.into()
}

impl Site {
    /// Where Reality and Hysteria pass probes: the operator's own server,
    /// or the local site.
    pub fn upstream(&self) -> String {
        match &self.target {
            Some(t) => t.clone(),
            None => format!("127.0.0.1:{}", self.port),
        }
    }

    /// True when sulam-node serves the site and port 80 itself.
    pub fn serves_itself(&self) -> bool {
        self.target.is_none()
    }

    /// The name the placeholder page shows.
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.domain)
    }
}

fn default_443() -> u16 {
    443
}
fn default_hysteria_stats_port() -> u16 {
    DEFAULT_HYSTERIA_STATS_PORT
}
fn default_auth_port() -> u16 {
    DEFAULT_AUTH_PORT
}
fn default_offline_limit_days() -> u32 {
    DEFAULT_OFFLINE_LIMIT_DAYS
}

impl NodeSettings {
    /// Reality's target: the node's own site when it has one.
    pub fn reality_target(&self) -> String {
        match &self.site {
            Some(site) => site.upstream(),
            None => self.reality_target.clone(),
        }
    }

    /// The server name clients send to Reality: the node's own domain when
    /// it has one.
    pub fn reality_server_name(&self) -> String {
        match &self.site {
            Some(site) => site.domain.clone(),
            None => self.reality_server_name.clone(),
        }
    }

    /// Hysteria's TLS server name: the node's domain; else the host when it
    /// is a DNS name, else none (the certificate then names the IP address).
    pub fn hy2_sni(&self) -> String {
        if let Some(site) = &self.site {
            return site.domain.clone();
        }
        if self.host.parse::<IpAddr>().is_ok() {
            String::new()
        } else {
            self.host.clone()
        }
    }

    /// What subscription configs need: the node's own host, never a buyer's
    /// (docs/design/protocol.md#messages). `hy2_pin_sha256` is the SHA-256 of
    /// Hysteria's self-signed certificate
    /// ([`crate::keys::CertInfo::sha256_hex`]). A node with its own site has
    /// a publicly trusted certificate and sends no pin, so clients check it
    /// normally. The flow is the one Xray is configured with
    /// ([`crate::xray::FLOW`]).
    pub fn endpoints(&self, reality_public_key: &str, hy2_pin_sha256: &str) -> Endpoints {
        let pin = if self.site.is_some() {
            String::new()
        } else {
            hy2_pin_sha256.to_owned()
        };
        Endpoints {
            vless: VlessEndpoint {
                host: self.host.clone(),
                port: self.vless_port,
                sni: self.reality_server_name(),
                reality_public_key: reality_public_key.to_owned(),
                short_id: self.reality_short_id.clone(),
                flow: crate::xray::FLOW.to_owned(),
            },
            hy2: Hy2Endpoint {
                host: self.host.clone(),
                port: self.hy2_port,
                sni: self.hy2_sni(),
                pin_sha256: pin,
            },
        }
    }

    pub fn offline_limit_secs(&self) -> i64 {
        i64::from(self.offline_limit_days) * 86_400
    }

    /// The source address of buyers' outgoing traffic: `listen`, when it
    /// names one address, so that traffic leaves from the node's address and
    /// not from the shop's (docs/design/node.md, "Shop and nodes on separate
    /// IPs"). `None` when `listen` is unset or unspecified: the kernel then
    /// picks the source, as on a server with one address. An IPv4-mapped
    /// IPv6 address is taken as the IPv4 address it holds.
    pub fn egress_address(&self) -> Option<IpAddr> {
        let ip = self.listen.as_deref()?.parse::<IpAddr>().ok()?;
        let ip = ip.to_canonical();
        (!ip.is_unspecified()).then_some(ip)
    }
}

fn load<T: for<'de> Deserialize<'de>>(root: &Root, abs: &str) -> Result<Option<T>, String> {
    let path = root.path(abs);
    match fsutil::read_opt(&path).map_err(|e| format!("cannot read {abs}: {e}"))? {
        None => Ok(None),
        Some(text) => toml::from_str(&text)
            .map(Some)
            .map_err(|e| format!("{abs} is not valid: {e}")),
    }
}

fn save<T: Serialize>(root: &Root, abs: &str, value: &T) -> Result<(), String> {
    let text = toml::to_string(value).map_err(|e| format!("cannot write {abs}: {e}"))?;
    fsutil::write_private(&root.path(abs), text.as_bytes())
        .map_err(|e| format!("cannot write {abs}: {e}"))
}

pub fn load_control(root: &Root) -> Result<Option<ControlSettings>, String> {
    load(root, paths::CONTROL_TOML)
}

pub fn save_control(root: &Root, s: &ControlSettings) -> Result<(), String> {
    save(root, paths::CONTROL_TOML, s)
}

pub fn load_node(root: &Root) -> Result<Option<NodeSettings>, String> {
    load(root, paths::NODE_TOML)
}

pub fn save_node(root: &Root, s: &NodeSettings) -> Result<(), String> {
    save(root, paths::NODE_TOML, s)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample() -> NodeSettings {
        NodeSettings {
            name: "n1".into(),
            host: "node.example.net".into(),
            vless_port: 443,
            hy2_port: 443,
            reality_target: "www.example.com:443".into(),
            reality_server_name: "www.example.com".into(),
            reality_short_id: "0123456789abcdef".into(),
            hysteria_stats_port: DEFAULT_HYSTERIA_STATS_PORT,
            auth_port: DEFAULT_AUTH_PORT,
            offline_limit_days: 7,
            listen: None,
            site: None,
        }
    }

    pub fn site_sample() -> NodeSettings {
        NodeSettings {
            site: Some(Site {
                domain: "n1.example.org".into(),
                folder: Some("/srv/site".into()),
                target: None,
                name: None,
                port: DEFAULT_SITE_PORT,
                http_port: DEFAULT_HTTP_PORT,
                acme_directory: LETS_ENCRYPT.into(),
                acme_terms_agreed: true,
            }),
            host: "n1.example.org".into(),
            ..sample()
        }
    }

    #[test]
    fn round_trips_and_fills_defaults() {
        let s = sample();
        let text = toml::to_string(&s).unwrap();
        assert_eq!(toml::from_str::<NodeSettings>(&text).unwrap(), s);
        let minimal = "name = \"n\"\nhost = \"203.0.113.1\"\nreality_target = \"a.example:443\"\n\
                       reality_server_name = \"a.example\"\nreality_short_id = \"ab\"\n";
        let m: NodeSettings = toml::from_str(minimal).unwrap();
        assert_eq!(m.vless_port, 443);
        assert_eq!(m.offline_limit_days, 7);
        assert_eq!(m.hy2_sni(), "");
        assert_eq!(s.hy2_sni(), "node.example.net");
    }

    #[test]
    fn egress_leaves_from_a_specific_listen_address_only() {
        let egress = |listen: Option<&str>| {
            NodeSettings {
                listen: listen.map(Into::into),
                ..sample()
            }
            .egress_address()
        };
        assert_eq!(egress(None), None);
        assert_eq!(egress(Some("0.0.0.0")), None);
        assert_eq!(egress(Some("::")), None);
        assert_eq!(
            egress(Some("198.51.100.7")),
            Some("198.51.100.7".parse().unwrap())
        );
        assert_eq!(
            egress(Some("2001:db8::9")),
            Some("2001:db8::9".parse().unwrap())
        );
        assert_eq!(
            egress(Some("::ffff:198.51.100.7")),
            Some("198.51.100.7".parse().unwrap())
        );
    }

    #[test]
    fn endpoints_hold_only_the_nodes_own_host() {
        let e = sample().endpoints("PUB", "ab12");
        assert_eq!(e.vless.host, "node.example.net");
        assert_eq!(e.vless.reality_public_key, "PUB");
        assert_eq!(e.hy2.sni, "node.example.net");
        assert_eq!(e.hy2.pin_sha256, "ab12");
        assert_eq!(e.vless.flow, crate::xray::FLOW);
        assert_eq!(e.vless.sni, "www.example.com");
    }

    #[test]
    fn a_node_with_its_own_site_names_its_domain_and_sends_no_pin() {
        let s = site_sample();
        let e = s.endpoints("PUB", "ab12");
        assert_eq!(e.vless.sni, "n1.example.org");
        assert_eq!(e.hy2.sni, "n1.example.org");
        assert_eq!(e.hy2.pin_sha256, "");
        assert_eq!(s.reality_target(), "127.0.0.1:62792");
        assert_eq!(s.reality_server_name(), "n1.example.org");
        let mut t = s.clone();
        t.site.as_mut().unwrap().target = Some("127.0.0.1:8444".into());
        assert_eq!(t.reality_target(), "127.0.0.1:8444");
        assert!(!t.site.as_ref().unwrap().serves_itself());
        // Round trip; a [site] without the optional keys gets the defaults.
        let text = toml::to_string(&s).unwrap();
        assert_eq!(toml::from_str::<NodeSettings>(&text).unwrap(), s);
        let minimal = "name = \"n\"\nhost = \"h\"\nreality_target = \"a:443\"\n\
                       reality_server_name = \"a\"\nreality_short_id = \"ab\"\n\
                       [site]\ndomain = \"n.example\"\n";
        let m: NodeSettings = toml::from_str(minimal).unwrap();
        let site = m.site.unwrap();
        assert_eq!((site.port, site.http_port), (62792, 80));
        assert_eq!(site.acme_directory, LETS_ENCRYPT);
        assert!(!site.acme_terms_agreed);
        assert_eq!(site.display_name(), "n.example");
    }
}
