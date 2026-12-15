//! `sulam install`: runs the setup steps in order and records each one in the
//! install state, so `sulam install --resume` continues from the first step
//! not done (docs/design/installer.md, "Setup flow").
//!
//! Every step is safe to run again after a failure part-way: it checks what
//! is already in place and only does what is missing.

use std::path::{Path, PathBuf};

use sulam_core::Network;

use crate::config::Config;
use crate::download;
use crate::paths::{self, Root};
use crate::preflight::Role;
use crate::runner::Runner;
use crate::seller;
use crate::service;
use crate::state::{State, Step};
use crate::system;
use crate::term::{Term, Tty};
use crate::tls;

/// How the install was started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    Fresh {
        role: Role,
        network: Network,
        config: Option<PathBuf>,
    },
    Resume,
}

/// What every step gets.
pub struct Ctx<'a> {
    pub root: &'a Root,
    pub runner: &'a mut dyn Runner,
    pub config: Config,
    pub state: State,
    state_path: PathBuf,
    /// The operator's terminal.
    pub term: Box<dyn Term>,
    /// The `eravon` program; `None` is the one step 1 installed. Tests
    /// point it at `tests/fake-eravon`.
    pub eravon_bin: Option<PathBuf>,
}

impl<'a> Ctx<'a> {
    #[cfg(test)]
    pub fn for_test(root: &'a Root, state: State, runner: &'a mut dyn Runner) -> Ctx<'a> {
        Ctx {
            root,
            runner,
            config: Config::default(),
            state,
            state_path: root.path(paths::STATE),
            term: Box::new(crate::term::Scripted::none()),
            eravon_bin: None,
        }
    }

    /// Writes the state now, e.g. after each program a step installs.
    pub fn save(&self) -> Result<(), String> {
        self.state.save(&self.state_path)
    }
}

/// Finds the state to work on: a new one, or the recorded one for `--resume`.
/// Writes nothing; the state is first written once preflight has passed.
pub fn prepare(start: &Start, root: &Root) -> Result<State, String> {
    let path = root.path(paths::STATE);
    let recorded = State::load(&path)?;
    match (start, recorded) {
        (Start::Resume, Some(s)) => Ok(s),
        (Start::Resume, None) => Err(format!(
            "nothing to resume: {} does not exist; start with `sulam install --role …`",
            path.display()
        )),
        (
            Start::Fresh {
                role,
                network,
                config,
            },
            recorded,
        ) => {
            let config = config.as_deref().map(absolute).transpose()?;
            match recorded {
                None => Ok(State::new(*role, *network, config)),
                // The same install again: carry on where it stopped.
                Some(s) if s.role() == *role && s.network() == *network && s.config == config => {
                    Ok(s)
                }
                Some(s) => Err(format!(
                    "an install for role {} on {} is already recorded in {}; \
                     run `sulam install --resume` to continue it",
                    s.role().name(),
                    s.network().name(),
                    path.display()
                )),
            }
        }
    }
}

fn absolute(p: &Path) -> Result<PathBuf, String> {
    p.canonicalize()
        .map_err(|e| format!("cannot read {}: {e}", p.display()))
}

/// Runs the role's steps that are not done yet. `steps` runs one step; it is
/// a parameter so tests can run the loop with stand-in steps.
pub fn run(
    state: State,
    root: &Root,
    runner: &mut dyn Runner,
    mut steps: impl FnMut(Step, &mut Ctx) -> Result<(), String>,
) -> Result<(), String> {
    let config = Config::load(state.config.as_deref())?;
    let mut ctx = Ctx {
        root,
        runner,
        config,
        state,
        state_path: root.path(paths::STATE),
        term: Box::new(Tty),
        eravon_bin: None,
    };
    // A state from before [[plans]] holds its one plan without an id.
    if ctx.state.seller.migrate_plans(&ctx.config)? {
        println!("The install state now records plans by id.");
    }
    ctx.save()?;
    for &step in Step::for_role(ctx.state.role()) {
        if ctx.state.is_done(step) {
            println!("{step}: done earlier.");
            continue;
        }
        println!("{step}");
        steps(step, &mut ctx).map_err(|e| {
            format!("{step} failed: {e}\nFix the cause, then run `sulam install --resume`.")
        })?;
        ctx.state.mark_done(step);
        ctx.save()?;
        println!("{step}: done.");
    }
    Ok(())
}

/// The real steps.
pub fn step(step: Step, ctx: &mut Ctx) -> Result<(), String> {
    match step {
        Step::Download => download::run(ctx),
        Step::System => system::run(ctx),
        Step::Tls => tls::run(ctx),
        Step::SellerKey => seller::key::run(ctx),
        Step::Funding => seller::funding::run(ctx),
        Step::Split => seller::split::run(ctx),
        Step::Opening => seller::opening::run(ctx),
        Step::Judges => seller::judges::run(ctx),
        Step::Plan => seller::plan::run(ctx),
        Step::Start => service::start(ctx),
        Step::Done => service::done(ctx),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::TestDir;
    use crate::runner::DryRun;

    fn fresh(role: Role) -> Start {
        Start::Fresh {
            role,
            network: Network::Sepolia,
            config: None,
        }
    }

    #[test]
    fn resume_needs_a_recorded_install() {
        let t = TestDir::new("install-resume-none");
        let e = prepare(&Start::Resume, &t.root()).unwrap_err();
        assert!(e.contains("nothing to resume"), "{e}");
    }

    #[test]
    fn a_failed_step_is_retried_on_resume_and_done_steps_are_skipped() {
        let t = TestDir::new("install-resume");
        let root = t.root();

        // First run: step 2 fails part-way.
        let mut ran = Vec::new();
        let state = prepare(&fresh(Role::All), &root).unwrap();
        let e = run(state, &root, &mut DryRun, |s, _| {
            ran.push(s);
            if s == Step::System {
                Err("nft is missing".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert!(e.contains("Step 2 (System) failed: nft is missing"), "{e}");
        assert!(e.contains("--resume"));
        assert_eq!(ran, [Step::Download, Step::System]);

        // --resume starts at step 2.
        let state = prepare(&Start::Resume, &root).unwrap();
        assert_eq!(state.done, [Step::Download]);
        assert_eq!(state.next_step(), Some(Step::System));
        let mut ran = Vec::new();
        run(state, &root, &mut DryRun, |s, _| {
            ran.push(s);
            Ok(())
        })
        .unwrap();
        assert_eq!(ran[..2], [Step::System, Step::Tls]);
        assert_eq!(ran.len(), 10);
        assert_eq!(ran.last(), Some(&Step::Done));

        // Once everything is done, running again does nothing.
        let state = prepare(&fresh(Role::All), &root).unwrap();
        run(state, &root, &mut DryRun, |s, _| panic!("{s} ran again")).unwrap();
    }

    #[test]
    fn a_state_from_before_plans_had_ids_is_migrated_and_saved() {
        let t = TestDir::new("install-migrate");
        let root = t.root();
        let mut state = prepare(&fresh(Role::All), &root).unwrap();
        state.seller.plan = Some(crate::state::Published {
            product: "x".into(),
            link: "eravon://open?e=OLD".into(),
            terms_hash: "0xold".into(),
        });
        run(state, &root, &mut DryRun, |_, ctx| {
            assert_eq!(ctx.state.seller.plans[0].id, "p100");
            Err("stop".into())
        })
        .unwrap_err();
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert_eq!(saved.seller.plan, None);
        assert_eq!(saved.seller.plans[0].link, "eravon://open?e=OLD");
    }

    #[test]
    fn a_different_install_is_refused_while_one_is_recorded() {
        let t = TestDir::new("install-other");
        let root = t.root();
        let state = prepare(&fresh(Role::Node), &root).unwrap();
        run(state, &root, &mut DryRun, |_, _| Err("stop".into())).unwrap_err();
        let e = prepare(&fresh(Role::All), &root).unwrap_err();
        assert!(
            e.contains("role node on sepolia is already recorded"),
            "{e}"
        );
    }

    #[test]
    fn the_config_path_is_recorded_and_read_again() {
        let t = TestDir::new("install-config");
        let root = t.root();
        let cfg = t.0.join("sulam.toml");
        std::fs::write(&cfg, "[server]\ndomain = \"vpn.example.com\"\n").unwrap();
        let start = Start::Fresh {
            role: Role::Control,
            network: Network::Sepolia,
            config: Some(cfg.clone()),
        };
        let state = prepare(&start, &root).unwrap();
        assert_eq!(
            state.config.as_deref(),
            Some(cfg.canonicalize().unwrap().as_path())
        );
        run(state, &root, &mut DryRun, |_, ctx| {
            assert_eq!(ctx.config.server.domain.as_deref(), Some("vpn.example.com"));
            Err("stop".into())
        })
        .unwrap_err();

        // A config file that has since gone is an error, not a silent default.
        std::fs::remove_file(&cfg).unwrap();
        let state = prepare(&Start::Resume, &root).unwrap();
        let e = run(state, &root, &mut DryRun, |_, _| Ok(())).unwrap_err();
        assert!(e.contains("cannot read"), "{e}");
    }
}
