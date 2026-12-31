//! `sulam hand-back` on the fake `eravon`, in a test root.

use std::cell::RefCell;
use std::net::IpAddr;
use std::os::unix::fs::PermissionsExt;
use std::rc::Rc;

use serde_json::json;

use super::*;
use crate::eravon::testing::undone;
use crate::fsutil::mode_of;
use crate::runner::{Output, Script};
use crate::seller::testing::{SELLER, World, me_passwd};
use crate::service::Reply;
use crate::state::{Step, Tls};
use crate::term::{Scripted, Seen};

const NEW: &str = "0x1111111111111111111111111111111111111111";
const SPLIT: &str = "0x2222222222222222222222222222222222222222";
/// Fake recovery words: none is a word of any real key.
const WORDS: &str = "abandon ability able about above absent absorb abstract absurd abuse \
                     access accident";

const AGENT_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAgentAgentAgent agent@runner";
const OWNER_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOwnerOwnerOwner owner@laptop";
const ALICE_KEY: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQAlice alice@laptop";

/// The probe of step 7: nothing is reached.
struct Quiet;

impl Probe for Quiet {
    fn status(&mut self, _: &str) -> Result<u16, String> {
        Ok(404)
    }
    fn local(&mut self, _: &str) -> Result<Reply, String> {
        Err("no network in tests".into())
    }
    fn public_addrs(&mut self) -> Vec<IpAddr> {
        Vec::new()
    }
    fn pause(&mut self) {}
}

/// What `seller-fund-setup` answers for the new key before sending, in the
/// shape seen on Sepolia (Eravon 0.1.5).
fn fund(allowance: u64, calls: bool) -> String {
    let calls = if calls {
        json!([{"data": "0x095ea7b3", "from": NEW, "to": "0xt"}])
    } else {
        json!([])
    };
    json!({"ok": true, "agreement": "agreed", "allowance": allowance.to_string(),
        "available": allowance.to_string(), "balance": "26000000", "bound": true,
        "calls": calls, "fund": NEW, "sent": false, "why": "…"})
    .to_string()
}

/// The one plan of sulam.toml: Sulam has no default plan.
const P100: &str =
    "[[plans]]\nid = \"p100\"\ntitle = \"100 GB / 30 days\"\ngb = 100\ndays = 30\nprice = \"5\"\n";

struct Shop {
    w: World,
}

impl Shop {
    /// An unattended install that finished: the words file, root's and
    /// alice's keys, and Eravon's answers for a hand-back that goes well.
    fn new(tag: &str) -> Shop {
        let w = World::new(tag, true);
        let root = w.t.root();
        let words = root.path(paths::RECOVERY_WORDS);
        fs::create_dir_all(words.parent().unwrap()).unwrap();
        fs::write(&words, format!("{WORDS}\nSeller address: {SELLER}\n")).unwrap();
        fs::set_permissions(&words, fs::Permissions::from_mode(0o600)).unwrap();
        let keys = root.path(ROOT_KEYS);
        fs::create_dir_all(keys.parent().unwrap()).unwrap();
        fs::write(&keys, format!("# root\n{OWNER_KEY}\n{AGENT_KEY}\n")).unwrap();
        fs::set_permissions(&keys, fs::Permissions::from_mode(0o600)).unwrap();
        let alice = root.path("/home/alice/.ssh/authorized_keys");
        fs::create_dir_all(alice.parent().unwrap()).unwrap();
        fs::write(&alice, format!("{ALICE_KEY}\n{AGENT_KEY}\n")).unwrap();
        fs::set_permissions(&alice, fs::Permissions::from_mode(0o640)).unwrap();
        let s = Shop { w };
        s.answers();
        s
    }

    fn answers(&self) {
        let f = &self.w.fake;
        f.answer(
            "seller-vault-rotate",
            &json!({"ok": true, "continue": true, "old": SELLER, "unfinished": false,
                "orders": ["o1"], "offers": ["p1", "p2"], "deposits": [], "cases": [],
                "refused": [], "txs": 3, "txsAtMost": 5})
            .to_string(),
            0,
        );
        f.answer(
            "seller-vault-rotate@send",
            &json!({"ok": true, "continue": true, "new": NEW, "old": SELLER, "left": [],
                "sent": [{"chainId": 11155111, "tx": "0xaa", "what": "hand"}],
                "phrase": WORDS, "leftOn": ["USDC"]})
            .to_string(),
            0,
        );
        f.answer(
            "seller-vault-phrase",
            &json!({"ok": true, "address": NEW, "phrase": WORDS, "words": 12}).to_string(),
            0,
        );
        f.answer(
            "seller-wallet-former-move",
            &json!({"ok": true, "address": NEW, "from": SELLER, "sent": false,
                "moves": [{"amount": "5000000", "token": "0xt"},
                          {"amount": "1000000000000000", "token": ""}]})
            .to_string(),
            0,
        );
        f.answer(
            "seller-wallet-former-move@send",
            &json!({"ok": true, "address": NEW, "from": SELLER, "sent": true,
                "moved": [{"amount": "5000000", "token": "0xt", "tx": "0xbb"}], "paid": "1"})
            .to_string(),
            0,
        );
        // The old key gave no allowance unless a test says otherwise.
        self.old_allows("0", json!([]));
        f.answer(
            "seller-payout-set",
            &json!({"ok": true, "key": NEW, "payout": SPLIT, "resignsPending": false}).to_string(),
            0,
        );
        f.answer(
            "seller-vault-passcode",
            r#"{"ok":true,"changed":true,"wrongCount":0}"#,
            0,
        );
        // Set already unless a test says otherwise ([`Shop::allowance_missing`]).
        f.answer("seller-fund-setup", &fund(25_000_000, false), 0);
        f.answer(
            "seller-payout-show",
            &json!({"ok": true, "key": NEW, "payout": SPLIT, "payoutOwn": false}).to_string(),
            0,
        );
        // Plan p100 of sulam.toml, published under the
        // new key.
        f.answer(
            "seller-candidate-list",
            r#"{"ok":true,"candidates":[{"address":"0x4444444444444444444444444444444444444444"}]}"#,
            0,
        );
        f.answer(
            "seller-product-new",
            r#"{"ok":true,"id":"pd1","missing":[],"fees":[]}"#,
            0,
        );
        f.answer(
            "seller-product-publish@send",
            r#"{"ok":true,"sent":true,"link":"eravon://open?e=L1","termsHash":"0x01","postedTx":"0x34"}"#,
            0,
        );
        f.answer(
            "seller-chain-list",
            r#"{"ok":true,"chains":[{"chainId":11155111,"nodes":["https://n1"]}]}"#,
            0,
        );
        f.answer(
            "buyer-open",
            &json!({"ok": true, "chainId": 11155111, "openWindow": 172_800,
                "termsHash": "0x01", "expiry": 4_000_000_000u64,
                "stored": "", "storedWhy": "no buyer key"})
            .to_string(),
            0,
        );
    }

    /// The new key has no allowance yet: call `n` of `seller-fund-setup`
    /// lists one transaction, and a send lands.
    fn allowance_missing(&self, n: u32) {
        let f = &self.w.fake;
        f.answer(&format!("seller-fund-setup.{n}"), &fund(0, true), 0);
        f.answer(
            "seller-fund-setup@send",
            &json!({"ok": true, "allowance": "0", "fund": NEW, "txs": ["0xcc"]}).to_string(),
            0,
        );
    }

    /// What the old key still allows Eravon's contracts to draw.
    fn old_allows(&self, now: &str, former: Value) {
        self.w.fake.answer(
            "seller-fund-check",
            &json!({"ok": true, "allowance": now, "balance": "5000000", "fund": SELLER,
                "former": former})
            .to_string(),
            0,
        );
    }

    fn state(&self) -> State {
        let mut s = self.w.state(true);
        s.tls = Some(Tls {
            domain: "vpn.example.org".into(),
            directory: "https://acme.example.org/directory".into(),
            not_after: 0,
            terms_agreed: true,
        });
        for &st in Step::for_role(Role::All) {
            s.mark_done(st);
        }
        s.seller.split = Some(SPLIT.into());
        // Step 9 published nothing: the plans wait for the hand-back.
        s.seller.plans_wait = true;
        s.seller.for_sale = Some(vec![]);
        s.unattended = true;
        s.install_user = Some("alice".into());
        s
    }

    fn path(&self, p: &str) -> PathBuf {
        self.w.t.root().path(p)
    }

    fn calls_of(&self, verb: &str) -> Vec<String> {
        self.w
            .fake
            .calls()
            .into_iter()
            .filter(|c| c.starts_with(&format!("{verb} ")))
            .collect()
    }
}

struct Ran {
    res: Result<(), String>,
    state: State,
    asked: Vec<String>,
    shown: Vec<String>,
    calls: Vec<String>,
}

/// Runs the hand-back on `state` (saved first), answering `answers`.
fn hand_back(shop: &Shop, state: State, answers: &[&str], term_on: bool) -> Ran {
    let root = shop.w.t.root();
    state.save(&root.path(paths::STATE)).unwrap();
    let mut r = Script::new(|cmd| match cmd {
        "getent passwd sulam" => Output::code(0, &me_passwd()),
        c if c.starts_with("getent passwd sulam-") => {
            Output::code(0, &crate::seller::testing::me_passwd_of(c))
        }
        "getent passwd alice" => Output::code(0, "alice:x:1000:1000::/home/alice:/bin/bash\n"),
        _ => Output::code(0, ""),
    });
    let mut term = Scripted::new(answers);
    term.interactive = term_on;
    let seen: Rc<RefCell<Seen>> = term.seen.clone();
    // Plan p100: Sulam has no default plan.
    let mut config = Config::parse(P100).unwrap();
    config.control.rpc_urls = vec!["https://rpc.example.org".into()];
    let (res, state) = {
        let mut ctx = Ctx::new(&root, &mut r, config, state, Box::new(term));
        ctx.eravon_bin = Some(shop.w.fake.seat.bin.clone());
        let res = run_on(
            &mut ctx,
            &mut Outside {
                probe: &mut Quiet,
                sudo_user: None,
            },
        );
        (res, ctx.state)
    };
    let seen = seen.borrow();
    Ran {
        res,
        state,
        asked: seen.asked.clone(),
        shown: seen.shown.clone(),
        calls: r.calls,
    }
}

/// The answers of steps 1–5 when all goes well: remove key 2 (the agent's
/// in root's file) and 5 (in alice's), set a password, then yes to each
/// transaction and the words asked back.
const ALL_YES: &[&str] = &[
    "2 4", "yes", "yes", // keys, then passwd
    "y", "", "", "<word>", "<word>", "<word>", // rotation and its words
    "y",      // former-move
    "y",      // payout-set
    "y",      // publish plan p100
];

fn saved_text(shop: &Shop) -> String {
    fs::read_to_string(shop.path(paths::STATE)).unwrap()
}

#[test]
fn a_hand_back_runs_every_step_in_order_and_opens_the_shop() {
    let shop = Shop::new("hb-all");
    let old_pass = fs::read_to_string(shop.path(paths::ERAVON_PASS)).unwrap();
    let ran = hand_back(&shop, shop.state(), ALL_YES, true);
    ran.res.unwrap();

    // Step 1: the named keys gone, the others kept, mode kept.
    let root_keys = fs::read_to_string(shop.path(ROOT_KEYS)).unwrap();
    assert_eq!(root_keys, format!("# root\n{OWNER_KEY}\n"));
    let alice = shop.path("/home/alice/.ssh/authorized_keys");
    assert_eq!(
        fs::read_to_string(&alice).unwrap(),
        format!("{ALICE_KEY}\n")
    );
    assert_eq!(mode_of(&alice).unwrap(), 0o640);
    assert_eq!(mode_of(&shop.path(ROOT_KEYS)).unwrap(), 0o600);
    assert!(
        ran.calls.contains(&"tty:passwd root".to_string()),
        "{:?}",
        ran.calls
    );

    // Every transaction was asked for, though confirm_transactions is
    // true only by default: the hand-back asks whatever it says.
    let asked = ran.asked.join("\n");
    for q in [
        "Send the rotation (at most 5 transactions)?",
        "Move it to the new key?",
        "Set the split as the new key's payout address?",
        "Publish plan p100 on the chain?",
    ] {
        assert!(asked.contains(q), "{q} not in {asked}");
    }

    // Eravon, in order: rotation listed, then sent with --continue true
    // and --leave-coins true; never --continue false, --revoke or
    // --let-expire.
    let calls = shop.w.fake.calls();
    let verbs: Vec<&str> = calls.iter().map(|c| c.split(' ').next().unwrap()).collect();
    assert_eq!(
        verbs,
        [
            "seller-vault-rotate",
            "seller-vault-rotate",
            "seller-wallet-former-move",
            "seller-fund-check",
            "seller-wallet-former-move",
            "seller-payout-set",
            "seller-vault-passcode",
            "seller-fund-setup",
            "seller-payout-show",
            "seller-candidate-list",
            "seller-product-new",
            "seller-product-publish",
            "seller-chain-list",
            "buyer-open",
        ],
        "{calls:?}"
    );
    let all = calls.join("\n");
    assert!(!all.contains("--continue false"), "{all}");
    assert!(
        !all.contains("--revoke") && !all.contains("--let-expire"),
        "{all}"
    );
    assert!(calls[0].contains("--continue true") && !calls[0].contains("--send"));
    assert!(
        calls[1].contains("--continue true --leave-coins true --send true"),
        "{}",
        calls[1]
    );
    assert!(calls[2].contains(&format!("--former {SELLER} --token ")));
    assert!(calls[3].contains(&format!("--address {SELLER} --token ")));
    assert!(calls[4].ends_with("--send true"));
    assert!(
        calls[5].contains(&format!("--address {SPLIT} --again {SPLIT} --who {NEW}")),
        "{}",
        calls[5]
    );
    // The passcode only by file.
    assert!(
        calls[6].contains("--new-passcode-file <file> --again-file <file>"),
        "{}",
        calls[6]
    );
    // No seller-vault-phrase: the rotation's own answer had the words.
    assert!(shop.calls_of("seller-vault-phrase").is_empty());

    // The words were shown on the terminal, and three asked back.
    assert_eq!(
        ran.shown.iter().filter(|s| s.contains("abandon")).count(),
        1
    );

    // Step 6: the passcode Eravon was given is the one kept, new, root only.
    let pass = fs::read_to_string(shop.path(paths::ERAVON_PASS)).unwrap();
    assert_ne!(pass, old_pass);
    let given = fs::read_to_string(shop.w.fake.dir.join("new-passcode.log")).unwrap();
    assert_eq!(given.trim(), pass);
    assert_eq!(mode_of(&shop.path(paths::ERAVON_PASS)).unwrap(), 0o600);
    assert!(!shop.path(paths::ERAVON_PASS_NEW).exists());
    assert!(!shop.path(paths::RECOVERY_WORDS).exists());

    // Step 7: the new key recorded, the mark cleared, the shop open.
    assert_eq!(ran.state.seller.address.as_deref(), Some(NEW));
    assert!(!ran.state.unattended);
    let hb = ran.state.hand_back.as_ref().unwrap();
    assert_eq!(hb.old.as_deref(), Some(SELLER));
    assert_eq!(hb.new.as_deref(), Some(NEW));
    assert_eq!(hb.done.len(), 9);
    // Plan p100 published once, under the new key, and for sale.
    assert!(!ran.state.seller.plans_wait);
    assert_eq!(ran.state.seller.plans.len(), 1);
    assert_eq!(ran.state.seller.plans[0].link, "eravon://open?e=L1");
    assert!(!hb.lock_sent);
    let control: Value =
        serde_json::from_str(&fs::read_to_string(shop.path(paths::CONTROL_CONFIG)).unwrap())
            .unwrap();
    assert!(control.get("not_open").is_none(), "{control}");
    assert_eq!(control["plans"][0]["id"], "p100", "{control}");
    assert_eq!(control["plans"][0]["for_sale"], true, "{control}");
    let sys = ran.calls.join("\n");
    let pos = |s: &str| sys.find(s).unwrap_or_else(|| panic!("{s} not in {sys}"));
    assert!(pos("systemctl stop sulam-control.service") < pos("systemctl enable --now"));
    assert!(sys.lines().last().unwrap().ends_with("send on"), "{sys}");

    // No word reached the state.
    let text = saved_text(&shop);
    for w in WORDS.split_whitespace() {
        assert!(!text.contains(w), "{w} in {text}");
    }

    // Run again: everything done earlier, the old key only looked at,
    // nothing sent or asked.
    old_key_empty(&shop);
    let before = shop.w.fake.calls().len();
    let again = hand_back(&shop, ran.state, &[], true);
    again.res.unwrap();
    let looked = shop.w.fake.calls().split_off(before);
    assert_eq!(looked.len(), 2, "{looked:?}");
    assert!(looked.iter().all(|c| !c.contains("--send")), "{looked:?}");
    assert!(again.asked.is_empty(), "{:?}", again.asked);
}

#[test]
fn without_a_terminal_it_does_nothing() {
    let shop = Shop::new("hb-noterm");
    let ran = hand_back(&shop, shop.state(), &[], false);
    let e = ran.res.unwrap_err();
    assert!(e.contains("on a terminal"), "{e}");
    assert!(ran.calls.is_empty(), "{:?}", ran.calls);
    assert!(shop.w.fake.calls().is_empty());
    assert!(ran.state.hand_back.is_none());
}

#[test]
fn it_runs_on_a_finished_control_server_only() {
    let shop = Shop::new("hb-ready");
    let mut st = shop.state();
    st.done.pop();
    let e = hand_back(&shop, st, &[], true).res.unwrap_err();
    assert!(e.contains("has not finished"), "{e}");
    assert!(shop.w.fake.calls().is_empty());
}

#[test]
fn keys_and_password_are_kept_only_by_an_explicit_answer() {
    let shop = Shop::new("hb-keep");
    let before = fs::read_to_string(shop.path(ROOT_KEYS)).unwrap();
    // A wrong number asks again; "none" keeps all; "maybe" asks again,
    // "skip" skips passwd. Then a no to the rotation stops.
    let ran = hand_back(
        &shop,
        shop.state(),
        &["9", "none", "maybe", "skip", "n"],
        true,
    );
    let e = ran.res.unwrap_err();
    assert!(e.contains("nothing sent"), "{e}");
    assert_eq!(fs::read_to_string(shop.path(ROOT_KEYS)).unwrap(), before);
    assert!(
        !ran.calls.iter().any(|c| c.starts_with("tty:")),
        "{:?}",
        ran.calls
    );
    let numbers = ran
        .asked
        .iter()
        .filter(|a| a.starts_with("Numbers of the keys"))
        .count();
    assert_eq!(numbers, 2);
    // Step 1 is done; the rotation was only listed.
    let hb = ran.state.hand_back.as_ref().unwrap();
    assert!(hb.is_done(HandStep::Root));
    assert!(!hb.is_done(HandStep::Rotate));
    assert_eq!(shop.calls_of("seller-vault-rotate").len(), 1);
    assert!(!shop.w.fake.calls().join("\n").contains("--send true"));
    // The control server was stopped and says so.
    assert!(e.contains("stays stopped"), "{e}");

    // No answer at all removes nothing and stops.
    let shop = Shop::new("hb-keep-eof");
    let e = hand_back(&shop, shop.state(), &[], true).res.unwrap_err();
    assert!(e.contains("no key was removed"), "{e}");
}

#[test]
fn a_rotation_part_way_shows_the_words_once_and_a_rerun_finishes_it() {
    let shop = Shop::new("hb-part");
    let f = &shop.w.fake;
    // Call 1 lists, call 2 sends; the rerun's are 3 and 4.
    f.answer(
        "seller-vault-rotate@send.2",
        &json!({"ok": true, "new": NEW, "old": SELLER, "phrase": WORDS, "sent": [],
            "left": [{"chainId": 11155111, "id": "hand", "why": "the node did not answer"}]})
        .to_string(),
        0,
    );
    f.answer(
        "seller-vault-rotate@send.4",
        &json!({"ok": true, "new": NEW, "old": SELLER, "left": [], "sent": []}).to_string(),
        0,
    );
    let ran = hand_back(
        &shop,
        shop.state(),
        &["none", "skip", "y", "", "", "<word>", "<word>", "<word>"],
        true,
    );
    let e = ran.res.unwrap_err();
    assert!(
        e.contains("not finished") && e.contains("the node did not answer"),
        "{e}"
    );
    for w in WORDS.split_whitespace() {
        assert!(!e.contains(w), "{e}");
    }
    let hb = ran.state.hand_back.clone().unwrap();
    assert_eq!(hb.new.as_deref(), Some(NEW));
    assert!(hb.is_done(HandStep::Confirm) && !hb.is_done(HandStep::Rotate));

    // The rerun asks again before sending; the words are not shown again.
    let ran = hand_back(&shop, ran.state, &["y", "y", "y", "y"], true);
    ran.res.unwrap();
    assert!(ran.shown.is_empty());
    assert!(shop.calls_of("seller-vault-phrase").is_empty());
    assert_eq!(ran.state.seller.address.as_deref(), Some(NEW));
}

/// Eravon 0.1.7 answers a rotation part way as a refusal that keeps its
/// members: the new key is recorded and its words are shown all the same.
#[test]
fn a_rotation_refused_part_way_still_shows_the_words_and_records_the_key() {
    let shop = Shop::new("hb-undone");
    let f = &shop.w.fake;
    f.answer(
        "seller-vault-rotate@send.2",
        &undone(
            &json!({"new": NEW, "old": SELLER, "phrase": WORDS, "sent": [],
                "left": [{"chainId": 11155111, "id": "hand", "why": "the node did not answer"}]})
            .to_string(),
            "rotate",
            "E_CHAIN_TRANSPORT",
            "hand: the node did not answer",
        ),
        4,
    );
    f.answer(
        "seller-vault-rotate@send.4",
        &json!({"ok": true, "new": NEW, "old": SELLER, "left": [], "sent": []}).to_string(),
        0,
    );
    let ran = hand_back(
        &shop,
        shop.state(),
        &["none", "skip", "y", "", "", "<word>", "<word>", "<word>"],
        true,
    );
    let e = ran.res.unwrap_err();
    assert!(e.contains("the node did not answer"), "{e}");
    assert_eq!(
        ran.shown.iter().filter(|s| s.contains("abandon")).count(),
        1
    );
    for w in WORDS.split_whitespace() {
        assert!(!e.contains(w), "{e}");
        assert!(!saved_text(&shop).contains(&format!("{w} ")));
    }
    let hb = ran.state.hand_back.clone().unwrap();
    assert_eq!(hb.new.as_deref(), Some(NEW));
    assert!(hb.is_done(HandStep::Confirm) && !hb.is_done(HandStep::Rotate));

    // The rerun finishes it; the words are not shown again.
    let ran = hand_back(&shop, ran.state, &["y", "y", "y", "y"], true);
    ran.res.unwrap();
    assert!(ran.shown.is_empty());
    assert!(!ran.state.hand_back.unwrap().rotate_sent);
}

/// Eravon's listing once the rotation has finished: the new key is in
/// office. A send is refused (0.1.7).
fn rotation_finished(shop: &Shop) {
    let f = &shop.w.fake;
    f.answer(
        "seller-vault-rotate",
        &json!({"ok": true, "continue": true, "old": NEW, "unfinished": false, "refused": [],
            "txs": 1, "txsAtMost": 1})
        .to_string(),
        0,
    );
    f.answer(
        "seller-vault-rotate@send",
        &undone("{}", "rotate", "E_V_ROTATE_NOTHING_LEFT", "done already"),
        1,
    );
}

fn after_root(shop: &Shop, rotate_sent: bool) -> State {
    let mut st = shop.state();
    st.hand_back = Some(HandBack {
        done: vec![HandStep::Root],
        old: Some(SELLER.into()),
        rotate_sent,
        ..HandBack::default()
    });
    st
}

/// Cut off after the rotation finished and before its answer was read: the
/// rerun sends no second rotation and gets the words from Eravon.
#[test]
fn a_rotation_finished_by_a_cut_run_is_not_sent_again() {
    let shop = Shop::new("hb-cut-rotate");
    rotation_finished(&shop);
    let ran = hand_back(
        &shop,
        after_root(&shop, true),
        &["", "", "<word>", "<word>", "<word>", "y", "y", "y"],
        true,
    );
    ran.res.unwrap();
    assert!(!ran.asked.iter().any(|a| a.contains("Send the rotation")));
    assert!(
        shop.calls_of("seller-vault-rotate")
            .iter()
            .all(|c| !c.contains("--send"))
    );
    assert_eq!(shop.calls_of("seller-vault-phrase").len(), 1);
    assert_eq!(ran.state.seller.address.as_deref(), Some(NEW));
}

/// Nothing left to rotate, but this hand-back never sent a rotation: someone
/// else did, and has the words. It must not count as done.
#[test]
fn a_rotation_someone_else_finished_is_not_taken_for_this_one() {
    let shop = Shop::new("hb-foreign");
    rotation_finished(&shop);
    let ran = hand_back(&shop, after_root(&shop, false), &["y"], true);
    let e = ran.res.unwrap_err();
    assert!(e.contains("not by this hand-back"), "{e}");
    let hb = ran.state.hand_back.unwrap();
    assert!(!hb.is_done(HandStep::Rotate) && hb.new.is_none() && !hb.rotate_sent);
}

/// ETH worth less than the fee of moving it stays, whether Eravon says so
/// when it lists the move or when it sends it.
#[test]
fn eth_too_small_to_move_is_a_done_move() {
    for (tag, name) in [
        ("hb-dust-list", "seller-wallet-former-move"),
        ("hb-dust-send", "seller-wallet-former-move@send"),
    ] {
        let shop = Shop::new(tag);
        shop.w.fake.answer(
            name,
            &undone("{}", "P7", "E_P7_FORMER_FEE", "fee not covered"),
            1,
        );
        let mut answers = ALL_YES.to_vec();
        if tag == "hb-dust-list" {
            answers.remove(9);
        }
        let ran = hand_back(&shop, shop.state(), &answers, true);
        ran.res.unwrap();
        assert!(ran.state.hand_back.unwrap().is_done(HandStep::Move));
    }
}

/// A move that landed though Eravon kept no record of it is said to be sent.
#[test]
fn a_send_eravon_could_not_record_is_not_called_unsent() {
    let shop = Shop::new("hb-unkept");
    shop.w.fake.answer(
        "seller-wallet-former-move@send",
        &undone("{}", "P7", "E_LOCAL_AFTER_SEND", "0xbb landed (disk full)"),
        1,
    );
    let e = hand_back(&shop, shop.state(), ALL_YES, true)
        .res
        .unwrap_err();
    assert!(e.contains("it is on the chain"), "{e}");
}

#[test]
fn a_rotation_that_answers_another_new_key_stops() {
    let shop = Shop::new("hb-other");
    let mut st = shop.state();
    st.hand_back = Some(HandBack {
        done: vec![HandStep::Root],
        old: Some(SELLER.into()),
        new: Some("0x3333333333333333333333333333333333333333".into()),
        lock_sent: false,
        rotate_sent: false,
    });
    let e = hand_back(&shop, st, &["y"], true).res.unwrap_err();
    assert!(e.contains("an earlier run recorded"), "{e}");
}

#[test]
fn a_rotation_run_without_words_asks_eravon_for_them() {
    let shop = Shop::new("hb-phrase");
    shop.w.fake.answer(
        "seller-vault-rotate@send",
        &json!({"ok": true, "new": NEW, "old": SELLER, "left": [], "sent": []}).to_string(),
        0,
    );
    let ran = hand_back(
        &shop,
        shop.state(),
        &[
            "none", "skip", "y", "", "", "<word>", "<word>", "<word>", "y", "y", "y",
        ],
        true,
    );
    ran.res.unwrap();
    let phrase = shop.calls_of("seller-vault-phrase");
    assert_eq!(phrase.len(), 1);
    assert!(
        phrase[0].contains(&format!("--address {NEW}")),
        "{phrase:?}"
    );
    assert_eq!(
        ran.shown.iter().filter(|s| s.contains("abandon")).count(),
        1
    );
}

#[test]
fn words_not_confirmed_stop_and_a_rerun_shows_them_again() {
    let shop = Shop::new("hb-unconfirmed");
    let mut answers = vec!["none", "skip", "y", ""];
    for _ in 0..3 {
        answers.extend(["", "wrong"]);
    }
    let ran = hand_back(&shop, shop.state(), &answers, true);
    let e = ran.res.unwrap_err();
    assert!(e.contains("not confirmed"), "{e}");
    for w in WORDS.split_whitespace() {
        assert!(!e.contains(w), "{e}");
    }
    let hb = ran.state.hand_back.clone().unwrap();
    // The rotation itself is done; only the words are left.
    assert!(hb.is_done(HandStep::Rotate));
    assert!(!hb.is_done(HandStep::Confirm));
    let sends = shop
        .calls_of("seller-vault-rotate")
        .iter()
        .filter(|c| c.contains("--send true"))
        .count();
    assert_eq!(sends, 1);

    // The rerun sends nothing again: Eravon shows the words (step 3).
    let ran = hand_back(
        &shop,
        ran.state,
        &["", "", "<word>", "<word>", "<word>", "y", "y", "y"],
        true,
    );
    ran.res.unwrap();
    assert_eq!(shop.calls_of("seller-vault-phrase").len(), 1);
    assert_eq!(shop.calls_of("seller-vault-rotate").len(), 2);
}

#[test]
fn nothing_on_the_old_key_is_a_done_move() {
    let shop = Shop::new("hb-nothing");
    shop.w.fake.answer(
        "seller-wallet-former-move",
        r#"{"ok":false,"reason":"E_P7_AMOUNT","detail":"nothing that moves"}"#,
        1,
    );
    let ran = hand_back(
        &shop,
        shop.state(),
        &[
            "none", "skip", "y", "", "", "<word>", "<word>", "<word>", "y", "y",
        ],
        true,
    );
    ran.res.unwrap();
    assert!(!ran.asked.iter().any(|a| a.starts_with("Move it")));
    assert_eq!(shop.calls_of("seller-wallet-former-move").len(), 1);
}

/// A state cut off while the new passcode was being handed over.
fn cut_at_lock(shop: &Shop) -> State {
    let mut st = shop.state();
    st.hand_back = Some(HandBack {
        done: vec![
            HandStep::Root,
            HandStep::Rotate,
            HandStep::Confirm,
            HandStep::Move,
            HandStep::Payout,
        ],
        old: Some(SELLER.into()),
        new: Some(NEW.into()),
        lock_sent: true,
        rotate_sent: false,
    });
    let side = shop.path(paths::ERAVON_PASS_NEW);
    fs::write(&side, "Zz9yX8wV").unwrap();
    fs::set_permissions(&side, fs::Permissions::from_mode(0o600)).unwrap();
    shop.w.fake.answer(
        "seller-vault-list",
        r#"{"ok":true,"count":2,"locked":true,"wrongCount":0}"#,
        0,
    );
    st
}

#[test]
fn a_cut_after_the_passcode_changed_keeps_the_new_one() {
    let shop = Shop::new("hb-cut-new");
    let st = cut_at_lock(&shop);
    shop.w.fake.answer(
        "seller-vault-unlock",
        r#"{"ok":true,"door":"open","open":true,"opened":true,"wrongCount":0}"#,
        0,
    );
    let ran = hand_back(&shop, st, &["y"], true);
    ran.res.unwrap();
    assert!(shop.calls_of("seller-vault-passcode").is_empty());
    assert_eq!(shop.calls_of("seller-vault-unlock").len(), 1);
    assert_eq!(
        fs::read_to_string(shop.path(paths::ERAVON_PASS)).unwrap(),
        "Zz9yX8wV"
    );
    assert!(!shop.path(paths::ERAVON_PASS_NEW).exists());
    assert!(!shop.path(paths::RECOVERY_WORDS).exists());
}

#[test]
fn a_cut_before_the_passcode_changed_changes_it_again() {
    let shop = Shop::new("hb-cut-old");
    let st = cut_at_lock(&shop);
    shop.w.fake.answer(
        "seller-vault-unlock",
        r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_VAULT_PASSCODE","detail":"wrong"}"#,
        1,
    );
    let ran = hand_back(&shop, st, &["y"], true);
    ran.res.unwrap();
    assert_eq!(shop.calls_of("seller-vault-passcode").len(), 1);
    // The side file's passcode was the one given, and is kept.
    assert_eq!(
        fs::read_to_string(shop.path(paths::ERAVON_PASS)).unwrap(),
        "Zz9yX8wV"
    );
}

#[test]
fn a_cut_with_many_wrong_tries_tries_nothing() {
    let shop = Shop::new("hb-cut-wrong");
    let st = cut_at_lock(&shop);
    shop.w.fake.answer(
        "seller-vault-list",
        r#"{"ok":true,"count":2,"locked":true,"wrongCount":3}"#,
        0,
    );
    let e = hand_back(&shop, st, &[], true).res.unwrap_err();
    assert!(e.contains("wrong passcodes"), "{e}");
    assert!(shop.calls_of("seller-vault-unlock").is_empty());
    assert!(shop.calls_of("seller-vault-passcode").is_empty());
    assert!(shop.path(paths::RECOVERY_WORDS).exists());
}

#[test]
fn a_refused_passcode_change_clears_the_mark_and_keeps_the_old_passcode() {
    let shop = Shop::new("hb-lock-refused");
    let mut st = cut_at_lock(&shop);
    st.hand_back.as_mut().unwrap().lock_sent = false;
    let old = fs::read_to_string(shop.path(paths::ERAVON_PASS)).unwrap();
    shop.w.fake.answer(
        "seller-vault-passcode",
        r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_VAULT_PASSCODE","detail":"wrong"}"#,
        1,
    );
    let ran = hand_back(&shop, st, &[], true);
    assert!(ran.res.is_err());
    assert!(!ran.state.hand_back.unwrap().lock_sent);
    assert_eq!(
        fs::read_to_string(shop.path(paths::ERAVON_PASS)).unwrap(),
        old
    );
    assert!(shop.path(paths::RECOVERY_WORDS).exists());
}

#[test]
fn a_key_line_is_listed_without_its_key() {
    assert_eq!(
        describe("no-pty ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOwnerOwnerOwner owner@laptop"),
        "ssh-ed25519 …erOwnerOwner owner@laptop"
    );
}

#[test]
fn the_shop_opens_only_after_the_plans_are_published() {
    let shop = Shop::new("hb-plans");
    let mut st = cut_at_lock(&shop);
    let hb = st.hand_back.as_mut().unwrap();
    hb.done.push(HandStep::Lock);
    hb.lock_sent = false;
    // A no to the plan: nothing published, the shop stays closed.
    let ran = hand_back(&shop, st, &["n"], true);
    let e = ran.res.unwrap_err();
    assert!(e.contains("Publish plan p100"), "{e}");
    assert!(shop.calls_of("seller-product-publish").is_empty());
    assert!(ran.state.seller.plans_wait && ran.state.unattended);
    let sys = ran.calls.join("\n");
    assert!(
        !sys.contains("enable --now") && !sys.contains("send on"),
        "{sys}"
    );

    // A cut after the publish, before its open window was read: the rerun
    // reads it and publishes nothing again, then opens the shop.
    shop.w.fake.answer(
        "buyer-open.1",
        r#"{"ok":false,"reason":"E_NODE","detail":"down"}"#,
        4,
    );
    let ran = hand_back(&shop, ran.state, &["y"], true);
    assert!(ran.res.is_err());
    assert_eq!(shop.calls_of("seller-product-publish").len(), 1);
    assert!(!ran.calls.join("\n").contains("send on"));
    let ran = hand_back(&shop, ran.state, &[], true);
    ran.res.unwrap();
    assert_eq!(shop.calls_of("seller-product-publish").len(), 1);
    assert_eq!(shop.calls_of("buyer-open").len(), 2);
    assert!(
        ran.calls.last().unwrap().ends_with("send on"),
        "{:?}",
        ran.calls
    );
    assert!(!ran.state.seller.plans_wait);
}

/// Review E2: before hand-back 8 publishes a plan, the payout address in
/// force is read back; if it is not the split, nothing is published and
/// the payout is not set by this step.
#[test]
fn plans_wait_when_the_payout_is_not_the_split() {
    let shop = Shop::new("hb-plans-payout");
    let mut st = cut_at_lock(&shop);
    let hb = st.hand_back.as_mut().unwrap();
    hb.done.push(HandStep::Lock);
    hb.lock_sent = false;
    shop.w.fake.answer(
        "seller-payout-show",
        &json!({"ok": true, "key": NEW, "payout": NEW, "payoutOwn": true}).to_string(),
        0,
    );
    let before = shop.calls_of("seller-payout-set").len();
    let ran = hand_back(&shop, st, &["y"], true);
    let e = ran.res.unwrap_err();
    assert!(e.contains("Hand-back 8"), "{e}");
    assert!(e.contains("seller key itself"), "{e}");
    assert!(shop.calls_of("seller-product-publish").is_empty());
    assert!(shop.calls_of("seller-product-new").is_empty());
    assert_eq!(shop.calls_of("seller-payout-set").len(), before);
    assert!(ran.state.seller.plans_wait);
}

/// Seen on Sepolia with 0.0.3: the hand-back moved the token to the new key
/// but never let Eravon draw it, so no buyer could pay. The allowance is
/// asked for on the terminal, sent for the new key after the token moved and
/// before the first plan is published, and not sent again by a rerun.
#[test]
fn the_new_key_gets_the_allowance_before_the_first_publish() {
    let shop = Shop::new("hb-allow");
    shop.allowance_missing(1);
    let mut answers = ALL_YES.to_vec();
    answers.push("y");
    let ran = hand_back(&shop, shop.state(), &answers, true);
    ran.res.unwrap();
    let calls = shop.w.fake.calls();
    let at = |what: &str| {
        calls
            .iter()
            .position(|c| c.starts_with(what))
            .unwrap_or_else(|| panic!("{what} not in {calls:?}"))
    };
    let setups = shop.calls_of("seller-fund-setup");
    assert_eq!(setups.len(), 2, "{setups:?}");
    for c in &setups {
        assert!(c.contains(&format!("--address {NEW} ")), "{c}");
        assert!(c.contains("--amount 25000000"), "{c}");
    }
    assert!(!setups[0].contains("--send") && setups[1].ends_with("--send true"));
    let sent = calls.iter().position(|c| *c == setups[1]).unwrap();
    let moved = calls
        .iter()
        .rposition(|c| c.starts_with("seller-wallet-former-move "))
        .unwrap();
    assert!(
        moved < sent && sent < at("seller-product-new "),
        "{calls:?}"
    );
    assert!(
        ran.asked
            .iter()
            .any(|a| a.contains("Send the vault allowance?")),
        "{:?}",
        ran.asked
    );

    // Run again: it looks at the old key only, and sends nothing.
    let before = calls.len();
    hand_back(&shop, ran.state, &[], true).res.unwrap();
    let looked = shop.w.fake.calls().split_off(before);
    assert_eq!(looked.len(), 2, "{looked:?}");
    assert!(looked.iter().all(|c| !c.contains("--send")), "{looked:?}");
}

/// A no sends nothing and is asked again by a rerun; nothing is published
/// meanwhile, and the shop stays closed.
#[test]
fn a_no_to_the_allowance_sends_nothing_and_a_rerun_asks_again() {
    let shop = Shop::new("hb-allow-no");
    shop.allowance_missing(1);
    shop.allowance_missing(2);
    let mut answers = ALL_YES.to_vec();
    *answers.last_mut().unwrap() = "n";
    let ran = hand_back(&shop, shop.state(), &answers, true);
    let e = ran.res.unwrap_err();
    assert!(
        e.contains("Hand-back 7") && e.contains("nothing sent"),
        "{e}"
    );
    assert_eq!(shop.calls_of("seller-fund-setup").len(), 1);
    assert!(shop.calls_of("seller-product-new").is_empty());
    assert!(ran.state.unattended);

    let ran = hand_back(&shop, ran.state, &["y", "y"], true);
    ran.res.unwrap();
    let setups = shop.calls_of("seller-fund-setup");
    assert_eq!(setups.len(), 3, "{setups:?}");
    assert!(setups[2].ends_with("--send true"));
}

/// A cut after the send and before its record: Eravon lists nothing more,
/// so nothing is asked or sent again.
#[test]
fn an_allowance_already_there_is_not_asked_or_sent() {
    let shop = Shop::new("hb-allow-there");
    let ran = hand_back(&shop, shop.state(), ALL_YES, true);
    ran.res.unwrap();
    let setups = shop.calls_of("seller-fund-setup");
    assert_eq!(setups.len(), 1, "{setups:?}");
    assert!(!setups[0].contains("--send"));
    assert!(!ran.asked.iter().any(|a| a.contains("allowance")));
}

/// A state as 0.0.3 wrote it, with these hand-back steps done.
fn from_0_0_3(shop: &Shop, done: Value) -> State {
    let mut v = serde_json::to_value(shop.state()).unwrap();
    v["hand_back"] = json!({"done": done, "old": SELLER, "new": NEW});
    serde_json::from_value(v).unwrap()
}

#[test]
fn a_hand_back_cut_off_under_0_0_3_gets_the_allowance_when_continued() {
    let shop = Shop::new("hb-allow-cut");
    shop.allowance_missing(1);
    let st = from_0_0_3(
        &shop,
        json!(["root", "rotate", "confirm", "move", "payout", "lock"]),
    );
    let ran = hand_back(&shop, st, &["y", "y"], true);
    ran.res.unwrap();
    assert_eq!(shop.calls_of("seller-fund-setup").len(), 2);
    assert!(shop.calls_of("seller-vault-rotate").is_empty());
    assert!(ran.state.hand_back.unwrap().is_done(HandStep::Allow));
}

/// A hand-back 0.0.3 finished: run again, it only sets the allowance, and
/// the control server is not stopped, as no later step would start it.
#[test]
fn a_hand_back_finished_under_0_0_3_sets_the_allowance_and_stops_nothing() {
    let shop = Shop::new("hb-allow-finished");
    shop.allowance_missing(1);
    shop.allowance_missing(2);
    let mut st = from_0_0_3(
        &shop,
        json!([
            "root", "rotate", "confirm", "move", "payout", "lock", "plans", "open"
        ]),
    );
    st.unattended = false;
    st.seller.address = Some(NEW.into());
    let ran = hand_back(&shop, st, &["n"], true);
    let e = ran.res.unwrap_err();
    assert!(!e.contains("stays stopped"), "{e}");
    let again = hand_back(&shop, ran.state, &["y"], true);
    again.res.unwrap();
    for c in ran.calls.iter().chain(&again.calls) {
        assert!(!c.contains("systemctl"), "{c}");
    }
    assert!(
        shop.w
            .fake
            .calls()
            .iter()
            .filter(|c| c.contains("--send"))
            .all(|c| c.starts_with("seller-fund-setup ")),
    );
}

/// A hand-back that finished, on a shop that is open.
fn finished(shop: &Shop) -> State {
    let mut st = from_0_0_3(
        shop,
        json!([
            "root", "rotate", "confirm", "move", "payout", "lock", "allow", "plans", "open"
        ]),
    );
    st.unattended = false;
    st.seller.address = Some(NEW.into());
    st
}

fn old_key_empty(shop: &Shop) {
    shop.w.fake.answer(
        "seller-wallet-former-move",
        r#"{"ok":false,"reason":"E_P7_AMOUNT","detail":"nothing that moves"}"#,
        1,
    );
}

const EARLIER: &str = "0x00000000000000000000000000000000000000e1";

fn sent_of(shop: &Shop) -> Vec<String> {
    let calls = shop.w.fake.calls();
    calls.into_iter().filter(|c| c.contains("--send")).collect()
}

/// Both allowances go before the coins: the old key signs, and the ETH that
/// leaves with the move pays for it.
#[test]
fn a_run_after_the_hand_back_collects_what_the_old_key_has() {
    let shop = Shop::new("hb-old-all");
    shop.old_allows(
        "25000000",
        json!([{"logic": EARLIER, "allowance": "7000000", "bound": false}]),
    );
    shop.w
        .fake
        .answer("seller-fund-setup@send", r#"{"ok":true,"txs":["0xcc"]}"#, 0);
    let ran = hand_back(&shop, finished(&shop), &["y", "y", "y"], true);
    ran.res.unwrap();
    let sent = sent_of(&shop);
    assert_eq!(sent.len(), 3, "{sent:?}");
    for c in &sent[..2] {
        assert!(
            c.contains(&format!("--address {SELLER} ")) && c.contains("--amount 0"),
            "{c}"
        );
    }
    assert!(!sent[0].contains("--logic"), "{}", sent[0]);
    assert!(
        sent[1].contains(&format!("--logic {EARLIER}")),
        "{}",
        sent[1]
    );
    assert!(sent[2].starts_with("seller-wallet-former-move "));
    assert!(ran.calls.iter().all(|c| !c.contains("systemctl")));
}

#[test]
fn each_part_is_left_by_a_no() {
    let shop = Shop::new("hb-old-no");
    shop.old_allows("25000000", json!([]));
    let ran = hand_back(&shop, finished(&shop), &["n", "n"], true);
    ran.res.unwrap();
    assert_eq!(ran.asked.len(), 2);
    assert!(sent_of(&shop).is_empty());
}

/// The deposits and the allowance of a paid order that has not opened stay.
#[test]
fn nothing_is_offered_while_a_paid_order_needs_the_old_key() {
    let shop = Shop::new("hb-old-kept");
    shop.old_allows("25000000", json!([]));
    shop.w.fake.answer(
        "seller-wallet-former-move",
        &json!({"ok": true, "sent": false,
            "kept": [{"chainId": 11155111, "deposit": "2000000", "id": "o1", "token": "0xt"}],
            "moves": [{"amount": "3000000", "token": "0xt"}]})
        .to_string(),
        0,
    );
    let ran = hand_back(&shop, finished(&shop), &[], true);
    ran.res.unwrap();
    assert!(ran.asked.is_empty(), "{:?}", ran.asked);
    assert!(sent_of(&shop).is_empty());

    // In step 4 the rest still moves, and the allowance stays.
    let mut st = finished(&shop);
    st.hand_back
        .as_mut()
        .unwrap()
        .done
        .retain(|s| *s != HandStep::Move);
    let ran = hand_back(&shop, st, &["y"], true);
    assert_eq!(ran.asked.len(), 1, "{:?}", ran.asked);
    assert!(
        sent_of(&shop)
            .iter()
            .all(|c| c.starts_with("seller-wallet-former-move "))
    );
}

/// The old key pays the fee itself: without ETH the owner is told, not asked.
#[test]
fn an_allowance_the_old_key_cannot_pay_for_is_not_asked_about() {
    let shop = Shop::new("hb-old-no-eth");
    shop.old_allows("25000000", json!([]));
    old_key_empty(&shop);
    let ran = hand_back(&shop, finished(&shop), &[], true);
    ran.res.unwrap();
    assert!(ran.asked.is_empty() && sent_of(&shop).is_empty());
}

#[test]
fn an_allowance_eravon_does_not_take_back_does_not_stop_the_rest() {
    let shop = Shop::new("hb-old-refused");
    shop.old_allows("25000000", json!([]));
    shop.w.fake.answer(
        "seller-fund-setup@send",
        r#"{"ok":false,"reason":"E_V_PRECHECK","gate":"fee","detail":"fee short"}"#,
        1,
    );
    let ran = hand_back(&shop, finished(&shop), &["y", "y"], true);
    ran.res.unwrap();
    let sent = sent_of(&shop);
    assert!(
        sent[1].starts_with("seller-wallet-former-move "),
        "{sent:?}"
    );
}

/// A shop installed on a terminal, its plan p100 on sale (product `pd1`),
/// whose owner wants a fresh key.
fn on_sale(tag: &str) -> (Shop, State) {
    use crate::state::{NEW_CONTRACT, PlanSettings, PublishedPlan};
    let shop = Shop::new(tag);
    let mut s = shop.state().on_eravon("0.1.7");
    s.unattended = false;
    s.seller.plans_wait = false;
    s.seller.for_sale = Some(vec!["p100".into()]);
    let plan = Config::parse(P100).unwrap().plans()[0].clone();
    s.seller.plans = vec![PublishedPlan {
        id: "p100".into(),
        product: "pd1".into(),
        link: "eravon://open?e=OLD".into(),
        terms_hash: "0x0a".into(),
        settings: PlanSettings::of(&plan),
        from_file: false,
        open_window_secs: Some(172_800),
        expiry: None,
        revoked: false,
        contract: Some(NEW_CONTRACT.into()),
        key: None,
        earlier: vec![],
    }];
    let f = &shop.w.fake;
    // Before the rotation on sale; after it taken down, with no link.
    shows(&shop, "seller-product-show.1", "eravon://open?e=OLD", false);
    shows(&shop, "seller-product-show", "", true);
    f.answer(
        "seller-product-save",
        r#"{"ok":true,"id":"pd1","missing":[],"fees":[]}"#,
        0,
    );
    // First the old key's allowance (step 4), then the new one's.
    f.answer(
        "seller-fund-check.1",
        r#"{"ok":true,"allowance":"0","former":[]}"#,
        0,
    );
    f.answer(
        "seller-fund-check",
        r#"{"ok":true,"allowance":"25000000","former":[]}"#,
        0,
    );
    judge(&shop, true);
    (shop, s)
}

fn shows(shop: &Shop, name: &str, link: &str, revoked: bool) {
    let v = json!({"ok": true, "group": {"pieces": [{"id": "pd1", "link": link,
        "pending": [], "revoked": revoked}]}});
    shop.w.fake.answer(name, &v.to_string(), 0);
}

fn judge(shop: &Shop, ready: bool) {
    let j = "0x4444444444444444444444444444444444444444";
    let token = sulam_core::Token::Usdc.address(sulam_core::Network::Sepolia);
    let v = json!({"ok": true, "address": j, "kind": "judge", "label": "Ann", "detail": {"judge": {
        "accepting": true, "selectable": ready, "quotes": [{"token": token, "usable": ready}],
        "ledger": {"ok": true, "inLineage": true}}}});
    shop.w
        .fake
        .answer("seller-candidate-show", &v.to_string(), 0);
}

fn for_sale(shop: &Shop) -> Value {
    let text = fs::read_to_string(shop.path(paths::CONTROL_CONFIG)).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["plans"].clone()
}

/// The rotation takes the plan's offer down; step 8 publishes the same
/// product again under the new key, and the shop still knows the old terms.
#[test]
fn plans_published_before_the_hand_back_are_signed_again_under_the_new_key() {
    let (shop, state) = on_sale("hb-resign");
    let ran = hand_back(&shop, state, ALL_YES, true);
    ran.res.unwrap();
    let p = &ran.state.seller.plans[0];
    assert_eq!((p.id.as_str(), p.product.as_str()), ("p100", "pd1"));
    assert_eq!(
        (p.link.as_str(), p.terms_hash.as_str()),
        ("eravon://open?e=L1", "0x01")
    );
    assert_eq!(p.key.as_deref(), Some(NEW));
    assert_eq!(p.earlier[0].terms_hash, "0x0a");
    assert!(!p.earlier[0].up && !ran.state.stale(p));
    assert!(
        ran.asked
            .iter()
            .any(|q| q.contains("Sign plan p100 again (one transaction)?"))
    );
    assert_eq!(shop.calls_of("seller-product-new").len(), 0);
    let sent = shop.calls_of("seller-product-publish");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("--id pd1 --max-count 1 --send true"));
    let plans = for_sale(&shop);
    assert_eq!(plans[0]["for_sale"], true);
    assert_eq!(plans[0]["terms_hashes"], json!(["0x01", "0x0a"]));
    // A run again sends nothing.
    let n = shop
        .w
        .fake
        .calls()
        .iter()
        .filter(|c| c.contains("--send"))
        .count();
    hand_back(&shop, ran.state, &["n"], true).res.unwrap();
    let again = shop
        .w
        .fake
        .calls()
        .iter()
        .filter(|c| c.contains("--send"))
        .count();
    assert_eq!(n, again);
}

/// Cut off after the publish, before it was recorded: the version on the
/// board is recorded and nothing is published twice. A no before that stops
/// the hand-back with the shop closed.
#[test]
fn a_cut_or_a_no_while_signing_again_publishes_once() {
    let (shop, state) = on_sale("hb-resign-cut");
    let mut yes = ALL_YES.to_vec();
    *yes.last_mut().unwrap() = "n";
    let ran = hand_back(&shop, state, &yes, true);
    let e = ran.res.unwrap_err();
    assert!(e.contains("you said no to: Sign plan p100 again"), "{e}");
    assert!(shop.calls_of("seller-product-publish").is_empty());
    assert_eq!(ran.state.seller.plans[0].terms_hash, "0x0a");
    // Published by a run whose record was lost.
    shows(&shop, "seller-product-show", "eravon://open?e=L1", false);
    let ran = hand_back(&shop, ran.state, &[], true);
    ran.res.unwrap();
    assert!(shop.calls_of("seller-product-publish").is_empty());
    assert_eq!(ran.state.seller.plans[0].terms_hash, "0x01");
    assert_eq!(for_sale(&shop)[0]["for_sale"], true);
}

/// Sold out or revoked before the rotation: it stays off sale. The rotation
/// itself takes the others down, which must not read the same.
#[test]
fn a_plan_off_sale_before_the_hand_back_is_not_signed_again() {
    let (shop, state) = on_sale("hb-resign-sold");
    shows(&shop, "seller-product-show.1", "", true);
    let ran = hand_back(&shop, state, &ALL_YES[..ALL_YES.len() - 1], true);
    ran.res.unwrap();
    assert!(ran.state.seller.plans[0].revoked);
    assert!(shop.calls_of("seller-product-publish").is_empty());
    assert!(shop.calls_of("seller-product-save").is_empty());
}

/// No judge is ready: the shop opens for its running orders and does not
/// sell the plan.
#[test]
fn with_no_judge_ready_the_hand_back_opens_the_shop_with_the_plan_off_sale() {
    let (shop, state) = on_sale("hb-resign-judge");
    judge(&shop, false);
    let ran = hand_back(&shop, state, &ALL_YES[..ALL_YES.len() - 1], true);
    ran.res.unwrap();
    assert!(hand_done(&ran.state));
    assert!(shop.calls_of("seller-product-publish").is_empty());
    assert_eq!(for_sale(&shop)[0]["for_sale"], false);
    assert_eq!(
        ran.state.stale_plans(&Config::parse(P100).unwrap()),
        ["p100"]
    );
}

fn hand_done(s: &State) -> bool {
    s.hand_back.as_ref().unwrap().is_done(HandStep::Open)
}

/// The rotation copies the home, log services included, so the hand-back
/// touches none and the state still knows which are Sulam's. A later run
/// finds them there; should Eravon ever not copy one, that run adds it.
#[test]
fn the_operators_log_services_survive_the_hand_back() {
    const URL: &str = "https://a.example/TOKEN";
    let (shop, mut state) = on_sale("hb-log-services");
    state.seller.log_index_added = vec![URL.into()];
    let ran = hand_back(&shop, state, ALL_YES, true);
    ran.res.unwrap();
    assert_eq!(ran.state.seller.log_index_added, [URL]);
    let changed = || {
        let mut c = shop.w.fake.calls();
        c.retain(|c| c.contains("log-index"));
        c
    };
    assert_eq!(changed(), Vec::<String>::new());
    assert!(!ran.shown.join("\n").contains("TOKEN"));

    let later = |state: State, there: &str| {
        let v = json!({"ok": true, "chains": [{"chainId": 11_155_111, "logIndexes": [there]}]});
        shop.w.fake.answer("seller-chain-list", &v.to_string(), 0);
        let root = shop.w.t.root();
        let mut r = crate::seller::testing::runner();
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        ctx.eravon_bin = Some(shop.w.fake.seat.bin.clone());
        ctx.config.eravon.log_index_urls = vec![URL.into()];
        crate::seller::log_index::apply(&mut ctx).unwrap();
        ctx.state
    };
    let state = later(ran.state, URL);
    assert_eq!(changed().len(), 0);
    let ok = r#"{"ok":true,"added":true}"#;
    shop.w.fake.answer("seller-settings-log-index-add", ok, 0);
    later(state, "https://logs.galeed.xyz/sepolia");
    assert_eq!(changed().len(), 1);
}
