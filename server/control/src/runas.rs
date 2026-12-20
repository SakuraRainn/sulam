//! Which user a `sulam-control` command runs as (docs/design/control.md).
//!
//! The control server, its admin socket and its state belong to the `sulam`
//! user. An operator types `sudo sulam-control queue`: as root, an admin
//! command connects to the socket (0600, in a 0700 folder) itself, as root
//! may, and writes nothing. `init` and `sanctions-fetch`, which write the
//! state directory, start this program again as `sulam`, with the same
//! arguments, so nothing there ends up owned by root; the child gets no
//! terminal of root's and a cleared environment ([`switch`]). `serve`,
//! `payout` and `eravon-helper` never switch: their systemd units run them
//! as their own users, and those units are the only way the payout key and
//! the vault passcode are handed over (`LoadCredential=`).
//!
//! The effective uid is read from `/proc/self/status`, the user from
//! `/etc/passwd` (where `useradd --system` put it); `std`'s
//! `CommandExt::uid` drops the supplementary groups (`setgroups(0)`) before
//! it calls `setuid`, and `libc::setsid` starts the new session.

use std::ffi::OsString;
use std::path::Path;

pub use sulam_core::SERVICE_USER as USER;

/// The line shown to an account that is neither root nor `sulam`.
pub const NOT_ALLOWED: &str = "Run this as root or as the sulam user (sudo sulam-control …).";

/// How a command relates to the `sulam` user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The server itself: started by `sulam-control.service` as `sulam`.
    Serve,
    /// The daily payout: started by `sulam-payout.service` as its own user,
    /// which alone gets the payout key.
    Payout,
    /// The seller-key helper: started by `sulam-eravon.service` as its own
    /// user, which alone owns the Eravon data root and gets the passcode.
    Helper,
    /// A request to the server's admin socket: root sends it itself.
    Admin,
    /// `init`, `sanctions-fetch`: runs as `sulam`, switching to it when
    /// started as root.
    AsSulam,
}

/// The `sulam` user, as `/etc/passwd` has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub uid: u32,
    pub gid: u32,
    pub home: String,
}

/// What to do before the command runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Run in this process.
    RunHere,
    /// Start this program again as `sulam`.
    Switch(Account),
    /// Do not run; show this line.
    Refuse(&'static str),
}

/// The decision, from the effective uid (`None` if it could not be read)
/// and the `sulam` user (`None` if there is none).
pub fn decide(kind: Kind, euid: Option<u32>, sulam: Option<&Account>) -> Action {
    let Some(euid) = euid else {
        // No /proc: behave as before, and let the system say no.
        return Action::RunHere;
    };
    match kind {
        Kind::Serve if euid == 0 => Action::Refuse(
            "sulam-control serve runs as the sulam user from its service: \
             systemctl start sulam-control.service",
        ),
        Kind::Payout if euid == 0 => Action::Refuse(
            "The payout runs from its own service, which alone gets the payout key: \
             systemctl start sulam-payout.service",
        ),
        Kind::Helper if euid == 0 => Action::Refuse(
            "The seller-key helper runs from its own service, as its own user: \
             systemctl start sulam-eravon.service",
        ),
        Kind::Serve | Kind::Payout | Kind::Helper => Action::RunHere,
        // Root talks to the admin socket itself (root may open the 0600
        // socket): nothing runs as `sulam` with root's terminal.
        Kind::Admin if euid == 0 => Action::RunHere,
        Kind::AsSulam | Kind::Admin => match sulam {
            // A uid of 0 would start this again as root, without end.
            Some(a) if a.uid == 0 => Action::Refuse("The sulam user has uid 0; it must not."),
            Some(a) if euid == 0 => Action::Switch(a.clone()),
            Some(a) if euid == a.uid => Action::RunHere,
            Some(_) => Action::Refuse(NOT_ALLOWED),
            None if euid == 0 => Action::Refuse(
                "There is no sulam user on this server; Sulam's installer creates it (sulam install).",
            ),
            // No Sulam install here (a developer's machine): run as is.
            None => Action::RunHere,
        },
    }
}

/// The effective uid of this process, from `/proc/self/status`.
pub fn euid() -> Option<u32> {
    parse_euid(&std::fs::read_to_string("/proc/self/status").ok()?)
}

/// The effective uid from proc(5)'s `Uid:` line (real, effective, saved, fs).
pub fn parse_euid(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// The `sulam` user from `passwd`, if there is one.
pub fn lookup(passwd: &Path) -> Option<Account> {
    parse_passwd(&std::fs::read_to_string(passwd).ok()?, USER)
}

/// `name`'s entry in passwd(5) text: `name:x:uid:gid:gecos:home:shell`.
pub fn parse_passwd(text: &str, name: &str) -> Option<Account> {
    text.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        if f.len() != 7 || f[0] != name {
            return None;
        }
        Some(Account {
            uid: f[2].parse().ok()?,
            gid: f[3].parse().ok()?,
            home: f[5].to_string(),
        })
    })
}

/// The environment variables the switched command keeps (Finding 10 of
/// the 2026-12-18 review); `HOME`, `USER` and `LOGNAME` are set to the
/// `sulam` user's.
pub const KEPT_ENV: [&str; 2] = ["PATH", "LANG"];

/// Runs this program again as `a` with `args`, and answers its exit code.
///
/// It does not hand root's terminal to `sulam` (Finding 10): the child
/// starts a new session (`setsid`), so it has no controlling terminal;
/// its stdin is `/dev/null`, its stdout and stderr are pipes this process
/// copies out, without control characters. Its environment is empty but
/// for [`KEPT_ENV`] and `HOME`, `USER` and `LOGNAME`, as `runuser -u
/// sulam` would set them.
pub fn switch(a: &Account, args: impl IntoIterator<Item = OsString>) -> Result<i32, String> {
    use std::os::unix::process::CommandExt as _;
    let exe = std::env::current_exe()
        .map_err(|e| format!("cannot find this program to run it as {USER}: {e}"))?;
    let mut cmd = detached(&exe, Some(a), |k| std::env::var_os(k));
    // gid first, then the supplementary groups are cleared and the uid set
    // (std does `setgroups(0)` when only the uid is given).
    cmd.args(args).gid(a.gid).uid(a.uid);
    relay(cmd).map_err(|e| format!("cannot run {} as {USER}: {e}", exe.display()))
}

/// The command for `program` in a new session, with no terminal and only
/// the kept environment (`env` reads this process's). Without `account`,
/// `HOME`, `USER` and `LOGNAME` are kept as they are (tests).
pub fn detached(
    program: &Path,
    account: Option<&Account>,
    env: impl Fn(&str) -> Option<OsString>,
) -> std::process::Command {
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;
    let mut cmd = std::process::Command::new(program);
    cmd.env_clear();
    for k in KEPT_ENV {
        if let Some(v) = env(k) {
            cmd.env(k, v);
        }
    }
    match account {
        Some(a) => {
            cmd.env("HOME", &a.home)
                .env("USER", USER)
                .env("LOGNAME", USER);
        }
        None => {
            for k in ["HOME", "USER", "LOGNAME"] {
                if let Some(v) = env(k) {
                    cmd.env(k, v);
                }
            }
        }
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: setsid(2) is async-signal-safe and touches no memory of this
    // process; it runs in the child between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd
}

/// Starts `cmd`, copies its stdout and stderr to this process's (control
/// characters but newline and tab left out), and answers its exit code; a
/// child ended by a signal is 128 plus the signal, as a shell says.
pub fn relay(mut cmd: std::process::Command) -> Result<i32, String> {
    use std::os::unix::process::ExitStatusExt as _;
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let err = child
        .stderr
        .take()
        .map(|mut e| std::thread::spawn(move || copy_clean(&mut e, &mut std::io::stderr())));
    if let Some(mut o) = child.stdout.take() {
        copy_clean(&mut o, &mut std::io::stdout());
    }
    if let Some(t) = err {
        let _ = t.join();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    Ok(status
        .code()
        .or_else(|| status.signal().map(|s| 128 + s))
        .unwrap_or(1))
}

/// Copies `from` to `to` without control characters (but `\n` and `\t`),
/// so a child cannot send escape sequences to the operator's terminal.
pub fn copy_clean(from: &mut impl std::io::Read, to: &mut impl std::io::Write) {
    let mut buf = [0u8; 8192];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        let clean: Vec<u8> = buf[..n]
            .iter()
            .copied()
            .filter(|&b| b == b'\n' || b == b'\t' || (b >= 0x20 && b != 0x7f))
            .collect();
        if to.write_all(&clean).is_err() {
            return;
        }
        let _ = to.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sulam() -> Account {
        Account {
            uid: 998,
            gid: 997,
            home: "/nonexistent".into(),
        }
    }

    #[test]
    fn root_switches_to_sulam_for_admin_commands() {
        assert_eq!(
            decide(Kind::AsSulam, Some(0), Some(&sulam())),
            Action::Switch(sulam())
        );
    }

    #[test]
    fn sulam_runs_here() {
        for kind in [Kind::AsSulam, Kind::Serve, Kind::Payout] {
            assert_eq!(
                decide(kind, Some(998), Some(&sulam())),
                Action::RunHere,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn another_account_is_told_to_use_sudo() {
        assert_eq!(
            decide(Kind::AsSulam, Some(1000), Some(&sulam())),
            Action::Refuse(NOT_ALLOWED)
        );
    }

    #[test]
    fn serve_payout_and_the_helper_never_switch() {
        for (kind, unit) in [
            (Kind::Serve, "sulam-control.service"),
            (Kind::Payout, "sulam-payout.service"),
            (Kind::Helper, "sulam-eravon.service"),
        ] {
            for sulam in [Some(sulam()), None] {
                match decide(kind, Some(0), sulam.as_ref()) {
                    Action::Refuse(m) => assert!(m.contains(unit), "{m}"),
                    a => panic!("{kind:?} as root: {a:?}"),
                }
                // Anyone else: as before (the units run them as sulam).
                assert_eq!(decide(kind, Some(1000), sulam.as_ref()), Action::RunHere);
            }
        }
    }

    #[test]
    fn root_sends_admin_commands_itself() {
        for sulam in [Some(sulam()), None] {
            assert_eq!(
                decide(Kind::Admin, Some(0), sulam.as_ref()),
                Action::RunHere
            );
        }
        assert_eq!(
            decide(Kind::Admin, Some(998), Some(&sulam())),
            Action::RunHere
        );
        assert_eq!(
            decide(Kind::Admin, Some(1000), Some(&sulam())),
            Action::Refuse(NOT_ALLOWED)
        );
    }

    /// The session id from proc(5) `stat` text (after the command's name).
    fn session_of(stat: &str) -> String {
        stat.rsplit_once(')')
            .unwrap()
            .1
            .split_whitespace()
            .nth(3)
            .unwrap()
            .to_string()
    }

    #[test]
    fn the_switched_command_has_no_terminal_and_a_cleared_environment() {
        let env = |k: &str| -> Option<OsString> {
            match k {
                "PATH" => Some("/usr/bin:/bin".into()),
                "LANG" => Some("C.UTF-8".into()),
                "HOME" => Some("/root".into()),
                "SUDO_COMMAND" | "SSH_AUTH_SOCK" | "TERM" => Some("root's".into()),
                _ => None,
            }
        };
        let mut cmd = detached(Path::new("/bin/sh"), Some(&sulam()), env);
        cmd.arg("-c").arg(
            "cat /proc/self/stat; echo; env | sort; \
             if [ -t 0 ]; then echo stdin-tty; else echo stdin-not-tty; fi; \
             if (: < /dev/tty) 2>/dev/null; then echo has-tty; else echo no-tty; fi",
        );
        let out = cmd.output().unwrap();
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout).unwrap();
        let mut lines = text.lines();
        let child = session_of(lines.next().unwrap());
        let mine = session_of(&std::fs::read_to_string("/proc/self/stat").unwrap());
        assert_ne!(child, mine, "a new session");
        let env: Vec<&str> = lines
            .clone()
            .filter(|l| {
                l.contains('=')
                    && !l.starts_with("PWD=")
                    && !l.starts_with("SHLVL=")
                    && !l.starts_with("_=")
            })
            .collect();
        assert_eq!(
            env,
            [
                "HOME=/nonexistent",
                "LANG=C.UTF-8",
                "LOGNAME=sulam",
                "PATH=/usr/bin:/bin",
                "USER=sulam",
            ]
        );
        assert!(text.contains("stdin-not-tty"), "{text}");
        assert!(text.contains("no-tty"), "{text}");
        assert!(!text.contains("root's"), "{text}");
    }

    #[test]
    fn the_exit_code_is_passed_on() {
        let mut cmd = detached(Path::new("/bin/sh"), None, |_| None);
        cmd.arg("-c").arg("exit 3");
        assert_eq!(relay(cmd).unwrap(), 3);
        let mut cmd = detached(Path::new("/bin/sh"), None, |_| None);
        cmd.arg("-c").arg("kill -TERM $$");
        assert_eq!(relay(cmd).unwrap(), 128 + 15);
    }

    #[test]
    fn output_is_copied_without_escape_sequences() {
        let mut out = Vec::new();
        copy_clean(
            &mut &b"ok\x1b[2J\x1b]0;x\x07\tdone\r\n\xe8\xb7\xaf\n"[..],
            &mut out,
        );
        assert_eq!(out, "ok[2J]0;x\tdone\n\u{8def}\n".as_bytes());
    }

    #[test]
    fn without_a_sulam_user() {
        // Root on a server with no install: said plainly.
        match decide(Kind::AsSulam, Some(0), None) {
            Action::Refuse(m) => assert!(m.contains("no sulam user"), "{m}"),
            a => panic!("{a:?}"),
        }
        // A developer's machine: runs as is.
        assert_eq!(decide(Kind::AsSulam, Some(1000), None), Action::RunHere);
    }

    #[test]
    fn a_sulam_user_with_uid_0_is_not_switched_to() {
        let a = Account { uid: 0, ..sulam() };
        assert!(matches!(
            decide(Kind::AsSulam, Some(0), Some(&a)),
            Action::Refuse(_)
        ));
    }

    #[test]
    fn an_unknown_euid_runs_as_before() {
        assert_eq!(decide(Kind::AsSulam, None, Some(&sulam())), Action::RunHere);
    }

    #[test]
    fn reads_the_effective_uid() {
        let s =
            "Name:\tsulam-control\nUmask:\t0022\nUid:\t1000\t0\t0\t0\nGid:\t100\t100\t100\t100\n";
        assert_eq!(parse_euid(s), Some(0));
        assert_eq!(parse_euid("Name:\tx\n"), None);
        // This process's own status has one.
        assert!(euid().is_some());
    }

    #[test]
    fn reads_passwd() {
        let text = "root:x:0:0:root:/root:/bin/bash\n\
                    sulamx:x:1:1::/:/bin/sh\n\
                    sulam:x:998:997:Sulam:/nonexistent:/usr/sbin/nologin\n";
        assert_eq!(parse_passwd(text, "sulam"), Some(sulam()));
        assert_eq!(parse_passwd("sulam:x:a:b:::\n", "sulam"), None);
        assert_eq!(parse_passwd("", "sulam"), None);
        assert_eq!(
            parse_passwd("root:x:0:0:root:/root:/bin/bash", "sulam"),
            None
        );
    }
}
