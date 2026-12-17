//! Where sulam-node reads and writes (docs/design/protocol.md#join, "Files").
//!
//! Every path is an absolute system path joined onto a [`Root`]. On a server
//! the root is `/`. Tests set another directory, the same way the installer
//! does with `SULAM_ROOT` (server/installer/src/paths.rs).

use std::path::{Path, PathBuf};

/// Node key, certificate, pinned CA and settings. `0700`, owned by `sulam`.
pub const ETC_NODE: &str = "/etc/sulam/node";
pub const NODE_KEY: &str = "/etc/sulam/node/node.key";
pub const NODE_CRT: &str = "/etc/sulam/node/node.crt";
pub const CA_CRT: &str = "/etc/sulam/node/ca.crt";
/// Control address, CA fingerprint and `node_id`.
pub const CONTROL_TOML: &str = "/etc/sulam/node/control.toml";
/// The node's own settings: public host, ports, Reality target.
pub const NODE_TOML: &str = "/etc/sulam/node/node.toml";
/// The certificate request of a join in progress, kept so that a repeat
/// after a crash sends the same request (docs/design/protocol.md#join, step 7).
pub const JOIN_CSR: &str = "/etc/sulam/node/join.csr";
/// X25519 private key of Reality (base64url). Made once, at join.
pub const REALITY_KEY: &str = "/etc/sulam/node/reality.key";
/// Hysteria's self-signed certificate and key. Made once, at join.
pub const HY2_KEY: &str = "/etc/sulam/node/hy2.key";
pub const HY2_CRT: &str = "/etc/sulam/node/hy2.crt";

/// The Let's Encrypt certificate of the node's own domain, its key and the
/// ACME account (docs/design/node.md, "Looking like an ordinary website").
/// All `0600`: Hysteria, which reads them, runs as the same user.
pub const SITE_TLS_DIR: &str = "/etc/sulam/node/tls";
pub const SITE_CHAIN: &str = "/etc/sulam/node/tls/fullchain.pem";
pub const SITE_KEY: &str = "/etc/sulam/node/tls/key.pem";
pub const SITE_ACCOUNT: &str = "/etc/sulam/node/tls/acme-account.json";

/// HTTP-01 challenge files, one per token, shared by whoever needs port 80
/// while someone else holds it: the installer writes its own there when it
/// renews the dashboard's certificate while sulam-node holds port 80
/// (`--role all`), and sulam-node writes its own there when the operator's
/// web server holds port 80 (`[node] site_target`). `0755`, files `0644`:
/// a key authorization is no secret (the ACME server fetches it in plain
/// HTTP).
pub const ACME_CHALLENGE_DIR: &str = "/var/lib/sulam/acme-challenge";

/// The node's state directory (systemd `StateDirectory=sulam/node`).
pub const VAR_NODE: &str = "/var/lib/sulam/node";
pub const STATE: &str = "/var/lib/sulam/node/state.json";
pub const COUNTERS: &str = "/var/lib/sulam/node/counters.json";
/// Generated Xray and Hysteria configs (they hold credentials).
pub const RUN_DIR: &str = "/var/lib/sulam/node/run";
pub const XRAY_CONFIG: &str = "/var/lib/sulam/node/run/xray.json";
pub const HYSTERIA_CONFIG: &str = "/var/lib/sulam/node/run/hysteria.json";
/// Xray's gRPC API. A Unix socket in the 0700 run directory, so only the
/// node's user can reach it; there is no TCP listener.
pub const XRAY_API_SOCK: &str = "/var/lib/sulam/node/run/xray-api.sock";

/// The installed programs (server/installer/src/paths.rs, `BIN_DIR`).
pub const XRAY_BIN: &str = "/opt/sulam/bin/xray";
pub const HYSTERIA_BIN: &str = "/opt/sulam/bin/hysteria";

/// Xray's geo data, which the installer puts next to the programs (from
/// the pinned Xray zip, server/installer/src/download/mod.rs). Xray finds
/// them through `XRAY_LOCATION_ASSET`; Hysteria is given their paths
/// (docs/design/node.md, "Traffic to China").
pub const ASSET_DIR: &str = "/opt/sulam/bin";
pub const GEOIP_DAT: &str = "/opt/sulam/bin/geoip.dat";
pub const GEOSITE_DAT: &str = "/opt/sulam/bin/geosite.dat";

/// The environment variable that moves the root (for tests).
pub const ROOT_ENV: &str = "SULAM_ROOT";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root(PathBuf);

impl Root {
    pub fn system() -> Root {
        Root(PathBuf::from("/"))
    }

    pub fn at(dir: impl Into<PathBuf>) -> Root {
        Root(dir.into())
    }

    /// `SULAM_ROOT` if it is set and not empty, otherwise `/`.
    pub fn from_env() -> Root {
        match std::env::var_os(ROOT_ENV) {
            Some(dir) if !dir.is_empty() => Root::at(dir),
            _ => Root::system(),
        }
    }

    /// True when this is the real system (`/`).
    pub fn is_system(&self) -> bool {
        self.0 == Path::new("/")
    }

    /// `abs`, an absolute system path, under this root.
    pub fn path(&self, abs: &str) -> PathBuf {
        debug_assert!(abs.starts_with('/'), "{abs} is not absolute");
        self.0.join(abs.trim_start_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_under_the_root() {
        assert_eq!(Root::system().path(STATE), PathBuf::from(STATE));
        let r = Root::at("/tmp/x");
        assert_eq!(
            r.path(COUNTERS),
            PathBuf::from("/tmp/x/var/lib/sulam/node/counters.json")
        );
        assert!(!r.is_system());
    }
}
