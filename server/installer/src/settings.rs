//! The settings file (`--config sulam.toml`) of an install that started
//! without one (docs/design/installer.md, "Setup flow"): it can be given on
//! a later run.

use std::path::Path;

use crate::config::Config;
use crate::install::absolute;
use crate::state::State;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::TestDir;
    use crate::install::{Ctx, Start, prepare, run, start_settings};
    use crate::paths;
    use crate::preflight::Role;
    use crate::runner::DryRun;
    use crate::state::Step;
    use std::path::PathBuf;
    use sulam_core::{Network, Token};

    const TOML: &str = "[control]\nrpc_urls = [\"https://rpc.example.org\"]\n\n[[plans]]\n\
                        id = \"p1\"\ntitle = \"t\"\ngb = 1\ndays = 30\nprice = \"5\"\n";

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
}
