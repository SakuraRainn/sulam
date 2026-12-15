//! Linux installer: sulam install --role all|control|node (docs/design/installer.md).

mod config;
mod download;
mod eravon;
mod fsutil;
mod install;
mod paths;
mod preflight;
mod runner;
mod secret;
mod seller;
mod service;
mod state;
mod system;
mod term;
mod tls;

use std::path::PathBuf;
use std::process::ExitCode;

use install::Start;
use paths::Root;
use preflight::Role;
use sulam_core::Network;

const USAGE: &str = "\
Usage:
  sulam preflight [--role all|control|node]
  sulam install --role all|control|node [--network sepolia|op-mainnet|mainnet]
                [--config sulam.toml] [--join <token>]
  sulam install --resume [--join <token>]

preflight  Checks that this server can run Sulam. Changes nothing.
install    Runs preflight, then sets up Sulam (docs/design/installer.md).
           --role node needs --join <token> from a control server.
           --network defaults to sepolia.
           --config answers the installer's questions from a file.
           --resume continues a failed install from the step that failed.";

#[derive(Debug, PartialEq, Eq)]
enum Cmd {
    Help,
    Preflight { role: Role },
    Install { start: Start, join: Option<String> },
}

fn parse(args: &[String]) -> Result<Cmd, String> {
    let Some((cmd, rest)) = args.split_first() else {
        return Ok(Cmd::Help);
    };
    if matches!(cmd.as_str(), "-h" | "--help" | "help") {
        return Ok(Cmd::Help);
    }

    let mut role = None;
    let mut network = None;
    let mut join = None;
    let mut config = None;
    let mut resume = false;
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "-h" | "--help" => return Ok(Cmd::Help),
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
                    format!("unknown network {v:?}; use sepolia, op-mainnet or mainnet")
                })?);
            }
            "--join" => join = Some(value()?.clone()),
            "--config" => config = Some(PathBuf::from(value()?)),
            "--resume" => resume = true,
            "--adopt" => {
                return Err(format!("{flag} is not implemented yet"));
            }
            other => return Err(format!("unknown option {other:?}")),
        }
    }

    match cmd.as_str() {
        "preflight" => {
            if network.is_some() || join.is_some() || config.is_some() || resume {
                return Err("preflight takes only --role".into());
            }
            Ok(Cmd::Preflight {
                role: role.unwrap_or(Role::All),
            })
        }
        "install" if resume => {
            if role.is_some() || network.is_some() || config.is_some() {
                return Err(
                    "--resume takes the role, network and config recorded by the first run".into(),
                );
            }
            Ok(Cmd::Install {
                start: Start::Resume,
                join,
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
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role,
                    network: network.unwrap_or(Network::Sepolia),
                    config,
                },
                join,
            })
        }
        other => Err(format!("unknown command {other:?}")),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match parse(&args) {
        Ok(cmd) => cmd,
        Err(e) => {
            eprintln!("sulam: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    match cmd {
        Cmd::Help => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Cmd::Preflight { role } => {
            if preflight_passes(role) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Cmd::Install { start, join: _ } => match install(&start) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("sulam: {e}");
                ExitCode::FAILURE
            }
        },
    }
}

fn preflight_passes(role: Role) -> bool {
    let report = preflight::run(role);
    println!("{report}");
    if report.failed() > 0 {
        eprintln!("sulam: fix the failed checks, then run this again.");
        return false;
    }
    true
}

fn install(start: &Start) -> Result<(), String> {
    let root = Root::from_env();
    if !root.is_system() {
        println!(
            "{} is set: writing under {:?}; system commands are only printed.",
            paths::ROOT_ENV,
            root.path("/")
        );
    }
    let state = install::prepare(start, &root)?;
    let (role, network) = (state.role(), state.network());
    if let (Start::Resume, Some(next)) = (start, state.next_step()) {
        println!("Resuming the install (role {}) at {next}.", role.name());
    }
    if !preflight_passes(role) {
        return Err("preflight failed".into());
    }
    let mut system = runner::System;
    let mut dry = runner::DryRun;
    let runner: &mut dyn runner::Runner = if root.is_system() {
        &mut system
    } else {
        &mut dry
    };
    install::run(state, &root, runner, system::reapply, install::step)?;
    println!(
        "Install for role {} on {}: all steps done.",
        role.name(),
        network.name()
    );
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
                    config: None
                },
                join: None
            })
        );
        assert_eq!(
            p("install --role control --network op-mainnet --config sulam.toml"),
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role: Role::Control,
                    network: Network::OpMainnet,
                    config: Some("sulam.toml".into())
                },
                join: None
            })
        );
        assert_eq!(
            p("install --role node --join abc"),
            Ok(Cmd::Install {
                start: Start::Fresh {
                    role: Role::Node,
                    network: Network::Sepolia,
                    config: None
                },
                join: Some("abc".into())
            })
        );
        assert!(p("install").is_err());
        assert!(p("install --role node").is_err());
        assert!(p("install --role all --join abc").is_err());
        assert!(p("install --role all --network goerli").is_err());
        assert!(p("install --role all --resume").is_err());
        assert!(p("install --resume --network sepolia").is_err());
        assert!(p("install --resume --config x.toml").is_err());
        assert!(p("install --role all --config").is_err());
        assert!(p("uninstall").is_err());
    }

    #[test]
    fn resume() {
        assert_eq!(
            p("install --resume"),
            Ok(Cmd::Install {
                start: Start::Resume,
                join: None
            })
        );
        assert_eq!(
            p("install --resume --join abc"),
            Ok(Cmd::Install {
                start: Start::Resume,
                join: Some("abc".into())
            })
        );
    }
}
