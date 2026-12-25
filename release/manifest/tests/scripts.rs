//! The release scripts (docs/design/release.md, "Release workflow"), run with
//! bash on made-up files. `zikaron` is a fake on PATH that writes down every
//! call and answers from files the test writes; no chain, desktop or
//! network is reached. The scripts read JSON with `node`, which is in
//! `nix develop`.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use sulam_release::sha256_hex;

fn release_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "sulam-release-scripts-{}-{}-{name}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn write_exec(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A folder of release files, with SHA256SUMS and BUILD-INFO.txt.
fn files() -> (PathBuf, Vec<(String, String)>) {
    let d = scratch("files");
    let mut v = Vec::new();
    for (name, body) in [
        ("sulam-0.1.0-linux-x86_64", "installer"),
        ("sulam-control-0.1.0-linux-x86_64", "control"),
        ("sulam-release-0.1.0.toml", "manifest"),
    ] {
        fs::write(d.join(name), body).unwrap();
        v.push((name.to_string(), sha256_hex(body.as_bytes())));
    }
    fs::write(d.join("SHA256SUMS"), "x").unwrap();
    fs::write(d.join("BUILD-INFO.txt"), "x").unwrap();
    (d, v)
}

/// A fake `zikaron` in a new folder: each call is appended to `calls`, a
/// `--basis` file is copied to `basis-seen.json`, and it prints
/// `<dir>/<verb>.json` (or `<dir>/<verb>-<file name>.json` for a call with
/// `--file`) and exits with `<dir>/<verb>.exit`, else 0.
fn fake_zikaron() -> PathBuf {
    let d = scratch("bin");
    write_exec(
        &d.join("zikaron"),
        r#"#!/usr/bin/env bash
here=$(dirname "$0")
echo "$*" >>"$here/calls"
verb=$1
file=''
while [ "$#" -gt 0 ]; do
  [ "$1" = --file ] && file=$(basename "$2")
  [ "$1" = --basis ] && cp "$2" "$here/basis-seen.json"
  shift
done
answer=$here/$verb.json
[ -n "$file" ] && [ -f "$here/$verb-$file.json" ] && answer=$here/$verb-$file.json
[ -f "$answer" ] && cat "$answer"
code=0
[ -f "$here/$verb.exit" ] && code=$(cat "$here/$verb.exit")
exit "$code"
"#,
    );
    d
}

fn run(script: &str, bin: Option<&Path>, args: &[&str]) -> Output {
    let mut path = std::env::var("PATH").unwrap_or_default();
    if let Some(b) = bin {
        path = format!("{}:{path}", b.display());
    }
    Command::new("bash")
        .arg(release_dir().join(script))
        .args(args)
        .env("PATH", path)
        .output()
        .unwrap()
}

fn calls(bin: &Path) -> String {
    fs::read_to_string(bin.join("calls")).unwrap_or_default()
}

// --- record.sh

#[test]
fn record_lists_what_the_ledger_holds_and_writes_nothing() {
    let (dir, v) = files();
    let bin = fake_zikaron();
    fs::write(
        bin.join(format!("kit-verify-{}.json", v[0].0)),
        r#"{"fileFound":true,"fileEntryId":"0xaaa1","entries":3}"#,
    )
    .unwrap();
    fs::write(
        bin.join("kit-verify.json"),
        r#"{"fileFound":false,"entries":3}"#,
    )
    .unwrap();
    fs::write(bin.join("kit-verify.exit"), "1").unwrap();
    let o = run(
        "record.sh",
        Some(&bin),
        &[
            "--home",
            "/h/zk",
            "--dir",
            dir.to_str().unwrap(),
            "--kit",
            "https://x.example/zikaron/sulam-releases.zkit",
        ],
    );
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    assert!(
        out.contains(&format!("recorded 0xaaa1  {}  {}", v[0].1, v[0].0)),
        "{out}"
    );
    assert!(
        out.contains(&format!("not recorded  {}  {}", v[1].1, v[1].0)),
        "{out}"
    );
    // The commands are printed for the two files not recorded, not run.
    assert!(out.contains("zikaron history --home /h/zk"), "{out}");
    assert!(out.contains("zikaron anchor --home /h/zk"), "{out}");
    assert!(
        !out.contains(&format!("--file {}", dir.join(&v[0].0).display())),
        "{out}"
    );
    let c = calls(&bin);
    assert_eq!(c.lines().count(), 3, "{c}");
    assert!(
        c.lines()
            .all(|l| l.starts_with("kit-verify --home /h/zk --kit ")),
        "{c}"
    );
    // SHA256SUMS and BUILD-INFO.txt are not release records.
    assert!(
        !c.contains("SHA256SUMS") && !c.contains("BUILD-INFO"),
        "{c}"
    );
}

#[test]
fn record_with_everything_recorded() {
    let (dir, _) = files();
    let bin = fake_zikaron();
    fs::write(
        bin.join("kit-verify.json"),
        r#"{"fileFound":true,"fileEntryId":"0xb"}"#,
    )
    .unwrap();
    let o = run(
        "record.sh",
        Some(&bin),
        &[
            "--home",
            "/h",
            "--dir",
            dir.to_str().unwrap(),
            "--kit",
            "k.zkit",
        ],
    );
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    assert!(out.contains("Every file is recorded"), "{out}");
    assert!(!out.contains("zikaron history"), "{out}");
}

#[test]
fn record_without_a_kit_lists_nothing_as_recorded() {
    let (dir, _) = files();
    let bin = fake_zikaron();
    let o = run(
        "record.sh",
        Some(&bin),
        &["--home", "/h", "--dir", dir.to_str().unwrap()],
    );
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    assert_eq!(
        out.matches("not recorded (no kit given)").count(),
        3,
        "{out}"
    );
    assert!(calls(&bin).is_empty());
}

#[test]
fn record_refusals() {
    let (dir, _) = files();
    let bin = fake_zikaron();
    let d = dir.to_str().unwrap();
    // No --home; a key is not an option; zikaron cannot answer.
    assert_eq!(
        run("record.sh", Some(&bin), &["--dir", d]).status.code(),
        Some(2)
    );
    assert_eq!(
        run(
            "record.sh",
            Some(&bin),
            &["--home", "/h", "--dir", d, "--key", "0x11"]
        )
        .status
        .code(),
        Some(2)
    );
    fs::write(bin.join("kit-verify.exit"), "4").unwrap();
    let o = run(
        "record.sh",
        Some(&bin),
        &["--home", "/h", "--dir", d, "--kit", "k"],
    );
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
}

// --- verify-record.sh

/// The root of the installer's record tests
/// (server/installer/src/download/record/tests.rs), so the bases compare.
const ROOT: &str = "0x00000000000000000000000000000000000000aa";
const KEY2: &str = "0x00000000000000000000000000000000000000cc";

/// The basis the installer writes for `ROOT` on mainnet with the nodes'
/// lower head at 30 000 000: record.rs `basis_json`, as the installer's
/// test `a_recorded_release_is_read_from_the_wiki_and_two_nodes` spells it
/// (toBlock 30 000 000 less HEAD_MARGIN 64).
const INSTALLER_BASIS: &str = "{\"chains\":[{\"chainId\":1,\"fromBlock\":26087229,\"registries\":[\"0x36ea8a857a5fe813429d4d9947000c644a88809a\"],\"senders\":[\"0x00000000000000000000000000000000000000aa\"],\"toBlock\":29999936}]}";

const SCAN_OK: &str = r#"{"ok":true,"singleSource":false,"fragment":{"anchors":[]}}"#;

/// kit-verify's answer: a record per file, with `extra` fields.
fn records(v: &[(String, String)], extra: &[(&str, &str)]) -> String {
    let rs: Vec<String> = v
        .iter()
        .enumerate()
        .map(|(i, (name, sha))| {
            let more: String = extra
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, e)| format!(",{e}"))
                .collect();
            format!(
                r#"{{"entryId":"0xe{i}","content":"0x{sha}","original":"missing","anchored":"anchored"{more}}}"#
            )
        })
        .collect();
    // As zikaron 0.2.4 for a kit whose programs were left out: not every
    // record holds, so `ok` false, E_RECORDS and exit 3 (good_zikaron).
    format!(
        r#"{{"entries":4,"kitId":"0x{}","ok":false,"reason":"E_RECORDS","records":[{}]}}"#,
        "39".repeat(32),
        rs.join(",")
    )
}

/// audit's answer: `label` for `root`, the entries `0xe0`.. `0xe<n-1>`
/// anchored and `0xe<n>`.. `0xe3` not, in the report's shape
/// (`base/docs/zikaron-v2.md` 8.6: `anchored` rows `{entry_id, anchors}`,
/// `unanchored` a list of hex32).
fn audit(label: &str, root: &str, n: usize) -> String {
    let a: Vec<String> = (0..n)
        .map(|i| {
            format!(
                r#"{{"anchors":[{{"blockNumber":12392498,"blockTimestamp":1797979428,"chainId":1,"sender":"{root}","tx":"0x{}"}}],"entry_id":"0xE{i}"}}"#,
                "e4".repeat(32)
            )
        })
        .collect();
    let u: Vec<String> = (n..4).map(|i| format!(r#""0xe{i}""#)).collect();
    format!(
        r#"{{"anchored":[{}],"entries":4,"label":"{label}","root":"{root}","unanchored":[{}]}}"#,
        a.join(","),
        u.join(",")
    )
}

/// A fake zikaron answering a good scan and audit, and `kit-verify` for `v`.
fn good_zikaron(v: &[(String, String)]) -> PathBuf {
    let bin = fake_zikaron();
    fs::write(bin.join("scan.json"), SCAN_OK).unwrap();
    fs::write(bin.join("audit.json"), audit("COMPLETE", ROOT, v.len())).unwrap();
    fs::write(bin.join("kit-verify.json"), records(v, &[])).unwrap();
    fs::write(bin.join("kit-verify.exit"), "3").unwrap();
    bin
}

fn verify(bin: &Path, dir: &Path, more: &[&str]) -> Output {
    let mut args = vec![
        "--kit",
        "/k/sulam-releases.zkit",
        "--root",
        ROOT,
        "--dir",
        dir.to_str().unwrap(),
    ];
    args.extend_from_slice(more);
    run("verify-record.sh", Some(bin), &args)
}

/// A JSON-RPC node on 127.0.0.1 answering `eth_blockNumber` with `head`
/// (or HTTP 500 for `None`), for `n` requests. Its URL.
fn node(head: Option<u64>, n: usize) -> String {
    use std::io::{Read as _, Write as _};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/key-in-path", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming().take(n) {
            let mut s = s.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            // Headers, then the body by its length.
            loop {
                let k = s.read(&mut buf).unwrap();
                if k == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..k]);
                let t = String::from_utf8_lossy(&req).to_string();
                if let Some(end) = t.find("\r\n\r\n") {
                    let len = t
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if req.len() >= end + 4 + len {
                        assert!(t.contains("eth_blockNumber"), "{t}");
                        break;
                    }
                }
            }
            let (status, body) = match head {
                Some(h) => (
                    "200 OK",
                    format!(r#"{{"jsonrpc":"2.0","id":1,"result":"0x{h:x}"}}"#),
                ),
                None => ("500 Internal Server Error", String::new()),
            };
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

#[test]
fn verify_complete_with_the_installers_basis() {
    let (dir, v) = files();
    let bin = good_zikaron(&v);
    // Two nodes; the lower head counts, less the margin.
    let a = node(Some(30_000_100), 1);
    let b = node(Some(30_000_000), 1);
    let o = verify(&bin, &dir, &["--endpoint", &a, "--endpoint", &b]);
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    assert!(out.contains("audit: COMPLETE"), "{out}");
    assert!(out.contains("COMPLETE: every file"), "{out}");
    assert_eq!(
        fs::read_to_string(bin.join("basis-seen.json")).unwrap(),
        INSTALLER_BASIS
    );
    let c = calls(&bin);
    let lines: Vec<&str> = c.lines().collect();
    assert_eq!(lines.len(), 3, "{c}");
    assert!(lines[0].starts_with("scan --basis "), "{c}");
    assert!(
        lines[0].ends_with(&format!(" --endpoint 1={a} --endpoint 1={b}")),
        "{c}"
    );
    assert!(!lines[0].contains("--ledger"), "{c}");
    assert!(
        lines[1].starts_with(&format!(
            "audit --ledger /k/sulam-releases.zkit --root {ROOT} --fragment "
        )),
        "{c}"
    );
    assert!(
        lines[2].starts_with("kit-verify --kit /k/sulam-releases.zkit --fragment "),
        "{c}"
    );
}

#[test]
fn verify_keys_and_to_block_shape_the_basis() {
    let (dir, v) = files();
    // As the installer: the root always, the keys lower case, byte order,
    // no repeats; `--to-block` instead of asking the nodes.
    let bin = good_zikaron(&v);
    let upper_root = ROOT.to_uppercase().replacen("0X", "0x", 1);
    let keys = format!(
        "{},{upper_root}",
        KEY2.to_uppercase().replacen("0X", "0x", 1)
    );
    let o = verify(
        &bin,
        &dir,
        &[
            "--keys",
            &keys,
            "--to-block",
            "29999936",
            "--endpoint",
            "http://127.0.0.1:9/a",
            "--endpoint",
            "http://127.0.0.1:9/b",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        fs::read_to_string(bin.join("basis-seen.json")).unwrap(),
        INSTALLER_BASIS.replace(
            &format!("\"senders\":[\"{ROOT}\"]"),
            &format!("\"senders\":[\"{ROOT}\",\"{KEY2}\"]")
        )
    );
    // Sepolia: its chain, registry and start block.
    let bin = good_zikaron(&v);
    let o = verify(
        &bin,
        &dir,
        &[
            "--network",
            "sepolia",
            "--to-block",
            "11800000",
            "--endpoint",
            "https://a",
            "--endpoint",
            "https://b",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert!(calls(&bin).contains("--endpoint 11155111=https://a --endpoint 11155111=https://b"));
    assert_eq!(
        fs::read_to_string(bin.join("basis-seen.json")).unwrap(),
        format!(
            "{{\"chains\":[{{\"chainId\":11155111,\"fromBlock\":11715660,\"registries\":[\"0xc29410b882c4c3b77e33659d2f06ac563e7b08a3\"],\"senders\":[\"{ROOT}\"],\"toBlock\":11800000}}]}}"
        )
    );
    // Bad keys and block numbers are refused before zikaron runs.
    for bad in [
        ["--keys", "0x12"],
        ["--to-block", "-1"],
        ["--network", "base"],
    ] {
        let bin = good_zikaron(&v);
        let mut more = bad.to_vec();
        more.extend(["--endpoint", "https://a", "--endpoint", "https://b"]);
        let o = verify(&bin, &dir, &more);
        assert_eq!(o.status.code(), Some(2), "{bad:?} {}", text(&o));
        assert!(calls(&bin).is_empty());
    }
}

#[test]
fn verify_fixtures_carry_their_own_basis() {
    let (dir, v) = files();
    let reading = |basis: &str| {
        format!(r#"{{"ok":true,"singleSource":false,"fragment":{{"anchors":[],"basis":{basis}}}}}"#)
    };
    // The recording's basis is this root's on this chain: no --basis.
    let bin = good_zikaron(&v);
    fs::write(bin.join("scan.json"), reading(INSTALLER_BASIS)).unwrap();
    let o = verify(
        &bin,
        &dir,
        &["--fixture", "/f/a.json", "--fixture", "/f/b.json"],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert!(calls(&bin).starts_with("scan --fixture /f/a.json --fixture /f/b.json\n"));
    // And with the block named, it must be the same.
    let o = verify(
        &bin,
        &dir,
        &["--fixture", "/f/a.json", "--to-block", "29999936"],
    );
    assert!(o.status.success(), "{}", text(&o));
    let o = verify(
        &bin,
        &dir,
        &["--fixture", "/f/a.json", "--to-block", "29999937"],
    );
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    // Another chain's or another root's recording is refused.
    for other in [
        INSTALLER_BASIS.replace("\"chainId\":1,", "\"chainId\":11155111,"),
        INSTALLER_BASIS.replace(ROOT, KEY2),
    ] {
        let bin = good_zikaron(&v);
        fs::write(bin.join("scan.json"), reading(&other)).unwrap();
        let o = verify(&bin, &dir, &["--fixture", "/f/a.json"]);
        assert_eq!(o.status.code(), Some(1), "{}", text(&o));
        assert!(text(&o).contains("another basis"), "{}", text(&o));
        assert_eq!(calls(&bin).lines().count(), 1);
    }
    // Endpoints and fixtures together: refused.
    let bin = good_zikaron(&v);
    let o = verify(
        &bin,
        &dir,
        &["--fixture", "f", "--endpoint", "a", "--endpoint", "b"],
    );
    assert_eq!(o.status.code(), Some(2));
    assert!(calls(&bin).is_empty());
}

#[test]
fn verify_refuses_gaps_withdrawn_and_missing() {
    let (dir, v) = files();
    let ends = [
        "--to-block",
        "29999936",
        "--endpoint",
        "https://a",
        "--endpoint",
        "https://b",
    ];
    // The audit is GAPS: the copy hides an anchored entry.
    let bin = good_zikaron(&v);
    fs::write(bin.join("audit.json"), audit("GAPS", ROOT, 3)).unwrap();
    fs::write(bin.join("audit.exit"), "3").unwrap();
    let o = verify(&bin, &dir, &ends);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("not COMPLETE (GAPS)"), "{}", text(&o));
    // GAPS even with exit 0 is refused: the label counts, as in record.rs.
    fs::remove_file(bin.join("audit.exit")).unwrap();
    let o = verify(&bin, &dir, &ends);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    // COMPLETE, but for another root (or no entry of it).
    let bin = good_zikaron(&v);
    fs::write(bin.join("audit.json"), audit("COMPLETE", KEY2, 3)).unwrap();
    let o = verify(&bin, &dir, &ends);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("no entry of root"), "{}", text(&o));
    // The scan: not ok, one source, or a failing exit.
    for (scan, code) in [
        (r#"{"ok":false,"reason":"E_UNREACHABLE"}"#, "0"),
        (r#"{"ok":true,"singleSource":true}"#, "0"),
        (SCAN_OK, "4"),
    ] {
        let bin = good_zikaron(&v);
        fs::write(bin.join("scan.json"), scan).unwrap();
        fs::write(bin.join("scan.exit"), code).unwrap();
        let o = verify(&bin, &dir, &ends);
        assert_eq!(o.status.code(), Some(1), "{scan} {}", text(&o));
        assert!(
            text(&o).contains("the chain could not be read"),
            "{}",
            text(&o)
        );
        assert_eq!(calls(&bin).lines().count(), 1);
    }
    // A withdrawn file.
    let bin = good_zikaron(&v);
    let deleted = [(v[2].0.as_str(), r#""deleted":"0xdead""#)];
    fs::write(bin.join("kit-verify.json"), records(&v, &deleted)).unwrap();
    let o = verify(&bin, &dir, &ends);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("withdrawn by 0xdead"), "{}", text(&o));
    // A file not recorded.
    let bin = good_zikaron(&v);
    fs::write(bin.join("kit-verify.json"), records(&v[..2], &[])).unwrap();
    let o = verify(&bin, &dir, &ends);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains(&format!("not recorded  {}", v[2].1)));
    // A record the audit does not list as anchored.
    let bin = good_zikaron(&v);
    fs::write(bin.join("audit.json"), audit("COMPLETE", ROOT, 2)).unwrap();
    let o = verify(&bin, &dir, &ends);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(
        text(&o).contains(&format!("not anchored  {}", v[2].1)),
        "{}",
        text(&o)
    );
    // It names the last block read: an anchor of the last minutes is not
    // counted yet.
    assert!(
        text(&o).contains("read up to block 29999936; an anchor is read only once 64 blocks"),
        "{}",
        text(&o)
    );
    // An audit whose `anchored` is not a list of rows is refused, never
    // read as "none anchored".
    for shape in ["4", r#"["0xe0"]"#, r#"[{"anchors":[]}]"#] {
        let bin = good_zikaron(&v);
        fs::write(
            bin.join("audit.json"),
            format!(r#"{{"anchored":{shape},"entries":4,"label":"COMPLETE","root":"{ROOT}"}}"#),
        )
        .unwrap();
        let o = verify(&bin, &dir, &ends);
        assert_eq!(o.status.code(), Some(1), "{}", text(&o));
        assert!(
            text(&o).contains("not COMPLETE (no list of anchored entries)"),
            "{}",
            text(&o)
        );
        assert_eq!(calls(&bin).lines().count(), 2);
    }
    // One endpoint only; a bad root.
    let bin = fake_zikaron();
    assert_eq!(verify(&bin, &dir, &ends[..4]).status.code(), Some(2));
    let o = run(
        "verify-record.sh",
        Some(&bin),
        &[
            "--kit",
            "k",
            "--root",
            "0x12",
            "--dir",
            dir.to_str().unwrap(),
            "--fixture",
            "f",
        ],
    );
    assert_eq!(o.status.code(), Some(2));
    assert!(calls(&bin).is_empty());
}

#[test]
fn verify_stops_when_a_node_gives_no_head_and_names_no_url() {
    let (dir, v) = files();
    let bin = good_zikaron(&v);
    let a = node(Some(30_000_000), 1);
    let b = node(None, 1);
    let o = verify(&bin, &dir, &["--endpoint", &a, "--endpoint", &b]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(
        out.contains("endpoint 2 of 2 did not give its latest block"),
        "{out}"
    );
    assert!(!out.contains("key-in-path"), "{out}");
    assert!(calls(&bin).is_empty());
    // A head before the registry's start block.
    let bin = good_zikaron(&v);
    let a = node(Some(1000), 1);
    let b = node(Some(1000), 1);
    let o = verify(&bin, &dir, &["--endpoint", &a, "--endpoint", &b]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("before the registry's start block"));
    assert!(calls(&bin).is_empty());
}

#[test]
fn verify_through_the_desktop() {
    let (dir, v) = files();
    let bin = good_zikaron(&v);
    fs::write(
        bin.join("scan.json"),
        format!(r#"{{"ok":true,"singleSource":false,"fragment":{{"basis":{INSTALLER_BASIS}}}}}"#),
    )
    .unwrap();
    // The desktop does not find the second file.
    fs::write(
        bin.join(format!("kit-verify-{}.json", v[0].0)),
        r#"{"fileFound":true}"#,
    )
    .unwrap();
    fs::write(
        bin.join(format!("kit-verify-{}.json", v[1].0)),
        r#"{"fileFound":false}"#,
    )
    .unwrap();
    fs::write(
        bin.join(format!("kit-verify-{}.json", v[2].0)),
        r#"{"fileFound":true}"#,
    )
    .unwrap();
    let o = verify(&bin, &dir, &["--fixture", "f", "--home", "/h"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(
        text(&o).contains("not found by the desktop (false)"),
        "{}",
        text(&o)
    );
    assert_eq!(
        calls(&bin)
            .matches("kit-verify --home /h --kit /k/sulam-releases.zkit --file")
            .count(),
        3
    );
}

// --- rebuild.sh

fn rebuild(draft: &Path, built: &Path) -> Output {
    run(
        "rebuild.sh",
        None,
        &[
            "v0.1.0",
            "--draft-dir",
            draft.to_str().unwrap(),
            "--built",
            built.to_str().unwrap(),
        ],
    )
}

fn copy(from: &Path) -> PathBuf {
    let to = scratch("copy");
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), to.join(e.file_name())).unwrap();
    }
    to
}

#[test]
fn rebuild_same() {
    let (a, _) = files();
    let b = copy(&a);
    // The draft may carry the ledger kit; it is not built.
    fs::write(a.join("sulam-releases.zkit"), "kit").unwrap();
    let o = rebuild(&a, &b);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("Every file of v0.1.0 is the same"));
}

#[test]
fn rebuild_differs() {
    let (a, v) = files();
    // One byte.
    let b = copy(&a);
    fs::write(b.join(&v[1].0), "contror").unwrap();
    let o = rebuild(&a, &b);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains(&format!("DIFFERS  {}", v[1].0)));
    // A file missing on either side.
    let b = copy(&a);
    fs::remove_file(b.join(&v[0].0)).unwrap();
    let o = rebuild(&a, &b);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("MISSING in the rebuild"));
    let o = rebuild(&b, &a);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("MISSING in the draft"));
    // Not a version tag.
    let o = run("rebuild.sh", None, &["0.1.0"]);
    assert_eq!(o.status.code(), Some(2));
}

// --- build.sh: what it refuses before building anything.

/// A git repository holding a copy of build.sh, committed.
fn repo_with_build_sh() -> PathBuf {
    let d = scratch("repo");
    fs::create_dir_all(d.join("release")).unwrap();
    fs::copy(release_dir().join("build.sh"), d.join("release/build.sh")).unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[workspace.package]\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(&d)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "t"]);
    d
}

fn build(repo: &Path, env: &[(&str, &str)], args: &[&str]) -> Output {
    let mut c = Command::new("bash");
    c.arg(repo.join("release/build.sh"))
        .args(args)
        .current_dir(repo);
    for v in [
        "RUSTC_WRAPPER",
        "RUSTFLAGS",
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_RUSTC_WRAPPER",
    ] {
        c.env_remove(v);
    }
    c.env("IN_NIX_SHELL", "impure");
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

#[test]
fn build_refuses_a_rustc_wrapper() {
    let r = repo_with_build_sh();
    let out = scratch("out");
    for v in [
        "RUSTC_WRAPPER",
        "CARGO_BUILD_RUSTC_WRAPPER",
        "RUSTFLAGS",
        "CARGO_TARGET_DIR",
    ] {
        let o = build(&r, &[(v, "sccache")], &["0.1.0", out.to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(1), "{v}: {}", text(&o));
        assert!(text(&o).contains(&format!("{v} is set")), "{}", text(&o));
    }
}

#[test]
fn build_refuses_outside_nix_develop() {
    let r = repo_with_build_sh();
    let out = scratch("out");
    let mut c = Command::new("bash");
    c.arg(r.join("release/build.sh"))
        .args(["0.1.0", out.to_str().unwrap()])
        .env_remove("IN_NIX_SHELL")
        .env_remove("RUSTC_WRAPPER");
    let o = c.output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("nix develop"), "{}", text(&o));
}

#[test]
fn build_refuses_a_dirty_tree() {
    let r = repo_with_build_sh();
    let out = scratch("out");
    fs::write(r.join("stray.txt"), "x").unwrap();
    let o = build(&r, &[], &["0.1.0", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(
        text(&o).contains("changes or untracked files"),
        "{}",
        text(&o)
    );
}

#[test]
fn build_refuses_another_version_and_a_full_out_dir() {
    let r = repo_with_build_sh();
    let out = scratch("out");
    let o = build(&r, &[], &["0.2.0", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("is 0.1.0, not 0.2.0"), "{}", text(&o));
    fs::write(out.join("old"), "x").unwrap();
    let o = build(&r, &[], &["0.1.0", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("is not empty"), "{}", text(&o));
    let o = build(&r, &[], &["v0.1.0", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    let o = build(
        &r,
        &[],
        &["0.1.0", out.to_str().unwrap(), "--unavailable", "x86_64=no"],
    );
    assert_eq!(o.status.code(), Some(2));
    // Nothing was built: no target folder.
    assert!(!r.join("target").exists());
}

// --- contracts/split/deploy-factory.sh: reads the chain, prints the command.

/// A fake `cast` in a new folder: every call is appended to `calls`.
/// `chain-id` prints `<dir>/chain-id` (fails without it), `code <addr>`
/// prints `<dir>/code-<addr in lower case>` or `0x`, `estimate` prints a
/// number, `send` fails; the rest (`keccak`, `create2`, which read no
/// chain) go to the real `cast` of `nix develop`.
fn fake_cast() -> PathBuf {
    let real = Command::new("bash")
        .args(["-c", "command -v cast"])
        .output()
        .unwrap();
    assert!(
        real.status.success(),
        "cast is not on PATH: run the tests in `nix develop`"
    );
    let real = String::from_utf8(real.stdout).unwrap();
    let d = scratch("cast");
    write_exec(
        &d.join("cast"),
        &format!(
            r#"#!/usr/bin/env bash
here=$(dirname "$0")
echo "$*" >>"$here/calls"
case $1 in
  chain-id) cat "$here/chain-id" ;;
  code)
    f="$here/code-$(printf '%s' "${{@: -1}}" | tr '[:upper:]' '[:lower:]')"
    if [ -f "$f" ]; then cat "$f"; else echo 0x; fi ;;
  estimate) echo 1308000 ;;
  send) exit 99 ;;
  *) exec {} "$@" ;;
esac
"#,
            real.trim()
        ),
    );
    fs::write(d.join("chain-id"), "11155111\n").unwrap();
    fs::write(
        d.join("code-0x4e59b44847b379578588920ca78fbf26c0b4956c"),
        "0x7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffe03601600081602082378035828234f58015156039578182fd5b8082525050506014600cf3\n",
    )
    .unwrap();
    d
}

const FACTORY: &str = "0x779d8e7A67897cF81494f46B3BCaf34683274088";
/// An endpoint with an access key, which the script must never print.
const RPC: &str = "https://rpc.example/v2/key-not-to-print";

fn factory_asset(name: &str) -> String {
    fs::read_to_string(release_dir().join("../server/installer/assets").join(name))
        .unwrap()
        .trim()
        .to_string()
}

fn deploy_factory(bin: &Path, args: &[&str]) -> Output {
    run("../contracts/split/deploy-factory.sh", Some(bin), args)
}

#[test]
fn deploy_factory_prints_the_command_and_sends_nothing() {
    let bin = fake_cast();
    let o = deploy_factory(&bin, &[RPC]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert_eq!(
        format!("{FACTORY}\n"),
        fs::read_to_string(
            release_dir().join("../server/installer/assets/sulam-split-factory.address")
        )
        .unwrap()
    );
    assert!(t.contains(&format!("factory:       {FACTORY}")), "{t}");
    assert!(t.contains("chain id:      11155111"), "{t}");
    assert!(t.contains("Estimated gas: 1308000."), "{t}");
    // Salt 0, then the checked-in creation code, to the deployer, with
    // --interactive and the URL from $RPC_URL.
    let init = factory_asset("sulam-split-factory.initcode.hex");
    let want = format!(
        "  cast send --interactive --rpc-url \"$RPC_URL\" 0x4e59b44847b379578588920cA78FbF26c0B4956C 0x{}{}\n",
        "0".repeat(64),
        init.strip_prefix("0x").unwrap()
    );
    assert!(t.contains(&want), "{t}");
    assert!(t.contains("This script sent nothing."), "{t}");
    assert!(!t.contains("key-not-to-print"), "{t}");
    let c = calls(&bin);
    assert!(!c.lines().any(|l| l.starts_with("send")), "{c}");
    assert!(
        c.contains(&format!("code --rpc-url {RPC} {FACTORY}")),
        "{c}"
    );
}

#[test]
fn deploy_factory_when_already_there() {
    let bin = fake_cast();
    let runtime = factory_asset("sulam-split-factory.runtime.hex");
    let at = bin.join(format!("code-{}", FACTORY.to_ascii_lowercase()));
    fs::write(&at, format!("{runtime}\n")).unwrap();
    let o = deploy_factory(&bin, &[RPC]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(t.contains("already deployed"), "{t}");
    assert!(!t.contains("cast send"), "{t}");

    // Other code at the address: refused.
    fs::write(&at, format!("{runtime}00\n")).unwrap();
    let o = deploy_factory(&bin, &[RPC]);
    let t = text(&o);
    assert_eq!(o.status.code(), Some(1), "{t}");
    assert!(t.contains("holds other code"), "{t}");
    assert!(!t.contains("cast send"), "{t}");
}

#[test]
fn deploy_factory_refusals() {
    // No deterministic deployer on the chain.
    let bin = fake_cast();
    fs::remove_file(bin.join("code-0x4e59b44847b379578588920ca78fbf26c0b4956c")).unwrap();
    let o = deploy_factory(&bin, &[RPC]);
    let t = text(&o);
    assert_eq!(o.status.code(), Some(1), "{t}");
    assert!(t.contains("has no code"), "{t}");
    assert!(!t.contains("cast send"), "{t}");

    // The endpoint does not answer: the message names no URL.
    let bin = fake_cast();
    fs::remove_file(bin.join("chain-id")).unwrap();
    let o = deploy_factory(&bin, &[RPC]);
    let t = text(&o);
    assert_eq!(o.status.code(), Some(1), "{t}");
    assert!(t.contains("did not answer"), "{t}");
    assert!(!t.contains("key-not-to-print"), "{t}");

    // Usage.
    for args in [&[][..], &[RPC, "more"][..], &[""][..]] {
        let o = deploy_factory(&bin, args);
        assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    }
}
