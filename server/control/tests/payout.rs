//! The daily split payout (docs/design/split.md, "Payout") against the fake
//! JSON-RPC chain, which models a SulamSplit and decodes the signed
//! transactions it is sent.

mod common;

use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use common::*;
use sulam_control::config::PayoutConfig;
use sulam_control::payout::{self, Outcome, Report, Timing};
use sulam_core::eth::{self, Key};

const SPLIT: &str = "0x00000000000000000000000000000000000005b1";
/// The donation recipient (300 bps), then two co-owners.
const R: [&str; 3] = [
    "0x00000000000000000000000000000000000000d1",
    "0x00000000000000000000000000000000000000c1",
    "0x00000000000000000000000000000000000000c2",
];
const SECRET: &str = "0x4646464646464646464646464646464646464646464646464646464646464646";
/// The address of [`SECRET`] (EIP-155's example key).
const KEY_ADDRESS: &str = "0x9d8A62f656a8d1615C1294fd71e9CFb3E4855A4F";
/// One whole token (USDC or USDT: 6 decimals).
const ONE_TOKEN: u128 = 1_000_000;
const ETH_1: u128 = 1_000_000_000_000_000_000;

fn setup(tag: &str, split_balance: u128) -> Env {
    let mut env = Env::new(tag, false);
    let key = env.root.join("payout.key");
    std::fs::write(&key, format!("{SECRET}\n")).unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    env.cfg.payout = Some(PayoutConfig {
        split: SPLIT.into(),
        key_address: KEY_ADDRESS.into(),
        key_file: Some(key),
        threshold: 50 * ONE_TOKEN as u64,
        dir: None,
    });
    env.chain.state.lock().unwrap().split = Some(SplitSim {
        address: SPLIT.into(),
        recipients: vec![(R[0].into(), 300), (R[1].into(), 6700), (R[2].into(), 3000)],
        balance: split_balance,
        owed: vec![0; 3],
        eth: ETH_1 / 10,
        base_fee: 10_000_000_000,
        ..SplitSim::default()
    });
    env
}

fn timing() -> Timing {
    Timing {
        poll: Duration::from_millis(5),
        wait: Duration::from_secs(2),
    }
}

fn key(env: &Env) -> Key {
    let p = env.cfg.payout.as_ref().unwrap();
    payout::load_key(p.key_file.as_deref().unwrap(), false, &p.key_address).unwrap()
}

fn run(env: &Env) -> Report {
    payout::run_with(&env.cfg, &key(env), T0, timing())
}

fn sim<T>(env: &Env, f: impl FnOnce(&mut SplitSim) -> T) -> T {
    f(env.chain.state.lock().unwrap().split.as_mut().unwrap())
}

fn sent(env: &Env) -> Vec<String> {
    sim(env, |s| s.sent.iter().map(|(c, _)| c.clone()).collect())
}

fn withdraw(i: usize) -> String {
    format!("withdraw({})", R[i])
}

fn status(env: &Env) -> serde_json::Value {
    payout::status(&env.cfg, T0)
}

#[test]
fn below_the_threshold_nothing_is_sent() {
    let env = setup("payout-below", 50 * ONE_TOKEN - 1);
    let r = run(&env);
    assert_eq!(r.outcome, Outcome::Below);
    assert_eq!(r.undistributed, Some(50 * ONE_TOKEN - 1));
    assert!(sent(&env).is_empty());
    assert!(
        !env.chain
            .asked()
            .iter()
            .any(|m| m == "eth_sendRawTransaction")
    );
    let s = status(&env);
    assert_eq!(s["outcome"], "below_threshold");
    assert_eq!(s["warning"], serde_json::Value::Null);
    assert_eq!(payout::exit_code(&r), 0);
}

#[test]
fn in_its_own_folder_the_status_is_readable_by_the_group_and_the_state_untouched() {
    let mut env = setup("payout-own-dir", 50 * ONE_TOKEN - 1);
    let own = env.root.join("payout");
    env.cfg.payout.as_mut().unwrap().dir = Some(own.clone());
    let r = run(&env);
    assert_eq!(r.outcome, Outcome::Below);
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&own), 0o750);
    assert_eq!(mode(&own.join(payout::STATUS_FILE)), 0o640);
    assert!(own.join("payout.lock").exists());
    assert!(!env.cfg.state_dir.join(payout::STATUS_FILE).exists());
    assert!(!env.cfg.state_dir.join("payout.lock").exists());
    assert_eq!(status(&env)["outcome"], "below_threshold");
}

/// The payout's unit sets `UMask=0077`, which takes the group's bit from a
/// file made as 0640. The control server's user then could not read the
/// status: the console said the payout had never run, and showed none of
/// its warnings.
#[test]
fn the_group_reads_the_status_under_the_units_umask_too() {
    const NAME: &str = "the_group_reads_the_status_under_the_units_umask_too";
    const CHILD: &str = "SULAM_TEST_UNDER_UMASK";
    if std::env::var_os(CHILD).is_none() {
        // The umask is the whole process's: a process of its own.
        let out = std::process::Command::new("sh")
            .args(["-c", "umask 0077; exec \"$0\" --exact \"$1\" --nocapture"])
            .arg(std::env::current_exe().unwrap())
            .arg(NAME)
            .env(CHILD, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(out.status.success(), "{said}");
        assert!(said.contains("1 passed"), "{said}");
        return;
    }
    let mut env = setup("payout-umask", 100 * ONE_TOKEN);
    let own = env.root.join("payout");
    // As the unit's StateDirectoryMode makes it.
    std::fs::create_dir(&own).unwrap();
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o750)).unwrap();
    env.cfg.payout.as_mut().unwrap().dir = Some(own.clone());
    assert_eq!(run(&env).outcome, Outcome::Paid);
    let mode = |f: &str| std::fs::metadata(own.join(f)).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(payout::STATUS_FILE), 0o640);
    assert_eq!(mode("payout.lock"), 0o600);
}

#[test]
fn at_the_threshold_it_distributes_then_withdraws_in_order() {
    let env = setup("payout-paid", 100 * ONE_TOKEN);
    let r = run(&env);
    assert_eq!(r.outcome, Outcome::Paid, "{:?}", r.error);
    assert_eq!(
        sent(&env),
        [
            "distribute()".to_string(),
            withdraw(0),
            withdraw(1),
            withdraw(2)
        ]
    );
    // EIP-1559 transactions, one nonce each, everything paid out.
    sim(&env, |s| {
        assert!(s.sent.iter().all(|(_, kind)| *kind == 2));
        assert_eq!(s.nonce, 4);
        assert_eq!(s.owed, [0, 0, 0]);
        assert_eq!(s.balance, 0);
    });
    let s = status(&env);
    assert_eq!(s["outcome"], "paid");
    // What the split holds after the run, not the 100 read before it.
    assert_eq!(r.undistributed, Some(0));
    assert_eq!(s["undistributed"], "0");
    assert_eq!(s["total_owed"], "0");
    assert_eq!(s["last_paid_at"], T0);
    assert_eq!(s["pending_withdraws"], false);
    let txs = s["txs"].as_array().unwrap();
    assert_eq!(txs.len(), 4);
    assert!(txs.iter().all(|t| t["status"] == 1));
    assert_eq!(txs[0]["call"], "distribute()");
    assert_eq!(txs[0]["amount"], "100000000");
    assert_eq!(
        txs[2]["recipient"],
        eth::checksum(&eth::parse_address(R[1]).unwrap())
    );
    assert_eq!(txs[2]["amount"], "67000000");

    // The next day: nothing left, nothing sent.
    let r = run(&env);
    assert_eq!(r.outcome, Outcome::Below);
    assert_eq!(sent(&env).len(), 4);
}

#[test]
fn without_enough_gas_it_warns_and_sends_nothing() {
    let env = setup("payout-nogas", 100 * ONE_TOKEN);
    sim(&env, |s| s.eth = 1_000);
    let r = run(&env);
    assert_eq!(r.outcome, Outcome::NoGas);
    assert!(r.need_wei.unwrap() > 1_000);
    assert!(sent(&env).is_empty());
    assert_eq!(payout::exit_code(&r), 1);
    let w = status(&env)["warning"].as_str().unwrap().to_string();
    assert!(w.contains(KEY_ADDRESS) && w.contains("ETH"), "{w}");
    assert!(w.contains("nothing was sent"), "{w}");
}

#[test]
fn a_run_cut_off_after_distribute_sends_only_the_remaining_withdraws() {
    let env = setup("payout-resume", 100 * ONE_TOKEN);
    // The fourth transaction (the last withdraw) is refused.
    sim(&env, |s| s.refuse_send = Some(3));
    let r = run(&env);
    assert_eq!(r.outcome, Outcome::Failed);
    assert!(
        r.error.as_deref().unwrap().contains("not sent"),
        "{:?}",
        r.error
    );
    assert_eq!(
        sent(&env),
        ["distribute()".to_string(), withdraw(0), withdraw(1)]
    );
    let s = status(&env);
    assert_eq!(s["pending_withdraws"], true);
    // Read again after the sends: distributed, 30 still owed.
    assert_eq!(s["undistributed"], "0");
    assert_eq!(s["total_owed"], "30000000");
    assert!(s["warning"].as_str().unwrap().contains("failed"));
    // What is left (30) is below the threshold: the status file says
    // the run was cut off, so the next one finishes it.
    assert_eq!(sim(&env, |s| s.total_owed()), 30 * ONE_TOKEN);

    let r = run(&env);
    assert_eq!(r.outcome, Outcome::Paid, "{:?}", r.error);
    assert_eq!(
        sent(&env),
        [
            "distribute()".to_string(),
            withdraw(0),
            withdraw(1),
            withdraw(2)
        ],
        "no second distribute(), no withdraw sent twice"
    );
    assert_eq!(sim(&env, |s| s.owed.clone()), [0, 0, 0]);
    assert_eq!(status(&env)["pending_withdraws"], false);
}

#[test]
fn a_pending_transaction_stops_the_run() {
    let env = setup("payout-pending", 100 * ONE_TOKEN);
    sim(&env, |s| s.pending = 1);
    let r = run(&env);
    assert_eq!(r.outcome, Outcome::Pending);
    assert!(sent(&env).is_empty());
    assert!(
        status(&env)["warning"]
            .as_str()
            .unwrap()
            .contains("pending")
    );
}

#[test]
fn a_second_run_at_the_same_time_sends_nothing() {
    let env = setup("payout-lock", 100 * ONE_TOKEN);
    std::fs::create_dir_all(&env.cfg.state_dir).unwrap();
    let held = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(env.cfg.state_dir.join("payout.lock"))
        .unwrap();
    held.lock().unwrap();
    let r = run(&env);
    assert_eq!(r.outcome, Outcome::Pending);
    assert!(env.chain.asked().is_empty());
    drop(held);
    assert_eq!(run(&env).outcome, Outcome::Paid);
}

#[test]
fn a_frozen_recipient_is_skipped_and_blocks_no_one() {
    let env = setup("payout-frozen", 100 * ONE_TOKEN);
    sim(&env, |s| s.frozen = Some(R[1].into()));
    let r = run(&env);
    assert_eq!(r.outcome, Outcome::Paid, "{:?}", r.error);
    assert_eq!(
        sent(&env),
        ["distribute()".to_string(), withdraw(0), withdraw(2)]
    );
    assert_eq!(r.skipped.len(), 1);
    assert!(status(&env)["warning"].as_str().unwrap().contains("revert"));
    // Its 67 stay owed; the next run sends nothing for it.
    let r = run(&env);
    assert_eq!(r.skipped.len(), 1);
    assert_eq!(sent(&env).len(), 3);
}

#[test]
fn a_chain_without_a_base_fee_gets_legacy_transactions() {
    let env = setup("payout-legacy", 60 * ONE_TOKEN);
    sim(&env, |s| s.legacy = true);
    let r = run(&env);
    assert_eq!(r.outcome, Outcome::Paid, "{:?}", r.error);
    sim(&env, |s| {
        assert_eq!(s.sent.len(), 4);
        assert!(s.sent.iter().all(|(_, kind)| *kind == 0));
    });
}

#[tokio::test]
async fn the_queue_shows_the_payout() {
    let env = setup("payout-queue", 100 * ONE_TOKEN);
    let app = env.open();
    let q = sulam_control::admin::run(&app, sulam_control::admin::Cmd::Queue).await;
    assert_eq!(q["payout"]["configured"], true);
    assert!(
        q["payout"]["warning"]
            .as_str()
            .unwrap()
            .contains("not run yet")
    );
    run(&env);
    let q = sulam_control::admin::run(&app, sulam_control::admin::Cmd::Queue).await;
    let p = &q["payout"];
    assert_eq!(p["outcome"], "paid");
    assert_eq!(p["split"], SPLIT);
    assert_eq!(p["threshold"], "50000000");
    assert_eq!(p["warning"], serde_json::Value::Null);
    // Two days later without a run, the console says so.
    assert!(
        payout::status(&env.cfg, T0 + 3 * 86_400)["warning"]
            .as_str()
            .unwrap()
            .contains("has not run for 3 days")
    );
}

#[test]
fn the_logs_hold_amounts_and_hashes_never_the_key_or_the_url() {
    let logs = sulam_control::log::capture();
    let env = setup("payout-logs", 100 * ONE_TOKEN);
    // An endpoint that does not answer (nothing listens on port 1) comes
    // first: it is named by its host only.
    let mut cfg = env.cfg.clone();
    cfg.rpc_urls
        .insert(0, format!("http://localhost:1/v3/{RPC_KEY}"));
    let r = payout::run_with(&cfg, &key(&env), T0, timing());
    assert_eq!(r.outcome, Outcome::Paid, "{:?}", r.error);
    let text = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    assert!(
        text.contains("payout: distribute() of 100 USDC mined, tx 0x"),
        "{text}"
    );
    assert!(text.contains("withdraw 2 of 3 (67 USDC) mined"), "{text}");
    assert!(
        text.contains("endpoint localhost:1 gave no answer"),
        "{text}"
    );
    assert!(!text.contains(RPC_KEY), "{text}");
    assert!(!text.contains(&SECRET[2..]), "{text}");
    let status = std::fs::read_to_string(payout::status_path(&env.cfg)).unwrap();
    assert!(!status.contains(&SECRET[2..]) && !status.contains(RPC_KEY));

    // A USDT shop: the same lines name USDT. In this test, as the log
    // capture is one for the whole binary.
    let mut env = setup("payout-logs-usdt", 100 * ONE_TOKEN);
    env.cfg.token = Some(USDT.into());
    env.cfg.token_symbol = Some("USDT".into());
    let r = payout::run_with(&env.cfg, &key(&env), T0, timing());
    assert_eq!(r.outcome, Outcome::Paid, "{:?}", r.error);
    let text = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    assert!(
        text.contains("payout: distribute() of 100 USDT mined, tx 0x"),
        "{text}"
    );
    assert!(text.contains("withdraw 2 of 3 (67 USDT) mined"), "{text}");
    let env = setup("payout-below-usdt", 10 * ONE_TOKEN);
    let mut cfg = env.cfg.clone();
    cfg.token_symbol = Some("USDT".into());
    let r = payout::run_with(&cfg, &key(&env), T0, timing());
    assert_eq!(r.outcome, Outcome::Below);
    let text = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    assert!(
        text.contains(
            "payout: below the threshold (undistributed 10 USDT, owed 0 USDT, threshold 50 USDT)"
        ),
        "{text}"
    );
}

#[test]
fn the_key_file_is_checked() {
    let env = setup("payout-key", 0);
    let p = env.cfg.payout.clone().unwrap();
    let path = p.key_file.clone().unwrap();
    assert_eq!(
        eth::checksum(&key(&env).address()),
        KEY_ADDRESS,
        "the configured address is the key's"
    );
    // Another address in the config: refused.
    let e = payout::load_key(&path, false, R[0]).unwrap_err();
    assert!(e.contains("not payout.key_address"), "{e}");
    assert!(!e.contains(&SECRET[2..]));
    // Readable by others: refused, unless systemd handed it over.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    let e = payout::load_key(&path, false, KEY_ADDRESS).unwrap_err();
    assert!(e.contains("readable by others"), "{e}");
    assert!(payout::load_key(&path, true, KEY_ADDRESS).is_ok());
    // systemd's credential wins over the configured file.
    let dir = env.root.join("credentials");
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(
        payout::key_path(Some(dir.clone().into()), &p),
        Some((dir.join("payout.key"), true))
    );
    // The command with no key at all records why.
    let mut cfg = env.cfg.clone();
    cfg.payout.as_mut().unwrap().key_file = Some(env.root.join("missing.key"));
    assert_eq!(payout::run(&cfg, T0), 1);
    let s = payout::status(&cfg, T0);
    assert_eq!(s["outcome"], "failed");
    assert!(
        s["error"]
            .as_str()
            .unwrap()
            .contains("cannot read the payout key")
    );
}
