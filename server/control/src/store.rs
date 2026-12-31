//! The control server's state: one JSON file, rewritten atomically after
//! every change (`util::write_private`: temporary file, fsync, rename).
//!
//! Why a JSON file and not SQLite: one process writes it, the data is small
//! (credentials, nodes, orders of one service), it needs no new C
//! dependency, and an operator or auditor can read the whole of what is kept
//! in one file (docs/proposal/operator-duties.md#data-retention).
//!
//! What is kept, and only this:
//! - per credential: `id`, the two secrets, plan size, cap, expiry, the
//!   subscription URL secret, the total use, and per node the last `epoch`,
//!   `up`, `down` and that node's share of the use
//!   (docs/design/protocol.md#what-crosses-and-what-is-stored-g6);
//! - per node: `node_id`, label, certificate fingerprint and expiry, the last
//!   report's `epoch` and `seq`, last health, last report time, the time
//!   of the last report whose traffic was counted, the operator's trial
//!   mark and region text, and the node's own host when it reported a new
//!   one (refused, kept for the console);
//! - per join token: the SHA-256 of its secret, label, expiry, and the
//!   trial mark and region its node gets;
//! - per order: Eravon's order ID, the order's contract address and case id,
//!   transaction hashes (all public on chain), the plan, status, and, until
//!   the subscription expires, the buyer's wallet address (the
//!   wallet ↔ subscription link of docs/design/control.md).
//!
//! Never kept: an IP address, a connection, a destination, a time per
//! connection, a request log.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sulam_core::protocol::{
    Credential, EndpointError, Endpoints, Health, MAX_NODE_BYTES_PER_SEC, NodeCursor, Report,
    Secret, StateResponse, StoredTotal,
};

use crate::config::{
    MISSED_REPORTS, REPORT_INTERVAL_SECS, TOKEN_TTL_SECS, TOMBSTONE_TTL_SECS, TRIAL_CAP_PERCENT,
};
use crate::util;

pub const STORE_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Data {
    pub version: u32,
    /// Rises with every change to any credential (docs/design/protocol.md#messages).
    pub rev: u64,
    /// Changes below this revision may have been forgotten (pruned
    /// tombstones): a node asking from below it gets a full state.
    pub min_rev: u64,
    pub credentials: BTreeMap<String, CredentialRec>,
    /// Removed credential id → (revision of the removal, time of the removal).
    pub tombstones: BTreeMap<String, (u64, i64)>,
    pub nodes: BTreeMap<String, NodeRec>,
    pub tokens: Vec<TokenRec>,
    pub orders: BTreeMap<String, OrderRec>,
    /// SHA-256 (hex) of a checkout secret → checkout.
    pub checkouts: BTreeMap<String, CheckoutRec>,
    /// The operator's sending switch (`sulam-control send on|off`). Set,
    /// it wins over `eravon.send` in the config; unset, the config holds.
    #[serde(default)]
    pub send: Option<bool>,
    /// Quarter (`2027-Q1`) → its totals for the transparency report
    /// (`report.rs`). Totals only.
    #[serde(default)]
    pub reports: BTreeMap<String, crate::report::Counts>,
    /// When this server began to count suspensions (Unix seconds).
    #[serde(default)]
    pub counting_since: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CredentialRec {
    pub id: String,
    pub vless_uuid: Secret,
    pub hy2_password: Secret,
    pub plan_bytes: u64,
    pub cap_bytes: u64,
    pub expires_at: i64,
    /// Secret part of the subscription URL, `/sub/<sub_token>`.
    pub sub_token: Secret,
    /// Revision of the last change.
    pub rev: u64,
    /// Total use on all nodes (up + down), bytes.
    pub used: u64,
    pub up: u64,
    pub down: u64,
    /// Per node: last accepted totals and that node's share of `used`.
    #[serde(default)]
    pub per_node: BTreeMap<String, NodeTotal>,
    /// Suspended by the operator (abuse); not sent to nodes while set.
    #[serde(default)]
    pub suspended: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NodeTotal {
    pub epoch: String,
    pub up: u64,
    pub down: u64,
    /// Sum of what this node added to the credential's use.
    pub added: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NodeRec {
    pub node_id: String,
    pub name: String,
    /// SHA-256 (hex) of the current certificate (DER).
    pub cert_fingerprint: String,
    pub cert_expires_at: i64,
    pub joined_at: i64,
    pub removed: bool,
    pub version: String,
    pub endpoints: Endpoints,
    #[serde(default)]
    pub health: Option<Health>,
    #[serde(default)]
    pub last_report_at: Option<i64>,
    #[serde(default)]
    pub cursor_epoch: Option<String>,
    #[serde(default)]
    pub cursor_seq: u64,
    #[serde(default)]
    pub applied_rev: u64,
    /// Totals refused because they went down under the same epoch; shown in the console.
    #[serde(default)]
    pub refused_totals: u64,
    /// A trial node: the only kind a subscription lists while its order can
    /// still be refunded (docs/design/control.md#trial-nodes). Set by the
    /// operator; the node itself is not told.
    #[serde(default)]
    pub trial: bool,
    /// Where the node is, in the operator's words, for the shop page
    /// ([`clean_region`]). Never sent to the node.
    #[serde(default)]
    pub region: Option<String>,
    /// When the last report whose traffic was counted came. The next one
    /// may add at most a full line's worth of traffic since then
    /// ([`sulam_core::protocol::within_line_rate`]). Unset in a record
    /// from before it: the last report time, else the join, stand in.
    #[serde(default)]
    pub accounted_at: Option<i64>,
    /// Reports whose traffic was not counted because it was more than the
    /// node's line could carry; shown in the console.
    #[serde(default)]
    pub over_rate_reports: u64,
    /// The host is fixed at join. A report naming another host is taken
    /// with the old endpoints, and the new host is kept here for the
    /// console: changing it needs the operator (remove the node, add it
    /// again). Only the node's own host, never a buyer's.
    #[serde(default)]
    pub refused_host: Option<String>,
    /// Mainnet: the node's host resolved to one of the shop's addresses at
    /// its last report. Such a node is left out of subscriptions
    /// (docs/design/node.md, "Shop and nodes on separate IPs").
    #[serde(default)]
    pub shares_shop_address: bool,
}

/// What became of a report ([`Data::apply_report`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportOutcome {
    /// Its traffic was counted.
    Counted,
    /// A repeat, or from an unknown node: nothing changed.
    Ignored,
    /// It would add more than the node's line could carry since its last
    /// counted report. Its health was taken, its traffic was not; the
    /// totals are counted later, once the time allows them.
    OverRate,
    /// Its endpoints are malformed: nothing was taken.
    BadEndpoints(EndpointError),
}

/// A node whose counted traffic is more than this many times the median
/// of the other nodes' is flagged in the console.
pub const TRAFFIC_OUTLIER_FACTOR: u64 = 10;
/// ... and at least this much (10 GiB), so small numbers do not warn.
pub const TRAFFIC_OUTLIER_MIN_BYTES: u64 = 10 << 30;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenRec {
    /// SHA-256 (hex) of the token secret `s`; the secret itself is never stored.
    pub secret_sha256: String,
    pub name: String,
    pub expires_at: i64,
    pub used: bool,
    /// Set when the token was used: the node it made, the SHA-256 of the CSR
    /// signed and the certificate, so a repeat after a crash gets the same answer.
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub csr_sha256: Option<String>,
    #[serde(default)]
    pub cert_pem: Option<String>,
    #[serde(default)]
    pub revoked: bool,
    /// The marks `node add --trial --region` gave; the node made with this
    /// token gets them (docs/design/control.md#trial-nodes).
    #[serde(default)]
    pub trial: bool,
    #[serde(default)]
    pub region: Option<String>,
}

impl TokenRec {
    /// A short handle for `sulam node tokens` and `revoke-token`: the first
    /// 12 hex digits of the secret's hash. It does not reveal the secret.
    pub fn handle(&self) -> &str {
        &self.secret_sha256[..12]
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    /// Receipt bound; the money has not fully reached the order yet.
    AwaitingPayment,
    /// Paid; screening flagged it; it waits for the operator.
    Flagged,
    /// The operator refused it; it is never opened. Still read (never
    /// sent) until the chain shows it ended; then `Ended`.
    Rejected,
    /// Paid and screened; to be opened.
    Cleared,
    /// Case opened, credential created at 10% cap; delivery waits for the judge to accept.
    Opened,
    /// The delivery window ended with nothing delivered (T1): credential
    /// revoked; `seller-advance` refunds the buyer. Also an order whose
    /// judge never accepted the case (note `judge_not_accepted`):
    /// `seller-refund` refunds the buyer.
    DeliveryLapsed,
    /// Link delivered (`claimDelivery`); in the 3-day refund window.
    Delivered,
    /// Released on chain or the buyer's confirmation landed: cap lifted to
    /// the full plan. After a dispute (`dispute_tx` set) the cap is the
    /// seller's paid share of the plan, which can be less than the full
    /// plan. Either way the refund window is over.
    Unlocked,
    /// The buyer asked for a refund; `seller-refund` to be sent.
    RefundRequested,
    /// The case refunded the buyer (credential revoked), but the money has
    /// not been seen leaving the order contract: the push to the buyer's
    /// refund address failed (note `refund_owed`) or could not be read
    /// (`refund_unread`). Read again until nothing is owed; then `Refunded`.
    RefundOwed,
    /// The refund is on chain and the money left the order contract.
    Refunded,
    /// The subscription expired.
    Expired,
    /// Ended on chain in another way (cancelled, expired, revoked…); see `note`.
    Ended,
}

impl OrderStatus {
    pub fn word(self) -> &'static str {
        match self {
            OrderStatus::AwaitingPayment => "awaiting_payment",
            OrderStatus::Flagged => "flagged",
            OrderStatus::Rejected => "rejected",
            OrderStatus::Cleared => "cleared",
            OrderStatus::Opened => "opened",
            OrderStatus::DeliveryLapsed => "delivery_lapsed",
            OrderStatus::Delivered => "delivered",
            OrderStatus::Unlocked => "unlocked",
            OrderStatus::RefundRequested => "refund_requested",
            OrderStatus::RefundOwed => "refund_owed",
            OrderStatus::Refunded => "refunded",
            OrderStatus::Expired => "expired",
            OrderStatus::Ended => "ended",
        }
    }

    /// No further work for the watcher.
    pub fn terminal(self) -> bool {
        matches!(
            self,
            OrderStatus::Refunded | OrderStatus::Expired | OrderStatus::Ended
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrderRec {
    /// Eravon's local order id (`id` of `seller-receipt-paste`).
    pub id: String,
    /// The order contract (budget address before opening); public on chain.
    pub instance: String,
    pub case_id: String,
    pub chain_id: u64,
    /// `None` when the plan is not known yet (an order found on chain
    /// without a receipt); the operator assigns it in the queue.
    pub plan_id: Option<String>,
    pub status: OrderStatus,
    /// The buyer's order key, for screening and the wallet ↔ subscription
    /// link. Deleted when the subscription expires or the order ends.
    pub buyer_key: Option<String>,
    /// The buyer's refund address, for screening only; deleted once screened.
    pub buyer_payout: Option<String>,
    /// Why screening flagged the order.
    #[serde(default)]
    pub flag: Option<String>,
    pub credential_id: Option<String>,
    pub delivered_at: Option<i64>,
    #[serde(default)]
    pub open_tx: Option<String>,
    #[serde(default)]
    pub claim_tx: Option<String>,
    #[serde(default)]
    pub refund_tx: Option<String>,
    /// When this server last sent the refund (or, once refunded, last read
    /// what the contract owes the buyer): retries are spaced from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refund_at: Option<i64>,
    #[serde(default)]
    pub confirm_tx: Option<String>,
    /// The transaction that closed a dispute (`Ruled`, else `Closed`). Set
    /// once the ruling or settlement was applied to the credential
    /// (docs/design/control.md#disputes).
    #[serde(default)]
    pub dispute_tx: Option<String>,
    /// SHA-256 of the checkout secret this order came back to, if any.
    #[serde(default)]
    pub checkout: Option<String>,
    /// Eravon's last state word for the order.
    #[serde(default)]
    pub eravon_state: String,
    /// What the order waits for, or the last thing that went wrong, for the
    /// console. Stored as one string. Never holds a secret.
    #[serde(default)]
    pub note: crate::note::Note,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckoutRec {
    pub plan_id: String,
    pub created_at: i64,
    pub order_id: Option<String>,
}

// ---------------------------------------------------------------------------
// Persistence
// ---------------------------------------------------------------------------

pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(state_dir: &Path) -> Store {
        Store {
            path: state_dir.join("state.json"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<Data, String> {
        match std::fs::read(&self.path) {
            Ok(b) => {
                let d: Data = serde_json::from_slice(&b)
                    .map_err(|e| format!("{} does not read: {e}", self.path.display()))?;
                if d.version != STORE_VERSION {
                    return Err(format!(
                        "{} has store version {}, this build reads {STORE_VERSION}",
                        self.path.display(),
                        d.version
                    ));
                }
                Ok(d)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Data {
                version: STORE_VERSION,
                ..Data::default()
            }),
            Err(e) => Err(format!("cannot read {}: {e}", self.path.display())),
        }
    }

    pub fn save(&self, d: &Data) -> Result<(), String> {
        let bytes = serde_json::to_vec(d).map_err(|e| format!("cannot encode the store: {e}"))?;
        util::write_private(&self.path, &bytes)
            .map_err(|e| format!("cannot write {}: {e}", self.path.display()))
    }
}

// ---------------------------------------------------------------------------
// Credentials
// ---------------------------------------------------------------------------

/// The cap during the refund window: 10% of the plan (G5).
pub fn trial_cap(plan_bytes: u64) -> u64 {
    plan_bytes / 100 * TRIAL_CAP_PERCENT + plan_bytes % 100 * TRIAL_CAP_PERCENT / 100
}

/// The cap after a dispute: the seller's share of the price in basis points
/// (10000 − the buyer's `buyerBps` from `stage()`), as the same share of the
/// plan's traffic, rounded down to whole bytes
/// (docs/design/control.md#disputes). 10000 or more is the whole plan.
/// Integer arithmetic only: u64 × u16 always fits in u128.
pub fn share_cap(plan_bytes: u64, seller_bps: u16) -> u64 {
    if seller_bps >= 10_000 {
        return plan_bytes;
    }
    let cap = u128::from(plan_bytes) * u128::from(seller_bps) / 10_000;
    u64::try_from(cap).unwrap_or(plan_bytes)
}

// ---------------------------------------------------------------------------
// Node regions
// ---------------------------------------------------------------------------

/// Longest region text, in characters.
pub const REGION_MAX_CHARS: usize = 40;

/// Checks a node's region text (`--region`): one short line. Trimmed;
/// empty means no region. Refused: more than [`REGION_MAX_CHARS`]
/// characters, control characters (line breaks included), and Unicode
/// format characters such as bidirectional overrides, which could make the
/// shop page read differently from what was typed.
pub fn clean_region(s: &str) -> Result<Option<String>, &'static str> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if t.chars().count() > REGION_MAX_CHARS {
        return Err("region_too_long");
    }
    let format_char = |c: char| {
        matches!(c,
            '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}')
    };
    if t.chars().any(|c| c.is_control() || format_char(c)) {
        return Err("region_characters");
    }
    Ok(Some(t.to_string()))
}

/// Where a set of nodes is: the distinct region texts, sorted, and how
/// many nodes have no region (counted, not named).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    pub regions: Vec<String>,
    pub unnamed: usize,
}

impl Places {
    fn of<'a>(nodes: impl Iterator<Item = &'a NodeRec>) -> Places {
        let mut p = Places::default();
        for n in nodes {
            match &n.region {
                Some(r) => p.regions.push(r.clone()),
                None => p.unnamed += 1,
            }
        }
        p.regions.sort();
        p.regions.dedup();
        p
    }
}

/// The shop page's places: the trial nodes, then every node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodePlaces {
    pub trial: Places,
    pub all: Places,
}

impl Data {
    fn bump(&mut self) -> u64 {
        self.rev += 1;
        self.rev
    }

    /// Creates a credential with the trial cap. Returns its id.
    pub fn create_credential(&mut self, plan_bytes: u64, expires_at: i64) -> String {
        let id = util::uuid_v4();
        let rev = self.bump();
        self.credentials.insert(
            id.clone(),
            CredentialRec {
                id: id.clone(),
                vless_uuid: Secret::new(util::uuid_v4()),
                hy2_password: Secret::new(util::random_token()),
                plan_bytes,
                cap_bytes: trial_cap(plan_bytes),
                expires_at,
                sub_token: Secret::new(util::random_token()),
                rev,
                used: 0,
                up: 0,
                down: 0,
                per_node: BTreeMap::new(),
                suspended: false,
            },
        );
        id
    }

    /// Changes a credential's cap or expiry. A change bumps `rev`; the same values change nothing.
    pub fn update_credential(
        &mut self,
        id: &str,
        cap_bytes: Option<u64>,
        expires_at: Option<i64>,
    ) -> bool {
        let Some(c) = self.credentials.get(id) else {
            return false;
        };
        let cap = cap_bytes.unwrap_or(c.cap_bytes);
        let exp = expires_at.unwrap_or(c.expires_at);
        if cap == c.cap_bytes && exp == c.expires_at {
            return false;
        }
        let rev = self.bump();
        let c = self.credentials.get_mut(id).expect("checked above");
        c.cap_bytes = cap;
        c.expires_at = exp;
        c.rev = rev;
        true
    }

    /// Lifts the cap to the full plan.
    pub fn unlock_credential(&mut self, id: &str) -> bool {
        match self.credentials.get(id) {
            Some(c) => {
                let full = c.plan_bytes;
                self.update_credential(id, Some(full), None)
            }
            None => false,
        }
    }

    /// Removes a credential (refund, suspension, expiry). Idempotent.
    pub fn revoke_credential(&mut self, id: &str, now: i64) -> bool {
        if self.credentials.remove(id).is_none() {
            return false;
        }
        let rev = self.bump();
        self.tombstones.insert(id.to_string(), (rev, now));
        true
    }

    /// Forgets tombstones older than [`TOMBSTONE_TTL_SECS`].
    pub fn prune_tombstones(&mut self, now: i64) {
        let old: Vec<(String, u64)> = self
            .tombstones
            .iter()
            .filter(|(_, (_, at))| now - at > TOMBSTONE_TTL_SECS)
            .map(|(id, (rev, _))| (id.clone(), *rev))
            .collect();
        for (id, rev) in old {
            self.tombstones.remove(&id);
            self.min_rev = self.min_rev.max(rev);
        }
    }

    pub fn credential_by_sub_token(&self, token: &str) -> Option<&CredentialRec> {
        self.credentials
            .values()
            .find(|c| util::ct_eq(c.sub_token.expose().as_bytes(), token.as_bytes()))
    }

    fn wire_credential(&self, c: &CredentialRec, node_id: &str) -> Credential {
        let own = c.per_node.get(node_id).map(|t| t.added).unwrap_or(0);
        Credential {
            id: c.id.clone(),
            vless_uuid: c.vless_uuid.clone(),
            hy2_password: c.hy2_password.clone(),
            cap_bytes: c.cap_bytes,
            used_other_bytes: c.used.saturating_sub(own),
            expires_at: c.expires_at,
        }
    }

    /// The state answer for `node_id` asking `since`, or `None` when nothing
    /// changed since then (docs/design/protocol.md#messages).
    pub fn state_for(&self, node_id: &str, since: u64, now: i64) -> Option<StateResponse> {
        let full = since == 0 || since < self.min_rev || since > self.rev;
        if full {
            let upsert = self
                .credentials
                .values()
                .filter(|c| !c.suspended)
                .map(|c| self.wire_credential(c, node_id))
                .collect();
            return Some(StateResponse {
                rev: self.rev,
                full: true,
                server_time: now,
                upsert,
                remove: Vec::new(),
            });
        }
        if since == self.rev {
            return None;
        }
        let mut upsert = Vec::new();
        let mut remove = Vec::new();
        for c in self.credentials.values().filter(|c| c.rev > since) {
            if c.suspended {
                remove.push(c.id.clone());
            } else {
                upsert.push(self.wire_credential(c, node_id));
            }
        }
        for (id, (rev, _)) in &self.tombstones {
            if *rev > since {
                remove.push(id.clone());
            }
        }
        Some(StateResponse {
            rev: self.rev,
            full: false,
            server_time: now,
            upsert,
            remove,
        })
    }

    /// Suspends or reinstates a credential (abuse handling). A suspended
    /// credential is removed from nodes; reinstating upserts it again.
    pub fn set_suspended(&mut self, id: &str, suspended: bool) -> bool {
        match self.credentials.get(id) {
            Some(c) if c.suspended != suspended => {
                let rev = self.bump();
                let c = self.credentials.get_mut(id).expect("checked above");
                c.suspended = suspended;
                c.rev = rev;
                true
            }
            _ => false,
        }
    }

    // -----------------------------------------------------------------------
    // Nodes
    // -----------------------------------------------------------------------

    /// Nodes not removed.
    pub fn active_nodes(&self) -> impl Iterator<Item = &NodeRec> {
        self.nodes.values().filter(|n| !n.removed)
    }

    /// Whether a node counts as up: it reported within the last 3 report
    /// intervals, or joined less than that long ago.
    pub fn node_up(n: &NodeRec, now: i64) -> bool {
        let last = n.last_report_at.unwrap_or(n.joined_at);
        !n.removed && now - last <= REPORT_INTERVAL_SECS * MISSED_REPORTS
    }

    /// Nodes that go into subscriptions: up, with well-formed endpoints,
    /// and (mainnet) not on the shop's address.
    pub fn serving_nodes(&self, now: i64) -> Vec<&NodeRec> {
        self.nodes
            .values()
            .filter(|n| Data::node_up(n, now))
            .filter(|n| n.endpoints.check().is_ok() && !n.shares_shop_address)
            .collect()
    }

    /// Records whether a node's host resolves to one of the shop's
    /// addresses (mainnet). Returns whether that changed.
    pub fn set_shares_shop_address(&mut self, node_id: &str, shares: bool) -> bool {
        match self.nodes.get_mut(node_id) {
            Some(n) if n.shares_shop_address != shares => {
                n.shares_shop_address = shares;
                true
            }
            _ => false,
        }
    }

    /// The traffic node `node_id` has added to all credentials' use.
    pub fn node_traffic(&self, node_id: &str) -> u64 {
        self.credentials
            .values()
            .filter_map(|c| c.per_node.get(node_id))
            .fold(0u64, |a, t| a.saturating_add(t.added))
    }

    /// The node has counted far more traffic than the others: more than
    /// [`TRAFFIC_OUTLIER_FACTOR`] times their median, and at least
    /// [`TRAFFIC_OUTLIER_MIN_BYTES`]. A warning for the console: node
    /// hosts are trusted with quota accounting, and this is how one that
    /// overstates shows (docs/design/protocol.md#messages, "Report").
    pub fn traffic_far_above_others(&self, node_id: &str) -> bool {
        let mut others: Vec<u64> = self
            .active_nodes()
            .filter(|n| n.node_id != node_id)
            .map(|n| self.node_traffic(&n.node_id))
            .collect();
        if others.is_empty() {
            return false;
        }
        others.sort_unstable();
        let median = others[others.len() / 2];
        let mine = self.node_traffic(node_id);
        mine >= TRAFFIC_OUTLIER_MIN_BYTES && mine > median.saturating_mul(TRAFFIC_OUTLIER_FACTOR)
    }

    /// Changes a node's trial mark and region. `region`: `Some(None)`
    /// clears it. Returns whether the node is there (not removed).
    pub fn set_node_marks(
        &mut self,
        node_id: &str,
        trial: Option<bool>,
        region: Option<Option<String>>,
    ) -> bool {
        match self.nodes.get_mut(node_id) {
            Some(n) if !n.removed => {
                if let Some(t) = trial {
                    n.trial = t;
                }
                if let Some(r) = region {
                    n.region = r;
                }
                true
            }
            _ => false,
        }
    }

    /// The operator marked at least one node (not removed) as a trial node.
    /// Without one, every subscription lists every node, as before
    /// (docs/design/control.md#trial-nodes).
    pub fn trial_marked(&self) -> bool {
        self.active_nodes().any(|n| n.trial)
    }

    /// Any part of the payment of the order behind credential `cred_id` has
    /// been released to the seller: the order is `Unlocked`. Every way of
    /// releasing ends there (`orders::lift`): the window passed and the
    /// chain shows `completed`, Keep and unlock, or a ruling or settlement
    /// that gives the seller any share. A ruling that gives the seller
    /// nothing ends the order as `Refunded` with the credential revoked.
    pub fn released(&self, cred_id: &str) -> bool {
        self.orders.values().any(|o| {
            o.credential_id.as_deref() == Some(cred_id) && o.status == OrderStatus::Unlocked
        })
    }

    /// The nodes credential `cred_id`'s subscription lists now: the serving
    /// nodes, and only the trial ones until the payment is released, if
    /// the operator marked any. Worked out on each request; nothing records
    /// who saw which node.
    pub fn sub_nodes(&self, cred_id: &str, now: i64) -> Vec<&NodeRec> {
        let only_trial = self.trial_marked() && !self.released(cred_id);
        self.serving_nodes(now)
            .into_iter()
            .filter(|n| !only_trial || n.trial)
            .collect()
    }

    /// Trial nodes are marked but none is up: subscriptions in the refund
    /// window list no node. For the console.
    pub fn trial_nodes_down(&self, now: i64) -> bool {
        self.trial_marked() && !self.serving_nodes(now).iter().any(|n| n.trial)
    }

    /// Where the trial nodes and all nodes are, for the shop page; `None`
    /// when no trial node is marked (the sentence is left out).
    pub fn node_places(&self) -> Option<NodePlaces> {
        if !self.trial_marked() {
            return None;
        }
        Some(NodePlaces {
            trial: Places::of(self.active_nodes().filter(|n| n.trial)),
            all: Places::of(self.active_nodes()),
        })
    }

    /// Applies a report from `node_id` (docs/design/protocol.md#messages, "Report").
    ///
    /// Malformed endpoints refuse the whole report. A host other than the
    /// one the node joined with is not taken ([`NodeRec::refused_host`]).
    /// A report that adds more than the node's line could carry since its
    /// last counted report has its traffic left uncounted
    /// ([`ReportOutcome::OverRate`]).
    pub fn apply_report(&mut self, node_id: &str, report: &Report, now: i64) -> ReportOutcome {
        if let Err(e) = report.health.endpoints.check() {
            return ReportOutcome::BadEndpoints(e);
        }
        let Some(node) = self.nodes.get(node_id) else {
            return ReportOutcome::Ignored;
        };
        let since = node
            .accounted_at
            .or(node.last_report_at)
            .unwrap_or(node.joined_at);
        let cursor = node.cursor_epoch.as_ref().map(|e| NodeCursor {
            epoch: e.clone(),
            seq: node.cursor_seq,
        });
        let stored: BTreeMap<String, StoredTotal> = self
            .credentials
            .values()
            .filter_map(|c| {
                c.per_node.get(node_id).map(|t| {
                    (
                        c.id.clone(),
                        StoredTotal {
                            epoch: t.epoch.clone(),
                            up: t.up,
                            down: t.down,
                        },
                    )
                })
            })
            .collect();
        let acc = sulam_core::protocol::account_report(cursor.as_ref(), &stored, report);
        let sulam_core::protocol::Accounting::Accepted {
            cursor,
            increments,
            stored: new_stored,
            refused,
        } = acc
        else {
            return ReportOutcome::Ignored;
        };
        if !sulam_core::protocol::within_line_rate(
            &increments,
            now.saturating_sub(since),
            MAX_NODE_BYTES_PER_SEC,
        ) {
            let node = self.nodes.get_mut(node_id).expect("checked above");
            node.over_rate_reports += 1;
            Data::take_health(node, report, now);
            return ReportOutcome::OverRate;
        }
        let several_nodes = self.active_nodes().count() > 1;
        let mut changed_ids = Vec::new();
        for (id, t) in new_stored {
            if let Some(c) = self.credentials.get_mut(&id) {
                let e = c.per_node.entry(node_id.to_string()).or_insert(NodeTotal {
                    epoch: t.epoch.clone(),
                    up: 0,
                    down: 0,
                    added: 0,
                });
                e.epoch = t.epoch;
                e.up = t.up;
                e.down = t.down;
            }
        }
        for inc in increments {
            if let Some(c) = self.credentials.get_mut(&inc.id) {
                let add = inc.up.saturating_add(inc.down);
                c.up = c.up.saturating_add(inc.up);
                c.down = c.down.saturating_add(inc.down);
                c.used = c.used.saturating_add(add);
                if let Some(e) = c.per_node.get_mut(node_id) {
                    e.added = e.added.saturating_add(add);
                }
                changed_ids.push(inc.id);
            }
        }
        // With several nodes, others need the new `used_other_bytes`.
        if several_nodes && !changed_ids.is_empty() {
            let rev = self.bump();
            for id in changed_ids {
                if let Some(c) = self.credentials.get_mut(&id) {
                    c.rev = rev;
                }
            }
        }
        let node = self.nodes.get_mut(node_id).expect("checked above");
        node.cursor_epoch = Some(cursor.epoch);
        node.cursor_seq = cursor.seq;
        node.accounted_at = Some(now);
        node.refused_totals += refused.len() as u64;
        Data::take_health(node, report, now);
        ReportOutcome::Counted
    }

    /// The part of a report that is not traffic: version, applied
    /// revision, health and endpoints (checked already). The host stays
    /// the one the node joined with: a report naming another keeps all the
    /// old endpoints and records the new host for the console.
    fn take_health(node: &mut NodeRec, report: &Report, now: i64) {
        node.applied_rev = node.applied_rev.max(report.applied_rev);
        node.version = report.version.chars().take(64).collect();
        let reported = &report.health.endpoints;
        if reported.hosts() == node.endpoints.hosts() {
            node.endpoints = reported.clone();
            node.refused_host = None;
        } else {
            let new = reported
                .hosts()
                .into_iter()
                .find(|h| !node.endpoints.hosts().contains(h))
                .unwrap_or(&reported.vless.host);
            node.refused_host = Some(new.to_string());
        }
        let mut health = report.health.clone();
        health.endpoints = node.endpoints.clone();
        node.health = Some(health);
        node.last_report_at = Some(now);
    }

    // -----------------------------------------------------------------------
    // Join tokens
    // -----------------------------------------------------------------------

    /// Records a new token; returns its secret bytes (shown once, never
    /// stored). The node made with it gets `trial` and `region`.
    pub fn issue_token(
        &mut self,
        name: &str,
        trial: bool,
        region: Option<String>,
        now: i64,
    ) -> [u8; 32] {
        let secret: [u8; 32] = util::random_bytes();
        self.tokens.push(TokenRec {
            secret_sha256: util::sha256_hex(&secret),
            name: name.to_string(),
            expires_at: now + TOKEN_TTL_SECS,
            used: false,
            node_id: None,
            csr_sha256: None,
            cert_pem: None,
            revoked: false,
            trial,
            region,
        });
        secret
    }

    /// Unused, unexpired, unrevoked tokens.
    pub fn open_tokens(&self, now: i64) -> Vec<&TokenRec> {
        self.tokens
            .iter()
            .filter(|t| !t.used && !t.revoked && t.expires_at > now)
            .collect()
    }

    pub fn revoke_token(&mut self, handle: &str) -> bool {
        let mut hit = false;
        for t in self.tokens.iter_mut() {
            if !t.used && !t.revoked && handle.len() >= 6 && t.secret_sha256.starts_with(handle) {
                t.revoked = true;
                hit = true;
            }
        }
        hit
    }

    /// Drops used, revoked and expired tokens older than a day.
    pub fn prune_tokens(&mut self, now: i64) {
        self.tokens.retain(|t| {
            t.expires_at + 86_400 > now || (!t.used && !t.revoked && t.expires_at > now)
        });
    }

    // -----------------------------------------------------------------------
    // Orders
    // -----------------------------------------------------------------------

    pub fn order_by_checkout(&self, checkout_hash: &str) -> Option<&OrderRec> {
        let c = self.checkouts.get(checkout_hash)?;
        self.orders.get(c.order_id.as_ref()?)
    }

    /// Stored checkouts whose order still waits for payment: of plan
    /// `plan`, and in all (the caps in checkout.rs).
    pub fn unpaid_checkouts(&self, plan: &str) -> (usize, usize) {
        let mut of_plan = 0;
        let mut all = 0;
        for c in self.checkouts.values() {
            let unpaid = c
                .order_id
                .as_ref()
                .and_then(|o| self.orders.get(o))
                .is_some_and(|o| o.status == OrderStatus::AwaitingPayment);
            if unpaid {
                all += 1;
                if c.plan_id == plan {
                    of_plan += 1;
                }
            }
        }
        (of_plan, all)
    }

    /// Orders of plan `plan` that count against its order limit: opened
    /// (now or before, whatever came after), or paid and screened on their
    /// way to opening (`Cleared`, `Flagged`). As Eravon counts, an order
    /// opened once counts for good (../eravon v0.1.5
    /// crates/eravon-watch/src/limit.rs `tally_of`). Unpaid and rejected
    /// orders do not count.
    pub fn orders_taken(&self, plan: &str) -> u64 {
        use OrderStatus as S;
        self.orders
            .values()
            .filter(|o| o.plan_id.as_deref() == Some(plan))
            .filter(|o| match o.status {
                S::AwaitingPayment | S::Rejected => false,
                S::Ended => o.open_tx.is_some() || o.credential_id.is_some(),
                _ => true,
            })
            .count() as u64
    }

    pub fn order_by_instance(&self, instance: &str) -> Option<&OrderRec> {
        self.orders
            .values()
            .find(|o| o.instance.eq_ignore_ascii_case(instance))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sulam_core::protocol::{
        ClockStatus, CredentialState, Hy2Endpoint, ServiceStatus, Total, VlessEndpoint,
    };

    pub(crate) fn endpoints(host: &str) -> Endpoints {
        Endpoints {
            vless: VlessEndpoint {
                host: host.into(),
                port: 443,
                sni: "www.example.com".into(),
                reality_public_key: "pk".into(),
                short_id: "ab".into(),
                flow: String::new(),
            },
            hy2: Hy2Endpoint {
                host: host.into(),
                port: 443,
                sni: host.into(),
                pin_sha256: String::new(),
            },
        }
    }

    fn node(d: &mut Data, id: &str, now: i64) {
        d.nodes.insert(
            id.into(),
            NodeRec {
                node_id: id.into(),
                name: id.into(),
                cert_fingerprint: String::new(),
                cert_expires_at: now + 1000,
                joined_at: now,
                removed: false,
                version: "t".into(),
                endpoints: endpoints("n.example"),
                health: None,
                last_report_at: None,
                cursor_epoch: None,
                cursor_seq: 0,
                applied_rev: 0,
                refused_totals: 0,
                trial: false,
                region: None,
                accounted_at: None,
                over_rate_reports: 0,
                refused_host: None,
                shares_shop_address: false,
            },
        );
    }

    fn report(epoch: &str, seq: u64, totals: &[(&str, u64, u64)]) -> Report {
        Report {
            epoch: epoch.into(),
            seq,
            applied_rev: 0,
            version: "t".into(),
            totals: totals
                .iter()
                .map(|(id, up, down)| Total {
                    id: (*id).into(),
                    up: *up,
                    down: *down,
                    state: CredentialState::Active,
                })
                .collect(),
            health: Health {
                xray: ServiceStatus::Ok,
                hysteria: ServiceStatus::Ok,
                clock: ClockStatus::Ok,
                load1: 0.1,
                mem_pct: 10,
                cert_expires_at: 0,
                endpoints: endpoints("n.example"),
            },
        }
    }

    #[test]
    fn trial_cap_is_ten_percent() {
        assert_eq!(trial_cap(100_000_000_000), 10_000_000_000);
        assert_eq!(trial_cap(1005), 100);
        assert_eq!(trial_cap(u64::MAX), u64::MAX / 10);
    }

    #[test]
    fn share_cap_follows_the_paid_share() {
        let plan = 100_000_000_000;
        assert_eq!(share_cap(plan, 6_000), 60_000_000_000);
        assert_eq!(share_cap(plan, 0), 0);
        assert_eq!(share_cap(plan, 10_000), plan);
        assert_eq!(share_cap(plan, u16::MAX), plan);
        assert_eq!(share_cap(1000, 3_333), 333, "rounded down");
        assert_eq!(share_cap(999, 1), 0, "rounded down");
        // The largest plan: no overflow.
        assert_eq!(share_cap(u64::MAX, 5_000), u64::MAX / 2);
        assert_eq!(
            share_cap(u64::MAX, 9_999),
            (u128::from(u64::MAX) * 9_999 / 10_000) as u64
        );
    }

    #[test]
    fn rev_rises_with_each_credential_change() {
        let mut d = Data::default();
        let id = d.create_credential(1000, 50);
        assert_eq!(d.rev, 1);
        assert_eq!(d.credentials[&id].cap_bytes, 100);
        assert!(d.unlock_credential(&id));
        assert_eq!(d.rev, 2);
        assert!(!d.unlock_credential(&id), "same cap twice changes nothing");
        assert_eq!(d.rev, 2);
        assert!(d.revoke_credential(&id, 10));
        assert_eq!(d.rev, 3);
        assert!(!d.revoke_credential(&id, 10));
        assert_eq!(d.rev, 3);
    }

    #[test]
    fn state_full_and_partial() {
        let mut d = Data::default();
        let a = d.create_credential(1000, 50);
        let b = d.create_credential(1000, 50);
        let full = d.state_for("n1", 0, 7).unwrap();
        assert!(full.full);
        assert_eq!(full.upsert.len(), 2);
        assert_eq!(full.server_time, 7);
        assert!(d.state_for("n1", 2, 7).is_none(), "nothing new");
        d.unlock_credential(&a);
        d.revoke_credential(&b, 1);
        let p = d.state_for("n1", 2, 7).unwrap();
        assert!(!p.full);
        assert_eq!(p.rev, 4);
        assert_eq!(p.upsert.len(), 1);
        assert_eq!(p.upsert[0].cap_bytes, 1000);
        assert_eq!(p.remove, vec![b.clone()]);
        // A revision from the future (control lost its state) gets a full answer.
        assert!(d.state_for("n1", 99, 7).unwrap().full);
        // Pruned tombstones: an old revision gets a full answer.
        d.prune_tombstones(1 + TOMBSTONE_TTL_SECS + 1);
        assert!(d.tombstones.is_empty());
        assert!(d.state_for("n1", 2, 7).unwrap().full);
        assert!(!d.state_for("n1", 4, 7).is_some_and(|s| s.full));
    }

    #[test]
    fn suspended_is_removed_then_reinstated() {
        let mut d = Data::default();
        let a = d.create_credential(1000, 50);
        assert!(d.set_suspended(&a, true));
        let p = d.state_for("n", 1, 0).unwrap();
        assert_eq!(p.remove, vec![a.clone()]);
        assert!(d.state_for("n", 0, 0).unwrap().upsert.is_empty());
        assert!(d.set_suspended(&a, false));
        assert_eq!(d.state_for("n", 2, 0).unwrap().upsert.len(), 1);
    }

    #[test]
    fn report_accounting_and_used_other() {
        let mut d = Data::default();
        node(&mut d, "n1", 0);
        node(&mut d, "n2", 0);
        let a = d.create_credential(1000, 50);
        assert_eq!(
            d.apply_report("n1", &report("e1", 1, &[(&a, 10, 20)]), 5),
            ReportOutcome::Counted
        );
        assert_eq!(d.credentials[&a].used, 30);
        // Repeat: nothing added.
        assert_eq!(
            d.apply_report("n1", &report("e1", 1, &[(&a, 10, 20)]), 6),
            ReportOutcome::Ignored
        );
        assert_eq!(d.credentials[&a].used, 30);
        assert_eq!(
            d.apply_report("n2", &report("x", 1, &[(&a, 5, 0)]), 6),
            ReportOutcome::Counted
        );
        assert_eq!(d.credentials[&a].used, 35);
        // n1 sees n2's use as other, and the other way round.
        let s1 = d.state_for("n1", 0, 0).unwrap();
        assert_eq!(s1.upsert[0].used_other_bytes, 5);
        let s2 = d.state_for("n2", 0, 0).unwrap();
        assert_eq!(s2.upsert[0].used_other_bytes, 30);
        // New epoch on n1 (lost counters): totals added in full.
        assert_eq!(
            d.apply_report("n1", &report("e2", 1, &[(&a, 1, 1)]), 7),
            ReportOutcome::Counted
        );
        assert_eq!(d.credentials[&a].used, 37);
        // Falling total under the same epoch: refused and counted.
        assert_eq!(
            d.apply_report("n1", &report("e2", 2, &[(&a, 0, 1)]), 8),
            ReportOutcome::Counted
        );
        assert_eq!(d.credentials[&a].used, 37);
        assert_eq!(d.nodes["n1"].refused_totals, 1);
        assert_eq!(d.nodes["n1"].last_report_at, Some(8));
    }

    fn with_host(mut r: Report, host: &str) -> Report {
        r.health.endpoints = endpoints(host);
        r
    }

    #[test]
    fn a_report_with_malformed_endpoints_is_refused_whole() {
        let mut d = Data::default();
        node(&mut d, "n1", 0);
        let a = d.create_credential(1000, 50);
        let evil = "evil.example:443?security=none&x=#n\nvless://x@evil.example#node1";
        let r = with_host(report("e1", 1, &[(&a, 10, 20)]), evil);
        assert_eq!(
            d.apply_report("n1", &r, 5),
            ReportOutcome::BadEndpoints(EndpointError::Host)
        );
        let n = &d.nodes["n1"];
        assert_eq!(n.endpoints.vless.host, "n.example");
        assert_eq!((n.last_report_at, n.cursor_epoch.clone()), (None, None));
        assert_eq!(d.credentials[&a].used, 0);
        let mut r = report("e1", 1, &[]);
        r.health.endpoints.vless.short_id = "ab&sid=x".into();
        assert_eq!(
            d.apply_report("n1", &r, 5),
            ReportOutcome::BadEndpoints(EndpointError::ShortId)
        );
    }

    #[test]
    fn the_host_is_fixed_at_join() {
        let mut d = Data::default();
        node(&mut d, "n1", 0);
        let a = d.create_credential(1000, 50);
        // Another host: traffic and health are taken, the endpoints are not.
        let mut r = with_host(report("e1", 1, &[(&a, 10, 20)]), "203.0.113.7");
        r.health.endpoints.vless.reality_public_key = "newkey".into();
        assert_eq!(d.apply_report("n1", &r, 5), ReportOutcome::Counted);
        let n = &d.nodes["n1"];
        assert_eq!(n.endpoints, endpoints("n.example"));
        assert_eq!(n.refused_host.as_deref(), Some("203.0.113.7"));
        assert_eq!(n.health.as_ref().unwrap().endpoints, endpoints("n.example"));
        assert_eq!(d.credentials[&a].used, 30);
        assert_eq!(d.serving_nodes(5)[0].endpoints.vless.host, "n.example");
        // Only the Hysteria host changed: refused too.
        let mut r = report("e1", 2, &[]);
        r.health.endpoints.hy2.host = "203.0.113.8".into();
        d.apply_report("n1", &r, 6);
        assert_eq!(d.nodes["n1"].refused_host.as_deref(), Some("203.0.113.8"));
        assert_eq!(d.nodes["n1"].endpoints.hy2.host, "n.example");
        // The same host again: other fields are taken and the flag clears.
        let mut r = report("e1", 3, &[]);
        r.health.endpoints.vless.reality_public_key = "newkey".into();
        r.health.endpoints.vless.port = 8443;
        d.apply_report("n1", &r, 7);
        let n = &d.nodes["n1"];
        assert_eq!(n.refused_host, None);
        assert_eq!(n.endpoints.vless.reality_public_key, "newkey");
        assert_eq!(n.endpoints.vless.port, 8443);
    }

    #[test]
    fn a_node_on_the_shops_address_or_with_bad_endpoints_is_not_listed() {
        let mut d = Data::default();
        node(&mut d, "n1", 0);
        assert_eq!(d.serving_nodes(0).len(), 1);
        assert!(d.set_shares_shop_address("n1", true));
        assert!(!d.set_shares_shop_address("n1", true));
        assert!(d.serving_nodes(0).is_empty());
        assert!(d.set_shares_shop_address("n1", false));
        assert_eq!(d.serving_nodes(0).len(), 1);
        // A record stored before endpoints were checked.
        d.nodes.get_mut("n1").unwrap().endpoints.vless.host = "a.example#x".into();
        assert!(d.serving_nodes(0).is_empty());
    }

    #[test]
    fn a_report_beyond_the_line_rate_is_not_counted() {
        let r = MAX_NODE_BYTES_PER_SEC;
        let slack = sulam_core::protocol::LINE_RATE_SLACK_SECS;
        let mut d = Data::default();
        node(&mut d, "n1", 1000);
        let a = d.create_credential(u64::MAX, i64::MAX);
        let b = d.create_credential(u64::MAX, i64::MAX);
        // 60 s after the join: 70 s of a full line per direction is the most.
        let full = r * (60 + slack);
        let ok = report("e1", 1, &[(&a, full / 2, full), (&b, full / 2, 0)]);
        assert_eq!(d.apply_report("n1", &ok, 1060), ReportOutcome::Counted);
        assert_eq!(d.credentials[&a].used, full / 2 + full);
        assert_eq!(d.nodes["n1"].accounted_at, Some(1060));
        // One byte more than 70 s, spread over two credentials: not counted.
        let over = report(
            "e1",
            2,
            &[
                (&a, full / 2, full + full / 2 + 1),
                (&b, full / 2, full / 2),
            ],
        );
        assert_eq!(d.apply_report("n1", &over, 1120), ReportOutcome::OverRate);
        let n = &d.nodes["n1"];
        assert_eq!(n.over_rate_reports, 1);
        assert_eq!(n.accounted_at, Some(1060));
        assert_eq!(n.cursor_seq, 1);
        // Its health was taken: the node stays up.
        assert_eq!(n.last_report_at, Some(1120));
        assert_eq!(d.credentials[&a].used, full / 2 + full);
        // A new epoch adds in full, and is bounded the same way.
        let fresh = report("e9", 3, &[(&a, 0, full + 1)]);
        assert_eq!(d.apply_report("n1", &fresh, 1120), ReportOutcome::OverRate);
        assert_eq!(d.nodes["n1"].over_rate_reports, 2);
        // An honest burst is counted once the time covers it.
        assert_eq!(d.apply_report("n1", &over, 1180), ReportOutcome::Counted);
        assert_eq!(d.credentials[&a].used, full / 2 + full + full / 2 + 1);
        assert_eq!(d.credentials[&b].used, full / 2 + full / 2);
    }

    #[test]
    fn a_node_counting_far_more_than_the_others_is_flagged() {
        let mut d = Data::default();
        node(&mut d, "n1", 0);
        let a = d.create_credential(u64::MAX, i64::MAX);
        let gib = 1u64 << 30;
        // Alone: nothing to compare with.
        d.apply_report("n1", &report("e1", 1, &[(&a, 0, 20 * gib)]), 100);
        assert!(!d.traffic_far_above_others("n1"));
        node(&mut d, "n2", 0);
        node(&mut d, "n3", 0);
        d.apply_report("n2", &report("e2", 1, &[(&a, 0, gib)]), 100);
        d.apply_report("n3", &report("e3", 1, &[(&a, 0, 3 * gib)]), 100);
        assert_eq!(d.node_traffic("n1"), 20 * gib);
        // 20 GiB against a median of 3 GiB: not ten times.
        assert!(!d.traffic_far_above_others("n1"));
        d.apply_report("n1", &report("e1", 2, &[(&a, 0, 40 * gib)]), 200);
        assert!(d.traffic_far_above_others("n1"));
        assert!(!d.traffic_far_above_others("n2"));
    }

    #[test]
    fn node_drops_after_three_missed_reports() {
        let mut d = Data::default();
        node(&mut d, "n1", 1000);
        assert_eq!(d.serving_nodes(1000 + 180).len(), 1);
        assert_eq!(d.serving_nodes(1000 + 181).len(), 0);
        d.apply_report("n1", &report("e", 1, &[]), 1200);
        assert_eq!(d.serving_nodes(1300).len(), 1);
        d.nodes.get_mut("n1").unwrap().removed = true;
        assert_eq!(d.serving_nodes(1300).len(), 0);
    }

    #[test]
    fn tokens_store_only_a_hash() {
        let mut d = Data::default();
        let s = d.issue_token("a", false, None, 100);
        let json = serde_json::to_string(&d).unwrap();
        assert!(!json.contains(&util::b64url(&s)));
        assert!(json.contains(&util::sha256_hex(&s)));
        assert_eq!(d.open_tokens(100).len(), 1);
        assert_eq!(d.open_tokens(100 + TOKEN_TTL_SECS).len(), 0);
        let h = d.tokens[0].handle().to_string();
        assert!(d.revoke_token(&h));
        assert_eq!(d.open_tokens(100).len(), 0);
    }

    /// A state written before trial nodes (no `trial` or `region` on nodes
    /// and tokens) loads: not trial, no region.
    #[test]
    fn state_without_trial_marks_loads() {
        let mut d = Data {
            version: STORE_VERSION,
            ..Data::default()
        };
        node(&mut d, "n1", 0);
        d.issue_token("t", false, None, 0);
        let mut v = serde_json::to_value(&d).unwrap();
        for k in ["trial", "region"] {
            v["nodes"]["n1"].as_object_mut().unwrap().remove(k);
            v["tokens"][0].as_object_mut().unwrap().remove(k);
        }
        let dir = std::env::temp_dir().join(format!("sulam-store-{}", util::uuid_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("state.json"), v.to_string()).unwrap();
        let back = Store::new(&dir).load().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!back.nodes["n1"].trial);
        assert_eq!(back.nodes["n1"].region, None);
        assert!(!back.tokens[0].trial);
        assert_eq!(back.tokens[0].region, None);
        assert!(!back.trial_marked());
    }

    #[test]
    fn region_is_one_short_line() {
        assert_eq!(clean_region("  Tokyo "), Ok(Some("Tokyo".into())));
        assert_eq!(
            clean_region("Hong Kong, 香港"),
            Ok(Some("Hong Kong, 香港".into()))
        );
        assert_eq!(clean_region(""), Ok(None));
        assert_eq!(clean_region("   "), Ok(None));
        let long = "é".repeat(REGION_MAX_CHARS);
        assert_eq!(clean_region(&long), Ok(Some(long.clone())));
        assert_eq!(clean_region(&format!("{long}x")), Err("region_too_long"));
        for bad in [
            "a\nb",
            "a\tb",
            "a\u{7f}b",
            "a\u{202e}b",
            "a\u{200b}b",
            "a\u{2028}b",
        ] {
            assert_eq!(clean_region(bad), Err("region_characters"), "{bad:?}");
        }
    }

    fn order(d: &mut Data, id: &str, cred: &str, status: OrderStatus) {
        d.orders.insert(
            id.into(),
            OrderRec {
                id: id.into(),
                instance: String::new(),
                case_id: String::new(),
                chain_id: 1,
                plan_id: None,
                status,
                buyer_key: None,
                buyer_payout: None,
                flag: None,
                credential_id: Some(cred.into()),
                delivered_at: None,
                open_tx: None,
                claim_tx: None,
                refund_tx: None,
                refund_at: None,
                confirm_tx: None,
                dispute_tx: None,
                checkout: None,
                eravon_state: String::new(),
                note: crate::note::Note::None,
                created_at: 0,
                updated_at: 0,
            },
        );
    }

    #[test]
    fn subscription_nodes_follow_the_order_state() {
        let mut d = Data::default();
        node(&mut d, "a", 0);
        node(&mut d, "t", 0);
        let c = d.create_credential(1000, 50);
        let ids = |d: &Data| -> Vec<String> {
            d.sub_nodes(&c, 0)
                .iter()
                .map(|n| n.node_id.clone())
                .collect()
        };
        // No trial node: every node, whatever the state.
        assert_eq!(ids(&d), ["a", "t"], "no order");
        order(&mut d, "o", &c, OrderStatus::Delivered);
        assert_eq!(ids(&d), ["a", "t"]);
        assert!(d.node_places().is_none());
        assert!(!d.trial_nodes_down(0));

        assert!(d.set_node_marks("t", Some(true), Some(Some("Tokyo".into()))));
        assert!(!d.set_node_marks("nope", Some(true), None));
        for s in [
            OrderStatus::Opened,
            OrderStatus::Delivered,
            OrderStatus::RefundRequested,
        ] {
            d.orders.get_mut("o").unwrap().status = s;
            assert_eq!(ids(&d), ["t"], "{s:?}");
        }
        d.orders.get_mut("o").unwrap().status = OrderStatus::Unlocked;
        assert_eq!(ids(&d), ["a", "t"]);
        assert!(d.released(&c));

        // The trial node down: refundable orders get an empty list.
        d.orders.get_mut("o").unwrap().status = OrderStatus::Delivered;
        d.nodes.get_mut("t").unwrap().joined_at = -10_000;
        assert!(ids(&d).is_empty());
        assert!(d.trial_nodes_down(0));

        // Places: distinct regions, sorted; nodes without one counted.
        node(&mut d, "b", 0);
        d.set_node_marks("b", None, Some(Some("Osaka".into())));
        node(&mut d, "c", 0);
        d.set_node_marks("c", None, Some(Some("Tokyo".into())));
        let p = d.node_places().unwrap();
        assert_eq!(p.trial.regions, ["Tokyo"]);
        assert_eq!(p.trial.unnamed, 0);
        assert_eq!(p.all.regions, ["Osaka", "Tokyo"]);
        assert_eq!(p.all.unnamed, 1);
        // `Some(None)` clears the region; a removed node is no longer marked.
        d.set_node_marks("t", None, Some(None));
        assert_eq!(d.nodes["t"].region, None);
        d.nodes.get_mut("t").unwrap().removed = true;
        assert!(!d.trial_marked());
        assert!(!d.set_node_marks("t", Some(true), None), "removed");
    }
}
