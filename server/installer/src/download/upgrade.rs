//! The one-way upgrade of the seller's Eravon data root (docs/design/eravon.md,
//! "Moving to 0.1.5").
//!
//! Each version in [`ONE_WAY`] changes a seller home for good: once it has
//! opened the home, an older one must not open it again (v0.1.5
//! CHANGELOG.en.md, "Upgrading from 0.1.4": "Once upgraded, do not open the
//! same data with the old version"; v0.1.7 CHANGELOG.en.md says the same
//! under 0.1.6 and 0.1.7). The control server starts
//! `eravon` for each call, so the new program opens the home as soon as
//! step 1 puts it in place. So before step 1 replaces an older `eravon` on
//! a server that has a seller home, it says so, asks for a yes (or
//! `eravon.upgrade = true` in sulam.toml), and copies the data root next to
//! it, readable by root only. Without the yes the step stops; `sulam install
//! --resume` asks again. A fresh install, with no data root yet, is not
//! asked.
//!
//! The Eravon version last used on the home is the one the install state
//! records as installed (`components["eravon"]`): the only `eravon` the
//! installer and the control server run. A home with no version recorded
//! counts as older.
//!
//! A hand-back under way comes first ([`after_hand_back`]): it is finished
//! with the Eravon it began with, because its rotation is recorded in the
//! seller home and in the install state step by step.
//!
//! The control server is stopped while the copy is made, so no `eravon`
//! run writes the data root half way through it, and started again after.
//! Nothing secret is read or printed: the files are copied as they are.

use std::fs;
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use crate::install::Ctx;
use crate::paths;
use crate::state::HandStep;
use crate::system::units;

/// The Eravon versions whose data root no older version may open again. A
/// move that reaches or passes one of them asks first and makes a copy.
/// Checked at every new pin against Eravon's changelog.
pub const ONE_WAY: [&str; 3] = ["0.1.5", "0.1.6", "0.1.7"];

/// The version the step is about to replace, when installing `to` needs the
/// operator's yes first: `Some(from)` (`"unknown"` when none is recorded).
pub fn needed(ctx: &Ctx, to: &str) -> Option<String> {
    if !is_home(&ctx.root.path(data_root(ctx))) {
        return None;
    }
    let from = ctx
        .state
        .components
        .get("eravon")
        .map(|i| i.version.clone());
    let crosses = ONE_WAY
        .iter()
        .any(|v| !below(to, v) && from.as_deref().is_none_or(|f| below(f, v)));
    crosses.then(|| from.unwrap_or_else(|| "unknown".into()))
}

/// Refuses the move to `to` while a hand-back has begun and not finished.
/// `install::run_with` asks this before it reopens or records anything: a
/// hand-back runs only on a finished install, so a step reopened first
/// would leave neither command able to go on.
pub fn after_hand_back(ctx: &Ctx, to: &str) -> Result<(), String> {
    let under_way = ctx
        .state
        .hand_back
        .as_ref()
        .is_some_and(|h| !h.is_done(HandStep::Open));
    match needed(ctx, to) {
        Some(from) if under_way => Err(format!(
            "a hand-back has begun and not finished, and this release moves Eravon from \
             {from} to {to}, which changes the seller's data for good. Nothing was changed. \
             Finish the hand-back first with `sudo sulam hand-back`, then run `sulam install \
             --resume`"
        )),
        _ => Ok(()),
    }
}

/// Before `eravon` `to` replaces `from` on a server with a seller home:
/// says what happens, asks, stops the control server, copies the data root
/// and starts the server again. Answers the copy's path.
pub fn agree_and_back_up(ctx: &mut Ctx, from: &str, to: &str, now: u64) -> Result<PathBuf, String> {
    let shown = data_root(ctx);
    let data = ctx.root.path(shown);
    let backup = backup_path(&data, from, now);
    sulam_core::outln!(
        "  Eravon {to} upgrades the seller's data root ({}) once. After {to} has \
         opened it, Eravon {from} cannot open it again.",
        shown
    );
    sulam_core::outln!(
        "  Before that, the installer copies it to {} (readable by root only), \
         stopping the control server while it copies.",
        backup_shown(shown, &backup)
    );
    agree(ctx, to)?;
    if ctx.runner.is_dry() {
        sulam_core::outln!("  would copy {} to {}", shown, backup_shown(shown, &backup));
        return Ok(backup);
    }
    // The control server, and the helper that runs `eravon` for it.
    let running = ctx
        .runner
        .run("systemctl", &["is-active", "--quiet", units::CONTROL])?
        .success();
    let helper = ctx
        .runner
        .run("systemctl", &["is-active", "--quiet", units::ERAVON])?
        .success();
    if running {
        ctx.runner.run_ok("systemctl", &["stop", units::CONTROL])?;
    }
    if helper {
        ctx.runner.run_ok("systemctl", &["stop", units::ERAVON])?;
    }
    let copied = copy_private(&data, &backup).map_err(|e| {
        format!(
            "copying the Eravon data root to {}: {e}",
            backup_shown(shown, &backup)
        )
    });
    if copied.is_err() {
        let _ = fs::remove_dir_all(&backup);
    }
    if helper {
        ctx.runner.run_ok("systemctl", &["start", units::ERAVON])?;
    }
    if running {
        ctx.runner.run_ok("systemctl", &["start", units::CONTROL])?;
    }
    copied?;
    sulam_core::outln!(
        "  Copied the data root to {}.",
        backup_shown(shown, &backup)
    );
    Ok(backup)
}

/// The operator's yes: `eravon.upgrade` in sulam.toml, else asked.
fn agree(ctx: &mut Ctx, to: &str) -> Result<(), String> {
    let resume = "then run `sulam install --resume`";
    match ctx.config.eravon.upgrade {
        Some(true) => return Ok(()),
        Some(false) => {
            return Err(format!(
                "eravon.upgrade = false: Eravon {to} is not installed and the data root \
                 is left as it is. Set it to true, {resume}"
            ));
        }
        None => {}
    }
    if !ctx.term.interactive() {
        return Err(format!(
            "Eravon {to} needs your yes to upgrade the seller's data root, and there is \
             no terminal to ask on. Set eravon.upgrade = true in sulam.toml (--config) \
             or run on a terminal, {resume}"
        ));
    }
    if ctx
        .term
        .yes(&format!("  Upgrade the data root to Eravon {to}?"))
    {
        Ok(())
    } else {
        Err(format!(
            "Eravon {to} was not installed; the data root is left as it is. Answer yes, \
             or set eravon.upgrade = true in sulam.toml, {resume}"
        ))
    }
}

/// A data root with anything in it.
fn is_home(data: &Path) -> bool {
    fs::read_dir(data).is_ok_and(|mut d| d.next().is_some())
}

/// `a` is an older version than `b`, number by number ("0.1.4" < "0.1.5").
/// A version that does not read as numbers counts as older.
pub(super) fn below(a: &str, b: &str) -> bool {
    let nums = |v: &str| -> Option<Vec<u64>> { v.split('.').map(|x| x.parse().ok()).collect() };
    match (nums(a), nums(b)) {
        (Some(x), Some(y)) => x < y,
        _ => true,
    }
}

/// `<data root>.<from>-backup-<YYYYMMDD-HHMMSS>` next to the data root
/// (UTC). An existing name gets `-2`, `-3`, ….
fn backup_path(data: &Path, from: &str, now: u64) -> PathBuf {
    let name = data
        .file_name()
        .map_or_else(|| "eravon".into(), |n| n.to_string_lossy().into_owned());
    let base = format!("{name}.{from}-backup-{}", stamp(now));
    let dir = data.parent().unwrap_or(Path::new("/"));
    let mut path = dir.join(&base);
    let mut n = 2;
    while fs::symlink_metadata(&path).is_ok() {
        path = dir.join(format!("{base}-{n}"));
        n += 1;
    }
    path
}

/// The data root as the operator sees it: where an install from before the
/// seller-key helper keeps it until this run moves it
/// (`system/eravon_move.rs`), which happens after step 1.
fn data_root(ctx: &Ctx) -> &'static str {
    if ctx.root.path(paths::OLD_ERAVON_DATA).exists() {
        paths::OLD_ERAVON_DATA
    } else {
        paths::ERAVON_DATA
    }
}

/// The backup's path as the operator sees it (without a test root).
fn backup_shown(shown: &str, p: &Path) -> String {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
    let dir = Path::new(shown).parent().unwrap_or(Path::new("/"));
    dir.join(name.unwrap_or_default()).display().to_string()
}

/// `YYYYMMDD-HHMMSS` in UTC.
pub(crate) fn stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Days to a civil date (H. Hinnant, "chrono-Compatible Low-Level Date
    // Algorithms", civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// Copies the tree at `from` to the new folder `to`: folders 0700, files
/// with their owner's bits only, symbolic links as links (never followed).
/// Anything else (a socket, a device) stops the copy.
fn copy_private(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir(to)?;
    fs::set_permissions(to, fs::Permissions::from_mode(0o700))?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_private(&src, &dst)?;
        } else if kind.is_file() {
            let mode = entry.metadata()?.permissions().mode() & 0o700;
            let mut out = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&dst)?;
            out.set_permissions(fs::Permissions::from_mode(mode))?;
            io::copy(&mut fs::File::open(&src)?, &mut out)?;
            out.sync_all()?;
        } else if kind.is_symlink() {
            symlink(fs::read_link(&src)?, &dst)?;
        } else {
            return Err(io::Error::other(format!(
                "{} is not a file, folder or link",
                src.display()
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::{TestDir, mode_of};
    use crate::preflight::Role;
    use crate::runner::{Output, Script};
    use crate::state::{HandBack, Installed, State};
    use crate::term::Scripted;
    use sulam_core::Network;

    fn with_eravon(state: &mut State, version: &str) {
        state.components.insert(
            "eravon".into(),
            Installed {
                version: version.into(),
                download_sha256: "a".repeat(64),
                sha256: "b".repeat(64),
                local: false,
            },
        );
    }

    /// A seller home with a vault file and a nested store.
    fn home(t: &TestDir) -> PathBuf {
        let data = t.root().path(paths::ERAVON_DATA);
        fs::create_dir_all(data.join("store")).unwrap();
        fs::write(data.join("vault.bin"), b"sealed vault").unwrap();
        fs::set_permissions(data.join("vault.bin"), fs::Permissions::from_mode(0o640)).unwrap();
        fs::write(data.join("store/orders"), b"orders").unwrap();
        symlink("store/orders", data.join("latest")).unwrap();
        data
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(below("0.1.4", "0.1.5"));
        assert!(below("0.1.9", "0.1.10"));
        assert!(!below("0.1.5", "0.1.5"));
        assert!(!below("0.2.0", "0.1.5"));
        assert!(below("unknown", "0.1.5"));
    }

    #[test]
    fn the_stamp_is_utc() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_800_000_000), "20270115-080000");
        assert_eq!(stamp(951_825_600), "20000229-120000");
    }

    #[test]
    fn asked_only_on_an_existing_home_crossing_a_one_way_version() {
        let t = TestDir::new("upgrade-needed");
        let root = t.root();
        let mut r = Script::ok();
        let mut state = State::new(Role::All, Network::Sepolia, None);
        with_eravon(&mut state, "0.1.4");
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        // A fresh install: no data root yet.
        assert_eq!(needed(&ctx, "0.1.5"), None);
        // An empty data root is no home either.
        fs::create_dir_all(root.path(paths::ERAVON_DATA)).unwrap();
        assert_eq!(needed(&ctx, "0.1.5"), None);
        home(&t);
        assert_eq!(needed(&ctx, "0.1.5").as_deref(), Some("0.1.4"));
        assert_eq!(needed(&ctx, "0.1.4"), None, "not to an older one");
        with_eravon(&mut ctx.state, "0.1.5");
        assert_eq!(needed(&ctx, "0.1.5"), None, "upgraded already");
        assert_eq!(needed(&ctx, "0.1.6").as_deref(), Some("0.1.5"));
        assert_eq!(needed(&ctx, "0.1.7").as_deref(), Some("0.1.5"));
        for (from, to, asked) in [
            ("0.1.4", "0.1.7", true),
            ("0.1.6", "0.1.7", true),
            ("0.1.7", "0.1.7", false),
            ("0.1.7", "0.1.5", false),
            ("0.1.7", "0.1.8", false),
        ] {
            with_eravon(&mut ctx.state, from);
            assert_eq!(needed(&ctx, to).is_some(), asked, "{from} to {to}");
        }
        ctx.state.components.remove("eravon");
        assert_eq!(needed(&ctx, "0.1.5").as_deref(), Some("unknown"));
    }

    #[test]
    fn a_hand_back_under_way_is_finished_before_the_move() {
        let t = TestDir::new("upgrade-hand-back");
        let root = t.root();
        home(&t);
        let mut r = Script::ok();
        let mut state = State::new(Role::All, Network::Sepolia, None);
        with_eravon(&mut state, "0.1.5");
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        assert_eq!(after_hand_back(&ctx, "0.1.7"), Ok(()), "none begun");
        ctx.state.hand_back = Some(HandBack {
            done: vec![HandStep::Root, HandStep::Rotate],
            ..HandBack::default()
        });
        let e = after_hand_back(&ctx, "0.1.7").unwrap_err();
        assert!(e.contains("sudo sulam hand-back"), "{e}");
        assert!(e.contains("from 0.1.5 to 0.1.7"), "{e}");
        assert_eq!(after_hand_back(&ctx, "0.1.5"), Ok(()), "no move");
        // One 0.0.3 finished has no record of the allowance step: finished.
        ctx.state
            .hand_back
            .as_mut()
            .unwrap()
            .mark_done(HandStep::Open);
        assert_eq!(after_hand_back(&ctx, "0.1.7"), Ok(()));
    }

    #[test]
    fn a_home_not_moved_to_the_helper_yet_is_the_one_asked_about_and_copied() {
        let t = TestDir::new("upgrade-old-home");
        let root = t.root();
        let old = root.path(paths::OLD_ERAVON_DATA);
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("vault.bin"), b"sealed vault").unwrap();
        let mut r = Script::ok();
        let mut state = State::new(Role::All, Network::Sepolia, None);
        with_eravon(&mut state, "0.1.4");
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        assert_eq!(needed(&ctx, "0.1.5").as_deref(), Some("0.1.4"));
        ctx.term = Box::new(Scripted::new(&["yes"]));
        let backup = agree_and_back_up(&mut ctx, "0.1.4", "0.1.5", 0).unwrap();
        assert_eq!(backup.parent(), old.parent());
        assert_eq!(fs::read(backup.join("vault.bin")).unwrap(), b"sealed vault");
    }

    #[test]
    fn a_yes_stops_the_server_copies_the_home_privately_and_starts_it() {
        let t = TestDir::new("upgrade-yes");
        let root = t.root();
        let data = home(&t);
        // The control server runs.
        let mut r = Script::ok();
        let mut ctx = Ctx::for_test(&root, State::new(Role::All, Network::Sepolia, None), &mut r);
        ctx.term = Box::new(Scripted::new(&["yes"]));
        let backup = agree_and_back_up(&mut ctx, "0.1.4", "0.1.5", 1_800_000_000).unwrap();
        drop(ctx);
        assert_eq!(
            backup,
            data.with_file_name("eravon.0.1.4-backup-20270115-080000")
        );
        assert_eq!(fs::read(backup.join("vault.bin")).unwrap(), b"sealed vault");
        assert_eq!(fs::read(backup.join("store/orders")).unwrap(), b"orders");
        assert_eq!(
            fs::read_link(backup.join("latest")).unwrap(),
            Path::new("store/orders")
        );
        assert_eq!(mode_of(&backup).unwrap(), 0o700);
        assert_eq!(mode_of(&backup.join("store")).unwrap(), 0o700);
        assert_eq!(mode_of(&backup.join("vault.bin")).unwrap(), 0o600);
        // The data root itself is untouched.
        assert_eq!(fs::read(data.join("vault.bin")).unwrap(), b"sealed vault");
        assert_eq!(
            r.calls,
            [
                "systemctl is-active --quiet sulam-control.service",
                "systemctl is-active --quiet sulam-eravon.service",
                "systemctl stop sulam-control.service",
                "systemctl stop sulam-eravon.service",
                "systemctl start sulam-eravon.service",
                "systemctl start sulam-control.service",
            ]
        );
    }

    #[test]
    fn a_second_copy_gets_its_own_name_and_a_stopped_server_stays_stopped() {
        let t = TestDir::new("upgrade-again");
        let root = t.root();
        let data = home(&t);
        // The control server is stopped (is-active exits 3).
        let mut r = Script::new(|l| Output::code(if l.contains("is-active") { 3 } else { 0 }, ""));
        let mut ctx = Ctx::for_test(&root, State::new(Role::All, Network::Sepolia, None), &mut r);
        ctx.config.eravon.upgrade = Some(true);
        let a = agree_and_back_up(&mut ctx, "0.1.4", "0.1.5", 0).unwrap();
        let b = agree_and_back_up(&mut ctx, "0.1.4", "0.1.5", 0).unwrap();
        drop(ctx);
        assert_eq!(
            a,
            data.with_file_name("eravon.0.1.4-backup-19700101-000000")
        );
        assert_eq!(
            b,
            data.with_file_name("eravon.0.1.4-backup-19700101-000000-2")
        );
        assert!(
            r.calls.iter().all(|c| c.contains("is-active")),
            "{:?}",
            r.calls
        );
    }

    #[test]
    fn without_a_yes_nothing_is_copied_or_stopped() {
        for (answer, config, want) in [
            (Some("no"), None, "Answer yes, or set eravon.upgrade = true"),
            (None, None, "there is no terminal to ask on"),
            (None, Some(false), "eravon.upgrade = false"),
        ] {
            let t = TestDir::new("upgrade-no");
            let root = t.root();
            let data = home(&t);
            let mut r = Script::ok();
            let mut ctx =
                Ctx::for_test(&root, State::new(Role::All, Network::Sepolia, None), &mut r);
            ctx.config.eravon.upgrade = config;
            if let Some(a) = answer {
                ctx.term = Box::new(Scripted::new(&[a]));
            }
            let e = agree_and_back_up(&mut ctx, "0.1.4", "0.1.5", 0).unwrap_err();
            drop(ctx);
            assert!(e.contains(want), "{e}");
            assert!(e.contains("sulam install --resume"), "{e}");
            assert!(r.calls.is_empty(), "{:?}", r.calls);
            let names: Vec<_> = fs::read_dir(data.parent().unwrap())
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(names, ["eravon"]);
        }
    }
}
