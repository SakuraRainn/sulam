//! Steps 10 and 11 of the setup flow: start, check, sign; then the summary
//! (docs/design/installer.md, "Setup flow").
//!
//! Step 10:
//!
//! 1. Asks for the chain's JSON-RPC endpoints the control server reads
//!    payers through (`[control] rpc_urls`; on a later run, the ones already
//!    in the control config), then writes the control server's config,
//!    `/etc/sulam/control/control.json` (docs/design/control.md; the fields
//!    of `sulam_control::config::Config`), with every plan step 9 published
//!    (the plans in sulam.toml first, in file order, for sale; then those
//!    taken out of it, not for sale: docs/design/control.md#plans),
//!    Eravon's sending off, the endpoints, the network's USDC address and
//!    the sanctions list's path, and the daily payout's settings (`payout`:
//!    the split, the payout key's address and file, the threshold). 0640
//!    root:sulam: an endpoint URL may carry an access key.
//! 2. `sulam-control --config … init` as `sulam`: makes the management CA,
//!    listener certificate and store; prints the CA fingerprint, which is
//!    recorded.
//! 3. Writes the service units again; restarts a control server still
//!    running from a former run (`systemctl try-restart`), so it loads the
//!    config and units just written; then enables and starts
//!    `sulam-firewall` and `sulam-control`, and the daily sanctions-list
//!    timer (`sulam-sanctions.timer`), and fetches the list once
//!    (`sulam-control sanctions-fetch` as `sulam`). A failed fetch is said
//!    plainly and the step goes on: paid orders wait for the operator until
//!    a list is in place (docs/design/control.md#sanctions-list).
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
//!    its key, turns on the daily split payout (`sulam-payout.timer`, once
//!    step 6 has recorded the split and the payout key), and turns sending
//!    on (`sulam-control send on`, kept in the store across restarts).
//!
//! Step 11 prints where everything is.

use std::time::Duration;

use serde_json::{Value, json};

use crate::config::{USDC_DECIMALS, check_rpc_url, units};
use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::preflight::Role;
use crate::seller;
use crate::state::PublishedPlan;
use crate::system::{self, units as unit};

/// The web listener: dashboard, return page, subscriptions.
const WEB_PORT: u16 = 8443;
/// The management listener nodes connect to.
pub(crate) const MGMT_PORT: u16 = 9443;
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
    if ctx.state.seller.plans.is_empty() {
        return Err("no plan published; step 9 publishes it".into());
    }

    if ctx.config.control.sanctions_list.is_some() {
        sulam_core::outln!(
            "  [control] sanctions_list in sulam.toml is no longer used: the list is fetched \
             daily into {}.",
            paths::SANCTIONS_LIST
        );
    }
    let rpc_urls = rpc_urls(ctx)?;
    write_config(ctx, &domain, &rpc_urls)?;
    // What the shop now sells, so a later run sees when sulam.toml's plans
    // change (install::reopen_plans).
    ctx.state.seller.for_sale = Some(ctx.config.plans().into_iter().map(|p| p.id).collect());
    ctx.save()?;
    let ca = as_sulam(
        ctx,
        &control_bin(),
        &["--config", paths::CONTROL_CONFIG, "init"],
    )?;
    let ca = ca.trim().to_string();
    sulam_core::outln!("  control server: initialised; management CA {ca}");
    ctx.state.seller.control_ca = Some(ca);
    ctx.save()?;

    system::refresh_units(ctx)?;
    // A control server still running from a former run keeps the config
    // and unit it loaded: restart it, so the checks below see the ones just
    // written. Always, not only when the config changed: a former run may
    // have written it and stopped before restarting. `try-restart` does
    // nothing when it is not running; `enable --now` then starts it. A
    // restart cuts off an Eravon run in progress (it is killed; Eravon may
    // keep its per-order lock up to ten minutes): there is no way to wait
    // for one yet.
    ctx.runner
        .run_ok("systemctl", &["try-restart", unit::CONTROL])?;
    sulam_core::outln!(
        "  control server: restarted with the config just written (if it was running)."
    );
    // That restart also runs a program step 1 replaced.
    system::restart::restarted(ctx, unit::CONTROL)?;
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
    sanctions_list(ctx)?;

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
            sulam_core::outln!("  {proto}: listening.");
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
    sulam_core::outln!("  subscriptions: https://{domain}:{WEB_PORT}/sub/… answers.");

    watcher_reads_the_chain(ctx)?;
    sulam_core::outln!("  order watcher: reads orders from the chain.");

    sulam_core::outln!("  The seller address is {address}.");
    sulam_core::outln!(
        "  From now on this server signs and sends with this key: it delivers and \
         settles orders on its own."
    );
    payout_timer(ctx)?;
    as_sulam(
        ctx,
        &control_bin(),
        &["--config", paths::CONTROL_CONFIG, "send", "on"],
    )?;
    sulam_core::outln!("  sending: on.");
    Ok(())
}

/// The chain's JSON-RPC endpoints for payer screening: from sulam.toml,
/// else those a former run wrote into the control config, else asked.
/// None is allowed: every paid order then waits for the operator. The URLs
/// are never printed: they may carry an access key.
fn rpc_urls(ctx: &mut Ctx) -> Result<Vec<String>, String> {
    if !ctx.config.control.rpc_urls.is_empty() {
        return Ok(ctx.config.control.rpc_urls.clone());
    }
    let written: Vec<String> = std::fs::read(ctx.root.path(paths::CONTROL_CONFIG))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| serde_json::from_value(v["rpc_urls"].clone()).ok())
        .unwrap_or_default();
    if written.iter().all(|u| check_rpc_url(u).is_ok()) && !written.is_empty() {
        sulam_core::outln!(
            "  RPC endpoints: {} kept from {}.",
            written.len(),
            paths::CONTROL_CONFIG
        );
        return Ok(written);
    }
    let network = ctx.state.network().name();
    let mut urls = Vec::new();
    if ctx.term.interactive() {
        sulam_core::outln!(
            "  The control server reads who paid each order from the chain ({network}), \
             to screen every payer against the sanctions list. Give one or more \
             JSON-RPC endpoints for {network} (e.g. from your node provider); Eravon \
             does not share its own."
        );
        while let Some(u) = ctx
            .term
            .ask("RPC endpoint (https://…), or Enter when done: ")
            .filter(|u| !u.is_empty())
        {
            match check_rpc_url(&u) {
                Ok(()) => urls.push(u),
                Err(e) => sulam_core::outln!("  That is {e}; try again."),
            }
        }
    }
    if urls.is_empty() {
        sulam_core::outln!(
            "  No RPC endpoint: the payers of an order cannot be read, so every paid order \
             will wait for you in `sulam-control queue` (payer_unread). Add [control] \
             rpc_urls to sulam.toml, or rpc_urls to {}, and restart sulam-control.",
            paths::CONTROL_CONFIG
        );
    }
    Ok(urls)
}

/// Turns on the daily sanctions-list fetch and fetches the list once. A
/// failed fetch does not stop the step: paid orders wait for the operator
/// until a list is in place.
fn sanctions_list(ctx: &mut Ctx) -> Result<(), String> {
    ctx.runner
        .run_ok("systemctl", &["enable", "--now", unit::SANCTIONS_TIMER])?;
    sulam_core::outln!("  sanctions list: fetched daily from the US Treasury (OFAC SDN).");
    match as_sulam(
        ctx,
        &control_bin(),
        &["--config", paths::CONTROL_CONFIG, "sanctions-fetch"],
    ) {
        Ok(_) => sulam_core::outln!("  sanctions list: fetched into {}.", paths::SANCTIONS_LIST),
        Err(e) => sulam_core::outln!(
            "  sanctions list: THE FIRST FETCH FAILED ({e}). Until a list is in place, \
             every paid order waits for you in `sulam-control queue`. The timer tries \
             again daily; to try now: systemctl start {}",
            unit::SANCTIONS
        ),
    }
    Ok(())
}

/// Turns on the daily split payout, once step 6 has recorded the split and
/// the payout key. It sends nothing now: the first run is at the next day.
fn payout_timer(ctx: &mut Ctx) -> Result<(), String> {
    let (Some(_), Some(key)) = (
        &ctx.state.seller.split,
        ctx.state.seller.payout_key_address.clone(),
    ) else {
        sulam_core::outln!(
            "  split payout: off (step 6 has not recorded the split and the payout key)."
        );
        return Ok(());
    };
    let threshold = ctx.config.split.payout_threshold_units()?;
    ctx.runner
        .run_ok("systemctl", &["enable", "--now", unit::PAYOUT_TIMER])?;
    sulam_core::outln!(
        "  split payout: once a day, when the split holds {} USDC or more, the payout key \
         {key} sends distribute() and a withdraw() for each recipient. It needs a little \
         ETH for gas; `sulam-control queue` warns when it runs short.",
        crate::config::decimal(threshold, USDC_DECIMALS)
    );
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
        sulam_core::outln!("  node: joined earlier.");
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
    sulam_core::outln!("  node: joined the control server.");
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
/// state. 0640 root:sulam: the passcode is only a path, but an RPC
/// endpoint's URL may carry an access key.
fn write_config(ctx: &mut Ctx, domain: &str, rpc_urls: &[String]) -> Result<(), String> {
    let role = ctx.state.role();
    let network = ctx.state.network();
    let plans = control_plans(ctx)?;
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
        // `[server] name`; null: the buyer pages show the domain.
        "name": ctx.config.server.name,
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
        "plans": plans,
        "eravon": {
            "bin": format!("{}/eravon", paths::BIN_DIR),
            "data": paths::ERAVON_DATA,
            "passcode_file": paths::ERAVON_PASS,
            "send": false,
            "timeout_secs": unit::ERAVON_TIMEOUT_SECS,
        },
        "sanctions_list": paths::SANCTIONS_LIST,
        "rpc_urls": rpc_urls,
        "usdc": seller::usdc(network),
        "payout": payout_config(ctx)?,
    });
    let dir = ctx.root.path(paths::ETC_CONTROL);
    fsutil::ensure_dir(&dir, 0o755).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = ctx.root.path(paths::CONTROL_CONFIG);
    let mut text = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
    text.push('\n');
    fsutil::write_atomic(&path, text.as_bytes(), 0o640)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let (_, gid) = system::lookup_user(ctx.runner)?
        .ok_or_else(|| format!("the {} user does not exist (step 2)", system::USER))?;
    std::os::unix::fs::chown(&path, None, Some(gid))
        .map_err(|e| format!("chown {}: {e}", path.display()))?;
    sulam_core::outln!("  control config: {}", paths::CONTROL_CONFIG);
    Ok(())
}

/// The control config's plans (docs/design/control.md#plans): each plan of
/// sulam.toml, in file order, for sale; then each published plan no longer
/// in the file, in the order published, not for sale, so its orders keep
/// working. Each with the settings it was published with (step 9 stops if
/// they differ from the file's).
fn control_plans(ctx: &Ctx) -> Result<Vec<Value>, String> {
    let seller = &ctx.state.seller;
    let file = ctx.config.plans();
    let mut out = Vec::new();
    for p in &file {
        let done = seller
            .published(&p.id)
            .ok_or_else(|| format!("plan {} is not published; step 9 publishes it", p.id))?;
        out.push(control_plan(done, true)?);
    }
    for done in &seller.plans {
        if !file.iter().any(|p| p.id == done.id) {
            out.push(control_plan(done, false)?);
        }
    }
    Ok(out)
}

fn control_plan(done: &PublishedPlan, for_sale: bool) -> Result<Value, String> {
    let p = done.settings.plan(&done.id);
    units(&p.price, USDC_DECIMALS).map_err(|e| format!("plan {}: price: {e}", p.id))?;
    let bytes = p
        .bytes()
        .ok_or_else(|| format!("plan {}: gb too large", p.id))?;
    let mut plan = json!({
        "id": p.id,
        "title": p.title,
        "bytes": bytes,
        "days": p.days,
        "price": format!("{} USDC", p.price),
        "link": done.link,
        "terms_hashes": [done.terms_hash],
        "for_sale": for_sale,
    });
    // The published offer's open window (step 9): the control server keeps
    // the plan's unbound checkouts for it plus a day. Not read: left out,
    // and the server keeps them for step 7's window plus a day.
    if let Some(w) = done.open_window_secs {
        plan["open_window_secs"] = json!(w);
    }
    Ok(plan)
}

/// The daily payout's settings (docs/design/split.md, "Payout"): the split
/// and the payout key step 6 recorded, the key's file (the payout service
/// reads it as a systemd credential instead), and the threshold in USDC's
/// smallest units. `null` while step 6 has not recorded both.
fn payout_config(ctx: &Ctx) -> Result<Value, String> {
    let (Some(split), Some(key)) = (
        &ctx.state.seller.split,
        &ctx.state.seller.payout_key_address,
    ) else {
        return Ok(Value::Null);
    };
    let threshold = u64::try_from(ctx.config.split.payout_threshold_units()?)
        .map_err(|_| "split.payout_threshold: too large")?;
    Ok(json!({
        "split": split,
        "key_address": key,
        "key_file": paths::PAYOUT_KEY,
        "threshold": threshold,
    }))
}

/// Step 11: where everything is.
pub fn done(ctx: &mut Ctx) -> Result<(), String> {
    sulam_core::outln!();
    for line in summary(&ctx.state, &ctx.config) {
        sulam_core::outln!("{line}");
    }
    Ok(())
}

/// The lines step 11 prints. Buyers start from the shop page: it makes a
/// checkout whose pay link brings them back to Sulam after paying. A plan's
/// own Eravon link does not, so it is labelled for listings only. One for
/// each plan for sale (in sulam.toml and published).
fn summary(state: &crate::state::State, config: &crate::config::Config) -> Vec<String> {
    let mut out = vec![format!("Sulam is installed on {}.", state.network().name())];
    let domain = state.tls.as_ref().map(|t| t.domain.clone());
    if let Some(d) = &domain {
        out.push(format!(
            "  Shop:          https://{d}:{WEB_PORT}/ (send buyers here)"
        ));
    }
    for p in config.plans() {
        if let Some(done) = state.seller.published(&p.id) {
            out.push(format!(
                "  Eravon link:   {} (plan {} in Eravon; buyers who pay through it do not come back to the shop)",
                done.link, p.id
            ));
        }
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
    use crate::state::{PlanSettings, PublishedPlan, State, Tls};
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
        s.seller.plans = vec![PublishedPlan {
            id: "p100".into(),
            product: "p1".into(),
            link: "eravon://open?e=abc".into(),
            terms_hash: "0x12".into(),
            settings: PlanSettings::of(&crate::config::Plan::default()),
            from_file: false,
            open_window_secs: Some(172_800),
        }];
        s
    }

    #[test]
    fn summary_sends_buyers_to_the_shop() {
        let lines = summary(&state(Role::All), &crate::config::Config::default());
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
        Script::new(runner_answer)
    }

    fn runner_answer(cmd: &str) -> Output {
        match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.ends_with(" init") => Output::code(0, "AB:CD\n"),
            c if c.contains(" node add ") => Output::code(0, &format!("{TOKEN}\n")),
            c if c.starts_with("ss ") => {
                Output::code(0, "UNCONN 0 0 *:443 *:* users:((\"hysteria\"))\n")
            }
            _ => Output::code(0, ""),
        }
    }

    fn run_with(
        tag: &str,
        role: Role,
        status: u16,
        order_list: &str,
    ) -> (Result<(), String>, Script, State, TestDir) {
        let t = TestDir::new(tag);
        let (res, r, st) = run_in(&t, role, status, order_list, runner(), |_| {});
        (res, r, st, t)
    }

    /// Step 10 in `t` (again, if it ran there before); `setup` changes the
    /// context first.
    fn run_in(
        t: &TestDir,
        role: Role,
        status: u16,
        order_list: &str,
        mut r: Script,
        setup: impl FnOnce(&mut Ctx),
    ) -> (Result<(), String>, Script, State) {
        let root = t.root();
        let fake = Fake::new(&t.0);
        std::fs::create_dir_all(root.path(paths::UNIT_DIR)).unwrap();
        std::fs::create_dir_all(root.path(paths::ETC_CONTROL)).unwrap();
        std::fs::write(root.path(paths::ERAVON_PASS), "Ab3dE7gH").unwrap();
        fake.answer("seller-order-list", order_list, 0);
        let (res, st) = {
            let mut ctx = Ctx::for_test(&root, state(role), &mut r);
            ctx.eravon_bin = Some(fake.seat.bin.clone());
            setup(&mut ctx);
            let mut probe = Fixed { status, pauses: 0 };
            let res = start_with(&mut ctx, &mut probe);
            (res, ctx.state)
        };
        (res, r, st)
    }

    fn control_config(t: &TestDir) -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(t.root().path(paths::CONTROL_CONFIG)).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn turns_on_the_daily_sanctions_fetch_and_fetches_once_before_sending() {
        let (res, r, _, t) = run_with("sanctions", Role::Control, 404, r#"{"ok":true}"#);
        res.unwrap();
        let calls = r.calls.join("\n");
        let pos = |s: &str| {
            calls
                .find(s)
                .unwrap_or_else(|| panic!("{s} not in {calls}"))
        };
        assert!(
            pos("systemctl enable --now sulam-firewall.service sulam-control.service")
                < pos("systemctl enable --now sulam-sanctions.timer")
        );
        assert!(
            pos("systemctl enable --now sulam-sanctions.timer")
                < pos(
                    "runuser -u sulam -- /opt/sulam/bin/sulam-control --config /etc/sulam/control/control.json sanctions-fetch"
                )
        );
        assert!(pos("sanctions-fetch") < pos("send on"));
        for u in ["sulam-sanctions.service", "sulam-sanctions.timer"] {
            assert!(
                t.root().path(&format!("{}/{u}", paths::UNIT_DIR)).exists(),
                "{u}"
            );
        }
        let cfg = control_config(&t);
        assert_eq!(cfg["sanctions_list"], paths::SANCTIONS_LIST);
        // Sepolia USDC, from Eravon's token table (seller::usdc).
        assert_eq!(cfg["usdc"], "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238");
        // No terminal and none in sulam.toml: no endpoint; orders will wait.
        assert_eq!(cfg["rpc_urls"], serde_json::json!([]));
    }

    #[test]
    fn a_failed_first_fetch_is_said_and_the_step_goes_on() {
        let t = TestDir::new("sanctions-fail");
        let r = Script::new(|cmd| match cmd {
            c if c.ends_with(" sanctions-fetch") => Output {
                code: Some(1),
                stdout: String::new(),
                stderr: "sulam-control: sanctions list: fetch failed".into(),
            },
            c => runner_answer(c),
        });
        let (res, r, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, r, |_| {});
        res.unwrap();
        assert!(r.calls.last().unwrap().ends_with("send on"));
    }

    #[test]
    fn the_old_sanctions_list_key_is_ignored() {
        let t = TestDir::new("old-list-key");
        let (res, _, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.config =
                crate::config::Config::parse("[control]\nsanctions_list = \"/etc/sulam/x.txt\"\n")
                    .unwrap()
        });
        res.unwrap();
        assert_eq!(
            control_config(&t)["sanctions_list"],
            "/var/lib/sulam/control/sanctions.txt"
        );
    }

    #[test]
    fn rpc_endpoints_are_asked_kept_and_readable_only_by_sulam() {
        use crate::fsutil::mode_of;
        use crate::term::Scripted;
        const KEY: &str = "https://sepolia.example/v3/KEY";
        let t = TestDir::new("rpc");
        let term = Scripted::new(&["sepolia.example/nope", KEY, "http://127.0.0.1:8545", ""]);
        let seen = term.seen.clone();
        let (res, _, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.term = Box::new(term)
        });
        res.unwrap();
        assert_eq!(seen.borrow().asked.len(), 4);
        let path = t.root().path(paths::CONTROL_CONFIG);
        assert_eq!(mode_of(&path).unwrap(), 0o640);
        assert_eq!(
            control_config(&t)["rpc_urls"],
            serde_json::json!([KEY, "http://127.0.0.1:8545"])
        );

        // Run again (resume): the endpoints are kept, nothing is asked.
        let term = Scripted::new(&[]);
        let seen = term.seen.clone();
        let (res, _, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.term = Box::new(term)
        });
        res.unwrap();
        assert!(seen.borrow().asked.is_empty());
        assert_eq!(control_config(&t)["rpc_urls"][0], KEY);

        // sulam.toml's endpoints come first.
        let (res, _, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.config.control.rpc_urls = vec!["https://other.example/".into()]
        });
        res.unwrap();
        assert_eq!(
            control_config(&t)["rpc_urls"],
            serde_json::json!(["https://other.example/"])
        );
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
        // No `[server] name`: the buyer pages show the domain.
        assert!(cfg["name"].is_null());
    }

    #[test]
    fn the_service_name_goes_into_the_control_config() {
        let t = TestDir::new("service-name");
        let (res, _, _) = run_in(&t, Role::All, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.config.server.name = Some("夜行机场".into());
        });
        res.unwrap();
        assert_eq!(control_config(&t)["name"], "夜行机场");
    }

    #[test]
    fn the_payout_is_configured_and_its_timer_turned_on_before_sending() {
        const SPLIT: &str = "0x00000000000000000000000000000000000000d5";
        const KEY: &str = "0x00000000000000000000000000000000000000E7";
        // Without a split and a payout key: no payout, no timer.
        let (res, r, _, t) = run_with("payout-off", Role::Control, 404, r#"{"ok":true}"#);
        res.unwrap();
        assert!(control_config(&t)["payout"].is_null());
        assert!(!r.calls.iter().any(|c| c.contains("sulam-payout")));

        let t = TestDir::new("payout-on");
        let (res, r, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.state.seller.split = Some(SPLIT.into());
            ctx.state.seller.payout_key_address = Some(KEY.into());
        });
        res.unwrap();
        let p = &control_config(&t)["payout"];
        assert_eq!(p["split"], SPLIT);
        assert_eq!(p["key_address"], KEY);
        assert_eq!(p["key_file"], paths::PAYOUT_KEY);
        // 50 USDC by default (docs/design/split.md, "Payout").
        assert_eq!(p["threshold"], 50_000_000u64);
        let calls = r.calls.join("\n");
        let pos = |s: &str| {
            calls
                .find(s)
                .unwrap_or_else(|| panic!("{s} not in {calls}"))
        };
        assert!(pos("systemctl enable --now sulam-payout.timer") < pos("send on"));
        assert!(calls.lines().last().unwrap().ends_with("send on"));
        for u in ["sulam-payout.service", "sulam-payout.timer"] {
            assert!(
                t.root().path(&format!("{}/{u}", paths::UNIT_DIR)).exists(),
                "{u}"
            );
        }

        // A threshold from sulam.toml.
        let t = TestDir::new("payout-threshold");
        let (res, _, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.state.seller.split = Some(SPLIT.into());
            ctx.state.seller.payout_key_address = Some(KEY.into());
            ctx.config.split.payout_threshold = Some("100".into());
        });
        res.unwrap();
        assert_eq!(control_config(&t)["payout"]["threshold"], 100_000_000u64);
    }

    #[test]
    fn a_rerun_restarts_the_running_control_server_before_the_checks() {
        const RESTART: &str = "systemctl try-restart sulam-control.service";
        let order = |r: &Script| {
            let calls = r.calls.join("\n");
            let pos = |s: &str| {
                calls
                    .find(s)
                    .unwrap_or_else(|| panic!("{s} not in {calls}"))
            };
            assert!(pos("systemctl daemon-reload") < pos(RESTART));
            assert!(pos(RESTART) < pos("systemctl enable --now sulam-firewall.service"));
            assert!(pos(RESTART) < pos(" send\n"));
            assert!(pos(RESTART) < pos("send on"));
        };
        let t = TestDir::new("restart");
        let (res, r, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |_| {});
        res.unwrap();
        order(&r);

        // Run again (resume) with the same state: the config is unchanged,
        // but a former run may have written it and stopped before the
        // restart, so the running server is restarted all the same.
        let before = std::fs::read(t.root().path(paths::CONTROL_CONFIG)).unwrap();
        let (res, r, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |_| {});
        res.unwrap();
        assert_eq!(
            std::fs::read(t.root().path(paths::CONTROL_CONFIG)).unwrap(),
            before
        );
        order(&r);

        // Run again after step 6 recorded the payout: the config changes.
        let (res, r, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.state.seller.split = Some("0x00000000000000000000000000000000000000d5".into());
            ctx.state.seller.payout_key_address =
                Some("0x00000000000000000000000000000000000000E7".into());
        });
        res.unwrap();
        assert!(!control_config(&t)["payout"].is_null());
        order(&r);
    }

    #[test]
    fn step_10s_restart_counts_for_a_changed_control_program() {
        // Step 1 replaced sulam-control in this run: the restart of step 10
        // is the one restart, and the state no longer asks for it.
        let t = TestDir::new("restart-program");
        let (res, r, st) = run_in(&t, Role::All, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.state.restarts = vec![unit::CONTROL.into(), unit::NODE.into()];
        });
        res.unwrap();
        let restarts: Vec<_> = r.calls.iter().filter(|c| c.contains("restart")).collect();
        assert_eq!(restarts, ["systemctl try-restart sulam-control.service"]);
        assert_eq!(st.restarts, [unit::NODE]);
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

    const TWO_PLANS: &str = r#"
[[plans]]
id = "p100"
title = "100 GB / 30 days"
gb = 100
days = 30
price = "5"

[[plans]]
id = "p1"
title = "1 GB / 30 days"
gb = 1
days = 30
price = "5"
"#;

    /// Published p50 (since taken out of the file), p1 and p100, in that
    /// order.
    fn three_published(ctx: &mut Ctx) {
        let rec = |id: &str, gb: u64, n: u32| PublishedPlan {
            id: id.into(),
            product: format!("pd{n}"),
            link: format!("eravon://open?e=L{n}"),
            terms_hash: format!("0x0{n}"),
            settings: PlanSettings {
                title: format!("{gb} GB / 30 days"),
                gb,
                days: 30,
                price: "5".into(),
                delivery_hours: 1,
            },
            from_file: false,
            open_window_secs: Some(172_800),
        };
        ctx.state.seller.plans = vec![rec("p50", 50, 1), rec("p1", 1, 2), rec("p100", 100, 3)];
        // p100 was published before step 7 set 2 days; p50's window was
        // never read.
        ctx.state.seller.plans[2].open_window_secs = Some(7 * 86_400);
        ctx.state.seller.plans[0].open_window_secs = None;
        ctx.config = crate::config::Config::parse(TWO_PLANS).unwrap();
    }

    #[test]
    fn the_file_plans_are_for_sale_in_file_order_and_a_removed_one_is_kept() {
        let t = TestDir::new("start-plans");
        let (res, _, st) = run_in(
            &t,
            Role::All,
            404,
            r#"{"ok":true,"rows":[],"count":0}"#,
            runner(),
            three_published,
        );
        res.unwrap();
        let cfg = control_config(&t);
        let got: Vec<_> = cfg["plans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["id"].as_str().unwrap().to_string(),
                    p["for_sale"].as_bool().unwrap(),
                    p["terms_hashes"][0].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("p100".to_string(), true, "0x03".to_string()),
                ("p1".to_string(), true, "0x02".to_string()),
                ("p50".to_string(), false, "0x01".to_string()),
            ]
        );
        assert_eq!(cfg["plans"][1]["bytes"], 1_073_741_824u64);
        assert_eq!(cfg["plans"][2]["link"], "eravon://open?e=L1");
        assert_eq!(cfg["plans"][2]["price"], "5 USDC");
        // Each plan's own open window, as step 9 read it; none when unread.
        assert_eq!(cfg["plans"][0]["open_window_secs"], 604_800);
        assert_eq!(cfg["plans"][1]["open_window_secs"], 172_800);
        assert!(cfg["plans"][2].get("open_window_secs").is_none());

        // The summary shows the links of the plans for sale only.
        let lines = summary(&st, &crate::config::Config::parse(TWO_PLANS).unwrap());
        let links: Vec<_> = lines
            .iter()
            .filter(|l| l.contains("Eravon link:"))
            .collect();
        assert_eq!(links.len(), 2, "{links:?}");
        assert!(links[0].contains("eravon://open?e=L3") && links[0].contains("plan p100"));
        assert!(links[1].contains("eravon://open?e=L2") && links[1].contains("plan p1 "));
        assert!(links.iter().all(|l| l.contains("do not come back")));
    }

    #[test]
    fn a_file_plan_not_published_stops_the_step() {
        let t = TestDir::new("start-unpublished");
        let (res, _, _) = run_in(
            &t,
            Role::All,
            404,
            r#"{"ok":true,"rows":[],"count":0}"#,
            runner(),
            |ctx| ctx.config = crate::config::Config::parse(TWO_PLANS).unwrap(),
        );
        let e = res.unwrap_err();
        assert!(e.contains("plan p1 is not published"), "{e}");
    }

    const RPC: &str = "[control]\nrpc_urls = [\"https://rpc.example/\"]\n";

    /// A finished install in `t` with `toml` as its sulam.toml, `ids`
    /// published (p100 with the default settings, others as 1 GB plans) and
    /// written for sale by an earlier step 10.
    fn finished(t: &TestDir, toml: &str, ids: &[&str]) -> State {
        let cfg = t.0.join("sulam.toml");
        std::fs::write(&cfg, toml).unwrap();
        let mut s = state(Role::All);
        s.config = Some(cfg);
        for &step in crate::state::Step::for_role(Role::All) {
            s.mark_done(step);
        }
        s.seller.plans = ids
            .iter()
            .map(|id| {
                let mut p = crate::config::Plan::default();
                if *id != "p100" {
                    p.title = "1 GB / 30 days".into();
                    p.gb = 1;
                }
                PublishedPlan {
                    id: id.to_string(),
                    product: format!("pd-{id}"),
                    link: format!("eravon://open?e={id}"),
                    terms_hash: format!("0x{id}"),
                    settings: PlanSettings::of(&p),
                    from_file: false,
                    open_window_secs: Some(172_800),
                }
            })
            .collect();
        s.seller.for_sale = Some(ids.iter().map(|i| i.to_string()).collect());
        s
    }

    /// Runs the install again on the real steps 9–11 (any other step is an
    /// error), answering yes to each question. Answers the steps run, the
    /// eravon calls and the saved state.
    fn rerun(t: &TestDir, state: State) -> (Vec<crate::state::Step>, Vec<String>, State) {
        use crate::state::Step;
        let root = t.root();
        let fake = Fake::new(&t.0);
        std::fs::create_dir_all(root.path(paths::UNIT_DIR)).unwrap();
        std::fs::create_dir_all(root.path(paths::ETC_CONTROL)).unwrap();
        std::fs::write(root.path(paths::ERAVON_PASS), "Ab3dE7gH").unwrap();
        fake.answer("seller-order-list", r#"{"ok":true,"rows":[],"count":0}"#, 0);
        fake.answer("seller-candidate-list", r#"{"ok":true,"candidates":[{"address":"0x4444444444444444444444444444444444444444"}]}"#, 0);
        fake.answer(
            "seller-product-new",
            r#"{"ok":true,"id":"pd-new","missing":[],"fees":[]}"#,
            0,
        );
        fake.answer(
            "seller-product-publish@send",
            r#"{"ok":true,"sent":true,"link":"eravon://open?e=NEW","termsHash":"0xnew","postedTx":"0x34"}"#,
            0,
        );
        fake.answer(
            "seller-chain-list",
            r#"{"ok":true,"chains":[{"chainId":11155111,"nodes":["https://n1"]}]}"#,
            0,
        );
        // A test may answer the first read itself (`buyer-open.1`).
        fake.answer(
            "buyer-open",
            r#"{"ok":true,"chainId":11155111,"openWindow":172800,"expiry":4000000000,"termsHash":"0xnew","stored":""}"#,
            0,
        );
        let before = fake.calls().len();
        let mut ran = Vec::new();
        let mut r = runner();
        crate::install::run(
            state,
            &root,
            &mut r,
            |_| Ok(()),
            |step, ctx| {
                ran.push(step);
                ctx.eravon_bin = Some(fake.seat.bin.clone());
                ctx.term = Box::new(crate::term::Scripted::new(&["yes"]));
                match step {
                    Step::Plan => seller::plan::run(ctx),
                    Step::Start => start_with(
                        ctx,
                        &mut Fixed {
                            status: 404,
                            pauses: 0,
                        },
                    ),
                    Step::Done => done(ctx),
                    s => Err(format!("{s} ran again")),
                }
            },
        )
        .unwrap();
        let calls = fake.calls()[before..].to_vec();
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        (ran, calls, saved)
    }

    fn for_sale(t: &TestDir) -> Vec<(String, bool)> {
        control_config(t)["plans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["id"].as_str().unwrap().to_string(),
                    p["for_sale"].as_bool().unwrap(),
                )
            })
            .collect()
    }

    fn verbs(calls: &[String], verb: &str) -> usize {
        calls
            .iter()
            .filter(|c| c.starts_with(&format!("{verb} ")))
            .count()
    }

    #[test]
    fn a_new_plan_in_a_finished_install_reruns_9_to_11_and_publishes_only_it() {
        use crate::state::Step;
        let t = TestDir::new("rerun-new");
        let state = finished(&t, &format!("{TWO_PLANS}{RPC}"), &["p100"]);
        let (ran, calls, saved) = rerun(&t, state);
        assert_eq!(ran, [Step::Plan, Step::Start, Step::Done]);
        assert_eq!(verbs(&calls, "seller-product-new"), 1);
        assert_eq!(verbs(&calls, "seller-product-publish"), 1);
        let ids: Vec<_> = saved.seller.plans.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["p100", "p1"]);
        assert_eq!(
            for_sale(&t),
            [("p100".to_string(), true), ("p1".to_string(), true)]
        );
        assert_eq!(
            saved.seller.for_sale,
            Some(vec!["p100".into(), "p1".into()])
        );
        // And then nothing changed: nothing runs.
        let (ran, calls, _) = rerun(&t, saved);
        assert!(ran.is_empty() && calls.is_empty(), "{ran:?} {calls:?}");
    }

    /// A finished install from before step 9 recorded open windows: the
    /// next run reads p100's from its published offer, writes it into the
    /// control config, and publishes nothing. Then nothing runs.
    #[test]
    fn a_plan_without_its_open_window_gets_it_on_the_next_run() {
        use crate::state::Step;
        let t = TestDir::new("rerun-window");
        let mut state = finished(&t, RPC, &["p100"]);
        state.seller.plans[0].open_window_secs = None;
        let fake = Fake::new(&t.0);
        fake.answer(
            "buyer-open.1",
            r#"{"ok":true,"chainId":11155111,"openWindow":604800,"expiry":4000000000,"termsHash":"0xP100","stored":""}"#,
            0,
        );
        let (ran, calls, saved) = rerun(&t, state);
        assert_eq!(ran, [Step::Plan, Step::Start, Step::Done]);
        assert_eq!(verbs(&calls, "seller-product-publish"), 0);
        assert_eq!(verbs(&calls, "buyer-open"), 1);
        let read = calls.iter().find(|c| c.starts_with("buyer-open ")).unwrap();
        assert!(
            read.contains("--link eravon://open?e=p100 --chain 11155111 --table "),
            "{read}"
        );
        assert!(!read.contains("--passcode-file"), "{read}");
        assert!(!read.contains("https://n1"), "the nodes go by file: {read}");
        assert_eq!(saved.seller.plans[0].open_window_secs, Some(604_800));
        assert_eq!(control_config(&t)["plans"][0]["open_window_secs"], 604_800);
        let (ran, calls, _) = rerun(&t, saved);
        assert!(ran.is_empty() && calls.is_empty(), "{ran:?} {calls:?}");
    }

    #[test]
    fn a_finished_install_with_no_change_reruns_nothing() {
        let t = TestDir::new("rerun-none");
        // p1 was taken out earlier and is already written not for sale.
        let mut state = finished(&t, RPC, &["p100", "p1"]);
        state.seller.for_sale = Some(vec!["p100".into()]);
        let (ran, calls, _) = rerun(&t, state);
        assert!(ran.is_empty() && calls.is_empty(), "{ran:?} {calls:?}");
    }

    #[test]
    fn a_removed_plan_reruns_9_to_11_publishes_nothing_and_is_not_for_sale() {
        use crate::state::Step;
        let t = TestDir::new("rerun-removed");
        let state = finished(&t, RPC, &["p100", "p1"]);
        let (ran, calls, saved) = rerun(&t, state);
        assert_eq!(ran, [Step::Plan, Step::Start, Step::Done]);
        assert_eq!(verbs(&calls, "seller-product-new"), 0);
        assert_eq!(verbs(&calls, "seller-product-publish"), 0);
        assert_eq!(
            for_sale(&t),
            [("p100".to_string(), true), ("p1".to_string(), false)]
        );
        assert_eq!(saved.seller.plans.len(), 2, "p1 stays known");
        assert_eq!(saved.seller.for_sale, Some(vec!["p100".into()]));
        let (ran, _, _) = rerun(&t, saved);
        assert!(ran.is_empty(), "{ran:?}");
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
