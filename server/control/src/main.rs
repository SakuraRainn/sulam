//! `sulam-control`: the control server (docs/design/control.md).
//!
//! ```text
//! sulam-control init   [--config <path>]      make the CA, listener certificate and store
//! sulam-control serve  [--config <path>]      run the server
//! sulam-control node add [--name <label>] [--trial] [--region <text>]
//!                                             print a join token
//! sulam-control node set <node_id> [--trial on|off] [--region <text>]
//!                                             mark a trial node, set its region
//!                                             (`--region ""` clears it)
//! sulam-control node tokens | revoke-token <handle> | remove <node_id> | list
//! sulam-control queue                         orders waiting for a screening decision,
//!                                             and the sanctions list's and payout's state
//! sulam-control sanctions-fetch               fetch the OFAC SDN list (daily timer)
//! sulam-control payout                        pay out the split (daily timer)
//! sulam-control approve <order> [--plan <id>] | reject <order>
//! sulam-control orders | suspend <order> | reinstate <order> | tick
//! sulam-control report show | add <count> | set <count> <n> | draft
//!                                             the quarterly transparency report
//!                                             (`--quarter 2027-Q1`, `--lang en|zh`)
//! sulam-control eravon-helper                 the seller-key helper (its own service)
//! ```
//!
//! `--config` defaults to `/etc/sulam/control/control.json`. Run as root,
//! an admin command (`sudo sulam-control queue`) talks to the admin socket
//! from root's own process; `init` and `sanctions-fetch` start themselves
//! again as the `sulam` user, which owns the state, in a new session and
//! without root's terminal ([`runas`]).

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use sulam_control::app::App;
use sulam_control::config::Config;
use sulam_control::runas::{self, Action, Kind};
use sulam_control::util::Clock;
use sulam_control::{admin, http, log, mgmt, orders, web};

/// Where the config is when `--config` is not given.
const DEFAULT_CONFIG: &str = sulam_core::CONTROL_CONFIG;

const USAGE: &str = "usage: sulam-control [--config <path>] init | serve | node add [--name <label>] [--trial] [--region <text>] | node set <node_id> [--trial on|off] [--region <text>] | node tokens | node revoke-token <handle> | node remove <node_id> | node list | queue | sanctions-fetch | payout | approve <order> [--plan <id>] | reject <order> | orders | suspend <order> | reinstate <order> | report show [--quarter <q>] | report add <count> [--quarter <q>] | report set <count> <n> [--quarter <q>] | report draft [--quarter <q>] [--lang en|zh] | tick | send [on|off] | eravon-helper";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2)
}

/// Every command `parse` accepts; a word that is not one is refused. The
/// manuals name each one (`tests::the_manuals_name_every_word`).
const COMMANDS: &[&str] = &[
    "init",
    "serve",
    "sanctions-fetch",
    "payout",
    "eravon-helper",
    "node add",
    "node set",
    "node tokens",
    "node revoke-token",
    "node remove",
    "node list",
    "queue",
    "approve",
    "reject",
    "orders",
    "suspend",
    "reinstate",
    "report show",
    "report add",
    "report set",
    "report draft",
    "tick",
    "send",
];

/// Every option `parse` takes; [`take_flag`] and [`take_trial`] take only
/// these.
const OPTIONS: &[&str] = &[
    "--config",
    "--lang",
    "--name",
    "--plan",
    "--quarter",
    "--region",
    "--trial",
];

/// A command line, understood.
#[derive(Debug, PartialEq)]
enum Cmd {
    Init,
    Serve,
    SanctionsFetch,
    Payout,
    /// The seller-key helper (`helper.rs`), from `sulam-eravon.service`.
    Helper,
    /// A request to the running server through its admin socket.
    Admin(Value),
}

impl Cmd {
    fn kind(&self) -> Kind {
        match self {
            Cmd::Serve => Kind::Serve,
            Cmd::Payout => Kind::Payout,
            Cmd::Helper => Kind::Helper,
            Cmd::Admin(_) => Kind::Admin,
            Cmd::Init | Cmd::SanctionsFetch => Kind::AsSulam,
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((config, cmd)) = parse(args) else {
        usage()
    };
    // Before the config is read: it is root:sulam 0640, and the admin
    // socket answers `sulam` only (docs/design/control.md).
    match runas::decide(
        cmd.kind(),
        runas::euid(),
        runas::lookup(std::path::Path::new("/etc/passwd")).as_ref(),
    ) {
        Action::RunHere => {}
        Action::Switch(a) => match runas::switch(&a, std::env::args_os().skip(1)) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("sulam-control: {e}");
                std::process::exit(1);
            }
        },
        Action::Refuse(line) => {
            eprintln!("{line}");
            std::process::exit(1);
        }
    }
    let cfg = match Config::load(&config) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("sulam-control: {e}");
            std::process::exit(1);
        }
    };
    let code = match cmd {
        Cmd::Init => init(cfg),
        Cmd::Serve => serve(cfg),
        Cmd::SanctionsFetch => sanctions_fetch(&cfg),
        Cmd::Payout => sulam_control::payout::run(&cfg, Clock::default().now()),
        Cmd::Helper => helper(cfg),
        Cmd::Admin(v) => client(&cfg, &v),
    };
    std::process::exit(code);
}

/// The config path and the command, or `None` for a command line that is
/// not one.
fn parse(mut args: Vec<String>) -> Option<(PathBuf, Cmd)> {
    let config = take_flag(&mut args, "--config")?.unwrap_or_else(|| DEFAULT_CONFIG.into());
    let name = take_flag(&mut args, "--name")?.unwrap_or_default();
    let plan = take_flag(&mut args, "--plan")?;
    let region = take_flag(&mut args, "--region")?;
    let quarter = take_flag(&mut args, "--quarter")?;
    let lang = take_flag(&mut args, "--lang")?;
    let trial = take_trial(&mut args)?;
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let command = match words.as_slice() {
        [first @ ("node" | "report"), sub, ..] => format!("{first} {sub}"),
        [first, ..] => first.to_string(),
        [] => return None,
    };
    if !COMMANDS.contains(&command.as_str()) {
        return None;
    }
    let admin = |v: Value| Some(Cmd::Admin(v));
    let cmd = match words.as_slice() {
        ["init"] => Some(Cmd::Init),
        ["serve"] => Some(Cmd::Serve),
        ["sanctions-fetch"] => Some(Cmd::SanctionsFetch),
        ["payout"] => Some(Cmd::Payout),
        ["eravon-helper"] => Some(Cmd::Helper),
        ["node", "add"] => admin(json!({
            "cmd": "node_add", "name": name,
            "trial": trial != Trial::Absent && trial != Trial::Set(false),
            "region": region,
        })),
        ["node", "set", id] => {
            let trial = match trial {
                Trial::Absent => None,
                Trial::Set(on) => Some(on),
                // `node set` needs on or off.
                Trial::Bare => return None,
            };
            if trial.is_none() && region.is_none() {
                return None;
            }
            admin(json!({"cmd": "node_set", "node_id": id, "trial": trial, "region": region}))
        }
        ["node", "tokens"] => admin(json!({"cmd": "node_tokens"})),
        ["node", "revoke-token", h] => admin(json!({"cmd": "node_revoke_token", "handle": h})),
        ["node", "remove", id] => admin(json!({"cmd": "node_remove", "node_id": id})),
        ["node", "list"] => admin(json!({"cmd": "node_list"})),
        ["queue"] => admin(json!({"cmd": "queue"})),
        ["approve", o] => {
            admin(json!({"cmd": "decide", "order": o, "approve": true, "plan": plan}))
        }
        ["reject", o] => admin(json!({"cmd": "decide", "order": o, "approve": false})),
        ["orders"] => admin(json!({"cmd": "orders"})),
        ["suspend", o] => admin(json!({"cmd": "suspend", "order": o, "on": true})),
        ["reinstate", o] => admin(json!({"cmd": "suspend", "order": o, "on": false})),
        ["report", "show"] => admin(json!({"cmd": "report_show", "quarter": quarter})),
        ["report", "add", what] => {
            admin(json!({"cmd": "report_enter", "what": what, "quarter": quarter}))
        }
        ["report", "set", what, n] => {
            let n: u64 = n.parse().ok()?;
            admin(json!({"cmd": "report_enter", "what": what, "n": n, "quarter": quarter}))
        }
        ["report", "draft"] => {
            admin(json!({"cmd": "report_draft", "quarter": quarter, "lang": lang}))
        }
        ["tick"] => admin(json!({"cmd": "tick"})),
        ["send"] => admin(json!({"cmd": "send"})),
        ["send", "on"] => admin(json!({"cmd": "send", "on": true})),
        ["send", "off"] => admin(json!({"cmd": "send", "on": false})),
        _ => None,
    }?;
    Some((PathBuf::from(config), cmd))
}

/// Takes `name <value>` out of `args`: `Some(None)` if it is not there,
/// `None` if it has no value.
fn take_flag(args: &mut Vec<String>, name: &str) -> Option<Option<String>> {
    debug_assert!(OPTIONS.contains(&name), "{name} is not in OPTIONS");
    let Some(i) = args.iter().position(|a| a == name) else {
        return Some(None);
    };
    if i + 1 >= args.len() {
        return None;
    }
    let v = args.remove(i + 1);
    args.remove(i);
    Some(Some(v))
}

/// `--trial` as given: absent, bare (`node add --trial`), or with `on`/`off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trial {
    Absent,
    Bare,
    Set(bool),
}

/// Takes `--trial [on|off]` out of `args`; `None` if it is there twice.
fn take_trial(args: &mut Vec<String>) -> Option<Trial> {
    debug_assert!(OPTIONS.contains(&"--trial"));
    let Some(i) = args.iter().position(|a| a == "--trial") else {
        return Some(Trial::Absent);
    };
    args.remove(i);
    let t = match args.get(i).map(String::as_str) {
        Some("on") => Trial::Set(true),
        Some("off") => Trial::Set(false),
        _ => return (!args.iter().any(|a| a == "--trial")).then_some(Trial::Bare),
    };
    args.remove(i);
    (!args.iter().any(|a| a == "--trial")).then_some(t)
}

fn init(cfg: Config) -> i32 {
    match App::open(cfg, Arc::new(Clock::default())) {
        Ok(app) => {
            sulam_core::outln!(
                "{}",
                sulam_core::protocol::format_fingerprint(&app.pki.ca_fingerprint())
            );
            0
        }
        Err(e) => {
            eprintln!("sulam-control: {e}");
            1
        }
    }
}

/// One fetch of the OFAC SDN list (docs/design/control.md#sanctions-list).
/// On failure the old list stays in use; the error is recorded for
/// `sulam-control queue` and logged.
fn sanctions_fetch(cfg: &Config) -> i32 {
    use sulam_control::sanctions;
    match sanctions::fetch(cfg, sanctions::SDN_URL, Clock::default().now()) {
        Ok(sdn) => {
            log::line(&format!(
                "sanctions list: {} addresses, published {}",
                sdn.addresses.len(),
                sdn.published
            ));
            0
        }
        Err(e) => {
            log::line(&format!(
                "sanctions list: fetch failed, the old list stays: {e}"
            ));
            1
        }
    }
}

fn client(cfg: &Config, cmd: &Value) -> i32 {
    match admin::call(&cfg.admin_socket, cmd) {
        Ok(v) => {
            if let Some(t) = v.get("token").and_then(Value::as_str) {
                // Root's terminal: no control characters from the server.
                let t: String = t.chars().filter(|c| !c.is_control()).collect();
                sulam_core::outln!("{t}");
            } else if let Some(t) = v.get("report").and_then(Value::as_str) {
                // The report alone on stdout, so that `> report.md` is the
                // file its hash names.
                let t: String = t
                    .chars()
                    .filter(|c| *c == '\n' || !c.is_control())
                    .collect();
                sulam_core::out!("{t}");
                eprintln!("SHA-256: {}", sulam_control::util::sha256_hex(t.as_bytes()));
            } else {
                sulam_core::outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            }
            if v.get("ok").and_then(Value::as_bool) == Some(true) {
                0
            } else {
                1
            }
        }
        Err(e) => {
            eprintln!("sulam-control: {e}");
            1
        }
    }
}

/// The seller-key helper (docs/design/control.md, "Seller-key helper"):
/// `eravon` on the data root this user owns, with the passcode systemd
/// hands this service, for the control server over `eravon.helper_socket`.
fn helper(cfg: Config) -> i32 {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("sulam-control: cannot start the runtime: {e}");
            return 1;
        }
    };
    rt.block_on(async move {
        match run_helper(cfg).await {
            Ok(()) => 0,
            Err(e) => {
                log::line(&e);
                1
            }
        }
    })
}

async fn run_helper(cfg: Config) -> Result<(), String> {
    use sulam_control::eravon::Eravon;
    use sulam_control::helper::{self, Helper};
    let sock = cfg
        .eravon
        .helper_socket
        .clone()
        .ok_or("eravon.helper_socket is not set: there is no helper to run")?;
    // The helper's own folder: the one that holds the data root.
    let state = cfg
        .eravon
        .data
        .parent()
        .map(std::path::Path::to_path_buf)
        .ok_or("eravon.data has no parent folder")?;
    let mut ecfg = cfg.eravon.clone();
    ecfg.helper_socket = None;
    let eravon = Eravon::new(ecfg, &state, Arc::new(Clock::default()))
        .map_err(|e| format!("cannot make the eravon work folder: {e}"))?;
    let mut peers = vec![0];
    if let Some(me) = runas::euid() {
        peers.push(me);
    }
    if let Some(a) = runas::lookup(std::path::Path::new("/etc/passwd")) {
        peers.push(a.uid);
    }
    let h = Arc::new(Helper {
        eravon,
        deliveries: state.join("deliveries"),
        peers,
    });
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let served = tokio::spawn({
        let h = h.clone();
        async move { helper::serve(h, &sock, stop_rx).await }
    });
    log::line("helper started");
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|e| format!("signal: {e}"))?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
        r = served => {
            return r.map_err(|e| e.to_string())?;
        }
    }
    // No new connection and no new run; the run going finishes.
    stop_tx.send_replace(true);
    h.eravon.stop();
    let wait = cfg.stop_wait();
    if h.eravon.idle(wait).await {
        log::line("helper stopped");
    } else {
        log::line("helper stopped: a run still went on and was cut off");
    }
    Ok(())
}

fn serve(cfg: Config) -> i32 {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("sulam-control: cannot start the runtime: {e}");
            return 1;
        }
    };
    let code = rt.block_on(async move {
        match run(cfg).await {
            Ok(()) => 0,
            Err(e) => {
                log::line(&e);
                1
            }
        }
    });
    // What is left (listeners, long polls, a chain read in a blocking
    // thread) holds no Eravon run: drop it without waiting long.
    rt.shutdown_timeout(std::time::Duration::from_secs(2));
    code
}

async fn run(cfg: Config) -> Result<(), String> {
    let app = App::open(cfg, Arc::new(Clock::default()))?;
    if !app.eravon.sends() {
        log::line("eravon.send is off: orders are read and built, no transaction is sent");
    }

    let mgmt_tls = tokio_rustls::TlsAcceptor::from(app.pki.server_config()?);
    let mgmt_l = tokio::net::TcpListener::bind(&app.cfg.mgmt_listen)
        .await
        .map_err(|e| format!("cannot bind the management listener: {}", e.kind()))?;
    let web_tls = match &app.cfg.web_tls {
        Some(t) => Some(http::web_tls(&t.cert, &t.key)?),
        None => None,
    };
    let web_l = tokio::net::TcpListener::bind(&app.cfg.web_listen)
        .await
        .map_err(|e| format!("cannot bind the web listener: {}", e.kind()))?;

    let a = app.clone();
    tokio::spawn(http::serve(
        mgmt_l,
        Some(mgmt_tls),
        mgmt::LIMITS,
        move |peer, req| mgmt::handle(a.clone(), peer, req),
    ));
    let a = app.clone();
    tokio::spawn(http::serve(
        web_l,
        web_tls,
        web::LIMITS,
        move |_peer, req| web::handle(a.clone(), req),
    ));
    let a = app.clone();
    let sock = app.cfg.admin_socket.clone();
    tokio::spawn(async move {
        if let Err(e) = admin::serve(a, &sock).await {
            log::line(&e);
        }
    });
    let a = app.clone();
    let watcher = tokio::spawn(async move { orders::watcher(&a).await });
    log::line("started");

    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|e| format!("signal: {e}"))?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    // Graceful stop (docs/design/control.md): no new order step and no new
    // `eravon` run; the step running, and its `eravon` run, finish and are
    // recorded. The unit's KillMode=mixed sends SIGTERM to this process
    // only, so the run is not signalled itself.
    log::line("stopping: waiting for the running order step");
    let wait = app.cfg.stop_wait();
    let _ = std::fs::remove_file(&app.cfg.admin_socket);
    if app.drain(wait).await {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), watcher).await;
        log::line("stopped");
    } else {
        log::line(&format!(
            "stopped: an order step still ran after {} s and was cut off; it runs again at the next start",
            wait.as_secs()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The English and the Chinese manual name every command and option
    /// the parser accepts (docs/man).
    #[test]
    fn the_manuals_name_every_word() {
        let words: Vec<&str> = COMMANDS.iter().chain(OPTIONS).copied().collect();
        for page in ["man8/sulam-control.8", "zh_CN/man8/sulam-control.8"] {
            let path = format!("{}/../../docs/man/{page}", env!("CARGO_MANIFEST_DIR"));
            let text = std::fs::read_to_string(&path).unwrap();
            let missing = sulam_core::manual::missing(&text, &words);
            assert!(missing.is_empty(), "{page} does not name {missing:?}");
        }
        // Each listed command is one the parser takes.
        for c in COMMANDS {
            let line = match *c {
                "node set" => "node set n1 --trial on".to_string(),
                "node revoke-token" | "node remove" => format!("{c} x"),
                "approve" | "reject" | "suspend" | "reinstate" => format!("{c} o1"),
                "report add" => "report add appeals".to_string(),
                "report set" => "report set appeals 0".to_string(),
                _ => c.to_string(),
            };
            assert!(parse(args(&line)).is_some(), "{line}");
        }
        for o in OPTIONS {
            let line = match *o {
                "--trial" => "node add --trial".to_string(),
                "--plan" => "approve o1 --plan p1".to_string(),
                _ => format!("node add {o} x"),
            };
            assert!(parse(args(&line)).is_some(), "{line}");
        }
    }

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_default_config_is_used_without_config() {
        let (config, cmd) = parse(args("queue")).unwrap();
        assert_eq!(config, PathBuf::from("/etc/sulam/control/control.json"));
        assert_eq!(cmd, Cmd::Admin(json!({"cmd": "queue"})));
        let (config, _) = parse(args("--config /tmp/c.json queue")).unwrap();
        assert_eq!(config, PathBuf::from("/tmp/c.json"));
        let (config, _) = parse(args("queue --config /tmp/c.json")).unwrap();
        assert_eq!(config, PathBuf::from("/tmp/c.json"));
    }

    #[test]
    fn commands_and_their_kind() {
        let kind = |s: &str| parse(args(s)).unwrap().1.kind();
        assert_eq!(kind("serve"), Kind::Serve);
        assert_eq!(kind("--config /x serve"), Kind::Serve);
        assert_eq!(kind("payout"), Kind::Payout);
        assert_eq!(kind("eravon-helper"), Kind::Helper);
        for c in ["init", "sanctions-fetch"] {
            assert_eq!(kind(c), Kind::AsSulam, "{c}");
        }
        for c in [
            "queue",
            "orders",
            "approve 0x1 --plan p1",
            "reject 0x1",
            "suspend 0x1",
            "reinstate 0x1",
            "tick",
            "send",
            "send on",
            "send off",
            "node add --name a",
            "node add --name a --trial --region Tokyo",
            "node set n --trial on",
            "node set n --region x",
            "node tokens",
            "node revoke-token h",
            "node remove n",
            "node list",
            "report show",
            "report add complaints --quarter 2027-Q1",
            "report set complaints 3",
            "report draft --lang zh",
        ] {
            assert_eq!(kind(c), Kind::Admin, "{c}");
        }
    }

    #[test]
    fn serve_is_never_started_again_as_another_user() {
        let sulam = runas::Account {
            uid: 998,
            gid: 997,
            home: "/nonexistent".into(),
        };
        let (_, cmd) = parse(args("serve")).unwrap();
        for euid in [0, 998, 1000] {
            assert!(
                !matches!(
                    runas::decide(cmd.kind(), Some(euid), Some(&sulam)),
                    Action::Switch(_)
                ),
                "euid {euid}"
            );
        }
    }

    #[test]
    fn flags_and_bad_lines() {
        let (_, cmd) = parse(args("approve 0xab --plan p1")).unwrap();
        assert_eq!(
            cmd,
            Cmd::Admin(json!({"cmd": "decide", "order": "0xab", "approve": true, "plan": "p1"}))
        );
        let (_, cmd) = parse(args("node add")).unwrap();
        assert_eq!(
            cmd,
            Cmd::Admin(json!({"cmd": "node_add", "name": "", "trial": false, "region": null}))
        );
        for bad in [
            "",
            "queue --config",
            "frobnicate",
            "send maybe",
            "approve",
            "report",
            "report set appeals",
            "report set appeals x",
            "report set appeals -1",
        ] {
            assert!(parse(args(bad)).is_none(), "{bad}");
        }
    }

    #[test]
    fn node_marks_on_the_command_line() {
        let cmd = |v: Vec<String>| parse(v).map(|(_, c)| c);
        let words = |s: &str| args(s);
        let with = |mut a: Vec<String>, rest: &[&str]| {
            a.extend(rest.iter().map(|s| s.to_string()));
            a
        };
        assert_eq!(
            cmd(words("node add --name t1 --trial --region Tokyo")),
            Some(Cmd::Admin(
                json!({"cmd": "node_add", "name": "t1", "trial": true, "region": "Tokyo"})
            ))
        );
        // The flag may come first, and a region may hold spaces.
        assert_eq!(
            cmd(with(words("node add --trial --region"), &["Hong Kong"])),
            Some(Cmd::Admin(
                json!({"cmd": "node_add", "name": "", "trial": true, "region": "Hong Kong"})
            ))
        );
        assert_eq!(
            cmd(words("node add --trial off")),
            Some(Cmd::Admin(
                json!({"cmd": "node_add", "name": "", "trial": false, "region": null})
            ))
        );
        assert_eq!(
            cmd(words("node set n1 --trial on")),
            Some(Cmd::Admin(
                json!({"cmd": "node_set", "node_id": "n1", "trial": true, "region": null})
            ))
        );
        assert_eq!(
            cmd(words("node set --trial off n1 --region Osaka")),
            Some(Cmd::Admin(
                json!({"cmd": "node_set", "node_id": "n1", "trial": false, "region": "Osaka"})
            ))
        );
        // `--region ""` clears the region.
        assert_eq!(
            cmd(with(words("node set n1 --region"), &[""])),
            Some(Cmd::Admin(
                json!({"cmd": "node_set", "node_id": "n1", "trial": null, "region": ""})
            ))
        );
        for bad in [
            "node set n1",
            "node set n1 --trial",
            "node set n1 --trial maybe",
            "node set --trial on",
            "node set n1 --region",
            "node add --trial --trial",
            "node set n1 --trial on --trial off",
        ] {
            assert!(cmd(words(bad)).is_none(), "{bad}");
        }
    }
}
