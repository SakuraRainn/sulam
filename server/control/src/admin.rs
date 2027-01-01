//! The local admin socket: `sulam-control node …`, the screening queue and
//! order list for the operator. A Unix socket (0600, in a 0700 folder), one
//! JSON request a line, one JSON answer a line. Only the `sulam` user and
//! root reach it.
//!
//! G1: no answer holds a buyer's address; the operator looks an order up
//! in Eravon by its order address when a decision needs more.

use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixListener;

use crate::app::App;
use crate::orders::{self, FlowError};
use crate::page::Lang;
use crate::report;
use crate::store::{Data, OrderStatus, clean_region};

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Cmd {
    NodeAdd {
        #[serde(default)]
        name: String,
        #[serde(default)]
        trial: bool,
        #[serde(default)]
        region: Option<String>,
    },
    /// Changes a node's trial mark or region (docs/design/control.md#trial-nodes).
    /// An empty `region` clears it.
    NodeSet {
        node_id: String,
        #[serde(default)]
        trial: Option<bool>,
        #[serde(default)]
        region: Option<String>,
    },
    NodeTokens,
    NodeRevokeToken {
        handle: String,
    },
    NodeRemove {
        node_id: String,
    },
    NodeList,
    Queue,
    Decide {
        order: String,
        approve: bool,
        #[serde(default)]
        plan: Option<String>,
    },
    Orders,
    Suspend {
        order: String,
        on: bool,
    },
    Tick,
    /// The counts of a quarter's transparency report (`report.rs`).
    ReportShow {
        #[serde(default)]
        quarter: Option<String>,
    },
    /// Enters one count: `n`, or one more without it.
    ReportEnter {
        what: String,
        #[serde(default)]
        n: Option<u64>,
        #[serde(default)]
        quarter: Option<String>,
    },
    ReportDraft {
        #[serde(default)]
        quarter: Option<String>,
        #[serde(default)]
        lang: Option<String>,
    },
    /// Shows the sending switch; with `on`, sets it and keeps it in the
    /// state, so it survives a restart. The installer turns it on after
    /// its self-check.
    Send {
        #[serde(default)]
        on: Option<bool>,
    },
}

pub async fn run(app: &App, cmd: Cmd) -> Value {
    let now = app.now();
    match cmd {
        Cmd::NodeAdd {
            name,
            trial,
            region,
        } => {
            let region = match region.as_deref().map(clean_region).transpose() {
                Ok(r) => r.flatten(),
                Err(e) => return json!({"ok": false, "error": e}),
            };
            match crate::mgmt::issue_marked_token(app, &name, trial, region).await {
                Ok(t) => json!({"ok": true, "token": t}),
                Err(e) => json!({"ok": false, "error": e}),
            }
        }
        Cmd::NodeSet {
            node_id,
            trial,
            region,
        } => {
            let region = match region.as_deref().map(clean_region).transpose() {
                Ok(r) => r,
                Err(e) => return json!({"ok": false, "error": e}),
            };
            if trial.is_none() && region.is_none() {
                return json!({"ok": false, "error": "nothing_to_set"});
            }
            match app
                .write(|d| d.set_node_marks(&node_id, trial, region))
                .await
            {
                Ok(true) => {
                    crate::log::line("node marks changed");
                    json!({"ok": true})
                }
                Ok(false) => json!({"ok": false, "error": "no_such_node"}),
                Err(e) => json!({"ok": false, "error": e}),
            }
        }
        Cmd::NodeTokens => {
            let list = app
                .read(|d| {
                    d.open_tokens(now)
                        .into_iter()
                        .map(|t| json!({"handle": t.handle(), "name": t.name, "expires_at": t.expires_at}))
                        .collect::<Vec<_>>()
                })
                .await;
            json!({"ok": true, "tokens": list})
        }
        Cmd::NodeRevokeToken { handle } => match app.write(|d| d.revoke_token(&handle)).await {
            Ok(hit) => json!({"ok": hit}),
            Err(e) => json!({"ok": false, "error": e}),
        },
        Cmd::NodeRemove { node_id } => match crate::mgmt::remove_node(app, &node_id).await {
            Ok(hit) => json!({"ok": hit}),
            Err(e) => json!({"ok": false, "error": e}),
        },
        Cmd::NodeList => {
            let (list, trial) = app.read(|d| (nodes(d, now), trial_status(d, now))).await;
            json!({"ok": true, "nodes": list, "trial_nodes": trial})
        }
        Cmd::Queue => {
            let list = app
                .read(|d| {
                    d.orders
                        .values()
                        .filter(|o| o.status == OrderStatus::Flagged || o.note.needs_operator())
                        .map(order_row)
                        .collect::<Vec<_>>()
                })
                .await;
            json!({
                "ok": true,
                "send": app.eravon.sends(),
                "sanctions_list": crate::sanctions::status(&app.cfg, now),
                "payout": crate::payout::status(&app.cfg, now),
                "payout_address": app.payout_check.status(),
                "auto_open": app.open_check.status(),
                "auto_relist": app.open_check.relist_status(),
                "judges": app.judge_check.status(&app.cfg),
                "log_services": app.eravon.log_services.status(now),
                "deposits": app.deposit_check.status(&app.cfg),
                "offers_expiring": app.cfg.offers_expiring(now),
                "orders": list,
                "trial_nodes": app.read(|d| trial_status(d, now)).await,
            })
        }
        Cmd::Decide {
            order,
            approve,
            plan,
        } => match orders::decide(app, &order, approve, plan.as_deref()).await {
            Ok(()) => json!({"ok": true}),
            Err(e) => flow_err(e),
        },
        Cmd::Orders => {
            let list = app
                .read(|d| d.orders.values().map(order_row).collect::<Vec<_>>())
                .await;
            json!({"ok": true, "send": app.eravon.sends(), "orders": list})
        }
        Cmd::Suspend { order, on } => {
            let r = app
                .write(|d| {
                    let c = d.orders.get(&order).and_then(|o| o.credential_id.clone());
                    c.map(|c| {
                        // Asked again, nothing changes and nothing is counted.
                        if d.set_suspended(&c, on) {
                            report::count_suspension(d, on, now);
                        }
                    })
                })
                .await;
            match r {
                Ok(Some(_)) => json!({"ok": true}),
                Ok(None) => json!({"ok": false, "error": "no_credential"}),
                Err(e) => json!({"ok": false, "error": e}),
            }
        }
        Cmd::Tick if app.stopping() => json!({"ok": false, "error": crate::eravon::STOPPING}),
        Cmd::Tick => {
            orders::tick_all(app).await;
            json!({"ok": true})
        }
        Cmd::ReportShow { quarter } => app.read(|d| report::show(d, quarter.as_deref(), now)).await,
        Cmd::ReportEnter { what, n, quarter } => {
            match app
                .write(|d| report::enter(d, &what, n, quarter.as_deref(), now))
                .await
            {
                Ok(v) => v,
                Err(e) => json!({"ok": false, "error": e}),
            }
        }
        Cmd::ReportDraft { quarter, lang } => {
            let lang = match lang.as_deref() {
                None => Lang::En,
                Some(l) => match Lang::from_code(l) {
                    Some(l) => l,
                    None => return json!({"ok": false, "error": "bad_lang"}),
                },
            };
            let service = crate::web::site_name(app).to_string();
            app.read(|d| report::draft(d, &service, lang, quarter.as_deref(), now))
                .await
        }
        Cmd::Send { on: None } => json!({"ok": true, "send": app.eravon.sends()}),
        Cmd::Send { on: Some(on) } => match app.write(|d| d.send = Some(on)).await {
            Ok(()) => {
                app.eravon.set_send(on);
                crate::log::line(if on {
                    "sending turned on"
                } else {
                    "sending turned off"
                });
                json!({"ok": true, "send": on})
            }
            Err(e) => json!({"ok": false, "error": e, "send": app.eravon.sends()}),
        },
    }
}

fn flow_err(e: FlowError) -> Value {
    let code = match e {
        FlowError::BadRequest(c) | FlowError::Conflict(c) | FlowError::Busy(c) => c.to_string(),
        FlowError::NotFound => "not_found".into(),
        FlowError::Unavailable(c) => c,
    };
    json!({"ok": false, "error": code})
}

fn order_row(o: &crate::store::OrderRec) -> Value {
    let mut v = order_json(o);
    // A flagged order found on chain without a receipt: its refund address
    // was never known, so screening could not check it (Finding 5).
    if o.status == OrderStatus::Flagged && o.buyer_payout.is_none() {
        v["payout_address"] = json!("not_known");
    }
    // Screened again on later passes until the payers can be read.
    if o.status == OrderStatus::Flagged && o.flag.as_deref() == Some(crate::screening::PAYER_UNREAD)
    {
        v["rescreen"] = json!(true);
    }
    v
}

fn order_json(o: &crate::store::OrderRec) -> Value {
    json!({
        "id": o.id, "order": o.instance, "status": o.status.word(), "plan": o.plan_id,
        "flag": o.flag, "eravon_state": o.eravon_state, "note": o.note,
        "open_tx": o.open_tx, "claim_tx": o.claim_tx, "refund_tx": o.refund_tx, "confirm_tx": o.confirm_tx,
        "dispute_tx": o.dispute_tx,
    })
}

fn nodes(d: &Data, now: i64) -> Vec<Value> {
    d.nodes
        .values()
        .map(|n| {
            json!({
                "node_id": n.node_id, "name": n.name, "removed": n.removed,
                "up": Data::node_up(n, now), "version": n.version,
                "last_report_at": n.last_report_at, "applied_rev": n.applied_rev, "rev": d.rev,
                "cert_expires_at": n.cert_expires_at, "refused_totals": n.refused_totals,
                "health": n.health, "trial": n.trial, "region": n.region,
                "over_rate_reports": n.over_rate_reports, "refused_host": n.refused_host,
                "shares_shop_address": n.shares_shop_address,
                "traffic_far_above_others": d.traffic_far_above_others(&n.node_id),
            })
        })
        .collect()
}

/// The trial nodes for the console: how many are marked and up, and a
/// warning when some are marked and none is up, so subscriptions in the
/// refund window list no node (docs/design/control.md#trial-nodes).
fn trial_status(d: &Data, now: i64) -> Value {
    let marked = d.active_nodes().filter(|n| n.trial).count();
    let up = d.serving_nodes(now).iter().filter(|n| n.trial).count();
    let mut v = json!({"marked": marked, "up": up});
    if d.trial_nodes_down(now) {
        v["warning"] = json!(TRIAL_NODES_DOWN);
    }
    v
}

/// The console's warning when no trial node is up.
pub const TRIAL_NODES_DOWN: &str =
    "no trial node is up: subscriptions in the refund window list no node until one is back";

/// Serves the admin socket until the server stops; then takes no new
/// connection and removes the socket. Commands already read go on.
pub async fn serve(app: Arc<App>, path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        crate::util::private_dir(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    }
    let _ = std::fs::remove_file(path);
    let listener =
        UnixListener::bind(path).map_err(|e| format!("cannot bind {}: {e}", path.display()))?;
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("cannot set mode of {}: {e}", path.display()))?;
    }
    let mut stop = app.stop_watch();
    loop {
        let accepted = tokio::select! {
            a = listener.accept() => a,
            _ = stop.wait_for(|s| *s) => break,
        };
        let Ok((stream, _)) = accepted else {
            continue;
        };
        let app = app.clone();
        tokio::spawn(async move {
            let (r, mut w) = stream.into_split();
            let mut line = String::new();
            let mut reader = BufReader::new(r.take_limit());
            if reader.read_line(&mut line).await.is_err() {
                return;
            }
            let answer = match serde_json::from_str::<Cmd>(line.trim()) {
                Ok(cmd) => run(&app, cmd).await,
                Err(_) => json!({"ok": false, "error": "bad_command"}),
            };
            let mut out = serde_json::to_vec(&answer).unwrap_or_default();
            out.push(b'\n');
            let _ = w.write_all(&out).await;
        });
    }
    drop(listener);
    let _ = std::fs::remove_file(path);
    Ok(())
}

trait TakeLimit: Sized {
    fn take_limit(self) -> tokio::io::Take<Self>;
}

impl<R: tokio::io::AsyncRead> TakeLimit for R {
    fn take_limit(self) -> tokio::io::Take<Self> {
        tokio::io::AsyncReadExt::take(self, 64 * 1024)
    }
}

/// Client side, for the `sulam-control` subcommands.
pub fn call(path: &Path, cmd: &Value) -> Result<Value, String> {
    use std::io::{BufRead as _, Write as _};
    let mut s = std::os::unix::net::UnixStream::connect(path).map_err(|e| {
        format!(
            "cannot reach the control server at {} ({e}); is sulam-control serve running?",
            path.display()
        )
    })?;
    let mut line = serde_json::to_vec(cmd).map_err(|e| e.to_string())?;
    line.push(b'\n');
    s.write_all(&line).map_err(|e| e.to_string())?;
    let mut out = String::new();
    // Root may be the one asking: an answer is read up to 16 MiB.
    std::io::BufReader::new(std::io::Read::take(s, 16 * 1024 * 1024))
        .read_line(&mut out)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&out).map_err(|e| format!("bad answer: {e}"))
}
