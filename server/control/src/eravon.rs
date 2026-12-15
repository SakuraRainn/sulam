//! The Eravon seller seat, through the `eravon` command line
//! (../eravon/CLI-SCHEMA.md). Sulam never reimplements Eravon's checks or
//! contract calls (AGENTS.md): it runs `eravon` as a subprocess and reads
//! its JSON answer.
//!
//! Facts relied on (all from ../eravon):
//! - stdout is one JSON value; exit 0 affirmed, 1 denied, 2 misuse (stdout
//!   empty, first stderr line `<REASON> <subject>`), 3 partial, 4 unanswered
//!   (CLI-SCHEMA.md §1, §2, §3).
//! - Every seller verb must be given `--data` and `--now` (CLI-SCHEMA.md §6).
//! - The passcode has a file form, `--passcode-file`, readable by its owner
//!   only, at most 4096 bytes (CLI-SCHEMA.md §1 rule 8). Sulam uses only the
//!   file form, so the passcode is never on a command line. (The other way
//!   the CLI offers is a program key in `ERAVON_CLI_PASS`, §12.)
//! - Without `--send true` a sending verb only builds the transaction
//!   (CLI-SCHEMA.md §8, `--send`).
//! - Running the same sending command again first asks the nodes about the
//!   earlier send before signing anything new (CLI-SCHEMA.md §12, last line).
//! - `seller-watch --id` without `--send` only reads; with `--send true` it
//!   opens the order once funded (crates/eravon-cli/src/seller/watch.rs
//!   `watch_order`; crates/eravon-watch/src/send.rs `tick`, `Opens::Read`
//!   never sends, `State::Ready` with `Opens::Yes` opens).
//! - `seller-watch --scan true` without `--send` enrols cases opened on chain
//!   by this seller key and sends nothing (watch.rs `watch_scan`,
//!   crates/eravon-watch/src/scan.rs `startup`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use crate::config::EravonConfig;
use crate::util::{self, Clock};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EravonError {
    /// `eravon` did not start.
    Spawn(String),
    /// It ran past the time allowed and was stopped.
    Timeout,
    /// Exit 2: Sulam called it wrongly. The first stderr line.
    Misuse(String),
    /// Exit 1, 3 or 4 with a refusal object.
    Refused {
        exit: i32,
        reason: String,
        down_token: Option<String>,
        tx_hash: Option<String>,
    },
    /// The answer did not read as CLI-SCHEMA.md says.
    BadAnswer(String),
}

impl EravonError {
    /// A short code for the console and order notes. Holds no secret.
    pub fn code(&self) -> String {
        match self {
            EravonError::Spawn(_) => "eravon_not_started".into(),
            EravonError::Timeout => "eravon_timeout".into(),
            EravonError::Misuse(s) => format!("eravon_misuse {}", first_word(s)),
            EravonError::Refused {
                reason, down_token, ..
            } => match down_token {
                Some(d) => format!("{reason}/{d}"),
                None => reason.clone(),
            },
            EravonError::BadAnswer(_) => "eravon_bad_answer".into(),
        }
    }

    /// Exit 3: it went part way; whether it took is not known yet.
    pub fn partial(&self) -> bool {
        matches!(self, EravonError::Refused { exit: 3, .. })
    }

    /// Exit 4: Eravon could not answer (network, lock); try again later.
    pub fn unanswered(&self) -> bool {
        matches!(
            self,
            EravonError::Refused { exit: 4, .. } | EravonError::Timeout | EravonError::Spawn(_)
        )
    }
}

fn first_word(s: &str) -> &str {
    s.split_whitespace().next().unwrap_or("")
}

impl std::fmt::Display for EravonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.code())
    }
}

/// The seller seat.
pub struct Eravon {
    cfg: EravonConfig,
    /// Whether sending verbs send (`--send true`). Starts from
    /// `eravon.send`; the admin socket's `send on|off` changes it.
    send: AtomicBool,
    /// The passcode file handed to `--passcode-file`: systemd's credential
    /// when there is one, else the configured path ([`passcode_path`]).
    /// Only the path is passed; the file is never read, copied or logged.
    passcode: Option<PathBuf>,
    /// An empty directory as the working directory, so no argument can
    /// name a file there.
    workdir: PathBuf,
    /// One `eravon` at a time: the data root has one writer
    /// (CLI-SCHEMA.md §4, `E_STORE_LOCKED`).
    lock: tokio::sync::Mutex<()>,
    clock: Arc<Clock>,
}

/// What `seller-receipt-paste` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pasted {
    pub id: String,
    pub instance: String,
    pub case_id: String,
    pub buyer_key: String,
    pub open_by: u64,
}

/// What `seller-watch --id` answers (pre-opening state of one order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watched {
    pub id: String,
    /// `awaiting`, `short`, `ready`, `deployed`, `expired`, …
    /// (crates/eravon-watch/src/order.rs `State::word`).
    pub state: String,
    pub instance: String,
    pub case_id: String,
    pub balance: String,
    pub need: String,
    pub deploy_tx: String,
    /// What was sent in this run, empty if nothing.
    pub sent: String,
}

/// One row of `seller-order-list`, or the `order` member of `seller-order-show`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderRow {
    /// The local order id (`record`).
    pub record: String,
    pub instance: String,
    pub case_id: String,
    /// `awaitPay`, `awaitDeploy`, `awaitAccept`, `awaitDelivery`,
    /// `awaitConfirm`, `confirmHanded`, `disputed`, `awaitRedraw`,
    /// `completed`, `ruled`, `settled`, `refunded`, `lapsed`, `expired`,
    /// `cancelled`, `revoked` (crates/eravon-orders/src/status.rs `Word::word`).
    pub state: String,
    /// The order's current deadline, Unix seconds.
    pub deadline: i64,
    /// The buyer's address. Used for screening only, never shown.
    pub buyer: String,
    pub chain_id: u64,
    /// `seller-order-show` only: how many seats the case has had (`status.seats`,
    /// crates/eravon-cli/src/buyer/orders.rs `status_row`). The seat in play,
    /// the one `seller-advance --seat` names, is `seats - 1`, as Eravon's own
    /// app picks it (crates/eravon-after/src/act.rs `advance`). 0: none.
    pub seats: u64,
    /// `seller-order-show` only: the order's chain events, oldest first, as
    /// (name, transaction hash) from `detail.record` (../eravon
    /// crates/eravon-cli/src/deskops/orderpage.rs). Names seen on Sepolia:
    /// `Opened`, `DeliveryClaimed`, `Confirmed`, `Refunded`, `Ruled`,
    /// `Closed`, `Swept`.
    pub events: Vec<(String, String)>,
    /// `seller-order-show` only: the price in token base units
    /// (`detail.fee.amount`, a decimal string). 0: not given.
    pub amount: u128,
    /// `seller-order-show` only: what the seller was paid when the case
    /// closed, in token base units (`detail.fee.split.seller`). Absent until
    /// the case is closed (../eravon crates/eravon-cli/src/deskops/orderpage.rs).
    /// On a normal release it can exceed `amount`: the seller's fee deposit
    /// comes back with it.
    pub split_seller: Option<u128>,
}

impl OrderRow {
    /// Whether the order's chain events include one with this name.
    pub fn has_event(&self, name: &str) -> bool {
        self.events.iter().any(|(n, _)| n == name)
    }

    /// The transaction of the last event with this name.
    pub fn event_tx(&self, name: &str) -> Option<String> {
        self.events
            .iter()
            .rev()
            .find(|(n, t)| n == name && !t.is_empty())
            .map(|(_, t)| t.clone())
    }
}

/// What a sending verb answers (send members, CLI-SCHEMA.md §7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    pub sent: bool,
    pub tx_hash: Option<String>,
    /// `seller-claim`: the manifest hash put on chain.
    pub manifest: Option<String>,
    /// The transaction was waited for and included with status 1
    /// (`receipt`: `status`, `waited`, CLI-SCHEMA.md send members).
    pub mined: bool,
}

impl Eravon {
    pub fn new(cfg: EravonConfig, state_dir: &Path, clock: Arc<Clock>) -> std::io::Result<Eravon> {
        Eravon::with_credentials(
            cfg,
            state_dir,
            clock,
            std::env::var_os("CREDENTIALS_DIRECTORY"),
        )
    }

    /// [`Eravon::new`] with systemd's `$CREDENTIALS_DIRECTORY` given, for tests.
    pub fn with_credentials(
        cfg: EravonConfig,
        state_dir: &Path,
        clock: Arc<Clock>,
        credentials_dir: Option<OsString>,
    ) -> std::io::Result<Eravon> {
        let workdir = state_dir.join("eravon-cwd");
        util::private_dir(&workdir)?;
        if std::env::var_os("HOME").is_none_or(|h| h.is_empty()) {
            crate::log::line("HOME is not set: eravon needs it for its machine mark");
        }
        let from_systemd = credentials_dir.as_ref().is_some_and(|d| !d.is_empty());
        let mut passcode = passcode_path(credentials_dir, cfg.passcode_file.as_deref());
        if from_systemd && let Some(src) = passcode.clone().filter(|p| p.exists()) {
            let dir = std::env::var_os("RUNTIME_DIRECTORY")
                .filter(|d| !d.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| workdir.clone());
            passcode = Some(private_passcode(&src, &dir)?);
        }
        Ok(Eravon {
            send: AtomicBool::new(cfg.send),
            passcode,
            cfg,
            workdir,
            lock: tokio::sync::Mutex::new(()),
            clock,
        })
    }

    pub fn sends(&self) -> bool {
        self.send.load(Ordering::SeqCst)
    }

    pub fn set_send(&self, on: bool) {
        self.send.store(on, Ordering::SeqCst);
    }

    fn send_flag(&self) -> (String, String) {
        (
            "--send".into(),
            if self.sends() { "true" } else { "false" }.into(),
        )
    }

    /// Runs `eravon <verb> --data … --now … [--passcode-file …] <args>`.
    pub async fn run(&self, verb: &str, args: &[(String, String)]) -> Result<Value, EravonError> {
        let mut all: Vec<String> = vec![
            "--data".into(),
            self.cfg.data.display().to_string(),
            "--now".into(),
            self.clock.now().to_string(),
        ];
        if let Some(p) = &self.passcode {
            all.push("--passcode-file".into());
            all.push(p.display().to_string());
        }
        for (k, v) in args {
            all.push(k.clone());
            all.push(v.clone());
        }
        self.exec(verb, &all).await
    }

    async fn exec(&self, verb: &str, args: &[String]) -> Result<Value, EravonError> {
        let _one = self.lock.lock().await;
        let mut cmd = tokio::process::Command::new(&self.cfg.bin);
        cmd.arg(verb)
            .args(args)
            .current_dir(&self.workdir)
            .env_clear()
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for k in CHILD_ENV {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
        let child = cmd
            .spawn()
            .map_err(|e| EravonError::Spawn(e.kind().to_string()))?;
        let mut cut = Cut { verb, done: false };
        let waited = tokio::time::timeout(
            Duration::from_secs(self.cfg.timeout_secs),
            child.wait_with_output(),
        )
        .await;
        cut.done = true;
        let out = match waited {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => return Err(EravonError::Spawn(e.kind().to_string())),
            Err(_) => {
                crate::log::line(&format!("eravon {verb}: timed out and was stopped"));
                return Err(EravonError::Timeout);
            }
        };
        let code = out.status.code().unwrap_or(-1);
        if code == 2 {
            let first = String::from_utf8_lossy(&out.stderr)
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            return Err(EravonError::Misuse(first));
        }
        let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| {
            EravonError::BadAnswer(format!("{verb}: stdout is not JSON (exit {code})"))
        })?;
        match (code, v.get("ok").and_then(Value::as_bool)) {
            (0, Some(true)) => Ok(v),
            (1 | 3 | 4, Some(false)) => Err(EravonError::Refused {
                exit: code,
                reason: str_of(&v, "reason"),
                down_token: v.get("downToken").and_then(Value::as_str).map(String::from),
                tx_hash: v.get("txHash").and_then(Value::as_str).map(String::from),
            }),
            _ => Err(EravonError::BadAnswer(format!(
                "{verb}: exit {code} with ok not matching"
            ))),
        }
    }

    /// `eravon contract` (read-only): verbs, flags, exit codes, reasons.
    pub async fn contract(&self) -> Result<Value, EravonError> {
        self.exec("contract", &[]).await
    }

    /// `seller-receipt-paste --receipt <text>`: binds the receipt to its
    /// listing and terms and records the order (CLI-SCHEMA.md §5; manual §5.13 step ①②).
    /// The text must already have passed [`ReceiptPeek::parse`].
    pub async fn receipt_paste(&self, receipt: &ReceiptPeek) -> Result<Pasted, EravonError> {
        let v = self
            .run("seller-receipt-paste", &[arg("--receipt", &receipt.text)])
            .await?;
        Ok(Pasted {
            id: need_str(&v, "id")?,
            instance: need_str(&v, "instance")?,
            case_id: str_of(&v, "caseId"),
            buyer_key: str_of(&v, "buyerKey"),
            open_by: v.get("openBy").and_then(Value::as_u64).unwrap_or(0),
        })
    }

    /// `seller-watch --id <id>`: reads one order's budget address on chain.
    /// With `open` and sending on, opens it once funded (`--send true`).
    pub async fn watch_order(&self, id: &str, open: bool) -> Result<Watched, EravonError> {
        let mut args = vec![arg("--id", id)];
        if open {
            args.push(self.send_flag());
        }
        let v = self.run("seller-watch", &args).await?;
        Ok(Watched {
            id: need_str(&v, "id")?,
            state: need_str(&v, "state")?,
            instance: str_of(&v, "instance"),
            case_id: str_of(&v, "caseId"),
            balance: str_of(&v, "balance"),
            need: str_of(&v, "need"),
            deploy_tx: str_of(&v, "deployTx"),
            sent: str_of(&v, "sent"),
        })
    }

    /// `seller-watch --scan true`, read only: enrols cases opened on chain.
    /// Returns the ids enrolled.
    pub async fn watch_scan(&self) -> Result<Vec<String>, EravonError> {
        let v = self.run("seller-watch", &[arg("--scan", "true")]).await?;
        Ok(v.get("enrolled")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// `seller-order-list`: local archive joined with a chain scan.
    pub async fn order_list(&self) -> Result<Vec<OrderRow>, EravonError> {
        let v = self.run("seller-order-list", &[]).await?;
        let rows = v
            .get("rows")
            .and_then(Value::as_array)
            .ok_or_else(|| EravonError::BadAnswer("seller-order-list: no rows".into()))?;
        Ok(rows.iter().map(order_row).collect())
    }

    /// `seller-order-show --instance <addr>`: one order's live status.
    pub async fn order_show(&self, instance: &str) -> Result<OrderRow, EravonError> {
        let v = self
            .run("seller-order-show", &[arg("--instance", instance)])
            .await?;
        let o = v
            .get("order")
            .ok_or_else(|| EravonError::BadAnswer("seller-order-show: no order".into()))?;
        let mut row = order_row(o);
        row.events = record_events(&v);
        let fee = v.get("detail").and_then(|d| d.get("fee"));
        row.amount = fee.and_then(|f| base_units(f.get("amount"))).unwrap_or(0);
        row.split_seller = fee
            .and_then(|f| f.get("split"))
            .and_then(|s| base_units(s.get("seller")));
        // `status` cells are decimal strings (word_row of a uint256).
        row.seats = match v.get("status").and_then(|s| s.get("seats")) {
            Some(Value::String(x)) => x.parse().unwrap_or(0),
            Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
            _ => 0,
        };
        Ok(row)
    }

    /// `seller-advance --instance --case --seat`: stamps an expired seat so
    /// the case moves on (CLI-SCHEMA.md §5). Past the confirmation window with
    /// the case in Claimed it releases the payment to the payout address
    /// (the split); past the delivery window with the case still Funded it
    /// refunds the buyer (T1) (base/eravon-standard/src/Eravon.sol `advance`,
    /// `_due` causes 5 and 4). The CLI refuses when nothing is due
    /// (crates/eravon-cli/src/shared.rs `advance_gate`).
    pub async fn advance(
        &self,
        instance: &str,
        case_id: &str,
        seat: u64,
    ) -> Result<Sent, EravonError> {
        let v = self
            .run(
                "seller-advance",
                &[
                    arg("--instance", instance),
                    arg("--case", case_id),
                    arg("--seat", &seat.to_string()),
                    self.send_flag(),
                ],
            )
            .await?;
        Ok(sent_of(&v))
    }

    /// `seller-claim`: builds the delivery manifest from the files in
    /// `manifest_dir` and sends `claimDelivery` with it. Only the manifest's
    /// hash goes on chain (manual §5.6; crates/eravon-deliver/src/deliver.rs
    /// `sheet_of`, `claim`); Eravon keeps the manifest and the folder's path
    /// on this machine.
    pub async fn claim(
        &self,
        instance: &str,
        case_id: &str,
        id: &str,
        manifest_dir: &Path,
    ) -> Result<Sent, EravonError> {
        let v = self
            .run(
                "seller-claim",
                &[
                    arg("--instance", instance),
                    arg("--case", case_id),
                    arg("--id", id),
                    arg("--manifest-dir", &manifest_dir.display().to_string()),
                    self.send_flag(),
                ],
            )
            .await?;
        let mut s = sent_of(&v);
        s.manifest = v.get("manifest").and_then(Value::as_str).map(String::from);
        Ok(s)
    }

    /// `seller-refund --instance <addr>`: the seller's unilateral full refund.
    pub async fn refund(&self, instance: &str) -> Result<Sent, EravonError> {
        let v = self
            .run(
                "seller-refund",
                &[arg("--instance", instance), self.send_flag()],
            )
            .await?;
        Ok(sent_of(&v))
    }

    /// `seller-confirm-bysig --instance <addr> --sig <hex65>`: checks the
    /// buyer's signed confirmation and relays it as `confirmBySig`.
    pub async fn confirm_bysig(&self, instance: &str, sig: &str) -> Result<Sent, EravonError> {
        let v = self
            .run(
                "seller-confirm-bysig",
                &[
                    arg("--instance", instance),
                    arg("--sig", sig),
                    self.send_flag(),
                ],
            )
            .await?;
        Ok(sent_of(&v))
    }
}

fn arg(k: &str, v: &str) -> (String, String) {
    (k.to_string(), v.to_string())
}

fn str_of(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn need_str(v: &Value, k: &str) -> Result<String, EravonError> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .ok_or_else(|| EravonError::BadAnswer(format!("answer has no {k}")))
}

fn order_row(o: &Value) -> OrderRow {
    OrderRow {
        record: str_of(o, "record"),
        instance: str_of(o, "instance"),
        case_id: str_of(o, "caseId"),
        state: str_of(o, "state"),
        deadline: o.get("deadline").and_then(Value::as_i64).unwrap_or(0),
        buyer: str_of(o, "buyer"),
        chain_id: o.get("chainId").and_then(Value::as_u64).unwrap_or(0),
        seats: 0,
        events: Vec::new(),
        amount: 0,
        split_seller: None,
    }
}

/// A token amount in base units: a decimal string (a uint256 as text).
/// Money is never read as a float. Not a whole number, or too large for
/// u128: None.
fn base_units(v: Option<&Value>) -> Option<u128> {
    match v? {
        Value::String(x) => x.parse().ok(),
        Value::Number(n) => n.as_u64().map(u128::from),
        _ => None,
    }
}

/// `detail.record` of `seller-order-show`: `[{name, tx, …}]`.
fn record_events(v: &Value) -> Vec<(String, String)> {
    v.get("detail")
        .and_then(|d| d.get("record"))
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .map(|r| (str_of(r, "name"), str_of(r, "tx")))
                .collect()
        })
        .unwrap_or_default()
}

fn sent_of(v: &Value) -> Sent {
    Sent {
        sent: v.get("sent").and_then(Value::as_bool).unwrap_or(false),
        tx_hash: v.get("txHash").and_then(Value::as_str).map(String::from),
        manifest: None,
        mined: v.get("receipt").is_some_and(|r| {
            r.get("waited").and_then(Value::as_bool) == Some(true)
                && r.get("status").and_then(Value::as_i64) == Some(1)
        }),
    }
}

/// The fields of a receipt Sulam reads for itself: which plan (by terms
/// hash) and the two addresses screening checks. This is a lookup, not a
/// check: `seller-receipt-paste` does every check.
///
/// Receipt text: `eravon-receipt:` + base64url of a JSON document with
/// `termsHash`, `buyerKey`, `buyerPayout`, … (../eravon
/// crates/eravon-link/src/transport.rs `decode_receipt`,
/// crates/eravon-literals/src/literals.rs `PREFIX_RECEIPT`,
/// crates/eravon-link/src/receipt.rs `KEYS`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptPeek {
    pub text: String,
    pub terms_hash: String,
    pub buyer_key: String,
    pub buyer_payout: String,
}

pub const RECEIPT_PREFIX: &str = "eravon-receipt:";
/// Largest receipt text taken.
pub const RECEIPT_MAX: usize = 16 * 1024;

impl ReceiptPeek {
    /// Accepts only `eravon-receipt:` followed by base64url characters, so
    /// the text can never be read by `eravon` as a path (`--receipt` takes
    /// a text or a file, CLI-SCHEMA.md §8).
    pub fn parse(text: &str) -> Result<ReceiptPeek, &'static str> {
        let text = text.trim();
        if text.len() > RECEIPT_MAX {
            return Err("receipt_too_long");
        }
        let body = text.strip_prefix(RECEIPT_PREFIX).ok_or("receipt_prefix")?;
        if body.is_empty()
            || !body
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return Err("receipt_form");
        }
        let raw = util::b64url_decode(body).ok_or("receipt_form")?;
        let v: Value = serde_json::from_slice(&raw).map_err(|_| "receipt_form")?;
        let field = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let r = ReceiptPeek {
            text: text.to_string(),
            terms_hash: field("termsHash").to_ascii_lowercase(),
            buyer_key: field("buyerKey").to_ascii_lowercase(),
            buyer_payout: field("buyerPayout").to_ascii_lowercase(),
        };
        if r.terms_hash.is_empty() || r.buyer_key.is_empty() {
            return Err("receipt_form");
        }
        Ok(r)
    }
}

/// The only variables the `eravon` child gets from our environment (plus
/// `LC_ALL=C`). HOME is required: Eravon keeps its per-machine mark under
/// it and fails with E_STORE_MACHINE without one (../eravon
/// crates/eravon-vault/src/home.rs `machine_fresh`, `Unread::NoHome`). The
/// unit sets `HOME=/var/lib/sulam/control`.
pub const CHILD_ENV: [&str; 2] = ["PATH", "HOME"];

/// The systemd credential name of the passcode (`LoadCredential=eravon.pass`).
pub const PASSCODE_CREDENTIAL: &str = "eravon.pass";

/// Copies systemd's credential into a file owned by this process and
/// readable by it only (0600), in `dir`, and returns its path. Eravon
/// refuses a secret file that any other account can read (CLI-SCHEMA.md,
/// "Secrets": "readable by its owner only"; `E_UNREADABLE`), and systemd's
/// credential is owned by root with an ACL entry for the service user.
/// `dir` is the unit's `RuntimeDirectory=` (tmpfs, removed when the service
/// stops), so the copy never reaches the disk.
pub fn private_passcode(src: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    util::private_dir(dir)?;
    let data = std::fs::read(src)?;
    let dst = dir.join(PASSCODE_CREDENTIAL);
    util::write_private(&dst, &data)?;
    Ok(dst)
}

/// Where the vault passcode is: `$CREDENTIALS_DIRECTORY/eravon.pass` when
/// systemd set that variable (the unit's `LoadCredential=eravon.pass`),
/// otherwise the configured `eravon.passcode_file` (tests, manual runs).
pub fn passcode_path(
    credentials_dir: Option<OsString>,
    configured: Option<&Path>,
) -> Option<PathBuf> {
    match credentials_dir {
        Some(d) if !d.is_empty() => Some(PathBuf::from(d).join(PASSCODE_CREDENTIAL)),
        _ => configured.map(Path::to_path_buf),
    }
}

/// Logs an Eravon run whose caller was dropped before it finished: the child
/// is killed (`kill_on_drop`), and Eravon may leave its per-order lock
/// behind for up to ten minutes. Only the verb is logged.
struct Cut<'a> {
    verb: &'a str,
    done: bool,
}

impl Drop for Cut<'_> {
    fn drop(&mut self) {
        if !self.done {
            crate::log::line(&format!("eravon {}: cut off before it finished", self.verb));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `eravon` stand-in that answers with its arguments and HOME. It is
    /// a checked-in file, not one a test writes: a script written and then
    /// run at once can fail with ETXTBSY when another test thread forks
    /// while the write descriptor is open (the child holds it until exec).
    fn echo_eravon() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/echo-eravon")
    }

    fn echo_cfg(dir: &Path, passcode: Option<PathBuf>) -> EravonConfig {
        EravonConfig {
            bin: echo_eravon(),
            data: dir.join("data"),
            passcode_file: passcode,
            send: false,
            timeout_secs: 10,
        }
    }

    #[tokio::test]
    async fn eravon_child_gets_home() {
        let dir = crate::pki::tests::temp_dir("home");
        let e =
            Eravon::with_credentials(echo_cfg(&dir, None), &dir, Arc::new(Clock::default()), None)
                .unwrap();
        let v = e.run("seller-contract", &[]).await.unwrap();
        let home = std::env::var("HOME").expect("tests run with HOME set");
        assert!(!home.is_empty());
        assert_eq!(v["homeSet"], "yes");
        assert_eq!(v["home"], home.as_str());
        assert!(CHILD_ENV.contains(&"HOME"));
    }

    #[test]
    fn passcode_from_systemd_credentials_else_config() {
        let conf = Path::new("/etc/sulam/control/eravon.pass");
        assert_eq!(
            passcode_path(
                Some("/run/credentials/sulam-control.service".into()),
                Some(conf)
            ),
            Some(PathBuf::from(
                "/run/credentials/sulam-control.service/eravon.pass"
            ))
        );
        assert_eq!(
            passcode_path(Some("/run/c".into()), None),
            Some(PathBuf::from("/run/c/eravon.pass"))
        );
        assert_eq!(passcode_path(None, Some(conf)), Some(conf.to_path_buf()));
        assert_eq!(
            passcode_path(Some("".into()), Some(conf)),
            Some(conf.to_path_buf())
        );
        assert_eq!(passcode_path(None, None), None);
    }

    #[tokio::test]
    async fn passcode_file_reaches_eravon_by_path_only() {
        let dir = crate::pki::tests::temp_dir("passcode");
        let creds = dir.join("creds");
        std::fs::create_dir_all(&creds).unwrap();
        let conf = dir.join("configured.pass");
        let clock = Arc::new(Clock::default());

        // Under systemd: the credential, not the configured file.
        let e = Eravon::with_credentials(
            echo_cfg(&dir, Some(conf.clone())),
            &dir,
            clock.clone(),
            Some(creds.clone().into_os_string()),
        )
        .unwrap();
        let v = e.run("seller-contract", &[]).await.unwrap();
        let args = v["args"].as_str().unwrap();
        let want = format!("--passcode-file {}", creds.join("eravon.pass").display());
        assert!(args.contains(&want), "{args}");
        assert!(!args.contains("configured.pass"), "{args}");
        assert!(
            !creds.join("eravon.pass").exists(),
            "nothing is written there"
        );

        // Without systemd (tests, manual runs): the configured file.
        let e = Eravon::with_credentials(echo_cfg(&dir, Some(conf.clone())), &dir, clock, None)
            .unwrap();
        let v = e.run("seller-contract", &[]).await.unwrap();
        let args = v["args"].as_str().unwrap();
        assert!(
            args.contains(&format!("--passcode-file {}", conf.display())),
            "{args}"
        );
    }

    #[tokio::test]
    async fn the_systemd_credential_is_copied_to_a_private_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = crate::pki::tests::temp_dir("passcode-copy");
        let creds = dir.join("creds");
        std::fs::create_dir_all(&creds).unwrap();
        std::fs::write(creds.join("eravon.pass"), "abcd1234").unwrap();
        // systemd's file is not private to its reader (root-owned, ACL).
        std::fs::set_permissions(
            creds.join("eravon.pass"),
            std::fs::Permissions::from_mode(0o640),
        )
        .unwrap();
        let e = Eravon::with_credentials(
            echo_cfg(&dir, None),
            &dir,
            Arc::new(Clock::default()),
            Some(creds.clone().into_os_string()),
        )
        .unwrap();
        let v = e.run("seller-contract", &[]).await.unwrap();
        let args = v["args"].as_str().unwrap();
        let copy = dir.join("eravon-cwd").join("eravon.pass");
        assert!(
            args.contains(&format!("--passcode-file {}", copy.display())),
            "{args}"
        );
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "abcd1234");
        let mode = std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!args.contains("abcd1234"), "never on the command line");
    }

    pub fn receipt(terms: &str, buyer: &str) -> String {
        let doc = serde_json::json!({
            "v": 1, "termsHash": terms, "candidate": 0, "buyerKey": buyer,
            "buyerPayout": buyer, "openBy": 1, "prev": "0x0000000000000000000000000000000000000000",
            "sig": "0x00", "seq": 0
        });
        format!(
            "{RECEIPT_PREFIX}{}",
            util::b64url(doc.to_string().as_bytes())
        )
    }

    #[test]
    fn receipt_peek() {
        let t = receipt("0xAB", "0x00000000000000000000000000000000000000B1");
        let r = ReceiptPeek::parse(&format!("  {t}\n")).unwrap();
        assert_eq!(r.terms_hash, "0xab");
        assert_eq!(r.buyer_key, "0x00000000000000000000000000000000000000b1");
        assert_eq!(ReceiptPeek::parse("/etc/passwd"), Err("receipt_prefix"));
        assert_eq!(
            ReceiptPeek::parse("eravon-receipt:../../etc/passwd"),
            Err("receipt_form")
        );
        assert_eq!(ReceiptPeek::parse("eravon-receipt:"), Err("receipt_form"));
        assert_eq!(
            ReceiptPeek::parse(&format!("eravon-receipt:{}", util::b64url(b"{}"))),
            Err("receipt_form")
        );
    }

    #[test]
    fn base_units_are_whole_numbers_only() {
        let v = serde_json::json!({"a": "5000000", "b": 7, "c": "1.5", "d": "-1", "e": 1.5,
            "f": "340282366920938463463374607431768211456"});
        assert_eq!(base_units(v.get("a")), Some(5_000_000));
        assert_eq!(base_units(v.get("b")), Some(7));
        assert_eq!(base_units(v.get("c")), None);
        assert_eq!(base_units(v.get("d")), None);
        assert_eq!(base_units(v.get("e")), None);
        assert_eq!(base_units(v.get("f")), None, "past u128");
        assert_eq!(base_units(v.get("z")), None);
    }
}
