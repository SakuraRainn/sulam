//! `[eravon] log_index` and `log_index_urls`: which log services Eravon asks.
//!
//! On each chain it knows, Eravon asks a log index at logs.galeed.xyz for
//! event logs before the chain's nodes, so that service sees the server's
//! address and which seller and orders it looks up (Eravon v0.1.7
//! CHANGELOG.en.md, "Known chains use the preset log index node by
//! default"). Sulam keeps that default. `log_index = false` takes the index
//! off the seller home's chain with `seller-settings-log-index-remove`;
//! Eravon does not put back one that was removed (crates/eravon-vault/src/
//! own.rs `seed_log_indexes`) and then reads logs from the chain's nodes, or
//! from the operator's own log services.
//!
//! `log_index_urls` are those: added beside Galeed's, since the order list
//! is read by event alone and stops when no log service answers. Sulam
//! records each one before adding it, and takes off only what it recorded.
//! One the operator added in Eravon by hand stays. Eravon takes a log
//! service off by scheme, host and port, whatever the path (v0.1.7
//! crates/app/src/action/archive.rs `remove_log_index`), so one that shares
//! its host with one added by hand stays too, and the operator is told.
//!
//! **A URL can hold an access token in its path: only scheme and host are
//! printed** ([`host_only`]). Eravon takes it on its command line only.
//!
//! One read still asks Galeed's: `buyer-open`, which reads a plan's open
//! window back once after it is published (plan.rs `Windows`). It runs on an
//! empty data root, where Eravon takes its preset index and has no flag
//! against it. It asks about the plan's own public listing, not an order.
//!
//! Local, and it asks nothing. The nodes and the index are kept with the
//! seller key's home, which a rotation copies (crates/eravon-vault/src/
//! chains.rs), so a hand-back keeps the choice.

use serde_json::Value;
use sulam_core::urls::host_only;

use crate::config::LogService;
use crate::eravon::Fail;
use crate::install::Ctx;

use super::{Session, chain, open, said};

const HOST: &str = "https://logs.galeed.xyz/";
const LIST: &str = "seller-chain-list";
const REMOVE: &str = "seller-settings-log-index-remove";
const ADD: &str = "seller-settings-log-index-add";

/// Applies both settings: after step 4, and on every later run. With
/// neither set, it only undoes what an earlier run did.
pub fn apply(ctx: &mut Ctx) -> Result<(), String> {
    let off = ctx.config.eravon.log_index == Some(false);
    let own = !ctx.config.eravon.log_index_urls.is_empty();
    let seller = &ctx.state.seller;
    let undo = !seller.log_index_removed.is_empty() || !seller.log_index_added.is_empty();
    if seller.address.is_none() || !(off || own || undo) {
        return Ok(());
    }
    if ctx.runner.is_dry() {
        say("  log services: not changed in a dry run.");
        return Ok(());
    }
    let s = open(ctx)?;
    // The operator's own first, so an order list always has one to ask.
    if own || !ctx.state.seller.log_index_added.is_empty() {
        own_services(ctx, &s)?;
    }
    galeeds_own(ctx, &s, off)
}

fn galeeds_own(ctx: &mut Ctx, s: &Session, off: bool) -> Result<(), String> {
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
            say(&format!(
                "  eravon.log_index = false: Eravon no longer asks {} for logs; it reads them \
                 from {}.",
                host_only(&url),
                if ctx.config.eravon.log_index_urls.is_empty() {
                    "the chain's nodes"
                } else {
                    "your own log services"
                }
            ));
        }
        return Ok(());
    }
    if ctx.state.seller.log_index_removed.is_empty() {
        return Ok(());
    }
    for url in ctx.state.seller.log_index_removed.clone() {
        s.call(ADD, &[("--chain", &on), ("--url", &url)])
            .map_err(|e| said(ADD, &e))?;
        say(&format!(
            "  Eravon asks {} for logs again.",
            host_only(&url)
        ));
    }
    ctx.state.seller.log_index_removed.clear();
    ctx.save()
}

/// Brings the operator's own log services in line with
/// `eravon.log_index_urls`: takes off what Sulam added and the file no
/// longer lists, then adds what is missing.
fn own_services(ctx: &mut Ctx, s: &Session) -> Result<(), String> {
    let on = chain(ctx);
    let id = ctx.state.network().chain_id();
    let want = ctx.config.eravon.log_index_urls.clone();
    let list = || {
        s.call(LIST, &[])
            .map(|v| indexes(&v, id))
            .map_err(|e| said(LIST, &e))
    };
    let mut listed = list()?;
    for url in ctx.state.seller.log_index_added.clone() {
        if want.contains(&url) {
            continue;
        }
        let ours = &ctx.state.seller.log_index_added;
        if listed.contains(&url) {
            let place = host_only(&url);
            // Eravon would take off every one on that host.
            if listed
                .iter()
                .any(|u| !ours.contains(u) && LogService::read(u) == LogService::read(&url))
            {
                say(&format!(
                    "  {place} is no longer in eravon.log_index_urls, but Eravon lists another \
                     log service there that Sulam did not add, and it takes both off at once. \
                     Nothing was changed: take the old one off in Eravon yourself."
                ));
                continue;
            }
            match s.call(REMOVE, &[("--chain", &on), ("--url", &url)]) {
                Ok(_) => {}
                Err(e) if gone(&e) => {}
                Err(e) => return Err(said(REMOVE, &e)),
            }
            say(&format!(
                "  Eravon no longer asks your log service {place}."
            ));
            listed = list()?;
        }
        ctx.state.seller.log_index_added.retain(|u| *u != url);
        ctx.save()?;
    }
    for url in want {
        // There already: Sulam's from an earlier run, or added by hand,
        // which is then not Sulam's to take off.
        if listed.contains(&url) {
            continue;
        }
        // Recorded first, so a run cut off after it can still undo it.
        if !ctx.state.seller.log_index_added.contains(&url) {
            ctx.state.seller.log_index_added.push(url.clone());
            ctx.save()?;
        }
        s.call(ADD, &[("--chain", &on), ("--url", &url)])
            .map_err(|e| said(ADD, &e))?;
        say(&format!(
            "  Eravon also asks your log service {} for logs. Whoever runs it sees this \
             server's address and which seller and orders it looks up.",
            host_only(&url)
        ));
    }
    Ok(())
}

/// Prints one line; a test can read it back.
fn say(line: &str) {
    sulam_core::outln!("{line}");
    #[cfg(test)]
    tests::SAID.with_borrow_mut(|s| s.push(line.into()));
}

/// Not on the list any more (`E_NOT_IN_LIST`).
fn gone(e: &Fail) -> bool {
    e.name() == "E_NOT_IN_LIST"
}

/// One call of Eravon on some home: the verb and its flags.
pub(crate) type Call<'a> = dyn Fn(&str, &[(&str, &str)]) -> Result<Value, String> + 'a;

/// Both settings on another, new home, through `call`: nothing is recorded.
pub(crate) fn set_up(ctx: &Ctx, call: &Call) -> Result<(), String> {
    let on = chain(ctx);
    for url in &ctx.config.eravon.log_index_urls {
        call(ADD, &[("--chain", &on), ("--url", url)])?;
    }
    if ctx.config.eravon.log_index == Some(false) {
        for url in galeeds(&call(LIST, &[])?, ctx.state.network().chain_id()) {
            call(REMOVE, &[("--chain", &on), ("--url", &url)])?;
        }
    }
    Ok(())
}

/// Galeed's log indexes on `chain` in a `seller-chain-list` answer.
fn galeeds(listed: &Value, chain: u64) -> Vec<String> {
    let mut all = indexes(listed, chain);
    all.retain(|u| u.starts_with(HOST));
    all
}

/// Every log index on `chain` in a `seller-chain-list` answer. The idle ones
/// are in `logIndexes` too (v0.1.7 crates/eravon-cli/src/deskops/chain.rs).
fn indexes(listed: &Value, chain: u64) -> Vec<String> {
    let mut all: Vec<String> = listed["chains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["chainId"].as_u64() == Some(chain))
        .flat_map(|c| ["logIndexes", "logIndexesIdle"].map(|k| c[k].as_array()))
        .flatten()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect();
    let mut seen = std::collections::BTreeSet::new();
    all.retain(|u| seen.insert(u.clone()));
    all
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

    const A: &str = "https://a.example/TOKEN";

    thread_local! {
        pub static SAID: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(vec![]) };
    }

    /// What was printed since the last look, which never holds a token.
    fn printed() -> String {
        let s = SAID.take().join("\n");
        assert!(!s.contains("TOKEN") && !s.contains("/hand"), "{s}");
        s
    }

    /// Runs `apply` with these log services set.
    fn own(w: &World, state: State, urls: &[&str]) -> (Result<(), String>, State) {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config.eravon.log_index_urls = urls.iter().map(|u| u.to_string()).collect();
        ctx.state.unattended = true;
        let res = apply(&mut ctx);
        (res, ctx.state)
    }

    fn changes(w: &World) -> Vec<String> {
        let mut c = w.fake.calls();
        c.retain(|c| !c.starts_with(LIST));
        c
    }

    fn quoted(urls: &[&str]) -> String {
        let q: Vec<String> = urls.iter().map(|u| format!("{u:?}")).collect();
        q.join(",")
    }

    #[test]
    fn own_services_are_added_once_and_taken_off_when_no_longer_listed() {
        let w = World::new("log-own", true);
        w.fake.answer(REMOVE, r#"{"ok":true,"left":1}"#, 0);
        listed(&w, &quoted(&[URL]));
        // Cut off at the add: recorded already, so the next run goes on.
        w.fake.answer(
            &format!("{ADD}.1"),
            &format!(r#"{{"ok":false,"reason":"E_STORE_LOCKED","detail":"{A}"}}"#),
            1,
        );
        let (res, st) = own(&w, w.state(true), &[A]);
        let e = res.unwrap_err();
        assert!(
            e.contains("https://a.example") && !e.contains("TOKEN"),
            "{e}"
        );
        assert_eq!(st.seller.log_index_added, [A]);
        w.fake.answer(ADD, r#"{"ok":true,"added":true}"#, 0);
        let (res, st) = own(&w, st, &[A]);
        res.unwrap();
        assert_eq!(st.seller.log_index_added, [A]);
        let made = changes(&w);
        assert_eq!(made.len(), 2, "{made:?}");
        assert!(made[1].starts_with(ADD) && made[1].contains(&format!("--url {A}")));

        // Listed now: a run again changes nothing.
        listed(&w, &quoted(&[URL, A]));
        let (res, st) = own(&w, st, &[A]);
        res.unwrap();
        assert_eq!(changes(&w).len(), 2);

        // A new token on the same host: the old one first, then the new.
        let new = "https://a.example/TOKEN2";
        let chains = |urls: &[&str]| {
            format!(
                r#"{{"ok":true,"chains":[{{"chainId":11155111,"logIndexes":[{}]}}]}}"#,
                quoted(urls)
            )
        };
        let n = w
            .fake
            .calls()
            .iter()
            .filter(|c| c.starts_with(LIST))
            .count();
        w.fake
            .answer(&format!("{LIST}.{}", n + 1), &chains(&[URL, A]), 0);
        listed(&w, &quoted(&[URL]));
        let (res, st) = own(&w, st, &[new]);
        res.unwrap();
        let made = changes(&w);
        assert_eq!(made.len(), 4, "{made:?}");
        assert!(made[2].starts_with(REMOVE) && made[2].ends_with(&format!("--url {A}")));
        assert!(made[3].starts_with(ADD) && made[3].ends_with(&format!("--url {new}")));
        assert_eq!(st.seller.log_index_added, [new]);

        // None any more: only Sulam's goes, and one gone already is fine.
        listed(&w, &quoted(&[URL, new, "https://hand.example/x"]));
        w.fake.answer(
            REMOVE,
            r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_NOT_IN_LIST"}"#,
            1,
        );
        let (res, st) = own(&w, st, &[]);
        res.unwrap();
        assert_eq!(changes(&w).len(), 5);
        assert!(st.seller.log_index_added.is_empty());
        let all = w.fake.calls().len();
        own(&w, st, &[]).0.unwrap();
        assert_eq!(w.fake.calls().len(), all, "nothing left to look at");
        let said = printed();
        assert!(said.contains("also asks your log service https://a.example for logs"));
        assert!(said.contains("no longer asks your log service https://a.example."));
    }

    #[test]
    fn a_service_added_by_hand_is_never_touched() {
        let w = World::new("log-by-hand", true);
        // In Eravon already when the file names it: not Sulam's.
        listed(&w, &quoted(&[URL, A]));
        let (res, st) = own(&w, w.state(true), &[A]);
        res.unwrap();
        assert!(st.seller.log_index_added.is_empty());
        own(&w, st, &[]).0.unwrap();
        // One of Sulam's on the same host as one added by hand: Eravon
        // would take off both.
        let mut st = w.state(true);
        st.seller.log_index_added = vec![A.into()];
        listed(&w, &quoted(&[A, "https://A.example:443/hand"]));
        let (res, st) = own(&w, st, &[]);
        res.unwrap();
        assert_eq!(st.seller.log_index_added, [A]);
        assert!(changes(&w).is_empty(), "{:?}", changes(&w));
        assert!(printed().contains("take the old one off in Eravon yourself"));
    }

    #[test]
    fn with_galeeds_off_only_the_own_services_are_asked() {
        let w = World::new("log-own-only", true);
        w.fake.answer(REMOVE, r#"{"ok":true,"left":1}"#, 0);
        w.fake.answer(ADD, r#"{"ok":true,"added":true}"#, 0);
        listed(&w, &quoted(&[URL]));
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config.eravon.log_index = Some(false);
        ctx.config.eravon.log_index_urls = vec![A.into()];
        apply(&mut ctx).unwrap();
        let made = changes(&w);
        assert!(made[0].starts_with(ADD) && made[0].contains(A), "{made:?}");
        assert!(made[1].starts_with(REMOVE) && made[1].contains(URL));
        assert_eq!(made.len(), 2);
    }
}
