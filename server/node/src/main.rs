//! sulam-node: proxy node, Xray (VLESS) + Hysteria 2, no activity logs
//! (docs/design/node.md).
//!
//! ```text
//! sulam-node [run]                 run the node (the systemd unit's ExecStart)
//! sulam-node join [options] -      join with the token read from stdin
//! sulam-node join [options] TOKEN  join with the token as an argument
//! sulam-node configure --host HOST [--listen ADDR] [site options]
//!                                  set the host, the listen address and the
//!                                  site of a joined node (prints "changed"
//!                                  or "unchanged"; what is not given is
//!                                  cleared)
//! sulam-node leave                 delete credentials and counters (stop the service first)
//! sulam-node version
//!
//! join options:
//!   --host HOST                    this node's public host name or address (required)
//!   --name LABEL                   label shown in the console (default: the host)
//!   --reality-target HOST:PORT     Reality's target site (a node without --domain)
//!   --reality-server-name NAME     server name clients send to Reality (idem)
//!   --vless-port PORT              default 443
//!   --hy2-port PORT                default 443
//!   --listen ADDR                  the one address of this server that
//!                                  VLESS, Hysteria and port 80 listen on
//!                                  (default: all); for a node whose shop
//!                                  has an address of its own
//!
//! site options (docs/design/node.md, "Looking like an ordinary website"):
//!   --domain NAME                  the node's own domain
//!   --site DIR                     a folder of static files to serve
//!   --site-target HOST:PORT        the operator's own HTTPS server on loopback
//!   --site-name NAME               the name on the placeholder page
//!   --acme-directory URL           default Let's Encrypt production
//!   --acme-agreed                  the operator agreed to the ACME server's terms
//! ```
//!
//! The token holds a secret: pass it on stdin (`-`), not as an argument,
//! where other users of the server could read it from the process list.

use std::io::Read as _;
use std::process::ExitCode;

use sulam_node::join::{self, JoinArgs, Joined, SiteFlags};
use sulam_node::paths::Root;
use sulam_node::run::{self, Options, Outcome};
use sulam_node::{error, info};

/// Every command `main` accepts; a word that is not one prints the usage.
/// The manuals name each one, and each option below
/// (`tests::the_manuals_name_every_word`).
const COMMANDS: &[&str] = &["run", "join", "configure", "leave", "version", "--version"];

/// `join`'s own options, besides the site options ([`SiteFlags`]).
const JOIN_OPTIONS: &[&str] = &[
    "--host",
    "--name",
    "--listen",
    "--reality-target",
    "--reality-server-name",
    "--vless-port",
    "--hy2-port",
];

/// `configure`'s own options, besides the site options ([`SiteFlags`]).
const CONFIGURE_OPTIONS: &[&str] = &["--host", "--listen"];

fn usage() -> ExitCode {
    eprintln!(
        "usage: sulam-node [run] | join --host HOST [--name LABEL] [--reality-target HOST:PORT] \
         [--reality-server-name NAME] [--vless-port N] [--hy2-port N] [--listen ADDR] \
         [site options] (- | TOKEN) \
         | configure --host HOST [--listen ADDR] [site options] | leave | version\n\
         site options: --domain NAME [--site DIR | --site-target HOST:PORT] [--site-name NAME] \
         [--acme-directory URL] [--acme-agreed]"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = Root::from_env();
    match args.first().map(String::as_str) {
        Some(c) if !COMMANDS.contains(&c) => usage(),
        None | Some("run") => cmd_run(root),
        Some("join") => cmd_join(root, &args[1..]),
        Some("configure") => cmd_configure(root, &args[1..]),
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

fn cmd_configure(root: Root, args: &[String]) -> ExitCode {
    let mut flags = SiteFlags::default();
    let mut host = String::new();
    let mut listen = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match flags.take(arg, || it.next().cloned()) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => {
                error!("{e}");
                return usage();
            }
        }
        if !CONFIGURE_OPTIONS.contains(&arg.as_str()) {
            return usage();
        }
        match arg.as_str() {
            "--host" => host = it.next().cloned().unwrap_or_default(),
            "--listen" => match join::listen_arg(it.next().map_or("", String::as_str)) {
                Ok(l) => listen = Some(l),
                Err(e) => {
                    error!("{e}");
                    return usage();
                }
            },
            _ => return usage(),
        }
    }
    let result = flags
        .site()
        .and_then(|site| join::configure(&root, &host, listen, site));
    match result {
        Ok(changed) => {
            sulam_core::outln!("{}", if changed { "changed" } else { "unchanged" });
            ExitCode::SUCCESS
        }
        Err(e) => {
            error!("configure failed: {e}");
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
        site: None,
    };
    let mut flags = SiteFlags::default();
    let mut token: Option<String> = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match flags.take(arg, || it.next().cloned()) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => {
                error!("{e}");
                return usage();
            }
        }
        if arg.starts_with("--") && !JOIN_OPTIONS.contains(&arg.as_str()) {
            return usage();
        }
        let mut value = || it.next().cloned();
        match arg.as_str() {
            "--host" => a.host = value().unwrap_or_default(),
            "--name" => a.name = value().unwrap_or_default(),
            "--listen" => match join::listen_arg(&value().unwrap_or_default()) {
                Ok(l) => a.listen = Some(l),
                Err(e) => {
                    error!("{e}");
                    return usage();
                }
            },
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
    a.site = match flags.site() {
        Ok(s) => s,
        Err(e) => {
            error!("{e}");
            return usage();
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The English and the Chinese manual name every command and option
    /// `sulam-node` accepts (docs/man).
    #[test]
    fn the_manuals_name_every_word() {
        let words: Vec<&str> = COMMANDS
            .iter()
            .chain(JOIN_OPTIONS)
            .chain(CONFIGURE_OPTIONS)
            .chain(SiteFlags::FLAGS)
            .chain(SiteFlags::SWITCHES)
            .copied()
            .collect();
        for page in ["man8/sulam-node.8", "zh_CN/man8/sulam-node.8"] {
            let path = format!("{}/../../docs/man/{page}", env!("CARGO_MANIFEST_DIR"));
            let text = std::fs::read_to_string(&path).unwrap();
            let missing = sulam_core::manual::missing(&text, &words);
            assert!(missing.is_empty(), "{page} does not name {missing:?}");
        }
    }
}
