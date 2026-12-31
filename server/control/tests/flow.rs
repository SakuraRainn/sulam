//! Order flow end to end against the fake `eravon`: return page, screening,
//! opening, provisioning, delivery, keep-and-unlock, refund, expiry,
//! restart, forged returns, and the passcode never on a command line.

mod common;

use common::*;
use serde_json::{Value, json};
use sulam_control::app::App;
use sulam_control::config::Plan;
use sulam_control::http::Req;
use sulam_control::store::OrderStatus;
use sulam_control::{mgmt, orders, web};

async fn call(
    app: &std::sync::Arc<App>,
    method: &str,
    target: &str,
    body: &Value,
) -> (u16, Value, String) {
    let b = if body.is_null() {
        Vec::new()
    } else {
        body.to_string().into_bytes()
    };
    let r = web::handle(app.clone(), Req::new(method, target, &b)).await;
    let text = r.body_str();
    let v = serde_json::from_str(&text).unwrap_or(Value::Null);
    (r.status, v, text)
}

async fn checkout(app: &std::sync::Arc<App>) -> String {
    let (s, v, _) = call(app, "POST", "/api/checkout", &json!({"plan": "p100"})).await;
    assert_eq!(s, 200);
    let launch = v["launch"].as_str().unwrap();
    assert!(launch.starts_with("eravon://launch?e=AAAA&max=1&back="));
    v["checkout"].as_str().unwrap().to_string()
}

fn paid_url(c: &str, receipt: &str, order: &str, chain: &str) -> String {
    format!(
        "/paid?c={c}&eravon_status=paid&eravon_receipt={}&eravon_chain={chain}&eravon_order={order}",
        sulam_control::util::percent_encode(receipt)
    )
}

async fn status(app: &App) -> OrderStatus {
    app.read(|d| d.orders[ORDER_ID].status).await
}

async fn cap(app: &App) -> Option<u64> {
    app.read(|d| {
        let c = d.orders[ORDER_ID].credential_id.clone()?;
        d.credentials.get(&c).map(|c| c.cap_bytes)
    })
    .await
}

/// Joins one node through the management handler (no TLS here), so
/// subscriptions have an endpoint.
async fn join_node(app: &std::sync::Arc<App>) -> String {
    let token = mgmt::issue_token(app, "tokyo").await.unwrap();
    let t = sulam_core::protocol::JoinToken::decode(&token).unwrap();
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let mut p = rcgen::CertificateParams::default();
    p.distinguished_name = rcgen::DistinguishedName::new();
    let csr = p.serialize_request(&key).unwrap().pem().unwrap();
    let body = json!({"secret": t.secret.expose(), "csr": csr, "name": "tokyo", "version": "0.0.0",
        "endpoints": {"vless": {"host": "node.example", "port": 443, "sni": "www.example.com", "reality_public_key": "PK", "short_id": "ab"},
                      "hy2": {"host": "node.example", "port": 443, "sni": "node.example"}}});
    let r = mgmt::handle(
        app.clone(),
        None,
        Req::new("POST", "/v1/join", body.to_string().as_bytes()),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body_str());
    let v: Value = serde_json::from_slice(&r.body).unwrap();
    v["node_id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn paid_order_to_unlock_and_expiry() {
    let env = Env::new("flow", true);
    env.order_ready(BUYER);
    let app = env.open();
    join_node(&app).await;
    let c = checkout(&app).await;

    // Return from Eravon: receipt checked, chain read, screened, opened, provisioned.
    let (s, _, _) = call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 303);
    assert_eq!(status(&app).await, OrderStatus::Opened);
    assert_eq!(cap(&app).await, Some(PLAN_BYTES / 10), "trial cap is 10%");
    // Buyer data: the refund address goes after screening; the buyer key
    // stays until expiry.
    let (key, payout) = app
        .read(|d| {
            let o = &d.orders[ORDER_ID];
            (o.buyer_key.clone(), o.buyer_payout.clone())
        })
        .await;
    assert_eq!(key.as_deref(), Some(BUYER.to_ascii_lowercase().as_str()));
    assert_eq!(payout, None, "refund address deleted after screening");
    let rev_opened = app.read(|d| d.rev).await;
    assert!(env.calls().contains("seller-watch --data"));
    assert!(
        env.calls()
            .lines()
            .any(|l| l.starts_with("seller-watch") && l.contains("--send true"))
    );

    // Judge has not accepted: nothing changes.
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Opened);

    // Judge accepted: deliver with seller-claim; only a file path is passed.
    env.show("awaitDelivery", T0 + 3600);
    env.answer(
        &format!("seller-claim@{INSTANCE}"),
        &{
            let mut v = sent_answer("claimDelivery", "0xc1a1");
            v["manifest"] = json!("0xmanifest");
            v
        },
        0,
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    let claim = env
        .calls()
        .lines()
        .find(|l| l.starts_with("seller-claim"))
        .unwrap()
        .to_string();
    assert!(
        claim.contains("--manifest-dir")
            && claim.contains("--case")
            && claim.contains("--send true")
    );
    let sub_token = app
        .read(|d| {
            let c = d.orders[ORDER_ID].credential_id.clone().unwrap();
            d.credentials[&c].sub_token.expose().to_string()
        })
        .await;
    assert!(
        !claim.contains(&sub_token),
        "the link is not on the command line"
    );
    let file = app.delivery_dir(ORDER_ID).join("subscription.txt");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("https://shop.example:8443/sub/{sub_token}\n")
    );

    // Buyer view: link, refund window, no address of anyone (G1).
    let (s, v, text) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(s, 200);
    assert_eq!(v["status"], "delivered");
    assert_eq!(v["can_refund"], true);
    assert_eq!(v["refund_until"], json!(T0 + 3 * 86400));
    assert!(!text.to_lowercase().contains(&BUYER[2..]));

    // Subscription endpoint, three formats.
    let (s, _, b64) = call(&app, "GET", &format!("/sub/{sub_token}"), &Value::Null).await;
    assert_eq!(s, 200);
    use base64::Engine as _;
    let list = String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap(),
    )
    .unwrap();
    assert!(
        list.contains("vless://") && list.contains("hysteria2://") && list.contains("node.example")
    );
    let (_, sb, _) = call(
        &app,
        "GET",
        &format!("/sub/{sub_token}?format=sing-box"),
        &Value::Null,
    )
    .await;
    assert_eq!(sb["outbounds"][2]["type"], "vless");
    let (_, _, y) = call(
        &app,
        "GET",
        &format!("/sub/{sub_token}?format=clash"),
        &Value::Null,
    )
    .await;
    assert!(y.contains("type: hysteria2"));
    // The profile name: filename* first, a plain filename without quotes.
    let r = web::handle(
        app.clone(),
        Req::new("GET", &format!("/sub/{sub_token}?format=clash"), b""),
    )
    .await;
    let cd = r
        .headers
        .iter()
        .find(|(k, _)| k == "content-disposition")
        .map(|(_, v)| v.clone());
    assert_eq!(
        cd.as_deref(),
        Some("attachment; filename*=UTF-8''sulam; filename=sulam")
    );
    let (s, _, _) = call(
        &app,
        "GET",
        "/sub/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        &Value::Null,
    )
    .await;
    assert_eq!(s, 404);

    // Keep and unlock without a signature: the buyer confirms in Eravon.
    let (s, v, _) = call(&app, "POST", &format!("/api/orders/{c}/keep"), &Value::Null).await;
    assert_eq!(s, 202);
    assert_eq!(v["status"], "confirm_in_eravon");
    // With Eravon's signed confirmation: relayed by seller-confirm-bysig.
    env.answer(
        &format!("seller-confirm-bysig@{INSTANCE}"),
        &sent_answer("confirmBySig", "0xc0f"),
        0,
    );
    let sig = format!("0x{}", "1b".repeat(65));
    let (s, v, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c}/keep"),
        &json!({"sig": sig}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(status(&app).await, OrderStatus::Unlocked);
    assert_eq!(
        cap(&app).await,
        Some(PLAN_BYTES),
        "cap lifted to the full plan"
    );
    assert!(
        app.read(|d| d.rev).await > rev_opened,
        "each credential change bumps rev"
    );
    // Refund after unlocking is refused.
    let (s, v, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c}/refund"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (409, Some("refund_window_closed"))
    );

    // The link file and the buyer key stay while the subscription runs.
    env.clock.set(T0 + 30 * 86400 - 1);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Unlocked);
    assert!(file.exists(), "link file kept until expiry");
    assert!(app.read(|d| d.orders[ORDER_ID].buyer_key.is_some()).await);

    // Expiry: credential revoked, wallet link deleted, link file gone.
    let state_path = app.store_path().to_path_buf();
    assert!(
        std::fs::read_to_string(&state_path)
            .unwrap()
            .contains(&BUYER[2..])
    );
    env.clock.set(T0 + 31 * 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Expired);
    let stored = std::fs::read_to_string(&state_path).unwrap();
    assert!(
        !stored.to_lowercase().contains(&BUYER[2..]),
        "wallet ↔ subscription link deleted at expiry"
    );
    assert!(
        app.read(|d| d.checkouts.is_empty() && d.credentials.is_empty())
            .await
    );
    assert!(!file.exists());
    let (s, _, _) = call(&app, "GET", &format!("/sub/{sub_token}"), &Value::Null).await;
    assert_eq!(s, 404);
    let (s, _, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(s, 404);

    // The passcode is only ever passed as a file.
    let calls = env.calls();
    assert!(!calls.contains("not-a-real-passcode"));
    assert!(!calls.contains("--passcode "));
    assert!(calls.lines().all(|l| l.contains("--passcode-file")));
}

#[tokio::test]
async fn refund_within_window_revokes_then_refunds() {
    let env = Env::new("refund", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    env.show("awaitDelivery", 0);
    env.answer(
        &format!("seller-claim@{INSTANCE}"),
        &sent_answer("claimDelivery", "0xc1"),
        0,
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    let rev = app.read(|d| d.rev).await;
    let file = app.delivery_dir(ORDER_ID).join("subscription.txt");
    assert!(file.exists());

    env.show("awaitConfirm", T0 + 3 * 86400);
    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &sent_answer("refund", "0xref"),
        0,
    );
    env.clock.set(T0 + 2 * 86400);
    let (s, v, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c}/refund"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert!(
        app.read(|d| d.credentials.is_empty() && d.tombstones.len() == 1)
            .await
    );
    assert!(app.read(|d| d.rev).await > rev);
    assert!(
        env.calls()
            .lines()
            .any(|l| l.starts_with("seller-refund") && l.contains("--send true"))
    );
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].refund_tx.clone())
            .await
            .as_deref(),
        Some("0xref")
    );
    // The refund was mined: the chain state is recorded, though a refunded
    // order is not read again.
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].eravon_state.clone()).await,
        "refunded"
    );
    assert!(app.read(|d| d.orders[ORDER_ID].buyer_key.is_none()).await);
    assert!(!file.exists(), "link file deleted at the refund");
    assert!(!app.delivery_dir(ORDER_ID).exists());
    // The buyer still sees the outcome.
    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(v["status"], "refunded");
}

/// Pays and opens; the claim answers as given. Returns the checkout.
async fn opened_order(env: &Env, app: &std::sync::Arc<App>, claim: (Value, i32)) -> String {
    let c = checkout(app).await;
    call(
        app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    env.show("awaitDelivery", T0 + 86400);
    env.answer(&format!("seller-claim@{INSTANCE}"), &claim.0, claim.1);
    orders::tick_all(app).await;
    c
}

fn advance_line(env: &Env) -> Option<String> {
    env.calls()
        .lines()
        .find(|l| l.contains("seller-advance"))
        .map(str::to_string)
}

#[tokio::test]
async fn confirmation_deadline_advances_then_release_lifts_cap() {
    let env = Env::new("deadline", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = opened_order(&env, &app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    let trial = cap(&app).await;
    assert!(trial < Some(PLAN_BYTES));

    env.show("awaitConfirm", T0 + 3 * 86400);
    env.answer(
        &format!("seller-advance@{INSTANCE}@send"),
        &sent_answer("advance", "0xad"),
        0,
    );
    env.clock.set(T0 + 3 * 86400 + 1);
    let (s, _, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c}/refund"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 409);

    // The deadline alone does not lift the cap: it sends the advance.
    orders::tick_all(&app).await;
    let adv = advance_line(&env).expect("seller-advance sent");
    assert!(adv.contains(&format!("--instance {INSTANCE}")), "{adv}");
    assert!(adv.contains(&format!("--case {CASE}")), "{adv}");
    assert!(adv.contains("--seat 0"), "seat = status.seats - 1: {adv}");
    assert!(adv.contains("--send true"), "{adv}");
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    assert_eq!(cap(&app).await, trial);

    // The chain shows the release: now the cap lifts.
    env.show("completed", T0 + 3 * 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Unlocked);
    // Released at the deadline, not confirmed: no confirm transaction.
    assert!(app.read(|d| d.orders[ORDER_ID].confirm_tx.is_none()).await);
    assert_eq!(cap(&app).await, Some(PLAN_BYTES));
}

#[tokio::test]
async fn deadline_with_sending_off_flags_release_pending() {
    let env = Env::new("deadline-off", false);
    env.order_ready(BUYER);
    let app = env.open();
    // Sending off: the operator opened and delivered by hand; the server
    // only reads the chain.
    env.watch("deployed", "");
    let c = checkout(&app).await;
    call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    env.show("awaitConfirm", T0 + 3 * 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    let trial = cap(&app).await;

    env.clock.set(T0 + 3 * 86400 + 1);
    orders::tick_all(&app).await;
    assert!(advance_line(&env).is_none(), "nothing is sent");
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    assert_eq!(cap(&app).await, trial);
    let q = sulam_control::admin::run(&app, sulam_control::admin::Cmd::Queue).await;
    assert_eq!(q["orders"][0]["note"], "release_pending", "{q}");
}

#[tokio::test]
async fn t1_undelivered_revokes_then_refund() {
    let env = Env::new("t1", true);
    env.order_ready(BUYER);
    let app = env.open();
    // The claim fails: the order stays Opened, undelivered.
    opened_order(&env, &app, (json!({"ok": false}), 3)).await;
    assert_eq!(status(&app).await, OrderStatus::Opened);
    let cred = app
        .read(|d| d.orders[ORDER_ID].credential_id.clone())
        .await
        .expect("provisioned");

    env.answer(
        &format!("seller-advance@{INSTANCE}@send"),
        &sent_answer("advance", "0xad"),
        0,
    );
    env.clock.set(T0 + 86400 + 1);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::DeliveryLapsed);
    assert!(
        !app.delivery_dir(ORDER_ID).exists(),
        "no subscription: link file deleted"
    );
    assert!(
        app.read(|d| !d.credentials.contains_key(&cred) && d.tombstones.contains_key(&cred))
            .await,
        "credential revoked at T1"
    );
    let adv = advance_line(&env).expect("advance sent");
    assert!(
        adv.contains("--seat 0") && adv.contains("--send true"),
        "{adv}"
    );

    env.show("refunded", T0 + 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
}

#[tokio::test]
async fn flagged_order_waits_for_the_operator() {
    let env = Env::new("flag", true);
    env.order_ready(BAD_BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BAD_BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(status(&app).await, OrderStatus::Flagged);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Flagged);
    assert!(
        !env.calls().contains("--send true"),
        "a flagged order is never opened"
    );
    assert!(app.read(|d| d.credentials.is_empty()).await);

    // The queue lists it without the address.
    let q = sulam_control::admin::run(&app, sulam_control::admin::Cmd::Queue).await;
    assert_eq!(q["orders"][0]["flag"], "sanctions_list_match");
    assert!(!q.to_string().contains(&BAD_BUYER[2..]));

    // Rejected: never opened, address deleted.
    orders::decide(&app, ORDER_ID, false, None).await.unwrap();
    assert_eq!(status(&app).await, OrderStatus::Rejected);
    assert!(app.read(|d| d.orders[ORDER_ID].buyer_key.is_none()).await);
    assert!(!env.calls().contains("--send true"));
}

/// A flagged order the operator rejected.
async fn rejected_order(name: &str) -> (Env, std::sync::Arc<App>) {
    let env = Env::new(name, true);
    env.order_ready(BAD_BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BAD_BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    orders::decide(&app, ORDER_ID, false, None).await.unwrap();
    assert_eq!(status(&app).await, OrderStatus::Rejected);
    (env, app)
}

/// `seller-watch --id` answers `state` with this `expireTx`.
fn watch_ended(env: &Env, state: &str, expire_tx: &str) {
    let mut v = watch_answer(state, "");
    v["expireTx"] = json!(expire_tx);
    v["balance"] = json!("0");
    env.answer(&format!("seller-watch@{ORDER_ID}"), &v, 0);
}

fn no_send(env: &Env) {
    assert!(
        !env.calls().contains("--send"),
        "a rejected order is only read:\n{}",
        env.calls()
    );
}

#[tokio::test]
async fn rejected_order_still_ready_is_unchanged() {
    let (env, app) = rejected_order("rej-ready").await;
    let before = env.calls().lines().count();
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Rejected);
    assert!(
        env.calls()
            .lines()
            .skip(before)
            .any(|l| l.starts_with("seller-watch --data") && l.contains(ORDER_ID)),
        "a rejected order is still read"
    );
    let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
    assert_eq!(o.eravon_state, "ready");
    assert_eq!(o.refund_tx, None);
    no_send(&env);
}

#[tokio::test]
async fn rejected_order_returned_by_the_seller_ends_with_its_refund() {
    let (env, app) = rejected_order("rej-refund").await;
    watch_ended(&env, "expired", "0xe1");
    orders::tick_all(&app).await;
    let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
    assert_eq!(o.status, OrderStatus::Ended);
    assert_eq!(o.eravon_state, "expired");
    assert_eq!(o.refund_tx.as_deref(), Some("0xe1"));
    assert_eq!(o.buyer_key, None);
    assert_eq!(o.buyer_payout, None);
    assert!(app.read(|d| d.credentials.is_empty()).await);
    no_send(&env);

    // Ended: no longer read.
    let before = env.calls().lines().count();
    orders::tick_all(&app).await;
    assert!(
        !env.calls()
            .lines()
            .skip(before)
            .any(|l| l.contains(&format!("--id {ORDER_ID}"))),
        "an ended order is not read again"
    );
}

#[tokio::test]
async fn rejected_order_expired_revoked_or_cancelled_ends() {
    for state in ["expired", "revoked", "cancelled"] {
        let (env, app) = rejected_order(&format!("rej-{state}")).await;
        watch_ended(&env, state, "");
        orders::tick_all(&app).await;
        let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
        assert_eq!(o.status, OrderStatus::Ended, "{state}");
        assert_eq!(o.eravon_state, state);
        assert_eq!(o.note.to_string(), state);
        assert_eq!(
            o.refund_tx, None,
            "the buyer's own refund is not in the answer"
        );
        no_send(&env);
    }
}

/// An order bound to its receipt that has not been paid in full, then its
/// plan's offer revoked with `balance` of the buyer's money in the order.
/// Nothing is sent before the test ticks.
async fn revoked_unopened(
    name: &str,
    send: bool,
    status_before: OrderStatus,
    balance: &str,
) -> (Env, std::sync::Arc<App>) {
    let env = Env::new(name, send);
    env.order_ready(BUYER);
    if status_before == OrderStatus::AwaitingPayment {
        env.watch("short", "");
    } else {
        // Paid and cleared, but Eravon does not open it.
        env.answer(
            &format!("seller-watch@{ORDER_ID}@send"),
            &watch_answer("price-stale", ""),
            0,
        );
    }
    let app = env.open();
    let c = checkout(&app).await;
    call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(status(&app).await, status_before);
    watch_revoked(&env, "", balance);
    // What Eravon answers when it is let send: the refund, once.
    let mut v = watch_answer("revoked", "expire");
    v["expireTx"] = json!("0xe7");
    v["balance"] = json!(balance);
    env.answer(&format!("seller-watch@{ORDER_ID}@send"), &v, 0);
    (env, app)
}

/// `seller-watch --id` reads `revoked` with this `expireTx` and balance.
fn watch_revoked(env: &Env, expire_tx: &str, balance: &str) {
    let mut v = watch_answer("revoked", "");
    v["expireTx"] = json!(expire_tx);
    v["balance"] = json!(balance);
    env.answer(&format!("seller-watch@{ORDER_ID}"), &v, 0);
}

/// `seller-watch … --send true` runs after the first `skip` calls.
fn watch_sends(env: &Env, skip: usize) -> usize {
    env.calls()
        .lines()
        .skip(skip)
        .filter(|l| l.starts_with("seller-watch") && l.contains("--send true"))
        .count()
}

#[tokio::test]
async fn a_revoked_order_with_money_is_refunded_once() {
    for (name, before, balance) in [
        // Part paid, then the plan was retired.
        ("rev-short", OrderStatus::AwaitingPayment, "2000000"),
        // Paid in full, never screened.
        ("rev-paid", OrderStatus::AwaitingPayment, "5000000"),
        ("rev-cleared", OrderStatus::Cleared, "5000000"),
    ] {
        let (env, app) = revoked_unopened(name, true, before, balance).await;
        let n = env.calls().lines().count();
        orders::tick_all(&app).await;
        let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
        assert_eq!(o.status, OrderStatus::Ended, "{name}");
        assert_eq!(o.refund_tx.as_deref(), Some("0xe7"), "{name}");
        assert_eq!(o.eravon_state, "revoked");
        assert_eq!((o.buyer_key, o.buyer_payout), (None, None));
        assert_eq!(watch_sends(&env, n), 1, "{name}: {}", env.calls());
        assert!(app.read(|d| d.credentials.is_empty()).await);
        // Ended: nothing is sent again.
        orders::tick_all(&app).await;
        assert_eq!(watch_sends(&env, n), 1, "{name}");
    }
}

/// A run cut off after the send: Eravon knows the transaction.
#[tokio::test]
async fn a_revoked_order_already_refunded_sends_nothing() {
    let (env, app) =
        revoked_unopened("rev-done", true, OrderStatus::AwaitingPayment, "5000000").await;
    watch_revoked(&env, "0xe5", "5000000");
    let n = env.calls().lines().count();
    orders::tick_all(&app).await;
    let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
    assert_eq!(o.status, OrderStatus::Ended);
    assert_eq!(o.refund_tx.as_deref(), Some("0xe5"));
    assert_eq!(watch_sends(&env, n), 0, "{}", env.calls());
}

/// A revoked order with nothing in it is watched until its opening window is
/// over, so money the buyer sends after the plan was retired still goes
/// back; then it ends, and it is not watched any more.
#[tokio::test]
async fn an_empty_revoked_order_is_watched_until_its_window_is_over() {
    for late in [true, false] {
        let (env, app) =
            revoked_unopened("rev-empty", true, OrderStatus::AwaitingPayment, "0").await;
        let n = env.calls().lines().count();
        env.clock.set(T0 + 3 * 86_400 - 60);
        orders::tick_all(&app).await;
        assert_eq!(status(&app).await, OrderStatus::AwaitingPayment);
        assert_eq!(watch_sends(&env, n), 0, "{}", env.calls());
        if late {
            watch_revoked(&env, "", "5000000");
        }
        let n = env.calls().lines().count();
        env.clock.set(T0 + 3 * 86_400 + 60);
        orders::tick_all(&app).await;
        let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
        assert_eq!(o.status, OrderStatus::Ended);
        assert_eq!(o.refund_tx.as_deref(), late.then_some("0xe7"));
        assert_eq!(watch_sends(&env, n), usize::from(late));
        let n = env.calls().lines().count();
        orders::tick_all(&app).await;
        let again = env.calls();
        assert!(
            !again.lines().skip(n).any(|l| l.contains(ORDER_ID)),
            "an ended order is not watched: {again}"
        );
    }
}

/// A refund that could not be sent keeps the order, and is tried again.
#[tokio::test]
async fn a_revoked_order_keeps_waiting_until_its_refund_is_sent() {
    for before in [OrderStatus::AwaitingPayment, OrderStatus::Cleared] {
        let (env, app) = revoked_unopened("rev-retry", true, before, "5000000").await;
        let send = format!("seller-watch@{ORDER_ID}@send");
        // Refused by the command line (no gas, an endpoint down).
        env.answer(
            &send,
            &json!({"ok": false, "error": "E_RPC", "layer": "rpc"}),
            1,
        );
        orders::tick_all(&app).await;
        assert_eq!(status(&app).await, before, "not ended with the money there");
        // Refused with the order's state beside it: the note says why.
        let mut v = watch_answer("revoked", "");
        v["balance"] = json!("5000000");
        env.answer(
            &send,
            &undone_answer(v, "E_V_UNCONFIRMED", "0xe7 sent, waiting"),
            1,
        );
        orders::tick_all(&app).await;
        let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
        assert_eq!(o.status, before);
        assert_eq!(o.note.to_string(), "E_V_DOWN/E_V_UNCONFIRMED");
        // Answered, but nothing sent yet.
        let mut v = watch_answer("revoked", "");
        v["balance"] = json!("5000000");
        env.answer(&send, &v, 0);
        orders::tick_all(&app).await;
        let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
        assert_eq!(o.status, before);
        assert_eq!(o.note.to_string(), "refund_not_sent");
        // Sent.
        v["expireTx"] = json!("0xe7");
        env.answer(&send, &v, 0);
        orders::tick_all(&app).await;
        let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
        assert_eq!(o.status, OrderStatus::Ended);
        assert_eq!(o.refund_tx.as_deref(), Some("0xe7"));
    }
}

#[tokio::test]
async fn a_revoked_order_waits_while_sending_is_off() {
    let (env, app) =
        revoked_unopened("rev-off", false, OrderStatus::AwaitingPayment, "5000000").await;
    orders::tick_all(&app).await;
    let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
    assert_eq!(o.status, OrderStatus::AwaitingPayment);
    assert_eq!(o.note.to_string(), "sending_off");
    assert_eq!(watch_sends(&env, 0), 0);
    sulam_control::admin::run(&app, sulam_control::admin::Cmd::Send { on: Some(true) }).await;
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Ended);
    assert_eq!(watch_sends(&env, 0), 1);
}

/// The payers cannot be read: the operator may approve all the same.
#[tokio::test]
async fn operator_approves_a_flagged_order() {
    let env = Env::new("approve", true);
    env.chain.state.lock().unwrap().down = true;
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(status(&app).await, OrderStatus::Flagged);
    // While the operator decides, the refund address is still there.
    assert!(
        app.read(|d| d.orders[ORDER_ID].buyer_payout.is_some())
            .await
    );
    orders::decide(&app, ORDER_ID, true, None).await.unwrap();
    assert_eq!(status(&app).await, OrderStatus::Opened);
    assert_eq!(cap(&app).await, Some(PLAN_BYTES / 10));
    // Screening done: the refund address goes, the buyer key stays.
    assert!(
        app.read(|d| d.orders[ORDER_ID].buyer_payout.is_none())
            .await
    );
    assert!(app.read(|d| d.orders[ORDER_ID].buyer_key.is_some()).await);
}

#[tokio::test]
async fn send_switch_is_shown_set_and_kept_across_restart() {
    use sulam_control::admin::{Cmd, run};
    let env = Env::new("switch", false);
    env.order_ready(BUYER);
    let app = env.open();
    assert_eq!(run(&app, Cmd::Send { on: None }).await["send"], false);
    assert_eq!(run(&app, Cmd::Queue).await["send"], false);
    assert_eq!(run(&app, Cmd::Orders).await["send"], false);

    let c = checkout(&app).await;
    call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(status(&app).await, OrderStatus::Cleared);
    assert!(!env.calls().contains("--send true"));

    // The installer's step: on, kept in the state.
    let r = run(&app, Cmd::Send { on: Some(true) }).await;
    assert_eq!(r, json!({"ok": true, "send": true}));
    assert_eq!(app.read(|d| d.send).await, Some(true));
    drop(app);

    // The config still says off; the switch wins after a restart.
    assert!(!env.cfg.eravon.send);
    let app = env.open();
    assert!(app.eravon.sends());
    assert_eq!(run(&app, Cmd::Orders).await["send"], true);
    orders::tick_all(&app).await;
    assert!(env.calls().contains("--send true"));
    assert_eq!(status(&app).await, OrderStatus::Opened);

    run(&app, Cmd::Send { on: Some(false) }).await;
    drop(app);
    let app = env.open();
    assert!(!app.eravon.sends());
    assert_eq!(run(&app, Cmd::Send { on: None }).await["send"], false);
}

#[tokio::test]
async fn sending_off_sends_nothing() {
    let env = Env::new("nosend", false);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(status(&app).await, OrderStatus::Cleared);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].note.to_string()).await,
        "sending_off"
    );
    orders::tick_all(&app).await;
    assert!(!env.calls().contains("--send true"));
}

#[tokio::test]
async fn forged_or_wrong_returns_are_refused() {
    let env = Env::new("forged", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    // Wrong chain.
    let (s, _, _) = call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "1"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 400);
    // Receipt deriving another order than the one returned.
    let other = "0x00000000000000000000000000000000000000c2";
    let (s, _, t) = call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), other, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 400);
    assert!(
        t.contains("The order Eravon returned does not match this receipt."),
        "{t}"
    );
    // The error page leads back to the order, in the page's language.
    assert!(
        t.contains(&format!(
            "<a href=\"/order?c={c}&amp;lang=en\">Back to the order</a>"
        )),
        "{t}"
    );
    // A path instead of a receipt never reaches eravon.
    let (s, _, _) = call(
        &app,
        "GET",
        &paid_url(&c, "/etc/passwd", INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 400);
    // Eravon refuses the receipt (exit 1).
    env.answer(
        "seller-receipt-paste",
        &json!({"ok": false, "reason": "E_V_DOWN", "downToken": "E_WATCH_BIND", "detail": "x"}),
        1,
    );
    let (s, _, t) = call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 400);
    assert!(
        t.contains("Eravon did not accept this receipt for this shop."),
        "{t}"
    );
    // Unknown checkout.
    let (s, _, _) = call(
        &app,
        "GET",
        &paid_url(
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            &receipt(TERMS, BUYER),
            INSTANCE,
            "11155111",
        ),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 404);
    assert!(app.read(|d| d.orders.is_empty()).await);
    // Paid but not funded on chain: stays awaiting payment.
    env.order_ready(BUYER);
    env.watch("short", "");
    let (s, _, _) = call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 303);
    assert_eq!(status(&app).await, OrderStatus::AwaitingPayment);
    assert!(app.read(|d| d.credentials.is_empty()).await);
}

#[tokio::test]
async fn pasted_receipt_and_restart_survive() {
    let env = Env::new("restart", true);
    env.order_ready(BUYER);
    let c;
    let rev;
    {
        let app = env.open();
        c = checkout(&app).await;
        let (s, v, _) = call(
            &app,
            "POST",
            "/api/receipt",
            &json!({"checkout": c, "receipt": receipt(TERMS, BUYER)}),
        )
        .await;
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["status"], "opened");
        rev = app.read(|d| d.rev).await;
    }
    let app = env.open();
    assert_eq!(app.read(|d| d.rev).await, rev);
    assert_eq!(status(&app).await, OrderStatus::Opened);
    // Running the flow again changes nothing (idempotent).
    orders::tick_all(&app).await;
    orders::tick_all(&app).await;
    assert_eq!(app.read(|d| d.rev).await, rev);
    assert_eq!(app.read(|d| d.credentials.len()).await, 1);
    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(v["status"], "opened");
    // Pasting the same receipt again keeps one order.
    call(
        &app,
        "POST",
        "/api/receipt",
        &json!({"checkout": c, "receipt": receipt(TERMS, BUYER)}),
    )
    .await;
    assert_eq!(
        app.read(|d| (d.orders.len(), d.credentials.len())).await,
        (1, 1)
    );
}

/// A receipt is public once the case opens on chain. A second checkout that
/// pastes it (or returns with it) is refused and gets no access to the
/// order; the first keeps working, and its return page can be reloaded.
#[tokio::test]
async fn receipt_of_another_checkout_is_refused() {
    let env = Env::new("receipt-owner", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c1 = checkout(&app).await;
    let back = paid_url(&c1, &receipt(TERMS, BUYER), INSTANCE, "11155111");
    let (s, _, _) = call(&app, "GET", &back, &Value::Null).await;
    assert_eq!(s, 303);
    assert_eq!(status(&app).await, OrderStatus::Opened);

    let c2 = checkout(&app).await;
    let (s, v, _) = call(
        &app,
        "POST",
        "/api/receipt",
        &json!({"checkout": c2, "receipt": receipt(TERMS, BUYER)}),
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (409, Some("order_has_another_checkout"))
    );
    let (s, _, t) = call(
        &app,
        "GET",
        &paid_url(&c2, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 409);
    // The page gives the reason in words, not as a code.
    assert!(
        t.contains("This receipt belongs to another order page."),
        "{t}"
    );

    // Nothing moved: the order stays with the first checkout.
    let h1 = sulam_control::util::sha256_hex(c1.as_bytes());
    let h2 = sulam_control::util::sha256_hex(c2.as_bytes());
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].checkout.clone()).await,
        Some(h1)
    );
    assert!(
        !app.read(|d| d.checkouts.contains_key(&h2)).await,
        "unbound: not stored"
    );

    // The second checkout sees no order and cannot refund it.
    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c2}"), &Value::Null).await;
    assert_eq!(v["status"], "awaiting_return", "{v}");
    assert!(v["subscription_url"].is_null(), "{v}");
    let (s, _, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c2}/refund"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 404);
    assert!(!env.calls().lines().any(|l| l.starts_with("seller-refund")));
    assert!(app.read(|d| d.credentials.len() == 1).await);

    // The first checkout still works, and its return page reloads.
    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c1}"), &Value::Null).await;
    assert_eq!(v["status"], "opened", "{v}");
    assert!(v["subscription_url"].is_string(), "{v}");
    let r = web::handle(app.clone(), Req::new("GET", &back, b"")).await;
    assert_eq!(r.status, 303);
    assert_eq!(app.read(|d| d.orders.len()).await, 1);
}

/// Posts the order page's receipt form.
async fn receipt_form(app: &std::sync::Arc<App>, c: &str, receipt: &str) -> (u16, String, String) {
    let body = format!(
        "c={c}&receipt={}",
        sulam_control::util::percent_encode(receipt)
    );
    let r = web::handle(
        app.clone(),
        Req::new("POST", "/order/receipt", body.as_bytes()),
    )
    .await;
    let location = r
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("location"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    (r.status, location, r.body_str())
}

const FORM: &str = "action=\"/order/receipt\"";

/// A buyer whom Eravon did not bring back pastes the receipt on the order
/// page: it is checked as the return is, and the page then shows the order.
#[tokio::test]
async fn order_page_form_accepts_a_good_receipt() {
    let env = Env::new("form-good", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(page.contains(FORM), "{page}");
    assert!(page.contains("Copy receipt"), "{page}");
    assert!(
        page.contains(&format!("<input type=\"hidden\" name=\"c\" value=\"{c}\">")),
        "{page}"
    );

    let (s, location, _) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(
        (s, location.as_str()),
        (303, format!("/order?c={c}").as_str())
    );
    assert_eq!(status(&app).await, OrderStatus::Opened);
    let h = sulam_control::util::sha256_hex(c.as_bytes());
    assert_eq!(
        app.read(|d| d.checkouts[&h].order_id.clone())
            .await
            .as_deref(),
        Some(ORDER_ID)
    );

    // Bound to a paid order: the page shows it, and no longer the form.
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(page.contains("<h1 class=\"s-ok\">Ready</h1>"), "{page}");
    assert!(page.contains("Subscription link"), "{page}");
    assert!(!page.contains(FORM), "{page}");
    // G1: the receipt's addresses are on no page.
    assert!(!page.to_ascii_lowercase().contains(&BUYER[2..]), "{page}");
}

/// A pasted text that is no receipt, or one Eravon refuses, leaves the
/// checkout unbound and shows a plain reason on the order page, which
/// keeps the form and never shows the pasted text back.
#[tokio::test]
async fn order_page_form_refuses_a_bad_receipt() {
    let env = Env::new("form-bad", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;

    let (s, _, page) = receipt_form(&app, &c, "eravon-receipt:not*base64").await;
    assert_eq!(s, 400, "{page}");
    assert!(page.contains("This is not an Eravon receipt."), "{page}");
    assert!(page.contains(FORM), "{page}");
    assert!(!page.contains("not*base64"), "{page}");
    assert!(!env.calls().contains("seller-receipt-paste"));

    env.answer(
        "seller-receipt-paste",
        &json!({"ok": false, "reason": "E_V_DOWN", "downToken": "E_WATCH_BIND", "detail": "x"}),
        1,
    );
    let r = receipt(TERMS, BUYER);
    let (s, _, page) = receipt_form(&app, &c, &r).await;
    assert_eq!(s, 400, "{page}");
    assert!(
        page.contains("Eravon did not accept this receipt for this shop."),
        "{page}"
    );
    assert!(page.contains(FORM), "{page}");
    assert!(!page.contains(&r), "{page}");
    assert!(!page.to_ascii_lowercase().contains(&BUYER[2..]), "{page}");

    assert!(app.read(|d| d.orders.is_empty()).await);
    let h = sulam_control::util::sha256_hex(c.as_bytes());
    assert!(
        !app.read(|d| d.checkouts.contains_key(&h)).await,
        "unbound: not stored"
    );

    // An unknown checkout gets no order page.
    let (s, _, page) = receipt_form(&app, "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", &r).await;
    assert_eq!(s, 404);
    assert!(page.contains("No such order."), "{page}");
}

/// The form refuses a receipt whose order is bound to another checkout, as
/// `POST /api/receipt` does: the second page gets no access to the order.
#[tokio::test]
async fn order_page_form_refuses_a_receipt_of_another_checkout() {
    let env = Env::new("form-owner", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c1 = checkout(&app).await;
    let (s, _, _) = call(
        &app,
        "GET",
        &paid_url(&c1, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 303);
    assert_eq!(status(&app).await, OrderStatus::Opened);

    let c2 = checkout(&app).await;
    let (s, _, page) = receipt_form(&app, &c2, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 409, "{page}");
    assert!(
        page.contains("This receipt belongs to another order page."),
        "{page}"
    );
    assert!(!page.contains("Subscription link"), "{page}");
    assert!(page.contains(FORM), "{page}");
    let h1 = sulam_control::util::sha256_hex(c1.as_bytes());
    let h2 = sulam_control::util::sha256_hex(c2.as_bytes());
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].checkout.clone()).await,
        Some(h1)
    );
    assert!(
        !app.read(|d| d.checkouts.contains_key(&h2)).await,
        "unbound: not stored"
    );
}

/// "Payment not confirmed" says where Eravon gives the receipt and leads
/// to the order page, which has the form to paste it.
#[tokio::test]
async fn payment_not_confirmed_says_where_the_receipt_is() {
    let env = Env::new("not-confirmed", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    let (s, _, t) = call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "1"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 400);
    assert!(t.contains("Payment not confirmed yet"), "{t}");
    assert!(
        t.contains("open <strong>Orders</strong>, click this order, and press <strong>Copy receipt</strong> on its <strong>Overview</strong>"),
        "{t}"
    );
    assert!(
        t.contains(&format!(
            "<a href=\"/order?c={c}&amp;lang=en\">Back to the order</a>"
        )),
        "{t}"
    );
    assert!(
        t.contains("This payment is on another chain than this shop's."),
        "{t}"
    );
}

/// An unbound checkout of a plan whose open window is not recorded (a
/// control.json from before `open_window_secs`) lives for the window step 7
/// sets plus a day (3 days): until then housekeeping keeps it and a receipt
/// is still accepted.
#[tokio::test]
async fn unbound_checkout_is_kept_for_the_open_window_plus_a_day() {
    assert_eq!(
        sulam_control::config::CHECKOUT_TTL_SECS,
        sulam_core::ERAVON_OPEN_WINDOW_SECS as i64 + 86_400
    );
    let env = Env::new("ttl-kept", true);
    assert_eq!(env.cfg.plans[0].open_window_secs, None);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    let h = sulam_control::util::sha256_hex(c.as_bytes());
    env.clock.set(T0 + 3 * 86_400);
    orders::tick_all(&app).await;
    let (s, _, _) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert_eq!(s, 200, "kept");
    let (s, location, page) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(
        (s, location.as_str()),
        (303, format!("/order?c={c}").as_str()),
        "{page}"
    );
    assert_eq!(
        app.read(|d| d.checkouts[&h].order_id.clone())
            .await
            .as_deref(),
        Some(ORDER_ID)
    );
}

/// Past the open window plus a day, a receipt is refused and housekeeping
/// deletes the unbound checkout.
#[tokio::test]
async fn unbound_checkout_is_deleted_after_the_open_window_plus_a_day() {
    let env = Env::new("ttl-gone", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    let h = sulam_control::util::sha256_hex(c.as_bytes());
    // Past the old one day, still kept.
    env.clock.set(T0 + 2 * 86_400);
    orders::tick_all(&app).await;
    let (s, _, _) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert_eq!(s, 200, "kept");
    env.clock.set(T0 + 3 * 86_400 + 1);
    let (s, _, page) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 404, "{page}");
    assert!(page.contains("the page has expired."), "{page}");
    assert!(app.read(|d| d.orders.is_empty()).await);
    orders::tick_all(&app).await;
    assert!(
        !app.read(|d| d.checkouts.contains_key(&h)).await,
        "never stored"
    );
    let (s, _, _) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert_eq!(s, 404, "expired");
}

/// A plan published with a longer open window (7 days, recorded by the
/// installer as `open_window_secs`) keeps its unbound checkouts for that
/// window plus a day: a buyer who signed on day 6 can still paste the
/// receipt on day 7, long after the 3 days of the fallback. The API and the
/// order page say so.
#[tokio::test]
async fn unbound_checkout_is_kept_for_its_plans_own_open_window() {
    let mut env = Env::new("ttl-plan", true);
    env.cfg.plans[0].open_window_secs = Some(7 * 86_400);
    env.order_ready(BUYER);
    let app = env.open();
    let (s, v, _) = call(&app, "POST", "/api/checkout", &json!({"plan": "p100"})).await;
    assert_eq!(s, 200);
    assert_eq!(v["expires_in_secs"], json!(8 * 86_400));
    let c = v["checkout"].as_str().unwrap().to_string();
    let _h = sulam_control::util::sha256_hex(c.as_bytes());
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(page.contains("deleted after 8 days"), "{page}");
    env.clock.set(T0 + 7 * 86_400);
    orders::tick_all(&app).await;
    let (s, _, _) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert_eq!(s, 200, "kept");
    let (s, location, page) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(
        (s, location.as_str()),
        (303, format!("/order?c={c}").as_str()),
        "{page}"
    );

    // Past 8 days a fresh checkout of the same plan is deleted.
    let c = checkout(&app).await;
    let h = sulam_control::util::sha256_hex(c.as_bytes());
    env.clock.set(T0 + 15 * 86_400 + 1);
    orders::tick_all(&app).await;
    assert!(
        !app.read(|d| d.checkouts.contains_key(&h)).await,
        "never stored"
    );
    let (s, _, _) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert_eq!(s, 404, "expired");
}

/// A shorter window shortens the lifetime too: a checkout of a plan whose
/// offer has a 1-hour window is gone after 25 hours, and a receipt for it
/// is refused.
#[tokio::test]
async fn unbound_checkout_of_a_short_window_plan_is_deleted_sooner() {
    let mut env = Env::new("ttl-short", true);
    env.cfg.plans[0].open_window_secs = Some(3_600);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(page.contains("deleted after 25 hours"), "{page}");
    env.clock.set(T0 + 25 * 3_600 + 1);
    let (s, _, page) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 404, "{page}");
    assert!(app.read(|d| d.orders.is_empty()).await);
}

#[tokio::test]
async fn order_found_without_receipt_waits_for_a_plan() {
    let env = Env::new("found", true);
    env.order_ready(BUYER);
    env.answer(
        "seller-order-list",
        &json!({"ok": true, "agreement": "single", "count": 1, "foreign": 0, "rows": [
            {"record": ORDER_ID, "instance": INSTANCE, "caseId": CASE, "state": "awaitDeploy", "deadline": 0, "buyer": BUYER, "chainId": 11155111}]}),
        0,
    );
    let app = env.open();
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Flagged);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].flag.clone())
            .await
            .as_deref(),
        Some("plan_unknown")
    );
    assert!(orders::decide(&app, ORDER_ID, true, None).await.is_err());
    orders::decide(&app, ORDER_ID, true, Some("p100"))
        .await
        .unwrap();
    assert_eq!(status(&app).await, OrderStatus::Opened);
}

#[tokio::test]
async fn signin_is_a_stub() {
    let env = Env::new("signin", true);
    let app = env.open();
    let (s, v, _) = call(&app, "POST", "/api/signin", &json!({})).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (501, Some("wallet_signin_not_implemented"))
    );
    let (s, v, _) = call(&app, "GET", "/api/plans", &Value::Null).await;
    assert_eq!(s, 200);
    assert_eq!(v["plans"][0]["trial_cap_bytes"], json!(PLAN_BYTES / 10));
}

/// A delivered order whose buyer asked for a refund, with `seller-refund`
/// answering `sent` (mined if `mined`).
async fn refund_asked(env: &Env, mined: bool) -> (std::sync::Arc<sulam_control::app::App>, String) {
    env.order_ready(BUYER);
    let app = env.open();
    let c = opened_order(env, &app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    env.show("awaitConfirm", T0 + 3 * 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    let mut sent = sent_answer("refund", "0xref");
    if !mined {
        sent["receipt"] = json!({"waited": false});
    }
    env.answer(&format!("seller-refund@{INSTANCE}"), &sent, 0);
    let (s, v, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c}/refund"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 200, "{v}");
    (app, c)
}

async fn queued(app: &sulam_control::app::App) -> Vec<Value> {
    let q = sulam_control::admin::run(app, sulam_control::admin::Cmd::Queue).await;
    q["orders"].as_array().unwrap().clone()
}

/// The queue says when Eravon's order list has no log service, by host only,
/// and stops saying it after a good read. The other fields stay.
#[tokio::test]
async fn the_queue_warns_while_no_log_service_answers() {
    use sulam_control::admin::{Cmd, run};
    let env = Env::new("log-services", true);
    let app = env.open();
    let good = json!({"ok": true, "rows": [], "count": 0});
    env.answer("seller-order-list", &good, 0);
    orders::tick_all(&app).await;
    let before = run(&app, Cmd::Queue).await;
    assert_eq!(before["log_services"], json!({"orders_read": true}));
    let down = json!({"ok": false, "reason": "E_V_DOWN", "downToken": "E_CHAIN_LOG_INDEX",
        "detail": "x:https://a.example/TOKEN HTTP 500"});
    env.answer("seller-order-list", &down, 4);
    orders::tick_all(&app).await;
    let q = run(&app, Cmd::Queue).await;
    let l = &q["log_services"];
    assert_eq!(l["orders_read"], false);
    assert_eq!(l["failed"]["hosts"], json!(["https://a.example"]));
    assert!(!q.to_string().contains("TOKEN"), "{q}");
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&q), keys(&before));
    env.answer("seller-order-list", &good, 0);
    orders::tick_all(&app).await;
    let q = run(&app, Cmd::Queue).await;
    assert_eq!(q["log_services"], json!({"orders_read": true}));
}

/// A refund sent but not waited for (`receipt.waited` false) does not end
/// the order (E4 of the 2026-12-18 review): it keeps the last state read
/// and ends once the chain says `refunded`.
#[tokio::test]
async fn unmined_refund_ends_only_once_on_chain() {
    let env = Env::new("refund-unmined", true);
    let (app, _) = refund_asked(&env, false).await;
    assert_eq!(status(&app).await, OrderStatus::RefundRequested);
    assert_eq!(note(&app).await, "refund_sent");
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].eravon_state.clone()).await,
        "awaitConfirm"
    );
    assert!(queued(&app).await.is_empty(), "not for the operator yet");
    // A pass soon after: the chain still reads awaitConfirm; not sent again.
    orders::tick_all(&app).await;
    assert_eq!(env.calls().matches("seller-refund").count(), 1);
    env.show("refunded", 0);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
}

/// A refund still not on chain after REFUND_RETRY_SECS is stuck: it shows
/// in the queue and is sent again.
#[tokio::test]
async fn a_stuck_refund_is_queued_and_sent_again() {
    let env = Env::new("refund-stuck", true);
    let (app, _) = refund_asked(&env, false).await;
    env.clock.set(env.clock.now() + orders::REFUND_RETRY_SECS);
    orders::tick_all(&app).await;
    assert_eq!(env.calls().matches("seller-refund").count(), 2);
    assert_eq!(status(&app).await, OrderStatus::RefundRequested);
    assert_eq!(note(&app).await, "refund_stuck");
    let q = queued(&app).await;
    assert_eq!(q.len(), 1);
    assert_eq!(q[0]["note"], "refund_stuck");
    env.show("refunded", 0);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
}

/// The refund is on chain but the push to the buyer's refund address
/// failed: the order waits as RefundOwed, in the queue, and the page tells
/// the buyer to take the money back; once it has left the contract the
/// order ends as Refunded.
#[tokio::test]
async fn a_refund_left_in_the_contract_is_shown_until_taken_back() {
    let env = Env::new("refund-owed", true);
    env.chain.state.lock().unwrap().owed = 5_000_000;
    let (app, c) = refund_asked(&env, true).await;
    assert_eq!(status(&app).await, OrderStatus::RefundOwed);
    assert_eq!(note(&app).await, "refund_owed");
    let q = queued(&app).await;
    assert_eq!((q.len(), q[0]["status"].as_str()), (1, Some("refund_owed")));
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(page.contains("Take back"), "{page}");
    assert!(
        page.contains("waits for you in this order's escrow contract"),
        "{page}"
    );
    assert!(
        !page.contains(&REFUND_TO[2..]),
        "G1: no refund address on the page"
    );
    let file = std::fs::read_to_string(env.cfg.state_dir.join("state.json")).unwrap();
    assert!(
        !file.contains(&REFUND_TO[2..]),
        "the refund address is not stored"
    );

    // Not read again before REFUND_RETRY_SECS.
    orders::tick_all(&app).await;
    let asked = env.chain.asked().len();
    orders::tick_all(&app).await;
    assert_eq!(env.chain.asked().len(), asked);
    assert_eq!(status(&app).await, OrderStatus::RefundOwed);
    // The plan's end does not turn it into an expired subscription.
    env.clock.set(env.clock.now() + 400 * 86_400);
    orders::expire(&app).await;
    assert_eq!(status(&app).await, OrderStatus::RefundOwed);
    // Read again: now nothing is owed.
    env.chain.state.lock().unwrap().owed = 0;
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert!(queued(&app).await.is_empty());
}

/// What the contract owes could not be read: the order does not end as
/// Refunded; it waits as RefundOwed (note refund_unread) and is read again.
#[tokio::test]
async fn an_unread_refund_is_read_again() {
    let env = Env::new("refund-unread", true);
    let (app, c) = refund_asked(&env, false).await;
    env.chain.state.lock().unwrap().down = true;
    env.show("refunded", 0);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::RefundOwed);
    assert_eq!(note(&app).await, "refund_unread");
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(page.contains("Refund on chain"), "{page}");
    assert!(!page.contains("Take back"), "{page}");
    env.chain.state.lock().unwrap().down = false;
    env.clock.set(env.clock.now() + orders::REFUND_RETRY_SECS);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
}

/// T1 (nothing delivered in time): the chain reads `refunded` after
/// `advance`, but the push to the buyer failed. The order waits as
/// RefundOwed, in the queue, and the page says to take it back; it ends
/// once the money has left the contract (E4, the DeliveryLapsed part).
#[tokio::test]
async fn a_t1_refund_left_in_the_contract_waits_until_taken_back() {
    let env = Env::new("t1-owed", true);
    env.chain.state.lock().unwrap().owed = 5_000_000;
    env.order_ready(BUYER);
    let app = env.open();
    let c = opened_order(&env, &app, (json!({"ok": false}), 3)).await;
    env.answer(
        &format!("seller-advance@{INSTANCE}@send"),
        &sent_answer("advance", "0xad"),
        0,
    );
    env.clock.set(T0 + 86400 + 1);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::DeliveryLapsed);

    env.show("refunded", T0 + 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::RefundOwed);
    assert_eq!(note(&app).await, "refund_owed");
    let q = queued(&app).await;
    assert_eq!(q.len(), 1, "{q:?}");
    assert_eq!(q[0]["status"], "refund_owed");
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(page.contains("Take back"), "{page}");

    env.chain.state.lock().unwrap().owed = 0;
    env.clock.set(env.clock.now() + orders::REFUND_RETRY_SECS);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert!(queued(&app).await.is_empty());
}

/// The judge never accepted: `seller-refund` was mined, but the push to
/// the buyer failed. The order does not end as Refunded while the money
/// waits in the contract (E4, the judge-never-accepted part).
#[tokio::test]
async fn an_accept_overdue_refund_left_in_the_contract_waits_until_taken_back() {
    let env = Env::new("accept-overdue-owed", true);
    env.chain.state.lock().unwrap().owed = 5_000_000;
    env.order_ready(BUYER);
    let app = env.open();
    let c = opened_awaiting_accept(&env, &app).await;
    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &sent_answer("refund", "0xref"),
        0,
    );
    env.show("acceptOverdue", T0 + 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::RefundOwed);
    assert_eq!(note(&app).await, "refund_owed");
    assert_eq!(queued(&app).await.len(), 1);
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(page.contains("Take back"), "{page}");
    assert!(!page.contains(&REFUND_TO[2..]), "G1");

    // Read again after REFUND_RETRY_SECS: taken back, so it ends; no
    // second refund is sent.
    env.chain.state.lock().unwrap().owed = 0;
    env.clock.set(env.clock.now() + orders::REFUND_RETRY_SECS);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert_eq!(refund_calls(&env), 1);
}

/// The buyer confirms in the Eravon app: the server sees `completed` with a
/// `Confirmed` event and keeps its transaction as `confirm_tx`.
#[tokio::test]
async fn confirm_in_eravon_records_the_confirm_tx() {
    let env = Env::new("confirm-tx", true);
    env.order_ready(BUYER);
    let app = env.open();
    opened_order(&env, &app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    env.show("awaitConfirm", T0 + 3 * 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    env.show_with(
        "completed",
        0,
        json!([{"name": "DeliveryClaimed", "tx": "0xc1"},
               {"name": "Confirmed", "tx": "0xc0f1"},
               {"name": "Closed", "tx": "0xc0f1"}]),
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Unlocked);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].confirm_tx.clone())
            .await
            .as_deref(),
        Some("0xc0f1")
    );
}

/// Before payment the order page and its API offer the pay link: the
/// plan's Eravon link as `eravon://launch`, returning to `/paid` with this
/// checkout.
#[tokio::test]
async fn unpaid_order_page_offers_the_pay_link() {
    use base64::Engine as _;
    let env = Env::new("pay-link", true);
    let app = env.open();
    let c = checkout(&app).await;
    let (s, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(s, 200);
    assert_eq!(v["status"], "awaiting_return");
    let pay = v["pay_url"].as_str().unwrap().to_string();
    assert!(pay.starts_with("eravon://launch?e="), "{pay}");
    let back = pay.split("&back=").nth(1).unwrap();
    let back = String::from_utf8(
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(back)
            .unwrap(),
    )
    .unwrap();
    assert!(back.ends_with(&format!("/paid?c={c}")), "{back}");
    let (s, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert_eq!(s, 200);
    assert!(page.contains("Pay in the Eravon app"), "{page}");
    assert!(page.contains(&pay.replace('&', "&amp;")), "{page}");
}

/// The home page's Buy button: a form that makes a checkout and opens its
/// order page, which offers the pay link. An unknown plan is refused.
#[tokio::test]
async fn buy_button_opens_an_order_page_with_the_pay_link() {
    let env = Env::new("buy", true);
    let app = env.open();
    let (s, _, home) = call(&app, "GET", "/", &Value::Null).await;
    assert_eq!(s, 200);
    assert!(
        home.contains(r#"action="/buy""#) && home.contains(r#"value="p100""#),
        "{home}"
    );
    // Finding 3: Buy writes nothing; the secret carries the plan.
    let before = std::fs::read(app.store_path()).unwrap();
    let r = web::handle(app.clone(), Req::new("POST", "/buy", b"plan=p100")).await;
    assert_eq!(r.status, 303);
    let loc = r
        .headers
        .iter()
        .find(|(k, _)| k == "location")
        .map(|(_, v)| v.clone())
        .unwrap();
    assert!(loc.starts_with("/order?c="), "{loc}");
    assert_eq!(std::fs::read(app.store_path()).unwrap(), before);
    let (s, _, page) = call(&app, "GET", &loc, &Value::Null).await;
    assert_eq!(s, 200);
    assert!(page.contains("Pay in the Eravon app"), "{page}");
    assert!(
        page.contains("<strong>Bookmark this page.</strong>")
            && page.contains("the shop cannot send it again"),
        "{page}"
    );
    let r = web::handle(app.clone(), Req::new("POST", "/buy", b"plan=nope")).await;
    assert_eq!(r.status, 404);
    assert_eq!(std::fs::read(app.store_path()).unwrap(), before);
}

/// docs/design/control.md#plans: a plan taken out of `sulam.toml` stays in
/// the config as not for sale. The shop lists only plans for sale, in config
/// order, and refuses a checkout for the other one; an order for it, from a
/// checkout made while it was for sale, is still matched by its terms hash,
/// capped and released.
#[tokio::test]
async fn a_plan_no_longer_for_sale_is_not_sold_but_its_orders_are_served() {
    let mut env = Env::new("retired", true);
    env.order_ready(BUYER);
    env.cfg.plans.push(Plan {
        id: "p1".into(),
        title: "1 GB / 30 days".into(),
        bytes: 1024 * 1024 * 1024,
        days: 30,
        price: "5 USDC".into(),
        link: "eravon://open?e=BBBB".into(),
        terms_hashes: vec![format!("0x{}", "bb".repeat(32))],
        for_sale: true,
        open_window_secs: None,
        expiry: None,
        order_limit: None,
        deposit: None,
    });
    env.cfg.plans.push(Plan {
        id: "p2".into(),
        title: "2 GB / 30 days".into(),
        bytes: 2 * 1024 * 1024 * 1024,
        days: 30,
        price: "6 USDC".into(),
        link: "eravon://open?e=CCCC".into(),
        terms_hashes: vec![format!("0x{}", "dd".repeat(32))],
        for_sale: true,
        open_window_secs: None,
        expiry: None,
        order_limit: None,
        deposit: None,
    });
    // A buyer pressed Buy while p100 was for sale ...
    let c = checkout(&env.open()).await;
    // ... then the operator took it out of sulam.toml.
    env.cfg.plans[0].for_sale = false;
    let app = env.open();

    let (s, _, home) = call(&app, "GET", "/", &Value::Null).await;
    assert_eq!(s, 200);
    assert!(!home.contains(r#"value="p100""#), "{home}");
    let (p1, p2) = (
        home.find(r#"value="p1""#).expect("p1 listed"),
        home.find(r#"value="p2""#).expect("p2 listed"),
    );
    assert!(p1 < p2, "config order: {home}");
    let (_, v, _) = call(&app, "GET", "/api/plans", &Value::Null).await;
    let ids: Vec<_> = v["plans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, ["p1", "p2"]);

    let before = app.read(|d| d.checkouts.len()).await;
    let r = web::handle(app.clone(), Req::new("POST", "/buy", b"plan=p100")).await;
    assert_eq!(r.status, 404);
    let (s, v, _) = call(&app, "POST", "/api/checkout", &json!({"plan": "p100"})).await;
    assert_eq!((s, v["error"].as_str()), (404, Some("unknown_plan")));
    assert_eq!(app.read(|d| d.checkouts.len()).await, before);
    let r = web::handle(app.clone(), Req::new("POST", "/buy", b"plan=p1")).await;
    assert_eq!(r.status, 303);

    // The order paid through p100's offer: matched, capped, delivered, released.
    let (s, _, _) = call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 303);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].plan_id.clone())
            .await
            .as_deref(),
        Some("p100")
    );
    assert_eq!(status(&app).await, OrderStatus::Opened);
    assert_eq!(cap(&app).await, Some(PLAN_BYTES / 10), "trial cap is 10%");
    env.show("awaitDelivery", T0 + 86400);
    env.answer(
        &format!("seller-claim@{INSTANCE}"),
        &sent_answer("claimDelivery", "0xc1"),
        0,
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(v["plan"]["id"], "p100");
    env.show("completed", T0 + 3 * 86400);
    env.clock.set(T0 + 3 * 86400 + 1);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Unlocked);
    assert_eq!(cap(&app).await, Some(PLAN_BYTES));
}

/// A dispute open in Eravon: the page offers neither Refund nor Keep and
/// unlock, and both requests are refused with the credential kept. The
/// contract refuses a seller refund while the ruling window runs.
#[tokio::test]
async fn no_refund_or_keep_during_a_dispute() {
    let env = Env::new("dispute", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = opened_order(&env, &app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    env.show("awaitConfirm", T0 + 3 * 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    env.show("disputed", T0 + 4 * 86400);
    orders::tick_all(&app).await;
    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(v["in_dispute"], true, "{v}");
    assert_eq!(v["can_refund"], false, "{v}");
    assert_eq!(v["can_keep"], false, "{v}");
    assert!(v["subscription_url"].is_string(), "service continues: {v}");
    let (s, v, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c}/refund"),
        &Value::Null,
    )
    .await;
    assert_eq!((s, v["error"].as_str()), (409, Some("in_dispute")));
    let (s, v, _) = call(&app, "POST", &format!("/api/orders/{c}/keep"), &Value::Null).await;
    assert_eq!((s, v["error"].as_str()), (409, Some("in_dispute")));
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    assert!(
        app.read(|d| d.credentials.len() == 1 && d.tombstones.is_empty())
            .await
    );
    assert!(!env.calls().lines().any(|l| l.starts_with("seller-refund")));
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(page.contains("A dispute is open"), "{page}");
    assert!(!page.contains(r#"action="/order/refund""#), "{page}");
    assert!(!page.contains("<h3>Keep and unlock</h3>"), "{page}");
    let r = web::handle(
        app.clone(),
        Req::new("POST", "/order/refund", format!("c={c}").as_bytes()),
    )
    .await;
    assert_eq!(r.status, 409);
    assert!(
        String::from_utf8_lossy(&r.body)
            .contains("A dispute is open in Eravon. The judge decides."),
    );
    assert!(!env.calls().lines().any(|l| l.starts_with("seller-refund")));
}

/// Dispute tests run one at a time, so the log lines each one checks are
/// its own (the log capture is shared by the whole test binary).
static DISPUTES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn dispute_log() -> &'static std::sync::Arc<std::sync::Mutex<Vec<u8>>> {
    static LOG: std::sync::OnceLock<std::sync::Arc<std::sync::Mutex<Vec<u8>>>> =
        std::sync::OnceLock::new();
    LOG.get_or_init(sulam_control::log::capture)
}

/// Log lines about closed disputes written so far.
fn dispute_lines() -> Vec<String> {
    let b = dispute_log().lock().unwrap().clone();
    String::from_utf8_lossy(&b)
        .lines()
        .filter(|l| l.contains("dispute closed"))
        .map(String::from)
        .collect()
}

/// Delivered, then disputed in Eravon. Returns the checkout.
async fn disputed_order(env: &Env, app: &std::sync::Arc<App>) -> String {
    let c = opened_order(env, app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    env.show("awaitConfirm", T0 + 3 * 86400);
    orders::tick_all(app).await;
    assert_eq!(status(app).await, OrderStatus::Delivered);
    env.show("disputed", T0 + 4 * 86400);
    orders::tick_all(app).await;
    assert_eq!(cap(app).await, Some(PLAN_BYTES / 10));
    c
}

/// `detail.record` of a case the judge ruled and closed (fake hashes).
fn ruled_record() -> Value {
    json!([{"name": "Opened", "tx": "0xd0"},
           {"name": "DeliveryClaimed", "tx": "0xc1"},
           {"name": "Disputed", "tx": "0xd1"},
           {"name": "Ruled", "tx": "0xd2"},
           {"name": "Closed", "tx": "0xd2"}])
}

/// A second pass after the outcome changes nothing and logs nothing.
async fn second_pass_changes_nothing(env: &Env, app: &std::sync::Arc<App>) {
    let before = app.read(|d| serde_json::to_string(d).unwrap()).await;
    let lines = dispute_lines().len();
    let shows = env.calls().matches("seller-order-show").count();
    orders::tick_all(app).await;
    orders::tick_all(app).await;
    assert_eq!(
        app.read(|d| serde_json::to_string(d).unwrap()).await,
        before
    );
    assert_eq!(dispute_lines().len(), lines, "{:?}", dispute_lines());
    assert_eq!(
        env.calls().matches("seller-order-show").count(),
        shows,
        "a closed outcome is not read again"
    );
}

/// The judge gave the buyer everything (`stage()` buyerBps 10000): the
/// credential is revoked and the order ends as refunded, as after a seller
/// refund. `detail.fee.split.seller` is nonzero (the seller's own deposit
/// coming back) and must not count as a paid share.
#[tokio::test]
async fn dispute_ruled_for_the_buyer_refunds() {
    let _one = DISPUTES.lock().await;
    let env = Env::new("dispute-buyer", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = disputed_order(&env, &app).await;
    let file = app.delivery_dir(ORDER_ID).join("subscription.txt");
    assert!(file.exists());
    let lines = dispute_lines().len();

    env.chain.stage(true, 10_000);
    env.show_fee("ruled", 0, ruled_record(), fee(Some("5010500")));
    orders::tick_all(&app).await;
    assert!(env.chain.asked().contains(&"eth_call".to_string()));
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert!(
        app.read(|d| d.credentials.is_empty() && d.tombstones.len() == 1)
            .await
    );
    assert!(!file.exists(), "link file deleted");
    assert!(!app.delivery_dir(ORDER_ID).exists());
    assert!(app.read(|d| d.orders[ORDER_ID].buyer_key.is_none()).await);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].dispute_tx.clone())
            .await
            .as_deref(),
        Some("0xd2")
    );
    assert!(!env.calls().lines().any(|l| l.starts_with("seller-refund")));
    assert_eq!(
        dispute_lines()[lines..],
        ["sulam-control: dispute closed; buyer refunded in full"]
    );

    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(v["status"], "refunded", "{v}");
    assert_eq!(v["can_refund"], false, "{v}");
    assert_eq!(v["can_keep"], false, "{v}");
    assert_eq!(v["in_dispute"], false, "{v}");
    assert!(v["subscription_url"].is_null(), "{v}");
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(
        page.contains(r#"<h1 class="s-off">Refunded</h1>"#),
        "{page}"
    );
    assert!(!page.contains(r#"action="/order/refund""#), "{page}");
    assert!(!page.contains("<h3>Keep and unlock</h3>"), "{page}");
    assert!(!page.contains("A dispute is open"), "{page}");

    second_pass_changes_nothing(&env, &app).await;
}

/// The seller got the whole price (`stage()` buyerBps 0): the cap lifts to
/// the full plan, as after Keep and unlock. A `split.seller` of 0 in
/// Eravon's answer is ignored.
#[tokio::test]
async fn dispute_ruled_for_the_seller_unlocks() {
    let _one = DISPUTES.lock().await;
    let env = Env::new("dispute-seller", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = disputed_order(&env, &app).await;
    let lines = dispute_lines().len();

    env.chain.stage(true, 0);
    env.show_fee("ruled", 0, ruled_record(), fee(Some("0")));
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Unlocked);
    assert_eq!(cap(&app).await, Some(PLAN_BYTES));
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].dispute_tx.clone())
            .await
            .as_deref(),
        Some("0xd2")
    );
    assert!(app.delivery_dir(ORDER_ID).join("subscription.txt").exists());
    assert_eq!(
        dispute_lines()[lines..],
        ["sulam-control: dispute closed; cap lifted to the full plan"]
    );
    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(v["status"], "unlocked", "{v}");
    assert_eq!(v["can_refund"], false, "{v}");
    assert_eq!(v["can_keep"], false, "{v}");
    assert!(v["subscription_url"].is_string(), "{v}");
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(!page.contains("The dispute was settled"), "{page}");
    assert!(!page.contains("A dispute is open"), "{page}");

    second_pass_changes_nothing(&env, &app).await;
}

/// The buyer got 40% of the price back (`stage()` buyerBps 4000), the
/// seller 60%: the buyer keeps 60% of the plan's traffic until the
/// subscription expires, and can no longer refund.
#[tokio::test]
async fn dispute_ruled_in_part_sets_a_share_of_the_plan() {
    let _one = DISPUTES.lock().await;
    let env = Env::new("dispute-part", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = disputed_order(&env, &app).await;
    let expires = app
        .read(|d| {
            let id = d.orders[ORDER_ID].credential_id.clone().unwrap();
            d.credentials[&id].expires_at
        })
        .await;
    let lines = dispute_lines().len();

    env.chain.stage(true, 4_000);
    env.show_fee("ruled", 0, ruled_record(), fee(Some("5010500")));
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Unlocked);
    assert_eq!(cap(&app).await, Some(PLAN_BYTES / 100 * 60));
    assert_eq!(
        app.read(|d| {
            let id = d.orders[ORDER_ID].credential_id.clone().unwrap();
            d.credentials[&id].expires_at
        })
        .await,
        expires,
        "expiry unchanged"
    );
    assert_eq!(
        dispute_lines()[lines..],
        ["sulam-control: dispute closed; cap set to 60% of the plan"]
    );
    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(v["status"], "unlocked", "{v}");
    assert_eq!(v["dispute_closed"], true, "{v}");
    assert_eq!(v["cap_bytes"], PLAN_BYTES / 100 * 60, "{v}");
    assert_eq!(v["can_refund"], false, "{v}");
    assert_eq!(v["can_keep"], false, "{v}");
    let (s, v, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c}/refund"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (409, Some("refund_window_closed"))
    );
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(
        page.contains("The dispute was settled: your plan now has 60 GB.</p>"),
        "{page}"
    );
    assert!(!page.contains(r#"action="/order/refund""#), "{page}");
    assert!(!page.contains("<h3>Keep and unlock</h3>"), "{page}");

    second_pass_changes_nothing(&env, &app).await;
}

/// A settlement the buyer signed is handled as a ruling: buyerBps 8000
/// leaves the seller 20%, and the buyer 20% of the plan.
#[tokio::test]
async fn dispute_settled_is_handled_as_a_ruling() {
    let _one = DISPUTES.lock().await;
    let env = Env::new("dispute-settled", true);
    env.order_ready(BUYER);
    let app = env.open();
    disputed_order(&env, &app).await;
    env.chain.stage(true, 8_000);
    env.show_fee(
        "settled",
        0,
        json!([{"name": "Disputed", "tx": "0xd1"}, {"name": "Closed", "tx": "0xd3"}]),
        fee(Some("5010500")),
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Unlocked);
    assert_eq!(cap(&app).await, Some(PLAN_BYTES / 5));
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].dispute_tx.clone())
            .await
            .as_deref(),
        Some("0xd3"),
        "no Ruled event: the Closed transaction"
    );
    second_pass_changes_nothing(&env, &app).await;
}

/// A plan signed again on Eravon's new contract: the shop gives the new
/// link, and an order paid on the earlier offer is still delivered, under
/// the same plan.
#[tokio::test]
async fn an_order_on_the_plans_earlier_offer_is_still_delivered() {
    let mut env = Env::new("earlier-offer", true);
    let plan = &mut env.cfg.plans[0];
    plan.terms_hashes
        .insert(0, format!("0x{}", "ab".repeat(32)));
    let id = plan.id.clone();
    env.order_ready(BUYER);
    let app = env.open();
    // The receipt names the terms of the earlier offer.
    opened_order(&env, &app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    let plan = app.read(|d| d.orders[ORDER_ID].plan_id.clone()).await;
    assert_eq!(plan, Some(id));
}

/// Since Eravon 0.1.6 a seller can sign a settlement with no dispute, also
/// before the delivery is claimed. The buyer has the subscription by then:
/// it gets the seller's share of the traffic, for the plan's days from when
/// the order opened. A full refund takes it away.
#[tokio::test]
async fn a_settlement_without_a_dispute_before_delivery_is_applied_once() {
    let _one = DISPUTES.lock().await;
    for (buyer_bps, want) in [(8_000, Some(20)), (0, Some(100)), (10_000, None)] {
        let env = Env::new(&format!("settled-early-{buyer_bps}"), true);
        env.order_ready(BUYER);
        let app = env.open();
        // The claim does not land: the order stays opened.
        let down = json!({"ok": false, "reason": "E_NODE", "detail": ""});
        let c = opened_order(&env, &app, (down, 4)).await;
        assert_eq!(status(&app).await, OrderStatus::Opened);
        env.chain.stage(true, buyer_bps);
        env.show_fee(
            "settled",
            0,
            json!([{"name": "Opened", "tx": "0xd0"}, {"name": "Settled", "tx": "0xd3"},
                   {"name": "Closed", "tx": "0xd3"}]),
            fee(Some("1")),
        );
        let claims = env.calls().matches("seller-claim").count();
        orders::tick_all(&app).await;
        assert_eq!(env.calls().matches("seller-claim").count(), claims);
        let cred = app
            .read(|d| {
                let id = d.orders[ORDER_ID].credential_id.clone()?;
                d.credentials.get(&id).cloned()
            })
            .await;
        let Some(pct) = want else {
            assert_eq!(status(&app).await, OrderStatus::Refunded);
            assert!(app.read(|d| d.credentials.is_empty()).await);
            continue;
        };
        assert_eq!(status(&app).await, OrderStatus::Unlocked);
        assert_eq!(cap(&app).await, Some(PLAN_BYTES / 100 * pct));
        assert_eq!(cred.unwrap().expires_at, app.now() + 30 * 86_400);
        let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
        assert_eq!(v["can_refund"], false, "{v}");
        second_pass_changes_nothing(&env, &app).await;
    }
}

/// The same after the delivery: the period that began then stays.
#[tokio::test]
async fn a_settlement_without_a_dispute_after_delivery_keeps_the_period() {
    let _one = DISPUTES.lock().await;
    let env = Env::new("settled-late", true);
    env.order_ready(BUYER);
    let app = env.open();
    opened_order(&env, &app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    let ends = || {
        app.read(|d| {
            let id = d.orders[ORDER_ID].credential_id.clone().unwrap();
            d.credentials[&id].expires_at
        })
    };
    let before = ends().await;
    assert_eq!(before, T0 + 30 * 86_400);
    env.clock.set(T0 + 86_400);
    env.chain.stage(true, 5_000);
    env.show_fee(
        "settled",
        0,
        json!([{"name": "DeliveryClaimed", "tx": "0xc1"}, {"name": "Settled", "tx": "0xd3"},
               {"name": "Closed", "tx": "0xd3"}]),
        fee(Some("1")),
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Unlocked);
    assert_eq!(cap(&app).await, Some(PLAN_BYTES / 2));
    assert_eq!(ends().await, before);
    second_pass_changes_nothing(&env, &app).await;
}

/// Ruled, but no `Closed` event yet, or the outcome cannot be read from the
/// chain (no endpoint answers, the call reverts, or `stage()` says not
/// ended): nothing changes, the buttons stay hidden, the note says why, it
/// is logged once (host only), and the next pass reads again.
#[tokio::test]
async fn dispute_ruled_without_close_or_outcome_waits() {
    let _one = DISPUTES.lock().await;
    let env = Env::new("dispute-wait", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = disputed_order(&env, &app).await;
    let lines = dispute_lines().len();
    let rev = app.read(|d| d.rev).await;
    let note = || app.read(|d| d.orders[ORDER_ID].note.to_string());
    let untouched = || async {
        assert_eq!(status(&app).await, OrderStatus::Delivered);
        assert_eq!(cap(&app).await, Some(PLAN_BYTES / 10));
        assert!(app.read(|d| d.credentials.len() == 1).await);
        assert!(app.read(|d| d.orders[ORDER_ID].dispute_tx.is_none()).await);
        assert_eq!(
            app.read(|d| d.rev).await,
            rev,
            "the credential is untouched"
        );
    };

    // No `Closed` event: the chain is not asked.
    env.chain.stage(true, 10_000);
    let mut no_close = ruled_record();
    no_close.as_array_mut().unwrap().pop();
    env.show_fee("ruled", 0, no_close, fee(Some("0")));
    orders::tick_all(&app).await;
    untouched().await;
    assert_eq!(note().await, "outcome_pending:ruled");
    assert!(!env.chain.asked().contains(&"eth_call".to_string()));
    assert_eq!(dispute_lines().len(), lines);

    // Closed, but no endpoint answers: logged once, by host only.
    env.chain.set_down(true);
    env.show_fee("ruled", 0, ruled_record(), fee(Some("0")));
    orders::tick_all(&app).await;
    orders::tick_all(&app).await;
    untouched().await;
    assert_eq!(note().await, "outcome_unread");
    let new = dispute_lines()[lines..].to_vec();
    assert_eq!(new.len(), 1, "logged once: {new:?}");
    assert!(
        new[0].contains("outcome not read") && new[0].contains("localhost:"),
        "{new:?}"
    );
    let all = String::from_utf8_lossy(&dispute_log().lock().unwrap()).to_string();
    for secret in [RPC_KEY, INSTANCE, BUYER, CASE] {
        assert!(!all.contains(secret), "{secret} in the log");
    }

    // The endpoint answers, but the call reverts, then `stage()` says the
    // case has not ended: still nothing, no new log line.
    env.chain.set_down(false);
    env.chain.state.lock().unwrap().stage = None;
    orders::tick_all(&app).await;
    env.chain.stage(false, 0);
    orders::tick_all(&app).await;
    untouched().await;
    assert_eq!(note().await, "outcome_unread");
    assert_eq!(dispute_lines().len(), lines + 1);

    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(v["can_refund"], false, "{v}");
    assert_eq!(v["can_keep"], false, "{v}");
    let (s, _, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c}/refund"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 409);
    assert!(app.read(|d| d.credentials.len() == 1).await);

    // Once the chain answers, the outcome is applied.
    env.chain.stage(true, 10_000);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert_eq!(
        dispute_lines()[lines + 1..],
        ["sulam-control: dispute closed; buyer refunded in full"]
    );
}

/// The order page's Refund button asks first, then refunds and returns to
/// the order; Keep and unlock says to confirm in the Eravon app.
#[tokio::test]
async fn order_page_refund_button_asks_then_refunds() {
    let env = Env::new("page-refund", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = opened_order(&env, &app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    env.show("awaitConfirm", T0 + 3 * 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    let until = app.read(|d| d.orders[ORDER_ID].delivered_at).await.unwrap() + 3 * 86400;

    let (s, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert_eq!(s, 200);
    assert!(page.contains("<h2>Refund window</h2>"), "{page}");
    assert!(
        page.contains(&format!(
            "Until <span class=\"num\">{} UTC</span>",
            sulam_control::util::utc_minute(until)
        )),
        "{page}"
    );
    assert!(page.contains("Capped at 10% of the plan"), "{page}");
    assert!(
        page.contains(r#"action="/order/refund""#)
            && page.contains(r#"<button class="btn2">Refund…</button>"#),
        "{page}"
    );
    assert!(page.contains("<h3>Keep and unlock</h3>"), "{page}");
    assert!(
        page.contains("<strong>Bookmark this page.</strong>"),
        "{page}"
    );
    assert!(
        page.contains("by its order number and press <strong>Confirm receipt</strong>"),
        "{page}"
    );

    // The button only asks; nothing is sent yet.
    let (s, _, ask) = call(&app, "GET", &format!("/order/refund?c={c}"), &Value::Null).await;
    assert_eq!(s, 200);
    assert!(ask.contains("Refund this order?"), "{ask}");
    assert!(ask.contains("You get 5 USDC back."), "{ask}");
    assert!(
        ask.contains(r#"method="post""#) && ask.contains("Yes, refund"),
        "{ask}"
    );
    assert!(
        ask.contains(&format!(r#"href="/order?c={c}&amp;lang=en""#)),
        "{ask}"
    );
    assert!(!env.calls().lines().any(|l| l.starts_with("seller-refund")));
    assert_eq!(status(&app).await, OrderStatus::Delivered);

    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &sent_answer("refund", "0xref"),
        0,
    );
    let r = web::handle(
        app.clone(),
        Req::new("POST", "/order/refund", format!("c={c}").as_bytes()),
    )
    .await;
    assert_eq!(r.status, 303);
    assert!(
        r.headers
            .iter()
            .any(|(k, v)| k == "location" && *v == format!("/order?c={c}"))
    );
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert!(app.read(|d| d.credentials.is_empty()).await);
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}"), &Value::Null).await;
    assert!(
        page.contains(r#"<h1 class="s-off">Refunded</h1>"#),
        "{page}"
    );
    assert!(!page.contains(r#"action="/order/refund""#), "{page}");
    assert!(!page.contains("<h3>Keep and unlock</h3>"), "{page}");

    // Asking again after the refund says so instead of offering it.
    let (s, _, again) = call(&app, "GET", &format!("/order/refund?c={c}"), &Value::Null).await;
    assert_eq!(s, 409);
    assert!(again.contains("can no longer be refunded"), "{again}");
}

/// The return address opened again without Eravon's fields (a reload, or
/// the plain back address) leads to the order page instead of an error.
#[tokio::test]
async fn paid_page_without_a_receipt_goes_to_the_order() {
    let env = Env::new("paid-plain", true);
    let app = env.open();
    let c = checkout(&app).await;
    let r = web::handle(app.clone(), Req::new("GET", &format!("/paid?c={c}"), b"")).await;
    assert_eq!(r.status, 303);
    assert!(
        r.headers
            .iter()
            .any(|(k, v)| k == "location" && *v == format!("/order?c={c}"))
    );
    assert!(app.read(|d| d.orders.is_empty()).await, "nothing accepted");
    // A malformed checkout is still refused, not redirected.
    let r = web::handle(app.clone(), Req::new("GET", "/paid?c=short", b"")).await;
    assert_eq!(r.status, 400);
}

/// Delivered, with the chain waiting for confirmation. Returns the checkout.
async fn delivered_order(env: &Env, app: &std::sync::Arc<App>) -> String {
    let c = opened_order(env, app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    env.show("awaitConfirm", T0 + 3 * 86400);
    orders::tick_all(app).await;
    assert_eq!(status(app).await, OrderStatus::Delivered);
    c
}

fn refund_calls(env: &Env) -> usize {
    env.calls()
        .lines()
        .filter(|l| l.starts_with("seller-refund"))
        .count()
}

/// Asks for a refund on the API; answers (status, error code).
async fn ask_refund(app: &std::sync::Arc<App>, c: &str) -> (u16, Option<String>) {
    let (s, v, _) = call(
        app,
        "POST",
        &format!("/api/orders/{c}/refund"),
        &Value::Null,
    )
    .await;
    (s, v["error"].as_str().map(String::from))
}

/// The buyer confirmed in Eravon a moment before asking here (the server
/// had not read it yet): a seller refund cannot succeed, so the request is
/// refused and the credential kept. The next pass unlocks the plan.
#[tokio::test]
async fn refund_after_a_confirm_on_chain_is_refused_up_front() {
    let env = Env::new("refund-completed", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = delivered_order(&env, &app).await;
    env.show_with("completed", 0, json!([{"name": "Confirmed", "tx": "0xcf"}]));
    assert_eq!(
        ask_refund(&app, &c).await,
        (409, Some("not_refundable".into()))
    );
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    assert!(
        app.read(|d| d.credentials.len() == 1 && d.tombstones.is_empty())
            .await
    );
    assert!(app.delivery_dir(ORDER_ID).join("subscription.txt").exists());
    assert_eq!(refund_calls(&env), 0);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Unlocked);
    assert_eq!(cap(&app).await, Some(PLAN_BYTES));
}

/// A dispute opened in Eravon that the server had not read yet: refused as
/// in dispute, the credential kept.
#[tokio::test]
async fn refund_after_a_dispute_on_chain_is_refused_up_front() {
    let env = Env::new("refund-disputed", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = delivered_order(&env, &app).await;
    env.show("disputed", T0 + 4 * 86400);
    assert_eq!(ask_refund(&app, &c).await, (409, Some("in_dispute".into())));
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    assert!(
        app.read(|d| d.credentials.len() == 1 && d.tombstones.is_empty())
            .await
    );
    assert_eq!(refund_calls(&env), 0);
    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(v["in_dispute"], true, "{v}");
    assert!(v["subscription_url"].is_string(), "service continues: {v}");
}

/// A refund asked for while the chain allowed it; `seller-refund` is
/// refused (a dispute got there first). Returns the checkout.
async fn refund_overtaken(env: &Env, app: &std::sync::Arc<App>) -> String {
    let c = delivered_order(env, app).await;
    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &json!({"ok": false, "reason": "E_REVERT", "detail": "WrongPhase"}),
        1,
    );
    assert_eq!(ask_refund(app, &c).await, (200, None));
    assert_eq!(status(app).await, OrderStatus::RefundRequested);
    assert!(app.read(|d| d.credentials.is_empty()).await);
    assert_eq!(refund_calls(env), 1);
    c
}

/// Refund asked for, then the case was ruled for the buyer (buyerBps 10000):
/// the ruling ends the order as refunded, without more `seller-refund`.
#[tokio::test]
async fn refund_requested_then_ruled_for_the_buyer_ends_refunded() {
    let _one = DISPUTES.lock().await;
    let env = Env::new("refund-ruled-buyer", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = refund_overtaken(&env, &app).await;

    env.show("disputed", T0 + 4 * 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::RefundRequested);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].note.to_string()).await,
        "refund_waits_dispute:disputed"
    );
    assert_eq!(refund_calls(&env), 1, "no refund sent during a dispute");

    env.chain.stage(true, 10_000);
    env.show_fee("ruled", 0, ruled_record(), fee(Some("5010500")));
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].dispute_tx.clone())
            .await
            .as_deref(),
        Some("0xd2")
    );
    assert!(app.read(|d| d.orders[ORDER_ID].buyer_key.is_none()).await);
    assert!(app.read(|d| d.credentials.is_empty()).await);
    orders::tick_all(&app).await;
    assert_eq!(refund_calls(&env), 1);
    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(v["status"], "refunded", "{v}");
}

/// Refund asked for (credential revoked), then a ruling paid the seller a
/// share. Access is not given back by itself: the order waits for the
/// operator, and nothing more is sent.
#[tokio::test]
async fn refund_requested_then_ruled_with_a_seller_share_waits_for_the_operator() {
    let _one = DISPUTES.lock().await;
    let env = Env::new("refund-ruled-share", true);
    env.order_ready(BUYER);
    let app = env.open();
    refund_overtaken(&env, &app).await;
    let operator_lines = || {
        let b = dispute_log().lock().unwrap().clone();
        String::from_utf8_lossy(&b)
            .lines()
            .filter(|l| l.contains("ruling_after_refund_request"))
            .count()
    };
    let before = operator_lines();

    // buyerBps 4000: the seller has 60%. A split.seller of 0 is ignored.
    env.chain.stage(true, 4_000);
    env.show_fee("ruled", 0, ruled_record(), fee(Some("0")));
    for _ in 0..3 {
        orders::tick_all(&app).await;
    }
    assert_eq!(status(&app).await, OrderStatus::RefundRequested);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].note.to_string()).await,
        "ruling_after_refund_request"
    );
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].dispute_tx.clone())
            .await
            .as_deref(),
        Some("0xd2")
    );
    assert!(app.read(|d| d.credentials.is_empty()).await);
    assert_eq!(refund_calls(&env), 1, "seller-refund not tried again");
    assert_eq!(operator_lines(), before + 1, "logged once");
}

/// Refund asked for, then the chain reads `completed` (the buyer confirmed
/// in Eravon just before): left to the operator, nothing more sent.
#[tokio::test]
async fn refund_requested_then_completed_waits_for_the_operator() {
    let env = Env::new("refund-then-completed", true);
    env.order_ready(BUYER);
    let app = env.open();
    refund_overtaken(&env, &app).await;
    env.show_with("completed", 0, json!([{"name": "Confirmed", "tx": "0xcf"}]));
    orders::tick_all(&app).await;
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::RefundRequested);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].note.to_string()).await,
        "completed_after_refund_request"
    );
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].confirm_tx.clone())
            .await
            .as_deref(),
        Some("0xcf")
    );
    assert_eq!(refund_calls(&env), 1);
}

// Eravon 0.1.5 command-line changes (docs/design/eravon.md, "Moving to
// 0.1.5"). Answers in the shapes of Eravon v0.1.5 CLI-SCHEMA.md.

async fn note(app: &App) -> String {
    app.read(|d| d.orders[ORDER_ID].note.to_string()).await
}

/// `seller-watch --id --send true` that tried to open the order and could
/// not: `ok` false with the reason, the order's members kept
/// (CLI-SCHEMA.md:1288). Here every node refused the send (`E_SEND_REFUSED`,
/// exit 1, each node's words in `detail`, CLI-SCHEMA.md:27).
fn watch_not_sent() -> Value {
    let mut v = watch_answer("ready", "");
    v["ok"] = json!(false);
    v["reason"] = json!("E_SEND_REFUSED");
    v["detail"] = json!(
        "0xd1 every node refused: https://n1.example: insufficient funds for gas; https://n2.example: fee too low"
    );
    v["tx"] = json!("0xd1");
    v
}

#[tokio::test]
async fn an_open_every_node_refused_is_noted_and_sent_again_next_pass() {
    let env = Env::new("watch-refused", true);
    env.order_ready(BUYER);
    env.answer(
        &format!("seller-watch@{ORDER_ID}@send"),
        &watch_not_sent(),
        1,
    );
    let app = env.open();
    let c = checkout(&app).await;
    let (s, _, _) = call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 303, "the buyer's return is not refused");
    // A failed step for this order only: screened, not opened, the nodes'
    // words noted for the operator.
    assert_eq!(status(&app).await, OrderStatus::Cleared);
    let n = note(&app).await;
    assert!(
        n.starts_with("E_SEND_REFUSED: 0xd1 every node refused"),
        "{n}"
    );
    assert!(n.contains("fee too low"), "{n}");
    assert!(app.read(|d| d.credentials.is_empty()).await);

    // The pass goes on and ends; the next one sends again.
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Cleared);
    env.answer(
        &format!("seller-watch@{ORDER_ID}@send"),
        &watch_answer("deployed", "deploy"),
        0,
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Opened);
    assert_eq!(note(&app).await, "");
    let sends = env
        .calls()
        .lines()
        .filter(|l| l.starts_with("seller-watch") && l.contains("--send true"))
        .count();
    assert_eq!(sends, 3, "tried at the return, at each pass until it took");
}

/// The same with another reason in `token` (a node gave no clear answer:
/// `E_UNREACHABLE`, exit 4): noted by its name, tried again.
#[tokio::test]
async fn an_open_not_sent_for_another_reason_is_noted_by_its_name() {
    let env = Env::new("watch-unsent", true);
    env.order_ready(BUYER);
    let mut v = watch_answer("ready", "");
    v["ok"] = json!(false);
    v["reason"] = json!("E_UNREACHABLE");
    v["detail"] = json!("0xd1: E_CHAIN_TRANSPORT:connect refused");
    env.answer(&format!("seller-watch@{ORDER_ID}@send"), &v, 4);
    let app = env.open();
    let c = checkout(&app).await;
    call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(status(&app).await, OrderStatus::Cleared);
    assert_eq!(note(&app).await, "E_UNREACHABLE");
}

/// `seller-claim` refusing up front (`E_DELIVER_LATE`, CLI-SCHEMA.md:1088),
/// run directly as the `downToken` of `E_V_DOWN`: nothing sent, an order
/// note. Once Eravon reads the order as `deliveryOverdue`, it lapses (T1)
/// by the chain's time, though this server's clock is not past the deadline.
#[tokio::test]
async fn a_late_delivery_is_refused_then_the_overdue_order_lapses() {
    let env = Env::new("deliver-late", true);
    env.order_ready(BUYER);
    let app = env.open();
    let late = json!({"ok": false, "reason": "E_V_DOWN", "layer": "S5",
                      "downToken": "E_DELIVER_LATE", "detail": "the delivery window has passed on chain"});
    opened_order(&env, &app, (late, 1)).await;
    assert_eq!(status(&app).await, OrderStatus::Opened);
    assert_eq!(note(&app).await, "E_V_DOWN/E_DELIVER_LATE");
    assert!(env.calls().lines().any(|l| l.starts_with("seller-claim")));
    assert!(app.read(|d| d.orders[ORDER_ID].claim_tx.is_none()).await);

    env.answer(
        &format!("seller-advance@{INSTANCE}@send"),
        &sent_answer("advance", "0xad"),
        0,
    );
    env.show("deliveryOverdue", T0 + 86400);
    assert!(env.clock.now() < T0 + 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::DeliveryLapsed);
    assert!(
        app.read(|d| d.credentials.is_empty()).await,
        "revoked at T1"
    );
    assert!(advance_line(&env).is_some(), "advance sent");
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].eravon_state.clone()).await,
        "awaitDelivery"
    );

    // Should the chain read `acceptOverdue` (as `awaitAccept`) instead, a
    // lapsed order is refunded with `seller-refund`, not advanced: `advance`
    // on an unaccepted guild seat with seats left draws another judge.
    let before = env.calls().matches("seller-advance").count();
    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &sent_answer("refund", "0xref"),
        0,
    );
    env.show("acceptOverdue", T0 + 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert_eq!(env.calls().matches("seller-advance").count(), before);
    assert_eq!(refund_calls(&env), 1);
}

// The judge never accepted the case (`acceptOverdue`, Eravon 0.1.5): the
// credential goes at once and `seller-refund` returns the whole price, on
// every judge track.

/// Pays and opens; the chain reads `awaitAccept` (the judge has not taken
/// the case yet). Returns the checkout.
async fn opened_awaiting_accept(env: &Env, app: &std::sync::Arc<App>) -> String {
    let c = checkout(app).await;
    env.show("awaitAccept", T0 + 86400);
    call(
        app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(status(app).await, OrderStatus::Opened);
    c
}

async fn credential(app: &App) -> String {
    app.read(|d| d.orders[ORDER_ID].credential_id.clone())
        .await
        .expect("provisioned at opening")
}

async fn revoked(app: &App, cred: &str) -> bool {
    app.read(|d| !d.credentials.contains_key(cred) && d.tombstones.contains_key(cred))
        .await
}

fn refund_refused() -> Value {
    json!({"ok": false, "reason": "E_SEND_REFUSED", "tx": "0xr1",
           "detail": "0xr1: https://n1.example: max fee per gas less than block base fee"})
}

/// A judge named by address: the case can only end refunded, and does.
/// A non-overdue `awaitAccept` is left alone; the next pass does nothing.
#[tokio::test]
async fn accept_overdue_revokes_then_refunds_in_full() {
    let env = Env::new("accept-overdue", true);
    env.order_ready(BUYER);
    let app = env.open();
    opened_awaiting_accept(&env, &app).await;
    let cred = credential(&app).await;
    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &sent_answer("refund", "0xref"),
        0,
    );

    // Still in the offer window, even past this server's deadline: the
    // judge may yet accept. Nothing is sent.
    env.clock.set(T0 + 86400 + 1);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Opened);
    assert!(!revoked(&app, &cred).await);
    assert_eq!(refund_calls(&env), 0);

    env.show("acceptOverdue", T0 + 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert!(revoked(&app, &cred).await, "credential revoked");
    assert!(!app.delivery_dir(ORDER_ID).exists());
    let line = env
        .calls()
        .lines()
        .find(|l| l.starts_with("seller-refund"))
        .map(str::to_string)
        .expect("refund sent");
    assert!(line.contains(&format!("--instance {INSTANCE}")), "{line}");
    assert!(line.contains("--send true"), "{line}");
    assert!(advance_line(&env).is_none(), "no advance");
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].refund_tx.clone()).await,
        Some("0xref".into())
    );

    // The next pass sends nothing more.
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert_eq!(refund_calls(&env), 1);
}

/// A guild with seats left: had anyone sent `advance`, it would draw another
/// judge (`awaitRedraw`), not refund. The lapsed order is refunded all the
/// same, and never advanced. The first refund every node refused: noted for
/// the operator, the buyer page says why, the next pass sends again.
#[tokio::test]
async fn accept_overdue_on_a_guild_refunds_though_a_new_draw_is_armed() {
    let env = Env::new("accept-overdue-guild", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = opened_awaiting_accept(&env, &app).await;
    let cred = credential(&app).await;
    env.answer(&format!("seller-refund@{INSTANCE}"), &refund_refused(), 1);
    env.show("acceptOverdue", T0 + 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::DeliveryLapsed);
    assert!(revoked(&app, &cred).await, "credential revoked at once");
    let n = note(&app).await;
    assert!(
        n.starts_with("judge_not_accepted:E_SEND_REFUSED: 0xr1"),
        "{n}"
    );
    let q = sulam_control::admin::run(&app, sulam_control::admin::Cmd::Queue).await;
    assert_eq!(q["orders"][0]["note"], n.as_str(), "{q}");
    let (_, v, _) = call(&app, "GET", &format!("/api/orders/{c}"), &Value::Null).await;
    assert_eq!(v["status"], "delivery_lapsed");
    let (_, _, page) = call(&app, "GET", &format!("/order?c={c}&lang=en"), &Value::Null).await;
    assert!(page.contains("The judge did not take the case"), "{page}");

    // The buyer's app advanced the seat: a new draw is armed.
    env.show("awaitRedraw", T0 + 2 * 86400);
    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &sent_answer("refund", "0xref"),
        0,
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert_eq!(refund_calls(&env), 2);
    assert!(advance_line(&env).is_none(), "never advanced");
}

/// A refund every node refused while the chain still reads
/// `acceptOverdue`: the order stays lapsed with the reason noted; the next
/// pass sends again and it ends refunded.
#[tokio::test]
async fn accept_overdue_refund_refused_is_sent_again_next_pass() {
    let env = Env::new("accept-overdue-refused", true);
    env.order_ready(BUYER);
    let app = env.open();
    opened_awaiting_accept(&env, &app).await;
    env.answer(&format!("seller-refund@{INSTANCE}"), &refund_refused(), 1);
    env.show("acceptOverdue", T0 + 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::DeliveryLapsed);
    assert!(
        note(&app)
            .await
            .starts_with("judge_not_accepted:E_SEND_REFUSED")
    );
    assert_eq!(refund_calls(&env), 1);

    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::DeliveryLapsed);
    assert_eq!(refund_calls(&env), 2, "tried again each pass");

    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &sent_answer("refund", "0xref"),
        0,
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert_eq!(refund_calls(&env), 3);
    assert!(advance_line(&env).is_none());
}

/// `E_DELIVER_PHASE` (CLI-SCHEMA.md:1089): the judge has not accepted;
/// nothing sent, an order note, tried again next pass.
#[tokio::test]
async fn a_delivery_before_acceptance_is_refused_and_noted() {
    let env = Env::new("deliver-phase", true);
    env.order_ready(BUYER);
    let app = env.open();
    let early = json!({"ok": false, "reason": "E_V_DOWN", "layer": "S5",
                       "downToken": "E_DELIVER_PHASE", "detail": "not accepted"});
    opened_order(&env, &app, (early, 1)).await;
    assert_eq!(status(&app).await, OrderStatus::Opened);
    assert_eq!(note(&app).await, "E_V_DOWN/E_DELIVER_PHASE");
    env.answer(
        &format!("seller-claim@{INSTANCE}"),
        &sent_answer("claimDelivery", "0xc1"),
        0,
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    assert_eq!(note(&app).await, "");
}

/// `confirmPassed`: the confirmation window closed by the chain's time; the
/// release is sent though this server's clock is not past the deadline.
#[tokio::test]
async fn confirm_passed_sends_the_release() {
    let env = Env::new("confirm-passed", true);
    env.order_ready(BUYER);
    let app = env.open();
    opened_order(&env, &app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    env.answer(
        &format!("seller-advance@{INSTANCE}@send"),
        &sent_answer("advance", "0xad"),
        0,
    );
    env.show("confirmPassed", T0 + 3 * 86400);
    orders::tick_all(&app).await;
    assert!(advance_line(&env).is_some(), "release sent");
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].eravon_state.clone()).await,
        "awaitConfirm"
    );
}

/// `judgeOverdue`: a dispute past its ruling clock is still a dispute here:
/// no refund, no keep, left to the operator.
#[tokio::test]
async fn judge_overdue_is_a_dispute() {
    let env = Env::new("judge-overdue", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = opened_order(&env, &app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    env.show("judgeOverdue", T0 + 4 * 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    assert_eq!(note(&app).await, "operator_check:disputed");
    let (s, v, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c}/refund"),
        &Value::Null,
    )
    .await;
    assert_eq!((s, v["error"].as_str()), (409, Some("in_dispute")));
    assert!(!env.calls().lines().any(|l| l.starts_with("seller-refund")));
}

/// A refund every node refused: the order stays asked-for, with the
/// nodes' words noted; the next pass sends again.
#[tokio::test]
async fn a_refund_every_node_refused_is_sent_again_next_pass() {
    let env = Env::new("refund-refused", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = opened_order(&env, &app, (sent_answer("claimDelivery", "0xc1"), 0)).await;
    env.show("awaitConfirm", T0 + 3 * 86400);
    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &json!({"ok": false, "reason": "E_SEND_REFUSED", "tx": "0xr1",
                "detail": "0xr1: https://n1.example: max fee per gas less than block base fee"}),
        1,
    );
    let (s, _, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c}/refund"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(status(&app).await, OrderStatus::RefundRequested);
    let n = note(&app).await;
    assert!(n.starts_with("E_SEND_REFUSED: 0xr1"), "{n}");
    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &sent_answer("refund", "0xref"),
        0,
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Refunded);
    assert_eq!(
        env.calls()
            .lines()
            .filter(|l| l.starts_with("seller-refund"))
            .count(),
        2
    );
}

/// Finding 3 of the 2026-12-18 review: a checkout is stored only when an
/// order binds it, and bound checkouts still waiting for payment are
/// capped per plan: past the cap a receipt for a new order is answered
/// "busy" (429) and Eravon is not run; a forged secret is no checkout.
#[tokio::test]
async fn unpaid_bound_checkouts_are_capped_and_forged_secrets_refused() {
    let env = Env::new("unpaid-cap", true);
    env.order_ready(BUYER);
    env.watch("awaiting", "");
    let app = env.open();
    let c = checkout(&app).await;
    let (s, _, page) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 303, "{page}");
    assert_eq!(status(&app).await, OrderStatus::AwaitingPayment);
    // Fill the plan's cap with copies of that unpaid order.
    app.write(|d| {
        let o = d.orders[ORDER_ID].clone();
        let co = d.checkouts.values().next().unwrap().clone();
        for i in 1..sulam_control::checkout::MAX_UNPAID_PER_PLAN {
            let id = format!("junk{i}");
            let h = format!("{i:064x}");
            let mut o = o.clone();
            o.id = id.clone();
            o.checkout = Some(h.clone());
            d.orders.insert(id.clone(), o);
            let mut co = co.clone();
            co.order_id = Some(id);
            d.checkouts.insert(h, co);
        }
    })
    .await
    .unwrap();
    let pastes = |e: &Env| e.calls().matches("seller-receipt-paste").count();
    let before = pastes(&env);
    let c2 = checkout(&app).await;
    let (s, _, page) = receipt_form(&app, &c2, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 429, "{page}");
    assert!(page.contains("Try again in a few minutes"), "{page}");
    assert_eq!(pastes(&env), before, "eravon not run");
    // The bound checkout itself still takes its receipt again (a reload).
    let (s, _, page) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 303, "{page}");

    // A secret this server did not make is no checkout.
    let mut raw = sulam_control::util::b64url_decode(&c2).unwrap();
    raw[3] ^= 1;
    let forged = sulam_control::util::b64url(&raw);
    let (s, _, _) = call(&app, "GET", &format!("/order?c={forged}"), &Value::Null).await;
    assert_eq!(s, 404);
}

/// Finding 2 of the 2026-12-18 review: a paste holds no order-flow lock
/// while Eravon checks it, a second paste for the same checkout is "busy"
/// meanwhile, and a paste waiting for Eravon gives way to the watcher's
/// next run.
#[tokio::test]
async fn pastes_give_way_to_the_order_flow() {
    let env = Env::new("paste-way", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;

    // A paste held inside Eravon: the order-flow lock is free.
    env.hold("seller-receipt-paste");
    let (a, c1) = (app.clone(), c.clone());
    let first = tokio::spawn(async move {
        orders::accept_receipt(&a, Some(&c1), &receipt(TERMS, BUYER), None, None).await
    });
    env.started("seller-receipt-paste").await;
    let free = tokio::time::timeout(std::time::Duration::from_millis(200), app.flow_step()).await;
    assert!(matches!(free, Ok(Some(_))), "flow lock held by a paste");
    drop(free);
    let again = orders::accept_receipt(&app, Some(&c), &receipt(TERMS, BUYER), None, None).await;
    assert_eq!(again, Err(orders::FlowError::Busy("busy")));
    env.release("seller-receipt-paste");
    first.await.unwrap().unwrap();

    // The watcher's scan is held; a paste waits for Eravon; when the scan
    // ends, the watcher's next run (the list) goes before the paste.
    let _ = std::fs::remove_file(env.fake_dir().join("calls.log"));
    env.hold("seller-watch");
    let a = app.clone();
    let pass = tokio::spawn(async move { orders::tick_all(&a).await });
    env.started("seller-watch").await;
    let (a, c2) = (app.clone(), checkout(&app).await);
    let paste = tokio::spawn(async move {
        orders::accept_receipt(&a, Some(&c2), &receipt(TERMS, BUYER), None, None).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    env.release("seller-watch");
    pass.await.unwrap();
    let _ = paste.await.unwrap();
    let calls = env.calls();
    let at = |v: &str| {
        calls
            .find(v)
            .unwrap_or_else(|| panic!("{v} not run: {calls}"))
    };
    assert!(
        at("seller-order-list") < at("seller-receipt-paste"),
        "{calls}"
    );
}

/// Finding 2: unpaid orders are read a few per pass, oldest read first,
/// after the orders that are paid or open.
#[tokio::test]
async fn a_pass_reads_only_a_few_unpaid_orders() {
    let env = Env::new("few-unpaid", true);
    env.order_ready(BUYER);
    env.watch("awaiting", "");
    let app = env.open();
    let c = checkout(&app).await;
    let (s, _, _) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 303);
    app.write(|d| {
        let o = d.orders[ORDER_ID].clone();
        for i in 0..30 {
            let mut o = o.clone();
            o.id = format!("w{i:02}");
            o.checkout = None;
            o.updated_at = T0 - 1_000 + i;
            d.orders.insert(o.id.clone(), o);
        }
    })
    .await
    .unwrap();
    let _ = std::fs::remove_file(env.fake_dir().join("calls.log"));
    orders::tick_all(&app).await;
    let reads = env
        .calls()
        .lines()
        .filter(|l| l.starts_with("seller-watch") && l.contains("--id"))
        .count();
    assert_eq!(reads, orders::AWAITING_PER_PASS);
    // The oldest read first: w00..w19 now, the rest next pass.
    let read = |e: &Env, id: &str| {
        e.calls()
            .lines()
            .any(|l| l.ends_with(&format!("--id {id}")))
    };
    assert!(read(&env, "w00") && read(&env, "w19"), "{}", env.calls());
    assert!(!read(&env, "w25"));
    let _ = std::fs::remove_file(env.fake_dir().join("calls.log"));
    orders::tick_all(&app).await;
    assert!(read(&env, "w25"), "{}", env.calls());
}

/// Finding 5 of the 2026-12-18 review: an order found on chain whose plan
/// is not known is screened all the same. Its flag carries both reasons,
/// the queue says its refund address is not known, and approving it with
/// a plan does not approve its screening: it stays flagged. A match is
/// never opened, however often it is approved.
#[tokio::test]
async fn an_order_of_an_unknown_plan_is_still_screened() {
    use sulam_control::admin::{Cmd, run};
    let env = Env::new("unknown-screened", true);
    env.order_ready(BAD_BUYER);
    env.answer(
        "seller-order-list",
        &json!({"ok": true, "agreement": "single", "count": 1, "foreign": 0, "rows": [
            {"record": ORDER_ID, "instance": INSTANCE, "caseId": CASE, "state": "awaitDeploy", "deadline": 0, "buyer": BAD_BUYER, "chainId": 11155111}]}),
        0,
    );
    let app = env.open();
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Flagged);
    let flag = || async { app.read(|d| d.orders[ORDER_ID].flag.clone()).await };
    assert_eq!(
        flag().await.as_deref(),
        Some("plan_unknown+sanctions_list_match")
    );
    let q = run(&app, Cmd::Queue).await;
    assert_eq!(q["orders"][0]["payout_address"], "not_known", "{q}");

    assert_eq!(
        orders::decide(&app, ORDER_ID, true, Some("p100")).await,
        Err(orders::FlowError::Conflict("sanctions_list_match"))
    );
    assert_eq!(status(&app).await, OrderStatus::Flagged);
    assert_eq!(flag().await.as_deref(), Some("sanctions_list_match"));
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].plan_id.clone())
            .await
            .as_deref(),
        Some("p100")
    );
    assert!(!env.calls().contains("--send true"), "never opened");
    assert_eq!(
        orders::decide(&app, ORDER_ID, true, None).await,
        Err(orders::FlowError::Conflict("sanctions_list_match"))
    );
    assert_eq!(status(&app).await, OrderStatus::Flagged);
    assert!(!env.calls().contains("--send true"), "never opened");
}

/// Finding 8 of the 2026-12-18 review: Keep and unlock lifts the cap only
/// once the relayed confirmation is mined, or the chain reads the order
/// completed; a send not waited for leaves the cap at the trial share.
#[tokio::test]
async fn keep_lifts_the_cap_only_once_the_confirm_is_on_chain() {
    let env = Env::new("keep-mined", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = delivered_order(&env, &app).await;
    let mut sent = sent_answer("confirmBySig", "0xc0f");
    sent["receipt"] = json!({"waited": false});
    env.answer(&format!("seller-confirm-bysig@{INSTANCE}"), &sent, 0);
    let sig = format!("0x{}", "1b".repeat(65));
    let (s, v, _) = call(
        &app,
        "POST",
        &format!("/api/orders/{c}/keep"),
        &json!({"sig": sig}),
    )
    .await;
    assert_eq!(
        (s, v["status"].as_str()),
        (202, Some("confirm_pending")),
        "{v}"
    );
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    assert_eq!(
        cap(&app).await,
        Some(PLAN_BYTES / 10),
        "still the trial cap"
    );
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].confirm_tx.clone())
            .await
            .as_deref(),
        Some("0xc0f")
    );
    // The chain reads it completed: the next pass lifts the cap.
    env.show("completed", 0);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Unlocked);
    assert_eq!(cap(&app).await, Some(PLAN_BYTES));
}

/// Finding 11 of the 2026-12-18 review: the watcher reads Eravon's "Open
/// on payment" at start and daily; while it reads on, receipts are
/// refused and the queue warns. A paste after which Eravon shows the order
/// open, though this server never cleared it, stops further pastes for that
/// plan's terms.
#[tokio::test]
async fn open_on_payment_is_checked_daily_and_stops_pastes() {
    use sulam_control::admin::{Cmd, run};
    let env = Env::new("auto-open", true);
    env.order_ready(BUYER);
    env.answer("seller-payways-set", &payways(true), 0);
    let app = env.open();
    orders::tick_all(&app).await;
    assert!(env.calls().contains("seller-payways-set"));
    let q = run(&app, Cmd::Queue).await;
    assert_eq!(q["auto_open"]["on"], true, "{q}");
    assert_eq!(q["auto_relist"], json!({"on": false}), "{q}");
    assert!(
        q["auto_open"]["warning"]
            .as_str()
            .unwrap()
            .contains("Open on payment is on")
    );
    let c = checkout(&app).await;
    let (s, _, _) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 503);
    assert!(!env.calls().contains("seller-receipt-paste"));

    // Turned off: read again a day later; pastes work again.
    // Eravon 0.1.7 relists by itself unless told not to: a warning only.
    let mut relists = payways(false);
    relists["saved"]["autoRelist"] = json!(true);
    env.answer("seller-payways-set", &relists, 0);
    orders::tick_all(&app).await;
    assert_eq!(
        env.calls().matches("seller-payways-set").count(),
        1,
        "once a day"
    );
    env.clock.set(T0 + 86_400);
    orders::tick_all(&app).await;
    let q = run(&app, Cmd::Queue).await;
    assert_eq!(q["auto_open"]["on"], false);
    assert_eq!(
        q["auto_relist"]["warning"],
        sulam_control::opening::WARNING_RELIST
    );

    // A product of its own opened on payment: noted, its terms stopped.
    env.answer(
        "seller-receipt-paste",
        &paste_answer(&env, "deployed", Some("0xd1")),
        0,
    );
    let c = checkout(&app).await;
    let (s, _, _) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 303);
    let q = run(&app, Cmd::Queue).await;
    assert!(
        q["auto_open"]["warning"]
            .as_str()
            .unwrap()
            .contains("opened an order on payment")
    );
    let c = checkout(&app).await;
    let (s, _, _) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 503);
}

/// Finding G1 of the 2026-12-18 review: the watcher checks the named
/// judges through Eravon at start and daily; one that fails is a warning
/// in the queue (plans stay on sale), and plans signed over a judge's old
/// document are named with the fix.
#[tokio::test]
async fn judges_are_checked_daily_and_shown_in_the_queue() {
    use sulam_control::admin::{Cmd, run};
    const J: &str = "0x4444444444444444444444444444444444444444";
    let env = Env::new("judge-check", true);
    env.answer(
        "seller-candidate-list",
        &json!({"ok": true, "count": 1, "rows": [],
                "candidates": [{"addedAt": 1, "address": J, "kind": "judge", "label": "Ann"}]}),
        0,
    );
    let shown = |selectable: bool, resign: Value| {
        json!({"ok": true, "address": J, "kind": "judge", "label": "Ann", "detail": {
            "judge": {"accepting": true, "selectable": selectable,
                      "needsResign": resign.as_array().is_some_and(|a| !a.is_empty()),
                      "resignItems": resign,
                      "quotes": [{"token": USDC, "usable": true, "cells": {}}],
                      "ledger": {"ok": true, "inLineage": true, "amanahFound": true, "unadded": []}}}})
    };
    env.answer("seller-candidate-show", &shown(false, json!([])), 0);
    let app = env.open();
    orders::tick_all(&app).await;
    assert!(env.calls().contains("seller-candidate-show --data"));
    assert!(env.calls().contains(&format!("--candidate {J}")));
    let q = run(&app, Cmd::Queue).await;
    let j = &q["judges"];
    assert_eq!(j["judges"][0]["result"], "fail", "{q}");
    assert!(
        j["warning"]
            .as_str()
            .unwrap()
            .contains("fails the judge check")
    );
    assert!(
        j["judges"][0]["not_checked"]
            .as_array()
            .is_some_and(|a| a.len() == 2)
    );
    // The plan stays on sale.
    assert!(app.cfg.plan_for_sale("p100", app.now()).is_some());

    // One that Eravon lists as not on its current contract says what the
    // judge must do.
    let e2 = Env::new("judge-undeclared", true);
    e2.answer(
        "seller-candidate-list",
        &json!({"ok": true, "count": 1,
                "rows": [{"address": J, "kind": "judge", "label": "Ann", "pill": "notDeclared"}],
                "candidates": [{"addedAt": 1, "address": J, "kind": "judge", "label": "Ann"}]}),
        0,
    );
    e2.answer("seller-candidate-show", &shown(false, json!([])), 0);
    let a2 = e2.open();
    orders::tick_all(&a2).await;
    let q = run(&a2, Cmd::Queue).await;
    let j = &q["judges"];
    assert_eq!(j["warning"], sulam_control::judges::WARNING_UNDECLARED);
    assert!(
        j["judges"][0]["failed"][0]
            .as_str()
            .unwrap()
            .contains("ERAVON - Escrow")
    );

    // Once a day; then it passes, and the plan signed over the old
    // document is named.
    env.answer(
        "seller-candidate-show",
        &shown(true, json!(["100 GB / 30 days"])),
        0,
    );
    orders::tick_all(&app).await;
    assert_eq!(env.calls().matches("seller-candidate-show").count(), 1);
    env.clock.set(T0 + 86_400);
    orders::tick_all(&app).await;
    let q = run(&app, Cmd::Queue).await;
    assert_eq!(q["judges"]["judges"][0]["result"], "pass", "{q}");
    assert!(q["judges"].get("warning").is_none());
    assert_eq!(q["judges"]["needs_resign"][0]["plans"], json!(["p100"]));
    assert!(
        q["judges"]["needs_resign"][0]["fix"]
            .as_str()
            .unwrap()
            .contains("sulam plan retire")
    );
}

/// E2 of the 2026-12-18 review: the payout address is read at start and
/// daily; while it is not the split the queue warns loudly and the shop
/// makes no checkout and takes no receipt.
#[tokio::test]
async fn a_payout_address_that_is_not_the_split_stops_new_checkouts() {
    use sulam_control::admin::{Cmd, run};
    use sulam_control::config::PayoutConfig;
    const SPLIT: &str = "0x917eddf18e01de40732e06445f79e67cde15d28f";
    const OTHER: &str = "0x1111111111111111111111111111111111111111";
    let mut env = Env::new("payout-address", true);
    env.cfg.payout = Some(PayoutConfig {
        split: SPLIT.into(),
        key_address: "0x2222222222222222222222222222222222222222".into(),
        key_file: None,
        threshold: 50_000_000,
        dir: None,
    });
    let show =
        |payout: &str| json!({"ok": true, "key": "0x98", "payout": payout, "payoutOwn": false});
    env.answer("seller-payout-show", &show(OTHER), 0);
    let app = env.open();
    let c = checkout(&app).await;
    orders::tick_all(&app).await;
    assert!(env.calls().contains("seller-payout-show"));
    let q = run(&app, Cmd::Queue).await;
    let w = q["payout_address"]["warning"].as_str().unwrap();
    assert!(w.contains("NOT THE SPLIT") && w.contains(OTHER), "{q}");
    let (s, v, _) = call(&app, "POST", "/api/checkout", &json!({"plan": "p100"})).await;
    assert_eq!((s, v["error"].as_str()), (503, Some("payout_not_split")));
    let (s, _, _) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 503);
    assert!(!env.calls().contains("seller-receipt-paste"));

    // Put back: read again a day later, and checkouts work again.
    env.answer("seller-payout-show", &show(SPLIT), 0);
    orders::tick_all(&app).await;
    assert_eq!(env.calls().matches("seller-payout-show").count(), 1);
    env.clock.set(T0 + 86_400);
    orders::tick_all(&app).await;
    let q = run(&app, Cmd::Queue).await;
    assert_eq!(q["payout_address"]["split"], true, "{q}");
    checkout(&app).await;
}

/// Finding 12 of the 2026-12-18 review: with `eravon.helper_socket` set,
/// the server runs no `eravon` itself and holds no passcode; the helper
/// adds the data root and its own passcode, runs only allowed verbs, and
/// writes the delivery file into a folder of its own.
#[tokio::test]
async fn through_the_helper_an_order_is_delivered_and_other_verbs_are_refused() {
    use sulam_control::eravon::Eravon;
    use sulam_control::helper::{self, Helper, Request};
    let mut env = Env::new("helper", true);
    env.order_ready(BUYER);
    let helper_state = env.root.join("helper-state");
    let sock = env.root.join("helper.sock");
    let h = std::sync::Arc::new(Helper {
        eravon: Eravon::with_credentials(
            env.cfg.eravon.clone(),
            &helper_state,
            env.clock.clone(),
            None,
        )
        .unwrap(),
        deliveries: helper_state.join("deliveries"),
        peers: vec![sulam_control::runas::euid().unwrap()],
    });
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let served = tokio::spawn({
        let (h, sock) = (h.clone(), sock.clone());
        async move { helper::serve(h, &sock, stop_rx).await }
    });
    for _ in 0..100 {
        if sock.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o660);
    }
    // The server: the helper's socket, and a passcode path it must not use.
    let helper_pass = env.cfg.eravon.passcode_file.clone().unwrap();
    let server_pass = env.root.join("server-passcode-never-used");
    env.cfg.eravon.helper_socket = Some(sock.clone());
    env.cfg.eravon.passcode_file = Some(server_pass.clone());
    env.cfg.eravon.bin = "/nonexistent/eravon".into();
    let app = env.open();
    assert!(app.eravon.via_helper());
    join_node(&app).await;
    let c = checkout(&app).await;
    let (s, _, _) = call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(s, 303);
    assert_eq!(status(&app).await, OrderStatus::Opened);
    env.show("awaitDelivery", T0 + 3600);
    env.answer(
        &format!("seller-claim@{INSTANCE}"),
        &sent_answer("claimDelivery", "0xc1a1"),
        0,
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);

    let calls = env.calls();
    let data = env.cfg.eravon.data.display().to_string();
    for l in calls.lines().filter(|l| !l.is_empty()) {
        assert!(l.contains(&format!("--data {data}")), "{l}");
        assert!(
            l.contains(&format!("--passcode-file {}", helper_pass.display())),
            "{l}"
        );
        assert!(!l.contains(&server_pass.display().to_string()), "{l}");
    }
    let claim = calls
        .lines()
        .find(|l| l.starts_with("seller-claim"))
        .unwrap();
    let dir = helper_state
        .join("deliveries")
        .join(sulam_control::util::sha256_hex(ORDER_ID.as_bytes()));
    assert!(
        claim.contains(&format!("--manifest-dir {}", dir.display())),
        "{claim}"
    );
    let sub = std::fs::read_to_string(dir.join("subscription.txt")).unwrap();
    assert!(sub.starts_with("https://shop.example:8443/sub/"), "{sub}");

    // The helper's copy is kept while the server keeps its own; a folder
    // whose order the server has forgotten is deleted on the next pass.
    let stray = helper_state.join("deliveries").join("ab".repeat(32));
    std::fs::create_dir_all(&stray).unwrap();
    std::fs::write(stray.join("subscription.txt"), "https://old").unwrap();
    orders::tick_all(&app).await;
    assert!(dir.join("subscription.txt").exists());
    assert!(!stray.exists());
    std::fs::remove_dir_all(app.delivery_dir(ORDER_ID)).unwrap();
    orders::tick_all(&app).await;
    assert!(!dir.exists());

    // A request outside the list never reaches eravon.
    let before = env.calls().lines().count();
    for (verb, args) in [
        (
            "seller-payout-set",
            vec![("--address".to_string(), INSTANCE.to_string())],
        ),
        ("seller-wallet-send", vec![]),
        ("seller-product-publish", vec![]),
        (
            "seller-order-list",
            vec![("--data".to_string(), "/tmp".to_string())],
        ),
    ] {
        let r = helper::call(&sock, verb, &args, &[], std::time::Duration::from_secs(5)).await;
        match r {
            Err(sulam_control::eravon::EravonError::Misuse(m)) => {
                assert!(m.starts_with("E_HELPER_REFUSED"), "{m}")
            }
            other => panic!("{verb}: {other:?}"),
        }
    }
    let r = h
        .answer(Request {
            verb: "seller-product-revoke".into(),
            args: vec![],
            files: vec![],
        })
        .await;
    assert_eq!(r["error"], "refused");
    assert_eq!(env.calls().lines().count(), before);

    stop_tx.send_replace(true);
    served.await.unwrap().unwrap();
    assert!(!sock.exists(), "the socket is removed on stop");
}

/// The paste answer as Eravon v0.1.5 gives it with the vault open
/// (crates/eravon-cli/src/seller/terms.rs `pasted_rows`): `opens` true
/// whatever was sent, `state`, and `sent` only when the poll sent.
fn paste_answer(env: &Env, state: &str, sent: Option<&str>) -> Value {
    let mut v: Value = serde_json::from_str(
        &std::fs::read_to_string(env.fake_dir().join("seller-receipt-paste.json")).unwrap(),
    )
    .unwrap();
    v["opens"] = json!(true);
    v["state"] = json!(state);
    v["number"] = json!("1");
    if let Some(tx) = sent {
        v["sent"] = json!(tx);
    }
    v
}

/// Pastes the receipt once with `answer` (Open on payment read off) and
/// says whether the queue warns and a second paste is refused.
async fn paste_alarms(env: &Env, answer: impl Fn(&Env) -> Value) -> (bool, bool) {
    use sulam_control::admin::{Cmd, run};
    env.answer("seller-payways-set", &payways(false), 0);
    env.answer("seller-receipt-paste", &answer(env), 0);
    let app = env.open();
    orders::tick_all(&app).await;
    let c = checkout(&app).await;
    let (s, _, _) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 303);
    let warns = run(&app, Cmd::Queue).await["auto_open"]
        .get("warning")
        .is_some();
    // The same checkout again (a reload): refused only by the alarm.
    let (s, _, _) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert!(s == 303 || s == 503, "{s}");
    (warns, s == 503)
}

/// Seen on a test server: with the vault open Eravon answers `opens: true`
/// on every paste, also when Open on payment is off and it sent nothing
/// (state `ready`, no `sent`). That is no alarm, and pastes go on.
#[tokio::test]
async fn opens_true_without_an_opening_is_no_alarm() {
    let env = Env::new("opens-ready", true);
    env.order_ready(BUYER);
    let (warns, blocked) = paste_alarms(&env, |e| paste_answer(e, "ready", None)).await;
    assert!(!warns && !blocked);
}

/// The paste's poll sent the opening (`sent`, state `deployed`): alarm,
/// and that plan's pastes are refused.
#[tokio::test]
async fn a_paste_that_sent_the_opening_alarms() {
    let env = Env::new("opens-sent", true);
    env.order_ready(BUYER);
    let (warns, blocked) = paste_alarms(&env, |e| paste_answer(e, "deployed", Some("0xd1"))).await;
    assert!(warns && blocked);
}

/// Open after the paste with nothing sent by it (the chain already shows
/// it open, e.g. an earlier paste's send landed): still an order this
/// server never cleared, so alarm.
#[tokio::test]
async fn an_order_open_before_screening_without_sent_alarms() {
    let env = Env::new("opens-deployed", true);
    env.order_ready(BUYER);
    let (warns, blocked) = paste_alarms(&env, |e| paste_answer(e, "deployed", None)).await;
    assert!(warns && blocked);
}

/// Something sent that is no opening: the send-back of an order that can
/// no longer open (state `expired`). No alarm.
#[tokio::test]
async fn a_send_back_on_paste_is_no_alarm() {
    let env = Env::new("opens-expired", true);
    env.order_ready(BUYER);
    let (warns, blocked) = paste_alarms(&env, |e| paste_answer(e, "expired", Some("0xe1"))).await;
    assert!(!warns && !blocked);
}

/// The buyer pastes again after this server screened and opened the order:
/// it reads `deployed`, and the poll may send a judge redraw. No alarm.
#[tokio::test]
async fn a_paste_of_an_order_opened_here_is_no_alarm() {
    use sulam_control::admin::{Cmd, run};
    let env = Env::new("opens-here", true);
    env.order_ready(BUYER);
    env.answer("seller-payways-set", &payways(false), 0);
    let app = env.open();
    let c = opened_order(&env, &app, (json!({"ok": true}), 0)).await;
    assert_ne!(status(&app).await, OrderStatus::AwaitingPayment);
    env.answer(
        "seller-receipt-paste",
        &paste_answer(&env, "deployed", Some("0xd2")),
        0,
    );
    let (s, _, _) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 303);
    assert!(
        run(&app, Cmd::Queue).await["auto_open"]
            .get("warning")
            .is_none()
    );
    let (s, _, _) = receipt_form(&app, &c, &receipt(TERMS, BUYER)).await;
    assert_eq!(s, 303, "not refused");
}

/// The watcher reads what Eravon may draw for deposits at start and daily:
/// the queue warns when the seller key cannot cover an order, not when it
/// can, and says "unread" when the read failed.
#[tokio::test]
async fn the_deposit_allowance_is_read_daily_and_the_queue_warns() {
    use sulam_control::admin::{Cmd, run};
    let env = Env::new("deposits", true);
    let funds = |allowance: &str| {
        json!({"ok": true, "allowance": allowance, "available": allowance,
            "balance": "26000000", "fund": "0xfeed", "hints": []})
    };
    let app = env.open();
    // Eravon cannot answer.
    let down = json!({"ok": false, "reason": "E_NODE", "detail": "down"});
    env.answer("seller-fund-check", &down, 4);
    orders::tick_all(&app).await;
    let q = run(&app, Cmd::Queue).await["deposits"].clone();
    assert!(q["unread"].is_string() && q.get("warning").is_none(), "{q}");
    // Tried again at the next pass: the new key has no allowance.
    env.answer("seller-fund-check", &funds("0"), 0);
    orders::tick_all(&app).await;
    let q = run(&app, Cmd::Queue).await["deposits"].clone();
    assert!(
        q["warning"].as_str().unwrap().contains("install --resume"),
        "{q}"
    );
    assert!(q.get("unread").is_none());
    assert!(!q.to_string().contains("0xfeed"), "no address: {q}");
    let calls = env.calls();
    assert!(!calls.contains("seller-fund-setup"));
    // Set since: read once a day.
    env.answer("seller-fund-check", &funds("25000000"), 0);
    orders::tick_all(&app).await;
    assert_eq!(env.calls().matches("seller-fund-check").count(), 2);
    env.clock.set(T0 + 86_400);
    orders::tick_all(&app).await;
    let q = run(&app, Cmd::Queue).await["deposits"].clone();
    assert_eq!(q["allowance"], "25", "{q}");
    assert!(q.get("warning").is_none(), "{q}");
}

// Refusals of Eravon 0.1.7 that keep their members, and sends that went out
// though the answer is `ok` false.

const TX: &str = "0xabababababababababababababababababababababababababababababababab";

/// Pays while `seller-watch --id --send true` answers `sent`.
async fn paid_with(env: &Env, sent: &Value, exit: i32) -> std::sync::Arc<App> {
    env.order_ready(BUYER);
    env.answer(&format!("seller-watch@{ORDER_ID}@send"), sent, exit);
    let app = env.open();
    let c = checkout(&app).await;
    call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    app
}

/// Another product could not be taken down, so the whole answer is a
/// refusal. This order did open, and is delivered as any other.
#[tokio::test]
async fn an_order_that_opened_is_recorded_though_the_answer_is_a_refusal() {
    let env = Env::new("undone-opened", true);
    let v = undone_answer(
        watch_answer("deployed", "0xd0"),
        "E_CHAIN_TRANSPORT",
        "p9: node down",
    );
    let app = paid_with(&env, &v, 4).await;
    let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
    assert_eq!(o.status, OrderStatus::Opened);
    assert_eq!(o.open_tx.as_deref(), Some("0xd0"));
    assert!(o.credential_id.is_some());
}

/// A check stopped the order: its state is what the operator needs.
#[tokio::test]
async fn an_order_a_check_stopped_shows_its_state() {
    let env = Env::new("undone-stale", true);
    let v = undone_answer(
        watch_answer("price-stale", ""),
        "E_WATCH_PRICE_STALE",
        "old",
    );
    let app = paid_with(&env, &v, 1).await;
    let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
    assert_eq!(o.status, OrderStatus::Cleared);
    assert_eq!(o.eravon_state, "price-stale");
    assert_eq!(o.note.to_string(), "not_opened:price-stale");
}

#[tokio::test]
async fn the_nodes_words_are_kept_when_the_name_is_a_down_token() {
    let env = Env::new("undone-refused", true);
    let v = undone_answer(
        watch_answer("ready", ""),
        "E_SEND_REFUSED",
        "0xd1: https://n1.example: fee too low",
    );
    let app = paid_with(&env, &v, 1).await;
    assert_eq!(status(&app).await, OrderStatus::Cleared);
    assert_eq!(
        note(&app).await,
        "E_SEND_REFUSED: 0xd1: https://n1.example: fee too low"
    );
}

/// The opening is in no block yet: nothing is delivered on it, and the
/// order opens once the chain shows it.
#[tokio::test]
async fn an_unconfirmed_opening_opens_nothing_until_the_chain_shows_it() {
    let env = Env::new("undone-unconfirmed", true);
    let v = undone_answer(watch_answer("ready", ""), "E_V_UNCONFIRMED", TX);
    let app = paid_with(&env, &v, 3).await;
    assert_eq!(status(&app).await, OrderStatus::Cleared);
    assert_eq!(note(&app).await, "E_V_DOWN/E_V_UNCONFIRMED");
    assert!(app.read(|d| d.credentials.is_empty()).await);
    env.answer(
        &format!("seller-watch@{ORDER_ID}@send"),
        &watch_answer("deployed", ""),
        0,
    );
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Opened);
}

/// The opening landed and Eravon could not keep its record: the order is
/// read back at once, and the opening is not sent again.
#[tokio::test]
async fn an_opening_eravon_could_not_record_is_read_back_and_recorded() {
    let env = Env::new("unkept-open", true);
    env.order_ready(BUYER);
    env.answer(
        &format!("seller-watch@{ORDER_ID}@send"),
        &unkept_answer(TX),
        1,
    );
    let app = env.open();
    let c = checkout(&app).await;
    // Cleared first, so that the plain read can then show it open.
    app.eravon.set_send(false);
    call(
        &app,
        "GET",
        &paid_url(&c, &receipt(TERMS, BUYER), INSTANCE, "11155111"),
        &Value::Null,
    )
    .await;
    assert_eq!(status(&app).await, OrderStatus::Cleared);
    let mut v = watch_answer("deployed", "");
    v["deployTx"] = json!("");
    env.answer(&format!("seller-watch@{ORDER_ID}"), &v, 0);
    app.eravon.set_send(true);
    orders::tick_all(&app).await;
    let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
    assert_eq!(o.status, OrderStatus::Opened);
    assert_eq!(o.open_tx.as_deref(), Some(TX));
    let sends = env
        .calls()
        .lines()
        .filter(|l| l.starts_with("seller-watch") && l.contains("--send true"))
        .count();
    assert_eq!(sends, 1);
}

/// A claim that landed counts as delivered; the manifest Eravon could not
/// keep is kept here, since the chain has only its hash.
#[tokio::test]
async fn a_claim_eravon_could_not_record_counts_as_delivered() {
    let env = Env::new("unkept-claim", true);
    env.order_ready(BUYER);
    let app = env.open();
    let mut v = unkept_answer(TX);
    v["unkept"] = json!({"manifest": "0x01", "note": null, "sheet": "{}"});
    opened_order(&env, &app, (v, 1)).await;
    let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
    assert_eq!(o.status, OrderStatus::Delivered);
    assert_eq!(o.claim_tx.as_deref(), Some(TX));
    let kept =
        std::fs::read_to_string(app.delivery_dir(ORDER_ID).join("eravon-manifest.json")).unwrap();
    assert!(kept.contains(r#""manifest":"0x01""#), "{kept}");
    assert_eq!(env.calls().matches("seller-claim").count(), 1);
}

#[tokio::test]
async fn an_unconfirmed_claim_is_delivered_only_once_the_chain_shows_it() {
    let env = Env::new("unconfirmed-claim", true);
    env.order_ready(BUYER);
    let app = env.open();
    let v = undone_answer(json!({"txHash": TX}), "E_V_UNCONFIRMED", TX);
    opened_order(&env, &app, (v, 3)).await;
    assert_eq!(status(&app).await, OrderStatus::Opened);
    env.show("awaitConfirm", T0 + 3 * 86400);
    orders::tick_all(&app).await;
    assert_eq!(status(&app).await, OrderStatus::Delivered);
    assert_eq!(env.calls().matches("seller-claim").count(), 1);
}

/// A refund that went out is given its time before it is sent again, and
/// ends the order only once the chain shows it.
#[tokio::test]
async fn a_refund_that_went_out_is_not_sent_again_at_the_next_pass() {
    for (name, v, exit) in [
        (
            "unconfirmed-refund",
            undone_answer(json!({"txHash": TX}), "E_V_UNCONFIRMED", TX),
            3,
        ),
        ("unkept-refund", unkept_answer(TX), 1),
    ] {
        let env = Env::new(name, true);
        env.order_ready(BUYER);
        let app = env.open();
        let c = delivered_order(&env, &app).await;
        env.answer(&format!("seller-refund@{INSTANCE}"), &v, exit);
        assert_eq!(ask_refund(&app, &c).await, (200, None), "{name}");
        let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
        assert_eq!(o.status, OrderStatus::RefundRequested, "{name}");
        assert_eq!(o.note.to_string(), "refund_sent", "{name}");
        assert_eq!(o.refund_tx.as_deref(), Some(TX), "{name}");
        orders::tick_all(&app).await;
        assert_eq!(refund_calls(&env), 1, "{name}");
        env.show("refunded", 0);
        orders::tick_all(&app).await;
        assert_eq!(status(&app).await, OrderStatus::Refunded, "{name}");
    }
}

/// Keep and unlock: a confirmation that went out is not called a refused
/// signature, and the cap waits for the chain.
#[tokio::test]
async fn a_relayed_confirmation_that_went_out_waits_for_the_chain() {
    for (name, v, exit) in [
        (
            "unconfirmed-keep",
            undone_answer(json!({"txHash": TX}), "E_V_UNCONFIRMED", TX),
            3,
        ),
        ("unkept-keep", unkept_answer(TX), 1),
    ] {
        let env = Env::new(name, true);
        env.order_ready(BUYER);
        let app = env.open();
        delivered_order(&env, &app).await;
        env.answer(&format!("seller-confirm-bysig@{INSTANCE}"), &v, exit);
        let hash = app
            .read(|d| d.orders[ORDER_ID].checkout.clone())
            .await
            .unwrap();
        let sig = format!("0x{}", "1".repeat(130));
        let kept = orders::keep(&app, &hash, Some(&sig)).await.unwrap();
        assert_eq!(kept, orders::Kept::Pending, "{name}");
        let o = app.read(|d| d.orders[ORDER_ID].clone()).await;
        assert_eq!(o.status, OrderStatus::Delivered, "{name}");
        assert_eq!(o.confirm_tx.as_deref(), Some(TX), "{name}");
    }
}
