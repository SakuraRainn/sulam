//! The judge check, at start and once a day (docs/design/eravon.md, "Judge
//! check"; Finding G1 of the 2026-12-18 review).
//!
//! The server reads the candidate table (`seller-candidate-list`) and shows
//! each candidate (`seller-candidate-show`); `sulam_core::judges::check`
//! decides, the same check as the installer's step 8. A judge that fails
//! is a warning in `sulam-control queue`, so the operator replaces it
//! before the next offers are signed; no plan is taken down by this. A
//! judge whose document changed after a plan was signed (`resignItems`)
//! marks those plans: Eravon's command line cannot sign them again
//! (`seller-product-resign` needs a terms block; only the desktop app does
//! it on its own), so the fix is to retire the plan and add it again.

use std::sync::Mutex;

use serde_json::{Value, json};
use sulam_core::judges::{Checked, Outcome};

use crate::app::App;
use crate::config::Config;

/// How often the candidates are checked again.
pub const EVERY_SECS: i64 = 86_400;

pub const WARNING_FAILS: &str = "A judge or guild named in the shop's offers fails the judge check: buyers' disputes may not be ruled. Replace it before the next offers are signed (sulam.toml [[judges]], then sulam install --resume).";

/// Every one that fails is only missing on Eravon's current contract.
pub const WARNING_UNDECLARED: &str = "A judge or guild named in the shop's offers is not on Eravon's current contract yet, so buyers cannot choose it there. `failed` says what it must do in Galeed; nothing here needs to change once it has. To use another one: sulam.toml [[judges]], then sulam install --resume.";

pub const RESIGN_FIX: &str = "The judge published a new document after these plans were signed, so their offers name the old one. Retire each plan and add it again under a new id: `sulam plan retire <id>`, then `sulam plan add …`.";

#[derive(Default)]
struct State {
    checked_at: Option<i64>,
    results: Vec<Checked>,
    unread: Option<String>,
}

#[derive(Default)]
pub struct JudgeCheck(Mutex<State>);

impl JudgeCheck {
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

    /// Records a pass over the table. A candidate Eravon could not read
    /// keeps the pass due, so it is tried again next pass.
    pub fn record(&self, now: i64, r: Result<Vec<Checked>, String>) {
        self.with(|s| match r {
            Ok(results) => {
                let unread = results
                    .iter()
                    .any(|c| matches!(c.outcome, Outcome::Unread(_)));
                s.checked_at = (!unread).then_some(now).or(s.checked_at);
                s.unread = None;
                s.results = results;
            }
            Err(why) => s.unread = Some(why),
        });
    }

    /// Whether a candidate failed the last check.
    pub fn failing(&self) -> bool {
        self.with(|s| {
            s.results
                .iter()
                .any(|c| matches!(c.outcome, Outcome::Fail(_)))
        })
    }

    /// For `sulam-control queue`.
    pub fn status(&self, cfg: &Config) -> Value {
        self.with(|s| {
            let rows: Vec<Value> = s.results.iter().map(row).collect();
            let mut v = json!({"checked_at": s.checked_at, "judges": rows});
            if let Some(w) = &s.unread {
                v["unread"] = json!(w);
            }
            let failing: Vec<&Checked> = s
                .results
                .iter()
                .filter(|c| matches!(c.outcome, Outcome::Fail(_)))
                .collect();
            if !failing.is_empty() {
                v["warning"] = json!(if failing.iter().all(|c| c.undeclared) {
                    WARNING_UNDECLARED
                } else {
                    WARNING_FAILS
                });
            }
            let resign: Vec<Value> = s
                .results
                .iter()
                .filter(|c| !c.resign_items.is_empty())
                .map(|c| {
                    json!({
                        "label": c.label, "address": c.address,
                        "products": c.resign_items,
                        "plans": plans_of(cfg, &c.resign_items),
                        "fix": RESIGN_FIX,
                    })
                })
                .collect();
            if !resign.is_empty() {
                v["needs_resign"] = json!(resign);
            }
            v
        })
    }
}

fn row(c: &Checked) -> Value {
    let (result, failed, why) = match &c.outcome {
        Outcome::Pass => ("pass", Vec::new(), None),
        Outcome::Fail(items) => ("fail", items.clone(), None),
        Outcome::Unread(w) => ("unread", Vec::new(), Some(w.clone())),
    };
    let mut v = json!({
        "label": c.label, "address": c.address, "kind": c.kind,
        "result": result, "failed": failed, "not_checked": c.not_checked,
    });
    if let Some(w) = why {
        v["unread"] = json!(w);
    }
    v
}

/// The plan ids of the products Eravon names (`resignItems`: a product's
/// name, which the installer sets to the plan's title, else its local id).
/// A name no plan has is kept as it is.
pub fn plans_of(cfg: &Config, items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let ids: Vec<&str> = cfg
            .plans
            .iter()
            .filter(|p| p.title == *item || p.id == *item)
            .map(|p| p.id.as_str())
            .collect();
        if ids.is_empty() {
            out.push(item.clone());
        }
        for id in ids {
            if !out.iter().any(|o| o == id) {
                out.push(id.to_string());
            }
        }
    }
    out
}

/// Checks the candidates if a day has passed since the last full check (or
/// none was made); logs each one that fails.
pub async fn check_if_due(app: &App) {
    let now = app.now();
    if !app.judge_check.due(now) {
        return;
    }
    let r = check_all(app).await;
    match &r {
        Ok(list) => {
            for c in list.iter().filter(|c| !c.passed()) {
                crate::log::line(&format!("judge check: {}", c.line()));
            }
        }
        Err(e) => crate::log::line(&format!(
            "judge check: the candidate table did not read: {e}; tried again next pass"
        )),
    }
    app.judge_check.record(now, r);
}

async fn check_all(app: &App) -> Result<Vec<Checked>, String> {
    let Some(token) = app.cfg.token() else {
        return Err("no token in the config".into());
    };
    let table = app.eravon.candidate_list().await.map_err(|e| e.code())?;
    let mut out = Vec::new();
    for c in sulam_core::judges::listed(&table) {
        if app.stopping() {
            return Err(crate::eravon::STOPPING.into());
        }
        let checked = match app.eravon.candidate_show(&c.address).await {
            Ok(v) => sulam_core::judges::check(&v, token, &c.pill),
            Err(e) => Checked {
                address: c.address,
                kind: c.kind,
                label: c.label,
                outcome: Outcome::Unread(e.code()),
                not_checked: Vec::new(),
                resign_items: Vec::new(),
                undeclared: false,
            },
        };
        out.push(checked);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(outcome: Outcome, resign: &[&str]) -> Checked {
        Checked {
            address: "0x44".into(),
            kind: "judge".into(),
            label: "Ann".into(),
            outcome,
            not_checked: vec!["windows".into()],
            resign_items: resign.iter().map(|s| s.to_string()).collect(),
            undeclared: false,
        }
    }

    #[test]
    fn a_failing_judge_warns_and_unread_ones_are_tried_again() {
        let cfg = crate::config::tests::sample();
        let c = JudgeCheck::default();
        assert!(c.due(0));
        c.record(0, Err("eravon_timeout".into()));
        assert!(c.due(1));
        assert_eq!(c.status(&cfg)["unread"], "eravon_timeout");
        c.record(
            10,
            Ok(vec![checked(
                Outcome::Unread("E_CANDS_UNREACHABLE".into()),
                &[],
            )]),
        );
        assert!(c.due(11), "an unread candidate is read again next pass");
        c.record(
            12,
            Ok(vec![checked(
                Outcome::Unread(sulam_core::judges::NO_DOCUMENT.into()),
                &[],
            )]),
        );
        assert!(c.due(13), "no document found: read again next pass");
        assert!(!c.failing());
        let s = c.status(&cfg);
        assert_eq!(s["judges"][0]["result"], "unread");
        assert_eq!(s["judges"][0]["unread"], "E_CANDS_NO_DOCUMENT");
        c.record(
            20,
            Ok(vec![checked(Outcome::Fail(vec!["selectable".into()]), &[])]),
        );
        assert!(!c.due(21) && c.failing());
        let s = c.status(&cfg);
        assert_eq!(s["warning"], WARNING_FAILS);
        assert_eq!(s["judges"][0]["result"], "fail");
        assert_eq!(s["judges"][0]["failed"][0], "selectable");
        assert_eq!(s["judges"][0]["not_checked"][0], "windows");
        // One that is only not on the current contract need not go; beside
        // one that fails otherwise, the stronger warning stays.
        let waiting = Checked {
            undeclared: true,
            ..checked(Outcome::Fail(vec!["no quote".into()]), &[])
        };
        c.record(22, Ok(vec![waiting.clone()]));
        assert_eq!(c.status(&cfg)["warning"], WARNING_UNDECLARED);
        c.record(
            23,
            Ok(vec![waiting, checked(Outcome::Fail(vec!["x".into()]), &[])]),
        );
        assert_eq!(c.status(&cfg)["warning"], WARNING_FAILS);
        c.record(20 + EVERY_SECS, Ok(vec![checked(Outcome::Pass, &[])]));
        assert!(!c.failing());
        assert!(c.status(&cfg).get("warning").is_none());
        assert!(c.due(20 + 2 * EVERY_SECS));
    }

    #[test]
    fn resign_items_name_the_plans_and_the_fix() {
        let cfg = crate::config::tests::sample();
        let (title, id) = (cfg.plans[0].title.clone(), cfg.plans[0].id.clone());
        let c = JudgeCheck::default();
        c.record(0, Ok(vec![checked(Outcome::Pass, &[&title, "p17"])]));
        let s = c.status(&cfg);
        let r = &s["needs_resign"][0];
        assert_eq!(r["plans"], json!([id, "p17"]));
        assert_eq!(r["fix"], RESIGN_FIX);
        assert!(RESIGN_FIX.contains("sulam plan retire"));
        // A passing judge with none: no section.
        c.record(1, Ok(vec![checked(Outcome::Pass, &[])]));
        assert!(c.status(&cfg).get("needs_resign").is_none());
    }
}
