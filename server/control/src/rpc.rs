//! A small JSON-RPC client for the endpoints in the control server's config
//! (`rpc_urls`, docs/design/control.md#sanctions-list), shared by the payer
//! read ([`crate::payers`]) and the dispute outcome read ([`stage_buyer_bps`],
//! docs/design/control.md#disputes).
//!
//! Logs (G6, AGENTS.md): an endpoint is named by its host only, as the URL
//! may carry an access key (as Eravon's CLI-SCHEMA.md rule 9 does), and no
//! address is ever logged. The reasons returned here are fixed words, never
//! the URL or an address; a JSON-RPC error adds the endpoint's message,
//! cleaned first ([`clean_message`]).

use std::time::Duration;

use serde_json::{Value, json};

use crate::config::Config;

/// Seconds one JSON-RPC request may take.
const TIMEOUT_SECS: u64 = 20;
/// Largest answer read.
const BODY_LIMIT: u64 = 16 * 1024 * 1024;

/// The selector of the order contract's `stage()` view:
/// `keccak256("stage()")[0..4]`. This crate has no keccak, so it is written
/// out; derived with `nix develop -c cast sig "stage()"` (foundry 1.8.6) and
/// checked against `forge inspect src/Eravon.sol:Eravon methodIdentifiers`
/// in ../eravon base/eravon-standard. Eravon's own reader uses the same view
/// (../eravon crates/eravon-standard/src/chain.rs `stage`).
pub const STAGE_SELECTOR: &str = "0xc040e6b8";
/// The whole price, in basis points.
pub const FULL_BPS: u16 = 10_000;

/// The buyer's share of the price at the end of the case, in basis points,
/// from the order contract's `stage()` view (../eravon
/// base/eravon-standard/src/Eravon.sol `stage()`), read with `eth_call` on
/// `instance` through the first endpoint that answers on `cfg.chain_id`.
///
/// `Err` holds one fixed reason per endpoint tried (`host: why`), for a log
/// line: no endpoint, none answered, a malformed answer, or the instance
/// says it has not ended.
pub async fn stage_buyer_bps(cfg: &Config, instance: &str) -> Result<u16, String> {
    let urls = cfg.rpc_urls.clone();
    let chain = cfg.chain_id;
    let instance = instance.to_ascii_lowercase();
    tokio::task::spawn_blocking(move || {
        if urls.is_empty() {
            return Err("no rpc_urls in the config".to_string());
        }
        if !is_address(&instance) {
            return Err("the order's instance is not an address".to_string());
        }
        let mut whys = Vec::new();
        for url in &urls {
            match Rpc::new(url).buyer_bps(chain, &instance) {
                Ok(b) => return Ok(b),
                Err(why) => whys.push(format!("{}: {why}", host_of(url))),
            }
        }
        Err(whys.join("; "))
    })
    .await
    .map_err(|_| "the read stopped".to_string())?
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

/// Why an endpoint gave no usable answer. Fixed words, never the URL or an
/// address; a JSON-RPC error's message only as [`clean_message`] left it.
pub type Why = String;

/// The most characters of an endpoint's error message kept.
const MESSAGE_MAX: usize = 160;

/// An endpoint's error message, made safe to store and log: printable
/// ASCII only; each `0x` and 40 or more hex digits (an address or a hash)
/// becomes `0x…`; anything like a URL (`http://`, `https://`, `ws://`,
/// `wss://`, up to the next space) becomes `<url>`; at most
/// [`MESSAGE_MAX`] characters. `None` when nothing is left.
pub fn clean_message(m: &str) -> Option<String> {
    let ascii: String = m.chars().filter(|c| matches!(c, ' '..='~')).collect();
    let mut out = String::new();
    for (i, word) in ascii.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&clean_word(word));
    }
    let out = out.trim();
    if out.is_empty() {
        return None;
    }
    Some(out.chars().take(MESSAGE_MAX).collect())
}

/// One space-free piece of a message: from a URL scheme on, `<url>`;
/// before it, long hex runs cut to `0x…`.
fn clean_word(w: &str) -> String {
    let low = w.to_ascii_lowercase();
    let url_at = ["http://", "https://", "ws://", "wss://"]
        .iter()
        .filter_map(|s| low.find(s))
        .min();
    let (head, url) = match url_at {
        Some(at) => (&w[..at], true),
        None => (w, false),
    };
    let mut out = String::new();
    let b = head.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'0' && b.get(i + 1).is_some_and(|c| *c == b'x' || *c == b'X') {
            let digits = b[i + 2..]
                .iter()
                .take_while(|c| c.is_ascii_hexdigit())
                .count();
            if digits >= 40 {
                out.push_str("0x…");
                i += 2 + digits;
                continue;
            }
        }
        out.push(b[i] as char);
        i += 1;
    }
    if url {
        out.push_str("<url>");
    }
    out
}

pub struct Rpc<'a> {
    url: &'a str,
    agent: ureq::Agent,
}

pub enum Fail {
    /// The request did not get an answer at all.
    Net(Why),
    /// A JSON-RPC error: the endpoint answered but refused. Its code, and
    /// its message as [`clean_message`] left it.
    Refused(i64, Option<String>),
}

impl From<Fail> for Why {
    fn from(f: Fail) -> Why {
        match f {
            Fail::Net(w) => w,
            Fail::Refused(c, None) => format!("rpc error {c}"),
            Fail::Refused(c, Some(m)) => format!("rpc error {c}: {m}"),
        }
    }
}

impl<'a> Rpc<'a> {
    pub fn new(url: &'a str) -> Rpc<'a> {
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

    pub fn call(&self, method: &str, params: Value) -> Result<Value, Fail> {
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
                e.get("message")
                    .and_then(Value::as_str)
                    .and_then(clean_message),
            ));
        }
        if !(200..300).contains(&status) {
            return Err(Fail::Net(format!("HTTP {status}")));
        }
        v.get("result")
            .cloned()
            .ok_or_else(|| Fail::Net("no result".into()))
    }

    pub fn quantity(&self, method: &str, params: Value) -> Result<u64, Why> {
        let v = self.call(method, params)?;
        hex_u64(&v).ok_or_else(|| format!("{method}: not a number"))
    }

    /// Fails unless the endpoint is on `chain`.
    pub fn on_chain(&self, chain: u64) -> Result<(), Why> {
        if self.quantity("eth_chainId", json!([]))? != chain {
            return Err("on another chain".into());
        }
        Ok(())
    }

    fn buyer_bps(&self, chain: u64, instance: &str) -> Result<u16, Why> {
        self.on_chain(chain)?;
        let out = self.call(
            "eth_call",
            json!([{"to": instance, "data": STAGE_SELECTOR}, "latest"]),
        )?;
        let out = out.as_str().ok_or("eth_call: not a string")?;
        decode_stage(out)
    }
}

/// The buyer's share in basis points from `stage()`'s answer, once the
/// instance has ended. Six 32-byte words (../eravon
/// base/eravon-standard/src/Eravon.sol `stage()` returns `(address, address,
/// bool, uint16, address, bytes32)`: seller key, buyer key, ended, buyerBps,
/// series judge, salt). Each word must fit its declared type, as Eravon's
/// reader checks (../eravon crates/eravon-standard/src/chain.rs `stage`),
/// and the share at most the whole price.
pub fn decode_stage(hex: &str) -> Result<u16, Why> {
    let h = hex.strip_prefix("0x").ok_or("stage(): not hex")?;
    if h.len() != 6 * 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("stage(): not six words".into());
    }
    let word = |i: usize| &h[64 * i..64 * (i + 1)];
    // Leading zero digits each word must have: its type's width.
    let narrow =
        |i: usize, keep_digits: usize| word(i)[..64 - keep_digits].bytes().all(|b| b == b'0');
    if !narrow(0, 40) || !narrow(1, 40) || !narrow(2, 2) || !narrow(3, 4) || !narrow(4, 40) {
        return Err("stage(): a word wider than its type".into());
    }
    match &word(2)[62..] {
        "01" => {}
        "00" => return Err("stage(): the case has not ended".into()),
        _ => return Err("stage(): ended is not a bool".into()),
    }
    let bps = u16::from_str_radix(&word(3)[60..], 16).map_err(|_| "stage(): bad buyerBps")?;
    if bps > FULL_BPS {
        return Err("stage(): buyerBps above 10000".into());
    }
    Ok(bps)
}

fn is_address(a: &str) -> bool {
    a.strip_prefix("0x")
        .is_some_and(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn hex_u64(v: &Value) -> Option<u64> {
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
        assert_eq!(hex_u64(&json!("0x10")), Some(16));
        assert_eq!(hex_u64(&json!(16)), None);
    }

    /// Answers each request on a local port with `body`, as an endpoint
    /// would; gives its URL.
    fn endpoint(body: &'static str) -> String {
        use std::io::{BufRead, BufReader, Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v3/KEY", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { return };
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut len = 0;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut req = vec![0; len];
                let _ = r.read_exact(&mut req);
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        url
    }

    fn why(body: &'static str) -> Why {
        match Rpc::new(&endpoint(body)).call("eth_getLogs", json!([])) {
            Err(f) => f.into(),
            Ok(v) => panic!("answered {v}"),
        }
    }

    /// The endpoint's message is kept, cleaned: no address, no URL, only
    /// printable ASCII, at most 160 characters.
    #[test]
    fn an_rpc_error_keeps_its_message_cleaned() {
        const BODY: &str = concat!(
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"#,
            r#""block range is too large for 0x1111111111111111111111111111111111111111 "#,
            r#"(see https://rpc.example/v2/SECRETKEY?x=1) \u00e9t\u00e9 limit "#,
            r#"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"#,
            r#"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"#,
            r#"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"#,
            r#"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}"#
        );
        let w = why(BODY);
        let m = w.strip_prefix("rpc error -32602: ").expect(&w);
        assert!(
            m.starts_with("block range is too large for 0x… (see <url> t limit aaa"),
            "{m}"
        );
        assert_eq!(m.chars().count(), 160, "{m}");
        assert!(
            !w.contains("1111") && !w.contains("SECRETKEY") && !w.contains("rpc.example"),
            "{w}"
        );
        assert!(m.chars().all(|c| matches!(c, ' '..='~' | '…')), "{m}");

        // No message, or nothing left of it: the code alone.
        assert_eq!(
            why(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32005}}"#),
            "rpc error -32005"
        );
        assert_eq!(
            why(r#"{"jsonrpc":"2.0","id":1,"error":{"code":3,"message":"\u00e9"}}"#),
            "rpc error 3"
        );
    }

    #[test]
    fn messages_are_cleaned() {
        let a = format!("0x{}", "ab".repeat(32));
        assert_eq!(
            clean_message(&format!("bad hash {a}, from 0X{}", "1".repeat(40))).as_deref(),
            Some("bad hash 0x…, from 0x…")
        );
        assert_eq!(
            clean_message("short 0x1234 stays").as_deref(),
            Some("short 0x1234 stays")
        );
        assert_eq!(
            clean_message("see wss://node.example/k and HTTP://x.example").as_deref(),
            Some("see <url> and <url>")
        );
        assert_eq!(
            clean_message("at:https://x.example/k").as_deref(),
            Some("at:<url>")
        );
        assert_eq!(
            clean_message("rate\nlimit\u{7}ed").as_deref(),
            Some("ratelimited")
        );
        assert_eq!(clean_message("限流"), None);
        assert_eq!(clean_message(&"x".repeat(300)).unwrap().len(), 160);
    }

    #[test]
    fn stage_selector_is_pinned() {
        // keccak256("stage()") = 0xc040e6b8…; `cast sig "stage()"`.
        assert_eq!(STAGE_SELECTOR, "0xc040e6b8");
    }

    fn stage_answer(ended: &str, bps: &str) -> String {
        let addr = |b: &str| format!("{}{}", "0".repeat(24), b.repeat(20));
        format!(
            "0x{}{}{:0>64}{:0>64}{}{}",
            addr("aa"),
            addr("bb"),
            ended,
            bps,
            addr("cc"),
            "dd".repeat(32)
        )
    }

    #[test]
    fn stage_words_decode() {
        assert_eq!(decode_stage(&stage_answer("1", "fa0")), Ok(4000));
        assert_eq!(decode_stage(&stage_answer("1", "0")), Ok(0));
        assert_eq!(decode_stage(&stage_answer("1", "2710")), Ok(10_000));
        assert!(decode_stage(&stage_answer("0", "0")).is_err(), "not ended");
        assert!(decode_stage(&stage_answer("2", "0")).is_err(), "not a bool");
        assert!(
            decode_stage(&stage_answer("1", "2711")).is_err(),
            "above 10000"
        );
        assert!(
            decode_stage(&stage_answer("1", "10000")).is_err(),
            "wider than uint16"
        );
        assert!(decode_stage("0x").is_err());
        assert!(decode_stage(&stage_answer("1", "0")[..300]).is_err());
        assert!(decode_stage(&format!("{}00", stage_answer("1", "0"))).is_err());
    }

    #[test]
    fn only_addresses_are_called() {
        assert!(is_address(&format!("0x{}", "ab".repeat(20))));
        assert!(!is_address("0x12"));
        assert!(!is_address(&"ab".repeat(21)));
    }
}
