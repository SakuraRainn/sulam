//! The management API nodes call (docs/design/protocol.md): `/v1/join`
//! without a client certificate, then `/v1/renew`, `/v1/state` and
//! `/v1/report` over mutual TLS.
//!
//! The node is known only by its certificate's `urn:sulam:node:<id>`; the
//! node table is checked on every request, so a removed node gets
//! `403 {"error":"node_removed"}` at once. Request bodies are never logged.
//!
//! On mainnet a node may not share the shop's public address
//! (docs/design/node.md, "Shop and nodes on separate IPs"): a join whose
//! reported host is, or resolves to, an address of the shop is refused
//! with `403 {"error":"same_address_as_shop"}` and the token stays unused.
//! The shop's addresses are its web listener's, when it has one of its
//! own, and those its public URL's host resolves to. When either side
//! cannot be resolved, the join is refused with `503
//! {"error":"address_check_failed"}`, to be tried again. Sepolia allows a
//! shared address.
//!
//! The endpoints a node names go into buyers' subscription links, so they
//! are checked at join and on every report (`Endpoints::check`): malformed
//! ones get `400 {"error":"bad_endpoint_<field>"}`. The host is fixed at
//! join; a report naming another host keeps the old endpoints, and the
//! console shows the new host (changing it needs the operator: remove the
//! node and add it again). On mainnet every report checks the shop's
//! address again, since a name can come to resolve elsewhere: a node that
//! now shares it is left out of subscriptions until it does not.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use sulam_core::Network;
use sulam_core::protocol::{
    ERROR_NODE_REMOVED, Endpoints, JoinRequest, JoinResponse, JoinToken, PATH_JOIN, PATH_RENEW,
    PATH_REPORT, PATH_STATE, RenewRequest, RenewResponse, Report, StateResponse,
};

use crate::app::App;
use crate::config::LONG_POLL_SECS;
use crate::http::{Req, Resp};
use crate::pki;
use crate::store::{NodeRec, ReportOutcome};
use crate::util;

/// Largest management request body (a report with many credentials).
pub const BODY_LIMIT: usize = 8 * 1024 * 1024;
/// Largest `/v1/join` body: a CSR and the node's endpoints.
pub const JOIN_BODY_LIMIT: usize = 16 * 1024;
/// Connections the management listener serves at once: a long poll and a
/// report for each node, and room to spare.
pub const MAX_CONNS: usize = 512;

/// Decides from the headers and the client certificate, before any body is
/// read (Finding 4 of the 2026-12-18 review): `/v1/join` takes a small
/// body; every other path needs a node certificate (rustls has checked it
/// against the CA) first. The node table is checked after, in [`handle`].
pub fn gate(_method: &str, path: &str, peer: Option<&[u8]>) -> Result<usize, Resp> {
    if path == PATH_JOIN {
        return Ok(JOIN_BODY_LIMIT);
    }
    let Some(der) = peer else {
        return Err(Resp::error(401, "client_certificate_required"));
    };
    if pki::node_id_of_cert(der).is_none() {
        return Err(Resp::error(401, "bad_certificate"));
    }
    Ok(BODY_LIMIT)
}

/// The management listener's limits.
pub const LIMITS: crate::http::Limits = crate::http::Limits::new(MAX_CONNS, gate);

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
    if let Err(e) = r.endpoints.check() {
        return Resp::error(400, e.code());
    }
    // Only for a valid token: nobody else makes this server resolve names.
    match shares_shop_address(app, &r.endpoints).await {
        None => return Resp::error(503, "address_check_failed"),
        Some(true) => {
            crate::log::line("node join refused: it reports the shop's own address (mainnet)");
            return Resp::error(403, "same_address_as_shop");
        }
        Some(false) => {}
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
                    accounted_at: None,
                    over_rate_reports: 0,
                    refused_host: None,
                    shares_shop_address: false,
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

/// On mainnet, whether a node's host is one of the shop's addresses (see
/// the module docs); `None` when either side cannot be resolved. Sepolia:
/// always `Some(false)`.
async fn shares_shop_address(app: &App, e: &Endpoints) -> Option<bool> {
    if app.cfg.chain_id == Network::Sepolia.chain_id() {
        return Some(false);
    }
    let mut shop: Vec<IpAddr> = own_listen_ip(&app.cfg.web_listen).into_iter().collect();
    let shop_host = url_host(&app.cfg.public_url);
    let resolved = match shop_host {
        Some(h) => resolve(h).await,
        None => None,
    };
    shop.extend(resolved.unwrap_or_default());
    let mut node = Vec::new();
    for host in e.hosts() {
        node.extend(resolve(host).await?);
    }
    if shop.is_empty() {
        return None;
    }
    Some(shares_address(&shop, &node))
}

/// True if any of `node`'s addresses is one of `shop`'s.
pub fn shares_address(shop: &[IpAddr], node: &[IpAddr]) -> bool {
    node.iter().any(|a| shop.contains(a))
}

/// The address of a `host:port` listener, when it is one address (not a
/// wildcard or loopback).
pub fn own_listen_ip(listen: &str) -> Option<IpAddr> {
    let ip = listen.parse::<std::net::SocketAddr>().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

/// The host of an `https://host[:port][/…]` URL, brackets of an IPv6
/// address removed.
pub fn url_host(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next()?,
        None => authority.rsplit_once(':').map_or(authority, |(h, _)| h),
    };
    (!host.is_empty()).then_some(host)
}

/// The addresses `host` names: itself when it is an address, else what the
/// system resolver answers. `None` when it does not resolve.
async fn resolve(host: &str) -> Option<Vec<IpAddr>> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(vec![ip]);
    }
    let found: Vec<IpAddr> = tokio::net::lookup_host((host, 0))
        .await
        .ok()?
        .map(|a| a.ip())
        .collect();
    (!found.is_empty()).then_some(found)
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
    let applied = app
        .write(|d| {
            let before = d.nodes.get(node).and_then(|n| n.refused_host.clone());
            let out = d.apply_report(node, &r, now);
            let after = d.nodes.get(node).and_then(|n| n.refused_host.clone());
            let endpoints = d.nodes.get(node).map(|n| n.endpoints.clone());
            (out, before.is_none() && after.is_some(), endpoints)
        })
        .await;
    let Ok((out, new_host, endpoints)) = applied else {
        return Resp::error(503, "store_unavailable");
    };
    // Only the node's id: never a host or a request body.
    match out {
        ReportOutcome::BadEndpoints(e) => {
            crate::log::line(&format!("node {node}: report refused, {e}"));
            return Resp::error(400, e.code());
        }
        ReportOutcome::OverRate => crate::log::line(&format!(
            "node {node}: report adds more traffic than a node's line can carry; not counted"
        )),
        ReportOutcome::Counted | ReportOutcome::Ignored => {}
    }
    if new_host {
        crate::log::line(&format!(
            "node {node} reports a new host; it is not taken (remove the node and add it again)"
        ));
    }
    // The host is the one fixed at join, but a name can come to resolve
    // to the shop. An answer that cannot be had changes nothing.
    if let Some(e) = endpoints
        && let Some(shares) = shares_shop_address(app, &e).await
        && let Ok(true) = app.write(|d| d.set_shares_shop_address(node, shares)).await
    {
        crate::log::line(&if shares {
            format!("node {node} now resolves to the shop's own address (mainnet); not listed")
        } else {
            format!("node {node} no longer resolves to the shop's address; listed again")
        });
    }
    Resp::json(200, &serde_json::json!({}))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn the_shops_url_host_and_listen_address() {
        assert_eq!(url_host("https://shop.example:8443"), Some("shop.example"));
        assert_eq!(url_host("https://shop.example/x"), Some("shop.example"));
        assert_eq!(url_host("https://[2a01:4f8::7]:8443/"), Some("2a01:4f8::7"));
        assert_eq!(url_host("https://203.0.113.7:8443"), Some("203.0.113.7"));
        assert_eq!(url_host("shop.example"), None);
        assert_eq!(own_listen_ip("203.0.113.7:8443"), Some(ip("203.0.113.7")));
        assert_eq!(own_listen_ip("[2a01:4f8::7]:8443"), Some(ip("2a01:4f8::7")));
        for any in ["0.0.0.0:8443", "[::]:8443", "127.0.0.1:0", "nonsense"] {
            assert_eq!(own_listen_ip(any), None, "{any}");
        }
    }

    #[test]
    fn a_shared_address_is_any_in_common() {
        let shop = [ip("203.0.113.7"), ip("2a01:4f8::7")];
        assert!(shares_address(&shop, &[ip("2a01:4f8::7")]));
        assert!(shares_address(
            &shop,
            &[ip("198.51.100.1"), ip("203.0.113.7")]
        ));
        assert!(!shares_address(&shop, &[ip("203.0.113.8")]));
        assert!(!shares_address(&shop, &[]));
    }

    #[tokio::test]
    async fn an_address_resolves_to_itself() {
        assert_eq!(resolve("203.0.113.7").await, Some(vec![ip("203.0.113.7")]));
        assert_eq!(
            resolve("[2a01:4f8::7]").await,
            Some(vec![ip("2a01:4f8::7")])
        );
    }
}
