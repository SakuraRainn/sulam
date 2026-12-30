//! What the seller key of before the rotation still has: its coins, and the
//! allowance it gave Eravon's contracts. Step 4 of the hand-back takes both
//! back, and so does a run after it has finished: a deposit comes back to
//! the key that paid it, and orders of before the rotation may end later.
//!
//! - **An order may still need them.** An offer names the key its deposit
//!   is drawn from, so an order paid under the old key's offer opens from
//!   the old key's coins and allowance. `seller-wallet-former-move` reads
//!   those orders, leaves their deposits and names them in `kept` (v0.1.7
//!   CLI-SCHEMA.md:1345; crates/eravon-watch/src/kept.rs). While it names
//!   one, no allowance is taken back. Eravon itself checks this only for an
//!   earlier contract's allowance (`E_P7_FORMER_OWED`, crates/eravon-cli/
//!   src/seller/fund.rs), not for the current one's.
//! - **The old key signs.** An allowance belongs to the address that gave
//!   it: `seller-fund-setup --address <old> --amount 0` sends from the old
//!   key, which stays in the vault, and that key pays the fee. So the
//!   allowance goes first, and the ETH after it.
//! - **Nothing without a yes.** An allowance that stays is no danger while
//!   the key holds nothing, so a no, or a refusal, does not stop the
//!   hand-back.

use serde_json::Value;

use crate::config::{TOKEN_DECIMALS, decimal};
use crate::eravon::str_of;
use crate::install::Ctx;
use crate::seller::{self, Session, said_again};

use super::{AGAIN, ask_send, recorded_new, recorded_old};

const MOVE: &str = "seller-wallet-former-move";
const FUND_CHECK: &str = "seller-fund-check";
const FUND_SETUP: &str = "seller-fund-setup";

/// The former key holds nothing.
const NOTHING: &str = "E_P7_AMOUNT";

/// Only ETH is left on the former key, and less than the fee of moving it.
const FEE_NOT_COVERED: &str = "E_P7_FORMER_FEE";

/// Step 4: what no order needs is taken back; a no to the move stops the
/// hand-back, as every later step counts on it.
pub(super) fn step(ctx: &mut Ctx) -> Result<(), String> {
    collect(ctx, false)
}

/// A run after the hand-back has finished: the same, and a no is an answer.
/// Not while an order still needs the old key.
pub(super) fn again(ctx: &mut Ctx) -> Result<(), String> {
    collect(ctx, true)
}

fn collect(ctx: &mut Ctx, later: bool) -> Result<(), String> {
    let old = recorded_old(ctx)?;
    let new = recorded_new(ctx)?;
    let token = seller::token_address(ctx).to_string();
    let symbol = ctx.state.token().symbol();
    let s = seller::open(ctx)?;
    let args = [("--former", old.as_str()), ("--token", token.as_str())];
    let listed = match s.call(MOVE, &args) {
        Ok(v) => Some(v),
        Err(e) if e.name() == NOTHING => {
            sulam_core::outln!("  The old key {old} holds nothing to move.");
            None
        }
        Err(e) if e.name() == FEE_NOT_COVERED => {
            only_dust(&old);
            None
        }
        Err(e) => return Err(said_again(MOVE, &e, AGAIN)),
    };
    let rows = |k: &str| {
        let v = listed.as_ref().and_then(|l| l[k].as_array());
        v.cloned().unwrap_or_default()
    };
    let (kept, moves) = (rows("kept"), rows("moves"));
    if !kept.is_empty() {
        sulam_core::outln!(
            "  {} paid order(s) still have to open from the old key {old}: their deposits \
             and its allowance stay there. Run {AGAIN} again once those orders have opened \
             or ended.",
            kept.len()
        );
        if later {
            return Ok(());
        }
    } else {
        let pays = moves.iter().any(|m| str_of(m, "token").is_empty());
        for a in given(&s, &old, &token) {
            take_back(ctx, &s, &old, &token, &a, pays)?;
        }
    }
    if moves.is_empty() {
        return Ok(());
    }
    let shown: Vec<String> = moves.iter().map(|m| shown_move(m, symbol)).collect();
    sulam_core::outln!(
        "  The old key {old} can give {}; it moves to the new key {new}, the token first.",
        shown.join(" and ")
    );
    if let Err(e) = ask_send(ctx, "Move it to the new key") {
        if later {
            sulam_core::outln!("  {e}");
            return Ok(());
        }
        return Err(e);
    }
    let held = s.hold()?;
    let mut all = args.to_vec();
    all.push(("--send", "true"));
    let v = match s.call(MOVE, &all) {
        Ok(v) => v,
        Err(e) if e.name() == FEE_NOT_COVERED => {
            only_dust(&old);
            return Ok(());
        }
        Err(e) => return Err(said_again(MOVE, &e, AGAIN)),
    };
    drop(held);
    for m in v["moved"].as_array().into_iter().flatten() {
        sulam_core::outln!("    moved {}: {}", shown_move(m, symbol), str_of(m, "tx"));
    }
    Ok(())
}

/// An allowance of the old key: how much, and to which contract (`None`: the
/// one new orders open on).
struct Given {
    units: String,
    logic: Option<String>,
}

/// The allowances the old key still gives. One that cannot be read is said
/// and left for a later run.
fn given(s: &Session, old: &str, token: &str) -> Vec<Given> {
    let read = match s.call(FUND_CHECK, &[("--address", old), ("--token", token)]) {
        Ok(v) => v,
        Err(e) => {
            sulam_core::outln!(
                "  Whether the old key still allows Eravon to draw from it was not read: {e}"
            );
            return Vec::new();
        }
    };
    let mut out = vec![Given {
        units: str_of(&read, "allowance").to_string(),
        logic: None,
    }];
    for f in read["former"].as_array().into_iter().flatten() {
        out.push(Given {
            units: str_of(f, "allowance").to_string(),
            logic: Some(str_of(f, "logic").to_string()),
        });
    }
    if out.iter().any(|g| g.units.is_empty()) {
        sulam_core::outln!(
            "  An allowance of the old key was not read now; {AGAIN} reads it again."
        );
    }
    out.retain(|g| !g.units.is_empty() && g.units != "0");
    out
}

/// Takes one allowance back, after a yes. `pays`: the old key has ETH for a
/// fee.
fn take_back(
    ctx: &mut Ctx,
    s: &Session,
    old: &str,
    token: &str,
    g: &Given,
    pays: bool,
) -> Result<(), String> {
    let symbol = ctx.state.token().symbol();
    let units = g.units.parse::<u128>().map_or_else(
        |_| "any amount of".to_string(),
        |u| decimal(u, TOKEN_DECIMALS),
    );
    let on = if g.logic.is_some() {
        "Eravon's earlier contract"
    } else {
        "Eravon's contract"
    };
    sulam_core::outln!("  The old key {old} still allows {on} to draw {units} {symbol} from it.");
    if !pays {
        sulam_core::outln!(
            "    Taking that back is a transaction of the old key, which has no ETH for the \
             fee. It can stay while the key holds nothing. To take it back, send the old key \
             a little ETH, then run {AGAIN} again."
        );
        return Ok(());
    }
    if let Err(e) = ask_send(ctx, "Take that allowance back") {
        sulam_core::outln!("    {e}");
        return Ok(());
    }
    let mut args = vec![("--address", old), ("--token", token), ("--amount", "0")];
    if let Some(l) = &g.logic {
        args.push(("--logic", l));
    }
    args.push(("--send", "true"));
    let held = s.hold()?;
    let sent = s.call(FUND_SETUP, &args);
    drop(held);
    match sent {
        Ok(v) if v["sent"] != Value::Bool(false) => {
            for t in v["txs"].as_array().into_iter().flatten() {
                sulam_core::outln!("    taken back: {}", t.as_str().unwrap_or("sent"));
            }
        }
        Ok(_) => sulam_core::outln!("    Nothing was left to take back."),
        Err(e) => sulam_core::outln!("    {}", said_again(FUND_SETUP, &e, AGAIN)),
    }
    Ok(())
}

/// A move of `seller-wallet-former-move`: the token (in its units) or ETH
/// (`token` empty).
fn shown_move(m: &Value, symbol: &str) -> String {
    let amount: u128 = str_of(m, "amount").parse().unwrap_or(0);
    if str_of(m, "token").is_empty() {
        format!("{} ETH", decimal(amount, 18))
    } else {
        format!("{} {symbol}", decimal(amount, TOKEN_DECIMALS))
    }
}

fn only_dust(old: &str) {
    sulam_core::outln!(
        "  What can leave the old key {old} is less than the fee of moving it; it stays there."
    );
}
