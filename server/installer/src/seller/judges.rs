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
//!
//! When the step ends it records the list it applied
//! (`Seller::judges`). Every later run compares `[[judges]]` with that
//! record ([`recheck`], docs/design/installer.md#a-changed-judges-list):
//! a new one is added and checked, one taken out is removed
//! (`seller-candidate-remove`, v0.1.5 CLI-SCHEMA.md:1311), unless the
//! signed offers of a plan on sale name it. Eravon resolves an offer's
//! candidates against the table whenever it signs offers again, and drops
//! one no longer there (v0.1.5 crates/eravon-goods/src/resolve.rs:171,
//! `E_GOODS_NOT_IN_TABLE`), so such a removal is refused.

use serde_json::Value;
use sulam_core::judges::{self, Listed, Outcome};

use crate::config::{Judge, check_address};
use crate::install::Ctx;
use crate::state::{JudgeRecord, Step};

use super::{Session, open, said};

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
    check_all(ctx, &s, &judges)?;
    // What this step applied, so a later run sees a change.
    ctx.state.seller.judges = Some(records(&judges)?);
    Ok(())
}

/// The judge check of every configured candidate; an error names each one
/// that did not pass and what failed.
fn check_all(ctx: &Ctx, s: &Session, judges: &[Judge]) -> Result<(), String> {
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
        let (row, pill) = table
            .iter()
            .find(|r| {
                r.address.eq_ignore_ascii_case(cand) || r.address.eq_ignore_ascii_case(&short)
            })
            .map(|r| (r.address.clone(), r.pill.clone()))
            .unwrap_or_else(|| (cand.to_string(), String::new()));
        let shown = s
            .call(judges::SHOW, &[("--candidate", &row)])
            .map_err(|e| said(judges::SHOW, &e))?;
        let c = judges::check(&shown, token, &pill);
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
         `eravon seller-candidate-remove`), or wait for one Eravon could not read or that is not yet on Eravon's \
         current contract; then run `sulam install --resume`.",
        bad.join("\n  ")
    ))
}

/// How many candidates of the table are ready to be signed into offers, and
/// one line for each that is not. Only reads.
pub(super) fn readiness(ctx: &Ctx, s: &Session) -> Result<(usize, Vec<String>), String> {
    let listed = s
        .call(judges::LIST, &[])
        .map_err(|e| said(judges::LIST, &e))?;
    let (mut ready, mut lines) = (0, Vec::new());
    for j in judges::listed(&listed) {
        let shown = s
            .call(judges::SHOW, &[("--candidate", &j.address)])
            .map_err(|e| said(judges::SHOW, &e))?;
        let c = judges::check(&shown, super::token_address(ctx), &j.pill);
        if c.passed() {
            ready += 1;
        } else {
            lines.push(c.line());
        }
    }
    Ok((ready, lines))
}

/// Said once when a changed list was applied.
pub const KEEP: &str = "Plans already on sale keep the judges they were signed with. A new \
     judge reaches buyers only in plans added after this change (`sulam plan add`).";

/// The refusal of an unattended run whose sulam.toml lists no judge once
/// step 8 is done (also `crate::unattended::missing`).
pub const EMPTY: &str = "[[judges]] (step 8 is done, and a shop keeps at least one judge or \
     guild: list the ones to keep)";

/// The address that stands for a candidate in a product's `cands`: the
/// table's address, or the one at the end of a guild's pointer; lowercase.
fn key(a: &str) -> String {
    a.rsplit(':').next().unwrap_or(a).to_ascii_lowercase()
}

/// `judges` as recorded: lowercase, one per address, sorted by address.
pub fn records(judges: &[Judge]) -> Result<Vec<JudgeRecord>, String> {
    let mut out: Vec<JudgeRecord> = Vec::new();
    for j in judges {
        let (cand, kind) = j.candidate()?;
        let address = j.cand_address()?;
        if out.iter().any(|r| r.address == address) {
            continue;
        }
        out.push(JudgeRecord {
            address,
            candidate: cand.to_ascii_lowercase(),
            kind: kind.into(),
            label: j.label.clone(),
        });
    }
    out.sort_by(|a, b| a.address.cmp(&b.address));
    Ok(out)
}

/// The candidate table as a record, for an install that has none.
fn from_table(table: &[Listed]) -> Vec<JudgeRecord> {
    let mut out: Vec<JudgeRecord> = Vec::new();
    for t in table {
        let address = key(&t.address);
        if out.iter().any(|r| r.address == address) {
            continue;
        }
        out.push(JudgeRecord {
            address,
            candidate: t.address.to_ascii_lowercase(),
            kind: t.kind.clone(),
            label: t.label.clone(),
        });
    }
    out.sort_by(|a, b| a.address.cmp(&b.address));
    out
}

fn named(r: &JudgeRecord) -> String {
    format!("{} {} ({})", r.kind, r.candidate, r.label)
}

/// Whether two lists hold the same candidates. A label alone changes
/// nothing in the table's use.
fn same(a: &[JudgeRecord], b: &[JudgeRecord]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.address == y.address)
}

/// `eravon <verb>` in [`recheck`]. Tests see whether the writer lock was
/// held when each one started.
fn call(s: &Session, verb: &str, args: &[(&str, &str)]) -> Result<Value, crate::eravon::Fail> {
    #[cfg(test)]
    tests::HELD_AT.with(|h| {
        h.borrow_mut()
            .push((verb.to_string(), crate::eravon::writer_held()))
    });
    s.call(verb, args)
}

/// A changed `[[judges]]` list, on a run after step 8 is done
/// (docs/design/installer.md#a-changed-judges-list). Unchanged: nothing
/// runs. Else, under the data root's writer lock and asking nothing: each
/// new one is added and every listed one checked; one taken out is
/// removed, unless a plan on sale names it in its signed offers, which
/// refuses the whole change. A new one that fails the check, or that
/// Eravon cannot read, is taken off the table again and stops the run, the
/// record kept, so nothing is half-done and the next run goes on. Then the
/// new list is recorded.
pub fn recheck(ctx: &mut Ctx) -> Result<(), String> {
    if ctx.config.judges.is_empty() {
        if ctx.state.unattended {
            return Err(format!("sulam.toml lacks {EMPTY}"));
        }
        // Step 8 asked for the judge at the prompt.
        sulam_core::outln!(
            "{}: sulam.toml lists no [[judges]]; the candidate table stays as it is.",
            Step::Judges
        );
        return Ok(());
    }
    let want = records(&ctx.config.judges)?;
    if ctx
        .state
        .seller
        .judges
        .as_ref()
        .is_some_and(|was| same(was, &want))
    {
        return Ok(());
    }
    if ctx.runner.is_dry() {
        sulam_core::outln!("  judges: not compared with Eravon's table in a dry run.");
        return Ok(());
    }
    let s = open(ctx)?;
    // The whole sequence, list to check and removals, holds the lock; it
    // asks nothing.
    let held = s.hold()?;
    let table = judges::listed(&call(&s, judges::LIST, &[]).map_err(|e| said(judges::LIST, &e))?);
    let was = match ctx.state.seller.judges.clone() {
        Some(w) => w,
        None => {
            // An install from before the record: the table stands for what
            // was applied.
            let w = from_table(&table);
            sulam_core::outln!(
                "{}: the judges applied were not recorded; recorded the candidate table as \
                 Eravon lists it: {}.",
                Step::Judges,
                w.iter().map(named).collect::<Vec<_>>().join(", ")
            );
            ctx.state.seller.judges = Some(w.clone());
            ctx.save()?;
            w
        }
    };
    let added: Vec<JudgeRecord> = want
        .iter()
        .filter(|w| !was.iter().any(|r| r.address == w.address))
        .cloned()
        .collect();
    let removed: Vec<JudgeRecord> = was
        .iter()
        .filter(|r| !want.iter().any(|w| w.address == r.address))
        .cloned()
        .collect();
    if added.is_empty() && removed.is_empty() {
        return Ok(());
    }
    sulam_core::outln!(
        "{}: [[judges]] in sulam.toml changed since they were applied:",
        Step::Judges
    );
    for a in &added {
        sulam_core::outln!("  to add: {}", named(a));
    }
    for r in &removed {
        sulam_core::outln!("  to remove: {}", named(r));
    }
    if !removed.is_empty() {
        kept_by_plans(ctx, &s, &removed)?;
    }

    // The adds; `new_here` is what this run put on the table.
    let mut new_here: Vec<JudgeRecord> = Vec::new();
    for a in &added {
        if table.iter().any(|t| key(&t.address) == a.address) {
            sulam_core::outln!("  {} is already a candidate.", named(a));
            continue;
        }
        match call(
            &s,
            "seller-candidate-add",
            &[
                ("--candidate", &a.candidate),
                ("--kind", &a.kind),
                ("--label", &a.label),
            ],
        ) {
            Ok(_) => {}
            Err(e) if e.name() == "E_V_EXISTS" => {
                sulam_core::outln!("  {} is already a candidate.", named(a));
                continue;
            }
            Err(e) => return Err(undo(&s, &new_here, said("seller-candidate-add", &e))),
        }
        sulam_core::outln!("  added {}.", named(a));
        new_here.push(a.clone());
    }

    // The check of every listed one; only a new one stops the run.
    let token = super::token_address(ctx);
    let table = match call(&s, judges::LIST, &[]) {
        Ok(v) => judges::listed(&v),
        Err(e) => return Err(undo(&s, &new_here, said(judges::LIST, &e))),
    };
    let mut bad = Vec::new();
    for w in &want {
        let new = added.iter().any(|a| a.address == w.address);
        let (row, pill) = table
            .iter()
            .find(|t| key(&t.address) == w.address)
            .map(|t| (t.address.clone(), t.pill.clone()))
            .unwrap_or_else(|| (w.candidate.clone(), String::new()));
        let line = match call(&s, judges::SHOW, &[("--candidate", &row)]) {
            Ok(shown) => {
                let c = judges::check(&shown, token, &pill);
                sulam_core::outln!("  judge check: {}", c.line());
                for n in &c.not_checked {
                    sulam_core::outln!("    not checked: {n}");
                }
                (!c.passed()).then(|| c.line())
            }
            Err(e) => {
                let l = format!("{}: not read: {}", named(w), said(judges::SHOW, &e));
                sulam_core::outln!("  judge check: {l}");
                Some(l)
            }
        };
        match line {
            Some(l) if new => bad.push(l),
            Some(_) => sulam_core::outln!(
                "    it was a candidate before this change: kept (the control server checks \
                 it again daily)."
            ),
            None => {}
        }
    }
    if !bad.is_empty() {
        let e = format!(
            "the judge check did not pass for a new candidate, so it was taken off the \
             candidate table again and nothing else changed:\n  {}\nReplace it in \
             [[judges]] of sulam.toml, or wait for one Eravon could not read or that is not yet on \
             Eravon's current contract; then run `sulam install --resume`.",
            bad.join("\n  ")
        );
        return Err(undo(&s, &new_here, e));
    }

    for r in &removed {
        let Some(row) = table.iter().find(|t| key(&t.address) == r.address) else {
            sulam_core::outln!("  {} is no longer a candidate.", named(r));
            continue;
        };
        match call(
            &s,
            "seller-candidate-remove",
            &[("--candidate", &row.address)],
        ) {
            Ok(_) => sulam_core::outln!("  removed {}.", named(r)),
            Err(e) if e.name() == "E_V_MISSING" => {
                sulam_core::outln!("  {} is no longer a candidate.", named(r))
            }
            Err(e) => return Err(said("seller-candidate-remove", &e)),
        }
    }
    drop(held);
    sulam_core::outln!("  {KEEP}");
    ctx.state.seller.judges = Some(want);
    ctx.save()
}

/// Refuses the change when a plan on sale (published, not revoked) names
/// one of `removed` in its signed offers: the product's `cands` as Eravon
/// stored the draft it published (`seller-product-live --id`, v0.1.5
/// CLI-SCHEMA.md:1304; crates/eravon-goods/src/goods/view.rs:335
/// `live_bytes` reads the published draft, not an edit). A plan whose
/// offers cannot be read refuses it too: nothing is changed then.
fn kept_by_plans(ctx: &Ctx, s: &Session, removed: &[JudgeRecord]) -> Result<(), String> {
    let mut names: Vec<(String, Vec<String>)> = Vec::new();
    for p in ctx.state.seller.plans.iter().filter(|p| !p.revoked) {
        let unread = |why: String| {
            format!(
                "cannot tell which judges the signed offers of plan {} (on sale) name, so \
                 nothing was added or removed: {why}. Run `sulam install --resume` again.",
                p.id
            )
        };
        let live = call(s, "seller-product-live", &[("--id", &p.product)])
            .map_err(|e| unread(said("seller-product-live", &e)))?;
        let cands: Vec<String> = live
            .get("cands")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                unread(format!(
                    "seller-product-live answered no cands for product {}",
                    p.product
                ))
            })?
            .iter()
            .filter_map(Value::as_str)
            .map(key)
            .collect();
        for r in removed {
            if cands.contains(&r.address) {
                match names.iter_mut().find(|(n, _)| *n == named(r)) {
                    Some((_, plans)) => plans.push(p.id.clone()),
                    None => names.push((named(r), vec![p.id.clone()])),
                }
            }
        }
    }
    if names.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = names
        .iter()
        .map(|(n, plans)| format!("{n}: named by plan {}", plans.join(", ")))
        .collect();
    Err(format!(
        "the signed offers of plans on sale name these, so they are not removed, and \
         nothing was changed:\n  {}\nPlans already on sale keep the judges they were signed \
         with. To remove one, first retire each plan that names it (`sulam plan retire \
         <id>`), run `sulam install --resume` again, then add the plan again under a new id \
         (`sulam plan add …`). Or keep it in [[judges]] of sulam.toml.",
        lines.join("\n  ")
    ))
}

/// Takes the candidates this run added off the table again; answers `e`,
/// with what could not be taken off.
fn undo(s: &Session, added: &[JudgeRecord], e: String) -> String {
    let mut left = Vec::new();
    for a in added {
        match call(
            s,
            "seller-candidate-remove",
            &[("--candidate", &a.candidate)],
        ) {
            Ok(_) => sulam_core::outln!("  took {} off the candidate table again.", named(a)),
            Err(f) if f.name() == "E_V_MISSING" => {}
            Err(f) => left.push(format!(
                "{} is still a candidate ({}); remove it with `eravon seller-candidate-remove`",
                named(a),
                said("seller-candidate-remove", &f)
            )),
        }
    }
    if left.is_empty() {
        e
    } else {
        format!("{e}\n{}", left.join("\n"))
    }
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
    const K: &str = "0x6666666666666666666666666666666666666666";

    thread_local! {
        /// Each `eravon` run of [`recheck`]: its verb, and whether the
        /// writer lock was held when it started.
        pub static HELD_AT: std::cell::RefCell<Vec<(String, bool)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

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

        // One Eravon lists as not on its current contract: what it must
        // do, and that waiting is enough.
        let w = World::new("judges-undeclared", true);
        w.fake.answer(
            "seller-candidate-list",
            &format!(r#"{{"ok":true,"count":1,"candidates":[{{"address":"{J}","kind":"judge","label":"A"}}],"rows":[{{"address":"{J}","pill":"notDeclared"}}]}}"#),
            0,
        );
        w.fake
            .answer("seller-candidate-show", &shown(false, usdc()), 0);
        let e = run_with(&w, |ctx| {
            ctx.config.judges = vec![judge(Some(J), None, "A")]
        })
        .unwrap_err();
        assert!(e.contains("Galeed 0.1.5"), "{e}");
        assert!(e.contains("wait for one"), "{e}");
        assert!(!e.contains("selectable"), "{e}");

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

    // ---- A changed [[judges]] list on a later run (recheck). ----

    fn rec(address: &str, label: &str) -> JudgeRecord {
        records(&[judge(Some(address), None, label)])
            .unwrap()
            .remove(0)
    }

    fn table(addresses: &[&str]) -> String {
        let rows: Vec<String> = addresses
            .iter()
            .map(|a| format!(r#"{{"address":"{a}","kind":"judge","label":"x"}}"#))
            .collect();
        format!(
            r#"{{"ok":true,"count":{},"candidates":[{}],"rows":[]}}"#,
            rows.len(),
            rows.join(",")
        )
    }

    fn on_sale(id: &str, revoked: bool) -> crate::state::PublishedPlan {
        crate::state::PublishedPlan {
            id: id.into(),
            product: format!("prod-{id}"),
            link: "eravon://open?e=x".into(),
            terms_hash: "0x01".into(),
            settings: crate::state::PlanSettings::of(&crate::config::Plan::example()),
            from_file: false,
            open_window_secs: Some(172_800),
            expiry: None,
            revoked,
            contract: None,
            key: None,
            earlier: vec![],
        }
    }

    /// A finished install whose step 8 recorded `was`, run again with
    /// `now` in sulam.toml; answers what recheck answered, the state after
    /// it, and what the terminal was asked.
    fn again(
        w: &World,
        was: Option<Vec<JudgeRecord>>,
        now: Vec<Judge>,
        f: impl FnOnce(&mut Ctx),
    ) -> (Result<(), String>, crate::state::State, Vec<String>) {
        let root = w.t.root();
        let mut r = runner();
        let mut state = w.state(true);
        state.mark_done(Step::Judges);
        state.seller.judges = was;
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config.judges = now;
        let term = Scripted::new(&["y", "y"]);
        let seen = term.seen.clone();
        ctx.term = Box::new(term);
        f(&mut ctx);
        HELD_AT.with(|h| h.borrow_mut().clear());
        let res = recheck(&mut ctx);
        assert!(!crate::eravon::writer_held());
        let asked = seen.borrow().asked.clone();
        (res, ctx.state.clone(), asked)
    }

    fn verbs(w: &World) -> Vec<String> {
        w.fake
            .calls()
            .iter()
            .map(|c| c.split(' ').next().unwrap().to_string())
            .collect()
    }

    #[test]
    fn an_unchanged_list_runs_nothing() {
        let w = World::new("judges-again-same", true);
        // Another label alone is no change.
        let (res, st, _) = again(
            &w,
            Some(vec![rec(J, "A")]),
            vec![judge(Some(J), None, "B")],
            |_| {},
        );
        res.unwrap();
        assert!(w.fake.calls().is_empty(), "{:?}", w.fake.calls());
        assert_eq!(st.seller.judges, Some(vec![rec(J, "A")]));
    }

    #[test]
    fn a_new_judge_is_added_checked_and_recorded_under_the_lock() {
        let w = World::new("judges-again-add", true);
        w.fake.answer("seller-candidate-list.1", &table(&[J]), 0);
        w.fake.answer("seller-candidate-list.2", &table(&[J, K]), 0);
        w.fake.answer(
            "seller-candidate-add",
            r#"{"ok":true,"count":2,"kind":"judge"}"#,
            0,
        );
        w.fake
            .answer("seller-candidate-show", &shown(true, usdc()), 0);
        let (res, st, asked) = again(
            &w,
            Some(vec![rec(J, "A")]),
            vec![judge(Some(J), None, "A"), judge(Some(K), None, "B")],
            |_| {},
        );
        res.unwrap();
        assert_eq!(
            verbs(&w),
            [
                "seller-candidate-list",
                "seller-candidate-add",
                "seller-candidate-list",
                "seller-candidate-show",
                "seller-candidate-show"
            ]
        );
        assert!(w.fake.calls()[1].contains(&format!("--candidate {K} --kind judge --label B")));
        assert_eq!(st.seller.judges, Some(vec![rec(J, "A"), rec(K, "B")]));
        // The whole sequence held the writer lock, and nothing was asked.
        let held = HELD_AT.with(|h| h.borrow().clone());
        assert_eq!(held.len(), 5, "{held:?}");
        assert!(held.iter().all(|(_, h)| *h), "{held:?}");
        assert!(asked.is_empty(), "{asked:?}");
        // It is saved: the next run finds no change.
        let saved = crate::state::State::load(&w.t.root().path(crate::paths::STATE))
            .unwrap()
            .unwrap();
        assert_eq!(saved.seller.judges, st.seller.judges);
    }

    #[test]
    fn one_taken_out_and_in_no_plan_on_sale_is_removed() {
        let w = World::new("judges-again-remove", true);
        w.fake.answer("seller-candidate-list", &table(&[J, K]), 0);
        w.fake.answer(
            "seller-product-live",
            &format!(r#"{{"ok":true,"cands":["{J}"]}}"#),
            0,
        );
        w.fake.answer(
            "seller-candidate-remove",
            &format!(r#"{{"ok":true,"count":1,"removed":"{K}"}}"#),
            0,
        );
        w.fake
            .answer("seller-candidate-show", &shown(true, usdc()), 0);
        let (res, st, _) = again(
            &w,
            Some(vec![rec(J, "A"), rec(K, "B")]),
            vec![judge(Some(J), None, "A")],
            |ctx| {
                // p100 is on sale and names only J; p1 is revoked and is
                // not read.
                ctx.state.seller.plans = vec![on_sale("p100", false), on_sale("p1", true)];
            },
        );
        res.unwrap();
        let calls = w.fake.calls();
        assert_eq!(
            verbs(&w),
            [
                "seller-candidate-list",
                "seller-product-live",
                "seller-candidate-list",
                "seller-candidate-show",
                "seller-candidate-remove"
            ]
        );
        assert!(calls[1].contains("--id prod-p100"), "{calls:?}");
        assert!(calls[4].contains(&format!("--candidate {K}")), "{calls:?}");
        assert_eq!(st.seller.judges, Some(vec![rec(J, "A")]));
    }

    #[test]
    fn one_a_plan_on_sale_names_is_not_removed_and_nothing_changes() {
        let w = World::new("judges-again-named", true);
        w.fake.answer("seller-candidate-list", &table(&[J, K]), 0);
        w.fake.answer(
            "seller-product-live",
            &format!(r#"{{"ok":true,"cands":["{J}","{K}"]}}"#),
            0,
        );
        let was = Some(vec![rec(J, "A"), rec(K, "B")]);
        // K out and G in: refused as a whole, G not added either.
        let (res, st, _) = again(
            &w,
            was.clone(),
            vec![judge(Some(J), None, "A"), judge(None, Some(G), "Guild")],
            |ctx| ctx.state.seller.plans = vec![on_sale("p100", false)],
        );
        let e = res.unwrap_err();
        assert!(
            e.contains(&format!("judge {K} (B): named by plan p100")),
            "{e}"
        );
        assert!(e.contains("nothing was changed"), "{e}");
        assert!(e.contains("sulam plan retire <id>"), "{e}");
        assert!(e.contains("sulam plan add"), "{e}");
        assert_eq!(verbs(&w), ["seller-candidate-list", "seller-product-live"]);
        assert_eq!(st.seller.judges, was);

        // A plan whose offers cannot be read refuses it too.
        let w = World::new("judges-again-unread", true);
        w.fake.answer("seller-candidate-list", &table(&[J, K]), 0);
        w.fake.answer(
            "seller-product-live",
            r#"{"ok":false,"reason":"E_V_DOWN","detail":"x"}"#,
            4,
        );
        let (res, _, _) = again(&w, was, vec![judge(Some(J), None, "A")], |ctx| {
            ctx.state.seller.plans = vec![on_sale("p100", false)]
        });
        let e = res.unwrap_err();
        assert!(e.contains("cannot tell which judges"), "{e}");
        assert!(e.contains("plan p100"), "{e}");
        assert!(
            !verbs(&w).iter().any(|v| v.contains("remove")),
            "{:?}",
            verbs(&w)
        );
    }

    #[test]
    fn a_new_one_that_fails_is_taken_off_again_and_a_rerun_goes_on() {
        let w = World::new("judges-again-fail", true);
        w.fake.answer("seller-candidate-list.1", &table(&[J]), 0);
        w.fake.answer("seller-candidate-list.2", &table(&[J, K]), 0);
        w.fake.answer("seller-candidate-add", r#"{"ok":true}"#, 0);
        w.fake
            .answer("seller-candidate-remove", r#"{"ok":true}"#, 0);
        // J (sorted first) passes; the new K is not selectable.
        w.fake
            .answer("seller-candidate-show.1", &shown(true, usdc()), 0);
        w.fake
            .answer("seller-candidate-show.2", &shown(false, usdc()), 0);
        let was = Some(vec![rec(J, "A")]);
        let now = vec![judge(Some(J), None, "A"), judge(Some(K), None, "B")];
        let (res, st, _) = again(&w, was.clone(), now.clone(), |_| {});
        let e = res.unwrap_err();
        assert!(
            e.contains("judge check did not pass for a new candidate"),
            "{e}"
        );
        assert!(e.contains("selectable"), "{e}");
        assert_eq!(
            verbs(&w),
            [
                "seller-candidate-list",
                "seller-candidate-add",
                "seller-candidate-list",
                "seller-candidate-show",
                "seller-candidate-show",
                "seller-candidate-remove"
            ]
        );
        assert!(w.fake.calls()[5].contains(&format!("--candidate {K}")));
        assert_eq!(st.seller.judges, was, "the record is kept");

        // The judge fixed: the rerun adds it again, checks and records.
        w.fake.answer("seller-candidate-list", &table(&[J, K]), 0);
        w.fake.answer("seller-candidate-list.3", &table(&[J]), 0);
        w.fake
            .answer("seller-candidate-show", &shown(true, usdc()), 0);
        let (res, st, _) = again(&w, was, now, |_| {});
        res.unwrap();
        assert_eq!(
            verbs(&w)
                .iter()
                .filter(|v| *v == "seller-candidate-add")
                .count(),
            2
        );
        assert_eq!(st.seller.judges, Some(vec![rec(J, "A"), rec(K, "B")]));

        // An old one that fails is said and kept; it does not stop the run.
        let w = World::new("judges-again-old-fails", true);
        w.fake.answer("seller-candidate-list.1", &table(&[J]), 0);
        w.fake.answer("seller-candidate-list", &table(&[J, K]), 0);
        w.fake.answer("seller-candidate-add", r#"{"ok":true}"#, 0);
        w.fake
            .answer("seller-candidate-show.1", &shown(false, usdc()), 0);
        w.fake
            .answer("seller-candidate-show.2", &shown(true, usdc()), 0);
        let (res, _, _) = again(
            &w,
            Some(vec![rec(J, "A")]),
            vec![judge(Some(J), None, "A"), judge(Some(K), None, "B")],
            |_| {},
        );
        res.unwrap();
    }

    #[test]
    fn a_state_without_the_record_records_the_table_first() {
        // The table is the file's list: recorded, nothing changed.
        let w = World::new("judges-again-old", true);
        w.fake.answer("seller-candidate-list", &table(&[J]), 0);
        let (res, st, _) = again(&w, None, vec![judge(Some(J), None, "A")], |_| {});
        res.unwrap();
        assert_eq!(verbs(&w), ["seller-candidate-list"]);
        assert_eq!(st.seller.judges, Some(vec![rec(J, "x")]));

        // The file names one more: it is added against that record.
        let w = World::new("judges-again-old-add", true);
        w.fake.answer("seller-candidate-list.1", &table(&[J]), 0);
        w.fake.answer("seller-candidate-list.2", &table(&[J, K]), 0);
        w.fake.answer("seller-candidate-add", r#"{"ok":true}"#, 0);
        w.fake
            .answer("seller-candidate-show", &shown(true, usdc()), 0);
        let (res, st, _) = again(
            &w,
            None,
            vec![judge(Some(J), None, "A"), judge(Some(K), None, "B")],
            |_| {},
        );
        res.unwrap();
        assert_eq!(verbs(&w)[1], "seller-candidate-add");
        assert_eq!(st.seller.judges, Some(vec![rec(J, "A"), rec(K, "B")]));
    }

    #[test]
    fn unattended_it_is_the_same_and_an_empty_list_is_refused() {
        let w = World::new("judges-again-unattended", true);
        w.fake.answer("seller-candidate-list.1", &table(&[J]), 0);
        w.fake.answer("seller-candidate-list.2", &table(&[J, K]), 0);
        w.fake.answer("seller-candidate-add", r#"{"ok":true}"#, 0);
        w.fake
            .answer("seller-candidate-show", &shown(true, usdc()), 0);
        let (res, st, _) = again(
            &w,
            Some(vec![rec(J, "A")]),
            vec![judge(Some(J), None, "A"), judge(Some(K), None, "B")],
            |ctx| {
                ctx.state.unattended = true;
                ctx.term = Box::new(crate::unattended::Silent);
            },
        );
        res.unwrap();
        assert_eq!(st.seller.judges, Some(vec![rec(J, "A"), rec(K, "B")]));

        let w = World::new("judges-again-empty", true);
        let (res, _, _) = again(&w, Some(vec![rec(J, "A")]), vec![], |ctx| {
            ctx.state.unattended = true;
            ctx.term = Box::new(crate::unattended::Silent);
        });
        let e = res.unwrap_err();
        assert!(e.contains("keeps at least one judge"), "{e}");
        assert!(w.fake.calls().is_empty());
        // Attended, an empty list is a judge given at step 8's prompt:
        // the table stays as it is.
        let (res, st, _) = again(&w, Some(vec![rec(J, "A")]), vec![], |_| {});
        res.unwrap();
        assert!(w.fake.calls().is_empty());
        assert_eq!(st.seller.judges, Some(vec![rec(J, "A")]));
    }

    #[test]
    fn step_8_records_what_it_applied() {
        let w = World::new("judges-record", true);
        w.fake.answer("seller-candidate-list", &table(&[J]), 0);
        w.fake.answer("seller-candidate-add", r#"{"ok":true}"#, 0);
        w.fake
            .answer("seller-candidate-show", &shown(true, usdc()), 0);
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config.judges = vec![judge(None, Some(G), "Guild B"), judge(Some(J), None, "A")];
        run(&mut ctx).unwrap();
        let g = records(&[judge(None, Some(G), "Guild B")])
            .unwrap()
            .remove(0);
        assert_eq!(g.address, "0x5555555555555555555555555555555555555555");
        assert_eq!(g.candidate, G);
        assert_eq!(g.kind, "guild");
        assert_eq!(ctx.state.seller.judges, Some(vec![rec(J, "A"), g]));
    }
}
