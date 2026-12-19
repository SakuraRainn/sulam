//! The management API over real mutual TLS on 127.0.0.1: join, state long
//! poll, report, renew, removal; token reuse, expiry, crash-and-repeat.
//! And the G6 check: nothing the server logs or stores holds the client's
//! address.

mod common;

use std::sync::Arc;

use common::*;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use serde_json::{Value, json};
use sulam_control::app::App;
use sulam_control::{http, mgmt, web};
use sulam_core::protocol::{JoinToken, format_fingerprint};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

struct Node {
    key: rcgen::KeyPair,
    cert_pem: Option<String>,
}

impl Node {
    fn new() -> Node {
        Node {
            key: rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap(),
            cert_pem: None,
        }
    }

    fn csr(&self) -> String {
        let mut p = rcgen::CertificateParams::default();
        p.distinguished_name = rcgen::DistinguishedName::new();
        p.serialize_request(&self.key).unwrap().pem().unwrap()
    }
}

async fn start(app: &Arc<App>) -> (u16, u16) {
    let ml = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (mp, wp) = (
        ml.local_addr().unwrap().port(),
        wl.local_addr().unwrap().port(),
    );
    let tls = tokio_rustls::TlsAcceptor::from(app.pki.server_config().unwrap());
    let a = app.clone();
    tokio::spawn(http::serve(
        ml,
        Some(tls),
        mgmt::LIMITS,
        move |peer, req| mgmt::handle(a.clone(), peer, req),
    ));
    let a = app.clone();
    tokio::spawn(http::serve(wl, None, web::LIMITS, move |_, req| {
        web::handle(a.clone(), req)
    }));
    (mp, wp)
}

fn parse(raw: &[u8]) -> (u16, Value) {
    let text = String::from_utf8_lossy(raw);
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

fn request(method: &str, target: &str, body: &str) -> String {
    format!(
        "{method} {target} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// One request over TLS; `node` gives the client certificate. The server is
/// pinned by the CA fingerprint, as a node does with its token.
async fn mtls(
    app: &App,
    port: u16,
    node: Option<&Node>,
    method: &str,
    target: &str,
    body: &str,
) -> (u16, Value) {
    let ca = CertificateDer::from(app.pki.ca_cert_der.clone());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let b = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots);
    let cfg = match node.and_then(|n| n.cert_pem.as_ref().map(|c| (n, c))) {
        Some((n, c)) => b
            .with_client_auth_cert(
                vec![CertificateDer::from_pem_slice(c.as_bytes()).unwrap()],
                PrivateKeyDer::from_pem_slice(n.key.serialize_pem().as_bytes()).unwrap(),
            )
            .unwrap(),
        None => b.with_no_client_auth(),
    };
    let conn = tokio_rustls::TlsConnector::from(Arc::new(cfg));
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut s = conn
        .connect(ServerName::try_from("127.0.0.1").unwrap(), tcp)
        .await
        .unwrap();
    s.write_all(request(method, target, body).as_bytes())
        .await
        .unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out).await;
    parse(&out)
}

async fn plain(port: u16, method: &str, target: &str, body: &str) -> (u16, Value) {
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    s.write_all(request(method, target, body).as_bytes())
        .await
        .unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out).await;
    parse(&out)
}

fn join_body(secret: &str, csr: &str) -> String {
    json!({"secret": secret, "csr": csr, "name": "local", "version": "0.0.0",
        "endpoints": {"vless": {"host": "node.example", "port": 443, "sni": "www.example.com", "reality_public_key": "PK", "short_id": "ab"},
                      "hy2": {"host": "node.example", "port": 443, "sni": "node.example"}}})
    .to_string()
}

fn report(epoch: &str, seq: u64, id: &str, up: u64, down: u64) -> String {
    json!({"epoch": epoch, "seq": seq, "applied_rev": 1, "version": "0.0.0",
        "totals": [{"id": id, "up": up, "down": down, "state": "active"}],
        "health": {"xray": "ok", "hysteria": "ok", "clock": "ok", "load1": 0.1, "mem_pct": 10, "cert_expires_at": 0,
            "endpoints": {"vless": {"host": "node.example", "port": 443, "sni": "www.example.com", "reality_public_key": "PK", "short_id": "ab"},
                          "hy2": {"host": "node.example", "port": 443, "sni": "node.example"}}}})
    .to_string()
}

#[tokio::test]
async fn join_state_report_renew_remove_over_mutual_tls() {
    let logs = sulam_control::log::capture();
    let env = Env::new("mtls", true);
    // TLS checks certificates against the real clock.
    env.clock.set(sulam_control::util::real_now());
    let app = env.open();
    let (port, web_port) = start(&app).await;

    let token = mgmt::issue_token(&app, "local").await.unwrap();
    let t = JoinToken::decode(&token).unwrap();
    assert_eq!(t.addr, "127.0.0.1:9443");
    assert_eq!(t.ca_fingerprint, app.pki.ca_fingerprint());
    assert_eq!(format_fingerprint(&t.ca_fingerprint).len(), 71);
    // Only the hash of the secret is stored.
    let stored = std::fs::read_to_string(app.store_path()).unwrap();
    assert!(!stored.contains(t.secret.expose()));

    // Without a client certificate only /v1/join is open.
    let mut node = Node::new();
    let (s, v) = mtls(&app, port, None, "GET", "/v1/state?since=0", "").await;
    assert_eq!(
        (s, v["error"].as_str()),
        (401, Some("client_certificate_required"))
    );
    let (s, v) = mtls(
        &app,
        port,
        None,
        "POST",
        "/v1/join",
        &join_body("AAAA", &node.csr()),
    )
    .await;
    assert_eq!((s, v["error"].as_str()), (401, Some("bad_token")));

    let csr = node.csr();
    let (s, v) = mtls(
        &app,
        port,
        None,
        "POST",
        "/v1/join",
        &join_body(t.secret.expose(), &csr),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let node_id = v["node_id"].as_str().unwrap().to_string();
    assert_eq!(v["ca_cert"].as_str().unwrap(), app.pki.ca_cert_pem);
    node.cert_pem = Some(v["cert"].as_str().unwrap().to_string());
    // Crash and repeat with the same CSR: the same answer.
    let (s, v2) = mtls(
        &app,
        port,
        None,
        "POST",
        "/v1/join",
        &join_body(t.secret.expose(), &csr),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(v2["node_id"], v["node_id"]);
    // Any other reuse: refused.
    let (s, v) = mtls(
        &app,
        port,
        None,
        "POST",
        "/v1/join",
        &join_body(t.secret.expose(), &Node::new().csr()),
    )
    .await;
    assert_eq!((s, v["error"].as_str()), (401, Some("token_used")));
    // An expired token: refused.
    let late = JoinToken::decode(&mgmt::issue_token(&app, "late").await.unwrap()).unwrap();
    env.clock.advance(3601);
    let (s, v) = mtls(
        &app,
        port,
        None,
        "POST",
        "/v1/join",
        &join_body(late.secret.expose(), &Node::new().csr()),
    )
    .await;
    assert_eq!((s, v["error"].as_str()), (401, Some("token_expired")));
    env.clock.set(sulam_control::util::real_now());

    // Full state, then a long poll woken by a new credential.
    let (s, v) = mtls(&app, port, Some(&node), "GET", "/v1/state?since=0", "").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        (v["full"].as_bool(), v["rev"].as_u64()),
        (Some(true), Some(0))
    );
    let a2 = app.clone();
    let waker = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        a2.write(|d| d.create_credential(1000, sulam_control::util::real_now() + 86400))
            .await
            .unwrap()
    });
    let (s, v) = mtls(&app, port, Some(&node), "GET", "/v1/state?since=0", "").await;
    assert_eq!(s, 200);
    let cred = waker.await.unwrap();
    let (s, v) = if v["rev"] == 1 {
        (s, v)
    } else {
        mtls(&app, port, Some(&node), "GET", "/v1/state?since=0", "").await
    };
    assert_eq!(s, 200);
    assert_eq!(v["rev"], 1);
    assert_eq!(v["upsert"][0]["id"], cred.as_str());
    assert_eq!(v["upsert"][0]["cap_bytes"], 100);
    assert!(
        v["upsert"][0].get("plan_bytes").is_none(),
        "plan size is never sent"
    );

    // Report: totals accounted; a repeat adds nothing.
    let (s, _) = mtls(
        &app,
        port,
        Some(&node),
        "POST",
        "/v1/report",
        &report("e1", 1, &cred, 10, 20),
    )
    .await;
    assert_eq!(s, 200);
    let (s, _) = mtls(
        &app,
        port,
        Some(&node),
        "POST",
        "/v1/report",
        &report("e1", 1, &cred, 10, 20),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(app.read(|d| d.credentials[&cred].used).await, 30);
    assert_eq!(
        app.read(|d| d.nodes[&node_id].applied_rev).await,
        1,
        "the report tells what was applied"
    );

    // Renew: a new key and certificate; the old one still works.
    let old = Node {
        key: rcgen::KeyPair::from_pem(&node.key.serialize_pem()).unwrap(),
        cert_pem: node.cert_pem.clone(),
    };
    let mut fresh = Node::new();
    let (s, v) = mtls(
        &app,
        port,
        Some(&node),
        "POST",
        "/v1/renew",
        &json!({"csr": fresh.csr()}).to_string(),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    fresh.cert_pem = Some(v["cert"].as_str().unwrap().to_string());
    let (s, _) = mtls(
        &app,
        port,
        Some(&fresh),
        "POST",
        "/v1/report",
        &report("e1", 2, &cred, 11, 20),
    )
    .await;
    assert_eq!(s, 200);
    let (s, _) = mtls(
        &app,
        port,
        Some(&old),
        "POST",
        "/v1/report",
        &report("e1", 3, &cred, 12, 20),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(app.read(|d| d.credentials[&cred].used).await, 32);

    // Subscription over plain HTTP from 127.0.0.1 too (G6 check below).
    let sub = app
        .read(|d| d.credentials[&cred].sub_token.expose().to_string())
        .await;
    let (s, _) = plain(web_port, "GET", &format!("/sub/{sub}"), "").await;
    assert_eq!(s, 200);
    let (s, _) = plain(web_port, "GET", "/nothing", "").await;
    assert_eq!(s, 404);

    // Removal: 403 node_removed on every request.
    assert!(mgmt::remove_node(&app, &node_id).await.unwrap());
    let (s, v) = mtls(&app, port, Some(&fresh), "GET", "/v1/state?since=1", "").await;
    assert_eq!((s, v["error"].as_str()), (403, Some("node_removed")));
    let (s, v) = mtls(
        &app,
        port,
        Some(&old),
        "POST",
        "/v1/report",
        &report("e1", 9, &cred, 99, 99),
    )
    .await;
    assert_eq!((s, v["error"].as_str()), (403, Some("node_removed")));

    // G6: no IP address in the store or in anything logged.
    let stored = std::fs::read_to_string(app.store_path()).unwrap();
    assert!(
        !stored.contains("127.0.0.1"),
        "the store holds no client address"
    );
    let logged = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("joined"), "the test saw the log");
    assert!(!logged.contains("127.0.0.1"));
    for line in logged.lines() {
        assert!(!sulam_control::log::holds_ip(line), "{line}");
    }
    // A line with an address is dropped, never written.
    sulam_control::log::line("peer 127.0.0.1:5555 says hi");
    let logged = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    assert!(!logged.contains("127.0.0.1"));
    assert!(logged.contains(sulam_control::log::DROPPED));
}

/// A join request from a node that reports `host`.
fn join_from(secret: &str, csr: &str, host: &str) -> String {
    json!({"secret": secret, "csr": csr, "name": "n", "version": "0.0.0",
        "endpoints": {"vless": {"host": host, "port": 443, "sni": "www.example.com", "reality_public_key": "PK", "short_id": "ab"},
                      "hy2": {"host": host, "port": 443, "sni": host}}})
    .to_string()
}

/// A report from a node that names `host`.
fn report_from(seq: u64, host: &str) -> String {
    json!({"epoch": "e1", "seq": seq, "applied_rev": 0, "version": "0.0.0", "totals": [],
        "health": {"xray": "ok", "hysteria": "ok", "clock": "ok", "load1": 0.1, "mem_pct": 10, "cert_expires_at": 0,
            "endpoints": {"vless": {"host": host, "port": 443, "sni": "www.example.com", "reality_public_key": "PK", "short_id": "ab"},
                          "hy2": {"host": host, "port": 443, "sni": host}}}})
    .to_string()
}

/// Joins a node that reports `host`; returns it with its certificate and id.
async fn joined(app: &Arc<App>, port: u16, host: &str) -> (Node, String) {
    let token = mgmt::issue_token(app, "n").await.unwrap();
    let t = JoinToken::decode(&token).unwrap();
    let mut node = Node::new();
    let body = join_from(t.secret.expose(), &node.csr(), host);
    let (s, v) = mtls(app, port, None, "POST", "/v1/join", &body).await;
    assert_eq!(s, 200, "{v}");
    node.cert_pem = Some(v["cert"].as_str().unwrap().to_string());
    (node, v["node_id"].as_str().unwrap().to_string())
}

const INJECTED: &str = "evil.example:443?security=none&x=#n\nvless://x@evil.example:1#node1";

/// Finding 6: endpoints are checked at join and on every report, and the
/// host is fixed at join.
#[tokio::test]
async fn endpoints_are_checked_and_the_host_is_fixed() {
    let env = Env::new("endpoints", true);
    env.clock.set(sulam_control::util::real_now());
    let app = env.open();
    let (port, _) = start(&app).await;

    // A join naming a host that breaks a URI: refused, the token unused.
    let token = mgmt::issue_token(&app, "n").await.unwrap();
    let t = JoinToken::decode(&token).unwrap();
    let node = Node::new();
    for host in [INJECTED, "evil.example/x", "a b.example", ""] {
        let body = join_from(t.secret.expose(), &node.csr(), host);
        let (s, v) = mtls(&app, port, None, "POST", "/v1/join", &body).await;
        assert_eq!(
            (s, v["error"].as_str()),
            (400, Some("bad_endpoint_host")),
            "{host:?}"
        );
    }
    let body = join_from(t.secret.expose(), &node.csr(), "node.example");
    let (s, v) = mtls(&app, port, None, "POST", "/v1/join", &body).await;
    assert_eq!(s, 200, "{v}");

    let (node, id) = joined(&app, port, "198.51.100.4").await;
    // A report with malformed endpoints: refused whole.
    let (s, v) = mtls(
        &app,
        port,
        Some(&node),
        "POST",
        "/v1/report",
        &report_from(1, INJECTED),
    )
    .await;
    assert_eq!((s, v["error"].as_str()), (400, Some("bad_endpoint_host")));
    assert_eq!(app.read(|d| d.nodes[&id].last_report_at).await, None);
    // Another well-formed host: the report is taken, the host is not.
    let (s, _) = mtls(
        &app,
        port,
        Some(&node),
        "POST",
        "/v1/report",
        &report_from(2, "203.0.113.9"),
    )
    .await;
    assert_eq!(s, 200);
    let (host, refused) = app
        .read(|d| {
            (
                d.nodes[&id].endpoints.vless.host.clone(),
                d.nodes[&id].refused_host.clone(),
            )
        })
        .await;
    assert_eq!(host, "198.51.100.4");
    assert_eq!(refused.as_deref(), Some("203.0.113.9"));
    // The subscription still names the host it joined with.
    let listed = app
        .read(|d| {
            d.serving_nodes(sulam_control::util::real_now())
                .iter()
                .find(|n| n.node_id == id)
                .map(|n| n.endpoints.hy2.host.clone())
        })
        .await;
    assert_eq!(listed.as_deref(), Some("198.51.100.4"));
}

/// Mainnet: every report checks the shop's address again (a name can come
/// to resolve to it); a node that shares it is not listed until it does not.
#[tokio::test]
async fn on_mainnet_every_report_checks_the_shops_address() {
    let mut env = Env::new("same-ip-report", true);
    env.clock.set(sulam_control::util::real_now());
    env.cfg.chain_id = 10;
    env.cfg.web_listen = "0.0.0.0:0".into();
    env.cfg.public_url = "https://203.0.113.7:8443".into();
    let app = env.open();
    let (port, _) = start(&app).await;
    let (node, id) = joined(&app, port, "198.51.100.4").await;
    let now = sulam_control::util::real_now();
    let (s, _) = mtls(
        &app,
        port,
        Some(&node),
        "POST",
        "/v1/report",
        &report_from(1, "198.51.100.4"),
    )
    .await;
    assert_eq!(s, 200);
    assert!(!app.read(|d| d.nodes[&id].shares_shop_address).await);
    // As if the node's name now resolved to the shop's address.
    app.write(|d| {
        let n = d.nodes.get_mut(&id).unwrap();
        n.endpoints.vless.host = "203.0.113.7".into();
        n.endpoints.hy2.host = "203.0.113.7".into();
    })
    .await
    .unwrap();
    let (s, _) = mtls(
        &app,
        port,
        Some(&node),
        "POST",
        "/v1/report",
        &report_from(2, "203.0.113.7"),
    )
    .await;
    assert_eq!(s, 200);
    assert!(app.read(|d| d.nodes[&id].shares_shop_address).await);
    assert_eq!(app.read(|d| d.serving_nodes(now).len()).await, 0);
    // And back.
    app.write(|d| {
        let n = d.nodes.get_mut(&id).unwrap();
        n.endpoints.vless.host = "198.51.100.4".into();
        n.endpoints.hy2.host = "198.51.100.4".into();
    })
    .await
    .unwrap();
    let (s, _) = mtls(
        &app,
        port,
        Some(&node),
        "POST",
        "/v1/report",
        &report_from(3, "198.51.100.4"),
    )
    .await;
    assert_eq!(s, 200);
    assert!(!app.read(|d| d.nodes[&id].shares_shop_address).await);
    assert_eq!(app.read(|d| d.serving_nodes(now).len()).await, 1);
}

/// docs/design/node.md, "Shop and nodes on separate IPs".
#[tokio::test]
async fn on_mainnet_a_node_on_the_shops_address_cannot_join() {
    for (chain_id, web_listen, public_url, host, want) in [
        // The shop's URL names its address.
        (
            10,
            "0.0.0.0:0",
            "https://203.0.113.7:8443",
            "203.0.113.7",
            403,
        ),
        // The shop listens on its own address.
        (
            1,
            "203.0.113.7:0",
            "https://shop.example:8443",
            "203.0.113.7",
            403,
        ),
        (
            10,
            "203.0.113.7:0",
            "https://203.0.113.7:8443",
            "[2a01:4f8::7]",
            200,
        ),
        (
            10,
            "0.0.0.0:0",
            "https://203.0.113.7:8443",
            "203.0.113.8",
            200,
        ),
        // Sepolia allows a shared address.
        (
            11_155_111,
            "0.0.0.0:0",
            "https://203.0.113.7:8443",
            "203.0.113.7",
            200,
        ),
    ] {
        let mut env = Env::new("same-ip", true);
        env.clock.set(sulam_control::util::real_now());
        env.cfg.chain_id = chain_id;
        env.cfg.web_listen = web_listen.into();
        env.cfg.public_url = public_url.into();
        let app = env.open();
        let (port, _) = start(&app).await;
        let token = mgmt::issue_token(&app, "n").await.unwrap();
        let t = JoinToken::decode(&token).unwrap();
        let node = Node::new();
        let body = join_from(t.secret.expose(), &node.csr(), host);
        let (s, v) = mtls(&app, port, None, "POST", "/v1/join", &body).await;
        assert_eq!(s, want, "{chain_id} {host}: {v}");
        if want == 403 {
            assert_eq!(v["error"], "same_address_as_shop");
            // The token stays unused: the same node, moved to its own
            // address, can still join with it.
            let body = join_from(t.secret.expose(), &node.csr(), "198.51.100.4");
            let (s, v) = mtls(&app, port, None, "POST", "/v1/join", &body).await;
            assert_eq!(s, 200, "{v}");
        }
    }
}

#[tokio::test]
async fn mgmt_listener_refuses_a_certificate_from_another_ca() {
    let env = Env::new("otherca", true);
    env.clock.set(sulam_control::util::real_now());
    let app = env.open();
    let (port, _) = start(&app).await;
    let other = Env::new("otherca2", true).open();
    // A node certificate signed by another management CA.
    let mut n = Node::new();
    n.cert_pem = Some(
        other
            .pki
            .sign_node_csr(&n.csr(), "x", sulam_control::util::real_now())
            .unwrap()
            .cert_pem,
    );
    let ca = CertificateDer::from(app.pki.ca_cert_der.clone());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca).unwrap();
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .with_root_certificates(roots)
    .with_client_auth_cert(
        vec![CertificateDer::from_pem_slice(n.cert_pem.as_ref().unwrap().as_bytes()).unwrap()],
        PrivateKeyDer::from_pem_slice(n.key.serialize_pem().as_bytes()).unwrap(),
    )
    .unwrap();
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let r = tokio_rustls::TlsConnector::from(Arc::new(cfg))
        .connect(ServerName::try_from("127.0.0.1").unwrap(), tcp)
        .await;
    // TLS 1.3: the client certificate is checked after the client's
    // handshake ends, so the refusal shows on the first read.
    let refused = match r {
        Err(_) => true,
        Ok(mut s) => {
            let _ = s
                .write_all(request("GET", "/v1/state?since=0", "").as_bytes())
                .await;
            let mut out = Vec::new();
            let res = s.read_to_end(&mut out).await;
            res.is_err() || out.is_empty()
        }
    };
    assert!(refused);
}

/// Raw request text over TLS without a client certificate.
async fn tls_raw(app: &App, port: u16, raw: &[u8]) -> (u16, Value) {
    let ca = CertificateDer::from(app.pki.ca_cert_der.clone());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let conn = tokio_rustls::TlsConnector::from(Arc::new(cfg));
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut s = conn
        .connect(ServerName::try_from("127.0.0.1").unwrap(), tcp)
        .await
        .unwrap();
    s.write_all(raw).await.unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), s.read_to_end(&mut out)).await;
    parse(&out)
}

/// Finding 4 of the 2026-12-18 review: without a client certificate a
/// node path is refused from its headers, before its 8 MiB body is read,
/// and a join takes only a small body.
#[tokio::test]
async fn the_management_port_checks_the_certificate_before_the_body() {
    let env = Env::new("mtls-gate", true);
    env.clock.set(sulam_control::util::real_now());
    let app = env.open();
    let (port, _) = start(&app).await;
    let t = std::time::Instant::now();
    let (s, v) = tls_raw(
        &app,
        port,
        b"POST /v1/report HTTP/1.1\r\nhost: x\r\ncontent-length: 8000000\r\n\r\n",
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (401, Some("client_certificate_required"))
    );
    assert!(t.elapsed() < std::time::Duration::from_secs(3));
    let big = "x".repeat(mgmt::JOIN_BODY_LIMIT + 1);
    let (s, v) = tls_raw(&app, port, request("POST", "/v1/join", &big).as_bytes()).await;
    assert_eq!((s, v["error"].as_str()), (413, Some("body_too_large")));
}
