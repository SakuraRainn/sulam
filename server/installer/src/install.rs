//! `sulam install`: runs the setup steps in order and records each one in the
//! install state, so `sulam install --resume` continues from the first step
//! not done (docs/design/installer.md, "Setup flow").
//!
//! Every step is safe to run again after a failure part-way: it checks what
//! is already in place and only does what is missing.

use std::path::{Path, PathBuf};

use sulam_core::{Network, Token};

use crate::config::Config;
use crate::download;
use crate::paths::{self, Root};
use crate::preflight::Role;
use crate::runner::Runner;
use crate::seller;
use crate::service;
use crate::settings;
use crate::state::{HandStep, State, Step};
use crate::system;
use crate::term::{Term, Tty};
use crate::tls;

/// Why an install run stopped before all its steps were done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// It failed; the message says why (exit code 1).
    Failed(String),
    /// It waits for the owner, who sends funds and then runs `--resume`;
    /// the message says what to send (exit code 3,
    /// docs/design/unattended.md#funding-is-a-clean-stop).
    Waiting(String),
}

impl Stop {
    /// The process's exit code: 1 failed, 3 waiting for the owner.
    pub fn exit_code(&self) -> u8 {
        match self {
            Stop::Failed(_) => 1,
            Stop::Waiting(_) => 3,
        }
    }
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stop::Failed(m) | Stop::Waiting(m) => f.write_str(m),
        }
    }
}

impl From<String> for Stop {
    fn from(e: String) -> Stop {
        Stop::Failed(e)
    }
}

impl From<&str> for Stop {
    fn from(e: &str) -> Stop {
        Stop::Failed(e.to_string())
    }
}

/// How the install was started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    Fresh {
        role: Role,
        network: Network,
        /// `--token`: what the service is paid in.
        token: Token,
        config: Option<PathBuf>,
    },
    Resume {
        /// The settings file of an install that has none yet.
        config: Option<PathBuf>,
    },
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
    /// `--binaries <dir>`: Sulam's own programs built from source, taken
    /// by step 1 instead of a pinned release (Sepolia only).
    pub binaries: Option<PathBuf>,
    /// `--from-release`: step 1 replaces the local builds an earlier
    /// `--binaries` run installed with the release's own programs.
    pub from_release: bool,
    /// `--join <token>` (`--role node`): the join token step 10 hands to
    /// `sulam-node join` on its stdin. A secret: never saved, printed or
    /// put on a command line.
    pub join: Option<String>,
    /// `--no-record-check` and `--record <file>` (step 1).
    pub record: crate::download::RecordOpts,
}

impl<'a> Ctx<'a> {
    /// The command that continues this install, as the operator can type it.
    pub fn resume_command(&self) -> String {
        let binaries = self.binaries.as_deref();
        crate::again::resume(&crate::again::program(), None, binaries, &self.record)
    }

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
            binaries: None,
            from_release: false,
            join: None,
            record: Default::default(),
        }
    }

    /// A context for `sulam plan` (docs/design/plans.md): the recorded
    /// `state`, with `config` read from its sulam.toml.
    pub fn new(
        root: &'a Root,
        runner: &'a mut dyn Runner,
        config: Config,
        state: State,
        term: Box<dyn Term>,
    ) -> Ctx<'a> {
        Ctx {
            root,
            runner,
            config,
            state,
            state_path: root.path(paths::STATE),
            term,
            eravon_bin: None,
            binaries: None,
            from_release: false,
            join: None,
            record: Default::default(),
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
    let state = prepare_state(start, root)?;
    download::check_local_builds(&state)?;
    Ok(state)
}

fn prepare_state(start: &Start, root: &Root) -> Result<State, String> {
    let path = root.path(paths::STATE);
    let recorded = State::load(&path)?;
    if let (Start::Fresh { network, .. }, Some(s)) = (start, &recorded) {
        let local = s.local_builds();
        if *network != Network::Sepolia && !local.is_empty() {
            return Err(format!(
                "the install recorded in {} runs local builds of {} (--binaries) \
                 and cannot move to {}. {}",
                path.display(),
                local.join(", "),
                network.name(),
                download::SEPOLIA_ONLY
            ));
        }
    }
    match (start, recorded) {
        (Start::Resume { config }, Some(mut s)) => {
            if let Some(file) = config {
                settings::attach(&mut s, file)?;
            }
            Ok(s)
        }
        (Start::Resume { .. }, None) => Err(format!(
            "nothing to resume: {} does not exist; start with `sulam install --role …`",
            path.display()
        )),
        (
            Start::Fresh {
                role,
                network,
                token,
                config,
            },
            recorded,
        ) => {
            match recorded {
                None => {
                    let config = config.as_deref().map(absolute).transpose()?;
                    Ok(State::new(*role, *network, config).paid_in(*token))
                }
                // One token per install (docs/design/chains.md, "One token
                // per install"): like the network, it cannot change.
                Some(s) if s.token() != *token => Err(format!(
                    "the install recorded in {} takes payment in {}; it cannot change to \
                     {}. One install takes one token: a service paid in {} needs a new \
                     install. Run `sulam install --resume` to continue this one.",
                    path.display(),
                    s.token().symbol(),
                    token.symbol(),
                    token.symbol()
                )),
                // The same install again: carry on where it stopped.
                Some(mut s)
                    if s.role() == *role
                        && s.network() == *network
                        && (config.is_some() || s.config.is_none()) =>
                {
                    if let Some(file) = config {
                        settings::attach(&mut s, file)?;
                    }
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

/// Checks `--binaries <dir>` for the install `state` before anything runs:
/// Sepolia only, and a folder that exists. Answers it as an absolute path.
pub fn check_binaries(state: &State, dir: &Path) -> Result<PathBuf, String> {
    if state.network() != Network::Sepolia {
        return Err(download::SEPOLIA_ONLY.into());
    }
    let dir = absolute(dir).map_err(|e| format!("--binaries: {e}"))?;
    if !dir.is_dir() {
        return Err(format!("--binaries: {} is not a folder", dir.display()));
    }
    Ok(dir)
}

pub(crate) fn absolute(p: &Path) -> Result<PathBuf, String> {
    p.canonicalize()
        .map_err(|e| format!("cannot read {}: {e}", p.display()))
}

/// Runs the role's steps that are not done yet. `reapply` applies step 2's
/// files again when step 2 is done ([`system::reapply`]); `steps` runs one
/// step. Both are parameters so tests can run the loop with stand-ins;
/// `sulam install` itself calls [`run_with`]. Step 1's check of the
/// programs on a later run ([`download::refresh`]) is left out here: it
/// has its own tests.
#[cfg(test)]
pub fn run(
    state: State,
    root: &Root,
    runner: &mut dyn Runner,
    reapply: impl FnOnce(&mut Ctx) -> Result<(), String>,
    steps: impl FnMut(Step, &mut Ctx) -> Result<(), String>,
) -> Result<(), String> {
    run_with(
        state,
        root,
        runner,
        (None, false, None, Default::default()),
        |_| Ok(()),
        reapply,
        steps,
    )
    .map_err(|e| e.to_string())
}

/// [`run`] with `--binaries <dir>`, `--from-release`, `--join <token>` and
/// the release record's options (`binaries`, `from_release`, `join`,
/// `record`), and with `refresh`, which checks step 1's programs again on a
/// run after step 1 is done ([`download::refresh`]: newly pinned downloads
/// and changed local builds), as a parameter for tests.
pub fn run_with<E: Into<Stop>>(
    state: State,
    root: &Root,
    runner: &mut dyn Runner,
    (binaries, from_release, join, record): (
        Option<PathBuf>,
        bool,
        Option<String>,
        crate::download::RecordOpts,
    ),
    refresh: impl FnOnce(&mut Ctx) -> Result<(), String>,
    reapply: impl FnOnce(&mut Ctx) -> Result<(), String>,
    mut steps: impl FnMut(Step, &mut Ctx) -> Result<(), E>,
) -> Result<(), Stop> {
    // A `sulam plan` command cut off part-way is finished by itself: steps
    // 9 and 10 would otherwise put a plan being retired back on sale.
    if let Some(op) = &state.seller.plan_op {
        return Err(op.unfinished().into());
    }
    let config = Config::load(state.config.as_deref())?;
    // An unattended install asks nothing, terminal or not.
    let term: Box<dyn Term> = if state.unattended {
        Box::new(crate::unattended::Silent)
    } else {
        Box::new(Tty)
    };
    let mut ctx = Ctx {
        root,
        runner,
        config,
        state,
        state_path: root.path(paths::STATE),
        term,
        eravon_bin: None,
        binaries,
        from_release,
        join,
        record,
    };
    // Before anything is recorded or reopened: `sulam hand-back` needs the
    // install to stay finished.
    crate::download::hand_back_first(&ctx)?;
    // A state from before [[plans]] holds its one plan without an id.
    if ctx.state.seller.migrate_plans(&ctx.config)? {
        sulam_core::outln!("The install state now records plans by id.");
    }
    reopen_plans(&mut ctx.state, &ctx.config);
    reopen_start(&mut ctx.state, &ctx.config);
    ctx.save()?;
    // Before step 2's files: the units run these programs.
    refresh(&mut ctx).map_err(|e| {
        format!(
            "{} failed while checking its programs again: {e}\nFix the cause, then run \
             `sulam install --resume` (with --binaries <dir> for local builds).",
            Step::Download
        )
    })?;
    // After reopen_plans: it tells whether step 10 runs, which restarts
    // the control server anyway.
    reapply(&mut ctx).map_err(|e| {
        format!(
            "{} failed while applying it again: {e}\nFix the cause, then run \
             `sulam install --resume`.",
            Step::System
        )
    })?;
    // Services whose program step 1 replaced, in this run or one that
    // stopped before restarting them, and that reapply did not restart.
    system::restart::pending(&mut ctx)?;
    reopen_stale(&mut ctx)?;
    // `eravon.log_index` and `log_index_urls`, before anything below reads the chain.
    if Step::for_role(ctx.state.role()).contains(&Step::SellerKey)
        && ctx.state.is_done(Step::SellerKey)
    {
        seller::log_index::apply(&mut ctx).map_err(|e| {
            format!(
                "{} failed while setting the log services: {e}\nFix the cause, then run \
                 `sulam install --resume`.",
                Step::SellerKey
            )
        })?;
    }
    // Revenue still goes to the split (docs/design/split.md, "Payout
    // address"), before any later step publishes a plan.
    if Step::for_role(ctx.state.role()).contains(&Step::Split) && ctx.state.is_done(Step::Split) {
        seller::split::recheck(&mut ctx).map_err(|e| {
            format!(
                "{} failed while checking the payout address again: {e}",
                Step::Split
            )
        })?;
    }
    // A changed [[judges]] list (docs/design/installer.md#a-changed-judges-list),
    // before step 9 or `sulam plan add` signs offers with the table.
    if Step::for_role(ctx.state.role()).contains(&Step::Judges) && ctx.state.is_done(Step::Judges) {
        seller::judges::recheck(&mut ctx).map_err(|e| {
            format!(
                "{} failed while applying the [[judges]] of sulam.toml: {e}\nFix the cause, \
                 then run `sulam install --resume`.",
                Step::Judges
            )
        })?;
    }
    // Eravon's switches stay off, also one that a newer Eravon brings.
    if Step::for_role(ctx.state.role()).contains(&Step::Opening) && ctx.state.is_done(Step::Opening)
    {
        seller::opening::switches(&mut ctx).map_err(|e| {
            format!(
                "{} failed while checking Eravon's switches again: {e}\nFix the cause, then \
                 run `sulam install --resume`.",
                Step::Opening
            )
        })?;
    }
    // Earlier offers left up for a paid order when a plan was signed again.
    if Step::for_role(ctx.state.role()).contains(&Step::Plan) {
        seller::resign::tidy(&mut ctx).map_err(|e| {
            format!("Taking down the earlier offers failed: {e}\nFix the cause, then run `sulam install --resume`.")
        })?;
    }
    // An allowance that has run short, or that a hand-back of 0.0.3 never
    // set for the new key: without it no buyer can pay.
    if Step::for_role(ctx.state.role()).contains(&Step::Opening) && ctx.state.is_done(Step::Opening)
    {
        seller::opening::recheck(&mut ctx).map_err(|e| {
            format!(
                "{} failed while checking the vault allowance again: {e}\nFix the cause, \
                 then run `sulam install --resume`.",
                Step::Opening
            )
        })?;
    }
    for &step in Step::for_role(ctx.state.role()) {
        if ctx.state.is_done(step) {
            sulam_core::outln!("{step}: done earlier.");
            continue;
        }
        sulam_core::outln!("{step}");
        let resume = ctx.resume_command();
        steps(step, &mut ctx).map_err(|e| match e.into() {
            // The message already gives the command, with what to add to it.
            Stop::Failed(e) if e.contains(&resume) => Stop::Failed(format!("{step} failed: {e}")),
            Stop::Failed(e) => Stop::Failed(format!(
                "{step} failed: {e}\nFix the cause, then run `{resume}`."
            )),
            // The message already says what to send and what to run.
            Stop::Waiting(m) => Stop::Waiting(format!("{step} waits: {m}")),
        })?;
        ctx.state.mark_done(step);
        if step == Step::Start {
            // What step 10 has now written, so a later run sees a change.
            ctx.state.start_settings = Some(start_settings(ctx.state.role(), &ctx.config));
        }
        ctx.save()?;
        sulam_core::outln!("{step}: done.");
        if step == Step::System {
            // Step 1 may have replaced a program a running service uses.
            system::restart::pending(&mut ctx)?;
        }
    }
    Ok(())
}

/// Steps 9–11 again when the plans in sulam.toml changed since they ran
/// (docs/design/installer.md#setup-flow, step 9: "On a later run, only
/// plans not yet published are published"), and when a plan for sale has
/// no open window recorded (step 9 reads it, step 10 writes it into the
/// control config). Nothing else is reopened.
fn reopen_plans(state: &mut State, config: &Config) {
    let Some(why) = reopen_why(state, config) else {
        return;
    };
    sulam_core::outln!("{why}: running steps 9–11 again.");
    for s in REOPENED {
        state.unmark_done(s);
    }
}

/// The steps [`reopen_plans`] runs again.
const REOPENED: [Step; 3] = [Step::Plan, Step::Start, Step::Done];

/// Why steps 9–11 run again on this run, if they do (see [`reopen_plans`]).
fn reopen_why(state: &State, config: &Config) -> Option<&'static str> {
    // Plans wait for the hand-back: nothing to publish or sell before it.
    if !Step::for_role(state.role()).contains(&Step::Plan)
        || !REOPENED.iter().any(|s| state.is_done(*s))
        || state.seller.plans_wait
    {
        return None;
    }
    if state.plans_changed(config) {
        Some("Plans changed in sulam.toml")
    } else if state.windows_unread(config) {
        Some("The open window of a published plan is not recorded")
    } else {
        None
    }
}

/// Plans whose offers take no order any more ([`State::stale`]): off sale at
/// once, before anything is asked, and steps 9–11 again, where step 9 signs
/// them again (`crate::seller::resign`). After step 1, which moves Eravon.
/// Not during a hand-back: it does this itself.
fn reopen_stale(ctx: &mut Ctx) -> Result<(), String> {
    let s = &ctx.state;
    let handing = s
        .hand_back
        .as_ref()
        .is_some_and(|h| !h.is_done(HandStep::Open));
    let waits = s.stale_plans(&ctx.config);
    if waits.is_empty() || handing || s.seller.plans_wait || !s.is_done(Step::Plan) {
        return Ok(());
    }
    if service::take_off_sale(ctx)? {
        sulam_core::outln!(
            "Off sale until they are signed again: {}.",
            waits.join(", ")
        );
    }
    sulam_core::outln!("Plans have to be signed again: running steps 9–11 again.");
    for s in REOPENED {
        ctx.state.unmark_done(s);
    }
    ctx.save()
}

/// Steps 10 and 11 again when a setting of sulam.toml that step 10 writes
/// into the control server's config or the node's changed since step 10
/// last ran, or was not recorded
/// (docs/design/installer.md#a-changed-sulamtoml). Step 10 sends no
/// transaction, so running it again is safe. Nothing else is reopened.
fn reopen_start(state: &mut State, config: &Config) {
    let Some(why) = start_why(state, config) else {
        return;
    };
    sulam_core::outln!("{why}: running steps 10–11 again.");
    for s in RESTARTED {
        state.unmark_done(s);
    }
}

/// The steps [`reopen_start`] runs again.
const RESTARTED: [Step; 2] = [Step::Start, Step::Done];

/// Why steps 10–11 run again on this run, if they do (see
/// [`reopen_start`]).
fn start_why(state: &State, config: &Config) -> Option<String> {
    if !state.is_done(Step::Start) {
        return None;
    }
    let now = start_settings(state.role(), config);
    let Some(was) = &state.start_settings else {
        return Some("The sulam.toml settings step 10 last wrote are not recorded".into());
    };
    let changed: Vec<&str> = now
        .iter()
        .filter(|(table, digest)| was.get(*table) != Some(digest))
        .map(|(table, _)| table.as_str())
        .collect();
    (!changed.is_empty()).then(|| {
        format!(
            "{} in sulam.toml changed since step 10 last ran",
            changed.join(", ")
        )
    })
}

/// The settings of sulam.toml that step 10 writes, by table, each as the
/// SHA-256 of its values: what the control server's config takes from the
/// file (`[server] name` and `ip`, `[control] rpc_urls`, `[split]
/// payout_threshold`; the plans have their own check, [`reopen_plans`]),
/// and what the node is joined or configured with (`[node]` but its step-0
/// `ip_check`, `[acme] directory`, and on a node `[server] public_ip`).
/// Only the tables the role's step 10 reads.
pub fn start_settings(role: Role, config: &Config) -> std::collections::BTreeMap<String, String> {
    use serde_json::json;
    let ip = |a: Option<std::net::IpAddr>| a.map(|a| a.to_string());
    let mut out = std::collections::BTreeMap::new();
    let mut put = |table: &str, v: serde_json::Value| {
        out.insert(
            table.to_string(),
            download::sha256(v.to_string().as_bytes()),
        );
    };
    let shop = matches!(role, Role::All | Role::Control);
    let node = matches!(role, Role::All | Role::Node);
    let server = &config.server;
    if shop {
        put(
            "[server]",
            json!({
                "name": server.name,
                "ip": ip(server.ip),
                // The node's address when [node] ip is not set.
                "public_ip": if node { ip(server.public_ip) } else { None },
            }),
        );
        put("[control]", json!({ "rpc_urls": config.control.rpc_urls }));
        put(
            "[split]",
            json!({ "payout_threshold": config.split.payout_threshold }),
        );
    } else {
        put("[server]", json!({ "public_ip": ip(server.public_ip) }));
    }
    if node {
        let n = &config.node;
        put(
            "[node]",
            json!({
                "domain": n.domain,
                "site": n.site,
                "site_target": n.site_target,
                "site_name": n.site_name,
                "ip": ip(n.ip),
            }),
        );
        put("[acme]", json!({ "directory": config.acme.directory }));
    }
    out
}

/// The steps of the role this run will run: those not done, steps 9–11
/// again when [`reopen_plans`] reopens them, and steps 10–11 again when
/// [`reopen_start`] does.
pub fn steps_to_run(state: &State, config: &Config) -> Vec<Step> {
    let plans = reopen_why(state, config).is_some();
    let start = start_why(state, config).is_some();
    Step::for_role(state.role())
        .iter()
        .copied()
        .filter(|s| {
            !state.is_done(*s)
                || (plans && REOPENED.contains(s))
                || (start && RESTARTED.contains(s))
        })
        .collect()
}

/// The real steps.
pub fn step(step: Step, ctx: &mut Ctx) -> Result<(), Stop> {
    match step {
        Step::Download => download::run(ctx)?,
        Step::System => system::run(ctx)?,
        Step::Tls => tls::run(ctx)?,
        Step::SellerKey => {
            seller::key::run(ctx)?;
            // Before anything reads the chain through the new home.
            seller::log_index::apply(ctx)?;
        }
        Step::Funding => seller::funding::run(ctx)?,
        Step::Split => {
            seller::split::run(ctx)?;
            // Nobody will see "send some ETH to it": stop until it has some.
            if ctx.state.unattended {
                seller::payout_key::funded(ctx, &seller::split_check::rpc)?;
            }
        }
        Step::Opening => seller::opening::run(ctx)?,
        Step::Judges => seller::judges::run(ctx)?,
        Step::Plan => seller::plan::run(ctx)?,
        Step::Start => service::start(ctx)?,
        Step::Done => service::done(ctx)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::TestDir;
    use crate::runner::DryRun;

    fn no_reapply(_: &mut Ctx) -> Result<(), String> {
        Ok(())
    }

    fn fresh(role: Role) -> Start {
        Start::Fresh {
            role,
            network: Network::Sepolia,
            token: Token::Usdc,
            config: None,
        }
    }

    #[test]
    fn an_unattended_install_runs_on_the_silent_terminal_and_a_wait_is_exit_3() {
        let t = TestDir::new("install-unattended");
        let root = t.root();
        let mut state = prepare(&fresh(Role::All), &root).unwrap();
        state.unattended = true;
        let e = run_with(
            state,
            &root,
            &mut DryRun,
            (None, false, None, Default::default()),
            |_| Ok(()),
            no_reapply,
            |s, ctx| {
                assert!(!ctx.term.interactive());
                let shown = ctx.term.show_secret("x").unwrap_err();
                assert!(shown.contains("unattended"), "{shown}");
                if s == Step::Funding {
                    Err(Stop::Waiting("send 1 ETH".into()))
                } else {
                    Ok(())
                }
            },
        )
        .unwrap_err();
        assert_eq!(e.exit_code(), 3);
        assert_eq!(e.to_string(), "Step 5 (Funding) waits: send 1 ETH");
        // The steps before are recorded; the mark too.
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert!(saved.unattended);
        assert_eq!(saved.next_step(), Some(Step::Funding));
        // A failure is exit 1.
        let e = run_with(
            saved,
            &root,
            &mut DryRun,
            (None, false, None, Default::default()),
            |_| Ok(()),
            no_reapply,
            |_, _| Err("no".to_string()),
        )
        .unwrap_err();
        assert_eq!(e.exit_code(), 1);
        assert!(
            e.to_string().starts_with("Step 5 (Funding) failed: no"),
            "{e}"
        );

        // The resume checks step 1's programs again first, on the silent
        // terminal, then step 2's files, then the steps left.
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        let order = std::cell::RefCell::new(Vec::new());
        run_with(
            saved.clone(),
            &root,
            &mut DryRun,
            (None, false, None, Default::default()),
            |ctx| {
                assert!(!ctx.term.interactive());
                order.borrow_mut().push("refresh".to_string());
                Ok(())
            },
            |_| {
                order.borrow_mut().push("reapply".to_string());
                Ok(())
            },
            |s, _| -> Result<(), Stop> {
                order.borrow_mut().push(s.to_string());
                Ok(())
            },
        )
        .unwrap();
        let order = order.into_inner();
        assert_eq!(
            order[..3],
            [
                "refresh".to_string(),
                "reapply".into(),
                Step::Funding.to_string()
            ]
        );
        // A refresh that fails is exit 1, before anything else runs.
        let e = run_with(
            saved,
            &root,
            &mut DryRun,
            (None, false, None, Default::default()),
            |_| Err("eravon: pin changed".into()),
            |_| -> Result<(), String> { panic!("reapply ran") },
            |s, _| -> Result<(), Stop> { panic!("{s} ran") },
        )
        .unwrap_err();
        assert_eq!(e.exit_code(), 1);
        assert!(e.to_string().contains("checking its programs again"), "{e}");
    }

    #[test]
    fn steps_to_run_are_the_ones_not_done() {
        let mut s = State::new(Role::Node, Network::Sepolia, None);
        assert_eq!(
            steps_to_run(&s, &Config::default()),
            Step::for_role(Role::Node)
        );
        s.mark_done(Step::Download);
        assert_eq!(
            steps_to_run(&s, &Config::default()),
            [Step::System, Step::Start, Step::Done]
        );
    }

    #[test]
    fn resume_needs_a_recorded_install() {
        let t = TestDir::new("install-resume-none");
        let e = prepare(&Start::Resume { config: None }, &t.root()).unwrap_err();
        assert!(e.contains("nothing to resume"), "{e}");
    }

    #[test]
    fn a_failed_step_is_retried_on_resume_and_done_steps_are_skipped() {
        let t = TestDir::new("install-resume");
        let root = t.root();

        // First run: step 2 fails part-way.
        let mut ran = Vec::new();
        let state = prepare(&fresh(Role::All), &root).unwrap();
        let e = run(state, &root, &mut DryRun, no_reapply, |s, _| {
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

        // A message that gives the whole command is not followed by another.
        let state = prepare(&Start::Resume { config: None }, &root).unwrap();
        let e = run(state, &root, &mut DryRun, no_reapply, |_, ctx| {
            Err(format!("run `{} --config <file>`.", ctx.resume_command()))
        })
        .unwrap_err();
        assert!(e.ends_with("--resume --config <file>`."), "{e}");

        // --resume starts at step 2.
        let state = prepare(&Start::Resume { config: None }, &root).unwrap();
        assert_eq!(state.done, [Step::Download]);
        assert_eq!(state.next_step(), Some(Step::System));
        let mut ran = Vec::new();
        run(state, &root, &mut DryRun, no_reapply, |s, _| {
            ran.push(s);
            Ok(())
        })
        .unwrap();
        assert_eq!(ran[..2], [Step::System, Step::Tls]);
        assert_eq!(ran.len(), 10);
        assert_eq!(ran.last(), Some(&Step::Done));

        // Once everything is done, running again does nothing but steps
        // 9–11 while the install has no sulam.toml listing a plan: step 9
        // says what to write (Sulam has no default plan).
        let state = prepare(&fresh(Role::All), &root).unwrap();
        let mut ran = Vec::new();
        run(state, &root, &mut DryRun, no_reapply, |s, _| {
            ran.push(s);
            Ok(())
        })
        .unwrap();
        assert_eq!(ran, [Step::Plan, Step::Start, Step::Done]);
        // With plans in the file and published, nothing runs again.
        let ran = rerun_finished("install-resume-done", P100, |s| published(s, &["p100"]));
        assert!(ran.is_empty(), "{ran:?}");
    }

    /// Records `ids` as published (with the default plan's settings, which
    /// p100 has) and as written for sale by step 10.
    fn published(state: &mut State, ids: &[&str]) {
        use crate::state::{PlanSettings, PublishedPlan};
        state.seller.plans = ids
            .iter()
            .map(|id| PublishedPlan {
                id: id.to_string(),
                product: format!("x{id}"),
                link: format!("eravon://open?e={id}"),
                terms_hash: "0x01".into(),
                settings: PlanSettings::of(&crate::config::Plan::example()),
                from_file: false,
                open_window_secs: Some(172_800),
                expiry: None,
                revoked: false,
                contract: None,
                key: None,
                earlier: vec![],
            })
            .collect();
        state.seller.for_sale = Some(ids.iter().map(|s| s.to_string()).collect());
    }

    /// A finished install with sulam.toml at `toml`; answers the steps the
    /// next run ran.
    fn rerun_finished(tag: &str, toml: &str, setup: impl FnOnce(&mut State)) -> Vec<Step> {
        let t = TestDir::new(tag);
        let root = t.root();
        let cfg = t.0.join("sulam.toml");
        std::fs::write(&cfg, toml).unwrap();
        let start = Start::Fresh {
            role: Role::All,
            network: Network::Sepolia,
            token: Token::Usdc,
            config: Some(cfg),
        };
        let mut state = prepare(&start, &root).unwrap();
        for &s in Step::for_role(Role::All) {
            state.mark_done(s);
        }
        // Step 10 recorded what it wrote.
        state.start_settings = Some(start_settings(Role::All, &Config::parse(toml).unwrap()));
        setup(&mut state);
        let mut ran = Vec::new();
        run(state, &root, &mut DryRun, no_reapply, |s, _| {
            ran.push(s);
            Ok(())
        })
        .unwrap();
        ran
    }

    const P100: &str = "[[plans]]\nid = \"p100\"\ntitle = \"100 GB / 30 days\"\ngb = 100\ndays = 30\nprice = \"5\"\n";
    const P1: &str = "[[plans]]\nid = \"p1\"\ntitle = \"t\"\ngb = 1\ndays = 30\nprice = \"5\"\n";

    #[test]
    fn plans_changed_in_the_file_reopen_steps_9_to_11_only() {
        let both = format!("{P100}{P1}");
        // A new plan.
        let ran = rerun_finished("reopen-new", &both, |s| published(s, &["p100"]));
        assert_eq!(ran, [Step::Plan, Step::Start, Step::Done]);
        // A plan taken out of the file.
        let ran = rerun_finished("reopen-removed", P100, |s| published(s, &["p100", "p1"]));
        assert_eq!(ran, [Step::Plan, Step::Start, Step::Done]);
        // The order changed: the shop lists plans in file order.
        let ran = rerun_finished("reopen-order", &both, |s| {
            published(s, &["p1", "p100"]);
        });
        assert_eq!(ran, [Step::Plan, Step::Start, Step::Done]);
    }

    /// An install from before step 9 recorded each plan's open window:
    /// steps 9–11 run again for a plan for sale without one, not for a plan
    /// taken out of the file.
    #[test]
    fn a_plan_for_sale_without_its_open_window_reopens_steps_9_to_11() {
        let ran = rerun_finished("reopen-window", P100, |s| {
            published(s, &["p100"]);
            s.seller.plans[0].open_window_secs = None;
        });
        assert_eq!(ran, [Step::Plan, Step::Start, Step::Done]);
        let ran = rerun_finished("reopen-window-retired", P100, |s| {
            published(s, &["p100", "p1"]);
            s.seller.for_sale = Some(vec!["p100".into()]);
            s.seller.plans[1].open_window_secs = None;
        });
        assert!(ran.is_empty(), "{ran:?}");
    }

    /// Plans waiting for the hand-back are not published or for sale: that
    /// is no change, and steps 9–11 are not run again.
    #[test]
    fn plans_waiting_for_the_hand_back_reopen_nothing() {
        let ran = rerun_finished("reopen-wait", "", |s| {
            s.seller.plans_wait = true;
            s.seller.for_sale = Some(vec![]);
        });
        assert!(ran.is_empty(), "{ran:?}");
    }

    #[test]
    fn unchanged_plans_reopen_nothing() {
        let ran = rerun_finished("reopen-none", P100, |s| published(s, &["p100"]));
        assert!(ran.is_empty(), "{ran:?}");
        // A plan taken out earlier, already written as not for sale.
        let ran = rerun_finished("reopen-none-retired", P100, |s| {
            published(s, &["p100", "p1"]);
            s.seller.for_sale = Some(vec!["p100".into()]);
        });
        assert!(ran.is_empty(), "{ran:?}");
        // An install from before step 10 recorded the list: its published
        // plans count as for sale.
        let ran = rerun_finished("reopen-none-old", P100, |s| {
            published(s, &["p100"]);
            s.seller.for_sale = None;
        });
        assert!(ran.is_empty(), "{ran:?}");
        // A node has no plans step.
        let t = TestDir::new("reopen-node");
        let root = t.root();
        let mut state = prepare(&fresh(Role::Node), &root).unwrap();
        for s in [Step::Download, Step::System, Step::Start, Step::Done] {
            state.mark_done(s);
        }
        state.start_settings = Some(start_settings(Role::Node, &Config::default()));
        run(state, &root, &mut DryRun, no_reapply, |s, _| {
            panic!("{s} ran again")
        })
        .unwrap();
    }

    const RPC_A: &str = "[control]\nrpc_urls = [\"https://a.example/\"]\n";
    const RPC_B: &str = "[control]\nrpc_urls = [\"https://a.example/\", \"https://b.example/\"]\n";

    /// A finished install whose step 10 ran with sulam.toml `was`, run
    /// again with `now` in the file (unattended when `unattended`).
    /// Answers the steps run and the saved state.
    fn rerun_with_settings(
        tag: &str,
        role: Role,
        (was, now): (&str, &str),
        unattended: bool,
    ) -> (Vec<Step>, State) {
        let t = TestDir::new(tag);
        let root = t.root();
        let cfg = t.0.join("sulam.toml");
        std::fs::write(&cfg, now).unwrap();
        let start = Start::Fresh {
            role,
            network: Network::Sepolia,
            token: Token::Usdc,
            config: Some(cfg),
        };
        let mut state = prepare(&start, &root).unwrap();
        for &s in Step::for_role(role) {
            state.mark_done(s);
        }
        if role != Role::Node {
            published(&mut state, &["p100"]);
        }
        state.unattended = unattended;
        state.start_settings = Some(start_settings(role, &Config::parse(was).unwrap()));
        let mut ran = Vec::new();
        run(state, &root, &mut DryRun, no_reapply, |s, ctx| {
            assert_eq!(ctx.state.unattended, unattended);
            ran.push(s);
            Ok(())
        })
        .unwrap();
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        (ran, saved)
    }

    /// Seen on a test server: a new `[control] rpc_urls` in a finished
    /// install never reached the control config, as every step was done.
    #[test]
    fn a_changed_rpc_url_runs_steps_10_and_11_again_and_is_recorded() {
        // An unattended install lists its judges: every run applies them.
        let judges =
            "[[judges]]\naddress = \"0x4444444444444444444444444444444444444444\"\nlabel = \"J\"\n";
        let was = format!("{P100}{RPC_A}{judges}");
        let now = format!("{P100}{RPC_B}{judges}");
        for unattended in [false, true] {
            let (ran, saved) = rerun_with_settings(
                &format!("restart-rpc-{unattended}"),
                Role::All,
                (&was, &now),
                unattended,
            );
            assert_eq!(ran, [Step::Start, Step::Done], "unattended {unattended}");
            let now_cfg = Config::parse(&now).unwrap();
            assert_eq!(
                saved.start_settings,
                Some(start_settings(Role::All, &now_cfg))
            );
            // The next run finds it recorded: nothing runs.
            let ran = rerun_finished("restart-rpc-after", &now, |s| {
                published(s, &["p100"]);
                s.start_settings = saved.start_settings.clone();
            });
            assert!(ran.is_empty(), "{ran:?}");
        }
    }

    #[test]
    fn the_reason_names_the_table_that_changed() {
        let mut state = State::new(Role::Control, Network::Sepolia, None);
        state.mark_done(Step::Start);
        state.start_settings = Some(start_settings(
            Role::Control,
            &Config::parse(RPC_A).unwrap(),
        ));
        let now = Config::parse(&format!("{RPC_B}[split]\npayout_threshold = \"10\"\n")).unwrap();
        assert_eq!(
            start_why(&state, &now).as_deref(),
            Some("[control], [split] in sulam.toml changed since step 10 last ran")
        );
        assert_eq!(start_why(&state, &Config::parse(RPC_A).unwrap()), None);
        // Before step 10 has run, nothing is reopened.
        state.unmark_done(Step::Start);
        assert_eq!(start_why(&state, &now), None);
    }

    #[test]
    fn settings_step_10_does_not_write_reopen_nothing() {
        let was = format!("{P100}{RPC_A}");
        for (tag, extra) in [
            ("funding", "[funding]\nmin_eth = \"1\"\n"),
            ("ip-check", "[node]\nip_check = \"off\"\n"),
            (
                "judges",
                "[[judges]]\naddress = \"0x4444444444444444444444444444444444444444\"\nlabel = \"J\"\n",
            ),
            ("terms", "[acme]\naccept_terms = true\n"),
        ] {
            let (ran, _) = rerun_with_settings(
                &format!("restart-none-{tag}"),
                Role::All,
                (&was, &format!("{was}{extra}")),
                false,
            );
            assert!(ran.is_empty(), "{tag}: {ran:?}");
        }
    }

    #[test]
    fn each_setting_step_10_writes_reopens_steps_10_and_11() {
        let base = format!("{P100}{RPC_A}");
        for (tag, role, extra) in [
            ("name", Role::All, "[server]\nname = \"Night Owl\"\n"),
            ("shop-ip", Role::Control, "[server]\nip = \"203.0.113.7\"\n"),
            (
                "threshold",
                Role::All,
                "[split]\npayout_threshold = \"10\"\n",
            ),
            ("node-site", Role::All, "[node]\nsite = \"library\"\n"),
            (
                "node-alone",
                Role::Node,
                "[node]\nsite_name = \"Field Notes\"\n",
            ),
            (
                "node-ip",
                Role::Node,
                "[server]\npublic_ip = \"203.0.113.7\"\n",
            ),
            ("acme", Role::Node, "[acme]\ndirectory = \"staging\"\n"),
        ] {
            let was = if role == Role::Node {
                ""
            } else {
                base.as_str()
            };
            let now = format!("{was}{extra}");
            let (ran, _) = rerun_with_settings(&format!("restart-{tag}"), role, (was, &now), false);
            assert_eq!(ran, [Step::Start, Step::Done], "{tag}");
        }
        // A control server alone has no node: its [node] is not read.
        let (ran, _) = rerun_with_settings(
            "restart-control-node",
            Role::Control,
            (&base, &format!("{base}[node]\nsite = \"library\"\n")),
            false,
        );
        assert!(ran.is_empty(), "{ran:?}");
    }

    /// An install from before step 10 recorded its settings: steps 10 and
    /// 11 run once, then the settings are recorded.
    #[test]
    fn settings_not_recorded_run_steps_10_and_11_once() {
        let ran = rerun_finished("restart-unrecorded", P100, |s| {
            published(s, &["p100"]);
            s.start_settings = None;
        });
        assert_eq!(ran, [Step::Start, Step::Done]);
    }

    #[test]
    fn steps_to_run_counts_steps_10_and_11_when_a_setting_changed() {
        let mut s = State::new(Role::Node, Network::Sepolia, None);
        for step in Step::for_role(Role::Node) {
            s.mark_done(*step);
        }
        s.start_settings = Some(start_settings(Role::Node, &Config::default()));
        assert!(steps_to_run(&s, &Config::default()).is_empty());
        let changed = Config::parse("[node]\nsite = \"library\"\n").unwrap();
        assert_eq!(steps_to_run(&s, &changed), [Step::Start, Step::Done]);
    }

    /// Steps 10 and 11 would be reopened here, and `sulam hand-back` runs
    /// only on a finished install: the refusal must leave the state as it
    /// was, or neither command could go on.
    #[test]
    fn an_unfinished_hand_back_stops_an_eravon_upgrade_before_anything_is_recorded() {
        use crate::state::{HandBack, HandStep, Installed};
        let t = TestDir::new("install-hand-back");
        let root = t.root();
        let home = root.path(paths::ERAVON_DATA);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("vault.bin"), b"sealed").unwrap();
        let mut state = State::new(Role::All, Network::Sepolia, None);
        for &s in Step::for_role(Role::All) {
            state.mark_done(s);
        }
        state.components.insert(
            "eravon".into(),
            Installed {
                version: "0.1.4".into(),
                download_sha256: "a".repeat(64),
                sha256: "b".repeat(64),
                local: false,
            },
        );
        state.hand_back = Some(HandBack {
            done: vec![HandStep::Root],
            ..HandBack::default()
        });
        state.save(&root.path(paths::STATE)).unwrap();
        let before = state.clone();
        let e = run(state, &root, &mut DryRun, no_reapply, |_, _| {
            Err("a step ran".into())
        })
        .unwrap_err();
        let e = format!("{e:?}");
        assert!(e.contains("sudo sulam hand-back"), "{e}");
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert_eq!(saved, before);
        assert_eq!(saved.next_step(), None);
    }

    #[test]
    fn a_state_from_before_plans_had_ids_is_migrated_and_saved() {
        let t = TestDir::new("install-migrate");
        let root = t.root();
        // The plan it published is listed in the file: Sulam has no
        // default plan to take it for.
        let cfg = t.0.join("sulam.toml");
        std::fs::write(&cfg, P100).unwrap();
        let start = Start::Fresh {
            role: Role::All,
            network: Network::Sepolia,
            token: Token::Usdc,
            config: Some(cfg),
        };
        let mut state = prepare(&start, &root).unwrap();
        state.seller.plan = Some(crate::state::Published {
            product: "x".into(),
            link: "eravon://open?e=OLD".into(),
            terms_hash: "0xold".into(),
        });
        run(state, &root, &mut DryRun, no_reapply, |_, ctx| {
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
        run(state, &root, &mut DryRun, no_reapply, |_, _| {
            Err("stop".into())
        })
        .unwrap_err();
        let e = prepare(&fresh(Role::All), &root).unwrap_err();
        assert!(
            e.contains("role node on sepolia is already recorded"),
            "{e}"
        );
    }

    fn fresh_in(token: Token) -> Start {
        Start::Fresh {
            role: Role::All,
            network: Network::Sepolia,
            token,
            config: None,
        }
    }

    #[test]
    fn the_token_is_recorded_and_cannot_change() {
        let t = TestDir::new("install-token");
        let root = t.root();
        let state = prepare(&fresh_in(Token::Usdt), &root).unwrap();
        assert_eq!(state.token(), Token::Usdt);
        run(state, &root, &mut DryRun, no_reapply, |_, _| {
            Err("stop".into())
        })
        .unwrap_err();
        // Resumed: still USDT.
        let resumed = prepare(&Start::Resume { config: None }, &root).unwrap();
        assert_eq!(resumed.token(), Token::Usdt);
        // The same command again carries on.
        assert_eq!(
            prepare(&fresh_in(Token::Usdt), &root).unwrap().token(),
            Token::Usdt
        );
        // Another token is refused: a new install is needed.
        let e = prepare(&fresh_in(Token::Usdc), &root).unwrap_err();
        assert!(e.contains("takes payment in USDT"), "{e}");
        assert!(e.contains("cannot change to USDC"), "{e}");
        assert!(e.contains("needs a new install"), "{e}");
    }

    #[test]
    fn a_state_from_before_the_token_is_a_usdc_install() {
        let t = TestDir::new("install-token-old");
        let root = t.root();
        let path = root.path(paths::STATE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"schema":1,"role":"all","network":"sepolia","config":null,"done":["download"]}"#,
        )
        .unwrap();
        assert_eq!(
            prepare(&Start::Resume { config: None }, &root)
                .unwrap()
                .token(),
            Token::Usdc
        );
        assert!(prepare(&fresh_in(Token::Usdc), &root).is_ok());
        let e = prepare(&fresh_in(Token::Usdt), &root).unwrap_err();
        assert!(e.contains("takes payment in USDC"), "{e}");
    }

    /// Records a Sepolia install of role all whose sulam-node is a local build.
    fn with_local_build(root: &Root) {
        let mut state = State::new(Role::All, Network::Sepolia, None);
        state.components.insert(
            "sulam-node".into(),
            crate::state::Installed {
                version: "local".into(),
                download_sha256: "aa".into(),
                sha256: "aa".into(),
                local: true,
            },
        );
        state.save(&root.path(paths::STATE)).unwrap();
    }

    #[test]
    fn an_install_with_local_builds_cannot_move_off_sepolia() {
        let t = TestDir::new("install-local-mainnet");
        let root = t.root();
        with_local_build(&root);
        for network in [Network::Base, Network::OpMainnet, Network::EthereumMainnet] {
            let start = Start::Fresh {
                role: Role::All,
                network,
                token: Token::Usdc,
                config: None,
            };
            let e = prepare(&start, &root).unwrap_err();
            assert!(e.contains("runs local builds of sulam-node"), "{e}");
            assert!(e.ends_with(download::SEPOLIA_ONLY), "{e}");
        }
        // The same install on Sepolia carries on.
        assert!(prepare(&fresh(Role::All), &root).is_ok());

        // A state file edited to another network is refused too.
        let path = root.path(paths::STATE);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("\"sepolia\"", "\"op-mainnet\"")).unwrap();
        let e = prepare(&Start::Resume { config: None }, &root).unwrap_err();
        assert!(
            e.contains("local builds of sulam-node on op-mainnet"),
            "{e}"
        );
    }

    #[test]
    fn binaries_are_checked_against_the_recorded_network_before_any_step() {
        let t = TestDir::new("install-binaries-check");
        let dir = t.0.join("builds");
        std::fs::create_dir_all(&dir).unwrap();
        let sepolia = State::new(Role::All, Network::Sepolia, None);
        assert_eq!(
            check_binaries(&sepolia, &dir),
            Ok(dir.canonicalize().unwrap())
        );
        let e = check_binaries(&sepolia, &t.0.join("none")).unwrap_err();
        assert!(e.starts_with("--binaries: cannot read"), "{e}");
        std::fs::write(t.0.join("file"), "x").unwrap();
        let e = check_binaries(&sepolia, &t.0.join("file")).unwrap_err();
        assert!(e.contains("is not a folder"), "{e}");
        // `--resume --binaries` of a mainnet install.
        let op = State::new(Role::All, Network::OpMainnet, None);
        assert_eq!(
            check_binaries(&op, &dir),
            Err(download::SEPOLIA_ONLY.into())
        );
    }

    #[test]
    fn a_later_run_hands_binaries_to_the_refresh_before_step_2_is_applied_again() {
        let t = TestDir::new("install-refresh");
        let root = t.root();
        let state = prepare(&fresh(Role::Node), &root).unwrap();
        let order = std::cell::RefCell::new(Vec::new());
        run_with(
            state,
            &root,
            &mut DryRun,
            (Some("/b".into()), false, None, Default::default()),
            |ctx| {
                assert_eq!(ctx.binaries.as_deref(), Some(Path::new("/b")));
                order.borrow_mut().push("refresh");
                Err("sulam-node: cannot read /b/sulam-node".into())
            },
            |_| {
                order.borrow_mut().push("reapply");
                Ok(())
            },
            |s, _| -> Result<(), String> { panic!("{s} ran") },
        )
        .map_err(|e| {
            let e = e.to_string();
            assert!(e.starts_with("Step 1 (Download and verify) failed"), "{e}");
            assert!(e.contains("--binaries <dir>"), "{e}");
        })
        .unwrap_err();
        assert_eq!(*order.borrow(), ["refresh"]);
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
            token: Token::Usdc,
            config: Some(cfg.clone()),
        };
        let state = prepare(&start, &root).unwrap();
        assert_eq!(
            state.config.as_deref(),
            Some(cfg.canonicalize().unwrap().as_path())
        );
        run(state, &root, &mut DryRun, no_reapply, |_, ctx| {
            assert_eq!(ctx.config.server.domain.as_deref(), Some("vpn.example.com"));
            Err("stop".into())
        })
        .unwrap_err();

        // A config file that has since gone is an error, not a silent default.
        std::fs::remove_file(&cfg).unwrap();
        let state = prepare(&Start::Resume { config: None }, &root).unwrap();
        let e = run(state, &root, &mut DryRun, no_reapply, |_, _| Ok(())).unwrap_err();
        assert!(e.contains("cannot read"), "{e}");
    }

    /// Review E2: once step 6 is done, every run reads Eravon's payout
    /// address back before any later step, and stops if it is not the split.
    #[test]
    fn a_later_run_checks_the_payout_address_before_any_step() {
        use crate::seller::testing::{World, runner};
        const SPLIT: &str = "0x917eddf18e01de40732e06445f79e67cde15d28f";
        for (tag, payout, ok) in [
            ("install-payout-ok", SPLIT, true),
            (
                "install-payout-moved",
                "0x1111111111111111111111111111111111111111",
                false,
            ),
        ] {
            let w = World::new(tag, true);
            let root = w.t.root();
            let bin = root.path(paths::BIN_DIR);
            std::fs::create_dir_all(&bin).unwrap();
            std::os::unix::fs::symlink(&w.fake.seat.bin, bin.join("eravon")).unwrap();
            w.fake.answer(
                "seller-payout-show",
                &format!(r#"{{"ok":true,"key":"0x98","payout":"{payout}","payoutOwn":false}}"#),
                0,
            );
            let mut state = w.state(true);
            for s in [
                Step::Download,
                Step::System,
                Step::Tls,
                Step::SellerKey,
                Step::Funding,
                Step::Split,
            ] {
                state.mark_done(s);
            }
            state.seller.split = Some(SPLIT.into());
            let mut r = runner();
            let mut ran = Vec::new();
            let res = run(state, &root, &mut r, no_reapply, |s, _| {
                ran.push(s);
                Ok(())
            });
            if ok {
                res.unwrap();
                assert_eq!(ran.first(), Some(&Step::Opening));
            } else {
                let e = res.unwrap_err();
                assert!(e.contains("checking the payout address again"), "{e}");
                assert!(e.contains("not to the split"), "{e}");
                assert!(ran.is_empty(), "{ran:?}");
            }
        }
    }

    /// A finished install whose key has no allowance (a hand-back of 0.0.3)
    /// is repaired by `--resume`, before anything else could sell on it; no
    /// step runs again.
    #[test]
    fn a_later_run_renews_the_allowance_of_a_finished_install() {
        use crate::seller::testing::{World, runner};
        let w = World::new("install-allowance", true);
        let root = w.t.root();
        let bin = root.path(paths::BIN_DIR);
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(&w.fake.seat.bin, bin.join("eravon")).unwrap();
        let toml = format!("{P100}[install]\nconfirm_transactions = false\n");
        let cfg = w.t.0.join("sulam.toml");
        std::fs::write(&cfg, &toml).unwrap();
        let mut state = w.state(true);
        state.config = Some(cfg);
        for &s in Step::for_role(Role::All) {
            state.mark_done(s);
        }
        published(&mut state, &["p100"]);
        state.start_settings = Some(start_settings(Role::All, &Config::parse(&toml).unwrap()));
        w.fake.answer(
            "seller-fund-check.1",
            r#"{"ok":true,"allowance":"0","balance":"26000000"}"#,
            0,
        );
        w.fake.answer(
            "seller-payways-set",
            r#"{"ok":true,"saved":{"autoOpen":false,"autoRelist":false}}"#,
            0,
        );
        w.fake.answer(
            "seller-fund-check",
            r#"{"ok":true,"allowance":"25000000","balance":"26000000"}"#,
            0,
        );
        w.fake.answer(
            "seller-fund-setup",
            r#"{"ok":true,"calls":[{"to":"0xt"}]}"#,
            0,
        );
        w.fake
            .answer("seller-fund-setup@send", r#"{"ok":true,"txs":["0xab"]}"#, 0);
        let sends = || {
            let calls = w.fake.calls();
            calls.iter().filter(|c| c.contains("--send true")).count()
        };
        for _ in 0..2 {
            let mut r = runner();
            run(state.clone(), &root, &mut r, no_reapply, |s, _| {
                panic!("{s} ran again")
            })
            .unwrap();
            assert_eq!(sends(), 1, "sent once, by the first run");
        }
    }

    /// A renewal nobody confirms does not hold up the rest of a `--resume`:
    /// changed RPC URLs still reach steps 10 and 11. A send that fails stops
    /// the run before them.
    #[test]
    fn an_unconfirmed_allowance_does_not_stop_the_later_steps() {
        use crate::seller::testing::{World, runner};
        use crate::term::Scripted;
        for (tag, no, confirm, ok) in [
            ("install-allowance-no", true, true, true),
            ("install-allowance-no-terminal", false, true, true),
            ("install-allowance-send-fails", false, false, false),
        ] {
            let w = World::new(tag, true);
            let root = w.t.root();
            let bin = root.path(paths::BIN_DIR);
            std::fs::create_dir_all(&bin).unwrap();
            std::os::unix::fs::symlink(&w.fake.seat.bin, bin.join("eravon")).unwrap();
            let toml =
                |rpc: &str| format!("{P100}{rpc}[install]\nconfirm_transactions = {confirm}\n");
            let cfg = w.t.0.join("sulam.toml");
            std::fs::write(&cfg, toml(RPC_B)).unwrap();
            let mut state = w.state(true);
            state.config = Some(cfg);
            for &s in Step::for_role(Role::All) {
                state.mark_done(s);
            }
            published(&mut state, &["p100"]);
            let was = Config::parse(&toml(RPC_A)).unwrap();
            state.start_settings = Some(start_settings(Role::All, &was));
            w.fake.answer(
                "seller-payways-set",
                r#"{"ok":true,"saved":{"autoOpen":false,"autoRelist":false}}"#,
                0,
            );
            w.fake
                .answer("seller-fund-check", r#"{"ok":true,"allowance":"0"}"#, 0);
            w.fake.answer(
                "seller-fund-setup",
                r#"{"ok":true,"calls":[{"to":"0xt"}]}"#,
                0,
            );
            w.fake.answer(
                "seller-fund-setup@send",
                r#"{"ok":false,"reason":"E_V_STATE","detail":"no gas"}"#,
                1,
            );
            let mut r = runner();
            let mut ran = Vec::new();
            // Never the terminal the tests run on.
            let res = run_with(
                state,
                &root,
                &mut r,
                (None, false, None, Default::default()),
                |ctx| {
                    ctx.term = Box::new(if no {
                        Scripted::new(&["n"])
                    } else {
                        Scripted::none()
                    });
                    Ok(())
                },
                no_reapply,
                |s, _| -> Result<(), String> {
                    ran.push(s);
                    Ok(())
                },
            );
            let calls = w.fake.calls();
            let sent = calls.iter().any(|c| c.contains("--send true"));
            if ok {
                res.unwrap();
                assert_eq!(ran, [Step::Start, Step::Done]);
                assert!(!sent, "{calls:?}");
            } else {
                let e = res.unwrap_err().to_string();
                assert!(e.contains("checking the vault allowance"), "{e}");
                assert!(e.contains("no gas"), "{e}");
                assert!(ran.is_empty() && sent, "{ran:?} {calls:?}");
            }
        }
    }

    /// A changed [[judges]] list is applied before the steps left run, and
    /// stops the run when it cannot be.
    #[test]
    fn a_later_run_applies_a_changed_judges_list_before_any_step() {
        use crate::seller::testing::{World, runner};
        const J: &str = "0x4444444444444444444444444444444444444444";
        const K: &str = "0x6666666666666666666666666666666666666666";
        let list = |a: &[&str]| {
            let rows: Vec<String> = a
                .iter()
                .map(|a| format!(r#"{{"address":"{a}","kind":"judge","label":"x"}}"#))
                .collect();
            format!(
                r#"{{"ok":true,"candidates":[{}],"rows":[]}}"#,
                rows.join(",")
            )
        };
        for (tag, add_exit) in [("install-judges-add", 0), ("install-judges-refused", 1)] {
            let w = World::new(tag, true);
            let root = w.t.root();
            let bin = root.path(paths::BIN_DIR);
            std::fs::create_dir_all(&bin).unwrap();
            std::os::unix::fs::symlink(&w.fake.seat.bin, bin.join("eravon")).unwrap();
            let cfg = w.t.0.join("sulam.toml");
            std::fs::write(
                &cfg,
                format!(
                    "[[judges]]\naddress = \"{J}\"\nlabel = \"A\"\n[[judges]]\naddress = \"{K}\"\nlabel = \"B\"\n"
                ),
            )
            .unwrap();
            w.fake.answer("seller-candidate-list.1", &list(&[J]), 0);
            w.fake.answer("seller-candidate-list", &list(&[J, K]), 0);
            w.fake.answer(
                "seller-candidate-add",
                if add_exit == 0 {
                    r#"{"ok":true}"#
                } else {
                    r#"{"ok":false,"reason":"E_V_STATE","detail":"x"}"#
                },
                add_exit,
            );
            w.fake.answer(
                "seller-candidate-show",
                &format!(
                    r#"{{"ok":true,"address":"{J}","kind":"judge","label":"A","detail":{{"judge":{{"accepting":true,"selectable":true,"needsResign":false,"resignItems":[],"quotes":[{{"token":"{}","usable":true,"cells":{{}}}}],"ledger":{{"ok":true,"inLineage":true,"amanahFound":true,"unadded":[]}}}}}}}}"#,
                    sulam_core::Token::Usdc.address(Network::Sepolia)
                ),
                0,
            );
            // Step 7 is done: its allowance is read again, and is enough.
            w.fake.answer(
                "seller-payways-set",
                r#"{"ok":true,"saved":{"autoOpen":false,"autoRelist":false}}"#,
                0,
            );
            w.fake.answer(
                "seller-fund-check",
                r#"{"ok":true,"allowance":"25000000"}"#,
                0,
            );
            let mut state = w.state(true);
            state.config = Some(cfg);
            for s in [
                Step::Download,
                Step::System,
                Step::Tls,
                Step::SellerKey,
                Step::Funding,
                Step::Split,
                Step::Opening,
                Step::Judges,
            ] {
                state.mark_done(s);
            }
            state.seller.judges = Some(
                crate::seller::judges::records(
                    &Config::parse(&format!("[[judges]]\naddress = \"{J}\"\nlabel = \"A\"\n"))
                        .unwrap()
                        .judges,
                )
                .unwrap(),
            );
            let mut r = runner();
            let mut ran = Vec::new();
            let res = run(state, &root, &mut r, no_reapply, |s, _| {
                ran.push(s);
                Ok(())
            });
            let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
            if add_exit == 0 {
                res.unwrap();
                assert_eq!(ran.first(), Some(&Step::Plan));
                assert_eq!(saved.seller.judges.unwrap().len(), 2);
            } else {
                let e = res.unwrap_err();
                assert!(
                    e.starts_with("Step 8 (Judges) failed while applying"),
                    "{e}"
                );
                assert!(e.contains("seller-candidate-add"), "{e}");
                assert!(ran.is_empty(), "{ran:?}");
                assert_eq!(saved.seller.judges.unwrap().len(), 1);
            }
        }
    }
}
