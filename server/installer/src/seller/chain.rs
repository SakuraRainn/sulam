//! Two chain reads for checking a split the operator deployed themselves
//! (step 6, the Sepolia stopgap): the code at an address (`eth_getCode`) and
//! a view call (`eth_call`), over plain JSON-RPC. And one for an unattended
//! step 6 (docs/design/unattended.md#funding-is-a-clean-stop): the payout
//! key's ETH (`eth_getBalance`). The payout key is not in Eravon's vault,
//! so `seller-wallet-balance` cannot read it.
//!
//! Why not through Eravon: the `eravon` command line has no verb that reads
//! an address's code or makes an arbitrary call (../eravon/CLI-SCHEMA.md,
//! "Verbs"). The peer programs that do (`erc call`, `era read --what code`,
//! ../eravon/CLI-SCHEMA-PEERS.md, "`erc`" and "`era`") are not installed:
//! the 0.1.5 server archives hold only `eravon` and its licences (Eravon
//! v0.1.5 CHANGELOG.en.md, "Linux server packages"), and step 1 installs
//! only `eravon`. And
//! `era read --what code` compares the code with Eravon's own standard
//! contract, not with a code hash we give it
//! (../eravon/crates/eravon-standard/src/bin/era/read.rs).
//!
//! The endpoints are Eravon's own: the nodes `seller-chain-list` answers for
//! the chain (CLI-SCHEMA.md, `<seat>-chain-list`), else `split.rpc_url`.
//! Like Eravon (CLI-SCHEMA-PEERS.md, "Common rules" 14), every endpoint is
//! asked, each must serve the expected chain, and the answers must agree.
//! An endpoint URL may carry an access key, so it is never printed: errors
//! name an endpoint by its place in the list.

use std::time::Duration;

use serde_json::{Value, json};
use ureq::Agent;

/// Makes the reader for a list of endpoints, given the step's context.
pub type MakeReader<'a> = dyn Fn(&crate::install::Ctx, Vec<String>) -> Box<dyn ChainRead> + 'a;

/// What step 6 reads from the chain. Tests answer it without a network.
pub trait ChainRead {
    /// The ETH balance of `address` in wei (`eth_getBalance`, latest block).
    fn balance(&self, address: &str) -> Result<u128, String>;
    /// The runtime code at `address` (`eth_getCode`, latest block).
    fn code(&self, address: &str) -> Result<Vec<u8>, String>;
    /// The return data of a view call (`eth_call`, latest block).
    fn call(&self, to: &str, data: &[u8]) -> Result<Vec<u8>, String>;
}

/// JSON-RPC to every endpoint in `endpoints`.
pub struct Rpc {
    agent: Agent,
    endpoints: Vec<String>,
    chain_id: u64,
}

/// The largest answer read from a node; a split's code is 2453 bytes.
const MAX_ANSWER: u64 = 1 << 20;

impl Rpc {
    pub fn new(endpoints: Vec<String>, chain_id: u64) -> Rpc {
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent("sulam-installer")
            .build()
            .into();
        Rpc {
            agent,
            endpoints,
            chain_id,
        }
    }

    /// One request to one endpoint; the `result` member.
    fn post(&self, url: &str, method: &str, params: &Value) -> Result<Value, String> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let resp = self
            .agent
            .post(url)
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|e| transport(&e))?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(format!("HTTP {status}"));
        }
        let text = resp
            .into_body()
            .into_with_config()
            .limit(MAX_ANSWER)
            .read_to_string()
            .map_err(|e| transport(&e))?;
        let v: Value = serde_json::from_str(&text).map_err(|_| "not JSON-RPC")?;
        if let Some(e) = v.get("error") {
            let msg = e.get("message").and_then(Value::as_str).unwrap_or("");
            let msg: String = msg.chars().take(120).collect();
            return Err(format!("{method}: node error {msg:?}"));
        }
        v.get("result")
            .cloned()
            .ok_or_else(|| format!("{method}: no result"))
    }

    /// `method` on one endpoint, after checking that it serves the chain.
    fn ask_one(&self, url: &str, method: &str, params: &Value) -> Result<Vec<u8>, String> {
        let id = self.post(url, "eth_chainId", &json!([]))?;
        let id = id
            .as_str()
            .and_then(|s| s.strip_prefix("0x"))
            .and_then(|s| u64::from_str_radix(s, 16).ok())
            .ok_or("eth_chainId: not a number")?;
        if id != self.chain_id {
            return Err(format!("serves chain {id}, not {}", self.chain_id));
        }
        let r = self.post(url, method, params)?;
        // A quantity (`eth_getBalance`) has no leading zeros, so it may have
        // an odd number of digits ("0x0"); data always has an even number.
        r.as_str()
            .map(|h| {
                let digits = h.strip_prefix("0x").unwrap_or(h);
                if digits.len() % 2 == 1 {
                    format!("0{digits}")
                } else {
                    digits.to_string()
                }
            })
            .and_then(|h| super::split::unhex(&h))
            .ok_or_else(|| format!("{method}: the result is not hex"))
    }

    /// `method` on every endpoint; the answers that came must agree.
    fn ask(&self, method: &str, params: Value) -> Result<Vec<u8>, String> {
        if self.endpoints.is_empty() {
            return Err("no Sepolia node to ask".into());
        }
        let mut got: Option<Vec<u8>> = None;
        let mut failed = Vec::new();
        for (i, url) in self.endpoints.iter().enumerate() {
            match self.ask_one(url, method, &params) {
                Ok(v) => match &got {
                    Some(g) if *g != v => {
                        return Err(format!(
                            "the nodes disagree on {method}: node {} differs from an earlier one",
                            i + 1
                        ));
                    }
                    _ => got = Some(v),
                },
                Err(e) => failed.push(format!("node {}: {e}", i + 1)),
            }
        }
        got.ok_or_else(|| format!("no node answered {method} ({})", failed.join("; ")))
    }
}

/// A transport error, without the URL (it may carry an access key).
fn transport(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Timeout(_) => "timed out".into(),
        ureq::Error::HostNotFound => "host not found".into(),
        ureq::Error::Io(_) | ureq::Error::ConnectionFailed => "connection failed".into(),
        ureq::Error::Tls(_) => "TLS failed".into(),
        ureq::Error::BodyExceedsLimit(_) => "answer too large".into(),
        _ => "request failed".into(),
    }
}

impl ChainRead for Rpc {
    fn balance(&self, address: &str) -> Result<u128, String> {
        quantity(&self.ask("eth_getBalance", json!([address, "latest"]))?)
    }

    fn code(&self, address: &str) -> Result<Vec<u8>, String> {
        self.ask("eth_getCode", json!([address, "latest"]))
    }

    fn call(&self, to: &str, data: &[u8]) -> Result<Vec<u8>, String> {
        let input = super::split::hex(data);
        self.ask("eth_call", json!([{"to": to, "data": input}, "latest"]))
    }
}

/// A quantity's big-endian bytes as a number; more than 128 bits is an
/// error (no balance is that large).
fn quantity(bytes: &[u8]) -> Result<u128, String> {
    let start = bytes.iter().position(|b| *b != 0).unwrap_or(bytes.len());
    let b = &bytes[start..];
    if b.len() > 16 {
        return Err("eth_getBalance: the number is too large".into());
    }
    Ok(b.iter().fold(0u128, |a, x| (a << 8) | u128::from(*x)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantities_read_as_numbers() {
        assert_eq!(quantity(&[]), Ok(0));
        assert_eq!(quantity(&[0]), Ok(0));
        assert_eq!(quantity(&[0, 0, 1, 0]), Ok(256));
        assert_eq!(
            quantity(&[0x11, 0xc3, 0x79, 0x37, 0xe0, 0x80, 0x00]),
            Ok(5_000_000_000_000_000)
        );
        assert!(quantity(&[1; 17]).is_err());
    }

    #[test]
    fn with_no_endpoint_nothing_is_asked() {
        let r = Rpc::new(vec![], 11_155_111);
        assert_eq!(r.code("0x00").unwrap_err(), "no Sepolia node to ask");
    }

    /// Opt-in, read-only: reads Circle's USDC on Sepolia through real nodes.
    /// `SULAM_TEST_SEPOLIA_RPC` holds one or more node URLs, separated by
    /// spaces. Sends no transaction.
    #[test]
    #[ignore = "needs SULAM_TEST_SEPOLIA_RPC and the network"]
    fn reads_usdc_on_sepolia() {
        let Ok(urls) = std::env::var("SULAM_TEST_SEPOLIA_RPC") else {
            panic!("set SULAM_TEST_SEPOLIA_RPC");
        };
        let urls: Vec<String> = urls.split_whitespace().map(String::from).collect();
        let r = Rpc::new(urls, 11_155_111);
        let usdc = "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238";
        assert!(!r.code(usdc).unwrap().is_empty(), "USDC has code");
        // decimals() -> 6
        let d = r.call(usdc, &[0x31, 0x3c, 0xe5, 0x67]).unwrap();
        assert_eq!(d.len(), 32);
        assert_eq!(d[31], 6);
        assert!(d[..31].iter().all(|b| *b == 0));
        // An address with no code reads as empty, which step 6 treats as a mismatch.
        let none = r
            .code("0x000000000000000000000000000000000000dEaD")
            .unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn an_unreachable_endpoint_is_not_named() {
        // Port 9 on loopback: refused at once, nothing leaves the machine.
        let url = "http://127.0.0.1:9/secret-key";
        let e = Rpc::new(vec![url.into()], 11_155_111)
            .code("0x00")
            .unwrap_err();
        assert!(
            e.starts_with("no node answered eth_getCode (node 1:"),
            "{e}"
        );
        assert!(!e.contains("secret-key") && !e.contains("127.0.0.1"), "{e}");
    }
}
