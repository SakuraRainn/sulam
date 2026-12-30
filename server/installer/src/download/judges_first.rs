//! Before step 1 moves a shop to an Eravon whose new orders go to a new
//! contract: are the plans' judges ready on it?
//!
//! From [`NEW_CONTRACT`] on, Eravon opens orders on a new contract, and the
//! earlier one takes no new orders. A judge quotes on each contract
//! separately. So after the move a plan can be sold only once one of its
//! judges quotes on the new contract and the plan is signed again. This
//! asks first, while "no" still leaves everything as it was. Orders already
//! running go on either way.
//!
//! Only the new program knows the new contract, and once it has opened the
//! seller home the old one cannot go back. So it runs on a home of its own:
//! an empty folder in memory, with a key made for this read, never shown,
//! never used and deleted with the folder. That home gets the judges of the
//! seller's candidate table (every plan's judges are in it:
//! `seller::judges::recheck` keeps them) and reads them through the nodes
//! the seller's home lists.

use std::path::{Path, PathBuf};

use sulam_core::judges;

use crate::eravon::Seat;
use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::secret;
use crate::seller::{self, Session, said};
use crate::state::{NEW_CONTRACT, below};

/// Checks the judges with the `program` about to replace Eravon `from`, and
/// asks when one is not ready. Nothing to ask: no plan on sale, or both
/// versions use the same contract.
pub fn check(ctx: &mut Ctx, from: &str, to: &str, program: &[u8]) -> Result<(), String> {
    let moves = below(from, NEW_CONTRACT) && !below(to, NEW_CONTRACT);
    if !moves || ctx.runner.is_dry() || !ctx.state.seller.plans.iter().any(|p| !p.revoked) {
        return Ok(());
    }
    let found = with_program(ctx, program, |ctx, bin| {
        let s = seller::open(ctx)?;
        let home = s.dir.scratch("judge-check")?;
        let new = Seat {
            bin: bin.into(),
            data: home.path().join("eravon"),
            home: home.path().into(),
            lock: None,
            ..s.seat.clone()
        };
        not_ready(ctx, &s, &new)
    });
    ask(ctx, from, to, found)
}

/// Runs `f` with `program` in the programs' folder (a folder in memory may
/// forbid running programs), under a name nothing else uses.
fn with_program<T>(
    ctx: &mut Ctx,
    program: &[u8],
    f: impl FnOnce(&mut Ctx, &Path) -> Result<T, String>,
) -> Result<T, String> {
    struct Gone(PathBuf);
    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let bin = Gone(ctx.root.path(paths::BIN_DIR).join(".eravon-judge-check"));
    fsutil::write_atomic(&bin.0, program, 0o755)
        .map_err(|e| format!("{}: {e}", bin.0.display()))?;
    f(ctx, &bin.0)
}

/// One line for each judge or guild of the seller's table (read by `s`, the
/// program in place) that `new`, on an empty home of its own, does not find
/// ready.
fn not_ready(ctx: &Ctx, s: &Session, new: &Seat) -> Result<Vec<String>, String> {
    let table = s
        .call(judges::LIST, &[])
        .map_err(|e| said(judges::LIST, &e))?;
    let table = judges::listed(&table);
    let nodes = seller::plan::table(ctx, s)?;
    let nodes = nodes.path().display().to_string();
    let pass = s.dir.write("judge-check.pass", &secret::passcode()?)?;
    let call = |verb: &str, args: &[(&str, &str)]| {
        new.call(verb, args, Some(pass.path()))
            .map_err(|e| said(verb, &e))
    };
    let chain = seller::chain(ctx);
    let words = new.home.join("words").display().to_string();
    call(
        "seller-vault-init",
        &[
            ("--chain", &chain),
            ("--label", "judge check"),
            ("--mnemonic-out", &words),
        ],
    )?;
    seller::log_index::set_up(ctx, &call)?;
    for j in &table {
        call(
            "seller-candidate-add",
            &[
                ("--candidate", &j.address),
                ("--kind", &j.kind),
                ("--label", &j.label),
            ],
        )?;
    }
    let read = call(judges::LIST, &[("--table", &nodes)])?;
    let token = seller::token_address(ctx);
    let mut out = Vec::new();
    for j in judges::listed(&read) {
        let shown = call(
            judges::SHOW,
            &[("--candidate", &j.address), ("--table", &nodes)],
        )?;
        let c = judges::check(&shown, token, &j.pill);
        if !c.passed() {
            out.push(c.line());
        }
    }
    Ok(out)
}

/// Says what was found and asks. On a terminal always; with none,
/// `eravon.upgrade = true` is the yes to the whole move, and without it
/// step 1 stops at its own question next.
fn ask(
    ctx: &mut Ctx,
    from: &str,
    to: &str,
    found: Result<Vec<String>, String>,
) -> Result<(), String> {
    sulam_core::outln!(
        "  Eravon {to} opens new orders on a new contract; a judge must quote on it first."
    );
    match &found {
        Ok(l) if l.is_empty() => {
            sulam_core::outln!("  The judges of your plans are ready on it.");
            return Ok(());
        }
        Ok(l) => {
            sulam_core::outln!("  Not ready on it:");
            for l in l {
                sulam_core::outln!("    {l}");
            }
        }
        Err(e) => sulam_core::outln!("  Whether your judges are ready could not be read: {e}"),
    }
    sulam_core::outln!(
        "  After the move a plan sells again only once one of its judges is ready and the \
         plan is signed again: run `sulam install --resume` then. Orders already running go \
         on either way."
    );
    if !ctx.term.interactive() {
        return Ok(());
    }
    if ctx.term.yes(&format!("  Move to Eravon {to} now anyway?")) {
        return Ok(());
    }
    Err(format!(
        "Eravon {to} was not installed and nothing was replaced: the shop goes on with \
         Eravon {from}. Run `sulam install --resume` once the judges are ready"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Plan;
    use crate::eravon::testing::Fake;
    use crate::seller::testing::{World, runner};
    use crate::state::{PlanSettings, PublishedPlan};
    use crate::term::Scripted;

    const J: &str = "0x4444444444444444444444444444444444444444";

    fn on_sale(revoked: bool) -> PublishedPlan {
        PublishedPlan {
            id: "p100".into(),
            product: "pd1".into(),
            link: "eravon://open?e=L1".into(),
            terms_hash: "0x01".into(),
            settings: PlanSettings::of(&Plan::example()),
            from_file: false,
            open_window_secs: None,
            expiry: None,
            revoked,
            contract: None,
            key: None,
            earlier: vec![],
        }
    }

    fn table(pill: &str) -> String {
        format!(
            r#"{{"ok":true,"candidates":[{{"address":"{J}","kind":"judge","label":"Ann"}}],"rows":[{{"address":"{J}","pill":"{pill}"}}]}}"#
        )
    }

    /// Runs [`not_ready`] with two homes: the seller's, and the new
    /// program's own.
    fn read(tag: &str, pill: &str, ready: bool) -> (Result<Vec<String>, String>, World, Fake) {
        let w = World::new(tag, true);
        w.fake.answer(judges::LIST, &table(""), 0);
        w.fake.answer(
            "seller-chain-list",
            r#"{"ok":true,"chains":[{"chainId":11155111,"nodes":["https://n1/key"]}]}"#,
            0,
        );
        let new = Fake::new(&w.t.0.join("new"));
        new.answer("seller-vault-init", r#"{"ok":true,"address":"0xaa"}"#, 0);
        new.answer(
            "seller-chain-list",
            r#"{"ok":true,"chains":[{"chainId":11155111,"logIndexes":["https://logs.galeed.xyz/sepolia"]}]}"#,
            0,
        );
        new.answer("seller-settings-log-index-remove", r#"{"ok":true}"#, 0);
        new.answer("seller-settings-log-index-add", r#"{"ok":true}"#, 0);
        new.answer("seller-candidate-add", r#"{"ok":true}"#, 0);
        new.answer(judges::LIST, &table(pill), 0);
        let quotes = if ready {
            format!(
                r#"{{"token":"{}","usable":true}}"#,
                sulam_core::Token::Usdc.address(sulam_core::Network::Sepolia)
            )
        } else {
            String::new()
        };
        new.answer(
            judges::SHOW,
            &format!(
                r#"{{"ok":true,"address":"{J}","kind":"judge","label":"Ann","detail":{{"judge":{{"accepting":true,"selectable":{ready},"quotes":[{quotes}],"ledger":{{"ok":true,"inLineage":true}}}}}}}}"#
            ),
            0,
        );
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config.eravon.log_index = Some(false);
        ctx.config.eravon.log_index_urls = vec!["https://a.example/TOKEN".into()];
        let s = seller::open(&mut ctx).unwrap();
        let res = not_ready(&ctx, &s, &new.seat);
        drop(s);
        (res, w, new)
    }

    #[test]
    fn the_new_program_reads_the_judges_on_a_home_of_its_own() {
        let (res, w, new) = read("judges-first", judges::NOT_DECLARED, false);
        let lines = res.unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains(J) && lines[0].contains("Galeed 0.1.5"));
        // The seller's home is only read, by the program in place.
        let old: Vec<_> = w.fake.calls();
        assert!(old[0].starts_with(judges::LIST) && old[1].starts_with("seller-chain-list"));
        assert_eq!(old.len(), 2, "{old:?}");
        let calls = new.calls();
        assert!(calls[0].starts_with("seller-vault-init") && calls[0].contains("--mnemonic-out"));
        assert!(calls[1].starts_with("seller-settings-log-index-add"));
        assert!(calls[1].contains("--url https://a.example/TOKEN"));
        assert!(calls[3].starts_with("seller-settings-log-index-remove"));
        assert!(calls[4].contains(&format!("--candidate {J} --kind judge --label Ann")));
        // Nodes go by file: a URL may hold an access key.
        assert!(calls.iter().all(|c| !c.contains("n1/key")), "{calls:?}");
        assert!(calls[5].contains("--table") && calls[6].contains("--table"));

        let (res, ..) = read("judges-first-ok", "choosable", true);
        assert_eq!(res.unwrap(), Vec::<String>::new());
    }

    /// Asks with what was found; answers the result and the questions.
    fn asked(term: Scripted, found: Result<Vec<String>, String>) -> (Result<(), String>, usize) {
        let w = World::new("judges-first-ask", true);
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        let seen = term.seen.clone();
        ctx.term = Box::new(term);
        // Agreed for the data root only: a judge is asked about apart.
        ctx.config.eravon.upgrade = Some(true);
        let res = ask(&mut ctx, "0.1.5", "0.1.7", found);
        let n = seen.borrow().asked.len();
        (res, n)
    }

    #[test]
    fn it_asks_only_when_a_judge_is_not_ready_or_not_read() {
        let bad = || Ok(vec!["judge x: fails".to_string()]);
        assert_eq!(asked(Scripted::new(&[]), Ok(vec![])), (Ok(()), 0));
        assert_eq!(asked(Scripted::new(&["y"]), bad()), (Ok(()), 1));
        assert_eq!(asked(Scripted::new(&["y"]), Err("x".into())), (Ok(()), 1));
        let (res, _) = asked(Scripted::new(&["n"]), bad());
        let e = res.unwrap_err();
        assert!(
            e.contains("nothing was replaced") && e.contains("0.1.5"),
            "{e}"
        );
        // Nobody to ask: the warning, then step 1's own rule.
        assert_eq!(asked(Scripted::none(), bad()), (Ok(()), 0));
    }

    #[test]
    fn it_runs_only_for_a_shop_with_plans_that_changes_contract() {
        for (tag, plans, from, to, runs) in [
            ("judges-first-none", vec![], "0.1.5", "0.1.7", false),
            (
                "judges-first-off",
                vec![on_sale(true)],
                "0.1.5",
                "0.1.7",
                false,
            ),
            (
                "judges-first-same",
                vec![on_sale(false)],
                "0.1.6.1",
                "0.1.7",
                false,
            ),
            (
                "judges-first-old",
                vec![on_sale(false)],
                "0.1.4",
                "0.1.6",
                false,
            ),
            (
                "judges-first-runs",
                vec![on_sale(false)],
                "0.1.6",
                "0.1.7",
                true,
            ),
        ] {
            let w = World::new(tag, true);
            let root = w.t.root();
            std::fs::create_dir_all(root.path(paths::BIN_DIR)).unwrap();
            let mut r = runner();
            let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
            ctx.eravon_bin = Some(w.fake.seat.bin.clone());
            ctx.state.seller.plans = plans;
            ctx.term = Box::new(Scripted::new(&["n"]));
            // The fake has no answers: a read is an error, which asks.
            let res = check(&mut ctx, from, to, b"#!/bin/sh\nexit 3\n");
            assert_eq!(res.is_err(), runs, "{tag}: {res:?}");
            // The program put there to read with is gone again.
            assert_eq!(
                std::fs::read_dir(root.path(paths::BIN_DIR))
                    .unwrap()
                    .count(),
                0
            );
        }
    }
}
