//! Steps 10 and 11 of the setup flow: start, check, sign; then the summary
//! (docs/design/installer.md, "Setup flow").
//!
//! Step 10 on `--role node` runs only the node's part of 4 and 5 below,
//! after writing the node's unit again: the token is the one given with
//! `--join` (never saved; a node that joined earlier needs none), and the
//! ACME agreement is asked here, as there is no step 3, and recorded in the
//! install state. Step 11 then says where the node's files are.
//!
//! Step 10 on the other roles:
//!
//! 1. Asks for the chain's JSON-RPC endpoints the control server reads
//!    payers through (`[control] rpc_urls`; on a later run, the ones already
//!    in the control config), then writes the control server's config,
//!    `/etc/sulam/control/control.json` (docs/design/control.md; the fields
//!    of `sulam_control::config::Config`), with every plan step 9 published
//!    (the plans in sulam.toml first, in file order, for sale; then those
//!    taken out of it, not for sale: docs/design/control.md#plans),
//!    Eravon's sending off, the endpoints, the address and symbol of the
//!    install's token (`--token`: USDC or USDT on the network) and
//!    the sanctions list's path, and the daily payout's settings (`payout`:
//!    the split, the payout key's address and file, the threshold). 0640
//!    root:sulam: an endpoint URL may carry an access key. An `import_apps`
//!    the operator set by hand in the file being replaced is kept as it is.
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
//! 4. `--role all`: the node's own site (`[node]`, crate::nodesite) is
//!    checked, with its notes shown; with `site = "library"` the library
//!    mirror is built into `/var/lib/sulam/library/site` (on a later run,
//!    brought back to its manifest, fetching only what changed), with the
//!    builder's notes shown, and a failed build stops the step. The
//!    operator's agreement to the
//!    ACME server's terms is taken from step 3's record, else asked (as in
//!    step 3). `sulam-control node add` prints a join token, which goes on
//!    the stdin of `sulam-node join --host <node domain> <site options> -`
//!    (both as `sulam`). Never on a command line, in the environment, a log
//!    or the state. A node that joined earlier
//!    (`/etc/sulam/node/control.toml` and `node.crt`, as `sulam-node join`
//!    itself checks) gets the same settings from `sulam-node configure`
//!    instead, and is restarted when they changed. Then `sulam-node` is
//!    enabled and started.
//! 5. Self-check: `--role all`: the node's certificate is in
//!    `/etc/sulam/node/tls/fullchain.pem` for its domain (sulam-node gets it
//!    from Let's Encrypt and starts the proxies only then, so this waits up
//!    to [`CERT_TRIES`] s); VLESS on 443/tcp and Hysteria on 443/udp listen
//!    (`ss`); the site answers on `https://127.0.0.1:62792/` with its
//!    `Alt-Svc` header, and `http://127.0.0.1/` redirects to
//!    `https://<node domain>/` (both skipped with `site_target`: the
//!    operator's own server serves them). Then the subscription URL answers
//!    (`/sub/<unknown>` gives 404 over TLS), and the seller seat reads its
//!    orders from the chain (`eravon seller-order-list`, as the order
//!    watcher does; it answers `unscanned` when no chain node answers,
//!    CLI-SCHEMA.md §5).
//! 6. Only then: shows the seller address, says this server now signs with
//!    its key, turns on the daily split payout (`sulam-payout.timer`, once
//!    step 6 has recorded the split and the payout key), and turns sending
//!    on (`sulam-control send on`, kept in the store across restarts) the
//!    first time; on a later run it reads `sulam-control send` and leaves
//!    sending as the operator set it.
//!
//!
//! An unattended install (docs/design/unattended.md#hand-back) ends closed:
//! step 10 writes `not_open` into the control config, so the shop says it
//! is not open yet and makes no checkout, and leaves sending off. Both
//! stay so, on every rewrite of the config, until `sulam hand-back` opens
//! the shop ([`open_shop`]).
//!
//! Step 11 prints where everything is; after an unattended install, also
//! that root controls the shop and that the owner runs the hand-back.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::config::{TOKEN_DECIMALS, check_rpc_url, units};
use crate::fsutil;
use crate::install::Ctx;
use crate::nodesite::{self, Content, NodeSite};
use crate::paths;
use crate::preflight::Role;
use crate::seller;
use crate::site::library;
use crate::state::PublishedPlan;
use crate::system::{self, units as unit};
use crate::tls::{acme, cert};

/// The web listener: dashboard, return page, subscriptions.
pub(crate) const WEB_PORT: u16 = 8443;
/// The management listener nodes connect to.
pub(crate) const MGMT_PORT: u16 = 9443;
/// How long to wait for a service to come up, in tries one second apart.
const TRIES: u32 = 30;
/// How long to wait for the node's certificate, in tries one second apart:
/// the order and Let's Encrypt's check of port 80 take a while.
const CERT_TRIES: u32 = 180;

/// The answer to a GET whose redirects are not followed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub alt_svc: Option<String>,
    pub location: Option<String>,
}

/// What the self-check reaches over the network. Tests answer it.
pub trait Probe {
    /// The HTTP status of a GET of `url`.
    fn status(&mut self, url: &str) -> Result<u16, String>;
    /// A GET of `url` on this server's loopback, redirects not followed and
    /// any certificate taken: the node's names its domain, not 127.0.0.1,
    /// and its file is checked on its own first.
    fn local(&mut self, url: &str) -> Result<Reply, String>;
    /// This server's public addresses: the Sepolia default node domain.
    fn public_addrs(&mut self) -> Vec<IpAddr>;
    /// Waits between tries.
    fn pause(&mut self);
    /// The random source and the downloader the library mirror is built
    /// with: the kernel's, and HTTPS with the design's pauses.
    fn library(&mut self) -> (Box<dyn library::Rng>, Box<dyn library::Fetcher>) {
        (
            Box::new(library::OsRng),
            Box::new(library::HttpFetcher::new(library::Politeness::default())),
        )
    }
}

pub(crate) struct Net;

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

    fn local(&mut self, url: &str) -> Result<Reply, String> {
        use ureq::tls::TlsConfig;
        // Reason: a GET on this server's loopback; the certificate names the
        // domain, not 127.0.0.1, and its file is checked on its own first.
        // ast-grep-ignore: rust-tls-verifier-only-in-tlsconf
        let tls = TlsConfig::builder().disable_verification(true).build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        agent
            .get(url)
            .call()
            .map(|r| {
                let header = |name: &str| {
                    r.headers()
                        .get(name)
                        .and_then(|v| v.to_str().ok())
                        .map(String::from)
                };
                Reply {
                    status: r.status().as_u16(),
                    alt_svc: header("alt-svc"),
                    location: header("location"),
                }
            })
            .map_err(|e| e.to_string())
    }

    fn public_addrs(&mut self) -> Vec<IpAddr> {
        crate::preflight::public_addrs()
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
    if role == Role::Node {
        // A unit a newer installer changed is in force before it starts.
        system::refresh_units(ctx)?;
        return start_node(ctx, probe, None);
    }
    let domain = ctx
        .state
        .tls
        .as_ref()
        .map(|t| t.domain.clone())
        .ok_or("no domain recorded; step 3 gets the certificate")?;
    let address = seller::seller_address(ctx)?;
    if ctx.state.seller.plans.is_empty() && !ctx.state.seller.plans_wait {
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
    ctx.state.seller.for_sale = Some(for_sale(ctx).into_iter().map(|p| p.id).collect());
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
        .run_ok("systemctl", &["try-restart", unit::ERAVON, unit::CONTROL])?;
    sulam_core::outln!(
        "  control server: restarted with the config just written (if it was running)."
    );
    // That restart also runs a program step 1 replaced.
    system::restart::restarted(ctx, unit::ERAVON)?;
    system::restart::restarted(ctx, unit::CONTROL)?;
    // The helper first: the control server runs `eravon` through it.
    ctx.runner.run_ok(
        "systemctl",
        &[
            "enable",
            "--now",
            unit::FIREWALL,
            unit::ERAVON,
            unit::CONTROL,
        ],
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
        start_node(ctx, probe, Some(&domain))?;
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
    payout_timer(ctx)?;
    if ctx.state.unattended {
        sulam_core::outln!(
            "  sending: off, and the shop says it is not open yet. Both change when the \
             owner runs `sudo sulam hand-back`."
        );
        return Ok(());
    }
    sending(ctx)
}

/// The end of step 10: sending on the first time step 10 gets here; on a
/// later run, left as the operator set it, read from the running control
/// server (`sulam-control send`). A rerun never turns it back on.
fn sending(ctx: &mut Ctx) -> Result<(), String> {
    if !ctx.state.seller.send_turned_on {
        return send_on(ctx);
    }
    let said = as_sulam(
        ctx,
        &control_bin(),
        &["--config", paths::CONTROL_CONFIG, "send"],
    )?;
    match serde_json::from_str::<Value>(said.trim())
        .ok()
        .and_then(|v| v.get("send").and_then(Value::as_bool))
    {
        Some(true) => sulam_core::outln!("  sending: on, as it was."),
        Some(false) => sulam_core::outln!(
            "  sending: left off, as the operator set it; `sulam-control send on` turns it on."
        ),
        None => {
            return Err(
                "the control server did not say whether sending is on (`sulam-control send`)"
                    .into(),
            );
        }
    }
    Ok(())
}

/// Turns sending on: from now on the control server signs and sends with
/// the seller key. Recorded, so a later run of step 10 leaves it as the
/// operator sets it.
fn send_on(ctx: &mut Ctx) -> Result<(), String> {
    sulam_core::outln!(
        "  From now on this server signs and sends with this key: it delivers and \
         settles orders on its own."
    );
    as_sulam(
        ctx,
        &control_bin(),
        &["--config", paths::CONTROL_CONFIG, "send", "on"],
    )?;
    sulam_core::outln!("  sending: on.");
    ctx.state.seller.send_turned_on = true;
    ctx.save()
}

/// The end of `sulam hand-back` (crate::handback, step
/// 9): the control config written again from the state, now without
/// `not_open` (the caller has cleared the unattended mark); the control
/// server restarted, so it loads the config and the new vault passcode;
/// then sending on, once its admin socket answers.
pub fn open_shop(ctx: &mut Ctx, probe: &mut dyn Probe) -> Result<(), String> {
    rewrite_control(ctx)?;
    ctx.runner.run_ok(
        "systemctl",
        &["enable", "--now", unit::ERAVON, unit::CONTROL],
    )?;
    wait(ctx, probe, "the control server's admin socket", |ctx, _| {
        as_sulam(
            ctx,
            &control_bin(),
            &["--config", paths::CONTROL_CONFIG, "send"],
        )
        .is_ok()
    })?;
    send_on(ctx)
}

/// Step 10's control config again, for `sulam plan add` and `retire`
/// (docs/design/plans.md): writes it from the state and `ctx.config` (the
/// plans for sale), records them as written for sale, and restarts a
/// running control server so it loads them, as step 10 does. Nothing else
/// of step 10 runs.
pub fn rewrite_control(ctx: &mut Ctx) -> Result<(), String> {
    let domain = ctx
        .state
        .tls
        .as_ref()
        .map(|t| t.domain.clone())
        .ok_or("no domain recorded; step 3 gets the certificate")?;
    let rpc_urls = rpc_urls(ctx)?;
    write_config(ctx, &domain, &rpc_urls)?;
    ctx.state.seller.for_sale = Some(for_sale(ctx).into_iter().map(|p| p.id).collect());
    ctx.save()?;
    // The helper too: it reads the same config, and after a hand-back the
    // new passcode.
    ctx.runner
        .run_ok("systemctl", &["try-restart", unit::ERAVON, unit::CONTROL])?;
    sulam_core::outln!(
        "  control server: restarted with the config just written (if it was running)."
    );
    system::restart::restarted(ctx, unit::ERAVON)?;
    system::restart::restarted(ctx, unit::CONTROL)
}

/// The node's part of step 10 (`--role all` and `--role node`): its site
/// (checked against the shop's domain `shop`, on `--role all`), the ACME
/// agreement (first, so a missing yes stops the step before any download),
/// the library mirror if it is the site, the join (or `configure` of a node
/// that joined earlier), then the checks.
fn start_node(ctx: &mut Ctx, probe: &mut dyn Probe, shop: Option<&str>) -> Result<(), String> {
    let site = node_site(ctx, probe, shop)?;
    // Both before the library's downloads, so they stop the step first.
    join_token(ctx)?;
    let args = node_site_args(ctx, &site)?;
    if site.content == Content::Library {
        library_site(ctx, probe, &site)?;
    }
    join_node(ctx, &site, &args)?;
    ctx.runner
        .run_ok("systemctl", &["enable", "--now", unit::NODE])?;
    node_certificate(ctx, probe, &site)?;
    for (proto, flag) in [("VLESS 443/tcp", "-Htlnp"), ("Hysteria 443/udp", "-Hulnp")] {
        wait(ctx, probe, proto, |ctx, _| {
            ctx.runner
                .run("ss", &[flag, "sport = :443"])
                .is_ok_and(|o| o.success() && !o.stdout.trim().is_empty())
        })?;
        sulam_core::outln!("  {proto}: listening.");
    }
    node_site_answers(ctx, probe, &site)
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
        "  split payout: once a day, when the split holds {} {} or more, the payout key \
         {key} sends distribute() and a withdraw() for each recipient. It needs a little \
         ETH for gas; `sulam-control queue` warns when it runs short.",
        crate::config::decimal(threshold, TOKEN_DECIMALS),
        ctx.state.token().symbol()
    );
    Ok(())
}

/// Tries `ok` up to [`TRIES`] times.
fn wait(
    ctx: &mut Ctx,
    probe: &mut dyn Probe,
    what: &str,
    ok: impl FnMut(&mut Ctx, &mut dyn Probe) -> bool,
) -> Result<(), String> {
    wait_n(ctx, probe, TRIES, what, ok)
}

/// Tries `ok` up to `tries` times.
fn wait_n(
    ctx: &mut Ctx,
    probe: &mut dyn Probe,
    tries: u32,
    what: &str,
    mut ok: impl FnMut(&mut Ctx, &mut dyn Probe) -> bool,
) -> Result<(), String> {
    for i in 0..tries {
        if ok(ctx, probe) {
            return Ok(());
        }
        if i + 1 < tries {
            probe.pause();
        }
    }
    Err(format!("{what}: not up after {tries} s"))
}

pub(crate) fn control_bin() -> String {
    format!("{}/sulam-control", paths::BIN_DIR)
}

fn node_bin() -> String {
    format!("{}/sulam-node", paths::BIN_DIR)
}

/// Runs a program as `sulam`; answers its stdout.
pub(crate) fn as_sulam(ctx: &mut Ctx, program: &str, args: &[&str]) -> Result<String, String> {
    let mut all = vec!["-u", system::USER, "--", program];
    all.extend_from_slice(args);
    Ok(ctx.runner.run_ok("runuser", &all)?.stdout)
}

/// The node's site for this install, `[node]` in sulam.toml checked
/// against the shop's `domain`; its notes are shown.
fn node_site(ctx: &mut Ctx, probe: &mut dyn Probe, shop: Option<&str>) -> Result<NodeSite, String> {
    let public_ip = ctx
        .config
        .node
        .ip
        .or(ctx.config.server.public_ip)
        .or_else(|| probe.public_addrs().first().copied());
    let root = ctx.root;
    let site = nodesite::plan(
        &ctx.config.node,
        ctx.state.network(),
        shop,
        public_ip,
        |p| nodesite::check_folder(&root.path(&p.to_string_lossy())),
    )?;
    sulam_core::outln!("  node domain: {}", site.domain);
    for note in &site.notes {
        sulam_core::outln!("  {note}");
    }
    Ok(site)
}

/// Builds the library mirror (`[node] site = "library"`) into
/// [`paths::LIBRARY_SITE`], or on a later run brings it back to what its
/// manifest records: a copy still as installed is not fetched again. Named
/// `[node] site_name`, else the node's domain. The pages are root's and
/// read-only to everyone else (folders 0755, files 0644); the manifest is
/// root's only (0700). A build that fails stops the step with the
/// builder's message.
fn library_site(ctx: &mut Ctx, probe: &mut dyn Probe, site: &NodeSite) -> Result<(), String> {
    let out = ctx.root.path(paths::LIBRARY_SITE);
    let state = ctx.root.path(paths::LIBRARY_STATE);
    let top = ctx.root.path(paths::LIBRARY);
    if ctx.runner.is_dry() {
        sulam_core::outln!(
            "  library mirror: would build it into {}.",
            paths::LIBRARY_SITE
        );
        return Ok(());
    }
    for (dir, mode) in [(&top, 0o755), (&state, 0o700)] {
        fsutil::ensure_dir(dir, mode).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let name = site.name.clone().unwrap_or_else(|| site.domain.clone());
    if library::load(&state)?.is_none() {
        sulam_core::outln!(
            "  library mirror: picking 2 or 3 sources and downloading them, one file at a \
             time with pauses between requests (60 s on ftp.gnu.org). This can take a while."
        );
    }
    let (mut rng, mut fetcher) = probe.library();
    let built = library::build(
        &name,
        &out,
        &state,
        &mut *rng,
        &mut *fetcher,
        &library::Limits::default(),
    )
    .map_err(|e| format!("the library mirror could not be built: {e}"))?;
    for note in &built.notes {
        sulam_core::outln!("  library mirror: {note}");
    }
    let sources: Vec<String> = built
        .manifest
        .sources
        .iter()
        .map(|s| {
            let items: Vec<String> = s
                .items
                .iter()
                .map(|i| format!("{} {}", i.title, i.version))
                .collect();
            format!("{} ({})", s.dir, items.join(", "))
        })
        .collect();
    sulam_core::outln!(
        "  library mirror: {} in {}: {}.",
        if built.reused {
            "kept as first built"
        } else {
            "built"
        },
        paths::LIBRARY_SITE,
        sources.join("; ")
    );
    Ok(())
}

/// The site options for `sulam-node join` and `configure`. They carry the
/// operator's agreement to the ACME server's terms: step 3's, or one given
/// for the node on an earlier run, for the same directory; else asked now
/// as step 3 asks (with `acme.accept_terms = true` in sulam.toml, or at a
/// prompt), and recorded. Without a yes the step stops: sulam-node would
/// get no certificate and start no proxy.
fn node_site_args(ctx: &mut Ctx, site: &NodeSite) -> Result<Vec<String>, String> {
    let directory = acme::directory_url(ctx.config.acme.directory.as_deref())?;
    let earlier = acme::agreed_earlier(ctx.state.tls.as_ref(), &directory).is_some()
        || ctx.state.node_terms_agreed.as_deref() == Some(directory.as_str());
    if !earlier {
        let accept = ctx.config.acme.accept_terms;
        let interactive = ctx.term.interactive();
        let term = &mut ctx.term;
        acme::agree(accept, interactive, |p| term.ask(p))?;
        match ctx.state.tls.as_mut().filter(|t| t.directory == directory) {
            Some(t) => t.terms_agreed = true,
            None => ctx.state.node_terms_agreed = Some(directory.clone()),
        }
        ctx.save()?;
    }
    // The node's own address, when the shop has another one: VLESS,
    // Hysteria and port 80 listen there only.
    let mut args = match ctx.config.node.ip {
        Some(ip) => vec!["--listen".to_string(), ip.to_string()],
        None => Vec::new(),
    };
    args.extend(site.args(&directory, true));
    Ok(args)
}

/// True if sulam-node has joined (as `sulam-node join` itself checks).
fn joined_earlier(ctx: &Ctx) -> bool {
    let etc = ctx.root.path(paths::ETC_NODE);
    etc.join("control.toml").exists() && etc.join("node.crt").exists()
}

/// `--role node`: the `--join` token, needed until the node has joined.
fn join_token(ctx: &Ctx) -> Result<Option<String>, String> {
    if ctx.state.role() != Role::Node || joined_earlier(ctx) {
        return Ok(None);
    }
    ctx.join.clone().map(Some).ok_or_else(|| {
        "this node has not joined its control server yet. On the control server, run \
         `sudo sulam-control node add` for a join token (it works once, for 1 hour), \
         then here: sulam install --resume --join <token> (or --join - to give it on \
         stdin)"
            .to_string()
    })
}

/// Joins the node to the control server with its site settings; a node
/// that joined earlier gets them from `sulam-node configure`.
fn join_node(ctx: &mut Ctx, site: &NodeSite, site_args: &[String]) -> Result<(), String> {
    let program = node_bin();
    let host = site.domain.as_str();
    if joined_earlier(ctx) {
        let mut args = vec!["configure", "--host", host];
        args.extend(site_args.iter().map(String::as_str));
        let said = as_sulam(ctx, &program, &args)?;
        if said.trim() == "changed" {
            // `try-restart` does nothing when it is not running; `enable
            // --now` then starts it.
            ctx.runner
                .run_ok("systemctl", &["try-restart", unit::NODE])?;
            sulam_core::outln!(
                "  node: joined earlier; its site settings changed, so it was restarted."
            );
        } else {
            sulam_core::outln!("  node: joined earlier; its site settings are unchanged.");
        }
        return Ok(());
    }
    let token = match join_token(ctx)? {
        // The token from the control server, given with `--join`.
        Some(t) => t,
        None => as_sulam(
            ctx,
            &control_bin(),
            &[
                "--config",
                paths::CONTROL_CONFIG,
                "node",
                "add",
                "--name",
                host,
            ],
        )?,
    };
    let token = token.trim();
    if token.is_empty() {
        return Err("no join token: sulam-control node add printed none".into());
    }
    let mut args = vec!["-u", system::USER, "--", &program, "join", "--host", host];
    args.extend(site_args.iter().map(String::as_str));
    args.push("-");
    // The token goes on stdin only; an error shows stderr, never the input.
    ctx.runner.run_input_ok("runuser", &args, token)?;
    sulam_core::outln!("  node: joined the control server.");
    Ok(())
}

/// Waits until sulam-node has its certificate: it names the node's domain
/// and has not expired.
fn node_certificate(ctx: &mut Ctx, probe: &mut dyn Probe, site: &NodeSite) -> Result<(), String> {
    let path = ctx.root.path(paths::NODE_SITE_TLS).join("fullchain.pem");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let now = i64::try_from(now).map_err(|_| "the clock is out of range".to_string())?;
    wait_n(ctx, probe, CERT_TRIES, "the node's certificate", |_, _| {
        std::fs::read(&path)
            .ok()
            .and_then(|pem| cert::read(&pem).ok())
            .is_some_and(|c| c.names.contains(&site.domain) && c.not_after > now)
    })
    .map_err(|e| {
        let port80 = match site.content {
            Content::Target(_) => format!(
                "your web server serves {} at http://{}/.well-known/acme-challenge/",
                paths::ACME_CHALLENGE,
                site.domain
            ),
            _ => "port 80/tcp is open, also in the provider's firewall".into(),
        };
        format!(
            "{e}. sulam-node asks Let's Encrypt for it and starts the proxies only once it \
             has it. Check that {} points to this server and that {port80}; `systemctl \
             status sulam-node` shows why it waits. Then run `sulam install --resume`",
            site.domain
        )
    })?;
    sulam_core::outln!(
        "  node certificate: in {} for {}.",
        paths::NODE_SITE_TLS,
        site.domain
    );
    Ok(())
}

/// The site answers on loopback (Reality's target, Hysteria's
/// masquerade), and port 80 redirects to it. Not with `site_target`: the
/// operator's own server answers both.
fn node_site_answers(ctx: &mut Ctx, probe: &mut dyn Probe, site: &NodeSite) -> Result<(), String> {
    if let Content::Target(t) = site.content {
        sulam_core::outln!(
            "  node site: your web server at {t} (Reality and Hysteria pass probes to it; \
             not checked here)."
        );
        return Ok(());
    }
    let https = format!("https://127.0.0.1:{}/", nodesite::SITE_PORT);
    let mut last = String::new();
    wait(ctx, probe, "the node's site on loopback", |_, p| {
        match p.local(&https) {
            Ok(r) if r.status < 500 && r.alt_svc.as_deref().is_some_and(is_h3_443) => true,
            Ok(r) => {
                last = format!("HTTP {}, Alt-Svc {:?}", r.status, r.alt_svc);
                false
            }
            Err(e) => {
                last = e;
                false
            }
        }
    })
    .map_err(|e| format!("{e} (last: {last})"))?;
    sulam_core::outln!("  node site: answers on {https}.");

    // sulam-node's port 80 is on the node's own address when it has one.
    let plain = match ctx.config.node.ip {
        Some(IpAddr::V4(a)) => format!("http://{a}/"),
        Some(IpAddr::V6(a)) => format!("http://[{a}]/"),
        None => "http://127.0.0.1/".to_string(),
    };
    let plain = plain.as_str();
    let want = format!("https://{}/", site.domain);
    let mut last = String::new();
    wait(ctx, probe, "the node's port 80", |_, p| {
        match p.local(plain) {
            Ok(r) if r.status == 301 && r.location.as_deref() == Some(want.as_str()) => true,
            Ok(r) => {
                last = format!("HTTP {}, Location {:?}", r.status, r.location);
                false
            }
            Err(e) => {
                last = e;
                false
            }
        }
    })
    .map_err(|e| format!("{e} (last: {last})"))?;
    sulam_core::outln!("  port 80: redirects to {want}.");
    Ok(())
}

/// `Alt-Svc` naming HTTP/3 on port 443, as sulam-node sends it.
fn is_h3_443(v: &str) -> bool {
    v.split(',')
        .any(|alt| alt.trim().starts_with("h3=\":443\""))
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
    // The shop's own address (`[server] ip`), else every IPv4 address, as
    // before.
    let shop_ip = ctx
        .config
        .server
        .ip
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let (mgmt_listen, mgmt_addr) = match role {
        Role::All => {
            let a = format!("127.0.0.1:{MGMT_PORT}");
            (a.clone(), a)
        }
        _ => (
            SocketAddr::new(shop_ip, MGMT_PORT).to_string(),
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
        // The shop's own address (`[server] ip`), else every address.
        "web_listen": SocketAddr::new(shop_ip, WEB_PORT).to_string(),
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
            // The control server runs every `eravon` call through the
            // seller-key helper and holds no passcode.
            "helper_socket": paths::ERAVON_SOCKET,
            "send": false,
            "timeout_secs": unit::ERAVON_TIMEOUT_SECS,
        },
        "sanctions_list": paths::SANCTIONS_LIST,
        "rpc_urls": rpc_urls,
        // The token the service is paid in: its `Transfer` logs show the
        // payers, and its symbol is shown with every amount.
        "token": seller::token_address(ctx),
        "token_symbol": ctx.state.token().symbol(),
        "payout": payout_config(ctx)?,
    });
    // `import_apps` is set by hand (docs/design/control.md): carried over
    // unchanged from the file this one replaces; absent stays absent.
    let mut config = config;
    if let Some(apps) = written_import_apps(ctx) {
        config["import_apps"] = apps;
    }
    // Closed until the hand-back (docs/design/unattended.md#hand-back).
    if ctx.state.unattended {
        config["not_open"] = json!(true);
    }
    let dir = ctx.root.path(paths::ETC_CONTROL);
    fsutil::ensure_dir(&dir, 0o755).map_err(|e| format!("{}: {e}", dir.display()))?;
    save_control(ctx, &config)?;
    sulam_core::outln!("  control config: {}", paths::CONTROL_CONFIG);
    Ok(())
}

/// Writes the control config, readable by its own user and root only.
fn save_control(ctx: &mut Ctx, config: &Value) -> Result<(), String> {
    let path = ctx.root.path(paths::CONTROL_CONFIG);
    let mut text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    text.push('\n');
    fsutil::write_atomic(&path, text.as_bytes(), 0o640)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let (_, gid) = system::lookup_user(ctx.runner)?
        .ok_or_else(|| format!("the {} user does not exist (step 2)", system::USER))?;
    std::os::unix::fs::chown(&path, None, Some(gid))
        .map_err(|e| format!("chown {}: {e}", path.display()))?;
    Ok(())
}

/// The `import_apps` of the control config a former run wrote, as the
/// operator left it there. `None` when the file or the field is absent, or
/// the file does not read as JSON (the control server would not load it
/// either).
fn written_import_apps(ctx: &Ctx) -> Option<Value> {
    let bytes = std::fs::read(ctx.root.path(paths::CONTROL_CONFIG)).ok()?;
    let mut v: Value = serde_json::from_slice(&bytes).ok()?;
    v.get_mut("import_apps").map(Value::take)
}

/// The control config's plans (docs/design/control.md#plans): each plan of
/// sulam.toml, in file order, for sale; then each published plan no longer
/// in the file, in the order published, not for sale, so its orders keep
/// working. Each with the settings it was published with (step 9 stops if
/// they differ from the file's).
fn control_plans(ctx: &Ctx) -> Result<Vec<Value>, String> {
    let seller = &ctx.state.seller;
    let symbol = ctx.state.token().symbol();
    let file = for_sale(ctx);
    let mut out = Vec::new();
    for p in &file {
        let done = seller
            .published(&p.id)
            .ok_or_else(|| format!("plan {} is not published; step 9 publishes it", p.id))?;
        let mut plan = control_plan(done, true, symbol)?;
        // What one order's deposit takes at most (step 9): the control
        // server warns when the seller key cannot cover it.
        if let Some(d) = seller.deposits.get(&p.id) {
            plan["deposit"] = json!(d);
        }
        out.push(plan);
    }
    for done in &seller.plans {
        if !file.iter().any(|p| p.id == done.id) {
            out.push(control_plan(done, false, symbol)?);
        }
    }
    Ok(out)
}

/// The plans of sulam.toml the control config sells: none while they wait
/// for the hand-back (`Seller::plans_wait`), and none that waits to be
/// signed again: the shop hands out no link that takes no order.
fn for_sale(ctx: &Ctx) -> Vec<crate::config::Plan> {
    if ctx.state.seller.plans_wait {
        return Vec::new();
    }
    let waits = ctx.state.stale_plans(&ctx.config);
    let mut plans = ctx.config.plans();
    plans.retain(|p| !waits.contains(&p.id));
    plans
}

/// Takes the plans that wait to be signed again off sale in the control
/// config as it stands, and restarts a running control server: after step 1
/// moved Eravon to a new contract, before anything is asked. Only their
/// `for_sale` changes, so orders under them go on. Answers whether any was
/// on sale.
pub fn take_off_sale(ctx: &mut Ctx) -> Result<bool, String> {
    let waits = ctx.state.stale_plans(&ctx.config);
    let path = ctx.root.path(paths::CONTROL_CONFIG);
    if waits.is_empty() || ctx.runner.is_dry() || !path.exists() {
        return Ok(false);
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut v: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut any = false;
    for p in v["plans"].as_array_mut().into_iter().flatten() {
        let id = p["id"].as_str().unwrap_or_default();
        // Absent means for sale (server/control/src/config.rs).
        if waits.iter().any(|w| w == id) && p["for_sale"] != Value::Bool(false) {
            p["for_sale"] = json!(false);
            any = true;
        }
    }
    if any {
        save_control(ctx, &v)?;
        ctx.state.seller.for_sale = Some(for_sale(ctx).into_iter().map(|p| p.id).collect());
        ctx.save()?;
        ctx.runner
            .run_ok("systemctl", &["try-restart", unit::ERAVON, unit::CONTROL])?;
    }
    Ok(any)
}

/// One plan of the control config, its price shown in `symbol`.
fn control_plan(done: &PublishedPlan, for_sale: bool, symbol: &str) -> Result<Value, String> {
    let p = done.settings.plan(&done.id);
    units(&p.price, TOKEN_DECIMALS).map_err(|e| format!("plan {}: price: {e}", p.id))?;
    let bytes = p
        .bytes()
        .ok_or_else(|| format!("plan {}: gb too large", p.id))?;
    let mut plan = json!({
        "id": p.id,
        "title": p.title,
        "bytes": bytes,
        "days": p.days,
        "price": format!("{} {symbol}", p.price),
        "link": done.link,
        // The offers it had before too: orders on them go on.
        "terms_hashes": std::iter::once(&done.terms_hash)
            .chain(done.earlier.iter().map(|e| &e.terms_hash))
            .collect::<Vec<_>>(),
        "for_sale": for_sale,
    });
    // The published offer's open window (step 9): the control server keeps
    // the plan's unbound checkouts for it plus a day. Not read: left out,
    // and the server keeps them for step 7's window plus a day.
    if let Some(w) = done.open_window_secs {
        plan["open_window_secs"] = json!(w);
    }
    // The published offer's expiry (step 9): the control server stops
    // offering the plan before it (E5 of the 2026-12-18 review).
    if let Some(e) = done.expiry {
        plan["expiry"] = json!(e);
    }
    // The order limit set in Eravon (step 9): Eravon opens this many
    // orders for the plan, then takes it off sale. Left out when it has
    // none.
    match done.settings.limit() {
        0 => {}
        n => plan["order_limit"] = json!(n),
    }
    Ok(plan)
}

/// The daily payout's settings (docs/design/split.md, "Payout"): the split
/// and the payout key step 6 recorded, the key's file (the payout service
/// reads it as a systemd credential instead), and the threshold in the
/// token's smallest units. `null` while step 6 has not recorded both.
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
        // Its own folder: it runs as its own user (sulam-payout).
        "dir": paths::PAYOUT_DIR,
    }))
}

/// Step 11: where everything is.
pub fn done(ctx: &mut Ctx) -> Result<(), String> {
    sulam_core::outln!();
    for line in summary(&ctx.state, &ctx.config) {
        sulam_core::outln!("{line}");
    }
    if let Some(line) = record_line(&ctx.state) {
        sulam_core::outln!("{line}");
    }
    if ctx.state.unattended {
        sulam_core::outln!();
        sulam_core::outln!("{}", crate::unattended::root_controls());
        crate::unattended::remind(ctx.root);
    }
    Ok(())
}

/// The lines step 11 prints. Buyers start from the shop page: it makes a
/// checkout whose pay link brings them back to Sulam after paying. A plan's
/// own Eravon link does not, so it is labelled for listings only. One for
/// each plan for sale (in sulam.toml and published).
fn summary(state: &crate::state::State, config: &crate::config::Config) -> Vec<String> {
    if state.role() == Role::Node {
        return node_summary(state);
    }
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
    // sulam-check (docs/design/check.md#hosting-and-running-locally): the
    // page under check/ of the wiki's site, or its command line.
    out.push(format!(
        "  sulam-check:   the check/ page of the Sulam wiki, or in a Sulam clone: nix develop -c \
         node apps/check/src/cli.ts --chain {} --link '<Eravon link>'",
        state.network().name()
    ));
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
    if state.seller.plans_wait {
        out.push("  Plans:         published at hand-back, under the new key.".into());
    }
    if state.unattended {
        out.push(
            "  The shop is not open yet and sending is off: the owner runs `sudo sulam \
             hand-back` in their own SSH session to open it."
                .into(),
        );
    } else {
        out.push(
            "  The recovery words you wrote down are the only copy of the seller key \
             outside this server."
                .into(),
        );
    }
    out
}

/// Step 11 on `--role node`: where the node keeps its files. It sells
/// nothing itself: buyers get it through the control server it joined.
/// Step 11's line for an install whose release record was not checked
/// (`--no-record-check`; docs/design/release.md, "How the installer checks
/// a release").
fn record_line(state: &crate::state::State) -> Option<String> {
    state.record_unchecked.as_ref().map(|why| {
        format!(
            "  Release record: not checked (--no-record-check: {why}). Only the pins built \
             into this installer were checked; run `sulam install --resume` once the record \
             can be read."
        )
    })
}

fn node_summary(state: &crate::state::State) -> Vec<String> {
    let mut out = vec![
        format!("sulam-node is installed on {}.", state.network().name()),
        format!(
            "  Node:          {}/node.toml, its key and its control server's address",
            paths::ETC_NODE
        ),
        format!("  Certificate:   {}", paths::NODE_SITE_TLS),
    ];
    if let Some(c) = &state.config {
        out.push(format!("  Settings:      {}", c.display()));
    }
    out.push(format!("  Install state: {}", paths::STATE));
    out.push(
        "  The control server lists it with `sudo sulam-control node list` and gives \
         buyers its address."
            .into(),
    );
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn step_11_says_again_that_the_record_was_not_checked() {
        let mut s = crate::state::State::new(Role::All, sulam_core::Network::Base, None);
        assert_eq!(record_line(&s), None);
        s.record_unchecked = Some("no release record yet".into());
        let line = record_line(&s).unwrap();
        assert!(
            line.contains("not checked (--no-record-check: no release record yet)"),
            "{line}"
        );
    }

    use super::*;
    use crate::eravon::testing::Fake;
    use crate::fsutil::TestDir;
    use crate::runner::{Output, Script};
    use crate::seller::testing::{SELLER, me_passwd};
    use crate::site::library::rng::SplitMix64;
    use crate::site::library::tests::{FakeWeb, web};
    use crate::state::{PlanSettings, PublishedPlan, State, Tls};
    use std::cell::RefCell;
    use std::rc::Rc;
    use sulam_core::Network;

    /// The node's domain in these tests: the sslip.io name of the address
    /// [`Fixed`] gives.
    const NODE: &str = "45-77-10-5.sslip.io";

    struct Fixed {
        status: u16,
        pauses: u32,
        /// The node's site and port 80 answer as sulam-node does.
        site: bool,
        /// The web the library mirror is built from, shared with the test
        /// so it can read what was asked; `None`: no request may be made.
        web: Option<Rc<RefCell<FakeWeb>>>,
        /// Where the node's port 80 is asked.
        plain: &'static str,
    }

    impl Fixed {
        fn new(status: u16) -> Fixed {
            Fixed {
                status,
                pauses: 0,
                site: true,
                web: None,
                plain: "http://127.0.0.1/",
            }
        }
    }

    /// The library's fixture web, shared.
    struct SharedWeb(Option<Rc<RefCell<FakeWeb>>>);

    impl library::Fetcher for SharedWeb {
        fn get(&mut self, url: &str, max: u64) -> Result<library::Got, String> {
            match &self.0 {
                Some(w) => w.borrow_mut().get(url, max),
                None => panic!("unexpected request for {url}"),
            }
        }
    }

    impl Probe for Fixed {
        fn status(&mut self, _: &str) -> Result<u16, String> {
            Ok(self.status)
        }
        fn local(&mut self, url: &str) -> Result<Reply, String> {
            if !self.site {
                return Err("connection refused".into());
            }
            Ok(if url == "https://127.0.0.1:62792/" {
                Reply {
                    status: 200,
                    alt_svc: Some("h3=\":443\"; ma=86400".into()),
                    location: None,
                }
            } else {
                assert_eq!(url, self.plain);
                Reply {
                    status: 301,
                    alt_svc: None,
                    location: Some(format!("https://{NODE}/")),
                }
            })
        }
        fn public_addrs(&mut self) -> Vec<IpAddr> {
            vec!["45.77.10.5".parse().unwrap()]
        }
        fn pause(&mut self) {
            self.pauses += 1;
        }
        fn library(&mut self) -> (Box<dyn library::Rng>, Box<dyn library::Fetcher>) {
            (
                Box::new(SplitMix64(7)),
                Box::new(SharedWeb(self.web.clone())),
            )
        }
    }

    /// The certificate sulam-node got for [`NODE`].
    fn node_cert(root: &crate::paths::Root) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let (chain, _) = cert::tests::make(&[NODE], now - 86_400, now + 89 * 86_400);
        let dir = root.path(paths::NODE_SITE_TLS);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fullchain.pem"), chain).unwrap();
    }

    /// A node that joined earlier.
    fn joined(root: &crate::paths::Root) {
        let etc = root.path(paths::ETC_NODE);
        std::fs::create_dir_all(&etc).unwrap();
        std::fs::write(etc.join("control.toml"), "").unwrap();
        std::fs::write(etc.join("node.crt"), "").unwrap();
    }

    fn state(role: Role) -> State {
        let mut s = State::new(role, Network::Sepolia, None);
        s.tls = Some(Tls {
            domain: "vpn.example.org".into(),
            directory: acme::directory_url(None).unwrap(),
            not_after: 0,
            terms_agreed: true,
        });
        s.seller.address = Some(SELLER.into());
        s.seller.plans = vec![PublishedPlan {
            id: "p100".into(),
            product: "p1".into(),
            link: "eravon://open?e=abc".into(),
            terms_hash: "0x12".into(),
            settings: PlanSettings::of(&crate::config::Plan::example()),
            from_file: false,
            open_window_secs: Some(172_800),
            expiry: None,
            revoked: false,
            contract: None,
            key: None,
            earlier: vec![],
        }];
        s
    }

    /// Each plan's order limit in Eravon goes into the control config, so
    /// the shop can say when a plan has sold out; none when it has none.
    #[test]
    fn the_order_limit_is_written_into_the_control_config() {
        let mut rec = state(Role::All).seller.plans[0].clone();
        let plan = control_plan(&rec, true, "USDC").unwrap();
        assert_eq!(plan["order_limit"], 50);
        rec.settings.order_limit = Some(0);
        assert!(
            control_plan(&rec, true, "USDC")
                .unwrap()
                .get("order_limit")
                .is_none()
        );
        rec.settings.order_limit = None;
        assert!(
            control_plan(&rec, true, "USDC")
                .unwrap()
                .get("order_limit")
                .is_none()
        );
    }

    #[test]
    fn summary_sends_buyers_to_the_shop() {
        let lines = summary(
            &state(Role::All),
            &crate::config::Config::parse(ONE_PLAN).unwrap(),
        );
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
            c if c.starts_with("getent passwd sulam-") => {
                Output::code(0, &crate::seller::testing::me_passwd_of(c))
            }
            c if c.ends_with(" init") => Output::code(0, "AB:CD\n"),
            c if c.contains(" node add ") => Output::code(0, &format!("{TOKEN}\n")),
            c if c.contains("/sulam-node configure ") => Output::code(0, "unchanged\n"),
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
        r: Script,
        setup: impl FnOnce(&mut Ctx),
    ) -> (Result<(), String>, Script, State) {
        run_probe(t, role, Fixed::new(status), order_list, r, setup)
    }

    /// [`run_in`] with `probe`; sulam-node has its certificate unless
    /// `setup` removes it.
    fn run_probe(
        t: &TestDir,
        role: Role,
        mut probe: Fixed,
        order_list: &str,
        mut r: Script,
        setup: impl FnOnce(&mut Ctx),
    ) -> (Result<(), String>, Script, State) {
        let root = t.root();
        node_cert(&root);
        let fake = Fake::new(&t.0);
        std::fs::create_dir_all(root.path(paths::UNIT_DIR)).unwrap();
        std::fs::create_dir_all(root.path(paths::ETC_CONTROL)).unwrap();
        std::fs::write(root.path(paths::ERAVON_PASS), "Ab3dE7gH").unwrap();
        fake.answer("seller-order-list", order_list, 0);
        let (res, st) = {
            let mut ctx = Ctx::for_test(&root, state(role), &mut r);
            ctx.eravon_bin = Some(fake.seat.bin.clone());
            setup(&mut ctx);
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
            pos(
                "systemctl enable --now sulam-firewall.service sulam-eravon.service sulam-control.service"
            ) < pos("systemctl enable --now sulam-sanctions.timer")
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
        // Sepolia USDC, from Eravon's token table (sulam_core::Token).
        assert_eq!(cfg["token"], "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238");
        assert_eq!(cfg["token_symbol"], "USDC");
        // The older key is no longer written.
        assert!(cfg.get("usdc").is_none());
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
    fn unattended_the_shop_ends_closed_with_sending_off() {
        let t = TestDir::new("start-unattended");
        let (res, r, _) = run_in(
            &t,
            Role::All,
            404,
            r#"{"ok":true,"rows":[],"count":0}"#,
            runner(),
            |ctx| {
                // Step 9 published nothing: the plans wait for the hand-back.
                ctx.state.unattended = true;
                ctx.state.seller.plans_wait = true;
                ctx.state.seller.plans.clear();
            },
        );
        res.unwrap();
        let calls = r.calls.join("\n");
        assert!(!calls.contains("send on"), "{calls}");
        // The checks still ran.
        assert!(calls.contains("ss -Hulnp"), "{calls}");
        let cfg = control_config(&t);
        assert_eq!(cfg["not_open"], true);
        assert_eq!(cfg["eravon"]["send"], false);
        // No plan for sale.
        assert_eq!(cfg["plans"], json!([]), "{cfg}");

        // Opened by the hand-back: the mark cleared, the config rewritten
        // without not_open, the control server started, then sending on.
        let root = t.root();
        let mut r = runner();
        let mut st = state(Role::All);
        st.seller.for_sale = Some(vec!["p100".into()]);
        let mut ctx = Ctx::for_test(&root, st, &mut r);
        ctx.config = crate::config::Config::parse(ONE_PLAN).unwrap();
        open_shop(&mut ctx, &mut Fixed::new(404)).unwrap();
        let calls = r.calls.join("\n");
        let pos = |s: &str| {
            calls
                .find(s)
                .unwrap_or_else(|| panic!("{s} not in {calls}"))
        };
        assert!(
            pos("systemctl try-restart sulam-eravon.service sulam-control.service")
                < pos("send on")
        );
        assert!(calls.lines().last().unwrap().ends_with("send on"));
        let cfg = control_config(&t);
        assert!(cfg.get("not_open").is_none());
        // The plans the hand-back published are for sale.
        assert_eq!(cfg["plans"][0]["for_sale"], true, "{cfg}");
    }

    #[test]
    fn unattended_step_11_says_the_shop_is_closed_until_the_hand_back() {
        let mut st = state(Role::All);
        st.unattended = true;
        let lines = summary(&st, &crate::config::Config::default()).join("\n");
        assert!(lines.contains("sudo sulam hand-back"), "{lines}");
        assert!(!lines.contains("you wrote down"), "{lines}");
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
                < pos(
                    "systemctl enable --now sulam-firewall.service sulam-eravon.service sulam-control.service"
                )
        );
        // The node joins under its own domain, with its site settings and
        // the agreement step 3 recorded.
        let join = format!(
            "sulam-node join --host {NODE} --domain {NODE} --acme-directory \
             https://acme-v02.api.letsencrypt.org/directory --acme-agreed -"
        );
        assert!(pos(&format!("node add --name {NODE}")) < pos(&join));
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

    /// An install on Base: the control server reads chain 8453 and Base's
    /// USDC (docs/design/chains.md).
    #[test]
    fn a_base_install_writes_base_into_the_control_config() {
        let t = TestDir::new("service-base");
        let (res, _, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |ctx| {
            let mut base = State::new(Role::Control, Network::Base, None);
            base.tls = ctx.state.tls.clone();
            base.seller = ctx.state.seller.clone();
            ctx.state = base;
        });
        res.unwrap();
        let cfg = control_config(&t);
        assert_eq!(cfg["chain_id"], 8453);
        assert_eq!(cfg["token"], "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");
        assert_eq!(cfg["token_symbol"], "USDC");
    }

    /// A USDT install on Base: the control server reads Base's USDT and
    /// shows prices in USDT.
    #[test]
    fn a_usdt_install_writes_usdt_into_the_control_config() {
        let t = TestDir::new("service-usdt");
        let (res, _, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |ctx| {
            let mut base =
                State::new(Role::Control, Network::Base, None).paid_in(sulam_core::Token::Usdt);
            base.tls = ctx.state.tls.clone();
            base.seller = ctx.state.seller.clone();
            ctx.state = base;
        });
        res.unwrap();
        let cfg = control_config(&t);
        assert_eq!(cfg["chain_id"], 8453);
        assert_eq!(cfg["token"], "0xfde4C96c8593536E31F229EA8f37b2ADa2699bb2");
        assert_eq!(cfg["token_symbol"], "USDT");
        let prices: Vec<_> = cfg["plans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["price"].as_str().unwrap().to_string())
            .collect();
        assert!(!prices.is_empty());
        assert!(prices.iter().all(|p| p.ends_with(" USDT")), "{prices:?}");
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
    fn import_apps_set_by_hand_is_kept_and_absent_stays_absent() {
        let t = TestDir::new("import-apps");
        let ok = r#"{"ok":true}"#;
        let (res, _, _) = run_in(&t, Role::Control, 404, ok, runner(), |_| {});
        res.unwrap();
        assert!(control_config(&t).get("import_apps").is_none());

        // The operator adds it by hand; a rerun keeps it as it is.
        let path = t.root().path(paths::CONTROL_CONFIG);
        let mut cfg = control_config(&t);
        cfg["import_apps"] = serde_json::json!(["clash", "hiddify"]);
        std::fs::write(&path, cfg.to_string()).unwrap();
        let (res, _, _) = run_in(&t, Role::Control, 404, ok, runner(), |_| {});
        res.unwrap();
        assert_eq!(
            control_config(&t)["import_apps"],
            serde_json::json!(["clash", "hiddify"])
        );
        // `[]` (none) is kept too.
        let mut cfg = control_config(&t);
        cfg["import_apps"] = serde_json::json!([]);
        std::fs::write(&path, cfg.to_string()).unwrap();
        let (res, _, _) = run_in(&t, Role::Control, 404, ok, runner(), |_| {});
        res.unwrap();
        assert_eq!(control_config(&t)["import_apps"], serde_json::json!([]));
        // Taken out by hand: absent again.
        let mut cfg = control_config(&t);
        cfg.as_object_mut().unwrap().remove("import_apps");
        std::fs::write(&path, cfg.to_string()).unwrap();
        let (res, _, _) = run_in(&t, Role::Control, 404, ok, runner(), |_| {});
        res.unwrap();
        assert!(control_config(&t).get("import_apps").is_none());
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
        assert_eq!(p["dir"], paths::PAYOUT_DIR);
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
        const RESTART: &str = "systemctl try-restart sulam-eravon.service sulam-control.service";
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

    /// Answers `sulam-control send` with sending `on`; the rest as
    /// [`runner_answer`].
    fn runner_sending(on: bool) -> Script {
        Script::new(move |cmd| {
            if cmd.ends_with(" send") {
                Output::code(0, &format!("{{\n  \"ok\": true,\n  \"send\": {on}\n}}\n"))
            } else {
                runner_answer(cmd)
            }
        })
    }

    fn sends_on(r: &Script) -> bool {
        r.calls.iter().any(|c| c.ends_with("send on"))
    }

    #[test]
    fn the_first_step_10_turns_sending_on_and_records_it() {
        let t = TestDir::new("send-first");
        let (res, r, st) = run_in(
            &t,
            Role::Control,
            404,
            r#"{"ok":true}"#,
            runner_sending(false),
            |_| {},
        );
        res.unwrap();
        assert!(sends_on(&r), "{:?}", r.calls);
        assert!(st.seller.send_turned_on);
        let saved = State::load(&t.root().path(paths::STATE)).unwrap().unwrap();
        assert!(saved.seller.send_turned_on);
    }

    #[test]
    fn a_rerun_leaves_sending_off_when_the_operator_turned_it_off() {
        let t = TestDir::new("send-left-off");
        let (res, r, st) = run_in(
            &t,
            Role::Control,
            404,
            r#"{"ok":true}"#,
            runner_sending(false),
            |ctx| {
                ctx.state.seller.send_turned_on = true;
            },
        );
        res.unwrap();
        assert!(!sends_on(&r), "{:?}", r.calls);
        assert!(st.seller.send_turned_on);
    }

    #[test]
    fn a_rerun_with_sending_on_keeps_it_on_without_sending_it_again() {
        let t = TestDir::new("send-kept-on");
        let (res, r, _) = run_in(
            &t,
            Role::All,
            404,
            r#"{"ok":true}"#,
            runner_sending(true),
            |ctx| {
                ctx.state.seller.send_turned_on = true;
            },
        );
        res.unwrap();
        assert!(!sends_on(&r), "{:?}", r.calls);
        // It asked the control server after the checks.
        assert!(r.calls.last().unwrap().ends_with(" send"), "{:?}", r.calls);
    }

    #[test]
    fn a_rerun_stops_when_the_send_state_cannot_be_read() {
        let t = TestDir::new("send-unread");
        let (res, r, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.state.seller.send_turned_on = true;
        });
        let e = res.unwrap_err();
        assert!(e.contains("whether sending is on"), "{e}");
        assert!(!sends_on(&r));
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
        assert_eq!(
            restarts,
            ["systemctl try-restart sulam-eravon.service sulam-control.service"]
        );
        assert_eq!(st.restarts, [unit::NODE]);
    }

    /// A node that joined earlier gets its site settings through
    /// `sulam-node configure`; it is restarted only when they changed.
    #[test]
    fn a_joined_node_is_configured_and_restarted_only_on_a_change() {
        for (said, restarted) in [("unchanged\n", false), ("changed\n", true)] {
            let t = TestDir::new("node-configure");
            joined(&t.root());
            let r = Script::new(move |cmd| match cmd {
                c if c.contains("/sulam-node configure ") => Output::code(0, said),
                c => runner_answer(c),
            });
            let (res, r, _) = run_in(&t, Role::All, 404, r#"{"ok":true}"#, r, |_| {});
            res.unwrap();
            let calls = r.calls.join("\n");
            assert!(
                calls.contains(&format!(
                    "runuser -u sulam -- /opt/sulam/bin/sulam-node configure --host {NODE} \
                     --domain {NODE} --acme-directory"
                )),
                "{calls}"
            );
            assert!(!calls.contains("node add"), "{calls}");
            assert!(!calls.contains("sulam-node join"), "{calls}");
            assert_eq!(
                calls.contains("systemctl try-restart sulam-node.service"),
                restarted,
                "{said}: {calls}"
            );
        }
    }

    /// Without a recorded yes, the terms are asked as in step 3; with no
    /// terminal and no `accept_terms`, the node is not joined.
    /// A `--role node` install whose steps 1 and 2 are done, with `token`
    /// given as `--join`.
    fn node_only(token: Option<&str>) -> impl FnOnce(&mut Ctx) {
        let token = token.map(String::from);
        move |ctx: &mut Ctx| {
            ctx.state = State::new(Role::Node, Network::Sepolia, None);
            ctx.join = token;
        }
    }

    #[test]
    fn a_node_alone_joins_with_its_token_and_site_options_then_is_checked() {
        let t = TestDir::new("node-only");
        let setup = node_only(Some("sulam-join1.remote"));
        let (res, r, st) = run_probe(&t, Role::Node, Fixed::new(404), "", runner(), |ctx| {
            setup(ctx);
            ctx.config.acme.accept_terms = Some(true);
        });
        res.unwrap();
        // The agreement is recorded for the node: there is no step 3.
        assert_eq!(
            st.node_terms_agreed.as_deref(),
            Some("https://acme-v02.api.letsencrypt.org/directory")
        );
        assert!(st.tls.is_none());
        let calls = r.calls.join("\n");
        let pos = |s: &str| {
            calls
                .find(s)
                .unwrap_or_else(|| panic!("{s} not in {calls}"))
        };
        let join = format!(
            "runuser -u sulam -- /opt/sulam/bin/sulam-node join --host {NODE} --domain {NODE} \
             --acme-directory https://acme-v02.api.letsencrypt.org/directory --acme-agreed -"
        );
        assert!(pos("systemctl daemon-reload") < pos(&join));
        assert!(pos(&join) < pos("systemctl enable --now sulam-node.service"));
        assert!(pos("enable --now sulam-node.service") < pos("ss -Htlnp"));
        assert!(pos("ss -Htlnp") < pos("ss -Hulnp"));
        // The token only on stdin; nothing of the control server runs here.
        assert_eq!(r.inputs, ["sulam-join1.remote"]);
        assert!(!calls.contains("sulam-join1.remote"), "{calls}");
        assert!(!calls.contains("sulam-control"), "{calls}");
        assert!(!calls.contains("send on"), "{calls}");
        assert!(!t.root().path(paths::CONTROL_CONFIG).exists());
        let summary = summary(&st, &crate::config::Config::default()).join("\n");
        assert!(summary.starts_with("sulam-node is installed on sepolia."));
        assert!(!summary.contains("Shop:") && !summary.contains("Seller:"));

        // A rerun (`--resume` without --join): configured, not joined again,
        // and the recorded yes is not asked again.
        joined(&t.root());
        let setup = node_only(None);
        let (res, r, st2) = run_probe(&t, Role::Node, Fixed::new(404), "", runner(), |ctx| {
            setup(ctx);
            ctx.state.node_terms_agreed = st.node_terms_agreed.clone();
        });
        res.unwrap();
        assert!(r.calls.iter().any(|c| c.contains(&format!(
            "sulam-node configure --host {NODE} --domain {NODE}"
        ))));
        assert!(r.inputs.is_empty());
        assert_eq!(st2.node_terms_agreed, st.node_terms_agreed);
    }

    #[test]
    fn with_two_ips_the_shop_and_the_node_each_listen_on_their_own() {
        let t = TestDir::new("two-ips");
        let probe = Fixed {
            plain: "http://[2a01:4f8::7]/",
            ..Fixed::new(404)
        };
        let (res, r, _) = run_probe(&t, Role::All, probe, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.config.server.ip = Some("45.77.10.5".parse().unwrap());
            ctx.config.node.ip = Some("2a01:4f8::7".parse().unwrap());
            ctx.config.node.domain = Some(NODE.into());
        });
        res.unwrap();
        let cfg = control_config(&t);
        assert_eq!(cfg["web_listen"], "45.77.10.5:8443");
        // Nodes on this server reach the control server on loopback.
        assert_eq!(cfg["mgmt_listen"], "127.0.0.1:9443");
        let join = r
            .calls
            .iter()
            .find(|c| c.contains("sulam-node join"))
            .unwrap();
        assert!(
            join.contains(&format!(
                "join --host {NODE} --listen 2a01:4f8::7 --domain {NODE} "
            )),
            "{join}"
        );

        // A rerun configures the same address; without one it is cleared.
        joined(&t.root());
        let probe = Fixed {
            plain: "http://[2a01:4f8::7]/",
            ..Fixed::new(404)
        };
        let (res, r, _) = run_probe(&t, Role::All, probe, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.config.server.ip = Some("45.77.10.5".parse().unwrap());
            ctx.config.node.ip = Some("2a01:4f8::7".parse().unwrap());
            ctx.config.node.domain = Some(NODE.into());
        });
        res.unwrap();
        assert!(r.calls.iter().any(|c| c.contains(&format!(
            "sulam-node configure --host {NODE} --listen 2a01:4f8::7 --domain {NODE}"
        ))));
        let (res, r, _) = run_in(&t, Role::All, 404, r#"{"ok":true}"#, runner(), |_| {});
        res.unwrap();
        assert!(
            r.calls
                .iter()
                .any(|c| c.contains("sulam-node configure") && !c.contains("--listen"))
        );
        assert_eq!(control_config(&t)["web_listen"], "0.0.0.0:8443");
    }

    #[test]
    fn a_control_server_on_its_own_address_listens_only_there() {
        let t = TestDir::new("control-ip");
        let (res, r, _) = run_in(&t, Role::Control, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.config.server.ip = Some("45.77.10.5".parse().unwrap());
        });
        res.unwrap();
        let cfg = control_config(&t);
        assert_eq!(cfg["web_listen"], "45.77.10.5:8443");
        assert_eq!(cfg["mgmt_listen"], "45.77.10.5:9443");
        assert_eq!(cfg["mgmt_addr"], "vpn.example.org:9443");
        assert!(!r.calls.iter().any(|c| c.contains("sulam-node")));
    }

    #[test]
    fn a_node_alone_on_its_own_address_is_named_by_it_on_sepolia() {
        let t = TestDir::new("node-only-ip");
        let setup = node_only(Some("tok"));
        let probe = Fixed {
            plain: "http://45.77.10.6/",
            ..Fixed::new(404)
        };
        let (res, r, _) = run_probe(&t, Role::Node, probe, "", runner(), |ctx| {
            setup(ctx);
            ctx.config.acme.accept_terms = Some(true);
            ctx.config.node.ip = Some("45.77.10.6".parse().unwrap());
        });
        // The certificate the test gives names NODE, not this address.
        let e = res.unwrap_err();
        assert!(e.contains("the node's certificate"), "{e}");
        let join = r
            .calls
            .iter()
            .find(|c| c.contains("sulam-node join"))
            .unwrap();
        assert!(
            join.contains(
                "--host 45-77-10-6.sslip.io --listen 45.77.10.6 --domain 45-77-10-6.sslip.io"
            ),
            "{join}"
        );
    }

    #[test]
    fn a_node_alone_needs_its_token_and_the_agreement() {
        let t = TestDir::new("node-only-no-token");
        let setup = node_only(None);
        let (res, r, _) = run_probe(&t, Role::Node, Fixed::new(404), "", runner(), |ctx| {
            setup(ctx);
            ctx.config.acme.accept_terms = Some(true);
        });
        let e = res.unwrap_err();
        assert!(e.contains("--resume --join <token>"), "{e}");
        assert!(e.contains("sulam-control node add"), "{e}");
        assert!(!r.calls.iter().any(|c| c.contains("sulam-node join")));

        let t = TestDir::new("node-only-no-terms");
        let (res, r, st) = run_probe(
            &t,
            Role::Node,
            Fixed::new(404),
            "",
            runner(),
            node_only(Some("tok")),
        );
        let e = res.unwrap_err();
        assert!(e.contains("acme.accept_terms = true"), "{e}");
        assert!(!r.calls.iter().any(|c| c.contains("sulam-node")));
        assert_eq!(st.node_terms_agreed, None);
    }

    #[test]
    fn without_the_agreement_the_node_is_not_joined() {
        let t = TestDir::new("node-terms");
        let (res, r, _) = run_in(&t, Role::All, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.state.tls.as_mut().unwrap().terms_agreed = false;
        });
        let e = res.unwrap_err();
        assert!(e.contains("acme.accept_terms = true"), "{e}");
        assert!(!r.calls.iter().any(|c| c.contains("sulam-node")));

        // `accept_terms = true` answers, and the yes is recorded.
        let t = TestDir::new("node-terms-yes");
        let (res, r, st) = run_in(&t, Role::All, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.state.tls.as_mut().unwrap().terms_agreed = false;
            ctx.config.acme.accept_terms = Some(true);
        });
        res.unwrap();
        assert!(r.calls.iter().any(|c| c.contains("--acme-agreed -")));
        assert!(st.tls.unwrap().terms_agreed);
    }

    #[test]
    fn without_the_nodes_certificate_sending_stays_off() {
        let t = TestDir::new("node-nocert");
        let (res, r, _) = run_in(&t, Role::All, 404, r#"{"ok":true}"#, runner(), |ctx| {
            std::fs::remove_dir_all(ctx.root.path(paths::NODE_SITE_TLS)).unwrap();
        });
        let e = res.unwrap_err();
        assert!(
            e.contains("the node's certificate: not up after 180 s"),
            "{e}"
        );
        assert!(e.contains("port 80/tcp is open"), "{e}");
        assert!(!r.calls.iter().any(|c| c.ends_with("send on")));
    }

    #[test]
    fn a_silent_site_leaves_sending_off() {
        let t = TestDir::new("node-nosite");
        let mut probe = Fixed::new(404);
        probe.site = false;
        let (res, r, _) = run_probe(&t, Role::All, probe, r#"{"ok":true}"#, runner(), |_| {});
        let e = res.unwrap_err();
        assert!(e.contains("the node's site on loopback"), "{e}");
        assert!(e.contains("connection refused"), "{e}");
        assert!(!r.calls.iter().any(|c| c.ends_with("send on")));
    }

    /// With `site_target` the operator's server answers the site and port
    /// 80: not checked here, and the node is told the target.
    #[test]
    fn with_a_site_target_only_the_certificate_is_checked() {
        let t = TestDir::new("node-target");
        let mut probe = Fixed::new(404);
        probe.site = false;
        let (res, r, _) = run_probe(&t, Role::All, probe, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.config.node.site_target = Some("127.0.0.1:8444".into());
        });
        res.unwrap();
        let calls = r.calls.join("\n");
        assert!(
            calls.contains(&format!(
                "join --host {NODE} --domain {NODE} --site-target 127.0.0.1:8444 "
            )),
            "{calls}"
        );
    }

    #[test]
    fn a_site_folder_is_checked_on_this_server() {
        let t = TestDir::new("node-folder");
        let (res, r, _) = run_in(&t, Role::All, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.config.node.site = Some("/srv/missing".into());
        });
        assert!(res.unwrap_err().contains("node.site"));
        assert!(!r.calls.iter().any(|c| c.contains("sulam-node")));

        let t = TestDir::new("node-folder-ok");
        std::fs::create_dir_all(t.root().path("/srv/www")).unwrap();
        std::fs::write(t.root().path("/srv/www/index.html"), "<p>hi</p>").unwrap();
        let (res, r, _) = run_in(&t, Role::All, 404, r#"{"ok":true}"#, runner(), |ctx| {
            ctx.config.node.site = Some("/srv/www".into());
        });
        res.unwrap();
        assert!(r.calls.iter().any(|c| c.contains("--site /srv/www ")));
    }

    /// `[node] site = "library"`, named.
    fn library_ctx(ctx: &mut Ctx) {
        ctx.config.node.site = Some("library".into());
        ctx.config.node.site_name = Some("Field Notes".into());
    }

    #[test]
    fn the_library_is_built_before_the_join_and_kept_on_a_rerun() {
        use crate::fsutil::mode_of;
        let t = TestDir::new("node-library");
        let w = Rc::new(RefCell::new(web()));
        let probe = Fixed {
            web: Some(w.clone()),
            ..Fixed::new(404)
        };
        let ok = r#"{"ok":true}"#;
        let (res, r, _) = run_probe(&t, Role::All, probe, ok, runner(), library_ctx);
        res.unwrap();
        let asked = w.borrow().log.len();
        assert!(asked > 0);
        let site = t.root().path(paths::LIBRARY_SITE);
        let index = std::fs::read_to_string(site.join("index.html")).unwrap();
        assert!(index.contains("Field Notes"), "{index}");
        assert_eq!(mode_of(&site.join("index.html")).unwrap(), 0o644);
        assert_eq!(mode_of(&site).unwrap(), 0o755);
        assert_eq!(mode_of(&t.root().path(paths::LIBRARY)).unwrap(), 0o755);
        let state = t.root().path(paths::LIBRARY_STATE);
        assert_eq!(mode_of(&state).unwrap(), 0o700);
        assert_eq!(mode_of(&state.join(library::MANIFEST)).unwrap(), 0o600);
        let first = library::load(&state).unwrap().unwrap();
        assert_eq!(first.site_name, "Field Notes");
        // sulam-node serves the folder; it is built before the join.
        let join = r
            .calls
            .iter()
            .find(|c| c.contains("sulam-node join"))
            .unwrap();
        assert!(
            join.contains(&format!(
                "--domain {NODE} --site /var/lib/sulam/library/site --site-name Field Notes"
            )),
            "{join}"
        );

        // A rerun asks nothing and keeps what was picked.
        joined(&t.root());
        let (res, r, _) = run_probe(&t, Role::All, Fixed::new(404), ok, runner(), library_ctx);
        res.unwrap();
        assert_eq!(library::load(&state).unwrap().unwrap(), first);
        assert_eq!(w.borrow().log.len(), asked);
        assert!(
            r.calls
                .iter()
                .any(|c| c.contains("sulam-node configure") && c.contains("library/site"))
        );
    }

    #[test]
    fn a_missing_yes_or_token_stops_the_step_before_any_download() {
        // `Fixed::new` has no web: a request would panic.
        let t = TestDir::new("node-library-no-yes");
        let (res, _, _) = run_probe(
            &t,
            Role::All,
            Fixed::new(404),
            r#"{"ok":true}"#,
            runner(),
            |ctx| {
                library_ctx(ctx);
                ctx.state.tls.as_mut().unwrap().terms_agreed = false;
            },
        );
        assert!(res.unwrap_err().contains("acme.accept_terms"));
        let t = TestDir::new("node-library-no-token");
        let setup = node_only(None);
        let (res, _, _) = run_probe(&t, Role::Node, Fixed::new(404), "", runner(), |ctx| {
            setup(ctx);
            library_ctx(ctx);
            ctx.config.acme.accept_terms = Some(true);
        });
        assert!(res.unwrap_err().contains("--join <token>"));
        assert!(!t.root().path(paths::LIBRARY_STATE).exists());
    }

    #[test]
    fn a_library_that_cannot_be_built_stops_the_step() {
        let t = TestDir::new("node-library-fails");
        let probe = Fixed {
            // Nothing is published: every source fails.
            web: Some(Rc::new(RefCell::new(FakeWeb::default()))),
            ..Fixed::new(404)
        };
        let (res, r, _) = run_probe(
            &t,
            Role::All,
            probe,
            r#"{"ok":true}"#,
            runner(),
            library_ctx,
        );
        let e = res.unwrap_err();
        assert!(e.contains("the library mirror could not be built"), "{e}");
        assert!(e.contains("2 are needed"), "{e}");
        assert!(!r.calls.iter().any(|c| c.contains("sulam-node")));
        assert!(!r.calls.iter().any(|c| c.ends_with("send on")));
    }

    #[test]
    fn h3_alt_svc() {
        assert!(is_h3_443("h3=\":443\"; ma=86400"));
        assert!(is_h3_443("h2=\":443\", h3=\":443\""));
        assert!(!is_h3_443("h3=\":8443\""));
        assert!(!is_h3_443(""));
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

    /// p100 alone (Sulam has no default plan).
    const ONE_PLAN: &str = "[[plans]]\nid = \"p100\"\ntitle = \"100 GB / 30 days\"\ngb = 100\ndays = 30\nprice = \"5\"\n";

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
                order_limit: None,
            },
            from_file: false,
            open_window_secs: Some(172_800),
            expiry: None,
            revoked: false,
            contract: None,
            key: None,
            earlier: vec![],
        };
        ctx.state.seller.plans = vec![rec("p50", 50, 1), rec("p1", 1, 2), rec("p100", 100, 3)];
        // p100 was published before step 7 set 2 days; p50's window was
        // never read.
        ctx.state.seller.plans[2].open_window_secs = Some(7 * 86_400);
        ctx.state.seller.plans[0].open_window_secs = None;
        ctx.state.seller.deposits.insert("p100".into(), 50_000);
        ctx.state.seller.plans[1].expiry = Some(4_000_000_000);
        ctx.config = crate::config::Config::parse(TWO_PLANS).unwrap();
    }

    /// End to end: the control config this step writes, with an order
    /// limit, loads in the control server with its own loader, and its shop
    /// sells the plan out once that many orders were opened.
    #[test]
    fn an_order_limit_written_here_sells_out_in_the_control_server() {
        use sulam_control::http::Req;
        let t = TestDir::new("start-order-limit");
        let (res, _, _) = run_in(
            &t,
            Role::All,
            404,
            r#"{"ok":true,"rows":[],"count":0}"#,
            runner(),
            |ctx| {
                three_published(ctx);
                ctx.state.seller.plans[2].settings.order_limit = Some(1);
            },
        );
        res.unwrap();
        let path = t.root().path(paths::CONTROL_CONFIG);
        let mut cfg = sulam_control::config::Config::load(&path).unwrap();
        let p100 = cfg.plan("p100").unwrap();
        assert_eq!((p100.order_limit, p100.limit()), (Some(1), Some(1)));
        assert_eq!(cfg.plan("p1").unwrap().limit(), None);

        // Run it here: its state in the test folder, no Eravon call made.
        let dir = t.0.join("control");
        cfg.state_dir = dir.join("state");
        cfg.pki_dir = dir.join("pki");
        cfg.admin_socket = dir.join("admin.sock");
        cfg.eravon.data = dir.join("eravon");
        cfg.eravon.passcode_file = None;
        let clock = std::sync::Arc::new(sulam_control::util::Clock::default());
        clock.set(1_800_000_000);
        let app = sulam_control::app::App::open(cfg, clock).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let shop = |app: &std::sync::Arc<sulam_control::app::App>| {
            let r = rt.block_on(sulam_control::web::handle(
                app.clone(),
                Req::new("GET", "/?lang=en", b""),
            ));
            r.body_str().to_string()
        };
        let buy = |app: &std::sync::Arc<sulam_control::app::App>| {
            rt.block_on(sulam_control::web::handle(
                app.clone(),
                Req::new("POST", "/buy", b"plan=p100"),
            ))
            .status
        };
        assert!(!shop(&app).contains("Sold out"));
        assert_eq!(buy(&app), 303);

        let order: sulam_control::store::OrderRec = serde_json::from_value(json!({
            "id": "o1", "instance": "0x00000000000000000000000000000000000000c1",
            "case_id": "", "chain_id": 11_155_111, "plan_id": "p100", "status": "opened",
            "buyer_key": null, "buyer_payout": null, "credential_id": null,
            "delivered_at": null, "created_at": 1_800_000_000, "updated_at": 1_800_000_000,
        }))
        .unwrap();
        rt.block_on(app.write(|d| {
            d.orders.insert("o1".into(), order);
        }))
        .unwrap();
        let page = shop(&app);
        assert!(page.contains("Sold out"), "{page}");
        assert_eq!(buy(&app), 409);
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
        // The recorded deposit goes with its plan; none recorded, none
        // written.
        assert_eq!(cfg["plans"][0]["deposit"], 50_000);
        assert!(cfg["plans"][1].get("deposit").is_none(), "{cfg}");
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
        // The offer's expiry, as step 9 read it; none when unread.
        assert_eq!(cfg["plans"][1]["expiry"], 4_000_000_000u64);
        assert!(cfg["plans"][0].get("expiry").is_none());
        // No order limit recorded (published before Sulam set limits): none
        // written.
        assert!(cfg["plans"][0].get("order_limit").is_none());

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
                let mut p = crate::config::Plan::example();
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
                    expiry: None,
                    revoked: false,
                    contract: None,
                    key: None,
                    earlier: vec![],
                }
            })
            .collect();
        s.seller.for_sale = Some(ids.iter().map(|i| i.to_string()).collect());
        // What step 10 wrote, from this sulam.toml.
        s.start_settings = Some(crate::install::start_settings(
            Role::All,
            &crate::config::Config::parse(toml).unwrap(),
        ));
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
        node_cert(&root);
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
                    Step::Start => start_with(ctx, &mut Fixed::new(404)),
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

    /// `state` with Eravon `version` installed by step 1.
    fn on_eravon(mut state: State, version: &str) -> State {
        state.components.insert(
            "eravon".into(),
            crate::state::Installed {
                version: version.into(),
                download_sha256: "aa".into(),
                sha256: "aa".into(),
                local: false,
            },
        );
        state
    }

    /// Step 1 moved a 0.0.3 shop to the new contract: the plans leave the
    /// sale at once, and nothing else in the file changes (settings put
    /// there by hand, the plan's offer, its orders' terms hash).
    #[test]
    fn plans_of_the_earlier_contract_go_off_sale_in_the_config_as_it_stands() {
        let t = TestDir::new("off-sale");
        let toml = format!("{TWO_PLANS}{RPC}");
        let root = t.root();
        std::fs::create_dir_all(root.path(paths::ETC_CONTROL)).unwrap();
        let written = json!({"import_apps": ["x"], "plans": [
            {"id": "p100", "link": "eravon://open?e=p100", "terms_hashes": ["0xp100"], "for_sale": true},
            {"id": "p1", "link": "eravon://open?e=p1", "terms_hashes": ["0xp1"]},
            {"id": "p9", "link": "eravon://open?e=p9", "terms_hashes": ["0xp9"], "for_sale": false},
        ]});
        let path = root.path(paths::CONTROL_CONFIG);
        std::fs::write(&path, written.to_string()).unwrap();
        let run = |state: State| {
            let mut r = runner();
            let mut ctx = Ctx::for_test(&root, state, &mut r);
            ctx.config = crate::config::Config::parse(&toml).unwrap();
            let any = take_off_sale(&mut ctx).unwrap();
            let state = ctx.state.clone();
            (any, r.calls.clone(), state)
        };
        let old = on_eravon(finished(&t, &toml, &["p100", "p1", "p9"]), "0.1.5");
        assert!(!run(old.clone()).0, "nothing moved yet");
        let (any, calls, state) = run(on_eravon(old, "0.1.7"));
        assert!(any);
        let restart = format!("systemctl try-restart {} {}", unit::ERAVON, unit::CONTROL);
        assert!(calls.contains(&restart), "{calls:?}");
        assert_eq!(state.seller.for_sale, Some(vec![]));
        let mut want = written;
        want["plans"][0]["for_sale"] = json!(false);
        want["plans"][1]["for_sale"] = json!(false);
        assert_eq!(control_config(&t), want);
        // Cut off after this: a rerun finds it done and restarts nothing.
        let (any, calls, _) = run(state);
        assert!(!any && !calls.iter().any(|c| c.contains("restart")));
    }

    /// A plan signed again keeps its orders: the control server's own
    /// loader finds it by the old terms hash and by the new one.
    #[test]
    fn a_plan_is_known_by_the_terms_of_its_earlier_offers_too() {
        let t = TestDir::new("earlier-terms");
        let (res, _, _) = run_in(
            &t,
            Role::All,
            404,
            r#"{"ok":true,"rows":[],"count":0}"#,
            runner(),
            |ctx| {
                three_published(ctx);
                ctx.state.seller.plans[2].earlier = vec![crate::state::EarlierOffer {
                    terms_hash: "0x0a".into(),
                    up: true,
                }];
            },
        );
        res.unwrap();
        let path = t.root().path(paths::CONTROL_CONFIG);
        let cfg = sulam_control::config::Config::load(&path).unwrap();
        for terms in ["0x03", "0x0a"] {
            assert_eq!(cfg.plan_by_terms(terms).unwrap().id, "p100");
        }
        assert_eq!(cfg.plan("p100").unwrap().link, "eravon://open?e=L3");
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
        let mut state = finished(&t, &format!("{ONE_PLAN}{RPC}"), &["p100"]);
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

    /// Seen on a test server: `[control] rpc_urls` added to sulam.toml of
    /// a finished install. `--resume` runs steps 10 and 11 again, the
    /// control config gets the new endpoints, and nothing is published.
    #[test]
    fn a_changed_rpc_url_in_a_finished_install_reaches_the_control_config() {
        use crate::state::Step;
        let t = TestDir::new("rerun-rpc");
        let mut state = finished(&t, &format!("{ONE_PLAN}{RPC}"), &["p100"]);
        let cfg = state.config.clone().unwrap();
        std::fs::write(
            &cfg,
            format!("{ONE_PLAN}[control]\nrpc_urls = [\"https://rpc.example/\", \"https://rpc2.example/\"]\n"),
        )
        .unwrap();
        state.config = Some(cfg);
        let (ran, calls, saved) = rerun(&t, state);
        assert_eq!(ran, [Step::Start, Step::Done]);
        assert_eq!(verbs(&calls, "seller-product-new"), 0);
        assert_eq!(verbs(&calls, "seller-product-publish"), 0);
        assert_eq!(
            control_config(&t)["rpc_urls"],
            serde_json::json!(["https://rpc.example/", "https://rpc2.example/"])
        );
        // Recorded: the next run changes nothing.
        let (ran, calls, _) = rerun(&t, saved);
        assert!(ran.is_empty() && calls.is_empty(), "{ran:?} {calls:?}");
    }

    #[test]
    fn a_finished_install_with_no_change_reruns_nothing() {
        let t = TestDir::new("rerun-none");
        // p1 was taken out earlier and is already written not for sale.
        let mut state = finished(&t, &format!("{ONE_PLAN}{RPC}"), &["p100", "p1"]);
        state.seller.for_sale = Some(vec!["p100".into()]);
        let (ran, calls, _) = rerun(&t, state);
        assert!(ran.is_empty() && calls.is_empty(), "{ran:?} {calls:?}");
    }

    #[test]
    fn a_removed_plan_reruns_9_to_11_publishes_nothing_and_is_not_for_sale() {
        use crate::state::Step;
        let t = TestDir::new("rerun-removed");
        let state = finished(&t, &format!("{ONE_PLAN}{RPC}"), &["p100", "p1"]);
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
    fn the_summary_says_how_to_run_sulam_check() {
        let mut s = state(Role::All);
        s.mark_done(crate::state::Step::Done);
        let text = summary(&s, &crate::config::Config::default()).join("\n");
        assert!(text.contains("check/ page of the Sulam wiki"), "{text}");
        assert!(
            text.contains("node apps/check/src/cli.ts --chain sepolia --link"),
            "{text}"
        );
        assert!(!text.contains("not available yet"), "{text}");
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
