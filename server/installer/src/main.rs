//! Linux installer: sulam install --role all|control|node (docs/design/installer.md).

mod preflight;

use std::process::ExitCode;

use preflight::Role;
use sulam_core::Network;

const USAGE: &str = "\
Usage:
  sulam preflight [--role all|control|node]
  sulam install --role all|control|node [--network sepolia|op-mainnet|mainnet] [--join <token>]

preflight  Checks that this server can run Sulam. Changes nothing.
install    Runs preflight, then sets up Sulam (docs/design/installer.md).
           --role node needs --join <token> from a control server.
           --network defaults to sepolia.";

#[derive(Debug, PartialEq, Eq)]
enum Cmd {
    Help,
    Preflight {
        role: Role,
    },
    Install {
        role: Role,
        network: Network,
        join: Option<String>,
    },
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
            "--resume" | "--config" | "--adopt" => {
                return Err(format!("{flag} is not implemented yet"));
            }
            other => return Err(format!("unknown option {other:?}")),
        }
    }

    match cmd.as_str() {
        "preflight" => {
            if network.is_some() || join.is_some() {
                return Err("preflight takes only --role".into());
            }
            Ok(Cmd::Preflight {
                role: role.unwrap_or(Role::All),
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
                role,
                network: network.unwrap_or(Network::Sepolia),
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

    let role = match cmd {
        Cmd::Help => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Cmd::Preflight { role } | Cmd::Install { role, .. } => role,
    };

    let report = preflight::run(role);
    println!("{report}");
    if report.failed() > 0 {
        eprintln!("sulam: fix the failed checks, then run this again.");
        return ExitCode::FAILURE;
    }

    if let Cmd::Install { network, .. } = cmd {
        eprintln!(
            "sulam: preflight passed; install steps 1–11 on {} are not implemented yet.",
            network.name()
        );
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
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
    }

    #[test]
    fn install() {
        // The command from docs/design/installer.md, "Setup flow".
        assert_eq!(
            p("install --role all --network sepolia"),
            Ok(Cmd::Install {
                role: Role::All,
                network: Network::Sepolia,
                join: None
            })
        );
        assert_eq!(
            p("install --role control --network op-mainnet"),
            Ok(Cmd::Install {
                role: Role::Control,
                network: Network::OpMainnet,
                join: None
            })
        );
        assert_eq!(
            p("install --role node --join abc"),
            Ok(Cmd::Install {
                role: Role::Node,
                network: Network::Sepolia,
                join: Some("abc".into())
            })
        );
        assert!(p("install").is_err());
        assert!(p("install --role node").is_err());
        assert!(p("install --role all --join abc").is_err());
        assert!(p("install --role all --network goerli").is_err());
        assert!(p("install --role all --resume").is_err());
        assert!(p("uninstall").is_err());
    }
}
