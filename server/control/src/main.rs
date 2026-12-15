//! `sulam-control`: the control server (docs/design/control.md).
//!
//! ```text
//! sulam-control init   [--config <path>]      make the CA, listener certificate and store
//! sulam-control serve  [--config <path>]      run the server
//! sulam-control node add [--name <label>]     print a join token
//! sulam-control node tokens | revoke-token <handle> | remove <node_id> | list
//! sulam-control queue                         orders waiting for a screening decision,
//!                                             and the sanctions list's and payout's state
//! sulam-control sanctions-fetch               fetch the OFAC SDN list (daily timer)
//! sulam-control payout                        pay out the split (daily timer)
//! sulam-control approve <order> [--plan <id>] | reject <order>
//! sulam-control orders | suspend <order> | reinstate <order> | tick
//! ```

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use sulam_control::app::App;
use sulam_control::config::Config;
use sulam_control::util::Clock;
use sulam_control::{admin, http, log, mgmt, orders, web};

const DEFAULT_CONFIG: &str = "/etc/sulam/control/control.json";

fn usage() -> ! {
    eprintln!(
        "usage: sulam-control [--config <path>] init | serve | node add [--name <label>] | node tokens | node revoke-token <handle> | node remove <node_id> | node list | queue | sanctions-fetch | payout | approve <order> [--plan <id>] | reject <order> | orders | suspend <order> | reinstate <order> | tick | send [on|off]"
    );
    std::process::exit(2)
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let config = take_flag(&mut args, "--config").unwrap_or_else(|| DEFAULT_CONFIG.into());
    let cfg = match Config::load(&PathBuf::from(&config)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("sulam-control: {e}");
            std::process::exit(1);
        }
    };
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let code = match words.as_slice() {
        ["init"] => init(cfg),
        ["serve"] => serve(cfg),
        ["sanctions-fetch"] => sanctions_fetch(&cfg),
        ["payout"] => sulam_control::payout::run(&cfg, Clock::default().now()),
        _ => client(&cfg, args.clone()),
    };
    std::process::exit(code);
}

fn take_flag(args: &mut Vec<String>, name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    if i + 1 >= args.len() {
        usage();
    }
    let v = args.remove(i + 1);
    args.remove(i);
    Some(v)
}

fn init(cfg: Config) -> i32 {
    match App::open(cfg, Arc::new(Clock::default())) {
        Ok(app) => {
            println!(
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

fn client(cfg: &Config, mut args: Vec<String>) -> i32 {
    let name = take_flag(&mut args, "--name").unwrap_or_default();
    let plan = take_flag(&mut args, "--plan");
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let cmd: Value = match words.as_slice() {
        ["node", "add"] => json!({"cmd": "node_add", "name": name}),
        ["node", "tokens"] => json!({"cmd": "node_tokens"}),
        ["node", "revoke-token", h] => json!({"cmd": "node_revoke_token", "handle": h}),
        ["node", "remove", id] => json!({"cmd": "node_remove", "node_id": id}),
        ["node", "list"] => json!({"cmd": "node_list"}),
        ["queue"] => json!({"cmd": "queue"}),
        ["approve", o] => json!({"cmd": "decide", "order": o, "approve": true, "plan": plan}),
        ["reject", o] => json!({"cmd": "decide", "order": o, "approve": false}),
        ["orders"] => json!({"cmd": "orders"}),
        ["suspend", o] => json!({"cmd": "suspend", "order": o, "on": true}),
        ["reinstate", o] => json!({"cmd": "suspend", "order": o, "on": false}),
        ["tick"] => json!({"cmd": "tick"}),
        ["send"] => json!({"cmd": "send"}),
        ["send", "on"] => json!({"cmd": "send", "on": true}),
        ["send", "off"] => json!({"cmd": "send", "on": false}),
        _ => usage(),
    };
    match admin::call(&cfg.admin_socket, &cmd) {
        Ok(v) => {
            if let Some(t) = v.get("token").and_then(Value::as_str) {
                println!("{t}");
            } else {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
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
        mgmt::BODY_LIMIT,
        move |peer, req| mgmt::handle(a.clone(), peer, req),
    ));
    let a = app.clone();
    tokio::spawn(http::serve(
        web_l,
        web_tls,
        web::BODY_LIMIT,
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
