//! The order flow (docs/design/operations.md#what-runs-automatically,
//! docs/proposal/mechanisms.md#plans-delivery-and-refunds-g5):
//!
//! ```text
//! return page / pasted receipt / found on chain
//!   → AwaitingPayment ── funded (seller-watch: ready) ──→ screening
//!   → Flagged (waits for the operator) | Cleared
//!   → Flagged ── operator rejects ──→ Rejected: never opened, only read
//!   → Rejected ── seller-watch: expired, revoked or cancelled ──→ Ended
//!   → Cleared ── seller-watch --send (opens the case) ──→ Opened: credential at 10%
//!   → AwaitingPayment/Cleared ── offer revoked, never opened:
//!                  seller-watch --send refunds what is in it ──→ Ended
//!   → Opened ── judge accepted (awaitDelivery): seller-claim ──→ Delivered
//!   → Opened ── delivery window ended undelivered (T1) ──→ DeliveryLapsed:
//!                  credential revoked; seller-advance refunds the buyer ──→ Refunded
//!   → Opened ── the judge never accepted (acceptOverdue) ──→ DeliveryLapsed
//!                  (note judge_not_accepted): credential revoked;
//!                  seller-refund refunds the buyer in full ──→ Refunded
//!   → Delivered ── confirmation window ended: seller-advance releases to the split;
//!                  the chain shows `completed` ──→ Unlocked: full plan
//!   → Delivered ── Keep and unlock (seller-confirm-bysig landed) ──→ Unlocked
//!   → Delivered/Opened ── buyer asks within 3 days ──→ RefundRequested
//!                  (credential revoked at once) ── seller-refund ──→ Refunded
//!   → RefundRequested ── ruled/settled first: seller's share 0 ──→ Refunded;
//!                  any other share, or `completed`: left to the operator
//!   → Delivered/Opened ── dispute ruled or settled, case closed: seller's
//!                  share of the price (10000 − stage() buyerBps) 0 ──→ Refunded;
//!                  whole ──→ Unlocked: full plan;
//!                  between ──→ Unlocked: cap at that share of the plan
//!   → every "──→ Refunded" above: only once the chain reads the refund and
//!                  the order contract owes the buyer nothing; else
//!                  RefundOwed (credential revoked), read again ──→ Refunded
//!   → any live order ── credential expiry ──→ Expired (wallet link deleted)
//! ```
//!
//! Every step reads Eravon's state first and is safe to run again: a step
//! that failed or crashed half way is simply tried at the next pass.

use crate::app::App;
use crate::config::REFUND_WINDOW_SECS;
use crate::eravon::{EravonError, OrderRow, ReceiptPeek, STOPPING, Watched};
use crate::note::Note;
use crate::screening;
use crate::store::{CheckoutRec, OrderRec, OrderStatus, share_cap};
use crate::util;

/// Orders waiting for payment read in one pass of the watcher.
pub const AWAITING_PER_PASS: usize = 20;

/// The error code of a return or receipt with several orders.
pub const SEVERAL_ORDERS: &str = "several_orders";

/// The delivery manifest, in the order's delivery folder, when Eravon could
/// not keep it (`Sent::unkept`).
const MANIFEST_FILE: &str = "eravon-manifest.json";

/// How long the dashboard link of an ended order (refunded, rejected…) still shows its outcome.
const ENDED_CHECKOUT_SECS: i64 = 7 * 86_400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowError {
    BadRequest(&'static str),
    NotFound,
    Conflict(&'static str),
    /// Too many requests of this kind now; try again later (HTTP 429).
    Busy(&'static str),
    /// Eravon or the disk could not answer; try again.
    Unavailable(String),
}

/// The server is stopping: the request starts no Eravon work; try again.
fn stopping() -> FlowError {
    FlowError::Unavailable(STOPPING.into())
}

impl From<EravonError> for FlowError {
    fn from(e: EravonError) -> Self {
        FlowError::Unavailable(e.code())
    }
}

impl From<String> for FlowError {
    fn from(e: String) -> Self {
        FlowError::Unavailable(e)
    }
}

/// A receipt came back (return page) or was pasted. Checks it with
/// `seller-receipt-paste`, compares the order address that came back, and
/// runs the flow at once. A return can be forged; only these checks and the
/// chain count (manual §5.13). `checkout`: the checkout secret it came
/// back to.
pub async fn accept_receipt(
    app: &App,
    checkout: Option<&str>,
    receipt_text: &str,
    chain: Option<&str>,
    order_addr: Option<&str>,
) -> Result<String, FlowError> {
    // Several orders in one payment bind none, before anything else: no
    // Eravon call, no paste slot, nothing stored
    // (docs/design/checkout.md#several-orders-in-one-payment). The return
    // page checks `eravon_count` itself first.
    if crate::eravon::several_orders(receipt_text, None) {
        return Err(FlowError::BadRequest(SEVERAL_ORDERS));
    }
    if let Some(c) = chain
        && c != app.cfg.chain_id.to_string()
    {
        return Err(FlowError::BadRequest("wrong_chain"));
    }
    let peek = ReceiptPeek::parse(receipt_text).map_err(FlowError::BadRequest)?;
    let now = app.now();
    let bound = match checkout {
        Some(c) => Some(checkout_for_receipt(app, c, now).await?),
        None => None,
    };
    let checkout_hash = bound.as_ref().map(|b| b.0.clone());
    let checkout_hash = checkout_hash.as_deref();
    if app.stopping() {
        return Err(stopping());
    }
    // Finding 11: never while Eravon would open a paid order on the paste,
    // before screening (opening.rs).
    if app.open_check.blocks(&peek.terms_hash) {
        return Err(FlowError::Unavailable("auto_open_on".into()));
    }
    // E2: no new order while revenue would not go to the split (paycheck.rs).
    if app.payout_check.blocks() {
        return Err(FlowError::Unavailable(crate::paycheck::REFUSED.into()));
    }
    // Finding 2 of the 2026-12-18 review: limits first (paste.rs); the
    // paste gives way to the order flow and holds no order-flow lock.
    let known_terms = app.cfg.plan_by_terms(&peek.terms_hash).is_some();
    let ticket = app
        .pastes
        .admit(checkout_hash, known_terms, now)
        .map_err(|_| FlowError::Busy("busy"))?;
    let pasted = match app.eravon.receipt_paste(&peek).await {
        Ok(p) => p,
        Err(EravonError::Refused { exit: 1, .. }) => {
            return Err(FlowError::BadRequest("receipt_refused"));
        }
        Err(EravonError::Stopping) => return Err(stopping()),
        Err(e) => return Err(e.into()),
    };
    drop(ticket);
    // Not `opens`: that only says the vault was open (opening.rs). The
    // alarm is for an order open after the paste that this server never
    // cleared: Eravon opened it before screening.
    if pasted.opened() {
        let cleared = app
            .read(|d| d.orders.get(&pasted.id).is_some_and(cleared_here))
            .await;
        if !cleared && app.open_check.opened_on_paste(&peek.terms_hash) {
            crate::log::line(crate::opening::WARNING_OPENED);
        }
    }
    // Only to record it: a step of the watcher for this order (one found
    // in Eravon's list meanwhile) does not run halfway across the write.
    let Some(_flow) = app.flow_step().await else {
        return Err(stopping());
    };
    if let Some(a) = order_addr
        && !a.eq_ignore_ascii_case(&pasted.instance)
    {
        return Err(FlowError::BadRequest("order_mismatch"));
    }
    let plan_id = app
        .cfg
        .plan_by_terms(&peek.terms_hash)
        .map(|p| p.id.clone());
    let id = pasted.id.clone();
    let chain_id = app.cfg.chain_id;
    let checkout = checkout_hash.map(String::from);
    let new_rec = bound.and_then(|(h, rec)| rec.map(|(plan, made)| (h, plan, made)));
    app.write(|d| {
        if let Some(h) = &checkout
            && let Some(c) = d.checkouts.get(h)
            && c.order_id.as_ref().is_some_and(|o| o != &id)
        {
            return Err(FlowError::Conflict("checkout_has_another_order"));
        }
        // An order belongs to one checkout. A receipt is public once the case
        // opens on chain, so a second checkout pasting it must not reach the
        // order (its link, Refund). The same checkout again is a reload.
        if let Some(h) = &checkout
            && d.orders
                .get(&id)
                .and_then(|o| o.checkout.as_ref())
                .is_some_and(|other| other != h)
        {
            return Err(FlowError::Conflict("order_has_another_checkout"));
        }
        let o = d.orders.entry(id.clone()).or_insert_with(|| OrderRec {
            id: id.clone(),
            instance: pasted.instance.to_ascii_lowercase(),
            case_id: pasted.case_id.clone(),
            chain_id,
            plan_id: plan_id.clone(),
            status: OrderStatus::AwaitingPayment,
            buyer_key: Some(if pasted.buyer_key.is_empty() {
                peek.buyer_key.clone()
            } else {
                pasted.buyer_key.to_ascii_lowercase()
            }),
            buyer_payout: Some(peek.buyer_payout.clone()),
            flag: None,
            credential_id: None,
            delivered_at: None,
            open_tx: None,
            claim_tx: None,
            refund_tx: None,
            refund_at: None,
            confirm_tx: None,
            dispute_tx: None,
            checkout: None,
            eravon_state: String::new(),
            note: Note::None,
            created_at: now,
            updated_at: now,
        });
        if o.plan_id.is_none() {
            o.plan_id = plan_id.clone();
        }
        if o.case_id.is_empty() {
            o.case_id = pasted.case_id.clone();
        }
        // Found in Eravon's list before the receipt reached here: the
        // receipt's addresses are screened as for any other order.
        if o.status == OrderStatus::AwaitingPayment {
            if o.buyer_payout.is_none() {
                o.buyer_payout = Some(peek.buyer_payout.clone());
            }
            if o.buyer_key.is_none() {
                o.buyer_key = Some(peek.buyer_key.clone());
            }
            if o.note == Note::FoundWithoutReceipt {
                o.note = Note::None;
            }
        }
        if let Some((h, plan, made)) = &new_rec {
            // Stored only now that an order binds it (checkout.rs).
            d.checkouts.entry(h.clone()).or_insert_with(|| CheckoutRec {
                plan_id: plan.clone(),
                created_at: *made,
                order_id: None,
            });
        }
        if let Some(h) = &checkout {
            o.checkout = Some(h.clone());
            if let Some(c) = d.checkouts.get_mut(h) {
                c.order_id = Some(id.clone());
            }
        }
        Ok(())
    })
    .await??;
    drop(_flow);
    tick_order(app, &id).await;
    Ok(id)
}

/// This server screened and cleared the order (and so may have opened it).
fn cleared_here(o: &OrderRec) -> bool {
    o.open_tx.is_some()
        || matches!(
            o.status,
            OrderStatus::Cleared
                | OrderStatus::Opened
                | OrderStatus::DeliveryLapsed
                | OrderStatus::Delivered
                | OrderStatus::Unlocked
                | OrderStatus::RefundRequested
                | OrderStatus::RefundOwed
                | OrderStatus::Refunded
                | OrderStatus::Expired
        )
}

/// The checkout a receipt came back to: its hash, and for a checkout no
/// order is bound to yet and not stored (checkout.rs) its plan and the time
/// it was made, to store with the order. `NotFound` once its lifetime has
/// passed; `Busy` when too many bound checkouts wait for payment
/// (Finding 3 of the 2026-12-18 review).
async fn checkout_for_receipt(
    app: &App,
    secret: &str,
    now: i64,
) -> Result<(String, Option<(String, i64)>), FlowError> {
    let h = crate::checkout::hash_of(secret).ok_or(FlowError::BadRequest("bad_checkout"))?;
    let stored = app
        .read(|d| {
            d.checkouts.get(&h).map(|c| {
                (
                    c.order_id.is_some(),
                    now - c.created_at <= app.cfg.checkout_ttl_secs(&c.plan_id),
                    c.plan_id.clone(),
                )
            })
        })
        .await;
    let plan = match stored {
        // Bound already: a reload, or the same order again.
        Some((true, _, _)) => return Ok((h, None)),
        Some((false, true, ref plan)) => plan.clone(),
        Some((false, false, _)) => return Err(FlowError::NotFound),
        None => {
            crate::checkout::unbound(&app.cfg, &app.checkout_key, secret, now)
                .ok_or(FlowError::NotFound)?
                .0
        }
    };
    let (of_plan, all) = app.read(|d| d.unpaid_checkouts(&plan)).await;
    if of_plan >= crate::checkout::MAX_UNPAID_PER_PLAN || all >= crate::checkout::MAX_UNPAID {
        return Err(FlowError::Busy("busy"));
    }
    let rec = match &stored {
        Some(_) => None,
        None => crate::checkout::unbound(&app.cfg, &app.checkout_key, secret, now),
    };
    Ok((h, rec))
}

/// The order watcher: a pass every `watch_interval_secs` until the server
/// stops. A pass running then ends after its current step.
pub async fn watcher(app: &App) {
    let every = std::time::Duration::from_secs(app.cfg.watch_interval_secs.max(5));
    let mut stop = app.stop_watch();
    while !app.stopping() {
        tick_all(app).await;
        tokio::select! {
            _ = tokio::time::sleep(every) => {}
            _ = stop.wait_for(|s| *s) => {}
        }
    }
}

/// One pass of the order watcher. Once the server is stopping, no new step starts: the pass ends after
/// the step running.
pub async fn tick_all(app: &App) {
    if app.stopping() {
        return;
    }
    housekeeping(app).await;
    sweep_helper_deliveries(app).await;
    {
        let Some(_flow) = app.flow_step().await else {
            return;
        };
        match app.eravon.watch_scan().await {
            Ok(_) => {}
            Err(EravonError::Stopping) => return,
            Err(e) => crate::log::line(&format!("order watcher: scan: {}", e.code())),
        }
        match app.eravon.order_list().await {
            Ok(rows) => enrol_unknown(app, rows).await,
            Err(EravonError::Stopping) => return,
            Err(e) => crate::log::line(&format!("order watcher: list: {}", e.code())),
        }
    }
    // Orders that are paid or open first; then at most
    // AWAITING_PER_PASS orders still waiting for payment, those read
    // longest ago first, so unpaid orders (a paste needs no payment) cannot
    // stretch a pass and delay deliveries (Finding 2 of the 2026-12-18
    // review).
    let ids: Vec<String> = app
        .read(|d| {
            let live = d.orders.values().filter(|o| !o.status.terminal());
            let mut ids: Vec<String> = live
                .clone()
                .filter(|o| o.status != OrderStatus::AwaitingPayment)
                .map(|o| o.id.clone())
                .collect();
            let mut waiting: Vec<&OrderRec> = live
                .filter(|o| o.status == OrderStatus::AwaitingPayment)
                .collect();
            waiting.sort_by_key(|o| (o.updated_at, o.id.clone()));
            ids.extend(
                waiting
                    .into_iter()
                    .take(AWAITING_PER_PASS)
                    .map(|o| o.id.clone()),
            );
            ids
        })
        .await;
    for id in ids {
        if app.stopping() {
            return;
        }
        tick_order(app, &id).await;
    }
    expire(app).await;
    if !app.stopping() {
        crate::opening::check_if_due(app).await;
    }
    if !app.stopping() {
        crate::paycheck::check_if_due(app).await;
    }
    if !app.stopping() {
        crate::judges::check_if_due(app).await;
    }
    if !app.stopping() {
        crate::deposits::check_if_due(app).await;
    }
}

/// Orders Eravon knows that Sulam does not (a buyer who did not come back
/// but whose receipt reached the seat another way, or a case found on
/// chain). Their plan is not known from the list, so they wait for the
/// operator once paid.
async fn enrol_unknown(app: &App, rows: Vec<crate::eravon::OrderRow>) {
    let chain = app.cfg.chain_id;
    let now = app.now();
    let r = app
        .write(|d| {
            for r in rows {
                if r.record.is_empty()
                    || r.instance.is_empty()
                    || (r.chain_id != 0 && r.chain_id != chain)
                {
                    continue;
                }
                if d.orders.contains_key(&r.record) || d.order_by_instance(&r.instance).is_some() {
                    continue;
                }
                if matches!(
                    r.state.as_str(),
                    "completed"
                        | "ruled"
                        | "settled"
                        | "refunded"
                        | "lapsed"
                        | "expired"
                        | "cancelled"
                        | "revoked"
                ) {
                    continue;
                }
                d.orders.insert(
                    r.record.clone(),
                    OrderRec {
                        id: r.record.clone(),
                        instance: r.instance.to_ascii_lowercase(),
                        case_id: r.case_id.clone(),
                        chain_id: chain,
                        plan_id: None,
                        status: OrderStatus::AwaitingPayment,
                        buyer_key: (!r.buyer.is_empty()).then(|| r.buyer.to_ascii_lowercase()),
                        buyer_payout: None,
                        flag: None,
                        credential_id: None,
                        delivered_at: None,
                        open_tx: None,
                        claim_tx: None,
                        refund_tx: None,
                        refund_at: None,
                        confirm_tx: None,
                        dispute_tx: None,
                        checkout: None,
                        eravon_state: r.state.clone(),
                        note: Note::FoundWithoutReceipt,
                        created_at: now,
                        updated_at: now,
                    },
                );
            }
        })
        .await;
    if let Err(e) = r {
        crate::log::line(&format!("order watcher: {e}"));
    }
}

/// Runs the flow for one order until it stops moving (at most a few steps).
pub async fn tick_order(app: &App, id: &str) {
    for _ in 0..6 {
        let Some(_flow) = app.flow_step().await else {
            return;
        };
        let Some(before) = app.read(|d| d.orders.get(id).map(|o| o.status)).await else {
            return;
        };
        if let Err(e) = step(app, id).await {
            if e == stopping() {
                // Cut short by the stop, between two `eravon` runs; the
                // step runs again at the next start. Not an order problem.
                return;
            }
            let code = match &e {
                FlowError::Unavailable(c) => c.clone(),
                FlowError::BadRequest(c) | FlowError::Conflict(c) | FlowError::Busy(c) => {
                    (*c).to_string()
                }
                FlowError::NotFound => "not_found".into(),
            };
            let now = app.now();
            let _ = app
                .write(|d| {
                    if let Some(o) = d.orders.get_mut(id) {
                        o.note = Note::from(code.as_str());
                        o.updated_at = now;
                    }
                })
                .await;
            return;
        }
        let after = app.read(|d| d.orders.get(id).map(|o| o.status)).await;
        if after == Some(before) {
            return;
        }
    }
}

async fn order(app: &App, id: &str) -> Result<OrderRec, FlowError> {
    app.read(|d| d.orders.get(id).cloned())
        .await
        .ok_or(FlowError::NotFound)
}

/// Changes one order.
async fn update(app: &App, id: &str, f: impl FnOnce(&mut OrderRec)) -> Result<(), FlowError> {
    let now = app.now();
    app.write(|d| {
        if let Some(o) = d.orders.get_mut(id) {
            f(o);
            o.updated_at = now;
        }
    })
    .await?;
    Ok(())
}

async fn step(app: &App, id: &str) -> Result<(), FlowError> {
    let o = order(app, id).await?;
    match o.status {
        OrderStatus::AwaitingPayment => {
            let w = app.eravon.watch_order(id, false).await?;
            note_state(app, id, &w.state).await?;
            match w.state.as_str() {
                "ready" => screen(app, &o, None).await,
                // Opened already (by the buyer, or by an earlier run): screen
                // it all the same; a flagged one waits for the operator.
                "deployed" => {
                    let deploy = (!w.deploy_tx.is_empty()).then_some(w.deploy_tx);
                    screen(app, &o, deploy).await
                }
                "revoked" => revoked(app, id, w, false).await,
                "expired" | "cancelled" => end(app, id, OrderStatus::Ended, &w.state).await,
                _ => Ok(()),
            }
        }
        // Flagged only because the payers could not be read (no endpoint
        // answered): screened again on a later pass, at most every
        // [`RESCREEN_SECS`], until it clears or a real flag appears. Any
        // other flag waits for the operator.
        OrderStatus::Flagged
            if o.flag.as_deref() == Some(screening::PAYER_UNREAD)
                && app.now() - o.updated_at >= RESCREEN_SECS =>
        {
            screen(app, &o, None).await
        }
        OrderStatus::Flagged => Ok(()),
        // Never opened, so only read (no `--send`). Watched until the chain
        // shows it can no longer open: `expired` (its opening window
        // passed, whether or not the buyer took the money back yet),
        // `revoked`, or `cancelled` (the buyer's cancel); `State::word` in
        // ../eravon crates/eravon-watch/src/order.rs, read in
        // crates/eravon-watch/src/poll.rs `standing`.
        OrderStatus::Rejected => {
            let w = app.eravon.watch_order(id, false).await?;
            note_state(app, id, &w.state).await?;
            match w.state.as_str() {
                "expired" | "revoked" | "cancelled" => unopened_ended(app, id, &w).await,
                _ => Ok(()),
            }
        }
        OrderStatus::Cleared => {
            if !app.eravon.sends() {
                // Only read; the operator has not turned sending on.
                let w = app.eravon.watch_order(id, false).await?;
                note_state(app, id, &w.state).await?;
                if w.state == "deployed" {
                    return opened(app, id, Some(w.deploy_tx)).await;
                }
                if w.state == "revoked" {
                    return revoked(app, id, w, false).await;
                }
                return update(app, id, |o| o.note = Note::SendingOff).await;
            }
            let w = app.eravon.watch_order(id, true).await?;
            note_state(app, id, &w.state).await?;
            match w.state.as_str() {
                "deployed" => {
                    opened(app, id, (!w.deploy_tx.is_empty()).then_some(w.deploy_tx)).await
                }
                "revoked" => revoked(app, id, w, true).await,
                "expired" | "cancelled" => end(app, id, OrderStatus::Ended, &w.state).await,
                other => {
                    // `ready` says nothing of why it did not open; the
                    // refusal does.
                    let n = match w.refused {
                        Some(code) if other == "ready" => Note::from(code),
                        _ => Note::NotOpened(other.to_string()),
                    };
                    update(app, id, |o| o.note = n).await
                }
            }
        }
        OrderStatus::Opened => {
            let row = app.eravon.order_show(&o.instance).await?;
            note_state(app, id, &row.state).await?;
            let now = app.now();
            match row.state.as_str() {
                // T1: the delivery window ended with nothing delivered. The
                // credential goes at once; `advance` refunds the buyer.
                // Eravon 0.1.5 says so itself (`deliveryOverdue`), by the
                // chain's time; else this server's clock decides.
                "awaitDelivery" if row.overdue || (row.deadline > 0 && now > row.deadline) => {
                    lapse_delivery(app, id).await
                }
                "awaitDelivery" => deliver(app, &o).await,
                // The judge never accepted the case in its offer window
                // (`acceptOverdue`). Ended like T1: the credential goes at
                // once, and `seller-refund` returns the whole price
                // (DeliveryLapsed arm). Only Eravon's word, by the chain's
                // time, decides: unlike `advance`, a refund is not held back
                // by the contract's clock, so this server's clock must not
                // end a case the judge may still accept.
                "awaitAccept" if row.overdue => lapse_not_accepted(app, id).await,
                // Delivered already (a claim that landed before a crash).
                "awaitConfirm" | "confirmHanded" => delivered(app, &o, now, None).await,
                "completed" => completed(app, id, &row).await,
                // A claim that landed before a crash, then a dispute.
                "ruled" | "settled" => dispute_closed(app, id, &row).await,
                "refunded" => refund_landed(app, id, "refunded").await,
                "cancelled" | "expired" | "revoked" => {
                    end(app, id, OrderStatus::Refunded, &row.state).await
                }
                _ => Ok(()),
            }
        }
        OrderStatus::Delivered => {
            let row = app.eravon.order_show(&o.instance).await?;
            note_state(app, id, &row.state).await?;
            let now = app.now();
            match row.state.as_str() {
                // Released on chain (phase Released reads `completed`,
                // ../eravon crates/eravon-orders/src/status.rs `judge_noted`).
                "completed" => completed(app, id, &row).await,
                // The confirmation window ended: stamp the seat so the
                // payment is released to the split. The cap lifts only once
                // the chain shows the release (next read).
                // `confirmPassed` in Eravon 0.1.5, by the chain's time.
                "awaitConfirm" if row.overdue || (row.deadline > 0 && now > row.deadline) => {
                    advance(app, &o, &row, Note::ReleasePending).await
                }
                "refunded" => refund_landed(app, id, "refunded").await,
                "ruled" | "settled" => dispute_closed(app, id, &row).await,
                "disputed" | "lapsed" => {
                    let n = Note::OperatorCheck(row.state.clone());
                    update(app, id, |o| o.note = n).await
                }
                _ => Ok(()),
            }
        }
        OrderStatus::Unlocked => Ok(()),
        OrderStatus::DeliveryLapsed => {
            let row = app.eravon.order_show(&o.instance).await?;
            note_state(app, id, &row.state).await?;
            match row.state.as_str() {
                "refunded" => refund_landed(app, id, "refunded").await,
                "cancelled" | "expired" | "revoked" => {
                    end(app, id, OrderStatus::Refunded, &row.state).await
                }
                "awaitDelivery" => advance(app, &o, &row, Note::T1Pending).await,
                // The judge never accepted (or a new judge is being drawn).
                // `advance` would not always refund here: on a guild with
                // seats left it draws another judge and the case goes on
                // (../eravon base/eravon-standard/src/Eravon.sol `_due`,
                // `advance`). `refund` returns the whole price on every
                // judge track (`_refund`).
                "awaitAccept" | "awaitRedraw" => refund_not_accepted(app, &o).await,
                _ => Ok(()),
            }
        }
        OrderStatus::RefundRequested => {
            let row = app.eravon.order_show(&o.instance).await?;
            note_state(app, id, &row.state).await?;
            match row.state.as_str() {
                "refunded" => return refund_landed(app, id, "refunded").await,
                s if seller_can_refund(s) => {}
                // A ruling wins over a pending refund (docs/design/control.md#disputes).
                "ruled" | "settled" => return ruled_after_refund_request(app, id, &row).await,
                // The buyer confirmed in Eravon a moment before asking here:
                // the seller was paid and the credential is gone already.
                "completed" => {
                    let tx = row.event_tx("Confirmed");
                    return for_operator(app, id, Note::CompletedAfterRefund, |o| {
                        if o.confirm_tx.is_none() {
                            o.confirm_tx = tx;
                        }
                    })
                    .await;
                }
                // The contract refuses `refund` during a dispute; the ruling
                // decides. Wait for it without sending.
                "disputed" | "awaitRedraw" => {
                    let n = Note::RefundWaitsDispute(row.state.clone());
                    return update(app, id, |o| o.note = n).await;
                }
                other => {
                    let n = Note::OperatorCheck(other.to_string());
                    return update(app, id, |o| o.note = n).await;
                }
            }
            if !app.eravon.sends() {
                return update(app, id, |o| o.note = Note::SendingOff).await;
            }
            if refund_waits(app, &o).await? {
                return Ok(());
            }
            match app.eravon.refund(&o.instance).await {
                Ok(s) if s.sent => refund_went_out(app, id, s.tx_hash, s.mined).await,
                Ok(_) => update(app, id, |o| o.note = Note::RefundNotSent).await,
                Err(e) => Err(e.into()),
            }
        }
        // Refunded on chain, the money not yet seen leaving the order
        // contract: read again, spaced by REFUND_RETRY_SECS.
        OrderStatus::RefundOwed => {
            if o.refund_at
                .is_some_and(|t| app.now() - t < REFUND_RETRY_SECS)
            {
                return Ok(());
            }
            let why = if o.eravon_state.is_empty() {
                "refunded".to_string()
            } else {
                o.eravon_state.clone()
            };
            refund_landed(app, id, &why).await
        }
        OrderStatus::Refunded | OrderStatus::Expired | OrderStatus::Ended => Ok(()),
    }
}

/// Spacing of refund retries: a refund sent but not on chain after this
/// long is sent again; a refund owed in the order contract is read again
/// after this long.
pub const REFUND_RETRY_SECS: i64 = 600;

/// Whether a refund sent earlier should still be given time. Past
/// [`REFUND_RETRY_SECS`] it is stuck (E4 of the 2026-12-18 review): noted
/// for the operator, logged once, and sent again by the caller.
async fn refund_waits(app: &App, o: &OrderRec) -> Result<bool, FlowError> {
    let Some(at) = o.refund_at else {
        return Ok(false);
    };
    if app.now() - at < REFUND_RETRY_SECS {
        return Ok(true);
    }
    if o.note != Note::RefundStuck {
        crate::log::line("a refund sent earlier is not on chain yet; sending it again");
    }
    update(app, &o.id, |o| o.note = Note::RefundStuck).await?;
    Ok(false)
}

/// A refund send went out. The order does not end here: it ends once the
/// chain shows the refund and the money left the order contract
/// ([`refund_landed`]), read now if the send was mined, else on a later pass.
async fn refund_went_out(
    app: &App,
    id: &str,
    tx: Option<String>,
    mined: bool,
) -> Result<(), FlowError> {
    let now = app.now();
    update(app, id, |o| {
        if tx.is_some() {
            o.refund_tx = tx;
        }
        o.refund_at = Some(now);
        if o.note != Note::RefundStuck {
            o.note = Note::RefundSent;
        }
    })
    .await?;
    if mined {
        note_state(app, id, "refunded").await?;
        return refund_landed(app, id, "refunded").await;
    }
    Ok(())
}

/// The chain shows the case refunded the buyer (`why`: the state it read).
/// The credential goes at once. The order ends as `Refunded` only once
/// nothing is owed to the buyer in the order contract (crate::refunds);
/// else it waits as `RefundOwed` and is read again.
async fn refund_landed(app: &App, id: &str, why: &str) -> Result<(), FlowError> {
    let o = order(app, id).await?;
    match crate::refunds::owed_to_buyer(&app.cfg, &o.instance, &o.case_id).await {
        Ok(0) => {
            if o.status == OrderStatus::RefundOwed {
                crate::log::line("refund owed in the order contract has left it");
            }
            end(app, id, OrderStatus::Refunded, why).await
        }
        read => {
            let note = match &read {
                Ok(_) => Note::RefundOwed,
                Err(_) => Note::RefundUnread,
            };
            if o.status != OrderStatus::RefundOwed || o.note != note {
                crate::log::line(&match &read {
                    Ok(_) => "refunded on chain, but the push to the buyer failed; the money waits in the order contract".to_string(),
                    Err(why) => format!("refunded on chain; what the order contract still owes the buyer was not read ({why})"),
                });
            }
            let now = app.now();
            app.write(|d| {
                let cred = d.orders.get(id).and_then(|o| o.credential_id.clone());
                if let Some(c) = cred {
                    d.revoke_credential(&c, now);
                }
                if let Some(o) = d.orders.get_mut(id) {
                    o.status = OrderStatus::RefundOwed;
                    o.note = note;
                    o.refund_at = Some(now);
                    o.buyer_key = None;
                    o.buyer_payout = None;
                    o.updated_at = now;
                }
            })
            .await?;
            forget_delivery(app, id).await;
            Ok(())
        }
    }
}

/// Chain states in which `seller-refund` can succeed: the case is open and
/// no dispute runs (../eravon base/eravon-standard/src/Eravon.sol `_refund`:
/// `WrongPhase` once closed, and while disputed in the ruling window).
fn seller_can_refund(state: &str) -> bool {
    matches!(
        state,
        "awaitAccept" | "awaitDelivery" | "awaitConfirm" | "confirmHanded"
    )
}

/// A refund was asked for (credential revoked), then the case was ruled or
/// settled. A seller share of 0 (`buyerBps` 10000) ends it as refunded, as
/// `dispute_closed` does; an outcome not read yet waits (`closed_outcome`).
/// Any other share would need access given back: that is left to the
/// operator, never sent or guessed here.
async fn ruled_after_refund_request(app: &App, id: &str, row: &OrderRow) -> Result<(), FlowError> {
    let Some(seller_bps) = closed_outcome(app, id, row).await? else {
        return Ok(());
    };
    if seller_bps == 0 {
        return apply_outcome(app, id, row, seller_bps).await;
    }
    let tx = row.event_tx("Ruled").or_else(|| row.event_tx("Closed"));
    for_operator(app, id, Note::RulingAfterRefund, |o| {
        if o.dispute_tx.is_none() {
            o.dispute_tx = tx;
        }
    })
    .await
}

/// Marks an order for the operator with `note` (and `f`). Logs once, when
/// the note is first set.
async fn for_operator(
    app: &App,
    id: &str,
    note: Note,
    f: impl FnOnce(&mut OrderRec),
) -> Result<(), FlowError> {
    let first = app.read(|d| d.orders.get(id).map(|o| o.note != note)).await;
    let text = note.to_string();
    update(app, id, |o| {
        f(o);
        o.note = note;
    })
    .await?;
    if first == Some(true) {
        crate::log::line(&format!("order needs the operator: {text}"));
    }
    Ok(())
}

/// Sends `seller-advance` for the seat in play (`seats - 1`). With sending
/// off, only notes `pending` for the console (with the error code if the
/// send failed). The outcome is read from the chain at the next step, never
/// assumed.
async fn advance(
    app: &App,
    o: &OrderRec,
    row: &crate::eravon::OrderRow,
    pending: fn(Option<String>) -> Note,
) -> Result<(), FlowError> {
    if !app.eravon.sends() || row.seats == 0 {
        return update(app, &o.id, |o| o.note = pending(None)).await;
    }
    match app
        .eravon
        .advance(&o.instance, &o.case_id, row.seats - 1)
        .await
    {
        Ok(s) if s.sent => {
            crate::log::line("seat advanced after its window ended");
            update(app, &o.id, |o| o.note = Note::None).await
        }
        Ok(_) => update(app, &o.id, |o| o.note = pending(None)).await,
        Err(e) => {
            let n = pending(Some(e.code()));
            update(app, &o.id, |o| o.note = n).await
        }
    }
}

/// T1: nothing was delivered in the delivery window. Revokes the credential
/// at once; the refund follows from `seller-advance` (or anyone's `advance`).
async fn lapse_delivery(app: &App, id: &str) -> Result<(), FlowError> {
    lapse(app, id, None).await?;
    crate::log::line("delivery window ended undelivered; credential revoked");
    Ok(())
}

/// The judge never accepted the case. Revokes the credential at once and
/// notes why; the refund follows from `seller-refund` (`refund_not_accepted`).
async fn lapse_not_accepted(app: &App, id: &str) -> Result<(), FlowError> {
    lapse(app, id, Some(Note::JudgeNotAccepted(None))).await?;
    crate::log::line("judge did not accept the case; credential revoked");
    Ok(())
}

/// Revokes the credential and marks the order `DeliveryLapsed`, with `note`
/// if given.
async fn lapse(app: &App, id: &str, note: Option<Note>) -> Result<(), FlowError> {
    let now = app.now();
    app.write(|d| {
        let cred = d.orders.get(id).and_then(|o| o.credential_id.clone());
        if let Some(c) = cred {
            d.revoke_credential(&c, now);
        }
        if let Some(o) = d.orders.get_mut(id) {
            o.status = OrderStatus::DeliveryLapsed;
            if let Some(n) = note {
                o.note = n;
            }
            o.updated_at = now;
        }
    })
    .await?;
    forget_delivery(app, id).await;
    Ok(())
}

/// Sends `seller-refund` for an order whose judge never accepted. With
/// sending off, or a send that failed, notes `judge_not_accepted` (with the
/// error code) for the operator; the next pass tries again.
async fn refund_not_accepted(app: &App, o: &OrderRec) -> Result<(), FlowError> {
    let id = o.id.as_str();
    if !app.eravon.sends() {
        return update(app, id, |o| o.note = Note::JudgeNotAccepted(None)).await;
    }
    if refund_waits(app, o).await? {
        return Ok(());
    }
    match app.eravon.refund(&o.instance).await {
        Ok(s) if s.sent => {
            crate::log::line("refund sent: the judge did not accept the case");
            refund_went_out(app, id, s.tx_hash, s.mined).await
        }
        Ok(_) => update(app, id, |o| o.note = Note::JudgeNotAccepted(None)).await,
        Err(EravonError::Stopping) => Err(stopping()),
        Err(e) => {
            let n = Note::JudgeNotAccepted(Some(e.code()));
            update(app, id, |o| o.note = n).await
        }
    }
}

async fn note_state(app: &App, id: &str, state: &str) -> Result<(), FlowError> {
    let s = state.to_string();
    update(app, id, |o| o.eravon_state = s).await
}

/// Screening before opening. `opened_tx`: the case is open already.
async fn screen(app: &App, o: &OrderRec, opened_tx: Option<String>) -> Result<(), FlowError> {
    // Screened whether or not the plan is known (Finding 5 of the
    // 2026-12-18 review): an order whose plan the operator sets later must
    // not reach `approve` unscreened.
    let screened = screen_addresses(app, o).await;
    let flag = if o.plan_id.as_ref().and_then(|p| app.cfg.plan(p)).is_none() {
        Some(match screened {
            None => PLAN_UNKNOWN.to_string(),
            Some(r) => format!("{PLAN_UNKNOWN}+{r}"),
        })
    } else {
        screened
    };
    match flag {
        Some(reason) => {
            // Logged once per flag, not on each screening again.
            if o.flag.as_deref() != Some(reason.as_str()) {
                crate::log::line(&format!("order flagged by screening: {reason}"));
            }
            update(app, &o.id, |o| {
                o.status = OrderStatus::Flagged;
                o.flag = Some(reason);
            })
            .await
        }
        None => {
            update(app, &o.id, |o| {
                o.status = OrderStatus::Cleared;
                o.buyer_payout = None;
                o.flag = None;
            })
            .await?;
            if opened_tx.is_some() || o.eravon_state == "deployed" {
                return opened(app, &o.id, opened_tx).await;
            }
            Ok(())
        }
    }
}

/// How long an order flagged `payer_unread` waits before it is screened
/// again.
pub const RESCREEN_SECS: i64 = 300;

/// The flag of an order whose plan is not known, alone or before the
/// screening flag (`plan_unknown+<flag>`).
pub const PLAN_UNKNOWN: &str = "plan_unknown";

/// Screens the order's buyer key and refund address (as far as known) and
/// the wallets that paid its budget address: the screening flag, if any.
async fn screen_addresses(app: &App, o: &OrderRec) -> Option<String> {
    let addrs: Vec<&str> = [o.buyer_key.as_deref(), o.buyer_payout.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    screening::check(app, &addrs, &o.instance, o.created_at).await
}

/// The operator's decision on a flagged order. `plan` sets the plan of an
/// order whose plan was not known.
pub async fn decide(
    app: &App,
    id: &str,
    approve: bool,
    plan: Option<&str>,
) -> Result<(), FlowError> {
    if let Some(p) = plan
        && app.cfg.plan(p).is_none()
    {
        return Err(FlowError::BadRequest("unknown_plan"));
    }
    {
        let Some(_flow) = app.flow_step().await else {
            return Err(stopping());
        };
        let o = order(app, id).await?;
        if o.status != OrderStatus::Flagged {
            return Err(FlowError::Conflict("not_flagged"));
        }
        let plan_id = plan.map(String::from).or(o.plan_id.clone());
        if approve && plan_id.is_none() {
            return Err(FlowError::BadRequest("plan_needed"));
        }
        // Every approval screens the order again: the list or the payers may
        // read otherwise than when it was flagged. A match is never opened
        // (docs/design/control.md, "Sanctions list"), whatever the operator
        // says; an order flagged as one passes only once a full screening
        // finds nothing. Approving an order flagged only for its plan is
        // not an approval of its screening either (Finding 5): any new flag
        // leaves it for the operator, who decides on that flag in turn.
        if approve && let Some(now) = screen_addresses(app, &o).await {
            let was = o.flag.as_deref().unwrap_or("");
            let matched = now == screening::MATCH || was.ends_with(screening::MATCH);
            if matched || was.starts_with(PLAN_UNKNOWN) {
                let flag = if matched {
                    screening::MATCH.to_string()
                } else {
                    now
                };
                crate::log::line(&format!("the order stays flagged by screening: {flag}"));
                update(app, id, |o| {
                    o.plan_id = plan_id;
                    o.flag = Some(flag);
                })
                .await?;
                return Err(FlowError::Conflict(if matched {
                    screening::MATCH
                } else {
                    "flagged_by_screening"
                }));
            }
        }
        update(app, id, |o| {
            o.plan_id = plan_id;
            o.flag = None;
            if approve {
                o.status = OrderStatus::Cleared;
                o.buyer_payout = None;
            } else {
                o.status = OrderStatus::Rejected;
                o.buyer_key = None;
                o.buyer_payout = None;
            }
        })
        .await?;
        crate::log::line(if approve {
            "operator approved a flagged order"
        } else {
            "operator rejected a flagged order; it will not be opened"
        });
    }
    tick_order(app, id).await;
    Ok(())
}

/// The case is open: make the credential (10% cap) if not made yet.
async fn opened(app: &App, id: &str, tx: Option<String>) -> Result<(), FlowError> {
    let o = order(app, id).await?;
    let Some(plan) = o.plan_id.as_ref().and_then(|p| app.cfg.plan(p)).cloned() else {
        return update(app, id, |o| {
            o.status = OrderStatus::Flagged;
            o.flag = Some(PLAN_UNKNOWN.into());
        })
        .await;
    };
    let now = app.now();
    app.write(|d| {
        let has = d
            .orders
            .get(id)
            .and_then(|o| o.credential_id.as_ref())
            .is_some_and(|c| d.credentials.contains_key(c));
        let cred = if has {
            None
        } else {
            Some(d.create_credential(plan.bytes, now + i64::from(plan.days) * 86_400))
        };
        if let Some(o) = d.orders.get_mut(id) {
            if let Some(c) = cred {
                o.credential_id = Some(c);
            }
            if o.open_tx.is_none() {
                o.open_tx = tx;
            }
            o.status = OrderStatus::Opened;
            o.note = Note::None;
            o.updated_at = now;
        }
    })
    .await?;
    crate::log::line("order opened; credential created at the trial cap");
    Ok(())
}

/// Hands the subscription link over: written to a file in the order's
/// delivery folder, then `seller-claim` puts only the manifest's hash on chain.
async fn deliver(app: &App, o: &OrderRec) -> Result<(), FlowError> {
    let token = app
        .read(|d| {
            o.credential_id
                .as_ref()
                .and_then(|c| d.credentials.get(c))
                .map(|c| c.sub_token.expose().to_string())
        })
        .await;
    let Some(token) = token else {
        return update(app, &o.id, |o| o.note = Note::NoCredential).await;
    };
    let dir = app.delivery_dir(&o.id);
    util::private_dir(&dir)
        .map_err(|e| FlowError::Unavailable(format!("delivery folder: {}", e.kind())))?;
    let link = format!("{}\n", app.subscription_url(&token));
    util::write_private(&dir.join("subscription.txt"), link.as_bytes())
        .map_err(|e| FlowError::Unavailable(format!("delivery file: {}", e.kind())))?;
    if !app.eravon.sends() {
        return update(app, &o.id, |o| o.note = Note::SendingOff).await;
    }
    let s = app
        .eravon
        .claim(&o.instance, &o.case_id, &o.id, &dir)
        .await?;
    if !s.sent {
        return update(app, &o.id, |o| o.note = Note::ClaimNotSent).await;
    }
    if let Some(sheet) = s.unkept {
        // The chain has only the manifest's hash: keep the manifest itself,
        // for a dispute. It names the file and its hash, not the link.
        let kept = util::write_private(&dir.join(MANIFEST_FILE), sheet.to_string().as_bytes());
        if kept.is_err() {
            crate::log::line(
                "the delivery manifest Eravon could not keep was not kept here either",
            );
        }
    }
    let now = app.now();
    delivered(app, o, now, s.tx_hash).await
}

/// Records the delivery: the refund window and the subscription period
/// start now (mechanisms.md: the refund clock starts at delivery).
async fn delivered(app: &App, o: &OrderRec, at: i64, tx: Option<String>) -> Result<(), FlowError> {
    let days = o
        .plan_id
        .as_ref()
        .and_then(|p| app.cfg.plan(p))
        .map(|p| p.days)
        .unwrap_or(0);
    let id = o.id.clone();
    let cred = o.credential_id.clone();
    app.write(|d| {
        if let Some(c) = &cred {
            d.update_credential(c, None, Some(at + i64::from(days) * 86_400));
        }
        if let Some(o) = d.orders.get_mut(&id) {
            o.status = OrderStatus::Delivered;
            o.delivered_at.get_or_insert(at);
            if o.claim_tx.is_none() {
                o.claim_tx = tx;
            }
            o.note = Note::None;
            o.updated_at = at;
        }
    })
    .await?;
    crate::log::line("subscription link delivered; refund window started");
    Ok(())
}

/// Released on chain. A buyer who confirmed in the Eravon app left a
/// `Confirmed` event: its transaction is kept as `confirm_tx`. A release
/// at the deadline has none.
async fn completed(app: &App, id: &str, row: &OrderRow) -> Result<(), FlowError> {
    if let Some(tx) = row.event_tx("Confirmed") {
        update(app, id, |o| {
            if o.confirm_tx.is_none() {
                o.confirm_tx = Some(tx);
            }
        })
        .await?;
    }
    unlock(app, id).await
}

/// A ruling or a settlement the buyer signed closed the case
/// (docs/design/control.md#disputes). The credential follows the seller's
/// share of the price, 10000 − `buyerBps` from the order contract's
/// `stage()` (`closed_outcome`); `detail.fee.split.seller` is not used, as
/// it mixes the share with the seller's own deposit coming back. The order
/// leaves Delivered/Opened, so this is applied once. Until the outcome is
/// read, nothing changes; the next pass reads again.
async fn dispute_closed(app: &App, id: &str, row: &OrderRow) -> Result<(), FlowError> {
    match closed_outcome(app, id, row).await? {
        Some(seller_bps) => apply_outcome(app, id, row, seller_bps).await,
        None => Ok(()),
    }
}

/// The seller's share of the price in basis points once a ruled or settled
/// case carries its `Closed` event, read from `stage()` through the RPC
/// endpoints in the config. `None` (with a console note) until then: no
/// `Closed` event yet (`outcome_pending:<state>`), or no usable answer
/// (`outcome_unread`, logged once per order, endpoints by host only).
async fn closed_outcome(app: &App, id: &str, row: &OrderRow) -> Result<Option<u16>, FlowError> {
    if !row.has_event("Closed") {
        let n = Note::OutcomePending(row.state.clone());
        update(app, id, |o| o.note = n).await?;
        return Ok(None);
    }
    match crate::rpc::stage_buyer_bps(&app.cfg, &row.instance).await {
        Ok(buyer_bps) => Ok(Some(crate::rpc::FULL_BPS - buyer_bps)),
        Err(why) => {
            let first = app
                .read(|d| d.orders.get(id).map(|o| o.note != Note::OutcomeUnread))
                .await;
            update(app, id, |o| o.note = Note::OutcomeUnread).await?;
            if first == Some(true) {
                crate::log::line(&format!(
                    "dispute closed; outcome not read from the chain, tried again each pass ({why})"
                ));
            }
            Ok(None)
        }
    }
}

/// Applies a closed case's outcome, the seller's share in basis points:
/// 0 ends the order as refunded, the whole price unlocks the full plan, and
/// anything between sets the cap to that share of the plan's traffic.
async fn apply_outcome(
    app: &App,
    id: &str,
    row: &OrderRow,
    seller_bps: u16,
) -> Result<(), FlowError> {
    let tx = row.event_tx("Ruled").or_else(|| row.event_tx("Closed"));
    if seller_bps == 0 {
        update(app, id, |o| o.dispute_tx = tx).await?;
        crate::log::line("dispute closed; buyer refunded in full");
        return refund_landed(app, id, &row.state).await;
    }
    lift(app, id, Some(seller_bps), tx).await?;
    if seller_bps >= crate::rpc::FULL_BPS {
        crate::log::line("dispute closed; cap lifted to the full plan");
    } else {
        let pct = match seller_bps % 100 {
            0 => format!("{}", seller_bps / 100),
            r => format!("{}.{r:02}", seller_bps / 100),
        };
        crate::log::line(&format!("dispute closed; cap set to {pct}% of the plan"));
    }
    Ok(())
}

/// Lifts the cap to the full plan.
async fn unlock(app: &App, id: &str) -> Result<(), FlowError> {
    lift(app, id, None, None).await?;
    crate::log::line("order released or confirmed; cap lifted to the full plan");
    Ok(())
}

/// Ends the refund window for good (Unlocked): the cap becomes the full
/// plan, or the seller's `share` of it in basis points after a dispute,
/// rounded down; the expiry stays. `dispute_tx`: the transaction that
/// closed a dispute.
async fn lift(
    app: &App,
    id: &str,
    share: Option<u16>,
    dispute_tx: Option<String>,
) -> Result<(), FlowError> {
    let now = app.now();
    app.write(|d| {
        let cred = d.orders.get(id).and_then(|o| o.credential_id.clone());
        if let Some(c) = cred {
            match share {
                None => {
                    d.unlock_credential(&c);
                }
                Some(bps) => {
                    let plan = d.credentials.get(&c).map(|c| c.plan_bytes);
                    if let Some(plan) = plan {
                        d.update_credential(&c, Some(share_cap(plan, bps)), None);
                    }
                }
            }
        }
        if let Some(o) = d.orders.get_mut(id) {
            o.status = OrderStatus::Unlocked;
            if dispute_tx.is_some() {
                o.dispute_tx = dispute_tx;
            }
            o.note = Note::None;
            o.updated_at = now;
        }
    })
    .await?;
    Ok(())
}

/// An order never opened whose offer the seller revoked (`w` reads
/// `revoked`): it can never open, so the money in it goes back to the buyer
/// in full. `seller-watch --id --send true` sends that refund (`init` on a
/// revoked offer; ../eravon crates/eravon-watch/src/send.rs, the `Expired |
/// Revoked` arm) and keeps its transaction as `expireTx`; an order that has
/// one is never sent again, and a send still pending is waited for.
///
/// The order ends once `expireTx` is there. Until then it stays as it is and
/// the next pass tries again. One with nothing in it is watched until its
/// opening window is over ([`window_over`]): a buyer who took the offer
/// before it was revoked can still pay into the order's address until then.
/// Money that comes later still is the buyer's to take back in Eravon, as
/// for any expired order; no order is watched forever. `tried`: `w` is
/// already the answer to a `--send true`.
///
/// Eravon reads `revoked` only for an order no case was opened on, so an
/// opened order never gets here.
async fn revoked(app: &App, id: &str, w: Watched, tried: bool) -> Result<(), FlowError> {
    // The balance in the same answer as a new `expireTx` is the one before
    // the refund.
    if !w.expire_tx.is_empty() {
        return unopened_ended(app, id, &w).await;
    }
    if w.balance == "0" {
        return if window_over(app, &order(app, id).await?) {
            unopened_ended(app, id, &w).await
        } else {
            Ok(())
        };
    }
    if !app.eravon.sends() {
        return update(app, id, |o| o.note = Note::SendingOff).await;
    }
    let w = if tried {
        w
    } else {
        let w = app.eravon.watch_order(id, true).await?;
        note_state(app, id, &w.state).await?;
        w
    };
    if w.state == "revoked" && !w.expire_tx.is_empty() {
        return unopened_ended(app, id, &w).await;
    }
    // Why it did not go, when Eravon said so.
    let n = w.refused.map_or(Note::RefundNotSent, Note::from);
    update(app, id, |o| o.note = n).await
}

/// Whether the opening window of `o`'s receipt is over. The receipt was
/// signed before this server recorded the order, so the plan's window
/// counted from then, with the day a checkout gets on top, is never short.
fn window_over(app: &App, o: &OrderRec) -> bool {
    let keep = o
        .plan_id
        .as_deref()
        .and_then(|p| app.cfg.plan(p))
        .map_or(crate::config::CHECKOUT_TTL_SECS, |p| p.checkout_ttl_secs());
    app.now() - o.created_at > keep
}

/// An order that was never opened (rejected, or its offer revoked) and that
/// the chain shows ended (`state`). It ends as `Ended`, as an order that was
/// never opened does in the other arms; the seller's own send that returned
/// the money (`expireTx`) is kept as `refund_tx` when the answer has one. It
/// never had a credential or a delivered link.
async fn unopened_ended(app: &App, id: &str, w: &Watched) -> Result<(), FlowError> {
    let now = app.now();
    let tx = (!w.expire_tx.is_empty()).then(|| w.expire_tx.clone());
    let why = w.state.clone();
    app.write(|d| {
        close(d, id, OrderStatus::Ended, &why, now);
        if let Some(o) = d.orders.get_mut(id)
            && o.refund_tx.is_none()
        {
            o.refund_tx = tx;
        }
    })
    .await?;
    forget_delivery(app, id).await;
    crate::log::line(&format!(
        "order ended on chain ({why}); it was never opened"
    ));
    Ok(())
}

/// Ends an order: revokes its credential and deletes the wallet link.
/// The orders that reach here (refunded, rejected, ended) have no
/// subscription left, so the delivered link file goes too.
async fn end(app: &App, id: &str, status: OrderStatus, why: &str) -> Result<(), FlowError> {
    let now = app.now();
    let why = why.to_string();
    app.write(|d| close(d, id, status, &why, now)).await?;
    forget_delivery(app, id).await;
    Ok(())
}

/// Deletes the delivered link file (the order's delivery folder). It is
/// kept while the subscription runs, so the buyer can fetch the link from
/// Eravon again, and deleted at expiry, at a refund, or when the order is
/// closed without a subscription.
///
/// The seller-key helper keeps its own copy for `seller-claim`; it is
/// deleted too. If the helper cannot be reached, the next
/// [`sweep_helper_deliveries`] deletes it.
async fn forget_delivery(app: &App, id: &str) {
    let _ = std::fs::remove_dir_all(app.delivery_dir(id));
    let hash = util::sha256_hex(id.as_bytes());
    if let Err(e) = app.eravon.forget_helper_delivery(&hash).await {
        crate::log::line(&format!("helper delivery folder: {}", e.code()));
    }
}

/// Deletes the helper's delivery folders whose order has no delivery
/// folder here any more: those [`forget_delivery`] could not reach.
async fn sweep_helper_deliveries(app: &App) {
    let names = match app.eravon.helper_deliveries().await {
        Ok(Some(n)) => n,
        Ok(None) => return,
        Err(e) => {
            crate::log::line(&format!("helper delivery folders: {}", e.code()));
            return;
        }
    };
    let here = app.cfg.state_dir.join("deliveries");
    for name in names {
        if !here.join(&name).exists() {
            let _ = app.eravon.forget_helper_delivery(&name).await;
        }
    }
}

/// Revokes the credential and deletes the buyer's address. On expiry the
/// checkout link goes too; after a refund or another end it stays a week so
/// the buyer can see the outcome (`housekeeping`).
fn close(d: &mut crate::store::Data, id: &str, status: OrderStatus, why: &str, now: i64) {
    let cred = d.orders.get(id).and_then(|o| o.credential_id.clone());
    if let Some(c) = cred {
        d.revoke_credential(&c, now);
    }
    let Some(o) = d.orders.get_mut(id) else {
        return;
    };
    o.status = status;
    o.note = Note::from(why);
    o.buyer_key = None;
    o.buyer_payout = None;
    o.updated_at = now;
    if status == OrderStatus::Expired
        && let Some(h) = o.checkout.take()
    {
        d.checkouts.remove(&h);
    }
}

/// A dispute is open in Eravon (as last read). Neither a seller refund nor
/// Keep and unlock is possible then: the contract refuses `refund` while
/// the seat is in dispute and the ruling window runs (../eravon
/// base/eravon-standard/src/Eravon.sol `_refund`, `WrongPhase`), and the
/// judge decides. Refusing here keeps the credential: revoking it first
/// would cut the buyer off before a refund that cannot be sent.
///
/// A case already ruled or settled whose outcome is not applied yet (the
/// outcome not read yet: the order is still Delivered or Opened) counts too:
/// the case is closed on chain, and `dispute_closed` sets the credential.
pub fn in_dispute(o: &OrderRec) -> bool {
    match o.eravon_state.as_str() {
        "disputed" | "awaitRedraw" => true,
        "ruled" | "settled" => matches!(o.status, OrderStatus::Delivered | OrderStatus::Opened),
        _ => false,
    }
}

/// The buyer asks for a refund (`Refund` in the dashboard). Allowed until
/// 3 days after delivery, and before delivery, while the chain still allows
/// a seller refund. The credential is revoked at once; `seller-refund`
/// follows in the flow.
pub async fn request_refund(app: &App, checkout_hash: &str) -> Result<(), FlowError> {
    let id = {
        let Some(_flow) = app.flow_step().await else {
            return Err(stopping());
        };
        let o = app
            .read(|d| d.order_by_checkout(checkout_hash).cloned())
            .await
            .ok_or(FlowError::NotFound)?;
        let now = app.now();
        if in_dispute(&o) {
            return Err(FlowError::Conflict("in_dispute"));
        }
        match o.status {
            OrderStatus::RefundRequested | OrderStatus::RefundOwed | OrderStatus::Refunded => {
                return Ok(());
            }
            OrderStatus::Opened => {}
            OrderStatus::Delivered
                if o.delivered_at.is_some_and(|t| now < t + REFUND_WINDOW_SECS) => {}
            OrderStatus::Delivered | OrderStatus::Unlocked => {
                return Err(FlowError::Conflict("refund_window_closed"));
            }
            _ => return Err(FlowError::Conflict("not_refundable")),
        }
        // The chain as it is now, not as last read: a buyer may have
        // confirmed or opened a dispute in Eravon a moment ago. Revoke only
        // when `seller-refund` can still succeed (or the chain already says
        // refunded), so a refused refund never leaves the buyer with neither
        // service nor money.
        let row = app.eravon.order_show(&o.instance).await?;
        note_state(app, &o.id, &row.state).await?;
        match row.state.as_str() {
            "refunded" => {}
            s if seller_can_refund(s) => {}
            "disputed" | "awaitRedraw" | "ruled" | "settled" => {
                return Err(FlowError::Conflict("in_dispute"));
            }
            _ => return Err(FlowError::Conflict("not_refundable")),
        }
        let id = o.id.clone();
        app.write(|d| {
            let cred = d.orders.get(&id).and_then(|o| o.credential_id.clone());
            if let Some(c) = cred {
                d.revoke_credential(&c, now);
            }
            if let Some(o) = d.orders.get_mut(&id) {
                o.status = OrderStatus::RefundRequested;
                o.updated_at = now;
            }
        })
        .await?;
        forget_delivery(app, &id).await;
        crate::log::line("refund requested; credential revoked");
        id
    };
    tick_order(app, &id).await;
    Ok(())
}

/// What "Keep and unlock" did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// The cap is lifted.
    Unlocked,
    /// No signature: the buyer confirms in the Eravon app.
    ConfirmInEravon,
    /// The signed confirmation was sent but is not seen on chain yet; the
    /// cap lifts once the chain shows the order completed.
    Pending,
}

/// "Keep and unlock". Without a signature the buyer confirms in the Eravon
/// app and the watcher sees it on chain. With Eravon's signed confirmation
/// (`buyer-confirm` signs a `confirmBySig`), the server relays it with
/// `seller-confirm-bysig` so the buyer pays no gas. The cap lifts only once
/// the confirmation is mined, or the chain reads the order `completed`
/// (Finding 8 of the 2026-12-18 review): a send that is dropped or
/// overtaken by a dispute leaves the cap where it was.
pub async fn keep(app: &App, checkout_hash: &str, sig: Option<&str>) -> Result<Kept, FlowError> {
    let o = app
        .read(|d| d.order_by_checkout(checkout_hash).cloned())
        .await
        .ok_or(FlowError::NotFound)?;
    match o.status {
        OrderStatus::Unlocked => return Ok(Kept::Unlocked),
        OrderStatus::Delivered if in_dispute(&o) => {
            return Err(FlowError::Conflict("in_dispute"));
        }
        OrderStatus::Delivered => {}
        _ => return Err(FlowError::Conflict("not_delivered")),
    }
    let Some(sig) = sig else {
        return Ok(Kept::ConfirmInEravon);
    };
    let s = sig.trim();
    let hex = s.strip_prefix("0x").unwrap_or("");
    if hex.len() != 130 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(FlowError::BadRequest("signature_form"));
    }
    if !app.eravon.sends() {
        return Err(FlowError::Unavailable("sending_off".into()));
    }
    let Some(_flow) = app.flow_step().await else {
        return Err(stopping());
    };
    let sent = match app.eravon.confirm_bysig(&o.instance, s).await {
        Ok(x) => x,
        Err(EravonError::Refused { exit: 1, .. }) => {
            return Err(FlowError::BadRequest("signature_refused"));
        }
        Err(e) => return Err(e.into()),
    };
    if !sent.sent {
        return Err(FlowError::Unavailable("confirm_not_sent".into()));
    }
    let tx = sent.tx_hash.clone();
    update(app, &o.id, |o| {
        o.confirm_tx = tx;
        o.note = Note::ConfirmSent;
    })
    .await?;
    if sent.mined {
        unlock(app, &o.id).await?;
        return Ok(Kept::Unlocked);
    }
    // Not waited for: the chain as it is now decides; else the watcher's
    // next read of the order (`completed`) lifts the cap.
    if let Ok(row) = app.eravon.order_show(&o.instance).await {
        note_state(app, &o.id, &row.state).await?;
        if row.state == "completed" {
            completed(app, &o.id, &row).await?;
            return Ok(Kept::Unlocked);
        }
    }
    Ok(Kept::Pending)
}

/// Expiry: a credential whose time is up is revoked; the order's wallet
/// link (buyer address, checkout) is deleted (docs/design/control.md).
pub async fn expire(app: &App) {
    let now = app.now();
    let r = app
        .write(|d| {
            let due: Vec<String> = d
                .orders
                .values()
                // A refund still owed is not an expired subscription: it
                // stays shown until the money left the contract.
                .filter(|o| !o.status.terminal() && o.status != OrderStatus::RefundOwed)
                .filter(|o| {
                    o.credential_id
                        .as_ref()
                        .and_then(|c| d.credentials.get(c))
                        .is_some_and(|c| c.expires_at <= now)
                })
                .map(|o| o.id.clone())
                .collect();
            for id in &due {
                close(d, id, OrderStatus::Expired, "expired", now);
            }
            due
        })
        .await;
    match r {
        Ok(due) => {
            for id in due {
                forget_delivery(app, &id).await;
                crate::log::line("subscription expired; credential revoked, wallet link deleted");
            }
        }
        Err(e) => crate::log::line(&format!("expiry pass: {e}")),
    }
}

/// Old checkouts, tombstones and tokens. An unbound checkout lives for its
/// plan's open window plus a day (`Config::checkout_ttl_secs`).
async fn housekeeping(app: &App) {
    let now = app.now();
    let cfg = &app.cfg;
    let _ = app
        .write(|d| {
            let orders = &d.orders;
            d.checkouts.retain(
                |_, c| match c.order_id.as_ref().and_then(|o| orders.get(o)) {
                    None => {
                        c.order_id.is_none()
                            && now - c.created_at <= cfg.checkout_ttl_secs(&c.plan_id)
                    }
                    Some(o) => !o.status.terminal() || now - o.updated_at <= ENDED_CHECKOUT_SECS,
                },
            );
            let live: std::collections::BTreeSet<String> = d.checkouts.keys().cloned().collect();
            for o in d.orders.values_mut() {
                if o.checkout.as_ref().is_some_and(|h| !live.contains(h)) {
                    o.checkout = None;
                }
            }
            d.prune_tombstones(now);
            d.prune_tokens(now);
        })
        .await;
}
