//! Linux installer: sulam install --role all|control|node (docs/design/installer.md).

mod again;
mod config;
mod download;
mod eravon;
mod fsutil;
mod handback;
mod install;
mod ipcheck;
mod nodesite;
mod paths;
mod plans;
mod preflight;
#[cfg(test)]
mod release_defaults;
mod runner;
mod secret;
mod seller;
mod service;
mod settings;
mod site;
mod state;
mod system;
mod term;
mod tls;
mod unattended;

use std::net::IpAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use install::{Start, Stop};
use paths::Root;
use preflight::Role;
use sulam_core::{Network, Token};

const USAGE: &str = "\
Usage:
  sulam preflight [--role all|control|node]
  sulam install --role all|control|node [--network sepolia|base|op-mainnet|mainnet]
                [--token usdc|usdt] [--config sulam.toml] [--join <token>]
                [--binaries <dir> | --from-release] [--record <file>]
                [--no-record-check] [--unattended]
  sulam install --resume [--config sulam.toml] [--join <token>]
                [--binaries <dir> | --from-release] [--record <file>]
                [--no-record-check] [--unattended]
  sudo sulam hand-back
  sulam ip-check [--ip <addr>] [--databases] [--config sulam.toml]
  sulam plan list
  sulam plan add --id <id> --title <text> --gb <n> --days <n> --price <amount>
                 [--delivery-hours <n>] [--order-limit <n>]
  sulam plan retire <id> [--last]

preflight  Checks that this server can run Sulam. Changes nothing.
install    Runs preflight, then sets up Sulam (docs/design/installer.md).
           --role node needs --join <token> from a control server
             (`sulam-control node add`); --join - reads it from the
             first line of stdin, out of the process list.
           --network defaults to base, where money is real; use
             sepolia for a test.
           --token is what the service is paid in: usdc (the default) or
             usdt. One install takes one token; it cannot change later.
           --config answers the installer's questions from a file.
           --resume continues a failed install from the step that failed.
             It reads the recorded --config file again. --config is only for
             an install that has none yet.
           --binaries takes Sulam's own programs (sulam-control,
             sulam-node) from a folder of builds made from source,
             instead of a pinned release. Sepolia only.
           --from-release replaces the local builds an earlier --binaries
             run installed with the release's own programs, downloaded and
             checked as in step 1. Not with --binaries.
           Step 1 checks the release against its record in Zikaron
             (docs/design/release.md); --record reads a copy of the
             release ledger (sulam-releases.zkit) from a file instead of
             the wiki. On Sepolia only --record is read, a kit of the
             Sepolia test root; without it, the pins only, with a note.
             Off Sepolia, a release with no record stops step 1;
             --no-record-check installs it with only the pins checked and
             says so at the end. A withdrawn release is never installed.
           --unattended asks nothing, terminal or not: every answer comes
             from --config (docs/design/unattended.md). The recovery words
             go to /root/sulam-recovery-words.txt; the shop stays closed
             until the owner runs `sudo sulam hand-back`. Exit 3: waiting
             for funds; send them, then run --resume --unattended.
hand-back  Run by the owner on a terminal after an unattended install:
             takes root back, rotates the seller key to new recovery
             words, sets a new vault passcode and opens the shop.
ip-check   Shows how this server's public IP looks to DNS blacklists and,
             with --databases or a yes, to public IP databases; prints a
             link to test it from China. Stores nothing.
           --ip checks that address; default: [node] ip from --config,
             else the first public address on this server.
plan       Adds or retires a plan on the control server, as root
             (docs/design/plans.md): changes sulam.toml, the Eravon offer
             and the shop together. Each transaction is asked for.
           list shows each plan, whether it is for sale, its offer's
             expiry and its running orders. Changes nothing.
           add publishes a new plan (an id is used once) and lists it
             last in the shop; --delivery-hours defaults to 1;
             --order-limit (orders Eravon opens, then it takes the plan
             off sale) to 50, 0 for none. A price low for the chain's
             gas is warned about. During the install it adds the first
             plan when sulam.toml lists none.
           retire takes a plan off the shop and revokes its offer; orders
             already paid keep working. --last: it is the last plan.";

/// Every command `parse` accepts, besides help. A word not listed here is
/// refused; the manuals name each one (`tests::the_manuals_name_every_word`).
const COMMANDS: &[&str] = &["preflight", "install", "hand-back", "ip-check", "plan"];

/// Every option `parse` accepts after a command other than `plan` and
/// `hand-back`, besides help; refused if not listed, named in the manuals.
const OPTIONS: &[&str] = &[
    "--role",
    "--network",
    "--token",
    "--join",
    "--config",
    "--resume",
    "--binaries",
    "--from-release",
    "--record",
    "--no-record-check",
    "--ip",
    "--databases",
    "--unattended",
    "--adopt",
];

#[derive(Debug, PartialEq, Eq)]
enum Cmd {
    Help,
    Preflight {
        role: Role,
    },
    Install {
        start: Start,
        join: Option<String>,
        binaries: Option<PathBuf>,
        /// `--from-release` (step 1).
        from_release: bool,
        /// `--record <file>` and `--no-record-check` (step 1).
        record: download::RecordOpts,
        /// `--unattended` (docs/design/unattended.md).
        unattended: bool,
    },
    HandBack,
    IpCheck {
        ip: Option<IpAddr>,
        databases: bool,
        config: Option<PathBuf>,
    },
    Plan(plans::PlanCmd),
}

/// The one mistake answered with the right command instead of the usage.
const RESUME_ALONE: &str = "--resume uses the role, network and token of the first run. \
     Leave out --role, --network and --token.";

fn parse(args: &[String]) -> Result<Cmd, String> {
    let Some((cmd, rest)) = args.split_first() else {
        return Ok(Cmd::Help);
    };
    if matches!(cmd.as_str(), "-h" | "--help" | "help") {
        return Ok(Cmd::Help);
    }
    if !COMMANDS.contains(&cmd.as_str()) {
        return Err(format!("unknown command {cmd:?}"));
    }
    if cmd == "plan" {
        if rest.iter().any(|a| matches!(a.as_str(), "-h" | "--help")) {
            return Ok(Cmd::Help);
        }
        return plans::parse(rest).map(Cmd::Plan);
    }
    if cmd == "hand-back" {
        return match rest.first().map(String::as_str) {
            None => Ok(Cmd::HandBack),
            Some("-h" | "--help") => Ok(Cmd::Help),
            Some("--unattended") => {
                Err("hand-back is for the owner, on a terminal: it refuses --unattended".into())
            }
            Some(other) => Err(format!("hand-back takes no options; got {other:?}")),
        };
    }

    let mut role = None;
    let mut network = None;
    let mut token = None;
    let mut join = None;
    let mut config = None;
    let mut resume = false;
    let mut binaries = None;
    let mut from_release = false;
    let mut record = download::RecordOpts::default();
    let mut ip = None;
    let mut databases = false;
    let mut unattended = false;
    let mut adopt = false;
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        if matches!(flag.as_str(), "-h" | "--help") {
            return Ok(Cmd::Help);
        }
        if !OPTIONS.contains(&flag.as_str()) {
            return Err(format!("unknown option {flag:?}"));
        }
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--role" => {
                let v = value()?;
                role = Some(
                    Role::parse(v)
                        .ok_or_else(|| format!("unknown role {v:?}; use all, control or node"))?,
                );
            }
            "--network" => {
                let v = value()?;
                network = Some(Network::from_name(v).ok_or_else(|| {
                    format!("unknown network {v:?}; use sepolia, base, op-mainnet or mainnet")
                })?);
            }
            "--token" => {
                let v = value()?;
                token = Some(
                    Token::from_name(v)
                        .ok_or_else(|| format!("unknown token {v:?}; use usdc or usdt"))?,
                );
            }
            "--join" => join = Some(value()?.clone()),
            "--config" => config = Some(PathBuf::from(value()?)),
            "--resume" => resume = true,
            "--binaries" => binaries = Some(PathBuf::from(value()?)),
            "--from-release" => from_release = true,
            "--record" => record.file = Some(PathBuf::from(value()?)),
            "--no-record-check" => record.skip = true,
            "--ip" => {
                let v = value()?;
                let a: IpAddr = v
                    .parse()
                    .map_err(|_| format!("--ip {v:?}: not an IP address"))?;
                if !preflight::is_public(a) {
                    return Err(format!("--ip {a}: not a public address"));
                }
                ip = Some(a);
            }
            "--databases" => databases = true,
            "--unattended" => unattended = true,
            "--adopt" => adopt = true,
            other => return Err(format!("unknown option {other:?}")),
        }
    }

    if adopt && unattended {
        return Err("--adopt is not supported with --unattended".into());
    }
    if adopt {
        return Err("--adopt is not implemented yet".into());
    }
    if cmd != "install" && unattended {
        return Err("--unattended is only for install".into());
    }
    if cmd != "install" && from_release {
        return Err("--from-release is only for install".into());
    }
    if binaries.is_some() && from_release {
        return Err("--from-release: not with --binaries".into());
    }
    if cmd != "install" && record != download::RecordOpts::default() {
        return Err("--record and --no-record-check are only for install".into());
    }
    if cmd != "ip-check" && (ip.is_some() || databases) {
        return Err("--ip and --databases are only for ip-check".into());
    }
    match cmd.as_str() {
        "ip-check" => {
            if role.is_some()
                || network.is_some()
                || token.is_some()
                || join.is_some()
                || resume
                || binaries.is_some()
            {
                return Err("ip-check takes only --ip, --databases and --config".into());
            }
            Ok(Cmd::IpCheck {
                ip,
                databases,
                config,
            })
        }
        "preflight" => {
            if network.is_some()
                || token.is_some()
                || join.is_some()
                || config.is_some()
                || resume
                || binaries.is_some()
            {
                return Err("preflight takes only --role".into());
            }
            Ok(Cmd::Preflight {
                role: role.unwrap_or(Role::All),
            })
        }
        "install" if resume => {
            if role.is_some() || network.is_some() || token.is_some() {
                let mut run = again::resume(
                    &again::program(),
                    config.as_deref(),
                    binaries.as_deref(),
                    &record,
                );
                for (given, option) in [
                    (from_release, " --from-release"),
                    (join.is_some(), " --join <token>"),
                    (unattended, " --unattended"),
                ] {
                    if given {
                        run.push_str(option);
                    }
                }
                return Err(format!("{RESUME_ALONE} Run:\n  {run}"));
            }
            Ok(Cmd::Install {
                start: Start::Resume { config },
                join,
                binaries,
                from_release,
                record,
                unattended,
            })
        }
        "install" => {
            let role = role.ok_or("install needs --role all, control or node")?;
            match (role, &join) {
                (Role::Node, None) => return Err("--role node needs --join <token>".into()),
                (Role::All | Role::Control, Some(_)) => {
                    return Err("--join is only for --role node".into());
                }
                _ => {}
            }
            let network = network.unwrap_or(Network::Base);
            // Before anything runs, not even preflight.
            if binaries.is_some() && network != Network::Sepolia {
                return Err(download::SEPOLIA_ONLY.into());
            }
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role,
                    network,
                    token: token.unwrap_or(Token::Usdc),
                    config,
                },
                join,
                binaries,
                from_release,
                record,
                unattended,
            })
        }
        other => Err(format!("unknown command {other:?}")),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match parse(&args) {
        Ok(cmd) => cmd,
        Err(e) if e.starts_with(RESUME_ALONE) => {
            eprintln!("sulam: {e}");
            return ExitCode::from(2);
        }
        Err(e) => {
            eprintln!("sulam: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    match cmd {
        Cmd::Help => {
            sulam_core::outln!("{USAGE}");
            ExitCode::SUCCESS
        }
        Cmd::Preflight { role } => {
            if preflight_passes(role, false, &preflight::Addresses::default()) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Cmd::IpCheck {
            ip,
            databases,
            config,
        } => ip_check(ip, databases, config.as_deref()),
        Cmd::Plan(cmd) => match plans::run(&cmd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("sulam: {e}");
                ExitCode::FAILURE
            }
        },
        Cmd::HandBack => match handback::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("sulam: {e}");
                ExitCode::FAILURE
            }
        },
        Cmd::Install {
            start,
            join,
            binaries,
            from_release,
            record,
            unattended,
        } => match join_token(join).map_err(Stop::from).and_then(|join| {
            install(
                &start,
                (binaries.as_deref(), from_release),
                record,
                join,
                unattended,
            )
        }) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("sulam: {e}");
                ExitCode::from(e.exit_code())
            }
        },
    }
}

/// The user who ran this through sudo (`SUDO_USER`), unless it is root.
fn sudo_user() -> Option<String> {
    std::env::var("SUDO_USER")
        .ok()
        .filter(|u| !u.is_empty() && u != "root")
}

/// `--join -`: the token from the first line of stdin, so it is not in the
/// process list or the shell's history. Any other value is the token.
fn join_token(join: Option<String>) -> Result<Option<String>, String> {
    match join.as_deref() {
        Some("-") => {
            let mut line = String::new();
            std::io::stdin()
                .read_line(&mut line)
                .map_err(|e| format!("--join -: cannot read stdin: {e}"))?;
            let t = line.trim();
            if t.is_empty() {
                return Err("--join -: no token on stdin".into());
            }
            Ok(Some(t.to_string()))
        }
        _ => Ok(join),
    }
}

/// `sulam ip-check`: exits 0 whatever it finds; 1 when there is no IP to
/// check or the config cannot be read.
fn ip_check(ip: Option<IpAddr>, databases: bool, config: Option<&std::path::Path>) -> ExitCode {
    let ip = match ip {
        Some(ip) => Some(ip),
        None => match config::Config::load(config) {
            Ok(c) => ipcheck::node_ip(&c, &preflight::public_addrs()),
            Err(e) => {
                eprintln!("sulam: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    let Some(ip) = ip else {
        eprintln!(
            "sulam: no public address on this server's interfaces; give one with --ip \
             (this check asks no outside service for it)."
        );
        return ExitCode::FAILURE;
    };
    let mut fetcher = ipcheck::databases::HttpsFetcher::new();
    let report = ipcheck::command(
        ip,
        databases,
        &mut ipcheck::Deps {
            lookup: &ipcheck::dnsbl::system_lookup,
            fetcher: &mut fetcher,
            term: &mut term::Tty,
        },
    );
    sulam_core::outln!("{report}");
    ExitCode::SUCCESS
}

/// Step 0's IP check, after the other preflight checks, on a role that
/// runs a node. Advice only: it never stops the install, and a rerun just
/// checks again.
fn install_ip_check(role: Role, config: &config::Config, unattended: bool) {
    if !matches!(role, Role::All | Role::Node) {
        return;
    }
    let ip = ipcheck::node_ip(config, &preflight::public_addrs());
    let mut fetcher = ipcheck::databases::HttpsFetcher::new();
    let mut tty = term::Tty;
    let mut silent = unattended::Silent;
    let term: &mut dyn term::Term = if unattended { &mut silent } else { &mut tty };
    let done = ipcheck::in_install(
        ip,
        config.node.ip_check,
        &mut ipcheck::Deps {
            lookup: &ipcheck::dnsbl::system_lookup,
            fetcher: &mut fetcher,
            term,
        },
    );
    match done {
        ipcheck::InInstall::Off => {
            sulam_core::outln!("IP check: off ([node] ip_check = \"off\").")
        }
        ipcheck::InInstall::Skipped(line) => sulam_core::outln!("{line}"),
        ipcheck::InInstall::Ran(report) => sulam_core::outln!("{report}"),
    }
}

fn preflight_passes(
    role: Role,
    operator_serves_80: bool,
    addresses: &preflight::Addresses,
) -> bool {
    let report = preflight::run(role, operator_serves_80, addresses);
    sulam_core::outln!("{report}");
    if report.failed() > 0 {
        eprintln!("sulam: fix the failed checks, then run this again.");
        return false;
    }
    true
}

fn install(
    start: &Start,
    (binaries, from_release): (Option<&std::path::Path>, bool),
    record: download::RecordOpts,
    join: Option<String>,
    unattended: bool,
) -> Result<(), Stop> {
    let root = Root::from_env();
    if !root.is_system() {
        sulam_core::outln!(
            "{} is set: writing under {:?}; system commands are only printed.",
            paths::ROOT_ENV,
            root.path("/")
        );
    }
    let mut state = install::prepare(start, &root)?;
    let program = again::program();
    if program != "sulam" {
        sulam_core::outln!("Where a message says `sulam`, type {program} on this server.");
    }
    // Recorded once preflight has passed, with the state; kept until the
    // hand-back finishes (docs/design/unattended.md).
    if unattended && !state.unattended {
        state.unattended = true;
        state.install_user = sudo_user();
    } else if state.unattended && !unattended {
        sulam_core::outln!(
            "This install is unattended (recorded in {}): it asks nothing, as with              --unattended, until `sudo sulam hand-back` finishes.",
            paths::STATE
        );
    }
    unattended::remind(&root);
    // With --resume the network is the one recorded: checked here, before
    // preflight or any step.
    let binaries = binaries
        .map(|dir| install::check_binaries(&state, dir))
        .transpose()?;
    let record = download::RecordOpts {
        file: record
            .file
            .map(|f| {
                f.canonicalize()
                    .map_err(|e| format!("--record: cannot read {}: {e}", f.display()))
            })
            .transpose()?,
        ..record
    };
    let (role, network) = (state.role(), state.network());
    if join.is_some() && role != Role::Node {
        return Err("--join is only for --role node".into());
    }
    if let (Start::Resume { .. }, Some(next)) = (start, state.next_step()) {
        sulam_core::outln!("Resuming the install (role {}) at {next}.", role.name());
    }
    let config = config::Config::load(state.config.as_deref())?;
    settings::say_if_missing(
        &state,
        &again::resume(&program, None, binaries.as_deref(), &record),
        matches!(start, Start::Fresh { .. }),
        &mut term::Tty,
    )?;
    if state.unattended {
        let missing = unattended::missing(&state, &config, &root);
        if !missing.is_empty() {
            return Err(unattended::refusal(&missing, state.config.as_deref()).into());
        }
        sulam_core::outln!("{}", unattended::root_controls());
    }
    // With `[node] site_target` the operator's web server holds port 80.
    let operator_serves_80 = config.node.site_target.is_some();
    let addresses = preflight::Addresses {
        network: Some(network),
        shop: config.server.ip,
        node: config.node.ip,
        shop_domain: config.server.domain.clone(),
        node_domain: config.node.domain.clone(),
    };
    if !preflight_passes(role, operator_serves_80, &addresses) {
        return Err("preflight failed".into());
    }
    install_ip_check(role, &config, state.unattended);
    let mut system = runner::System;
    let mut dry = runner::DryRun;
    let runner: &mut dyn runner::Runner = if root.is_system() {
        &mut system
    } else {
        &mut dry
    };
    install::run_with(
        state,
        &root,
        runner,
        (binaries, from_release, join, record),
        download::refresh,
        system::reapply,
        install::step,
    )?;
    sulam_core::outln!(
        "Install for role {} on {}: all steps done.",
        role.name(),
        network.name()
    );
    if let Some(s) = state::State::load(&root.path(paths::STATE))? {
        let local = s.local_builds();
        if !local.is_empty() {
            sulam_core::outln!(
                "This install runs local builds of {} (built from source, not a pinned \
                 release, not recorded in Zikaron). Sepolia only.",
                local.join(", ")
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &str) -> Result<Cmd, String> {
        parse(
            &args
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn help() {
        assert_eq!(p(""), Ok(Cmd::Help));
        assert_eq!(p("--help"), Ok(Cmd::Help));
        assert_eq!(p("install --help"), Ok(Cmd::Help));
    }

    #[test]
    fn preflight() {
        assert_eq!(p("preflight"), Ok(Cmd::Preflight { role: Role::All }));
        assert_eq!(
            p("preflight --role node"),
            Ok(Cmd::Preflight { role: Role::Node })
        );
        assert!(p("preflight --network sepolia").is_err());
        assert!(p("preflight --role web").is_err());
        assert!(p("preflight --role").is_err());
        assert!(p("preflight --resume").is_err());
        assert!(p("preflight --config x.toml").is_err());
    }

    #[test]
    fn install() {
        // The command from docs/design/installer.md, "Setup flow".
        assert_eq!(
            p("install --role all --network sepolia"),
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role: Role::All,
                    network: Network::Sepolia,
                    token: Token::Usdc,
                    config: None
                },
                join: None,
                binaries: None,
                from_release: false,
                record: Default::default(),
                unattended: false
            })
        );
        assert_eq!(
            p("install --role control --network op-mainnet --config sulam.toml"),
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role: Role::Control,
                    network: Network::OpMainnet,
                    token: Token::Usdc,
                    config: Some("sulam.toml".into())
                },
                join: None,
                binaries: None,
                from_release: false,
                record: Default::default(),
                unattended: false
            })
        );
        assert_eq!(
            p("install --role all --network base"),
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role: Role::All,
                    network: Network::Base,
                    token: Token::Usdc,
                    config: None
                },
                join: None,
                binaries: None,
                from_release: false,
                record: Default::default(),
                unattended: false
            })
        );
        assert_eq!(
            p("install --role all --network arbitrum"),
            Err("unknown network \"arbitrum\"; use sepolia, base, op-mainnet or mainnet".into())
        );
        assert_eq!(
            p("install --role node --join abc"),
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role: Role::Node,
                    network: Network::Base,
                    token: Token::Usdc,
                    config: None
                },
                join: Some("abc".into()),
                binaries: None,
                from_release: false,
                record: Default::default(),
                unattended: false
            })
        );
        assert!(p("install").is_err());
        assert!(p("install --role node").is_err());
        assert!(p("install --role all --join abc").is_err());
        assert!(p("install --role all --network goerli").is_err());
        assert!(p("install --role all --resume").is_err());
        assert!(p("install --resume --network sepolia").is_err());
        assert_eq!(
            p("install --role all --network sepolia --binaries /b --resume").unwrap_err(),
            format!("{RESUME_ALONE} Run:\n  sudo sulam install --resume --binaries /b")
        );
        assert_eq!(
            p("install --role node --resume --join secret").unwrap_err(),
            format!("{RESUME_ALONE} Run:\n  sudo sulam install --resume --join <token>")
        );
        assert_eq!(
            p("install --resume --config x.toml --role all").unwrap_err(),
            format!("{RESUME_ALONE} Run:\n  sudo sulam install --resume --config x.toml")
        );
        assert!(!RESUME_ALONE.contains("--config"));
        assert!(p("install --resume --token usdt").is_err());
        assert!(p("preflight --token usdt").is_err());
        assert!(p("ip-check --token usdt").is_err());
        assert!(p("install --role all --token").is_err());
        assert!(p("install --role all --config").is_err());
        assert!(p("uninstall").is_err());
    }

    #[test]
    fn token() {
        assert_eq!(
            p("install --role all --network base --token usdt"),
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role: Role::All,
                    network: Network::Base,
                    token: Token::Usdt,
                    config: None
                },
                join: None,
                binaries: None,
                from_release: false,
                record: Default::default(),
                unattended: false
            })
        );
        assert_eq!(
            p("install --role control --token usdc"),
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role: Role::Control,
                    network: Network::Base,
                    token: Token::Usdc,
                    config: None
                },
                join: None,
                binaries: None,
                from_release: false,
                record: Default::default(),
                unattended: false
            })
        );
        for bad in ["dai", "USDT", "tether"] {
            assert_eq!(
                p(&format!("install --role all --token {bad}")),
                Err(format!("unknown token {bad:?}; use usdc or usdt"))
            );
        }
    }

    #[test]
    fn record_options_are_for_install_and_resume_only() {
        let want = |start: Start| {
            Ok(Cmd::Install {
                start,
                join: None,
                binaries: None,
                from_release: false,
                record: download::RecordOpts {
                    skip: true,
                    file: Some("/root/sulam-releases.zkit".into()),
                },
                unattended: false,
            })
        };
        assert_eq!(
            p(
                "install --role all --network base --record /root/sulam-releases.zkit --no-record-check"
            ),
            want(Start::Fresh {
                role: Role::All,
                network: Network::Base,
                token: Token::Usdc,
                config: None
            })
        );
        assert_eq!(
            p("install --resume --no-record-check --record /root/sulam-releases.zkit"),
            want(Start::Resume { config: None })
        );
        assert_eq!(
            p("install --role all --record"),
            Err("--record needs a value".into())
        );
        for cmd in ["preflight --no-record-check", "ip-check --record x"] {
            assert_eq!(
                p(cmd),
                Err("--record and --no-record-check are only for install".into()),
                "{cmd}"
            );
        }
    }

    #[test]
    fn binaries() {
        assert_eq!(
            p("install --role all --network sepolia --binaries /root/builds"),
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role: Role::All,
                    network: Network::Sepolia,
                    token: Token::Usdc,
                    config: None
                },
                join: None,
                binaries: Some("/root/builds".into()),
                from_release: false,
                record: Default::default(),
                unattended: false
            })
        );
        assert_eq!(
            p("install --resume --binaries b"),
            Ok(Cmd::Install {
                start: Start::Resume { config: None },
                join: None,
                binaries: Some("b".into()),
                from_release: false,
                record: Default::default(),
                unattended: false
            })
        );
        // Refused before anything runs, preflight included.
        // Without --network it is Base, so a build from source is refused too.
        assert_eq!(
            p("install --role all --binaries b"),
            Err(download::SEPOLIA_ONLY.into())
        );
        for net in ["base", "op-mainnet", "mainnet"] {
            assert_eq!(
                p(&format!("install --role all --network {net} --binaries b")),
                Err(download::SEPOLIA_ONLY.into())
            );
            assert_eq!(
                p(&format!(
                    "install --role control --binaries b --network {net}"
                )),
                Err(download::SEPOLIA_ONLY.into())
            );
        }
        assert!(p("install --role all --binaries").is_err());
        assert!(p("preflight --binaries b").is_err());
    }

    #[test]
    fn from_release() {
        // With --resume and with a fresh install, Sepolia or not.
        assert_eq!(
            p("install --resume --from-release"),
            Ok(Cmd::Install {
                start: Start::Resume { config: None },
                join: None,
                binaries: None,
                from_release: true,
                record: Default::default(),
                unattended: false
            })
        );
        for net in ["sepolia", "base", "op-mainnet", "mainnet"] {
            let Ok(Cmd::Install { from_release, .. }) = p(&format!(
                "install --role all --network {net} --from-release"
            )) else {
                panic!("{net}: refused");
            };
            assert!(from_release, "{net}");
        }
        // Not with --binaries, in either order.
        for args in [
            "install --resume --from-release --binaries b",
            "install --role all --binaries b --from-release",
        ] {
            assert_eq!(
                p(args),
                Err("--from-release: not with --binaries".into()),
                "{args}"
            );
        }
        assert!(p("preflight --from-release").is_err());
        assert!(p("ip-check --from-release").is_err());
    }

    #[test]
    fn ip_check() {
        assert_eq!(
            p("ip-check"),
            Ok(Cmd::IpCheck {
                ip: None,
                databases: false,
                config: None
            })
        );
        assert_eq!(
            p("ip-check --ip 45.77.10.5 --databases"),
            Ok(Cmd::IpCheck {
                ip: Some("45.77.10.5".parse().unwrap()),
                databases: true,
                config: None
            })
        );
        assert_eq!(
            p("ip-check --config sulam.toml"),
            Ok(Cmd::IpCheck {
                ip: None,
                databases: false,
                config: Some("sulam.toml".into())
            })
        );
        assert!(p("ip-check --ip").is_err());
        assert!(p("ip-check --ip node.example").is_err());
        assert!(p("ip-check --ip 10.0.0.2").is_err());
        assert!(p("ip-check --role node").is_err());
        assert!(p("ip-check --resume").is_err());
        assert!(p("preflight --databases").is_err());
        assert!(p("install --role all --ip 45.77.10.5").is_err());
    }

    #[test]
    fn plan() {
        assert_eq!(p("plan list"), Ok(Cmd::Plan(plans::PlanCmd::List)));
        assert_eq!(
            p("plan add --id p500 --title Big --gb 500 --days 30 --price 20"),
            Ok(Cmd::Plan(plans::PlanCmd::Add(config::Plan {
                id: "p500".into(),
                title: "Big".into(),
                gb: 500,
                days: 30,
                price: "20".into(),
                delivery_hours: 1,
                order_limit: 50,
            })))
        );
        assert_eq!(
            p("plan add --id p5 --title T --gb 5 --days 7 --price 1.5 --delivery-hours 3"),
            Ok(Cmd::Plan(plans::PlanCmd::Add(config::Plan {
                id: "p5".into(),
                title: "T".into(),
                gb: 5,
                days: 7,
                price: "1.5".into(),
                delivery_hours: 3,
                order_limit: 50,
            })))
        );
        match p("plan add --id p5 --title T --gb 5 --days 7 --price 1 --order-limit 0") {
            Ok(Cmd::Plan(plans::PlanCmd::Add(plan))) => assert_eq!(plan.order_limit, 0),
            other => panic!("{other:?}"),
        }
        assert!(p("plan add --id p5 --title T --gb 5 --days 7 --price 1 --order-limit x").is_err());
        assert_eq!(
            p("plan retire p100"),
            Ok(Cmd::Plan(plans::PlanCmd::Retire {
                id: "p100".into(),
                last: false
            }))
        );
        assert_eq!(
            p("plan retire --last p100"),
            Ok(Cmd::Plan(plans::PlanCmd::Retire {
                id: "p100".into(),
                last: true
            }))
        );
        assert_eq!(p("plan --help"), Ok(Cmd::Help));
        for bad in [
            "plan",
            "plan show",
            "plan list --all",
            "plan add --id p1 --title T --gb 1 --days 30",
            "plan add --id p1 --title T --gb x --days 30 --price 1",
            "plan add --id p1 --title T --gb 1 --days 30 --price 1 --price 2",
            "plan add --id p1 --title T --gb 1 --days 99999999999 --price 1",
            "plan add --id p1 --title T --gb 1 --days 30 --price 1 --role all",
            "plan add --id",
            "plan retire",
            "plan retire p1 p2",
            "plan retire p1 --force",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn unattended() {
        assert_eq!(
            p("install --role all --config s.toml --unattended"),
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role: Role::All,
                    network: Network::Base,
                    token: Token::Usdc,
                    config: Some("s.toml".into())
                },
                join: None,
                binaries: None,
                from_release: false,
                record: Default::default(),
                unattended: true
            })
        );
        assert_eq!(
            p("install --resume --unattended"),
            Ok(Cmd::Install {
                start: Start::Resume { config: None },
                join: None,
                binaries: None,
                from_release: false,
                record: Default::default(),
                unattended: true
            })
        );
        // --adopt is refused with --unattended, in either order.
        for bad in [
            "install --role all --unattended --adopt",
            "install --role all --adopt --unattended",
        ] {
            assert_eq!(
                p(bad),
                Err("--adopt is not supported with --unattended".into()),
                "{bad}"
            );
        }
        assert!(p("preflight --unattended").is_err());
        assert!(p("ip-check --unattended").is_err());
    }

    #[test]
    fn hand_back() {
        assert_eq!(p("hand-back"), Ok(Cmd::HandBack));
        assert_eq!(p("hand-back --help"), Ok(Cmd::Help));
        assert!(
            p("hand-back --unattended")
                .unwrap_err()
                .contains("refuses --unattended")
        );
        assert!(p("hand-back --force").is_err());
    }

    #[test]
    fn resume() {
        assert_eq!(
            p("install --resume"),
            Ok(Cmd::Install {
                start: Start::Resume { config: None },
                join: None,
                binaries: None,
                from_release: false,
                record: Default::default(),
                unattended: false
            })
        );
        assert_eq!(
            p("install --resume --join abc"),
            Ok(Cmd::Install {
                start: Start::Resume { config: None },
                join: Some("abc".into()),
                binaries: None,
                from_release: false,
                record: Default::default(),
                unattended: false
            })
        );
        assert_eq!(
            p("install --resume --config s.toml"),
            Ok(Cmd::Install {
                start: Start::Resume {
                    config: Some("s.toml".into())
                },
                join: None,
                binaries: None,
                from_release: false,
                record: Default::default(),
                unattended: false
            })
        );
    }

    /// The English and the Chinese manual name every command, option and
    /// choice the parser accepts (docs/man).
    #[test]
    fn the_manuals_name_every_word() {
        let mut words: Vec<String> = COMMANDS.iter().map(|c| c.to_string()).collect();
        words.extend(OPTIONS.iter().map(|o| o.to_string()));
        words.extend(plans::COMMANDS.iter().map(|c| format!("plan {c}")));
        words.extend(plans::ADD_OPTIONS.iter().map(|o| o.to_string()));
        words.extend(plans::RETIRE_OPTIONS.iter().map(|o| o.to_string()));
        words.extend(Network::ALL.iter().map(|n| n.name().to_string()));
        words.extend(Token::ALL.iter().map(|t| t.name().to_string()));
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        for page in ["man8/sulam.8", "zh_CN/man8/sulam.8"] {
            let path = format!("{}/../../docs/man/{page}", env!("CARGO_MANIFEST_DIR"));
            let text = std::fs::read_to_string(&path).unwrap();
            let missing = sulam_core::manual::missing(&text, &words);
            assert!(missing.is_empty(), "{page} does not name {missing:?}");
        }
        // Each listed word is one the parser takes.
        for o in OPTIONS {
            let e = p(&format!("install {o}")).err().unwrap_or_default();
            assert!(!e.contains("unknown option"), "{o}: {e}");
        }
        for c in COMMANDS {
            let e = p(c).err().unwrap_or_default();
            assert!(!e.contains("unknown command"), "{c}: {e}");
        }
    }
}
