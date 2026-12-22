//! `sulam preflight | head -3`: when stdout's reader has gone, the
//! installer ends with status 141 and says nothing, instead of a panic
//! ("failed printing to stdout: Broken pipe").

use std::io::Read as _;
use std::process::{Command, Stdio};

/// The `sulam` binary Cargo built for this test. Cargo names it in
/// `CARGO_BIN_EXE_sulam`, when it compiles the test and when it runs it.
/// The variable can be lost on the way: rustc runs through
/// .cargo/remap-paths.sh, a `/bin/sh` script, and dash (Ubuntu's `/bin/sh`)
/// drops names that hold a `-`. This name has none, but the test finds its
/// binary as sulam-node's and sulam-control's do: also where
/// Cargo puts it: next to this test's `deps` folder. With none, the test
/// fails; it never passes without running the binary.
fn bin() -> std::path::PathBuf {
    if let Some(p) = option_env!("CARGO_BIN_EXE_sulam") {
        return p.into();
    }
    if let Some(p) = std::env::var_os("CARGO_BIN_EXE_sulam") {
        return p.into();
    }
    let exe = std::env::current_exe().expect("this test's own path");
    let near = exe
        .parent()
        .and_then(std::path::Path::parent)
        .map(|dir| dir.join("sulam"));
    match near {
        Some(p) if p.is_file() => p,
        _ => panic!(
            "no sulam binary: CARGO_BIN_EXE_sulam is not set and {near:?} is not a file (next to {})",
            exe.display()
        ),
    }
}

/// Runs `sulam args` with stdout a pipe whose reader is closed before the
/// program starts; answers its status and stderr.
fn into_closed_pipe(args: &[&str]) -> (Option<i32>, String) {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut child = Command::new(bin())
        .args(args)
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    (child.wait().unwrap().code(), err)
}

#[test]
fn help_into_a_closed_pipe_ends_quietly() {
    assert_eq!(into_closed_pipe(&["--help"]), (Some(141), String::new()));
}

/// Preflight only reads the system (src/preflight/mod.rs), so it runs here
/// as is. Its report comes before anything it writes to stderr.
#[test]
fn preflight_into_a_closed_pipe_ends_quietly() {
    assert_eq!(
        into_closed_pipe(&["preflight", "--role", "node"]),
        (Some(141), String::new())
    );
}
