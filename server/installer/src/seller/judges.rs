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

use serde_json::Value;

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
    Ok(())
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
        run_with(&w, |ctx| {
            ctx.config.judges = vec![judge(Some(J), None, "A"), judge(None, Some(G), "Guild B")];
        })
        .unwrap();
        let calls = w.fake.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls[1].contains(&format!("--candidate {G} --kind guild --label Guild B")));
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
