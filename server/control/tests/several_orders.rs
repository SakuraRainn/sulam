//! One order per checkout (docs/design/checkout.md#several-orders-in-one-payment):
//! a return or a pasted receipt with several orders (Eravon 0.1.5.1 Quantity)
//! binds none, never reaches Eravon, stores nothing and takes no paste
//! slot; a return with one order is unchanged.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::{Value, json};
use sulam_control::app::App;
use sulam_control::http::{Req, Resp};
use sulam_control::store::OrderStatus;
use sulam_control::util::percent_encode;
use sulam_control::web;

/// Three order contracts, as `eravon_orders` lists them.
const O1: &str = "0x1a2b3c4d00000000000000000000000000009f01";
const O2: &str = "0x1a2b3c4d00000000000000000000000000009f02";
const O3: &str = "0x1a2b3c4d00000000000000000000000000009f03";
/// A combined receipt: only its prefix matters to Sulam.
const COMBINED: &str = "eravon-receipts:eyJ2IjoxfQ";

async fn send(app: &Arc<App>, method: &str, target: &str, body: &[u8]) -> Resp {
    web::handle(app.clone(), Req::new(method, target, body)).await
}

async fn checkout(app: &Arc<App>) -> String {
    let r = send(
        app,
        "POST",
        "/api/checkout",
        json!({"plan": "p100"}).to_string().as_bytes(),
    )
    .await;
    serde_json::from_slice::<Value>(&r.body).unwrap()["checkout"]
        .as_str()
        .unwrap()
        .to_string()
}

fn pasted(env: &Env) -> bool {
    env.calls().contains("seller-receipt-paste")
}

async fn nothing_stored(app: &App) {
    assert_eq!(
        app.read(|d| (d.orders.len(), d.checkouts.len())).await,
        (0, 0)
    );
}

fn return_url(c: &str, receipt: &str, extra: &str) -> String {
    format!(
        "/paid?c={c}&eravon_status=paid&eravon_receipt={}&eravon_chain=11155111&eravon_order={O3}{extra}",
        percent_encode(receipt)
    )
}

#[tokio::test]
async fn a_return_with_several_orders_binds_none_and_lists_them() {
    let env = Env::new("several-return", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    let orders = format!("{O1},{O2},{O3}");
    for (lang, heading, page_link, refund) in [
        (
            "en",
            "Several orders paid",
            "your order page",
            "Refund unopened order",
        ),
        ("zh", "付了多个订单", "你的订单页", "未开案退款"),
    ] {
        let target = return_url(
            &c,
            COMBINED,
            &format!(
                "&eravon_count=3&eravon_orders={}&lang={lang}",
                percent_encode(&orders)
            ),
        );
        let r = send(&app, "GET", &target, b"").await;
        assert_eq!(r.status, 400);
        let p = r.body_str();
        assert!(p.contains(heading), "{p}");
        assert!(p.contains(refund), "{p}");
        assert!(
            p.contains(&format!(
                "href=\"/order?c={c}&amp;lang={lang}\">{page_link}</a>"
            )),
            "{p}"
        );
        for tail in ["9f01", "9f02", "9f03"] {
            assert!(
                p.contains(&format!("Sepolia · 0x1a2b3c4d…{tail}")),
                "{tail}: {p}"
            );
        }
        // Only the short forms: no whole order address, and no buyer's.
        let low = p.to_ascii_lowercase();
        for a in [O1, O2, O3, BUYER] {
            assert!(!low.contains(&a[2..]), "{a}: {p}");
        }
    }
    assert!(!pasted(&env), "{}", env.calls());
    nothing_stored(&app).await;

    // The prefix alone, no count, no list: the same, with no list.
    let r = send(&app, "GET", &return_url(&c, COMBINED, "&lang=en"), b"").await;
    assert_eq!(r.status, 400);
    let p = r.body_str();
    assert!(
        p.contains("Several orders paid") && !p.contains("<ul>"),
        "{p}"
    );
    // A count above 1 with an ordinary-looking receipt: the same.
    let r = send(
        &app,
        "GET",
        &return_url(&c, &receipt(TERMS, BUYER), "&eravon_count=2&lang=en"),
        b"",
    )
    .await;
    assert_eq!(r.status, 400);
    assert!(r.body_str().contains("Several orders paid"));
    assert!(!pasted(&env), "{}", env.calls());
    nothing_stored(&app).await;

    // The buyer then pastes one order's receipt: bound as usual, the
    // refused returns took no paste slot.
    let r = send(
        &app,
        "POST",
        "/api/receipt",
        json!({"checkout": c, "receipt": receipt(TERMS, BUYER)})
            .to_string()
            .as_bytes(),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body_str());
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].status).await,
        OrderStatus::Opened
    );
}

#[tokio::test]
async fn bad_order_entries_are_left_out_and_values_are_escaped() {
    let env = Env::new("several-bad", true);
    let app = env.open();
    let c = checkout(&app).await;
    let list = format!(
        "{O1},0x12,<script>,{}, {O2} ,0xZZ2b3c4d00000000000000000000000000009f04,{}0",
        O3.to_ascii_uppercase().replacen("0X", "0x", 1),
        O1
    );
    let target = return_url(
        &c,
        COMBINED,
        &format!(
            "&eravon_count=<b>9&eravon_orders={}&lang=en",
            percent_encode(&list)
        ),
    );
    let r = send(&app, "GET", &target, b"").await;
    assert_eq!(r.status, 400);
    let p = r.body_str();
    assert_eq!(p.matches("<li class=\"num\">").count(), 3, "{p}");
    for tail in ["9f01", "9f02", "9f03"] {
        assert!(p.contains(&format!("0x1a2b3c4d…{tail}")), "{p}");
    }
    assert!(
        !p.contains("<script>") && !p.contains("<b>") && !p.contains("9f04"),
        "{p}"
    );

    // At most 10 listed.
    let many: Vec<String> = (0..14)
        .map(|i| format!("0x1a2b3c4d000000000000000000000000000000{i:02x}"))
        .collect();
    let target = return_url(
        &c,
        COMBINED,
        &format!(
            "&eravon_count=14&eravon_orders={}",
            percent_encode(&many.join(","))
        ),
    );
    let p = send(&app, "GET", &target, b"").await.body_str();
    assert_eq!(p.matches("<li class=\"num\">").count(), 10, "{p}");
    assert!(!pasted(&env));
    nothing_stored(&app).await;
}

#[tokio::test]
async fn a_return_with_one_order_is_unchanged() {
    let env = Env::new("several-one", true);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;
    // As Eravon sends it: the order's own address, a count of 1.
    let target = format!(
        "/paid?c={c}&eravon_status=paid&eravon_receipt={}&eravon_chain=11155111&eravon_order={INSTANCE}&eravon_count=1&eravon_orders={INSTANCE}",
        percent_encode(&receipt(TERMS, BUYER))
    );
    let r = send(&app, "GET", &target, b"").await;
    assert_eq!(r.status, 303);
    assert!(pasted(&env));
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].status).await,
        OrderStatus::Opened
    );
}

#[tokio::test]
async fn a_pasted_combined_receipt_is_refused_before_eravon() {
    let mut env = Env::new("several-paste", true);
    // Order limit 1: refused pastes do not use it up.
    env.cfg.plans[0].order_limit = Some(1);
    env.order_ready(BUYER);
    let app = env.open();
    let c = checkout(&app).await;

    // More than the per-checkout paste limit in an hour (paste.rs): none
    // takes a slot.
    for _ in 0..(sulam_control::paste::PER_CHECKOUT_PER_HOUR + 2) {
        let r = send(
            &app,
            "POST",
            "/api/receipt",
            json!({"checkout": c, "receipt": format!("  {COMBINED}\n")})
                .to_string()
                .as_bytes(),
        )
        .await;
        assert_eq!(r.status, 400);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["error"], "several_orders", "{v}");
    }
    for (lang, said) in [
        ("en", "This receipt holds several orders."),
        ("zh", "这张回执包含多个订单。"),
    ] {
        let body = format!("c={c}&lang={lang}&receipt={}", percent_encode(COMBINED));
        let r = send(&app, "POST", "/order/receipt", body.as_bytes()).await;
        assert_eq!(r.status, 400);
        let p = r.body_str();
        assert!(p.contains(said), "{p}");
        // Still the unpaid page with its form.
        assert!(p.contains("action=\"/order/receipt\""), "{p}");
    }
    assert!(!pasted(&env), "{}", env.calls());
    nothing_stored(&app).await;
    // Nor through the function every path shares.
    let e = sulam_control::orders::accept_receipt(&app, None, COMBINED, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            e,
            sulam_control::orders::FlowError::BadRequest("several_orders")
        ),
        "{e:?}"
    );
    assert!(!pasted(&env));

    // The plan is not sold out, and one order's receipt still binds.
    let shop = send(&app, "GET", "/?lang=en", b"").await.body_str();
    assert!(shop.contains("action=\"/buy\""), "{shop}");
    let r = send(
        &app,
        "POST",
        "/api/receipt",
        json!({"checkout": c, "receipt": receipt(TERMS, BUYER)})
            .to_string()
            .as_bytes(),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body_str());
}

#[tokio::test]
async fn the_checkout_says_one_subscription_and_which_eravon() {
    let env = Env::new("several-checkout", true);
    let app = env.open();
    let c = checkout(&app).await;
    for (lang, needs, said, on_shop) in [
        (
            "en",
            "Needs Eravon 0.1.7 or newer. If yours is older, update it first.",
            "Each checkout buys one subscription. For a second one, start a second checkout.",
            "You need the Eravon app to pay, version 0.1.7 or newer.",
        ),
        (
            "zh",
            "需要 Eravon 0.1.7 或更新版本。如果你的版本较旧，请先更新。",
            "每次结账只买一份订阅。要第二份，请再结账一次。",
            "付款需要 Eravon 应用，版本 0.1.7 或更新。",
        ),
    ] {
        let p = send(&app, "GET", &format!("/order?c={c}&lang={lang}"), b"")
            .await
            .body_str();
        let pay = p.find("class=\"btn\"").expect("the pay link");
        let line = p.find(said).unwrap_or_else(|| panic!("{p}"));
        let form = p.find("action=\"/order/receipt\"").unwrap();
        let old = p.find(needs).unwrap_or_else(|| panic!("{p}"));
        assert!(pay < old && old < line && line < form, "{p}");
        assert!(!p.contains("Quantity") && !p.contains("件数"), "{p}");
        let shop = send(&app, "GET", &format!("/?lang={lang}"), b"").await;
        let shop = shop.body_str();
        assert!(shop.contains(on_shop), "{shop}");
    }
}
