//! Revenue still goes to the split, checked at start and once a day
//! (docs/design/split.md, "Payout address"; E2 of the 2026-12-18 review).
//!
//! The server runs `seller-payout-show` and hands the answer to
//! `sulam_core::payout::check_payout_is_split`, the check the installer
//! makes on every later run. On a mismatch `sulam-control queue` warns,
//! and the shop takes no new checkout and no receipt paste until a later
//! check passes: new orders would be signed under terms that pay another
//! address. A read that fails changes nothing and is tried again next
//! pass. No payout config (`payout` absent): nothing to check.

use std::sync::Mutex;

use serde_json::{Value, json};

use crate::app::App;

/// How often the payout address is read again.
pub const EVERY_SECS: i64 = 86_400;

/// The answer to a checkout or a paste while the payout is not the split.
pub const REFUSED: &str = "payout_not_split";

#[derive(Default)]
struct State {
    checked_at: Option<i64>,
    /// `Some(why)`: the last read showed the payout is not the split.
    wrong: Option<String>,
    unread: Option<String>,
}

#[derive(Default)]
pub struct PayoutCheck(Mutex<State>);

impl PayoutCheck {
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

    /// Records a read: `Ok(Ok(()))` the split, `Ok(Err(why))` another
    /// address, `Err(why)` not read (tried again next pass).
    pub fn record(&self, now: i64, r: Result<Result<(), String>, String>) {
        self.with(|s| match r {
            Ok(checked) => {
                s.checked_at = Some(now);
                s.wrong = checked.err();
                s.unread = None;
            }
            Err(why) => s.unread = Some(why),
        });
    }

    /// Whether new checkouts and pastes are refused now.
    pub fn blocks(&self) -> bool {
        self.with(|s| s.wrong.is_some())
    }

    /// For `sulam-control queue`.
    pub fn status(&self) -> Value {
        self.with(|s| {
            let mut v = json!({"checked_at": s.checked_at, "split": s.wrong.is_none() && s.checked_at.is_some()});
            if let Some(w) = &s.unread {
                v["unread"] = json!(w);
            }
            if let Some(w) = &s.wrong {
                v["warning"] = json!(format!(
                    "THE PAYOUT ADDRESS IS NOT THE SPLIT. The shop takes no new checkout until it is. {w}"
                ));
            }
            v
        })
    }
}

/// Reads the payout address if a day has passed since the last read (or
/// none was made); logs loudly when it is not the split.
pub async fn check_if_due(app: &App) {
    let Some(split) = app.cfg.payout.as_ref().map(|p| p.split.clone()) else {
        return;
    };
    let now = app.now();
    if !app.payout_check.due(now) {
        return;
    }
    let r = app
        .eravon
        .payout_show()
        .await
        .map(|v| sulam_core::payout::check_payout_is_split(&v, &split))
        .map_err(|e| e.code());
    match &r {
        Ok(Ok(())) => {}
        Ok(Err(why)) => crate::log::line(&format!(
            "PAYOUT ADDRESS IS NOT THE SPLIT: new checkouts are refused. {why}"
        )),
        Err(e) => crate::log::line(&format!(
            "payout address not read: {e}; tried again next pass"
        )),
    }
    app.payout_check.record(now, r);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_address_blocks_until_a_later_read_shows_the_split() {
        let c = PayoutCheck::default();
        assert!(c.due(0) && !c.blocks());
        c.record(0, Err("eravon_timeout".into()));
        assert!(c.due(1) && !c.blocks(), "unread: nothing blocked");
        assert_eq!(c.status()["unread"], "eravon_timeout");
        c.record(5, Ok(Err("pays 0x11, not the split".into())));
        assert!(c.blocks() && !c.due(6));
        let w = c.status()["warning"].as_str().unwrap().to_string();
        assert!(w.contains("NOT THE SPLIT") && w.contains("0x11"), "{w}");
        // A failed read later keeps the block.
        c.record(5 + EVERY_SECS, Err("eravon_timeout".into()));
        assert!(c.blocks());
        c.record(6 + EVERY_SECS, Ok(Ok(())));
        assert!(!c.blocks());
        assert_eq!(c.status()["split"], true);
        assert!(c.status().get("warning").is_none());
    }
}
