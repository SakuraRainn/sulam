//! Configuration: one JSON file, written by the installer
//! (`/etc/sulam/control/control.json`).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::import::ImportApp;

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
/// A checkout that never got a paid order is forgotten after its plan's
/// open window plus a day ([`Plan::checkout_ttl_secs`]). A buyer who signs
/// within a day of pressing Buy can still paste the receipt until their
/// order can no longer be opened. The checkout holds only the secret's
/// SHA-256, the plan and the time.
///
/// This is the lifetime when the plan's window is not known (a config
/// written before `open_window_secs`, or a checkout for a plan no longer in
/// the config): the window the installer sets at step 7 plus a day, 3 days.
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
    /// The token the service is paid in (USDC or USDT on `chain_id`; one
    /// per install, docs/design/chains.md#one-token-per-install): its
    /// `Transfer` logs show the payers. Written by the installer from
    /// Eravon's token table. Read it with [`Config::token`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// The older name of `token`, from when Sulam took USDC only. Still
    /// read; set with `token` to another address, the config is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usdc: Option<String>,
    /// The token's symbol, shown with every amount ("USDC", "USDT"). Read
    /// it with [`Config::token_symbol`]; absent: "USDC", as a config
    /// written before it is a USDC install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_symbol: Option<String>,
    /// Seconds between two passes of the order watcher.
    #[serde(default = "default_watch_interval")]
    pub watch_interval_secs: u64,
    /// The daily payout of the split (docs/design/split.md, "Payout";
    /// `sulam-control payout`). Absent: no payout runs.
    #[serde(default)]
    pub payout: Option<PayoutConfig>,
    /// The apps the order page offers to add the subscription to: a button
    /// and a guide each (docs/design/web.md, "Adding the subscription to an
    /// app"), named `clash`, `sing-box`, `v2rayng`, `hiddify`, `v2rayn`,
    /// `shadowrocket`. Absent: those tried in the real app
    /// ([`crate::import::TRIED`]); `[]`: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_apps: Option<Vec<ImportApp>>,
    /// The shop is not open yet (docs/design/unattended.md#hand-back): the
    /// installer writes it after an unattended install, until the owner's
    /// hand-back. The home page says so and lists no plan, and no checkout
    /// can be made, through the page or the API. Orders made earlier are
    /// served as usual. Absent: open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_open: bool,
}

/// docs/design/split.md, "Payout": 50 of the service's token (USDC or
/// USDT, both with 6 decimals), in its smallest units.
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
    /// `distribute()` is sent from this much `undistributed()`, in the
    /// token's smallest units.
    #[serde(default = "default_payout_threshold")]
    pub threshold: u64,
    /// The payout's own folder, for its lock and status files: the
    /// payout runs as its own user (`sulam-payout`), which cannot write the
    /// state directory. The status file in it is readable by the group
    /// (`sulam`), for `queue`. Absent: the state directory, as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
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
    /// Price as shown, e.g. "5 USDC" or "5 USDT".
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
    /// The open window of the plan's published offer, in seconds
    /// (`openWindow`, read by the installer at step 9 with
    /// `eravon buyer-open`). Eravon fixes each order's open-by time from the
    /// offer the buyer signs, not from the seller's current setting
    /// (../eravon/crates/eravon-cli/src/shared.rs `open_by_at`). Absent: not
    /// known (a config written before this field), and
    /// [`CHECKOUT_TTL_SECS`] holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_window_secs: Option<u64>,
    /// The published offer's `expiry`, seconds since the Unix epoch, as the
    /// installer read it at step 9 (`buyer-open`). An order can open only
    /// before it (../eravon crates/eravon-cli/src/shared.rs `open_by_at`),
    /// so the shop stops offering the plan [`SALE_MARGIN_SECS`] before it.
    /// Absent: not known, and the plan is offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry: Option<i64>,
    /// How many orders of this plan may be opened in all, as the seller
    /// set it on the Eravon product (written by the installer from step 9,
    /// server/installer/src/service.rs `control_plan`; Eravon opens this
    /// many, then takes the plan off sale). Reached: the shop shows the
    /// plan sold out and makes no checkout for it. Absent or 0: no limit,
    /// as in Eravon. Read with [`Plan::limit`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_limit: Option<u64>,
    /// The largest deposit one order of this plan needs, in the token's
    /// smallest units, as the installer read it when it published the plan
    /// (server/installer/src/state.rs `Seller::deposits`). The daily check
    /// of the seller key's allowance and balance compares them with it
    /// (`deposits.rs`). Absent: not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deposit: Option<u64>,
}

/// How long before its offer's expiry a plan leaves the shop: time for a
/// buyer who checks out at the last moment to pay and for the order to be
/// screened and opened.
pub const SALE_MARGIN_SECS: i64 = 86_400;

/// How long before its offer's expiry a plan for sale is shown in `queue`.
pub const EXPIRY_WARNING_SECS: i64 = 7 * 86_400;

fn for_sale_default() -> bool {
    true
}

/// The longest open window Eravon takes: a `u32` of seconds
/// (../eravon/crates/eravon-payways/src/ways.rs `open_window`).
pub const OPEN_WINDOW_MAX_SECS: u64 = u32::MAX as u64;

impl Plan {
    /// The order limit, if any: `None` for an absent or 0 `order_limit`.
    pub fn limit(&self) -> Option<u64> {
        self.order_limit.filter(|&n| n > 0)
    }

    /// For sale and its offer not about to expire ([`SALE_MARGIN_SECS`]).
    pub fn on_sale(&self, now: i64) -> bool {
        self.for_sale && self.expiry.is_none_or(|e| now < e - SALE_MARGIN_SECS)
    }

    /// How long an unbound checkout for this plan is kept: the plan's open
    /// window plus a day, or [`CHECKOUT_TTL_SECS`] when the window is not
    /// known.
    pub fn checkout_ttl_secs(&self) -> i64 {
        match self.open_window_secs {
            // At most u32::MAX seconds: fits in i64 with the day added.
            Some(w) => (w.min(OPEN_WINDOW_MAX_SECS)).cast_signed() + 86_400,
            None => CHECKOUT_TTL_SECS,
        }
    }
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
    /// The seller-key helper's socket (`helper.rs`). Set: `serve` runs no
    /// `eravon` itself and holds no passcode; every run goes through the
    /// helper, which allows only the verbs the server needs. The helper
    /// listens here. Absent: `serve` runs `eravon` itself, as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helper_socket: Option<PathBuf>,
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

/// The longest `token_symbol`: it is shown on the buyer pages.
pub const TOKEN_SYMBOL_MAX: usize = 11;

impl Config {
    /// The address of the token the service is paid in: `token`, else the
    /// older `usdc`. `None`: payers cannot be read.
    pub fn token(&self) -> Option<&str> {
        self.token.as_deref().or(self.usdc.as_deref())
    }

    /// The token's symbol, shown with amounts: `token_symbol`, else "USDC".
    pub fn token_symbol(&self) -> &str {
        self.token_symbol.as_deref().unwrap_or("USDC")
    }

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
        let address = |a: &str| {
            a.len() == 42 && a.starts_with("0x") && a[2..].bytes().all(|b| b.is_ascii_hexdigit())
        };
        for (key, a) in [("token", &self.token), ("usdc", &self.usdc)] {
            if let Some(a) = a
                && !address(a)
            {
                return Err(format!("{key}: not an address (0x and 40 hex digits)"));
            }
        }
        if let (Some(t), Some(u)) = (&self.token, &self.usdc)
            && !t.eq_ignore_ascii_case(u)
        {
            return Err(
                "token and usdc (its older name) name different addresses; keep token only".into(),
            );
        }
        if let Some(s) = &self.token_symbol
            && !(1..=TOKEN_SYMBOL_MAX).contains(&s.len())
        {
            return Err(format!("token_symbol: 1 to {TOKEN_SYMBOL_MAX} characters"));
        }
        if let Some(s) = &self.token_symbol
            && !s.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err("token_symbol: letters and digits only".into());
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
            if p.open_window_secs
                .is_some_and(|w| w == 0 || w > OPEN_WINDOW_MAX_SECS)
            {
                return Err(format!(
                    "plan {}: open_window_secs must be 1 to {OPEN_WINDOW_MAX_SECS}",
                    p.id
                ));
            }
        }
        Ok(())
    }

    /// The plan `id`, for sale or not. Orders use this: an order for a plan
    /// no longer for sale is still served until it ends.
    pub fn plan(&self, id: &str) -> Option<&Plan> {
        self.plans.iter().find(|p| p.id == id)
    }

    /// How long an unbound checkout for plan `id` is kept
    /// ([`Plan::checkout_ttl_secs`]); [`CHECKOUT_TTL_SECS`] for a plan not
    /// in the config.
    pub fn checkout_ttl_secs(&self, id: &str) -> i64 {
        self.plan(id)
            .map_or(CHECKOUT_TTL_SECS, Plan::checkout_ttl_secs)
    }

    /// The plan `id` if it is for sale at `now`: what a new checkout may
    /// take. None while the shop is not open ([`Config::not_open`]).
    pub fn plan_for_sale(&self, id: &str, now: i64) -> Option<&Plan> {
        self.plan(id).filter(|p| p.on_sale(now) && !self.not_open)
    }

    /// The plans for sale at `now`, in config order (the order of
    /// `sulam.toml`). None while the shop is not open ([`Config::not_open`]).
    pub fn plans_for_sale(&self, now: i64) -> impl Iterator<Item = &Plan> {
        self.plans
            .iter()
            .filter(move |p| p.on_sale(now) && !self.not_open)
    }

    /// Plans marked for sale whose offer has expired or expires within
    /// [`EXPIRY_WARNING_SECS`], for `queue`: the operator publishes a new
    /// offer (`sulam plan`).
    pub fn offers_expiring(&self, now: i64) -> Vec<serde_json::Value> {
        self.plans
            .iter()
            .filter(|p| p.for_sale)
            .filter_map(|p| {
                let e = p.expiry?;
                let state = if !p.on_sale(now) {
                    "off_sale"
                } else if e - now <= EXPIRY_WARNING_SECS {
                    "expires_soon"
                } else {
                    return None;
                };
                Some(serde_json::json!({"plan": p.id, "expiry": e, "state": state}))
            })
            .collect()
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
pub(crate) mod tests {
    use super::*;

    /// A small valid config with one plan, `p1` titled "Monthly".
    pub(crate) fn sample() -> Config {
        serde_json::from_value(serde_json::json!({
            "state_dir": "/s", "pki_dir": "/p", "web_listen": "127.0.0.1:0",
            "public_url": "https://x", "admin_socket": "/a", "chain_id": 1,
            "eravon": {"bin": "/e", "data": "/d"},
            "plans": [{"id": "p1", "title": "Monthly", "bytes": 1, "days": 1, "price": "1 USDC",
                       "link": "eravon://open?e=A", "terms_hashes": [], "for_sale": true}],
        }))
        .unwrap()
    }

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
    fn a_plan_leaves_the_shop_a_day_before_its_offer_expires() {
        let mut p = plan(None);
        assert!(p.on_sale(i64::MAX / 2), "no expiry known: offered");
        p.expiry = Some(1_000_000);
        assert!(p.on_sale(1_000_000 - SALE_MARGIN_SECS - 1));
        assert!(!p.on_sale(1_000_000 - SALE_MARGIN_SECS));
        assert!(!p.on_sale(2_000_000));
        p.for_sale = false;
        assert!(!p.on_sale(0));
        let v = serde_json::to_value(plan(None)).unwrap();
        assert!(v.get("expiry").is_none());
        assert!(v.get("order_limit").is_none());
        let mut p = plan(None);
        assert_eq!(p.limit(), None);
        p.order_limit = Some(0);
        assert_eq!(p.limit(), None, "0: no limit, as in Eravon");
        p.order_limit = Some(50);
        assert_eq!(p.limit(), Some(50));
    }

    #[test]
    fn a_config_without_not_open_is_an_open_shop() {
        let base = serde_json::json!({
            "state_dir": "/s", "pki_dir": "/p", "web_listen": "127.0.0.1:0",
            "public_url": "https://x", "admin_socket": "/a", "chain_id": 1,
            "eravon": {"bin": "/e", "data": "/d"},
            "plans": [{"id": "p1", "title": "t", "bytes": 1, "days": 1, "price": "1 USDC",
                       "link": "eravon://open?e=A", "terms_hashes": [], "for_sale": true}],
        });
        let cfg: Config = serde_json::from_value(base.clone()).unwrap();
        assert!(!cfg.not_open);
        assert_eq!(cfg.plans_for_sale(0).count(), 1);
        assert!(cfg.plan_for_sale("p1", 0).is_some());
        assert!(!serde_json::to_string(&cfg).unwrap().contains("not_open"));
        let mut closed = base;
        closed["not_open"] = serde_json::json!(true);
        let cfg: Config = serde_json::from_value(closed).unwrap();
        assert_eq!(cfg.plans_for_sale(0).count(), 0);
        assert!(cfg.plan_for_sale("p1", 0).is_none());
        // Orders still find their plan.
        assert!(cfg.plan("p1").is_some());
    }

    #[test]
    fn import_apps_is_optional_and_names_known_apps() {
        let base = serde_json::json!({
            "state_dir": "/s", "pki_dir": "/p", "web_listen": "127.0.0.1:0",
            "public_url": "https://x", "admin_socket": "/a", "chain_id": 1,
            "eravon": {"bin": "/e", "data": "/d"},
        });
        let cfg: Config = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(cfg.import_apps, None);
        assert!(!serde_json::to_string(&cfg).unwrap().contains("import_apps"));
        let mut with = base.clone();
        with["import_apps"] = serde_json::json!(["clash", "sing-box"]);
        let cfg: Config = serde_json::from_value(with).unwrap();
        assert_eq!(
            cfg.import_apps,
            Some(vec![ImportApp::Clash, ImportApp::SingBox])
        );
        let mut bad = base;
        bad["import_apps"] = serde_json::json!(["clash", "nekobox"]);
        assert!(serde_json::from_value::<Config>(bad).is_err());
    }

    #[test]
    fn the_token_and_its_older_name_usdc() {
        const USDC: &str = "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238";
        const USDT: &str = "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0";
        let base = serde_json::json!({
            "state_dir": "/s", "pki_dir": "/p", "web_listen": "127.0.0.1:0",
            "public_url": "https://x", "admin_socket": "/a", "chain_id": 11155111,
            "eravon": {"bin": "/e", "data": "/d"},
        });
        let with = |extra: serde_json::Value| {
            let mut v = base.clone();
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            let cfg: Config = serde_json::from_value(v).unwrap();
            cfg.check().map(|()| cfg)
        };
        // Neither: no payer reads; amounts in USDC.
        let cfg = with(serde_json::json!({})).unwrap();
        assert_eq!((cfg.token(), cfg.token_symbol()), (None, "USDC"));
        // A config written before `token`: `usdc` is the token.
        let cfg = with(serde_json::json!({"usdc": USDC})).unwrap();
        assert_eq!((cfg.token(), cfg.token_symbol()), (Some(USDC), "USDC"));
        // The installer now writes `token` and `token_symbol`.
        let cfg = with(serde_json::json!({"token": USDT, "token_symbol": "USDT"})).unwrap();
        assert_eq!((cfg.token(), cfg.token_symbol()), (Some(USDT), "USDT"));
        let text = serde_json::to_string(&cfg).unwrap();
        assert!(!text.contains("usdc"), "{text}");
        // Both, the same address in any case: fine.
        let cfg =
            with(serde_json::json!({"token": USDC, "usdc": USDC.to_ascii_lowercase()})).unwrap();
        assert_eq!(cfg.token(), Some(USDC));
        // Both, different addresses: refused.
        let e = with(serde_json::json!({"token": USDT, "usdc": USDC})).unwrap_err();
        assert!(e.contains("different addresses"), "{e}");
        for (extra, key) in [
            (serde_json::json!({"token": "0x12"}), "token:"),
            (serde_json::json!({"usdc": "USDC"}), "usdc:"),
            (serde_json::json!({"token_symbol": ""}), "token_symbol:"),
            (
                serde_json::json!({"token_symbol": "<b>USDT"}),
                "token_symbol:",
            ),
            (
                serde_json::json!({"token_symbol": "A".repeat(TOKEN_SYMBOL_MAX + 1)}),
                "token_symbol:",
            ),
        ] {
            let e = with(extra).unwrap_err();
            assert!(e.starts_with(key), "{e}");
        }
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

    fn plan(window: Option<u64>) -> Plan {
        Plan {
            id: "p1".into(),
            title: "t".into(),
            bytes: 1,
            days: 30,
            price: "5 USDC".into(),
            link: "eravon://open?e=A".into(),
            terms_hashes: vec![],
            for_sale: true,
            open_window_secs: window,
            expiry: None,
            order_limit: None,
            deposit: None,
        }
    }

    #[test]
    fn a_plan_without_its_open_window_keeps_checkouts_3_days() {
        // A control.json written before the installer recorded windows.
        let p: Plan = serde_json::from_str(
            r#"{"id":"p100","title":"100 GB / 30 days","bytes":1,"days":30,
                "price":"5 USDC","link":"eravon://open?e=A","terms_hashes":["0xaa"]}"#,
        )
        .unwrap();
        assert_eq!(p.open_window_secs, None);
        assert_eq!(p.checkout_ttl_secs(), CHECKOUT_TTL_SECS);
        assert_eq!(CHECKOUT_TTL_SECS, 3 * 86_400);
        assert!(!serde_json::to_string(&p).unwrap().contains("open_window"));
    }

    #[test]
    fn each_plan_keeps_checkouts_for_its_own_open_window_plus_a_day() {
        let p: Plan = serde_json::from_str(
            r#"{"id":"p100","title":"t","bytes":1,"days":30,"price":"5 USDC",
                "link":"eravon://open?e=A","terms_hashes":[],"open_window_secs":604800}"#,
        )
        .unwrap();
        assert_eq!(p.open_window_secs, Some(7 * 86_400));
        assert_eq!(p.checkout_ttl_secs(), 8 * 86_400);
        assert_eq!(plan(Some(172_800)).checkout_ttl_secs(), 3 * 86_400);
        assert_eq!(plan(Some(3_600)).checkout_ttl_secs(), 86_400 + 3_600);
        assert_eq!(
            plan(Some(OPEN_WINDOW_MAX_SECS)).checkout_ttl_secs(),
            i64::from(u32::MAX) + 86_400
        );
    }

    #[test]
    fn an_open_window_out_of_eravons_range_is_refused() {
        let mut cfg: Config = serde_json::from_value(serde_json::json!({
            "state_dir": "/s", "pki_dir": "/p", "web_listen": "127.0.0.1:0",
            "public_url": "https://x", "admin_socket": "/a", "chain_id": 1,
            "eravon": {"bin": "/e", "data": "/d"},
        }))
        .unwrap();
        for (w, ok) in [
            (None, true),
            (Some(1), true),
            (Some(OPEN_WINDOW_MAX_SECS), true),
            (Some(0), false),
            (Some(OPEN_WINDOW_MAX_SECS + 1), false),
        ] {
            cfg.plans = vec![plan(w)];
            assert_eq!(cfg.check().is_ok(), ok, "{w:?}");
        }
        // A plan not in the config: the fallback.
        cfg.plans = vec![plan(Some(86_400))];
        assert_eq!(cfg.checkout_ttl_secs("p1"), 2 * 86_400);
        assert_eq!(cfg.checkout_ttl_secs("gone"), CHECKOUT_TTL_SECS);
    }
}
