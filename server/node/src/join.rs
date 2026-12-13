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
use crate::settings::{self, ControlSettings, NodeSettings};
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
    /// Only tests set this (proxies on loopback).
    pub listen: Option<String>,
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
    let s = NodeSettings {
        name: a.name.clone(),
        host: a.host.clone(),
        vless_port: a.vless_port,
        hy2_port: a.hy2_port,
        reality_target: a.reality_target.clone(),
        reality_server_name: a.reality_server_name.clone(),
        reality_short_id: keys::new_short_id(),
        xray_api_port: settings::DEFAULT_XRAY_API_PORT,
        hysteria_stats_port: settings::DEFAULT_HYSTERIA_STATS_PORT,
        auth_port: settings::DEFAULT_AUTH_PORT,
        offline_limit_days: settings::DEFAULT_OFFLINE_LIMIT_DAYS,
        listen: a.listen.clone(),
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
