//! sulam-node: proxy node, Xray (VLESS) + Hysteria 2, no activity logs
//! (docs/design/node.md).
//!
//! ```text
//! sulam-node [run]                 run the node (the systemd unit's ExecStart)
//! sulam-node join [options] -      join with the token read from stdin
//! sulam-node join [options] TOKEN  join with the token as an argument
//! sulam-node leave                 delete credentials and counters (stop the service first)
//! sulam-node version
//!
//! join options:
//!   --host HOST                    this node's public host name or address (required)
//!   --name LABEL                   label shown in the console (default: the host)
//!   --reality-target HOST:PORT     Reality's target site
//!   --reality-server-name NAME     server name clients send to Reality
//!   --vless-port PORT              default 443
//!   --hy2-port PORT                default 443
//! ```
//!
//! The token holds a secret: pass it on stdin (`-`), not as an argument,
//! where other users of the server could read it from the process list.

use std::io::Read as _;
use std::process::ExitCode;

use sulam_node::join::{self, JoinArgs, Joined};
use sulam_node::paths::Root;
use sulam_node::run::{self, Options, Outcome};
use sulam_node::{error, info};

fn usage() -> ExitCode {
    eprintln!(
        "usage: sulam-node [run] | join --host HOST [--name LABEL] [--reality-target HOST:PORT] \
         [--reality-server-name NAME] [--vless-port N] [--hy2-port N] (- | TOKEN) | leave | version"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = Root::from_env();
    match args.first().map(String::as_str) {
        None | Some("run") => cmd_run(root),
        Some("join") => cmd_join(root, &args[1..]),
        Some("leave") => match run::leave(&root) {
            Ok(()) => {
                info!("credentials, counters and generated configs deleted");
                ExitCode::SUCCESS
            }
            Err(e) => {
                error!("{e}");
                ExitCode::FAILURE
            }
        },
        Some("version" | "--version") => {
            sulam_core::outln!("sulam-node {}", join::VERSION);
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("cannot start the async runtime")
}

fn cmd_run(root: Root) -> ExitCode {
    let rt = runtime();
    let result = rt.block_on(async {
        let shutdown = async {
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("cannot listen for SIGTERM");
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        };
        run::run(Options::new(root), shutdown).await
    });
    match result {
        // Removed: exit 0, so systemd (Restart=on-failure) does not start it again.
        Ok(Outcome::Stopped | Outcome::Removed) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_join(root: Root, args: &[String]) -> ExitCode {
    let mut a = JoinArgs {
        host: String::new(),
        name: String::new(),
        reality_target: join::DEFAULT_REALITY_TARGET.into(),
        reality_server_name: join::DEFAULT_REALITY_SERVER_NAME.into(),
        vless_port: 443,
        hy2_port: 443,
        listen: None,
    };
    let mut token: Option<String> = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned();
        match arg.as_str() {
            "--host" => a.host = value().unwrap_or_default(),
            "--name" => a.name = value().unwrap_or_default(),
            "--reality-target" => a.reality_target = value().unwrap_or_default(),
            "--reality-server-name" => a.reality_server_name = value().unwrap_or_default(),
            "--vless-port" | "--hy2-port" => {
                let Some(port) = value().and_then(|v| v.parse::<u16>().ok()) else {
                    return usage();
                };
                if arg == "--vless-port" {
                    a.vless_port = port;
                } else {
                    a.hy2_port = port;
                }
            }
            "-" => {
                let mut s = String::new();
                if std::io::stdin().read_to_string(&mut s).is_err() {
                    error!("cannot read the join token from stdin");
                    return ExitCode::FAILURE;
                }
                token = Some(s.trim().to_owned());
            }
            t if !t.starts_with("--") && token.is_none() => token = Some(t.to_owned()),
            _ => return usage(),
        }
    }
    let Some(token) = token else {
        return usage();
    };
    if a.name.is_empty() {
        a.name = a.host.clone();
    }
    match runtime().block_on(join::join(&root, &token, &a)) {
        Ok(Joined::New { node_id }) => {
            sulam_core::outln!("joined as node {node_id}");
            ExitCode::SUCCESS
        }
        Ok(Joined::Already { node_id }) => {
            sulam_core::outln!("already joined as node {node_id}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            error!("join failed: {e}");
            ExitCode::FAILURE
        }
    }
}
