//! The node's own site (docs/design/node.md, "Looking like an ordinary
//! website"): HTTPS on `127.0.0.1:<site port>`, where Reality and Hysteria
//! pass every probe that is not a valid client; and plain HTTP on port 80,
//! which answers ACME HTTP-01 challenges and redirects everything else to
//! `https://<domain>`.
//!
//! - TLS 1.3 only, ALPN `h2` and `http/1.1`, with the node's Let's Encrypt
//!   certificate. A new certificate is taken in process ([`CertStore`]):
//!   the next handshake uses it.
//! - Static files from the operator's folder, or a plain placeholder page.
//!   A request path is decoded and split into segments; `..`, segments
//!   starting with `.`, backslashes and NUL bytes are refused (404), and the
//!   file found must still lie inside the folder once every symlink is
//!   resolved, so a symlink cannot lead out of it.
//! - No `Server` header, and nothing that names Sulam or a proxy. HTTPS
//!   answers carry `Alt-Svc: h3=":443"; ma=86400`, as a site behind a
//!   QUIC-capable server would.
//! - G6: no access log of any kind. Neither server keeps or logs a peer
//!   address, a requested path or a header; errors are dropped unlogged.

use std::convert::Infallible;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use std::time::Duration;

use hyper::body::{Body, Bytes, Frame, Incoming};
use hyper::header::{self, HeaderValue};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use rustls::ServerConfig;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use crate::acme::Challenges;
use crate::tlsconf;

/// What every HTTPS answer advertises: HTTP/3 on 443 (Hysteria's port).
pub const ALT_SVC: &str = "h3=\":443\"; ma=86400";
/// How long a client may take to send its request head.
const HEADER_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a TLS handshake may take.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
/// Bytes read from a file per body frame.
const CHUNK: usize = 64 * 1024;

// ---------------------------------------------------------------------------
// The certificate, replaced in process.
// ---------------------------------------------------------------------------

/// The node's current certificate. Empty until the first one is in place:
/// handshakes fail until then.
#[derive(Debug, Default)]
pub struct CertStore {
    current: RwLock<Option<Arc<CertifiedKey>>>,
}

impl CertStore {
    /// Takes a new certificate chain and key (PEM); the next handshake uses
    /// them.
    pub fn set_pem(&self, chain_pem: &str, key_pem: &str) -> Result<(), String> {
        let ck = certified_key(chain_pem, key_pem)?;
        *self.current.write().unwrap() = Some(Arc::new(ck));
        Ok(())
    }

    pub fn is_set(&self) -> bool {
        self.current.read().unwrap().is_some()
    }
}

impl ResolvesServerCert for CertStore {
    /// One certificate, whatever server name was asked for (or none: the
    /// masquerade of Hysteria connects to `127.0.0.1` without one).
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.current.read().unwrap().clone()
    }
}

/// A chain and its key, checked to belong together.
pub fn certified_key(chain_pem: &str, key_pem: &str) -> Result<CertifiedKey, String> {
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(chain_pem.as_bytes())
        .collect::<Result<_, _>>()
        .map_err(|_| "the certificate chain is not PEM".to_string())?;
    if chain.is_empty() {
        return Err("the certificate chain is empty".into());
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|_| "the certificate key is not PEM".to_string())?;
    CertifiedKey::from_der(chain, key, &tlsconf::provider())
        .map_err(|e| format!("the certificate and its key do not fit: {e}"))
}

/// TLS 1.3 only, ALPN `h2` then `http/1.1`.
pub fn server_config(certs: Arc<CertStore>) -> Result<Arc<ServerConfig>, String> {
    let mut cfg = ServerConfig::builder_with_provider(tlsconf::provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_cert_resolver(certs);
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

// ---------------------------------------------------------------------------
// What is served.
// ---------------------------------------------------------------------------

/// The site's content.
#[derive(Debug, Clone)]
pub enum Content {
    /// The operator's folder, resolved (no symlink left in the path).
    Folder(PathBuf),
    /// The placeholder page (Sepolia, when the operator gives no site).
    Placeholder(Bytes),
}

impl Content {
    /// The operator's folder, or the placeholder page named `name`.
    pub fn new(folder: Option<&str>, name: &str) -> Result<Content, String> {
        match folder {
            Some(f) => {
                let dir = std::fs::canonicalize(f)
                    .map_err(|e| format!("the site folder {f} cannot be read: {e}"))?;
                if !dir.is_dir() {
                    return Err(format!("the site folder {f} is not a folder"));
                }
                Ok(Content::Folder(dir))
            }
            None => Ok(Content::Placeholder(Bytes::from(placeholder(name)))),
        }
    }
}

/// A plain page for a site that has no content yet. It names only the site.
pub fn placeholder(name: &str) -> String {
    let n = html_escape(name);
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{n}</title>\n</head>\n<body>\n<h1>{n}</h1>\n\
         <p>This site is being set up. Please come back later.</p>\n</body>\n</html>\n"
    )
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

const NOT_FOUND: &str = "<!DOCTYPE html>\n<html>\n<head><title>404 Not Found</title></head>\n\
                         <body>\n<h1>Not Found</h1>\n\
                         <p>The requested page was not found on this server.</p>\n\
                         </body>\n</html>\n";

/// Where a request path leads in a folder.
#[derive(Debug, PartialEq, Eq)]
pub enum Resolved {
    File(PathBuf),
    /// A folder asked for without the final `/`: redirect to this path.
    AddSlash(String),
    NotFound,
}

/// Decodes `%XX`; `None` on a bad escape or a result that is not UTF-8.
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The segments of a request path, or `None` if it is refused.
pub fn segments(path: &str) -> Option<Vec<String>> {
    if !path.starts_with('/') {
        return None;
    }
    let decoded = percent_decode(path)?;
    if decoded.contains('\0') || decoded.contains('\\') {
        return None;
    }
    let mut out = Vec::new();
    for seg in decoded.split('/') {
        match seg {
            "" | "." => continue,
            // No climbing out, and no hidden files (`.git`, `.htpasswd`).
            s if s.starts_with('.') => return None,
            s => out.push(s.to_owned()),
        }
    }
    Some(out)
}

/// Resolves `path` (the request's, still percent-encoded) inside `root`
/// (already canonical). The result lies inside `root` after every symlink is
/// followed; a folder gives its `index.html`.
pub fn resolve(root: &Path, path: &str) -> Resolved {
    let Some(segs) = segments(path) else {
        return Resolved::NotFound;
    };
    let mut candidate = root.to_path_buf();
    for s in &segs {
        candidate.push(s);
    }
    let inside = |p: &Path| -> Option<PathBuf> {
        let real = std::fs::canonicalize(p).ok()?;
        real.starts_with(root).then_some(real)
    };
    let Some(real) = inside(&candidate) else {
        return Resolved::NotFound;
    };
    if real.is_dir() {
        if !path.ends_with('/') {
            return Resolved::AddSlash(format!("{path}/"));
        }
        return match inside(&real.join("index.html")) {
            Some(index) if index.is_file() => Resolved::File(index),
            _ => Resolved::NotFound,
        };
    }
    if real.is_file() {
        Resolved::File(real)
    } else {
        Resolved::NotFound
    }
}

/// The content type for a file name.
pub fn content_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "txt" | "text" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "xml" => "application/xml",
        "rss" => "application/rss+xml",
        "atom" => "application/atom+xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "pdf" => "application/pdf",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "tar" => "application/x-tar",
        _ => "application/octet-stream",
    }
}

// ---------------------------------------------------------------------------
// Response bodies: in memory, or read from a file in chunks.
// ---------------------------------------------------------------------------

pub enum SiteBody {
    Bytes(Option<Bytes>),
    File(tokio::fs::File, Vec<u8>),
}

impl SiteBody {
    pub fn bytes(b: impl Into<Bytes>) -> SiteBody {
        SiteBody::Bytes(Some(b.into()))
    }

    pub fn empty() -> SiteBody {
        SiteBody::Bytes(None)
    }
}

impl Body for SiteBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        match self.get_mut() {
            SiteBody::Bytes(b) => Poll::Ready(b.take().map(|b| Ok(Frame::data(b)))),
            SiteBody::File(f, buf) => {
                buf.resize(CHUNK, 0);
                let mut rb = ReadBuf::new(buf);
                match Pin::new(f).poll_read(cx, &mut rb) {
                    Poll::Pending => Poll::Pending,
                    Poll::Ready(Err(e)) => Poll::Ready(Some(Err(e))),
                    Poll::Ready(Ok(())) if rb.filled().is_empty() => Poll::Ready(None),
                    Poll::Ready(Ok(())) => {
                        Poll::Ready(Some(Ok(Frame::data(Bytes::copy_from_slice(rb.filled())))))
                    }
                }
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        matches!(self, SiteBody::Bytes(None))
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        match self {
            SiteBody::Bytes(Some(b)) => hyper::body::SizeHint::with_exact(b.len() as u64),
            SiteBody::Bytes(None) => hyper::body::SizeHint::with_exact(0),
            SiteBody::File(..) => hyper::body::SizeHint::default(),
        }
    }
}

fn response(status: StatusCode, ctype: &str, body: SiteBody) -> Response<SiteBody> {
    let mut r = Response::new(body);
    *r.status_mut() = status;
    if let Ok(v) = HeaderValue::from_str(ctype) {
        r.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    r
}

fn not_found(head: bool) -> Response<SiteBody> {
    let body = if head {
        SiteBody::empty()
    } else {
        SiteBody::bytes(NOT_FOUND)
    };
    let mut r = response(StatusCode::NOT_FOUND, "text/html; charset=utf-8", body);
    r.headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(NOT_FOUND.len()));
    r
}

/// The answer of the HTTPS site to one request.
pub async fn answer(content: &Content, method: &Method, path: &str) -> Response<SiteBody> {
    let mut r = answer_inner(content, method, path).await;
    r.headers_mut()
        .insert(header::ALT_SVC, HeaderValue::from_static(ALT_SVC));
    r
}

async fn answer_inner(content: &Content, method: &Method, path: &str) -> Response<SiteBody> {
    let head = method == Method::HEAD;
    if method != Method::GET && !head {
        let mut r = response(
            StatusCode::METHOD_NOT_ALLOWED,
            "text/plain; charset=utf-8",
            SiteBody::empty(),
        );
        r.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        r.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(0));
        return r;
    }
    let root = match content {
        Content::Placeholder(page) => {
            if path == "/" || path == "/index.html" {
                let len = page.len();
                let body = if head {
                    SiteBody::empty()
                } else {
                    SiteBody::Bytes(Some(page.clone()))
                };
                let mut r = response(StatusCode::OK, "text/html; charset=utf-8", body);
                r.headers_mut()
                    .insert(header::CONTENT_LENGTH, HeaderValue::from(len));
                return r;
            }
            return not_found(head);
        }
        Content::Folder(root) => root.clone(),
    };
    let p = path.to_owned();
    let resolved = tokio::task::spawn_blocking(move || resolve(&root, &p))
        .await
        .unwrap_or(Resolved::NotFound);
    match resolved {
        Resolved::NotFound => not_found(head),
        Resolved::AddSlash(to) => {
            let mut r = response(
                StatusCode::MOVED_PERMANENTLY,
                "text/plain; charset=utf-8",
                SiteBody::empty(),
            );
            if let Ok(v) = HeaderValue::from_str(&to) {
                r.headers_mut().insert(header::LOCATION, v);
            }
            r.headers_mut()
                .insert(header::CONTENT_LENGTH, HeaderValue::from(0));
            r
        }
        Resolved::File(file) => {
            let Ok(f) = tokio::fs::File::open(&file).await else {
                return not_found(head);
            };
            let Ok(meta) = f.metadata().await else {
                return not_found(head);
            };
            let body = if head {
                SiteBody::empty()
            } else {
                SiteBody::File(f, Vec::new())
            };
            let mut r = response(StatusCode::OK, content_type(&file), body);
            r.headers_mut()
                .insert(header::CONTENT_LENGTH, HeaderValue::from(meta.len()));
            r
        }
    }
}

// ---------------------------------------------------------------------------
// Port 80: ACME challenges, and a redirect to https:// for the rest.
// ---------------------------------------------------------------------------

/// The path prefix of HTTP-01 challenges (RFC 8555, 8.3).
pub const CHALLENGE_PREFIX: &str = "/.well-known/acme-challenge/";

/// The answer on port 80: the key authorization for a known challenge
/// token, else a redirect to the same path on `https://<domain>`. Tokens
/// come from `challenges` (sulam-node's own orders) or, for someone else's
/// order on this server, from a file named after the token in
/// `challenge_dir` (the installer renewing the dashboard's certificate).
pub fn answer_plain(
    domain: &str,
    challenges: &Challenges,
    challenge_dir: &Path,
    method: &Method,
    path_and_query: &str,
) -> Response<SiteBody> {
    let head = method == Method::HEAD;
    let path = path_and_query.split('?').next().unwrap_or("");
    if (method == Method::GET || head)
        && let Some(token) = path.strip_prefix(CHALLENGE_PREFIX)
    {
        let found = if crate::acme::token_ok(token) {
            challenges
                .get(token)
                .or_else(|| crate::acme::read_challenge_file(challenge_dir, token))
        } else {
            None
        };
        return match found {
            Some(auth) => {
                let len = auth.len();
                let body = if head {
                    SiteBody::empty()
                } else {
                    SiteBody::bytes(auth)
                };
                let mut r = response(StatusCode::OK, "application/octet-stream", body);
                r.headers_mut()
                    .insert(header::CONTENT_LENGTH, HeaderValue::from(len));
                r
            }
            None => not_found(head),
        };
    }
    let target = if path_and_query.starts_with('/') {
        path_and_query
    } else {
        "/"
    };
    let location = format!("https://{domain}{target}");
    let mut r = response(
        StatusCode::MOVED_PERMANENTLY,
        "text/html; charset=utf-8",
        SiteBody::empty(),
    );
    match HeaderValue::from_str(&location) {
        Ok(v) => {
            r.headers_mut().insert(header::LOCATION, v);
        }
        Err(_) => {
            r.headers_mut().insert(
                header::LOCATION,
                HeaderValue::from_str(&format!("https://{domain}/"))
                    .unwrap_or(HeaderValue::from_static("/")),
            );
        }
    }
    r.headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(0));
    r
}

// ---------------------------------------------------------------------------
// The servers.
// ---------------------------------------------------------------------------

/// Serves HTTPS on `listener` until the task is dropped. Each connection's
/// peer address is dropped unread.
pub async fn serve_https(listener: TcpListener, tls: Arc<ServerConfig>, content: Arc<Content>) {
    let acceptor = TlsAcceptor::from(tls);
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let acceptor = acceptor.clone();
        let content = content.clone();
        tokio::spawn(async move {
            let Ok(Ok(tls)) =
                tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await
            else {
                return;
            };
            let h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2");
            let svc = service_fn(move |req: Request<Incoming>| {
                let content = content.clone();
                async move {
                    let path = req.uri().path().to_owned();
                    Ok::<_, Infallible>(answer(&content, req.method(), &path).await)
                }
            });
            let io = TokioIo::new(tls);
            if h2 {
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .timer(TokioTimer::new())
                    .serve_connection(io, svc)
                    .await;
            } else {
                let _ = hyper::server::conn::http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(HEADER_TIMEOUT)
                    .serve_connection(io, svc)
                    .await;
            }
        });
    }
}

/// Serves plain HTTP (port 80) on `listeners` until the task is dropped.
pub async fn serve_plain(
    listeners: Vec<TcpListener>,
    domain: String,
    challenges: Challenges,
    challenge_dir: PathBuf,
) {
    let mut tasks = Vec::new();
    for listener in listeners {
        let (domain, challenges, dir) = (domain.clone(), challenges.clone(), challenge_dir.clone());
        tasks.push(tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let (domain, challenges, dir) = (domain.clone(), challenges.clone(), dir.clone());
                tokio::spawn(async move {
                    let svc = service_fn(move |req: Request<Incoming>| {
                        let pq = req
                            .uri()
                            .path_and_query()
                            .map(|p| p.as_str().to_owned())
                            .unwrap_or_else(|| "/".into());
                        let r = answer_plain(&domain, &challenges, &dir, req.method(), &pq);
                        std::future::ready(Ok::<_, Infallible>(r))
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(HEADER_TIMEOUT)
                        .serve_connection(TokioIo::new(stream), svc)
                        .await;
                });
            }
        }));
    }
    // The listeners' tasks end when this one is dropped (aborted).
    struct AbortAll(Vec<tokio::task::JoinHandle<()>>);
    impl Drop for AbortAll {
        fn drop(&mut self) {
            for t in &self.0 {
                t.abort();
            }
        }
    }
    let _guard = AbortAll(tasks);
    std::future::pending::<()>().await
}

/// Binds port `port` on every address: IPv6 (which on Linux also takes IPv4
/// unless `bindv6only` is set) and IPv4; one of the two is enough. With
/// `listen` (tests), on that address only.
pub async fn bind_plain(listen: Option<&str>, port: u16) -> io::Result<Vec<TcpListener>> {
    if let Some(l) = listen {
        let ip: std::net::IpAddr = l
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse()
            .map_err(|_| io::Error::other("listen is not an address"))?;
        return Ok(vec![TcpListener::bind((ip, port)).await?]);
    }
    let mut out = Vec::new();
    let mut last = None;
    for addr in [
        std::net::SocketAddr::from(([0u16; 8], port)),
        std::net::SocketAddr::from(([0u8; 4], port)),
    ] {
        match TcpListener::bind(addr).await {
            Ok(l) => out.push(l),
            Err(e) => last = Some(e),
        }
    }
    match (out.is_empty(), last) {
        (true, Some(e)) => Err(e),
        _ => Ok(out),
    }
}

/// Binds the local site on `127.0.0.1:<port>`.
pub async fn bind_https(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind(std::net::SocketAddr::from(([127, 0, 0, 1], port))).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt as _;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sulam-site-{tag}-{}", crate::util::uuid_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A folder with an index, a page, a sub folder, a hidden file, and
    /// symlinks: one inside, one out of the folder.
    fn folder() -> (PathBuf, PathBuf) {
        let base = tmp("folder");
        let site = base.join("site");
        std::fs::create_dir_all(site.join("docs")).unwrap();
        std::fs::write(site.join("index.html"), "<h1>home</h1>").unwrap();
        std::fs::write(site.join("a b.css"), "body{}").unwrap();
        std::fs::write(site.join("docs/index.html"), "docs").unwrap();
        std::fs::write(site.join("docs/x.png"), [0x89, b'P']).unwrap();
        std::fs::write(site.join(".secret"), "no").unwrap();
        std::fs::write(base.join("outside.txt"), "outside").unwrap();
        std::os::unix::fs::symlink(base.join("outside.txt"), site.join("leak.txt")).unwrap();
        std::os::unix::fs::symlink(&base, site.join("up")).unwrap();
        std::os::unix::fs::symlink(site.join("docs/x.png"), site.join("in.png")).unwrap();
        let root = std::fs::canonicalize(&site).unwrap();
        (base, root)
    }

    #[test]
    fn paths_resolve_inside_the_folder_only() {
        let (base, root) = folder();
        let f = |p: &str| resolve(&root, p);
        assert_eq!(f("/"), Resolved::File(root.join("index.html")));
        assert_eq!(f("/index.html"), Resolved::File(root.join("index.html")));
        assert_eq!(f("/a%20b.css"), Resolved::File(root.join("a b.css")));
        assert_eq!(f("/docs"), Resolved::AddSlash("/docs/".into()));
        assert_eq!(f("/docs/"), Resolved::File(root.join("docs/index.html")));
        assert_eq!(f("/docs/./x.png"), Resolved::File(root.join("docs/x.png")));
        assert_eq!(f("//docs//x.png"), Resolved::File(root.join("docs/x.png")));
        // A symlink inside the folder is followed.
        assert_eq!(f("/in.png"), Resolved::File(root.join("docs/x.png")));
        // Traversal, encoded or not, hidden files, NUL and backslashes.
        for bad in [
            "/../outside.txt",
            "/docs/../../outside.txt",
            "/%2e%2e/outside.txt",
            "/%2E%2E%2Foutside.txt",
            "/docs/..%2f..%2foutside.txt",
            "/.secret",
            "/%2esecret",
            "/a%00b",
            "/..\\outside.txt",
            "/%5c..%5coutside.txt",
            "/bad%zz",
            "/%ff%fe",
            "relative",
            "",
        ] {
            assert_eq!(f(bad), Resolved::NotFound, "{bad}");
        }
        // Symlinks out of the folder are refused.
        assert_eq!(f("/leak.txt"), Resolved::NotFound);
        assert_eq!(f("/up/outside.txt"), Resolved::NotFound);
        assert_eq!(f("/up/"), Resolved::NotFound);
        assert_eq!(f("/missing.html"), Resolved::NotFound);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn content_types() {
        let t = |n: &str| content_type(Path::new(n));
        assert_eq!(t("a.html"), "text/html; charset=utf-8");
        assert_eq!(t("A.HTM"), "text/html; charset=utf-8");
        assert_eq!(t("s.css"), "text/css; charset=utf-8");
        assert_eq!(t("x.js"), "text/javascript; charset=utf-8");
        assert_eq!(t("i.png"), "image/png");
        assert_eq!(t("i.svg"), "image/svg+xml");
        assert_eq!(t("f.woff2"), "font/woff2");
        assert_eq!(t("noext"), "application/octet-stream");
        assert_eq!(t("x.tar.gz"), "application/gzip");
    }

    async fn body(r: Response<SiteBody>) -> (StatusCode, hyper::HeaderMap, Vec<u8>) {
        let (parts, body) = r.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes().to_vec();
        (parts.status, parts.headers, bytes)
    }

    /// Headers that would name the software behind the site.
    fn names_nothing(h: &hyper::HeaderMap) {
        assert!(h.get(header::SERVER).is_none());
        assert!(h.get("x-powered-by").is_none());
        assert!(h.get(header::VIA).is_none());
        for (k, v) in h {
            let text = format!("{k}: {}", v.to_str().unwrap_or("")).to_ascii_lowercase();
            for word in ["sulam", "xray", "hysteria", "reality", "proxy"] {
                assert!(!text.contains(word), "{text}");
            }
        }
    }

    #[tokio::test]
    async fn the_site_answers_files_404_and_alt_svc() {
        let (base, root) = folder();
        let c = Content::Folder(root);
        let (s, h, b) = body(answer(&c, &Method::GET, "/").await).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(b, b"<h1>home</h1>");
        assert_eq!(h[header::CONTENT_TYPE], "text/html; charset=utf-8");
        assert_eq!(h[header::CONTENT_LENGTH], "13");
        assert_eq!(h[header::ALT_SVC], "h3=\":443\"; ma=86400");
        names_nothing(&h);

        let (s, h, b) = body(answer(&c, &Method::HEAD, "/docs/x.png").await).await;
        assert_eq!((s, b.len()), (StatusCode::OK, 0));
        assert_eq!(h[header::CONTENT_TYPE], "image/png");
        assert_eq!(h[header::CONTENT_LENGTH], "2");

        let (s, h, b) = body(answer(&c, &Method::GET, "/../outside.txt").await).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert!(String::from_utf8(b).unwrap().contains("Not Found"));
        assert_eq!(h[header::ALT_SVC], "h3=\":443\"; ma=86400");
        names_nothing(&h);

        let (s, h, _) = body(answer(&c, &Method::GET, "/docs").await).await;
        assert_eq!(s, StatusCode::MOVED_PERMANENTLY);
        assert_eq!(h[header::LOCATION], "/docs/");

        let (s, h, _) = body(answer(&c, &Method::POST, "/").await).await;
        assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(h[header::ALLOW], "GET, HEAD");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[tokio::test]
    async fn the_placeholder_names_only_the_site() {
        let c = Content::new(None, "Owl <Notes>").unwrap();
        let (s, h, b) = body(answer(&c, &Method::GET, "/").await).await;
        assert_eq!(s, StatusCode::OK);
        let page = String::from_utf8(b).unwrap();
        assert!(page.contains("<title>Owl &lt;Notes&gt;</title>"), "{page}");
        for word in ["sulam", "xray", "hysteria", "proxy", "vpn"] {
            assert!(!page.to_ascii_lowercase().contains(word), "{page}");
        }
        names_nothing(&h);
        let (s, _, _) = body(answer(&c, &Method::GET, "/other").await).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }

    /// Accepts any server certificate and keeps the last one seen.
    #[derive(Debug, Default)]
    struct Seen(std::sync::Mutex<Vec<u8>>);

    impl rustls::client::danger::ServerCertVerifier for Seen {
        fn verify_server_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &rustls::pki_types::ServerName<'_>,
            _: &[u8],
            _: rustls::pki_types::UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            *self.0.lock().unwrap() = end_entity.to_vec();
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            tlsconf::provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    fn client(seen: Arc<Seen>, alpn: &[&[u8]], tls12_only: bool) -> tokio_rustls::TlsConnector {
        let versions: &[&'static rustls::SupportedProtocolVersion] = if tls12_only {
            &[&rustls::version::TLS12]
        } else {
            &[&rustls::version::TLS13]
        };
        let mut cfg = rustls::ClientConfig::builder_with_provider(tlsconf::provider())
            .with_protocol_versions(versions)
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(seen)
            .with_no_client_auth();
        cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
        tokio_rustls::TlsConnector::from(Arc::new(cfg))
    }

    fn leaf_der(chain_pem: &str) -> Vec<u8> {
        CertificateDer::pem_slice_iter(chain_pem.as_bytes())
            .next()
            .unwrap()
            .unwrap()
            .to_vec()
    }

    #[tokio::test]
    async fn https_is_tls13_with_alpn_and_takes_a_new_certificate_in_process() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let (chain_a, key_a) = crate::testutil::site_cert("n1.example.org");
        let (chain_b, key_b) = crate::testutil::site_cert("n1.example.org");
        let certs = Arc::new(CertStore::default());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let content = Arc::new(Content::new(None, "Notes").unwrap());
        let server = tokio::spawn(serve_https(
            listener,
            server_config(certs.clone()).unwrap(),
            content,
        ));
        let name = rustls::pki_types::ServerName::try_from("n1.example.org").unwrap();
        let connect = |alpn: &'static [&'static [u8]], tls12: bool| {
            let seen = Arc::new(Seen::default());
            let c = client(seen.clone(), alpn, tls12);
            let name = name.clone();
            async move {
                let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
                c.connect(name, tcp).await.map(|s| (s, seen))
            }
        };

        // No certificate yet: no handshake.
        assert!(!certs.is_set());
        assert!(connect(&[b"http/1.1"], false).await.is_err());

        certs.set_pem(&chain_a, &key_a).unwrap();
        let (mut tls, seen) = connect(&[b"http/1.1"], false).await.unwrap();
        assert_eq!(*seen.0.lock().unwrap(), leaf_der(&chain_a));
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
        tls.write_all(b"GET / HTTP/1.1\r\nHost: n1.example.org\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut out = Vec::new();
        let _ = tls.read_to_end(&mut out).await;
        let text = String::from_utf8_lossy(&out).to_ascii_lowercase();
        assert!(text.starts_with("http/1.1 200 ok\r\n"), "{text}");
        assert!(
            text.contains("\r\nalt-svc: h3=\":443\"; ma=86400\r\n"),
            "{text}"
        );
        assert!(!text.contains("\r\nserver:"), "{text}");
        assert!(text.contains("<title>notes</title>"), "{text}");

        // h2 is offered first.
        let (tls, _) = connect(&[b"h2", b"http/1.1"], false).await.unwrap();
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
        // TLS 1.2 is refused.
        assert!(connect(&[b"http/1.1"], true).await.is_err());

        // A renewed certificate is used by the next handshake.
        certs.set_pem(&chain_b, &key_b).unwrap();
        let (_, seen) = connect(&[b"http/1.1"], false).await.unwrap();
        assert_eq!(*seen.0.lock().unwrap(), leaf_der(&chain_b));
        // A chain with the wrong key is refused, and the last good one stays.
        assert!(certs.set_pem(&chain_a, &key_b).is_err());
        let (_, seen) = connect(&[b"http/1.1"], false).await.unwrap();
        assert_eq!(*seen.0.lock().unwrap(), leaf_der(&chain_b));
        server.abort();
    }

    #[tokio::test]
    async fn port_80_answers_challenges_and_redirects_the_rest() {
        let dir = tmp("challenges");
        let ch = Challenges::default();
        ch.insert("tok-own_1".into(), "tok-own_1.thumb".into());
        std::fs::write(dir.join("tok-file"), "tok-file.thumb").unwrap();
        std::fs::write(dir.parent().unwrap().join("passwd"), "x").unwrap();
        let plain = |m: Method, p: &str| answer_plain("n1.example.org", &ch, &dir, &m, p);

        let (s, h, b) = body(plain(Method::GET, "/.well-known/acme-challenge/tok-own_1")).await;
        assert_eq!((s, b.as_slice()), (StatusCode::OK, &b"tok-own_1.thumb"[..]));
        names_nothing(&h);
        // A token someone else on this server put in the shared folder.
        let (s, _, b) = body(plain(Method::GET, "/.well-known/acme-challenge/tok-file")).await;
        assert_eq!((s, b.as_slice()), (StatusCode::OK, &b"tok-file.thumb"[..]));
        // Unknown tokens, and names that are not tokens, are 404.
        for p in [
            "/.well-known/acme-challenge/nope",
            "/.well-known/acme-challenge/",
            "/.well-known/acme-challenge/../passwd",
            "/.well-known/acme-challenge/..%2fpasswd",
            "/.well-known/acme-challenge/a.b",
        ] {
            let (s, _, _) = body(plain(Method::GET, p)).await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{p}");
        }
        // Everything else goes to https:// on the node's domain.
        let (s, h, b) = body(plain(Method::GET, "/docs/a?x=1")).await;
        assert_eq!(s, StatusCode::MOVED_PERMANENTLY);
        assert_eq!(h[header::LOCATION], "https://n1.example.org/docs/a?x=1");
        assert!(b.is_empty());
        names_nothing(&h);
        assert!(h.get(header::ALT_SVC).is_none());
        let (_, h, _) = body(plain(Method::GET, "/")).await;
        assert_eq!(h[header::LOCATION], "https://n1.example.org/");
        let (s, h, _) = body(plain(Method::POST, "/.well-known/acme-challenge/tok-own_1")).await;
        assert_eq!(s, StatusCode::MOVED_PERMANENTLY);
        assert_eq!(
            h[header::LOCATION],
            "https://n1.example.org/.well-known/acme-challenge/tok-own_1"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
