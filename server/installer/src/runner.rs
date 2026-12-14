//! Running system commands (`useradd`, `nft`, `systemctl`) behind a trait, so
//! tests can check which commands a step runs without running them.

use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The exit code; `None` if the command was killed by a signal.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    #[cfg(test)]
    pub fn code(code: i32, stdout: &str) -> Output {
        Output {
            code: Some(code),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }
}

pub trait Runner {
    /// Runs `program` with `args` and waits for it. An error means it could
    /// not be started at all.
    fn run(&mut self, program: &str, args: &[&str]) -> Result<Output, String>;

    /// True if commands are only printed (see [`DryRun`]).
    fn is_dry(&self) -> bool {
        false
    }

    /// Runs a command that must succeed; the error names it and its stderr.
    fn run_ok(&mut self, program: &str, args: &[&str]) -> Result<Output, String> {
        let out = self.run(program, args)?;
        if out.success() {
            Ok(out)
        } else {
            Err(format!(
                "`{}` failed ({}): {}",
                command_line(program, args),
                out.code
                    .map_or("killed by a signal".to_string(), |c| format!("exit {c}")),
                out.stderr.trim()
            ))
        }
    }
}

pub fn command_line(program: &str, args: &[&str]) -> String {
    std::iter::once(program)
        .chain(args.iter().copied())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Runs commands on this server.
pub struct System;

impl Runner for System {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<Output, String> {
        let out = Command::new(program)
            .args(args)
            .output()
            .map_err(|e| format!("cannot run {program}: {e}"))?;
        Ok(Output {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

/// Prints each command instead of running it, and reports success with no
/// output. Used whenever the install root is not `/` (`SULAM_ROOT`).
pub struct DryRun;

impl Runner for DryRun {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<Output, String> {
        println!("  would run: {}", command_line(program, args));
        Ok(Output {
            code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        })
    }

    fn is_dry(&self) -> bool {
        true
    }
}

/// Records every command and answers from a script, for tests.
#[cfg(test)]
pub struct Script {
    pub calls: Vec<String>,
    answer: Box<dyn FnMut(&str) -> Output>,
}

#[cfg(test)]
impl Script {
    /// Every command succeeds with no output.
    pub fn ok() -> Script {
        Script::new(|_| Output::code(0, ""))
    }

    /// `answer` gets the whole command line.
    pub fn new(answer: impl FnMut(&str) -> Output + 'static) -> Script {
        Script {
            calls: Vec::new(),
            answer: Box::new(answer),
        }
    }
}

#[cfg(test)]
impl Runner for Script {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<Output, String> {
        let line = command_line(program, args);
        self.calls.push(line.clone());
        Ok((self.answer)(&line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_ok_names_the_failed_command() {
        let mut r = Script::new(|_| Output {
            code: Some(1),
            stdout: String::new(),
            stderr: "Error: syntax error\n".into(),
        });
        let e = r.run_ok("nft", &["-c", "-f", "x"]).unwrap_err();
        assert_eq!(e, "`nft -c -f x` failed (exit 1): Error: syntax error");
        assert_eq!(r.calls, ["nft -c -f x"]);
    }

    #[test]
    fn dry_run_runs_nothing() {
        let mut r = DryRun;
        assert!(r.is_dry());
        assert!(r.run_ok("useradd", &["--system", "sulam"]).is_ok());
    }
}
