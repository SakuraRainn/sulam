//! `sulam-control payout`: the daily payout of the split
//! (docs/design/split.md, "Payout"). A systemd timer runs it once a day as
//! its own user, `sulam-payout` (`sulam-payout.service`); it is not part of
//! the long-running server, so only this short run ever holds the payout
//! key, and the server's user (`sulam`) cannot read it or trace the run.
//!
//! One run, on the first endpoint of `rpc_urls` that is on `chain_id`:
//!
//! 1. Reads the split: its recipients (`donationRecipients()`, then
//!    `contributors()`), `undistributed()`, `totalOwed()` and `owed(r)`.
//! 2. Stops if a transaction the payout key sent earlier is still pending
//!    (pending nonce above the latest): a rerun never sends twice.
//! 3. `distribute()` is due when `undistributed()` is at least
//!    `payout.threshold`. Withdrawals are due after a distribution, when
//!    an earlier run stopped before its withdrawals were done (the status
//!    file says so), or when `totalOwed()` alone reaches the threshold
//!    (someone else called `distribute()`). Otherwise nothing is sent.
//! 4. Checks that the key's ETH covers the gas of everything due, at the
//!    current fee: `distribute()` estimated by the node, each `withdraw` at
//!    [`WITHDRAW_GAS`] (it cannot be estimated before the distribution),
//!    each limit with a quarter more, the fee at twice the base fee plus
//!    the tip. If not, the console warns and nothing is sent.
//! 5. Sends `distribute()` and waits for its receipt (status 1), then
//!    `withdraw(r)` for each recipient owed something, in the split's order,
//!    each waited for. A withdrawal the node says would revert (a recipient
//!    the token issuer froze) is skipped and named in the status; its
//!    share stays owed in the split. Every transaction is EIP-1559 when
//!    the chain has a base fee, else legacy with EIP-155.
//!
//! The outcome goes into `payout.status` in the payout's own folder
//! (`payout.dir`: 0640, group `sulam`; without it the state directory,
//! 0600), which `sulam-control queue` shows. After a run that sent something,
//! `undistributed()` and `totalOwed()` are read again, so the status shows
//! what the split holds after the run; the amount a `distribute()` moved is
//! in its `txs` entry. It is written before each send, so a
//! run cut off midway is picked up by the next one: the chain itself says
//! what is left (`undistributed()` falls below the threshold after a
//! distribution, `owed(r)` is 0 after a withdrawal).
//!
//! No custody (AGENTS.md): the key only pays gas; `distribute()` and
//! `withdraw()` move the service's token (USDC or USDT) only to the split's
//! fixed recipients.
//!
//! Logs: amounts and transaction hashes (public, on chain, not buyers'
//! data); an endpoint by its host only; never the key, never a URL. The
//! JSON-RPC client is the shared one (`crate::rpc`), whose errors carry
//! fixed words and the JSON-RPC code, never the node's message.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sulam_core::eth::{self, Fee, Key, Tx};

use sulam_core::TOKEN_DECIMALS;

use crate::config::{Config, PayoutConfig};
use crate::rpc::{Fail, Why, host_of};

/// The systemd credential name of the key (`LoadCredential=payout.key`).
pub const KEY_CREDENTIAL: &str = "payout.key";
/// The status file, in the state directory.
pub const STATUS_FILE: &str = "payout.status";
/// Held while a run is going on, so two runs never send at once.
const LOCK_FILE: &str = "payout.lock";
/// Gas counted for one `withdraw` before `distribute()` is sent. A
/// withdrawal is a token transfer and a few storage writes, under 80 000
/// gas with USDC; this leaves room for a token that costs more, such as
/// USDT.
pub const WITHDRAW_GAS: u64 = 150_000;
/// The tip when the node does not answer `eth_maxPriorityFeePerGas`.
const DEFAULT_TIP: u128 = 1_000_000_000;
/// The console warns when no run was recorded for this long.
const LATE_SECS: i64 = 2 * 86_400;

/// How long to wait for a receipt, and how often to ask.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub poll: Duration,
    pub wait: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            poll: Duration::from_secs(4),
            wait: Duration::from_secs(10 * 60),
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing due: below the threshold.
    Below,
    /// Everything due was sent and mined.
    Paid,
    /// The key's ETH does not cover the gas; nothing was sent.
    NoGas,
    /// A transaction sent earlier is still pending; nothing was sent.
    Pending,
    /// Stopped by an error; the next run goes on from there.
    Failed,
}

impl Outcome {
    pub fn word(self) -> &'static str {
        match self {
            Outcome::Below => "below_threshold",
            Outcome::Paid => "paid",
            Outcome::NoGas => "no_gas",
            Outcome::Pending => "pending_tx",
            Outcome::Failed => "failed",
        }
    }
}

/// What one run saw and did.
#[derive(Debug, Clone)]
pub struct Report {
    pub outcome: Outcome,
    /// `undistributed()` and `totalOwed()`: as read at the start, or again
    /// at the end when the run sent something.
    pub undistributed: Option<u128>,
    pub total_owed: Option<u128>,
    pub balance_wei: Option<u128>,
    pub need_wei: Option<u128>,
    /// `{"call", "recipient"?, "amount"?, "tx", "status"}`, in the order sent.
    pub txs: Vec<Value>,
    /// Recipients whose `withdraw` the node said would revert.
    pub skipped: Vec<String>,
    /// Withdrawals are left to do after a distribution.
    pub pending_withdraws: bool,
    pub error: Option<String>,
}

impl Report {
    fn new(pending_withdraws: bool) -> Report {
        Report {
            outcome: Outcome::Failed,
            undistributed: None,
            total_owed: None,
            balance_wei: None,
            need_wei: None,
            txs: Vec::new(),
            skipped: Vec::new(),
            pending_withdraws,
            error: None,
        }
    }

    fn failed(error: String) -> Report {
        let mut r = Report::new(false);
        r.error = Some(error);
        r
    }
}

/// Where the key is: `$CREDENTIALS_DIRECTORY/payout.key` when systemd set
/// that variable (the unit's `LoadCredential=payout.key`), otherwise the
/// configured `payout.key_file` (tests, manual runs). The flag says which.
pub fn key_path(credentials_dir: Option<OsString>, p: &PayoutConfig) -> Option<(PathBuf, bool)> {
    match credentials_dir {
        Some(d) if !d.is_empty() => Some((PathBuf::from(d).join(KEY_CREDENTIAL), true)),
        _ => p.key_file.clone().map(|f| (f, false)),
    }
}

/// Reads the key and checks it is the one `payout.key_address` names. A
/// configured file (not systemd's credential) must be readable by its
/// owner only. Errors never hold the key.
pub fn load_key(path: &Path, from_systemd: bool, want: &str) -> Result<Key, String> {
    if !from_systemd {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(path)
            .map_err(|e| {
                format!(
                    "cannot read the payout key {}: {}",
                    path.display(),
                    e.kind()
                )
            })?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            return Err(format!(
                "the payout key {} is readable by others (mode {:o}); it must be 0600",
                path.display(),
                mode & 0o777
            ));
        }
    }
    let mut bytes = std::fs::read(path).map_err(|e| {
        format!(
            "cannot read the payout key {}: {}",
            path.display(),
            e.kind()
        )
    })?;
    let key = std::str::from_utf8(&bytes).ok().and_then(Key::from_hex);
    bytes.fill(0);
    let key = key.ok_or_else(|| format!("{} does not hold a key", path.display()))?;
    if !eq_address(&eth::hex(&key.address()), want) {
        return Err(format!(
            "the payout key is for {}, not payout.key_address {want}",
            eth::checksum(&key.address())
        ));
    }
    Ok(key)
}

fn eq_address(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// `sulam-control payout`: one run with the key from systemd's credential
/// or the config. The exit code is 1 when the operator has to look (no
/// gas, an error), else 0.
pub fn run(cfg: &Config, now: i64) -> i32 {
    let Some(p) = &cfg.payout else {
        crate::log::line("payout: not configured (no payout in the config); nothing to do");
        return 0;
    };
    let key = key_path(std::env::var_os("CREDENTIALS_DIRECTORY"), p)
        .ok_or_else(|| "no payout key: no systemd credential and no payout.key_file".to_string())
        .and_then(|(path, systemd)| load_key(&path, systemd, &p.key_address));
    let report = match key {
        Ok(key) => run_with(cfg, &key, now, Timing::default()),
        Err(e) => {
            let r = Report::failed(e);
            record(cfg, now, &r);
            r
        }
    };
    exit_code(&report)
}

pub fn exit_code(r: &Report) -> i32 {
    match r.outcome {
        Outcome::NoGas | Outcome::Failed => 1,
        _ => 0,
    }
}

/// One run with `key`. Records the outcome in the status file and logs it.
pub fn run_with(cfg: &Config, key: &Key, now: i64, timing: Timing) -> Report {
    let Some(p) = &cfg.payout else {
        return Report::failed("no payout in the config".into());
    };
    if let Err(e) = make_dir(cfg) {
        return Report::failed(format!("payout folder: {}", e.kind()));
    }
    let lock = match std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir(cfg).join(LOCK_FILE))
    {
        Ok(f) => f,
        Err(e) => return Report::failed(format!("lock file: {}", e.kind())),
    };
    if lock.try_lock().is_err() {
        crate::log::line("payout: another payout run is going on; this one stops");
        let mut r = Report::new(false);
        r.outcome = Outcome::Pending;
        return r;
    }
    let before = read_status(cfg);
    let mut rep = Report::new(before["pending_withdraws"].as_bool() == Some(true));
    let result = match pick(cfg) {
        Ok(rpc) => {
            let job = Job {
                rpc: &rpc,
                cfg,
                p,
                key,
                now,
                timing,
            };
            let result = job.run(&mut rep);
            if !rep.txs.is_empty() {
                job.read_after(&mut rep);
            }
            result
        }
        Err(e) => Err(e),
    };
    if let Err(e) = result {
        rep.outcome = Outcome::Failed;
        rep.error = Some(e);
    }
    record(cfg, now, &rep);
    log_outcome(p, key, cfg.token_symbol(), &rep);
    drop(lock);
    rep
}

/// Logs how the run ended; amounts in the token named `symbol`.
fn log_outcome(p: &PayoutConfig, key: &Key, symbol: &str, r: &Report) {
    let amount = |n: Option<u128>| n.map_or("?".into(), |n| decimal(n, TOKEN_DECIMALS));
    let line = match r.outcome {
        Outcome::Below => format!(
            "payout: below the threshold (undistributed {} {symbol}, owed {} {symbol}, threshold {} {symbol}); nothing sent",
            amount(r.undistributed),
            amount(r.total_owed),
            decimal(p.threshold.into(), TOKEN_DECIMALS)
        ),
        Outcome::Paid => format!(
            "payout: done, {} transaction(s){}",
            r.txs.len(),
            if r.skipped.is_empty() {
                String::new()
            } else {
                format!(
                    "; {} withdrawal(s) would revert and were skipped",
                    r.skipped.len()
                )
            }
        ),
        Outcome::NoGas => format!(
            "payout: NOT ENOUGH GAS: the payout key {} holds {} ETH, about {} ETH is needed; nothing sent",
            eth::checksum(&key.address()),
            r.balance_wei.map_or("?".into(), |n| decimal(n, 18)),
            r.need_wei.map_or("?".into(), |n| decimal(n, 18))
        ),
        Outcome::Pending => {
            "payout: a transaction sent earlier is still pending; nothing sent".to_string()
        }
        Outcome::Failed => format!(
            "payout: failed: {}",
            r.error.as_deref().unwrap_or("unknown error")
        ),
    };
    crate::log::line(&line);
}

pub fn status_path(cfg: &Config) -> PathBuf {
    dir(cfg).join(STATUS_FILE)
}

/// Where the lock and status files are: `payout.dir`, else the state
/// directory.
fn dir(cfg: &Config) -> PathBuf {
    cfg.payout
        .as_ref()
        .and_then(|p| p.dir.clone())
        .unwrap_or_else(|| cfg.state_dir.clone())
}

/// The state directory stays 0700. The payout's own folder is 0750, so
/// the group (`sulam`) reads the status; its unit makes it, with this mode.
fn make_dir(cfg: &Config) -> std::io::Result<()> {
    if dir(cfg) == cfg.state_dir {
        return crate::util::private_dir(&cfg.state_dir);
    }
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o750)
        .create(dir(cfg))
}

/// The status file's mode: readable by the group in the payout's own
/// folder. It holds amounts, addresses and transaction hashes, all public
/// on chain, and no key.
fn status_mode(cfg: &Config) -> u32 {
    if dir(cfg) == cfg.state_dir {
        0o600
    } else {
        0o640
    }
}

fn read_status(cfg: &Config) -> Value {
    std::fs::read(status_path(cfg))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}

/// Writes the status file: this run's outcome, and the time of the last
/// payout that sent something.
fn record(cfg: &Config, now: i64, r: &Report) {
    let _ = make_dir(cfg);
    let before = read_status(cfg);
    let paid_at = if r.outcome == Outcome::Paid && !r.txs.is_empty() {
        json!(now)
    } else {
        before.get("last_paid_at").cloned().unwrap_or(Value::Null)
    };
    let text = |n: Option<u128>| n.map(|n| n.to_string());
    let v = json!({
        "last_run_at": now,
        "outcome": r.outcome.word(),
        "undistributed": text(r.undistributed),
        "total_owed": text(r.total_owed),
        "threshold": cfg.payout.as_ref().map(|p| p.threshold.to_string()),
        "key_address": cfg.payout.as_ref().map(|p| p.key_address.clone()),
        "balance_wei": text(r.balance_wei),
        "need_wei": text(r.need_wei),
        "txs": r.txs,
        "skipped": r.skipped,
        "pending_withdraws": r.pending_withdraws,
        "error": r.error,
        "last_paid_at": paid_at,
    });
    if let Err(e) = crate::util::write_shared_mode(
        &status_path(cfg),
        v.to_string().as_bytes(),
        status_mode(cfg),
    ) {
        crate::log::line(&format!(
            "payout: cannot write the status file: {}",
            e.kind()
        ));
    }
}

/// The payout's state for the console (`sulam-control queue`), with a
/// warning when the operator has to act.
pub fn status(cfg: &Config, now: i64) -> Value {
    let Some(p) = &cfg.payout else {
        return json!({"configured": false});
    };
    let mut s = read_status(cfg);
    if !s.is_object() {
        s = json!({});
    }
    let last = s.get("last_run_at").and_then(Value::as_i64);
    let eth_of = |k: &str| {
        s.get(k)
            .and_then(Value::as_str)
            .and_then(|t| t.parse::<u128>().ok())
            .map(|n| decimal(n, 18))
    };
    let warning: Option<String> = match s.get("outcome").and_then(Value::as_str) {
        Some("no_gas") => Some(format!(
            "the payout key {} holds {} ETH, about {} ETH is needed for gas: nothing was sent. \
             Send it a little ETH.",
            p.key_address,
            eth_of("balance_wei").unwrap_or("?".into()),
            eth_of("need_wei").unwrap_or("?".into())
        )),
        Some("failed") => Some(format!(
            "the last payout failed ({}); the next run goes on from where it stopped",
            s.get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
        )),
        Some("pending_tx") => Some(
            "a transaction the payout key sent earlier is still pending; nothing was sent".into(),
        ),
        _ if s
            .get("skipped")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty()) =>
        {
            Some(
                "a withdrawal would revert (a recipient frozen by the token issuer?); its share \
                 stays owed in the split"
                    .into(),
            )
        }
        _ => None,
    };
    let warning = warning.or_else(|| match last {
        None => Some("the daily payout has not run yet".into()),
        Some(t) if now - t > LATE_SECS => Some(format!(
            "the daily payout has not run for {} days (systemctl status sulam-payout.timer)",
            (now - t) / 86_400
        )),
        _ => None,
    });
    s["configured"] = json!(true);
    s["split"] = json!(p.split);
    s["threshold"] = json!(p.threshold.to_string());
    s["key_address"] = json!(p.key_address);
    s["warning"] = json!(warning);
    s
}

/// `amount` in units of 10^-`decimals`, as a decimal text.
pub fn decimal(amount: u128, decimals: u32) -> String {
    let scale = 10u128.pow(decimals);
    let (w, f) = (amount / scale, amount % scale);
    if f == 0 {
        return w.to_string();
    }
    let frac = format!("{f:0width$}", width = decimals as usize);
    format!("{w}.{}", frac.trim_end_matches('0'))
}

/// The first endpoint that answers and is on the configured chain.
fn pick(cfg: &Config) -> Result<Rpc<'_>, String> {
    if cfg.rpc_urls.is_empty() {
        return Err("no rpc_urls in the config".into());
    }
    for url in &cfg.rpc_urls {
        let rpc = Rpc::new(url);
        match rpc.quantity("eth_chainId", json!([])) {
            Ok(id) if id == u128::from(cfg.chain_id) => return Ok(rpc),
            Ok(_) => crate::log::line(&format!(
                "payout: endpoint {} is on another chain",
                host_of(url)
            )),
            Err(why) => crate::log::line(&format!(
                "payout: endpoint {} gave no answer ({why})",
                host_of(url)
            )),
        }
    }
    Err("no endpoint in rpc_urls answered on the configured chain".into())
}

/// One run's work.
struct Job<'a> {
    rpc: &'a Rpc<'a>,
    cfg: &'a Config,
    p: &'a PayoutConfig,
    key: &'a Key,
    now: i64,
    timing: Timing,
}

impl Job<'_> {
    fn run(&self, rep: &mut Report) -> Result<(), String> {
        let me = self.key.address();
        if !eq_address(&eth::hex(&me), &self.p.key_address) {
            return Err("the payout key does not match payout.key_address".into());
        }
        let split = eth::parse_address(&self.p.split).ok_or("payout.split is not an address")?;
        let rpc = self.rpc;
        let recipients = rpc.recipients(&split)?;
        let undistributed = rpc.uint(&split, "undistributed()", &[])?;
        let total_owed = rpc.uint(&split, "totalOwed()", &[])?;
        rep.undistributed = Some(undistributed);
        rep.total_owed = Some(total_owed);

        let latest = rpc.nonce(&me, "latest")?;
        if rpc.nonce(&me, "pending")? > latest {
            rep.outcome = Outcome::Pending;
            return Ok(());
        }

        let threshold = u128::from(self.p.threshold);
        let distribute = undistributed >= threshold;
        let mut owed = Vec::with_capacity(recipients.len());
        for r in &recipients {
            owed.push(rpc.uint(&split, "owed(address)", &[eth::address_word(r)])?);
        }
        let owing = owed.iter().filter(|o| **o > 0).count();
        let withdraws_due = distribute || rep.pending_withdraws || total_owed >= threshold;
        if !distribute && (!withdraws_due || owing == 0) {
            rep.pending_withdraws = false;
            rep.outcome = Outcome::Below;
            return Ok(());
        }

        // Gas for everything due, at the current fee.
        let fee = rpc.fee()?;
        let distribute_data = eth::call_data("distribute()", &[]);
        let distribute_gas = if distribute {
            let g = rpc
                .estimate(&me, &split, &distribute_data)
                .map_err(|f| format!("distribute() would fail ({})", text(f)))?;
            limit(g)
        } else {
            0
        };
        let count = if distribute { recipients.len() } else { owing } as u64;
        let gas = distribute_gas + count * limit(WITHDRAW_GAS);
        let need = u128::from(gas) * fee.max_per_gas();
        let balance = rpc.balance(&me)?;
        rep.balance_wei = Some(balance);
        rep.need_wei = Some(need);
        if balance < need {
            rep.outcome = Outcome::NoGas;
            return Ok(());
        }

        let mut nonce = latest;
        if distribute {
            // Written before the send: a run cut off after it still
            // finishes the withdrawals.
            rep.pending_withdraws = true;
            record(self.cfg, self.now, rep);
            let tx = self.send(
                nonce,
                &split,
                distribute_gas,
                distribute_data,
                rep,
                json!({
                    "call": "distribute()",
                    "amount": undistributed.to_string(),
                }),
            )?;
            crate::log::line(&format!(
                "payout: distribute() of {} {} mined, tx {tx}",
                decimal(undistributed, TOKEN_DECIMALS),
                self.cfg.token_symbol()
            ));
            nonce += 1;
        }

        let n = recipients.len();
        for (i, r) in recipients.iter().enumerate() {
            let amount = rpc.uint(&split, "owed(address)", &[eth::address_word(r)])?;
            if amount == 0 {
                continue;
            }
            let data = eth::call_data("withdraw(address)", &[eth::address_word(r)]);
            let g = match rpc.estimate(&me, &split, &data) {
                Ok(g) => limit(g),
                Err(Fail::Refused(..)) => {
                    // A revert: the token refused the transfer (a frozen
                    // recipient). Nothing is sent for it.
                    rep.skipped.push(eth::checksum(r));
                    crate::log::line(&format!(
                        "payout: withdraw {} of {n} would revert; skipped, its share stays owed",
                        i + 1
                    ));
                    continue;
                }
                Err(f) => return Err(format!("eth_estimateGas: {}", text(f))),
            };
            record(self.cfg, self.now, rep);
            let tx = self.send(
                nonce,
                &split,
                g,
                data,
                rep,
                json!({
                    "call": "withdraw(address)",
                    "recipient": eth::checksum(r),
                    "amount": amount.to_string(),
                }),
            )?;
            crate::log::line(&format!(
                "payout: withdraw {} of {n} ({} {}) mined, tx {tx}",
                i + 1,
                decimal(amount, TOKEN_DECIMALS),
                self.cfg.token_symbol()
            ));
            nonce += 1;
        }
        rep.pending_withdraws = false;
        rep.outcome = Outcome::Paid;
        Ok(())
    }

    /// Reads `undistributed()` and `totalOwed()` again after a run that sent
    /// something, so the status shows what the split holds now, not what
    /// it held before. A value that cannot be read is left unknown (`null`).
    fn read_after(&self, rep: &mut Report) {
        let Some(split) = eth::parse_address(&self.p.split) else {
            return;
        };
        rep.undistributed = self.rpc.uint(&split, "undistributed()", &[]).ok();
        rep.total_owed = self.rpc.uint(&split, "totalOwed()", &[]).ok();
    }

    /// Signs and sends one call to the split, waits for its receipt, and
    /// records it in `rep`. Errors unless it is mined with status 1.
    fn send(
        &self,
        nonce: u64,
        to: &[u8; 20],
        gas: u64,
        data: Vec<u8>,
        rep: &mut Report,
        mut entry: Value,
    ) -> Result<String, String> {
        let tx = Tx {
            chain_id: self.cfg.chain_id,
            nonce,
            fee: self.rpc.fee()?,
            gas,
            to: *to,
            value: 0,
            data,
        };
        let raw = tx.sign(self.key)?;
        let hash = eth::hex(&eth::keccak256(&raw));
        let call = entry["call"].as_str().unwrap_or("").to_string();
        entry["tx"] = json!(hash);
        entry["status"] = Value::Null;
        rep.txs.push(entry);
        let sent = match self
            .rpc
            .call("eth_sendRawTransaction", json!([eth::hex(&raw)]))
        {
            Ok(v) => v,
            Err(f) => {
                if let Some(last) = rep.txs.last_mut() {
                    last["status"] = json!("not sent");
                }
                return Err(format!("{call}: not sent ({})", text(f)));
            }
        };
        if !sent.as_str().is_some_and(|h| h.eq_ignore_ascii_case(&hash)) {
            return Err(format!(
                "{call}: the node answered another hash than {hash}"
            ));
        }
        record(self.cfg, self.now, rep);
        let ok = self.rpc.wait(&hash, self.timing)?;
        if let Some(last) = rep.txs.last_mut() {
            last["status"] = json!(u8::from(ok));
        }
        if !ok {
            return Err(format!("{call} reverted (tx {hash})"));
        }
        Ok(hash)
    }
}

/// A gas limit with a quarter more than the estimate.
fn limit(estimate: u64) -> u64 {
    estimate.saturating_add(estimate / 4)
}

/// The shared JSON-RPC client ([`crate::rpc`]), with the reads and sends
/// the payout needs. Its errors are fixed words and the JSON-RPC code,
/// never the server's message or the URL.
struct Rpc<'a> {
    inner: crate::rpc::Rpc<'a>,
}

fn text(f: Fail) -> String {
    Why::from(f)
}

impl<'a> Rpc<'a> {
    fn new(url: &'a str) -> Rpc<'a> {
        Rpc {
            inner: crate::rpc::Rpc::new(url),
        }
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, Fail> {
        self.inner.call(method, params)
    }

    fn quantity(&self, method: &str, params: Value) -> Result<u128, String> {
        let v = self
            .call(method, params)
            .map_err(|f| format!("{method}: {}", text(f)))?;
        hex_u128(&v).ok_or_else(|| format!("{method}: not a number"))
    }

    fn eth_call(&self, to: &[u8; 20], data: &[u8]) -> Result<Vec<u8>, String> {
        let v = self
            .call(
                "eth_call",
                json!([{"to": eth::hex(to), "data": eth::hex(data)}, "latest"]),
            )
            .map_err(|f| format!("eth_call: {}", text(f)))?;
        v.as_str()
            .and_then(eth::unhex)
            .ok_or_else(|| "eth_call: not hex".into())
    }

    /// A `uint256` view of the split, as u128 (token amounts fit).
    fn uint(&self, to: &[u8; 20], sig: &str, args: &[[u8; 32]]) -> Result<u128, String> {
        let b = self.eth_call(to, &eth::call_data(sig, args))?;
        word_u128(&b, 0).ok_or_else(|| format!("{sig}: not a number below 2^128"))
    }

    /// `donationRecipients()`, then `contributors()`: the addresses only.
    fn recipients(&self, split: &[u8; 20]) -> Result<Vec<[u8; 20]>, String> {
        let mut out = Vec::new();
        for sig in ["donationRecipients()", "contributors()"] {
            let b = self.eth_call(split, &eth::call_data(sig, &[]))?;
            out.extend(address_array(&b, 0).ok_or_else(|| format!("{sig}: not an address list"))?);
        }
        if out.is_empty() {
            return Err("the split has no recipients: is payout.split a SulamSplit?".into());
        }
        Ok(out)
    }

    fn nonce(&self, who: &[u8; 20], block: &str) -> Result<u64, String> {
        let n = self.quantity("eth_getTransactionCount", json!([eth::hex(who), block]))?;
        u64::try_from(n).map_err(|_| "eth_getTransactionCount: too large".into())
    }

    fn balance(&self, who: &[u8; 20]) -> Result<u128, String> {
        self.quantity("eth_getBalance", json!([eth::hex(who), "latest"]))
    }

    /// EIP-1559 when the latest block has a base fee: at most twice the
    /// base fee plus the tip. Otherwise legacy at the node's gas price.
    fn fee(&self) -> Result<Fee, String> {
        let block = self
            .call("eth_getBlockByNumber", json!(["latest", false]))
            .map_err(|f| format!("eth_getBlockByNumber: {}", text(f)))?;
        match block.get("baseFeePerGas").and_then(hex_u128) {
            Some(base) => {
                let tip = self
                    .call("eth_maxPriorityFeePerGas", json!([]))
                    .ok()
                    .and_then(|v| hex_u128(&v))
                    .unwrap_or(DEFAULT_TIP);
                Ok(Fee::Eip1559 {
                    max_priority: tip,
                    max_fee: base.saturating_mul(2).saturating_add(tip),
                })
            }
            None => Ok(Fee::Legacy {
                gas_price: self.quantity("eth_gasPrice", json!([]))?,
            }),
        }
    }

    fn estimate(&self, from: &[u8; 20], to: &[u8; 20], data: &[u8]) -> Result<u64, Fail> {
        let v = self.call(
            "eth_estimateGas",
            json!([{"from": eth::hex(from), "to": eth::hex(to), "data": eth::hex(data)}]),
        )?;
        hex_u128(&v)
            .and_then(|n| u64::try_from(n).ok())
            .ok_or_else(|| Fail::Net("eth_estimateGas: not a number".into()))
    }

    /// Waits for the receipt of `hash`: whether its status is 1.
    fn wait(&self, hash: &str, t: Timing) -> Result<bool, String> {
        let start = Instant::now();
        loop {
            match self.call("eth_getTransactionReceipt", json!([hash])) {
                Ok(Value::Null) => {}
                Ok(r) => return Ok(r.get("status").and_then(hex_u128) == Some(1)),
                Err(Fail::Net(_)) => {}
                Err(f) => return Err(format!("eth_getTransactionReceipt: {}", text(f))),
            }
            if start.elapsed() >= t.wait {
                return Err(format!(
                    "tx {hash} was not mined within {} s; the next run waits for it",
                    t.wait.as_secs()
                ));
            }
            std::thread::sleep(t.poll);
        }
    }
}

fn hex_u128(v: &Value) -> Option<u128> {
    let h = v.as_str()?.strip_prefix("0x")?;
    if h.is_empty() || h.len() > 32 {
        return None;
    }
    u128::from_str_radix(h, 16).ok()
}

/// The 32-byte word at `i` as u128, if its upper half is zero.
fn word_u128(b: &[u8], i: usize) -> Option<u128> {
    let w = b.get(32 * i..32 * i + 32)?;
    if w[..16].iter().any(|x| *x != 0) {
        return None;
    }
    Some(u128::from_be_bytes(w[16..].try_into().ok()?))
}

/// The `address[]` whose offset is the word at `i` of an ABI-encoded return.
fn address_array(b: &[u8], i: usize) -> Option<Vec<[u8; 20]>> {
    let at = usize::try_from(word_u128(b, i)?).ok()?;
    if !at.is_multiple_of(32) {
        return None;
    }
    let len = usize::try_from(word_u128(b, at / 32)?).ok()?;
    if len > 64 {
        return None;
    }
    (0..len)
        .map(|k| {
            let w = b.get(at + 32 + 32 * k..at + 64 + 32 * k)?;
            if w[..12].iter().any(|x| *x != 0) {
                return None;
            }
            w[12..].try_into().ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals() {
        assert_eq!(decimal(50_000_000, 6), "50");
        assert_eq!(decimal(12_500_001, 6), "12.500001");
        assert_eq!(decimal(1_500_000_000_000_000, 18), "0.0015");
        assert_eq!(decimal(0, 18), "0");
    }

    #[test]
    fn abi_words_and_address_lists() {
        let mut b = vec![0u8; 32 * 6];
        // (address[] a, uint256[] s): offsets 0x40 and 0x80...
        b[31] = 0x40;
        b[63] = 0xa0;
        b[95] = 2; // a.length
        b[96 + 12..128].copy_from_slice(&[0xaa; 20]);
        b[128 + 12..160].copy_from_slice(&[0xbb; 20]);
        assert_eq!(address_array(&b, 0), Some(vec![[0xaa; 20], [0xbb; 20]]));
        assert_eq!(word_u128(&b, 2), Some(2));
        let mut big = vec![0u8; 32];
        big[0] = 1;
        assert_eq!(word_u128(&big, 0), None);
        assert_eq!(hex_u128(&json!("0x10")), Some(16));
        assert_eq!(hex_u128(&json!("0x")), None);
        assert_eq!(hex_u128(&json!(16)), None);
    }

    #[test]
    fn limits_and_key_paths() {
        assert_eq!(limit(100_000), 125_000);
        let p = PayoutConfig {
            split: "0x".to_string() + &"11".repeat(20),
            key_address: "0x".to_string() + &"22".repeat(20),
            key_file: Some("/etc/sulam/control/payout.key".into()),
            threshold: 1,
            dir: None,
        };
        assert_eq!(
            key_path(Some("/run/credentials/sulam-payout.service".into()), &p),
            Some((
                PathBuf::from("/run/credentials/sulam-payout.service/payout.key"),
                true
            ))
        );
        assert_eq!(
            key_path(None, &p),
            Some((PathBuf::from("/etc/sulam/control/payout.key"), false))
        );
        assert_eq!(key_path(Some("".into()), &p).map(|x| x.1), Some(false));
    }
}
