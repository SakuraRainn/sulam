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

/// A fake `zikaron` in a new folder: each call is appended to `calls`, and
/// it prints `<dir>/<verb>.json` (or `<dir>/<verb>-<file name>.json` for a
/// call with `--file`) and exits with `<dir>/<verb>.exit`, else 0.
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

const ROOT: &str = "0x00000000000000000000000000000000000000aa";

/// kit-verify's answer: a record per file, anchored, with `extra` fields.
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
    format!(r#"{{"entries":4,"records":[{}]}}"#, rs.join(","))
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

#[test]
fn verify_complete() {
    let (dir, v) = files();
    let bin = fake_zikaron();
    fs::write(bin.join("scan.json"), r#"{"fragment":{}}"#).unwrap();
    fs::write(bin.join("audit.json"), r#"{"label":"COMPLETE"}"#).unwrap();
    fs::write(bin.join("kit-verify.json"), records(&v, &[])).unwrap();
    let o = verify(
        &bin,
        &dir,
        &[
            "--endpoint",
            "https://a.example",
            "--endpoint",
            "https://b.example",
        ],
    );
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    assert!(out.contains("COMPLETE: every file"), "{out}");
    let c = calls(&bin);
    let lines: Vec<&str> = c.lines().collect();
    assert_eq!(lines.len(), 3, "{c}");
    assert!(lines[0].starts_with("scan --ledger /k/sulam-releases.zkit --endpoint 1=https://a.example --endpoint 1=https://b.example"), "{c}");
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
fn verify_sepolia_and_fixtures() {
    let (dir, v) = files();
    let bin = fake_zikaron();
    fs::write(bin.join("kit-verify.json"), records(&v, &[])).unwrap();
    let o = verify(
        &bin,
        &dir,
        &[
            "--network",
            "sepolia",
            "--endpoint",
            "https://a",
            "--endpoint",
            "https://b",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert!(calls(&bin).contains("--endpoint 11155111=https://a"));
    let bin = fake_zikaron();
    fs::write(bin.join("kit-verify.json"), records(&v, &[])).unwrap();
    let o = verify(&bin, &dir, &["--fixture", "/f/rec.json"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(calls(&bin).starts_with("scan --ledger /k/sulam-releases.zkit --fixture /f/rec.json"));
}

#[test]
fn verify_refuses_gaps_withdrawn_and_missing() {
    let (dir, v) = files();
    let ends = ["--endpoint", "https://a", "--endpoint", "https://b"];
    // The audit is not COMPLETE (GAPS: the copy hides an anchored entry).
    let bin = fake_zikaron();
    fs::write(bin.join("audit.json"), r#"{"label":"GAPS"}"#).unwrap();
    fs::write(bin.join("audit.exit"), "3").unwrap();
    fs::write(bin.join("kit-verify.json"), records(&v, &[])).unwrap();
    let o = verify(&bin, &dir, &ends);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("not COMPLETE"));
    // A withdrawn file.
    let bin = fake_zikaron();
    let deleted = [(v[2].0.as_str(), r#""deleted":"0xdead""#)];
    fs::write(bin.join("kit-verify.json"), records(&v, &deleted)).unwrap();
    let o = verify(&bin, &dir, &ends);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("withdrawn by 0xdead"), "{}", text(&o));
    // A file not recorded.
    let bin = fake_zikaron();
    fs::write(bin.join("kit-verify.json"), records(&v[..2], &[])).unwrap();
    let o = verify(&bin, &dir, &ends);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains(&format!("not recorded  {}", v[2].1)));
    // One endpoint only; a bad root.
    let bin = fake_zikaron();
    assert_eq!(verify(&bin, &dir, &ends[..2]).status.code(), Some(2));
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
fn verify_through_the_desktop() {
    let (dir, v) = files();
    let bin = fake_zikaron();
    fs::write(bin.join("kit-verify.json"), records(&v, &[])).unwrap();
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
