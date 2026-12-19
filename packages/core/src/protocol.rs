//! Wire types and shared logic of the control ↔ node protocol, `/v1/`
//! (docs/design/protocol.md).
//!
//! G6: no type here has a field for a buyer's address, a destination, a
//! DNS query or a time per connection. The only host in any message is the
//! node's own, in [`Endpoints`]. See
//! docs/design/protocol.md#what-crosses-and-what-is-stored-g6; the test
//! `g6_no_address_outside_endpoints` checks it.
//!
//! Unknown fields are ignored when decoding (serde's default), so a field
//! can be added without a new version (docs/design/protocol.md#transport).
//! Byte counts are `u64`; times are Unix seconds (UTC) as `i64`.

use std::collections::BTreeMap;
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};

/// Paths of the management API.
pub const PATH_JOIN: &str = "/v1/join";
pub const PATH_RENEW: &str = "/v1/renew";
/// `GET /v1/state?since=<rev>`.
pub const PATH_STATE: &str = "/v1/state";
pub const PATH_REPORT: &str = "/v1/report";

/// Error code sent with `403` to a removed node.
pub const ERROR_NODE_REMOVED: &str = "node_removed";

// ---------------------------------------------------------------------------
// Secrets
// ---------------------------------------------------------------------------

/// A secret string. Serialized as the plain string, but `Debug` never shows it.
/// It has no `Display`, so it cannot end up in a log line by accident.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Secret {
        Secret(value.into())
    }

    /// The secret itself. Call it only where the value is needed
    /// (Xray, Hysteria, the join request), never to log it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

// ---------------------------------------------------------------------------
// Join token
// ---------------------------------------------------------------------------

/// Prefix of a join token; the `1` is the token format's version.
pub const JOIN_TOKEN_PREFIX: &str = "sulam-join1.";

/// Length of the token secret `s` in bytes.
pub const JOIN_SECRET_LEN: usize = 32;

/// A join token: `sulam-join1.` + base64url (no padding) of `{"a", "f", "s"}`
/// (docs/design/protocol.md#join).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinToken {
    /// Management address of the control server, `<host>:<port>`
    /// (an IPv6 host is in brackets).
    pub addr: String,
    /// SHA-256 of the management CA certificate (DER).
    pub ca_fingerprint: [u8; 32],
    /// `s`: 32 random bytes as base64url without padding. Sent back as
    /// [`JoinRequest::secret`].
    pub secret: Secret,
}

#[derive(Serialize, Deserialize)]
struct JoinTokenJson {
    a: String,
    f: String,
    s: String,
}

/// Why a join token was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinTokenError {
    /// Does not start with `sulam-join1.`.
    Prefix,
    /// Not base64url without padding.
    Base64,
    /// Not a JSON object with string fields `a`, `f` and `s`.
    Json,
    /// `a` is not `<host>:<port>` with a port from 1 to 65535.
    Addr,
    /// `f` is not `sha256:` followed by 64 lowercase hex digits.
    Fingerprint,
    /// `s` is not 32 bytes in base64url without padding.
    Secret,
}

impl fmt::Display for JoinTokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never includes the token: it holds the secret.
        let what = match self {
            JoinTokenError::Prefix => "join token does not start with sulam-join1.",
            JoinTokenError::Base64 => "join token is not base64url without padding",
            JoinTokenError::Json => "join token does not hold the fields a, f and s",
            JoinTokenError::Addr => "join token address is not <host>:<port>",
            JoinTokenError::Fingerprint => "join token fingerprint is not sha256:<64 hex digits>",
            JoinTokenError::Secret => "join token secret is not 32 bytes of base64url",
        };
        f.write_str(what)
    }
}

impl std::error::Error for JoinTokenError {}

impl JoinToken {
    /// Builds a token from the CA fingerprint and the 32 secret bytes.
    /// `addr` must be `<host>:<port>`.
    pub fn new(
        addr: impl Into<String>,
        ca_fingerprint: [u8; 32],
        secret: &[u8; JOIN_SECRET_LEN],
    ) -> Result<JoinToken, JoinTokenError> {
        let addr = addr.into();
        check_addr(&addr)?;
        Ok(JoinToken {
            addr,
            ca_fingerprint,
            secret: Secret::new(URL_SAFE_NO_PAD.encode(secret)),
        })
    }

    /// The token as text, `sulam-join1.<base64url>`.
    pub fn encode(&self) -> String {
        let json = JoinTokenJson {
            a: self.addr.clone(),
            f: format_fingerprint(&self.ca_fingerprint),
            s: self.secret.expose().to_owned(),
        };
        let bytes = serde_json::to_vec(&json).expect("serializing strings cannot fail");
        format!("{JOIN_TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes))
    }

    /// Parses a token. Strict: exact prefix, no whitespace, no padding,
    /// valid address, fingerprint and 32-byte secret.
    pub fn decode(token: &str) -> Result<JoinToken, JoinTokenError> {
        let body = token
            .strip_prefix(JOIN_TOKEN_PREFIX)
            .ok_or(JoinTokenError::Prefix)?;
        let bytes = URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|_| JoinTokenError::Base64)?;
        let json: JoinTokenJson =
            serde_json::from_slice(&bytes).map_err(|_| JoinTokenError::Json)?;
        check_addr(&json.a)?;
        let ca_fingerprint = parse_fingerprint(&json.f)?;
        let secret = URL_SAFE_NO_PAD
            .decode(&json.s)
            .map_err(|_| JoinTokenError::Secret)?;
        if secret.len() != JOIN_SECRET_LEN {
            return Err(JoinTokenError::Secret);
        }
        Ok(JoinToken {
            addr: json.a,
            ca_fingerprint,
            secret: Secret::new(json.s),
        })
    }

    /// The secret's raw bytes (the control server stores their SHA-256).
    /// `None` if `secret` was set by hand to something that is not 32 bytes
    /// of base64url.
    pub fn secret_bytes(&self) -> Option<[u8; JOIN_SECRET_LEN]> {
        URL_SAFE_NO_PAD
            .decode(self.secret.expose())
            .ok()?
            .try_into()
            .ok()
    }
}

/// `sha256:<64 lowercase hex>`.
pub fn format_fingerprint(fp: &[u8; 32]) -> String {
    let mut s = String::with_capacity(7 + 64);
    s.push_str("sha256:");
    for b in fp {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Parses `sha256:<64 lowercase hex>`.
pub fn parse_fingerprint(s: &str) -> Result<[u8; 32], JoinTokenError> {
    let hex = s
        .strip_prefix("sha256:")
        .ok_or(JoinTokenError::Fingerprint)?;
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(JoinTokenError::Fingerprint);
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)
            .map_err(|_| JoinTokenError::Fingerprint)?;
    }
    Ok(out)
}

fn check_addr(addr: &str) -> Result<(), JoinTokenError> {
    let (host, port) = addr.rsplit_once(':').ok_or(JoinTokenError::Addr)?;
    // Digits only: `u16::from_str` would also take a leading `+`.
    if port.is_empty() || !port.bytes().all(|c| c.is_ascii_digit()) {
        return Err(JoinTokenError::Addr);
    }
    match port.parse::<u16>() {
        Ok(p) if p > 0 => {}
        _ => return Err(JoinTokenError::Addr),
    }
    let host_ok = if let Some(inner) = host.strip_prefix('[') {
        inner
            .strip_suffix(']')
            .is_some_and(|v6| !v6.is_empty() && v6.parse::<std::net::Ipv6Addr>().is_ok())
    } else {
        !host.is_empty()
            && !host.contains(':')
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
    };
    if host_ok {
        Ok(())
    } else {
        Err(JoinTokenError::Addr)
    }
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// Error body: an HTTP status plus `{"error": "<code>"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}

/// What subscription configs need: the node's own public host, never a buyer's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoints {
    pub vless: VlessEndpoint,
    pub hy2: Hy2Endpoint,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VlessEndpoint {
    pub host: String,
    pub port: u16,
    pub sni: String,
    pub reality_public_key: String,
    pub short_id: String,
    /// Xray's VLESS `flow` for this inbound (e.g. `xtls-rprx-vision`); subscription configs must use the same.
    #[serde(default)]
    pub flow: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hy2Endpoint {
    pub host: String,
    pub port: u16,
    pub sni: String,
    /// SHA-256 of the node's Hysteria certificate (DER), lowercase hex, for clients to pin
    /// (`pinSHA256`). Empty when the certificate is publicly trusted.
    #[serde(default)]
    pub pin_sha256: String,
}

// ---------------------------------------------------------------------------
// Checking endpoints
// ---------------------------------------------------------------------------

/// Which field of [`Endpoints`] is malformed. A node writes these values
/// and they end up in buyers' subscription links, so the control server
/// checks them at join and on every report
/// (docs/design/protocol.md#messages).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointError {
    /// A host is not a DNS name or an IP address.
    Host,
    /// A port is 0.
    Port,
    /// A server name is not a DNS name (or, for Hysteria, an address).
    Sni,
    /// The Reality public key is not 1 to 64 characters of base64url.
    RealityKey,
    /// The short ID is not 0 to 16 hex digits.
    ShortId,
    /// The flow is not 0 to 32 of `a-z`, `0-9` and `-`.
    Flow,
    /// The pin is not empty and not 64 hex digits (colons allowed).
    Pin,
}

impl EndpointError {
    /// The error code sent with `400`.
    pub fn code(self) -> &'static str {
        match self {
            EndpointError::Host => "bad_endpoint_host",
            EndpointError::Port => "bad_endpoint_port",
            EndpointError::Sni => "bad_endpoint_sni",
            EndpointError::RealityKey => "bad_endpoint_reality_key",
            EndpointError::ShortId => "bad_endpoint_short_id",
            EndpointError::Flow => "bad_endpoint_flow",
            EndpointError::Pin => "bad_endpoint_pin",
        }
    }
}

impl fmt::Display for EndpointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self {
            EndpointError::Host => "an endpoint host is not a DNS name or an IP address",
            EndpointError::Port => "an endpoint port is 0",
            EndpointError::Sni => "an endpoint server name is not a DNS name",
            EndpointError::RealityKey => "the Reality public key is not base64url",
            EndpointError::ShortId => "the Reality short ID is not up to 16 hex digits",
            EndpointError::Flow => "the VLESS flow is not a plain word",
            EndpointError::Pin => "the Hysteria pin is not 64 hex digits",
        };
        f.write_str(what)
    }
}

impl std::error::Error for EndpointError {}

/// True for a DNS name: 1 to 253 characters, labels of 1 to 63 letters,
/// digits and inner `-`, separated by `.`, and a last label that is not
/// all digits (so `1.2.3.999` is neither a name nor an address).
pub fn is_dns_name(s: &str) -> bool {
    if s.is_empty() || s.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = s.split('.').collect();
    let label_ok = |l: &&str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    };
    labels.iter().all(label_ok)
        && labels
            .last()
            .is_some_and(|l| !l.bytes().all(|c| c.is_ascii_digit()))
}

/// The address in `s` when it is an IP literal: IPv4, IPv6, or IPv6 in
/// brackets.
pub fn ip_literal(s: &str) -> Option<std::net::IpAddr> {
    let inner = match s.strip_prefix('[') {
        Some(rest) => rest.strip_suffix(']')?,
        None => s,
    };
    let ip = inner.parse::<std::net::IpAddr>().ok()?;
    // Brackets only around IPv6.
    (inner.len() == s.len() || ip.is_ipv6()).then_some(ip)
}

/// True for a host a node may name: a DNS name or an IP literal.
pub fn is_host(s: &str) -> bool {
    ip_literal(s).is_some() || is_dns_name(s)
}

impl Endpoints {
    /// Checks every field a node sets. Nothing that passes can break out of
    /// a URI, a query value or a line of a subscription.
    pub fn check(&self) -> Result<(), EndpointError> {
        let v = &self.vless;
        let h = &self.hy2;
        if !is_host(&v.host) || !is_host(&h.host) {
            return Err(EndpointError::Host);
        }
        if v.port == 0 || h.port == 0 {
            return Err(EndpointError::Port);
        }
        // Reality's server name is a site's domain; Hysteria's may be
        // empty (a node on an IP address) or an address.
        if !is_dns_name(&v.sni) || !(h.sni.is_empty() || is_host(&h.sni)) {
            return Err(EndpointError::Sni);
        }
        let key = &v.reality_public_key;
        if key.is_empty()
            || key.len() > 64
            || !key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return Err(EndpointError::RealityKey);
        }
        if v.short_id.len() > 16 || !v.short_id.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(EndpointError::ShortId);
        }
        if v.flow.len() > 32
            || !v
                .flow
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return Err(EndpointError::Flow);
        }
        if !h.pin_sha256.is_empty() {
            let hex: Vec<u8> = h.pin_sha256.bytes().filter(|c| *c != b':').collect();
            if h.pin_sha256.len() > 95 || hex.len() != 64 || !hex.iter().all(u8::is_ascii_hexdigit)
            {
                return Err(EndpointError::Pin);
            }
        }
        Ok(())
    }

    /// The hosts, VLESS's first. They are the same on every node Sulam sets
    /// up, but each is checked.
    pub fn hosts(&self) -> [&str; 2] {
        [&self.vless.host, &self.hy2.host]
    }
}

/// `POST /v1/join`, without a client certificate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinRequest {
    /// The token's `s`.
    pub secret: Secret,
    /// PEM certificate request for the node's ECDSA P-256 key.
    pub csr: String,
    pub name: String,
    pub version: String,
    pub endpoints: Endpoints,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinResponse {
    /// UUID v4 chosen by the control server.
    pub node_id: String,
    /// PEM, signed by the management CA, URI SAN `urn:sulam:node:<node_id>`.
    pub cert: String,
    /// PEM of the management CA.
    pub ca_cert: String,
}

/// `POST /v1/renew`, over the existing mutual TLS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenewRequest {
    /// PEM certificate request for the node's new key.
    pub csr: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenewResponse {
    /// PEM, the new node certificate.
    pub cert: String,
}

/// One credential as the control server wants it on every node.
/// `Debug` hides the two secrets (see [`Secret`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credential {
    /// Random UUID; the Xray `email` and the Hysteria user ID.
    pub id: String,
    pub vless_uuid: Secret,
    pub hy2_password: Secret,
    pub cap_bytes: u64,
    /// The subscription's use on all other nodes, as the control server last knew it.
    pub used_other_bytes: u64,
    pub expires_at: i64,
}

/// Answer to `GET /v1/state?since=<rev>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateResponse {
    pub rev: u64,
    /// `true`: `upsert` lists every live credential; drop all others.
    pub full: bool,
    pub server_time: i64,
    #[serde(default)]
    pub upsert: Vec<Credential>,
    #[serde(default)]
    pub remove: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialState {
    Active,
    Capped,
    Expired,
}

/// Running totals of one credential under the report's epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Total {
    pub id: String,
    pub up: u64,
    pub down: u64,
    pub state: CredentialState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    Ok,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockStatus {
    Ok,
    Skewed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Health {
    pub xray: ServiceStatus,
    pub hysteria: ServiceStatus,
    pub clock: ClockStatus,
    pub load1: f64,
    pub mem_pct: u8,
    pub cert_expires_at: i64,
    pub endpoints: Endpoints,
}

/// `POST /v1/report`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// Random ID made with `counters.json`; changes only if the counters are lost.
    pub epoch: String,
    pub seq: u64,
    pub applied_rev: u64,
    pub version: String,
    #[serde(default)]
    pub totals: Vec<Total>,
    pub health: Health,
}

// ---------------------------------------------------------------------------
// Node side: applying state
// ---------------------------------------------------------------------------

/// The node's copy of the credentials, by `id`.
pub type CredentialMap = BTreeMap<String, Credential>;

/// What [`apply_state`] changed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApplyOutcome {
    /// The revision now applied; ask next with `since=<rev>`.
    pub rev: u64,
    /// Ids that are new or whose fields changed (add or update in Xray and Hysteria).
    pub upserted: Vec<String>,
    /// Ids that were present and are now gone (remove and kick).
    pub removed: Vec<String>,
}

/// Why a state answer was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyError {
    /// A partial answer older than what is already applied.
    StaleRev { applied: u64, got: u64 },
}

/// Applies a state answer to the node's credential map
/// (docs/design/protocol.md#messages).
///
/// A `full` answer drops every credential it does not list. Applying the
/// same answer twice changes nothing the second time. The caller writes
/// `state.json` with the map and the returned `rev` before asking again.
pub fn apply_state(
    local: &mut CredentialMap,
    applied_rev: u64,
    resp: &StateResponse,
) -> Result<ApplyOutcome, ApplyError> {
    if !resp.full && resp.rev < applied_rev {
        return Err(ApplyError::StaleRev {
            applied: applied_rev,
            got: resp.rev,
        });
    }
    let mut out = ApplyOutcome {
        rev: resp.rev,
        ..ApplyOutcome::default()
    };
    if resp.full {
        let listed: std::collections::BTreeSet<&str> =
            resp.upsert.iter().map(|c| c.id.as_str()).collect();
        let drop: Vec<String> = local
            .keys()
            .filter(|id| !listed.contains(id.as_str()))
            .cloned()
            .collect();
        for id in drop {
            local.remove(&id);
            out.removed.push(id);
        }
    }
    for cred in &resp.upsert {
        if local.get(&cred.id) != Some(cred) {
            local.insert(cred.id.clone(), cred.clone());
            if !out.upserted.contains(&cred.id) {
                out.upserted.push(cred.id.clone());
            }
        }
    }
    for id in &resp.remove {
        if local.remove(id).is_some() {
            out.removed.push(id.clone());
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Node side: cap and expiry
// ---------------------------------------------------------------------------

/// The state of a credential on this node (docs/design/protocol.md#enforcement).
///
/// `up` and `down` are this node's totals for the credential. `now` is the
/// node's clock and `clock_offset` is `server_time - local time` from the last
/// state answer. Expired when `expires_at <= now + clock_offset`; capped when
/// `used_other_bytes + up + down >= cap_bytes`. Expiry wins when both hold.
pub fn credential_state(
    cred: &Credential,
    up: u64,
    down: u64,
    now: i64,
    clock_offset: i64,
) -> CredentialState {
    if cred.expires_at <= now.saturating_add(clock_offset) {
        CredentialState::Expired
    } else if cred
        .used_other_bytes
        .saturating_add(up)
        .saturating_add(down)
        >= cred.cap_bytes
    {
        CredentialState::Capped
    } else {
        CredentialState::Active
    }
}

// ---------------------------------------------------------------------------
// Control side: traffic accounting
// ---------------------------------------------------------------------------

/// Last report accepted from a node: its `epoch` and `seq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeCursor {
    pub epoch: String,
    pub seq: u64,
}

/// Stored per (node, credential): the last `epoch`, `up` and `down`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTotal {
    pub epoch: String,
    pub up: u64,
    pub down: u64,
}

/// Bytes to add to a credential's use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Increment {
    pub id: String,
    pub up: u64,
    pub down: u64,
}

/// A total that went down under the same epoch: refused, to flag in the console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub id: String,
    pub stored: StoredTotal,
    pub reported_up: u64,
    pub reported_down: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accounting {
    /// Same epoch and `seq` not above the last one: nothing to do.
    Ignored,
    Accepted {
        /// The node's new cursor.
        cursor: NodeCursor,
        /// Bytes to add, only for credentials with a non-zero increase.
        increments: Vec<Increment>,
        /// New stored totals for every accepted credential in the report.
        stored: Vec<(String, StoredTotal)>,
        /// Totals that went down under the same epoch; their stored value stays.
        refused: Vec<Refused>,
    },
}

/// Computes what a report adds (docs/design/protocol.md#messages, "Report").
///
/// `cursor` is the node's last accepted report, `stored` the last totals of
/// this node's credentials. A report whose epoch equals the cursor's and
/// whose `seq` is not above it is ignored. Otherwise, per credential: same
/// epoch adds the increase; a new epoch (or no stored total) adds the
/// totals in full; a total that went down under the same epoch is refused.
///
/// `seq` is compared only within one epoch: a new epoch means the node lost
/// `counters.json`, and its `seq` may start again.
pub fn account_report(
    cursor: Option<&NodeCursor>,
    stored: &BTreeMap<String, StoredTotal>,
    report: &Report,
) -> Accounting {
    if let Some(c) = cursor
        && c.epoch == report.epoch
        && report.seq <= c.seq
    {
        return Accounting::Ignored;
    }
    let mut increments = Vec::new();
    let mut new_stored = Vec::new();
    let mut refused = Vec::new();
    for t in &report.totals {
        let (add_up, add_down) = match stored.get(&t.id) {
            Some(s) if s.epoch == report.epoch => {
                if t.up < s.up || t.down < s.down {
                    refused.push(Refused {
                        id: t.id.clone(),
                        stored: s.clone(),
                        reported_up: t.up,
                        reported_down: t.down,
                    });
                    continue;
                }
                (t.up - s.up, t.down - s.down)
            }
            _ => (t.up, t.down),
        };
        if add_up > 0 || add_down > 0 {
            increments.push(Increment {
                id: t.id.clone(),
                up: add_up,
                down: add_down,
            });
        }
        new_stored.push((
            t.id.clone(),
            StoredTotal {
                epoch: report.epoch.clone(),
                up: t.up,
                down: t.down,
            },
        ));
    }
    Accounting::Accepted {
        cursor: NodeCursor {
            epoch: report.epoch.clone(),
            seq: report.seq,
        },
        increments,
        stored: new_stored,
        refused,
    }
}

/// The most a node is taken to carry, per direction: 10 Gbit/s, in bytes
/// per second. A report that adds more than this over the time since the
/// node's last counted report is not counted (see [`within_line_rate`]).
pub const MAX_NODE_BYTES_PER_SEC: u64 = 10_000_000_000 / 8;

/// Seconds added to the time between two reports: the node reads its
/// counters every 5 s, and reports do not arrive exactly on time.
pub const LINE_RATE_SLACK_SECS: u64 = 10;

/// True when `increments`, summed over all credentials, add no more `up`
/// and no more `down` than a line of `bytes_per_sec` carries in
/// `elapsed_secs` (plus [`LINE_RATE_SLACK_SECS`]). This bounds what one
/// node can add to any credential's use: a node that reports more than
/// its line could carry is not believed
/// (docs/design/protocol.md#messages, "Report").
pub fn within_line_rate(increments: &[Increment], elapsed_secs: i64, bytes_per_sec: u64) -> bool {
    let secs = u64::try_from(elapsed_secs.max(0))
        .unwrap_or(0)
        .saturating_add(LINE_RATE_SLACK_SECS);
    let limit = bytes_per_sec.saturating_mul(secs);
    let up = increments.iter().fold(0u64, |a, i| a.saturating_add(i.up));
    let down = increments
        .iter()
        .fold(0u64, |a, i| a.saturating_add(i.down));
    up <= limit && down <= limit
}

#[cfg(test)]
mod tests;
