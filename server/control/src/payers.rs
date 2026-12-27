//! Who paid an order: the wallets that sent the service's token (USDC or
//! USDT, `token` in the config) to its budget address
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
//! address is ever logged. The JSON-RPC client is [`crate::rpc`].

use serde_json::{Value, json};

use crate::config::Config;
use crate::rpc::{Fail, Rpc, Why, hex_u64, host_of};

/// `keccak256("Transfer(address,address,uint256)")`.
pub const TRANSFER_TOPIC: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
/// How far before Sulam first saw an order the payment is looked for.
pub const LOOKBACK_SECS: i64 = 7 * 86_400;
/// Blocks per `eth_getLogs` at first.
pub const CHUNK: u64 = 10_000;
/// The smallest chunk tried before an endpoint counts as not answering.
pub const CHUNK_MIN: u64 = 100;

/// The lowercase senders of the service's token to `budget` (each once),
/// from the first endpoint that answers. `Err` when none does, or none
/// shows a payment.
pub async fn senders(cfg: &Config, budget: &str, seen_at: i64) -> Result<Vec<String>, ()> {
    let urls = cfg.rpc_urls.clone();
    let token = cfg.token().map(str::to_string);
    let symbol = cfg.token_symbol().to_string();
    let chain = cfg.chain_id;
    let budget = budget.to_ascii_lowercase();
    tokio::task::spawn_blocking(move || {
        let Some(token) = token else {
            crate::log::line("payer screening: no token address (token) in the config");
            return Err(());
        };
        if urls.is_empty() {
            crate::log::line("payer screening: no rpc_urls in the config");
            return Err(());
        }
        for url in &urls {
            match Rpc::new(url).senders(chain, (&symbol, &token), &budget, seen_at - LOOKBACK_SECS)
            {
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

/// A block's `timestamp` in Unix seconds. One that does not fit in `i64`
/// counts as missing.
fn block_timestamp(block: &Value) -> Option<i64> {
    block
        .get("timestamp")
        .and_then(hex_u64)
        .and_then(|t| i64::try_from(t).ok())
}

impl Rpc<'_> {
    fn block_time(&self, n: u64) -> Result<i64, Why> {
        let v = self.call("eth_getBlockByNumber", json!([format!("0x{n:x}"), false]))?;
        block_timestamp(&v).ok_or_else(|| "eth_getBlockByNumber: no timestamp".into())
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

    /// The senders of the token at `token`, named `symbol` in errors.
    fn senders(
        &self,
        chain: u64,
        (symbol, token): (&str, &str),
        budget: &str,
        since: i64,
    ) -> Result<Vec<String>, Why> {
        self.on_chain(chain)?;
        let latest = self.quantity("eth_blockNumber", json!([]))?;
        let from = self.first_block_at(since, latest)?;
        let to_topic = format!("0x{:0>64}", budget.trim_start_matches("0x"));
        let token = token.to_ascii_lowercase();
        let mut out: Vec<String> = Vec::new();
        let mut found = false;
        let (mut start, mut chunk) = (from, CHUNK);
        while start <= latest {
            let end = latest.min(start.saturating_add(chunk - 1));
            let filter = json!([{
                "address": token,
                "fromBlock": format!("0x{start:x}"),
                "toBlock": format!("0x{end:x}"),
                "topics": [TRANSFER_TOPIC, Value::Null, to_topic],
            }]);
            let logs = match self.call("eth_getLogs", filter) {
                Ok(v) => v,
                // Most endpoints refuse a range they find too large, each
                // with its own code: try a smaller one.
                Err(Fail::Refused(..)) if chunk > CHUNK_MIN => {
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
                if !addr.eq_ignore_ascii_case(&token)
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
            return Err(format!("no {symbol} transfer to the order found"));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_hold_addresses() {
        let t = format!("0x{}{}", "0".repeat(24), "ab".repeat(20));
        assert_eq!(topic_address(&t), Some(format!("0x{}", "ab".repeat(20))));
        assert_eq!(topic_address(&format!("0x1{}", &t[3..])), None);
        assert_eq!(topic_address("0x12"), None);
    }

    #[test]
    fn block_timestamps() {
        let ts = |t: &str| block_timestamp(&json!({ "timestamp": t }));
        assert_eq!(ts("0x6553f100"), Some(1_700_000_000));
        assert_eq!(ts("0x7fffffffffffffff"), Some(i64::MAX));
        // Out of range for i64: missing, not a negative time.
        assert_eq!(ts("0x8000000000000000"), None);
        assert_eq!(ts("0xffffffffffffffff"), None);
        assert_eq!(block_timestamp(&json!({})), None);
    }
}
