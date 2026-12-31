//! The settings file (`--config sulam.toml`) of an install that started
//! without one (docs/design/installer.md, "Setup flow"): it can be given on
//! a later run, and a run without one says at the start what will need it.

use std::path::Path;

use sulam_core::Network;

use crate::config::Config;
use crate::download::SITE;
use crate::install::absolute;
use crate::preflight::Role;
use crate::state::{State, Step};
use crate::term::Term;

/// Puts the file the owner named into `state`, if it reads. An install keeps
/// one file: another path than the recorded one is refused. Writes nothing;
/// the state is saved once preflight has passed. What finished steps make of
/// the file's settings is checked as for an edited file
/// (`crate::install::run_with`).
pub fn attach(state: &mut State, given: &Path) -> Result<(), String> {
    let given = absolute(given)?;
    match &state.config {
        None => {
            Config::load(Some(&given))?;
            state.config = Some(given);
            Ok(())
        }
        Some(was) if *was == given || was.canonicalize().is_ok_and(|w| w == given) => Ok(()),
        Some(was) => Err(format!(
            "this install uses the settings file {}, and --config names another one, {}. \
             Nothing was changed. Put your settings in {} and leave out --config.",
            was.display(),
            given.display(),
            was.display()
        )),
    }
}

/// What to say at the start of a run that has no settings file and will need
/// one; `None` when there is nothing to say. `resume` is the command that
/// continues this install. Names only settings that no step asks for.
fn notice(state: &State, resume: &str) -> Option<String> {
    // An unattended run lists every missing answer itself.
    if state.config.is_some()
        || state.unattended
        || state.role() == Role::Node
        || state.is_done(Step::Split)
    {
        return None;
    }
    let node = if state.role() == Role::All && state.network() != Network::Sepolia {
        "  - the shop's and the node's own addresses: ip under [server] and under [node] \
         (preflight)\n  \
         - the node's domain and its site: domain, and site or site_target, under [node] \
         (step 10)\n"
    } else {
        ""
    };
    Some(format!(
        "This install has no settings file (sulam.toml). The installer does not ask for these \
         settings, and stops without them:\n{node}  \
         - the donation recipients: [[split.donations]] (step 6)\n  \
         - at least one plan: [[plans]] (step 9)\n\
         An example file is at {SITE}/wiki/install/#config-a\n\
         Give the file now with --config <file>, or later with:\n  \
         {resume} --config <file>"
    ))
}

/// Prints [`notice`], and with `ask` (a run that is not `--resume`) asks on a
/// terminal whether to go on. Before preflight and before anything is written.
pub fn say_if_missing(
    state: &State,
    resume: &str,
    ask: bool,
    term: &mut dyn Term,
) -> Result<(), String> {
    let Some(notice) = notice(state, resume) else {
        return Ok(());
    };
    sulam_core::outln!("{notice}");
    if ask && term.interactive() && !term.yes("Go on without it?") {
        return Err(
            "stopped. Nothing was changed. Write the file, then run the same \
                    command with --config <file>."
                .into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::TestDir;
    use crate::install::{Ctx, Start, prepare, run, start_settings};
    use crate::paths;
    use crate::runner::DryRun;
    use crate::term::Scripted;
    use std::path::PathBuf;
    use sulam_core::Token;

    const TOML: &str = "[control]\nrpc_urls = [\"https://rpc.example.org\"]\n\n[[plans]]\n\
                        id = \"p1\"\ntitle = \"t\"\ngb = 1\ndays = 30\nprice = \"5\"\n";
    const RESUME: &str = "sudo sulam install --resume";

    fn fresh(config: Option<PathBuf>) -> Start {
        Start::Fresh {
            role: Role::All,
            network: Network::Sepolia,
            token: Token::Usdc,
            config,
        }
    }

    fn resume(config: PathBuf) -> Start {
        Start::Resume {
            config: Some(config),
        }
    }

    /// An install recorded in `t` with `config`, steps 1–5 done; answers the
    /// state file's path.
    fn recorded(t: &TestDir, config: Option<PathBuf>) -> PathBuf {
        let mut s = State::new(Role::All, Network::Sepolia, config);
        for &step in &Step::for_role(Role::All)[..5] {
            s.mark_done(step);
        }
        let path = t.root().path(paths::STATE);
        s.save(&path).unwrap();
        path
    }

    fn file(t: &TestDir, name: &str, text: &str) -> PathBuf {
        let p = t.0.join(name);
        std::fs::write(&p, text).unwrap();
        p.canonicalize().unwrap()
    }

    fn no_reapply(_: &mut Ctx) -> Result<(), String> {
        Ok(())
    }

    /// With `--resume` and with the first command again: the file is
    /// recorded when the run starts its steps, not before.
    #[test]
    fn a_file_given_late_is_recorded_and_the_done_steps_stay_done() {
        for again in [resume as fn(PathBuf) -> Start, |f| fresh(Some(f))] {
            let t = TestDir::new("settings-attach");
            let root = t.root();
            let path = recorded(&t, None);
            let before = std::fs::read(&path).unwrap();
            let f = file(&t, "sulam.toml", TOML);

            let state = prepare(&again(f.clone()), &root).unwrap();
            assert_eq!(state.config.as_ref(), Some(&f));
            assert_eq!(std::fs::read(&path).unwrap(), before, "written too early");

            let mut ran = Vec::new();
            run(state, &root, &mut DryRun, no_reapply, |s, ctx| {
                assert_eq!(ctx.config.control.rpc_urls.len(), 1);
                ran.push(s);
                Err("stop".into())
            })
            .unwrap_err();
            assert_eq!(ran, [Step::Split]);
            let saved = State::load(&path).unwrap().unwrap();
            assert_eq!(saved.config.as_ref(), Some(&f));
            // Later runs need no --config, and take the same one.
            let later = prepare(&Start::Resume { config: None }, &root).unwrap();
            assert_eq!(later.config, Some(f.clone()));
            for same in [resume(f.clone()), fresh(Some(f.clone()))] {
                assert_eq!(prepare(&same, &root).unwrap(), later);
            }
        }
    }

    #[test]
    fn another_file_than_the_recorded_one_is_refused() {
        let t = TestDir::new("settings-other");
        let root = t.root();
        let was = file(&t, "sulam.toml", TOML);
        let other = file(&t, "other.toml", TOML);
        let path = recorded(&t, Some(was.clone()));
        let before = std::fs::read(&path).unwrap();
        for start in [resume(other.clone()), fresh(Some(other.clone()))] {
            let e = prepare(&start, &root).unwrap_err();
            assert!(
                e.contains(&format!("uses the settings file {}", was.display())),
                "{e}"
            );
            assert!(e.contains("Nothing was changed"), "{e}");
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
        // Without --config the first command is refused as before.
        let e = prepare(&fresh(None), &root).unwrap_err();
        assert!(e.contains("already recorded"), "{e}");
    }

    #[test]
    fn a_file_that_does_not_read_changes_nothing() {
        let t = TestDir::new("settings-bad");
        let root = t.root();
        let path = recorded(&t, None);
        let before = std::fs::read(&path).unwrap();
        let bad = file(&t, "bad.toml", "[server\n");
        for f in [bad, t.0.join("absent.toml")] {
            for start in [resume(f.clone()), fresh(Some(f.clone()))] {
                let e = prepare(&start, &root).unwrap_err();
                assert!(e.contains(&f.display().to_string()), "{e}");
                assert_eq!(std::fs::read(&path).unwrap(), before);
            }
        }
    }

    /// Another role is another install: the file is not attached to it.
    #[test]
    fn the_first_command_for_another_role_is_still_refused() {
        let t = TestDir::new("settings-role");
        recorded(&t, None);
        let start = Start::Fresh {
            role: Role::Control,
            network: Network::Sepolia,
            token: Token::Usdc,
            config: Some(file(&t, "sulam.toml", TOML)),
        };
        let e = prepare(&start, &t.root()).unwrap_err();
        assert!(e.contains("already recorded"), "{e}");
    }

    /// What step 10 wrote without a file is compared with the file, as when
    /// a recorded file is edited.
    #[test]
    fn a_file_given_after_step_10_runs_what_an_edited_one_runs() {
        let t = TestDir::new("settings-finished");
        let root = t.root();
        let path = root.path(paths::STATE);
        let mut s = State::new(Role::All, Network::Sepolia, None);
        for &step in Step::for_role(Role::All) {
            s.mark_done(step);
        }
        // No plan waits to be published, so only step 10's settings differ.
        s.seller.plans_wait = true;
        s.start_settings = Some(start_settings(Role::All, &Config::default()));
        s.save(&path).unwrap();
        let state = prepare(&resume(file(&t, "sulam.toml", TOML)), &root).unwrap();
        let mut ran = Vec::new();
        run(state, &root, &mut DryRun, no_reapply, |s, _| {
            ran.push(s);
            Ok(())
        })
        .unwrap();
        assert_eq!(ran, [Step::Start, Step::Done]);
    }

    #[test]
    fn the_notice_names_what_no_step_asks_for() {
        let s = State::new(Role::Control, Network::Sepolia, None);
        let n = notice(&s, RESUME).unwrap();
        for want in [
            "[[split.donations]]",
            "[[plans]]",
            "https://sulamproject.org/wiki/install/#config-a",
            "sudo sulam install --resume --config <file>",
        ] {
            assert!(n.contains(want), "{want} in {n}");
        }
        // Asked at a prompt, or with a default.
        for asked in ["judges", "contributors", "rpc_urls", "[node]", "[server]"] {
            assert!(!n.contains(asked), "{asked} in {n}");
        }
        // One server on a mainnet needs two addresses and the node's site.
        let n = notice(&State::new(Role::All, Network::Base, None), RESUME).unwrap();
        assert!(n.contains("[server]") && n.contains("site_target"), "{n}");
    }

    #[test]
    fn no_notice_where_no_file_is_needed() {
        let none = |s: &State| assert_eq!(notice(s, RESUME), None);
        none(&State::new(Role::Node, Network::Sepolia, None));
        none(&State::new(
            Role::All,
            Network::Sepolia,
            Some("/root/sulam.toml".into()),
        ));
        let mut s = State::new(Role::All, Network::Sepolia, None);
        s.mark_done(Step::Split);
        none(&s);
        let mut s = State::new(Role::All, Network::Sepolia, None);
        s.unattended = true;
        none(&s);
    }

    #[test]
    fn a_first_run_asks_and_only_a_yes_goes_on() {
        let s = State::new(Role::All, Network::Sepolia, None);
        for (answer, goes_on) in [("y", true), ("n", false), ("", false)] {
            let mut term = Scripted::new(&[answer]);
            let res = say_if_missing(&s, RESUME, true, &mut term);
            assert_eq!(res.is_ok(), goes_on, "{answer:?}");
            assert_eq!(term.seen.borrow().asked, ["Go on without it? [y/N] "]);
            if let Err(e) = res {
                assert!(e.contains("Nothing was changed"), "{e}");
            }
        }
    }

    #[test]
    fn resume_and_a_run_without_a_terminal_ask_nothing() {
        let s = State::new(Role::All, Network::Sepolia, None);
        for (ask, mut term) in [(false, Scripted::new(&[])), (true, Scripted::none())] {
            say_if_missing(&s, RESUME, ask, &mut term).unwrap();
            assert!(term.seen.borrow().asked.is_empty());
        }
    }
}
