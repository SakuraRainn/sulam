//! Signing a published plan again, under the same plan id, when its offer
//! takes no order any more ([`crate::state::State::stale`]): Eravon moved
//! to a new contract, or the hand-back changed the seller key.
//!
//! The plan keeps its Eravon product, and with it its order limit: Eravon
//! counts the orders of every version of a product against the limit
//! (v0.1.7 crates/eravon-watch/src/limit.rs `tally`, `Limit::ever`). The
//! offer it had goes to `PublishedPlan::earlier`, so the control server
//! still knows the orders on it. Until the plan is signed again it is not
//! for sale: the shop hands out no link that takes no order.
//!
//! - **The contract moved, the key did not:** `seller-product-refresh --id
//!   <product>` (v0.1.7 CLI-SCHEMA.md:1396). Without `--send true` it signs
//!   the new version here and answers what it would send; with it, it posts
//!   that version, records it as the old one's successor, so the old link
//!   leads to it, and takes the old one down unless a paid order on it has
//!   to open (`held`; [`tidy`] takes it down on a later run). A run after a
//!   cut goes on from there: a version posted is not posted again.
//! - **The key changed:** Eravon does not update such a product, its owner
//!   publishes it again (CLI-SCHEMA.md:1395, `rekeyed`):
//!   `seller-product-save --id` with a fresh draft, then
//!   `seller-product-publish --id`. The rotation has taken the old version
//!   down, or left it up for a paid order (:1272, `terms`, `kept`).
//!
//! Before either, [`newer`] looks whether an earlier run has posted the new
//! version and was cut off before it was recorded; then nothing is sent.
//!
//! What stops a plan is said, and it stays off sale until a later run signs
//! it: no judge ready on the contract, no allowance for deposits, a no.
//! None of them stops the install: running orders need the server.

use serde_json::Value;

use crate::config::Plan;
use crate::eravon::{Fail, now, str_of};
use crate::install::Ctx;
use crate::state::{EarlierOffer, PublishedPlan};

use super::plan::{MAX_COUNT, Offer, Windows, deposit_of, save_again, show, span};
use super::{Session, chain, confirm_send, judges, open, opening, said_again};

const SHOW: &str = "seller-product-show";
const REFRESH: &str = "seller-product-refresh";
const UPDATES: &str = "seller-product-updates";
const PUBLISH: &str = "seller-product-publish";

/// Eravon's name for a product with no order left under its limit.
const NO_ORDERS_LEFT: &str = "E_GOODS_ORDERS_LEFT";

/// Eravon's name for an offer of a contract no longer used for new orders.
const PAST_LISTING: &str = "E_A1_PAST_LISTING";

/// How one plan ended.
enum End {
    Signed,
    /// Off sale until a later run: why.
    Waits(String),
}

/// Signs every plan of sulam.toml again that needs it, each after a yes.
/// `at_hand_back`: the owner is on the terminal, is always asked, and a no
/// stops, as in every step of the hand-back.
pub(super) fn sign_again(ctx: &mut Ctx, at_hand_back: bool, again: &str) -> Result<(), String> {
    let rerun = "`sulam install --resume`";
    let ids = ctx.state.stale_plans(&ctx.config);
    if ids.is_empty() {
        return Ok(());
    }
    if ctx.runner.is_dry() {
        sulam_core::outln!("  plans to sign again: {} (dry run).", ids.join(", "));
        return Ok(());
    }
    sulam_core::outln!(
        "  To sign again: {}. Their offers take no new order, so they are off sale until \
         then. Orders already paid go on.",
        ids.join(", ")
    );
    let s = open(ctx)?;
    if let Some(why) = blocked(ctx, &s) {
        waits(&ids.join(", "), &why, rerun);
        return Ok(());
    }
    let mut windows = Windows::default();
    for id in &ids {
        match one(ctx, &s, &mut windows, id, at_hand_back, again)? {
            End::Signed => {}
            End::Waits(why) => waits(id, &why, rerun),
        }
    }
    Ok(())
}

fn waits(ids: &str, why: &str, again: &str) {
    sulam_core::outln!("  Not signed again: {ids}. {why}");
    sulam_core::outln!(
        "  The shop stays up for running orders and does not sell it; {again} tries again."
    );
}

/// What stops every plan: no judge ready, or no allowance for deposits.
fn blocked(ctx: &Ctx, s: &Session) -> Option<String> {
    match judges::readiness(ctx, s) {
        Err(e) => return Some(format!("Your judges could not be read now: {e}.")),
        Ok((0, lines)) => {
            return Some(format!(
                "None of your judges is ready on Eravon's contract: {}",
                lines.join(" ")
            ));
        }
        Ok((_, lines)) => {
            for l in lines {
                sulam_core::outln!("  Left out of the offers: {l}");
            }
        }
    }
    match opening::allowed(ctx, s) {
        Ok(true) => None,
        Ok(false) => Some(
            "Eravon may not draw deposits from the seller key yet, so no order could open: \
             say yes to the vault allowance first."
                .into(),
        ),
        Err(e) => Some(format!("The vault allowance could not be read now: {e}.")),
    }
}

fn one(
    ctx: &mut Ctx,
    s: &Session,
    windows: &mut Windows,
    id: &str,
    at_hand_back: bool,
    again: &str,
) -> Result<End, String> {
    let rec = ctx
        .state
        .seller
        .published(id)
        .cloned()
        .ok_or_else(|| format!("plan {id} is not published"))?;
    let rekeyed = rec
        .key
        .as_ref()
        .zip(ctx.state.seller.address.as_ref())
        .is_some_and(|(k, now)| !k.eq_ignore_ascii_case(now));
    if let Some(o) = newer(ctx, s, windows, &rec)? {
        sulam_core::outln!("  Plan {id}: an earlier run signed it again; nothing is sent.");
        // Not known here whether the old one is down: `tidy` finds out.
        replace(ctx, id, o, !rekeyed, None)?;
        return Ok(End::Signed);
    }
    if rekeyed {
        return publish_again(ctx, s, windows, &rec, at_hand_back, again);
    }
    let read = s
        .call(REFRESH, &[("--id", &rec.product), ("--chain", &chain(ctx))])
        .map_err(|e| said_again(REFRESH, &e, again))?;
    let Some(item) = item_of(&read, &rec.product) else {
        if piece(s, &rec, again)?["revoked"] == Value::Bool(true) {
            return sold_out(ctx, id);
        }
        return Ok(End::Waits(
            "Eravon does not list it for an update yet.".into(),
        ));
    };
    match str_of(&item, "state") {
        // Signed by a key changed away from, under an installer that did
        // not record the key; or edited since by hand.
        "rekeyed" | "changed" => publish_again(ctx, s, windows, &rec, at_hand_back, again),
        "unsigned" => {
            let f = &item["fault"];
            Ok(End::Waits(format!(
                "Eravon could not sign it: {} {}",
                str_of(f, "token"),
                str_of(f, "detail")
            )))
        }
        _ => refresh(ctx, s, windows, &rec, &read, &item, (at_hand_back, again)),
    }
}

/// The new version of a plan whose key has not changed.
fn refresh(
    ctx: &mut Ctx,
    s: &Session,
    windows: &mut Windows,
    rec: &PublishedPlan,
    read: &Value,
    item: &Value,
    (at_hand_back, again): (bool, &str),
) -> Result<End, String> {
    let on = chain(ctx);
    let gas = row(
        read,
        "gas",
        "chainId",
        ctx.state.network().chain_id().into(),
    );
    let sends = gas["sends"].as_u64().unwrap_or(3);
    let p = rec.settings.plan(&rec.id);
    show(ctx, &p, Some(&rec.product));
    let fees = |k: &str| item[k].as_array().cloned().unwrap_or_default();
    let (old, new) = (fees("feesOld"), fees("feesNew"));
    let moved = !new.is_empty() && new != old;
    if moved {
        sulam_core::outln!("    The judges' fees changed, in the token's smallest units:");
        for f in &new {
            sulam_core::outln!(
                "      {}: fee {}, dispute fee {}, deposit {}",
                str_of(f, "candidate"),
                str_of(f, "premium"),
                str_of(f, "lf"),
                str_of(f, "deposit")
            );
        }
    }
    let what = format!("Sign plan {} again (at most {sends} transactions)", rec.id);
    if let Some(end) = refused(ctx, &what, at_hand_back, again)? {
        return Ok(end);
    }
    let held = s.hold()?;
    // One order per payment, also on the links Eravon gives out.
    let saved = s
        .call(
            "seller-product-save",
            &[
                ("--id", &rec.product),
                ("--chain", &on),
                ("--max-count", MAX_COUNT),
            ],
        )
        .map_err(|e| said_again("seller-product-save", &e, again))?;
    let digest = str_of(read, "feesDigest").to_string();
    let mut args = vec![("--id", rec.product.as_str()), ("--chain", on.as_str())];
    if moved {
        args.push(("--fees-seen", &digest));
    }
    args.push(("--send", "true"));
    let sent = s.call(REFRESH, &args);
    let (answer, refusal) = match sent {
        Ok(v) => (v, None),
        // It may have posted the version and stopped after it.
        Err(e) => {
            let said = said_again(REFRESH, &e, again);
            match e {
                Fail::Refused { members, .. } => (members.get().clone(), Some(said)),
                _ => (Value::Null, Some(said)),
            }
        }
    };
    let done = row(&answer, "done", "id", rec.product.as_str().into());
    let Some(o) = newer(ctx, s, windows, rec)? else {
        return Err(refusal.unwrap_or_else(|| {
            format!(
                "{REFRESH}: plan {} was not signed again: {}",
                rec.id, done["why"]
            )
        }));
    };
    drop(held);
    let down = done["done"] == Value::Bool(true);
    replace(
        ctx,
        &rec.id,
        o,
        !down,
        deposit_of(&saved, super::token_address(ctx)),
    )?;
    if !down {
        still_up(&rec.id, again);
    }
    // The plan is on sale; what is left is finished by a later run.
    if let Some(e) = refusal {
        sulam_core::outln!("  Not all of it was done: {e}");
    }
    Ok(End::Signed)
}

/// The product published again under the key in office, as a new version.
fn publish_again(
    ctx: &mut Ctx,
    s: &Session,
    windows: &mut Windows,
    rec: &PublishedPlan,
    at_hand_back: bool,
    again: &str,
) -> Result<End, String> {
    let p: Plan = rec.settings.plan(&rec.id);
    show(ctx, &p, Some(&rec.product));
    sulam_core::outln!(
        "    It is published again under the new seller key. Links to it that buyers kept \
         from before stop working; the shop gives the new one."
    );
    let what = format!("Sign plan {} again (one transaction)", rec.id);
    if let Some(end) = refused(ctx, &what, at_hand_back, again)? {
        return Ok(end);
    }
    let held = s.hold()?;
    save_again(ctx, s, &p, &rec.product)?;
    let sent = s.call(
        PUBLISH,
        &[
            ("--id", &rec.product),
            ("--max-count", MAX_COUNT),
            ("--send", "true"),
        ],
    );
    let out = match sent {
        Ok(v) => v,
        Err(e) if e.name() == NO_ORDERS_LEFT => return sold_out(ctx, &rec.id),
        Err(e) => return Err(said_again(PUBLISH, &e, again)),
    };
    let link = str_of(&out, "link");
    if link.is_empty() {
        return Err(format!("{PUBLISH}: not posted: {}", out["why"]));
    }
    let o = windows.offer(ctx, s, link).map_err(|e| {
        format!(
            "plan {} is signed again, but its new offer could not be read: {e}",
            rec.id
        )
    })?;
    drop(held);
    replace(
        ctx,
        &rec.id,
        o,
        false,
        deposit_of(&out, super::token_address(ctx)),
    )?;
    Ok(End::Signed)
}

/// Asks before a transaction. `Some`: a no, which waits (or, at the
/// hand-back, an error).
fn refused(
    ctx: &mut Ctx,
    what: &str,
    at_hand_back: bool,
    again: &str,
) -> Result<Option<End>, String> {
    if !at_hand_back {
        return Ok(confirm_send(ctx, what).err().map(End::Waits));
    }
    if ctx.term.yes(&format!("{what}?")) {
        Ok(None)
    } else {
        Err(format!(
            "nothing sent: you said no to: {what}. {again} asks again."
        ))
    }
}

/// The plan's product was taken down, or its limit is reached: it stays off
/// sale, as before the change.
fn sold_out(ctx: &mut Ctx, id: &str) -> Result<End, String> {
    sulam_core::outln!(
        "  Plan {id}: Eravon has taken it off sale (its order limit was reached, or it was \
         revoked), so it is not signed again. To sell it again, add it under a new id."
    );
    for p in ctx.state.seller.plans.iter_mut().filter(|p| p.id == id) {
        p.revoked = true;
    }
    ctx.state.seller.offers_ended(now());
    ctx.save()?;
    Ok(End::Signed)
}

/// Marks the plans whose product Eravon has already taken down, before a
/// rotation: it takes the others down itself, and afterwards the two look
/// the same.
pub(crate) fn note_taken_down(ctx: &mut Ctx, s: &Session, again: &str) -> Result<(), String> {
    for rec in ctx.state.seller.plans.clone() {
        if !rec.revoked && piece(s, &rec, again)?["revoked"] == Value::Bool(true) {
            sold_out(ctx, &rec.id)?;
        }
    }
    Ok(())
}

/// The row of `v[list]` whose `key` is `want`; `Null` when none.
fn row(v: &Value, list: &str, key: &str, want: Value) -> Value {
    let mut rows = v[list].as_array().into_iter().flatten();
    rows.find(|r| r[key] == want).cloned().unwrap_or_default()
}

fn item_of(v: &Value, product: &str) -> Option<Value> {
    Some(row(v, "items", "id", product.into())).filter(|r| !r.is_null())
}

/// The product as Eravon keeps it (`seller-product-show`, `group.pieces`).
fn piece(s: &Session, rec: &PublishedPlan, again: &str) -> Result<Value, String> {
    let v = s
        .call(SHOW, &[("--id", &rec.product)])
        .map_err(|e| said_again(SHOW, &e, again))?;
    Ok(row(
        &v["group"],
        "pieces",
        "id",
        rec.product.as_str().into(),
    ))
}

/// The offer of `rec`'s product when it is another one than recorded, on the
/// board and on sale.
fn newer(
    ctx: &Ctx,
    s: &Session,
    windows: &mut Windows,
    rec: &PublishedPlan,
) -> Result<Option<Offer>, String> {
    let now = piece(s, rec, "the same command")?;
    let link = str_of(&now, "link");
    let waits = |v: &Value| v.as_array().is_some_and(|a| a.iter().any(|w| w == "post"));
    if link.is_empty()
        || link == rec.link
        || waits(&now["pending"])
        || now["revoked"] == Value::Bool(true)
    {
        return Ok(None);
    }
    let o = match windows.offer(ctx, s, link) {
        Ok(o) => o,
        // A link to an offer of the earlier contract: not a new one.
        Err(e) if e.contains(PAST_LISTING) => return Ok(None),
        Err(e) => return Err(format!("plan {}: its offer could not be read: {e}", rec.id)),
    };
    Ok((!o.terms_hash.eq_ignore_ascii_case(&rec.terms_hash)).then_some(o))
}

/// Records the plan's new offer. `up`: the old one may still be on the
/// board.
fn replace(
    ctx: &mut Ctx,
    id: &str,
    o: Offer,
    up: bool,
    deposit: Option<u64>,
) -> Result<(), String> {
    let (contract, key) = (ctx.state.contract(), ctx.state.seller.address.clone());
    let plans = &mut ctx.state.seller.plans;
    let rec = plans
        .iter_mut()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("plan {id} is not published"))?;
    if rec.key.is_some() && rec.key != key {
        // The rotation took them all down but those a paid order needs, and
        // the new key has no say over them.
        rec.earlier.iter_mut().for_each(|e| e.up = false);
    }
    let was = std::mem::replace(&mut rec.terms_hash, o.terms_hash);
    rec.earlier.push(EarlierOffer {
        terms_hash: was,
        up,
    });
    rec.link = o.link;
    rec.open_window_secs = Some(o.found.window);
    rec.expiry = Some(o.found.expiry);
    rec.contract = contract.map(String::from);
    rec.key = key;
    ctx.state.seller.offers_ended(now());
    if let Some(d) = deposit {
        ctx.state.seller.deposits.insert(id.into(), d);
    }
    ctx.save()?;
    sulam_core::outln!(
        "  Plan {id}: signed again, open window {} after the buyer signs.",
        span(o.found.window)
    );
    Ok(())
}

fn still_up(id: &str, again: &str) {
    sulam_core::outln!(
        "  Plan {id}: its earlier offer is still up, for a paid order that has to open. \
         {again} takes it down later."
    );
}

/// On a later run: takes down the earlier offers left up, once no paid
/// order needs them, each plan after a yes. Eravon looks again itself
/// before it takes one down. A no, or an answer that does not come, leaves
/// them for the next run.
pub fn tidy(ctx: &mut Ctx) -> Result<(), String> {
    let again = "`sulam install --resume`";
    let left: Vec<PublishedPlan> = ctx.state.seller.plans.clone();
    let left: Vec<_> = left
        .into_iter()
        .filter(|p| !p.revoked && !ctx.state.stale(p) && p.earlier.iter().any(|e| e.up))
        .collect();
    if left.is_empty() || ctx.runner.is_dry() {
        return Ok(());
    }
    let s = open(ctx)?;
    for rec in left {
        // Reads Eravon's records only: signs and sends nothing.
        let read = match s.call(UPDATES, &[("--id", &rec.product)]) {
            Ok(v) => v,
            Err(e) => {
                sulam_core::outln!("  Plan {}: its earlier offer was not read: {e}", rec.id);
                continue;
            }
        };
        let state = item_of(&read, &rec.product).map(|i| str_of(&i, "state").to_string());
        let olds = read["oldOnSale"].as_array();
        let listed = olds.is_some_and(|l| l.iter().any(|o| str_of(o, "id") == rec.product));
        match state.as_deref() {
            Some("next" | "revoke") => {}
            // Nothing of the product is due, and no earlier version sells.
            Some("done") | None if !listed => {
                all_down(ctx, &rec.id)?;
                continue;
            }
            _ => {
                still_up(&rec.id, again);
                continue;
            }
        }
        let what = format!(
            "Take down the earlier offer of plan {} (at most 2 transactions; it stays while \
             a paid order needs it)",
            rec.id
        );
        if let Err(e) = confirm_send(ctx, &what) {
            sulam_core::outln!("  {e}");
            continue;
        }
        let held = s.hold()?;
        let on = chain(ctx);
        let sent = s.call(
            REFRESH,
            &[("--id", &rec.product), ("--chain", &on), ("--send", "true")],
        );
        // The check it makes first may have found the offer due again.
        if let Some(o) = newer(ctx, &s, &mut Windows::default(), &rec)? {
            replace(ctx, &rec.id, o, true, None)?;
        }
        drop(held);
        match sent {
            Ok(v)
                if row(&v, "done", "id", rec.product.as_str().into())["done"]
                    == Value::Bool(true) =>
            {
                all_down(ctx, &rec.id)?;
            }
            Ok(_) => still_up(&rec.id, again),
            Err(e) => sulam_core::outln!("  {}", said_again(REFRESH, &e, again)),
        }
    }
    Ok(())
}

fn all_down(ctx: &mut Ctx, id: &str) -> Result<(), String> {
    for p in ctx.state.seller.plans.iter_mut().filter(|p| p.id == id) {
        p.earlier.iter_mut().for_each(|e| e.up = false);
    }
    ctx.state.seller.offers_ended(now());
    ctx.save()?;
    sulam_core::outln!("  Plan {id}: no earlier offer is left up.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::testing::{SELLER, World, runner};
    use super::*;
    use crate::config::Config;
    use crate::eravon::testing::undone;
    use crate::state::{NEW_CONTRACT, PlanSettings, State};
    use crate::term::Scripted;
    use serde_json::json;

    const PLAN: &str = "[[plans]]\nid = \"p100\"\ntitle = \"100 GB / 30 days\"\ngb = 100\n\
        days = 30\nprice = \"5\"\n";
    const J: &str = "0x4444444444444444444444444444444444444444";
    const OTHER_KEY: &str = "0x00000000000000000000000000000000000000d1";

    /// A shop whose plan p100 (Eravon product `pd1`) was published for the
    /// earlier contract, on Eravon 0.1.7 now.
    fn shop(w: &World, key: Option<&str>) -> State {
        let mut s = w.state(true).on_eravon("0.1.7");
        s.seller.plans.push(PublishedPlan {
            id: "p100".into(),
            product: "pd1".into(),
            link: "eravon://open?e=OLD".into(),
            terms_hash: "0x01".into(),
            settings: PlanSettings::of(&Config::parse(PLAN).unwrap().plans()[0]),
            from_file: false,
            open_window_secs: Some(172_800),
            expiry: None,
            revoked: false,
            contract: None,
            key: key.map(String::from),
            earlier: vec![],
        });
        s
    }

    fn judge(w: &World, ready: bool) {
        let token = sulam_core::Token::Usdc.address(sulam_core::Network::Sepolia);
        let quotes = if ready {
            json!([{"token": token, "usable": true}])
        } else {
            json!([])
        };
        let answer = |verb: &str, v: Value| w.fake.answer(verb, &v.to_string(), 0);
        answer(
            "seller-candidate-list",
            json!({"ok": true, "candidates": [{"address": J, "kind": "judge", "label": "Ann"}]}),
        );
        answer(
            "seller-candidate-show",
            json!({"ok": true, "address": J, "kind": "judge", "label": "Ann", "detail": {"judge": {
                "accepting": true, "selectable": ready, "quotes": quotes,
                "ledger": {"ok": true, "inLineage": true}}}}),
        );
    }

    /// What `seller-product-show` answers from its `n`-th call on (`None`:
    /// from the first).
    fn on_board(w: &World, n: Option<u32>, link: &str, revoked: bool) {
        let name = n.map_or(SHOW.into(), |n| format!("{SHOW}.{n}"));
        let v = json!({"ok": true, "product": {"id": "pd1"}, "group": {"pieces": [
            {"id": "pd1", "chainId": 11_155_111, "link": link, "pending": [], "revoked": revoked}]}});
        w.fake.answer(&name, &v.to_string(), 0);
    }

    fn item(state: &str) -> Value {
        json!({"ok": true, "feesDigest": "d1", "items": [{"id": "pd1", "state": state,
            "fault": null, "feesOld": [], "feesNew": []}],
            "gas": [{"chainId": 11_155_111, "sends": 3}]})
    }

    fn done(done: bool) -> Value {
        json!({"ok": true, "sent": true, "done": [{"id": "pd1", "ok": true, "done": done}]})
    }

    /// Everything ready: the judge, the allowance, the new offer's read.
    fn world(tag: &str) -> World {
        let w = World::new(tag, true);
        judge(&w, true);
        w.fake.answer(
            "seller-fund-check",
            r#"{"ok":true,"allowance":"25000000"}"#,
            0,
        );
        w.fake.answer(
            "seller-chain-list",
            r#"{"ok":true,"chains":[{"chainId":11155111,"nodes":["https://n1"]}]}"#,
            0,
        );
        w.fake.answer(
            "buyer-open",
            r#"{"ok":true,"termsHash":"0x02","openWindow":172800,"expiry":4000000000}"#,
            0,
        );
        let saved = json!({"ok": true, "id": "pd1", "missing": [], "fees": []});
        w.fake.answer("seller-product-save", &saved.to_string(), 0);
        on_board(&w, Some(1), "eravon://open?e=OLD", false);
        on_board(&w, None, "eravon://open?e=NEW", false);
        w.fake.answer(REFRESH, &item("ready").to_string(), 0);
        w.fake
            .answer(&format!("{REFRESH}@send"), &done(true).to_string(), 0);
        w
    }

    fn with(
        w: &World,
        state: State,
        yes: &[&str],
        f: impl FnOnce(&mut Ctx) -> Result<(), String>,
    ) -> (Result<(), String>, State) {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config = Config::parse(PLAN).unwrap();
        ctx.term = Box::new(Scripted::new(yes));
        let res = f(&mut ctx);
        (res, ctx.state)
    }

    fn sign(w: &World, state: State, yes: &[&str]) -> (Result<(), String>, State) {
        with(w, state, yes, |ctx| sign_again(ctx, false, "`again`"))
    }

    fn sends(w: &World) -> Vec<String> {
        let mut c = w.fake.calls();
        c.retain(|c| c.contains("--send true"));
        c
    }

    fn earlier(up: bool) -> Vec<EarlierOffer> {
        vec![EarlierOffer {
            terms_hash: "0x01".into(),
            up,
        }]
    }

    fn signed(s: &State, up: bool) {
        let p = &s.seller.plans[0];
        assert_eq!((p.id.as_str(), p.product.as_str()), ("p100", "pd1"));
        assert_eq!(p.link, "eravon://open?e=NEW");
        assert_eq!(p.terms_hash, "0x02");
        assert_eq!(p.earlier, earlier(up));
        assert_eq!(p.contract.as_deref(), Some(NEW_CONTRACT));
        assert_eq!(p.key.as_deref(), Some(SELLER));
        assert!(!s.stale(p) && !p.revoked);
    }

    #[test]
    fn a_plan_of_the_earlier_contract_is_signed_again_after_a_yes() {
        let w = world("resign");
        let (res, s) = sign(&w, shop(&w, None), &["yes"]);
        res.unwrap();
        signed(&s, false);
        let sent = sends(&w);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].starts_with(REFRESH) && sent[0].contains("--id pd1"));
        assert!(!sent[0].contains("--fees-seen"));
        let calls = w.fake.calls();
        let save = calls.iter().find(|c| c.starts_with("seller-product-save"));
        assert!(save.unwrap().contains("--max-count 1"), "{calls:?}");
        // Nothing is left: the next run calls Eravon for nothing.
        let n = calls.len();
        let (res, _) = sign(&w, s, &[]);
        res.unwrap();
        assert_eq!(w.fake.calls().len(), n);
    }

    #[test]
    fn a_no_leaves_the_plan_off_sale_and_the_install_goes_on() {
        let w = world("resign-no");
        let old = shop(&w, None);
        let (res, s) = sign(&w, old.clone(), &["no"]);
        res.unwrap();
        assert_eq!(s.seller.plans, old.seller.plans);
        assert!(s.stale(&s.seller.plans[0]) && sends(&w).is_empty());
        // At the hand-back it stops, as every step there.
        let w = world("resign-no-hand");
        let (res, _) = with(&w, shop(&w, None), &["no"], |ctx| {
            sign_again(ctx, true, "`again`")
        });
        assert!(res.unwrap_err().contains("you said no"));
        assert!(sends(&w).is_empty());
    }

    #[test]
    fn no_judge_or_no_allowance_keeps_the_plan_waiting_without_a_question() {
        type Change = fn(&World);
        let cases: [(&str, Change); 4] = [
            ("judge", |w| judge(w, false)),
            ("judge-unread", |w| {
                w.fake.answer(
                    "seller-candidate-show",
                    r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_CHAIN_DOWN","detail":""}"#,
                    4,
                )
            }),
            ("allowance", |w| {
                w.fake
                    .answer("seller-fund-check", r#"{"ok":true,"allowance":"0"}"#, 0)
            }),
            ("unsigned", |w| {
                let mut v = item("unsigned");
                v["items"][0]["fault"] = json!({"token": "E_GOODS_NO_QUOTE", "detail": ""});
                w.fake.answer(REFRESH, &v.to_string(), 0)
            }),
        ];
        for (tag, f) in cases {
            let w = world(&format!("resign-wait-{tag}"));
            f(&w);
            // No answer is scripted: a question would fail the run.
            let (res, s) = sign(&w, shop(&w, None), &[]);
            res.unwrap();
            assert!(s.stale(&s.seller.plans[0]), "{tag}");
            assert!(sends(&w).is_empty(), "{tag}");
        }
    }

    /// Cut off after the new version was posted, before it was recorded.
    #[test]
    fn a_version_an_earlier_run_posted_is_recorded_and_not_sent_again() {
        let w = world("resign-cut");
        on_board(&w, Some(1), "eravon://open?e=NEW", false);
        let (res, s) = sign(&w, shop(&w, None), &[]);
        res.unwrap();
        // Whether the old one is down is for `tidy` to find out.
        signed(&s, true);
        assert!(sends(&w).is_empty());
    }

    /// A link with the same terms (Eravon wrote it anew) is no new offer,
    /// nor is one Eravon will not open for its old contract.
    #[test]
    fn another_link_to_the_old_offer_is_not_taken_for_a_new_one() {
        for (tag, answer, exit) in [
            (
                "same",
                r#"{"ok":true,"termsHash":"0x01","openWindow":172800,"expiry":4000000000}"#,
                0,
            ),
            (
                "past",
                r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_A1_PAST_LISTING","detail":""}"#,
                1,
            ),
        ] {
            let w = world(&format!("resign-link-{tag}"));
            on_board(&w, Some(1), "eravon://open?e=OLD2", false);
            w.fake.answer("buyer-open.1", answer, exit);
            let (res, s) = sign(&w, shop(&w, None), &["yes"]);
            res.unwrap();
            signed(&s, false);
            assert_eq!(sends(&w).len(), 1);
        }
    }

    /// The send ends in a refusal. Posted all the same: the plan is on sale
    /// again. Not posted: the run stops, and the plan stays off sale.
    #[test]
    fn a_refused_send_is_judged_by_what_is_on_the_board() {
        let refusal = undone(
            r#"{"done":[{"id":"pd1","ok":false,"why":{"token":"E_RELIST_GAS"}}]}"#,
            "S1",
            "E_RELIST_GAS",
            "",
        );
        for posted in [true, false] {
            let w = world(&format!("resign-refused-{posted}"));
            w.fake.answer(&format!("{REFRESH}@send"), &refusal, 1);
            if !posted {
                on_board(&w, None, "eravon://open?e=OLD", false);
            }
            let (res, s) = sign(&w, shop(&w, None), &["yes"]);
            if posted {
                res.unwrap();
                signed(&s, true);
            } else {
                assert!(res.unwrap_err().contains("E_RELIST_GAS"));
                assert!(s.stale(&s.seller.plans[0]));
            }
        }
    }

    #[test]
    fn changed_fees_are_confirmed_with_the_digest_that_was_shown() {
        let w = world("resign-fees");
        let mut v = item("fees");
        v["items"][0]["feesNew"] =
            json!([{"candidate": J, "premium": "100", "lf": "200", "deposit": "300"}]);
        w.fake.answer(REFRESH, &v.to_string(), 0);
        let (res, _) = sign(&w, shop(&w, None), &["yes"]);
        res.unwrap();
        assert!(sends(&w)[0].contains("--fees-seen d1"), "{:?}", sends(&w));
    }

    /// The key changed: Eravon does not update the product, it is published
    /// again, under the same product id.
    #[test]
    fn a_plan_of_a_former_key_is_published_again_under_its_product() {
        // Recorded with the plan, or (a hand-back of 0.0.3) told by Eravon.
        for (tag, key, reads) in [("known", Some(OTHER_KEY), 0), ("told", None, 1)] {
            let w = world(&format!("resign-key-{tag}"));
            w.fake.answer(REFRESH, &item("rekeyed").to_string(), 0);
            w.fake.answer(
                &format!("{PUBLISH}@send"),
                r#"{"ok":true,"sent":true,"link":"eravon://open?e=NEW","termsHash":"0x02","fees":[]}"#,
                0,
            );
            let (res, s) = sign(&w, shop(&w, key), &["yes"]);
            res.unwrap();
            signed(&s, false);
            let sent = sends(&w);
            assert_eq!(sent.len(), 1, "{sent:?}");
            assert!(sent[0].starts_with(PUBLISH) && sent[0].contains("--id pd1 --max-count 1"));
            let calls = w.fake.calls();
            let n = |v: &str| calls.iter().filter(|c| c.starts_with(v)).count();
            assert_eq!((n(REFRESH), n("seller-product-new")), (reads, 0));
            let draft = &w.fake.drafts()[0];
            assert_eq!(draft["price"], "5");
            assert_eq!(draft["cands"], json!([J]));
        }
    }

    /// Orders already taken count: a full limit is not opened again.
    #[test]
    fn a_plan_sold_out_or_taken_down_stays_off_sale_for_good() {
        let w = world("resign-full");
        w.fake.answer(
            &format!("{PUBLISH}@send"),
            r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_GOODS_ORDERS_LEFT","detail":""}"#,
            1,
        );
        let (res, s) = sign(&w, shop(&w, Some(OTHER_KEY)), &["yes"]);
        res.unwrap();
        assert!(s.seller.plans[0].revoked && s.seller.plans[0].earlier.is_empty());

        let w = world("resign-down");
        on_board(&w, Some(1), "", true);
        on_board(&w, Some(2), "", true);
        w.fake.answer(REFRESH, r#"{"ok":true,"items":[]}"#, 0);
        let (res, s) = sign(&w, shop(&w, None), &[]);
        res.unwrap();
        assert!(s.seller.plans[0].revoked && sends(&w).is_empty());
    }

    /// An offer left up for a paid order: taken down on a later run, after
    /// a yes; until then it is known to be up.
    #[test]
    fn an_earlier_offer_left_up_is_taken_down_later() {
        let held = |tag: &str| {
            let w = world(tag);
            w.fake
                .answer(&format!("{REFRESH}@send"), &done(false).to_string(), 0);
            let (res, s) = sign(&w, shop(&w, None), &["yes"]);
            res.unwrap();
            signed(&s, true);
            (w, s)
        };
        // Refused, then confirmed.
        let (w, s) = held("tidy");
        w.fake.answer(UPDATES, &item("revoke").to_string(), 0);
        let (res, s) = with(&w, s, &["no"], tidy);
        res.unwrap();
        signed(&s, true);
        assert_eq!(sends(&w).len(), 1);
        w.fake
            .answer(&format!("{REFRESH}@send"), &done(true).to_string(), 0);
        let (res, s) = with(&w, s, &["yes"], tidy);
        res.unwrap();
        signed(&s, false);
        assert_eq!(sends(&w).len(), 2);
        // Then nothing is asked of Eravon.
        let n = w.fake.calls().len();
        with(&w, s, &[], tidy).0.unwrap();
        assert_eq!(w.fake.calls().len(), n);

        // Already down: only read. Still on sale by Eravon's own list: kept.
        for (tag, olds, up) in [
            ("tidy-down", json!([]), false),
            (
                "tidy-sells",
                json!([{"id": "pd1", "termsHash": "0x01"}]),
                true,
            ),
        ] {
            let (w, s) = held(tag);
            let read = json!({"ok": true, "items": [], "oldOnSale": olds});
            w.fake.answer(UPDATES, &read.to_string(), 0);
            let (res, s) = with(&w, s, &[], tidy);
            res.unwrap();
            signed(&s, up);
            assert_eq!(sends(&w).len(), 1);
        }
    }

    #[test]
    fn a_product_taken_down_before_a_rotation_is_noted() {
        let w = world("resign-note");
        on_board(&w, Some(1), "", true);
        let (res, s) = with(&w, shop(&w, None), &[], |ctx| {
            let session = open(ctx)?;
            note_taken_down(ctx, &session, "`again`")
        });
        res.unwrap();
        assert!(s.seller.plans[0].revoked);
    }
}
