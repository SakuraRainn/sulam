//! `sulam plan` on the fake `eravon`, in a test root.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::json;
use sulam_core::{Network, Token};

use super::*;
use crate::fsutil::mode_of;
use crate::runner::{Output, Script};
use crate::seller::testing::{World, me_passwd};
use crate::state::{Step, Tls};
use crate::term::{Scripted, Seen};

const P100: &str = "\
[[plans]]
id = \"p100\"
title = \"100 GB / 30 days\"
gb = 100
days = 30
price = \"5\"

";

const FILE: &str = "\
# The shop
[server]
domain = \"vpn.example.org\"

[control]
rpc_urls = [\"https://rpc.example.org\"]

[[plans]]
id = \"p100\"
title = \"100 GB / 30 days\"
gb = 100
days = 30
price = \"5\"

# The small one
[[plans]]
id = \"p1\"
title = \"1 GB / 30 days\"
gb = 1
days = 30
price = \"1\"
";

/// What `sulam-control queue` answers about the judges.
const QUEUE: &str = r#"{"ok": true, "judges": {"checked_at": 1, "judges": [
    {"label": "Ann", "address": "0x44", "kind": "judge", "result": "pass", "failed": [], "not_checked": []},
    {"label": "G", "address": "0x55", "kind": "guild", "result": "fail", "failed": ["no usable quote"], "not_checked": []}],
  "needs_resign": [{"label": "Ann", "address": "0x44", "products": ["x"], "plans": ["p1"],
                    "fix": "Retire each plan and add it again under a new id."}]},
  "log_services": {"orders_read": false, "warning": "No log service answers Eravon."}}"#;

/// A later order's answers in the control server, as `sulam-control
/// orders` prints them.
const ORDERS: &str = r#"{"ok": true, "send": true, "orders": [
  {"id": "o1", "plan": "p100", "status": "delivered"},
  {"id": "o2", "plan": "p100", "status": "opened"},
  {"id": "o3", "plan": "p100", "status": "ended"},
  {"id": "o4", "plan": "p50", "status": "unlocked"},
  {"id": "o5", "plan": "p50", "status": "rejected"},
  {"id": "o6", "plan": null, "status": "flagged"}
]}"#;

/// Far ahead, and long past (2023-11-14 22:13:20 UTC).
const LATER: u64 = 4_000_000_000;
const PAST: u64 = 1_700_000_000;

struct Shop {
    w: World,
    toml: PathBuf,
}

impl Shop {
    fn new(tag: &str, text: &str) -> Shop {
        let w = World::new(tag, true);
        let toml = w.t.0.join("sulam.toml");
        fs::write(&toml, text).unwrap();
        Shop { w, toml }
    }

    /// A finished install whose plans `ids` are published and for sale.
    fn state(&self, ids: &[&str]) -> State {
        let mut s = self.w.state(true);
        s.config = Some(self.toml.clone());
        s.tls = Some(Tls {
            domain: "vpn.example.org".into(),
            directory: "https://acme.example.org/directory".into(),
            not_after: 0,
            terms_agreed: true,
        });
        for &st in Step::for_role(Role::All) {
            s.mark_done(st);
        }
        s.seller.plans = ids.iter().map(|id| rec(id)).collect();
        s.seller.for_sale = Some(ids.iter().map(|s| s.to_string()).collect());
        s
    }

    fn text(&self) -> String {
        fs::read_to_string(&self.toml).unwrap()
    }

    fn control(&self) -> Value {
        let p = self.w.t.root().path(paths::CONTROL_CONFIG);
        serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap()
    }

    fn saved(&self) -> State {
        State::load(&self.w.t.root().path(paths::STATE))
            .unwrap()
            .unwrap()
    }

    fn count(&self, verb: &str) -> usize {
        self.w
            .fake
            .calls()
            .iter()
            .filter(|c| c.starts_with(&format!("{verb} ")))
            .count()
    }

    fn backups(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(&self.w.t.0)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.to_string_lossy().contains("sulam.toml.bak-"))
            .collect();
        v.sort();
        v
    }
}

/// The settings each test plan was published with, as in [`FILE`].
fn plan(id: &str) -> Plan {
    let (title, gb, price) = match id {
        "p100" => ("100 GB / 30 days", 100, "5"),
        "p1" => ("1 GB / 30 days", 1, "1"),
        other => (other, 50, "3"),
    };
    Plan {
        id: id.into(),
        title: title.into(),
        gb,
        days: 30,
        price: price.into(),
        delivery_hours: 1,
        order_limit: 50,
    }
}

fn rec(id: &str) -> PublishedPlan {
    PublishedPlan {
        id: id.into(),
        product: format!("pd-{id}"),
        link: format!("eravon://open?e={id}"),
        terms_hash: format!("0x{id}"),
        settings: PlanSettings::of(&plan(id)),
        from_file: false,
        open_window_secs: Some(172_800),
        expiry: Some(LATER),
        revoked: false,
        contract: None,
        key: None,
        earlier: vec![],
    }
}

fn new_plan() -> Plan {
    Plan {
        id: "p500".into(),
        title: "500 GB / 30 days".into(),
        gb: 500,
        days: 30,
        price: "20".into(),
        delivery_hours: 2,
        order_limit: 50,
    }
}

/// What a run did: its result, the state after, the questions asked and
/// the system commands run.
struct Ran {
    res: Result<(), String>,
    state: State,
    asked: Vec<String>,
    calls: Vec<String>,
}

/// Runs `f` on `state` (saved first), answering `answers`; the control
/// server answers `orders` to `sulam-control orders`.
fn run_on(
    shop: &Shop,
    state: State,
    answers: &[&str],
    orders: Option<&'static str>,
    f: impl FnOnce(&mut Ctx) -> Result<(), String>,
) -> Ran {
    let root = shop.w.t.root();
    state.save(&root.path(paths::STATE)).unwrap();
    let mut r = Script::new(move |cmd| match cmd {
        "getent passwd sulam" => Output::code(0, &me_passwd()),
        c if c.starts_with("getent passwd sulam-") => {
            Output::code(0, &crate::seller::testing::me_passwd_of(c))
        }
        c if c.ends_with(" orders") => match orders {
            Some(o) => Output::code(0, o),
            None => Output::code(1, ""),
        },
        c if c.ends_with(" queue") => match orders {
            Some(_) => Output::code(0, QUEUE),
            None => Output::code(1, ""),
        },
        _ => Output::code(0, ""),
    });
    let term = Scripted::new(answers);
    let seen: Rc<RefCell<Seen>> = term.seen.clone();
    let (res, state) = {
        let mut ctx = Ctx::new(&root, &mut r, Config::default(), state, Box::new(term));
        ctx.eravon_bin = Some(shop.w.fake.seat.bin.clone());
        let res = f(&mut ctx);
        (res, ctx.state)
    };
    let asked = seen.borrow().asked.clone();
    Ran {
        res,
        state,
        asked,
        calls: r.calls,
    }
}

const RESTART: &str = "systemctl try-restart sulam-eravon.service sulam-control.service";

/// Eravon's answers for publishing `new_plan`: product pd9, link L9,
/// terms hash 0x09, open window 2 days.
fn publish_answers(shop: &Shop) {
    let f = &shop.w.fake;
    f.answer(
        "seller-candidate-list",
        r#"{"ok":true,"candidates":[{"address":"0x4444444444444444444444444444444444444444"}]}"#,
        0,
    );
    f.answer(
        "seller-product-new",
        r#"{"ok":true,"id":"pd9","missing":[],"fees":[]}"#,
        0,
    );
    f.answer(
        "seller-product-publish@send",
        r#"{"ok":true,"sent":true,"link":"eravon://open?e=L9","termsHash":"0x09","postedTx":"0x34"}"#,
        0,
    );
    f.answer(
        "seller-chain-list",
        r#"{"ok":true,"chains":[{"chainId":11155111,"nodes":["https://n1"]}]}"#,
        0,
    );
    open_answer(shop, "buyer-open", "0x09", LATER);
}

fn open_answer(shop: &Shop, name: &str, terms: &str, expiry: u64) {
    shop.w.fake.answer(
        name,
        &json!({"ok": true, "chainId": 11155111, "openWindow": 172_800,
            "termsHash": terms, "expiry": expiry, "stored": "", "storedWhy": "no buyer key"})
        .to_string(),
        0,
    );
}

fn for_sale(control: &Value) -> Vec<(String, bool)> {
    control["plans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["id"].as_str().unwrap().to_string(),
                p["for_sale"].as_bool().unwrap(),
            )
        })
        .collect()
}

/// After the move to a new contract the shop does not sell the plan, and
/// the list says so and what to run.
#[test]
fn list_says_when_a_plan_waits_to_be_signed_again() {
    let shop = Shop::new("plan-list-waits", FILE);
    let st = shop.state(&["p100"]).on_eravon("0.1.7");
    run_on(&shop, st, &[], Some(ORDERS), |ctx| {
        let text = list(ctx)?.join("\n");
        assert!(
            text.contains("not for sale: it waits to be signed again"),
            "{text}"
        );
        Ok(())
    })
    .res
    .unwrap();
}

#[test]
fn list_shows_each_plan_its_state_expiry_and_running_orders() {
    let shop = Shop::new("plan-list", FILE);
    let mut st = shop.state(&["p100", "p1"]);
    let mut p50 = rec("p50");
    p50.revoked = true;
    let mut p7 = rec("p7");
    p7.expiry = Some(PAST);
    let mut p8 = rec("p8");
    p8.expiry = None;
    st.seller.plans.extend([p50, p7, p8]);
    let ran = run_on(&shop, st.clone(), &[], Some(ORDERS), |ctx| {
        let lines = list(ctx)?;
        let text = lines.join("\n");
        assert!(
            text.starts_with("Plans of this shop (USDC on sepolia)"),
            "{text}"
        );
        let line = |id: &str| {
            lines
                .iter()
                .find(|l| l.starts_with(&format!("  {id}  ")))
                .unwrap()
                .clone()
        };
        let p100 = line("p100");
        assert!(
            p100.contains("\"100 GB / 30 days\", 100 GB, 30 days, 5 USDC"),
            "{p100}"
        );
        assert!(p100.contains("; for sale; offer expires 2096-"), "{p100}");
        assert!(p100.ends_with("running orders: 2"), "{p100}");
        assert!(
            line("p1").contains("for sale; offer expires 2096-10-02 07:06 UTC; running orders: 0;")
        );
        assert!(line("p50").contains("revoked; "), "{}", line("p50"));
        assert!(line("p50").ends_with("running orders: 1"));
        assert!(
            line("p7").contains("retired; offer expired 2023-11-14 22:13 UTC"),
            "{}",
            line("p7")
        );
        assert!(line("p8").contains("offer expiry not read yet"));
        // The control server's judge check: p1 was signed over a judge's
        // old document; a guild fails.
        assert!(
            line("p1").ends_with("; needs_resign: its offers name an old document of Ann"),
            "{}",
            line("p1")
        );
        assert!(!line("p100").contains("needs_resign"));
        assert!(
            text.contains("Judge check: guild 0x55 (G): fail: no usable quote"),
            "{text}"
        );
        assert!(
            text.contains("Log services: No log service answers Eravon."),
            "{text}"
        );
        assert!(
            text.contains("To sign a plan's offers again: Retire"),
            "{text}"
        );
        // For sale first, in file order; then the others.
        let order: Vec<_> = lines[1..]
            .iter()
            .filter(|l| l.starts_with("  "))
            .map(|l| l.split_whitespace().next().unwrap())
            .collect();
        assert_eq!(order, ["p100", "p1", "p50", "p7", "p8"]);
        Ok(())
    });
    ran.res.unwrap();
    // Read only: nothing sent, nothing restarted, no file changed.
    assert!(shop.w.fake.calls().is_empty());
    assert_eq!(
        ran.calls,
        [
            "runuser -u sulam -- /opt/sulam/bin/sulam-control --config /etc/sulam/control/control.json orders",
            "runuser -u sulam -- /opt/sulam/bin/sulam-control --config /etc/sulam/control/control.json queue"
        ]
    );
    assert_eq!(shop.text(), FILE);
    assert_eq!(shop.saved(), st);

    // The control server not answering: the orders are unknown.
    let ran = run_on(&shop, shop.state(&["p100", "p1"]), &[], None, |ctx| {
        let lines = list(ctx)?;
        assert!(lines[1].ends_with("running orders: unknown"), "{lines:?}");
        assert!(
            lines
                .last()
                .unwrap()
                .starts_with("Running orders are unknown"),
            "{lines:?}"
        );
        Ok(())
    });
    ran.res.unwrap();
}

#[test]
fn add_publishes_appends_writes_the_config_and_restarts() {
    let shop = Shop::new("plan-add", FILE);
    publish_answers(&shop);
    let st = shop.state(&["p100", "p1"]).paid_in(Token::Usdt);
    let ran = run_on(&shop, st, &["yes"], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    ran.res.unwrap();
    assert_eq!(ran.asked.len(), 1);
    assert!(
        ran.asked[0].contains("Publish plan p500 on the chain"),
        "{:?}",
        ran.asked
    );

    // Published with step 9's verbs, priced in the install's token.
    let calls = shop.w.fake.calls();
    let new = calls
        .iter()
        .find(|c| c.starts_with("seller-product-new "))
        .unwrap();
    assert!(new.contains("--chain 11155111"), "{new}");
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("seller-product-publish ")
                && c.contains("--id pd9 --max-count 1 --send true")),
        "{calls:?}"
    );
    let drafts = shop.w.fake.drafts();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0]["token"], Token::Usdt.address(Network::Sepolia));
    assert_eq!(drafts[0]["price"], "20");
    assert_eq!(drafts[0]["name"], "500 GB / 30 days");
    assert_eq!(
        (drafts[0]["t1"].as_str(), drafts[0]["t1h"].as_str()),
        (Some("0"), Some("2"))
    );
    assert_eq!(shop.count("buyer-open"), 1);

    // The block at the end; the rest of the file as it was.
    let text = shop.text();
    assert_eq!(text, format!("{FILE}\n{}", edit::block(&new_plan())));
    let c = Config::parse(&text).unwrap();
    assert_eq!(c.plans().last(), Some(&new_plan()));
    let backups = shop.backups();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read_to_string(&backups[0]).unwrap(), FILE);
    assert_eq!(mode_of(&backups[0]).unwrap(), 0o600);

    // The control config lists it for sale, last; the server restarted.
    let control = shop.control();
    assert_eq!(
        for_sale(&control),
        [
            ("p100".into(), true),
            ("p1".into(), true),
            ("p500".into(), true)
        ]
    );
    assert_eq!(control["plans"][2]["link"], "eravon://open?e=L9");
    assert_eq!(control["plans"][2]["price"], "20 USDT");
    assert_eq!(control["plans"][2]["open_window_secs"], 172_800);
    assert!(ran.calls.iter().any(|c| c == RESTART), "{:?}", ran.calls);

    let s = shop.saved();
    assert_eq!(s, ran.state);
    assert_eq!(s.seller.plan_op, None);
    assert_eq!(
        s.seller.for_sale,
        Some(vec!["p100".into(), "p1".into(), "p500".into()])
    );
    let p = s.seller.published("p500").unwrap();
    assert_eq!((p.product.as_str(), p.terms_hash.as_str()), ("pd9", "0x09"));
    assert_eq!((p.open_window_secs, p.expiry), (Some(172_800), Some(LATER)));

    // The same command again: refused, the id is taken.
    let before = shop.w.fake.calls().len();
    let ran = run_on(&shop, s, &["yes"], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    assert!(ran.res.unwrap_err().contains("published already"));
    assert_eq!(shop.w.fake.calls().len(), before);
}

#[test]
fn add_refuses_an_id_ever_published() {
    let shop = Shop::new("plan-add-reused", FILE);
    let mut st = shop.state(&["p100", "p1"]);
    // p50 was published and retired: out of the file, not for sale.
    st.seller.plans.push(rec("p50"));
    for id in ["p100", "p50"] {
        let p = Plan {
            id: id.into(),
            ..new_plan()
        };
        let ran = run_on(&shop, st.clone(), &["yes"], Some(ORDERS), |ctx| {
            add(ctx, &p)
        });
        let e = ran.res.unwrap_err();
        assert!(
            e.contains(&format!("plan id \"{id}\" was published already")),
            "{e}"
        );
        assert!(e.contains("choose a new one"), "{e}");
        assert!(ran.asked.is_empty());
    }
    let ran = run_on(&shop, st.clone(), &["yes"], Some(ORDERS), |ctx| {
        add(
            ctx,
            &Plan {
                id: "p50".into(),
                ..new_plan()
            },
        )
    });
    assert!(ran.res.unwrap_err().contains("retired"));
    assert!(shop.w.fake.calls().is_empty());
    assert_eq!(shop.text(), FILE);
    assert!(shop.backups().is_empty());
}

#[test]
fn add_refuses_invalid_values_before_anything() {
    let shop = Shop::new("plan-add-invalid", FILE);
    let st = shop.state(&["p100", "p1"]);
    let bad = [
        (
            "id",
            Plan {
                id: "P5".into(),
                ..new_plan()
            },
        ),
        (
            "id",
            Plan {
                id: "a".repeat(33),
                ..new_plan()
            },
        ),
        (
            "title",
            Plan {
                title: " ".into(),
                ..new_plan()
            },
        ),
        (
            "title",
            Plan {
                title: "two\nlines".into(),
                ..new_plan()
            },
        ),
        (
            "gb and days",
            Plan {
                gb: 0,
                ..new_plan()
            },
        ),
        (
            "gb and days",
            Plan {
                days: 0,
                ..new_plan()
            },
        ),
        (
            "price",
            Plan {
                price: "0".into(),
                ..new_plan()
            },
        ),
        (
            "price",
            Plan {
                price: "five".into(),
                ..new_plan()
            },
        ),
        (
            "delivery_hours",
            Plan {
                delivery_hours: 169,
                ..new_plan()
            },
        ),
        (
            "delivery_hours",
            Plan {
                delivery_hours: 0,
                ..new_plan()
            },
        ),
    ];
    for (what, p) in bad {
        let ran = run_on(&shop, st.clone(), &["yes"], Some(ORDERS), |ctx| {
            add(ctx, &p)
        });
        let e = ran.res.unwrap_err();
        assert!(e.contains(what), "{what}: {e}");
        assert!(ran.asked.is_empty(), "{what}");
    }
    // In the file already, not published: the installer publishes it.
    let ran = run_on(
        &shop,
        shop.state(&["p100"]),
        &["yes"],
        Some(ORDERS),
        |ctx| add(ctx, &plan("p1")),
    );
    assert!(
        ran.res
            .unwrap_err()
            .contains("`sulam install --resume` publishes it")
    );
    assert!(shop.w.fake.calls().is_empty());
    assert_eq!(shop.text(), FILE);
}

#[test]
fn the_single_plan_form_and_no_plan_at_all_are_refused() {
    for (tag, text, said) in [
        (
            "plan-legacy",
            "[plan]\ntitle = \"100 GB / 30 days\"\ngb = 100\ndays = 30\nprice = \"5\"\n",
            "older single [plan]",
        ),
        (
            "plan-default",
            "[server]\ndomain = \"vpn.example.org\"\n",
            "lists no plan",
        ),
    ] {
        let shop = Shop::new(tag, text);
        let st = shop.state(&["p100"]);
        let ran = run_on(&shop, st.clone(), &["yes"], Some(ORDERS), |ctx| {
            add(ctx, &new_plan())
        });
        let e = ran.res.unwrap_err();
        assert!(e.contains(said), "{e}");
        let ran = run_on(&shop, st, &["yes"], Some(ORDERS), |ctx| {
            retire(ctx, "p100", true)
        });
        let e = ran.res.unwrap_err();
        assert!(e.contains(said), "{e}");
        if said == "older single [plan]" {
            assert!(e.contains("Rewrite it as a [[plans]] table"), "{e}");
        } else {
            assert!(e.contains("id = \"p100\""), "{e}");
        }
        assert!(shop.w.fake.calls().is_empty());
        assert_eq!(shop.text(), text);
    }
}

#[test]
fn add_with_a_no_sends_nothing_and_changes_nothing() {
    let shop = Shop::new("plan-add-no", FILE);
    publish_answers(&shop);
    let st = shop.state(&["p100", "p1"]);
    let ran = run_on(&shop, st.clone(), &["n"], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    let e = ran.res.unwrap_err();
    assert!(e.contains("nothing sent"), "{e}");
    assert!(e.contains("`sulam plan add --id p500"), "{e}");
    assert!(shop.w.fake.calls().is_empty(), "{:?}", shop.w.fake.calls());
    assert_eq!(shop.text(), FILE);
    assert!(shop.backups().is_empty());
    assert_eq!(shop.saved(), st);
    assert!(!shop.w.t.root().path(paths::CONTROL_CONFIG).exists());
    assert!(!ran.calls.iter().any(|c| c.starts_with("systemctl")));
}

#[test]
fn an_add_cut_off_after_publishing_finishes_without_publishing_again() {
    let shop = Shop::new("plan-add-cut", FILE);
    publish_answers(&shop);
    shop.w.fake.answer(
        "buyer-open.1",
        r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_LINK_UNPOSTED"}"#,
        1,
    );
    open_answer(&shop, "buyer-open.2", "0x09", LATER);
    let ran = run_on(
        &shop,
        shop.state(&["p100", "p1"]),
        &["yes"],
        Some(ORDERS),
        |ctx| add(ctx, &new_plan()),
    );
    let e = ran.res.unwrap_err();
    assert!(e.contains("plan p500 is published"), "{e}");
    // Published and recorded; the file and the shop not changed yet.
    let s = shop.saved();
    assert!(s.seller.published("p500").is_some());
    assert!(matches!(&s.seller.plan_op, Some(PlanOp::Add { id, .. }) if id == "p500"));
    assert_eq!(shop.text(), FILE);
    assert!(!shop.w.t.root().path(paths::CONTROL_CONFIG).exists());
    // `sulam install` waits for it.
    assert!(
        crate::install::run(
            s.clone(),
            &shop.w.t.root(),
            &mut crate::runner::DryRun,
            |_| Ok(()),
            |_, _| Ok(())
        )
        .unwrap_err()
        .contains("`sulam plan add` of plan p500 has not finished")
    );
    // Other values are refused while it is not finished.
    let other = Plan {
        price: "21".into(),
        ..new_plan()
    };
    let ran = run_on(&shop, s.clone(), &[], Some(ORDERS), |ctx| add(ctx, &other));
    assert!(ran.res.unwrap_err().contains("started with other values"));
    let ran = run_on(&shop, s.clone(), &[], Some(ORDERS), |ctx| {
        retire(ctx, "p1", false)
    });
    assert!(ran.res.unwrap_err().contains("has not finished"));

    // The same command again: no question, no second publish.
    let ran = run_on(&shop, s, &[], Some(ORDERS), |ctx| add(ctx, &new_plan()));
    ran.res.unwrap();
    assert!(ran.asked.is_empty());
    assert_eq!(shop.count("seller-product-new"), 1);
    assert_eq!(shop.count("seller-product-publish"), 1);
    assert_eq!(shop.count("buyer-open"), 2);
    assert_eq!(shop.text(), format!("{FILE}\n{}", edit::block(&new_plan())));
    assert_eq!(for_sale(&shop.control()).len(), 3);
    assert!(ran.calls.iter().any(|c| c == RESTART));
    let s = shop.saved();
    assert_eq!(s.seller.plan_op, None);
    assert_eq!(
        s.seller.published("p500").unwrap().open_window_secs,
        Some(172_800)
    );

    // Cut off after the file was written: the file is not appended twice.
    let mut s = s;
    s.seller.plan_op = Some(PlanOp::Add {
        id: "p500".into(),
        settings: PlanSettings::of(&new_plan()),
    });
    let before = shop.text();
    let ran = run_on(&shop, s, &[], Some(ORDERS), |ctx| add(ctx, &new_plan()));
    ran.res.unwrap();
    assert_eq!(shop.text(), before);
    assert_eq!(shop.count("seller-product-publish"), 1);
}

#[test]
fn retire_revokes_removes_the_table_and_takes_it_off_the_shop() {
    let shop = Shop::new("plan-retire", FILE);
    shop.w.fake.answer(
        "seller-product-revoke@send",
        r#"{"ok":true,"id":"pd-p100","revoked":"0xrev","sent":true,"chains":[{"chainId":11155111,"id":"pd-p100","revoked":"0xrev","sent":true}]}"#,
        0,
    );
    let ran = run_on(
        &shop,
        shop.state(&["p100", "p1"]),
        &["yes"],
        Some(ORDERS),
        |ctx| retire(ctx, "p100", false),
    );
    ran.res.unwrap();
    assert_eq!(ran.asked.len(), 1);
    assert!(
        ran.asked[0].contains("Revoke plan p100's offer on the chain"),
        "{:?}",
        ran.asked
    );
    let calls = shop.w.fake.calls();
    assert_eq!(shop.count("seller-product-revoke"), 1);
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("seller-product-revoke ")
                && c.contains("--id pd-p100 --send true")),
        "{calls:?}"
    );
    // Its expiry was recorded: nothing read.
    assert_eq!(shop.count("buyer-open"), 0);

    // Exactly the table taken out; every other byte as it was.
    assert_eq!(shop.text(), FILE.replace(P100, ""));
    let backups = shop.backups();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read_to_string(&backups[0]).unwrap(), FILE);
    assert_eq!(mode_of(&backups[0]).unwrap(), 0o600);

    // Kept by the control server, not for sale.
    assert_eq!(
        for_sale(&shop.control()),
        [("p1".into(), true), ("p100".into(), false)]
    );
    assert!(ran.calls.iter().any(|c| c == RESTART));
    let s = shop.saved();
    assert!(s.seller.published("p100").unwrap().revoked);
    assert_eq!(s.seller.for_sale, Some(vec!["p1".into()]));
    assert_eq!(s.seller.plan_op, None);

    // Again: retired already, nothing done.
    let ran = run_on(&shop, s, &["yes"], Some(ORDERS), |ctx| {
        retire(ctx, "p100", false)
    });
    ran.res.unwrap();
    assert!(ran.asked.is_empty());
    assert_eq!(shop.count("seller-product-revoke"), 1);
    assert_eq!(shop.backups().len(), 1);
}

#[test]
fn retire_with_a_no_changes_nothing() {
    let shop = Shop::new("plan-retire-no", FILE);
    let st = shop.state(&["p100", "p1"]);
    let ran = run_on(&shop, st.clone(), &["no"], Some(ORDERS), |ctx| {
        retire(ctx, "p100", false)
    });
    assert!(ran.res.unwrap_err().contains("nothing sent"));
    assert_eq!(shop.count("seller-product-revoke"), 0);
    assert_eq!(shop.text(), FILE);
    assert_eq!(shop.saved(), st);
    assert!(!shop.w.t.root().path(paths::CONTROL_CONFIG).exists());
}

#[test]
fn the_last_plan_for_sale_needs_last() {
    let text = format!("[control]\nrpc_urls = [\"https://rpc.example.org\"]\n\n{P100}");
    let shop = Shop::new("plan-retire-last", &text);
    shop.w.fake.answer(
        "seller-product-revoke@send",
        r#"{"ok":true,"id":"pd-p100","revoked":"0xrev","sent":true,"chains":[]}"#,
        0,
    );
    let st = shop.state(&["p100"]);
    let ran = run_on(&shop, st.clone(), &["yes"], Some(ORDERS), |ctx| {
        retire(ctx, "p100", false)
    });
    let e = ran.res.unwrap_err();
    assert!(
        e.contains("last plan for sale") && e.contains("--last"),
        "{e}"
    );
    assert!(ran.asked.is_empty());
    assert!(shop.w.fake.calls().is_empty());
    assert_eq!(shop.text(), text);

    let ran = run_on(&shop, st, &["yes"], Some(ORDERS), |ctx| {
        retire(ctx, "p100", true)
    });
    ran.res.unwrap();
    assert_eq!(shop.count("seller-product-revoke"), 1);
    let now = shop.text();
    assert_eq!(
        now,
        format!(
            "{}\n[control]\nrpc_urls = [\"https://rpc.example.org\"]\n\n",
            edit::NO_PLAN
        )
    );
    // No plan for sale, not the installer's default one.
    assert!(Config::parse(&now).unwrap().plans().is_empty());
    assert_eq!(for_sale(&shop.control()), [("p100".into(), false)]);
    assert_eq!(shop.saved().seller.for_sale, Some(vec![]));

    // A plan added afterwards takes the `plans = []` line out.
    publish_answers(&shop);
    let ran = run_on(&shop, shop.saved(), &["yes"], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    ran.res.unwrap();
    let after = shop.text();
    assert!(!after.contains("plans = []"), "{after}");
    assert_eq!(Config::parse(&after).unwrap().plans(), [new_plan()]);
}

#[test]
fn an_expired_offer_is_not_revoked() {
    let shop = Shop::new("plan-retire-expired", FILE);
    let mut st = shop.state(&["p100", "p1"]);
    st.seller.plans[1].expiry = Some(PAST);
    let ran = run_on(&shop, st, &[], Some(ORDERS), |ctx| retire(ctx, "p1", false));
    ran.res.unwrap();
    // No transaction, so no question.
    assert!(ran.asked.is_empty());
    assert!(shop.w.fake.calls().is_empty());
    assert!(
        shop.text().ends_with("price = \"5\"\n\n# The small one\n"),
        "{}",
        shop.text()
    );
    assert_eq!(
        for_sale(&shop.control()),
        [("p100".into(), true), ("p1".into(), false)]
    );
    let s = shop.saved();
    assert!(!s.seller.published("p1").unwrap().revoked);
    assert_eq!(s.seller.plan_op, None);
}

#[test]
fn an_unread_expiry_is_read_first_and_recorded() {
    let shop = Shop::new("plan-retire-unread", FILE);
    shop.w.fake.answer(
        "seller-chain-list",
        r#"{"ok":true,"chains":[{"chainId":11155111,"nodes":["https://n1"]}]}"#,
        0,
    );
    open_answer(&shop, "buyer-open", "0xp1", PAST);
    let mut st = shop.state(&["p100", "p1"]);
    st.seller.plans[1].expiry = None;
    let ran = run_on(&shop, st, &[], Some(ORDERS), |ctx| retire(ctx, "p1", false));
    ran.res.unwrap();
    assert_eq!(shop.count("buyer-open"), 1);
    assert_eq!(shop.count("seller-product-revoke"), 0);
    assert_eq!(
        shop.saved().seller.published("p1").unwrap().expiry,
        Some(PAST)
    );
}

#[test]
fn a_retire_cut_off_after_the_revoke_finishes_without_revoking_again() {
    let shop = Shop::new("plan-retire-cut", FILE);
    // As an earlier run left it: off the shop, revoked, the file not
    // changed yet.
    let mut st = shop.state(&["p100", "p1"]);
    st.seller.plans[0].revoked = true;
    st.seller.for_sale = Some(vec!["p1".into()]);
    st.seller.plan_op = Some(PlanOp::Retire { id: "p100".into() });
    let ran = run_on(&shop, st, &[], Some(ORDERS), |ctx| {
        retire(ctx, "p100", false)
    });
    ran.res.unwrap();
    assert!(ran.asked.is_empty());
    assert!(shop.w.fake.calls().is_empty());
    assert_eq!(shop.text(), FILE.replace(P100, ""));
    assert_eq!(shop.saved().seller.plan_op, None);

    // A revoke whose answer was lost: Eravon finds nothing to revoke, and
    // that counts as revoked.
    let shop = Shop::new("plan-retire-lost", FILE);
    shop.w.fake.answer(
        "seller-product-revoke@send",
        r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_GOODS_NOTHING","detail":"pd-p100 已撤下,没有一件可撤下"}"#,
        1,
    );
    let mut st = shop.state(&["p100", "p1"]);
    st.seller.for_sale = Some(vec!["p1".into()]);
    st.seller.plan_op = Some(PlanOp::Retire { id: "p100".into() });
    let ran = run_on(&shop, st, &["yes"], Some(ORDERS), |ctx| {
        retire(ctx, "p100", false)
    });
    ran.res.unwrap();
    assert_eq!(shop.count("seller-product-revoke"), 1);
    let s = shop.saved();
    assert!(s.seller.published("p100").unwrap().revoked);
    assert_eq!(s.seller.plan_op, None);
}

#[test]
fn a_file_that_cannot_be_changed_safely_is_left_as_it_was() {
    let text = "\
plans = [
  { id = \"p100\", title = \"100 GB / 30 days\", gb = 100, days = 30, price = \"5\" },
  { id = \"p1\", title = \"1 GB / 30 days\", gb = 1, days = 30, price = \"1\" },
]

[control]
rpc_urls = [\"https://rpc.example.org\"]
";
    let shop = Shop::new("plan-edit-inline", text);
    publish_answers(&shop);
    let st = shop.state(&["p100", "p1"]);
    let ran = run_on(&shop, st.clone(), &["yes"], Some(ORDERS), |ctx| {
        retire(ctx, "p1", false)
    });
    let e = ran.res.unwrap_err();
    assert!(e.contains("was left as it was"), "{e}");
    assert!(e.contains("named on line 3"), "{e}");
    assert!(e.contains("then run `sulam plan retire p1` again"), "{e}");
    assert!(ran.asked.is_empty());

    let ran = run_on(&shop, st.clone(), &["yes"], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    let e = ran.res.unwrap_err();
    assert!(e.contains("was left as it was"), "{e}");
    assert!(e.contains("add these lines at the end:"), "{e}");
    assert!(e.contains("id = \"p500\""), "{e}");
    assert!(ran.asked.is_empty());

    assert!(shop.w.fake.calls().is_empty());
    assert_eq!(shop.text(), text);
    assert!(shop.backups().is_empty());
    assert_eq!(shop.saved(), st);
}

#[test]
fn only_a_finished_control_server_install_with_a_file() {
    let shop = Shop::new("plan-where", FILE);
    let mut node = State::new(Role::Node, Network::Sepolia, Some(shop.toml.clone()));
    for st in [Step::Download, Step::System, Step::Start, Step::Done] {
        node.mark_done(st);
    }
    let ran = run_on(&shop, node.clone(), &[], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    assert!(ran.res.unwrap_err().contains("node only"));
    let ran = run_on(&shop, node, &[], Some(ORDERS), |ctx| list(ctx).map(drop));
    assert!(ran.res.unwrap_err().contains("node only"));

    let mut none = shop.state(&["p100"]);
    none.config = None;
    let ran = run_on(&shop, none, &[], Some(ORDERS), |ctx| {
        retire(ctx, "p100", true)
    });
    assert!(ran.res.unwrap_err().contains("recorded no sulam.toml"));

    let mut unfinished = shop.state(&["p100"]);
    unfinished.unmark_done(Step::Start);
    let ran = run_on(&shop, unfinished, &[], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    assert!(
        ran.res
            .unwrap_err()
            .contains("run `sulam install --resume` first")
    );

    let ran = run_on(
        &shop,
        shop.state(&["p100", "p1"]),
        &[],
        Some(ORDERS),
        |ctx| retire(ctx, "p9", false),
    );
    assert!(ran.res.unwrap_err().contains("never published"));
    assert!(shop.w.fake.calls().is_empty());
    assert_eq!(shop.text(), FILE);
}

/// During the install, a file with no plan stops step 9; `plan add` then
/// publishes the first plan and adds its block, and leaves step 10 to
/// `sulam install --resume`.
#[test]
fn add_during_the_install_publishes_the_first_plan_only() {
    let text = "[server]\ndomain = \"vpn.example.org\"\n";
    let shop = Shop::new("plan-add-installing", text);
    publish_answers(&shop);
    let mut st = shop.state(&[]);
    for s in [Step::Plan, Step::Start, Step::Done] {
        st.unmark_done(s);
    }
    let ran = run_on(&shop, st.clone(), &["yes"], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    ran.res.unwrap();
    assert!(ran.state.seller.published("p500").is_some());
    assert_eq!(ran.state.seller.plan_op, None);
    assert_eq!(shop.text(), format!("{text}\n{}", edit::block(&new_plan())));
    // Step 10 has not run: no control config, no restart.
    assert!(!shop.w.t.root().path(paths::CONTROL_CONFIG).exists());
    assert!(!ran.calls.iter().any(|c| c.starts_with("systemctl")));
    // With plans in the file already, step 9 publishes them: refused.
    let shop = Shop::new("plan-add-installing-listed", FILE);
    let ran = run_on(&shop, st, &["yes"], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    let e = ran.res.unwrap_err();
    assert!(e.contains("sulam install --resume"), "{e}");
    assert!(shop.w.fake.calls().is_empty());
}

/// `plan add` warns about a price low for the chain and asks to keep it,
/// as step 9 does.
#[test]
fn add_warns_about_a_low_price_for_the_chain() {
    let shop = Shop::new("plan-add-low", FILE);
    publish_answers(&shop);
    let mut st = shop.state(&["p100", "p1"]);
    st = {
        let mut m = State::new(Role::All, Network::EthereumMainnet, None);
        m.config = st.config.clone();
        m.tls = st.tls.clone();
        m.seller = st.seller.clone();
        m.done = st.done.clone();
        m
    };
    let ran = run_on(&shop, st, &["n"], Some(ORDERS), |ctx| add(ctx, &new_plan()));
    let e = ran.res.unwrap_err();
    assert!(
        e.contains("nothing sent") && e.contains("sulam plan add --id p500"),
        "{e}"
    );
    assert_eq!(ran.asked.len(), 1);
    assert!(
        ran.asked[0].starts_with("Keep this price for plan p500?"),
        "{:?}",
        ran.asked
    );
    assert!(shop.w.fake.calls().is_empty());
    assert_eq!(shop.text(), FILE);
}

#[test]
fn before_the_hand_back_no_plan_is_added_or_retired() {
    let shop = Shop::new("plan-unattended", FILE);
    let mut st = shop.state(&["p100", "p1"]);
    st.unattended = true;
    let ran = run_on(&shop, st.clone(), &[], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    assert!(ran.res.unwrap_err().contains("sudo sulam hand-back"));
    let ran = run_on(&shop, st, &[], Some(ORDERS), |ctx| retire(ctx, "p1", false));
    assert!(ran.res.unwrap_err().contains("sudo sulam hand-back"));
    assert!(shop.w.fake.calls().is_empty());
    assert_eq!(shop.text(), FILE);
}

/// `plan add` reads the payout address back before it publishes: the new
/// offer's revenue must go to the split (docs/design/split.md, "Payout
/// address"). A payout moved elsewhere stops it before anything is asked.
#[test]
fn add_checks_that_the_payout_is_still_the_split_first() {
    const SPLIT: &str = "0x00000000000000000000000000000000000000c5";
    let payout = |shop: &Shop, to: &str| {
        shop.w.fake.answer(
            "seller-payout-show",
            &json!({"ok": true, "key": crate::seller::testing::SELLER, "payout": to,
                "payoutOwn": false})
            .to_string(),
            0,
        );
    };
    let shop = Shop::new("plan-add-payout-moved", FILE);
    publish_answers(&shop);
    payout(&shop, "0x00000000000000000000000000000000000000d6");
    let mut st = shop.state(&["p100", "p1"]);
    st.seller.split = Some(SPLIT.into());
    let ran = run_on(&shop, st.clone(), &["yes"], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    let e = ran.res.unwrap_err();
    assert!(e.contains(SPLIT), "{e}");
    assert!(ran.asked.is_empty(), "{:?}", ran.asked);
    assert_eq!(shop.count("seller-product-publish"), 0);
    assert_eq!(shop.text(), FILE);

    let shop = Shop::new("plan-add-payout-split", FILE);
    publish_answers(&shop);
    payout(&shop, SPLIT);
    let ran = run_on(&shop, st, &["yes"], Some(ORDERS), |ctx| {
        add(ctx, &new_plan())
    });
    ran.res.unwrap();
    let calls = shop.w.fake.calls();
    let show = calls
        .iter()
        .position(|c| c.starts_with("seller-payout-show "));
    let publish = calls
        .iter()
        .position(|c| c.starts_with("seller-product-publish "));
    assert!(show.is_some() && show < publish, "{calls:?}");
}
