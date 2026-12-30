//! Can the seller key cover an order's deposit? Read at start and once a
//! day. Opening an order draws its deposit (the judge's fee and the
//! litigation fee) from the seller key through the allowance that installer
//! step 7 or `sulam hand-back` gave Eravon's logic contract. Without
//! enough of either, `buyer-open` is refused and nobody can buy, while the
//! shop still shows Buy (seen on Sepolia after a hand-back of 0.0.3).
//!
//! The server runs `seller-fund-check --token <token>` (../eravon v0.1.5
//! CLI-SCHEMA.md:1315; crates/eravon-cli/src/seller/fund.rs `fund_check`):
//! it sends nothing and answers `allowance` and `balance` in the token's
//! smallest units. An order opens only if both cover its deposit: Eravon's
//! own `available` is the smaller of the two
//! (crates/eravon-goods/src/fund.rs:103). They are compared one by one here,
//! so the warning names which is short.
//!
//! The threshold is the largest deposit of a plan for sale. Eravon answers
//! `deposit` here only for an order given by `--id` that is not opened yet,
//! so there is none on a shop without orders. The installer records it when
//! it publishes a plan (`fees[].deposit` of `seller-product-publish`,
//! [`crate::config::Plan::deposit`]). For a plan published before that
//! record it is not known, and only an allowance or balance of zero warns:
//! that covers no deposit, and any other figure would be a guess.
//!
//! The allowance falls with every order opened: a returned deposit refills
//! the balance, not the allowance (../eravon v0.1.5
//! base/docs/eravon-standard-v1.md, 7a). So this also warns a shop that has
//! sold a lot. A read that fails is `unread` and tried again next pass; it
//! never makes a warning.

use std::sync::Mutex;

use serde_json::{Value, json};

use crate::app::App;
use crate::config::Config;

/// How often the allowance and the balance are read again.
pub const EVERY_SECS: i64 = 86_400;

/// What `seller-fund-check` answered, in the token's smallest units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Funds {
    pub allowance: u128,
    pub balance: u128,
}

#[derive(Default)]
struct State {
    checked_at: Option<i64>,
    funds: Option<Funds>,
    unread: Option<String>,
}

#[derive(Default)]
pub struct DepositCheck(Mutex<State>);

/// The least the allowance and the balance must each hold: the largest
/// recorded deposit of a plan for sale, else one unit.
fn need(cfg: &Config) -> u128 {
    cfg.plans
        .iter()
        .filter(|p| p.for_sale)
        .filter_map(|p| p.deposit)
        .max()
        .map_or(1, u128::from)
}

/// The warning for `f`, if it cannot cover an order's deposit.
fn warning(cfg: &Config, f: Funds) -> Option<String> {
    let need = need(cfg);
    let symbol = cfg.token_symbol();
    let show = |n: u128| {
        let n = crate::payout::decimal(n, sulam_core::TOKEN_DECIMALS);
        format!("{n} {symbol}")
    };
    let mut said = Vec::new();
    if f.allowance < need {
        // Before the hand-back `--resume` leaves the allowance alone.
        let fix = if cfg.not_open {
            "run `sudo sulam hand-back`, which sets it for the new key"
        } else {
            "run `sudo sulam install --resume`, which sets it to `[vault] allowance` of \
             sulam.toml (raise that first if it is less than a deposit)"
        };
        said.push(format!(
            "Eravon may draw only {} from the seller key: {fix}.",
            show(f.allowance)
        ));
    }
    if f.balance < need {
        said.push(format!(
            "The seller key holds only {}: send {symbol} to the seller address.",
            show(f.balance)
        ));
    }
    if said.is_empty() {
        return None;
    }
    let known = if need > 1 {
        format!(" of up to {}", show(need))
    } else {
        String::new()
    };
    Some(format!(
        "Buyers cannot pay: the seller key cannot cover an order's deposit{known}. {} Read \
         again once a day and when sulam-control restarts.",
        said.join(" ")
    ))
}

impl DepositCheck {
    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let mut g = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut g)
    }

    pub fn due(&self, now: i64) -> bool {
        self.with(|s| {
            s.checked_at
                .is_none_or(|t| now - t >= EVERY_SECS || now < t)
        })
    }

    /// Records a read, or why there was none (tried again next pass; what
    /// was read before stays).
    pub fn record(&self, now: i64, r: Result<Funds, String>) {
        self.with(|s| match r {
            Ok(f) => {
                s.checked_at = Some(now);
                s.funds = Some(f);
                s.unread = None;
            }
            Err(why) => s.unread = Some(why),
        });
    }

    /// For `sulam-control queue`: amounts only, no address.
    pub fn status(&self, cfg: &Config) -> Value {
        self.with(|s| {
            let mut v = json!({"checked_at": s.checked_at});
            if let Some(f) = s.funds {
                let show = |n| crate::payout::decimal(n, sulam_core::TOKEN_DECIMALS);
                v["allowance"] = json!(show(f.allowance));
                v["balance"] = json!(show(f.balance));
                if let Some(w) = warning(cfg, f) {
                    v["warning"] = json!(w);
                }
            }
            if let Some(w) = &s.unread {
                v["unread"] = json!(w);
            }
            v
        })
    }
}

/// Reads the allowance and the balance if a day has passed since the last
/// read (or none was made); logs when an order's deposit is not covered.
pub async fn check_if_due(app: &App) {
    let now = app.now();
    if !app.deposit_check.due(now) {
        return;
    }
    let r = match app.cfg.token() {
        Some(t) => app.eravon.funds(t).await.map_err(|e| e.code()),
        None => Err("no token in the config".into()),
    };
    match &r {
        Ok(f) => {
            if let Some(w) = warning(&app.cfg, *f) {
                crate::log::line(&w);
            }
        }
        Err(e) => crate::log::line(&format!(
            "vault allowance not read: {e}; tried again next pass"
        )),
    }
    app.deposit_check.record(now, r);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn funds(allowance: u128, balance: u128) -> Result<Funds, String> {
        Ok(Funds { allowance, balance })
    }

    fn warned(c: &DepositCheck, cfg: &Config) -> String {
        let v = c.status(cfg);
        v["warning"].as_str().unwrap_or("").to_string()
    }

    #[test]
    fn it_warns_below_the_largest_deposit_for_sale_and_names_the_fix() {
        let mut cfg = crate::config::tests::sample();
        cfg.plans[0].deposit = Some(50_000);
        let c = DepositCheck::default();
        assert!(c.due(0));
        c.record(0, funds(50_000, 50_000));
        assert!(!c.due(1) && c.due(EVERY_SECS));
        assert_eq!(warned(&c, &cfg), "", "exactly one deposit is enough");
        c.record(1, funds(49_999, 26_000_000));
        let w = warned(&c, &cfg);
        assert!(
            w.contains("0.05") && w.contains("sulam install --resume"),
            "{w}"
        );
        assert!(!w.contains("send "), "the balance is enough: {w}");
        c.record(2, funds(25_000_000, 0));
        let w = warned(&c, &cfg);
        assert!(w.contains("to the seller address"), "{w}");
        assert!(!w.contains("--resume"), "the allowance is enough: {w}");
        // Before the hand-back, that is what sets it.
        cfg.not_open = true;
        c.record(3, funds(0, 1_000_000));
        assert!(warned(&c, &cfg).contains("sulam hand-back"));
        // A plan not for sale takes no order.
        cfg.plans[0].for_sale = false;
        c.record(4, funds(1, 1));
        assert_eq!(warned(&c, &cfg), "");
    }

    #[test]
    fn with_no_deposit_recorded_only_zero_warns() {
        let cfg = crate::config::tests::sample();
        assert_eq!(cfg.plans[0].deposit, None);
        let c = DepositCheck::default();
        c.record(0, funds(0, 26_000_000));
        assert!(warned(&c, &cfg).contains("may draw only 0"));
        c.record(1, funds(1, 1));
        assert_eq!(warned(&c, &cfg), "");
    }

    #[test]
    fn a_failed_read_is_unread_and_tried_again_never_a_warning() {
        let cfg = crate::config::tests::sample();
        let c = DepositCheck::default();
        c.record(0, Err("eravon_timeout".into()));
        assert!(c.due(1));
        let v = c.status(&cfg);
        assert_eq!(v["unread"], "eravon_timeout");
        assert!(v.get("warning").is_none() && v.get("allowance").is_none());
    }
}
