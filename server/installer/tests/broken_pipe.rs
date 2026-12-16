//! `sulam preflight | head -3`: when stdout's reader has gone, the
//! installer ends with status 141 and says nothing, instead of a panic
//! ("failed printing to stdout: Broken pipe").

use std::io::Read as _;
use std::process::{Command, Stdio};

/// Runs `sulam args` with stdout a pipe whose reader is closed before the
/// program starts; answers its status and stderr.
fn into_closed_pipe(args: &[&str]) -> (Option<i32>, String) {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut child = Command::new(env!("CARGO_BIN_EXE_sulam"))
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
