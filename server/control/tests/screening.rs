//! Screening against the sanctions list (docs/design/control.md#sanctions-list):
//! the list's age.

mod common;

use common::*;
use sulam_control::app::App;
use sulam_control::orders;
use sulam_control::store::OrderStatus;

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
