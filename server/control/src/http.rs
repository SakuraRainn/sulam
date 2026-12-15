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

/// Serves one listener until the process ends. `handler` gets the client's
/// certificate (DER) when TLS gave one, and the request.
pub async fn serve<H, F>(
    listener: TcpListener,
    tls: Option<TlsAcceptor>,
    body_limit: usize,
    handler: H,
) where
    H: Fn(Option<Vec<u8>>, Req) -> F + Send + Sync + 'static,
    F: Future<Output = Resp> + Send + 'static,
{
    let handler = Arc::new(handler);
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
        let handler = handler.clone();
        let tls = tls.clone();
        tokio::spawn(async move {
            match tls {
                Some(acc) => {
                    let Ok(Ok(s)) =
                        tokio::time::timeout(Duration::from_secs(10), acc.accept(stream)).await
                    else {
                        return;
                    };
                    let peer = s
                        .get_ref()
                        .1
                        .peer_certificates()
                        .and_then(|c| c.first())
                        .map(|c| c.as_ref().to_vec());
                    conn(s, peer, body_limit, handler).await;
                }
                None => conn(stream, None, body_limit, handler).await,
            }
        });
    }
}

async fn conn<S, H, F>(io: S, peer: Option<Vec<u8>>, body_limit: usize, handler: Arc<H>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    H: Fn(Option<Vec<u8>>, Req) -> F + Send + Sync + 'static,
    F: Future<Output = Resp> + Send + 'static,
{
    let svc = service_fn(move |req: hyper::Request<Incoming>| {
        let handler = handler.clone();
        let peer = peer.clone();
        async move {
            let resp = match to_req(req, body_limit).await {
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
        .header_read_timeout(Duration::from_secs(15))
        .serve_connection(TokioIo::new(io), svc)
        .await;
}

async fn to_req(req: hyper::Request<Incoming>, limit: usize) -> Result<Req, Resp> {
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
    let body = Limited::new(body, limit)
        .collect()
        .await
        .map_err(|_| Resp::error(413, "body_too_large"))?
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
    use tokio::io::AsyncWriteExt as _;

    /// A buyer who closes the page while the order step runs must not stop
    /// it halfway: the handler finishes after the connection is gone.
    #[tokio::test]
    async fn closing_the_connection_does_not_cancel_the_handler() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let f = finished.clone();
        tokio::spawn(serve(listener, None, 1024, move |_, _| {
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
