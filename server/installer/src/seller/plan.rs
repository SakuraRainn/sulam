//! Step 9: the plans (docs/design/installer.md, "Setup flow";
//! docs/proposal/mechanisms.md, "Plans, delivery and refunds (G5)").
//!
//! Each plan of sulam.toml (`Config::plans`), in file order, is published
//! once. A plan already published with the same settings is skipped. A
//! published plan cannot change: if its settings in the file differ from
//! what was published, the step stops, before anything is sent, and asks
//! for a new id. Every other plan goes through 1 and 2 with its own yes,
//! and is recorded as soon as it is published.
//!
//! 1. Writes an Eravon product draft and saves it with
//!    `seller-product-new --draft-file <file> --chain <id>` (CLI-SCHEMA.md §5,
//!    as `seller-product-save`: answers `id`, `missing`, `fees`, `link`,
//!    `termsHash`; signs nothing). The id is recorded with the plan's
//!    settings, so a rerun does not make a second product (unless the
//!    settings changed before it was posted).
//! 2. Shows the plan and asks yes or no, then
//!    `seller-product-publish --id <id> --send true`: terms, signed offers,
//!    and the listing posted on the chain's board (answers `link`,
//!    `termsHash`, `sent`, `why`, `postedTx`).
//!
//! The draft file's form is `Draft::open` in
//! ../eravon/crates/eravon-goods/src/draft.rs (`v` = `eravon.goods.draft/1`;
//! every field a string). The windows are days plus hours (`t1`, `t1h`;
//! hours at most 23; ../eravon/crates/eravon-goods/src/goods/judge.rs
//! `secs_of`): `t1` is the delivery window and `t2` the confirmation window
//! (../eravon/crates/eravon-goods/src/terms.rs, `deliveryWindow`,
//! `confirmWindow`). The price is in USDC, and `token` the symbol Eravon
//! resolves on the chain. The refund levels (`ladder`, buyer's share in %)
//! can only be set through the draft file; Eravon's template is 0% and 100%
//! (../eravon/crates/eravon-literals/src/constants.rs
//! `REFUND_LADDER_TEMPLATE`).
//!
//! Yearly plans as 12 installments (mechanisms.md, "Plans") are not set up
//! here.

use serde_json::{Value, json};

use crate::config::{Plan, USDC_DECIMALS, units};
use crate::eravon::str_of;
use crate::install::Ctx;
use crate::state::{Draft, PlanSettings, PublishedPlan};

use super::{Session, chain, confirm_send, open, said};

/// The confirmation (refund) window: 3 days (G5).
const CONFIRM_DAYS: u32 = 3;

/// Refund levels: the buyer's share at each level a judge can rule. 0% and
/// 100% are G5 (mechanisms.md, "Refund levels: 0% … 100%"); the steps in
/// between let a judge rule on a partly delivered plan.
const LADDER: [(&str, &str); 5] = [
    ("No refund", "0"),
    ("Refund 25%", "25"),
    ("Refund 50%", "50"),
    ("Refund 75%", "75"),
    ("Full refund", "100"),
];

pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    let plans = ctx.config.plans();
    // A record migrated from a state before [[plans]] took its settings
    // from sulam.toml: compare them with Eravon's product first.
    if ctx.state.seller.plans.iter().any(|p| p.from_file) {
        let s = open(ctx)?;
        check_migrated(ctx, &s)?;
    }
    // A published plan cannot change. Checked for every plan before
    // anything is drafted or sent.
    for p in &plans {
        if let Some(done) = ctx.state.seller.published(&p.id)
            && !done.settings.same_as(p)
        {
            return Err(changed(p, &done.settings.plan(&p.id)));
        }
    }
    let new: Vec<_> = plans
        .iter()
        .filter(|p| ctx.state.seller.published(&p.id).is_none())
        .collect();
    if new.is_empty() {
        sulam_core::outln!("  Every plan in sulam.toml is published already.");
        return Ok(());
    }
    let s = open(ctx)?;
    sulam_core::outln!("  Yearly plans (12 monthly installments) are not set up by the installer.");
    for p in new {
        publish(ctx, &s, p)?;
    }
    Ok(())
}

/// Compares each migrated record with its product as Eravon stored it
/// when it was published (`seller-product-live --id`: reads the product's
/// live draft from the seat's own store; sends nothing,
/// ../eravon/CLI-SCHEMA.md §5). The title, price and delivery window are
/// fields there; the GB and days are read from the description step 9
/// writes (`draft`). A match clears the flag; a mismatch stops the step.
fn check_migrated(ctx: &mut Ctx, s: &Session) -> Result<(), String> {
    for i in 0..ctx.state.seller.plans.len() {
        let rec = ctx.state.seller.plans[i].clone();
        if !rec.from_file {
            continue;
        }
        let live = s
            .call("seller-product-live", &[("--id", &rec.product)])
            .map_err(|e| said("seller-product-live", &e))?;
        let p = rec.settings.plan(&rec.id);
        if !live_matches(&live, &p) {
            return Err(format!(
                "plan {:?} was recorded by an earlier installer without its settings, and \
                 sulam.toml's settings for it ({}) do not match Eravon's product {}: name \
                 {}, price {} USDC, delivery window {} d {} h, description {}. Set plan {:?} \
                 in sulam.toml to what was published, then run again; a change needs a new id.",
                rec.id,
                shown(&p),
                rec.product,
                live["name"],
                str_of(&live, "price"),
                str_of(&live, "t1"),
                str_of(&live, "t1h"),
                live["description"],
                rec.id
            ));
        }
        ctx.state.seller.plans[i].from_file = false;
        ctx.save()?;
    }
    Ok(())
}

/// Whether Eravon's stored product (`seller-product-live`) has `p`'s
/// settings, as `draft` writes them.
fn live_matches(live: &Value, p: &Plan) -> bool {
    let num = |k: &str| -> Option<u32> {
        match str_of(live, k) {
            "" => Some(0),
            t => t.parse().ok(),
        }
    };
    let amount = |t: &str| units(t, USDC_DECIMALS).ok();
    let hours = match (num("t1"), num("t1h"), num("t1m")) {
        (Some(d), Some(h), Some(0)) => d.checked_mul(24).and_then(|x| x.checked_add(h)),
        _ => None,
    };
    let head = format!("Sulam: {} GB of traffic over {} days", p.gb, p.days);
    let description = str_of(live, "description");
    let sized = description
        .strip_prefix(&head)
        .is_some_and(|rest| rest.starts_with(' ') || rest.starts_with(','));
    str_of(live, "name") == p.title
        && amount(str_of(live, "price")).is_some()
        && amount(str_of(live, "price")) == amount(&p.price)
        && hours == Some(p.delivery_hours)
        && sized
}

/// The step's error for a published plan whose settings changed.
fn changed(now: &Plan, published: &Plan) -> String {
    format!(
        "plan {:?} was published as {}; sulam.toml now has {}. A published plan \
         cannot change: give the changed plan a new id in sulam.toml. Taken out of \
         the file, the old plan stays known to the control server, not for sale.",
        now.id,
        shown(published),
        shown(now)
    )
}

fn shown(p: &Plan) -> String {
    format!(
        "\"{}\", {} GB, {} days, {} USDC, delivery within {} h",
        p.title, p.gb, p.days, p.price, p.delivery_hours
    )
}

/// Drafts (once), shows, asks and publishes one plan, then records it at
/// once, so a failure on a later plan does not publish this one again.
fn publish(ctx: &mut Ctx, s: &Session, p: &Plan) -> Result<(), String> {
    let settings = PlanSettings::of(p);
    // A product saved by an earlier run is used again, unless the plan's
    // settings changed since: then it is drafted afresh.
    let saved = ctx
        .state
        .seller
        .drafts
        .get(&p.id)
        .filter(|d| d.settings.same_as(p))
        .map(|d| d.product.clone());
    let id = match saved {
        Some(id) => id,
        None => {
            let id = save(ctx, s, p)?;
            ctx.state.seller.drafts.insert(
                p.id.clone(),
                Draft {
                    product: id.clone(),
                    settings: settings.clone(),
                },
            );
            ctx.save()?;
            id
        }
    };

    sulam_core::outln!(
        "  Plan {} (Eravon product {id}) on {}:",
        p.id,
        ctx.state.network().name()
    );
    sulam_core::outln!("    {}: {} USDC", p.title, p.price);
    sulam_core::outln!(
        "    delivery within {} h; full refund on request for {CONFIRM_DAYS} days after delivery",
        p.delivery_hours
    );
    sulam_core::outln!(
        "    refund levels a judge can rule: {}",
        LADDER.map(|(_, pct)| format!("{pct}%")).join(", ")
    );
    confirm_send(ctx, &format!("Publish plan {} on the chain", p.id))?;

    let out = s
        .call(
            "seller-product-publish",
            &[("--id", &id), ("--send", "true")],
        )
        .map_err(|e| said("seller-product-publish", &e))?;
    if out.get("sent").and_then(Value::as_bool) == Some(false) {
        let why = out.get("why").map(Value::to_string).unwrap_or_default();
        return Err(format!("seller-product-publish: not posted: {why}"));
    }
    let (link, terms_hash) = (str_of(&out, "link"), str_of(&out, "termsHash"));
    if link.is_empty() || terms_hash.is_empty() {
        return Err("seller-product-publish: no link or termsHash in its answer".into());
    }
    sulam_core::outln!("  published: {link}");
    ctx.state.seller.plans.push(PublishedPlan {
        id: p.id.clone(),
        product: id,
        link: link.into(),
        terms_hash: terms_hash.into(),
        settings,
        from_file: false,
    });
    ctx.state.seller.drafts.remove(&p.id);
    ctx.save()
}

/// Saves the plan's draft; answers the product id.
fn save(ctx: &Ctx, s: &Session, p: &Plan) -> Result<String, String> {
    let listed = s
        .call("seller-candidate-list", &[])
        .map_err(|e| said("seller-candidate-list", &e))?;
    let cands = cands_of(&listed);
    if cands.is_empty() {
        return Err("no judge in the candidate table; step 8 adds them".into());
    }
    let domain = ctx.state.tls.as_ref().map(|t| t.domain.as_str());
    let draft = draft(p, domain, &cands);
    let file = s.dir.write("draft.json", &draft.to_string())?;
    let path = file.path().to_string_lossy().into_owned();
    let out = s
        .call(
            "seller-product-new",
            &[("--draft-file", &path), ("--chain", &chain(ctx))],
        )
        .map_err(|e| said("seller-product-new", &e))?;
    let missing = out.get("missing").cloned().unwrap_or(Value::Null);
    let has_missing = match &missing {
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        _ => false,
    };
    if has_missing {
        return Err(format!(
            "seller-product-new: the plan is incomplete: {missing}"
        ));
    }
    let id = str_of(&out, "id");
    if id.is_empty() {
        return Err("seller-product-new: no id in its answer".into());
    }
    Ok(id.into())
}

/// The candidates' addresses as a draft's `cands` takes them: lowercase; a
/// guild by the address at the end of its pointer.
fn cands_of(listed: &Value) -> Vec<String> {
    listed
        .get("candidates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("address").and_then(Value::as_str))
        .map(|a| a.rsplit(':').next().unwrap_or(a).to_ascii_lowercase())
        .collect()
}

fn draft(p: &Plan, domain: Option<&str>, cands: &[String]) -> Value {
    let on = domain.map(|d| format!(" on {d}")).unwrap_or_default();
    let description = format!(
        "Sulam: {} GB of traffic over {} days{on}, through VLESS+Reality and Hysteria 2. \
         The service claims to keep no logs of your traffic.",
        p.gb, p.days
    );
    let note = format!(
        "A subscription link, sent privately within {} h of payment. For {CONFIRM_DAYS} days \
         after delivery you can get a full refund, no questions asked.",
        p.delivery_hours
    );
    json!({
        "v": "eravon.goods.draft/1",
        "name": p.title,
        "description": description,
        "price": p.price,
        "token": "USDC",
        "t1": (p.delivery_hours / 24).to_string(),
        "t1h": (p.delivery_hours % 24).to_string(),
        "t2": CONFIRM_DAYS.to_string(),
        "deliveryNote": note,
        "ladder": LADDER.map(|(name, pct)| json!({"name": name, "pct": pct})),
        "cands": cands,
    })
}

#[cfg(test)]
mod tests {
    use super::super::testing::{World, runner};
    use super::*;
    use crate::term::Scripted;

    #[test]
    fn the_draft_follows_eravons_form() {
        let d = draft(&Plan::default(), Some("vpn.example.org"), &["0xab".into()]);
        assert_eq!(d["v"], "eravon.goods.draft/1");
        assert_eq!(
            (d["t1"].as_str(), d["t1h"].as_str()),
            (Some("0"), Some("1"))
        );
        assert_eq!(d["t2"], "3");
        assert_eq!(d["price"], "5");
        assert_eq!(d["token"], "USDC");
        assert_eq!(d["ladder"][0]["pct"], "0");
        assert_eq!(d["ladder"][4]["pct"], "100");
        assert!(
            d["description"]
                .as_str()
                .unwrap()
                .contains("claims to keep no logs")
        );
        let p = Plan {
            delivery_hours: 30,
            ..Plan::default()
        };
        let d = draft(&p, None, &[]);
        assert_eq!(
            (d["t1"].as_str(), d["t1h"].as_str()),
            (Some("1"), Some("6"))
        );
    }

    #[test]
    fn guild_pointers_become_addresses() {
        let v = json!({"candidates":[{"address":"0xAA"},{"address":"galeed:guild:1:0xBB"}]});
        assert_eq!(cands_of(&v), ["0xaa", "0xbb"]);
    }

    use crate::config::Config;
    use crate::state::{Published, State};
    use crate::term::Seen;
    use std::cell::RefCell;
    use std::rc::Rc;

    const TWO_PLANS: &str = r#"
[[plans]]
id = "p100"
title = "100 GB / 30 days"
gb = 100
days = 30
price = "5"

[[plans]]
id = "p1"
title = "1 GB / 30 days"
gb = 1
days = 30
price = "5"
"#;

    /// Runs step 9 on `state` with `config`, answering `answers`. Answers
    /// the result, the state after, and the questions asked.
    fn run_on(
        w: &World,
        state: State,
        config: &str,
        answers: &[&str],
    ) -> (Result<(), String>, State, Vec<String>) {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config = Config::parse(config).unwrap();
        let term = Scripted::new(answers);
        let seen: Rc<RefCell<Seen>> = term.seen.clone();
        ctx.term = Box::new(term);
        let res = run(&mut ctx);
        let asked = seen.borrow().asked.clone();
        (res, ctx.state, asked)
    }

    fn saved(w: &World) -> State {
        State::load(&w.t.root().path(crate::paths::STATE))
            .unwrap()
            .unwrap()
    }

    fn count(w: &World, verb: &str) -> usize {
        w.fake
            .calls()
            .iter()
            .filter(|c| c.starts_with(&format!("{verb} ")))
            .count()
    }

    fn judges(w: &World) {
        w.fake.answer("seller-candidate-list", r#"{"ok":true,"candidates":[{"address":"0x4444444444444444444444444444444444444444"}]}"#, 0);
    }

    /// Answers for the n-th draft and publish: product `pd<n>`, link
    /// `eravon://open?e=L<n>`, terms hash `0x0<n>`.
    fn answers_for(w: &World, n: u32) {
        w.fake.answer(
            &format!("seller-product-new.{n}"),
            &format!(r#"{{"ok":true,"id":"pd{n}","missing":[],"fees":[]}}"#),
            0,
        );
        w.fake.answer(
            &format!("seller-product-publish@send.{n}"),
            &format!(
                r#"{{"ok":true,"sent":true,"link":"eravon://open?e=L{n}","termsHash":"0x0{n}","postedTx":"0x34"}}"#
            ),
            0,
        );
    }

    fn answers(w: &World) {
        judges(w);
        answers_for(w, 1);
        answers_for(w, 2);
    }

    #[test]
    fn saves_asks_and_publishes() {
        let w = World::new("plan", true);
        answers(&w);
        let (res, state, asked) = run_on(&w, w.state(true), "", &["yes"]);
        res.unwrap();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("Publish plan p100"), "{asked:?}");
        let p = &state.seller.plans[0];
        assert_eq!(
            (
                p.id.as_str(),
                p.product.as_str(),
                p.link.as_str(),
                p.terms_hash.as_str()
            ),
            ("p100", "pd1", "eravon://open?e=L1", "0x01")
        );
        assert!(p.settings.same_as(&Plan::default()));
        assert!(state.seller.drafts.is_empty());
        let calls = w.fake.calls();
        assert!(calls[1].contains("--draft-file"));
        assert!(calls[1].contains("--chain 11155111"));
        assert!(calls[2].contains("--id pd1 --send true"));
    }

    #[test]
    fn two_new_plans_get_a_yes_each_and_are_published_in_order() {
        let w = World::new("plan-two", true);
        answers(&w);
        let (res, state, asked) = run_on(&w, w.state(true), TWO_PLANS, &["yes", "yes"]);
        res.unwrap();
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(asked[0].contains("Publish plan p100"), "{asked:?}");
        assert!(asked[1].contains("Publish plan p1 "), "{asked:?}");
        let got: Vec<_> = state
            .seller
            .plans
            .iter()
            .map(|p| (p.id.as_str(), p.product.as_str(), p.terms_hash.as_str()))
            .collect();
        assert_eq!(got, [("p100", "pd1", "0x01"), ("p1", "pd2", "0x02")]);
        assert_eq!(state.seller.plans[1].settings.gb, 1);
        assert_eq!(count(&w, "seller-product-new"), 2);
        assert_eq!(count(&w, "seller-product-publish"), 2);
        assert_eq!(saved(&w).seller.plans, state.seller.plans);

        // A rerun publishes nothing and runs no eravon at all.
        let before = w.fake.calls().len();
        let (res, again, asked) = run_on(&w, state.clone(), TWO_PLANS, &[]);
        res.unwrap();
        assert!(asked.is_empty());
        assert_eq!(w.fake.calls().len(), before);
        assert_eq!(again.seller.plans, state.seller.plans);
    }

    #[test]
    fn a_changed_published_plan_stops_the_step_before_anything_is_sent() {
        let w = World::new("plan-changed", true);
        answers(&w);
        let (res, state, _) = run_on(&w, w.state(true), TWO_PLANS, &["yes", "yes"]);
        res.unwrap();
        let before = w.fake.calls().len();
        // p1's price changed, and a new plan p2 was added after it.
        let changed = TWO_PLANS.replace(
            "gb = 1\ndays = 30\nprice = \"5\"",
            "gb = 1\ndays = 30\nprice = \"2\"",
        ) + "\n[[plans]]\nid = \"p2\"\ntitle = \"2 GB / 30 days\"\ngb = 2\ndays = 30\nprice = \"6\"\n";
        let (res, after, asked) = run_on(&w, state.clone(), &changed, &["yes"]);
        let e = res.unwrap_err();
        assert!(e.contains("plan \"p1\""), "{e}");
        assert!(e.contains("5 USDC") && e.contains("2 USDC"), "{e}");
        assert!(e.contains("new id"), "{e}");
        assert!(asked.is_empty());
        assert_eq!(w.fake.calls().len(), before, "nothing drafted or sent");
        assert_eq!(after.seller.plans, state.seller.plans);
        // The same price written another way is no change.
        let same = TWO_PLANS.replace(
            "gb = 1\ndays = 30\nprice = \"5\"",
            "gb = 1\ndays = 30\nprice = \"5.00\"",
        );
        run_on(&w, state, &same, &[]).0.unwrap();
    }

    #[test]
    fn a_failure_on_the_second_plan_keeps_the_first_recorded() {
        let w = World::new("plan-fail", true);
        judges(&w);
        answers_for(&w, 1);
        w.fake.answer(
            "seller-product-new.2",
            r#"{"ok":true,"id":"pd2","missing":[],"fees":[]}"#,
            0,
        );
        w.fake.answer(
            "seller-product-publish@send.2",
            r#"{"ok":true,"sent":false,"why":"E_BOARD"}"#,
            0,
        );
        let (res, _, _) = run_on(&w, w.state(true), TWO_PLANS, &["yes", "yes"]);
        assert!(res.unwrap_err().contains("not posted"));
        // On disk: p100 published, p1 drafted.
        let s = saved(&w);
        assert_eq!(s.seller.plans.len(), 1);
        assert_eq!(s.seller.plans[0].id, "p100");
        assert_eq!(s.seller.drafts["p1"].product, "pd2");

        // The resume publishes only p1, from its saved draft.
        w.fake.answer(
            "seller-product-publish@send.3",
            r#"{"ok":true,"sent":true,"link":"eravon://open?e=L3","termsHash":"0x03","postedTx":"0x35"}"#,
            0,
        );
        let (res, state, asked) = run_on(&w, s, TWO_PLANS, &["yes"]);
        res.unwrap();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("Publish plan p1 "), "{asked:?}");
        assert_eq!(count(&w, "seller-product-new"), 2);
        assert_eq!(count(&w, "seller-product-publish"), 3);
        let ids: Vec<_> = state.seller.plans.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["p100", "p1"]);
        assert_eq!(state.seller.plans[1].terms_hash, "0x03");
        assert!(state.seller.drafts.is_empty());
    }

    #[test]
    fn a_no_keeps_the_draft_and_resume_does_not_make_another() {
        let w = World::new("plan-no", true);
        answers(&w);
        let (res, state, _) = run_on(&w, w.state(true), "", &["n"]);
        assert!(res.unwrap_err().contains("nothing sent"));
        // The id is saved to the state file before the question.
        assert_eq!(saved(&w).seller.drafts["p100"].product, "pd1");
        let (res, state, _) = run_on(&w, state, "", &["y"]);
        res.unwrap();
        assert_eq!(count(&w, "seller-product-new"), 1);
        assert_eq!(state.seller.plans[0].product, "pd1");
    }

    #[test]
    fn a_draft_saved_with_other_settings_is_drafted_again() {
        let w = World::new("plan-redraft", true);
        answers(&w);
        let (res, state, _) = run_on(&w, w.state(true), "", &["n"]);
        res.unwrap_err();
        let (res, state, _) = run_on(&w, state, "[plan]\nprice = \"7\"\n", &["y"]);
        res.unwrap();
        assert_eq!(count(&w, "seller-product-new"), 2);
        assert_eq!(state.seller.plans[0].product, "pd2");
        assert_eq!(state.seller.plans[0].settings.price, "7");
    }

    /// The test server's case: a state from before [[plans]] with its one
    /// plan published, and a sulam.toml that now lists it as p100 and adds
    /// p1. p100 is not published again.
    #[test]
    fn an_old_state_is_migrated_and_only_the_new_plan_is_published() {
        let w = World::new("plan-migrate", true);
        judges(&w);
        answers_for(&w, 1);
        let path = w.t.root().path(crate::paths::STATE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"schema":1,"role":"all","network":"sepolia","config":null,
                "done":["download","system","tls","seller-key","funding","split","opening","judges","plan"],
                "seller":{"address":"0x98e503f35d0a019cb0a251ad243a4ccfcf371f46",
                  "draft":"p1765700000",
                  "plan":{"product":"p1765700000","link":"eravon://open?e=OLD","terms_hash":"0xold"}}}"#,
        )
        .unwrap();
        let mut old = State::load(&path).unwrap().unwrap();
        assert_eq!(
            old.seller.plan,
            Some(Published {
                product: "p1765700000".into(),
                link: "eravon://open?e=OLD".into(),
                terms_hash: "0xold".into(),
            })
        );
        let config = Config::parse(TWO_PLANS).unwrap();
        assert!(old.seller.migrate_plans(&config).unwrap());
        assert_eq!(
            (old.seller.plan.clone(), old.seller.draft.clone()),
            (None, None)
        );
        let p = &old.seller.plans[0];
        assert_eq!(
            (
                p.id.as_str(),
                p.product.as_str(),
                p.link.as_str(),
                p.terms_hash.as_str()
            ),
            ("p100", "p1765700000", "eravon://open?e=OLD", "0xold")
        );
        assert!(p.settings.same_as(&config.plans()[0]));
        // Migrated once: nothing more to move.
        assert!(!old.seller.migrate_plans(&config).unwrap());
        // The migrated state no longer writes the old fields.
        let json = serde_json::to_string(&old).unwrap();
        assert!(
            !json.contains("\"draft\":") && !json.contains("\"plan\":"),
            "{json}"
        );

        // Step 9 first compares the migrated record with Eravon's product.
        w.fake.answer(
            "seller-product-live",
            &live("100 GB / 30 days", "5", 100, 30),
            0,
        );
        let (res, state, asked) = run_on(&w, old, TWO_PLANS, &["yes"]);
        res.unwrap();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("Publish plan p1 "), "{asked:?}");
        assert_eq!(count(&w, "seller-product-new"), 1);
        assert_eq!(count(&w, "seller-product-publish"), 1);
        assert!(
            w.fake
                .calls()
                .iter()
                .any(|c| c.contains("--id pd1 --send true"))
        );
        let ids: Vec<_> = state.seller.plans.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["p100", "p1"]);
        assert!(
            w.fake
                .calls()
                .iter()
                .any(|c| c.starts_with("seller-product-live") && c.contains("--id p1765700000"))
        );
        assert!(!state.seller.plans[0].from_file);
        assert!(!saved(&w).seller.plans[0].from_file);
    }

    /// `seller-product-live`'s answer for a product step 9 drafted.
    fn live(name: &str, price: &str, gb: u64, days: u32) -> String {
        json!({"ok": true, "id": "p1765700000", "name": name, "price": price,
            "t1": "0", "t1h": "1", "t1m": "", "t2": "3", "token": "USDC",
            "description": format!("Sulam: {gb} GB of traffic over {days} days on vpn.example.org, through VLESS+Reality and Hysteria 2.")})
        .to_string()
    }

    /// A migrated record whose file settings differ from Eravon's product
    /// stops step 9 before anything is drafted or sent.
    #[test]
    fn a_migrated_plan_that_does_not_match_eravon_stops_the_step() {
        let migrated = |w: &World| {
            let mut s = w.state(true);
            s.seller.plan = Some(Published {
                product: "p1765700000".into(),
                link: "eravon://open?e=OLD".into(),
                terms_hash: "0xold".into(),
            });
            s.seller
                .migrate_plans(&Config::parse(TWO_PLANS).unwrap())
                .unwrap();
            s
        };
        for (tag, answer) in [
            ("plan-live-price", live("100 GB / 30 days", "7", 100, 30)),
            ("plan-live-title", live("Big plan", "5", 100, 30)),
            ("plan-live-gb", live("100 GB / 30 days", "5", 10, 30)),
            ("plan-live-days", live("100 GB / 30 days", "5", 100, 31)),
        ] {
            let w = World::new(tag, true);
            answers(&w);
            w.fake.answer("seller-product-live", &answer, 0);
            let (res, state, asked) = run_on(&w, migrated(&w), TWO_PLANS, &["yes"]);
            let e = res.unwrap_err();
            assert!(
                e.contains("do not match Eravon's product p1765700000"),
                "{tag}: {e}"
            );
            assert!(asked.is_empty(), "{tag}");
            assert_eq!(count(&w, "seller-product-new"), 0, "{tag}");
            assert!(state.seller.plans[0].from_file, "{tag}");
        }
        // "5.0" is the same price.
        let w = World::new("plan-live-same", true);
        answers(&w);
        w.fake.answer(
            "seller-product-live",
            &live("100 GB / 30 days", "5.0", 100, 30),
            0,
        );
        let (res, state, _) = run_on(&w, migrated(&w), TWO_PLANS, &["yes"]);
        res.unwrap();
        assert!(!state.seller.plans[0].from_file);
    }

    #[test]
    fn an_old_state_whose_plan_left_the_file_is_not_migrated() {
        let mut s = State::new(
            crate::preflight::Role::All,
            sulam_core::Network::Sepolia,
            None,
        );
        s.seller.plan = Some(Published {
            product: "x".into(),
            link: "eravon://open?e=OLD".into(),
            terms_hash: "0xold".into(),
        });
        let only_p1 = "[[plans]]\nid = \"p1\"\ntitle = \"t\"\ngb = 1\ndays = 30\nprice = \"5\"\n";
        let e = s
            .seller
            .migrate_plans(&Config::parse(only_p1).unwrap())
            .unwrap_err();
        assert!(e.contains("\"p100\""), "{e}");
        assert!(s.seller.plan.is_some() && s.seller.plans.is_empty());
        // A legacy [plan] with its own id names the record.
        let c = Config::parse("[plan]\nid = \"basic\"\n").unwrap();
        assert!(s.seller.migrate_plans(&c).unwrap());
        assert_eq!(s.seller.plans[0].id, "basic");
    }

    #[test]
    fn an_incomplete_plan_stops_before_asking() {
        let w = World::new("plan-missing", true);
        judges(&w);
        w.fake.answer(
            "seller-product-new",
            r#"{"ok":true,"id":"p1","missing":[{"cell":"payout","reason":"E_GOODS_PAYOUT"}]}"#,
            0,
        );
        let (res, _, asked) = run_on(&w, w.state(true), "", &[]);
        assert!(res.unwrap_err().contains("E_GOODS_PAYOUT"));
        assert!(asked.is_empty());
    }
}
