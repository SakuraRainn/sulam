//! Configuration: one JSON file, written by the installer
//! (`/etc/sulam/control/control.json`).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// G5: the refund window, 3 days from delivery. Not configurable.
pub const REFUND_WINDOW_SECS: i64 = 3 * 86_400;
/// G5: during the refund window the cap is 10% of the plan. Not configurable.
pub const TRIAL_CAP_PERCENT: u64 = 10;
/// Bytes in a plan's GB: 1024³, as the installer counts them (docs/design/installer.md#setup-flow step 9).
pub const BYTES_PER_GB: u64 = 1024 * 1024 * 1024;
/// docs/design/protocol.md#messages: a node reports every 60 s.
pub const REPORT_INTERVAL_SECS: i64 = 60;
/// docs/design/protocol.md#failure-behaviour: after 3 missed reports a node
/// is dropped from subscriptions.
pub const MISSED_REPORTS: i64 = 3;
/// docs/design/protocol.md#join: a join token lasts 1 hour.
pub const TOKEN_TTL_SECS: i64 = 3_600;
/// docs/design/protocol.md#join: a node certificate is valid for 90 days.
pub const NODE_CERT_DAYS: i64 = 90;
/// docs/design/protocol.md#messages: a long poll answers after 30 s without change.
pub const LONG_POLL_SECS: u64 = 30;
/// A checkout that never got a paid order is forgotten after Eravon's open
/// window (set by the installer, step 7) plus a day: 3 days. A buyer who
/// signs within a day of pressing Buy can still paste the receipt until
/// their order can no longer be opened. The checkout holds only the
/// secret's SHA-256, the plan and the time.
pub const CHECKOUT_TTL_SECS: i64 = {
    let window = sulam_core::ERAVON_OPEN_WINDOW_SECS;
    // Checked when building: the window fits in i64 with the day added.
    assert!(window <= i64::MAX.unsigned_abs() - 86_400);
    window.cast_signed() + 86_400
};
/// Tombstones of removed credentials are kept this long; a node asking from
/// an older revision gets a full state.
pub const TOMBSTONE_TTL_SECS: i64 = 30 * 86_400;
/// docs/design/control.md#sanctions-list: a list fetched more than 7 days
/// ago makes every paid order wait for the operator. The age is the fetch
/// time, not OFAC's publish date: OFAC can go weeks without publishing.
pub const SANCTIONS_MAX_AGE_SECS: i64 = 7 * 86_400;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// The service's name, shown in the header of the buyer pages
    /// (docs/design/web.md). From `[server] name` in sulam.toml. Absent:
    /// the pages show the host of `public_url`.
    #[serde(default)]
    pub name: Option<String>,
    /// `/var/lib/sulam/control`: the store and delivered links.
    pub state_dir: PathBuf,
    /// `/etc/sulam/control`: management CA and listener certificate.
    pub pki_dir: PathBuf,
    /// Where the management listener binds. `127.0.0.1:9443` for `--role all`.
    #[serde(default = "default_mgmt_listen")]
    pub mgmt_listen: String,
    /// The management address written into join tokens (`a`), `<host>:<port>`.
    #[serde(default = "default_mgmt_listen")]
    pub mgmt_addr: String,
    /// Where the web listener (dashboard API, return page, subscriptions) binds.
    pub web_listen: String,
    /// TLS for the web listener (the Let's Encrypt certificate). Absent:
    /// plain HTTP, only for loopback or behind a TLS proxy.
    #[serde(default)]
    pub web_tls: Option<WebTls>,
    /// The public `https://` base of the web listener, without a trailing `/`.
    pub public_url: String,
    /// Unix socket for `sulam-control node …` and the console's commands.
    pub admin_socket: PathBuf,
    /// The chain orders are on (11155111 for Sepolia).
    pub chain_id: u64,
    #[serde(default)]
    pub plans: Vec<Plan>,
    pub eravon: EravonConfig,
    /// The local sanctions list: one `0x…` address a line, `#` starts a
    /// comment, written by `sulam-control sanctions-fetch`
    /// (docs/design/control.md#sanctions-list). Absent, unreadable or older
    /// than [`SANCTIONS_MAX_AGE_SECS`]: every paid order waits for the operator.
    #[serde(default)]
    pub sanctions_list: Option<PathBuf>,
    /// JSON-RPC endpoints of the order's chain, tried in order, for reading
    /// who paid an order (the token's `Transfer` logs). They may carry an
    /// access key: only their host is ever logged. None: every paid order
    /// waits for the operator (`payer_unread`).
    #[serde(default)]
    pub rpc_urls: Vec<String>,
    /// The USDC token on `chain_id`, whose `Transfer` logs show the payers.
    /// Written by the installer from Eravon's token table.
    #[serde(default)]
    pub usdc: Option<String>,
    /// Seconds between two passes of the order watcher.
    #[serde(default = "default_watch_interval")]
    pub watch_interval_secs: u64,
    /// The daily payout of the split (docs/design/split.md, "Payout";
    /// `sulam-control payout`). Absent: no payout runs.
    #[serde(default)]
    pub payout: Option<PayoutConfig>,
}

/// docs/design/split.md, "Payout": 50 USDC, in its smallest units.
pub const PAYOUT_THRESHOLD: u64 = 50_000_000;

/// The daily payout's settings, written by the installer (step 10).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PayoutConfig {
    /// The split contract (the seller's Eravon payout address).
    pub split: String,
    /// The payout key's address; the key read must match it.
    pub key_address: String,
    /// The key file (`0x` and 64 hex digits), readable by its owner only.
    /// Used only without systemd's credential (`payout.key` in
    /// `$CREDENTIALS_DIRECTORY`): tests and manual runs.
    #[serde(default)]
    pub key_file: Option<PathBuf>,
    /// `distribute()` is sent from this much `undistributed()`, in USDC's
    /// smallest units.
    #[serde(default = "default_payout_threshold")]
    pub threshold: u64,
}

fn default_payout_threshold() -> u64 {
    PAYOUT_THRESHOLD
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebTls {
    pub cert: PathBuf,
    pub key: PathBuf,
}

/// A plan, published as an Eravon product (docs/design/installer.md#setup-flow, step 9).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Plan {
    pub id: String,
    pub title: String,
    /// Traffic of the whole plan, in bytes.
    pub bytes: u64,
    /// Length of the subscription, in days.
    pub days: u32,
    /// Price as shown, e.g. "5 USDC".
    pub price: String,
    /// The Eravon payment link, `eravon://open?e=…`.
    pub link: String,
    /// Terms hashes of the published versions of this product
    /// (`termsHash` of `seller-product-publish`); a receipt names one.
    pub terms_hashes: Vec<String>,
    /// Listed on the shop page and open to new checkouts. A plan taken out
    /// of `sulam.toml` stays here with `false`: orders for it keep working
    /// until they end (docs/design/control.md#plans). Absent: `true`, so a
    /// config written before this field still loads.
    #[serde(default = "for_sale_default")]
    pub for_sale: bool,
}

fn for_sale_default() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EravonConfig {
    /// The `eravon` executable. Tests point it at `tests/fake-eravon`.
    pub bin: PathBuf,
    /// The seller seat's data root (`--data`).
    pub data: PathBuf,
    /// File holding the vault passcode, readable by its owner only
    /// (`--passcode-file`, CLI-SCHEMA.md §1 rule 8).
    #[serde(default)]
    pub passcode_file: Option<PathBuf>,
    /// Whether verbs that make transactions send them (`--send true`).
    /// Off by default: AGENTS.md asks for a yes before any transaction.
    #[serde(default)]
    pub send: bool,
    /// Seconds one `eravon` run may take.
    #[serde(default = "default_eravon_timeout")]
    pub timeout_secs: u64,
}

fn default_mgmt_listen() -> String {
    "127.0.0.1:9443".to_string()
}

fn default_watch_interval() -> u64 {
    30
}

fn default_eravon_timeout() -> u64 {
    180
}

/// Seconds the server waits, on stop, beyond one `eravon` run's own
/// timeout, for the step running to record its result.
pub const STOP_MARGIN_SECS: u64 = 15;

impl Config {
    /// How long `serve` waits on SIGTERM for the running order step
    /// (docs/design/control.md): one `eravon` run at most, since no new run
    /// starts once stopping, and [`STOP_MARGIN_SECS`] to record its result.
    /// The unit's `TimeoutStopSec` is longer (docs/design/installer.md).
    pub fn stop_wait(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.eravon.timeout_secs.saturating_add(STOP_MARGIN_SECS))
    }

    pub fn load(path: &std::path::Path) -> Result<Config, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let cfg: Config = serde_json::from_slice(&bytes)
            .map_err(|e| format!("{} is not a valid config: {e}", path.display()))?;
        cfg.check()?;
        Ok(cfg)
    }

    pub fn check(&self) -> Result<(), String> {
        if !self.public_url.starts_with("https://") && !self.public_url.starts_with("http://") {
            return Err("public_url must start with https://".into());
        }
        if let Some(n) = &self.name {
            check_name(n)?;
        }
        for u in &self.rpc_urls {
            if !(u.starts_with("https://") || u.starts_with("http://")) {
                // The URL may carry an access key: it is not repeated.
                return Err("rpc_urls: an entry is not an http:// or https:// URL".into());
            }
        }
        if let Some(a) = &self.usdc
            && !(a.len() == 42
                && a.starts_with("0x")
                && a[2..].bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("usdc: not an address (0x and 40 hex digits)".into());
        }
        if let Some(p) = &self.payout {
            let addr = |a: &str| sulam_core::eth::parse_address(a).is_some();
            if !addr(&p.split) {
                return Err("payout.split: not an address (0x and 40 hex digits)".into());
            }
            if !addr(&p.key_address) {
                return Err("payout.key_address: not an address (0x and 40 hex digits)".into());
            }
            if p.threshold == 0 {
                return Err("payout.threshold: must be above 0".into());
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        for p in &self.plans {
            if !ids.insert(&p.id) {
                return Err(format!("plan id {} is used twice", p.id));
            }
            if !p.link.starts_with("eravon://open?e=") {
                return Err(format!(
                    "plan {}: link must start with eravon://open?e=",
                    p.id
                ));
            }
            if p.bytes == 0 || p.days == 0 {
                return Err(format!("plan {}: bytes and days must be above 0", p.id));
            }
        }
        Ok(())
    }

    /// The plan `id`, for sale or not. Orders use this: an order for a plan
    /// no longer for sale is still served until it ends.
    pub fn plan(&self, id: &str) -> Option<&Plan> {
        self.plans.iter().find(|p| p.id == id)
    }

    /// The plan `id` if it is for sale: what a new checkout may take.
    pub fn plan_for_sale(&self, id: &str) -> Option<&Plan> {
        self.plan(id).filter(|p| p.for_sale)
    }

    /// The plans for sale, in config order (the order of `sulam.toml`).
    pub fn plans_for_sale(&self) -> impl Iterator<Item = &Plan> {
        self.plans.iter().filter(|p| p.for_sale)
    }

    /// The plan whose published versions include `terms_hash`, for sale or
    /// not.
    pub fn plan_by_terms(&self, terms_hash: &str) -> Option<&Plan> {
        self.plans.iter().find(|p| {
            p.terms_hashes
                .iter()
                .any(|h| h.eq_ignore_ascii_case(terms_hash))
        })
    }

    pub fn public_base(&self) -> &str {
        self.public_url.trim_end_matches('/')
    }
}

/// The most characters of a service name.
pub const NAME_MAX: usize = 60;

/// A service name: one line of 1 to [`NAME_MAX`] characters, no control
/// characters, not only spaces.
pub fn check_name(n: &str) -> Result<(), String> {
    if n.trim().is_empty() || n.chars().count() > NAME_MAX || n.chars().any(char::is_control) {
        return Err(format!(
            "name: one line of 1 to {NAME_MAX} characters, no control characters"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_is_optional_and_checked() {
        assert!(check_name("Night Owl VPN").is_ok());
        assert!(check_name("夜行机场").is_ok());
        assert!(check_name("  ").is_err());
        assert!(check_name("a\nb").is_err());
        assert!(check_name(&"x".repeat(NAME_MAX + 1)).is_err());
        assert!(check_name(&"夜".repeat(NAME_MAX)).is_ok());
    }

    #[test]
    fn a_plan_without_for_sale_is_for_sale() {
        // A control.json written before plans could be retired.
        let p: Plan = serde_json::from_str(
            r#"{"id":"p100","title":"100 GB / 30 days","bytes":1,"days":30,
                "price":"5 USDC","link":"eravon://open?e=A","terms_hashes":["0xaa"]}"#,
        )
        .unwrap();
        assert!(p.for_sale);
        let p: Plan = serde_json::from_str(
            r#"{"id":"p1","title":"t","bytes":1,"days":30,"price":"5 USDC",
                "link":"eravon://open?e=A","terms_hashes":[],"for_sale":false}"#,
        )
        .unwrap();
        assert!(!p.for_sale);
    }
}
