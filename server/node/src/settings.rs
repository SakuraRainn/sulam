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

/// Port of Xray's gRPC API on `127.0.0.1`.
pub const DEFAULT_XRAY_API_PORT: u16 = 62789;
/// Port of Hysteria's traffic stats API on `127.0.0.1`.
pub const DEFAULT_HYSTERIA_STATS_PORT: u16 = 62790;
/// Port of sulam-node's Hysteria auth endpoint on `127.0.0.1`.
pub const DEFAULT_AUTH_PORT: u16 = 62791;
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
    #[serde(default = "default_xray_api_port")]
    pub xray_api_port: u16,
    #[serde(default = "default_hysteria_stats_port")]
    pub hysteria_stats_port: u16,
    #[serde(default = "default_auth_port")]
    pub auth_port: u16,
    /// Days without reaching the control server after which every credential
    /// is turned off (docs/design/protocol.md#decisions, 3).
    #[serde(default = "default_offline_limit_days")]
    pub offline_limit_days: u32,
    /// Address the proxies bind to; all addresses when unset. Tests use `127.0.0.1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<String>,
}

fn default_443() -> u16 {
    443
}
fn default_xray_api_port() -> u16 {
    DEFAULT_XRAY_API_PORT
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
    /// Hysteria's TLS server name: the host when it is a DNS name, else none
    /// (the certificate then names the IP address).
    pub fn hy2_sni(&self) -> String {
        if self.host.parse::<IpAddr>().is_ok() {
            String::new()
        } else {
            self.host.clone()
        }
    }

    /// What subscription configs need: the node's own host, never a buyer's
    /// (docs/design/protocol.md#messages). `hy2_pin_sha256` is the SHA-256 of
    /// Hysteria's certificate ([`crate::keys::CertInfo::sha256_hex`]); the
    /// flow is the one Xray is configured with ([`crate::xray::FLOW`]).
    pub fn endpoints(&self, reality_public_key: &str, hy2_pin_sha256: &str) -> Endpoints {
        Endpoints {
            vless: VlessEndpoint {
                host: self.host.clone(),
                port: self.vless_port,
                sni: self.reality_server_name.clone(),
                reality_public_key: reality_public_key.to_owned(),
                short_id: self.reality_short_id.clone(),
                flow: crate::xray::FLOW.to_owned(),
            },
            hy2: Hy2Endpoint {
                host: self.host.clone(),
                port: self.hy2_port,
                sni: self.hy2_sni(),
                pin_sha256: hy2_pin_sha256.to_owned(),
            },
        }
    }

    pub fn offline_limit_secs(&self) -> i64 {
        i64::from(self.offline_limit_days) * 86_400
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
            xray_api_port: DEFAULT_XRAY_API_PORT,
            hysteria_stats_port: DEFAULT_HYSTERIA_STATS_PORT,
            auth_port: DEFAULT_AUTH_PORT,
            offline_limit_days: 7,
            listen: None,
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
    fn endpoints_hold_only_the_nodes_own_host() {
        let e = sample().endpoints("PUB", "ab12");
        assert_eq!(e.vless.host, "node.example.net");
        assert_eq!(e.vless.reality_public_key, "PUB");
        assert_eq!(e.hy2.sni, "node.example.net");
        assert_eq!(e.hy2.pin_sha256, "ab12");
        assert_eq!(e.vless.flow, crate::xray::FLOW);
    }
}
