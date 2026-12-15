//! Who paid an order: the wallets that sent USDC to its budget address
//! (docs/design/control.md#sanctions-list). Eravon reads funding only as a
//! balance and reports no sender (docs/design/eravon.md, "What Sulam needs
//! from Eravon", item 3), so the control server reads the token's
//! `Transfer(address indexed from, address indexed to, uint256)` logs
//! itself, with JSON-RPC on the endpoints in its config (`rpc_urls`).
//!
//! Block range: from the first block at or after [`LOOKBACK_SECS`] before
//! Sulam first saw the order (`created_at`), found by a binary search on
//! block timestamps, to the latest block. A buyer pays shortly before the
//! receipt reaches Sulam, and the watcher finds orders paid without a
//! return within a pass or so; 7 days is a wide margin over both. Should
//! the payment still lie outside the range, no `Transfer` is found and that
//! is not taken as "no payer": the order waits for the operator
//! (`payer_unread`), as when no endpoint answers. The range is read in
//! chunks of [`CHUNK`] blocks, halved down to [`CHUNK_MIN`] while an
//! endpoint refuses a range as too large.
//!
//! Logs (G6, AGENTS.md): an endpoint is named by its host only, as the URL
//! may carry an access key (as Eravon's CLI-SCHEMA.md rule 9 does), and no
//! address is ever logged.

use std::time::Duration;

use serde_json::{Value, json};

use crate::config::Config;

/// `keccak256("Transfer(address,address,uint256)")`.
pub const TRANSFER_TOPIC: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
/// How far before Sulam first saw an order the payment is looked for.
pub const LOOKBACK_SECS: i64 = 7 * 86_400;
/// Blocks per `eth_getLogs` at first.
pub const CHUNK: u64 = 10_000;
/// The smallest chunk tried before an endpoint counts as not answering.
pub const CHUNK_MIN: u64 = 100;
/// Seconds one JSON-RPC request may take.
const TIMEOUT_SECS: u64 = 20;
/// Largest answer read.
const BODY_LIMIT: u64 = 16 * 1024 * 1024;

/// The lowercase senders of USDC to `budget` (each once), from the first
/// endpoint that answers. `Err` when none does, or none shows a payment.
pub async fn senders(cfg: &Config, budget: &str, seen_at: i64) -> Result<Vec<String>, ()> {
    let urls = cfg.rpc_urls.clone();
    let usdc = cfg.usdc.clone();
    let chain = cfg.chain_id;
    let budget = budget.to_ascii_lowercase();
    tokio::task::spawn_blocking(move || {
        let Some(usdc) = usdc else {
            crate::log::line("payer screening: no USDC token address (usdc) in the config");
            return Err(());
        };
        if urls.is_empty() {
            crate::log::line("payer screening: no rpc_urls in the config");
            return Err(());
        }
        for url in &urls {
            match Rpc::new(url).senders(chain, &usdc, &budget, seen_at - LOOKBACK_SECS) {
                Ok(s) => return Ok(s),
                Err(why) => crate::log::line(&format!(
                    "payer screening: endpoint {} gave no answer ({why})",
                    host_of(url)
                )),
            }
        }
        Err(())
    })
    .await
    .map_err(|_| ())?
}

/// The host (and port) of `url`, without scheme, user info, path or query.
pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if host.is_empty() {
        "(no host)".into()
    } else {
        host.to_string()
    }
}

/// Why an endpoint gave no usable answer. Fixed words: never the URL, the
/// server's message or an address.
type Why = String;

struct Rpc<'a> {
    url: &'a str,
    agent: ureq::Agent,
}

enum Fail {
    /// The request did not get an answer at all.
    Net(Why),
    /// A JSON-RPC error: the endpoint answered but refused.
    Refused(i64),
}

impl From<Fail> for Why {
    fn from(f: Fail) -> Why {
        match f {
            Fail::Net(w) => w,
            Fail::Refused(c) => format!("rpc error {c}"),
        }
    }
}

impl<'a> Rpc<'a> {
    fn new(url: &'a str) -> Rpc<'a> {
        use ureq::tls::{RootCerts, TlsConfig};
        let tls = TlsConfig::builder().root_certs(RootCerts::WebPki).build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(TIMEOUT_SECS)))
            .user_agent("sulam-control")
            .build()
            .into();
        Rpc { url, agent }
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, Fail> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let mut resp = self
            .agent
            .post(self.url)
            .header("content-type", "application/json")
            .send(body.to_string())
            .map_err(|e| Fail::Net(net_word(&e).into()))?;
        let status = resp.status().as_u16();
        let raw = resp
            .body_mut()
            .with_config()
            .limit(BODY_LIMIT)
            .read_to_vec()
            .map_err(|_| Fail::Net("answer cut off".into()))?;
        let v: Value = match serde_json::from_slice(&raw) {
            Ok(v) => v,
            Err(_) => return Err(Fail::Net(format!("HTTP {status}, not JSON"))),
        };
        if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
            return Err(Fail::Refused(
                e.get("code").and_then(Value::as_i64).unwrap_or(0),
            ));
        }
        if !(200..300).contains(&status) {
            return Err(Fail::Net(format!("HTTP {status}")));
        }
        v.get("result")
            .cloned()
            .ok_or_else(|| Fail::Net("no result".into()))
    }

    fn quantity(&self, method: &str, params: Value) -> Result<u64, Why> {
        let v = self.call(method, params)?;
        hex_u64(&v).ok_or_else(|| format!("{method}: not a number"))
    }

    fn block_time(&self, n: u64) -> Result<i64, Why> {
        let v = self.call("eth_getBlockByNumber", json!([format!("0x{n:x}"), false]))?;
        v.get("timestamp")
            .and_then(hex_u64)
            .map(|t| t as i64)
            .ok_or_else(|| "eth_getBlockByNumber: no timestamp".into())
    }

    /// The first block whose timestamp is at or after `t` (or the latest).
    fn first_block_at(&self, t: i64, latest: u64) -> Result<u64, Why> {
        let (mut lo, mut hi) = (0u64, latest);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.block_time(mid)? >= t {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        Ok(lo)
    }

    fn senders(
        &self,
        chain: u64,
        usdc: &str,
        budget: &str,
        since: i64,
    ) -> Result<Vec<String>, Why> {
        let id = self.quantity("eth_chainId", json!([]))?;
        if id != chain {
            return Err("on another chain".into());
        }
        let latest = self.quantity("eth_blockNumber", json!([]))?;
        let from = self.first_block_at(since, latest)?;
        let to_topic = format!("0x{:0>64}", budget.trim_start_matches("0x"));
        let usdc = usdc.to_ascii_lowercase();
        let mut out: Vec<String> = Vec::new();
        let mut found = false;
        let (mut start, mut chunk) = (from, CHUNK);
        while start <= latest {
            let end = latest.min(start.saturating_add(chunk - 1));
            let filter = json!([{
                "address": usdc,
                "fromBlock": format!("0x{start:x}"),
                "toBlock": format!("0x{end:x}"),
                "topics": [TRANSFER_TOPIC, Value::Null, to_topic],
            }]);
            let logs = match self.call("eth_getLogs", filter) {
                Ok(v) => v,
                // Most endpoints refuse a range they find too large, each
                // with its own code: try a smaller one.
                Err(Fail::Refused(_)) if chunk > CHUNK_MIN => {
                    chunk = (chunk / 2).max(CHUNK_MIN);
                    continue;
                }
                Err(f) => return Err(f.into()),
            };
            let logs = logs
                .as_array()
                .ok_or_else(|| "eth_getLogs: not a list".to_string())?;
            for l in logs {
                if l.get("removed").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                let addr = l.get("address").and_then(Value::as_str).unwrap_or("");
                let topics = l.get("topics").and_then(Value::as_array);
                let topic = |i: usize| {
                    topics
                        .and_then(|t| t.get(i))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase()
                };
                if !addr.eq_ignore_ascii_case(&usdc)
                    || topic(0) != TRANSFER_TOPIC
                    || topic(2) != to_topic
                {
                    continue;
                }
                let Some(from) = topic_address(&topic(1)) else {
                    return Err("eth_getLogs: a sender is not an address".into());
                };
                found = true;
                if !out.contains(&from) {
                    out.push(from);
                }
            }
            start = end + 1;
        }
        if !found {
            return Err("no USDC transfer to the order found".into());
        }
        Ok(out)
    }
}

/// `0x` + 24 zero digits + 40 hex digits → `0x` + the 40 digits.
fn topic_address(t: &str) -> Option<String> {
    let h = t.strip_prefix("0x")?;
    if h.len() != 64
        || !h.bytes().all(|b| b.is_ascii_hexdigit())
        || !h[..24].bytes().all(|b| b == b'0')
    {
        return None;
    }
    Some(format!("0x{}", &h[24..]))
}

fn hex_u64(v: &Value) -> Option<u64> {
    u64::from_str_radix(v.as_str()?.strip_prefix("0x")?, 16).ok()
}

/// A fixed word for a transport failure (ureq's own text may hold the URL).
fn net_word(e: &ureq::Error) -> &'static str {
    match e {
        ureq::Error::Timeout(_) => "timed out",
        ureq::Error::Io(_) => "connection failed",
        ureq::Error::HostNotFound => "host not found",
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => "TLS failed",
        _ => "request failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_only() {
        assert_eq!(
            host_of("https://eth-sepolia.example/v2/SECRETKEY?x=1"),
            "eth-sepolia.example"
        );
        assert_eq!(
            host_of("https://user:pass@rpc.example:8545/k"),
            "rpc.example:8545"
        );
        assert_eq!(host_of("http://rpc.example?key=1"), "rpc.example");
        assert_eq!(host_of("https://"), "(no host)");
    }

    #[test]
    fn topics_hold_addresses() {
        let t = format!("0x{}{}", "0".repeat(24), "ab".repeat(20));
        assert_eq!(topic_address(&t), Some(format!("0x{}", "ab".repeat(20))));
        assert_eq!(topic_address(&format!("0x1{}", &t[3..])), None);
        assert_eq!(topic_address("0x12"), None);
        assert_eq!(hex_u64(&json!("0x10")), Some(16));
        assert_eq!(hex_u64(&json!(16)), None);
    }
}
