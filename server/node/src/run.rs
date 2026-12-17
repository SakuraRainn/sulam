//! `sulam-node run`: the node's main loop (docs/design/protocol.md).
//!
//! Tasks:
//! - Xray and Hysteria, each kept running by [`crate::supervise`]; with the
//!   node's own site, only once it has a certificate for its domain;
//! - with the node's own site ([`crate::site`]): the HTTPS site on
//!   `127.0.0.1`, port 80, and the certificate's renewal ([`crate::acme`]);
//! - the Hysteria auth endpoint on `127.0.0.1`;
//! - the long poll of `GET /v1/state`, with backoff and jitter;
//! - every 5 s: read and reset both programs' counters, add them to
//!   `counters.json` and write it, then bring Xray's users, Hysteria's auth
//!   table and kicks in line with what may be used now;
//! - every 60 s, and at once when a credential hits its cap or expires:
//!   `POST /v1/report`; after it, renew the certificate if under 30 days
//!   are left.
//!
//! `state.json` is written as soon as an answer is applied to the node's
//! copy; Xray and Hysteria are then brought in line from that copy, and on
//! every start of Xray its config is written from it. So a crash between
//! the two loses nothing: the next start converges to `state.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sulam_core::protocol::{
    ClockStatus, Credential, Health, Secret, ServiceStatus, parse_fingerprint,
};
use tokio::sync::{Notify, watch};

use crate::acme::{self, Answer, Challenges, ObtainError};
use crate::control::{CallError, Control};
use crate::core::{self, Core, Delta};
use crate::hysteria::{self, AuthTable};
use crate::join::{self, VERSION};
use crate::keys::{self, RealityKey};
use crate::paths::{self, Root};
use crate::settings::{self, ControlSettings, NodeSettings, Site};
use crate::site::{self, CertStore, Content};
use crate::store;
use crate::supervise::{self, BeforeStart, Program};
use crate::xray;
use crate::{fsutil, info, tlsconf, util, warn};

/// Renew when the certificate has less than this left.
pub const RENEW_BEFORE_SECS: i64 = 30 * 86_400;
/// At most one Xray restart for lingering connections per this time.
const XRAY_RESTART_GAP: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct Options {
    pub root: Root,
    /// Counter reads (5 s).
    pub tick: Duration,
    /// Reports (60 s).
    pub report_every: Duration,
    pub xray_hooks: xray::TestHooks,
    pub hy_hooks: hysteria::TestHooks,
}

impl Options {
    pub fn new(root: Root) -> Options {
        Options {
            root,
            tick: Duration::from_secs(5),
            report_every: Duration::from_secs(60),
            xray_hooks: Default::default(),
            hy_hooks: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Asked to stop (SIGTERM).
    Stopped,
    /// The control server removed this node; its state is wiped.
    Removed,
}

struct Node {
    root: Root,
    settings: NodeSettings,
    control_settings: ControlSettings,
    reality: RealityKey,
    /// SHA-256 of Hysteria's certificate, sent in the endpoints.
    hy2_pin: String,
    core: Mutex<Core>,
    control: Control,
    auth: AuthTable,
    /// What Xray holds: credential id → VLESS UUID.
    xray_users: tokio::sync::Mutex<BTreeMap<String, String>>,
    /// Who Hysteria's auth lets in now.
    hy_enabled: Mutex<BTreeSet<String>>,
    xray_api: xray::Api,
    hy_api: hysteria::StatsApi,
    xray_running: Arc<AtomicBool>,
    hy_running: Arc<AtomicBool>,
    xray_api_ok: AtomicBool,
    hy_api_ok: AtomicBool,
    xray_restart: Arc<Notify>,
    last_xray_restart: Mutex<Option<Instant>>,
    reconcile_now: Notify,
    report_now: Notify,
    removed: Notify,
    save_lock: Mutex<()>,
    cert_not_after: AtomicI64,
    opts: Options,
}

pub async fn run(
    opts: Options,
    shutdown: impl std::future::Future<Output = ()>,
) -> Result<Outcome, String> {
    let root = opts.root.clone();
    let control_settings = settings::load_control(&root)?
        .ok_or("this node has not joined a control server; run `sulam-node join` first")?;
    let node_settings =
        settings::load_node(&root)?.ok_or("node.toml is missing; run `sulam-node join` again")?;
    let reality = join::load_reality_key(&root)?.ok_or("reality.key is missing")?;
    let hy2_pin = join::hy2_pin(&root)?;
    finish_pending_renewal(&root)?;
    let read = |abs: &str| {
        fsutil::read_opt(&root.path(abs))
            .map_err(|e| format!("cannot read {abs}: {e}"))?
            .ok_or(format!("{abs} is missing"))
    };
    let (ca, cert, key) = (
        read(paths::CA_CRT)?,
        read(paths::NODE_CRT)?,
        read(paths::NODE_KEY)?,
    );
    let pinned = parse_fingerprint(&control_settings.ca_fingerprint)
        .map_err(|_| "control.toml: bad ca_fingerprint")?;
    if keys::pem_fingerprints(&ca).first() != Some(&pinned) {
        return Err("ca.crt is not the CA the join token named".into());
    }
    let tls = tlsconf::mtls_config(&ca, &cert, &key)?;
    let not_after = keys::cert_info(&cert)?.not_after;
    let control = Control::new(&control_settings.addr, tls)?;

    let now = util::now_unix();
    let (state, w1) = store::load_state(&root);
    let (counters, w2) = store::load_counters(&root);
    for w in [w1, w2].into_iter().flatten() {
        warn!("{w}");
    }
    let core = Core::new(state, counters, node_settings.offline_limit_secs(), now);
    store::save_counters(&root, &core.counters)?;
    fsutil::ensure_private_dir(&root.path(paths::RUN_DIR))
        .map_err(|e| format!("cannot make {}: {e}", paths::RUN_DIR))?;
    let xray_sock = root.path(paths::XRAY_API_SOCK);
    xray::check_api_sock(&xray_sock)?;

    let node = Arc::new(Node {
        xray_api: xray::Api { sock: xray_sock },
        hy_api: hysteria::StatsApi {
            port: node_settings.hysteria_stats_port,
            secret: Secret::new(util::random_secret()),
        },
        root: root.clone(),
        settings: node_settings,
        control_settings,
        reality,
        hy2_pin,
        core: Mutex::new(core),
        control,
        auth: Default::default(),
        xray_users: Default::default(),
        hy_enabled: Default::default(),
        xray_running: Default::default(),
        hy_running: Default::default(),
        xray_api_ok: AtomicBool::new(false),
        hy_api_ok: AtomicBool::new(false),
        xray_restart: Default::default(),
        last_xray_restart: Mutex::new(None),
        reconcile_now: Notify::new(),
        report_now: Notify::new(),
        removed: Notify::new(),
        save_lock: Mutex::new(()),
        cert_not_after: AtomicI64::new(not_after),
        opts,
    });
    info!(
        "sulam-node {VERSION} starting as node {}",
        node.control_settings.node_id
    );

    // The auth table is filled before Hysteria starts.
    node.reconcile_tables(util::now_unix());
    let listener = hysteria::bind_auth(node.settings.auth_port)
        .await
        .map_err(|e| format!("cannot open the Hysteria auth endpoint: {e}"))?;

    let (stop_tx, stop_rx) = watch::channel(false);
    let mut tasks = Vec::new();
    tasks.push(tokio::spawn(hysteria::serve_auth(
        listener,
        node.auth.clone(),
    )));
    // The node's own site and its certificate. Xray and Hysteria start only
    // once there is a certificate (at once for a node without a site).
    let (ready_tx, ready_rx) = watch::channel(node.settings.site.is_none());
    if let Some(site) = node.settings.site.clone() {
        tasks.extend(start_site(&root, &site, node.settings.listen.as_deref(), ready_tx).await?);
    }
    let children = vec![tokio::spawn(run_proxies(node.clone(), ready_rx, stop_rx))];
    tasks.push(tokio::spawn(node.clone().tick_loop()));
    tasks.push(tokio::spawn(node.clone().poll_loop()));
    tasks.push(tokio::spawn(node.clone().report_loop()));

    let outcome = tokio::select! {
        _ = shutdown => Outcome::Stopped,
        _ = node.removed.notified() => Outcome::Removed,
    };
    for t in &tasks {
        t.abort();
    }
    if outcome == Outcome::Stopped {
        // Keep what was counted since the last read.
        node.read_counters().await;
    }
    node.auth.write().unwrap().clear();
    let _ = stop_tx.send(true);
    for c in children {
        let _ = c.await;
    }
    if outcome == Outcome::Removed {
        store::wipe(&root)?;
        warn!("the control server removed this node: credentials and counters deleted; stopping");
    } else {
        info!("stopped");
    }
    Ok(outcome)
}

/// Xray and Hysteria, each under its supervisor, once `ready` (the node has
/// a certificate for its own site, or needs none). Ends when `stop` is set.
async fn run_proxies(
    node: Arc<Node>,
    mut ready: watch::Receiver<bool>,
    mut stop: watch::Receiver<bool>,
) {
    let stop_rx = stop.clone();
    tokio::select! {
        r = ready.wait_for(|r| *r) => if r.is_err() { return },
        _ = stop.wait_for(|s| *s) => return,
    }
    let xray = supervise::supervise(
        node.xray_program(),
        node.clone().xray_before_start(),
        node.xray_running.clone(),
        node.xray_restart.clone(),
        stop_rx.clone(),
    );
    let hy = supervise::supervise(
        node.hysteria_program(),
        node.clone().hysteria_before_start(),
        node.hy_running.clone(),
        Arc::new(Notify::new()),
        stop_rx,
    );
    tokio::join!(xray, hy);
}

/// Starts the node's own site (docs/design/node.md, "Looking like an
/// ordinary website"): the HTTPS site on loopback and port 80, unless the
/// operator's own web server serves them (`site_target`), and the task that
/// keeps the certificate. Returns the tasks.
async fn start_site(
    root: &Root,
    site: &Site,
    listen: Option<&str>,
    ready: watch::Sender<bool>,
) -> Result<Vec<tokio::task::JoinHandle<()>>, String> {
    let certs = Arc::new(CertStore::default());
    let challenges = Challenges::default();
    let mut tasks = Vec::new();
    let answer = if site.serves_itself() {
        let content = Content::new(site.folder.as_deref(), site.display_name())?;
        let https = site::bind_https(site.port)
            .await
            .map_err(|e| format!("cannot open the site on loopback port {}: {e}", site.port))?;
        let plain = site::bind_plain(listen, site.http_port)
            .await
            .map_err(|e| format!("cannot listen on port {}: {e}", site.http_port))?;
        let tls = site::server_config(certs.clone())?;
        tasks.push(tokio::spawn(site::serve_https(
            https,
            tls,
            Arc::new(content),
        )));
        tasks.push(tokio::spawn(site::serve_plain(
            plain,
            site.domain.clone(),
            challenges.clone(),
            root.path(paths::ACME_CHALLENGE_DIR),
        )));
        Answer::InProcess(challenges)
    } else {
        Answer::Folder(root.path(paths::ACME_CHALLENGE_DIR))
    };
    tasks.push(tokio::spawn(keep_certificate(
        root.clone(),
        site.clone(),
        answer,
        certs,
        ready,
    )));
    Ok(tasks)
}

/// Keeps a certificate for the node's domain: loads the one on disk,
/// requests one when there is none or under 30 days are left, and hands
/// each new one to the local site at once. Hysteria loads new certificate
/// files by itself ([`crate::hysteria`]). Xray's Reality shows the site's
/// certificate, not one of its own.
async fn keep_certificate(
    root: Root,
    site: Site,
    answer: Answer,
    certs: Arc<CertStore>,
    ready: watch::Sender<bool>,
) {
    let mut failures: u32 = 0;
    let mut loaded: Option<i64> = None;
    let mut said_no_agreement = false;
    loop {
        let now = util::now_unix();
        let held = acme::held(&root, &site.domain, now);
        if let Some(h) = &held {
            if loaded != Some(h.not_after) {
                match certs.set_pem(&h.chain_pem, &h.key_pem) {
                    Ok(()) => loaded = Some(h.not_after),
                    Err(e) => warn!("the site certificate does not load: {e}"),
                }
            }
            ready.send_replace(true);
            if !acme::needs_renewal(h.not_after, now) {
                tokio::time::sleep(acme::next_check(h.not_after, now)).await;
                continue;
            }
        }
        match acme::obtain(&root, &site, &answer).await {
            Ok(h) => {
                failures = 0;
                match certs.set_pem(&h.chain_pem, &h.key_pem) {
                    Ok(()) => loaded = Some(h.not_after),
                    Err(e) => warn!("the new site certificate does not load: {e}"),
                }
                ready.send_replace(true);
                info!(
                    "got a certificate for the node's domain, valid for {} days",
                    (h.not_after - util::now_unix()) / 86_400
                );
            }
            Err(ObtainError::NoAgreement) => {
                if !said_no_agreement {
                    said_no_agreement = true;
                    if held.is_none() {
                        warn!(
                            "no certificate for the node's domain, so Xray and Hysteria stay \
                             stopped: {}",
                            ObtainError::NoAgreement
                        );
                    } else {
                        warn!(
                            "the certificate for the node's domain cannot be renewed: {}",
                            ObtainError::NoAgreement
                        );
                    }
                }
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
            Err(ObtainError::Failed(e)) => {
                let wait = acme::retry_after(failures);
                failures = failures.saturating_add(1);
                // The first line always reaches the journal; the second is
                // withheld if it holds a domain or an address.
                warn!(
                    "cannot get a certificate for the node's domain{}; trying again in {} minutes",
                    if held.is_none() {
                        " (Xray and Hysteria stay stopped until there is one)"
                    } else {
                        ""
                    },
                    wait.as_secs() / 60
                );
                warn!("certificate request: {e}");
                tokio::time::sleep(wait).await;
            }
        }
    }
}

/// A renewal that crashed between writing the new files and renaming them
/// is finished; one that never got its certificate is dropped.
pub fn finish_pending_renewal(root: &Root) -> Result<(), String> {
    let new_key = root.path(&format!("{}.new", paths::NODE_KEY));
    let new_crt = root.path(&format!("{}.new", paths::NODE_CRT));
    let err = |e: std::io::Error| format!("cannot finish a certificate renewal: {e}");
    match (new_key.exists(), new_crt.exists()) {
        (true, true) => {
            std::fs::rename(&new_key, root.path(paths::NODE_KEY)).map_err(err)?;
            std::fs::rename(&new_crt, root.path(paths::NODE_CRT)).map_err(err)?;
        }
        (false, true) => std::fs::rename(&new_crt, root.path(paths::NODE_CRT)).map_err(err)?,
        (true, false) => fsutil::remove(&new_key).map_err(err)?,
        (false, false) => {}
    }
    Ok(())
}

/// The paths of the geo data both proxies need to refuse traffic to China
/// (docs/design/node.md, "Traffic to China"): (`geoip.dat`, `geosite.dat`).
/// A file that is missing, empty or not a regular file is an error, and
/// the proxy is not started (its supervisor says why and tries again
/// later). Hysteria would download a file of its own if given none, and
/// sulam-node never lets it.
pub fn geo_files(root: &Root) -> Result<(String, String), String> {
    // The log filter withholds a line with a dotted name such as the
    // files' (crate::filter), so the message names the data and folder.
    let one = |abs: &str, what: &str| {
        let path = root.path(abs);
        let problem = match std::fs::metadata(&path) {
            Ok(m) if m.is_file() && m.len() > 0 => return Ok(path.display().to_string()),
            Ok(_) => "empty or not a file".to_string(),
            Err(e) => format!("not readable: {e}"),
        };
        Err(format!(
            "Xray's {what} data in {} is {problem}; the proxies need it to refuse \
             traffic to China and are not started; run `sulam install` again to put it back",
            paths::ASSET_DIR
        ))
    };
    Ok((
        one(paths::GEOIP_DAT, "geoip")?,
        one(paths::GEOSITE_DAT, "geosite")?,
    ))
}

impl Node {
    fn now(&self) -> i64 {
        util::now_unix()
    }

    /// Writes `counters.json` (and `state.json` if `state`). One writer at a
    /// time, each with a snapshot taken under the lock, so an older snapshot
    /// never overwrites a newer one.
    fn persist(&self, state: bool) {
        let _one = self.save_lock.lock().unwrap();
        let (s, c) = {
            let core = self.core.lock().unwrap();
            (state.then(|| core.state_file()), core.counters.clone())
        };
        let r = match s {
            Some(s) => store::save_state(&self.root, &s),
            None => Ok(()),
        }
        .and_then(|_| store::save_counters(&self.root, &c));
        if let Err(e) = r {
            warn!("{e}");
        }
    }

    fn xray_program(&self) -> Program {
        Program {
            name: "xray",
            bin: self.root.path(paths::XRAY_BIN),
            args: vec![
                "run".into(),
                "-c".into(),
                self.root.path(paths::XRAY_CONFIG).display().to_string(),
            ],
            // Where Xray reads geoip.dat and geosite.dat (Xray-core
            // v26.11.9 common/platform/others.go `GetAssetLocation`): the
            // folder checked by [`geo_files`].
            env: vec![(
                "XRAY_LOCATION_ASSET".into(),
                self.root.path(paths::ASSET_DIR).display().to_string(),
            )],
        }
    }

    fn hysteria_program(&self) -> Program {
        Program {
            name: "hysteria",
            bin: self.root.path(paths::HYSTERIA_BIN),
            args: hysteria::args(&self.root.path(paths::HYSTERIA_CONFIG).display().to_string()),
            env: hysteria::env(),
        }
    }

    /// Before each Xray start: its config with the users that may be used now.
    fn xray_before_start(self: Arc<Self>) -> BeforeStart {
        Box::new(move || {
            let node = self.clone();
            Box::pin(async move {
                let mut users = node.xray_users.lock().await;
                geo_files(&node.root)?;
                let enabled = node.core.lock().unwrap().evaluate(node.now()).enabled;
                let list: Vec<(String, String)> = enabled
                    .iter()
                    .map(|c| (c.id.clone(), c.vless_uuid.expose().to_owned()))
                    .collect();
                let cfg = xray::config(
                    &node.settings,
                    &node.reality,
                    &node.xray_api.sock,
                    &list,
                    &node.opts.xray_hooks,
                );
                // A socket left by an Xray that was killed would make its
                // bind fail. No Xray is running here: the supervisor starts
                // one only after the last has exited.
                fsutil::remove(&node.xray_api.sock)
                    .map_err(|e| format!("cannot remove the old Xray API socket: {e}"))?;
                fsutil::write_private(
                    &node.root.path(paths::XRAY_CONFIG),
                    cfg.to_string().as_bytes(),
                )
                .map_err(|e| format!("cannot write the Xray config: {e}"))?;
                *users = list.into_iter().collect();
                Ok(())
            })
        })
    }

    fn hysteria_before_start(self: Arc<Self>) -> BeforeStart {
        Box::new(move || {
            let node = self.clone();
            Box::pin(async move {
                // The node's own certificate when it has a site; else the
                // self-signed one made at join.
                let (crt, key) = if node.settings.site.is_some() {
                    (paths::SITE_CHAIN, paths::SITE_KEY)
                } else {
                    (paths::HY2_CRT, paths::HY2_KEY)
                };
                let (geoip, geosite) = geo_files(&node.root)?;
                let cfg = hysteria::config(
                    &node.settings,
                    &node.root.path(crt).display().to_string(),
                    &node.root.path(key).display().to_string(),
                    node.hy_api.secret.expose(),
                    hysteria::GeoFiles {
                        geoip: &geoip,
                        geosite: &geosite,
                    },
                    &node.opts.hy_hooks,
                );
                fsutil::write_private(
                    &node.root.path(paths::HYSTERIA_CONFIG),
                    cfg.to_string().as_bytes(),
                )
                .map_err(|e| format!("cannot write the Hysteria config: {e}"))
            })
        })
    }

    /// Reads and resets both programs' counters, adds them and writes
    /// `counters.json`. Returns the deltas (Xray, Hysteria).
    async fn read_counters(&self) -> (Vec<Delta>, Vec<Delta>) {
        let xd = if self.xray_running.load(Ordering::SeqCst) {
            match self.xray_api.read_and_reset().await {
                Ok(d) => {
                    self.note_api(&self.xray_api_ok, "Xray", None);
                    d
                }
                Err(e) => {
                    self.note_api(&self.xray_api_ok, "Xray", Some(e));
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        let hd = if self.hy_running.load(Ordering::SeqCst) {
            match self.hy_api.read_and_clear().await {
                Ok(d) => {
                    self.note_api(&self.hy_api_ok, "Hysteria", None);
                    d
                }
                Err(e) => {
                    self.note_api(&self.hy_api_ok, "Hysteria", Some(e));
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        if !xd.is_empty() || !hd.is_empty() {
            {
                let mut c = self.core.lock().unwrap();
                c.add(&xd);
                c.add(&hd);
            }
            self.persist(false);
        }
        (xd, hd)
    }

    /// Logs an API's state only when it changes, so a stopped program does
    /// not fill the journal.
    fn note_api(&self, flag: &AtomicBool, name: &str, err: Option<String>) {
        let ok = err.is_none();
        if flag.swap(ok, Ordering::SeqCst) != ok {
            match err {
                None => info!("{name} API answers"),
                Some(e) => warn!("{name} API does not answer: {e}"),
            }
        }
    }

    /// Evaluates every credential and updates Hysteria's auth table.
    /// Returns the usable credentials, who lost access since the last call,
    /// and whether one just hit its cap or expired.
    fn reconcile_tables(&self, now: i64) -> (Vec<Credential>, Vec<String>, bool) {
        let ev = self.core.lock().unwrap().evaluate(now);
        let table: std::collections::HashMap<String, String> = ev
            .enabled
            .iter()
            .map(|c| (c.hy2_password.expose().to_owned(), c.id.clone()))
            .collect();
        *self.auth.write().unwrap() = table;
        let mut before = self.hy_enabled.lock().unwrap();
        let prev = before.clone();
        *before = ev.enabled.iter().map(|c| c.id.clone()).collect();
        let kicks: Vec<String> = prev.difference(&before).cloned().collect();
        (ev.enabled, kicks, !ev.newly_limited.is_empty())
    }

    /// Brings Xray and Hysteria in line with what may be used now.
    async fn reconcile(&self, xd: &[Delta], hd: &[Delta]) {
        let now = self.now();
        let (enabled, mut kicks, limited) = self.reconcile_tables(now);
        if limited {
            self.persist(false);
            self.report_now.notify_one();
        }
        // Hysteria: kick who just lost access, and anyone without access
        // who still moved bytes.
        for id in core::hysteria_kicks(&BTreeSet::new(), &enabled, hd) {
            if !kicks.contains(&id) {
                kicks.push(id);
            }
        }
        if !kicks.is_empty()
            && self.hy_running.load(Ordering::SeqCst)
            && let Err(e) = self.hy_api.kick(&kicks).await
        {
            warn!("cannot kick from Hysteria: {e}");
        }
        // Xray.
        let mut users = self.xray_users.lock().await;
        let lingering = core::xray_lingering(&users, xd);
        if self.xray_running.load(Ordering::SeqCst) {
            let plan = core::xray_plan(&users, &enabled);
            for id in plan.remove {
                match self.xray_api.remove_user(&id).await {
                    Ok(()) => {
                        users.remove(&id);
                    }
                    Err(e) => warn!("cannot remove a user from Xray: {e}"),
                }
            }
            for (id, uuid) in plan.add {
                match self.xray_api.add_user(&id, &uuid).await {
                    Ok(()) => {
                        users.insert(id, uuid);
                    }
                    Err(e) => warn!("cannot add a user to Xray: {e}"),
                }
            }
        }
        drop(users);
        if lingering {
            let mut last = self.last_xray_restart.lock().unwrap();
            if last.is_none_or(|t| t.elapsed() >= XRAY_RESTART_GAP) {
                *last = Some(Instant::now());
                info!(
                    "a removed Xray user still has open connections; restarting Xray to close them"
                );
                self.xray_restart.notify_one();
            }
        }
    }

    async fn tick_loop(self: Arc<Self>) {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(self.opts.tick) => {}
                _ = self.reconcile_now.notified() => {}
            }
            let (xd, hd) = self.read_counters().await;
            self.reconcile(&xd, &hd).await;
        }
    }

    async fn poll_loop(self: Arc<Self>) {
        let mut failures: u32 = 0;
        loop {
            let since = self.core.lock().unwrap().applied_rev;
            match self.control.state(since).await {
                Ok(resp) => {
                    if failures > 0 {
                        info!("the control server answers again");
                    }
                    failures = 0;
                    let now = self.now();
                    let (res, skewed) = {
                        let mut c = self.core.lock().unwrap();
                        let res = c.apply(&resp, now);
                        (res, c.clock_skewed())
                    };
                    if skewed {
                        warn!(
                            "this server's clock is more than 5 minutes off the control server's"
                        );
                    }
                    match res {
                        Ok(out) => {
                            self.persist(true);
                            if !out.upserted.is_empty() || !out.removed.is_empty() {
                                self.reconcile_now.notify_one();
                            }
                        }
                        Err(e) => {
                            warn!("ignored an old state answer ({e:?}); asking again");
                        }
                    }
                }
                Err(CallError::NodeRemoved) => {
                    self.removed.notify_one();
                    return;
                }
                Err(e) => {
                    if failures == 0 {
                        warn!("{e}; retrying with backoff");
                    }
                    let d = util::backoff(failures);
                    failures = failures.saturating_add(1);
                    tokio::time::sleep(d).await;
                }
            }
        }
    }

    fn health(&self) -> Health {
        let status = |running: &AtomicBool, api: &AtomicBool| {
            if running.load(Ordering::SeqCst) && api.load(Ordering::SeqCst) {
                ServiceStatus::Ok
            } else {
                ServiceStatus::Down
            }
        };
        let skewed = self.core.lock().unwrap().clock_skewed();
        Health {
            xray: status(&self.xray_running, &self.xray_api_ok),
            hysteria: status(&self.hy_running, &self.hy_api_ok),
            clock: if skewed {
                ClockStatus::Skewed
            } else {
                ClockStatus::Ok
            },
            load1: load1().unwrap_or(0.0),
            mem_pct: mem_pct().unwrap_or(0),
            cert_expires_at: self.cert_not_after.load(Ordering::SeqCst),
            endpoints: self.settings.endpoints(&self.reality.public, &self.hy2_pin),
        }
    }

    async fn report_loop(self: Arc<Self>) {
        let mut failing = false;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(self.opts.report_every) => {}
                _ = self.report_now.notified() => {}
            }
            let health = self.health();
            let (report, gone) = self.core.lock().unwrap().build_report(VERSION, health);
            // The new seq is kept before the report leaves.
            self.persist(false);
            match self.control.report(&report).await {
                Ok(()) => {
                    failing = false;
                    self.core.lock().unwrap().report_accepted(&gone, self.now());
                    self.persist(true);
                    if let Err(e) = self.maybe_renew().await {
                        warn!(
                            "certificate renewal failed: {e}; trying again after the next report"
                        );
                    }
                }
                Err(CallError::NodeRemoved) => {
                    self.removed.notify_one();
                    return;
                }
                Err(e) => {
                    if !failing {
                        warn!("report not sent: {e}");
                    }
                    failing = true;
                }
            }
        }
    }

    /// Under 30 days left (on the control server's clock): a new key, a new
    /// certificate (docs/design/protocol.md#join, "Rotation").
    async fn maybe_renew(&self) -> Result<(), CallError> {
        let offset = self.core.lock().unwrap().clock_offset;
        let left = self.cert_not_after.load(Ordering::SeqCst) - (self.now() + offset);
        if left >= RENEW_BEFORE_SECS {
            return Ok(());
        }
        let local = |e: String| CallError::Net(e);
        let kp = keys::new_node_key().map_err(local)?;
        let key_pem = kp.serialize_pem();
        let csr = keys::csr_pem(&kp).map_err(local)?;
        let resp = self.control.renew(&csr).await?;
        join::check_node_cert(&resp.cert, &self.control_settings.node_id, &key_pem)
            .map_err(local)?;
        let ca = fsutil::read_opt(&self.root.path(paths::CA_CRT))
            .ok()
            .flatten()
            .ok_or_else(|| local("ca.crt is missing".into()))?;
        let tls = tlsconf::mtls_config(&ca, &resp.cert, &key_pem).map_err(local)?;
        let not_after = keys::cert_info(&resp.cert).map_err(local)?.not_after;
        let new_key = self.root.path(&format!("{}.new", paths::NODE_KEY));
        let new_crt = self.root.path(&format!("{}.new", paths::NODE_CRT));
        let io = |e: std::io::Error| local(format!("cannot store the new certificate: {e}"));
        fsutil::write_private(&new_key, key_pem.as_bytes()).map_err(io)?;
        fsutil::write_private(&new_crt, resp.cert.as_bytes()).map_err(io)?;
        finish_pending_renewal(&self.root).map_err(local)?;
        self.control.set_tls(tls);
        self.cert_not_after.store(not_after, Ordering::SeqCst);
        info!("renewed the node certificate");
        Ok(())
    }
}

/// 1-minute load average from `/proc/loadavg`.
fn load1() -> Option<f64> {
    std::fs::read_to_string("/proc/loadavg")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// Memory in use, percent, from `/proc/meminfo`.
fn mem_pct() -> Option<u8> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let field = |name: &str| -> Option<u64> {
        text.lines()
            .find(|l| l.starts_with(name))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    };
    let total = field("MemTotal:")?;
    let avail = field("MemAvailable:")?;
    if total == 0 {
        return None;
    }
    Some((100 * total.saturating_sub(avail) / total).min(100) as u8)
}

/// `sulam-node leave`: deletes the credentials, counters and generated
/// configs here, as removal does (docs/design/protocol.md#join, "Removal").
/// The service must be stopped first.
pub fn leave(root: &Root) -> Result<(), String> {
    store::wipe(root)
}
