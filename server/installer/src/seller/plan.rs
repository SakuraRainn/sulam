//! Step 9: the first plan (docs/design/installer.md, "Setup flow";
//! docs/proposal/mechanisms.md, "Plans, delivery and refunds (G5)").
//!
//! 1. Writes an Eravon product draft and saves it with
//!    `seller-product-new --draft-file <file> --chain <id>` (CLI-SCHEMA.md §5,
//!    as `seller-product-save`: answers `id`, `missing`, `fees`, `link`,
//!    `termsHash`; signs nothing). The id is recorded, so a rerun does not
//!    make a second product.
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

use crate::eravon::str_of;
use crate::install::Ctx;
use crate::state::Published;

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
    if ctx.state.seller.plan.is_some() {
        return Ok(());
    }
    let s = open(ctx)?;
    let id = match ctx.state.seller.draft.clone() {
        Some(id) => id,
        None => {
            let id = save(ctx, &s)?;
            ctx.state.seller.draft = Some(id.clone());
            ctx.save()?;
            id
        }
    };

    let p = &ctx.config.plans()[0];
    println!(
        "  The first plan (Eravon product {id}) on {}:",
        ctx.state.network().name()
    );
    println!("    {}: {} USDC", p.title, p.price);
    println!(
        "    delivery within {} h; full refund on request for {CONFIRM_DAYS} days after delivery",
        p.delivery_hours
    );
    println!(
        "    refund levels a judge can rule: {}",
        LADDER.map(|(_, pct)| format!("{pct}%")).join(", ")
    );
    println!("  Yearly plans (12 monthly installments) are not set up by the installer.");
    confirm_send(ctx, "Publish this plan on the chain")?;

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
    println!("  published: {link}");
    ctx.state.seller.plan = Some(Published {
        product: id,
        link: link.into(),
        terms_hash: terms_hash.into(),
    });
    Ok(())
}

/// Saves the draft; answers the product id.
fn save(ctx: &Ctx, s: &Session) -> Result<String, String> {
    let listed = s
        .call("seller-candidate-list", &[])
        .map_err(|e| said("seller-candidate-list", &e))?;
    let cands = cands_of(&listed);
    if cands.is_empty() {
        return Err("no judge in the candidate table; step 8 adds them".into());
    }
    let domain = ctx.state.tls.as_ref().map(|t| t.domain.as_str());
    let draft = draft(&ctx.config.plans()[0], domain, &cands);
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

fn draft(p: &crate::config::Plan, domain: Option<&str>, cands: &[String]) -> Value {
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
    use crate::config::Plan;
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

    fn run_with(w: &World, f: impl FnOnce(&mut Ctx)) -> (Result<(), String>, crate::state::State) {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        f(&mut ctx);
        let res = run(&mut ctx);
        (res, ctx.state)
    }

    fn answers(w: &World) {
        w.fake.answer("seller-candidate-list", r#"{"ok":true,"candidates":[{"address":"0x4444444444444444444444444444444444444444"}]}"#, 0);
        w.fake.answer(
            "seller-product-new",
            r#"{"ok":true,"id":"p1765700000","missing":[],"fees":[]}"#,
            0,
        );
        w.fake.answer(
            "seller-product-publish@send",
            r#"{"ok":true,"sent":true,"link":"eravon://open?e=abc","termsHash":"0x12","postedTx":"0x34"}"#,
            0,
        );
    }

    #[test]
    fn saves_asks_and_publishes() {
        let w = World::new("plan", true);
        answers(&w);
        let (res, state) = run_with(&w, |ctx| ctx.term = Box::new(Scripted::new(&["yes"])));
        res.unwrap();
        let p = state.seller.plan.unwrap();
        assert_eq!(
            (p.product.as_str(), p.link.as_str(), p.terms_hash.as_str()),
            ("p1765700000", "eravon://open?e=abc", "0x12")
        );
        let calls = w.fake.calls();
        assert!(
            calls[1].starts_with("seller-product-new --draft-file <file>")
                || calls[1].contains("--draft-file")
        );
        assert!(calls[1].contains("--chain 11155111"));
        assert!(calls[2].contains("--id p1765700000 --send true"));
    }

    #[test]
    fn a_no_keeps_the_draft_and_resume_does_not_make_another() {
        let w = World::new("plan-no", true);
        answers(&w);
        let (res, state) = run_with(&w, |ctx| ctx.term = Box::new(Scripted::new(&["n"])));
        assert!(res.unwrap_err().contains("nothing sent"));
        // The id is saved to the state file before the question.
        let saved = crate::state::State::load(&w.t.root().path(crate::paths::STATE))
            .unwrap()
            .unwrap();
        assert_eq!(saved.seller.draft.as_deref(), Some("p1765700000"));
        let (res, _) = run_with(&w, |ctx| {
            ctx.state = state;
            ctx.term = Box::new(Scripted::new(&["y"]));
        });
        res.unwrap();
        let calls = w.fake.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|c| c.starts_with("seller-product-new"))
                .count(),
            1
        );
    }

    #[test]
    fn an_incomplete_plan_stops_before_asking() {
        let w = World::new("plan-missing", true);
        w.fake.answer("seller-candidate-list", r#"{"ok":true,"candidates":[{"address":"0x4444444444444444444444444444444444444444"}]}"#, 0);
        w.fake.answer(
            "seller-product-new",
            r#"{"ok":true,"id":"p1","missing":[{"cell":"payout","reason":"E_GOODS_PAYOUT"}]}"#,
            0,
        );
        let (res, _) = run_with(&w, |_| {});
        assert!(res.unwrap_err().contains("E_GOODS_PAYOUT"));
    }
}
