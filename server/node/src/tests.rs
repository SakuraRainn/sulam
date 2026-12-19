//! Join and run loop against the loopback mutual-TLS test control server
//! ([`crate::testutil`]), without Xray and Hysteria (their supervisors keep
//! failing to start them, which is part of what is tested: the control
//! channel and enforcement do not depend on them).

use std::os::unix::fs::MetadataExt as _;
use std::time::Duration;

use sulam_core::protocol::{CredentialState, JoinToken};

use crate::hysteria::AuthResponse;
use crate::join::{self, Joined};
use crate::paths;
use crate::run::{self, Options, Outcome};
use crate::settings;
use crate::store;
use crate::testutil::*;

fn mode(p: &std::path::Path) -> u32 {
    std::fs::metadata(p).unwrap().mode() & 0o777
}

#[tokio::test]
async fn join_refuses_a_server_whose_ca_does_not_match() {
    let ctl = TestControl::start().await;
    let good = JoinToken::decode(&ctl.token()).unwrap();
    let mut fp = good.ca_fingerprint;
    fp[0] ^= 1;
    let bad = JoinToken {
        ca_fingerprint: fp,
        ..good
    }
    .encode();
    let root = temp_root("join-bad-fp");
    let e = join::join(&root, &bad, &loopback_args()).await.unwrap_err();
    assert!(e.contains("fingerprint"), "{e}");
    assert!(!root.path(paths::NODE_CRT).exists());
    assert!(!root.path(paths::CONTROL_TOML).exists());
    // The same node then joins with the right token.
    let j = join::join(&root, &ctl.token(), &loopback_args())
        .await
        .unwrap();
    assert!(matches!(j, Joined::New { .. }));
}

#[tokio::test]
async fn join_refuses_a_host_that_is_not_a_name_or_an_address() {
    let ctl = TestControl::start().await;
    let root = temp_root("join-bad-host");
    for host in [
        "node.test:443?security=none#x",
        "node.test/x",
        "a b.test",
        "node.test\n",
    ] {
        let mut args = loopback_args();
        args.host = host.into();
        let e = join::join(&root, &ctl.token(), &args).await.unwrap_err();
        assert!(e.contains("--host"), "{host:?}: {e}");
        assert!(!root.path(paths::NODE_TOML).exists(), "{host:?}");
        assert!(!root.path(paths::NODE_CRT).exists(), "{host:?}");
    }
    // A bad Reality server name is caught by the full check.
    let mut args = loopback_args();
    args.reality_server_name = "reality.test&security=none".into();
    let e = join::join(&root, &ctl.token(), &args).await.unwrap_err();
    assert!(e.contains("server name"), "{e}");
    assert!(!root.path(paths::NODE_CRT).exists());
}

#[tokio::test]
async fn join_stores_private_files_and_runs_once() {
    let ctl = TestControl::start().await;
    let root = temp_root("join-files");
    let Joined::New { node_id } = join::join(&root, &ctl.token(), &loopback_args())
        .await
        .unwrap()
    else {
        panic!("not a new join")
    };
    assert_eq!(mode(&root.path(paths::ETC_NODE)), 0o700);
    for p in [
        paths::NODE_KEY,
        paths::NODE_CRT,
        paths::CA_CRT,
        paths::CONTROL_TOML,
        paths::NODE_TOML,
        paths::REALITY_KEY,
        paths::HY2_KEY,
        paths::HY2_CRT,
    ] {
        assert_eq!(mode(&root.path(p)), 0o600, "{p}");
    }
    assert!(!root.path(paths::JOIN_CSR).exists());
    let c = settings::load_control(&root).unwrap().unwrap();
    assert_eq!(c.node_id, node_id);
    assert_eq!(c.addr, ctl.addr);
    // A certificate request was sent, never the key.
    {
        let s = ctl.state.lock().unwrap();
        let (csr, _) = s.joined.as_ref().unwrap();
        assert!(csr.contains("CERTIFICATE REQUEST"));
        assert!(!csr.contains("PRIVATE KEY"));
    }
    // Again: nothing to do.
    assert_eq!(
        join::join(&root, &ctl.token(), &loopback_args())
            .await
            .unwrap(),
        Joined::Already { node_id }
    );
}

/// A lost answer (crash during join): the repeat sends the same request and
/// gets the same node; another node cannot reuse the token.
#[tokio::test]
async fn join_repeats_after_a_lost_answer_and_the_token_works_once() {
    let ctl = TestControl::start().await;
    ctl.state.lock().unwrap().lose_next_join_answer = true;
    let root = temp_root("join-repeat");
    assert!(
        join::join(&root, &ctl.token(), &loopback_args())
            .await
            .is_err()
    );
    assert!(root.path(paths::JOIN_CSR).exists());
    let Joined::New { node_id } = join::join(&root, &ctl.token(), &loopback_args())
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        ctl.state.lock().unwrap().joined.as_ref().unwrap().1.node_id,
        node_id
    );
    let other = temp_root("join-other");
    let e = join::join(&other, &ctl.token(), &loopback_args())
        .await
        .unwrap_err();
    assert!(e.contains("token_used"), "{e}");
}

async fn ask_auth(port: u16, password: &str) -> Option<AuthResponse> {
    let body = format!(r#"{{"addr":"203.0.113.9:4000","auth":"{password}","tx":0}}"#);
    let r = crate::http::local_request(
        port,
        "POST",
        "/auth",
        &[],
        Some(body.into_bytes()),
        Duration::from_secs(2),
    )
    .await
    .ok()?;
    serde_json::from_slice(&r.body).ok()
}

fn fast(root: &crate::paths::Root) -> Options {
    let mut o = Options::new(root.clone());
    o.tick = Duration::from_millis(100);
    o.report_every = Duration::from_millis(200);
    o
}

/// Create, cap change, revoke, restart, renewal and removal, through the
/// loopback mutual-TLS control server.
#[tokio::test(flavor = "multi_thread")]
async fn run_loop_follows_the_control_server() {
    let ctl = TestControl::start().await;
    // Certificates valid for 20 days: the node renews after its first report.
    ctl.state.lock().unwrap().cert_days = 20;
    let root = temp_root("run");
    join::join(&root, &ctl.token(), &loopback_args())
        .await
        .unwrap();
    use_free_internal_ports(&root);
    let auth_port = settings::load_node(&root).unwrap().unwrap().auth_port;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let r2 = root.clone();
    let node = tokio::spawn(async move {
        run::run(fast(&r2), async {
            let _ = stop_rx.await;
        })
        .await
    });

    // Create.
    let a = cred("cred-a", 1_000_000);
    ctl.upsert(a.clone());
    let pw = a.hy2_password.expose().to_owned();
    assert!(
        wait_for(10, || store::load_state(&root)
            .0
            .credentials
            .iter()
            .any(|c| c.id == "cred-a"))
        .await
    );
    let mut ok = false;
    for _ in 0..50 {
        if ask_auth(auth_port, &pw)
            .await
            .is_some_and(|r| r.ok && r.id == "cred-a")
        {
            ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(ok, "Hysteria auth does not accept the new credential");

    // Renewal after a report (20 days < 30).
    assert!(wait_for(10, || ctl.state.lock().unwrap().renewals >= 1).await);
    assert!(
        wait_for(10, || ctl
            .reports()
            .iter()
            .any(|r| r.health.cert_expires_at > 0))
        .await
    );

    // Cap change: a cap of 0 is reached at once; reported as capped.
    let mut capped = a.clone();
    capped.cap_bytes = 0;
    ctl.upsert(capped);
    assert!(
        wait_for(10, || ctl
            .reports()
            .iter()
            .any(|r| r.totals.iter().any(
                |t| t.id == "cred-a" && t.state == CredentialState::Capped
            )))
        .await
    );
    assert!(!ask_auth(auth_port, &pw).await.unwrap().ok);
    // Back to a higher cap: on again.
    ctl.upsert(a.clone());
    let mut back = false;
    for _ in 0..50 {
        if ask_auth(auth_port, &pw).await.is_some_and(|r| r.ok) {
            back = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(back);

    // Revoke.
    ctl.remove("cred-a");
    assert!(wait_for(10, || store::load_state(&root).0.credentials.is_empty()).await);
    assert!(!ask_auth(auth_port, &pw).await.unwrap().ok);

    // Restart: the node asks from its last revision, not 0.
    stop_tx.send(()).unwrap();
    assert_eq!(node.await.unwrap().unwrap(), Outcome::Stopped);
    let rev = store::load_state(&root).0.applied_rev;
    assert!(rev >= 4);
    let b = cred("cred-b", 1_000_000);
    ctl.upsert(b);
    let polls_before = ctl.state.lock().unwrap().polls.len();
    let r3 = root.clone();
    let node = tokio::spawn(async move { run::run(fast(&r3), std::future::pending()).await });
    assert!(
        wait_for(10, || store::load_state(&root)
            .0
            .credentials
            .iter()
            .any(|c| c.id == "cred-b"))
        .await
    );
    let polls = ctl.state.lock().unwrap().polls.clone();
    assert_eq!(
        polls[polls_before], rev,
        "restart asked with since={}",
        polls[polls_before]
    );

    // Removal: 403 node_removed wipes the state and stops.
    ctl.remove_node();
    let outcome = tokio::time::timeout(Duration::from_secs(10), node)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(outcome, Outcome::Removed);
    assert!(!root.path(paths::STATE).exists());
    assert!(!root.path(paths::COUNTERS).exists());
    assert!(!root.path(paths::XRAY_CONFIG).exists());
}

#[test]
fn renewal_finishes_after_a_crash() {
    let root = temp_root("renew-crash");
    let key = root.path(paths::NODE_KEY);
    let crt = root.path(paths::NODE_CRT);
    let new_key = root.path(&format!("{}.new", paths::NODE_KEY));
    let new_crt = root.path(&format!("{}.new", paths::NODE_CRT));
    crate::fsutil::write_private(&key, b"old key").unwrap();
    crate::fsutil::write_private(&crt, b"old crt").unwrap();
    // Crash after the key was renamed, before the certificate.
    crate::fsutil::write_private(&key, b"new key").unwrap();
    crate::fsutil::write_private(&new_crt, b"new crt").unwrap();
    run::finish_pending_renewal(&root).unwrap();
    assert_eq!(std::fs::read(&crt).unwrap(), b"new crt");
    // A request whose certificate never came: dropped.
    crate::fsutil::write_private(&new_key, b"newer key").unwrap();
    run::finish_pending_renewal(&root).unwrap();
    assert!(!new_key.exists());
    assert_eq!(std::fs::read(&key).unwrap(), b"new key");
}

/// Sends one plain HTTP/1.1 request to `127.0.0.1:port`; the raw answer.
async fn plain_get(port: u16, path: &str) -> String {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out).await;
    String::from_utf8_lossy(&out).into_owned()
}

/// A node with its own site (docs/design/node.md, "Looking like an ordinary
/// website"): without a certificate, and without the operator's agreement
/// to get one, port 80 answers but Xray and Hysteria are not started; with
/// a certificate in place they start, on it, imitating the local site. Its
/// endpoints name its domain and carry no pin.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_with_its_own_site_starts_the_proxies_only_with_a_certificate() {
    let ctl = TestControl::start().await;
    let root = temp_root("own-site");
    let mut args = loopback_args();
    let mut site = settings::tests::site_sample().site.unwrap();
    site.folder = None;
    site.acme_terms_agreed = false;
    site.port = free_port();
    site.http_port = free_port();
    args.host = site.domain.clone();
    args.site = Some(site.clone());
    join::join(&root, &ctl.token(), &args).await.unwrap();
    use_free_internal_ports(&root);
    put_geo_files(&root);
    let at_join = ctl.state.lock().unwrap().join_endpoints.clone().unwrap();
    assert_eq!(at_join.hy2.pin_sha256, "");
    assert_eq!(at_join.hy2.sni, "n1.example.org");
    assert_eq!(at_join.vless.sni, "n1.example.org");

    let r2 = root.clone();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let node = tokio::spawn(async move {
        run::run(fast(&r2), async {
            let _ = stop_rx.await;
        })
        .await
    });
    assert!(wait_for(10, || ctl.reports().len() >= 2).await);
    let redirect = plain_get(site.http_port, "/docs?a=1").await;
    assert!(redirect.starts_with("HTTP/1.1 301"), "{redirect}");
    assert!(
        redirect
            .to_ascii_lowercase()
            .contains("\r\nlocation: https://n1.example.org/docs?a=1\r\n"),
        "{redirect}"
    );
    assert!(!root.path(paths::XRAY_CONFIG).exists());
    assert!(!root.path(paths::HYSTERIA_CONFIG).exists());
    assert!(!root.path(paths::SITE_TLS_DIR).exists());
    for r in ctl.reports() {
        assert_eq!(r.health.endpoints.hy2.pin_sha256, "");
        assert_eq!(r.health.endpoints.vless.sni, "n1.example.org");
    }
    // Stopped, so its site and port 80 close.
    stop_tx.send(()).unwrap();
    assert_eq!(node.await.unwrap(), Ok(Outcome::Stopped));

    // A certificate in place (as if Let's Encrypt had issued it).
    let (chain, key) = site_cert("n1.example.org");
    crate::fsutil::write_private(&root.path(paths::SITE_KEY), key.as_bytes()).unwrap();
    crate::fsutil::write_private(&root.path(paths::SITE_CHAIN), chain.as_bytes()).unwrap();
    let r2 = root.clone();
    let node = tokio::spawn(async move { run::run(fast(&r2), std::future::pending()).await });
    let (xc, hc) = (
        root.path(paths::XRAY_CONFIG),
        root.path(paths::HYSTERIA_CONFIG),
    );
    assert!(wait_for(10, || xc.exists() && hc.exists()).await);
    node.abort();
    let x: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&xc).unwrap()).unwrap();
    let reality = &x["inbounds"][0]["streamSettings"]["realitySettings"];
    assert_eq!(reality["target"], format!("127.0.0.1:{}", site.port));
    assert_eq!(reality["serverNames"][0], "n1.example.org");
    let h: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&hc).unwrap()).unwrap();
    assert_eq!(
        h["tls"]["cert"],
        root.path(paths::SITE_CHAIN).display().to_string()
    );
    assert_eq!(
        h["masquerade"]["proxy"]["url"],
        format!("https://127.0.0.1:{}/", site.port)
    );
}

/// Without Xray's geo data the node starts neither proxy, and says why: it
/// never lets Hysteria download data of its own (docs/design/node.md,
/// "Traffic to China"). Once the files are back, both start.
#[tokio::test(flavor = "multi_thread")]
async fn without_geo_data_the_proxies_do_not_start() {
    let ctl = TestControl::start().await;
    let root = temp_root("no-geo");
    join::join(&root, &ctl.token(), &loopback_args())
        .await
        .unwrap();
    use_free_internal_ports(&root);
    // Only one of the two files, and that one empty.
    std::fs::create_dir_all(root.path(paths::ASSET_DIR)).unwrap();
    std::fs::write(root.path(paths::GEOSITE_DAT), b"").unwrap();
    let r2 = root.clone();
    let node = tokio::spawn(async move { run::run(fast(&r2), std::future::pending()).await });
    let said = |name: &str| {
        crate::log::capture::all().iter().any(|l| {
            l.contains(&format!(
                "cannot prepare {name}: Xray's geoip data in /opt/sulam/bin is not readable"
            )) && l.contains("refuse traffic to China")
        })
    };
    assert!(wait_for(10, || said("xray") && said("hysteria")).await);
    assert!(wait_for(10, || ctl.reports().len() >= 2).await);
    let (xc, hc) = (
        root.path(paths::XRAY_CONFIG),
        root.path(paths::HYSTERIA_CONFIG),
    );
    assert!(!xc.exists() && !hc.exists());
    // geoip.dat back, geosite.dat still empty: still nothing.
    std::fs::write(root.path(paths::GEOIP_DAT), b"geo").unwrap();
    assert!(
        wait_for(10, || crate::log::capture::all()
            .iter()
            .any(|l| l.contains(
                "geosite data in /opt/sulam/bin is empty or not a file"
            )))
        .await
    );
    assert!(!xc.exists() && !hc.exists());
    // Both in place: both configs are written, and Hysteria's names the
    // files.
    put_geo_files(&root);
    assert!(wait_for(20, || xc.exists() && hc.exists()).await);
    node.abort();
    let h: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&hc).unwrap()).unwrap();
    assert_eq!(
        h["acl"]["geoip"],
        root.path(paths::GEOIP_DAT).display().to_string()
    );
    assert_eq!(
        h["acl"]["geosite"],
        root.path(paths::GEOSITE_DAT).display().to_string()
    );
}

/// The endpoints the node sends, at join and in its reports, carry the
/// SHA-256 of its own Hysteria certificate and the flow its Xray config uses.
#[tokio::test(flavor = "multi_thread")]
async fn endpoints_carry_the_hy2_pin_and_the_xray_flow() {
    let ctl = TestControl::start().await;
    let root = temp_root("endpoints");
    join::join(&root, &ctl.token(), &loopback_args())
        .await
        .unwrap();
    use_free_internal_ports(&root);
    put_geo_files(&root);

    // The pin, computed here from hy2.crt's DER.
    let pem = std::fs::read_to_string(root.path(paths::HY2_CRT)).unwrap();
    let (_, p) = x509_parser::pem::parse_x509_pem(pem.as_bytes()).unwrap();
    let pin = crate::util::hex(&crate::util::sha256(&p.contents));
    assert_eq!(pin.len(), 64);
    assert_eq!(pin, pin.to_lowercase());

    let at_join = ctl.state.lock().unwrap().join_endpoints.clone().unwrap();
    assert_eq!(at_join.hy2.pin_sha256, pin);

    // Run until a report is in and Xray's config has a user.
    ctl.upsert(cred("cred-e", 1_000_000));
    let r2 = root.clone();
    let node = tokio::spawn(async move { run::run(fast(&r2), std::future::pending()).await });
    let xray_config = root.path(paths::XRAY_CONFIG);
    assert!(
        wait_for(10, || !ctl.reports().is_empty()
            && std::fs::read_to_string(&xray_config)
                .is_ok_and(|t| t.contains("cred-e")))
        .await
    );
    node.abort();

    let cfg: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&xray_config).unwrap()).unwrap();
    let flow = cfg["inbounds"][0]["settings"]["clients"][0]["flow"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!flow.is_empty());
    assert_eq!(at_join.vless.flow, flow);
    for r in ctl.reports() {
        assert_eq!(r.health.endpoints.hy2.pin_sha256, pin);
        assert_eq!(r.health.endpoints.vless.flow, flow);
    }
}
