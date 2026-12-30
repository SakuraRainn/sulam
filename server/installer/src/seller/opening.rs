//! Step 7: the vault and case opening (docs/design/installer.md, "Setup
//! flow"; docs/proposal/mechanisms.md, "Plans, delivery and refunds (G5)").
//!
//! 1. `seller-fund-setup --token <token> --amount <vault.allowance>` without
//!    `--send` builds the calls that set the allowance Eravon's logic contract
//!    may draw and accept the funding (`calls`, `why`; CLI-SCHEMA.md §5;
//!    `--amount` is in the token's smallest units,
//!    ../eravon/crates/eravon-cli/src/seller/fund.rs). No calls: already in
//!    place. Otherwise they are shown, confirmed, and sent with
//!    `--send true` (§8; a resend first reads back the earlier send, §12).
//!    The token is the install's (`--token`). Sulam sends no `approve` of
//!    its own: Eravon builds it, and sets a nonzero allowance to zero before
//!    changing it, as USDT on Ethereum mainnet needs (v0.1.5
//!    crates/eravon-goods/src/fund.rs:115-119 `setup`).
//!    The allowance belongs to the key that gave it, so `sulam hand-back`
//!    does the same for its new key ([`allow`]), and a later `sulam install
//!    --resume` renews one that has run short ([`recheck`]).
//! 2. `seller-payways-set --auto-open false --auto-relist false --fund-own
//!    true --open-window <secs>`: "Open on payment" off, so every paid order
//!    waits for screening (docs/proposal/operator-duties.md, "Sanctions
//!    screening"); "Re-sign and relist automatically" (since Eravon 0.1.6,
//!    on by default) off, because it would send transactions without a yes
//!    and change a plan's terms hash behind the control server; and the
//!    open window set to [`ERAVON_OPEN_WINDOW_SECS`] (2 days)
//!    (CLI-SCHEMA.md §5; ../eravon crates/eravon-cli/src/seller/desk.rs).
//!    The window reaches only offers published after this: an order keeps
//!    the window of the offer the buyer signed, so a plan published before
//!    keeps its own. Step 9 reads each plan's window from its published
//!    offer for the control server's checkout lifetime. Local; it sends
//!    nothing, and setting the same values again is harmless. A later run
//!    turns the two switches off again if one reads on ([`switches`]): so
//!    does the run that moves a shop to an Eravon with a new switch.

use serde_json::Value;
use sulam_core::ERAVON_OPEN_WINDOW_SECS;

use crate::config::{TOKEN_DECIMALS, decimal};
use crate::eravon::{Hold, str_of};
use crate::install::Ctx;
use crate::state::HandStep;

use super::funding::amount;
use super::{Session, confirm_send, open, said, said_again, token_address};

/// Eravon's "Open on payment" (`--auto-open`): off, so every paid order
/// waits for screening. release/defaults.toml `[opening] open_on_payment`.
pub(crate) const AUTO_OPEN: bool = false;

/// Eravon's "Re-sign and relist automatically" (`--auto-relist`): off.
const AUTO_RELIST: bool = false;

const PAYWAYS: &str = "seller-payways-set";

fn switch(on: bool) -> &'static str {
    if on { "true" } else { "false" }
}

/// On a run after step 7: turns Eravon's two switches off if one reads on.
/// Without a setting the verb saves nothing and answers what is saved.
/// Local, so nothing is asked, also unattended.
pub fn switches(ctx: &mut Ctx) -> Result<(), String> {
    if ctx.state.seller.address.is_none() {
        return Ok(());
    }
    if ctx.runner.is_dry() {
        sulam_core::outln!("  Eravon's switches: not checked in a dry run.");
        return Ok(());
    }
    let s = open(ctx)?;
    let read = match s.call(PAYWAYS, &[]) {
        Ok(v) => v,
        Err(e) if e.unanswered() => {
            sulam_core::outln!("  Eravon's switches: not read now ({e}); the next run reads them.");
            return Ok(());
        }
        Err(e) => return Err(said(PAYWAYS, &e)),
    };
    let on = |k: &str| read.get("saved").and_then(|v| v.get(k)) == Some(&Value::Bool(true));
    let mut off = Vec::new();
    if on("autoOpen") && !AUTO_OPEN {
        off.push(("--auto-open", "false"));
        sulam_core::outln!("  \"Open on payment\" was on: turning it off.");
    }
    if on("autoRelist") && !AUTO_RELIST {
        off.push(("--auto-relist", "false"));
        sulam_core::outln!("  \"Re-sign and relist automatically\" was on: turning it off.");
    }
    if off.is_empty() {
        return Ok(());
    }
    s.call(PAYWAYS, &off).map_err(|e| said(PAYWAYS, &e))?;
    Ok(())
}

/// Eravon's verb that reads the vault's allowance and balance; it sends
/// nothing (v0.1.5 CLI-SCHEMA.md:1315).
const FUND_CHECK: &str = "seller-fund-check";

/// Eravon's verb that lists and sends the vault's allowance (v0.1.5
/// CLI-SCHEMA.md:1316).
const FUND_SETUP: &str = "seller-fund-setup";

/// Sets the vault allowance to `[vault] allowance` for the seller key
/// `key`, else for the seat's current key: lists the transactions, asks
/// with `ask`, sends them. Nothing to send: says so and asks nothing. A
/// run after a cut lists only what is still missing. `again` is the
/// command an error names.
///
/// Answers the data root's writer lock when something was sent, for a
/// caller with more to do in the same sequence (`Seat::hold`).
pub(crate) fn allow(
    ctx: &mut Ctx,
    s: &Session,
    key: Option<&str>,
    again: &str,
    ask: impl FnOnce(&mut Ctx, &str) -> Result<(), String>,
) -> Result<Option<Hold>, String> {
    let network = ctx.state.network();
    let symbol = ctx.state.token().symbol();
    let token = token_address(ctx);
    let units = ctx.config.vault.allowance_units()?;
    let amount = units.to_string();
    let mut args = Vec::new();
    if let Some(k) = key {
        args.push(("--address", k));
    }
    args.extend([("--token", token), ("--amount", amount.as_str())]);

    let plan = s
        .call(FUND_SETUP, &args)
        .map_err(|e| said_again(FUND_SETUP, &e, again))?;
    let calls = plan
        .get("calls")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if calls.is_empty() {
        sulam_core::outln!(
            "  The vault already allows {} {symbol}.",
            decimal(units, TOKEN_DECIMALS)
        );
        return Ok(None);
    }
    sulam_core::outln!(
        "  To send on {}: {} transaction(s) from the seller key that let Eravon's \
         logic contract draw up to {} {symbol} ({token}) for judge fees and deposits:",
        network.name(),
        calls.len(),
        decimal(units, TOKEN_DECIMALS)
    );
    for c in &calls {
        sulam_core::outln!("    {}", describe(c));
    }
    ask(ctx, "Send the vault allowance")?;
    let held = s.hold()?;
    args.push(("--send", "true"));
    let sent = s
        .call(FUND_SETUP, &args)
        .map_err(|e| said_again(FUND_SETUP, &e, again))?;
    if sent.get("sent").and_then(Value::as_bool) == Some(false) {
        let why = sent.get("why").map(Value::to_string).unwrap_or_default();
        return Err(format!("{FUND_SETUP}: not sent: {why}"));
    }
    for tx in sent
        .get("txs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        sulam_core::outln!("  sent {}", describe(tx));
    }
    Ok(Some(held))
}

/// Whether an allowance of `have` is short: it cannot cover the largest
/// deposit of one order (`deposit`, when a plan's was recorded), or less
/// than half of `[vault] allowance` (`want`) is left. Each case opened
/// draws its deposit from the allowance, and a returned deposit refills
/// the balance only (../eravon v0.1.5 base/docs/eravon-standard-v1.md §7a),
/// so it falls with every order: renewing it on each run would send
/// transactions for nothing.
fn short(have: u128, want: u128, deposit: Option<u64>) -> bool {
    have < want.div_ceil(2) || deposit.is_some_and(|d| have < u128::from(d))
}

/// Whether the allowance on the contract new orders open on covers a
/// deposit: the largest recorded one, or any.
pub(super) fn allowed(ctx: &Ctx, s: &Session) -> Result<bool, String> {
    let read = s
        .call(FUND_CHECK, &[("--token", token_address(ctx))])
        .map_err(|e| said(FUND_CHECK, &e))?;
    let have = amount(read.get("allowance"))
        .ok_or_else(|| format!("{FUND_CHECK}: no allowance in its answer"))?;
    let least = ctx.state.seller.largest_deposit().unwrap_or(1);
    Ok(have >= u128::from(least.max(1)))
}

/// On a run after step 7: renews an allowance that has run short
/// ([`short`]), as step 7 sets it, with step 7's rules for asking. So it
/// repairs a shop whose hand-back (0.0.3) left the new key without one.
/// Not while a hand-back is due or under way: it sets the new key's own
/// (`crate::handback`). A read Eravon could not answer is said and left for
/// the next run. So is a renewal the operator says no to, or that nobody is
/// there to confirm: the run may be for something else (an upgrade, a
/// changed sulam.toml), which must not wait for this transaction. A send
/// that fails is an error.
pub fn recheck(ctx: &mut Ctx) -> Result<(), String> {
    let handing = ctx
        .state
        .hand_back
        .as_ref()
        .is_some_and(|h| !h.is_done(HandStep::Open));
    if ctx.state.unattended || handing || ctx.state.seller.address.is_none() {
        return Ok(());
    }
    if ctx.runner.is_dry() {
        sulam_core::outln!("  vault allowance: not checked in a dry run.");
        return Ok(());
    }
    let want = ctx.config.vault.allowance_units()?;
    let s = open(ctx)?;
    let read = match s.call(FUND_CHECK, &[("--token", token_address(ctx))]) {
        Ok(v) => v,
        Err(e) if e.unanswered() => {
            sulam_core::outln!("  vault allowance: not read now ({e}); the next run reads it.");
            return Ok(());
        }
        Err(e) => return Err(said(FUND_CHECK, &e)),
    };
    let have = amount(read.get("allowance"))
        .ok_or_else(|| format!("{FUND_CHECK}: no allowance in its answer"))?;
    renew(ctx, &s, have, want)?;
    for f in read["former"].as_array().into_iter().flatten() {
        earlier_contract(ctx, &s, str_of(f, "logic"), amount(f.get("allowance")))?;
    }
    Ok(())
}

fn renew(ctx: &mut Ctx, s: &Session, have: u128, want: u128) -> Result<(), String> {
    let symbol = ctx.state.token().symbol();
    let shown = decimal(have, TOKEN_DECIMALS);
    if !short(have, want, ctx.state.seller.largest_deposit()) {
        sulam_core::outln!("  vault allowance: {shown} {symbol} left, enough.");
        return Ok(());
    }
    sulam_core::outln!("  vault allowance: {shown} {symbol} left, short: buyers' orders need it.");
    // Known from the asking itself, so any other failure stays an error.
    let mut unconfirmed = false;
    let done = allow(ctx, s, None, "`sulam install --resume`", |ctx, what| {
        let answer = confirm_send(ctx, what);
        unconfirmed = answer.is_err();
        answer
    });
    if unconfirmed {
        sulam_core::outln!(
            "  vault allowance: not confirmed, nothing sent; {shown} {symbol} left. Buyers \
             cannot pay once it is below an order's deposit: run `sudo sulam install \
             --resume` on a terminal and say yes to set it."
        );
        return Ok(());
    }
    done.map(drop)
}

/// Eravon's refusal to take back an allowance its earlier contract still
/// needs for a paid order (v0.1.7 crates/eravon-cli/src/seller/fund.rs
/// `former_free`).
const FORMER_OWED: &str = "E_P7_FORMER_OWED";

/// The allowance the seller key gave Eravon's earlier contract `logic`: a
/// paid order there opens from it, so it stays while one can come. That is
/// while an offer of that contract is up, and one open window after the
/// last went down, for an order signed before. Eravon knows the orders
/// already paid and refuses by itself. Then taking it back is offered; it
/// is never done without a yes at a terminal, whatever
/// `install.confirm_transactions` says, and a no is an answer.
fn earlier_contract(
    ctx: &mut Ctx,
    s: &Session,
    logic: &str,
    have: Option<u128>,
) -> Result<(), String> {
    // `None`: not read now. The next run reads it.
    let Some(have) = have.filter(|h| *h > 0) else {
        return Ok(());
    };
    let now = crate::eravon::now();
    let seller = &mut ctx.state.seller;
    if seller.old_offers_until.is_none() {
        seller.offers_ended(now);
        ctx.save()?;
    }
    let seller = &ctx.state.seller;
    let symbol = ctx.state.token().symbol();
    let up = seller.plans.iter().any(|p| {
        (ctx.state.stale(p) && p.expiry.is_none_or(|e| e > now))
            || (!p.revoked && p.earlier.iter().any(|e| e.up))
    });
    let shown = decimal(have, TOKEN_DECIMALS);
    sulam_core::outln!(
        "  Eravon's earlier contract may still draw {shown} {symbol} from the seller key."
    );
    if up || seller.old_offers_until.is_some_and(|t| t > now) {
        sulam_core::outln!(
            "    It stays: an order on an offer of before may still need it. A later `sulam \
             install --resume` offers to take it back."
        );
        return Ok(());
    }
    if !ctx.term.interactive() {
        sulam_core::outln!(
            "    To take it back, run `sudo sulam install --resume` on a terminal and say yes."
        );
        return Ok(());
    }
    if !ctx.term.yes("Take that allowance back (one transaction)?") {
        sulam_core::outln!("    Not taken back. `sulam install --resume` asks again.");
        return Ok(());
    }
    let held = s.hold()?;
    let sent = s.call(
        FUND_SETUP,
        &[
            ("--token", token_address(ctx)),
            ("--amount", "0"),
            ("--logic", logic),
            ("--send", "true"),
        ],
    );
    drop(held);
    match sent {
        Ok(v) => {
            for tx in v["txs"].as_array().into_iter().flatten() {
                sulam_core::outln!("    taken back: {}", describe(tx));
            }
            Ok(())
        }
        Err(e) if e.name() == FORMER_OWED => {
            sulam_core::outln!(
                "    It stays for now: a paid order on that contract has not opened yet. \
                 Nothing was sent."
            );
            Ok(())
        }
        Err(e) => Err(said(FUND_SETUP, &e)),
    }
}

pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    let s = open(ctx)?;
    // After the yes, the send and the open settings run as one sequence:
    // the control server's runs wait (Seat::hold).
    let held = allow(ctx, &s, None, "`sulam install --resume`", confirm_send)?;

    let window = ERAVON_OPEN_WINDOW_SECS.to_string();
    s.call(
        "seller-payways-set",
        &[
            ("--auto-open", switch(AUTO_OPEN)),
            ("--auto-relist", switch(AUTO_RELIST)),
            ("--fund-own", "true"),
            ("--open-window", window.as_str()),
        ],
    )
    .map_err(|e| said("seller-payways-set", &e))?;
    drop(held);
    sulam_core::outln!("  \"Open on payment\" is off: paid orders wait for screening.");
    sulam_core::outln!(
        "  Open window: {} days after the buyer signs.",
        ERAVON_OPEN_WINDOW_SECS / 86_400
    );
    Ok(())
}

/// One call or transaction of an answer, on one line.
fn describe(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Object(m) => m
            .iter()
            .filter(|(_, v)| !v.is_object() && !v.is_array())
            .map(|(k, v)| match v {
                Value::String(s) => format!("{k}={s}"),
                _ => format!("{k}={v}"),
            })
            .collect::<Vec<_>>()
            .join(" "),
        _ => v.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{World, runner};
    use super::*;
    use crate::term::Scripted;

    #[test]
    fn a_usdt_install_sets_the_usdt_allowance() {
        let w = World::new("opening-usdt", true);
        w.fake
            .answer("seller-fund-setup", r#"{"ok":true,"calls":[]}"#, 0);
        w.fake.answer("seller-payways-set", r#"{"ok":true}"#, 0);
        run_with(&w, |ctx| {
            ctx.state = ctx.state.clone().paid_in(sulam_core::Token::Usdt)
        })
        .unwrap();
        let calls = w.fake.calls();
        assert!(
            calls[0].starts_with("seller-fund-setup")
                && calls[0].contains("--token 0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0"),
            "{calls:?}"
        );
    }

    fn run_with(w: &World, f: impl FnOnce(&mut Ctx)) -> Result<(), String> {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        f(&mut ctx);
        run(&mut ctx)
    }

    const CALLS: &str = r#"{"ok":true,"calls":[{"to":"0xusdc","what":"approve"},{"to":"0xlogic","what":"acceptFunding"}],"why":[]}"#;

    #[test]
    fn asks_then_sends_the_allowance_and_turns_auto_open_off() {
        let w = World::new("opening", true);
        w.fake.answer("seller-fund-setup", CALLS, 0);
        w.fake.answer(
            "seller-fund-setup@send",
            r#"{"ok":true,"sent":true,"txs":[{"hash":"0xab"}]}"#,
            0,
        );
        w.fake.answer(
            "seller-payways-set",
            r#"{"ok":true,"saved":{"autoOpen":false}}"#,
            0,
        );
        run_with(&w, |ctx| ctx.term = Box::new(Scripted::new(&["y"]))).unwrap();
        let calls = w.fake.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert!(calls[0].contains("--amount 25000000") && !calls[0].contains("--send"));
        assert!(calls[1].ends_with("--send true"));
        assert!(calls[2].contains("--auto-open false --auto-relist false --fund-own true"));
    }

    /// The open window is set explicitly, to the value the control server's
    /// checkout lifetime counts on, and set again on a rerun.
    #[test]
    fn sets_the_open_window_every_run() {
        assert_eq!(ERAVON_OPEN_WINDOW_SECS, 172_800, "2 days");
        let w = World::new("opening-window", true);
        w.fake
            .answer("seller-fund-setup", r#"{"ok":true,"calls":[]}"#, 0);
        w.fake.answer("seller-payways-set", r#"{"ok":true}"#, 0);
        run_with(&w, |_| {}).unwrap();
        run_with(&w, |_| {}).unwrap();
        let sets: Vec<_> = w
            .fake
            .calls()
            .into_iter()
            .filter(|c| c.contains("seller-payways-set"))
            .collect();
        assert_eq!(sets.len(), 2, "{sets:?}");
        assert!(
            sets.iter().all(|c| c.contains("--open-window 172800")),
            "{sets:?}"
        );
    }

    #[test]
    fn a_later_run_turns_off_only_the_switches_that_are_on() {
        for (tag, saved, want) in [
            (
                "switch-new",
                r#"{"autoOpen":false,"autoRelist":true}"#,
                Some("--auto-relist false"),
            ),
            (
                "switch-both",
                r#"{"autoOpen":true,"autoRelist":true}"#,
                Some("--auto-open false --auto-relist false"),
            ),
            (
                "switch-off",
                r#"{"autoOpen":false,"autoRelist":false}"#,
                None,
            ),
            // Before 0.1.6 there is no second switch.
            ("switch-old", r#"{"autoOpen":false}"#, None),
        ] {
            let w = World::new(tag, true);
            w.fake.answer(
                "seller-payways-set",
                &format!(r#"{{"ok":true,"saved":{saved}}}"#),
                0,
            );
            let root = w.t.root();
            let mut r = runner();
            let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
            ctx.eravon_bin = Some(w.fake.seat.bin.clone());
            // Unattended too: it is local and asks nothing.
            ctx.state.unattended = true;
            switches(&mut ctx).unwrap();
            let calls = w.fake.calls();
            assert_eq!(calls.len(), 1 + usize::from(want.is_some()), "{calls:?}");
            assert!(!calls[0].contains("--auto-"), "{calls:?}");
            if let Some(want) = want {
                assert!(calls[1].ends_with(want), "{calls:?}");
            }
        }
    }

    /// Runs [`recheck`] on a state past step 7.
    fn recheck_with(w: &World, f: impl FnOnce(&mut Ctx)) -> Result<(), String> {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        f(&mut ctx);
        recheck(&mut ctx)
    }

    fn left(w: &World, allowance: &str) {
        w.fake.answer(
            FUND_CHECK,
            &format!(r#"{{"ok":true,"allowance":"{allowance}","balance":"26000000"}}"#),
            0,
        );
        w.fake.answer(FUND_SETUP, CALLS, 0);
        w.fake
            .answer("seller-fund-setup@send", r#"{"ok":true,"txs":["0xab"]}"#, 0);
    }

    #[test]
    fn a_later_run_renews_a_short_allowance_by_step_7s_rules() {
        // Asked, and sent after a yes.
        let w = World::new("recheck-ask", true);
        left(&w, "0");
        recheck_with(&w, |ctx| ctx.term = Box::new(Scripted::new(&["y"]))).unwrap();
        let calls = w.fake.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert!(calls[0].starts_with(FUND_CHECK) && !calls[0].contains("--send"));
        assert!(calls[1].contains("--amount 25000000") && !calls[1].contains("--send"));
        assert!(calls[2].ends_with("--send true"));
        // A no, or no terminal to ask on, sends nothing and is no error.
        let w = World::new("recheck-no", true);
        left(&w, "0");
        recheck_with(&w, |ctx| ctx.term = Box::new(Scripted::new(&["n"]))).unwrap();
        assert_eq!(w.fake.calls().len(), 2);
        let w = World::new("recheck-tty", true);
        left(&w, "0");
        recheck_with(&w, |_| {}).unwrap();
        assert_eq!(w.fake.calls().len(), 2);
        // A send that fails after the yes is one.
        let w = World::new("recheck-fails", true);
        left(&w, "0");
        w.fake.answer(
            "seller-fund-setup@send",
            r#"{"ok":false,"reason":"E_V_STATE","detail":"no gas"}"#,
            1,
        );
        let e = recheck_with(&w, |ctx| ctx.term = Box::new(Scripted::new(&["y"]))).unwrap_err();
        assert!(e.contains("no gas"), "{e}");
        // confirm_transactions = false sends without asking.
        let w = World::new("recheck-auto", true);
        left(&w, "0");
        recheck_with(&w, |ctx| ctx.config.install.confirm_transactions = false).unwrap();
        assert_eq!(w.fake.calls().len(), 3);
    }

    #[test]
    fn a_later_run_sends_nothing_when_enough_is_left_or_it_cannot_be_read() {
        // Drawn by some orders, or unlimited: only read.
        for (tag, have) in [
            ("recheck-drawn", "24950000".to_string()),
            ("recheck-unlimited", "9".repeat(78)),
        ] {
            let w = World::new(tag, true);
            left(&w, &have);
            recheck_with(&w, |ctx| ctx.config.install.confirm_transactions = false).unwrap();
            let calls = w.fake.calls();
            assert_eq!(calls.len(), 1, "{calls:?}");
        }
        let w = World::new("recheck-unread", true);
        w.fake.answer(
            FUND_CHECK,
            r#"{"ok":false,"reason":"E_NODE","detail":"down"}"#,
            4,
        );
        recheck_with(&w, |_| {}).unwrap();
        assert_eq!(w.fake.calls().len(), 1);
    }

    #[test]
    fn a_later_run_leaves_the_allowance_to_a_hand_back_that_is_due() {
        use crate::state::HandBack;
        let w = World::new("recheck-wait", true);
        left(&w, "0");
        recheck_with(&w, |ctx| ctx.state.unattended = true).unwrap();
        recheck_with(&w, |ctx| ctx.state.hand_back = Some(HandBack::default())).unwrap();
        assert!(w.fake.calls().is_empty());
        // Finished by 0.0.3: repaired.
        recheck_with(&w, |ctx| {
            let mut h = HandBack::default();
            h.mark_done(HandStep::Open);
            ctx.state.hand_back = Some(h);
            ctx.config.install.confirm_transactions = false;
        })
        .unwrap();
        assert_eq!(w.fake.calls().len(), 3);
    }

    /// The seller key's allowance on the earlier contract after the move to
    /// a new one: kept while an order may need it, then offered back.
    #[test]
    fn the_earlier_contracts_allowance_goes_back_only_when_no_order_can_need_it() {
        use crate::state::{EarlierOffer, PlanSettings, PublishedPlan};
        const LOGIC: &str = "0x00000000000000000000000000000000000000e1";
        let plan = |current: bool, up: bool| PublishedPlan {
            id: "p100".into(),
            product: "pd1".into(),
            link: "eravon://open?e=L".into(),
            terms_hash: "0x02".into(),
            settings: PlanSettings::of(&crate::config::Plan::example()),
            from_file: false,
            open_window_secs: Some(3_600),
            expiry: None,
            revoked: false,
            contract: current.then(|| crate::state::NEW_CONTRACT.to_string()),
            key: None,
            earlier: vec![EarlierOffer {
                terms_hash: "0x01".into(),
                up,
            }],
        };
        let world = |tag: &str| {
            let w = World::new(tag, true);
            left(&w, "25000000");
            w.fake.answer(
                FUND_CHECK,
                &format!(r#"{{"ok":true,"allowance":"25000000","former":[{{"logic":"{LOGIC}","allowance":"24000000","bound":true}}]}}"#),
                0,
            );
            w
        };
        let run = |w: &World, p: PublishedPlan, until: Option<u64>, yes: &[&str]| {
            let mut after = None;
            let root = w.t.root();
            let mut r = runner();
            let mut ctx = Ctx::for_test(&root, w.state(true).on_eravon("0.1.7"), &mut r);
            ctx.eravon_bin = Some(w.fake.seat.bin.clone());
            ctx.state.seller.plans = vec![p];
            ctx.state.seller.old_offers_until = until;
            // A standing yes to transactions is not one to this.
            ctx.config.install.confirm_transactions = false;
            if !yes.is_empty() {
                ctx.term = Box::new(Scripted::new(yes));
            }
            recheck(&mut ctx).unwrap();
            after.replace(ctx.state.seller.old_offers_until);
            let sent: Vec<_> = w
                .fake
                .calls()
                .into_iter()
                .filter(|c| c.contains("--send"))
                .collect();
            (sent, after.flatten())
        };
        let now = crate::eravon::now();
        // Nothing is asked: the plan still waits, its earlier offer is up,
        // or an order signed before may still be paid.
        for (tag, p, until) in [
            ("former-waits", plan(false, false), Some(now - 1)),
            ("former-up", plan(true, true), Some(now - 1)),
            ("former-window", plan(true, false), Some(now + 600)),
        ] {
            assert!(run(&world(tag), p, until, &[]).0.is_empty(), "{tag}");
        }
        // First seen: one open window from now.
        let (sent, until) = run(&world("former-first"), plan(true, false), None, &[]);
        assert!(sent.is_empty());
        assert!((now + 3_600..now + 3_700).contains(&until.unwrap()));
        // Then after a yes only.
        let past = Some(now - 1);
        assert!(
            run(&world("former-tty"), plan(true, false), past, &[])
                .0
                .is_empty()
        );
        assert!(
            run(&world("former-no"), plan(true, false), past, &["n"])
                .0
                .is_empty()
        );
        let (sent, _) = run(&world("former-yes"), plan(true, false), past, &["y"]);
        assert_eq!(sent.len(), 1);
        assert!(
            sent[0].contains(&format!("--amount 0 --logic {LOGIC} --send true")),
            "{sent:?}"
        );
        // Eravon knows of a paid order: it stays, and the run goes on.
        let w = world("former-owed");
        w.fake.answer(
            "seller-fund-setup@send",
            r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_P7_FORMER_OWED","detail":""}"#,
            1,
        );
        assert_eq!(run(&w, plan(true, false), past, &["y"]).0.len(), 1);
    }

    #[test]
    fn short_is_under_half_or_under_one_deposit() {
        assert!(short(0, 25, None) && short(12, 25, None));
        assert!(!short(13, 25, None) && !short(25, 25, None));
        assert!(short(20, 25, Some(21)) && !short(21, 25, Some(21)));
        assert!(!short(0, 0, None), "an allowance of 0 was asked for");
    }

    #[test]
    fn a_no_sends_nothing() {
        let w = World::new("opening-no", true);
        w.fake.answer("seller-fund-setup", CALLS, 0);
        let e = run_with(&w, |ctx| ctx.term = Box::new(Scripted::new(&["n"]))).unwrap_err();
        assert!(e.contains("nothing sent"), "{e}");
        assert_eq!(w.fake.calls().len(), 1);

        let w = World::new("opening-tty", true);
        w.fake.answer("seller-fund-setup", CALLS, 0);
        let e = run_with(&w, |_| {}).unwrap_err();
        assert!(e.contains("confirm_transactions"), "{e}");
    }

    #[test]
    fn unattended_runs_send_and_a_set_allowance_sends_nothing() {
        let w = World::new("opening-auto", true);
        w.fake.answer("seller-fund-setup", CALLS, 0);
        w.fake.answer(
            "seller-fund-setup@send",
            r#"{"ok":true,"sent":true,"txs":[]}"#,
            0,
        );
        w.fake.answer("seller-payways-set", r#"{"ok":true}"#, 0);
        run_with(&w, |ctx| ctx.config.install.confirm_transactions = false).unwrap();
        assert_eq!(w.fake.calls().len(), 3);

        let w = World::new("opening-done", true);
        w.fake
            .answer("seller-fund-setup", r#"{"ok":true,"calls":[]}"#, 0);
        w.fake.answer("seller-payways-set", r#"{"ok":true}"#, 0);
        run_with(&w, |_| {}).unwrap();
        let calls = w.fake.calls();
        assert!(calls.iter().all(|c| !c.contains("--send")), "{calls:?}");
    }
}
