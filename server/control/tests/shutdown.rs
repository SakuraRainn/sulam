//! Graceful stop (docs/design/control.md): on SIGTERM `serve` calls
//! `App::drain`. The order step running, and its `eravon` run, finish and
//! are recorded; no new step or `eravon` run starts; the wait is bounded.

mod common;

use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use sulam_control::http::Req;
use sulam_control::orders::{self, FlowError};
use sulam_control::store::OrderStatus;
use sulam_control::web;

/// The send that opens the case (`seller-watch --id ord1 --send true`).
const OPEN_SEND: &str = "seller-watch@ord1@send";

fn eravon_runs(env: &Env) -> usize {
    env.calls().lines().count()
}

fn stopping() -> FlowError {
    FlowError::Unavailable("stopping".into())
}

#[tokio::test]
async fn the_running_step_finishes_and_is_recorded() {
    let env = Env::new("stop-finish", true);
    env.order_ready(BUYER);
    env.hold(OPEN_SEND);
    let app = env.open();

    let a = app.clone();
    let paste = tokio::spawn(async move {
        orders::accept_receipt(&a, None, &receipt(TERMS, BUYER), None, None).await
    });
    env.started(OPEN_SEND).await;

    let a = app.clone();
    let drain = tokio::spawn(async move { a.drain(Duration::from_secs(10)).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!drain.is_finished(), "the stop waits for the running send");
    assert!(app.stopping());
    let runs = eravon_runs(&env);

    env.release(OPEN_SEND);
    assert!(drain.await.unwrap(), "the step ended within the wait");
    assert_eq!(paste.await.unwrap().unwrap(), ORDER_ID);

    // The send's result is recorded: the case is open, with its transaction.
    let (status, open_tx, note) = app
        .read(|d| {
            let o = &d.orders[ORDER_ID];
            (o.status, o.open_tx.clone(), o.note.to_string())
        })
        .await;
    assert_eq!(status, OrderStatus::Opened);
    assert_eq!(open_tx.as_deref(), Some("0xd0"), "the deploy transaction");
    assert_ne!(note, "stopping", "a stop is not an order problem");
    // No eravon run started after the stop: the send was the last one.
    assert_eq!(eravon_runs(&env), runs);
    let last = env.calls().lines().last().unwrap().to_string();
    assert!(
        last.starts_with("seller-watch") && last.contains("--send true"),
        "{last}"
    );
}

#[tokio::test]
async fn no_new_pass_or_request_starts_after_the_stop() {
    let env = Env::new("stop-new", true);
    env.order_ready(BUYER);
    let app = env.open();
    let (s, v) = {
        let r = web::handle(
            app.clone(),
            Req::new(
                "POST",
                "/api/checkout",
                json!({"plan": "p100"}).to_string().as_bytes(),
            ),
        )
        .await;
        let v: Value = serde_json::from_str(&r.body_str()).unwrap_or(Value::Null);
        (r.status, v)
    };
    assert_eq!(s, 200);
    let c = v["checkout"].as_str().unwrap().to_string();

    assert!(
        app.drain(Duration::from_secs(1)).await,
        "nothing was running"
    );

    orders::tick_all(&app).await;
    tokio::time::timeout(Duration::from_secs(2), orders::watcher(&app))
        .await
        .expect("the watcher ends at once");
    assert_eq!(
        orders::accept_receipt(&app, None, &receipt(TERMS, BUYER), None, None).await,
        Err(stopping())
    );
    assert_eq!(
        orders::decide(&app, ORDER_ID, true, None).await,
        Err(stopping())
    );
    // A pasted receipt is answered "try again".
    let body = json!({"checkout": c, "receipt": receipt(TERMS, BUYER)});
    let r = web::handle(
        app.clone(),
        Req::new("POST", "/api/receipt", body.to_string().as_bytes()),
    )
    .await;
    assert_eq!(r.status, 503, "{}", r.body_str());
    assert_eq!(eravon_runs(&env), 0, "no eravon run after the stop");
    assert!(app.read(|d| d.orders.is_empty()).await);
}

#[tokio::test]
async fn a_watcher_pass_ends_after_its_current_step() {
    let env = Env::new("stop-pass", true);
    env.order_ready(BUYER);
    let app = env.open();
    orders::accept_receipt(&app, None, &receipt(TERMS, BUYER), None, None)
        .await
        .unwrap();
    let runs_before = eravon_runs(&env);
    // The pass's first run, the scan (`seller-watch --scan`), is held.
    env.hold("seller-watch");

    let a = app.clone();
    let watcher = tokio::spawn(async move { orders::watcher(&a).await });
    env.started("seller-watch").await;
    let a = app.clone();
    let drain = tokio::spawn(async move { a.drain(Duration::from_secs(10)).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!drain.is_finished());
    env.release("seller-watch");
    assert!(drain.await.unwrap());
    tokio::time::timeout(Duration::from_secs(2), watcher)
        .await
        .expect("the watcher ends")
        .unwrap();
    // Only the held scan ran in that pass: no order list, no order step.
    assert_eq!(eravon_runs(&env), runs_before + 1, "{}", env.calls());
}

#[tokio::test]
async fn the_wait_is_bounded() {
    let env = Env::new("stop-timeout", true);
    env.order_ready(BUYER);
    env.hold(OPEN_SEND);
    let app = env.open();
    let a = app.clone();
    let paste = tokio::spawn(async move {
        orders::accept_receipt(&a, None, &receipt(TERMS, BUYER), None, None).await
    });
    env.started(OPEN_SEND).await;

    let t = std::time::Instant::now();
    assert!(!app.drain(Duration::from_millis(300)).await, "timed out");
    assert!(t.elapsed() < Duration::from_secs(5));

    // `serve` then ends the process; here the run is let go.
    env.release(OPEN_SEND);
    let _ = paste.await;
}
