//! Shared test setup: a control server in a temporary folder, with the fake
//! `eravon` (tests/fake-eravon) as its seller seat.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use sulam_control::app::App;
use sulam_control::config::{Config, EravonConfig, Plan};
use sulam_control::util::{self, Clock};

pub const T0: i64 = 1_800_000_000;
pub const TERMS: &str = "0x00000000000000000000000000000000000000000000000000000000000000aa";
pub const BUYER: &str = "0x00000000000000000000000000000000000000b1";
pub const BAD_BUYER: &str = "0x00000000000000000000000000000000000000ee";
pub const INSTANCE: &str = "0x00000000000000000000000000000000000000c1";
pub const CASE: &str = "0x00000000000000000000000000000000000000000000000000000000000000cc";
pub const ORDER_ID: &str = "ord1";
/// 100 GB of 1024³ bytes, as the installer writes it.
pub const PLAN_BYTES: u64 = 100 * 1024 * 1024 * 1024;

pub struct Env {
    pub root: PathBuf,
    pub cfg: Config,
    pub clock: Arc<Clock>,
    /// The chain the payers are read from; by default the order was paid
    /// once, by [`BUYER`].
    pub chain: FakeChain,
}

/// Sepolia USDC (../eravon/crates/eravon-literals/src/constants.rs).
pub const USDC: &str = "0x1c7d4b196cb0c7b01d743fbc6116a902379c7238";
/// The access key in the fake endpoint's URL; it must never be logged.
pub const RPC_KEY: &str = "SECRETRPCKEY";
/// The fake chain's latest block; one block every 12 s, the latest at T0 + 1 h.
pub const LATEST: u64 = 200_000;
pub const GENESIS: i64 = T0 + 3_600 - LATEST as i64 * 12;

/// What the fake chain holds and how it behaves.
#[derive(Debug, Default)]
pub struct ChainState {
    pub chain_id: u64,
    /// `(block, from, to)` USDC transfers.
    pub transfers: Vec<(u64, String, String)>,
    /// Largest `eth_getLogs` range answered; above it, a JSON-RPC error.
    pub max_range: u64,
    /// Answers HTTP 503 with no JSON.
    pub down: bool,
    /// Methods asked, in order.
    pub asked: Vec<String>,
    /// What the order contract's `stage()` answers on [`INSTANCE`]:
    /// `(ended, buyerBps)`. `None`: the call reverts.
    pub stage: Option<(bool, u16)>,
}

/// A JSON-RPC endpoint on localhost answering `eth_chainId`,
/// `eth_blockNumber`, `eth_getBlockByNumber`, `eth_getLogs`, and `eth_call`
/// of `stage()` on [`INSTANCE`]. A host
/// name, not 127.0.0.1: log lines that hold an IP address are dropped whole,
/// and the tests read the lines that name the endpoint.
pub struct FakeChain {
    pub url: String,
    pub state: Arc<std::sync::Mutex<ChainState>>,
}

impl FakeChain {
    pub fn start() -> FakeChain {
        use std::io::{BufRead as _, BufReader, Read as _, Write as _};
        let listener = std::net::TcpListener::bind("localhost:0").unwrap();
        let url = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        let state = Arc::new(std::sync::Mutex::new(ChainState {
            chain_id: 11_155_111,
            max_range: 10_000,
            ..ChainState::default()
        }));
        let st = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let l = line.trim_end().to_ascii_lowercase();
                    if l.is_empty() {
                        break;
                    }
                    if let Some(v) = l.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; len];
                if reader.read_exact(&mut body).is_err() {
                    continue;
                }
                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let (status, answer) = answer(&mut st.lock().unwrap(), &req);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                );
            }
        });
        FakeChain { url, state }
    }

    /// One USDC transfer from `from` to the order, a little before T0.
    pub fn pay(&self, from: &str) {
        self.state.lock().unwrap().transfers.push((
            LATEST - 10,
            from.to_ascii_lowercase(),
            INSTANCE.into(),
        ));
    }

    /// Sets what `stage()` answers: `(ended, buyerBps)`.
    pub fn stage(&self, ended: bool, buyer_bps: u16) {
        self.state.lock().unwrap().stage = Some((ended, buyer_bps));
    }

    pub fn set_down(&self, down: bool) {
        self.state.lock().unwrap().down = down;
    }

    pub fn asked(&self) -> Vec<String> {
        self.state.lock().unwrap().asked.clone()
    }
}

fn answer(s: &mut ChainState, req: &Value) -> (u16, String) {
    let method = req["method"].as_str().unwrap_or("").to_string();
    s.asked.push(method.clone());
    if s.down {
        return (503, "busy".into());
    }
    let hex = |n: u64| format!("0x{n:x}");
    let num = |v: &Value| {
        u64::from_str_radix(v.as_str().unwrap_or("").trim_start_matches("0x"), 16).unwrap_or(0)
    };
    let topic = |a: &str| format!("0x{:0>64}", a.trim_start_matches("0x"));
    let result = match method.as_str() {
        "eth_chainId" => json!(hex(s.chain_id)),
        "eth_blockNumber" => json!(hex(LATEST)),
        "eth_getBlockByNumber" => {
            let n = num(&req["params"][0]);
            json!({"number": hex(n), "timestamp": hex((GENESIS + n as i64 * 12) as u64)})
        }
        "eth_getLogs" => {
            let f = &req["params"][0];
            let (from, to) = (num(&f["fromBlock"]), num(&f["toBlock"]));
            if to - from + 1 > s.max_range {
                let e = json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32005, "message": "range too large"}});
                return (200, e.to_string());
            }
            let want_to = f["topics"][2].as_str().unwrap_or("").to_string();
            let logs: Vec<Value> = s
                .transfers
                .iter()
                .filter(|(b, _, t)| (from..=to).contains(b) && topic(t) == want_to)
                .map(|(b, from, t)| {
                    json!({"address": USDC, "blockNumber": hex(*b), "removed": false,
                           "topics": ["0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef", topic(from), topic(t)],
                           "data": "0x00000000000000000000000000000000000000000000000000000000004c4b40"})
                })
                .collect();
            json!(logs)
        }
        "eth_call" => {
            let c = &req["params"][0];
            let to = c["to"].as_str().unwrap_or("").to_ascii_lowercase();
            // keccak256("stage()")[0..4], written out here on its own.
            let stage = match s.stage {
                Some(st) if to == INSTANCE && c["data"] == "0xc040e6b8" => st,
                _ => {
                    let e = json!({"jsonrpc": "2.0", "id": 1, "error": {"code": 3, "message": "execution reverted"}});
                    return (200, e.to_string());
                }
            };
            let word = |a: &str| topic(a).trim_start_matches("0x").to_string();
            // (sellerKey, buyerKey, ended, buyerBps, seriesJudge, caseId).
            json!(format!(
                "0x{}{}{:064x}{:064x}{}{}",
                word("0x00000000000000000000000000000000000000a1"),
                word(BUYER),
                u8::from(stage.0),
                stage.1,
                word("0x00000000000000000000000000000000000000d1"),
                CASE.trim_start_matches("0x"),
            ))
        }
        _ => {
            let e = json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32601, "message": "no such method"}});
            return (200, e.to_string());
        }
    };
    (
        200,
        json!({"jsonrpc": "2.0", "id": 1, "result": result}).to_string(),
    )
}

pub fn temp_dir(tag: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let p = std::env::temp_dir().join(format!(
        "sulam-control-it-{tag}-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        util::hex(&util::random_bytes::<4>())
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

pub fn fake_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fake-eravon")
}

impl Env {
    pub fn new(tag: &str, send: bool) -> Env {
        use std::os::unix::fs::PermissionsExt as _;
        let root = temp_dir(tag);
        let data = root.join("eravon-data");
        std::fs::create_dir_all(data.join("fake")).unwrap();
        let pass = root.join("passcode");
        std::fs::write(&pass, "not-a-real-passcode").unwrap();
        std::fs::set_permissions(&pass, std::fs::Permissions::from_mode(0o600)).unwrap();
        let list = root.join("sanctions.txt");
        std::fs::write(
            &list,
            format!("# OFAC SDN, published 12/10/2026\n# fetched {T0}\n{BAD_BUYER}\n"),
        )
        .unwrap();
        let chain = FakeChain::start();
        chain.pay(BUYER);
        let cfg = Config {
            state_dir: root.join("state"),
            pki_dir: root.join("pki"),
            mgmt_listen: "127.0.0.1:0".into(),
            mgmt_addr: "127.0.0.1:9443".into(),
            web_listen: "127.0.0.1:0".into(),
            web_tls: None,
            public_url: "https://shop.example:8443".into(),
            admin_socket: root.join("run/control.sock"),
            chain_id: 11_155_111,
            plans: vec![Plan {
                id: "p100".into(),
                title: "100 GB / 30 days".into(),
                bytes: PLAN_BYTES,
                days: 30,
                price: "5 USDC".into(),
                link: "eravon://open?e=AAAA".into(),
                terms_hashes: vec![TERMS.into()],
            }],
            eravon: EravonConfig {
                bin: fake_bin(),
                data,
                passcode_file: Some(pass),
                send,
                timeout_secs: 20,
            },
            sanctions_list: Some(list),
            rpc_urls: vec![format!("{}/v3/{RPC_KEY}?key={RPC_KEY}", chain.url)],
            usdc: Some(USDC.into()),
            watch_interval_secs: 30,
        };
        let clock = Arc::new(Clock::default());
        clock.set(T0);
        Env {
            root,
            cfg,
            clock,
            chain,
        }
    }

    pub fn open(&self) -> Arc<App> {
        App::open(self.cfg.clone(), self.clock.clone()).unwrap()
    }

    pub fn fake_dir(&self) -> PathBuf {
        self.cfg.eravon.data.join("fake")
    }

    /// Writes a canned answer for `name` (`verb`, `verb@key`, `verb@key@send`).
    pub fn answer(&self, name: &str, v: &Value, exit: i32) {
        std::fs::write(self.fake_dir().join(format!("{name}.json")), v.to_string()).unwrap();
        let e = self.fake_dir().join(format!("{name}.exit"));
        if exit == 0 {
            let _ = std::fs::remove_file(e);
        } else {
            std::fs::write(e, exit.to_string()).unwrap();
        }
    }

    pub fn calls(&self) -> String {
        std::fs::read_to_string(self.fake_dir().join("calls.log")).unwrap_or_default()
    }

    /// Answers for one order paid by `buyer`, funded and ready to open.
    pub fn order_ready(&self, buyer: &str) {
        self.answer(
            "seller-receipt-paste",
            &json!({"ok": true, "budget": INSTANCE, "buyerKey": buyer, "candidate": 0,
                    "caseId": CASE, "id": ORDER_ID, "instance": INSTANCE, "openBy": T0 + 86400, "verdict": "ok"}),
            0,
        );
        self.watch("ready", "");
        self.answer(
            &format!("seller-watch@{ORDER_ID}@send"),
            &watch_answer("deployed", "deploy"),
            0,
        );
        self.answer(
            "seller-watch",
            &json!({"ok": true, "enrolled": [], "foreign": 0, "marked": [], "failed": [], "ticked": [], "sends": [], "txs": []}),
            0,
        );
        self.answer(
            "seller-order-list",
            &json!({"ok": true, "agreement": "single", "count": 0, "foreign": 0, "rows": []}),
            0,
        );
        self.show("awaitAccept", 0);
    }

    pub fn watch(&self, state: &str, sent: &str) {
        self.answer(
            &format!("seller-watch@{ORDER_ID}"),
            &watch_answer(state, sent),
            0,
        );
    }

    pub fn show(&self, state: &str, deadline: i64) {
        self.show_with(state, deadline, json!([]));
    }

    /// [`Env::show`] with the order's chain events (`detail.record`):
    /// `[{"name": …, "tx": …}]`.
    pub fn show_with(&self, state: &str, deadline: i64, record: Value) {
        self.show_fee(state, deadline, record, json!({}));
    }

    /// [`Env::show_with`] with `detail.fee` (price, and the split once the
    /// case is closed; see [`fee`]).
    pub fn show_fee(&self, state: &str, deadline: i64, record: Value, fee: Value) {
        self.answer(
            &format!("seller-order-show@{INSTANCE}"),
            &json!({"ok": true, "agreement": "single", "instance": INSTANCE,
                    "order": {"record": ORDER_ID, "instance": INSTANCE, "caseId": CASE, "state": state,
                              "deadline": deadline, "buyer": BUYER, "chainId": 11155111},
                    "status": {"seats": "1"}, "history": [], "moments": 0, "fee": {}, "terms": "ok",
                    "detail": {"record": record, "fee": fee}}),
            0,
        );
    }
}

/// The price of the test plan in base units (5 USDC, 6 decimals).
pub const PRICE: &str = "5000000";

/// `detail.fee` of `seller-order-show`: the price, and `split` with the
/// seller's payout when given (absent until the case is closed). Sulam
/// does not read it: a closed case's outcome comes from `stage()`
/// ([`FakeChain::stage`]); tests put misleading values here to show that.
pub fn fee(seller: Option<&str>) -> Value {
    let mut f = json!({"amount": PRICE, "amountWord": "5 USDC", "deposit": "0", "judgeFee": "10500",
                       "lf": "10500", "lfHeld": "0"});
    if let Some(s) = seller {
        f["split"] = json!({"bondToBuyer": "0", "buyer": "0", "judge": "10500", "seller": s});
    }
    f
}

pub fn watch_answer(state: &str, sent: &str) -> Value {
    json!({"ok": true, "agreement": "single", "balance": "5000000", "caseId": CASE,
           "deployTx": if state == "deployed" { "0xd0" } else { "" }, "expireTx": "", "gap": "", "gapNote": "",
           "id": ORDER_ID, "instance": INSTANCE, "need": "5000000", "note": "", "notice": "",
           "say": "", "state": state, "verdict": "ok", "sent": sent, "txs": []})
}

pub fn sent_answer(action: &str, tx: &str) -> Value {
    json!({"ok": true, "action": action, "instance": INSTANCE,
           "tx": {"data": "0x", "to": INSTANCE, "value": "0"}, "sent": true, "txHash": tx,
           "receipt": {"status": 1, "waited": true}})
}

/// A receipt text with the given terms hash and buyer.
pub fn receipt(terms: &str, buyer: &str) -> String {
    let doc = json!({"v": 1, "termsHash": terms, "candidate": 0, "buyerKey": buyer, "buyerPayout": buyer,
                     "openBy": 1, "prev": "0x0000000000000000000000000000000000000000", "sig": "0x00", "seq": 0});
    format!(
        "eravon-receipt:{}",
        util::b64url(doc.to_string().as_bytes())
    )
}
