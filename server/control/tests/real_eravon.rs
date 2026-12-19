//! Opt-in: runs the real `eravon` binary, read-only verbs only.
//! `SULAM_TEST_REAL_ERAVON=1 cargo test -p sulam-control --test real_eravon`.
//! Skipped (passes) when the variable is unset or `eravon` is not on PATH.

use sulam_control::config::EravonConfig;
use sulam_control::eravon::Eravon;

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
