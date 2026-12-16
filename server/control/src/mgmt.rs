//! The management API nodes call (docs/design/protocol.md): `/v1/join`
//! without a client certificate, then `/v1/renew`, `/v1/state` and
//! `/v1/report` over mutual TLS.
//!
//! The node is known only by its certificate's `urn:sulam:node:<id>`; the
//! node table is checked on every request, so a removed node gets
//! `403 {"error":"node_removed"}` at once. Request bodies are never logged.

use std::sync::Arc;
use std::time::Duration;

use sulam_core::protocol::{
    ERROR_NODE_REMOVED, JoinRequest, JoinResponse, JoinToken, PATH_JOIN, PATH_RENEW, PATH_REPORT,
    PATH_STATE, RenewRequest, RenewResponse, Report, StateResponse,
};

use crate::app::App;
use crate::config::LONG_POLL_SECS;
use crate::http::{Req, Resp};
use crate::pki;
use crate::store::NodeRec;
use crate::util;

/// Largest management request body (a report with many credentials).
pub const BODY_LIMIT: usize = 8 * 1024 * 1024;

pub async fn handle(app: Arc<App>, peer: Option<Vec<u8>>, req: Req) -> Resp {
    match (req.method.as_str(), req.path.as_str()) {
        ("POST", p) if p == PATH_JOIN => join(&app, &req.body).await,
        (m, p) if [PATH_RENEW, PATH_STATE, PATH_REPORT].contains(&p) => {
            let node = match authorize(&app, peer.as_deref()).await {
                Ok(n) => n,
                Err(r) => return r,
            };
            match (m, p) {
                ("POST", p) if p == PATH_RENEW => renew(&app, &node, &req.body).await,
                ("GET", p) if p == PATH_STATE => {
                    let since = req
                        .q("since")
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    state(&app, &node, since, Duration::from_secs(LONG_POLL_SECS)).await
                }
                ("POST", p) if p == PATH_REPORT => report(&app, &node, &req.body).await,
                _ => Resp::error(405, "method_not_allowed"),
            }
        }
        _ => Resp::error(404, "not_found"),
    }
}

/// The node behind a client certificate, or the error answer.
pub async fn authorize(app: &App, peer: Option<&[u8]>) -> Result<String, Resp> {
    let Some(der) = peer else {
        return Err(Resp::error(401, "client_certificate_required"));
    };
    let Some(id) = pki::node_id_of_cert(der) else {
        return Err(Resp::error(401, "bad_certificate"));
    };
    match app.read(|d| d.nodes.get(&id).map(|n| n.removed)).await {
        None => Err(Resp::error(403, "unknown_node")),
        Some(true) => Err(Resp::error(403, ERROR_NODE_REMOVED)),
        Some(false) => Ok(id),
    }
}

/// Issues a join token (`sulam node add`). Returns the token text.
pub async fn issue_token(app: &App, name: &str) -> Result<String, String> {
    issue_marked_token(app, name, false, None).await
}

/// Issues a join token whose node gets the trial mark and region
/// (`node add --trial --region`, docs/design/control.md#trial-nodes).
/// `region` is checked already (`store::clean_region`).
pub async fn issue_marked_token(
    app: &App,
    name: &str,
    trial: bool,
    region: Option<String>,
) -> Result<String, String> {
    let now = app.now();
    let name = clean_name(name);
    let secret = app
        .write(|d| d.issue_token(&name, trial, region, now))
        .await?;
    let t = JoinToken::new(app.cfg.mgmt_addr.clone(), app.pki.ca_fingerprint(), &secret)
        .map_err(|e| e.to_string())?;
    crate::log::line("join token issued");
    Ok(t.encode())
}

fn clean_name(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect::<String>()
        .trim()
        .to_string()
}

enum TokenCheck {
    Fresh,
    Repeat(JoinResponse),
}

async fn join(app: &App, body: &[u8]) -> Resp {
    let Ok(r) = serde_json::from_slice::<JoinRequest>(body) else {
        return Resp::error(400, "bad_request");
    };
    let Some(secret) = util::b64url_decode(r.secret.expose()).filter(|s| s.len() == 32) else {
        return Resp::error(401, "bad_token");
    };
    let hash = util::sha256_hex(&secret);
    let csr_hash = util::sha256_hex(r.csr.trim().as_bytes());
    let now = app.now();
    let ca_cert = app.pki.ca_cert_pem.clone();

    let check = |d: &crate::store::Data| -> Result<TokenCheck, Resp> {
        let t = d
            .tokens
            .iter()
            .find(|t| util::ct_eq(t.secret_sha256.as_bytes(), hash.as_bytes()))
            .ok_or_else(|| Resp::error(401, "bad_token"))?;
        if t.revoked {
            return Err(Resp::error(401, "bad_token"));
        }
        if t.used {
            // A repeat after a crash, with the same CSR, gets the same answer.
            return match (&t.csr_sha256, &t.node_id, &t.cert_pem) {
                (Some(c), Some(id), Some(cert)) if *c == csr_hash => {
                    Ok(TokenCheck::Repeat(JoinResponse {
                        node_id: id.clone(),
                        cert: cert.clone(),
                        ca_cert: ca_cert.clone(),
                    }))
                }
                _ => Err(Resp::error(401, "token_used")),
            };
        }
        if t.expires_at <= now {
            return Err(Resp::error(401, "token_expired"));
        }
        Ok(TokenCheck::Fresh)
    };

    match app.read(|d| check(d)).await {
        Err(r) => return r,
        Ok(TokenCheck::Repeat(j)) => return Resp::json(200, &j),
        Ok(TokenCheck::Fresh) => {}
    }
    let node_id = util::uuid_v4();
    let signed = match app.pki.sign_node_csr(&r.csr, &node_id, now) {
        Ok(s) => s,
        Err(_) => return Resp::error(400, "bad_csr"),
    };
    let name = clean_name(&r.name);
    let out = app
        .write(|d| -> Result<JoinResponse, Resp> {
            // Checked again under the write lock: two joins with one token race here.
            match check(d)? {
                TokenCheck::Repeat(j) => return Ok(j),
                TokenCheck::Fresh => {}
            }
            let t = d
                .tokens
                .iter_mut()
                .find(|t| t.secret_sha256 == hash)
                .expect("found by check");
            t.used = true;
            t.node_id = Some(node_id.clone());
            t.csr_sha256 = Some(csr_hash.clone());
            t.cert_pem = Some(signed.cert_pem.clone());
            let label = if name.is_empty() {
                t.name.clone()
            } else {
                name.clone()
            };
            d.nodes.insert(
                node_id.clone(),
                NodeRec {
                    node_id: node_id.clone(),
                    name: label,
                    cert_fingerprint: signed.fingerprint.clone(),
                    cert_expires_at: signed.expires_at,
                    joined_at: now,
                    removed: false,
                    version: r.version.chars().take(64).collect(),
                    endpoints: r.endpoints.clone(),
                    health: None,
                    last_report_at: None,
                    cursor_epoch: None,
                    cursor_seq: 0,
                    applied_rev: 0,
                    refused_totals: 0,
                    trial: t.trial,
                    region: t.region.clone(),
                },
            );
            Ok(JoinResponse {
                node_id: node_id.clone(),
                cert: signed.cert_pem.clone(),
                ca_cert: ca_cert.clone(),
            })
        })
        .await;
    match out {
        Ok(Ok(j)) => {
            crate::log::line(&format!("node {} joined", j.node_id));
            Resp::json(200, &j)
        }
        Ok(Err(r)) => r,
        Err(_) => Resp::error(503, "store_unavailable"),
    }
}

async fn renew(app: &App, node: &str, body: &[u8]) -> Resp {
    let Ok(r) = serde_json::from_slice::<RenewRequest>(body) else {
        return Resp::error(400, "bad_request");
    };
    let now = app.now();
    let signed = match app.pki.sign_node_csr(&r.csr, node, now) {
        Ok(s) => s,
        Err(_) => return Resp::error(400, "bad_csr"),
    };
    let res = app
        .write(|d| {
            if let Some(n) = d.nodes.get_mut(node) {
                n.cert_fingerprint = signed.fingerprint.clone();
                n.cert_expires_at = signed.expires_at;
            }
        })
        .await;
    match res {
        Ok(()) => {
            crate::log::line(&format!("node {node} renewed its certificate"));
            Resp::json(
                200,
                &RenewResponse {
                    cert: signed.cert_pem,
                },
            )
        }
        Err(_) => Resp::error(503, "store_unavailable"),
    }
}

/// Long poll: answers when the state changed since `since`, or after `wait`.
pub async fn state(app: &App, node: &str, since: u64, wait: Duration) -> Resp {
    let deadline = tokio::time::Instant::now() + wait;
    let mut rx = app.rev_watch();
    // `since` tells what the node has applied.
    let _ = app
        .write(|d| {
            if since <= d.rev
                && let Some(n) = d.nodes.get_mut(node)
            {
                n.applied_rev = n.applied_rev.max(since);
            }
        })
        .await;
    loop {
        rx.borrow_and_update();
        let now = app.now();
        let (removed, answer) = app
            .read(|d| {
                (
                    d.nodes.get(node).is_none_or(|n| n.removed),
                    d.state_for(node, since, now),
                )
            })
            .await;
        if removed {
            return Resp::error(403, ERROR_NODE_REMOVED);
        }
        if let Some(s) = answer {
            return Resp::json(200, &s);
        }
        match tokio::time::timeout_at(deadline, rx.changed()).await {
            Ok(Ok(())) => continue,
            _ => break,
        }
    }
    let now = app.now();
    let rev = app.read(|d| d.rev).await;
    Resp::json(
        200,
        &StateResponse {
            rev,
            full: false,
            server_time: now,
            upsert: Vec::new(),
            remove: Vec::new(),
        },
    )
}

async fn report(app: &App, node: &str, body: &[u8]) -> Resp {
    let Ok(r) = serde_json::from_slice::<Report>(body) else {
        return Resp::error(400, "bad_request");
    };
    let now = app.now();
    match app.write(|d| d.apply_report(node, &r, now)).await {
        Ok(_) => Resp::json(200, &serde_json::json!({})),
        Err(_) => Resp::error(503, "store_unavailable"),
    }
}

/// `sulam node remove <node_id>`.
pub async fn remove_node(app: &App, node_id: &str) -> Result<bool, String> {
    let hit = app
        .write(|d| match d.nodes.get_mut(node_id) {
            Some(n) if !n.removed => {
                n.removed = true;
                true
            }
            _ => false,
        })
        .await?;
    if hit {
        crate::log::line(&format!("node {node_id} removed"));
    }
    Ok(hit)
}
