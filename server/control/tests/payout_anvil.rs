//! The daily split payout (docs/design/split.md, "Payout") against the real
//! contract: SulamSplit from contracts/split on a local anvil chain, with
//! the mock tokens of its own tests. tests/payout.rs covers the cases a
//! chain cannot be made to show, against a model of the split.
//!
//! No transaction reaches a public chain. Without anvil, cast and forge on
//! PATH it says so and passes: run it in `nix develop`.

mod common;

use std::os::unix::fs::PermissionsExt as _;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use common::*;
use sulam_control::config::PayoutConfig;
use sulam_control::payout::{self, Outcome, Report, Timing};

const R: [&str; 3] = [
    "0x00000000000000000000000000000000000000d1",
    "0x00000000000000000000000000000000000000c1",
    "0x00000000000000000000000000000000000000c2",
];
/// EIP-155's example key.
const SECRET: &str = "0x4646464646464646464646464646464646464646464646464646464646464646";
const KEY_ADDRESS: &str = "0x9d8A62f656a8d1615C1294fd71e9CFb3E4855A4F";
const SPLIT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../contracts/split");

fn tool(name: &str, args: &[&str]) -> String {
    let out = Command::new(name)
        .args(args)
        .current_dir(SPLIT_DIR)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{name} {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

struct Anvil {
    child: Child,
    url: String,
    from: String,
}

impl Drop for Anvil {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Anvil {
    /// `None` when a tool is missing.
    fn start() -> Option<Anvil> {
        for t in ["anvil", "cast", "forge"] {
            let found = Command::new(t).arg("--version").output();
            if !found.is_ok_and(|o| o.status.success()) {
                eprintln!("skipped: {t} is not on PATH (run in nix develop)");
                return None;
            }
        }
        // A free port, given back for anvil to take.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let child = Command::new("anvil")
            .args(["--port", &port.to_string(), "--chain-id", "11155111"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut a = Anvil {
            child,
            url: format!("http://127.0.0.1:{port}"),
            from: String::new(),
        };
        for _ in 0..200 {
            let up = Command::new("cast")
                .args(["rpc", "eth_accounts", "--rpc-url", &a.url])
                .output()
                .unwrap();
            if up.status.success() {
                let v: Vec<String> = serde_json::from_slice(&up.stdout).unwrap();
                a.from = v[0].clone();
                return Some(a);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("anvil did not start");
    }

    /// Sends from anvil's own unlocked account; answers the receipt.
    fn send(&self, args: &[&str]) -> serde_json::Value {
        let mut all = vec!["send", "--rpc-url", &self.url, "--unlocked"];
        all.extend(["--from", &self.from, "--json"]);
        all.extend(args);
        let r: serde_json::Value = serde_json::from_str(&tool("cast", &all)).unwrap();
        assert_eq!(r["status"], "0x1", "{args:?}");
        r
    }

    fn deploy(&self, contract: &str, constructor: &[&str]) -> String {
        let code = tool("forge", &["inspect", contract, "bytecode"]);
        let mut args = vec!["--create", &code];
        args.extend(constructor);
        self.send(&args)["contractAddress"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn uint(&self, to: &str, sig: &str, args: &[&str]) -> u128 {
        let sig = format!("{sig}(uint256)"); // cast: arguments, then results
        let mut all = vec!["call", "--rpc-url", &self.url, to, &sig];
        all.extend(args);
        let out = tool("cast", &all);
        out.split_whitespace().next().unwrap().parse().unwrap()
    }
}

/// One shop's payout, from the first dollar to a frozen recipient let go,
/// with `token` (its freeze call is `freeze`).
fn pays(tag: &str, token: &str, freeze: &str) {
    let Some(chain) = Anvil::start() else { return };
    let token = chain.deploy(token, &[]);
    let split = chain.deploy(
        "SulamSplit",
        &[
            "constructor(address,address[],uint256[],address[],uint256[])",
            &token,
            &format!("[{}]", R[0]),
            "[300]",
            &format!("[{},{}]", R[1], R[2]),
            "[6700,3000]",
        ],
    );
    let earn = |n: &str| {
        chain.send(&[&token, "mint(address,uint256)", &split, n]);
    };
    let held = || R.map(|r| chain.uint(&token, "balanceOf(address)", &[r]));
    let owed = |r: &str| chain.uint(&split, "owed(address)", &[r]);

    let mut env = Env::new(tag, false);
    let key_file = env.root.join("payout.key");
    std::fs::write(&key_file, SECRET).unwrap();
    std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    env.cfg.rpc_urls = vec![chain.url.clone()];
    env.cfg.payout = Some(PayoutConfig {
        split: split.clone(),
        key_address: KEY_ADDRESS.into(),
        key_file: Some(key_file.clone()),
        threshold: 50_000_000,
        dir: None,
    });
    let run = || -> Report {
        let key = payout::load_key(&key_file, false, KEY_ADDRESS).unwrap();
        let t = Timing {
            poll: Duration::from_millis(20),
            wait: Duration::from_secs(10),
        };
        payout::run_with(&env.cfg, &key, T0, t)
    };
    let calls = |r: &Report| -> Vec<String> {
        assert!(r.txs.iter().all(|t| t["status"] == 1), "{:?}", r.txs);
        let call = |t: &serde_json::Value| t["call"].as_str().unwrap().to_string();
        r.txs.iter().map(call).collect()
    };

    earn("49999999");
    assert_eq!(run().outcome, Outcome::Below);

    // Enough now, but the key holds no ETH: nothing is sent.
    earn("50000001");
    let r = run();
    assert_eq!(r.outcome, Outcome::NoGas, "{:?}", r.error);
    assert_eq!(chain.uint(&split, "undistributed()", &[]), 100_000_000);

    chain.send(&[KEY_ADDRESS, "--value", "1ether"]);
    let r = run();
    assert_eq!(r.outcome, Outcome::Paid, "{:?}", r.error);
    let w = "withdraw(address)";
    assert_eq!(calls(&r), ["distribute()", w, w, w]);
    assert_eq!(held(), [3_000_000, 67_000_000, 30_000_000]);
    assert_eq!((r.undistributed, r.total_owed), (Some(0), Some(0)));

    // The same run again sends nothing.
    let r = run();
    assert_eq!((r.outcome, r.txs.len()), (Outcome::Below, 0));

    // The issuer freezes one recipient: the others are paid, its share
    // stays owed to it.
    chain.send(&[&token, freeze, R[1], "true"]);
    earn("100000000");
    let r = run();
    assert_eq!(r.outcome, Outcome::Paid, "{:?}", r.error);
    assert_eq!(calls(&r), ["distribute()", w, w]);
    assert_eq!(r.skipped.len(), 1);
    assert!(r.skipped[0].eq_ignore_ascii_case(R[1]));
    assert_eq!(held(), [6_000_000, 67_000_000, 60_000_000]);
    assert_eq!(owed(R[1]), 67_000_000);
    assert_eq!(r.total_owed, Some(67_000_000));

    // Let go again: the next run pays it, with no new distribution.
    chain.send(&[&token, freeze, R[1], "false"]);
    let r = run();
    assert_eq!(r.outcome, Outcome::Paid, "{:?}", r.error);
    assert_eq!(calls(&r), [w]);
    assert_eq!(held(), [6_000_000, 134_000_000, 60_000_000]);
    assert_eq!(chain.uint(&token, "balanceOf(address)", &[&split]), 0);
}

#[test]
fn usdc_is_paid_out_by_the_real_split() {
    pays("payout-anvil-usdc", "MockUSDC", "setFrozen(address,bool)");
}

/// USDT on Ethereum: `transfer` answers nothing.
#[test]
fn usdt_is_paid_out_by_the_real_split() {
    pays(
        "payout-anvil-usdt",
        "NoReturnToken",
        "setBlocked(address,bool)",
    );
}
