//! G6 test with the real Xray and Hysteria (docs/design/protocol.md#tests):
//! a session through both protocols from known loopback client addresses,
//! then everything sulam-node wrote (state, counters, generated configs,
//! its log lines, every report it sent) is searched for those addresses
//! and for any IPv4/IPv6 address.
//!
//! It also checks, against the real programs: users added and removed in
//! Xray through its API without a restart, counters read with reset, the
//! direction of Hysteria's tx/rx, and that a revoked credential stops
//! working in both.
//!
//! Needs `SULAM_TEST_XRAY` and `SULAM_TEST_HYSTERIA` (paths to the
//! binaries); without them it passes after printing that it was skipped.
//! Xray's `geoip.dat` and `geosite.dat` are taken from `SULAM_TEST_GEO`,
//! else from the folder of `SULAM_TEST_XRAY`: both programs load them at
//! start, so this also checks that they accept the China rules.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rcgen::{CertificateParams, KeyPair};
use rustls::ServerConfig;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use sulam_core::protocol::ServiceStatus;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use crate::join;
use crate::keys;
use crate::paths;
use crate::run::{self, Options};
use crate::settings;
use crate::store;
use crate::testutil::*;
use crate::{filter, tlsconf};

/// The Xray client sends from this address (`sendThrough`).
const XRAY_CLIENT_ADDR: &str = "127.0.0.77";
/// Hysteria's client cannot choose; it sends from 127.0.0.1.
const HY_CLIENT_ADDR: &str = "127.0.0.1";
/// The echo server answers each read with this many times the bytes.
const ECHO_FACTOR: usize = 5;

fn bins() -> Option<(PathBuf, PathBuf)> {
    let x = std::env::var_os("SULAM_TEST_XRAY")?;
    let h = std::env::var_os("SULAM_TEST_HYSTERIA")?;
    Some((x.into(), h.into()))
}

/// A TLS 1.3 server for Reality to imitate (its `target`).
async fn reality_target() -> u16 {
    let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let cert = CertificateParams::new(vec!["reality.test".to_string()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let mut config = ServerConfig::builder_with_provider(tlsconf::provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )
        .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = l.accept().await else {
                continue;
            };
            let a = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(mut s) = a.accept(tcp).await {
                    let mut buf = [0u8; 1024];
                    while let Ok(n) = s.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                    }
                }
            });
        }
    });
    port
}

/// Answers each read of n bytes with n * ECHO_FACTOR bytes.
async fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                continue;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                while let Ok(n) = s.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let reply = vec![b'r'; n * ECHO_FACTOR];
                    if s.write_all(&reply).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

/// Sends `n` bytes to 127.0.0.1:`dest` through a SOCKS5 proxy and reads the
/// answer. True if the whole answer came back.
async fn through_socks(socks: u16, dest: u16, n: usize) -> bool {
    let attempt = async {
        let mut s = TcpStream::connect(("127.0.0.1", socks)).await.ok()?;
        s.write_all(&[5, 1, 0]).await.ok()?;
        let mut r = [0u8; 2];
        s.read_exact(&mut r).await.ok()?;
        let mut req = vec![5, 1, 0, 1, 127, 0, 0, 1];
        req.extend_from_slice(&dest.to_be_bytes());
        s.write_all(&req).await.ok()?;
        let mut rep = [0u8; 10];
        s.read_exact(&mut rep).await.ok()?;
        if rep[1] != 0 {
            return None;
        }
        s.write_all(&vec![b'q'; n]).await.ok()?;
        let mut got = vec![0u8; n * ECHO_FACTOR];
        s.read_exact(&mut got).await.ok()?;
        Some(())
    };
    tokio::time::timeout(Duration::from_secs(4), attempt)
        .await
        .ok()
        .flatten()
        .is_some()
}

/// Opens a connection through a SOCKS5 proxy and checks one exchange.
async fn open_through(socks: u16, dest: u16) -> Option<TcpStream> {
    let mut s = TcpStream::connect(("127.0.0.1", socks)).await.ok()?;
    s.write_all(&[5, 1, 0]).await.ok()?;
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.ok()?;
    let mut req = vec![5, 1, 0, 1, 127, 0, 0, 1];
    req.extend_from_slice(&dest.to_be_bytes());
    s.write_all(&req).await.ok()?;
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep).await.ok()?;
    s.write_all(&[b'q'; 10]).await.ok()?;
    let mut got = [0u8; 10 * ECHO_FACTOR];
    tokio::time::timeout(Duration::from_secs(4), s.read_exact(&mut got))
        .await
        .ok()?
        .ok()?;
    Some(s)
}

/// Keeps using an open connection; true once it stops working (within `secs`).
async fn gets_cut(mut s: TcpStream, secs: u64) -> bool {
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    while tokio::time::Instant::now() < end {
        if s.write_all(&[b'q'; 10]).await.is_err() {
            return true;
        }
        let mut got = [0u8; 10 * ECHO_FACTOR];
        match tokio::time::timeout(Duration::from_secs(2), s.read_exact(&mut got)).await {
            Ok(Ok(_)) => {}
            _ => return true,
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    false
}

async fn retry_through(socks: u16, dest: u16, n: usize) -> bool {
    for _ in 0..30 {
        if through_socks(socks, dest, n).await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    false
}

fn spawn_client(bin: &Path, args: &[&str], log: &Path) -> tokio::process::Child {
    let f = std::fs::File::create(log).unwrap();
    tokio::process::Command::new(bin)
        .args(args)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(f.try_clone().unwrap())
        .stderr(f)
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

/// Every file under `dir`, recursively.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(files(&p));
            } else if p.is_file() {
                // Sockets (Xray's API) hold no data to search.
                out.push(p);
            }
        }
    }
    out
}

/// TCP ports the process started with `config` in its command line listens
/// on: its socket inodes matched against `/proc/net/tcp` and `tcp6` (state
/// `0A` is LISTEN).
fn tcp_listen_ports(config: &Path) -> Vec<u16> {
    let want = config.display().to_string();
    let mut inodes = std::collections::BTreeSet::new();
    for e in std::fs::read_dir("/proc").unwrap().flatten() {
        let dir = e.path();
        let Ok(cmd) = std::fs::read(dir.join("cmdline")) else {
            continue;
        };
        if !cmd.split(|b| *b == 0).any(|a| a == want.as_bytes()) {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(dir.join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            if let Ok(t) = std::fs::read_link(fd.path()) {
                let t = t.display().to_string();
                if let Some(n) = t.strip_prefix("socket:[") {
                    inodes.insert(n.trim_end_matches(']').to_string());
                }
            }
        }
    }
    assert!(!inodes.is_empty(), "no process found for {want}");
    let mut ports = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        for line in std::fs::read_to_string(table).unwrap().lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() > 9 && f[3] == "0A" && inodes.contains(f[9]) {
                let port = f[1].rsplit(':').next().unwrap();
                ports.push(u16::from_str_radix(port, 16).unwrap());
            }
        }
    }
    ports.sort();
    ports.dedup();
    ports
}

fn totals(ctl: &TestControl, id: &str) -> (u64, u64) {
    ctl.reports()
        .iter()
        .rev()
        .find_map(|r| r.totals.iter().find(|t| t.id == id).map(|t| (t.up, t.down)))
        .unwrap_or((0, 0))
}

#[tokio::test(flavor = "multi_thread")]
async fn g6_no_buyer_address_is_kept() {
    let Some((xray_bin, hy_bin)) = bins() else {
        eprintln!("skipped: set SULAM_TEST_XRAY and SULAM_TEST_HYSTERIA to run the G6 test");
        return;
    };
    let ctl = TestControl::start().await;
    let target = reality_target().await;
    let echo = echo_server().await;
    let root = temp_root("g6");
    let mut args = loopback_args();
    args.reality_target = format!("127.0.0.1:{target}");
    join::join(&root, &ctl.token(), &args).await.unwrap();
    use_free_internal_ports(&root);
    let bin_dir = root.path("/opt/sulam/bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::os::unix::fs::symlink(&xray_bin, root.path(paths::XRAY_BIN)).unwrap();
    std::os::unix::fs::symlink(&hy_bin, root.path(paths::HYSTERIA_BIN)).unwrap();
    // The geo data from the same Xray release, as the installer puts it.
    let geo_dir = std::env::var_os("SULAM_TEST_GEO")
        .map(PathBuf::from)
        .unwrap_or_else(|| xray_bin.parent().unwrap().to_path_buf());
    for (name, abs) in [
        ("geoip.dat", paths::GEOIP_DAT),
        ("geosite.dat", paths::GEOSITE_DAT),
    ] {
        let from = geo_dir.join(name);
        assert!(
            from.is_file(),
            "{} is missing: set SULAM_TEST_GEO to the folder of Xray's geoip.dat and geosite.dat",
            from.display()
        );
        std::os::unix::fs::symlink(&from, root.path(abs)).unwrap();
    }

    let mut opts = Options::new(root.clone());
    opts.tick = Duration::from_millis(200);
    opts.report_every = Duration::from_millis(300);
    opts.xray_hooks.allow_loopback = true;
    opts.hy_hooks.allow_loopback = true;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let node = tokio::spawn(run::run(opts, async {
        let _ = stop_rx.await;
    }));

    // Both programs up, before any credential exists, so the credential
    // reaches Xray through its API.
    assert!(
        wait_for(30, || ctl.reports().iter().any(|r| r.health.xray
            == ServiceStatus::Ok
            && r.health.hysteria == ServiceStatus::Ok))
        .await,
        "Xray and Hysteria did not come up"
    );
    // Xray's API is a Unix socket, mode 0600, and the only TCP port Xray
    // listens on is the VLESS inbound.
    {
        use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
        let meta = std::fs::metadata(root.path(paths::XRAY_API_SOCK)).unwrap();
        assert!(meta.file_type().is_socket());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let s = settings::load_node(&root).unwrap().unwrap();
        assert_eq!(
            tcp_listen_ports(&root.path(paths::XRAY_CONFIG)),
            vec![s.vless_port]
        );
    }
    let c = cred("g6-cred", 1 << 40);
    ctl.upsert(c.clone());
    assert!(wait_for(10, || store::load_state(&root).0.credentials.len() == 1).await);
    tokio::time::sleep(Duration::from_millis(600)).await;

    let s = settings::load_node(&root).unwrap().unwrap();
    let reality = join::load_reality_key(&root).unwrap().unwrap();
    let pin = keys::cert_info(&std::fs::read_to_string(root.path(paths::HY2_CRT)).unwrap())
        .unwrap()
        .sha256_hex();
    let client_dir = root.path("/client");
    std::fs::create_dir_all(&client_dir).unwrap();
    let (socks_x, socks_h) = (free_port(), free_port());
    let xc = serde_json::json!({
        "log": {"loglevel": "warning"},
        "inbounds": [{"listen": "127.0.0.1", "port": socks_x, "protocol": "socks", "settings": {"udp": false}}],
        "outbounds": [{
            "protocol": "vless",
            "sendThrough": XRAY_CLIENT_ADDR,
            "settings": {"vnext": [{"address": "127.0.0.1", "port": s.vless_port,
                "users": [{"id": c.vless_uuid.expose(), "encryption": "none", "flow": "xtls-rprx-vision"}]}]},
            "streamSettings": {"network": "raw", "security": "reality", "realitySettings": {
                "serverName": "reality.test", "fingerprint": "chrome",
                "password": reality.public, "shortId": s.reality_short_id}},
        }],
    });
    let hc = serde_json::json!({
        "server": format!("127.0.0.1:{}", s.hy2_port),
        "auth": c.hy2_password.expose(),
        "tls": {"sni": "node.test", "insecure": true, "pinSHA256": pin},
        "socks5": {"listen": format!("127.0.0.1:{socks_h}")},
    });
    let xc_path = client_dir.join("xray-client.json");
    let hc_path = client_dir.join("hy-client.json");
    std::fs::write(&xc_path, xc.to_string()).unwrap();
    std::fs::write(&hc_path, hc.to_string()).unwrap();
    let mut xclient = spawn_client(
        &xray_bin,
        &["run", "-c", xc_path.to_str().unwrap()],
        &client_dir.join("xray-client.log"),
    );
    let mut hclient = spawn_client(
        &hy_bin,
        &[
            "client",
            "-c",
            hc_path.to_str().unwrap(),
            "--disable-update-check",
        ],
        &client_dir.join("hy-client.log"),
    );

    // A session through each protocol.
    assert!(
        retry_through(socks_x, echo, 1000).await,
        "no traffic through VLESS + Reality"
    );
    assert!(
        wait_for(10, || totals(&ctl, "g6-cred").0 >= 1000).await,
        "Xray's counters were not read"
    );
    let (up_x, down_x) = totals(&ctl, "g6-cred");
    assert!(
        down_x >= 1000 * ECHO_FACTOR as u64 && up_x < down_x,
        "Xray up {up_x} down {down_x}"
    );
    assert!(
        retry_through(socks_h, echo, 3000).await,
        "no traffic through Hysteria 2"
    );
    assert!(
        wait_for(10, || totals(&ctl, "g6-cred").0 >= up_x + 3000).await,
        "Hysteria's counters were not read"
    );
    let (up, down) = totals(&ctl, "g6-cred");
    // rx (the answer) is counted as down: 5 times what was sent.
    assert!(
        down - down_x >= 3000 * ECHO_FACTOR as u64 && down - down_x > 3 * (up - up_x),
        "Hysteria up {} down {}",
        up - up_x,
        down - down_x
    );

    eprintln!("g6: Xray up {up_x} down {down_x}; with Hysteria up {up} down {down}");

    // Revoke: removed from Xray through the API, refused and kicked in
    // Hysteria. Connections already open are cut too.
    let open_x = open_through(socks_x, echo)
        .await
        .expect("open VLESS connection");
    let open_h = open_through(socks_h, echo)
        .await
        .expect("open Hysteria connection");
    ctl.remove("g6-cred");
    let (cut_x, cut_h) = tokio::join!(gets_cut(open_x, 15), gets_cut(open_h, 15));
    assert!(cut_x, "an open VLESS connection survived the revoke");
    assert!(cut_h, "an open Hysteria connection survived the revoke");
    assert!(wait_for(10, || store::load_state(&root).0.credentials.is_empty()).await);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(
        !through_socks(socks_x, echo, 100).await,
        "VLESS still works after revoke"
    );
    assert!(
        !through_socks(socks_h, echo, 100).await,
        "Hysteria still works after revoke"
    );

    stop_tx.send(()).unwrap();
    node.await.unwrap().unwrap();
    let _ = xclient.kill().await;
    let _ = hclient.kill().await;

    // The search. Generated configs hold the APIs' loopback addresses by
    // design; they are searched for the client addresses only. Reports hold
    // the node's own host and Reality server name (its endpoints) by design;
    // those are taken out first, as the search counts them as domains.
    let mut hits = Vec::new();
    let mut reports = serde_json::to_string(&ctl.reports()).unwrap();
    for own in [&args.host, &args.reality_server_name] {
        reports = reports.replace(own.as_str(), "");
    }
    let mut texts: Vec<(String, String)> = vec![("reports".into(), reports)];
    for p in files(&root.path(paths::VAR_NODE)) {
        let text = String::from_utf8_lossy(&std::fs::read(&p).unwrap()).into_owned();
        texts.push((p.display().to_string(), text));
    }
    for line in crate::log::capture::all() {
        texts.push(("log".into(), line));
    }
    for (name, text) in &texts {
        if text.contains(XRAY_CLIENT_ADDR) {
            hits.push(format!("{name}: holds {XRAY_CLIENT_ADDR}"));
        }
        let generated = name.contains("/run/");
        if !generated {
            for line in text.lines() {
                if line.contains(HY_CLIENT_ADDR) || filter::holds_address(line) {
                    hits.push(format!("{name}: {line}"));
                }
            }
        }
    }
    assert!(hits.is_empty(), "addresses found:\n{}", hits.join("\n"));
    // state.json and counters.json existed and were searched.
    assert!(texts.iter().any(|(n, _)| n.ends_with("state.json")));
    assert!(texts.iter().any(|(n, _)| n.ends_with("counters.json")));
}
