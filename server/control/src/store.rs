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
//!   report's `epoch` and `seq`, last health, last report time;
//! - per join token: the SHA-256 of its secret, label, expiry;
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
    Credential, Endpoints, Health, NodeCursor, Report, Secret, StateResponse, StoredTotal,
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
}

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
    /// The operator refused it; it is never opened.
    Rejected,
    /// Paid and screened; to be opened.
    Cleared,
    /// Case opened, credential created at 10% cap; delivery waits for the judge to accept.
    Opened,
    /// The delivery window ended with nothing delivered (T1): credential
    /// revoked; `seller-advance` refunds the buyer.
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
            OrderStatus::Refunded => "refunded",
            OrderStatus::Expired => "expired",
            OrderStatus::Ended => "ended",
        }
    }

    /// No further work for the watcher.
    pub fn terminal(self) -> bool {
        matches!(
            self,
            OrderStatus::Rejected
                | OrderStatus::Refunded
                | OrderStatus::Expired
                | OrderStatus::Ended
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
    /// Last thing that went wrong, for the console. Never holds a secret.
    #[serde(default)]
    pub note: String,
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

/// The cap after a dispute: the seller's paid share of the price, as the
/// same share of the plan's traffic, rounded down to whole bytes
/// (docs/design/control.md#disputes). `paid` above `price` counts as the
/// whole price. Integer arithmetic only.
pub fn share_cap(plan_bytes: u64, paid: u128, price: u128) -> u64 {
    if price == 0 || paid >= price {
        return plan_bytes;
    }
    let plan = u128::from(plan_bytes);
    // plan × paid must fit in u128. Amounts that large (beyond 2^90 base
    // units) lose their low bits first; p ≤ q stays true, so the cap never
    // exceeds the plan, and q stays above 0.
    let (mut p, mut q) = (paid, price);
    while p.checked_mul(plan).is_none() {
        p >>= 1;
        q >>= 1;
    }
    u64::try_from(plan * p / q.max(1)).unwrap_or(plan_bytes)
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

    /// Nodes that go into subscriptions.
    pub fn serving_nodes(&self, now: i64) -> Vec<&NodeRec> {
        self.nodes
            .values()
            .filter(|n| Data::node_up(n, now))
            .collect()
    }

    /// Applies a report from `node_id` (docs/design/protocol.md#messages, "Report").
    /// Returns whether the report was taken (not a repeat).
    pub fn apply_report(&mut self, node_id: &str, report: &Report, now: i64) -> bool {
        let Some(node) = self.nodes.get(node_id) else {
            return false;
        };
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
            return false;
        };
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
        node.applied_rev = node.applied_rev.max(report.applied_rev);
        node.version = report.version.clone();
        node.endpoints = report.health.endpoints.clone();
        node.health = Some(report.health.clone());
        node.last_report_at = Some(now);
        node.refused_totals += refused.len() as u64;
        true
    }

    // -----------------------------------------------------------------------
    // Join tokens
    // -----------------------------------------------------------------------

    /// Records a new token; returns its secret bytes (shown once, never stored).
    pub fn issue_token(&mut self, name: &str, now: i64) -> [u8; 32] {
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
        assert_eq!(share_cap(plan, 3_000_000, 5_000_000), 60_000_000_000);
        assert_eq!(share_cap(plan, 0, 5_000_000), 0);
        assert_eq!(share_cap(plan, 5_000_000, 5_000_000), plan);
        assert_eq!(share_cap(plan, 5_010_500, 5_000_000), plan, "deposit back");
        assert_eq!(share_cap(plan, 1, 0), plan);
        assert_eq!(share_cap(1000, 1, 3), 333, "rounded down");
        // Too large to multiply: no overflow, still about half.
        let half = share_cap(u64::MAX, u128::MAX / 2, u128::MAX);
        assert!(half.abs_diff(u64::MAX / 2) < 4, "{half}");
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
        assert!(d.apply_report("n1", &report("e1", 1, &[(&a, 10, 20)]), 5));
        assert_eq!(d.credentials[&a].used, 30);
        // Repeat: nothing added.
        assert!(!d.apply_report("n1", &report("e1", 1, &[(&a, 10, 20)]), 6));
        assert_eq!(d.credentials[&a].used, 30);
        assert!(d.apply_report("n2", &report("x", 1, &[(&a, 5, 0)]), 6));
        assert_eq!(d.credentials[&a].used, 35);
        // n1 sees n2's use as other, and the other way round.
        let s1 = d.state_for("n1", 0, 0).unwrap();
        assert_eq!(s1.upsert[0].used_other_bytes, 5);
        let s2 = d.state_for("n2", 0, 0).unwrap();
        assert_eq!(s2.upsert[0].used_other_bytes, 30);
        // New epoch on n1 (lost counters): totals added in full.
        assert!(d.apply_report("n1", &report("e2", 1, &[(&a, 1, 1)]), 7));
        assert_eq!(d.credentials[&a].used, 37);
        // Falling total under the same epoch: refused and counted.
        assert!(d.apply_report("n1", &report("e2", 2, &[(&a, 0, 1)]), 8));
        assert_eq!(d.credentials[&a].used, 37);
        assert_eq!(d.nodes["n1"].refused_totals, 1);
        assert_eq!(d.nodes["n1"].last_report_at, Some(8));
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
        let s = d.issue_token("a", 100);
        let json = serde_json::to_string(&d).unwrap();
        assert!(!json.contains(&util::b64url(&s)));
        assert!(json.contains(&util::sha256_hex(&s)));
        assert_eq!(d.open_tokens(100).len(), 1);
        assert_eq!(d.open_tokens(100 + TOKEN_TTL_SECS).len(), 0);
        let h = d.tokens[0].handle().to_string();
        assert!(d.revoke_token(&h));
        assert_eq!(d.open_tokens(100).len(), 0);
    }
}
