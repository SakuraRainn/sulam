//! The web listener: buyer API for apps/web, the buyer pages (`page.rs`),
//! the Eravon return page, and the subscription endpoint
//! (docs/design/control.md, docs/design/web.md).
//!
//! Access to an order is by its checkout secret, made when the buyer
//! presses "Pay" and carried in the return address
//! (`https://<site>/paid?c=<secret>`); only its SHA-256 is stored. Wallet
//! sign-in (Sign-In with Ethereum, docs/design/web.md) is a STUB here:
//! `POST /api/signin` answers 501.
//!
//! G1: no answer of this listener holds a buyer's address. G6: no request
//! is logged (`http.rs`).

use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;

use crate::app::App;
use crate::config::REFUND_WINDOW_SECS;
use crate::http::{Req, Resp};
use crate::orders::{self, FlowError};
use crate::page::{self, Lang, Msg, NodeLine, OrderView, Shown, Site, Unopened};
use crate::store::{Data, OrderRec, OrderStatus};
use crate::subscription::{self, Format};
use crate::util;

/// The largest body of a public request (Finding 4 of the 2026-12-18
/// review): a checkout, a Refund or Keep form, a signature.
pub const BODY_LIMIT: usize = 4 * 1024;
/// The largest body of a receipt paste: the receipt
/// ([`crate::eravon::RECEIPT_MAX`]), percent-encoded at worst, and the
/// form's other fields.
pub const RECEIPT_BODY_LIMIT: usize = 3 * crate::eravon::RECEIPT_MAX + 1024;
/// Connections the web listener serves at once.
pub const MAX_CONNS: usize = 1024;

/// The body each route takes, decided before it is read: receipt pastes
/// their own limit, other posts [`BODY_LIMIT`], everything else none.
pub fn gate(method: &str, path: &str, _peer: Option<&[u8]>) -> Result<usize, Resp> {
    Ok(match (method, path) {
        ("POST", "/api/receipt" | "/order/receipt") => RECEIPT_BODY_LIMIT,
        ("POST", _) => BODY_LIMIT,
        _ => 0,
    })
}

/// The web listener's limits.
pub const LIMITS: crate::http::Limits = crate::http::Limits::new(MAX_CONNS, gate);

pub async fn handle(app: Arc<App>, req: Req) -> Resp {
    let path = req.path.clone();
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let r = match (req.method.as_str(), segs.as_slice()) {
        ("GET", [""]) => home(&app, &req).await,
        ("GET", ["style.css"]) => asset("text/css; charset=utf-8", page::STYLE),
        ("GET", ["copy.js"]) => asset("text/javascript; charset=utf-8", page::COPY_JS),
        ("GET", ["api", "plans"]) => plans(&app).await,
        ("POST", ["api", "checkout"]) => checkout(&app, &req.body).await,
        ("POST", ["buy"]) => buy(&app, &req).await,
        ("GET", ["paid"]) => paid(&app, &req).await,
        ("POST", ["api", "receipt"]) => receipt(&app, &req.body).await,
        ("GET", ["order"]) => order_page(&app, &req).await,
        ("POST", ["order", "receipt"]) => receipt_form(&app, &req).await,
        ("GET", ["api", "orders", c]) => order_json(&app, c).await,
        ("GET", ["order", "refund"]) => refund_confirm_page(&app, &req).await,
        ("POST", ["order", "refund"]) => refund_form(&app, &req).await,
        ("POST", ["api", "orders", c, "refund"]) => refund(&app, c).await,
        ("POST", ["api", "orders", c, "keep"]) => keep(&app, c, &req.body).await,
        ("POST", ["api", "signin"]) => Resp::error(501, "wallet_signin_not_implemented"),
        ("GET", ["sub", token]) => sub(&app, token, &req).await,
        _ => Resp::error(404, "not_found"),
    };
    // Pages and answers that carry secrets in their address must not leak
    // them through the Referer header.
    r.header("referrer-policy", "no-referrer")
}

fn flow_resp(e: FlowError) -> Resp {
    match e {
        FlowError::BadRequest(c) => Resp::error(400, c),
        FlowError::NotFound => Resp::error(404, "not_found"),
        FlowError::Conflict(c) => Resp::error(409, c),
        FlowError::Busy(c) => Resp::error(429, c),
        FlowError::Unavailable(_) => Resp::error(503, "try_again"),
    }
}

/// The stylesheet or script: fixed content, addressed with its hash
/// (`page::asset_version`), so it may be cached for long.
fn asset(content_type: &str, body: &str) -> Resp {
    let mut r = Resp::text(200, content_type, body);
    r.headers = vec![(
        "cache-control".into(),
        "public, max-age=31536000, immutable".into(),
    )];
    r.header("x-content-type-options", "nosniff")
}

/// A buyer page. The pages load only their own stylesheet and script and
/// post only to this site.
fn html(status: u16, doc: String) -> Resp {
    Resp::text(status, "text/html; charset=utf-8", doc)
        .header(
            "content-security-policy",
            "default-src 'none'; style-src 'self'; script-src 'self'; img-src 'self'; \
             form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
        )
        .header("x-content-type-options", "nosniff")
}

/// The header's name: the service's name, else the host of its address.
pub(crate) fn site_name(app: &App) -> &str {
    if let Some(n) = app.cfg.name.as_deref() {
        return n;
    }
    let base = app.cfg.public_base();
    let rest = base.split_once("://").map_or(base, |(_, r)| r);
    let host = rest.split('/').next().unwrap_or(rest);
    host.rsplit_once(':')
        .filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit()))
        .map_or(host, |(h, _)| h)
}

fn site<'a>(app: &'a App, lang: Lang) -> Site<'a> {
    Site {
        lang,
        name: site_name(app),
        chain_id: app.cfg.chain_id,
        token: app.cfg.token_symbol(),
        import_apps: crate::import::shown(app.cfg.import_apps.as_deref()),
    }
}

/// The language of a GET: `?lang=`, else `Accept-Language`.
fn req_lang(req: &Req) -> Lang {
    Lang::pick(req.q("lang"), &req.accept_language)
}

/// `path` with `lang` added when the request named one, for redirects.
fn keep_lang(path: &str, named: Option<&str>) -> String {
    match named.and_then(Lang::from_code) {
        Some(l) => page::with_lang(path, l),
        None => path.to_string(),
    }
}

async fn home(app: &App, req: &Req) -> Resp {
    let s = site(app, req_lang(req));
    if app.cfg.not_open {
        let title = s.lang.t("Not open yet", "尚未开张");
        return html(200, s.doc(title, "/", false, &s.not_open()));
    }
    let title = s.lang.t("Plans", "套餐");
    let places = app.read(|d| d.node_places()).await;
    let sold = sold_out(app).await;
    let plans = app
        .cfg
        .plans_for_sale(app.now())
        .map(|p| (p, sold.contains(&p.id)));
    html(
        200,
        s.doc(title, "/", false, &s.shop(plans, places.as_ref())),
    )
}

/// The plans for sale whose order limit is reached (E1 of the 2026-12-18
/// review): shown sold out, and no checkout is made for them.
async fn sold_out(app: &App) -> Vec<String> {
    let limits: Vec<(String, u64)> = app
        .cfg
        .plans_for_sale(app.now())
        .filter_map(|p| Some((p.id.clone(), p.limit()?)))
        .collect();
    if limits.is_empty() {
        return Vec::new();
    }
    app.read(|d| {
        limits
            .into_iter()
            .filter(|(id, limit)| d.orders_taken(id) >= *limit)
            .map(|(id, _)| id)
            .collect()
    })
    .await
}

async fn plans(app: &App) -> Resp {
    let sold = sold_out(app).await;
    let list: Vec<_> = app
        .cfg
        .plans_for_sale(app.now())
        .map(|p| {
            json!({
                "id": p.id, "title": p.title, "bytes": p.bytes, "days": p.days,
                "price": p.price, "link": p.link,
                "trial_cap_bytes": crate::store::trial_cap(p.bytes),
                "refund_window_secs": REFUND_WINDOW_SECS,
                "sold_out": sold.contains(&p.id),
            })
        })
        .collect();
    Resp::json(200, &json!({ "plans": list }))
}

#[derive(Deserialize)]
struct CheckoutBody {
    plan: String,
}

/// Starts a payment: a checkout secret and the Eravon call form
/// `eravon://launch?e=<link part>&max=1&back=<base64url of the return address>`
/// (manual §5.13).
async fn checkout(app: &App, body: &[u8]) -> Resp {
    let Ok(b) = serde_json::from_slice::<CheckoutBody>(body) else {
        return Resp::error(400, "bad_request");
    };
    if app.cfg.not_open {
        return Resp::error(503, "not_open");
    }
    if app.payout_check.blocks() {
        return Resp::error(503, crate::paycheck::REFUSED);
    }
    let Some(plan) = app.cfg.plan_for_sale(&b.plan, app.now()) else {
        return Resp::error(404, "unknown_plan");
    };
    if sold_out(app).await.contains(&plan.id) {
        return Resp::error(409, "sold_out");
    }
    let secret = new_checkout(app, &plan.id);
    let launch = launch_link(app, &plan.link, &secret);
    Resp::json(
        200,
        &json!({
            "checkout": secret, "launch": launch, "link": plan.link,
            "expires_in_secs": plan.checkout_ttl_secs(),
            "dashboard": format!("{}/order?c={secret}", app.cfg.public_base()),
        }),
    )
}

/// Makes a checkout for a plan; answers its secret. Nothing is written:
/// the secret carries the plan and the time (checkout.rs).
fn new_checkout(app: &App, plan_id: &str) -> String {
    app.checkout_key.issue(plan_id, app.now())
}

/// "Buy" on the home page (a form, `plan=<id>`, and the page's `lang`):
/// makes a checkout and opens its order page, which offers the pay link.
/// A form and not a link, so following links makes no checkouts.
async fn buy(app: &App, req: &Req) -> Resp {
    if app.cfg.not_open {
        return Resp::error(503, "not_open");
    }
    if app.payout_check.blocks() {
        return Resp::error(503, crate::paycheck::REFUSED);
    }
    let form = util::parse_query(&String::from_utf8_lossy(&req.body));
    let plan = util::query_get(&form, "plan").and_then(|id| app.cfg.plan_for_sale(id, app.now()));
    let Some(plan) = plan else {
        return Resp::error(404, "unknown_plan");
    };
    if sold_out(app).await.contains(&plan.id) {
        return Resp::error(409, "sold_out");
    }
    let secret = new_checkout(app, &plan.id);
    Resp::redirect(&keep_lang(
        &format!("/order?c={secret}"),
        util::query_get(&form, "lang"),
    ))
}

fn checkout_hash(c: &str) -> Option<String> {
    crate::checkout::hash_of(c)
}

/// The plain reason for a refused receipt, return or paste.
fn receipt_why(e: &FlowError) -> Msg {
    match e {
        FlowError::BadRequest("receipt_refused") => (
            "Eravon did not accept this receipt for this shop. Check that it is the receipt of this order.",
            "Eravon 认为这张回执不属于本机场。请确认它是这笔订单的回执。",
        ),
        FlowError::BadRequest("wrong_chain") => (
            "This payment is on another chain than this shop's.",
            "这笔付款不在本机场使用的链上。",
        ),
        FlowError::BadRequest(orders::SEVERAL_ORDERS) => page::SEVERAL_ORDERS_PASTED,
        FlowError::BadRequest("order_mismatch") => (
            "The order Eravon returned does not match this receipt.",
            "Eravon 返回的订单与这张回执不符。",
        ),
        FlowError::BadRequest(_) => (
            "This is not an Eravon receipt. Copy it again with <strong>Copy receipt</strong> and paste all of it.",
            "这不是 Eravon 回执。请用<strong>复制回执</strong>重新复制，并完整粘贴。",
        ),
        FlowError::Conflict("order_has_another_checkout") => (
            "This receipt belongs to another order page. Open the order page where you started this purchase.",
            "这张回执属于另一个订单页。请打开你开始这次购买的那个订单页。",
        ),
        FlowError::Conflict(_) => (
            "This order page already has another order.",
            "这个订单页已经绑定了另一笔订单。",
        ),
        FlowError::NotFound => ("This order page has expired.", "这个订单页已过期。"),
        FlowError::Busy(_) => (
            "Too many receipts are being checked right now. Your payment is safe in its escrow. Try again in a few minutes.",
            "现在要核对的回执太多。你的货款安全地存放在托管合约里。请几分钟后再试。",
        ),
        FlowError::Unavailable(_) => (
            "The receipt could not be checked now. Try again in a few minutes.",
            "现在无法核对回执。请几分钟后再试。",
        ),
    }
}

/// The Eravon return page: `eravon_status`, `eravon_receipt`,
/// `eravon_chain`, `eravon_order`, `eravon_open_tx` (manual §5.13).
async fn paid(app: &App, req: &Req) -> Resp {
    let Some(c) = req.q("c") else {
        return Resp::error(400, "no_checkout");
    };
    if checkout_hash(c).is_none() {
        return Resp::error(400, "bad_checkout");
    }
    let back = keep_lang(&format!("/order?c={c}"), req.q("lang"));
    // Without Eravon's return fields (a reload, or the plain back address
    // opened again) there is nothing to accept: go to the order page, which
    // shows the order or offers the pay link.
    let Some(receipt) = req.q("eravon_receipt") else {
        return Resp::redirect(&back);
    };
    // Several orders in one payment (Eravon 0.1.5.1 Quantity): none is bound,
    // Eravon is not called, nothing is stored or logged
    // (docs/design/checkout.md#several-orders-in-one-payment).
    if crate::eravon::several_orders(receipt, req.q("eravon_count")) {
        let s = site(app, req_lang(req));
        let chain = req
            .q("eravon_chain")
            .and_then(|n| n.parse().ok())
            .unwrap_or(app.cfg.chain_id);
        let listed = order_list(req.q("eravon_orders").unwrap_or(""));
        let title = s.lang.t("One order per checkout", "每次结账一个订单");
        let here = format!("/paid?c={c}");
        return html(
            400,
            s.doc(title, &here, false, &s.several_orders(c, chain, &listed)),
        );
    }
    match orders::accept_receipt(
        app,
        Some(c),
        receipt,
        req.q("eravon_chain"),
        req.q("eravon_order"),
    )
    .await
    {
        Ok(_) => Resp::redirect(&back),
        Err(e) => {
            let s = site(app, req_lang(req));
            let why = receipt_why(&e);
            let title = s.lang.t("Payment not confirmed", "付款尚未确认");
            let here = format!("/paid?c={c}");
            html(
                flow_resp(e).status,
                s.doc(title, &here, false, &s.not_confirmed(c, why)),
            )
        }
    }
}

/// The order addresses of `eravon_orders`: at most 10, each `0x` and 40
/// hex digits, lower-cased; anything else is left out. Order contracts,
/// public on chain, never a buyer's address (G1).
fn order_list(v: &str) -> Vec<String> {
    v.split(',')
        .map(str::trim)
        .filter(|a| {
            a.len() == 42
                && a.as_bytes()[..2].eq_ignore_ascii_case(b"0x")
                && a.as_bytes()[2..].iter().all(u8::is_ascii_hexdigit)
        })
        .map(str::to_ascii_lowercase)
        .take(10)
        .collect()
}

#[derive(Deserialize)]
struct ReceiptBody {
    checkout: String,
    receipt: String,
}

/// A buyer who did not come back pastes the receipt Eravon shows
/// ("Copy receipt", manual §6.2).
async fn receipt(app: &App, body: &[u8]) -> Resp {
    let Ok(b) = serde_json::from_slice::<ReceiptBody>(body) else {
        return Resp::error(400, "bad_request");
    };
    match paste_receipt(app, &b.checkout, &b.receipt).await {
        Ok(()) => order_json(app, &b.checkout).await,
        Err(e) => flow_resp(e),
    }
}

/// A pasted receipt for checkout `c`, from the API or the order page's
/// form: the same checks either way. Nothing here logs the receipt or `c`.
async fn paste_receipt(app: &App, c: &str, receipt: &str) -> Result<(), FlowError> {
    orders::accept_receipt(app, Some(c), receipt, None, None)
        .await
        .map(|_| ())
}

/// A posted form's fields and language (the form's `lang`, else
/// `Accept-Language`).
fn form_of(req: &Req) -> (Vec<(String, String)>, Lang) {
    let form = util::parse_query(&String::from_utf8_lossy(&req.body));
    let lang = Lang::pick(util::query_get(&form, "lang"), &req.accept_language);
    (form, lang)
}

/// The order page's receipt form (`c`, `receipt`, `lang`): back to the
/// order, or the order page with a plain reason. Like the Refund form it
/// needs the checkout secret, which a page on another site does not know.
async fn receipt_form(app: &App, req: &Req) -> Resp {
    let (form, lang) = form_of(req);
    let Some(c) = util::query_get(&form, "c").map(String::from) else {
        return Resp::error(400, "bad_request");
    };
    if checkout_hash(&c).is_none() {
        return no_order_page(app, lang);
    }
    let receipt = util::query_get(&form, "receipt").unwrap_or("");
    match paste_receipt(app, &c, receipt).await {
        Ok(()) => Resp::redirect(&keep_lang(
            &format!("/order?c={c}"),
            util::query_get(&form, "lang"),
        )),
        Err(e) => {
            let why = receipt_why(&e);
            let status = flow_resp(e).status;
            let mut r = order_page_for(app, &c, lang, Some(why)).await;
            if r.status == 200 {
                r.status = status;
            }
            r
        }
    }
}

/// What the buyer sees of an order. No address of anyone (G1).
fn view(app: &App, d: &Data, o: &OrderRec) -> OrderView {
    let now = app.now();
    let plan = o.plan_id.as_ref().and_then(|p| app.cfg.plan(p));
    let cred = o.credential_id.as_ref().and_then(|c| d.credentials.get(c));
    let refund_until = o.delivered_at.map(|t| t + REFUND_WINDOW_SECS);
    let in_dispute = orders::in_dispute(o);
    let can_refund = !in_dispute
        && match o.status {
            OrderStatus::Opened => true,
            OrderStatus::Delivered => refund_until.is_some_and(|t| now < t),
            _ => false,
        };
    OrderView {
        status: o.status,
        plan: plan.cloned(),
        sub_url: cred
            .filter(|c| !c.suspended)
            .map(|c| app.subscription_url(c.sub_token.expose())),
        cap: cred.map(|c| c.cap_bytes),
        used: cred.map(|c| c.used),
        expires_at: cred.map(|c| c.expires_at),
        refund_until,
        can_refund,
        can_keep: o.status == OrderStatus::Delivered && !in_dispute,
        in_dispute,
        dispute_closed: o.dispute_tx.is_some(),
        suspended: cred.is_some_and(|c| c.suspended),
        eravon_state: o.eravon_state.clone(),
        refund_owed: o.note == crate::note::Note::RefundOwed,
        unopened: unopened(o),
        chain_id: o.chain_id,
        instance: o.instance.clone(),
        // The same list as the subscription, worked out the same way.
        nodes: cred
            .map(|c| {
                d.sub_nodes(&c.id, now)
                    .into_iter()
                    .enumerate()
                    .map(|(i, n)| NodeLine {
                        name: subscription::node_label(i, n),
                        region: n.region.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        more_nodes: d.trial_marked() && cred.is_some_and(|c| d.released(&c.id)),
        rescreen: o.status == OrderStatus::Flagged
            && o.flag.as_deref() == Some(crate::screening::PAYER_UNREAD),
    }
}

/// An `Ended` order that was never opened, and whether its payment is
/// known to be back. Never opened: no credential and no opening
/// transaction. Only `orders::opened` gives an order either, and `close`
/// keeps `credential_id`, so an order that was opened keeps the sign
/// after it ends. Back: the seller's send returned it (`refund_tx`), or
/// the chain reads `cancelled`, the escrow in its refunded phase with no
/// seats (../eravon crates/eravon-watch/src/poll.rs `standing`). `expired`
/// and `revoked` say only that it can no longer open.
fn unopened(o: &OrderRec) -> Option<Unopened> {
    if o.status != OrderStatus::Ended || o.credential_id.is_some() || o.open_tx.is_some() {
        return None;
    }
    Some(if o.refund_tx.is_some() || o.eravon_state == "cancelled" {
        Unopened::Returned
    } else {
        Unopened::MaybeInEscrow
    })
}

/// The JSON answer of `GET /api/orders/<c>` for an order.
fn view_json(v: &OrderView) -> serde_json::Value {
    json!({
        "status": v.status.word(),
        "plan": v.plan.as_ref().map(|p| json!({"id": p.id, "title": p.title, "bytes": p.bytes, "days": p.days})),
        "subscription_url": v.sub_url,
        "cap_bytes": v.cap,
        "used_bytes": v.used,
        "expires_at": v.expires_at,
        "refund_until": v.refund_until,
        "can_refund": v.can_refund,
        "can_keep": v.can_keep,
        "in_dispute": v.in_dispute,
        "dispute_closed": v.dispute_closed,
        "suspended": v.suspended,
        "nodes": v.nodes.iter().map(|n| json!({"name": n.name, "region": n.region})).collect::<Vec<_>>(),
        "more_nodes": v.more_nodes,
    })
}

/// The link that opens the plan in the Eravon app and returns the buyer to
/// `/paid` with their checkout: the plan's `eravon://open` link as
/// `eravon://launch` with a `back` address and at most one order per
/// payment (`max=1`, which an Eravon before 0.1.6 passes over; v0.1.7
/// crates/eravon-cli/src/deskops/launch.rs `split`).
fn launch_link(app: &App, plan_link: &str, secret: &str) -> String {
    let back = format!("{}/paid?c={secret}", app.cfg.public_base());
    let e = plan_link.strip_prefix("eravon://open?e=").unwrap_or("");
    format!(
        "eravon://launch?e={e}&max=1&back={}",
        util::b64url(back.as_bytes())
    )
}

/// The profile name proxy apps show for the subscription. `filename*`
/// (RFC 6266) comes first; the plain `filename` has no quotes, since an
/// older Clash Verge Rev kept them and showed `\"sulam\"` (seen 2026-12-14).
/// Current Clash Verge Rev reads either (crates/clash-verge-subscription
/// `disposition_filename`).
pub const PROFILE_DISPOSITION: &str = "attachment; filename*=UTF-8''sulam; filename=sulam";

/// What checkout `c` shows, or `None` if there is no such checkout.
async fn shown(app: &App, c: &str) -> Option<Shown> {
    let h = checkout_hash(c)?;
    let now = app.now();
    app.read(|d| {
        let Some(co) = d.checkouts.get(&h) else {
            // Not stored: a checkout no order is bound to yet (checkout.rs).
            let (plan_id, _) = crate::checkout::unbound(&app.cfg, &app.checkout_key, c, now)?;
            let plan = app.cfg.plan(&plan_id);
            return Some(Shown::Unpaid {
                pay: plan.map(|p| launch_link(app, &p.link, c)),
                plan: plan.cloned().map(Box::new),
                plan_id,
            });
        };
        Some(match co.order_id.as_ref().and_then(|id| d.orders.get(id)) {
            Some(o) => Shown::Order(Box::new(view(app, d, o))),
            // No order yet: not paid, or paid and not seen yet. The page
            // offers the same pay link the checkout gave.
            None => {
                let plan = app.cfg.plan(&co.plan_id);
                Shown::Unpaid {
                    plan_id: co.plan_id.clone(),
                    pay: plan.map(|p| launch_link(app, &p.link, c)),
                    plan: plan.cloned().map(Box::new),
                }
            }
        })
    })
    .await
}

async fn order_json(app: &App, c: &str) -> Resp {
    match shown(app, c).await {
        Some(Shown::Order(v)) => Resp::json(200, &view_json(&v)),
        Some(Shown::Unpaid { plan_id, pay, .. }) => Resp::json(
            200,
            &json!({"status": "awaiting_return", "plan": {"id": plan_id}, "pay_url": pay}),
        ),
        None => Resp::error(404, "not_found"),
    }
}

fn no_order_page(app: &App, lang: Lang) -> Resp {
    let s = site(app, lang);
    html(
        404,
        s.doc(s.lang.t("Order", "订单"), "/", false, &s.no_order()),
    )
}

/// The order page.
async fn order_page(app: &App, req: &Req) -> Resp {
    let Some(c) = req.q("c") else {
        return Resp::error(404, "not_found");
    };
    order_page_for(app, c, req_lang(req), None).await
}

/// The order page of checkout `c`, with `error` (a fixed sentence, never
/// the buyer's input) at the top when a form was refused.
async fn order_page_for(app: &App, c: &str, lang: Lang, error: Option<Msg>) -> Resp {
    let Some(v) = shown(app, c).await else {
        return no_order_page(app, lang);
    };
    let s = site(app, lang);
    let p = s.order(c, &v, error, app.now());
    html(
        200,
        s.doc(&p.title, &format!("/order?c={c}"), p.refresh, &p.body),
    )
}

/// Asks before refunding; the refund itself is a POST.
async fn refund_confirm_page(app: &App, req: &Req) -> Resp {
    let Some(c) = req.q("c") else {
        return Resp::error(404, "not_found");
    };
    let lang = req_lang(req);
    let Some(v) = shown(app, c).await else {
        return no_order_page(app, lang);
    };
    let s = site(app, lang);
    let title = s.lang.t("Refund", "退款");
    let here = format!("/order/refund?c={c}");
    let Shown::Order(v) = v else {
        return html(
            409,
            s.doc(title, &here, false, &s.refund_refused(c, NO_REFUND, None)),
        );
    };
    if !v.can_refund {
        let ended = v.refund_until.filter(|t| app.now() >= *t);
        return html(
            409,
            s.doc(title, &here, false, &s.refund_refused(c, NO_REFUND, ended)),
        );
    }
    let price = v.plan.as_ref().map(|p| p.price.as_str());
    html(200, s.doc(title, &here, false, &s.refund_confirm(c, price)))
}

const NO_REFUND: Msg = (
    "This order can no longer be refunded here.",
    "这笔订单已不能在这里退款。",
);

/// The confirmed refund from the order page's form; back to the order.
async fn refund_form(app: &App, req: &Req) -> Resp {
    let (form, lang) = form_of(req);
    let Some(c) = util::query_get(&form, "c").map(String::from) else {
        return Resp::error(400, "bad_request");
    };
    let Some(h) = checkout_hash(&c) else {
        return Resp::error(404, "not_found");
    };
    match orders::request_refund(app, &h).await {
        Ok(()) => Resp::redirect(&keep_lang(
            &format!("/order?c={c}"),
            util::query_get(&form, "lang"),
        )),
        Err(FlowError::NotFound) => no_order_page(app, lang),
        Err(e) => {
            let s = site(app, lang);
            let body = match &e {
                FlowError::Conflict("in_dispute") => s.refund_refused(
                    &c,
                    (
                        "A dispute is open in Eravon. The judge decides.",
                        "Eravon 中有一项争议正在进行，由判官裁决。",
                    ),
                    None,
                ),
                FlowError::Unavailable(_) => s.refund_failed(&c),
                _ => s.refund_refused(&c, NO_REFUND, None),
            };
            let here = format!("/order?c={c}");
            html(
                flow_resp(e).status,
                s.doc(s.lang.t("Refund", "退款"), &here, false, &body),
            )
        }
    }
}

async fn refund(app: &App, c: &str) -> Resp {
    let Some(h) = checkout_hash(c) else {
        return Resp::error(404, "not_found");
    };
    match orders::request_refund(app, &h).await {
        Ok(()) => order_json(app, c).await,
        Err(e) => flow_resp(e),
    }
}

#[derive(Deserialize, Default)]
struct KeepBody {
    #[serde(default)]
    sig: Option<String>,
}

async fn keep(app: &App, c: &str, body: &[u8]) -> Resp {
    let Some(h) = checkout_hash(c) else {
        return Resp::error(404, "not_found");
    };
    let b: KeepBody = if body.is_empty() {
        KeepBody::default()
    } else {
        match serde_json::from_slice(body) {
            Ok(b) => b,
            Err(_) => return Resp::error(400, "bad_request"),
        }
    };
    match orders::keep(app, &h, b.sig.as_deref()).await {
        Ok(orders::Kept::Unlocked) => order_json(app, c).await,
        Ok(orders::Kept::Pending) => Resp::json(
            202,
            &json!({
                "status": "confirm_pending",
                "say": "The confirmation was sent. The cap lifts once it is on chain.",
            }),
        ),
        Ok(orders::Kept::ConfirmInEravon) => Resp::json(
            202,
            &json!({
                "status": "confirm_in_eravon",
                "say": "Open this order in the Eravon app and confirm it. Confirming gives up the refund; the cap lifts once the confirmation is on chain.",
            }),
        ),
        Err(e) => flow_resp(e),
    }
}

/// `GET /sub/<token>[?format=sing-box|clash|v2rayn]`.
async fn sub(app: &App, token: &str, req: &Req) -> Resp {
    if token.len() < 20 || token.len() > 64 {
        return Resp::error(404, "not_found");
    }
    let now = app.now();
    let out = app
        .read(|d| {
            let c = d.credential_by_sub_token(token)?;
            if c.suspended || c.expires_at <= now {
                return None;
            }
            // Only trial nodes until the payment is released
            // (docs/design/control.md#trial-nodes); worked out per request.
            let nodes = d.sub_nodes(&c.id, now);
            let f = Format::pick(req.q("format"), &req.user_agent);
            let (ct, body) = match f {
                Format::V2rayN => ("text/plain; charset=utf-8", subscription::v2rayn(c, &nodes)),
                Format::SingBox => (
                    "application/json",
                    serde_json::to_string_pretty(&subscription::sing_box(c, &nodes))
                        .unwrap_or_default(),
                ),
                Format::Clash => ("text/yaml; charset=utf-8", subscription::clash(c, &nodes)),
            };
            Some((ct, body, subscription::userinfo(c)))
        })
        .await;
    match out {
        Some((ct, body, info)) => Resp::text(200, ct, body)
            .header("subscription-userinfo", &info)
            .header("profile-update-interval", "12")
            .header("content-disposition", PROFILE_DISPOSITION),
        None => Resp::error(404, "not_found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finding 4 of the 2026-12-18 review: small bodies on public routes;
    /// only a receipt paste takes a receipt's size.
    #[test]
    fn public_routes_take_small_bodies() {
        assert_eq!(gate("GET", "/", None).unwrap(), 0);
        assert_eq!(gate("GET", "/sub/x", None).unwrap(), 0);
        assert_eq!(gate("POST", "/buy", None).unwrap(), BODY_LIMIT);
        assert_eq!(gate("POST", "/api/checkout", None).unwrap(), BODY_LIMIT);
        for p in ["/api/receipt", "/order/receipt"] {
            let l = gate("POST", p, None).unwrap();
            assert!(l > 3 * crate::eravon::RECEIPT_MAX && l < 64 * 1024, "{p}");
        }
    }
}
