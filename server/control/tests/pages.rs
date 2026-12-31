//! The buyer pages (docs/design/web.md): every order state in English and
//! Chinese, the language choice, links that keep it, the stylesheet, and
//! no buyer address or refund transaction on any page (G1).

mod common;

use std::sync::Arc;

use common::*;
use serde_json::{Value, json};
use sulam_control::app::App;
use sulam_control::http::{Req, Resp};
use sulam_control::store::{OrderRec, OrderStatus};
use sulam_control::web;

/// A buyer key and refund address no page may show.
const KEY: &str = "0xdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
const PAYOUT: &str = "0xfeedfacefeedfacefeedfacefeedfacefeedface";
/// A refund transaction no page may show.
const REFUND_TX: &str = "0x5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed";

async fn get(app: &Arc<App>, target: &str, accept_language: &str) -> Resp {
    let mut r = Req::new("GET", target, b"");
    r.accept_language = accept_language.into();
    web::handle(app.clone(), r).await
}

async fn page(app: &Arc<App>, target: &str) -> String {
    let r = get(app, target, "").await;
    assert_eq!(r.content_type, "text/html; charset=utf-8", "{target}");
    r.body_str()
}

/// A checkout bound to an opened order, with the buyer's addresses set to
/// values the pages must never show.
async fn opened(tag: &str) -> (Env, Arc<App>, String) {
    let env = Env::new(tag, true);
    env.order_ready(BUYER);
    let app = env.open();
    let r = web::handle(
        app.clone(),
        Req::new(
            "POST",
            "/api/checkout",
            json!({"plan": "p100"}).to_string().as_bytes(),
        ),
    )
    .await;
    let c = serde_json::from_slice::<Value>(&r.body).unwrap()["checkout"]
        .as_str()
        .unwrap()
        .to_string();
    let target = format!(
        "/paid?c={c}&eravon_status=paid&eravon_receipt={}&eravon_chain=11155111&eravon_order={INSTANCE}",
        sulam_control::util::percent_encode(&receipt(TERMS, BUYER))
    );
    assert_eq!(get(&app, &target, "").await.status, 303);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].status).await,
        OrderStatus::Opened
    );
    set(&app, |o| {
        o.buyer_key = Some(KEY.into());
        o.buyer_payout = Some(PAYOUT.into());
    })
    .await;
    (env, app, c)
}

async fn set(app: &App, f: impl FnOnce(&mut OrderRec)) {
    app.write(|d| f(d.orders.get_mut(ORDER_ID).unwrap()))
        .await
        .unwrap();
}

/// The order page in both languages; checks G1 on each.
async fn both(app: &Arc<App>, c: &str) -> (String, String) {
    let en = page(app, &format!("/order?c={c}&lang=en")).await;
    let zh = page(app, &format!("/order?c={c}&lang=zh")).await;
    for p in [&en, &zh] {
        let low = p.to_ascii_lowercase();
        for a in [BUYER, KEY, PAYOUT] {
            assert!(
                !low.contains(&a[2..]),
                "a buyer address is on the page: {p}"
            );
        }
        assert!(
            !low.contains(&REFUND_TX[2..]),
            "the refund tx is on the page: {p}"
        );
    }
    (en, zh)
}

fn heading(p: &str) -> &str {
    let start = p.find("<h1").expect("a heading");
    let end = p[start..].find("</h1>").unwrap() + start;
    let open = p[start..].find('>').unwrap() + start + 1;
    &p[open..end]
}

#[tokio::test]
async fn every_order_state_has_its_english_and_chinese_heading() {
    let (_env, app, c) = opened("pages-states").await;
    let now = T0;
    // (what to set, EN heading, ZH heading)
    type Change = Box<dyn FnOnce(&mut OrderRec) + Send>;
    let cases: Vec<(Change, &str, &str)> = vec![
        (Box::new(|_| {}), "Ready", "可以使用"),
        (
            Box::new(|o| o.status = OrderStatus::AwaitingPayment),
            "Paid. Setting up.",
            "已付款，正在开通",
        ),
        (
            Box::new(|o| o.status = OrderStatus::Cleared),
            "Paid. Setting up.",
            "已付款，正在开通",
        ),
        (
            Box::new(|o| o.status = OrderStatus::Flagged),
            "Paid. Waiting for the operator.",
            "已付款，等待运营者处理",
        ),
        (
            Box::new(move |o| {
                o.status = OrderStatus::Delivered;
                o.delivered_at = Some(now);
            }),
            "Ready",
            "可以使用",
        ),
        (
            Box::new(|o| o.eravon_state = "disputed".into()),
            "Dispute open",
            "争议进行中",
        ),
        (
            Box::new(|o| o.eravon_state = "lapsed".into()),
            "Dispute ended without a ruling",
            "争议未经裁决结束",
        ),
        (
            Box::new(|o| {
                o.eravon_state = "completed".into();
                o.status = OrderStatus::Unlocked;
            }),
            "Active",
            "使用中",
        ),
        (
            Box::new(|o| o.status = OrderStatus::RefundRequested),
            "Refund on its way",
            "退款处理中",
        ),
        (
            Box::new(|o| {
                o.status = OrderStatus::Refunded;
                o.refund_tx = Some(REFUND_TX.into());
            }),
            "Refunded",
            "已退款",
        ),
        (
            Box::new(|o| o.status = OrderStatus::Rejected),
            "Not opened",
            "未开启",
        ),
        (
            Box::new(|o| o.status = OrderStatus::DeliveryLapsed),
            "Not delivered in time",
            "未按时交付",
        ),
        (
            Box::new(|o| o.eravon_state = "awaitAccept".into()),
            "The judge did not take the case",
            "判官未接单",
        ),
        (
            Box::new(|o| o.eravon_state = "awaitRedraw".into()),
            "The judge did not take the case",
            "判官未接单",
        ),
        (
            Box::new(|o| o.status = OrderStatus::Expired),
            "Ended",
            "已结束",
        ),
        (
            Box::new(|o| o.status = OrderStatus::Ended),
            "Ended",
            "已结束",
        ),
    ];
    for (change, en_h, zh_h) in cases {
        set(&app, change).await;
        let (en, zh) = both(&app, &c).await;
        assert_eq!(heading(&en), en_h, "{en}");
        assert_eq!(heading(&zh), zh_h, "{zh}");
        assert!(en.contains("<html lang=\"en\">"), "{en}");
        assert!(zh.contains("<html lang=\"zh-Hans\">"), "{zh}");
    }

    // Suspended by the operator: the link is gone.
    set(&app, |o| o.status = OrderStatus::Unlocked).await;
    app.write(|d| {
        for cr in d.credentials.values_mut() {
            cr.suspended = true;
        }
    })
    .await
    .unwrap();
    let (en, zh) = both(&app, &c).await;
    assert_eq!(heading(&en), "Suspended");
    assert_eq!(heading(&zh), "已停用");
    assert!(!en.contains("/sub/"), "{en}");
    // The window is over: no refund here.
    assert!(!en.contains("action=\"/order/refund\""), "{en}");
}

/// A suspension inside the 3-day window leaves the refund (G5): the page
/// offers it, and it goes through.
#[tokio::test]
async fn a_suspended_order_can_still_be_refunded_in_the_window() {
    use sulam_control::admin::{self, Cmd};
    let (_env, app, c) = opened("pages-suspended-refund").await;
    set(&app, |o| {
        o.status = OrderStatus::Delivered;
        o.delivered_at = Some(T0);
    })
    .await;
    let suspend = |on| Cmd::Suspend {
        order: ORDER_ID.into(),
        on,
    };
    // Counted once for the quarter's report, however often it is asked.
    for _ in 0..2 {
        assert_eq!(admin::run(&app, suspend(true)).await["ok"], true);
    }
    let (en, zh) = both(&app, &c).await;
    assert_eq!(heading(&en), "Suspended");
    for (p, says) in [
        (&en, "You can still get 5 USDC back."),
        (&zh, "你仍可以拿回 5 USDC。"),
    ] {
        assert!(p.contains("action=\"/order/refund\""), "{p}");
        assert!(p.contains(says), "{p}");
        assert!(!p.contains("/sub/"), "{p}");
    }
    assert_eq!(admin::run(&app, suspend(false)).await["ok"], true);
    let v = admin::run(&app, Cmd::ReportShow { quarter: None }).await;
    assert_eq!(v["counts"]["suspensions"], 1, "{v}");
    assert_eq!(v["counts"]["reinstatements"], 1, "{v}");
    admin::run(&app, suspend(true)).await;

    let r = web::handle(
        app.clone(),
        Req::new("POST", "/order/refund", format!("c={c}").as_bytes()),
    )
    .await;
    assert!(r.status < 400, "{} {}", r.status, r.body_str());
    let status = app.read(|d| d.orders[ORDER_ID].status).await;
    assert!(
        matches!(
            status,
            OrderStatus::RefundRequested | OrderStatus::RefundOwed | OrderStatus::Refunded
        ),
        "{status:?}"
    );
}

/// The report from the console's commands to its text; no address in it.
#[tokio::test]
async fn a_quarter_is_reported_from_the_commands() {
    use sulam_control::admin::{self, Cmd};
    let (env, app, _c) = opened("pages-report").await;
    let cmd = |v: Value| serde_json::from_value::<Cmd>(v).unwrap();
    let q = admin::run(&app, cmd(json!({"cmd": "report_show"}))).await["quarter"]
        .as_str()
        .unwrap()
        .to_string();
    for what in sulam_control::report::ENTERED {
        let v = admin::run(
            &app,
            cmd(json!({"cmd": "report_enter", "what": what, "n": 0})),
        )
        .await;
        assert_eq!(v["ok"], true, "{v}");
    }
    let early = admin::run(&app, cmd(json!({"cmd": "report_draft", "quarter": q}))).await;
    assert_eq!(early["error"], "quarter_not_over");
    // The next quarter, after a restart: the counts are on disk.
    env.clock.set(T0 + 93 * 86_400);
    let app = env.open();
    for lang in ["en", "zh"] {
        let v = admin::run(
            &app,
            cmd(json!({"cmd": "report_draft", "quarter": q, "lang": lang})),
        )
        .await;
        let t = v["report"].as_str().unwrap_or_else(|| panic!("{v}"));
        assert!(t.contains(&q) && !t.contains("0x"), "{t}");
    }
    let v = admin::run(&app, cmd(json!({"cmd": "report_draft", "lang": "fr"}))).await;
    assert_eq!(v["error"], "bad_lang");
}

/// A flagged order whose payers could not be read is screened again by
/// itself: its page says so, without the reason, an endpoint or an
/// address. Any other flag keeps the hand-check text.
#[tokio::test]
async fn a_payer_unread_order_says_it_is_being_checked() {
    let (_env, app, c) = opened("pages-payer-unread").await;
    set(&app, |o| {
        o.status = OrderStatus::Flagged;
        o.flag = Some(sulam_control::screening::PAYER_UNREAD.into());
    })
    .await;
    let (en, zh) = both(&app, &c).await;
    assert_eq!(heading(&en), "Paid. Being checked.");
    assert_eq!(heading(&zh), "已付款，正在核查");
    assert!(en.contains("<p class=\"lead\">Your payment waits in this order's own escrow contract. The payment could not be checked yet; this is tried again every few minutes, and the order opens by itself once it passes. This page reloads by itself.</p>"), "{en}");
    assert!(zh.contains("<p class=\"lead\">你的货款存放在这笔订单自己的托管合约里。付款暂时还无法核查；每隔几分钟会自动重试，通过后订单会自动开启。本页会自动刷新。</p>"), "{zh}");
    for p in [&en, &zh] {
        assert!(
            !p.contains("payer_unread") && !p.contains("rpc") && !p.contains("RPC"),
            "{p}"
        );
        assert!(!p.contains("by hand") && !p.contains("人工核查"), "{p}");
    }

    set(&app, |o| o.flag = Some("sanctions_list_match".into())).await;
    let (en, zh) = both(&app, &c).await;
    assert_eq!(heading(&en), "Paid. Waiting for the operator.");
    assert_eq!(heading(&zh), "已付款，等待运营者处理");
    assert!(
        en.contains("The operator checks this order by hand before opening it."),
        "{en}"
    );
    assert!(zh.contains("运营者会先人工核查这笔订单，再开启。"), "{zh}");
    assert!(!en.contains("Being checked") && !zh.contains("正在核查"));
}

/// An order that ended without being opened keeps the refund guidance
/// unless its payment is known to be back; one that was opened says only
/// that it ended.
#[tokio::test]
async fn an_ended_order_never_opened_keeps_the_refund_guidance() {
    let (_env, app, c) = opened("pages-ended-unopened").await;
    const TAKE_BACK_EN: &str = "This order was never opened. If you have not taken your payment back yet, open the order in the Eravon app and choose <strong>Refund unopened order</strong>.";
    const TAKE_BACK_ZH: &str = "这笔订单从未开启。如果你还没有取回货款，请在 Eravon 应用中打开这笔订单，按<strong>未开案退款</strong>取回。";
    const BACK_EN: &str = "This order was never opened. Your payment was returned to the refund address of your Eravon order.";
    const BACK_ZH: &str = "这笔订单从未开启。你的货款已退回你 Eravon 订单的退款地址。";
    const ENDED_EN: &str = "This order has ended.";
    const ENDED_ZH: &str = "这笔订单已结束。";

    // Opened, then ended: unchanged.
    set(&app, |o| {
        o.status = OrderStatus::Ended;
        o.eravon_state = "expired".into();
    })
    .await;
    let (en, zh) = both(&app, &c).await;
    assert_eq!(heading(&en), "Ended");
    assert_eq!(heading(&zh), "已结束");
    assert!(en.contains(ENDED_EN), "{en}");
    assert!(zh.contains(ENDED_ZH), "{zh}");
    assert!(!en.contains("Refund unopened order"), "{en}");

    // Never opened (no credential, no opening transaction).
    let cases: [(&str, Option<&str>, &str, &str); 4] = [
        ("expired", None, TAKE_BACK_EN, TAKE_BACK_ZH),
        ("revoked", None, TAKE_BACK_EN, TAKE_BACK_ZH),
        ("cancelled", None, BACK_EN, BACK_ZH),
        ("expired", Some(REFUND_TX), BACK_EN, BACK_ZH),
    ];
    for (state, tx, want_en, want_zh) in cases {
        set(&app, |o| {
            o.status = OrderStatus::Ended;
            o.credential_id = None;
            o.open_tx = None;
            o.eravon_state = state.into();
            o.refund_tx = tx.map(String::from);
        })
        .await;
        let (en, zh) = both(&app, &c).await;
        assert_eq!(heading(&en), "Not opened", "{state}");
        assert_eq!(heading(&zh), "未开启", "{state}");
        assert!(en.contains(want_en), "{state}: {en}");
        assert!(zh.contains(want_zh), "{state}: {zh}");
        assert!(!en.contains(ENDED_EN), "{state}: {en}");
        assert!(!zh.contains(ENDED_ZH), "{state}: {zh}");
    }

    // An opening transaction alone also means it was opened.
    set(&app, |o| {
        o.eravon_state = "expired".into();
        o.refund_tx = None;
        o.open_tx = Some("0xabc".into());
    })
    .await;
    let (en, _) = both(&app, &c).await;
    assert_eq!(heading(&en), "Ended");
    assert!(en.contains(ENDED_EN), "{en}");
}

/// A USDT shop says USDT, in both languages, and never USDC.
#[tokio::test]
async fn a_usdt_shop_names_usdt() {
    let mut env = Env::new("pages-usdt", true);
    env.cfg.token = Some(USDT.into());
    env.cfg.token_symbol = Some("USDT".into());
    env.cfg.plans[0].price = "5 USDT".into();
    let app = env.open();
    let en = page(&app, "/?lang=en").await;
    assert!(en.contains("USDT on Sepolia (test) only."), "{en}");
    assert!(en.contains("You pay in USDT from your own wallet"), "{en}");
    assert!(en.contains("5 USDT"), "{en}");
    assert!(!en.contains("USDC"), "{en}");
    let zh = page(&app, "/?lang=zh").await;
    assert!(zh.contains("只收 Sepolia（测试网） 上的 USDT。"), "{zh}");
    assert!(zh.contains("通过 Eravon 应用以 USDT 付款"), "{zh}");
    assert!(!zh.contains("USDC"), "{zh}");
}

/// A shop not open yet (an unattended install before the owner's
/// hand-back): the page says so in both languages and offers no plan, and
/// no checkout can be made, by the form or the API. A checkout made before
/// still shows its order page.
#[tokio::test]
async fn a_shop_not_open_yet_says_so_and_makes_no_checkout() {
    let env = Env::new("pages-not-open", true);
    let app = env.open();
    let r = web::handle(app.clone(), Req::new("POST", "/buy", b"plan=p100&lang=en")).await;
    assert_eq!(r.status, 303);
    let earlier = r
        .headers
        .iter()
        .find(|(k, _)| k == "location")
        .unwrap()
        .1
        .clone();
    drop(app);

    let mut env = env;
    env.cfg.not_open = true;
    let app = env.open();
    let en = page(&app, "/?lang=en").await;
    assert_eq!(heading(&en), "Not open yet");
    assert!(en.contains("This shop is not open yet."), "{en}");
    let zh = page(&app, "/?lang=zh").await;
    assert_eq!(heading(&zh), "尚未开张");
    assert!(zh.contains("这个机场还没有开张"), "{zh}");
    for shop in [&en, &zh] {
        assert!(!shop.contains("action=\"/buy\""), "{shop}");
        assert!(!shop.contains("100 GB"), "{shop}");
    }

    // Refused on the server, not only hidden.
    let r = web::handle(app.clone(), Req::new("POST", "/buy", b"plan=p100")).await;
    assert_eq!(r.status, 503);
    assert!(r.body_str().contains("not_open"), "{}", r.body_str());
    let r = web::handle(
        app.clone(),
        Req::new(
            "POST",
            "/api/checkout",
            json!({"plan": "p100"}).to_string().as_bytes(),
        ),
    )
    .await;
    assert_eq!(r.status, 503);
    assert!(r.body_str().contains("not_open"), "{}", r.body_str());
    let r = get(&app, "/api/plans", "").await;
    assert_eq!(
        serde_json::from_slice::<Value>(&r.body).unwrap()["plans"],
        json!([])
    );
    // No checkout made (an unbound checkout is not stored at all; the one
    // made while open lives in its sealed secret).
    assert_eq!(app.read(|d| d.checkouts.len()).await, 0);

    // The checkout made while it was open keeps its page.
    let p = page(&app, &earlier).await;
    assert_eq!(heading(&p), "Not paid yet");
}

#[tokio::test]
async fn the_unpaid_page_and_the_shop_in_both_languages() {
    let env = Env::new("pages-unpaid", true);
    let app = env.open();
    let r = web::handle(app.clone(), Req::new("POST", "/buy", b"plan=p100&lang=zh")).await;
    assert_eq!(r.status, 303);
    let loc = r
        .headers
        .iter()
        .find(|(k, _)| k == "location")
        .unwrap()
        .1
        .clone();
    // The Buy form's language is kept.
    assert!(
        loc.starts_with("/order?c=") && loc.ends_with("&lang=zh"),
        "{loc}"
    );
    let zh = page(&app, &loc).await;
    assert_eq!(heading(&zh), "尚未付款");
    assert!(zh.contains("在 Eravon 应用中付款"), "{zh}");
    assert!(
        zh.contains("<input type=\"hidden\" name=\"lang\" value=\"zh\">"),
        "{zh}"
    );
    let en = page(&app, &loc.replace("lang=zh", "lang=en")).await;
    assert_eq!(heading(&en), "Not paid yet");

    let en = page(&app, "/").await;
    assert_eq!(heading(&en), "Plans");
    assert!(en.contains("100 GB · 30 days"), "{en}");
    assert!(en.contains("USDC on Sepolia (test) only."), "{en}");
    assert!(en.contains("No-logs</dt><dd>Claimed."), "{en}");
    let zh = page(&app, "/?lang=zh").await;
    for shop in [&en, &zh] {
        assert!(shop.contains(r#"href="https://galeed.xyz/eravon""#));
        assert!(shop.contains(r#"href="https://galeed.xyz/download#eravon""#));
    }
    assert_eq!(heading(&zh), "套餐");
    assert!(zh.contains("100 GB · 30 天"), "{zh}");
    assert!(zh.contains("不记日志</dt><dd>自称。"), "{zh}");
    assert!(
        zh.contains("<input type=\"hidden\" name=\"lang\" value=\"zh\">"),
        "{zh}"
    );
}

#[tokio::test]
async fn language_from_the_address_else_accept_language_else_english() {
    let env = Env::new("pages-lang", true);
    let app = env.open();
    let h = |r: Resp| heading(&r.body_str()).to_string();
    assert_eq!(h(get(&app, "/", "").await), "Plans");
    assert_eq!(h(get(&app, "/", "zh-CN,zh;q=0.9,en;q=0.8").await), "套餐");
    assert_eq!(h(get(&app, "/", "fr-FR,fr;q=0.9").await), "Plans");
    assert_eq!(h(get(&app, "/?lang=zh", "en-US").await), "套餐");
    assert_eq!(h(get(&app, "/?lang=en", "zh-CN").await), "Plans");
    // No cookie is set.
    let r = get(&app, "/?lang=zh", "").await;
    assert!(
        !r.headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
    );
    // The switch leads to the same page in the other language.
    assert!(
        r.body_str()
            .contains("<a href=\"/?lang=en\" hreflang=\"en\" lang=\"en\">English</a>")
    );
}

#[tokio::test]
async fn links_and_forms_keep_the_language() {
    let (env, app, c) = opened("pages-links").await;
    env.show("awaitConfirm", T0 + 3 * 86_400);
    set(&app, |o| {
        o.status = OrderStatus::Delivered;
        o.delivered_at = Some(T0);
    })
    .await;
    let zh = page(&app, &format!("/order?c={c}&lang=zh")).await;
    // Every link to this site names the language: the header's switch
    // English, the rest Chinese. Every form carries it.
    let hrefs: Vec<&str> = zh
        .match_indices("href=\"/")
        .map(|(i, _)| {
            let h = &zh[i + 6..];
            &h[..h.find('"').unwrap()]
        })
        .filter(|h| !h.starts_with("/style.css"))
        .collect();
    let english: Vec<_> = hrefs.iter().filter(|h| h.ends_with("lang=en")).collect();
    assert_eq!(
        english,
        [&format!("/order?c={c}&amp;lang=en").as_str()],
        "{zh}"
    );
    assert!(
        hrefs
            .iter()
            .all(|h| h.ends_with("lang=zh") || h.ends_with("lang=en")),
        "{hrefs:?}"
    );
    let forms = zh.matches("<form").count();
    assert!(forms >= 1, "{zh}");
    assert_eq!(
        zh.matches("<input type=\"hidden\" name=\"lang\" value=\"zh\">")
            .count(),
        forms,
        "{zh}"
    );
    let ask = page(&app, &format!("/order/refund?c={c}&lang=zh")).await;
    assert!(ask.contains("为这笔订单退款？"), "{ask}");
    assert!(
        ask.contains(&format!(
            "<a href=\"/order?c={c}&amp;lang=zh\">返回订单</a>"
        )),
        "{ask}"
    );

    // The refund form's redirect keeps the form's language.
    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &sent_answer("refund", REFUND_TX),
        0,
    );
    let r = web::handle(
        app.clone(),
        Req::new("POST", "/order/refund", format!("c={c}&lang=zh").as_bytes()),
    )
    .await;
    let loc = r
        .headers
        .iter()
        .find(|(k, _)| k == "location")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    assert_eq!(
        (r.status, loc.as_str()),
        (303, format!("/order?c={c}&lang=zh").as_str())
    );
    let (_, zh) = both(&app, &c).await;
    assert!(
        heading(&zh) == "退款处理中" || heading(&zh) == "已退款",
        "{zh}"
    );
}

#[tokio::test]
async fn the_ready_page_shows_the_link_qr_traffic_window_and_order_number() {
    let (env, app, c) = opened("pages-ready").await;
    // Opened, delivery not recorded: why Keep and unlock is not offered.
    let (en, zh) = both(&app, &c).await;
    assert!(
        en.contains("The 3 days start when the delivery is recorded on chain. Keep and unlock is offered from then on."),
        "{en}"
    );
    assert!(!en.contains("<h3>Keep and unlock</h3>"), "{en}");
    assert!(zh.contains("保留并解锁也从那时起提供"), "{zh}");

    env.show("awaitConfirm", T0 + 3 * 86_400);
    set(&app, |o| {
        o.status = OrderStatus::Delivered;
        o.delivered_at = Some(T0 - 3_600);
    })
    .await;
    let (en, zh) = both(&app, &c).await;
    assert!(
        en.contains("<code class=\"link\" id=\"sub-link\">https://shop.example:8443/sub/"),
        "{en}"
    );
    assert!(
        en.contains("<details><summary>Show QR code</summary><svg class=\"qr\""),
        "{en}"
    );
    assert!(en.contains("<meter min=\"0\" max=\""), "{en}");
    assert!(en.contains("2 days 23 hours</span> from now."), "{en}");
    assert!(
        zh.contains("还剩 <span class=\"num\">2 天 23 小时</span>"),
        "{zh}"
    );
    assert!(en.contains("<h3>Keep and unlock</h3>"), "{en}");
    // The order number as the Eravon app shows it, and the full address
    // to paste into its search.
    assert!(
        en.contains("Sepolia · <span>0x00000000…00c1</span>"),
        "{en}"
    );
    assert!(
        en.contains(&format!(
            "<code class=\"link\" id=\"order-addr\">{INSTANCE}</code>"
        )),
        "{en}"
    );
    assert!(en.contains("search box of <strong>Orders</strong>"), "{en}");
    assert!(en.contains("data-copy=\"order-addr\""), "{en}");
    // Past the window: no Refund; the cap lifts at release.
    app.clock.set(T0 + 3 * 86_400);
    let (en, _) = both(&app, &c).await;
    assert!(!en.contains("action=\"/order/refund\""), "{en}");
    assert!(en.contains("once the payment is released on chain"), "{en}");
}

#[tokio::test]
async fn the_refund_pages_never_show_the_refund_transaction() {
    let (env, app, c) = opened("pages-refunded").await;
    env.answer(
        &format!("seller-refund@{INSTANCE}"),
        &sent_answer("refund", REFUND_TX),
        0,
    );
    let r = web::handle(
        app.clone(),
        Req::new("POST", "/order/refund", format!("c={c}").as_bytes()),
    )
    .await;
    assert_eq!(r.status, 303);
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].status).await,
        OrderStatus::Refunded
    );
    assert_eq!(
        app.read(|d| d.orders[ORDER_ID].refund_tx.clone())
            .await
            .as_deref(),
        Some(REFUND_TX)
    );
    let (en, zh) = both(&app, &c).await;
    assert_eq!(heading(&en), "Refunded");
    assert_eq!(heading(&zh), "已退款");
    assert!(en.contains("5 USDC was returned"), "{en}");
    // The refund-requested page says the operator refunds; no fallback to
    // Request refund.
    set(&app, |o| o.status = OrderStatus::RefundRequested).await;
    let (en, zh) = both(&app, &c).await;
    assert!(en.contains("The operator sends this refund."), "{en}");
    assert!(!en.contains("Request refund"), "{en}");
    assert!(zh.contains("这笔退款由运营者发出。"), "{zh}");
    assert!(
        en.contains("<meta http-equiv=\"refresh\" content=\"30\">"),
        "{en}"
    );
}

#[tokio::test]
async fn the_stylesheet_and_script_are_served_and_cacheable() {
    let env = Env::new("pages-css", true);
    let app = env.open();
    let home = page(&app, "/").await;
    let i = home.find("<link rel=\"stylesheet\" href=\"").unwrap() + 29;
    let href = &home[i..i + home[i..].find('"').unwrap()];
    assert!(href.starts_with("/style.css?v="), "{href}");
    let r = get(&app, href, "").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.content_type, "text/css; charset=utf-8");
    assert!(r.body_str().contains("prefers-color-scheme: dark"));
    assert!(
        r.headers
            .iter()
            .any(|(k, v)| k == "cache-control" && v.contains("max-age=31536000"))
    );
    // Nothing from another site.
    assert!(!r.body_str().contains("http"));
    assert!(!r.body_str().contains("@import"));
    let r = get(&app, "/copy.js", "").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.content_type, "text/javascript; charset=utf-8");
    // Pages: no referrer, and a policy that loads only this site.
    assert!(home.contains("<meta name=\"referrer\" content=\"no-referrer\">"));
    let r = get(&app, "/", "").await;
    assert!(
        r.headers
            .iter()
            .any(|(k, v)| k == "content-security-policy" && v.contains("default-src 'none'"))
    );
    assert!(!home.contains("<script>"), "no inline script");
    assert!(!home.contains("style=\""), "no inline style");
}

#[tokio::test]
async fn the_name_is_shown_escaped_and_the_host_without_it() {
    let mut env = Env::new("pages-name", true);
    let app = env.open();
    let home = page(&app, "/").await;
    assert!(
        home.contains("<span class=\"host\">shop.example</span>"),
        "{home}"
    );
    env.cfg.name = Some("Night <Owl> & \"Co\"".into());
    let app = env.open();
    let home = page(&app, "/").await;
    assert!(
        home.contains("<span class=\"host\">Night &lt;Owl&gt; &amp; &quot;Co&quot;</span>"),
        "{home}"
    );
}

#[tokio::test]
async fn the_order_json_keeps_its_fields() {
    let (_env, app, c) = opened("pages-json").await;
    let r = get(&app, &format!("/api/orders/{c}"), "zh-CN").await;
    let v: Value = serde_json::from_slice(&r.body).unwrap();
    let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "can_keep",
            "can_refund",
            "cap_bytes",
            "dispute_closed",
            "expires_at",
            "in_dispute",
            "more_nodes",
            "nodes",
            "plan",
            "refund_until",
            "status",
            "subscription_url",
            "suspended",
            "used_bytes"
        ]
    );
    assert_eq!(v["status"], "opened");
}

/// A plan whose offer expires leaves the shop a day before (E5 of the
/// 2026-12-18 review): not listed, refused for a new checkout, and shown
/// in `queue`. Orders already bound keep their plan.
#[tokio::test]
async fn a_plan_whose_offer_expires_leaves_the_shop() {
    use sulam_control::admin::{self, Cmd};
    use sulam_control::config::SALE_MARGIN_SECS;
    let mut env = Env::new("pages-offer-expiry", true);
    let expiry = T0 + SALE_MARGIN_SECS + 3_600;
    env.cfg.plans[0].expiry = Some(expiry);
    let app = env.open();
    let shop = page(&app, "/?lang=en").await;
    assert!(shop.contains("action=\"/buy\""), "{shop}");
    let q = admin::run(&app, Cmd::Queue).await;
    assert_eq!(q["offers_expiring"][0]["state"], "expires_soon");

    env.clock.set(T0 + 3_600);
    let shop = page(&app, "/?lang=en").await;
    assert!(!shop.contains("action=\"/buy\""), "{shop}");
    let r = web::handle(app.clone(), Req::new("POST", "/buy", b"plan=p100")).await;
    assert_eq!(r.status, 404);
    let r = web::handle(
        app.clone(),
        Req::new(
            "POST",
            "/api/checkout",
            json!({"plan": "p100"}).to_string().as_bytes(),
        ),
    )
    .await;
    assert_eq!(r.status, 404);
    let r = get(&app, "/api/plans", "").await;
    assert_eq!(
        serde_json::from_slice::<Value>(&r.body).unwrap()["plans"],
        json!([])
    );
    let q = admin::run(&app, Cmd::Queue).await;
    assert_eq!(
        q["offers_expiring"],
        json!([{"plan": "p100", "expiry": expiry, "state": "off_sale"}])
    );
    assert!(
        app.cfg.plan("p100").is_some(),
        "orders still find their plan"
    );
}

/// A plan whose order limit is reached shows "Sold out" instead of Buy,
/// says so in /api/plans, and makes no checkout (E1 of the 2026-12-18
/// review). Only orders opened or on their way to opening count.
#[tokio::test]
async fn a_plan_at_its_order_limit_is_sold_out() {
    let mut env = Env::new("pages-sold-out", true);
    env.cfg.plans[0].order_limit = Some(1);
    env.order_ready(BUYER);
    let app = env.open();
    let shop = page(&app, "/?lang=en").await;
    assert!(shop.contains("action=\"/buy\""), "{shop}");
    assert!(!shop.contains("Sold out"));

    // A receipt pasted, not yet paid: does not count.
    sulam_control::orders::accept_receipt(&app, None, &receipt(TERMS, BUYER), None, None)
        .await
        .unwrap();
    app.write(|d| {
        d.orders.get_mut(ORDER_ID).unwrap().status =
            sulam_control::store::OrderStatus::AwaitingPayment
    })
    .await
    .unwrap();
    assert!(page(&app, "/?lang=en").await.contains("action=\"/buy\""));

    // Opened: the limit is reached.
    app.write(|d| {
        d.orders.get_mut(ORDER_ID).unwrap().status = sulam_control::store::OrderStatus::Opened
    })
    .await
    .unwrap();
    for (lang, word) in [("en", "Sold out"), ("zh", "已售罄")] {
        let shop = page(&app, &format!("/?lang={lang}")).await;
        assert!(!shop.contains("action=\"/buy\""), "{shop}");
        assert!(shop.contains(word), "{shop}");
    }
    let r = get(&app, "/api/plans", "").await;
    let v: Value = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(v["plans"][0]["sold_out"], true);
    let r = web::handle(app.clone(), Req::new("POST", "/buy", b"plan=p100")).await;
    assert_eq!(r.status, 409);
    assert!(r.body_str().contains("sold_out"));
    let r = web::handle(
        app.clone(),
        Req::new(
            "POST",
            "/api/checkout",
            json!({"plan": "p100"}).to_string().as_bytes(),
        ),
    )
    .await;
    assert_eq!(r.status, 409);
}
