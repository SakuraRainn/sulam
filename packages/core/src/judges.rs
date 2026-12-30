//! Is a named judge or guild one a buyer can choose? (docs/design/eravon.md,
//! "Judge check"). Shared, so the installer (step 8) and the control server
//! (at start and daily) make the same check.
//!
//! Sulam does not check a judge itself (AGENTS.md: Eravon's checks are not
//! reimplemented). The caller runs `eravon seller-candidate-show
//! --candidate <address or pointer>` and hands its answer here. What the
//! answer holds, in Eravon v0.1.5:
//! - `address`, `kind`, `label`, and `detail` (crates/eravon-cli/src/seller/cands.rs
//!   `candidate_show`).
//! - `detail` is `{address, label, judge | guild | absent, warn?, codes}`
//!   (crates/eravon-cli/src/deskops/candsview.rs:315 `detail_out`), or, when
//!   the products could not be read, `{detail, name, tone}`
//!   (crates/eravon-cli/src/deskops/said.rs:36).
//! - `detail.judge`: `accepting`, `selectable`, `needsResign`, `resignItems`,
//!   `quotes[]` (`token`, `usable`, `cells` or `undecodable`) and `ledger`:
//!   `{amanahFound, inLineage, ok: true, unadded, undecided?, broken?}` or
//!   `{ok: false, why}` (candsview.rs:135 `judge_out`, :109 `quote_out`).
//!   `selectable` is `accepting`, the ledger offering, and a usable quote
//!   (crates/eravon-cands/src/judge.rs:206).
//! - `detail.guild`: `selectable`, `needsResign`, `resignItems`, `quotes[]`;
//!   no `accepting` and no ledger (candsview.rs:208 `guild_out`).
//! - `detail.absent`: `{class, detail, name}`. `E_CANDS_UNREACHABLE` (a read
//!   that did not reach the chain) and `E_CANDS_NO_DOCUMENT` (no judge
//!   document found: Eravon puts it in the same `unreachable` class, and
//!   offline it looks the same) are unread: checked again on the next pass.
//!   The others (`E_CANDS_RETIRED`, `E_CANDS_SUCCEEDED`, `E_CANDS_UNVERIFIED`,
//!   `E_CANDS_NO_REGISTRY`) say the judge cannot be used
//!   (crates/eravon-cands/src/fault.rs:52, :72 `class`).
//! - A quote's `token` is the token's address; `usable` is true when the
//!   quote decodes (crates/eravon-cands/src/quote.rs:54).
//! - `resignItems` names the products whose signed offers name this judge's
//!   old document: the product's name, else its local id
//!   (crates/eravon-goods/src/goods/view.rs:477 `signed_words`;
//!   crates/eravon-cands/src/view.rs `owing`).
//!
//! The quote's windows and the lapse default are display strings in Chinese
//! (`cells`): they are reported as not checked, never parsed.

use serde_json::Value;

/// The Eravon verb that shows one candidate as read on chain.
pub const SHOW: &str = "seller-candidate-show";
/// The Eravon verb that lists the candidate table.
pub const LIST: &str = "seller-candidate-list";

/// What the check does not cover; said with every result.
pub const NOT_CHECKED: [&str; 2] = [
    "the quote's windows (Eravon shows them as text only)",
    "the lapse default (Eravon shows it as text only)",
];

/// Said for a guild: Eravon's answer holds no ledger for one.
pub const GUILD_LEDGER: &str = "the ledger (Eravon shows none for a guild)";

/// The refusal name of a read that did not reach the chain.
pub const UNREACHABLE: &str = "E_CANDS_UNREACHABLE";

/// The refusal name when no judge document was found. Offline it cannot
/// be told from an unreached read, so it counts as unread too.
pub const NO_DOCUMENT: &str = "E_CANDS_NO_DOCUMENT";

/// The absent names that are unread, not failed: the name is kept as the
/// reason and the candidate is read again on the next pass.
pub const UNREAD_ABSENT: [&str; 2] = [UNREACHABLE, NO_DOCUMENT];

/// The list's `pill` for a judge that quotes on Eravon's earlier contract
/// and not yet on the current one, and for a guild that has not engaged on
/// the current one (Eravon v0.1.7 crates/eravon-cli/src/deskops/
/// candsview.rs, `pill_of`). `seller-candidate-show` does not say either.
pub const NOT_DECLARED: &str = "notDeclared";
pub const NOT_ENGAGED: &str = "notEngaged";

/// What a judge or guild that is not on the current contract must do
/// (Galeed v0.1.5 CHANGELOG.en.md).
fn undeclared(pill: &str, token: &str) -> Option<String> {
    let steps = format!(
        "in Galeed 0.1.5 or newer, press \"Add venue\" under \"Covenant\", choose \"ERAVON - \
         Escrow\", give it a quote in the shop's token {token} under \"Fees\", and publish a \
         new version"
    );
    match pill {
        NOT_DECLARED => Some(format!(
            "it has no quote on Eravon's current contract yet. It must do this itself: {steps}"
        )),
        NOT_ENGAGED => Some(format!(
            "it has not engaged on Eravon's current contract yet. It must do this itself: \
             {steps}, then press \"Engage\" under \"Panels\""
        )),
        _ => None,
    }
}

/// How a candidate came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// A buyer can choose it, with a quote in the shop's token.
    Pass,
    /// It cannot be used; what failed, one item each.
    Fail(Vec<String>),
    /// Eravon could not read it now (a node, the products); try again.
    Unread(String),
}

/// One candidate, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub address: String,
    /// `judge` or `guild`.
    pub kind: String,
    pub label: String,
    pub outcome: Outcome,
    /// What was not checked.
    pub not_checked: Vec<String>,
    /// The products whose offers must be signed again (`resignItems`):
    /// the judge republished its document after they were signed.
    pub resign_items: Vec<String>,
    /// It works on Eravon's earlier contract only: it can still become
    /// ready by itself, so it need not be replaced.
    pub undeclared: bool,
}

impl Checked {
    pub fn passed(&self) -> bool {
        self.outcome == Outcome::Pass
    }

    /// One line for a person: the label, the address, and the outcome.
    pub fn line(&self) -> String {
        let who = format!("{} {} ({})", self.kind, self.address, self.label);
        match &self.outcome {
            Outcome::Pass => format!("{who}: passes"),
            Outcome::Fail(items) => format!("{who}: fails: {}", items.join("; ")),
            Outcome::Unread(why) => format!("{who}: not read now ({why})"),
        }
    }
}

/// A row of the candidate table (`seller-candidate-list`, `candidates[]`:
/// `addedAt`, `address`, `kind`, `label`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub address: String,
    pub kind: String,
    pub label: String,
    /// Eravon's one word for its state, empty when the answer has none.
    pub pill: String,
}

/// The candidate table from a `seller-candidate-list` answer. What was read
/// on chain, `pill` among it, is in `rows[]`, one per candidate by address
/// (Eravon v0.1.7 crates/eravon-cli/src/deskops/candsview.rs `brief_out`).
pub fn listed(answer: &Value) -> Vec<Listed> {
    let rows = answer.get("rows").and_then(Value::as_array);
    let pill = |address: &str| {
        rows.into_iter()
            .flatten()
            .find(|r| text(r, "address").eq_ignore_ascii_case(address))
            .map_or(String::new(), |r| text(r, "pill"))
    };
    answer
        .get("candidates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let address = c.get("address")?.as_str()?.to_string();
            Some(Listed {
                pill: pill(&address),
                address,
                kind: text(c, "kind"),
                label: text(c, "label"),
            })
        })
        .collect()
}

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn flag(v: &Value, k: &str) -> Option<bool> {
    v.get(k).and_then(Value::as_bool)
}

/// Checks a `seller-candidate-show` answer for the shop's `token` (its
/// address). The gate: `selectable`, for a judge its ledger read (`ok`)
/// and the key in its lineage (`inLineage`), and a usable quote in
/// `token`. `pill` is its word in the table ([`Listed::pill`]): the one
/// place Eravon says that a judge is not on the current contract.
pub fn check(answer: &Value, token: &str, pill: &str) -> Checked {
    let mut c = Checked {
        address: text(answer, "address"),
        kind: text(answer, "kind"),
        label: text(answer, "label"),
        outcome: Outcome::Pass,
        not_checked: NOT_CHECKED.iter().map(|s| s.to_string()).collect(),
        resign_items: Vec::new(),
        undeclared: false,
    };
    let Some(detail) = answer.get("detail") else {
        c.outcome = Outcome::Unread(format!("{SHOW} gave no detail"));
        return c;
    };
    if let Some(a) = detail.get("absent") {
        let name = text(a, "name");
        c.outcome = if UNREAD_ABSENT.contains(&name.as_str()) {
            Outcome::Unread(name)
        } else {
            Outcome::Fail(vec![format!(
                "Eravon cannot read it as a {} ({}{})",
                if c.kind.is_empty() { "judge" } else { &c.kind },
                if name.is_empty() { "absent" } else { &name },
                match text(a, "class").as_str() {
                    "" => String::new(),
                    class => format!(", {class}"),
                }
            )])
        };
        return c;
    }
    let (view, judge) = match (detail.get("judge"), detail.get("guild")) {
        (Some(j), _) => (j, true),
        (None, Some(g)) => (g, false),
        (None, None) => {
            let name = text(detail, "name");
            c.outcome = Outcome::Unread(if name.is_empty() {
                format!("{SHOW} gave neither a judge nor a guild")
            } else {
                name
            });
            return c;
        }
    };
    c.resign_items = view
        .get("resignItems")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(String::from))
        .collect();
    let mut failed = Vec::new();
    // Said in place of "not selectable" and "no quote", which it causes.
    let undeclared = undeclared(pill, token);
    c.undeclared = undeclared.is_some();
    failed.extend(undeclared);
    if !c.undeclared && flag(view, "selectable") != Some(true) {
        failed.push("a buyer cannot choose it (selectable is not true)".to_string());
    }
    if judge {
        if flag(view, "accepting") == Some(false) {
            failed.push("it does not accept new cases (accepting is false)".to_string());
        }
        let ledger = view.get("ledger");
        match ledger.and_then(|l| flag(l, "ok")) {
            Some(true) => {
                if ledger.and_then(|l| flag(l, "inLineage")) != Some(true) {
                    failed.push(
                        "its address is not in its key's lineage (ledger.inLineage is not true)"
                            .to_string(),
                    );
                }
            }
            _ => failed.push("its ledger did not read (ledger.ok is not true)".to_string()),
        }
    } else {
        c.not_checked.push(GUILD_LEDGER.to_string());
    }
    let usable = view
        .get("quotes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|q| {
            flag(q, "usable") == Some(true)
                && q.get("token")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.eq_ignore_ascii_case(token))
        });
    if !c.undeclared && !usable {
        failed.push(format!(
            "it has no usable quote in the shop's token {token}"
        ));
    }
    if !failed.is_empty() {
        c.outcome = Outcome::Fail(failed);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TOKEN: &str = "0x1c7d4B196Cb0C7B01d743Fbc6116a902379C7238";
    const J: &str = "0x4444444444444444444444444444444444444444";

    fn judge(selectable: bool, ledger: Value, quotes: Value) -> Value {
        json!({
            "ok": true, "address": J, "kind": "judge", "label": "Ann", "addedAt": 1,
            "detail": {
                "address": J, "label": "Ann", "codes": [],
                "judge": {
                    "accepting": true, "selectable": selectable, "needsResign": false,
                    "resignItems": [], "quotes": quotes, "ledger": ledger,
                }
            }
        })
    }

    fn good_ledger() -> Value {
        json!({"amanahFound": true, "inLineage": true, "ok": true, "unadded": []})
    }

    fn quote(token: &str, usable: bool) -> Value {
        json!([{"token": token, "usable": usable, "cells": {"accept": "2 天", "lapse": "退款"}}])
    }

    #[test]
    fn a_choosable_judge_with_a_quote_in_the_token_passes() {
        let c = check(
            &judge(true, good_ledger(), quote(&TOKEN.to_lowercase(), true)),
            TOKEN,
            "",
        );
        assert_eq!(c.outcome, Outcome::Pass, "{c:?}");
        assert!(c.passed());
        assert_eq!((c.kind.as_str(), c.label.as_str()), ("judge", "Ann"));
        // Windows and the lapse default are never read from the text cells.
        assert_eq!(c.not_checked.len(), 2);
        assert!(c.not_checked.iter().all(|n| n.contains("text only")));
        assert!(c.line().ends_with("passes"), "{}", c.line());
    }

    #[test]
    fn each_failed_item_is_named() {
        let c = check(
            &judge(
                false,
                json!({"amanahFound": true, "inLineage": false, "ok": true, "unadded": []}),
                quote("0x00000000000000000000000000000000000000aa", true),
            ),
            TOKEN,
            "",
        );
        let Outcome::Fail(items) = &c.outcome else {
            panic!("{c:?}")
        };
        assert_eq!(items.len(), 3, "{items:?}");
        assert!(items[0].contains("selectable"));
        assert!(items[1].contains("inLineage"));
        assert!(items[2].contains(TOKEN));
        assert!(c.line().contains("fails"), "{}", c.line());

        // An unread ledger, and a quote that does not decode.
        let c = check(
            &judge(true, json!({"ok": false, "why": "x"}), quote(TOKEN, false)),
            TOKEN,
            "",
        );
        let Outcome::Fail(items) = &c.outcome else {
            panic!("{c:?}")
        };
        assert!(items.iter().any(|i| i.contains("ledger.ok")), "{items:?}");
        assert!(
            items.iter().any(|i| i.contains("no usable quote")),
            "{items:?}"
        );

        // Not accepting.
        let mut a = judge(true, good_ledger(), quote(TOKEN, true));
        a["detail"]["judge"]["accepting"] = json!(false);
        assert!(matches!(check(&a, TOKEN, "").outcome, Outcome::Fail(_)));
    }

    #[test]
    fn one_on_the_earlier_contract_only_is_told_what_to_do() {
        let shown = judge(false, good_ledger(), json!([]));
        let c = check(&shown, TOKEN, NOT_DECLARED);
        assert!(c.undeclared);
        let Outcome::Fail(items) = &c.outcome else {
            panic!("{c:?}")
        };
        // One item: the causes, not what follows from it.
        assert_eq!(items.len(), 1, "{items:?}");
        for w in ["Galeed 0.1.5", "ERAVON - Escrow", TOKEN, "new version"] {
            assert!(items[0].contains(w), "{w}: {items:?}");
        }
        assert!(!items[0].contains("Engage"));

        let mut guild = json!({"ok": true, "address": J, "kind": "guild", "label": "G",
            "detail": {"guild": {"selectable": false, "quotes": []}}});
        let c = check(&guild, TOKEN, NOT_ENGAGED);
        assert!(c.undeclared && c.line().contains("Engage"), "{}", c.line());

        // Eravon's other words change nothing.
        guild["detail"]["guild"]["quotes"] = quote(TOKEN, true);
        let c = check(&guild, TOKEN, "noQuote");
        assert!(!c.undeclared && c.line().contains("selectable"));
        let table = listed(&json!({
            "candidates": [{"address": J, "kind": "judge", "label": "Ann"}],
            "rows": [{"address": "0x55", "pill": "x"}, {"address": J, "pill": NOT_DECLARED}],
        }));
        assert_eq!(table[0].pill, NOT_DECLARED);
    }

    #[test]
    fn an_absent_judge_fails_and_an_unreached_one_is_unread() {
        let absent = |name: &str| {
            json!({"ok": true, "address": J, "kind": "judge", "label": "Ann",
                   "detail": {"address": J, "label": "Ann", "codes": [],
                              "absent": {"class": "retired", "detail": "已停业", "name": name}}})
        };
        let c = check(&absent("E_CANDS_RETIRED"), TOKEN, "");
        let Outcome::Fail(items) = &c.outcome else {
            panic!("{c:?}")
        };
        assert!(items[0].contains("E_CANDS_RETIRED"), "{items:?}");
        // The Chinese detail is not copied.
        assert!(!items[0].contains('已'), "{items:?}");
        assert_eq!(
            check(&absent(UNREACHABLE), TOKEN, "").outcome,
            Outcome::Unread(UNREACHABLE.into())
        );
        // No document found: unread too, with its name as the reason.
        let c = check(&absent(NO_DOCUMENT), TOKEN, "");
        assert_eq!(c.outcome, Outcome::Unread(NO_DOCUMENT.into()));
        assert!(!c.passed());
        assert!(
            c.line().contains("not read now (E_CANDS_NO_DOCUMENT)"),
            "{}",
            c.line()
        );
        // The products could not be read: a said object, not a judge.
        let said = json!({"ok": true, "address": J, "kind": "judge", "label": "Ann",
                          "detail": {"detail": "x", "name": "E_STORE_LOCKED", "tone": "bad"}});
        assert_eq!(
            check(&said, TOKEN, "").outcome,
            Outcome::Unread("E_STORE_LOCKED".into())
        );
        assert!(matches!(
            check(&json!({"ok": true}), TOKEN, "").outcome,
            Outcome::Unread(_)
        ));
    }

    #[test]
    fn a_guild_has_no_ledger_to_check() {
        let g = json!({"ok": true, "address": "0x55", "kind": "guild", "label": "G",
                       "detail": {"guild": {"selectable": true, "needsResign": true,
                                            "resignItems": ["Monthly 100 GB"],
                                            "quotes": quote(TOKEN, true)}}});
        let c = check(&g, TOKEN, "");
        assert_eq!(c.outcome, Outcome::Pass, "{c:?}");
        assert!(c.not_checked.iter().any(|n| n == GUILD_LEDGER));
        assert_eq!(c.resign_items, ["Monthly 100 GB"]);
    }

    #[test]
    fn resign_items_are_kept_whatever_the_outcome() {
        let mut a = judge(true, good_ledger(), quote(TOKEN, true));
        a["detail"]["judge"]["needsResign"] = json!(true);
        a["detail"]["judge"]["resignItems"] = json!(["Monthly", "p1765700000"]);
        let c = check(&a, TOKEN, "");
        assert!(c.passed());
        assert_eq!(c.resign_items, ["Monthly", "p1765700000"]);
    }

    #[test]
    fn the_table_is_read_from_a_list_answer() {
        let l = json!({"ok": true, "count": 2, "candidates": [
            {"addedAt": 1, "address": J, "kind": "judge", "label": "Ann"},
            {"addedAt": 2, "address": "galeed:guild:1:0x55", "kind": "guild", "label": "G"},
            {"kind": "judge"}
        ], "rows": []});
        let t = listed(&l);
        assert_eq!(t.len(), 2);
        assert_eq!(t[1].kind, "guild");
        assert!(listed(&json!({"ok": true})).is_empty());
    }
}
