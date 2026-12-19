//! Whether a refund reached the buyer (E4 of the 2026-12-18 review).
//!
//! When a case ends in the buyer's favour the order contract credits the
//! buyer's refund address and then tries to push the money there with a
//! bounded amount of gas; a push that fails leaves it in `owed` until
//! someone calls `sweep` (../eravon v0.1.5
//! base/eravon-standard/src/Eravon.sol `_finish`, `_pushOwed`, `sweep`).
//!
//! Sulam deletes the refund address after screening, so it is read back
//! from the contract: `seatOf(caseId, 0)` lists the case's parties, the
//! fourth of them the buyer's payout address (Eravon.sol `seatOf`; the
//! `Seat` struct in base/eravon-standard/src/IGaleedVenue.sol). Then
//! `owed(that address, token)` is what still waits in the contract. The
//! address is used for that one call and kept nowhere: not stored, not
//! logged, never shown (G1, G6).

use serde_json::json;
use sulam_core::eth::{hex, selector};

use crate::config::Config;
use crate::rpc::{Rpc, STAGE_SELECTOR, Why, host_of};

/// What the order contract `instance` still owes the buyer, in the token's
/// smallest units. `case_id`: the case's id as Eravon gave it; read from
/// `stage()` when it is not a 32-byte hex word. `Err`: no endpoint
/// answered, or the contract has no seat.
pub async fn owed_to_buyer(cfg: &Config, instance: &str, case_id: &str) -> Result<u128, String> {
    let urls = cfg.rpc_urls.clone();
    let chain = cfg.chain_id;
    let token = cfg.token().map(str::to_ascii_lowercase);
    let instance = instance.to_ascii_lowercase();
    let case = case_id
        .strip_prefix("0x")
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase);
    tokio::task::spawn_blocking(move || {
        let token = token.ok_or("no token address in the config")?;
        if urls.is_empty() {
            return Err("no rpc_urls in the config".to_string());
        }
        let mut whys = Vec::new();
        for url in &urls {
            match Rpc::new(url).owed_to_buyer(chain, &instance, case.as_deref(), &token) {
                Ok(o) => return Ok(o),
                Err(why) => whys.push(format!("{}: {why}", host_of(url))),
            }
        }
        Err(whys.join("; "))
    })
    .await
    .map_err(|_| "the read stopped".to_string())?
}

impl Rpc<'_> {
    fn owed_to_buyer(
        &self,
        chain: u64,
        instance: &str,
        case: Option<&str>,
        token: &str,
    ) -> Result<u128, Why> {
        self.on_chain(chain)?;
        let case = match case {
            Some(c) => c.to_string(),
            None => {
                let stage = self.eth_call(instance, STAGE_SELECTOR)?;
                stage.get(5).cloned().ok_or("stage(): too short")?
            }
        };
        let seat = format!(
            "{}{case}{:064x}",
            hex(&selector("seatOf(bytes32,uint64)")),
            0
        );
        let buyer = buyer_payout(&self.eth_call(instance, &seat)?).ok_or("seatOf(): no parties")?;
        let owed = format!(
            "{}{:0>64}{:0>64}",
            hex(&selector("owed(address,address)")),
            buyer,
            token.trim_start_matches("0x")
        );
        let o = self.eth_call(instance, &owed)?;
        o.first()
            .map(|w| amount(w))
            .ok_or_else(|| "owed(): no answer".into())
    }

    /// An `eth_call` on the latest block: the answer's 32-byte words.
    fn eth_call(&self, to: &str, data: &str) -> Result<Vec<String>, Why> {
        let v = self.call("eth_call", json!([{"to": to, "data": data}, "latest"]))?;
        v.as_str()
            .and_then(words)
            .ok_or_else(|| "eth_call: not words".into())
    }
}

/// The buyer's payout address (the fourth party, without `0x`) from
/// `seatOf`'s answer: one tuple with a dynamic member, so a head offset,
/// the tuple's 15 static words and the offset of `parties`, then the list.
fn buyer_payout(w: &[String]) -> Option<String> {
    let at = |i: usize| -> Option<usize> {
        let n = amount(w.get(i)?);
        (n.is_multiple_of(32) && n < 1 << 20).then_some(n as usize / 32)
    };
    let tuple = at(0)?;
    let parties = tuple + at(tuple + 15)?;
    let len = amount(w.get(parties)?);
    if len < 4 {
        return None;
    }
    let p = w.get(parties + 4)?;
    p[..24]
        .bytes()
        .all(|b| b == b'0')
        .then(|| p[24..].to_string())
}

/// The 32-byte words of an ABI answer, as 64 lowercase hex digits each.
fn words(data: &str) -> Option<Vec<String>> {
    let h = data.strip_prefix("0x")?;
    if !h.len().is_multiple_of(64) || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(
        h.to_ascii_lowercase()
            .as_bytes()
            .chunks(64)
            .map(|w| String::from_utf8_lossy(w).into_owned())
            .collect(),
    )
}

/// A word as an amount; above u128 it counts as the most (no amount of a
/// six-decimal token comes near it).
fn amount(w: &str) -> u128 {
    if w[..32].bytes().any(|b| b != b'0') {
        return u128::MAX;
    }
    u128::from_str_radix(&w[32..], 16).unwrap_or(u128::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(x: impl std::fmt::LowerHex) -> String {
        format!("{x:064x}")
    }

    #[test]
    fn selectors() {
        // `cast sig` of each (Foundry 1.8.6, the dev shell's).
        assert_eq!(hex(&selector("owed(address,address)")), "0x28079e4a");
        assert_eq!(hex(&selector("seatOf(bytes32,uint64)")), "0x091dc3e2");
    }

    #[test]
    fn the_fourth_party_is_the_buyers_payout() {
        let mut a = vec![w(0x20u8)];
        a.extend((0..15).map(|i| w(i as u8)));
        a.push(w(16 * 32u32)); // parties, after the 16 head words
        a.push(w(5u8));
        for p in 1..=5u8 {
            a.push(format!("{:0>64}", format!("{p:02x}").repeat(20)));
        }
        assert_eq!(buyer_payout(&a).unwrap(), "04".repeat(20));
        a[17] = w(3u8);
        assert!(buyer_payout(&a).is_none(), "too few parties");
        assert!(buyer_payout(&a[..3]).is_none());
    }

    #[test]
    fn words_and_amounts() {
        let v = words(&format!("0x{}{}", w(7u8), w(5_000_000u64))).unwrap();
        assert_eq!(amount(&v[0]), 7);
        assert_eq!(amount(&v[1]), 5_000_000);
        assert!(words("0x12").is_none());
        assert_eq!(amount(&format!("1{}", &w(1u8)[1..])), u128::MAX);
    }
}
