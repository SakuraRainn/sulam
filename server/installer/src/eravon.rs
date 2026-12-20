//! The `eravon` command line, as the installer runs it for steps 4–9 and
//! the self-check of step 10 (docs/design/eravon.md, "Running the command
//! line"). Sulam never reimplements Eravon's checks or contract calls
//! (AGENTS.md): it runs `eravon` and reads its JSON answer.
//!
//! Facts relied on (../eravon/CLI-SCHEMA.md):
//! - stdout is one JSON value; exit 0 affirmed, 1 denied, 2 misuse (stdout
//!   empty, first stderr line `<REASON> <subject>`), 3 partial, 4
//!   unanswered (§1 rules 1–2, §2, §3).
//! - Every seller verb must be given `--data` and `--now` (§6).
//! - Secrets only by file: `--passcode-file`, `--phrase-file`, readable by
//!   their owner only (§1 rule 8; the check is `mode & 0o077 == 0`,
//!   ../eravon/crates/eravon-os/src/unix.rs `is_owner_only`).
//! - Without `--send true` a sending verb only builds the transaction (§8).
//!
//! It runs as the seller-key helper's user (`sulam-eravon`), with `HOME`
//! and `--data` the same as the helper's (server/control/src/helper.rs; its
//! unit sets `HOME=/var/lib/sulam/eravon`), so the vault, the data root's
//! writer mark and the machine mark under `HOME` are the ones the helper
//! uses afterwards (CLI-SCHEMA.md §4 `E_STORE_OTHER_MACHINE`,
//! `E_STORE_MACHINE`).
//! The environment is cleared but for `PATH`, `HOME` and `LC_ALL=C`, so no
//! secret can reach it that way.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// How `eravon` answered when it did not affirm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// It could not be started, or ran past its time.
    Spawn(String),
    /// Exit 2: the installer called it wrongly. The first stderr line.
    Misuse(String),
    /// Exit 1, 3 or 4 with `ok: false`.
    Refused {
        exit: i32,
        reason: String,
        down: Option<String>,
        detail: String,
    },
    /// The answer did not read as CLI-SCHEMA.md says.
    BadAnswer(String),
}

impl Fail {
    /// The refusal's own name: `downToken` when there is one, else `reason`.
    pub fn name(&self) -> &str {
        match self {
            Fail::Refused { down: Some(d), .. } => d,
            Fail::Refused { reason, .. } => reason,
            _ => "",
        }
    }

    /// Exit 4: Eravon could not answer (a node, a lock); try again later.
    pub fn unanswered(&self) -> bool {
        matches!(self, Fail::Refused { exit: 4, .. } | Fail::Spawn(_))
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Spawn(e) => write!(f, "eravon did not run: {e}"),
            Fail::Misuse(l) => write!(f, "eravon refused the call as misuse: {l}"),
            Fail::Refused {
                exit,
                reason,
                down,
                detail,
            } => {
                write!(f, "eravon said {reason}")?;
                if let Some(d) = down {
                    write!(f, "/{d}")?;
                }
                write!(f, " (exit {exit})")?;
                if !detail.is_empty() {
                    write!(f, ": {detail}")?;
                }
                Ok(())
            }
            Fail::BadAnswer(e) => write!(f, "eravon's answer did not read: {e}"),
        }
    }
}

/// The seller seat on this server.
#[derive(Debug, Clone)]
pub struct Seat {
    /// `/opt/sulam/bin/eravon`.
    pub bin: PathBuf,
    /// The data root (`--data`): `eravon.data` in the control config.
    pub data: PathBuf,
    /// `HOME` for eravon: the helper's state directory.
    pub home: PathBuf,
    /// The helper user's uid and gid; `None` runs as the installer.
    pub user: Option<(u32, u32)>,
    /// Seconds one run may take.
    pub timeout: Duration,
}

impl Seat {
    /// The same seat on another data root: for a verb that must not touch
    /// the seller's data (`buyer-open` in step 9).
    pub fn with_data(&self, data: PathBuf) -> Seat {
        Seat {
            data,
            ..self.clone()
        }
    }

    /// Runs `eravon <verb> --data … --now … [--passcode-file …] <args>`.
    pub fn call(
        &self,
        verb: &str,
        args: &[(&str, &str)],
        passcode: Option<&Path>,
    ) -> Result<Value, Fail> {
        self.call_at(verb, args, passcode, now())
    }

    /// [`Seat::call`] with `--now` given: for a caller that judges the
    /// answer against the same time Eravon did.
    pub fn call_at(
        &self,
        verb: &str,
        args: &[(&str, &str)],
        passcode: Option<&Path>,
        now: u64,
    ) -> Result<Value, Fail> {
        let mut all: Vec<String> = vec![
            verb.into(),
            "--data".into(),
            self.data.display().to_string(),
            "--now".into(),
            now.to_string(),
        ];
        if let Some(p) = passcode {
            all.push("--passcode-file".into());
            all.push(p.display().to_string());
        }
        for (k, v) in args {
            debug_assert!(
                !matches!(*k, "--passcode" | "--phrase" | "--key" | "--new-passcode"),
                "a secret goes by file, never on the command line"
            );
            all.push((*k).into());
            all.push((*v).into());
        }
        let (code, stdout, stderr) = self.exec(&all)?;
        answer(verb, code, &stdout, &stderr)
    }

    fn exec(&self, args: &[String]) -> Result<(i32, Vec<u8>, String), Fail> {
        let mut cmd = Command::new(&self.bin);
        cmd.args(args)
            .current_dir(&self.home)
            .env_clear()
            .env("HOME", &self.home)
            .env("LC_ALL", "C")
            .env(
                "PATH",
                std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some((uid, gid)) = self.user {
            cmd.uid(uid).gid(gid);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| Fail::Spawn(format!("{}: {e}", self.bin.display())))?;
        let mut out = child.stdout.take().expect("piped");
        let mut err = child.stderr.take().expect("piped");
        let o = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = out.read_to_end(&mut b);
            b
        });
        let e = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = err.read_to_end(&mut b);
            b
        });
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Fail::Spawn(format!(
                        "ran past {} seconds and was stopped",
                        self.timeout.as_secs()
                    )));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(Fail::Spawn(e.to_string())),
            }
        };
        let stdout = o.join().unwrap_or_default();
        let stderr = String::from_utf8_lossy(&e.join().unwrap_or_default()).into_owned();
        Ok((status.code().unwrap_or(-1), stdout, stderr))
    }
}

/// The current time in Unix seconds, as `--now` takes it.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn answer(verb: &str, code: i32, stdout: &[u8], stderr: &str) -> Result<Value, Fail> {
    if code == 2 {
        return Err(Fail::Misuse(
            stderr.lines().next().unwrap_or("").to_string(),
        ));
    }
    let v: Value = serde_json::from_slice(stdout)
        .map_err(|_| Fail::BadAnswer(format!("{verb}: stdout is not JSON (exit {code})")))?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
    match (code, v.get("ok").and_then(Value::as_bool)) {
        (0, Some(true)) => Ok(v),
        (1 | 3 | 4, Some(false)) => Err(Fail::Refused {
            exit: code,
            reason: s("reason").unwrap_or_default(),
            down: s("downToken"),
            detail: s("detail").unwrap_or_default(),
        }),
        _ => Err(Fail::BadAnswer(format!(
            "{verb}: exit {code} with ok not matching"
        ))),
    }
}

/// A string member of an answer.
pub fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `fake-eravon`, the stand-in the installer's tests run (checked in, never
/// written by a test: see the ETXTBSY note in commit 7cdeee6).
#[cfg(test)]
pub fn fake_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fake-eravon")
}

#[cfg(test)]
pub mod testing {
    //! A seat on the fake `eravon`, with canned answers.
    use super::*;
    use std::fs;

    pub struct Fake {
        pub seat: Seat,
        pub dir: PathBuf,
    }

    impl Fake {
        /// The seat on `<root>/var/lib/sulam/eravon/eravon`; the fake
        /// keeps its answers and logs in `$HOME/eravon/fake`, whatever
        /// `--data` a call is given.
        pub fn new(root: &Path) -> Fake {
            let data = root.join("var/lib/sulam/eravon/eravon");
            let dir = root.join("var/lib/sulam/eravon/eravon/fake");
            fs::create_dir_all(&dir).unwrap();
            Fake {
                seat: Seat {
                    bin: fake_bin(),
                    data,
                    home: root.join("var/lib/sulam/eravon"),
                    user: None,
                    timeout: Duration::from_secs(20),
                },
                dir,
            }
        }

        /// The answer to `name` (`<verb>`, `<verb>.<n>` for the n-th call,
        /// `<verb>@send` with `--send true`), exiting with `exit`.
        pub fn answer(&self, name: &str, json: &str, exit: i32) {
            fs::write(self.dir.join(format!("{name}.json")), json).unwrap();
            if exit != 0 {
                fs::write(self.dir.join(format!("{name}.exit")), exit.to_string()).unwrap();
            }
        }

        /// For every call so far: the verb, its `--data`, that folder's
        /// permission bits and how many entries it held.
        pub fn data_roots(&self) -> Vec<(String, String, String, usize)> {
            fs::read_to_string(self.dir.join("data.log"))
                .unwrap_or_default()
                .lines()
                .map(|l| {
                    let f: Vec<&str> = l.split(' ').collect();
                    (
                        f[0].into(),
                        f[1].into(),
                        f[2].into(),
                        f[3].parse().unwrap_or(usize::MAX),
                    )
                })
                .collect()
        }

        /// The `--draft-file` of every call so far, one each.
        pub fn drafts(&self) -> Vec<Value> {
            fs::read_to_string(self.dir.join("drafts.log"))
                .unwrap_or_default()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        }

        /// Every call so far, one line each, secrets' files shown as `<file>`.
        pub fn calls(&self) -> Vec<String> {
            fs::read_to_string(self.dir.join("calls.log"))
                .unwrap_or_default()
                .lines()
                .map(String::from)
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::Fake;
    use super::*;
    use crate::fsutil::TestDir;

    #[test]
    fn affirmed_denied_and_misuse() {
        let t = TestDir::new("eravon-answers");
        let f = Fake::new(&t.0);
        f.answer("seller-vault-list", r#"{"count":0,"ok":true}"#, 0);
        let v = f.seat.call("seller-vault-list", &[], None).unwrap();
        assert_eq!(v["count"], 0);

        f.answer(
            "seller-vault-accounts",
            r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_VAULT_PASSCODE","detail":"wrong"}"#,
            1,
        );
        let e = f.seat.call("seller-vault-accounts", &[], None).unwrap_err();
        assert_eq!(e.name(), "E_VAULT_PASSCODE");
        assert!(!e.unanswered());
        assert!(e.to_string().contains("E_V_DOWN/E_VAULT_PASSCODE (exit 1)"));

        // No answer file: the fake treats it as misuse.
        let e = f.seat.call("seller-nothing", &[], None).unwrap_err();
        assert!(matches!(e, Fail::Misuse(_)), "{e:?}");

        let calls = f.calls();
        assert!(
            calls[0].starts_with("seller-vault-list --data "),
            "{calls:?}"
        );
        assert!(calls[0].contains(" --now "), "{calls:?}");
    }

    #[test]
    fn the_nth_call_and_sending_have_their_own_answers() {
        let t = TestDir::new("eravon-seq");
        let f = Fake::new(&t.0);
        f.answer("seller-fund-setup", r#"{"ok":true,"n":"any"}"#, 0);
        f.answer("seller-fund-setup.1", r#"{"ok":true,"n":"first"}"#, 0);
        f.answer("seller-fund-setup@send", r#"{"ok":true,"n":"sent"}"#, 0);
        let c =
            |a: &[(&str, &str)]| f.seat.call("seller-fund-setup", a, None).unwrap()["n"].clone();
        assert_eq!(c(&[]), "first");
        assert_eq!(c(&[]), "any");
        assert_eq!(c(&[("--send", "true")]), "sent");
    }

    #[test]
    fn a_passcode_file_must_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let t = TestDir::new("eravon-pass");
        let f = Fake::new(&t.0);
        f.answer("seller-vault-list", r#"{"count":1,"ok":true}"#, 0);
        let p = t.0.join("pass");
        std::fs::write(&p, "Ab3dE7gH").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = f.seat.call("seller-vault-list", &[], Some(&p)).unwrap_err();
        assert!(
            matches!(e, Fail::Misuse(ref l) if l.starts_with("E_UNREADABLE")),
            "{e:?}"
        );
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        f.seat.call("seller-vault-list", &[], Some(&p)).unwrap();
        // The log names the file, never its content.
        assert!(!f.calls().join("\n").contains("Ab3dE7gH"));
    }

    #[test]
    fn runs_with_home_and_a_clean_environment() {
        let t = TestDir::new("eravon-env");
        let f = Fake::new(&t.0);
        f.answer("seller-self-check", r#"{"ok":true}"#, 0);
        f.seat.call("seller-self-check", &[], None).unwrap();
        let env = std::fs::read_to_string(f.dir.join("env.log")).unwrap();
        assert!(
            env.contains(&format!("HOME={}", f.seat.home.display())),
            "{env}"
        );
        assert!(env.contains("LC_ALL=C"), "{env}");
        assert!(!env.contains("CARGO"), "{env}");
    }
}
