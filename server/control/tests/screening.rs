//! Screening against the sanctions list (docs/design/control.md#sanctions-list):
//! the list's age, and the payers read from the chain through a fake
//! JSON-RPC endpoint.

mod common;

use common::*;
use sulam_control::app::App;
use sulam_control::orders;
use sulam_control::store::OrderStatus;

/// A wallet on the list that is neither the buyer's key nor its payout.
const BAD_PAYER: &str = BAD_BUYER;
const OTHER_PAYER: &str = "0x00000000000000000000000000000000000000b2";

/// The receipt comes back from a clean buyer; the order is funded.
async fn paid(env: &Env) -> std::sync::Arc<App> {
    env.order_ready(BUYER);
    let app = env.open();
    orders::accept_receipt(&app, None, &receipt(TERMS, BUYER), None, None)
        .await
        .unwrap();
    app
}

async fn outcome(app: &App) -> (OrderStatus, Option<String>) {
    app.read(|d| {
        let o = &d.orders[ORDER_ID];
        (o.status, o.flag.clone())
    })
    .await
}

#[tokio::test]
async fn a_sanctioned_payer_flags_a_clean_buyer() {
    let env = Env::new("payer-bad", true);
    env.chain.pay(BAD_PAYER);
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("sanctions_list_match".into()))
    );
    assert!(!env.calls().contains("--send true"), "never opened");
}

#[tokio::test]
async fn clean_payers_pass() {
    let env = Env::new("payer-clean", true);
    env.chain.pay(OTHER_PAYER);
    let app = paid(&env).await;
    let (status, flag) = outcome(&app).await;
    assert_eq!(flag, None);
    assert_eq!(status, OrderStatus::Opened);
    // The range was read in chunks the endpoint takes.
    let asked = env.chain.asked();
    assert_eq!(asked[0], "eth_chainId");
    assert!(asked.iter().filter(|m| *m == "eth_getLogs").count() >= 2);
}

#[tokio::test]
async fn smaller_ranges_when_an_endpoint_refuses_large_ones() {
    let env = Env::new("payer-range", true);
    env.chain.state.lock().unwrap().max_range = 1_000;
    env.chain.pay(BAD_PAYER);
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("sanctions_list_match".into()))
    );
}

#[tokio::test]
async fn no_endpoint_answering_flags_payer_unread_and_logs_no_key() {
    let logs = sulam_control::log::capture();
    let mut env = Env::new("payer-down", true);
    env.chain.state.lock().unwrap().down = true;
    let second = FakeChain::start();
    second.state.lock().unwrap().chain_id = 1;
    env.cfg.rpc_urls.push(format!("{}/{RPC_KEY}", second.url));
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("payer_unread".into()))
    );
    assert!(!env.calls().contains("--send true"));
    // The second endpoint was tried, and refused for its chain.
    assert_eq!(second.asked(), ["eth_chainId"]);

    let text = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    let host = env.chain.url.trim_start_matches("http://");
    assert!(
        text.contains(&format!(
            "endpoint {host} gave no answer (HTTP 503, not JSON)"
        )),
        "{text}"
    );
    assert!(text.contains("on another chain"), "{text}");
    assert!(!text.contains(RPC_KEY), "{text}");
    assert!(!text.contains("/v3/"), "{text}");
    for a in [BUYER, BAD_BUYER, INSTANCE] {
        assert!(!text.contains(&a[2..]), "an address was logged: {text}");
    }
}

#[tokio::test]
async fn the_next_endpoint_is_tried() {
    let mut env = Env::new("payer-next", true);
    env.chain.state.lock().unwrap().down = true;
    let second = FakeChain::start();
    second.pay(BAD_PAYER);
    env.cfg.rpc_urls.push(second.url.clone());
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("sanctions_list_match".into()))
    );
}

#[tokio::test]
async fn no_transfer_found_is_not_a_clean_payer() {
    let env = Env::new("payer-none", true);
    env.chain.state.lock().unwrap().transfers.clear();
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("payer_unread".into()))
    );
}

#[tokio::test]
async fn no_endpoint_configured_flags_payer_unread() {
    let mut env = Env::new("payer-noconf", true);
    env.cfg.rpc_urls.clear();
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("payer_unread".into()))
    );
    let mut env = Env::new("payer-notoken", true);
    env.cfg.token = None;
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("payer_unread".into()))
    );
}

/// A USDT shop reads USDT's `Transfer` logs: a sanctioned USDT payer is
/// found.
#[tokio::test]
async fn a_usdt_shop_reads_usdt_transfers() {
    let mut env = Env::new("payer-usdt", true);
    env.cfg.token = Some(USDT.into());
    env.cfg.token_symbol = Some("USDT".into());
    env.chain.state.lock().unwrap().token = Some(USDT.into());
    env.chain.pay(BAD_PAYER);
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("sanctions_list_match".into()))
    );
}

/// Payments in the other token are not the shop's: a USDC shop finds no
/// USDT transfer, and the order waits for the operator.
#[tokio::test]
async fn another_tokens_transfers_are_not_read() {
    let env = Env::new("payer-othertoken", true);
    env.chain.state.lock().unwrap().token = Some(USDT.into());
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("payer_unread".into()))
    );
}

/// A config written before `token` names the token `usdc`; it is read.
#[tokio::test]
async fn the_older_usdc_key_still_names_the_token() {
    let mut env = Env::new("payer-legacy-usdc", true);
    env.cfg.token = None;
    env.cfg.token_symbol = None;
    env.cfg.usdc = Some(USDC.into());
    env.chain.pay(BAD_PAYER);
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("sanctions_list_match".into()))
    );
}

#[tokio::test]
async fn a_list_fetched_over_7_days_ago_makes_orders_wait() {
    let env = Env::new("stale", true);
    // The list was fetched at T0; the clock is 7 days and a second later.
    env.clock.set(T0 + 7 * 86_400 + 1);
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("sanctions_list_stale".into()))
    );
    let q = sulam_control::admin::run(&app, sulam_control::admin::Cmd::Queue).await;
    let s = &q["sanctions_list"];
    assert_eq!(s["published"], "12/10/2026");
    assert_eq!(s["fetched_at"], T0);
    assert_eq!(s["age_hours"], 7 * 24);
    assert!(
        s["warning"].as_str().unwrap().contains("older than 7 days"),
        "{q}"
    );
}

#[tokio::test]
async fn a_fresh_list_without_a_match_passes() {
    let env = Env::new("fresh", true);
    env.clock.set(T0 + 7 * 86_400);
    let app = paid(&env).await;
    assert_eq!(outcome(&app).await, (OrderStatus::Opened, None));
    let q = sulam_control::admin::run(&app, sulam_control::admin::Cmd::Queue).await;
    assert!(q["sanctions_list"]["warning"].is_null(), "{q}");
}

/// An order flagged only because no endpoint answered is screened again on
/// later passes, and shown in `queue` meanwhile; it opens once the payers
/// can be read and are clean.
#[tokio::test]
async fn payer_unread_is_screened_again_until_it_clears() {
    use sulam_control::admin::{self, Cmd};
    let env = Env::new("payer-rescreen", true);
    env.chain.state.lock().unwrap().down = true;
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("payer_unread".into()))
    );
    let q = admin::run(&app, Cmd::Queue).await;
    let row = &q["orders"][0];
    assert_eq!(row["flag"], "payer_unread");
    assert_eq!(row["rescreen"], true);

    // The endpoint is back, but too soon: not read again yet.
    env.chain.state.lock().unwrap().down = false;
    env.chain.pay(OTHER_PAYER);
    orders::tick_all(&app).await;
    assert_eq!(outcome(&app).await.0, OrderStatus::Flagged);

    env.clock.set(T0 + orders::RESCREEN_SECS);
    orders::tick_all(&app).await;
    let (status, flag) = outcome(&app).await;
    assert_eq!(flag, None);
    assert_eq!(status, OrderStatus::Opened);
}

/// Screened again, a payer found on the list replaces `payer_unread`, and
/// that flag waits for the operator.
#[tokio::test]
async fn a_real_flag_found_on_screening_again_stops_the_retries() {
    let env = Env::new("payer-rescreen-bad", true);
    env.chain.state.lock().unwrap().down = true;
    let app = paid(&env).await;
    env.chain.state.lock().unwrap().down = false;
    env.chain.pay(BAD_PAYER);
    env.clock.set(T0 + orders::RESCREEN_SECS);
    orders::tick_all(&app).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("sanctions_list_match".into()))
    );
    let asked = env.chain.asked().len();
    env.clock.set(T0 + 3 * orders::RESCREEN_SECS);
    orders::tick_all(&app).await;
    assert_eq!(env.chain.asked().len(), asked, "not read again");
    assert!(!env.calls().contains("--send true"), "never opened");
}

/// Other flags (here a payer on the list) are not screened again.
#[tokio::test]
async fn other_flags_are_not_screened_again() {
    let env = Env::new("payer-rescreen-other", true);
    env.chain.pay(BAD_PAYER);
    let app = paid(&env).await;
    let asked = env.chain.asked().len();
    env.clock.set(T0 + 3 * orders::RESCREEN_SECS);
    orders::tick_all(&app).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("sanctions_list_match".into()))
    );
    assert_eq!(env.chain.asked().len(), asked);
}

/// A match cannot be approved, not even once the list can no longer be
/// used: only a full screening that finds nothing lets the order pass.
#[tokio::test]
async fn a_match_is_never_opened_by_an_approval() {
    let env = Env::new("match-approve", true);
    env.chain.pay(BAD_PAYER);
    let app = paid(&env).await;
    let refused = Err(orders::FlowError::Conflict("sanctions_list_match"));
    assert_eq!(orders::decide(&app, ORDER_ID, true, None).await, refused);
    // The list is now too old to screen with.
    env.clock.set(T0 + 30 * 86_400);
    assert_eq!(orders::decide(&app, ORDER_ID, true, None).await, refused);
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("sanctions_list_match".into()))
    );
    assert!(!env.calls().contains("--send true"), "never opened");
    // Rejecting still works.
    orders::decide(&app, ORDER_ID, false, None).await.unwrap();
    assert_eq!(outcome(&app).await.0, OrderStatus::Rejected);
}

/// An order flagged because its payers could not be read shows a match on
/// approval if they can be read by then.
#[tokio::test]
async fn an_approval_screens_again() {
    let env = Env::new("approve-screens", true);
    env.chain.state.lock().unwrap().down = true;
    let app = paid(&env).await;
    assert_eq!(
        outcome(&app).await,
        (OrderStatus::Flagged, Some("payer_unread".into()))
    );
    env.chain.state.lock().unwrap().down = false;
    env.chain.pay(BAD_PAYER);
    assert_eq!(
        orders::decide(&app, ORDER_ID, true, None).await,
        Err(orders::FlowError::Conflict("sanctions_list_match"))
    );
    assert!(!env.calls().contains("--send true"), "never opened");
}
