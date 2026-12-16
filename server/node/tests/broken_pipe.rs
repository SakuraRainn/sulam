//! `sulam-node version | head -1` after the reader has gone: status 141
//! and nothing on stderr, instead of a panic ("failed printing to stdout:
//! Broken pipe").

use std::process::{Command, Stdio};

#[test]
fn version_into_a_closed_pipe_ends_quietly() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = Command::new(env!("CARGO_BIN_EXE_sulam-node"))
        .arg("version")
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).as_ref()
        ),
        (Some(141), "")
    );
}
