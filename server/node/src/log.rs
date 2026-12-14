//! Sulam's own log lines, to stderr (the journal under systemd).
//!
//! G6: Sulam's own logs never print a buyer's IP, a credential secret or a
//! token. Nothing here is given one; as a further guard every line goes
//! through the same filter as Xray's and Hysteria's output
//! ([`crate::filter`]), and a line that holds an address is replaced.

use std::io::Write as _;

use crate::filter;

pub fn emit(level: &str, args: std::fmt::Arguments<'_>) {
    let line = format!("{level}: {args}");
    let line = if filter::holds_address(&line) {
        format!("{level}: (a log line was withheld: it held an address)")
    } else {
        line
    };
    write(&line);
}

/// Writes a line that came out of a child process and passed the filter.
pub fn child_line(name: &str, line: &str) {
    write(&format!("{name}: {line}"));
}

fn write(line: &str) {
    #[cfg(test)]
    capture::push(line);
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

#[macro_export]
macro_rules! info {
    ($($t:tt)*) => { $crate::log::emit("info", format_args!($($t)*)) };
}

#[macro_export]
macro_rules! warn {
    ($($t:tt)*) => { $crate::log::emit("warning", format_args!($($t)*)) };
}

#[macro_export]
macro_rules! error {
    ($($t:tt)*) => { $crate::log::emit("error", format_args!($($t)*)) };
}

/// Tests read back every line sulam-node wrote (the G6 test greps them).
#[cfg(test)]
pub mod capture {
    use std::sync::Mutex;

    static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    pub fn push(line: &str) {
        LINES.lock().unwrap().push(line.to_owned());
    }

    pub fn all() -> Vec<String> {
        LINES.lock().unwrap().clone()
    }
}
