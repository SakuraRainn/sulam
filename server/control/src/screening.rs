//! Sanctions screening before an order is opened
//! (docs/design/control.md#sanctions-list,
//! docs/proposal/operator-duties.md#sanctions-screening).
//!
//! The order's addresses are checked against the local list file, one
//! `0x…` address a line (`#` starts a comment), written by
//! `sulam-control sanctions-fetch` (`crate::sanctions`). Three kinds of
//! address are checked: the buyer's key and payout address from the
//! receipt, and every wallet that sent the service's token (USDC or USDT)
//! to the order's budget address
//! (`crate::payers`).
//!
//! A hit, a missing, unreadable or stale list, or payers that cannot be
//! read flag the order: it waits in the console for the operator's
//! decision and is never opened on its own (fail closed).
//!
//! Not done here: blockchain risk data, and blocking regions (that would
//! need buyers' IP addresses, which G6 forbids keeping).

use std::collections::BTreeSet;
use std::path::Path;

use crate::app::App;
use crate::config::SANCTIONS_MAX_AGE_SECS;

/// What the list file's header says about it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListInfo {
    /// OFAC's publish date, as the list gives it (`# OFAC SDN, published …`).
    pub published: Option<String>,
    /// When the list was fetched, Unix seconds (`# fetched …`).
    pub fetched_at: Option<i64>,
    /// Addresses in the list.
    pub count: usize,
}

impl ListInfo {
    /// Fetched more than 7 days ago by `now`, at an unknown time, or at a
    /// time more than a day ahead of `now` (a wrong clock).
    pub fn stale(&self, now: i64) -> bool {
        match self.fetched_at {
            Some(t) => now - t > SANCTIONS_MAX_AGE_SECS || t - now > 86_400,
            None => true,
        }
    }
}

/// Why an order was flagged, or `None` when it passes. `now` is the app
/// clock: the list's age is measured with it.
pub fn screen(list: Option<&Path>, now: i64, addresses: &[&str]) -> Option<String> {
    let (set, _) = match usable(list, now) {
        Ok(l) => l,
        Err(flag) => return Some(flag.into()),
    };
    hit(&set, addresses)
}

/// The list, if it can be used for screening now; else the flag.
fn usable(list: Option<&Path>, now: i64) -> Result<(BTreeSet<String>, ListInfo), &'static str> {
    let Some(path) = list else {
        return Err("no_sanctions_list");
    };
    let (set, info) = match load(path) {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("no_sanctions_list"),
        Err(_) => return Err("sanctions_list_unreadable"),
    };
    if info.stale(now) {
        return Err("sanctions_list_stale");
    }
    Ok((set, info))
}

fn hit(set: &BTreeSet<String>, addresses: &[&str]) -> Option<String> {
    addresses
        .iter()
        .filter(|a| !a.is_empty())
        .any(|a| set.contains(&a.to_ascii_lowercase()))
        .then(|| MATCH.to_string())
}

/// The flag of an order with an address on the list. It is never opened.
pub const MATCH: &str = "sanctions_list_match";

/// The flag when the payers could not be read: screened again later
/// (`crate::orders::RESCREEN_SECS`).
pub const PAYER_UNREAD: &str = "payer_unread";

/// Screens an order: `known` are the buyer's key and payout address; the
/// payers are read from the chain (the service's token sent to `budget` since
/// [`crate::payers::LOOKBACK_SECS`] before `seen_at`, when Sulam first saw
/// the order). Never logs an address.
pub async fn check(app: &App, known: &[&str], budget: &str, seen_at: i64) -> Option<String> {
    let now = app.now();
    let (set, _) = match usable(app.cfg.sanctions_list.as_deref(), now) {
        Ok(l) => l,
        Err(flag) => return Some(flag.into()),
    };
    if let Some(f) = hit(&set, known) {
        return Some(f);
    }
    let payers = match crate::payers::senders(&app.cfg, budget, seen_at).await {
        Ok(p) => p,
        Err(()) => return Some(PAYER_UNREAD.into()),
    };
    let refs: Vec<&str> = payers.iter().map(String::as_str).collect();
    hit(&set, &refs)
}

/// Reads the list file: its addresses (lowercase) and its header.
pub fn load(path: &Path) -> std::io::Result<(BTreeSet<String>, ListInfo)> {
    let text = std::fs::read_to_string(path)?;
    let mut info = ListInfo::default();
    let mut set = BTreeSet::new();
    for l in text.lines() {
        let (body, comment) = l.split_once('#').unwrap_or((l, ""));
        let comment = comment.trim();
        if body.trim().is_empty() {
            if let Some(d) = comment.strip_prefix("OFAC SDN, published ") {
                info.published = Some(d.trim().to_string());
            } else if let Some(t) = comment.strip_prefix("fetched ") {
                info.fetched_at = t.trim().parse().ok();
            }
        }
        let a = body.trim().to_ascii_lowercase();
        if !a.is_empty() {
            set.insert(a);
        }
    }
    info.count = set.len();
    Ok((set, info))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn list(dir: &Path, name: &str, fetched: Option<i64>, body: &str) -> std::path::PathBuf {
        let f = dir.join(name);
        let head = match fetched {
            Some(t) => format!("# OFAC SDN, published 12/10/2026\n# fetched {t}\n"),
            None => String::new(),
        };
        std::fs::write(&f, format!("{head}{body}")).unwrap();
        f
    }

    #[test]
    fn list_hits_and_fails_closed() {
        let dir = crate::pki::tests::temp_dir("sanctions");
        let f = list(
            &dir,
            "list.txt",
            Some(NOW - 3_600),
            "0xAbC0000000000000000000000000000000000001  # name\n\n",
        );
        assert_eq!(
            screen(
                Some(&f),
                NOW,
                &["0xabc0000000000000000000000000000000000001"]
            )
            .as_deref(),
            Some("sanctions_list_match")
        );
        assert_eq!(
            screen(
                Some(&f),
                NOW,
                &["0x0000000000000000000000000000000000000002", ""]
            ),
            None
        );
        assert_eq!(
            screen(None, NOW, &["0x02"]).as_deref(),
            Some("no_sanctions_list")
        );
        // A fresh list with no entries is a list: every order passes.
        let empty = list(&dir, "empty.txt", Some(NOW), "");
        assert_eq!(screen(Some(&empty), NOW, &["0x02"]), None);
        assert_eq!(
            screen(Some(&dir.join("missing")), NOW, &["0x02"]).as_deref(),
            Some("no_sanctions_list")
        );
        // A folder is not a readable list.
        assert_eq!(
            screen(Some(&dir), NOW, &["0x02"]).as_deref(),
            Some("sanctions_list_unreadable")
        );
    }

    #[test]
    fn a_list_fetched_over_7_days_ago_is_stale() {
        let dir = crate::pki::tests::temp_dir("sanctions-age");
        let fresh = list(&dir, "fresh.txt", Some(NOW - 7 * 86_400), "");
        assert_eq!(screen(Some(&fresh), NOW, &["0x02"]), None);
        let old = list(&dir, "old.txt", Some(NOW - 7 * 86_400 - 1), "");
        assert_eq!(
            screen(Some(&old), NOW, &["0x02"]).as_deref(),
            Some("sanctions_list_stale")
        );
        // No fetch time: its age is unknown, so it is stale.
        let bare = list(&dir, "bare.txt", None, "0x01\n");
        assert_eq!(
            screen(Some(&bare), NOW, &["0x02"]).as_deref(),
            Some("sanctions_list_stale")
        );
        // A fetch time far ahead of the clock is not trusted either.
        let ahead = list(&dir, "ahead.txt", Some(NOW + 2 * 86_400), "");
        assert_eq!(
            screen(Some(&ahead), NOW, &["0x02"]).as_deref(),
            Some("sanctions_list_stale")
        );
        let (_, info) = load(&fresh).unwrap();
        assert_eq!(info.published.as_deref(), Some("12/10/2026"));
        assert_eq!(info.fetched_at, Some(NOW - 7 * 86_400));
    }
}
