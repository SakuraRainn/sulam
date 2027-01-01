//! Opt-in: runs the real `eravon` binary. Nothing is sent to a chain.
//! `SULAM_TEST_REAL_ERAVON=1 cargo test -p sulam-control --test real_eravon`.
//! Skipped (passes) when the variable is unset or `eravon` is not on PATH.

use std::os::unix::fs::PermissionsExt as _;
use sulam_control::config::EravonConfig;

use serde_json::Value;
use sulam_control::eravon::{Eravon, ReceiptPeek};
use sulam_control::util;

fn which(name: &str) -> Option<std::path::PathBuf> {
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|d| std::path::Path::new(d).join(name))
        .find(|p| p.is_file())
}

#[tokio::test]
async fn contract_lists_the_verbs_sulam_uses() {
    if std::env::var("SULAM_TEST_REAL_ERAVON").as_deref() != Ok("1") {
        eprintln!("skipped: set SULAM_TEST_REAL_ERAVON=1 to run");
        return;
    }
    let Some(bin) = which("eravon") else {
        eprintln!("skipped: eravon is not on PATH");
        return;
    };
    let root = std::env::temp_dir().join(format!("sulam-control-real-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let e = Eravon::new(
        EravonConfig {
            bin,
            data: root.join("unused"),
            passcode_file: None,
            send: false,
            timeout_secs: 30,
            helper_socket: None,
        },
        &root,
        std::sync::Arc::new(sulam_control::util::Clock::default()),
    )
    .unwrap();
    let c = e.contract().await.unwrap();
    let verbs = c["verbs"].as_array().unwrap();
    let flags = |name: &str| -> Vec<String> {
        verbs
            .iter()
            .find(|v| v["name"] == name)
            .unwrap_or_else(|| panic!("eravon has no {name}"))["flags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.as_str().unwrap().to_string())
            .collect()
    };
    for (verb, need) in [
        (
            "seller-receipt-paste",
            &["data", "now", "passcode", "receipt"][..],
        ),
        (
            "seller-watch",
            &["data", "now", "passcode", "id", "scan", "send"][..],
        ),
        (
            "seller-claim",
            &[
                "data",
                "now",
                "passcode",
                "instance",
                "case",
                "id",
                "manifest-dir",
                "send",
            ][..],
        ),
        (
            "seller-refund",
            &["data", "now", "passcode", "instance", "send"][..],
        ),
        (
            "seller-confirm-bysig",
            &["data", "now", "passcode", "instance", "sig", "send"][..],
        ),
        ("seller-order-list", &["data", "now", "passcode"][..]),
        (
            "seller-order-show",
            &["data", "now", "passcode", "instance"][..],
        ),
    ] {
        let f = flags(verb);
        for n in need {
            assert!(f.iter().any(|x| x == n), "{verb} lacks --{n}");
        }
    }
    let stands = c["standsFor"].as_array().unwrap();
    assert!(
        stands
            .iter()
            .any(|s| s["flag"] == "passcode-file" && s["for"] == "passcode")
    );
}

/// Runs `eravon` in `dir` against a node that does not exist, so nothing is
/// read from a chain or sent to one.
fn run(bin: &std::path::Path, dir: &std::path::Path, args: &[&str]) -> Value {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        .to_string();
    let out = std::process::Command::new(bin)
        .args(args)
        .args(["--data", dir.join("data").to_str().unwrap(), "--now", &now])
        .args(["--passcode-file", dir.join("pass").to_str().unwrap()])
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .or_else(|_| serde_json::from_slice(&out.stderr))
        .unwrap()
}

/// The receipt check Sulam relies on: the order's address and the buyer's
/// signature cover the refund address and the terms, so a receipt altered in
/// either never reaches the order the buyer paid. And what Sulam reads from
/// an accepted receipt (`ReceiptPeek`), which it screens, is what Eravon
/// checked: Eravon takes canonical JSON only, so no field comes twice.
///
/// tests/receipt-binding holds an offer of the public test words' seller key
/// and a buyer's receipt for it, made with Eravon v0.1.7's own generator
/// (base/eravon-conformance/gencommon.py), which also gave [`ORDER`].
#[test]
fn a_receipt_is_bound_to_its_order_by_the_refund_address_and_the_terms() {
    const ORDER: &str = "0x6b04c46655997ab6377aae822ad4599d105ccbb6";
    const OTHER: &str = "0xae43e6f9a43db2f36add82415a828750c989b598";
    if std::env::var("SULAM_TEST_REAL_ERAVON").as_deref() != Ok("1") {
        eprintln!("skipped: set SULAM_TEST_REAL_ERAVON=1 to run");
        return;
    }
    let Some(bin) = which("eravon") else {
        eprintln!("skipped: eravon is not on PATH");
        return;
    };
    let root = std::env::temp_dir().join(format!("sulam-receipt-{}", std::process::id()));
    let held = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/receipt-binding");
    let (listing, terms) = (format!("{held}/listing.json"), format!("{held}/terms.txt"));
    // Pastes `doc` into a new seat of its own.
    let paste = |case: usize, doc: &str| {
        let dir = root.join(case.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let pass = dir.join("pass");
        std::fs::write(&pass, "48261537").unwrap();
        std::fs::set_permissions(&pass, std::fs::Permissions::from_mode(0o600)).unwrap();
        let words = "test test test test test test test test test test test junk";
        let init = ["seller-vault-init", "--test-mode", "on", "--phrase", words];
        let made = run(&bin, &dir, &init);
        assert_eq!(made["ok"], true, "{made}");
        let text = text_of(doc);
        let mut args = vec!["seller-receipt-paste", "--receipt", &text];
        args.extend(["--listing", &listing, "--terms", &terms]);
        args.extend(["--endpoint", "http://127.0.0.1:9"]);
        run(&bin, &dir, &args)
    };

    let good = include_str!("receipt-binding/receipt.txt").trim();
    let peek = ReceiptPeek::parse(good).unwrap();
    let body = good.strip_prefix("eravon-receipt:").unwrap();
    let doc = String::from_utf8(util::b64url_decode(body).unwrap()).unwrap();
    assert_eq!(text_of(&doc), good);
    let one = format!("\"buyerPayout\":\"{}\"", peek.buyer_payout);
    let two = format!("\"buyerPayout\":\"{OTHER}\"");
    assert_eq!(doc.matches(&one).count(), 1);
    let terms_1 = format!("0x{}1", "0".repeat(63));
    let mut unsigned: Value = serde_json::from_str(&doc).unwrap();
    unsigned["sig"] = "".into();
    let by_paying = unsigned.to_string();
    unsigned["buyerPayout"] = OTHER.into();

    let cases = [
        doc.clone(),
        // Another refund address, or other terms, under the buyer's signature.
        doc.replace(&one, &two),
        doc.replace(&peek.terms_hash, &terms_1),
        // Two refund addresses in one receipt, in both orders.
        doc.replace(&one, &format!("{one},{two}")),
        doc.replace(&one, &format!("{two},{one}")),
        // Without a signature: the buyer consents by paying.
        by_paying,
        unsigned.to_string(),
    ];
    let v: Vec<Value> = std::thread::scope(|s| {
        let paste = &paste;
        let all = cases.iter().enumerate();
        let runs: Vec<_> = all.map(|(i, c)| s.spawn(move || paste(i, c))).collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    std::fs::remove_dir_all(&root).unwrap();

    assert_eq!(v[0]["instance"], ORDER, "{}", v[0]);
    assert_eq!(v[0]["verdict"], "RECEIPT_BOUND");
    for (i, why) in [
        (1, "RECEIPT_SIG"),
        (2, "RECEIPT_TERMS_MISMATCH"),
        (3, "E_RECEIPT_DOC"),
        (4, "E_RECEIPT_DOC"),
    ] {
        assert_eq!(v[i]["ok"], false, "case {i}: {}", v[i]);
        assert!(v[i].to_string().contains(why), "case {i}: {}", v[i]);
    }
    // Unsigned, the same receipt names the same order; with another refund
    // address it names another order, which nobody has paid.
    assert_eq!(v[5]["instance"], ORDER, "{}", v[5]);
    assert_eq!(v[6]["ok"], true, "{}", v[6]);
    assert_ne!(v[6]["instance"], ORDER);
}

fn text_of(doc: &str) -> String {
    format!("eravon-receipt:{}", util::b64url(doc.as_bytes()))
}
