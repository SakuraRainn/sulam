//! A control server for tests, on `127.0.0.1` with mutual TLS: a
//! management CA, a listener certificate signed by it, and the `/v1/`
//! endpoints of docs/design/protocol.md with just enough logic for the
//! node's side to be tested.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use rcgen::{
    BasicConstraints, CertificateParams, CertificateSigningRequestParams, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, SanType,
};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::WebPkiClientVerifier;
use rustls::{RootCertStore, ServerConfig};
use sulam_core::protocol::{
    Credential, Endpoints, JOIN_SECRET_LEN, JoinRequest, JoinResponse, JoinToken, RenewRequest,
    RenewResponse, Report, StateResponse,
};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use crate::join::JoinArgs;
use crate::{tlsconf, util};

#[derive(Debug, Clone)]
enum Change {
    Upsert(Credential),
    Remove(String),
}

#[derive(Default)]
pub struct CtlState {
    pub token_secret: String,
    /// CSR and answer of the join that used the token.
    pub joined: Option<(String, JoinResponse)>,
    /// The endpoints of the last join request.
    pub join_endpoints: Option<Endpoints>,
    /// Answer 500 once, after signing (an answer lost in a crash).
    pub lose_next_join_answer: bool,
    pub rev: u64,
    log: Vec<(u64, Change)>,
    pub creds: BTreeMap<String, Credential>,
    pub node_removed: bool,
    pub reports: Vec<Report>,
    /// Every `since` the node asked with.
    pub polls: Vec<u64>,
    pub renewals: u32,
    /// Validity of issued node certificates, days.
    pub cert_days: i64,
    /// Added to `server_time`.
    pub clock_offset: i64,
}

pub struct TestControl {
    pub addr: String,
    pub fingerprint: [u8; 32],
    pub state: Arc<Mutex<CtlState>>,
    changed: Arc<tokio::sync::Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TestControl {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Ca {
    issuer: Issuer<'static, KeyPair>,
}

impl Ca {
    fn sign_csr(&self, csr: &str, node_id: &str, days: i64) -> Result<String, String> {
        let mut req = CertificateSigningRequestParams::from_pem(csr).map_err(|e| e.to_string())?;
        req.params.subject_alt_names = vec![SanType::URI(
            format!("urn:sulam:node:{node_id}").try_into().unwrap(),
        )];
        let now = util::now_unix();
        let ymd = |t: i64| {
            let (y, m, d) = util::civil_from_days(t.div_euclid(86_400));
            rcgen::date_time_ymd(y, m, d)
        };
        req.params.not_before = ymd(now - 86_400);
        req.params.not_after = ymd(now + days * 86_400);
        let cert = req.signed_by(&self.issuer).map_err(|e| e.to_string())?;
        Ok(cert.pem())
    }
}

impl TestControl {
    pub async fn start() -> TestControl {
        let ca_key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();
        let ca_der = ca_cert.der().clone();
        let ca_pem = ca_cert.pem();
        let fingerprint = util::sha256(ca_der.as_ref());
        let issuer = Issuer::new(ca_params, ca_key);

        let srv_key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let srv_params = CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
        let srv_cert = srv_params.signed_by(&srv_key, &issuer).unwrap();
        let ca = Arc::new(Ca { issuer });

        let mut roots = RootCertStore::empty();
        roots.add(ca_der.clone()).unwrap();
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots), tlsconf::provider())
                .allow_unauthenticated()
                .build()
                .unwrap();
        let config = ServerConfig::builder_with_provider(tlsconf::provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![srv_cert.der().clone(), ca_der.clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(srv_key.serialize_der())),
            )
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
        let state = Arc::new(Mutex::new(CtlState {
            token_secret: crate::util::random_secret(),
            cert_days: 90,
            ..Default::default()
        }));
        let changed = Arc::new(tokio::sync::Notify::new());
        let (st, ch) = (state.clone(), changed.clone());
        let ca_pem2 = ca_pem.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    continue;
                };
                let (acceptor, st, ch, ca, ca_pem) = (
                    acceptor.clone(),
                    st.clone(),
                    ch.clone(),
                    ca.clone(),
                    ca_pem2.clone(),
                );
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let has_cert = tls
                        .get_ref()
                        .1
                        .peer_certificates()
                        .is_some_and(|c| !c.is_empty());
                    let svc = service_fn(move |req| {
                        handle(
                            req,
                            has_cert,
                            st.clone(),
                            ch.clone(),
                            ca.clone(),
                            ca_pem.clone(),
                        )
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(tls), svc)
                        .await;
                });
            }
        });
        TestControl {
            addr,
            fingerprint,
            state,
            changed,
            task,
        }
    }

    /// A join token for this server.
    pub fn token(&self) -> String {
        let secret = self.state.lock().unwrap().token_secret.clone();
        let bytes: [u8; JOIN_SECRET_LEN] = base64_decode(&secret).try_into().unwrap();
        JoinToken::new(self.addr.clone(), self.fingerprint, &bytes)
            .unwrap()
            .encode()
    }

    pub fn upsert(&self, c: Credential) {
        let mut s = self.state.lock().unwrap();
        s.rev += 1;
        let rev = s.rev;
        s.creds.insert(c.id.clone(), c.clone());
        s.log.push((rev, Change::Upsert(c)));
        drop(s);
        self.changed.notify_waiters();
    }

    pub fn remove(&self, id: &str) {
        let mut s = self.state.lock().unwrap();
        s.rev += 1;
        let rev = s.rev;
        s.creds.remove(id);
        s.log.push((rev, Change::Remove(id.to_owned())));
        drop(s);
        self.changed.notify_waiters();
    }

    pub fn remove_node(&self) {
        self.state.lock().unwrap().node_removed = true;
        self.changed.notify_waiters();
    }

    pub fn reports(&self) -> Vec<Report> {
        self.state.lock().unwrap().reports.clone()
    }
}

fn base64_decode(s: &str) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .unwrap()
}

fn json(status: u16, body: Vec<u8>) -> Result<Response<Full<Bytes>>, Infallible> {
    let mut r = Response::new(Full::new(Bytes::from(body)));
    *r.status_mut() = hyper::StatusCode::from_u16(status).unwrap();
    Ok(r)
}

fn err(status: u16, code: &str) -> Result<Response<Full<Bytes>>, Infallible> {
    json(status, format!(r#"{{"error":"{code}"}}"#).into_bytes())
}

async fn handle(
    req: Request<Incoming>,
    has_cert: bool,
    st: Arc<Mutex<CtlState>>,
    changed: Arc<tokio::sync::Notify>,
    ca: Arc<Ca>,
    ca_pem: String,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or("").to_owned();
    let body = req.into_body().collect().await.unwrap().to_bytes();
    if path == "/v1/join" {
        let Ok(j) = serde_json::from_slice::<JoinRequest>(&body) else {
            return err(400, "bad_request");
        };
        let mut s = st.lock().unwrap();
        if j.secret.expose() != s.token_secret {
            return err(403, "bad_token");
        }
        s.join_endpoints = Some(j.endpoints.clone());
        if let Some((csr, resp)) = &s.joined {
            if *csr == j.csr {
                return json(200, serde_json::to_vec(resp).unwrap());
            }
            return err(403, "token_used");
        }
        let node_id = util::uuid_v4();
        let cert = match ca.sign_csr(&j.csr, &node_id, s.cert_days) {
            Ok(c) => c,
            Err(_) => return err(400, "bad_csr"),
        };
        let resp = JoinResponse {
            node_id,
            cert,
            ca_cert: ca_pem,
        };
        s.joined = Some((j.csr, resp.clone()));
        if s.lose_next_join_answer {
            s.lose_next_join_answer = false;
            return err(500, "lost");
        }
        return json(200, serde_json::to_vec(&resp).unwrap());
    }
    if !has_cert {
        return err(401, "no_client_certificate");
    }
    if st.lock().unwrap().node_removed {
        return err(403, "node_removed");
    }
    match path.as_str() {
        "/v1/state" => {
            let since: u64 = query
                .strip_prefix("since=")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            st.lock().unwrap().polls.push(since);
            // Long poll, short for tests.
            let current = st.lock().unwrap().rev;
            if since == current && since != 0 {
                let _ = tokio::time::timeout(Duration::from_millis(500), changed.notified()).await;
            }
            let s = st.lock().unwrap();
            if s.node_removed {
                return err(403, "node_removed");
            }
            let server_time = util::now_unix() + s.clock_offset;
            let resp = if since == 0 || since > s.rev {
                StateResponse {
                    rev: s.rev,
                    full: true,
                    server_time,
                    upsert: s.creds.values().cloned().collect(),
                    remove: vec![],
                }
            } else {
                let mut upsert = BTreeMap::new();
                let mut remove = Vec::new();
                for (rev, ch) in &s.log {
                    if *rev <= since {
                        continue;
                    }
                    match ch {
                        Change::Upsert(c) => {
                            remove.retain(|r| r != &c.id);
                            upsert.insert(c.id.clone(), c.clone());
                        }
                        Change::Remove(id) => {
                            upsert.remove(id);
                            remove.push(id.clone());
                        }
                    }
                }
                StateResponse {
                    rev: s.rev,
                    full: false,
                    server_time,
                    upsert: upsert.into_values().collect(),
                    remove,
                }
            };
            json(200, serde_json::to_vec(&resp).unwrap())
        }
        "/v1/report" => {
            let Ok(r) = serde_json::from_slice::<Report>(&body) else {
                return err(400, "bad_request");
            };
            st.lock().unwrap().reports.push(r);
            json(200, b"{}".to_vec())
        }
        "/v1/renew" => {
            let Ok(r) = serde_json::from_slice::<RenewRequest>(&body) else {
                return err(400, "bad_request");
            };
            let mut s = st.lock().unwrap();
            let node_id = s.joined.as_ref().unwrap().1.node_id.clone();
            let days = s.cert_days;
            s.renewals += 1;
            match ca.sign_csr(&r.csr, &node_id, days) {
                Ok(cert) => json(200, serde_json::to_vec(&RenewResponse { cert }).unwrap()),
                Err(_) => err(400, "bad_csr"),
            }
        }
        _ => err(404, "not_found"),
    }
}

/// A free TCP port on 127.0.0.1 (also free for UDP, checked).
pub fn free_port() -> u16 {
    loop {
        let t = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p = t.local_addr().unwrap().port();
        if std::net::UdpSocket::bind(("127.0.0.1", p)).is_ok() {
            return p;
        }
    }
}

/// A fresh root directory. Its name is short so that the Xray API socket
/// under it fits in a Unix socket address (see `xray::check_api_sock`).
pub fn temp_root(tag: &str) -> crate::paths::Root {
    crate::paths::Root::at(
        std::env::temp_dir().join(format!("sulam-{tag}-{}", &util::uuid_v4()[..8])),
    )
}

/// Join arguments for a node on loopback.
pub fn loopback_args() -> JoinArgs {
    JoinArgs {
        host: "node.test".into(),
        name: "test node".into(),
        reality_target: "127.0.0.1:1".into(),
        reality_server_name: "reality.test".into(),
        vless_port: free_port(),
        hy2_port: free_port(),
        listen: Some("127.0.0.1".into()),
        site: None,
    }
}

/// Sets free loopback ports for the internal TCP APIs (Hysteria's stats, the
/// auth endpoint) in `node.toml`. Xray's API is a Unix socket under the root.
pub fn use_free_internal_ports(root: &crate::paths::Root) {
    let mut s = crate::settings::load_node(root).unwrap().unwrap();
    s.hysteria_stats_port = free_port();
    s.auth_port = free_port();
    crate::settings::save_node(root, &s).unwrap();
}

/// Puts stand-ins for Xray's geo data where the installer puts the real
/// files, so the node starts its proxies (it does not read them itself).
pub fn put_geo_files(root: &crate::paths::Root) {
    for f in [crate::paths::GEOIP_DAT, crate::paths::GEOSITE_DAT] {
        let path = root.path(f);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"stand-in").unwrap();
    }
}

/// A self-signed certificate for `domain`, valid from yesterday for 90 days,
/// standing in for a Let's Encrypt one. (chain PEM, key PEM)
pub fn site_cert(domain: &str) -> (String, String) {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let mut params = rcgen::CertificateParams::new(vec![domain.to_owned()]).unwrap();
    let now = util::now_unix();
    let (y, m, d) = util::civil_from_days(now.div_euclid(86_400) - 1);
    params.not_before = rcgen::date_time_ymd(y, m, d);
    let (y, m, d) = util::civil_from_days(now.div_euclid(86_400) + 90);
    params.not_after = rcgen::date_time_ymd(y, m, d);
    let cert = params.self_signed(&key).unwrap();
    (cert.pem(), key.serialize_pem())
}

pub fn cred(id: &str, cap: u64) -> Credential {
    Credential {
        id: id.into(),
        vless_uuid: sulam_core::protocol::Secret::new(util::uuid_v4()),
        hy2_password: sulam_core::protocol::Secret::new(util::random_secret()),
        cap_bytes: cap,
        used_other_bytes: 0,
        expires_at: util::now_unix() + 30 * 86_400,
    }
}

/// Waits up to `secs` for `f` to hold.
pub async fn wait_for(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    while tokio::time::Instant::now() < end {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    f()
}
