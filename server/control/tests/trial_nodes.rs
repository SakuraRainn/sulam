//! Trial nodes (docs/design/control.md#trial-nodes): which nodes a
//! subscription lists in each order state, in all three formats; the order
//! page and its JSON; the shop's sentence; the console's warning; the
//! operator's commands.

mod common;

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::*;
use serde_json::{Value, json};
use sulam_control::admin::{self, Cmd};
use sulam_control::app::App;
use sulam_control::http::{Req, Resp};
use sulam_control::store::{OrderRec, OrderStatus};
use sulam_control::{mgmt, subscription, web};

async fn get(app: &Arc<App>, target: &str) -> Resp {
    web::handle(app.clone(), Req::new("GET", target, b"")).await
}

/// Joins a node through the management handler, with the marks given to
/// its token. Answers its node id.
async fn join(app: &Arc<App>, name: &str, host: &str, trial: bool, region: Option<&str>) -> String {
    let token = mgmt::issue_marked_token(app, name, trial, region.map(String::from))
        .await
        .unwrap();
    let t = sulam_core::protocol::JoinToken::decode(&token).unwrap();
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let mut p = rcgen::CertificateParams::default();
    p.distinguished_name = rcgen::DistinguishedName::new();
    let csr = p.serialize_request(&key).unwrap().pem().unwrap();
    let body = json!({"secret": t.secret.expose(), "csr": csr, "name": name, "version": "0.0.0",
        "endpoints": {"vless": {"host": host, "port": 443, "sni": "www.example.com", "reality_public_key": "PK", "short_id": "ab"},
                      "hy2": {"host": host, "port": 443, "sni": host}}});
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

/// A checkout bound to an opened order (credential at the trial cap).
/// Answers the checkout secret and the subscription token.
async fn opened(env: &Env, app: &Arc<App>) -> (String, String) {
    env.order_ready(BUYER);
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
    assert_eq!(get(app, &target).await.status, 303);
    let tok = app
        .read(|d| {
            let o = &d.orders[ORDER_ID];
            assert_eq!(o.status, OrderStatus::Opened);
            let cid = o.credential_id.clone().unwrap();
            d.credentials[&cid].sub_token.expose().to_string()
        })
        .await;
    (c, tok)
}

async fn set(app: &App, f: impl FnOnce(&mut OrderRec)) {
    app.write(|d| f(d.orders.get_mut(ORDER_ID).unwrap()))
        .await
        .unwrap();
}

/// The hosts each format lists, after checking the format is whole.
async fn hosts(app: &Arc<App>, tok: &str) -> Vec<String> {
    let r = get(app, &format!("/sub/{tok}?format=v2rayn")).await;
    assert_eq!(r.status, 200);
    let list = String::from_utf8(STANDARD.decode(r.body_str()).unwrap()).unwrap();
    let mut from_list: Vec<String> = list
        .lines()
        .filter(|l| l.starts_with("vless://"))
        .map(|l| {
            l.split('@')
                .nth(1)
                .unwrap()
                .split(':')
                .next()
                .unwrap()
                .to_string()
        })
        .collect();
    from_list.sort();

    let r = get(app, &format!("/sub/{tok}?format=sing-box")).await;
    assert_eq!(r.status, 200);
    let sb: Value = serde_json::from_str(&r.body_str()).unwrap();
    let mut from_sb: Vec<String> = sb["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["type"] == "vless")
        .map(|o| o["server"].as_str().unwrap().to_string())
        .collect();
    from_sb.sort();

    let r = get(app, &format!("/sub/{tok}?format=clash")).await;
    assert_eq!(r.status, 200);
    let y = r.body_str();
    let mut from_clash: Vec<String> = y
        .lines()
        .filter(|l| l.contains("type: vless"))
        .map(|l| {
            l.split("server: \"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
                .to_string()
        })
        .collect();
    from_clash.sort();

    assert_eq!(from_list, from_sb, "v2rayN and sing-box differ");
    assert_eq!(from_list, from_clash, "v2rayN and Clash differ");
    from_list
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[tokio::test]
async fn the_subscription_lists_trial_nodes_until_the_payment_is_released() {
    let env = Env::new("trial-states", true);
    let app = env.open();
    join(&app, "trial-a", "trial.example", true, Some("Tokyo")).await;
    join(&app, "full-b", "full.example", false, Some("Osaka")).await;
    let (c, tok) = opened(&env, &app).await;
    let trial = strs(&["trial.example"]);
    let every = strs(&["full.example", "trial.example"]);

    // Refundable: opened, delivered, in a dispute not yet ruled, a ruling
    // whose outcome is not applied yet.
    assert_eq!(hosts(&app, &tok).await, trial, "opened");
    set(&app, |o| {
        o.status = OrderStatus::Delivered;
        o.delivered_at = Some(T0);
    })
    .await;
    assert_eq!(hosts(&app, &tok).await, trial, "delivered");
    for state in ["disputed", "awaitRedraw", "ruled", "settled", "lapsed"] {
        set(&app, |o| o.eravon_state = state.into()).await;
        assert_eq!(hosts(&app, &tok).await, trial, "{state}");
    }

    // The order page and its JSON show the same list.
    let page = get(&app, &format!("/order?c={c}&lang=en")).await.body_str();
    assert!(
        page.contains("<li>trial-a <span class=\"mut\">Tokyo</span></li>"),
        "{page}"
    );
    assert!(
        !page.contains("full-b") && !page.contains("Osaka"),
        "{page}"
    );
    assert!(!page.contains("More nodes are now available"), "{page}");
    let j: Value =
        serde_json::from_str(&get(&app, &format!("/api/orders/{c}")).await.body_str()).unwrap();
    assert_eq!(j["nodes"], json!([{"name": "trial-a", "region": "Tokyo"}]));
    assert_eq!(j["more_nodes"], json!(false));

    // Released: the window passed, Keep and unlock, or a ruling that gives
    // the seller any share all end as Unlocked (orders::lift).
    for (state, dispute_tx) in [
        ("completed", None),
        ("ruled", Some("0xd1")),
        ("settled", Some("0xd2")),
    ] {
        set(&app, |o| {
            o.status = OrderStatus::Unlocked;
            o.eravon_state = state.into();
            o.dispute_tx = dispute_tx.map(String::from);
        })
        .await;
        assert_eq!(hosts(&app, &tok).await, every, "{state}");
    }

    let en = get(&app, &format!("/order?c={c}&lang=en")).await.body_str();
    assert!(
        en.contains("<p class=\"note\">More nodes are now available. Refresh the subscription in your app to get them.</p>"),
        "{en}"
    );
    assert!(en.contains("full-b") && en.contains("trial-a"), "{en}");
    let zh = get(&app, &format!("/order?c={c}&lang=zh")).await.body_str();
    assert!(
        zh.contains("现在有更多节点可用。请在应用中更新订阅以获取它们。"),
        "{zh}"
    );
    let j: Value =
        serde_json::from_str(&get(&app, &format!("/api/orders/{c}")).await.body_str()).unwrap();
    assert_eq!(j["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(j["more_nodes"], json!(true));
}

#[tokio::test]
async fn without_trial_nodes_every_node_is_listed_as_before() {
    let env = Env::new("trial-none", true);
    let app = env.open();
    join(&app, "a", "a.example", false, None).await;
    join(&app, "b", "b.example", false, Some("Osaka")).await;
    let (c, tok) = opened(&env, &app).await;
    let every = strs(&["a.example", "b.example"]);

    for status in [
        OrderStatus::Opened,
        OrderStatus::Delivered,
        OrderStatus::Unlocked,
    ] {
        set(&app, |o| o.status = status).await;
        assert_eq!(hosts(&app, &tok).await, every, "{status:?}");
        // The same bytes as before trial nodes: every serving node, rendered
        // by the unchanged format functions.
        let (cred, nodes) = app
            .read(|d| {
                let cid = d.orders[ORDER_ID].credential_id.clone().unwrap();
                let c = d.credentials[&cid].clone();
                let n: Vec<_> = d.serving_nodes(T0).into_iter().cloned().collect();
                (c, n)
            })
            .await;
        let refs: Vec<_> = nodes.iter().collect();
        assert_eq!(
            get(&app, &format!("/sub/{tok}?format=v2rayn"))
                .await
                .body_str(),
            subscription::v2rayn(&cred, &refs)
        );
        assert_eq!(
            get(&app, &format!("/sub/{tok}?format=clash"))
                .await
                .body_str(),
            subscription::clash(&cred, &refs)
        );
        assert_eq!(
            get(&app, &format!("/sub/{tok}?format=sing-box"))
                .await
                .body_str(),
            serde_json::to_string_pretty(&subscription::sing_box(&cred, &refs)).unwrap()
        );
    }
    // No note about more nodes, and no shop sentence.
    let page = get(&app, &format!("/order?c={c}&lang=en")).await.body_str();
    assert!(!page.contains("More nodes are now available"), "{page}");
    let shop = get(&app, "/").await.body_str();
    assert!(
        !shop.contains("trial nodes") && !shop.contains("<dt>Nodes</dt>"),
        "{shop}"
    );
    let shop = get(&app, "/?lang=zh").await.body_str();
    assert!(!shop.contains("试用节点"), "{shop}");

    // A trial node that was removed no longer counts.
    let t = join(&app, "gone", "gone.example", true, None).await;
    mgmt::remove_node(&app, &t).await.unwrap();
    set(&app, |o| o.status = OrderStatus::Delivered).await;
    assert_eq!(hosts(&app, &tok).await, every);
}

#[tokio::test]
async fn with_every_trial_node_down_the_list_is_empty_valid_and_the_console_warns() {
    let env = Env::new("trial-down", true);
    let app = env.open();
    let t = join(&app, "trial-a", "trial.example", true, None).await;
    join(&app, "full-b", "full.example", false, None).await;
    let (c, tok) = opened(&env, &app).await;

    let q = admin::run(&app, Cmd::Queue).await;
    assert_eq!(q["trial_nodes"], json!({"marked": 1, "up": 1}));

    // The trial node stops reporting.
    app.write(|d| {
        let n = d.nodes.get_mut(&t).unwrap();
        n.joined_at = T0 - 10_000;
        n.last_report_at = Some(T0 - 10_000);
    })
    .await
    .unwrap();
    assert_eq!(hosts(&app, &tok).await, Vec::<String>::new());

    // Each format is still whole, and nothing goes out unproxied.
    let r = get(&app, &format!("/sub/{tok}?format=v2rayn")).await;
    assert_eq!(r.body_str(), "");
    assert!(r.headers.iter().any(|(k, _)| k == "subscription-userinfo"));
    let sb: Value = serde_json::from_str(
        &get(&app, &format!("/sub/{tok}?format=sing-box"))
            .await
            .body_str(),
    )
    .unwrap();
    assert_eq!(
        sb["outbounds"],
        json!([{"type": "direct", "tag": "direct"}])
    );
    assert_eq!(
        sb["route"]["rules"],
        json!([{"inbound": ["tun-in"], "action": "reject"}])
    );
    let y = get(&app, &format!("/sub/{tok}?format=clash"))
        .await
        .body_str();
    assert!(y.contains("\nproxies: []\n"), "{y}");
    assert!(
        y.contains("  - {name: Proxy, type: select, proxies: [REJECT]}\n"),
        "{y}"
    );
    assert!(y.ends_with("rules:\n  - MATCH,Proxy\n"), "{y}");
    assert!(!y.contains("DIRECT"), "{y}");

    let page = get(&app, &format!("/order?c={c}&lang=en")).await.body_str();
    assert!(page.contains("No node is up right now."), "{page}");
    assert!(!page.contains("full-b"), "{page}");

    for cmd in [Cmd::Queue, Cmd::NodeList] {
        let v = admin::run(&app, cmd).await;
        assert_eq!(v["trial_nodes"]["marked"], json!(1));
        assert_eq!(v["trial_nodes"]["up"], json!(0));
        assert_eq!(v["trial_nodes"]["warning"], json!(admin::TRIAL_NODES_DOWN));
    }

    // Released orders are not held back by it.
    set(&app, |o| o.status = OrderStatus::Unlocked).await;
    assert_eq!(hosts(&app, &tok).await, strs(&["full.example"]));
}

#[tokio::test]
async fn the_operator_marks_nodes_and_the_shop_names_their_regions() {
    let env = Env::new("trial-shop", true);
    let app = env.open();
    let a = join(&app, "a", "a.example", false, None).await;
    let b = join(&app, "b", "b.example", false, None).await;
    let x = join(&app, "x", "x.example", false, None).await;

    // Node add: the token's marks reach the node.
    let v = admin::run(
        &app,
        serde_json::from_value(
            json!({"cmd": "node_add", "name": "t", "trial": true, "region": " Tokyo "}),
        )
        .unwrap(),
    )
    .await;
    assert_eq!(v["ok"], json!(true), "{v}");
    let tok = app.read(|d| d.tokens.last().cloned().unwrap()).await;
    assert!(tok.trial);
    assert_eq!(tok.region.as_deref(), Some("Tokyo"));
    for bad in [json!("a\nb"), json!("x".repeat(41)), json!("Tok\u{202e}yo")] {
        let v = admin::run(
            &app,
            serde_json::from_value(json!({"cmd": "node_add", "trial": true, "region": bad}))
                .unwrap(),
        )
        .await;
        assert_eq!(v["ok"], json!(false), "{v}");
    }

    let node_set = |id: &str, v: Value| {
        let mut m = json!({"cmd": "node_set", "node_id": id});
        for (k, x) in v.as_object().unwrap() {
            m[k] = x.clone();
        }
        serde_json::from_value::<Cmd>(m).unwrap()
    };
    assert_eq!(
        admin::run(
            &app,
            node_set(&a, json!({"trial": true, "region": "Tokyo"}))
        )
        .await["ok"],
        json!(true)
    );
    assert_eq!(
        admin::run(&app, node_set(&b, json!({"region": "<b>Seoul</b> & co"}))).await["ok"],
        json!(true)
    );
    let r = admin::run(&app, node_set(&x, json!({}))).await;
    assert_eq!(r["error"], json!("nothing_to_set"));
    let r = admin::run(&app, node_set("nope", json!({"trial": true}))).await;
    assert_eq!(r["error"], json!("no_such_node"));
    let r = admin::run(&app, node_set(&x, json!({"region": "a\u{7}b"}))).await;
    assert_eq!(r["error"], json!("region_characters"));

    let list = admin::run(&app, Cmd::NodeList).await;
    let row = |id: &str| {
        list["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["node_id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(row(&a)["trial"], json!(true));
    assert_eq!(row(&a)["region"], json!("Tokyo"));
    assert_eq!(row(&b)["trial"], json!(false));
    assert_eq!(row(&x)["region"], Value::Null);

    // One trial node in Tokyo; all nodes: Tokyo, Seoul (escaped), and x
    // without a region, counted but not named.
    let en = get(&app, "/").await.body_str();
    assert!(
        en.contains("<dt>Nodes</dt><dd>During the refund window, the subscription uses trial nodes, in Tokyo; after it, every node, in &lt;b&gt;Seoul&lt;/b&gt; &amp; co, Tokyo and 1 other location.</dd>"),
        "{en}"
    );
    assert!(!en.contains("<b>Seoul"), "{en}");
    let zh = get(&app, "/?lang=zh").await.body_str();
    assert!(
        zh.contains("<dt>节点</dt><dd>退款期限内，订阅只使用试用节点（位于 Tokyo）；期限过后使用全部节点（位于 &lt;b&gt;Seoul&lt;/b&gt; &amp; co、Tokyo 及另外 1 个地点）。</dd>"),
        "{zh}"
    );

    // Regions cleared: the nodes are counted only.
    for id in [&a, &b] {
        admin::run(&app, node_set(id, json!({"region": ""}))).await;
    }
    let en = get(&app, "/").await.body_str();
    assert!(
        en.contains("uses trial nodes, in 1 unnamed location; after it, every node, in 3 unnamed locations.</dd>"),
        "{en}"
    );
    let zh = get(&app, "/?lang=zh").await.body_str();
    assert!(
        zh.contains(
            "试用节点（位于 1 个未注明的地点）；期限过后使用全部节点（位于 3 个未注明的地点）。"
        ),
        "{zh}"
    );

    // No trial node left: the sentence goes.
    admin::run(&app, node_set(&a, json!({"trial": false}))).await;
    let en = get(&app, "/").await.body_str();
    assert!(!en.contains("<dt>Nodes</dt>"), "{en}");
}
