//! Small HTTP clients on top of hyper: HTTP/1.1 over any stream (TLS to the
//! control server, plain TCP to Hysteria on `127.0.0.1`), and gRPC over
//! HTTP/2 without TLS (Xray's API on a Unix socket).

use std::path::Path;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Bytes;
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, UnixStream};

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Bodies larger than this are refused.
pub const MAX_BODY: usize = 16 * 1024 * 1024;

/// One HTTP/1.1 request on `io`. The connection is closed afterwards.
pub async fn request<S>(
    io: S,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
) -> Result<Response, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .map_err(|e| format!("HTTP handshake: {e}"))?;
    let conn = tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut req = hyper::Request::builder()
        .method(method)
        .uri(path)
        .header("host", host)
        .header("connection", "close");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let has_body = body.is_some();
    if has_body {
        req = req.header("content-type", "application/json");
    }
    let req = req
        .body(Full::new(Bytes::from(body.unwrap_or_default())))
        .map_err(|e| format!("bad request: {e}"))?;
    let resp = sender
        .send_request(req)
        .await
        .map_err(|e| format!("HTTP request: {e}"))?;
    let status = resp.status().as_u16();
    let body = Limited::new(resp.into_body(), MAX_BODY)
        .collect()
        .await
        .map_err(|e| format!("HTTP body: {e}"))?
        .to_bytes()
        .to_vec();
    conn.abort();
    Ok(Response { status, body })
}

/// One HTTP/1.1 request to `127.0.0.1:<port>`.
pub async fn local_request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<Response, String> {
    let fut = async {
        let tcp = TcpStream::connect(("127.0.0.1", port))
            .await
            .map_err(|e| format!("connect: {e}"))?;
        request(tcp, method, "127.0.0.1", path, headers, body).await
    };
    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| "timed out".to_string())?
}

/// A gRPC error: the status code and message from the trailers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrpcError {
    pub code: u32,
    pub message: String,
}

impl std::fmt::Display for GrpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "gRPC status {}: {}", self.code, self.message)
    }
}

/// One unary gRPC call over HTTP/2 without TLS, to the Unix socket `sock`.
/// `path` is `/<package>.<Service>/<Method>`; `msg` the encoded request.
pub async fn grpc_call(
    sock: &Path,
    path: &str,
    msg: &[u8],
    timeout: Duration,
) -> Result<Result<Vec<u8>, GrpcError>, String> {
    // gRPC frames carry the message length in 4 bytes.
    let len = u32::try_from(msg.len()).map_err(|_| "gRPC request is too large".to_string())?;
    let fut = async {
        let stream = UnixStream::connect(sock)
            .await
            .map_err(|e| format!("connect: {e}"))?;
        let (mut sender, conn) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(stream))
                .await
                .map_err(|e| format!("HTTP/2 handshake: {e}"))?;
        let conn = tokio::spawn(async move {
            let _ = conn.await;
        });
        let mut framed = Vec::with_capacity(5 + msg.len());
        framed.push(0); // not compressed
        framed.extend_from_slice(&len.to_be_bytes());
        framed.extend_from_slice(msg);
        let req = hyper::Request::builder()
            .method("POST")
            .uri(format!("http://localhost{path}"))
            .header("content-type", "application/grpc")
            .header("te", "trailers")
            .body(Full::new(Bytes::from(framed)))
            .map_err(|e| format!("bad request: {e}"))?;
        let resp = sender
            .send_request(req)
            .await
            .map_err(|e| format!("gRPC request: {e}"))?;
        if resp.status() != hyper::StatusCode::OK {
            return Err(format!("gRPC HTTP status {}", resp.status()));
        }
        let head_status = grpc_status(resp.headers());
        let collected = Limited::new(resp.into_body(), MAX_BODY)
            .collect()
            .await
            .map_err(|e| format!("gRPC body: {e}"))?;
        let status = collected
            .trailers()
            .and_then(grpc_status)
            .or(head_status)
            .unwrap_or(GrpcError {
                code: 0,
                message: String::new(),
            });
        let body = collected.to_bytes();
        conn.abort();
        if status.code != 0 {
            return Ok(Err(status));
        }
        // One length-prefixed message; an empty body means an empty message.
        if body.is_empty() {
            return Ok(Ok(Vec::new()));
        }
        if body.len() < 5 || body[0] != 0 {
            return Err("gRPC answer is not one uncompressed message".into());
        }
        let len = u32::from_be_bytes([body[1], body[2], body[3], body[4]]) as usize;
        if body.len() < 5 + len {
            return Err("gRPC answer is cut short".into());
        }
        Ok(Ok(body[5..5 + len].to_vec()))
    };
    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| "timed out".to_string())?
}

fn grpc_status(h: &hyper::HeaderMap) -> Option<GrpcError> {
    let code = h.get("grpc-status")?.to_str().ok()?.parse().ok()?;
    let message = h
        .get("grpc-message")
        .and_then(|v| v.to_str().ok())
        .map(percent_decode)
        .unwrap_or_default();
    Some(GrpcError { code, message })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(hex) = std::str::from_utf8(&b[i + 1..i + 3])
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_grpc_messages() {
        assert_eq!(
            percent_decode("User%20x%20not%20found."),
            "User x not found."
        );
        assert_eq!(percent_decode("100%"), "100%");
    }
}
