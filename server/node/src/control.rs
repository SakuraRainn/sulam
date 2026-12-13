//! Calls to the control server's management API, `/v1/`
//! (docs/design/protocol.md#messages). The node always dials; one TLS
//! connection per request.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sulam_core::protocol::{
    ERROR_NODE_REMOVED, ErrorBody, JoinRequest, JoinResponse, PATH_JOIN, PATH_RENEW, PATH_REPORT,
    PATH_STATE, RenewRequest, RenewResponse, Report, StateResponse,
};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::http;
use crate::tlsconf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// `403 {"error":"node_removed"}`: wipe and stop.
    NodeRemoved,
    /// Any other answer that is not 200.
    Refused { status: u16, code: String },
    /// Could not connect, TLS failed, timed out, or the answer was not valid.
    Net(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::NodeRemoved => f.write_str("the control server removed this node"),
            CallError::Refused { status, code } => {
                write!(f, "the control server answered {status} ({code})")
            }
            CallError::Net(e) => write!(f, "cannot reach the control server: {e}"),
        }
    }
}

/// Time for a request that is not a long poll.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The control server answers a long poll within 30 s; allow for the network.
pub const POLL_TIMEOUT: Duration = Duration::from_secs(75);

async fn call(
    addr: &str,
    server_name: ServerName<'static>,
    tls: Arc<ClientConfig>,
    method: &str,
    path: &str,
    body: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<Vec<u8>, CallError> {
    let fut = async {
        let tcp = TcpStream::connect(addr)
            .await
            .map_err(|e| CallError::Net(format!("connect: {e}")))?;
        let _ = tcp.set_nodelay(true);
        let stream = TlsConnector::from(tls)
            .connect(server_name, tcp)
            .await
            .map_err(|e| CallError::Net(format!("TLS: {e}")))?;
        http::request(stream, method, addr, path, &[], body)
            .await
            .map_err(CallError::Net)
    };
    let resp = tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| CallError::Net("timed out".into()))??;
    if resp.status == 200 {
        return Ok(resp.body);
    }
    let code = serde_json::from_slice::<ErrorBody>(&resp.body)
        .map(|e| e.error)
        .unwrap_or_default();
    if resp.status == 403 && code == ERROR_NODE_REMOVED {
        return Err(CallError::NodeRemoved);
    }
    Err(CallError::Refused {
        status: resp.status,
        code,
    })
}

fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, CallError> {
    serde_json::from_slice(body).map_err(|e| CallError::Net(format!("bad answer: {e}")))
}

fn encode<T: Serialize>(v: &T) -> Vec<u8> {
    serde_json::to_vec(v).expect("protocol types serialize")
}

/// `POST /v1/join`, without a client certificate. `tls` is
/// [`tlsconf::join_config`], pinned to the token's CA fingerprint.
pub async fn join(
    addr: &str,
    tls: Arc<ClientConfig>,
    req: &JoinRequest,
) -> Result<JoinResponse, CallError> {
    let name = tlsconf::server_name(addr).map_err(CallError::Net)?;
    let body = call(
        addr,
        name,
        tls,
        "POST",
        PATH_JOIN,
        Some(encode(req)),
        CALL_TIMEOUT,
    )
    .await?;
    decode(&body)
}

/// The management channel after join (mutual TLS).
pub struct Control {
    addr: String,
    server_name: ServerName<'static>,
    tls: RwLock<Arc<ClientConfig>>,
}

impl Control {
    pub fn new(addr: &str, tls: Arc<ClientConfig>) -> Result<Control, String> {
        Ok(Control {
            addr: addr.to_owned(),
            server_name: tlsconf::server_name(addr)?,
            tls: RwLock::new(tls),
        })
    }

    /// After a renewal: use the new certificate from now on.
    pub fn set_tls(&self, tls: Arc<ClientConfig>) {
        *self.tls.write().unwrap() = tls;
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<Vec<u8>>,
        timeout: Duration,
    ) -> Result<Vec<u8>, CallError> {
        let tls = self.tls.read().unwrap().clone();
        call(
            &self.addr,
            self.server_name.clone(),
            tls,
            method,
            path,
            body,
            timeout,
        )
        .await
    }

    /// `GET /v1/state?since=<rev>`: answers on a change or after 30 s.
    pub async fn state(&self, since: u64) -> Result<StateResponse, CallError> {
        let path = format!("{PATH_STATE}?since={since}");
        let body = self.call("GET", &path, None, POLL_TIMEOUT).await?;
        decode(&body)
    }

    /// `POST /v1/report`.
    pub async fn report(&self, report: &Report) -> Result<(), CallError> {
        self.call("POST", PATH_REPORT, Some(encode(report)), CALL_TIMEOUT)
            .await
            .map(|_| ())
    }

    /// `POST /v1/renew` with a request for a new key.
    pub async fn renew(&self, csr: &str) -> Result<RenewResponse, CallError> {
        let req = RenewRequest {
            csr: csr.to_owned(),
        };
        let body = self
            .call("POST", PATH_RENEW, Some(encode(&req)), CALL_TIMEOUT)
            .await?;
        decode(&body)
    }
}
