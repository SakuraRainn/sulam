//! Standard output for the command lines (`sulam`, `sulam-control`'s
//! commands, `sulam-node`'s subcommands), through [`outln!`](crate::outln)
//! and [`out!`](crate::out).
//!
//! `println!` panics when stdout is a pipe whose reader has gone
//! (`sulam-control queue | head -3`): Rust ignores SIGPIPE, so the write
//! fails with `EPIPE` and the program prints a panic. These macros stop the
//! program quietly instead, with status 141 (128 + SIGPIPE), the status a
//! shell reports for a C program that SIGPIPE ended. Not 0: the program
//! stopped before its end (an install may stop between two steps), and a
//! script with `set -o pipefail` should see that; without pipefail the
//! pipeline's status is the reader's, as with any other program.
//!
//! Any other write error is one line on stderr and status 1. stderr is not
//! touched otherwise.

use std::fmt;
use std::io::{self, Write};

/// The status when stdout's reader has gone: 128 + SIGPIPE (13).
pub const BROKEN_PIPE_STATUS: i32 = 141;

/// Writes `args` to stdout and flushes it; on an error, ends the program
/// (see the module documentation). Use [`out!`](crate::out).
pub fn print(args: fmt::Arguments<'_>) {
    let r = write(&mut io::stdout().lock(), args, false);
    finish(r);
}

/// As [`print`], with a newline. Use [`outln!`](crate::outln).
pub fn println(args: fmt::Arguments<'_>) {
    let r = write(&mut io::stdout().lock(), args, true);
    finish(r);
}

fn write(w: &mut impl Write, args: fmt::Arguments<'_>, newline: bool) -> io::Result<()> {
    w.write_fmt(args)?;
    if newline {
        w.write_all(b"\n")?;
    }
    w.flush()
}

fn finish(r: io::Result<()>) {
    let Err(e) = r else { return };
    let (status, line) = on_error(&e);
    if let Some(line) = line {
        let _ = writeln!(io::stderr(), "{}: {line}", program());
    }
    std::process::exit(status);
}

/// The exit status for a failed write to stdout, and the line for stderr
/// (none for a reader that has gone).
fn on_error(e: &io::Error) -> (i32, Option<String>) {
    if e.kind() == io::ErrorKind::BrokenPipe {
        (BROKEN_PIPE_STATUS, None)
    } else {
        (1, Some(format!("cannot write to standard output: {e}")))
    }
}

/// This program's file name, for the stderr line.
fn program() -> String {
    std::env::args_os()
        .next()
        .as_deref()
        .map(std::path::Path::new)
        .and_then(std::path::Path::file_name)
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "sulam".into())
}

/// `println!` for the command lines: ends the program quietly when stdout's
/// reader has gone ([`out`](crate::out) module).
///
/// In the calling crate's own unit tests (`cfg(test)` is that crate's) it
/// is `println!`, which the test harness captures.
#[macro_export]
macro_rules! outln {
    () => {
        $crate::outln!("")
    };
    ($($arg:tt)*) => {{
        #[cfg(test)]
        ::std::println!($($arg)*);
        #[cfg(not(test))]
        $crate::out::println(::std::format_args!($($arg)*));
    }};
}

/// `print!` for the command lines; flushes at once (prompts). `print!` in
/// the calling crate's unit tests, as [`outln!`](crate::outln).
#[macro_export]
macro_rules! out {
    ($($arg:tt)*) => {{
        #[cfg(test)]
        ::std::print!($($arg)*);
        #[cfg(not(test))]
        $crate::out::print(::std::format_args!($($arg)*));
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A writer whose every write fails with `kind`.
    struct Failing(io::ErrorKind);

    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn writes_the_line_and_its_newline() {
        let mut v = Vec::new();
        write(&mut v, format_args!("a {}", 1), true).unwrap();
        write(&mut v, format_args!("b"), false).unwrap();
        assert_eq!(v, b"a 1\nb");
    }

    #[test]
    fn a_gone_reader_is_status_141_and_nothing_on_stderr() {
        let e = write(
            &mut Failing(io::ErrorKind::BrokenPipe),
            format_args!("x"),
            true,
        )
        .unwrap_err();
        assert_eq!(on_error(&e), (141, None));
    }

    #[test]
    fn another_error_is_status_1_with_a_line() {
        let e = write(&mut Failing(io::ErrorKind::Other), format_args!("x"), true).unwrap_err();
        let (status, line) = on_error(&e);
        assert_eq!(status, 1);
        assert!(line.unwrap().starts_with("cannot write to standard output"));
    }
}
