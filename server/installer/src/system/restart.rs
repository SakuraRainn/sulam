//! Restarts for changed programs (docs/design/installer.md#setup-flow).
//!
//! A running service keeps the program it started with. So when step 1
//! replaces a program in `/opt/sulam/bin` with a different one (a pinned
//! download or a local build from `--binaries`), the service that runs it
//! is restarted once step 2's files are in place: `systemctl try-restart`,
//! which restarts it only if it is running.
//!
//! - `sulam-control` runs in `sulam-control.service` and in
//!   `sulam-eravon.service` (the seller-key helper). Its timers (sanctions
//!   list, payout) start the program afresh each time.
//! - `sulam-node`, `xray` and `hysteria` run in `sulam-node.service`: the
//!   node supervises Xray and Hysteria.
//! - `eravon` needs no restart: the helper starts it anew for each call
//!   (`server/control/src/eravon.rs`). Nor does `sulam`, the installer.
//!
//! Only files this run writes count: a program changed on disk by hand is
//! not looked for. The service is recorded in the install state before
//! the file is replaced, and taken out once restarted, so a failed restart
//! (or a run cut off between the two) is tried again on the next run. The
//! new program stays in place; it is not rolled back.
//!
//! Each service is restarted at most once per run, together with a unit
//! that changed ([`super::reapply`]). When step 10 runs in this run it
//! restarts sulam-control itself, so it is left to step 10.

use crate::install::Ctx;
use crate::state::Step;
use crate::system::units;

/// The services that run `program`, if they need a restart to use a new one.
pub fn units_of(program: &str) -> &'static [&'static str] {
    match program {
        "sulam-control" => &[units::ERAVON, units::CONTROL],
        "sulam-node" | "xray" | "hysteria" => &[units::NODE],
        _ => &[],
    }
}

/// Records that `program` is about to be replaced by a different file, so
/// its services are restarted (now or on a later run). Saves the state.
pub fn note_program(ctx: &mut Ctx, program: &str) -> Result<(), String> {
    let mut changed = false;
    for unit in units_of(program) {
        if !ctx.state.restarts.iter().any(|u| u == unit) {
            ctx.state.restarts.push(unit.to_string());
            changed = true;
        }
    }
    if changed {
        ctx.save()?;
    }
    Ok(())
}

/// Whether step 10 runs in this run (it restarts sulam-control itself).
pub fn step_10_runs(ctx: &Ctx) -> bool {
    Step::for_role(ctx.state.role()).contains(&Step::Start) && !ctx.state.is_done(Step::Start)
}

/// Takes `unit` out of the restarts recorded, once it has been restarted.
pub fn restarted(ctx: &mut Ctx, unit: &str) -> Result<(), String> {
    if ctx.state.restarts.iter().any(|u| u == unit) {
        ctx.state.restarts.retain(|u| u != unit);
        ctx.save()?;
    }
    Ok(())
}

/// Restarts, if running, each service in `changed_units` (whose unit file
/// changed) and each recorded for a changed program, once each. Does
/// nothing before step 2 is done: the services do not exist yet.
pub fn run(ctx: &mut Ctx, changed_units: &[&str]) -> Result<(), String> {
    if !ctx.state.is_done(Step::System) {
        return Ok(());
    }
    let mut todo: Vec<(String, bool, bool)> = Vec::new();
    for u in changed_units {
        let program = ctx.state.restarts.iter().any(|r| r == u);
        todo.push((u.to_string(), true, program));
    }
    for r in &ctx.state.restarts {
        if !todo.iter().any(|(u, _, _)| u == r) {
            todo.push((r.clone(), false, true));
        }
    }
    let step_10 = step_10_runs(ctx);
    for (unit, unit_changed, program_changed) in todo {
        if (unit == units::CONTROL || unit == units::ERAVON) && step_10 {
            sulam_core::outln!("{unit}: step 10 restarts it in this run.");
            continue;
        }
        let why = match (unit_changed, program_changed) {
            (true, true) => "its unit and program changed",
            (true, false) => "its unit changed",
            _ => "its program changed",
        };
        sulam_core::outln!("Restarting {unit} if it is running: {why}.");
        ctx.runner
            .run_ok("systemctl", &["try-restart", &unit])
            .map_err(|e| format!("could not restart {unit}: {e}"))?;
        restarted(ctx, &unit)?;
    }
    Ok(())
}

/// The restart pass of a run: services recorded for a changed program
/// that are not restarted yet (by [`super::reapply`] or an earlier run).
pub fn pending(ctx: &mut Ctx) -> Result<(), String> {
    if ctx.state.restarts.is_empty() {
        return Ok(());
    }
    run(ctx, &[]).map_err(|e| {
        format!(
            "{e}\nThe new program is in place. Fix the cause, then run \
             `sulam install --resume`: it tries the restart again."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::TestDir;
    use crate::preflight::Role;
    use crate::runner::{Output, Script};
    use crate::state::State;
    use sulam_core::Network;

    fn ok(_: &str) -> Output {
        Output::code(0, "")
    }

    fn state(role: Role, done: &[Step], restarts: &[&str]) -> State {
        let mut s = State::new(role, Network::Sepolia, None);
        for d in done {
            s.mark_done(*d);
        }
        s.restarts = restarts.iter().map(|u| u.to_string()).collect();
        s
    }

    #[test]
    fn programs_map_to_the_service_that_runs_them() {
        assert_eq!(units_of("sulam-control"), [units::ERAVON, units::CONTROL]);
        for p in ["sulam-node", "xray", "hysteria"] {
            assert_eq!(units_of(p), [units::NODE], "{p}");
        }
        assert!(units_of("eravon").is_empty());
        assert!(units_of("sulam").is_empty());
    }

    #[test]
    fn a_noted_program_is_saved_once_per_service() {
        let t = TestDir::new("restart-note");
        let root = t.root();
        let mut r = Script::new(ok);
        let mut ctx = Ctx::for_test(&root, state(Role::Node, &[], &[]), &mut r);
        note_program(&mut ctx, "sulam-node").unwrap();
        note_program(&mut ctx, "xray").unwrap();
        note_program(&mut ctx, "eravon").unwrap();
        assert_eq!(ctx.state.restarts, [units::NODE]);
        let saved = State::load(&root.path(crate::paths::STATE))
            .unwrap()
            .unwrap();
        assert_eq!(saved.restarts, [units::NODE]);
    }

    #[test]
    fn a_unit_and_a_program_changed_restart_once() {
        let t = TestDir::new("restart-once");
        let root = t.root();
        let mut r = Script::new(ok);
        let s = state(Role::Node, &[Step::Download, Step::System], &[units::NODE]);
        let mut ctx = Ctx::for_test(&root, s, &mut r);
        run(&mut ctx, &[units::NODE]).unwrap();
        pending(&mut ctx).unwrap();
        assert!(ctx.state.restarts.is_empty());
        drop(ctx);
        assert_eq!(r.calls, ["systemctl try-restart sulam-node.service"]);
    }

    #[test]
    fn nothing_recorded_restarts_nothing() {
        let t = TestDir::new("restart-none");
        let root = t.root();
        let mut r = Script::new(ok);
        let s = state(Role::All, Step::for_role(Role::All), &[]);
        pending(&mut Ctx::for_test(&root, s, &mut r)).unwrap();
        assert!(r.calls.is_empty(), "{:?}", r.calls);
    }

    #[test]
    fn before_step_2_the_restart_waits() {
        let t = TestDir::new("restart-early");
        let root = t.root();
        let mut r = Script::new(ok);
        let s = state(Role::Node, &[Step::Download], &[units::NODE]);
        let mut ctx = Ctx::for_test(&root, s, &mut r);
        pending(&mut ctx).unwrap();
        assert_eq!(ctx.state.restarts, [units::NODE]);
        drop(ctx);
        assert!(r.calls.is_empty(), "{:?}", r.calls);
    }

    #[test]
    fn the_control_server_is_left_to_step_10_when_it_runs() {
        let t = TestDir::new("restart-step10");
        let root = t.root();
        let not_10: Vec<Step> = Step::for_role(Role::All)
            .iter()
            .copied()
            .filter(|s| !matches!(s, Step::Start | Step::Done))
            .collect();
        let mut r = Script::new(ok);
        let s = state(Role::All, &not_10, &[units::CONTROL, units::NODE]);
        let mut ctx = Ctx::for_test(&root, s, &mut r);
        pending(&mut ctx).unwrap();
        // Still recorded: step 10 takes it out when it restarts it.
        assert_eq!(ctx.state.restarts, [units::CONTROL]);
        drop(ctx);
        assert_eq!(r.calls, ["systemctl try-restart sulam-node.service"]);
    }

    #[test]
    fn a_failed_restart_names_the_service_and_is_tried_again() {
        let t = TestDir::new("restart-fail");
        let root = t.root();
        let s = state(
            Role::All,
            Step::for_role(Role::All),
            &[units::CONTROL, units::NODE],
        );
        s.save(&root.path(crate::paths::STATE)).unwrap();
        let mut r = Script::new(|c| match c {
            "systemctl try-restart sulam-control.service" => Output::code(1, ""),
            _ => Output::code(0, ""),
        });
        let mut ctx = Ctx::for_test(&root, s, &mut r);
        let e = pending(&mut ctx).unwrap_err();
        assert!(
            e.starts_with("could not restart sulam-control.service"),
            "{e}"
        );
        assert!(e.contains("--resume"), "{e}");
        drop(ctx);
        let saved = State::load(&root.path(crate::paths::STATE))
            .unwrap()
            .unwrap();
        assert_eq!(saved.restarts, [units::CONTROL, units::NODE]);

        // The next run tries both again.
        let mut r = Script::new(ok);
        let mut ctx = Ctx::for_test(&root, saved, &mut r);
        pending(&mut ctx).unwrap();
        assert!(ctx.state.restarts.is_empty());
        drop(ctx);
        assert_eq!(
            r.calls,
            [
                "systemctl try-restart sulam-control.service",
                "systemctl try-restart sulam-node.service",
            ]
        );
    }
}
