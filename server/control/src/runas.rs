//! Which user a `sulam-control` command runs as (docs/design/control.md).
//!
//! The control server, its admin socket and its state belong to the `sulam`
//! user. An operator types `sudo sulam-control queue`: as root, the command
//! starts itself again as `sulam`, with the same arguments, so the socket
//! (0600, in a 0700 folder) answers and nothing in the state directory ends
//! up owned by root. `serve` and `payout` never switch: their systemd units
//! already run them as `sulam`, and the payout's unit is the only way the
//! payout key is handed over (`LoadCredential=`).
//!
//! Only the standard library: the effective uid is read from
//! `/proc/self/status`, the user from `/etc/passwd` (where `useradd
//! --system` put it), and `std`'s `CommandExt::uid` drops the supplementary
//! groups (`setgroups(0)`) before it calls `setuid`.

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
    /// The daily payout: started by `sulam-payout.service` as `sulam`, which
    /// alone gets the payout key.
    Payout,
    /// The seller-key helper: started by `sulam-eravon.service` as its own
    /// user, which alone owns the Eravon data root and gets the passcode.
    Helper,
    /// A request to the server's admin socket.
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

/// Replaces this process with this program, run as `a` with `args`. The
/// same process id, terminal, stdin, stdout, stderr and exit code; only
/// the user, its group, and `HOME`, `USER` and `LOGNAME` change, as
/// `runuser -u sulam` would set them. Returns only on failure.
pub fn switch(a: &Account, args: impl IntoIterator<Item = OsString>) -> String {
    use std::os::unix::process::CommandExt as _;
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return format!("cannot find this program to run it as {USER}: {e}"),
    };
    let err = std::process::Command::new(&exe)
        .args(args)
        .env("HOME", &a.home)
        .env("USER", USER)
        .env("LOGNAME", USER)
        // gid first, then the supplementary groups are cleared and the uid
        // set (std does `setgroups(0)` when only the uid is given).
        .gid(a.gid)
        .uid(a.uid)
        .exec();
    format!("cannot run {} as {USER}: {err}", exe.display())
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
