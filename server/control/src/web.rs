//! The web listener: buyer API for apps/web, the Eravon return page, and
//! the subscription endpoint (docs/design/control.md, docs/design/web.md).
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
use crate::config::{BYTES_PER_GB, CHECKOUT_TTL_SECS, REFUND_WINDOW_SECS, TRIAL_CAP_PERCENT};
use crate::http::{Req, Resp};
use crate::orders::{self, FlowError};
use crate::store::{CheckoutRec, Data, OrderRec, OrderStatus};
use crate::subscription::{self, Format};
use crate::util;

pub const BODY_LIMIT: usize = 64 * 1024;

pub async fn handle(app: Arc<App>, req: Req) -> Resp {
    let path = req.path.clone();
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let r = match (req.method.as_str(), segs.as_slice()) {
        ("GET", [""]) => home(&app),
        ("GET", ["api", "plans"]) => plans(&app),
        ("POST", ["api", "checkout"]) => checkout(&app, &req.body).await,
        ("POST", ["buy"]) => buy(&app, &req.body).await,
        ("GET", ["paid"]) => paid(&app, &req).await,
        ("POST", ["api", "receipt"]) => receipt(&app, &req.body).await,
        ("GET", ["order"]) => order_page(&app, &req).await,
        ("POST", ["order", "receipt"]) => receipt_form(&app, &req.body).await,
        ("GET", ["api", "orders", c]) => order_json(&app, c).await,
        ("GET", ["order", "refund"]) => refund_confirm_page(&app, &req).await,
        ("POST", ["order", "refund"]) => refund_form(&app, &req.body).await,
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
        FlowError::Unavailable(_) => Resp::error(503, "try_again"),
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\"><title>{}</title></head><body>{body}</body></html>",
        html_escape(title)
    )
}

fn home(app: &App) -> Resp {
    let mut b = String::from("<h1>Plans</h1><ul>");
    for p in app.cfg.plans_for_sale() {
        b.push_str(&format!(
            "<li>{} — {} <form method=\"post\" action=\"/buy\" style=\"display:inline\">\
             <input type=\"hidden\" name=\"plan\" value=\"{}\"><button>Buy</button></form></li>",
            html_escape(&p.title),
            html_escape(&p.price),
            html_escape(&p.id)
        ));
    }
    b.push_str("</ul><p>No-logs: claimed.</p>");
    Resp::text(200, "text/html; charset=utf-8", page("Sulam", &b))
}

fn plans(app: &App) -> Resp {
    let list: Vec<_> = app
        .cfg
        .plans_for_sale()
        .map(|p| {
            json!({
                "id": p.id, "title": p.title, "bytes": p.bytes, "days": p.days,
                "price": p.price, "link": p.link,
                "trial_cap_bytes": crate::store::trial_cap(p.bytes),
                "refund_window_secs": REFUND_WINDOW_SECS,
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
/// `eravon://launch?e=<link part>&back=<base64url of the return address>`
/// (manual §5.13).
async fn checkout(app: &App, body: &[u8]) -> Resp {
    let Ok(b) = serde_json::from_slice::<CheckoutBody>(body) else {
        return Resp::error(400, "bad_request");
    };
    let Some(plan) = app.cfg.plan_for_sale(&b.plan) else {
        return Resp::error(404, "unknown_plan");
    };
    let Some(secret) = new_checkout(app, &plan.id).await else {
        return Resp::error(503, "try_again");
    };
    let launch = launch_link(app, &plan.link, &secret);
    Resp::json(
        200,
        &json!({
            "checkout": secret, "launch": launch, "link": plan.link,
            "expires_in_secs": CHECKOUT_TTL_SECS,
            "dashboard": format!("{}/order?c={secret}", app.cfg.public_base()),
        }),
    )
}

/// Makes a checkout for a plan; answers its secret.
async fn new_checkout(app: &App, plan_id: &str) -> Option<String> {
    let secret = util::random_token();
    let now = app.now();
    let plan_id = plan_id.to_string();
    app.write(|d| {
        d.checkouts.insert(
            util::sha256_hex(secret.as_bytes()),
            CheckoutRec {
                plan_id,
                created_at: now,
                order_id: None,
            },
        )
    })
    .await
    .ok()?;
    Some(secret)
}

/// "Buy" on the home page (a form, `plan=<id>`): makes a checkout and opens
/// its order page, which offers the pay link. A form and not a link, so
/// following links makes no checkouts.
async fn buy(app: &App, body: &[u8]) -> Resp {
    let form = String::from_utf8_lossy(body);
    let plan = form
        .split('&')
        .find_map(|kv| kv.strip_prefix("plan="))
        .and_then(|id| app.cfg.plan_for_sale(id));
    let Some(plan) = plan else {
        return Resp::error(404, "unknown_plan");
    };
    match new_checkout(app, &plan.id).await {
        Some(secret) => Resp::redirect(&format!("/order?c={secret}")),
        None => Resp::error(503, "try_again"),
    }
}

fn checkout_hash(c: &str) -> Option<String> {
    (c.len() >= 20
        && c.len() <= 64
        && c.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then(|| util::sha256_hex(c.as_bytes()))
}

/// The Eravon return page: `eravon_status`, `eravon_receipt`,
/// `eravon_chain`, `eravon_order`, `eravon_open_tx` (manual §5.13).
async fn paid(app: &App, req: &Req) -> Resp {
    let Some(c) = req.q("c") else {
        return Resp::error(400, "no_checkout");
    };
    let Some(h) = checkout_hash(c) else {
        return Resp::error(400, "bad_checkout");
    };
    // Without Eravon's return fields (a reload, or the plain back address
    // opened again) there is nothing to accept: go to the order page, which
    // shows the order or offers the pay link.
    let Some(receipt) = req.q("eravon_receipt") else {
        return Resp::redirect(&format!("/order?c={c}"));
    };
    match orders::accept_receipt(
        app,
        Some(&h),
        receipt,
        req.q("eravon_chain"),
        req.q("eravon_order"),
    )
    .await
    {
        Ok(_) => Resp::redirect(&format!("/order?c={c}")),
        Err(e) => {
            let r = flow_resp(e);
            let code = serde_json::from_slice::<serde_json::Value>(&r.body)
                .ok()
                .and_then(|v| v["error"].as_str().map(String::from))
                .unwrap_or_default();
            Resp::text(
                r.status,
                "text/html; charset=utf-8",
                page(
                    "Payment not confirmed",
                    &format!(
                        "<h1>Payment not confirmed yet</h1><p>Reason: {}</p><p>If you paid: {RECEIPT_WHERE} Then paste it on your order page.</p><p>{}</p>",
                        html_escape(&code),
                        back_link(c)
                    ),
                ),
            )
        }
    }
}

#[derive(Deserialize)]
struct ReceiptBody {
    checkout: String,
    receipt: String,
}

/// Where the Eravon app gives the receipt (../eravon docs/manual.en.md
/// §6.2: the order's Overview, with the order file on that machine).
const RECEIPT_WHERE: &str = "in the Eravon app, open <strong>Orders</strong>, click this order, and press <strong>Copy receipt</strong> on its <strong>Overview</strong>.";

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
    let h = checkout_hash(c).ok_or(FlowError::BadRequest("bad_checkout"))?;
    orders::accept_receipt(app, Some(&h), receipt, None, None)
        .await
        .map(|_| ())
}

/// The order page's receipt form (`c`, `receipt`): back to the order, or
/// the order page with a plain reason. Like the Refund form it needs the
/// checkout secret, which a page on another site does not know.
async fn receipt_form(app: &App, body: &[u8]) -> Resp {
    let form = util::parse_query(&String::from_utf8_lossy(body));
    let Some(c) = util::query_get(&form, "c").map(String::from) else {
        return Resp::error(400, "bad_request");
    };
    if checkout_hash(&c).is_none() {
        return no_order_page();
    }
    let receipt = util::query_get(&form, "receipt").unwrap_or("");
    match paste_receipt(app, &c, receipt).await {
        Ok(()) => Resp::redirect(&format!("/order?c={c}")),
        Err(e) => {
            let why = match &e {
                FlowError::BadRequest("receipt_refused") => {
                    "Eravon did not accept this receipt for this shop. Check that it is the receipt of this order."
                }
                FlowError::BadRequest(_) => {
                    "This is not an Eravon receipt. Copy it again with Copy receipt and paste all of it."
                }
                FlowError::Conflict("order_has_another_checkout") => {
                    "This receipt belongs to another order page. Open the order page where you started this purchase."
                }
                FlowError::Conflict(_) => "This order page already has another order.",
                FlowError::NotFound => "This order page has expired.",
                FlowError::Unavailable(_) => {
                    "The receipt could not be checked now. Try again in a few minutes."
                }
            };
            let status = flow_resp(e).status;
            let mut r = order_page_for(app, &c, Some(why)).await;
            if r.status == 200 {
                r.status = status;
            }
            r
        }
    }
}

/// What the buyer sees. No address of anyone (G1).
fn view(app: &App, d: &Data, o: &OrderRec) -> serde_json::Value {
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
    json!({
        "status": o.status.word(),
        "plan": plan.map(|p| json!({"id": p.id, "title": p.title, "bytes": p.bytes, "days": p.days})),
        "subscription_url": cred.filter(|c| !c.suspended).map(|c| app.subscription_url(c.sub_token.expose())),
        "cap_bytes": cred.map(|c| c.cap_bytes),
        "used_bytes": cred.map(|c| c.used),
        "expires_at": cred.map(|c| c.expires_at),
        "refund_until": refund_until,
        "can_refund": can_refund,
        "can_keep": o.status == OrderStatus::Delivered && !in_dispute,
        "in_dispute": in_dispute,
        "dispute_closed": o.dispute_tx.is_some(),
        "suspended": cred.is_some_and(|c| c.suspended),
    })
}

/// The link that opens the plan in the Eravon app and returns the buyer to
/// `/paid` with their checkout: the plan's `eravon://open` link as
/// `eravon://launch` with a `back` address.
fn launch_link(app: &App, plan_link: &str, secret: &str) -> String {
    let back = format!("{}/paid?c={secret}", app.cfg.public_base());
    let e = plan_link.strip_prefix("eravon://open?e=").unwrap_or("");
    format!(
        "eravon://launch?e={e}&back={}",
        util::b64url(back.as_bytes())
    )
}

/// The profile name proxy apps show for the subscription. `filename*`
/// (RFC 6266) comes first; the plain `filename` has no quotes, since an
/// older Clash Verge Rev kept them and showed `\"sulam\"` (seen 2026-12-14).
/// Current Clash Verge Rev reads either (crates/clash-verge-subscription
/// `disposition_filename`).
pub const PROFILE_DISPOSITION: &str = "attachment; filename*=UTF-8''sulam; filename=sulam";

async fn order_json(app: &App, c: &str) -> Resp {
    let Some(h) = checkout_hash(c) else {
        return Resp::error(404, "not_found");
    };
    let v = app
        .read(|d| {
            let co = d.checkouts.get(&h)?;
            Some(match co.order_id.as_ref().and_then(|id| d.orders.get(id)) {
                Some(o) => view(app, d, o),
                // No order yet: not paid, or paid and not seen yet. The page
                // offers the same pay link the checkout gave.
                None => {
                    let pay = app
                        .cfg
                        .plan(&co.plan_id)
                        .map(|p| launch_link(app, &p.link, c));
                    json!({"status": "awaiting_return", "plan": {"id": co.plan_id}, "pay_url": pay})
                }
            })
        })
        .await;
    match v {
        Some(v) => Resp::json(200, &v),
        None => Resp::error(404, "not_found"),
    }
}

fn no_order_page() -> Resp {
    Resp::text(
        404,
        "text/html; charset=utf-8",
        page("Order", "<p>No such order.</p>"),
    )
}

/// A plain status page for the return (apps/web replaces it).
async fn order_page(app: &App, req: &Req) -> Resp {
    let Some(c) = req.q("c") else {
        return Resp::error(404, "not_found");
    };
    order_page_for(app, c, None).await
}

/// The order page of checkout `c`, with `error` (a fixed sentence, never
/// the buyer's input) at the top when a form was refused.
async fn order_page_for(app: &App, c: &str, error: Option<&str>) -> Resp {
    let r = order_json(app, c).await;
    if r.status != 200 {
        return no_order_page();
    }
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap_or_default();
    let mut b = String::from("<h1>Order</h1>");
    if let Some(e) = error {
        b.push_str(&format!("<p><strong>{}</strong></p>", html_escape(e)));
    }
    b.push_str(&format!(
        "<p><strong>Save this page's address (bookmark it).</strong> It is the only way back to your order: the shop cannot send it again.</p><p>Status: {}</p>",
        html_escape(v["status"].as_str().unwrap_or(""))
    ));
    if let Some(u) = v["pay_url"].as_str() {
        b.push_str(&format!(
            "<p>Not paid yet. <a href=\"{}\">Pay in the Eravon app</a>. After paying, Eravon brings you back here.</p>",
            html_escape(u)
        ));
    }
    // No paid order bound to this checkout yet: a buyer whom Eravon did not
    // bring back pastes the receipt here, checked as the return is.
    if v["status"] == "awaiting_return" {
        b.push_str(&format!(
            "<h2>Paid, but not brought back here?</h2><p>Paste your Eravon receipt: {RECEIPT_WHERE}</p>\
             <form method=\"post\" action=\"/order/receipt\"><input type=\"hidden\" name=\"c\" value=\"{}\">\
             <textarea name=\"receipt\" rows=\"4\" cols=\"60\" required></textarea><br><button>Check receipt</button></form>",
            html_escape(c)
        ));
    }
    if let Some(u) = v["subscription_url"].as_str() {
        b.push_str(&format!(
            "<p>Subscription link (keep it private): <code>{}</code></p>",
            html_escape(u)
        ));
    }
    if v["in_dispute"].as_bool() == Some(true) {
        b.push_str("<p>A dispute is open in Eravon. The judge decides; until then the subscription keeps working under its cap.</p>");
    }
    // A dispute that left the buyer part of the plan (docs/design/control.md#disputes).
    if v["dispute_closed"].as_bool() == Some(true)
        && v["status"] == "unlocked"
        && let (Some(cap), Some(plan)) = (v["cap_bytes"].as_u64(), v["plan"]["bytes"].as_u64())
        && cap < plan
    {
        b.push_str(&format!(
            "<p>The dispute was settled: your plan now has {}.</p>",
            gigabytes(cap)
        ));
    }
    if v["can_refund"].as_bool() == Some(true) {
        let when = match v["refund_until"].as_i64() {
            Some(t) => format!(
                "until {} UTC. Until then you can get a full refund. Traffic is capped at {TRIAL_CAP_PERCENT}% of the plan until you keep it.",
                util::utc_minute(t)
            ),
            None => "you can get a full refund.".into(),
        };
        b.push_str(&format!(
            "<h2>Refund window</h2><p>{when}</p>\
             <form method=\"get\" action=\"/order/refund\"><input type=\"hidden\" name=\"c\" value=\"{}\"><button>Refund</button></form>",
            html_escape(c)
        ));
    }
    if v["can_keep"].as_bool() == Some(true) {
        b.push_str("<h2>Keep and unlock</h2><p>To keep the plan and lift the cap, open this order in the Eravon app and confirm it. Confirming gives up the refund. The cap lifts once the confirmation is on chain.</p>");
    }
    Resp::text(200, "text/html; charset=utf-8", page("Order", &b))
}

/// Bytes as a plan's GB ([`BYTES_PER_GB`], as plan titles count them), at
/// most two decimals, rounded down: "60 GB", "33.33 GB".
fn gigabytes(bytes: u64) -> String {
    const GB: u64 = BYTES_PER_GB;
    let whole = bytes / GB;
    // The remainder is below 2^30, so × 100 cannot overflow.
    let cents = bytes % GB * 100 / GB;
    match cents {
        0 => format!("{whole} GB"),
        c if c % 10 == 0 => format!("{whole}.{} GB", c / 10),
        c => format!("{whole}.{c:02} GB"),
    }
}

fn back_link(c: &str) -> String {
    format!(
        "<a href=\"/order?c={}\">Back to the order</a>",
        html_escape(c)
    )
}

/// Asks before refunding; the refund itself is a POST.
async fn refund_confirm_page(app: &App, req: &Req) -> Resp {
    let Some(c) = req.q("c") else {
        return Resp::error(404, "not_found");
    };
    let r = order_json(app, c).await;
    if r.status != 200 {
        return Resp::text(
            404,
            "text/html; charset=utf-8",
            page("Order", "<p>No such order.</p>"),
        );
    }
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap_or_default();
    if v["can_refund"].as_bool() != Some(true) {
        let b = format!(
            "<p>This order can no longer be refunded here.</p><p>{}</p>",
            back_link(c)
        );
        return Resp::text(409, "text/html; charset=utf-8", page("Refund", &b));
    }
    let price = v["plan"]["id"]
        .as_str()
        .and_then(|p| app.cfg.plan(p))
        .map(|p| p.price.clone())
        .unwrap_or_else(|| "the full payment".into());
    let b = format!(
        "<h1>Refund this order?</h1><p>You get {} back. The subscription link stops working at once. This cannot be undone.</p>\
         <form method=\"post\" action=\"/order/refund\"><input type=\"hidden\" name=\"c\" value=\"{}\"><button>Yes, refund</button></form> {}",
        html_escape(&price),
        html_escape(c),
        back_link(c)
    );
    Resp::text(200, "text/html; charset=utf-8", page("Refund", &b))
}

/// The confirmed refund from the order page's form; back to the order.
async fn refund_form(app: &App, body: &[u8]) -> Resp {
    let form = util::parse_query(&String::from_utf8_lossy(body));
    let Some(c) = util::query_get(&form, "c").map(String::from) else {
        return Resp::error(400, "bad_request");
    };
    let Some(h) = checkout_hash(&c) else {
        return Resp::error(404, "not_found");
    };
    match orders::request_refund(app, &h).await {
        Ok(()) => Resp::redirect(&format!("/order?c={c}")),
        Err(e) => {
            let why = match &e {
                FlowError::Conflict("in_dispute") => {
                    "A dispute is open in Eravon. The judge decides.".to_string()
                }
                FlowError::NotFound => "No such order.".to_string(),
                FlowError::Unavailable(_) => {
                    "The refund did not go through. Try again in a few minutes.".to_string()
                }
                _ => "This order can no longer be refunded here.".to_string(),
            };
            let status = flow_resp(e).status;
            let b = format!("<p>{}</p><p>{}</p>", html_escape(&why), back_link(&c));
            Resp::text(status, "text/html; charset=utf-8", page("Refund", &b))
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
        Ok(true) => order_json(app, c).await,
        Ok(false) => Resp::json(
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
            let nodes = d.serving_nodes(now);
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
    use super::{BYTES_PER_GB, gigabytes};
    use crate::store::share_cap;

    #[test]
    fn gigabytes_count_1024_cubed_and_round_down_to_two_decimals() {
        const G: u64 = BYTES_PER_GB;
        assert_eq!(G, 1_073_741_824);
        let plan = 100 * G;
        assert_eq!(gigabytes(share_cap(plan, 6_000)), "60 GB");
        assert_eq!(gigabytes(plan / 100 * 60), "60 GB");
        // 33.34% is a byte fraction under 33.34 GB: shown as 33.33.
        assert_eq!(gigabytes(share_cap(plan, 3_334)), "33.33 GB");
        assert_eq!(gigabytes(G * 5 / 2), "2.5 GB");
        // 1.05 GB is 1127428915.2 bytes: one byte under it is still 1.04.
        assert_eq!(gigabytes(G + G / 20), "1.04 GB");
        assert_eq!(gigabytes(G + G / 20 + 1), "1.05 GB");
        assert_eq!(gigabytes(G - 1), "0.99 GB");
        assert_eq!(gigabytes(60_000_000_000), "55.87 GB", "not 10^9");
        assert_eq!(gigabytes(0), "0 GB");
    }
}
