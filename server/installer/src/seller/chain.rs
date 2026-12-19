//! The chain reads for checking a split the operator deployed themselves
//! (step 6, the stopgap): the code at an address (`eth_getCode`), a view
//! call (`eth_call`), and the transaction that created it with its receipt
//! (`eth_getTransactionByHash`, `eth_getTransactionReceipt`), over plain
//! JSON-RPC. And one for an unattended step 6
//! (docs/design/unattended.md#funding-is-a-clean-stop): the payout key's
//! ETH (`eth_getBalance`). The payout key is not in Eravon's vault, so
//! `seller-wallet-balance` cannot read it.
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
    /// Transaction `hash` with its receipt; `None` when the chain does not
    /// know it.
    fn creation(&self, hash: &str) -> Result<Option<Creation>, String>;
}

/// A transaction and its receipt: the parts that tell what it created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Creation {
    /// The sender, lowercase `0x…`.
    pub from: String,
    pub nonce: u64,
    /// The recipient, lowercase; `None` for a contract creation.
    pub to: Option<String>,
    /// The transaction's input: for a creation, the creation code.
    pub input: Vec<u8>,
    /// The receipt says it succeeded (`status` 1).
    pub succeeded: bool,
    /// The receipt's `contractAddress`, lowercase.
    pub contract: Option<String>,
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

    /// Checks that the endpoint serves the chain.
    fn chain_ok(&self, url: &str) -> Result<(), String> {
        let id = self.post(url, "eth_chainId", &json!([]))?;
        let id = id
            .as_str()
            .and_then(|s| s.strip_prefix("0x"))
            .and_then(|s| u64::from_str_radix(s, 16).ok())
            .ok_or("eth_chainId: not a number")?;
        if id != self.chain_id {
            return Err(format!("serves chain {id}, not {}", self.chain_id));
        }
        Ok(())
    }

    /// `method` on every endpoint, its hex result as bytes.
    fn ask(&self, method: &str, params: Value) -> Result<Vec<u8>, String> {
        self.each(method, |url| {
            let r = self.post(url, method, &params)?;
            // A quantity (`eth_getBalance`) has no leading zeros, so it may
            // have an odd number of digits ("0x0"); data always has an even
            // number.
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
        })
    }

    /// `one` on every endpoint that serves the chain; the answers that came
    /// must agree. `what` names the read in errors.
    fn each<T: PartialEq>(
        &self,
        what: &str,
        one: impl Fn(&str) -> Result<T, String>,
    ) -> Result<T, String> {
        if self.endpoints.is_empty() {
            return Err("no node to ask".into());
        }
        let mut got: Option<T> = None;
        let mut failed = Vec::new();
        for (i, url) in self.endpoints.iter().enumerate() {
            match self.chain_ok(url).and_then(|()| one(url)) {
                Ok(v) => match &got {
                    Some(g) if *g != v => {
                        return Err(format!(
                            "the nodes disagree on {what}: node {} differs from an earlier one",
                            i + 1
                        ));
                    }
                    _ => got = Some(v),
                },
                Err(e) => failed.push(format!("node {}: {e}", i + 1)),
            }
        }
        got.ok_or_else(|| format!("no node answered {what} ({})", failed.join("; ")))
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

    fn creation(&self, hash: &str) -> Result<Option<Creation>, String> {
        self.each("transaction", |url| {
            let tx = self.post(url, "eth_getTransactionByHash", &json!([hash]))?;
            if tx.is_null() {
                return Ok(None);
            }
            let receipt = self.post(url, "eth_getTransactionReceipt", &json!([hash]))?;
            if receipt.is_null() {
                return Err("the transaction is not in a block yet".into());
            }
            creation_of(&tx, &receipt).map(Some)
        })
    }
}

/// A [`Creation`] from a node's transaction and receipt objects.
pub fn creation_of(tx: &Value, receipt: &Value) -> Result<Creation, String> {
    let addr = |v: &Value, what: &str| -> Result<Option<String>, String> {
        match v {
            Value::Null => Ok(None),
            Value::String(s) if sulam_core::eth::parse_address(s).is_some() => {
                Ok(Some(s.to_ascii_lowercase()))
            }
            _ => Err(format!("{what}: not an address")),
        }
    };
    let num = |v: &Value, what: &str| -> Result<u64, String> {
        v.as_str()
            .and_then(|s| s.strip_prefix("0x"))
            .and_then(|s| u64::from_str_radix(s, 16).ok())
            .ok_or_else(|| format!("{what}: not a number"))
    };
    Ok(Creation {
        from: addr(&tx["from"], "from")?.ok_or("from: missing")?,
        nonce: num(&tx["nonce"], "nonce")?,
        to: addr(&tx["to"], "to")?,
        input: tx["input"]
            .as_str()
            .and_then(super::split::unhex)
            .ok_or("input: not hex")?,
        succeeded: num(&receipt["status"], "status")? == 1,
        contract: addr(&receipt["contractAddress"], "contractAddress")?,
    })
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
        assert_eq!(r.code("0x00").unwrap_err(), "no node to ask");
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

    #[test]
    fn a_creation_is_read_from_the_transaction_and_its_receipt() {
        let tx = json!({
            "from": "0x7777777777777777777777777777777777777777",
            "nonce": "0x2",
            "to": null,
            "input": "0x6080fe",
            "hash": "0xaa",
            "yParity": "0x1"
        });
        let receipt = json!({
            "status": "0x1",
            "contractAddress": "0xAbCdEf0000000000000000000000000000000001",
            "l1Fee": "0x5"
        });
        assert_eq!(
            creation_of(&tx, &receipt).unwrap(),
            Creation {
                from: "0x7777777777777777777777777777777777777777".into(),
                nonce: 2,
                to: None,
                input: vec![0x60, 0x80, 0xfe],
                succeeded: true,
                contract: Some("0xabcdef0000000000000000000000000000000001".into()),
            }
        );
        // A call, and a failed creation.
        let mut call = tx.clone();
        call["to"] = json!("0x1111111111111111111111111111111111111111");
        let failed = json!({"status": "0x0", "contractAddress": null});
        let c = creation_of(&call, &failed).unwrap();
        assert_eq!(
            c.to.as_deref(),
            Some("0x1111111111111111111111111111111111111111")
        );
        assert!(!c.succeeded && c.contract.is_none());
        // Malformed members are refused, not guessed.
        let mut bad = tx.clone();
        bad["input"] = json!("0x6");
        assert!(creation_of(&bad, &receipt).unwrap_err().contains("input"));
        let mut bad = tx;
        bad["from"] = json!("0x12");
        assert!(creation_of(&bad, &receipt).unwrap_err().contains("from"));
    }

    #[test]
    fn a_creation_read_from_an_unreachable_node_names_no_url() {
        let url = "http://127.0.0.1:9/secret-key";
        let e = Rpc::new(vec![url.into()], 8453)
            .creation("0xaa")
            .unwrap_err();
        assert!(
            e.starts_with("no node answered transaction (node 1:"),
            "{e}"
        );
        assert!(!e.contains("secret-key"), "{e}");
    }
}
