//! Eravon's "Open on payment" must stay off (Finding 11 of the 2026-12-18
//! review). Installer step 7 turns it off (`seller-payways-set --auto-open
//! false`), so every paid order is screened before it opens
//! (docs/proposal/operator-duties.md#sanctions-screening). If it were
//! turned on again, a receipt paste with the vault open would open a paid
//! order before Sulam screens it: `seller-receipt-paste` "opens it when
//! the product opens on payment" (../eravon v0.1.5 CLI-SCHEMA.md:1287).
//!
//! So the server reads the setting at start and once a day:
//! `seller-payways-set` with no setting given saves nothing new and
//! answers the saved settings, `saved.autoOpen` among them (../eravon
//! v0.1.5 crates/eravon-cli/src/seller/desk.rs `payways_set`,
//! crates/eravon-payways/src/ways.rs `rows`). Eravon has no read-only verb
//! for it. A product's own setting, which overrides the home one
//! (crates/eravon-goods/src/opening.rs `auto_open_for`), is not readable
//! through the command line; only a paste that opened an order shows it.
//!
//! The paste's `opens` is not that sign. It says only that the vault was
//! open, so the paste's poll followed the product's own setting
//! (`Opens::Own`) instead of only reading (`Opens::Read`): with the vault
//! open every paste answers `opens: true`, also when the setting is off and
//! nothing was sent (crates/app/src/house/orders/list.rs `paste`;
//! crates/eravon-watch/src/send.rs `tick`, `OPEN_OFF_NOTE`). The sign is a
//! paste after which the order is open (`state` `deployed`,
//! [`crate::eravon::Pasted::opened`]) while this server never cleared it
//! (orders.rs `cleared_here`).
//!
//! While the setting reads on, or after such a paste for a plan's terms,
//! receipt pastes are refused ("try again") and `sulam-control queue`
//! shows a warning.

use std::collections::BTreeSet;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::app::App;

/// How often the setting is read again.
pub const EVERY_SECS: i64 = 86_400;

pub const WARNING_ON: &str = "Eravon's Open on payment is on: paid orders would open before screening. Receipts are refused until it is off: run `eravon seller-payways-set --auto-open false` for the seller seat (or sulam install --resume).";
pub const WARNING_OPENED: &str = "Eravon opened an order on payment, before screening: a product has Open on payment on. Receipts for it are refused until the server restarts; turn the product's setting off first.";

#[derive(Default)]
struct State {
    checked_at: Option<i64>,
    on: Option<bool>,
    unread: Option<String>,
    opened_terms: BTreeSet<String>,
}

#[derive(Default)]
pub struct OpenCheck(Mutex<State>);

impl OpenCheck {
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

    /// Records a read: `Ok(on)`, or why it could not be read (tried again
    /// at the next pass).
    pub fn record(&self, now: i64, r: Result<bool, String>) {
        self.with(|s| match r {
            Ok(on) => {
                s.checked_at = Some(now);
                s.on = Some(on);
                s.unread = None;
            }
            Err(why) => s.unread = Some(why),
        });
    }

    /// A paste for `terms_hash` showed an order Eravon opened before
    /// screening. `true` the first time for these terms.
    pub fn opened_on_paste(&self, terms_hash: &str) -> bool {
        self.with(|s| s.opened_terms.insert(terms_hash.to_ascii_lowercase()))
    }

    /// Whether a paste for `terms_hash` must be refused now.
    pub fn blocks(&self, terms_hash: &str) -> bool {
        self.with(|s| {
            s.on == Some(true) || s.opened_terms.contains(&terms_hash.to_ascii_lowercase())
        })
    }

    /// For `sulam-control queue`.
    pub fn status(&self) -> Value {
        self.with(|s| {
            let mut v = json!({"on": s.on, "checked_at": s.checked_at});
            if let Some(w) = &s.unread {
                v["unread"] = json!(w);
            }
            if s.on == Some(true) {
                v["warning"] = json!(WARNING_ON);
            } else if !s.opened_terms.is_empty() {
                v["warning"] = json!(WARNING_OPENED);
            }
            v
        })
    }
}

/// Reads the setting if a day has passed since the last read (or none was
/// made); logs when it reads on.
pub async fn check_if_due(app: &App) {
    let now = app.now();
    if !app.open_check.due(now) {
        return;
    }
    let r = app.eravon.auto_open().await.map_err(|e| e.code());
    match &r {
        Ok(true) => crate::log::line(WARNING_ON),
        Ok(false) => {}
        Err(e) => crate::log::line(&format!(
            "Open on payment not read: {e}; tried again next pass"
        )),
    }
    app.open_check.record(now, r);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_blocks_every_paste_and_an_open_paste_its_terms() {
        let c = OpenCheck::default();
        assert!(c.due(0) && !c.blocks("0xaa"));
        c.record(0, Err("eravon_timeout".into()));
        assert!(
            c.due(1) && !c.blocks("0xaa"),
            "unread: tried again, nothing blocked"
        );
        c.record(10, Ok(true));
        assert!(!c.due(11) && c.blocks("0xaa"));
        assert_eq!(c.status()["warning"], WARNING_ON);
        c.record(10 + EVERY_SECS, Ok(false));
        assert!(!c.blocks("0xaa"));
        assert!(c.status().get("warning").is_none());
        assert!(c.opened_on_paste("0xAA"));
        assert!(!c.opened_on_paste("0xaa"));
        assert!(c.blocks("0xaa") && !c.blocks("0xbb"));
        assert_eq!(c.status()["warning"], WARNING_OPENED);
        assert!(c.due(10 + 2 * EVERY_SECS));
    }
}
