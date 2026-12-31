//! Step 2 again, on every later run (docs/design/installer.md#setup-flow).
//!
//! Once step 2 is done, `sulam install` skips it; but a newer installer may
//! write other units or another firewall script. So every run first makes
//! sure the `sulam` user (and for a node the `sulam-node` group) exists,
//! makes the links to the operator's commands that are missing in
//! `/usr/local/bin` (a path that holds something else stops the run), then
//! renders the units and the script again, and writes only those whose
//! content differs. Then, only if something changed: `systemctl
//! daemon-reload`; Sulam's firewall table loaded again (the new script is
//! checked with `nft -c` before it replaces the old one; loading it replaces
//! table inet sulam and nothing else); and `systemctl try-restart` of each
//! changed unit, which restarts it only if it is running, together with
//! the services whose program step 1 replaced (`restart.rs`), once each.
//! With nothing changed it prints nothing and restarts nothing.
//!
//! sulam-control is left to step 10 when step 10 runs in this same run: it
//! restarts the control server anyway, after writing its config.
//!
//! If anything fails after the first file is written, every file written is
//! put back as it was, so the next run finds the difference again and does
//! it all again.

use std::fs;
use std::path::PathBuf;

use super::{ensure_node_dir, ensure_node_group, ensure_user, nft, nft_path, role_units};
use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::preflight::Role;
use crate::runner::Runner;
use crate::state::Step;
use crate::system::units;

/// A file to write: where, the new text, and what was there before.
struct Change {
    path: PathBuf,
    new: String,
    old: Option<Vec<u8>>,
}

/// Applies step 2's outputs again on an install whose step 2 is done.
/// Does nothing when step 2 has not run yet: step 2 itself writes them.
pub fn reapply(ctx: &mut Ctx) -> Result<(), String> {
    let role = ctx.state.role();
    if !ctx.state.is_done(Step::System) {
        return Ok(());
    }
    let root = ctx.root;
    let nft = nft_path(root, ctx.runner.is_dry())?;

    // Each says so only when it creates one.
    ensure_user(ctx.runner, root, false)?;
    let control = matches!(role, Role::All | Role::Control);
    if control {
        super::ensure_eravon_user(ctx.runner, root, false)?;
        super::ensure_payout_user(ctx.runner, root, false)?;
        // Before the units: the new ones run `eravon` as the helper.
        super::eravon_move::begin(ctx)?;
        super::payout_move::run(ctx)?;
    }
    if matches!(role, Role::All | Role::Node) {
        // Before the script is checked: nft looks the group up by name.
        ensure_node_group(ctx.runner, false)?;
        ensure_node_dir(ctx.runner, root)?;
    }
    // Before any file below is written: a path that is not Sulam's stops
    // the run with nothing else changed.
    for (link, target) in super::links::ensure(root, role)? {
        sulam_core::outln!("Linked {link} to {target}.");
    }
    rewrite(ctx, role, nft)?;
    if control {
        super::eravon_move::finish(ctx)?;
    }
    Ok(())
}

/// Writes the units and the firewall script that differ, and applies them.
fn rewrite(ctx: &mut Ctx, role: Role, nft: &str) -> Result<(), String> {
    let root = ctx.root;

    super::manuals::ensure(root)?;
    let script = changed(
        root.path(paths::FIREWALL_SCRIPT),
        nft::script(
            role,
            &ctx.config.limits,
            crate::nodesite::upstream(&ctx.config.node),
            nft::Listen::of(&ctx.config),
        ),
    )?;
    let mut unit_changes = Vec::new();
    for (name, text) in role_units(role, nft) {
        if let Some(c) = changed(root.path(&format!("{}/{name}", paths::UNIT_DIR)), text)? {
            unit_changes.push((name, c));
        }
    }
    if script.is_none() && unit_changes.is_empty() {
        return Ok(());
    }

    // The new script is checked before anything is written.
    let candidate = root.path(&format!("{}.new", paths::FIREWALL_SCRIPT));
    if let Some(c) = &script {
        fsutil::write_atomic(&candidate, c.new.as_bytes(), 0o644)
            .map_err(|e| format!("{}: {e}", candidate.display()))?;
        let checked = ctx.runner.run_ok(
            nft,
            &["-c", "-f", &format!("{}.new", paths::FIREWALL_SCRIPT)],
        );
        if let Err(e) = checked {
            let _ = fs::remove_file(&candidate);
            return Err(format!(
                "the new firewall script does not load, so {} was kept: {e}",
                paths::FIREWALL_SCRIPT
            ));
        }
    }

    let mut written: Vec<&Change> = Vec::new();
    let result = (|| {
        if let Some(c) = &script {
            fsutil::rename_durable(&candidate, &c.path)
                .map_err(|e| format!("{}: {e}", c.path.display()))?;
            written.push(c);
        }
        for (_, c) in &unit_changes {
            fsutil::write_atomic(&c.path, c.new.as_bytes(), 0o644)
                .map_err(|e| format!("{}: {e}", c.path.display()))?;
            written.push(c);
        }
        apply(ctx, nft, script.is_some(), &unit_changes)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&candidate);
        for c in written {
            restore(c);
        }
        return Err(e);
    }
    Ok(())
}

/// Reloads systemd and the firewall, and restarts the changed units that
/// are running.
fn apply(
    ctx: &mut Ctx,
    nft: &str,
    script: bool,
    unit_changes: &[(&'static str, Change)],
) -> Result<(), String> {
    let r: &mut dyn Runner = &mut *ctx.runner;
    if script {
        sulam_core::outln!("Updated {}; loading it.", paths::FIREWALL_SCRIPT);
    }
    if !unit_changes.is_empty() {
        r.run_ok("systemctl", &["daemon-reload"])?;
    }
    let firewall_unit = unit_changes.iter().any(|(n, _)| *n == units::FIREWALL);
    if firewall_unit {
        sulam_core::outln!("Updated {}; loading the firewall again.", units::FIREWALL);
    }
    if script || firewall_unit {
        // A reload replaces table inet sulam in one transaction, with no
        // moment without it; a firewall that is not running is started.
        r.run_ok("systemctl", &["reload-or-restart", units::FIREWALL])?;
        r.run_ok(nft, &["list", "table", "inet", "sulam"])?;
    }
    // With the services whose program changed, once each; step 10
    // restarts the control server itself when it runs in this run.
    let changed: Vec<&str> = unit_changes
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| *n != units::FIREWALL)
        .collect();
    super::restart::run(ctx, &changed)
}

/// The change to `path` if `new` differs from what is there.
fn changed(path: PathBuf, new: String) -> Result<Option<Change>, String> {
    let old = match fs::read(&path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    if old.as_deref() == Some(new.as_bytes()) {
        return Ok(None);
    }
    Ok(Some(Change { path, new, old }))
}

/// Puts back what was at `c.path` before (or removes a file that was not
/// there). Best effort: the error being reported is the first one.
fn restore(c: &Change) {
    let _ = match &c.old {
        Some(b) => fsutil::write_atomic(&c.path, b, 0o644),
        None => fs::remove_file(&c.path),
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::TestDir;
    use crate::runner::{Output, Script};
    use crate::state::State;
    use crate::system::tests::{fake_nft, me_passwd};
    use std::os::unix::fs::MetadataExt;
    use sulam_core::Network;

    /// Answers like a server where Sulam's user and group exist and every
    /// command succeeds.
    fn installed(cmd: &str) -> Output {
        match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.starts_with("getent passwd sulam-") => {
                Output::code(0, &crate::seller::testing::me_passwd_of(c))
            }
            _ => Output::code(0, ""),
        }
    }

    /// A server where step 2 ran, and a state with `done` recorded.
    fn set_up(tag: &str, role: Role, done: &[Step]) -> (TestDir, State) {
        let t = TestDir::new(tag);
        fake_nft(&t);
        let root = t.root();
        let mut state = State::new(role, Network::Sepolia, None);
        let mut r = Script::new(installed);
        super::super::run(&mut Ctx::for_test(&root, state.clone(), &mut r)).unwrap();
        for s in done {
            state.mark_done(*s);
        }
        (t, state)
    }

    fn reapply_with(t: &TestDir, state: &State, r: &mut Script) -> Result<(), String> {
        let root = t.root();
        reapply(&mut Ctx::for_test(&root, state.clone(), r))
    }

    fn unit_path(t: &TestDir, name: &str) -> PathBuf {
        t.root().path(&format!("{}/{name}", paths::UNIT_DIR))
    }

    /// Makes a file look as an older installer wrote it.
    fn age(path: &PathBuf, from: &str, to: &str) -> String {
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains(from), "{}", path.display());
        let old = text.replace(from, to);
        fs::write(path, &old).unwrap();
        old
    }

    /// The commands that change something (not the user and group lookups).
    fn effects(r: &Script) -> Vec<&String> {
        r.calls
            .iter()
            .filter(|c| !c.starts_with("getent"))
            .collect()
    }

    #[test]
    fn nothing_changed_writes_reloads_and_restarts_nothing() {
        let (t, state) = set_up("reapply-same", Role::All, Step::for_role(Role::All));
        let root = t.root();
        let mut files: Vec<PathBuf> = role_units(Role::All, "/usr/sbin/nft")
            .into_iter()
            .map(|(n, _)| unit_path(&t, n))
            .collect();
        files.push(root.path(paths::FIREWALL_SCRIPT));
        let inodes = || {
            files
                .iter()
                .map(|p| fs::metadata(p).unwrap().ino())
                .collect::<Vec<_>>()
        };
        let before = inodes();
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert!(effects(&r).is_empty(), "{:?}", r.calls);
        // Not even rewritten with the same content.
        assert_eq!(before, inodes());
    }

    #[test]
    fn a_changed_unit_is_written_reloaded_and_only_it_restarted() {
        let (t, state) = set_up("reapply-unit", Role::Node, &[Step::Download, Step::System]);
        let node = unit_path(&t, units::NODE);
        let new = fs::read_to_string(&node).unwrap();
        age(&node, "Group=sulam-node", "Group=sulam");
        // An install from before the group existed gets it first.
        let mut r = Script::new(|cmd| match cmd {
            "getent group sulam-node" => Output::code(2, ""),
            c => installed(c),
        });
        reapply_with(&t, &state, &mut r).unwrap();
        assert_eq!(fs::read_to_string(&node).unwrap(), new);
        assert_eq!(
            effects(&r),
            [
                "groupadd --system sulam-node",
                "systemctl daemon-reload",
                "systemctl try-restart sulam-node.service",
            ]
        );
    }

    #[test]
    fn a_changed_firewall_script_is_checked_then_loaded() {
        let (t, state) = set_up("reapply-nft", Role::Node, &[Step::Download, Step::System]);
        let root = t.root();
        let script = root.path(paths::FIREWALL_SCRIPT);
        let new = fs::read_to_string(&script).unwrap();
        age(&script, "fib daddr type local", "ip daddr 192.0.2.1");
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert_eq!(fs::read_to_string(&script).unwrap(), new);
        assert!(!root.path("/etc/sulam/firewall.nft.new").exists());
        assert_eq!(
            effects(&r),
            [
                "/usr/sbin/nft -c -f /etc/sulam/firewall.nft.new",
                "systemctl reload-or-restart sulam-firewall.service",
                "/usr/sbin/nft list table inet sulam",
            ]
        );
        for c in &r.calls {
            assert!(!c.contains("flush") && !c.contains("ruleset"), "{c}");
        }
    }

    #[test]
    fn a_script_that_fails_its_check_is_not_used() {
        let (t, state) = set_up(
            "reapply-badnft",
            Role::Node,
            &[Step::Download, Step::System],
        );
        let root = t.root();
        let script = root.path(paths::FIREWALL_SCRIPT);
        let old_script = age(&script, "fib daddr type local", "ip daddr 192.0.2.1");
        let node = unit_path(&t, units::NODE);
        let old_unit = age(&node, "Group=sulam-node", "Group=sulam");
        let mut r = Script::new(|cmd| match cmd {
            c if c.contains("nft -c") => Output {
                code: Some(1),
                stdout: String::new(),
                stderr: "Error: syntax error".into(),
            },
            c => installed(c),
        });
        let e = reapply_with(&t, &state, &mut r).unwrap_err();
        assert!(e.contains("/etc/sulam/firewall.nft was kept"), "{e}");
        assert!(e.contains("syntax error"), "{e}");
        // Nothing written, nothing reloaded.
        assert_eq!(fs::read_to_string(&script).unwrap(), old_script);
        assert_eq!(fs::read_to_string(&node).unwrap(), old_unit);
        assert!(!root.path("/etc/sulam/firewall.nft.new").exists());
        assert!(!r.calls.iter().any(|c| c.starts_with("systemctl")));
    }

    #[test]
    fn a_failed_restart_puts_the_old_files_back() {
        let (t, state) = set_up(
            "reapply-rollback",
            Role::Node,
            &[Step::Download, Step::System],
        );
        let root = t.root();
        let script = root.path(paths::FIREWALL_SCRIPT);
        let old_script = age(&script, "fib daddr type local", "ip daddr 192.0.2.1");
        let node = unit_path(&t, units::NODE);
        let old_unit = age(&node, "Group=sulam-node", "Group=sulam");
        let mut r = Script::new(|cmd| match cmd {
            "systemctl try-restart sulam-node.service" => Output::code(1, ""),
            c => installed(c),
        });
        let e = reapply_with(&t, &state, &mut r).unwrap_err();
        assert!(e.contains("try-restart sulam-node.service"), "{e}");
        assert_eq!(fs::read_to_string(&script).unwrap(), old_script);
        assert_eq!(fs::read_to_string(&node).unwrap(), old_unit);
        // So the next run does it again.
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert!(
            r.calls
                .iter()
                .any(|c| c == "systemctl try-restart sulam-node.service")
        );
    }

    #[test]
    fn the_control_server_waits_for_step_10_when_it_runs() {
        // Step 10 runs in this run (plans changed): it restarts sulam-control.
        let not_10: Vec<Step> = Step::for_role(Role::All)
            .iter()
            .copied()
            .filter(|s| !matches!(s, Step::Start | Step::Done))
            .collect();
        let (t, state) = set_up("reapply-control-10", Role::All, &not_10);
        age(&unit_path(&t, units::CONTROL), "KillMode=mixed\n", "");
        age(
            &unit_path(&t, units::NODE),
            "Group=sulam-node",
            "Group=sulam",
        );
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert_eq!(
            effects(&r),
            [
                "systemctl daemon-reload",
                "systemctl try-restart sulam-node.service",
            ]
        );

        // Everything done: restarted here, if it is running.
        let (t, state) = set_up("reapply-control", Role::All, Step::for_role(Role::All));
        age(&unit_path(&t, units::CONTROL), "KillMode=mixed\n", "");
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert_eq!(
            effects(&r),
            [
                "systemctl daemon-reload",
                "systemctl try-restart sulam-control.service",
            ]
        );
    }

    #[test]
    fn a_changed_unit_and_program_restart_the_service_once() {
        let (t, mut state) = set_up("reapply-program", Role::All, Step::for_role(Role::All));
        state.restarts = vec![units::NODE.into(), units::CONTROL.into()];
        age(
            &unit_path(&t, units::NODE),
            "Group=sulam-node",
            "Group=sulam",
        );
        let root = t.root();
        let mut r = Script::new(installed);
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        reapply(&mut ctx).unwrap();
        // The pass after reapply finds nothing left to restart.
        crate::system::restart::pending(&mut ctx).unwrap();
        assert!(ctx.state.restarts.is_empty());
        drop(ctx);
        assert_eq!(
            effects(&r),
            [
                "systemctl daemon-reload",
                "systemctl try-restart sulam-node.service",
                "systemctl try-restart sulam-control.service",
            ]
        );
    }

    #[test]
    fn a_changed_control_unit_and_program_wait_for_step_10() {
        let not_10: Vec<Step> = Step::for_role(Role::All)
            .iter()
            .copied()
            .filter(|s| !matches!(s, Step::Start | Step::Done))
            .collect();
        let (t, mut state) = set_up("reapply-program-10", Role::All, &not_10);
        state.restarts = vec![units::CONTROL.into()];
        age(&unit_path(&t, units::CONTROL), "KillMode=mixed\n", "");
        let root = t.root();
        let mut r = Script::new(installed);
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        reapply(&mut ctx).unwrap();
        crate::system::restart::pending(&mut ctx).unwrap();
        // Left for step 10, which takes it out when it restarts it.
        assert_eq!(ctx.state.restarts, [units::CONTROL]);
        drop(ctx);
        assert_eq!(effects(&r), ["systemctl daemon-reload"]);
    }

    #[test]
    fn a_changed_firewall_unit_reloads_systemd_then_the_firewall() {
        let (t, state) = set_up(
            "reapply-fwunit",
            Role::Control,
            Step::for_role(Role::Control),
        );
        age(
            &unit_path(&t, units::FIREWALL),
            "PartOf=nftables.service\n",
            "",
        );
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert_eq!(
            effects(&r),
            [
                "systemctl daemon-reload",
                "systemctl reload-or-restart sulam-firewall.service",
                "/usr/sbin/nft list table inet sulam",
            ]
        );
    }

    #[test]
    fn before_step_2_is_done_nothing_is_applied() {
        let t = TestDir::new("reapply-early");
        fake_nft(&t);
        let mut state = State::new(Role::Node, Network::Sepolia, None);
        state.mark_done(Step::Download);
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert!(r.calls.is_empty(), "{:?}", r.calls);
        assert!(!t.root().path(paths::FIREWALL_SCRIPT).exists());
    }

    #[test]
    fn manuals_are_installed_and_refreshed_without_service_changes() {
        for role in [Role::Control, Role::Node, Role::All] {
            let (t, state) = set_up("manuals", role, &[Step::Download, Step::System]);
            let dir = t.root().path("/usr/local/share/man");
            for locale in ["man8", "zh_CN/man8"] {
                for cmd in ["sulam", "sulam-control", "sulam-node"] {
                    let path = dir.join(locale).join(format!("{cmd}.8"));
                    assert_eq!(fsutil::mode_of(&path).unwrap(), 0o644);
                    let text = fs::read_to_string(path).unwrap();
                    assert!(text.contains(&format!(".TH {} 8 ", cmd.to_uppercase())));
                }
            }
            let missing = dir.join("man8/sulam.8");
            let outdated = dir.join("zh_CN/man8/sulam-node.8");
            let other = dir.join("man8/sulam-control.8");
            let keep = dir.join("zh_CN/man8/sulam.8");
            let inode = fs::metadata(&keep).unwrap().ino();
            fs::remove_file(&missing).unwrap();
            let expected = fs::read_to_string(&outdated).unwrap();
            age(&outdated, "运行代理节点", "旧版");
            fs::write(&other, "local manual").unwrap();
            let mut r = Script::new(installed);
            reapply_with(&t, &state, &mut r).unwrap();
            assert!(missing.is_file());
            assert_eq!(fs::read_to_string(outdated).unwrap(), expected);
            assert_eq!(fs::read_to_string(other).unwrap(), "local manual");
            assert_eq!(fs::metadata(keep).unwrap().ino(), inode);
            assert!(effects(&r).is_empty());
        }
    }

    #[test]
    fn a_finished_install_gets_its_missing_links() {
        // An install from before the links: they are made, and nothing
        // else is written or restarted.
        let (t, state) = set_up("reapply-links", Role::All, Step::for_role(Role::All));
        let at = t.root().path("/usr/local/bin/sulam-control");
        fs::remove_file(&at).unwrap();
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert_eq!(
            fs::read_link(&at).unwrap(),
            std::path::Path::new("/opt/sulam/bin/sulam-control")
        );
        assert!(effects(&r).is_empty(), "{:?}", r.calls);

        // Something else at the path stops the run before any file changes.
        fs::remove_file(&at).unwrap();
        fs::write(&at, b"mine").unwrap();
        let node = unit_path(&t, units::NODE);
        let old_unit = age(&node, "Group=sulam-node", "Group=sulam");
        let mut r = Script::new(installed);
        let e = reapply_with(&t, &state, &mut r).unwrap_err();
        assert!(e.contains("is not Sulam's link"), "{e}");
        assert_eq!(fs::read(&at).unwrap(), b"mine");
        assert_eq!(fs::read_to_string(&node).unwrap(), old_unit);
        assert!(effects(&r).is_empty(), "{:?}", r.calls);
    }

    #[test]
    fn a_finished_install_run_again_picks_up_a_changed_unit() {
        let (t, state) = set_up(
            "reapply-install",
            Role::Node,
            &[Step::Download, Step::System, Step::Start, Step::Done],
        );
        let root = t.root();
        let mut state = state;
        // Step 10 recorded what it wrote: only step 2 is applied again.
        state.start_settings = Some(crate::install::start_settings(
            Role::Node,
            &crate::config::Config::default(),
        ));
        state.save(&root.path(paths::STATE)).unwrap();
        age(
            &unit_path(&t, units::NODE),
            "Group=sulam-node",
            "Group=sulam",
        );
        let state = crate::install::prepare(&crate::install::Start::Resume { config: None }, &root)
            .unwrap();
        let mut r = Script::new(installed);
        crate::install::run(state, &root, &mut r, reapply, |s, _| {
            panic!("{s} ran again")
        })
        .unwrap();
        assert!(
            r.calls
                .iter()
                .any(|c| c == "systemctl try-restart sulam-node.service"),
            "{:?}",
            r.calls
        );
    }

    /// An install from before the seller-key helper: its data root and
    /// Eravon's machine mark where the control server's user kept them, and
    /// a control config that names that data root.
    fn old_eravon(t: &TestDir) {
        let root = t.root();
        let old = root.path(paths::OLD_ERAVON_DATA);
        fs::create_dir_all(old.join("store")).unwrap();
        fs::write(old.join("vault.bin"), b"sealed vault").unwrap();
        fs::write(old.join("store/orders"), b"orders").unwrap();
        std::os::unix::fs::symlink("store/orders", old.join("latest")).unwrap();
        let mark = root.path(paths::OLD_ERAVON_LOCAL).join("share/ERAVON");
        fs::create_dir_all(&mark).unwrap();
        fs::write(mark.join(".eravon-desk.d"), b"desk").unwrap();
        let config = root.path(paths::CONTROL_CONFIG);
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(
            &config,
            r#"{"name": "Shop", "eravon": {"bin": "/opt/sulam/bin/eravon", "data": "/var/lib/sulam/control/eravon", "send": true}}"#,
        )
        .unwrap();
    }

    #[test]
    fn an_old_data_root_moves_to_the_helper_and_the_shop_starts_again() {
        let (t, state) = set_up("reapply-move", Role::All, Step::for_role(Role::All));
        let root = t.root();
        old_eravon(&t);
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert_eq!(
            effects(&r),
            [
                "systemctl is-active --quiet sulam-control.service",
                "systemctl stop sulam-control.service",
                "systemctl enable sulam-eravon.service",
                "systemctl start sulam-eravon.service sulam-control.service",
            ]
        );
        let data = root.path(paths::ERAVON_DATA);
        assert!(!root.path(paths::OLD_ERAVON_DATA).exists());
        assert!(!root.path(paths::OLD_ERAVON_LOCAL).exists());
        assert!(!root.path(paths::ERAVON_MOVE_MARK).exists());
        assert_eq!(fs::read(data.join("vault.bin")).unwrap(), b"sealed vault");
        assert_eq!(fs::read(data.join("store/orders")).unwrap(), b"orders");
        assert_eq!(
            fs::read_link(data.join("latest")).unwrap(),
            std::path::Path::new("store/orders")
        );
        let desk = root
            .path(paths::ERAVON_HOME)
            .join(".local/share/ERAVON/.eravon-desk.d");
        assert_eq!(fs::read(desk).unwrap(), b"desk");
        assert_eq!(
            crate::fsutil::mode_of(&root.path(paths::ERAVON_HOME)).unwrap(),
            0o700
        );
        let config: serde_json::Value =
            serde_json::from_slice(&fs::read(root.path(paths::CONTROL_CONFIG)).unwrap()).unwrap();
        assert_eq!(config["eravon"]["data"], paths::ERAVON_DATA);
        assert_eq!(config["eravon"]["helper_socket"], paths::ERAVON_SOCKET);
        // The rest is kept as it was.
        assert_eq!(config["name"], "Shop");
        assert_eq!(config["eravon"]["send"], true);
        assert_eq!(
            crate::fsutil::mode_of(&root.path(paths::CONTROL_CONFIG)).unwrap(),
            0o640
        );

        // Moved: a later run has nothing to do.
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert!(effects(&r).is_empty(), "{:?}", r.calls);
    }

    #[test]
    fn a_move_cut_off_is_finished_by_the_next_run() {
        let (t, state) = set_up(
            "reapply-move-cut",
            Role::Control,
            Step::for_role(Role::Control),
        );
        let root = t.root();
        old_eravon(&t);
        // Cut off after the data root moved, before the machine mark did.
        fs::write(root.path(paths::ERAVON_MOVE_MARK), "running\n").unwrap();
        fs::create_dir_all(root.path(paths::ERAVON_HOME)).unwrap();
        fs::rename(
            root.path(paths::OLD_ERAVON_DATA),
            root.path(paths::ERAVON_DATA),
        )
        .unwrap();
        // The control server is stopped now; the mark remembers it ran.
        let mut r = Script::new(|cmd| match cmd {
            "systemctl is-active --quiet sulam-control.service" => Output::code(3, ""),
            c => installed(c),
        });
        reapply_with(&t, &state, &mut r).unwrap();
        assert_eq!(
            effects(&r),
            [
                "systemctl stop sulam-control.service",
                "systemctl enable sulam-eravon.service",
                "systemctl start sulam-eravon.service sulam-control.service",
            ]
        );
        assert!(
            root.path(paths::ERAVON_HOME)
                .join(".local/share/ERAVON/.eravon-desk.d")
                .exists()
        );
        assert!(!root.path(paths::ERAVON_MOVE_MARK).exists());
        let config: serde_json::Value =
            serde_json::from_slice(&fs::read(root.path(paths::CONTROL_CONFIG)).unwrap()).unwrap();
        assert_eq!(config["eravon"]["data"], paths::ERAVON_DATA);
    }

    #[test]
    fn a_stopped_shop_before_step_10_is_moved_and_left_to_step_10() {
        let (t, state) = set_up(
            "reapply-move-early",
            Role::All,
            &[Step::Download, Step::System, Step::Tls, Step::SellerKey],
        );
        let root = t.root();
        old_eravon(&t);
        let mut r = Script::new(|cmd| match cmd {
            "systemctl is-active --quiet sulam-control.service" => Output::code(3, ""),
            c => installed(c),
        });
        reapply_with(&t, &state, &mut r).unwrap();
        assert_eq!(
            effects(&r),
            [
                "systemctl is-active --quiet sulam-control.service",
                "systemctl stop sulam-control.service",
            ]
        );
        assert!(root.path(paths::ERAVON_DATA).join("vault.bin").exists());
        assert!(!root.path(paths::ERAVON_MOVE_MARK).exists());
    }

    #[test]
    fn two_data_roots_stop_the_run_with_nothing_moved() {
        let (t, state) = set_up("reapply-move-two", Role::All, Step::for_role(Role::All));
        let root = t.root();
        old_eravon(&t);
        let data = root.path(paths::ERAVON_DATA);
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("vault.bin"), b"another vault").unwrap();
        let mut r = Script::new(installed);
        let e = reapply_with(&t, &state, &mut r).unwrap_err();
        assert!(e.contains("both"), "{e}");
        assert!(effects(&r).is_empty(), "{:?}", r.calls);
        assert!(root.path(paths::OLD_ERAVON_DATA).join("vault.bin").exists());
        assert_eq!(fs::read(data.join("vault.bin")).unwrap(), b"another vault");
        assert!(!root.path(paths::ERAVON_MOVE_MARK).exists());
    }

    #[test]
    fn a_dry_run_only_says_it_would_move_the_data_root() {
        let (t, state) = set_up("reapply-move-dry", Role::All, Step::for_role(Role::All));
        let root = t.root();
        old_eravon(&t);
        let mut r = crate::runner::DryRun;
        reapply(&mut Ctx::for_test(&root, state, &mut r)).unwrap();
        assert!(root.path(paths::OLD_ERAVON_DATA).join("vault.bin").exists());
        assert!(!root.path(paths::ERAVON_MOVE_MARK).exists());
    }

    /// An install from before the payout had its own user: its status and
    /// lock in the control server's state directory.
    fn old_payout(t: &TestDir) {
        let root = t.root();
        let var = root.path(paths::VAR_CONTROL);
        fs::create_dir_all(&var).unwrap();
        fs::write(var.join("payout.status"), r#"{"pending_withdraws":true}"#).unwrap();
        fs::write(var.join("payout.lock"), "").unwrap();
        let config = root.path(paths::CONTROL_CONFIG);
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(
            &config,
            r#"{"eravon": {"data": "/var/lib/sulam/eravon/eravon", "helper_socket": "/run/sulam-eravon/eravon.sock"}, "payout": {"split": "0xs", "threshold": 5}}"#,
        )
        .unwrap();
    }

    #[test]
    fn the_payout_gets_its_own_folder_with_its_status() {
        let (t, state) = set_up("reapply-payout", Role::All, Step::for_role(Role::All));
        let root = t.root();
        old_payout(&t);
        let mut r = Script::new(|cmd| match cmd {
            "systemctl is-active --quiet sulam-payout.service" => Output::code(3, ""),
            c => installed(c),
        });
        reapply_with(&t, &state, &mut r).unwrap();
        assert_eq!(
            effects(&r),
            ["systemctl is-active --quiet sulam-payout.service"]
        );
        let dir = root.path(paths::PAYOUT_DIR);
        assert_eq!(crate::fsutil::mode_of(&dir).unwrap(), 0o750);
        let status = dir.join("payout.status");
        assert_eq!(
            fs::read_to_string(&status).unwrap(),
            r#"{"pending_withdraws":true}"#
        );
        assert_eq!(crate::fsutil::mode_of(&status).unwrap(), 0o640);
        assert!(!root.path(paths::VAR_CONTROL).join("payout.status").exists());
        assert!(!root.path(paths::VAR_CONTROL).join("payout.lock").exists());
        let config: serde_json::Value =
            serde_json::from_slice(&fs::read(root.path(paths::CONTROL_CONFIG)).unwrap()).unwrap();
        assert_eq!(config["payout"]["dir"], paths::PAYOUT_DIR);
        assert_eq!(config["payout"]["threshold"], 5);

        // Done: a later run asks nothing.
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert!(effects(&r).is_empty(), "{:?}", r.calls);
    }

    #[test]
    fn a_running_payout_is_not_moved_under_it() {
        let (t, state) = set_up(
            "reapply-payout-busy",
            Role::Control,
            Step::for_role(Role::Control),
        );
        let root = t.root();
        old_payout(&t);
        let mut r = Script::new(installed);
        let e = reapply_with(&t, &state, &mut r).unwrap_err();
        assert!(e.contains("payout is running"), "{e}");
        assert!(root.path(paths::VAR_CONTROL).join("payout.status").exists());
        assert!(!root.path(paths::PAYOUT_DIR).exists());
    }

    #[test]
    fn without_a_payout_in_the_config_nothing_moves() {
        let (t, state) = set_up("reapply-payout-none", Role::All, Step::for_role(Role::All));
        let root = t.root();
        old_payout(&t);
        let config = root.path(paths::CONTROL_CONFIG);
        fs::write(&config, r#"{"eravon": {"data": "/var/lib/sulam/eravon/eravon", "helper_socket": "/run/sulam-eravon/eravon.sock"}, "payout": null}"#).unwrap();
        let mut r = Script::new(installed);
        reapply_with(&t, &state, &mut r).unwrap();
        assert!(effects(&r).is_empty(), "{:?}", r.calls);
        assert!(!root.path(paths::PAYOUT_DIR).exists());
    }

    /// An install from before the seller-key helper and before step 10
    /// recorded its settings: one `--resume` moves the data root and the
    /// payout's status, then runs steps 10 and 11 again, which start the
    /// helper and the control server themselves.
    #[test]
    fn a_resume_moves_the_data_root_and_runs_steps_10_and_11_again() {
        let (t, state) = set_up(
            "reapply-move-resume",
            Role::Control,
            Step::for_role(Role::Control),
        );
        let root = t.root();
        old_eravon(&t);
        old_payout(&t);
        // old_payout wrote a config already pointed at the helper; an old
        // install's names the old data root.
        let config = root.path(paths::CONTROL_CONFIG);
        let text = fs::read_to_string(&config)
            .unwrap()
            .replace(
                "/var/lib/sulam/eravon/eravon",
                "/var/lib/sulam/control/eravon",
            )
            .replace(", \"helper_socket\": \"/run/sulam-eravon/eravon.sock\"", "");
        fs::write(&config, text).unwrap();
        assert!(state.start_settings.is_none());
        state.save(&root.path(paths::STATE)).unwrap();
        let state = crate::install::prepare(&crate::install::Start::Resume { config: None }, &root)
            .unwrap();
        let mut r = Script::new(|cmd| match cmd {
            "systemctl is-active --quiet sulam-payout.service" => Output::code(3, ""),
            c => installed(c),
        });
        let mut ran = Vec::new();
        crate::install::run(state, &root, &mut r, reapply, |s, ctx| {
            // Step 10 finds the move done.
            assert!(!ctx.root.path(paths::ERAVON_MOVE_MARK).exists());
            assert!(ctx.root.path(paths::ERAVON_DATA).join("vault.bin").exists());
            ran.push(s);
            Ok(())
        })
        .unwrap();
        // Step 9 too here: this test's state has no plan published.
        assert!(ran.ends_with(&[Step::Start, Step::Done]), "{ran:?}");
        // Stopped for the move; step 10, not the move, starts them again.
        assert!(
            r.calls
                .iter()
                .any(|c| c == "systemctl stop sulam-control.service")
        );
        assert!(
            !r.calls
                .iter()
                .any(|c| c.starts_with("systemctl enable") || c.starts_with("systemctl start"))
        );
        let config: serde_json::Value =
            serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
        assert_eq!(config["eravon"]["data"], paths::ERAVON_DATA);
        assert_eq!(config["eravon"]["helper_socket"], paths::ERAVON_SOCKET);
        assert_eq!(config["payout"]["dir"], paths::PAYOUT_DIR);
        assert!(root.path(paths::PAYOUT_DIR).join("payout.status").exists());
        assert!(
            root.path(paths::ERAVON_HOME)
                .join(".local/share/ERAVON/.eravon-desk.d")
                .exists()
        );
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert!(saved.start_settings.is_some());
    }
}
