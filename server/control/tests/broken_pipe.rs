//! `sulam-control queue | head -3`: when stdout's reader has gone, the
//! command ends with status 141 and says nothing, instead of a panic
//! ("failed printing to stdout: Broken pipe").

mod common;

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};

use common::*;
use serde_json::json;
use sulam_control::runas::{self, Action, Kind};

/// Whether admin commands run in this process here: not on a machine with
/// a `sulam` user (unless this is it), and not as root (which would start
/// the command again as `sulam`).
fn runs_here() -> bool {
    let sulam = runas::lookup(std::path::Path::new("/etc/passwd"));
    runas::decide(Kind::AsSulam, runas::euid(), sulam.as_ref()) == Action::RunHere
}

/// A config whose admin socket is a listener in this test, which answers
/// one request with a long `queue` answer.
fn setup(tag: &str) -> (std::path::PathBuf, std::thread::JoinHandle<()>) {
    let env = Env::new(tag, false);
    let sock = env.root.join("admin.sock");
    let mut cfg = env.cfg.clone();
    cfg.admin_socket = sock.clone();
    let path = env.root.join("control.json");
    std::fs::write(&path, serde_json::to_vec(&cfg).unwrap()).unwrap();
    let l = UnixListener::bind(&sock).unwrap();
    let t = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut req = String::new();
        BufReader::new(&s).read_line(&mut req).unwrap();
        assert!(req.contains("\"queue\""), "{req}");
        let orders: Vec<_> = (0..200)
            .map(|i| json!({"order": format!("0x{i:040x}"), "status": "waiting"}))
            .collect();
        let mut line = json!({"ok": true, "queue": orders}).to_string();
        line.push('\n');
        let _ = (&s).write_all(line.as_bytes());
    });
    (path, t)
}

fn queue(config: &std::path::Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_sulam-control"));
    c.arg("--config")
        .arg(config)
        .arg("queue")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

#[test]
fn queue_into_a_closed_pipe_ends_quietly() {
    if !runs_here() {
        eprintln!("skipped: admin commands would not run in this process here");
        return;
    }
    let (config, t) = setup("pipe");
    // The reader is gone before the command starts.
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut child = queue(&config).stdout(writer).spawn().unwrap();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let status = child.wait().unwrap();
    t.join().unwrap();
    assert_eq!(status.code(), Some(141), "stderr: {err}");
    assert_eq!(err, "");
}

#[test]
fn queue_into_an_open_pipe_prints_the_answer() {
    if !runs_here() {
        eprintln!("skipped: admin commands would not run in this process here");
        return;
    }
    let (config, t) = setup("pipe-open");
    let out = queue(&config).output().unwrap();
    t.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["queue"].as_array().unwrap().len(), 200);
}
