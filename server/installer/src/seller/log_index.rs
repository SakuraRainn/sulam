//! `[eravon] log_index = false`: no log lookups at logs.galeed.xyz.
//!
//! On each chain it knows, Eravon asks a log index at logs.galeed.xyz for
//! event logs before the chain's nodes, so that service sees the server's
//! address and which seller and orders it looks up (Eravon v0.1.7
//! CHANGELOG.en.md, "Known chains use the preset log index node by
//! default"). Sulam keeps that default. The opt-out takes the index off the
//! seller home's chain with `seller-settings-log-index-remove`; Eravon does
//! not put back one that was removed (crates/eravon-vault/src/own.rs
//! `seed_log_indexes`) and then reads logs from the chain's nodes. An index
//! the operator added stays.
//!
//! One read still asks it: `buyer-open`, which reads a plan's open window
//! back once after it is published (plan.rs `Windows`). It runs on an empty
//! data root, where Eravon takes its preset index and has no flag against it.
//! It asks about the plan's own public listing, not about an order.
//!
//! Local, and it asks nothing. The nodes and the index are kept with the
//! seller key's home, which a rotation copies (crates/eravon-vault/src/
//! chains.rs), so a hand-back keeps the choice.

use serde_json::Value;

use crate::install::Ctx;

use super::{chain, open, said};

const HOST: &str = "https://logs.galeed.xyz/";
const LIST: &str = "seller-chain-list";
const REMOVE: &str = "seller-settings-log-index-remove";
const ADD: &str = "seller-settings-log-index-add";

/// Applies `eravon.log_index`: after step 4, and on every later run. Unset
/// or true, it only puts back what an earlier run took off.
pub fn apply(ctx: &mut Ctx) -> Result<(), String> {
    let off = ctx.config.eravon.log_index == Some(false);
    if ctx.state.seller.address.is_none() || (!off && ctx.state.seller.log_index_removed.is_empty())
    {
        return Ok(());
    }
    if ctx.runner.is_dry() {
        sulam_core::outln!("  log index: not changed in a dry run.");
        return Ok(());
    }
    let s = open(ctx)?;
    let on = chain(ctx);
    if off {
        let listed = s.call(LIST, &[]).map_err(|e| said(LIST, &e))?;
        for url in galeeds(&listed, ctx.state.network().chain_id()) {
            // Recorded first, so a run cut off after it can still undo it.
            if !ctx.state.seller.log_index_removed.contains(&url) {
                ctx.state.seller.log_index_removed.push(url.clone());
                ctx.save()?;
            }
            s.call(REMOVE, &[("--chain", &on), ("--url", &url)])
                .map_err(|e| said(REMOVE, &e))?;
            sulam_core::outln!(
                "  eravon.log_index = false: Eravon no longer asks {url} for logs; it reads \
                 them from the chain's nodes."
            );
        }
        return Ok(());
    }
    for url in ctx.state.seller.log_index_removed.clone() {
        s.call(ADD, &[("--chain", &on), ("--url", &url)])
            .map_err(|e| said(ADD, &e))?;
        sulam_core::outln!("  Eravon asks {url} for logs again.");
    }
    ctx.state.seller.log_index_removed.clear();
    ctx.save()
}

/// One call of Eravon on some home: the verb and its flags.
pub(crate) type Call<'a> = dyn Fn(&str, &[(&str, &str)]) -> Result<Value, String> + 'a;

/// The opt-out on another home, through `call`: nothing is recorded.
pub(crate) fn take_off(ctx: &Ctx, call: &Call) -> Result<(), String> {
    for url in galeeds(&call(LIST, &[])?, ctx.state.network().chain_id()) {
        call(REMOVE, &[("--chain", &chain(ctx)), ("--url", &url)])?;
    }
    Ok(())
}

/// Galeed's log indexes on `chain` in a `seller-chain-list` answer.
fn galeeds(listed: &Value, chain: u64) -> Vec<String> {
    listed["chains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["chainId"].as_u64() == Some(chain))
        .flat_map(|c| ["logIndexes", "logIndexesIdle"].map(|k| c[k].as_array()))
        .flatten()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|u| u.starts_with(HOST))
        .map(String::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::testing::{World, runner};
    use super::*;
    use crate::state::State;

    const URL: &str = "https://logs.galeed.xyz/sepolia";

    fn run(w: &World, state: State, set: Option<bool>) -> State {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config.eravon.log_index = set;
        // Nobody to ask.
        ctx.state.unattended = true;
        apply(&mut ctx).unwrap();
        ctx.state
    }

    fn listed(w: &World, indexes: &str) {
        w.fake.answer(
            LIST,
            &format!(
                r#"{{"ok":true,"chains":[{{"chainId":11155111,"logIndexes":[{indexes}],"logIndexesIdle":[]}},{{"chainId":1,"logIndexes":["https://logs.galeed.xyz/mainnet"],"logIndexesIdle":[]}}]}}"#
            ),
            0,
        );
    }

    #[test]
    fn the_opt_out_takes_galeeds_index_off_and_the_default_puts_it_back() {
        let w = World::new("log-index", true);
        w.fake.answer(REMOVE, r#"{"ok":true,"left":1}"#, 0);
        w.fake.answer(ADD, r#"{"ok":true,"added":true}"#, 0);
        // Unset or true from the start: Eravon's own default, untouched.
        let st = run(&w, w.state(true), None);
        let st = run(&w, st, Some(true));
        assert!(w.fake.calls().is_empty());

        listed(&w, &format!(r#""{URL}","https://index.example/x""#));
        let st = run(&w, st, Some(false));
        let calls = w.fake.calls();
        assert_eq!(calls.len(), 2, "the operator's own stays: {calls:?}");
        assert!(calls[1].starts_with(REMOVE));
        assert!(calls[1].contains("--chain 11155111") && calls[1].contains(URL));

        // Off already: only looked at.
        listed(&w, r#""https://index.example/x""#);
        let st = run(&w, st, Some(false));
        assert_eq!(w.fake.calls().len(), 3);

        let st = run(&w, st, None);
        let calls = w.fake.calls();
        assert_eq!(calls.len(), 4, "{calls:?}");
        assert!(calls[3].starts_with(ADD) && calls[3].contains(URL));
        assert!(st.seller.log_index_removed.is_empty());
        run(&w, st, None);
        assert_eq!(w.fake.calls().len(), 4);
    }
}
