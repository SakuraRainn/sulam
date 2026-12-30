//! `sulam install --resume` with this release on a shop that Sulam 0.0.3 set
//! up, step 1 left out (it has its own tests): it only records Eravon
//! 0.1.7. The state and the control config in `tests/state-0.0.3/` were
//! written by 0.0.3's own code (tag v0.0.3), in its tests: a terminal
//! install, an unattended install whose hand-back finished, and one whose
//! hand-back stopped after the rotation.

use super::*;
use crate::state::{HandStep, NEW_CONTRACT, Step};
use crate::term::Scripted;

const J: &str = "0x4444444444444444444444444444444444444444";
const SPLIT: &str = "0x2222222222222222222222222222222222222222";

fn put_file(path: &std::path::Path, text: impl AsRef<[u8]>) {
    fsutil::write_atomic(path, text.as_ref(), 0o600).unwrap();
}

struct Shop {
    t: TestDir,
    fake: Fake,
    /// Whether what is sent to sign the plan lands.
    lands: std::cell::Cell<bool>,
}

struct Ran {
    res: Result<(), String>,
    state: State,
    /// What was sent, by verb and arguments.
    sent: Vec<String>,
    asked: Vec<String>,
    /// Whether the shop sold the plan when step 9 began.
    sold_before_signing: Option<bool>,
    commands: Vec<String>,
}

impl Shop {
    fn new(tag: &str, from: &str) -> Shop {
        let t = TestDir::new(tag);
        let root = t.root();
        let files = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/state-0.0.3");
        for dir in [paths::UNIT_DIR, paths::ETC_CONTROL] {
            std::fs::create_dir_all(root.path(dir)).unwrap();
        }
        let toml = t.0.join("sulam.toml");
        put_file(
            &toml,
            format!("{ONE_PLAN}{RPC}[acme]\naccept_terms = true\n"),
        );
        let mut v: Value =
            serde_json::from_slice(&std::fs::read(files.join(from).join("state.json")).unwrap())
                .unwrap();
        v["config"] = json!(toml);
        let state = root.path(paths::STATE);
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        put_file(&state, v.to_string());
        if let Ok(c) = std::fs::read(files.join(from).join("control.json")) {
            put_file(&root.path(paths::CONTROL_CONFIG), c);
        }
        put_file(&root.path(paths::ERAVON_PASS), "Ab3dE7gH");
        node_cert(&root);
        let fake = Fake::new(&t.0);
        let s = Shop {
            t,
            fake,
            lands: std::cell::Cell::new(true),
        };
        s.answers();
        s
    }

    fn put(&self, verb: &str, v: Value) {
        self.fake.answer(verb, &v.to_string(), 0);
    }

    /// Eravon 0.1.7 right after the move: no allowance on the new contract,
    /// the old offer on the board, a judge that is ready.
    fn answers(&self) {
        let token = sulam_core::Token::Usdc.address(Network::Sepolia);
        self.put(
            "seller-order-list",
            json!({"ok": true, "rows": [], "count": 0}),
        );
        self.put(
            "seller-payways-set",
            json!({"ok": true, "saved": {"autoOpen": false, "autoRelist": false}}),
        );
        self.put(
            "seller-payout-show",
            json!({"ok": true, "payout": SPLIT, "payoutOwn": false}),
        );
        self.put(
            "seller-candidate-list",
            json!({"ok": true, "candidates": [{"address": J, "kind": "judge", "label": "Ann"}]}),
        );
        self.judge(true);
        self.allowance(0);
        self.put(
            "seller-fund-setup",
            json!({"ok": true, "calls": [{"to": "0xusdc", "data": "0x"}]}),
        );
        self.put(
            "seller-fund-setup@send",
            json!({"ok": true, "sent": true, "txs": ["0xab"]}),
        );
        self.put(
            "seller-chain-list",
            json!({"ok": true, "chains": [{"chainId": 11_155_111, "nodes": ["https://n1"]}]}),
        );
        self.put("seller-product-save", json!({"ok": true, "id": "pd1", "missing": [], "fees": [{"candidate": J, "token": token, "deposit": "70000"}]}));
        self.board("eravon://open?e=L1");
        self.put("buyer-open", json!({"ok": true, "termsHash": "0x02", "openWindow": 172_800, "expiry": 4_100_000_000u64}));
        self.item("ready");
        self.put(
            "seller-product-refresh@send",
            json!({"ok": true, "sent": true, "done": [{"id": "pd1", "ok": true, "done": true}]}),
        );
        self.put("seller-product-publish@send", json!({"ok": true, "sent": true, "link": "eravon://open?e=L2", "termsHash": "0x02", "fees": []}));
    }

    fn judge(&self, ready: bool) {
        let token = sulam_core::Token::Usdc.address(Network::Sepolia);
        self.put(
            "seller-candidate-show",
            json!({"ok": true, "address": J, "kind": "judge", "label": "Ann", "detail": {"judge": {
            "accepting": true, "selectable": ready, "quotes": [{"token": token, "usable": ready}],
            "ledger": {"ok": true, "inLineage": true}}}}),
        );
    }

    fn allowance(&self, units: u64) {
        self.put(
            "seller-fund-check",
            json!({"ok": true, "allowance": units.to_string(), "former": []}),
        );
    }

    fn board(&self, link: &str) {
        self.put("seller-product-show", json!({"ok": true, "group": {"pieces": [{"id": "pd1", "link": link, "pending": [], "revoked": false}]}}));
    }

    fn item(&self, state: &str) {
        self.put("seller-product-refresh", json!({"ok": true, "feesDigest": "d1", "items": [{"id": "pd1", "state": state}], "gas": []}));
    }

    fn saved(&self) -> Vec<u8> {
        std::fs::read(self.t.root().path(paths::STATE)).unwrap()
    }

    /// One `sulam install --resume`. The board and the allowance follow what
    /// each send did, as a chain does, once it is done (`world`).
    fn resume(&self, answers: &[&str]) -> Ran {
        let root = self.t.root();
        let state = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        let before = self.fake.calls().len();
        let bin = self.fake.seat.bin.clone();
        let term = Scripted::new(answers);
        let seen = term.seen.clone();
        let mut r = runner_sending(true);
        let mut sold = None;
        let res = crate::install::run_with(
            state,
            &root,
            &mut r,
            (None, false, None, Default::default()),
            |ctx| {
                ctx.eravon_bin = Some(bin);
                ctx.term = Box::new(term);
                ctx.state = ctx.state.clone().on_eravon("0.1.7");
                ctx.save()
            },
            |_| Ok(()),
            |step, ctx| match step {
                Step::Plan => {
                    sold = Some(control_config(&self.t)["plans"][0]["for_sale"] == true);
                    // The allowance the run has just set.
                    let set = |c: &String| c.starts_with("seller-fund-setup") && c.contains("--send");
                    if self.fake.calls().iter().any(set) {
                        self.allowance(25_000_000);
                    }
                    // What the signing below puts on the board.
                    let n = self.count("seller-product-show") + 2;
                    if self.lands.get() {
                    self.fake.answer(
                        &format!("seller-product-show.{n}"),
                        r#"{"ok":true,"group":{"pieces":[{"id":"pd1","link":"eravon://open?e=L2","pending":[],"revoked":false}]}}"#,
                        0,
                    );
                    }
                    seller::plan::run(ctx)
                }
                Step::Start => start_with(ctx, &mut Fixed::new(404)),
                Step::Done => done(ctx),
                s => Err(format!("{s} ran again")),
            },
        )
        .map_err(|e| e.to_string());
        // A run cut off before the signing put nothing on the board.
        for f in std::fs::read_dir(&self.fake.dir).unwrap().flatten() {
            let name = f.file_name().into_string().unwrap();
            if name.starts_with("seller-product-show.") && name != "seller-product-show.json" {
                std::fs::remove_file(f.path()).unwrap();
            }
        }
        let mut sent = self.fake.calls()[before..].to_vec();
        sent.retain(|c| c.contains("--send true"));
        let asked = seen.borrow().asked.clone();
        Ran {
            res,
            state: State::load(&root.path(paths::STATE)).unwrap().unwrap(),
            sent,
            asked,
            sold_before_signing: sold,
            commands: r.calls,
        }
    }

    fn count(&self, verb: &str) -> usize {
        verbs(&self.fake.calls(), verb)
    }

    /// On sale with the new offer, the orders of the old one still known.
    fn sells_the_new_offer(&self, s: &State) {
        let p = &s.seller.plans[0];
        assert_eq!((p.id.as_str(), p.product.as_str()), ("p100", "pd1"));
        assert_eq!(p.terms_hash, "0x02");
        assert_eq!(p.contract.as_deref(), Some(NEW_CONTRACT));
        assert_eq!(p.key, s.seller.address);
        assert_eq!(p.settings.order_limit, Some(50));
        let path = self.t.root().path(paths::CONTROL_CONFIG);
        let cfg = sulam_control::config::Config::load(&path).unwrap();
        let plan = cfg.plan("p100").unwrap();
        assert!(plan.for_sale);
        assert_eq!(plan.link, "eravon://open?e=L2");
        for terms in ["0x01", "0x02"] {
            assert_eq!(cfg.plan_by_terms(terms).unwrap().id, "p100");
        }
    }
}

fn of<'a>(sent: &'a [String], verb: &str) -> Vec<&'a String> {
    sent.iter().filter(|c| c.starts_with(verb)).collect()
}

#[test]
fn a_terminal_install_sells_again_after_two_yeses() {
    let shop = Shop::new("v003-terminal", "terminal");
    let ran = shop.resume(&["yes", "yes"]);
    ran.res.unwrap();
    // Off sale before anything was asked; the allowance, then the signing.
    assert_eq!(ran.sold_before_signing, Some(false));
    assert!(
        ran.asked[0].contains("Send the vault allowance"),
        "{:?}",
        ran.asked
    );
    assert!(
        ran.asked[1].contains("Sign plan p100 again"),
        "{:?}",
        ran.asked
    );
    assert_eq!(ran.sent.len(), 2, "{:?}", ran.sent);
    assert!(ran.sent[0].starts_with("seller-fund-setup"));
    assert!(ran.sent[1].starts_with("seller-product-refresh"));
    assert_eq!(shop.count("seller-product-new"), 0);
    // Running orders: the control server was never stopped.
    assert!(!ran.commands.iter().any(|c| c.starts_with("systemctl stop")));
    shop.sells_the_new_offer(&ran.state);
    assert_eq!(ran.state.seller.deposits.get("p100"), Some(&70_000));
    // Then a run changes nothing and sends nothing.
    let ran = shop.resume(&[]);
    ran.res.unwrap();
    assert!(ran.sent.is_empty() && ran.asked.is_empty());
    assert_eq!(ran.sold_before_signing, None);
}

/// Each place the run can be cut off at: a rerun goes on, and over both
/// runs each transaction is sent once.
#[test]
fn a_run_cut_off_anywhere_goes_on_without_sending_twice() {
    let down = r#"{"ok":false,"reason":"E_NODE","detail":"down"}"#;
    // The call that fails, and whether what it sent had landed.
    for (tag, call, landed) in [
        ("allow", "seller-fund-setup@send", false),
        ("allow-landed", "seller-fund-setup@send", true),
        ("save", "seller-product-save", false),
        ("sign", "seller-product-refresh@send", false),
        ("sign-landed", "seller-product-refresh@send", true),
    ] {
        let shop = Shop::new(&format!("v003-cut-{tag}"), "terminal");
        shop.fake.answer(call, down, 4);
        if landed && tag.starts_with("sign") {
            // Not even the read after the send answers.
            shop.fake.answer("buyer-open", down, 4);
        }
        shop.lands.set(landed);
        let first = shop.resume(&["yes", "yes"]);
        let e = first.res.unwrap_err();
        assert!(e.contains("sulam install --resume"), "{tag}: {e}");
        assert_eq!(
            control_config(&shop.t)["plans"][0]["for_sale"],
            false,
            "{tag}"
        );
        assert_eq!(first.state.seller.plans[0].terms_hash, "0x01", "{tag}");

        // Eravon answers again.
        let _ = std::fs::remove_file(shop.fake.dir.join(format!("{call}.exit")));
        let _ = std::fs::remove_file(shop.fake.dir.join("buyer-open.exit"));
        let allowed = !tag.starts_with("allow") || landed;
        shop.answers();
        shop.allowance(if allowed { 25_000_000 } else { 0 });
        if tag == "sign-landed" {
            shop.board("eravon://open?e=L2");
        }
        shop.lands.set(true);
        let second = shop.resume(&["yes", "yes"]);
        second.res.unwrap_or_else(|e| panic!("{tag}: {e}"));
        shop.sells_the_new_offer(&second.state);
        let n = |verb| of(&second.sent, verb).len();
        assert_eq!(n("seller-fund-setup"), usize::from(!allowed), "{tag}");
        assert_eq!(
            n("seller-product-refresh"),
            usize::from(tag != "sign-landed"),
            "{tag}"
        );
    }
}

/// No judge is ready: the shop stays up, sells nothing, and a later run
/// finishes it.
#[test]
fn with_no_judge_ready_the_shop_stays_up_and_a_later_run_sells_again() {
    let shop = Shop::new("v003-judge", "terminal");
    shop.judge(false);
    let ran = shop.resume(&["yes"]);
    ran.res.unwrap();
    assert_eq!(ran.sent.len(), 1, "the allowance only: {:?}", ran.sent);
    assert_eq!(control_config(&shop.t)["plans"][0]["for_sale"], false);
    assert!(ran.state.is_done(Step::Done));
    shop.judge(true);
    let ran = shop.resume(&["yes"]);
    ran.res.unwrap();
    assert_eq!(ran.sent.len(), 1, "{:?}", ran.sent);
    shop.sells_the_new_offer(&ran.state);
}

/// The key of a finished hand-back is not the one an offer of before it was
/// signed with: Eravon tells, and the plan is published again. An offer
/// signed after it is only refreshed. Either way step 7 of the hand-back,
/// which 0.0.3 did not have, is made up for by the allowance.
#[test]
fn a_shop_whose_hand_back_0_0_3_finished_is_repaired() {
    for (tag, state, verb) in [
        ("new-key", "ready", "seller-product-refresh"),
        ("old-key", "rekeyed", "seller-product-publish"),
    ] {
        let shop = Shop::new(&format!("v003-hand-{tag}"), "after-hand-back");
        shop.item(state);
        let ran = shop.resume(&["yes", "yes"]);
        ran.res.unwrap();
        assert_eq!(ran.sold_before_signing, Some(false));
        assert_eq!(ran.sent.len(), 2, "{:?}", ran.sent);
        assert!(ran.sent[0].starts_with("seller-fund-setup"));
        assert!(ran.sent[1].starts_with(verb), "{:?}", ran.sent);
        shop.sells_the_new_offer(&ran.state);
        assert!(!ran.state.unattended);
    }
}

/// A hand-back under way comes first: nothing is run, asked or written.
#[test]
fn an_unfinished_hand_back_refuses_the_upgrade_and_changes_nothing() {
    let shop = Shop::new("v003-unfinished", "unfinished-hand-back");
    let before = shop.saved();
    let ran = shop.resume(&[]);
    let e = ran.res.unwrap_err();
    assert!(e.contains("hand-back"), "{e}");
    assert_eq!(shop.saved(), before);
    assert!(shop.fake.calls().is_empty() && ran.commands.is_empty());
    let h = ran.state.hand_back.unwrap();
    assert!(h.is_done(HandStep::Rotate) && !h.is_done(HandStep::Open));
}
