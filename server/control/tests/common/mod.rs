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
/// The buyer's refund address as the order contract lists it (`seatOf`).
pub const REFUND_TO: &str = "0x00000000000000000000000000000000000000b3";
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

/// Sepolia USDC (Eravon v0.1.5 crates/eravon-literals/src/constants.rs:91).
pub const USDC: &str = "0x1c7d4b196cb0c7b01d743fbc6116a902379c7238";
/// Sepolia USDT (Eravon v0.1.5 crates/eravon-literals/src/constants.rs:93).
pub const USDT: &str = "0xaa8e23fb1079ea71e0a56f48a2aa51851d8433d0";
/// The access key in the fake endpoint's URL; it must never be logged.
pub const RPC_KEY: &str = "SECRETRPCKEY";
/// The fake chain's latest block; one block every 12 s, the latest at T0 + 1 h.
pub const LATEST: u64 = 200_000;
pub const GENESIS: i64 = T0 + 3_600 - LATEST as i64 * 12;

/// What the fake chain holds and how it behaves.
#[derive(Debug, Default)]
pub struct ChainState {
    pub chain_id: u64,
    /// `(block, from, to)` transfers of [`ChainState::token`].
    pub transfers: Vec<(u64, String, String)>,
    /// The token the transfers are in, lowercase; `None`: [`USDC`].
    /// `eth_getLogs` for another token's address finds none of them.
    pub token: Option<String>,
    /// Largest `eth_getLogs` range answered; above it, a JSON-RPC error.
    pub max_range: u64,
    /// Answers HTTP 503 with no JSON.
    pub down: bool,
    /// Methods asked, in order.
    pub asked: Vec<String>,
    /// What the order contract's `stage()` answers on [`INSTANCE`]:
    /// `(ended, buyerBps)`. `None`: the call reverts.
    pub stage: Option<(bool, u16)>,
    /// A SulamSplit and the payout key's account, for `sulam-control payout`.
    pub split: Option<SplitSim>,
    /// What [`INSTANCE`]'s `owed(REFUND_TO, token)` answers: money a refund
    /// left in the order contract. 0: it reached the buyer.
    pub owed: u128,
}

/// The fake chain's model of a SulamSplit (contracts/split/src/SulamSplit.sol)
/// and of the one account that sends to it. Transactions are decoded from
/// their RLP and take effect at once (mined in the block they are sent in).
#[derive(Debug, Default)]
pub struct SplitSim {
    /// The split's address, lowercase.
    pub address: String,
    /// `(address lowercase, bps)`: the first is the donation recipient
    /// (`donationRecipients()`), the others the contributors.
    pub recipients: Vec<(String, u128)>,
    /// The token held by the split.
    pub balance: u128,
    /// `owed`, by recipient index.
    pub owed: Vec<u128>,
    /// A recipient whose transfer the token refuses (frozen).
    pub frozen: Option<String>,
    /// The sender's ETH, its nonce, and how many of its transactions are
    /// pending (counted in the "pending" nonce, not mined).
    pub eth: u128,
    pub nonce: u64,
    pub pending: u64,
    pub base_fee: u128,
    /// The chain has no base fee (legacy transactions only).
    pub legacy: bool,
    /// `eth_sendRawTransaction` number `n` (from 0) is refused.
    pub refuse_send: Option<usize>,
    /// Calls sent, in order: `distribute()` or `withdraw(0x…)`, and the
    /// transaction type (2 or legacy 0).
    pub sent: Vec<(String, u8)>,
    /// Receipt status by transaction hash.
    pub receipts: std::collections::HashMap<String, u8>,
    pub sends: usize,
}

impl SplitSim {
    pub fn total_owed(&self) -> u128 {
        self.owed.iter().sum()
    }

    pub fn undistributed(&self) -> u128 {
        self.balance.saturating_sub(self.total_owed())
    }

    fn index(&self, a: &str) -> Option<usize> {
        self.recipients.iter().position(|(r, _)| r == a)
    }

    fn distribute(&mut self) -> bool {
        let amount = self.undistributed();
        if amount == 0 {
            return false;
        }
        for i in 0..self.recipients.len() {
            self.owed[i] += amount * self.recipients[i].1 / 10_000;
        }
        true
    }

    fn withdraw(&mut self, a: &str) -> bool {
        let Some(i) = self.index(a) else { return false };
        if self.owed[i] == 0 || self.frozen.as_deref() == Some(a) {
            return false;
        }
        self.balance -= self.owed[i];
        self.owed[i] = 0;
        true
    }

    /// Whether the call would succeed now (what `eth_estimateGas` checks).
    fn would(&self, data: &str) -> bool {
        let d = data.trim_start_matches("0x");
        match &d[..8.min(d.len())] {
            "e4fc6b6d" => self.undistributed() > 0,
            "51cff8d9" => {
                let a = format!("0x{}", &d[32..]);
                self.index(&a)
                    .is_some_and(|i| self.owed[i] > 0 && self.frozen.as_deref() != Some(&a))
            }
            _ => false,
        }
    }
}

/// Gas every fake transaction uses.
pub const SIM_GAS: u64 = 60_000;

/// An ABI word of `n`.
fn word(n: u128) -> String {
    format!("{n:064x}")
}

fn split_call(sim: &SplitSim, data: &str) -> Option<String> {
    let d = data.trim_start_matches("0x");
    let list = |rs: &[(String, u128)]| {
        // (address[], uint256[])
        let n = rs.len() as u128;
        let mut s = word(0x40) + &word(0x40 + 32 * (n + 1));
        s += &word(n);
        for (a, _) in rs {
            s += &format!("{:0>64}", a.trim_start_matches("0x"));
        }
        s += &word(n);
        for (_, b) in rs {
            s += &word(*b);
        }
        s
    };
    let out = match &d[..8.min(d.len())] {
        "eb72c8d8" => word(sim.undistributed()),
        "e7fa9f7d" => word(sim.total_owed()),
        "df18e047" => {
            let a = format!("0x{}", &d[32..]);
            word(sim.index(&a).map_or(0, |i| sim.owed[i]))
        }
        "28763664" => list(&sim.recipients[..1]),
        "6e7e3b2b" => list(&sim.recipients[1..]),
        _ => return None,
    };
    Some(format!("0x{out}"))
}

/// Applies a raw transaction: answers its hash, or a JSON-RPC error.
fn split_send(sim: &mut SplitSim, raw: &str) -> Result<String, String> {
    use sulam_core::eth::{self, rlp};
    let bytes = eth::unhex(raw).ok_or("not hex")?;
    let n = sim.sends;
    sim.sends += 1;
    if sim.refuse_send == Some(n) {
        return Err("refused".into());
    }
    let (kind, item) = if bytes.first() == Some(&2) {
        (2u8, rlp::decode(&bytes[1..]).ok_or("bad rlp")?)
    } else {
        (0u8, rlp::decode(&bytes).ok_or("bad rlp")?)
    };
    let f = item.as_list().ok_or("not a list")?;
    // Type 2: chainId, nonce, tip, maxFee, gas, to, value, data, …
    // Legacy: nonce, gasPrice, gas, to, value, data, v, r, s.
    let (nonce, price, to, data) = if kind == 2 {
        (&f[1], &f[3], &f[5], &f[7])
    } else {
        (&f[0], &f[1], &f[3], &f[5])
    };
    if nonce.as_uint().unwrap_or(0) as u64 != sim.nonce {
        return Err("nonce too low".into());
    }
    if eth::hex(to.as_bytes().unwrap_or(&[])) != sim.address {
        return Err("not to the split".into());
    }
    let price = price.as_uint().unwrap_or(0).min(sim.base_fee * 2);
    let cost = u128::from(SIM_GAS) * price;
    if sim.eth < cost {
        return Err("insufficient funds for gas".into());
    }
    sim.eth -= cost;
    sim.nonce += 1;
    let data = eth::hex(data.as_bytes().unwrap_or(&[]));
    let d = &data[2..];
    let ok = match &d[..8.min(d.len())] {
        "e4fc6b6d" => {
            sim.sent.push(("distribute()".into(), kind));
            sim.distribute()
        }
        "51cff8d9" => {
            let a = format!("0x{}", &d[32..]);
            sim.sent.push((format!("withdraw({a})"), kind));
            sim.withdraw(&a)
        }
        _ => false,
    };
    let hash = eth::hex(&eth::keccak256(&bytes));
    sim.receipts.insert(hash.clone(), u8::from(ok));
    Ok(hash)
}

fn split_answer(s: &mut ChainState, method: &str, req: &Value) -> Option<Value> {
    let sim = s.split.as_mut()?;
    let p = &req["params"];
    let hex = |n: u128| json!(format!("0x{n:x}"));
    let err = |code: i64, m: &str| json!({"error": {"code": code, "message": m}});
    Some(match method {
        "eth_call" => match split_call(sim, p[0]["data"].as_str().unwrap_or("")) {
            Some(r) => json!({"result": r}),
            None => err(3, "execution reverted"),
        },
        "eth_estimateGas" => {
            if sim.would(p[0]["data"].as_str().unwrap_or("")) {
                json!({"result": hex(SIM_GAS.into())})
            } else {
                err(3, "execution reverted")
            }
        }
        "eth_getBalance" => json!({"result": hex(sim.eth)}),
        "eth_getTransactionCount" => {
            let n = sim.nonce + if p[1] == "pending" { sim.pending } else { 0 };
            json!({"result": hex(n.into())})
        }
        "eth_getBlockByNumber" if p[0] == "latest" => {
            let mut b = json!({"number": hex(LATEST.into()), "timestamp": hex(T0 as u128)});
            if !sim.legacy {
                b["baseFeePerGas"] = hex(sim.base_fee);
            }
            json!({"result": b})
        }
        "eth_maxPriorityFeePerGas" => json!({"result": hex(1_000_000_000)}),
        "eth_gasPrice" => json!({"result": hex(sim.base_fee * 2)}),
        "eth_sendRawTransaction" => match split_send(sim, p[0].as_str().unwrap_or("")) {
            Ok(h) => json!({"result": h}),
            Err(m) => err(-32000, &m),
        },
        "eth_getTransactionReceipt" => {
            let h = p[0].as_str().unwrap_or("").to_ascii_lowercase();
            match sim.receipts.get(&h) {
                Some(st) => json!({"result": {"transactionHash": h, "status": hex((*st).into())}}),
                None => json!({"result": null}),
            }
        }
        _ => return None,
    })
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

    /// One transfer of the chain's token from `from` to the order, a
    /// little before T0.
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
    if let Some(mut v) = split_answer(s, &method, req) {
        v["jsonrpc"] = json!("2.0");
        v["id"] = json!(1);
        return (200, v.to_string());
    }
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
            let token = s.token.clone().unwrap_or_else(|| USDC.into());
            let of_token = f["address"]
                .as_str()
                .is_some_and(|a| a.eq_ignore_ascii_case(&token));
            let logs: Vec<Value> = s
                .transfers
                .iter()
                .filter(|(b, _, t)| of_token && (from..=to).contains(b) && topic(t) == want_to)
                .map(|(b, from, t)| {
                    json!({"address": token, "blockNumber": hex(*b), "removed": false,
                           "topics": ["0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef", topic(from), topic(t)],
                           "data": "0x00000000000000000000000000000000000000000000000000000000004c4b40"})
                })
                .collect();
            json!(logs)
        }
        "eth_call" => {
            let c = &req["params"][0];
            let to = c["to"].as_str().unwrap_or("").to_ascii_lowercase();
            let data = c["data"].as_str().unwrap_or("");
            // `cast sig "seatOf(bytes32,uint64)"`: the parties, the buyer's
            // refund address fourth.
            if to == INSTANCE
                && data.starts_with("0x091dc3e2")
                && data[10..].starts_with(CASE.trim_start_matches("0x"))
            {
                let w = |x: u64| format!("{x:064x}");
                let party = |a: &str| format!("{:0>64}", a.trim_start_matches("0x"));
                let mut out = String::from("0x");
                out.push_str(&w(32));
                for i in 0..15 {
                    out.push_str(&w(i));
                }
                out.push_str(&w(16 * 32));
                out.push_str(&w(5));
                for a in [BUYER, "0xa1", "0xa1", REFUND_TO, "0xa1"] {
                    out.push_str(&party(a));
                }
                return (
                    200,
                    json!({"jsonrpc": "2.0", "id": 1, "result": out}).to_string(),
                );
            }
            // `cast sig "owed(address,address)"`.
            if to == INSTANCE && data.starts_with("0x28079e4a") && data.len() == 138 {
                let who = format!("0x{}", &data[34..74]);
                let owed = if who == REFUND_TO { s.owed } else { 0 };
                let out = format!("0x{owed:064x}");
                return (
                    200,
                    json!({"jsonrpc": "2.0", "id": 1, "result": out}).to_string(),
                );
            }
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
            name: None,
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
                for_sale: true,
                open_window_secs: None,
                expiry: None,
                order_limit: None,
                deposit: None,
            }],
            eravon: EravonConfig {
                bin: fake_bin(),
                data,
                passcode_file: Some(pass),
                send,
                timeout_secs: 20,
                helper_socket: None,
            },
            sanctions_list: Some(list),
            rpc_urls: vec![format!("{}/v3/{RPC_KEY}?key={RPC_KEY}", chain.url)],
            token: Some(USDC.into()),
            usdc: None,
            token_symbol: Some("USDC".into()),
            watch_interval_secs: 30,
            payout: None,
            import_apps: None,
            not_open: false,
        };
        let clock = Arc::new(Clock::default());
        clock.set(T0);
        // Eravon's "Open on payment", off as installer step 7 leaves it.
        std::fs::write(
            cfg.eravon.data.join("fake/seller-payways-set.json"),
            payways(false).to_string(),
        )
        .unwrap();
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

    /// Holds the run answering `name` until [`Env::release`] (fake-eravon
    /// `<name>.hold`).
    pub fn hold(&self, name: &str) {
        std::fs::write(self.fake_dir().join(format!("{name}.hold")), "").unwrap();
    }

    pub fn release(&self, name: &str) {
        let _ = std::fs::remove_file(self.fake_dir().join(format!("{name}.hold")));
    }

    /// Waits until a held run of `name` has started.
    pub async fn started(&self, name: &str) {
        let f = self.fake_dir().join(format!("{name}.started"));
        for _ in 0..400 {
            if f.exists() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("{name} did not start");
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

/// A refusal of Eravon 0.1.7 that keeps its members (v0.1.7 crates/
/// eravon-cli/src/answer.rs `undone`): `v` with `ok` false and the name as
/// `downToken`.
pub fn undone_answer(mut v: Value, down: &str, detail: &str) -> Value {
    v["ok"] = json!(false);
    v["reason"] = json!("E_V_DOWN");
    v["layer"] = json!("S4");
    v["downToken"] = json!(down);
    v["detail"] = json!(detail);
    v
}

/// `E_LOCAL_AFTER_SEND`: `tx` landed and Eravon could not keep its record.
pub fn unkept_answer(tx: &str) -> Value {
    undone_answer(
        json!({}),
        "E_LOCAL_AFTER_SEND",
        &format!("{tx} landed; not kept here (E_STORE_IO:disk full), do not send it again"),
    )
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

/// `seller-payways-set`'s answer with "Open on payment" `on`.
pub fn payways(on: bool) -> Value {
    json!({"ok": true, "address": "0x00000000000000000000000000000000000000a1",
           "saved": {"autoOpen": on, "buyerMayOpen": false, "crypto": "always",
                     "fund": "", "fundOwn": true, "openWindow": 172800, "vault": ""}})
}
