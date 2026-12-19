//! HTTP/1.1 serving for the management and web listeners.
//!
//! G6: the peer address returned by `accept` is dropped at once and never
//! passed on; requests are not logged; no header that carries an address
//! (`X-Forwarded-For`, `Forwarded`, `X-Real-IP`) is read
//! (docs/design/protocol.md#what-crosses-and-what-is-stored-g6).

use std::convert::Infallible;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::Serialize;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use crate::util;

/// A request as the handlers see it: no peer address, only the headers they use.
#[derive(Debug, Clone, Default)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub user_agent: String,
    /// `Accept-Language`, for the buyer pages' language. Not logged.
    pub accept_language: String,
    pub body: Vec<u8>,
}

impl Req {
    pub fn new(method: &str, target: &str, body: &[u8]) -> Req {
        let (path, q) = target.split_once('?').unwrap_or((target, ""));
        Req {
            method: method.to_string(),
            path: path.to_string(),
            query: util::parse_query(q),
            user_agent: String::new(),
            accept_language: String::new(),
            body: body.to_vec(),
        }
    }

    pub fn q(&self, key: &str) -> Option<&str> {
        util::query_get(&self.query, key)
    }
}

#[derive(Debug, Clone)]
pub struct Resp {
    pub status: u16,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn json<T: Serialize>(status: u16, v: &T) -> Resp {
        Resp {
            status,
            content_type: "application/json".into(),
            headers: vec![("cache-control".into(), "no-store".into())],
            body: serde_json::to_vec(v).unwrap_or_else(|_| b"{}".to_vec()),
        }
    }

    /// `{"error": "<code>"}` (docs/design/protocol.md#transport).
    pub fn error(status: u16, code: &str) -> Resp {
        Resp::json(status, &serde_json::json!({ "error": code }))
    }

    pub fn text(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Resp {
        Resp {
            status,
            content_type: content_type.into(),
            headers: vec![("cache-control".into(), "no-store".into())],
            body: body.into(),
        }
    }

    pub fn redirect(location: &str) -> Resp {
        let mut r = Resp::text(303, "text/plain", "");
        r.headers.push(("location".into(), location.into()));
        r
    }

    pub fn header(mut self, k: &str, v: &str) -> Resp {
        self.headers.push((k.into(), v.into()));
        self
    }

    pub fn body_str(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// How long a client may take to send a request's headers, and then its
/// body (Finding 4 of the 2026-12-18 review: a slow client holds a
/// connection and its file descriptor only this long).
pub const HEADER_READ_SECS: u64 = 15;
pub const BODY_READ_SECS: u64 = 15;
/// How long a TLS handshake may take.
pub const HANDSHAKE_SECS: u64 = 10;

/// The largest body of one request, decided from its method, path and
/// client certificate (DER) before any byte of the body is read. `Err`
/// is the answer, given without reading the body.
pub type Gate = fn(&str, &str, Option<&[u8]>) -> Result<usize, Resp>;

/// What one listener takes.
#[derive(Clone, Copy)]
pub struct Limits {
    /// Connections served at once. One more is closed as soon as it is
    /// accepted, before TLS.
    pub max_conns: usize,
    pub gate: Gate,
    /// How long the body may take ([`BODY_READ_SECS`]).
    pub body_read: Duration,
}

impl Limits {
    pub const fn new(max_conns: usize, gate: Gate) -> Limits {
        Limits {
            max_conns,
            gate,
            body_read: Duration::from_secs(BODY_READ_SECS),
        }
    }
}

/// Serves one listener until the process ends. `handler` gets the client's
/// certificate (DER) when TLS gave one, and the request.
pub async fn serve<H, F>(
    listener: TcpListener,
    tls: Option<TlsAcceptor>,
    limits: Limits,
    handler: H,
) where
    H: Fn(Option<Vec<u8>>, Req) -> F + Send + Sync + 'static,
    F: Future<Output = Resp> + Send + 'static,
{
    let handler = Arc::new(handler);
    let slots = Arc::new(tokio::sync::Semaphore::new(limits.max_conns));
    loop {
        // The peer address is dropped here (G6).
        let (stream, _) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                crate::log::line(&format!("accept failed: {}", e.kind()));
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            // Full: closed at once, nothing read or logged.
            drop(stream);
            continue;
        };
        let handler = handler.clone();
        let tls = tls.clone();
        tokio::spawn(async move {
            let _slot = slot;
            match tls {
                Some(acc) => {
                    let Ok(Ok(s)) = tokio::time::timeout(
                        Duration::from_secs(HANDSHAKE_SECS),
                        acc.accept(stream),
                    )
                    .await
                    else {
                        return;
                    };
                    let peer = s
                        .get_ref()
                        .1
                        .peer_certificates()
                        .and_then(|c| c.first())
                        .map(|c| c.as_ref().to_vec());
                    conn(s, peer, limits, handler).await;
                }
                None => conn(stream, None, limits, handler).await,
            }
        });
    }
}

async fn conn<S, H, F>(io: S, peer: Option<Vec<u8>>, limits: Limits, handler: Arc<H>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    H: Fn(Option<Vec<u8>>, Req) -> F + Send + Sync + 'static,
    F: Future<Output = Resp> + Send + 'static,
{
    let svc = service_fn(move |req: hyper::Request<Incoming>| {
        let handler = handler.clone();
        let peer = peer.clone();
        async move {
            let resp = match to_req(req, limits, peer.as_deref()).await {
                // The handler runs in its own task, so a client that closes
                // the connection does not cancel it halfway: a handler may be
                // running Eravon, which can be sending a transaction and
                // holds a per-order lock while it runs.
                Ok(r) => tokio::spawn(handler(peer, r))
                    .await
                    .unwrap_or_else(|_| Resp::error(500, "internal")),
                Err(r) => r,
            };
            Ok::<_, Infallible>(to_hyper(resp))
        }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(HEADER_READ_SECS))
        .serve_connection(TokioIo::new(io), svc)
        .await;
}

async fn to_req(
    req: hyper::Request<Incoming>,
    limits: Limits,
    peer: Option<&[u8]>,
) -> Result<Req, Resp> {
    let (parts, body) = req.into_parts();
    let header = |name: hyper::header::HeaderName| -> String {
        parts
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .chars()
            .take(200)
            .collect()
    };
    let user_agent = header(hyper::header::USER_AGENT);
    let accept_language = header(hyper::header::ACCEPT_LANGUAGE);
    let limit = (limits.gate)(parts.method.as_str(), parts.uri.path(), peer)
        .map_err(|r| r.header("connection", "close"))?;
    let read = tokio::time::timeout(limits.body_read, Limited::new(body, limit).collect())
        .await
        .map_err(|_| Resp::error(408, "body_timeout").header("connection", "close"))?;
    let body = read
        .map_err(|_| Resp::error(413, "body_too_large").header("connection", "close"))?
        .to_bytes()
        .to_vec();
    let mut r = Req::new(
        parts.method.as_str(),
        parts
            .uri
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/"),
        &body,
    );
    r.user_agent = user_agent;
    r.accept_language = accept_language;
    Ok(r)
}

fn to_hyper(r: Resp) -> hyper::Response<Full<Bytes>> {
    let mut b = hyper::Response::builder()
        .status(r.status)
        .header(hyper::header::CONTENT_TYPE, r.content_type);
    for (k, v) in r.headers {
        b = b.header(k, v);
    }
    b.body(Full::new(Bytes::from(r.body)))
        .unwrap_or_else(|_| hyper::Response::new(Full::new(Bytes::new())))
}

/// A TLS acceptor for the web listener (the dashboard's certificate).
pub fn web_tls(cert: &std::path::Path, key: &std::path::Path) -> Result<TlsAcceptor, String> {
    use rustls::pki_types::pem::PemObject as _;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert)
        .map_err(|e| format!("cannot read {}: {e}", cert.display()))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{} does not read: {e}", cert.display()))?;
    let key = PrivateKeyDer::from_pem_file(key)
        .map_err(|e| format!("{} does not read: {e}", key.display()))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| format!("TLS: {e}"))?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|e| format!("web certificate: {e}"))?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    const ANY: Limits = Limits::new(8, |_, _, _| Ok(1024));

    async fn start(limits: Limits) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve(listener, None, limits, |_, r: Req| async move {
            Resp::error(200, &format!("got {}", r.body.len()))
        }));
        addr
    }

    async fn answer(s: &mut tokio::net::TcpStream) -> String {
        let mut buf = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut buf)).await;
        String::from_utf8_lossy(&buf).into_owned()
    }

    /// Finding 4: a body sent too slowly is cut off; the connection does
    /// not stay open waiting for it.
    #[tokio::test]
    async fn a_slow_body_is_cut_off() {
        let mut l = ANY;
        l.body_read = Duration::from_millis(300);
        let addr = start(l).await;
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(b"POST /x HTTP/1.1\r\nHost: x\r\nContent-Length: 100\r\n\r\nab")
            .await
            .unwrap();
        let t = std::time::Instant::now();
        let a = answer(&mut s).await;
        assert!(a.starts_with("HTTP/1.1 408"), "{a}");
        assert!(a.contains("body_timeout"), "{a}");
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    /// Finding 4: a refused path is answered from its headers, before its
    /// (large) body is read.
    #[tokio::test]
    async fn the_gate_answers_before_the_body_is_read() {
        let addr = start(Limits::new(8, |_, p, peer| {
            if p == "/open" {
                Ok(16)
            } else if peer.is_none() {
                Err(Resp::error(401, "client_certificate_required"))
            } else {
                Ok(1 << 20)
            }
        }))
        .await;
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(b"POST /v1/report HTTP/1.1\r\nHost: x\r\nContent-Length: 8000000\r\n\r\n")
            .await
            .unwrap();
        let a = answer(&mut s).await;
        assert!(a.starts_with("HTTP/1.1 401"), "{a}");
        // A small path takes only its own small body.
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(
            b"POST /open HTTP/1.1\r\nHost: x\r\nContent-Length: 17\r\n\r\n01234567890123456",
        )
        .await
        .unwrap();
        let a = answer(&mut s).await;
        assert!(a.starts_with("HTTP/1.1 413"), "{a}");
    }

    /// Finding 4: past the cap a new connection is closed at once; once a
    /// connection ends, its slot is free again.
    #[tokio::test]
    async fn connections_past_the_cap_are_closed() {
        let addr = start(Limits::new(1, |_, _, _| Ok(16))).await;
        let held = tokio::net::TcpStream::connect(addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let _ = s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").await;
        let a = answer(&mut s).await;
        assert!(a.is_empty(), "{a}");
        drop(held);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let a = answer(&mut s).await;
        assert!(a.starts_with("HTTP/1.1 200"), "{a}");
    }

    /// A buyer who closes the page while the order step runs must not stop
    /// it halfway: the handler finishes after the connection is gone.
    #[tokio::test]
    async fn closing_the_connection_does_not_cancel_the_handler() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let f = finished.clone();
        tokio::spawn(serve(listener, None, ANY, move |_, _| {
            let f = f.clone();
            async move {
                tokio::time::sleep(Duration::from_millis(300)).await;
                f.store(true, Ordering::SeqCst);
                Resp::error(200, "done")
            }
        }));
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(b"GET /paid HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(s);
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert!(
            finished.load(Ordering::SeqCst),
            "the handler was cancelled with the connection"
        );
    }
}
