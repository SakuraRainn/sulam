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
//!
//! Eravon 0.1.5 changes Sulam reads (v0.1.5 CHANGELOG.en.md, "Command line
//! and AI apps"; CLI-SCHEMA.md):
//! - `seller-watch --id --send true` answers `ok` false when the order's open
//!   or send-back was tried and not sent, its reason in `token`
//!   (CLI-SCHEMA.md:1288; crates/eravon-cli/src/seller/watch.rs `not_sent`).
//!   Run directly, a refusal with no `reason` has its `token` renamed to
//!   `reason` (crates/eravon-cli/src/verbwire.rs `family_form`), and it exits
//!   as that name does: so it reads here as any refusal, for that order only.
//! - A send every node refused answers `E_SEND_REFUSED`, exit 1, `detail`
//!   each node's words (CLI-SCHEMA.md:27; crates/eravon-cli/src/send.rs
//!   `refused_by`, nodes named by scheme and host only,
//!   crates/eravon-net/src/lib.rs `sayable`). Its words go into the order's
//!   note ([`EravonError::code`]).
//! - `seller-claim` refuses a late or early delivery up front:
//!   `E_DELIVER_LATE`, `E_DELIVER_PHASE`, nothing sent (CLI-SCHEMA.md:1088,
//!   :1089), as the `downToken` of `E_V_DOWN` run directly (CLI-SCHEMA.md:45).
//! - `seller-order-list` and `seller-order-show` rows have four overdue
//!   states ([`known_state`]).
//!
//! Eravon 0.1.7 changes Sulam reads (v0.1.7 CLI-SCHEMA.md:1383; crates/
//! eravon-cli/src/seller/watch.rs `tick_answer`):
//! - `seller-watch --id --send true` also refuses when a check stopped the
//!   order, or when another product of this seller could not be taken down,
//!   whatever became of this order. The order's members are in the refusal,
//!   and [`Eravon::watch_order`] reads them.
//! - `E_V_UNCONFIRMED` (exit 3) and `E_LOCAL_AFTER_SEND` (exit 1) both mean
//!   that something was sent ([`sulam_core::refusal`]).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::Value;
use sulam_core::refusal::{self, Members, UNCONFIRMED, UNKEPT};
use sulam_core::urls::host_only;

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
        /// `detail`, cleaned ([`said`]); only shown for `E_SEND_REFUSED`.
        detail: String,
        /// The rest of the answer: what was done all the same.
        members: Members,
    },
    /// The answer did not read as CLI-SCHEMA.md says.
    BadAnswer(String),
    /// The server is stopping: no new `eravon` run is started
    /// ([`Eravon::stop`]). Nothing was run.
    Stopping,
    /// Another Sulam program (the installer, `sulam plan`) held the data
    /// root's writer lock ([`sulam_core::writer_lock`]) for longer than
    /// [`WRITER_WAIT_SECS`]. Nothing was run; like Eravon's own
    /// `E_STORE_LOCKED` (exit 4), it is tried again later.
    Busy,
}

impl EravonError {
    /// A short code for the console and order notes. Holds no secret.
    pub fn code(&self) -> String {
        match self {
            EravonError::Spawn(_) => "eravon_not_started".into(),
            EravonError::Timeout => "eravon_timeout".into(),
            EravonError::Misuse(s) => format!("eravon_misuse {}", first_word(s)),
            EravonError::Refused {
                reason,
                down_token,
                detail,
                ..
            } => match down_token {
                // The nodes' own words, for the operator (eravon.md, "Moving
                // to 0.1.5"). Eravon 0.1.7 gives the name as `downToken`.
                _ if self.name() == SEND_REFUSED && !detail.is_empty() => {
                    format!("{SEND_REFUSED}: {detail}")
                }
                Some(d) => format!("{reason}/{d}"),
                None => reason.clone(),
            },
            EravonError::BadAnswer(_) => "eravon_bad_answer".into(),
            EravonError::Stopping => STOPPING.into(),
            EravonError::Busy => WRITER_BUSY.into(),
        }
    }

    /// The refusal's own name: `downToken` when there is one, else
    /// `reason`; empty for anything else.
    pub fn name(&self) -> &str {
        match self {
            EravonError::Refused {
                down_token: Some(d),
                ..
            } => d,
            EravonError::Refused { reason, .. } => reason,
            _ => "",
        }
    }

    /// The send of a refusal that says it was sent and landed
    /// ([`UNKEPT`]).
    fn landed(&self) -> Option<Sent> {
        let EravonError::Refused {
            detail, members, ..
        } = self
        else {
            return None;
        };
        (self.name() == UNKEPT).then(|| {
            crate::log::line(
                "eravon: a transaction landed, but Eravon could not keep its record of it; is the disk full?",
            );
            Sent {
                sent: true,
                tx_hash: refusal::tx_in(detail),
                manifest: None,
                mined: false,
                unkept: members.get().get("unkept").cloned(),
            }
        })
    }

    /// [`EravonError::landed`], or a send whose end is not known yet
    /// ([`UNCONFIRMED`]): it went out, and the chain is asked before
    /// anything is sent again.
    fn went_out(&self) -> Option<Sent> {
        if self.name() != UNCONFIRMED {
            return self.landed();
        }
        let EravonError::Refused { tx_hash, .. } = self else {
            return None;
        };
        Some(Sent {
            sent: true,
            tx_hash: tx_hash.clone(),
            manifest: None,
            mined: false,
            unkept: None,
        })
    }

    /// Exit 3: it went part way; whether it took is not known yet.
    pub fn partial(&self) -> bool {
        matches!(self, EravonError::Refused { exit: 3, .. })
    }

    /// Exit 4: Eravon could not answer (network, lock); try again later.
    pub fn unanswered(&self) -> bool {
        matches!(
            self,
            EravonError::Refused { exit: 4, .. }
                | EravonError::Timeout
                | EravonError::Spawn(_)
                | EravonError::Busy
        )
    }
}

/// The code of a run not started because another Sulam program held the
/// data root's writer lock ([`EravonError::Busy`]).
pub const WRITER_BUSY: &str = "eravon_busy";

/// The longest a run waits for the data root's writer lock
/// ([`sulam_core::writer_lock`]) before it gives up with
/// [`EravonError::Busy`]. The installer holds it for one short sequence of
/// runs at a time; the next pass tries again.
pub const WRITER_WAIT_SECS: u64 = 30;

/// Every node refused the signed send (Eravon 0.1.5, CLI-SCHEMA.md:27).
/// Nothing is pending; the next pass sends again.
pub const SEND_REFUSED: &str = "E_SEND_REFUSED";

/// The most of a refusal's `detail` kept for a note.
const SAID_MAX: usize = 300;

/// A refusal's `detail` as a note can hold it: on one line, control
/// characters as spaces, at most [`SAID_MAX`] bytes (cut at a character).
/// Of a URL only scheme and host: its path can hold an access token.
fn said(detail: &str) -> String {
    let one: String = host_only(detail)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut one = one.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.len() > SAID_MAX {
        let mut at = SAID_MAX;
        while !one.is_char_boundary(at) {
            at -= 1;
        }
        one.truncate(at);
        one.push('\u{2026}');
    }
    one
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
    /// (CLI-SCHEMA.md §4, `E_STORE_LOCKED`). Each run this process starts
    /// also takes the data root's writer lock, which the installer takes
    /// too ([`Eravon::writer`]).
    lock: tokio::sync::Mutex<()>,
    /// How long a run waits for the writer lock ([`WRITER_WAIT_SECS`]).
    writer_wait: Duration,
    /// Runs of the order flow waiting for [`Eravon::lock`].
    /// A receipt paste waits until there are none (Finding 2 of the
    /// 2026-12-18 review).
    flow_waiting: AtomicUsize,
    /// One receipt paste at a time waits for its turn.
    paste_turn: tokio::sync::Mutex<()>,
    /// Set when the server stops: runs already started finish, no new one
    /// starts.
    stopping: AtomicBool,
    clock: Arc<Clock>,
    /// The seller-key helper's socket (`eravon.helper_socket`): every run
    /// goes there, and this process has no passcode.
    helper: Option<PathBuf>,
    /// Whether the log services answer (`log_services.rs`).
    pub log_services: crate::log_services::LogServices,
}

/// The code of a step or request refused because the server is stopping.
pub const STOPPING: &str = "stopping";

/// What `seller-receipt-paste` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pasted {
    pub id: String,
    pub instance: String,
    pub case_id: String,
    pub buyer_key: String,
    pub open_by: u64,
    /// The vault was open, so the run's poll followed the product's own
    /// Open on payment setting (`Opens::Own`) instead of only reading
    /// (`Opens::Read`): ../eravon v0.1.5 crates/app/src/house/orders/list.rs
    /// `paste` (`opens: opens != Opens::Read`). It does not say that the
    /// order was opened: with the setting off nothing is sent
    /// (crates/eravon-watch/src/send.rs `tick`, `OPEN_OFF_NOTE`). Context
    /// only; see [`Pasted::opened`].
    pub opens: bool,
    /// The order's state after the run's poll (`state`, CLI-SCHEMA.md:1287;
    /// crates/eravon-watch/src/order.rs `State::word`): `awaiting`, `short`,
    /// `ready`, `pending-consent`, `price-stale`, `deposit-short`,
    /// `blocked`, `await-prev`, `deployed`, `expired`, `revoked`,
    /// `cancelled`. Empty when the answer has none.
    pub state: String,
    /// The hash of what the run's poll sent, if it sent anything (`sent`,
    /// CLI-SCHEMA.md:1287; crates/eravon-cli/src/seller/terms.rs
    /// `pasted_rows`): the opening (`init`), or for an order already open a
    /// judge redraw, or for one that can no longer open the send-back
    /// (send.rs `tick`, `draw`).
    pub sent: Option<String>,
}

impl Pasted {
    /// The order contract is open after this paste. Of the state words only
    /// `deployed` means opened (crates/eravon-watch/src/order.rs
    /// `State::word`; `tick` sets it once the opening landed or the chain
    /// shows it open). Without a state, anything sent counts as opened.
    /// Whether it was opened before screening is for the caller to judge:
    /// an order this server opened reads `deployed` too.
    pub fn opened(&self) -> bool {
        match self.state.as_str() {
            "" => self.sent.is_some(),
            s => s == "deployed",
        }
    }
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
    /// The seller's own send that returned an order that can no longer open
    /// to the buyer (`expireTx`, ../eravon crates/eravon-cli/src/seller/watch.rs
    /// `order_rows`; set in crates/eravon-watch/src/send.rs `tick`, `State::Expired
    /// | State::Revoked` with `--send true`). Empty when the buyer took the
    /// money back (Refund unopened order, or a cancel): that transaction is
    /// not in the answer.
    pub expire_tx: String,
    /// What was sent in this run, empty if nothing.
    pub sent: String,
    /// The code of the refusal these members came in, when there was one
    /// ([`Eravon::watch_order`]).
    pub refused: Option<String>,
}

fn watched(v: &Value) -> Result<Watched, EravonError> {
    Ok(Watched {
        id: need_str(v, "id")?,
        state: need_str(v, "state")?,
        instance: str_of(v, "instance"),
        case_id: str_of(v, "caseId"),
        balance: str_of(v, "balance"),
        need: str_of(v, "need"),
        deploy_tx: str_of(v, "deployTx"),
        expire_tx: str_of(v, "expireTx"),
        sent: str_of(v, "sent"),
        refused: None,
    })
}

/// What Eravon does by itself for the seller seat
/// ([`Eravon::auto_settings`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Auto {
    /// "Open on payment": it opens a paid order before screening.
    pub open: bool,
    /// "Re-sign and relist automatically": it sends transactions and
    /// changes an offer's terms hash without Sulam.
    pub relist: bool,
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
    /// Eravon 0.1.5's overdue states are read as the state they come from
    /// ([`known_state`]), with `overdue` set.
    pub state: String,
    /// The chain's time is past this state's deadline: Eravon said
    /// `acceptOverdue`, `deliveryOverdue`, `confirmPassed` or `judgeOverdue`.
    pub overdue: bool,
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
    /// `unkept` of [`UNKEPT`]: what Eravon could not keep. For
    /// `seller-claim` the delivery manifest, of which the chain has only the
    /// hash.
    pub unkept: Option<Value>,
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
        let helper = cfg.helper_socket.clone();
        let mut passcode = None;
        if helper.is_none() {
            if std::env::var_os("HOME").is_none_or(|h| h.is_empty()) {
                crate::log::line("HOME is not set: eravon needs it for its machine mark");
            }
            let from_systemd = credentials_dir.as_ref().is_some_and(|d| !d.is_empty());
            passcode = passcode_path(credentials_dir, cfg.passcode_file.as_deref());
            if from_systemd && let Some(src) = passcode.clone().filter(|p| p.exists()) {
                // A folder of its own in the runtime directory, which the
                // helper's unit shares with the `sulam` group for its socket.
                let dir = std::env::var_os("RUNTIME_DIRECTORY")
                    .filter(|d| !d.is_empty())
                    .map(|d| PathBuf::from(d).join("private"))
                    .unwrap_or_else(|| workdir.clone());
                passcode = Some(private_passcode(&src, &dir)?);
            }
        }
        Ok(Eravon {
            log_services: crate::log_services::LogServices::default(),
            helper,
            send: AtomicBool::new(cfg.send),
            passcode,
            cfg,
            workdir,
            lock: tokio::sync::Mutex::new(()),
            writer_wait: Duration::from_secs(WRITER_WAIT_SECS),
            flow_waiting: AtomicUsize::new(0),
            paste_turn: tokio::sync::Mutex::new(()),
            stopping: AtomicBool::new(false),
            clock,
        })
    }

    /// This seat with a shorter wait for the writer lock, for tests.
    #[cfg(test)]
    pub(crate) fn with_writer_wait(mut self, wait: Duration) -> Eravon {
        self.writer_wait = wait;
        self
    }

    pub fn sends(&self) -> bool {
        self.send.load(Ordering::SeqCst)
    }

    pub fn set_send(&self, on: bool) {
        self.send.store(on, Ordering::SeqCst);
    }

    /// No new `eravon` run starts after this; a run already started goes on
    /// to its end (or its timeout). A run waiting for its turn is refused
    /// with [`EravonError::Stopping`].
    pub fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }

    /// Waits, at most `wait`, until no run is going. `true` if none is.
    pub async fn idle(&self, wait: Duration) -> bool {
        tokio::time::timeout(wait, self.lock.lock()).await.is_ok()
    }

    fn send_flag(&self) -> (String, String) {
        (
            "--send".into(),
            if self.sends() { "true" } else { "false" }.into(),
        )
    }

    /// Runs `eravon <verb> --data … --now … [--passcode-file …] <args>`;
    /// through the helper when there is one ([`Eravon::via_helper`]).
    pub async fn run(&self, verb: &str, args: &[(String, String)]) -> Result<Value, EravonError> {
        self.run_as(verb, args, false).await
    }

    /// [`Eravon::run`]; `low`: give way to the order flow's runs.
    async fn run_as(
        &self,
        verb: &str,
        args: &[(String, String)],
        low: bool,
    ) -> Result<Value, EravonError> {
        let job = Job {
            verb,
            args,
            files: &[],
        };
        let raw = if low {
            self.exec_low(&job).await?
        } else {
            self.exec(&job).await?
        };
        self.read(verb, raw)
    }

    /// [`answer`], noting whether the log services gave their logs.
    fn read(&self, verb: &str, raw: Raw) -> Result<Value, EravonError> {
        let r = answer(verb, raw);
        self.log_services.note(self.clock.now(), verb, &r);
        r
    }

    /// Whether every run goes through the seller-key helper
    /// (`eravon.helper_socket`): then this process holds no passcode.
    pub fn via_helper(&self) -> bool {
        self.helper.is_some()
    }

    /// One run in this process, as the helper makes it for the server
    /// (`helper.rs`): its exit code and output, unread. Waits for its turn.
    pub async fn run_raw(&self, verb: &str, args: &[(String, String)]) -> Result<Raw, EravonError> {
        self.exec(&Job {
            verb,
            args,
            files: &[],
        })
        .await
    }

    async fn exec(&self, job: &Job<'_>) -> Result<Raw, EravonError> {
        let waiting = Waiting::new(&self.flow_waiting);
        let one = self.lock.lock().await;
        drop(waiting);
        self.exec_held(one, job).await
    }

    /// A run that gives way: it starts only when no order-flow run waits,
    /// so the flow waits at most for one such run between two of its own
    /// steps. It waits at most one run's timeout for its turn.
    async fn exec_low(&self, job: &Job<'_>) -> Result<Raw, EravonError> {
        let _turn = self.paste_turn.lock().await;
        let until = tokio::time::Instant::now() + Duration::from_secs(self.cfg.timeout_secs);
        let one = loop {
            if self.stopping.load(Ordering::SeqCst) {
                return Err(EravonError::Stopping);
            }
            if self.flow_waiting.load(Ordering::SeqCst) == 0
                && let Ok(g) = self.lock.try_lock()
            {
                break g;
            }
            if tokio::time::Instant::now() >= until {
                return Err(EravonError::Timeout);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        self.exec_held(one, job).await
    }

    async fn exec_held(
        &self,
        _one: tokio::sync::MutexGuard<'_, ()>,
        job: &Job<'_>,
    ) -> Result<Raw, EravonError> {
        if self.stopping.load(Ordering::SeqCst) {
            return Err(EravonError::Stopping);
        }
        if let Some(sock) = &self.helper {
            // The helper allows the run, adds `--data`, `--now` and the
            // passcode, and answers its exit code and output.
            let wait =
                Duration::from_secs(self.cfg.timeout_secs + crate::helper::REPLY_MARGIN_SECS);
            return crate::helper::call(sock, job.verb, job.args, job.files, wait).await;
        }
        let verb = job.verb;
        // `contract` is the one verb given no data root.
        let _writer = if verb == "contract" {
            None
        } else {
            Some(self.writer().await?)
        };
        let mut all: Vec<String> = Vec::new();
        if verb != "contract" {
            all.extend([
                "--data".into(),
                self.cfg.data.display().to_string(),
                "--now".into(),
                self.clock.now().to_string(),
            ]);
            if let Some(p) = &self.passcode {
                all.push("--passcode-file".into());
                all.push(p.display().to_string());
            }
        }
        for (k, v) in job.args {
            all.push(k.clone());
            all.push(v.clone());
        }
        let mut cmd = tokio::process::Command::new(&self.cfg.bin);
        cmd.arg(verb)
            .args(&all)
            .current_dir(&self.workdir)
            .env_clear()
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            // Its own process group: a Ctrl-C at a terminal running
            // `sulam-control serve` reaches the server, which lets the run
            // finish, and not the run itself.
            .process_group(0);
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
        Ok(Raw {
            code: out.status.code().unwrap_or(-1),
            stdout: out.stdout,
            stderr: String::from_utf8_lossy(&out.stderr)
                .lines()
                .next()
                .unwrap_or("")
                .to_string(),
        })
    }

    /// Takes the data root's writer lock for one run
    /// ([`sulam_core::writer_lock`]), waiting at most
    /// [`Eravon::writer_wait`] while the installer holds it. With a helper
    /// this runs in the helper, which starts the run.
    async fn writer(&self) -> Result<sulam_core::writer_lock::WriterLock, EravonError> {
        let path = sulam_core::writer_lock::path_for(&self.cfg.data);
        let until = tokio::time::Instant::now() + self.writer_wait;
        loop {
            match sulam_core::writer_lock::try_take(&path, None) {
                Ok(Some(held)) => return Ok(held),
                Ok(None) => {}
                Err(e) => return Err(EravonError::Spawn(format!("writer_lock {}", e.kind()))),
            }
            if self.stopping.load(Ordering::SeqCst) {
                return Err(EravonError::Stopping);
            }
            if tokio::time::Instant::now() >= until {
                crate::log::line(
                    "eravon: the installer holds the Eravon data root; tried again later",
                );
                return Err(EravonError::Busy);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// `eravon contract` (read-only): verbs, flags, exit codes, reasons.
    pub async fn contract(&self) -> Result<Value, EravonError> {
        let raw = self
            .exec(&Job {
                verb: "contract",
                args: &[],
                files: &[],
            })
            .await?;
        answer("contract", raw)
    }

    /// `seller-receipt-paste --receipt <text>`: binds the receipt to its
    /// listing and terms and records the order (CLI-SCHEMA.md §5; manual §5.13 step ①②).
    /// The text must already have passed [`ReceiptPeek::parse`].
    pub async fn receipt_paste(&self, receipt: &ReceiptPeek) -> Result<Pasted, EravonError> {
        // Anyone with a checkout can paste: it gives way to the order flow.
        let v = self
            .run_as(
                "seller-receipt-paste",
                &[arg("--receipt", &receipt.text)],
                true,
            )
            .await?;
        Ok(Pasted {
            id: need_str(&v, "id")?,
            instance: need_str(&v, "instance")?,
            case_id: str_of(&v, "caseId"),
            buyer_key: str_of(&v, "buyerKey"),
            open_by: v.get("openBy").and_then(Value::as_u64).unwrap_or(0),
            opens: v.get("opens").and_then(Value::as_bool) == Some(true),
            state: str_of(&v, "state"),
            sent: v
                .get("sent")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from),
        })
    }

    /// Eravon's "Open on payment" and "Re-sign and relist automatically" for
    /// the seller seat: `seller-payways-set` with no setting given saves
    /// nothing new and answers the saved settings (`saved.autoOpen`,
    /// `saved.autoRelist`, the second since 0.1.6; v0.1.7 crates/eravon-cli/src/seller/desk.rs
    /// `payways_set`). Local; sends nothing.
    pub async fn auto_settings(&self) -> Result<Auto, EravonError> {
        let v = self.run("seller-payways-set", &[]).await?;
        let saved = |k: &str| v.get("saved")?.get(k)?.as_bool();
        Ok(Auto {
            open: saved("autoOpen").ok_or_else(|| {
                EravonError::BadAnswer("seller-payways-set: no saved.autoOpen".into())
            })?,
            relist: saved("autoRelist").unwrap_or(false),
        })
    }

    /// `seller-payout-show`: the payout address in force for the key in
    /// office (sulam_core::payout). Reads only; gives way to the order flow.
    pub async fn payout_show(&self) -> Result<Value, EravonError> {
        self.run_as(sulam_core::payout::PAYOUT_SHOW, &[], true)
            .await
    }

    /// `seller-fund-check --token <address>`: what Eravon may draw from the
    /// seller key for deposits, and what the key holds, in the token's
    /// smallest units (CLI-SCHEMA.md:1315). Reads only; gives way to the
    /// order flow.
    pub async fn funds(&self, token: &str) -> Result<crate::deposits::Funds, EravonError> {
        let verb = "seller-fund-check";
        let v = self.run_as(verb, &[arg("--token", token)], true).await?;
        // A decimal string up to 2^256 - 1 (an unlimited allowance): past
        // u128 it counts as the most a u128 holds.
        let units = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
                .map(|t| t.parse().unwrap_or(u128::MAX))
                .ok_or_else(|| EravonError::BadAnswer(format!("{verb}: no {k}")))
        };
        Ok(crate::deposits::Funds {
            allowance: units("allowance")?,
            balance: units("balance")?,
        })
    }

    /// The helper's delivery folders (by the SHA-256 of their order id), or
    /// `None` without a helper. Takes no turn: it runs no `eravon`.
    pub async fn helper_deliveries(&self) -> Result<Option<Vec<String>>, EravonError> {
        let Some(sock) = &self.helper else {
            return Ok(None);
        };
        let raw = crate::helper::call(
            sock,
            crate::helper::LIST_DELIVERIES,
            &[],
            &[],
            Duration::from_secs(crate::helper::REPLY_MARGIN_SECS),
        )
        .await?;
        serde_json::from_slice(&raw.stdout)
            .map(Some)
            .map_err(|_| EravonError::BadAnswer("delivery-list: not a list".into()))
    }

    /// Has the helper delete the delivery folder of the order whose id has
    /// SHA-256 `hash`. Nothing without a helper.
    pub async fn forget_helper_delivery(&self, hash: &str) -> Result<(), EravonError> {
        let Some(sock) = &self.helper else {
            return Ok(());
        };
        crate::helper::call(
            sock,
            crate::helper::FORGET_DELIVERY,
            &[("--hash".into(), hash.into())],
            &[],
            Duration::from_secs(crate::helper::REPLY_MARGIN_SECS),
        )
        .await
        .map(|_| ())
    }

    /// `seller-candidate-list`: the candidate table, each row read again on
    /// chain (CLI-SCHEMA.md:1309). Reads only; gives way to the order flow.
    pub async fn candidate_list(&self) -> Result<Value, EravonError> {
        self.run_as(sulam_core::judges::LIST, &[], true).await
    }

    /// `seller-candidate-show --candidate <address>`: one candidate as read
    /// on chain (CLI-SCHEMA.md:1310). Reads only; gives way to the order flow.
    pub async fn candidate_show(&self, candidate: &str) -> Result<Value, EravonError> {
        self.run_as(
            sulam_core::judges::SHOW,
            &[arg("--candidate", candidate)],
            true,
        )
        .await
    }

    /// `seller-watch --id <id>`: reads one order's budget address on chain.
    /// With `open` and sending on, opens it once funded (`--send true`).
    ///
    /// A refusal that still carries the order (Eravon 0.1.7) is read as the
    /// answer it is, with [`Watched::refused`] set: the order may have opened
    /// all the same. After [`UNKEPT`] the order is read again, without
    /// sending, since that refusal carries no order.
    pub async fn watch_order(&self, id: &str, open: bool) -> Result<Watched, EravonError> {
        let mut args = vec![arg("--id", id)];
        if open {
            args.push(self.send_flag());
        }
        let e = match self.run("seller-watch", &args).await {
            Ok(v) => return watched(&v),
            Err(e) => e,
        };
        if let Some(s) = e.landed() {
            let v = self.run("seller-watch", &[arg("--id", id)]).await?;
            let mut w = watched(&v)?;
            let tx = s.tx_hash.unwrap_or_default();
            if w.state == "deployed" && w.deploy_tx.is_empty() {
                w.deploy_tx = tx;
            } else if matches!(w.state.as_str(), "expired" | "revoked") && w.expire_tx.is_empty() {
                w.expire_tx = tx;
            }
            return Ok(w);
        }
        let EravonError::Refused { members, .. } = &e else {
            return Err(e);
        };
        let Ok(mut w) = watched(members.get()) else {
            return Err(e);
        };
        if w.id != id {
            return Err(e);
        }
        if w.state == "deployed" {
            // The refusal is about something else, such as a sold-out product
            // that could not be taken down; no order's note shows it.
            crate::log::line(&format!(
                "an order is open; Eravon left another step undone: {}",
                e.code()
            ));
        }
        w.refused = Some(e.code());
        Ok(w)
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
            .await;
        sent_or(v, EravonError::landed)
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
        let mut args = vec![
            arg("--instance", instance),
            arg("--case", case_id),
            arg("--id", id),
        ];
        let mut files = Vec::new();
        if self.via_helper() {
            // The helper cannot read this server's folders: it gets the
            // files and writes them into a folder of its own.
            files = manifest_files(manifest_dir)
                .map_err(|e| EravonError::Spawn(format!("delivery files: {e}")))?;
        } else {
            args.push(arg("--manifest-dir", &manifest_dir.display().to_string()));
        }
        args.push(self.send_flag());
        let raw = self
            .exec(&Job {
                verb: "seller-claim",
                args: &args,
                files: &files,
            })
            .await?;
        // An unconfirmed claim stays an error: the order is delivered only
        // once the chain shows it.
        sent_or(self.read("seller-claim", raw), EravonError::landed)
    }

    /// `seller-refund --instance <addr>`: the seller's unilateral full refund.
    pub async fn refund(&self, instance: &str) -> Result<Sent, EravonError> {
        let v = self
            .run(
                "seller-refund",
                &[arg("--instance", instance), self.send_flag()],
            )
            .await;
        sent_or(v, EravonError::went_out)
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
            .await;
        sent_or(v, EravonError::went_out)
    }
}

/// One run: the verb, its own arguments (without `--data`, `--now` and
/// the passcode), and for `seller-claim` through the helper the delivery
/// files by name ([`Eravon::claim`]).
struct Job<'a> {
    verb: &'a str,
    args: &'a [(String, String)],
    files: &'a [(String, String)],
}

/// How one `eravon` run ended: its exit code, stdout, and the first line
/// of stderr (all a misuse answer is read for).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raw {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// Reads a run's output as CLI-SCHEMA.md §1–§3 say: exit 2 is misuse (the
/// first stderr line), otherwise stdout is one JSON value whose `ok`
/// matches the exit code.
fn answer(verb: &str, raw: Raw) -> Result<Value, EravonError> {
    let code = raw.code;
    if code == 2 {
        return Err(EravonError::Misuse(host_only(&raw.stderr)));
    }
    let v: Value = serde_json::from_slice(&raw.stdout)
        .map_err(|_| EravonError::BadAnswer(format!("{verb}: stdout is not JSON (exit {code})")))?;
    match (code, v.get("ok").and_then(Value::as_bool)) {
        (0, Some(true)) => Ok(v),
        (1 | 3 | 4, Some(false)) => Err(EravonError::Refused {
            exit: code,
            reason: str_of(&v, "reason"),
            down_token: v.get("downToken").and_then(Value::as_str).map(String::from),
            tx_hash: v.get("txHash").and_then(Value::as_str).map(String::from),
            detail: said(&str_of(&v, "detail")),
            members: Members::new(v),
        }),
        _ => Err(EravonError::BadAnswer(format!(
            "{verb}: exit {code} with ok not matching"
        ))),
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

/// An order state as the flow knows it, and whether Eravon said it is
/// overdue. Eravon 0.1.5 judges four states by the chain's time and names
/// them apart once their clock ran out (v0.1.5
/// crates/eravon-orders/src/status.rs `Word::word` and `overdue`):
/// `acceptOverdue` is `awaitAccept` past the offer clock, `deliveryOverdue`
/// `awaitDelivery` past the delivery clock, `confirmPassed` `awaitConfirm`
/// past the confirmation clock, `judgeOverdue` `disputed` past the ruling
/// clock. Every other word is kept as it is.
pub fn known_state(word: &str) -> (&str, bool) {
    match word {
        "acceptOverdue" => ("awaitAccept", true),
        "deliveryOverdue" => ("awaitDelivery", true),
        "confirmPassed" => ("awaitConfirm", true),
        "judgeOverdue" => ("disputed", true),
        w => (w, false),
    }
}

fn order_row(o: &Value) -> OrderRow {
    let word = str_of(o, "state");
    let (state, overdue) = known_state(&word);
    OrderRow {
        record: str_of(o, "record"),
        instance: str_of(o, "instance"),
        case_id: str_of(o, "caseId"),
        state: state.to_string(),
        overdue,
        deadline: o.get("deadline").and_then(Value::as_i64).unwrap_or(0),
        buyer: str_of(o, "buyer"),
        chain_id: o.get("chainId").and_then(Value::as_u64).unwrap_or(0),
        seats: 0,
        events: Vec::new(),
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

/// A sending verb's answer, or the send a refusal says went out (`read`).
fn sent_or(
    v: Result<Value, EravonError>,
    read: fn(&EravonError) -> Option<Sent>,
) -> Result<Sent, EravonError> {
    match v {
        Ok(v) => Ok(sent_of(&v)),
        Err(e) => read(&e).ok_or(e),
    }
}

fn sent_of(v: &Value) -> Sent {
    Sent {
        sent: v.get("sent").and_then(Value::as_bool).unwrap_or(false),
        tx_hash: v.get("txHash").and_then(Value::as_str).map(String::from),
        manifest: v.get("manifest").and_then(Value::as_str).map(String::from),
        unkept: None,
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

/// The prefix of a combined receipt, several orders paid at once (../eravon
/// crates/eravon-literals/src/literals.rs `PREFIX_RECEIPTS`; manual.en.md
/// §5.13, Quantity).
pub const RECEIPTS_PREFIX: &str = "eravon-receipts:";

/// Whether a return or paste carries several orders
/// (docs/design/checkout.md#several-orders-in-one-payment): the receipt
/// starts with `eravon-receipts:` (case ignored), or `eravon_count` is a
/// whole number above 1. Such a receipt is never passed to Eravon: Eravon 0.1.5.1
/// would record every order in it. Only the prefix is read; the receipt is
/// not split or checked.
pub fn several_orders(receipt: &str, count: Option<&str>) -> bool {
    let r = receipt.trim().as_bytes();
    let p = RECEIPTS_PREFIX.as_bytes();
    if r.len() >= p.len() && r[..p.len()].eq_ignore_ascii_case(p) {
        return true;
    }
    // Digits only, so a count too large for an integer still counts.
    count.map(str::trim).is_some_and(|c| {
        let n = c.trim_start_matches('0');
        !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()) && !n.is_empty() && n != "1"
    })
}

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

/// The files of a delivery folder, by name (UTF-8 text, as
/// `orders.rs` `deliver` writes them).
fn manifest_files(dir: &Path) -> std::io::Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        if !e.file_type()?.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let text = std::fs::read_to_string(e.path())?;
        out.push((name, text));
    }
    out.sort();
    Ok(out)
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

/// Counts an order-flow run waiting for the lock, until dropped.
struct Waiting<'a>(&'a AtomicUsize);

impl<'a> Waiting<'a> {
    fn new(n: &'a AtomicUsize) -> Waiting<'a> {
        n.fetch_add(1, Ordering::SeqCst);
        Waiting(n)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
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
pub(crate) mod tests {
    use super::*;

    #[test]
    fn several_orders_by_prefix_or_count() {
        assert!(several_orders("eravon-receipts:abc", None));
        assert!(several_orders("  ERAVON-RECEIPTS:abc\n", None));
        assert!(several_orders("eravon-receipts:", Some("1")));
        assert!(several_orders("eravon-receipt:abc", Some("3")));
        assert!(several_orders("eravon-receipt:abc", Some(" 10 ")));
        assert!(several_orders("eravon-receipt:abc", Some("02")));
        assert!(several_orders("x", Some("99999999999999999999999999")));
        for c in [
            None,
            Some("1"),
            Some("01"),
            Some("0"),
            Some(""),
            Some("-3"),
            Some("+3"),
            Some("3x"),
            Some("two"),
        ] {
            assert!(!several_orders("eravon-receipt:abc", c), "{c:?}");
        }
        assert!(!several_orders("eravon-receipt:eravon-receipts:", None));
        assert!(!several_orders("eravon-receipts", None));
    }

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
            helper_socket: None,
        }
    }

    /// `opens` is no sign of an opening; `deployed` is, and without a state
    /// anything sent (crates/eravon-watch/src/order.rs `State::word`).
    #[test]
    fn opened_reads_the_state_not_opens() {
        let p = |state: &str, sent: Option<&str>| Pasted {
            id: "o".into(),
            instance: "0x1".into(),
            case_id: String::new(),
            buyer_key: String::new(),
            open_by: 0,
            opens: true,
            state: state.into(),
            sent: sent.map(String::from),
        };
        for s in [
            "awaiting",
            "short",
            "ready",
            "pending-consent",
            "price-stale",
            "deposit-short",
            "blocked",
            "await-prev",
            "expired",
            "revoked",
            "cancelled",
        ] {
            assert!(!p(s, None).opened(), "{s}");
        }
        assert!(!p("expired", Some("0xe")).opened(), "a send-back");
        assert!(p("deployed", None).opened());
        assert!(p("deployed", Some("0xd")).opened());
        assert!(p("", Some("0xd")).opened() && !p("", None).opened());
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

    /// Whether the writer lock at `path` is free, or is within 2 seconds.
    /// Another test thread that starts a program forks a child, which
    /// shares every open file, the held lock too, until it execs: for that
    /// moment a released lock still reads as taken. One that was not
    /// released stays taken and answers `false`.
    async fn freed(path: &Path) -> bool {
        let until = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            if sulam_core::writer_lock::try_take(path, None)
                .unwrap()
                .is_some()
            {
                return true;
            }
            if tokio::time::Instant::now() >= until {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// E6 of the pre-mainnet security review: each run takes the data
    /// root's writer lock, waits while the installer holds it, and gives up
    /// after the wait as "try again later" (like `E_STORE_LOCKED`).
    #[tokio::test]
    async fn a_run_waits_for_the_writer_lock_then_runs() {
        use sulam_core::writer_lock;
        let dir = crate::pki::tests::temp_dir("writer-wait");
        let cfg = echo_cfg(&dir, None);
        let lock = writer_lock::path_for(&cfg.data);
        let e = Eravon::with_credentials(cfg, &dir, Arc::new(Clock::default()), None)
            .unwrap()
            .with_writer_wait(Duration::from_secs(10));
        // The installer holds it, in another thread, for a while.
        let held = writer_lock::try_take(&lock, None).unwrap().unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            drop(held);
        });
        let started = std::time::Instant::now();
        let v = e.run("seller-order-list", &[]).await.unwrap();
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert!(
            v["args"]
                .as_str()
                .unwrap()
                .starts_with("seller-order-list --data "),
            "{v}"
        );
        release.join().unwrap();
        // Released after the run: the installer can take it.
        assert!(freed(&lock).await);
    }

    #[tokio::test]
    async fn a_run_gives_up_when_the_writer_lock_stays_held() {
        use sulam_core::writer_lock;
        let dir = crate::pki::tests::temp_dir("writer-busy");
        let cfg = echo_cfg(&dir, None);
        let lock = writer_lock::path_for(&cfg.data);
        let e = Eravon::with_credentials(cfg, &dir, Arc::new(Clock::default()), None)
            .unwrap()
            .with_writer_wait(Duration::from_millis(300));
        let held = writer_lock::try_take(&lock, None).unwrap().unwrap();
        let err = e.run("seller-order-list", &[]).await.unwrap_err();
        assert_eq!(err, EravonError::Busy);
        assert!(err.unanswered() && !err.partial());
        assert_eq!(err.code(), WRITER_BUSY);
        // `contract` names no data root and takes no lock.
        e.contract().await.unwrap();
        // Stopping while waiting: no run, at once.
        let e = Arc::new(e.with_writer_wait(Duration::from_secs(30)));
        let waiting = tokio::spawn({
            let e = e.clone();
            async move { e.run("seller-order-list", &[]).await }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        e.stop();
        let r = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("stops waiting")
            .unwrap();
        assert_eq!(r.unwrap_err(), EravonError::Stopping);
        drop(held);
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
    fn overdue_states_read_as_the_state_they_come_from() {
        assert_eq!(known_state("acceptOverdue"), ("awaitAccept", true));
        assert_eq!(known_state("deliveryOverdue"), ("awaitDelivery", true));
        assert_eq!(known_state("confirmPassed"), ("awaitConfirm", true));
        assert_eq!(known_state("judgeOverdue"), ("disputed", true));
        for w in ["awaitDelivery", "awaitConfirm", "disputed", "completed", ""] {
            assert_eq!(known_state(w), (w, false));
        }
        let row = order_row(&serde_json::json!({"record": "o1", "state": "deliveryOverdue"}));
        assert_eq!((row.state.as_str(), row.overdue), ("awaitDelivery", true));
        let row = order_row(&serde_json::json!({"record": "o1", "state": "awaitDelivery"}));
        assert_eq!((row.state.as_str(), row.overdue), ("awaitDelivery", false));
    }

    #[test]
    fn a_refused_send_keeps_the_nodes_words_on_one_short_line() {
        let refused = |reason: &str, down: Option<&str>, detail: &str| EravonError::Refused {
            exit: 1,
            reason: reason.into(),
            down_token: down.map(String::from),
            tx_hash: None,
            detail: said(detail),
            members: Members::default(),
        };
        let e = refused(
            SEND_REFUSED,
            None,
            "0xab \u{4ea4}\u{7ed9}: https://n1: insufficient funds\n; https://n2: fee too low",
        );
        assert_eq!(
            e.code(),
            "E_SEND_REFUSED: 0xab \u{4ea4}\u{7ed9}: https://n1: insufficient funds ; https://n2: fee too low"
        );
        // Other refusals keep their bare name, as before.
        assert_eq!(refused("E_UNREACHABLE", None, "x").code(), "E_UNREACHABLE");
        assert_eq!(
            refused("E_V_DOWN", Some("E_DELIVER_LATE"), "late").code(),
            "E_V_DOWN/E_DELIVER_LATE"
        );
        assert_eq!(refused(SEND_REFUSED, None, "").code(), SEND_REFUSED);
        // A URL's path can hold an access token.
        assert_eq!(
            refused(SEND_REFUSED, None, "https://n1/TOKEN: no").code(),
            "E_SEND_REFUSED: https://n1: no"
        );
        let long = said(&"\u{5b57}".repeat(500));
        assert!(long.len() <= SAID_MAX + 3, "{}", long.len());
        assert!(long.ends_with('\u{2026}'));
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
}
