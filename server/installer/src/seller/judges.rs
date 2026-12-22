//! Step 8: judges (docs/design/installer.md, "Setup flow").
//!
//! Adds each judge (by address) or guild (by `galeed:guild:…` pointer) from
//! `[[judges]]` in sulam.toml to the seller's candidate table with
//! `seller-candidate-add --candidate --kind judge|guild --label`
//! (CLI-SCHEMA.md §5). With none in sulam.toml it asks for one judge's
//! address; there is no default judge.
//!
//! The candidate table is local: adding sends nothing, so this step asks no
//! yes or no. The candidates go into the plan's terms in step 9. Already
//! listed (`seller-candidate-list`, `candidates[].address`) is skipped, so
//! the step can run again.
//!
//! Then each one is checked through Eravon (`seller-candidate-show`,
//! `sulam_core::judges::check`; docs/design/eravon.md, "Judge check"): a
//! buyer can choose it, a judge's ledger reads and holds its key, and it has
//! a usable quote in the install's token. One that fails, or that Eravon
//! cannot read now, stops the step with what failed; it asks nothing, also
//! unattended. The check only reads, so the step runs again as it was.

use serde_json::Value;
use sulam_core::judges::{self, Outcome};

use crate::config::{Judge, check_address};
use crate::install::Ctx;

use super::{open, said};

pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    let judges = if ctx.config.judges.is_empty() {
        vec![ask(ctx)?]
    } else {
        ctx.config.judges.clone()
    };
    for j in &judges {
        j.candidate()?;
    }
    let s = open(ctx)?;
    // The table read and the adds as one sequence (Seat::hold); the checks
    // after it only read.
    let held = s.hold()?;
    let listed = s
        .call("seller-candidate-list", &[])
        .map_err(|e| said("seller-candidate-list", &e))?;
    let have: Vec<String> = listed
        .get("candidates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("address").and_then(Value::as_str))
        .map(str::to_ascii_lowercase)
        .collect();
    for j in &judges {
        let (cand, kind) = j.candidate()?;
        if have.contains(&cand.to_ascii_lowercase()) || have.contains(&j.cand_address()?) {
            sulam_core::outln!("  {kind} {cand} ({}) is already a candidate.", j.label);
            continue;
        }
        s.call(
            "seller-candidate-add",
            &[
                ("--candidate", cand),
                ("--kind", kind),
                ("--label", &j.label),
            ],
        )
        .map_err(|e| said("seller-candidate-add", &e))?;
        sulam_core::outln!("  added {kind} {cand} ({}).", j.label);
    }
    drop(held);
    check_all(ctx, &s, &judges)
}

/// The judge check of every configured candidate; an error names each one
/// that did not pass and what failed.
fn check_all(ctx: &Ctx, s: &super::Session, judges: &[Judge]) -> Result<(), String> {
    let token = super::token_address(ctx);
    let listed = s
        .call(judges::LIST, &[])
        .map_err(|e| said(judges::LIST, &e))?;
    let table = judges::listed(&listed);
    let mut bad = Vec::new();
    for j in judges {
        let (cand, _) = j.candidate()?;
        let short = j.cand_address()?;
        // The table keeps a guild by its pointer or its address.
        let row = table
            .iter()
            .find(|r| {
                r.address.eq_ignore_ascii_case(cand) || r.address.eq_ignore_ascii_case(&short)
            })
            .map(|r| r.address.clone())
            .unwrap_or_else(|| cand.to_string());
        let shown = s
            .call(judges::SHOW, &[("--candidate", &row)])
            .map_err(|e| said(judges::SHOW, &e))?;
        let c = judges::check(&shown, token);
        sulam_core::outln!("  judge check: {}", c.line());
        for n in &c.not_checked {
            sulam_core::outln!("    not checked: {n}");
        }
        match c.outcome {
            Outcome::Pass => {}
            Outcome::Fail(_) | Outcome::Unread(_) => bad.push(c.line()),
        }
    }
    if bad.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the judge check did not pass, so no plan names these candidates yet:\n  {}\n\
         Replace a judge that fails in [[judges]] of sulam.toml (and remove it with \
         `eravon seller-candidate-remove`), or wait for one Eravon could not read; then run \
         `sulam install --resume`.",
        bad.join("\n  ")
    ))
}

fn ask(ctx: &mut Ctx) -> Result<Judge, String> {
    if !ctx.term.interactive() {
        return Err(
            "no judge: add [[judges]] (address and label) to sulam.toml, or run \
             the installer at a terminal to be asked. There is no default judge."
                .into(),
        );
    }
    sulam_core::outln!("  Buyers' refund disputes go to a judge you name. There is no default.");
    let address = loop {
        let a = ctx
            .term
            .ask("Judge's address (0x…): ")
            .ok_or("no answer; no judge added")?;
        match check_address(&a) {
            Ok(()) => break a,
            Err(e) => sulam_core::outln!("  {e}"),
        }
    };
    let label = ctx
        .term
        .ask("A name for this judge [Judge]: ")
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| "Judge".into());
    Ok(Judge {
        address: Some(address),
        guild: None,
        label,
    })
}

#[cfg(test)]
mod tests {
    use super::super::testing::{World, runner};
    use super::*;
    use crate::term::Scripted;

    const J: &str = "0x4444444444444444444444444444444444444444";
    const G: &str = "galeed:guild:1:0x5555555555555555555555555555555555555555";

    fn run_with(w: &World, f: impl FnOnce(&mut Ctx)) -> Result<(), String> {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        f(&mut ctx);
        run(&mut ctx)
    }

    fn judge(address: Option<&str>, guild: Option<&str>, label: &str) -> Judge {
        Judge {
            address: address.map(Into::into),
            guild: guild.map(Into::into),
            label: label.into(),
        }
    }

    #[test]
    fn adds_the_configured_ones_not_yet_listed() {
        let w = World::new("judges", true);
        w.fake.answer(
            "seller-candidate-list",
            &format!(r#"{{"ok":true,"count":1,"candidates":[{{"address":"{J}","kind":"judge","label":"A"}}],"rows":[]}}"#),
            0,
        );
        w.fake.answer(
            "seller-candidate-add",
            r#"{"ok":true,"candidate":"x","count":2,"kind":"guild"}"#,
            0,
        );
        w.fake
            .answer("seller-candidate-show", &shown(true, usdc()), 0);
        run_with(&w, |ctx| {
            ctx.config.judges = vec![judge(Some(J), None, "A"), judge(None, Some(G), "Guild B")];
        })
        .unwrap();
        let calls = w.fake.calls();
        // list, add, then the check: list and one show each.
        assert_eq!(calls.len(), 5, "{calls:?}");
        assert!(calls[1].contains(&format!("--candidate {G} --kind guild --label Guild B")));
        assert!(calls[3].starts_with("seller-candidate-show") && calls[3].contains(J));
        assert!(calls[4].contains(&format!("--candidate {G}")), "{calls:?}");
    }

    /// A `seller-candidate-show` answer for a judge, as Eravon v0.1.5
    /// gives it (sulam_core::judges).
    fn shown(selectable: bool, token: &str) -> String {
        format!(
            r#"{{"ok":true,"address":"{J}","kind":"judge","label":"A","detail":{{"judge":{{"accepting":true,"selectable":{selectable},"needsResign":false,"resignItems":[],"quotes":[{{"token":"{token}","usable":true,"cells":{{}}}}],"ledger":{{"ok":true,"inLineage":true,"amanahFound":true,"unadded":[]}}}}}}}}"#
        )
    }

    fn usdc() -> &'static str {
        sulam_core::Token::Usdc.address(sulam_core::Network::Sepolia)
    }

    #[test]
    fn a_judge_that_fails_the_check_stops_the_step_with_what_failed() {
        let w = World::new("judges-fail", true);
        w.fake.answer(
            "seller-candidate-list",
            &format!(r#"{{"ok":true,"count":1,"candidates":[{{"address":"{J}","kind":"judge","label":"A"}}],"rows":[]}}"#),
            0,
        );
        w.fake
            .answer("seller-candidate-show", &shown(false, usdc()), 0);
        let e = run_with(&w, |ctx| {
            ctx.config.judges = vec![judge(Some(J), None, "A")];
            // Unattended too: it stops, it asks nothing.
            ctx.term = Box::new(Scripted::new(&[]));
        })
        .unwrap_err();
        assert!(e.contains("judge check did not pass"), "{e}");
        assert!(e.contains("selectable"), "{e}");
        assert!(e.contains(J), "{e}");

        // A quote in another token fails too.
        let w = World::new("judges-token", true);
        w.fake.answer(
            "seller-candidate-list",
            &format!(r#"{{"ok":true,"count":1,"candidates":[{{"address":"{J}","kind":"judge","label":"A"}}],"rows":[]}}"#),
            0,
        );
        w.fake.answer(
            "seller-candidate-show",
            &shown(true, "0x00000000000000000000000000000000000000aa"),
            0,
        );
        let e = run_with(&w, |ctx| {
            ctx.config.judges = vec![judge(Some(J), None, "A")]
        })
        .unwrap_err();
        assert!(e.contains("no usable quote"), "{e}");

        // No judge document found: unread, not failed, but the step still
        // stops, naming the code.
        let w = World::new("judges-no-doc", true);
        w.fake.answer(
            "seller-candidate-list",
            &format!(r#"{{"ok":true,"count":1,"candidates":[{{"address":"{J}","kind":"judge","label":"A"}}],"rows":[]}}"#),
            0,
        );
        w.fake.answer(
            "seller-candidate-show",
            &format!(r#"{{"ok":true,"address":"{J}","kind":"judge","label":"A","detail":{{"address":"{J}","label":"A","codes":[],"absent":{{"class":"unreachable","detail":"x","name":"E_CANDS_NO_DOCUMENT"}}}}}}"#),
            0,
        );
        let e = run_with(&w, |ctx| {
            ctx.config.judges = vec![judge(Some(J), None, "A")]
        })
        .unwrap_err();
        assert!(e.contains("not read now (E_CANDS_NO_DOCUMENT)"), "{e}");
        assert!(!e.contains("fails:"), "{e}");
    }

    #[test]
    fn a_judge_that_passes_lets_the_step_end_and_it_runs_again_the_same() {
        let w = World::new("judges-pass", true);
        w.fake.answer(
            "seller-candidate-list",
            &format!(r#"{{"ok":true,"count":1,"candidates":[{{"address":"{J}","kind":"judge","label":"A"}}],"rows":[]}}"#),
            0,
        );
        w.fake
            .answer("seller-candidate-show", &shown(true, usdc()), 0);
        for _ in 0..2 {
            run_with(&w, |ctx| {
                ctx.config.judges = vec![judge(Some(J), None, "A")]
            })
            .unwrap();
        }
        let calls = w.fake.calls();
        assert!(
            !calls.iter().any(|c| c.starts_with("seller-candidate-add")),
            "{calls:?}"
        );
        assert_eq!(
            calls
                .iter()
                .filter(|c| c.starts_with("seller-candidate-show"))
                .count(),
            2
        );
    }

    #[test]
    fn asks_for_a_judge_with_no_default() {
        let w = World::new("judges-ask", true);
        w.fake.answer(
            "seller-candidate-list",
            r#"{"ok":true,"count":0,"candidates":[],"rows":[]}"#,
            0,
        );
        w.fake.answer("seller-candidate-add", r#"{"ok":true}"#, 0);
        w.fake
            .answer("seller-candidate-show", &shown(true, usdc()), 0);
        run_with(&w, |ctx| {
            ctx.term = Box::new(Scripted::new(&["", J, "Ann"]))
        })
        .unwrap();
        assert!(w.fake.calls()[1].contains(&format!("--candidate {J} --kind judge --label Ann")));

        let w = World::new("judges-none", true);
        let e = run_with(&w, |_| {}).unwrap_err();
        assert!(e.contains("no default judge"), "{e}");
        assert!(w.fake.calls().is_empty());
    }
}
