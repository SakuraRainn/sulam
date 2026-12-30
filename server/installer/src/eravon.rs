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
//!
//! One Sulam writer per data root (docs/design/eravon.md, "One writer per
//! data root"; `sulam_core::writer_lock`): every run takes the data root's
//! writer lock, which the control server (or its seller-key helper) takes
//! around each of its own runs, and a sequence of runs that must not be
//! interleaved with the control server's holds it throughout
//! ([`Seat::hold`]). While the control server holds it, the installer
//! waits, at most [`WRITER_WAIT`], saying so once; then it stops with
//! [`Fail::Busy`] and nothing of the sequence run. The lock is never held
//! while the operator is asked something: a sequence takes it after the
//! answer.

use std::cell::RefCell;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sulam_core::refusal::{Members, UNKEPT};
use sulam_core::urls::host_only;
use sulam_core::writer_lock::{self, WriterLock};

use crate::secret::Phrase;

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
        /// The rest of the answer: what was done all the same (Eravon
        /// 0.1.7). Never the recovery words ([`Answered::phrase`]).
        members: Members,
    },
    /// The answer did not read as CLI-SCHEMA.md says.
    BadAnswer(String),
    /// The control server held the data root's writer lock for longer than
    /// the wait (seconds). Nothing was run.
    Busy(u64),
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

    /// It was sent and landed, but Eravon kept no record of it.
    pub fn unkept(&self) -> bool {
        self.name() == UNKEPT
    }

    /// Exit 4: Eravon could not answer (a node, a lock); try again later.
    /// So is a writer lock the control server held too long.
    pub fn unanswered(&self) -> bool {
        matches!(
            self,
            Fail::Refused { exit: 4, .. } | Fail::Spawn(_) | Fail::Busy(_)
        )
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
                members: _,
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
            Fail::Busy(secs) => write!(
                f,
                "the control server has used the Eravon data root for {secs} seconds \
                 (its writer lock); nothing was run. Run the command again"
            ),
        }
    }
}

/// An answer with the recovery words taken out of it.
pub struct Answered {
    pub answer: Result<Value, Fail>,
    /// `phrase`, from an affirmed answer or a refusal.
    pub phrase: Option<Phrase>,
}

impl Answered {
    fn only(answer: Result<Value, Fail>) -> Answered {
        Answered {
            answer,
            phrase: None,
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
    /// The data root's writer lock (`sulam_core::writer_lock::path_for`);
    /// `None` for a data root of its own that no other program uses.
    pub lock: Option<PathBuf>,
    /// How long to wait for it ([`WRITER_WAIT`]).
    pub lock_wait: Duration,
}

/// The longest the installer waits for the control server's current run:
/// one run's timeout as the installer writes it to control.json
/// (`eravon.timeout_secs`), and half a minute.
pub const WRITER_WAIT: Duration =
    Duration::from_secs(crate::system::units::ERAVON_TIMEOUT_SECS + 30);

thread_local! {
    /// The writer locks this thread holds: path, how many [`Hold`]s, lock.
    static HELD: RefCell<Vec<(PathBuf, usize, WriterLock)>> = const { RefCell::new(Vec::new()) };
}

/// Whether this thread holds a data root's writer lock: no prompt may wait
/// for typing then.
pub fn writer_held() -> bool {
    HELD.with(|h| !h.borrow().is_empty())
}

/// A held writer lock ([`Seat::hold`]). Holds nest; the lock is released
/// when the last one is dropped.
#[must_use = "the lock is released when this is dropped"]
pub struct Hold {
    path: Option<PathBuf>,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let Some(p) = self.path.take() else {
            return;
        };
        HELD.with(|h| {
            let mut h = h.borrow_mut();
            if let Some(i) = h.iter().position(|e| e.0 == p) {
                h[i].1 -= 1;
                if h[i].1 == 0 {
                    h.remove(i);
                }
            }
        });
    }
}

impl Seat {
    /// The same seat on another data root: for a verb that must not touch
    /// the seller's data (`buyer-open` in step 9).
    pub fn with_data(&self, data: PathBuf) -> Seat {
        Seat {
            data,
            lock: None,
            ..self.clone()
        }
    }

    /// Takes the data root's writer lock for a sequence of runs, waiting at
    /// most [`Seat::lock_wait`] while the control server holds it (saying
    /// so once). Taken again in the same thread, it nests. Owned by the
    /// seat's user, 0600, when the installer makes the file.
    pub fn hold(&self) -> Result<Hold, Fail> {
        let Some(path) = &self.lock else {
            return Ok(Hold { path: None });
        };
        let nested = HELD.with(|h| {
            let mut h = h.borrow_mut();
            h.iter_mut().find(|e| e.0 == *path).map(|e| e.1 += 1)
        });
        if nested.is_some() {
            return Ok(Hold {
                path: Some(path.clone()),
            });
        }
        let started = Instant::now();
        let mut said = false;
        let lock = loop {
            match writer_lock::try_take(path, self.user) {
                Ok(Some(l)) => break l,
                Ok(None) => {}
                Err(e) => {
                    return Err(Fail::Spawn(format!(
                        "the Eravon writer lock {}: {e}",
                        path.display()
                    )));
                }
            }
            if started.elapsed() >= self.lock_wait {
                return Err(Fail::Busy(self.lock_wait.as_secs()));
            }
            if !said {
                sulam_core::outln!(
                    "  Waiting for the control server's current Eravon step (at most {} s)…",
                    self.lock_wait.as_secs()
                );
                said = true;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        HELD.with(|h| h.borrow_mut().push((path.clone(), 1, lock)));
        Ok(Hold {
            path: Some(path.clone()),
        })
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
        self.answered(verb, args, passcode, now).answer
    }

    /// [`Seat::call`] for a verb that can answer recovery words. Every
    /// other call drops them.
    pub fn call_words(
        &self,
        verb: &str,
        args: &[(&str, &str)],
        passcode: Option<&Path>,
    ) -> Answered {
        self.answered(verb, args, passcode, now())
    }

    fn answered(
        &self,
        verb: &str,
        args: &[(&str, &str)],
        passcode: Option<&Path>,
        now: u64,
    ) -> Answered {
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
        let ran = self.hold().and_then(|held| {
            let out = self.exec(&all);
            drop(held);
            out
        });
        match ran {
            Ok((code, mut stdout, stderr)) => {
                let a = answer(verb, code, &stdout, &stderr);
                // It can hold recovery words.
                stdout.fill(0);
                std::hint::black_box(&stdout);
                a
            }
            Err(e) => Answered::only(Err(e)),
        }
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

fn answer(verb: &str, code: i32, stdout: &[u8], stderr: &str) -> Answered {
    if code == 2 {
        return Answered::only(Err(Fail::Misuse(host_only(
            stderr.lines().next().unwrap_or(""),
        ))));
    }
    let Ok(mut v) = serde_json::from_slice::<Value>(stdout) else {
        return Answered::only(Err(Fail::BadAnswer(format!(
            "{verb}: stdout is not JSON (exit {code})"
        ))));
    };
    // Out of the answer at once: nothing after this can print it.
    let phrase = match v.as_object_mut().and_then(|o| o.remove("phrase")) {
        Some(Value::String(p)) => Some(Phrase::new(p)),
        _ => None,
    };
    Answered {
        answer: read(verb, code, v),
        phrase,
    }
}

fn read(verb: &str, code: i32, v: Value) -> Result<Value, Fail> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
    match (code, v.get("ok").and_then(Value::as_bool)) {
        (0, Some(true)) => Ok(v),
        (1 | 3 | 4, Some(false)) => Err(Fail::Refused {
            exit: code,
            reason: s("reason").unwrap_or_default(),
            down: s("downToken"),
            // It can name a node or a log service.
            detail: host_only(&s("detail").unwrap_or_default()),
            members: Members::new(v),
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

    /// A refusal of Eravon 0.1.7 that keeps its members (v0.1.7 crates/
    /// eravon-cli/src/answer.rs `undone`).
    pub fn undone(members: &str, layer: &str, down: &str, detail: &str) -> String {
        let mut v: Value = serde_json::from_str(members).unwrap();
        for (k, x) in [
            ("reason", "E_V_DOWN"),
            ("layer", layer),
            ("downToken", down),
            ("detail", detail),
        ] {
            v[k] = x.into();
        }
        v["ok"] = false.into();
        v.to_string()
    }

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
                    lock: Some(writer_lock::path_for(
                        &root.join("var/lib/sulam/eravon/eravon"),
                    )),
                    lock_wait: Duration::from_secs(20),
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

    /// The words come out of an answer, affirmed or refused, and nothing
    /// that can be printed or saved still holds them.
    #[test]
    fn recovery_words_leave_an_answer_only_as_a_secret() {
        const WORDS: &str = "abandon ability able";
        let t = TestDir::new("eravon-words");
        let f = Fake::new(&t.0);
        for (json, exit) in [
            (
                format!(r#"{{"new":"0x22","ok":true,"phrase":"{WORDS}"}}"#),
                0,
            ),
            (
                testing::undone(
                    &format!(r#"{{"new":"0x22","phrase":"{WORDS}"}}"#),
                    "rotate",
                    "E_SOME_UNDONE",
                    "hand: node down",
                ),
                1,
            ),
        ] {
            f.answer("seller-vault-rotate", &json, exit);
            let a = f.seat.call_words("seller-vault-rotate", &[], None);
            let phrase = a.phrase.unwrap();
            assert_eq!(phrase.list().join(" "), WORDS);
            let mut printed = format!("{:?} {phrase:?}", a.answer);
            if let Err(e) = &a.answer {
                printed.push_str(&e.to_string());
                let Fail::Refused { members, .. } = e else {
                    panic!("{e}")
                };
                assert_eq!(str_of(members.get(), "new"), "0x22");
                printed.push_str(&members.get().to_string());
            }
            assert!(!printed.contains("abandon"), "{printed}");
            // Any other call drops them.
            let printed = format!("{:?}", f.seat.call("seller-vault-rotate", &[], None));
            assert!(!printed.contains("abandon"), "{printed}");
        }
    }

    /// A log service's URL can hold an access token in its path.
    #[test]
    fn a_url_in_eravons_text_is_cut_to_its_host() {
        let t = TestDir::new("eravon-urls");
        let f = Fake::new(&t.0);
        f.answer(
            "seller-order-list",
            r#"{"ok":false,"reason":"E_CHAIN_LOG_INDEX","detail":"https://a.example/TOKEN: HTTP 500"}"#,
            4,
        );
        let e = f.seat.call("seller-order-list", &[], None).unwrap_err();
        assert!(e.to_string().ends_with(": https://a.example: HTTP 500"));
        assert!(!format!("{e:?}").contains("TOKEN"), "{e:?}");
        let e = answer("x", 2, b"", "E_ARGS https://a.example/TOKEN\nmore").answer;
        assert_eq!(e, Err(Fail::Misuse("E_ARGS https://a.example".into())));
    }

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

    /// Whether the writer lock at `path` is free, or is within 2 seconds.
    /// Another test thread that starts a program forks a child, which
    /// shares every open file, the held lock too, until it execs: for that
    /// moment a released lock still reads as taken. One that was not
    /// released stays taken and answers `false`.
    fn freed(path: &Path) -> bool {
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            if writer_lock::try_take(path, None).unwrap().is_some() {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// E6 of the pre-mainnet security review: a run waits while the control
    /// server holds the data root's writer lock, then runs.
    #[test]
    fn a_run_waits_for_the_control_servers_run() {
        let t = TestDir::new("eravon-writer-wait");
        let f = Fake::new(&t.0);
        f.answer("seller-vault-list", r#"{"count":0,"ok":true}"#, 0);
        let path = f.seat.lock.clone().unwrap();
        assert_eq!(path, f.seat.data.with_file_name("eravon.sulam-lock"));
        // The control server's run, in another thread with its own file.
        let held = writer_lock::try_take(&path, None).unwrap().unwrap();
        let server = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            drop(held);
        });
        let started = Instant::now();
        f.seat.call("seller-vault-list", &[], None).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(300));
        server.join().unwrap();
        // Released after the run.
        assert!(!writer_held());
        assert!(freed(&path));
    }

    #[test]
    fn a_lock_held_past_the_wait_stops_with_nothing_run() {
        let t = TestDir::new("eravon-writer-busy");
        let mut f = Fake::new(&t.0);
        f.seat.lock_wait = Duration::from_millis(300);
        f.answer("seller-fund-setup", r#"{"ok":true}"#, 0);
        let held = writer_lock::try_take(f.seat.lock.as_ref().unwrap(), None)
            .unwrap()
            .unwrap();
        let e = f.seat.call("seller-fund-setup", &[], None).unwrap_err();
        assert_eq!(e, Fail::Busy(0));
        assert!(e.unanswered());
        assert!(e.to_string().contains("nothing was run"), "{e}");
        let h = f.seat.hold();
        assert!(matches!(h, Err(Fail::Busy(_))));
        assert!(!writer_held());
        assert!(f.calls().is_empty(), "{:?}", f.calls());
        // A data root of its own (step 9's scratch root) takes no lock.
        let scratch = t.0.join("scratch");
        std::fs::create_dir_all(&scratch).unwrap();
        let other = f.seat.with_data(scratch);
        assert!(other.lock.is_none());
        other.call("seller-fund-setup", &[], None).unwrap();
        drop(held);
        // Free again: it runs, and a rerun does what was not done.
        f.seat.call("seller-fund-setup", &[], None).unwrap();
    }

    #[test]
    fn a_sequence_holds_the_lock_between_its_runs() {
        let t = TestDir::new("eravon-writer-seq");
        let f = Fake::new(&t.0);
        f.answer("seller-product-show", r#"{"ok":true}"#, 0);
        f.answer("seller-product-left", r#"{"ok":true}"#, 0);
        let path = f.seat.lock.clone().unwrap();
        let free = |p: &Path| {
            let p = p.to_path_buf();
            std::thread::spawn(move || writer_lock::try_take(&p, None).unwrap().is_some())
                .join()
                .unwrap()
        };
        {
            let _seq = f.seat.hold().unwrap();
            assert!(writer_held());
            f.seat.call("seller-product-show", &[], None).unwrap();
            // Between the two runs the control server cannot start one.
            assert!(!free(&path));
            // Holds nest without waiting on themselves.
            let inner = f.seat.hold().unwrap();
            f.seat.call("seller-product-left", &[], None).unwrap();
            drop(inner);
            assert!(!free(&path));
        }
        assert!(!writer_held());
        assert!(freed(&path));
    }

    #[test]
    fn the_lock_file_is_the_seat_users_and_private() {
        use std::os::unix::fs::MetadataExt;
        let t = TestDir::new("eravon-writer-mode");
        let mut f = Fake::new(&t.0);
        // The installer runs as root and gives the file to the helper's
        // user; here the test's own user stands for it.
        let me = std::fs::metadata(&t.0).unwrap();
        f.seat.user = Some((me.uid(), me.gid()));
        f.answer("seller-vault-list", r#"{"count":0,"ok":true}"#, 0);
        f.seat.call("seller-vault-list", &[], None).unwrap();
        let m = std::fs::symlink_metadata(f.seat.lock.as_ref().unwrap()).unwrap();
        assert!(m.file_type().is_file());
        assert_eq!(m.mode() & 0o7777, 0o600);
        assert_eq!((m.uid(), m.gid()), (me.uid(), me.gid()));
        assert_eq!(m.len(), 0, "it holds nothing");
    }

    #[test]
    #[should_panic(expected = "asked with the Eravon writer lock held")]
    fn no_question_is_asked_with_the_lock_held() {
        use crate::term::Term as _;
        let t = TestDir::new("eravon-writer-ask");
        let f = Fake::new(&t.0);
        let _seq = f.seat.hold().unwrap();
        crate::term::Scripted::new(&["y"]).yes("Send it");
    }
}
