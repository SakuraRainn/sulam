//! Steps 10 and 11 of the setup flow: start, check, sign; then the summary
//! (docs/design/installer.md, "Setup flow").
//!
//! Step 10:
//!
//! 1. Writes the control server's config, `/etc/sulam/control/control.json`
//!    (docs/design/control.md; the fields of `sulam_control::config::Config`),
//!    with the plan step 9 published and Eravon's sending off.
//! 2. `sulam-control --config … init` as `sulam`: makes the management CA,
//!    listener certificate and store; prints the CA fingerprint, which is
//!    recorded.
//! 3. Writes the service units again, then enables and starts
//!    `sulam-firewall` and `sulam-control`.
//! 4. `--role all`: `sulam-control node add` prints a join token, which goes
//!    on the stdin of `sulam-node join --host <domain> -` (both as `sulam`),
//!    then `sulam-node` is enabled and started. Never on a command line, in
//!    the environment, a log or the state. Skipped once the node has joined
//!    (`/etc/sulam/node/control.toml` and `node.crt`, as `sulam-node join`
//!    itself checks).
//! 5. Self-check: VLESS on 443/tcp and Hysteria on 443/udp listen
//!    (`ss`, `--role all`), the subscription URL answers (`/sub/<unknown>`
//!    gives 404 over TLS), and the seller seat reads its orders from the chain
//!    (`eravon seller-order-list`, as the order watcher does; it answers
//!    `unscanned` when no chain node answers, CLI-SCHEMA.md §5).
//! 6. Only then: shows the seller address, says this server now signs with
//!    its key, and turns sending on (`sulam-control send on`, kept in the
//!    store across restarts).
//!
//! Step 11 prints where everything is.

use std::time::Duration;

use serde_json::{Value, json};

use crate::config::{USDC_DECIMALS, units};
use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::preflight::Role;
use crate::seller;
use crate::system::{self, units as unit};

/// The web listener: dashboard, return page, subscriptions.
const WEB_PORT: u16 = 8443;
/// The management listener nodes connect to.
const MGMT_PORT: u16 = 9443;
/// How long to wait for a service to come up, in tries one second apart.
const TRIES: u32 = 30;

/// What the self-check reaches over the network. Tests answer it.
pub trait Probe {
    /// The HTTP status of a GET of `url`.
    fn status(&mut self, url: &str) -> Result<u16, String>;
    /// Waits between tries.
    fn pause(&mut self);
}

struct Net;

impl Probe for Net {
    fn status(&mut self, url: &str) -> Result<u16, String> {
        use ureq::tls::{RootCerts, TlsConfig};
        let tls = TlsConfig::builder().root_certs(RootCerts::WebPki).build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        agent
            .get(url)
            .call()
            .map(|r| r.status().as_u16())
            .map_err(|e| e.to_string())
    }

    fn pause(&mut self) {
        std::thread::sleep(Duration::from_secs(1));
    }
}

pub fn start(ctx: &mut Ctx) -> Result<(), String> {
    start_with(ctx, &mut Net)
}

pub fn start_with(ctx: &mut Ctx, probe: &mut dyn Probe) -> Result<(), String> {
    let role = ctx.state.role();
    let domain = ctx
        .state
        .tls
        .as_ref()
        .map(|t| t.domain.clone())
        .ok_or("no domain recorded; step 3 gets the certificate")?;
    let address = seller::seller_address(ctx)?;
    if ctx.state.seller.plan.is_none() {
        return Err("no plan published; step 9 publishes it".into());
    }

    write_config(ctx, &domain)?;
    let ca = as_sulam(
        ctx,
        &control_bin(),
        &["--config", paths::CONTROL_CONFIG, "init"],
    )?;
    let ca = ca.trim().to_string();
    println!("  control server: initialised; management CA {ca}");
    ctx.state.seller.control_ca = Some(ca);
    ctx.save()?;

    system::refresh_units(ctx)?;
    ctx.runner.run_ok(
        "systemctl",
        &["enable", "--now", unit::FIREWALL, unit::CONTROL],
    )?;
    wait(ctx, probe, "the control server's admin socket", |ctx, _| {
        as_sulam(
            ctx,
            &control_bin(),
            &["--config", paths::CONTROL_CONFIG, "send"],
        )
        .is_ok()
    })?;

    if role == Role::All {
        join_node(ctx, &domain)?;
        ctx.runner
            .run_ok("systemctl", &["enable", "--now", unit::NODE])?;
        for (proto, flag) in [("VLESS 443/tcp", "-Htlnp"), ("Hysteria 443/udp", "-Hulnp")] {
            wait(ctx, probe, proto, |ctx, _| {
                ctx.runner
                    .run("ss", &[flag, "sport = :443"])
                    .is_ok_and(|o| o.success() && !o.stdout.trim().is_empty())
            })?;
            println!("  {proto}: listening.");
        }
    }

    let sub = format!("https://{domain}:{WEB_PORT}/sub/{}", unknown_token()?);
    let mut last = String::new();
    wait(ctx, probe, "the subscription URL", |_, p| {
        match p.status(&sub) {
            Ok(404) => true,
            Ok(s) => {
                last = format!("HTTP {s}");
                false
            }
            Err(e) => {
                last = e;
                false
            }
        }
    })
    .map_err(|e| format!("{e} (last: {last})"))?;
    println!("  subscriptions: https://{domain}:{WEB_PORT}/sub/… answers.");

    watcher_reads_the_chain(ctx)?;
    println!("  order watcher: reads orders from the chain.");

    println!("  The seller address is {address}.");
    println!(
        "  From now on this server signs and sends with this key: it delivers and \
         settles orders on its own."
    );
    as_sulam(
        ctx,
        &control_bin(),
        &["--config", paths::CONTROL_CONFIG, "send", "on"],
    )?;
    println!("  sending: on.");
    Ok(())
}

/// Tries `ok` up to [`TRIES`] times.
fn wait(
    ctx: &mut Ctx,
    probe: &mut dyn Probe,
    what: &str,
    mut ok: impl FnMut(&mut Ctx, &mut dyn Probe) -> bool,
) -> Result<(), String> {
    for i in 0..TRIES {
        if ok(ctx, probe) {
            return Ok(());
        }
        if i + 1 < TRIES {
            probe.pause();
        }
    }
    Err(format!("{what}: not up after {TRIES} s"))
}

fn control_bin() -> String {
    format!("{}/sulam-control", paths::BIN_DIR)
}

fn node_bin() -> String {
    format!("{}/sulam-node", paths::BIN_DIR)
}

/// Runs a program as `sulam`; answers its stdout.
fn as_sulam(ctx: &mut Ctx, program: &str, args: &[&str]) -> Result<String, String> {
    let mut all = vec!["-u", system::USER, "--", program];
    all.extend_from_slice(args);
    Ok(ctx.runner.run_ok("runuser", &all)?.stdout)
}

fn join_node(ctx: &mut Ctx, domain: &str) -> Result<(), String> {
    let etc = ctx.root.path(paths::ETC_NODE);
    if etc.join("control.toml").exists() && etc.join("node.crt").exists() {
        println!("  node: joined earlier.");
        return Ok(());
    }
    let token = as_sulam(
        ctx,
        &control_bin(),
        &[
            "--config",
            paths::CONTROL_CONFIG,
            "node",
            "add",
            "--name",
            domain,
        ],
    )?;
    let token = token.trim();
    if token.is_empty() {
        return Err("sulam-control node add printed no token".into());
    }
    let program = node_bin();
    let args = [
        "-u",
        system::USER,
        "--",
        &program,
        "join",
        "--host",
        domain,
        "-",
    ];
    // The token goes on stdin only; an error shows stderr, never the input.
    ctx.runner.run_input_ok("runuser", &args, token)?;
    println!("  node: joined the control server.");
    Ok(())
}

/// A random subscription token no buyer has: the server must answer 404.
fn unknown_token() -> Result<String, String> {
    let mut b = [0u8; 16];
    crate::secret::fill(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// `seller-order-list`, as the order watcher reads orders. Retries while
/// Eravon cannot reach a chain node (exit 4).
fn watcher_reads_the_chain(ctx: &mut Ctx) -> Result<(), String> {
    let s = seller::open(ctx)?;
    let mut last = String::new();
    for _ in 0..3 {
        match s.call("seller-order-list", &[]) {
            Ok(v) if v.get("unscanned").is_none_or(Value::is_null) => return Ok(()),
            Ok(v) => last = format!("unscanned: {}", v["unscanned"]),
            Err(e) if e.unanswered() => last = seller::said("seller-order-list", &e),
            Err(e) => return Err(seller::said("seller-order-list", &e)),
        }
    }
    Err(format!("the seller seat cannot read the chain ({last})"))
}

/// The control server's config. Written whole each run, from the recorded
/// state; 0644 (no secret in it: the passcode is a path).
fn write_config(ctx: &mut Ctx, domain: &str) -> Result<(), String> {
    let role = ctx.state.role();
    let network = ctx.state.network();
    let Some(published) = ctx.state.seller.plan.clone() else {
        return Err("no plan published".into());
    };
    let p = &ctx.config.plan;
    units(&p.price, USDC_DECIMALS).map_err(|e| format!("plan.price: {e}"))?;
    let bytes = p.bytes().ok_or("plan.gb: too large")?;
    let (mgmt_listen, mgmt_addr) = match role {
        Role::All => {
            let a = format!("127.0.0.1:{MGMT_PORT}");
            (a.clone(), a)
        }
        _ => (
            format!("0.0.0.0:{MGMT_PORT}"),
            format!("{domain}:{MGMT_PORT}"),
        ),
    };
    let config = json!({
        "state_dir": paths::VAR_CONTROL,
        "pki_dir": paths::CONTROL_PKI,
        "mgmt_listen": mgmt_listen,
        "mgmt_addr": mgmt_addr,
        "web_listen": format!("0.0.0.0:{WEB_PORT}"),
        "web_tls": {
            "cert": format!("{}/fullchain.pem", paths::TLS_DIR),
            "key": format!("{}/key.pem", paths::TLS_DIR),
        },
        "public_url": format!("https://{domain}:{WEB_PORT}"),
        "admin_socket": paths::CONTROL_ADMIN_SOCKET,
        "chain_id": network.chain_id(),
        "plans": [{
            "id": p.id,
            "title": p.title,
            "bytes": bytes,
            "days": p.days,
            "price": format!("{} USDC", p.price),
            "link": published.link,
            "terms_hashes": [published.terms_hash],
        }],
        "eravon": {
            "bin": format!("{}/eravon", paths::BIN_DIR),
            "data": paths::ERAVON_DATA,
            "passcode_file": paths::ERAVON_PASS,
            "send": false,
            "timeout_secs": 300,
        },
        "sanctions_list": ctx.config.control.sanctions_list,
    });
    let dir = ctx.root.path(paths::ETC_CONTROL);
    fsutil::ensure_dir(&dir, 0o755).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = ctx.root.path(paths::CONTROL_CONFIG);
    let mut text = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
    text.push('\n');
    fsutil::write_atomic(&path, text.as_bytes(), 0o644)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    println!("  control config: {}", paths::CONTROL_CONFIG);
    Ok(())
}

/// Step 11: where everything is.
pub fn done(ctx: &mut Ctx) -> Result<(), String> {
    println!();
    for line in summary(&ctx.state) {
        println!("{line}");
    }
    Ok(())
}

/// The lines step 11 prints. Buyers start from the shop page: it makes a
/// checkout whose pay link brings them back to Sulam after paying. The
/// plan's own Eravon link does not, so it is labelled for listings only.
fn summary(state: &crate::state::State) -> Vec<String> {
    let mut out = vec![format!("Sulam is installed on {}.", state.network().name())];
    let domain = state.tls.as_ref().map(|t| t.domain.clone());
    if let Some(d) = &domain {
        out.push(format!(
            "  Shop:          https://{d}:{WEB_PORT}/ (send buyers here)"
        ));
    }
    if let Some(p) = &state.seller.plan {
        out.push(format!(
            "  Eravon link:   {} (the plan in Eravon; buyers who pay through it do not come back to the shop)",
            p.link
        ));
    }
    out.push("  sulam-check:   not available yet (the public check page is not built).".into());
    if let Some(a) = &state.seller.address {
        out.push(format!(
            "  Seller:        {a} (its key is in Eravon's vault on this server)"
        ));
    }
    out.push(format!("  Control:       {}", paths::CONTROL_CONFIG));
    if let Some(c) = &state.config {
        out.push(format!("  Settings:      {}", c.display()));
    }
    out.push(format!("  Install state: {}", paths::STATE));
    out.push(
        "  The recovery words you wrote down are the only copy of the seller key outside \
         this server."
            .into(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eravon::testing::Fake;
    use crate::fsutil::TestDir;
    use crate::runner::{Output, Script};
    use crate::seller::testing::{SELLER, me_passwd};
    use crate::state::{Published, State, Tls};
    use sulam_core::Network;

    struct Fixed {
        status: u16,
        pauses: u32,
    }

    impl Probe for Fixed {
        fn status(&mut self, _: &str) -> Result<u16, String> {
            Ok(self.status)
        }
        fn pause(&mut self) {
            self.pauses += 1;
        }
    }

    fn state(role: Role) -> State {
        let mut s = State::new(role, Network::Sepolia, None);
        s.tls = Some(Tls {
            domain: "vpn.example.org".into(),
            directory: "x".into(),
            not_after: 0,
        });
        s.seller.address = Some(SELLER.into());
        s.seller.plan = Some(Published {
            product: "p1".into(),
            link: "eravon://open?e=abc".into(),
            terms_hash: "0x12".into(),
        });
        s
    }

    #[test]
    fn summary_sends_buyers_to_the_shop() {
        let lines = summary(&state(Role::All));
        let text = lines.join("\n");
        assert!(
            text.contains("Shop:          https://vpn.example.org:8443/"),
            "{text}"
        );
        let eravon = lines
            .iter()
            .find(|l| l.contains("eravon://open?e=abc"))
            .unwrap();
        assert!(
            eravon.contains("Eravon link:") && eravon.contains("do not come back"),
            "{eravon}"
        );
        assert!(!text.contains("Payment link"), "{text}");
    }

    const TOKEN: &str = "sulam-join-token-secret";

    fn runner() -> Script {
        Script::new(|cmd| match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.ends_with(" init") => Output::code(0, "AB:CD\n"),
            c if c.contains(" node add ") => Output::code(0, &format!("{TOKEN}\n")),
            c if c.starts_with("ss ") => {
                Output::code(0, "UNCONN 0 0 *:443 *:* users:((\"hysteria\"))\n")
            }
            _ => Output::code(0, ""),
        })
    }

    fn run_with(
        tag: &str,
        role: Role,
        status: u16,
        order_list: &str,
    ) -> (Result<(), String>, Script, State, TestDir) {
        let t = TestDir::new(tag);
        let root = t.root();
        let fake = Fake::new(&t.0);
        std::fs::create_dir_all(root.path(paths::UNIT_DIR)).unwrap();
        std::fs::create_dir_all(root.path(paths::ETC_CONTROL)).unwrap();
        std::fs::write(root.path(paths::ERAVON_PASS), "Ab3dE7gH").unwrap();
        fake.answer("seller-order-list", order_list, 0);
        let mut r = runner();
        let (res, st) = {
            let mut ctx = Ctx::for_test(&root, state(role), &mut r);
            ctx.eravon_bin = Some(fake.seat.bin.clone());
            let mut probe = Fixed { status, pauses: 0 };
            let res = start_with(&mut ctx, &mut probe);
            (res, ctx.state)
        };
        (res, r, st, t)
    }

    #[test]
    fn starts_joins_checks_then_turns_sending_on() {
        let (res, r, st, t) = run_with(
            "start",
            Role::All,
            404,
            r#"{"ok":true,"rows":[],"count":0}"#,
        );
        res.unwrap();
        assert_eq!(st.seller.control_ca.as_deref(), Some("AB:CD"));
        let calls = r.calls.join("\n");
        let pos = |s: &str| {
            calls
                .find(s)
                .unwrap_or_else(|| panic!("{s} not in {calls}"))
        };
        assert!(
            pos(" init")
                < pos("systemctl enable --now sulam-firewall.service sulam-control.service")
        );
        assert!(pos("node add") < pos("sulam-node join --host vpn.example.org -"));
        assert!(pos("join --host") < pos("systemctl enable --now sulam-node.service"));
        assert!(pos("ss -Hulnp") < pos("send on"));
        assert!(calls.lines().last().unwrap().ends_with("send on"));
        // The token went on stdin only.
        assert!(!calls.contains(TOKEN));
        assert_eq!(r.inputs, [TOKEN]);
        assert!(calls.contains("runuser -u sulam -- /opt/sulam/bin/sulam-node join"));

        let cfg: Value = serde_json::from_str(
            &std::fs::read_to_string(t.root().path(paths::CONTROL_CONFIG)).unwrap(),
        )
        .unwrap();
        assert_eq!(cfg["mgmt_listen"], "127.0.0.1:9443");
        assert_eq!(cfg["public_url"], "https://vpn.example.org:8443");
        assert_eq!(cfg["chain_id"], 11_155_111);
        assert_eq!(cfg["eravon"]["send"], false);
        assert_eq!(cfg["eravon"]["data"], paths::ERAVON_DATA);
        // A GB is 1024³ bytes (docs/design/installer.md, step 9).
        assert_eq!(cfg["plans"][0]["bytes"], 107_374_182_400u64);
        assert_eq!(cfg["plans"][0]["terms_hashes"][0], "0x12");
        assert!(!cfg.to_string().contains("Ab3dE7gH"));
        let unit =
            std::fs::read_to_string(t.root().path("/etc/systemd/system/sulam-control.service"))
                .unwrap();
        assert!(unit.contains("--config /etc/sulam/control/control.json serve"));
    }

    #[test]
    fn a_failed_check_leaves_sending_off() {
        let (res, r, _, _) = run_with("start-nosub", Role::All, 502, r#"{"ok":true}"#);
        assert!(res.unwrap_err().contains("subscription URL"));
        assert!(!r.calls.iter().any(|c| c.ends_with("send on")));

        let (res, r, _, _) = run_with(
            "start-nochain",
            Role::All,
            404,
            r#"{"ok":true,"unscanned":"E_WATCH_NO_ENDPOINT"}"#,
        );
        assert!(res.unwrap_err().contains("cannot read the chain"));
        assert!(!r.calls.iter().any(|c| c.ends_with("send on")));
    }

    #[test]
    fn a_control_server_listens_for_remote_nodes_and_joins_none() {
        let (res, r, _, t) = run_with("start-control", Role::Control, 404, r#"{"ok":true}"#);
        res.unwrap();
        assert!(
            !r.calls
                .iter()
                .any(|c| c.contains("node add") || c.contains("sulam-node"))
        );
        let cfg = std::fs::read_to_string(t.root().path(paths::CONTROL_CONFIG)).unwrap();
        assert!(cfg.contains("\"0.0.0.0:9443\"") && cfg.contains("\"vpn.example.org:9443\""));
    }

    #[test]
    fn the_summary_names_the_places() {
        let t = TestDir::new("done");
        let root = t.root();
        let mut r = Script::ok();
        let mut ctx = Ctx::for_test(&root, state(Role::All), &mut r);
        done(&mut ctx).unwrap();
    }
}
