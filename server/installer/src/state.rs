//! The install state: `/var/lib/sulam/install-state.json`
//! (docs/design/installer.md, "Setup flow").
//!
//! It records which steps are done and the data a later step needs, so that
//! `sulam install --resume` can continue after a failure. It never holds a
//! secret: no keys, passcodes, recovery words or join tokens.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sulam_core::{Network, Token};

use crate::config::{Config, Plan, TOKEN_DECIMALS, units};
use crate::fsutil;
use crate::preflight::Role;

/// The install steps after preflight, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    /// 1. Download and verify.
    Download,
    /// 2. System user, units and firewall.
    System,
    /// 3. Domain and TLS.
    Tls,
    /// 4. Seller key.
    SellerKey,
    /// 5. Funding.
    Funding,
    /// 6. Split.
    Split,
    /// 7. Vault and opening.
    Opening,
    /// 8. Judges.
    Judges,
    /// 9. Plans.
    Plan,
    /// 10. Start and check.
    Start,
    /// 11. Done.
    Done,
}

impl Step {
    pub fn number(self) -> u8 {
        match self {
            Step::Download => 1,
            Step::System => 2,
            Step::Tls => 3,
            Step::SellerKey => 4,
            Step::Funding => 5,
            Step::Split => 6,
            Step::Opening => 7,
            Step::Judges => 8,
            Step::Plan => 9,
            Step::Start => 10,
            Step::Done => 11,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Step::Download => "Download and verify",
            Step::System => "System",
            Step::Tls => "Domain and TLS",
            Step::SellerKey => "Seller key",
            Step::Funding => "Funding",
            Step::Split => "Split",
            Step::Opening => "Vault and opening",
            Step::Judges => "Judges",
            Step::Plan => "Plans",
            Step::Start => "Start and check",
            Step::Done => "Done",
        }
    }

    /// The steps a role runs (docs/design/installer.md, "Setup flow"): a
    /// node has no shop, so it skips steps 3 to 9; its step 10 joins it to
    /// its control server with the `--join` token, and step 11 says where
    /// it is.
    pub fn for_role(role: Role) -> &'static [Step] {
        match role {
            Role::All | Role::Control => &[
                Step::Download,
                Step::System,
                Step::Tls,
                Step::SellerKey,
                Step::Funding,
                Step::Split,
                Step::Opening,
                Step::Judges,
                Step::Plan,
                Step::Start,
                Step::Done,
            ],
            Role::Node => &[Step::Download, Step::System, Step::Start, Step::Done],
        }
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Step {} ({})", self.number(), self.title())
    }
}

/// A program installed by step 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    /// The pinned version, or `local` for a local build.
    pub version: String,
    /// SHA-256 of the downloaded file, as pinned; for a local build, of the
    /// file it was copied from (the program itself).
    pub download_sha256: String,
    /// SHA-256 of the installed program (differs when it came out of an archive).
    pub sha256: String,
    /// Built from source and copied from `sulam install --binaries <dir>`
    /// (Sepolia only): not a pinned release and not recorded in Zikaron.
    /// Absent, and so false, in a state written before this field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
}

/// The certificate step 3 obtained.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tls {
    pub domain: String,
    /// The ACME directory URL the certificate came from.
    pub directory: String,
    /// Expiry, seconds since the Unix epoch.
    pub not_after: i64,
    /// The operator agreed to this ACME directory's terms in step 3, so
    /// step 10 may ask it for the node's certificate (`--role all`) without
    /// asking again. Absent, and so false, in a state written before this
    /// field or when step 3 kept a certificate without asking.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub terms_agreed: bool,
}

/// What steps 4–10 made: public facts only, no secret.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seller {
    /// The seller key's address (step 4).
    #[serde(default)]
    pub address: Option<String>,
    /// The home chain of the seller's Eravon vault, as `seller-chain-list`
    /// read it once the vault was made or found (step 4; review E8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_chain_id: Option<u64>,
    /// The log indexes `eravon.log_index = false` took off the seller's
    /// home, to put back when it is set to true again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log_index_removed: Vec<String>,
    /// The operator's own log services (`eravon.log_index_urls`) Sulam added
    /// to the seller's home, recorded before each is added. They may carry
    /// an access token: never printed whole. This file is its owner's only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log_index_added: Vec<String>,
    /// The split contract, the Eravon payout address (step 6).
    #[serde(default)]
    pub split: Option<String>,
    /// The transaction that created the split, when the operator deployed
    /// it (step 6, `split.tx`): what the creation check read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_tx: Option<String>,
    /// The split factory that made the split, when step 6 proved it as a
    /// factory split (docs/design/split-factory.md, "Proving a split made
    /// by the factory"): proved without a transaction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_factory: Option<String>,
    /// The payout key's address (step 6); the key itself is in
    /// `/etc/sulam/control/payout.key`, never here.
    #[serde(default)]
    pub payout_key_address: Option<String>,
    /// Before `[[plans]]`: the one plan's Eravon product id, saved but maybe
    /// not posted yet. Read from an older state file only; `migrate_plans`
    /// moves it into `drafts`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
    /// Before `[[plans]]`: the one plan as published. Read from an older
    /// state file only; `migrate_plans` moves it into `plans`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Published>,
    /// Products saved for plans not posted yet, by plan id (step 9), so a
    /// rerun does not make a second product.
    #[serde(default)]
    pub drafts: BTreeMap<String, Draft>,
    /// The plans published, in the order they were published (step 9).
    /// Kept when a plan leaves sulam.toml: the control server still serves
    /// its orders.
    #[serde(default)]
    pub plans: Vec<PublishedPlan>,
    /// The largest deposit one order of a published plan needs, by plan id,
    /// in the token's smallest units: the largest `fees[].deposit` of
    /// `seller-product-publish`'s answer (../eravon v0.1.5
    /// crates/eravon-cli/src/seller/goods.rs `fee_out`), so an order with
    /// any of the plan's judges is covered. No entry: not recorded (a plan
    /// published by an earlier installer, or no judge Eravon could price).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub deposits: BTreeMap<String, u64>,
    /// The plan ids step 10 last wrote into the control config as for
    /// sale, in order. `None`: not recorded (an install from before), which
    /// counts as every published plan.
    #[serde(default)]
    pub for_sale: Option<Vec<String>>,
    /// An unattended install published no plan at step 9: the plans of
    /// sulam.toml are published by `sulam hand-back`, under the new key, so
    /// no offer that takes payment is signed by the key whoever ran the
    /// install had (docs/design/unattended.md#hand-back). Until then step
    /// 10 lists no plan for sale.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plans_wait: bool,
    /// The judges and guilds last applied to Eravon's candidate table from
    /// `[[judges]]` (step 8, or a later run when the list changed), sorted
    /// by address, so a later run sees a change
    /// (docs/design/installer.md#a-changed-judges-list). `None`: not
    /// recorded (step 8 not done yet, or done by an installer from before
    /// this field); the next run that needs it records the table as Eravon
    /// lists it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judges: Option<Vec<JudgeRecord>>,
    /// Until when (Unix seconds) an order a buyer signed on an offer since
    /// taken down can still be paid: the time that was seen, and the offers'
    /// longest open window. Until then the allowance on Eravon's earlier
    /// contract stays (seller/opening.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_offers_until: Option<u64>,
    /// The control server's management CA fingerprint (step 10).
    #[serde(default)]
    pub control_ca: Option<String>,
    /// Step 10 (or the hand-back) has turned sending on once. A later run
    /// of step 10 then leaves sending as the operator set it
    /// (`sulam-control send off` stays off). Absent, and so false, in a
    /// state written before this field: that run turns it on once more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub send_turned_on: bool,
    /// A `sulam plan add` or `retire` that has not finished
    /// (docs/design/plans.md, "Rules"): the next run of the same command
    /// finishes it without sending its transaction again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_op: Option<PlanOp>,
}

/// A judge or guild on the candidate table, as Sulam applied it from
/// `[[judges]]` (step 8). Public facts only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgeRecord {
    /// The address that stands for it in a product's `cands`: the judge's,
    /// or the one at the end of the guild's pointer; lowercase.
    pub address: String,
    /// What `seller-candidate-add --candidate` took: the address, or the
    /// guild's `galeed:guild:…` pointer; lowercase.
    pub candidate: String,
    /// `judge` or `guild`.
    pub kind: String,
    pub label: String,
}

/// A `sulam plan` command under way. What is done is read from the other
/// records: the plan published (`plans`), revoked (`PublishedPlan::revoked`),
/// in sulam.toml or not, and written for sale or not (`for_sale`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case", tag = "op")]
pub enum PlanOp {
    /// `sulam plan add`, with the settings it was asked for.
    Add { id: String, settings: PlanSettings },
    /// `sulam plan retire`.
    Retire { id: String },
}

impl PlanOp {
    pub fn id(&self) -> &str {
        match self {
            PlanOp::Add { id, .. } | PlanOp::Retire { id } => id,
        }
    }

    /// What to do about it: run the same command again.
    pub fn unfinished(&self) -> String {
        match self {
            PlanOp::Add { id, settings } => format!(
                "`sulam plan add` of plan {id} has not finished. Run it again with the same \
                 values to finish it: {}",
                add_command(&settings.plan(id))
            ),
            PlanOp::Retire { id } => format!(
                "`sulam plan retire {id}` has not finished. Run it again to finish it (with \
                 --last if it was given)."
            ),
        }
    }
}

/// The `sulam plan add` command line for `p`, quoted for a shell.
pub fn add_command(p: &Plan) -> String {
    let title = format!("'{}'", p.title.replace('\'', "'\\''"));
    format!(
        "`sulam plan add --id {} --title {title} --gb {} --days {} --price {} \
         --delivery-hours {} --order-limit {}`",
        p.id, p.gb, p.days, p.price, p.delivery_hours, p.order_limit
    )
}

/// The one plan published by an installer from before `[[plans]]`
/// (step 9). Only read, from an older state file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Published {
    /// Eravon's local product id (`seller-product-new` answers it).
    pub product: String,
    /// The payment link, `eravon://open?e=…`; empty until posted.
    #[serde(default)]
    pub link: String,
    /// The published terms' hash; empty until posted.
    #[serde(default)]
    pub terms_hash: String,
}

/// A plan's settings as step 9 drafted or published them: `[[plans]]`
/// without the id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanSettings {
    pub title: String,
    pub gb: u64,
    pub days: u32,
    /// Price in the install's token, as written in sulam.toml.
    pub price: String,
    pub delivery_hours: u32,
    /// The order limit set in Eravon for the product: as drafted or
    /// published, or as step 9 changed it later (`seller-product-left`).
    /// It is not part of the terms, so a change is not a changed plan.
    /// `Some(0)`: no limit. `None`: recorded before Sulam set limits, so
    /// published without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_limit: Option<u64>,
}

impl PlanSettings {
    pub fn of(p: &Plan) -> PlanSettings {
        PlanSettings {
            title: p.title.clone(),
            gb: p.gb,
            days: p.days,
            price: p.price.clone(),
            delivery_hours: p.delivery_hours,
            order_limit: Some(p.order_limit),
        }
    }

    /// The order limit in Eravon: 0 for none.
    pub fn limit(&self) -> u64 {
        self.order_limit.unwrap_or(0)
    }

    /// The plan `id` with these settings.
    pub fn plan(&self, id: &str) -> Plan {
        Plan {
            id: id.into(),
            title: self.title.clone(),
            gb: self.gb,
            days: self.days,
            price: self.price.clone(),
            delivery_hours: self.delivery_hours,
            order_limit: self.limit(),
        }
    }

    /// Whether `p` has these settings. Prices are compared as amounts, so
    /// "5" and "5.0" are the same.
    pub fn same_as(&self, p: &Plan) -> bool {
        let amount = |t: &str| units(t, TOKEN_DECIMALS).ok();
        self.title == p.title
            && self.gb == p.gb
            && self.days == p.days
            && self.delivery_hours == p.delivery_hours
            && amount(&self.price).is_some()
            && amount(&self.price) == amount(&p.price)
    }

    /// [`same_as`](Self::same_as), and the same order limit: a draft not
    /// posted yet is made again when its limit changed.
    pub fn same_draft_as(&self, p: &Plan) -> bool {
        self.same_as(p) && self.order_limit == Some(p.order_limit)
    }
}

/// A product saved for a plan and not posted yet (step 9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    /// Eravon's local product id (`seller-product-new` answers it).
    pub product: String,
    /// The settings the product was drafted with.
    pub settings: PlanSettings,
}

/// A plan published as an Eravon product (step 9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishedPlan {
    /// The plan's id in sulam.toml.
    pub id: String,
    /// Eravon's local product id.
    pub product: String,
    /// The payment link, `eravon://open?e=…`.
    pub link: String,
    /// The published terms' hash.
    pub terms_hash: String,
    /// The settings it was published with; a published plan cannot change.
    pub settings: PlanSettings,
    /// The settings were taken from sulam.toml when a state from before
    /// `[[plans]]` was migrated, and are not compared with Eravon's product
    /// yet; step 9 does that first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_file: bool,
    /// The open window of the published offer, in seconds: `openWindow` as
    /// `eravon buyer-open` reads it from the posted listing (step 9). Each
    /// order keeps the window of the offer the buyer signed, so a plan
    /// published before step 7 set 2 days keeps its own
    /// (../eravon/crates/eravon-cli/src/shared.rs `open_by_at`). `None`:
    /// not read yet (a plan published by an earlier installer, or a read
    /// that failed); step 9 reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_window_secs: Option<u64>,
    /// The published offer's `expiry`, seconds since the Unix epoch, as
    /// `buyer-open` read it with the window. `None`: not read yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry: Option<u64>,
    /// The offer is revoked: by `sulam plan retire`
    /// (`seller-product-revoke`), or by Eravon once the plan's order limit
    /// was reached (step 9 reads it when it changes a limit).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub revoked: bool,
    /// The Eravon contract the offer was signed for, by the first Eravon
    /// version on it ([`State::contract`]). `None`: the one before
    /// [`NEW_CONTRACT`], as every installer up to 0.0.3 published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<String>,
    /// The seller key that signed the offer. `None`: not recorded (0.0.3
    /// and before); then Eravon is asked (seller/resign.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The offers this plan had before it was signed again. Orders on them
    /// still belong to the plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<EarlierOffer>,
}

/// An offer of a plan that a newer one replaced (seller/resign.rs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EarlierOffer {
    pub terms_hash: String,
    /// It was still on the board when last looked at: Eravon leaves one up
    /// while a paid order on it has to open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub up: bool,
}

/// The first Eravon version on the current contract (`STANDARD_TABLE` in
/// its crates/eravon-literals/src/constants.rs). Checked at every new pin.
pub const NEW_CONTRACT: &str = "0.1.6.1";

/// `a` is an older version than `b`, number by number ("0.1.4" < "0.1.5").
/// A version that does not read as numbers counts as older.
pub(crate) fn below(a: &str, b: &str) -> bool {
    let nums = |v: &str| -> Option<Vec<u64>> { v.split('.').map(|x| x.parse().ok()).collect() };
    match (nums(a), nums(b)) {
        (Some(x), Some(y)) => x < y,
        _ => true,
    }
}

impl Seller {
    /// An earlier offer is down, or taken for down, from `now` on.
    pub fn offers_ended(&mut self, now: u64) {
        let window = self.plans.iter().filter_map(|p| p.open_window_secs).max();
        let until = now + window.unwrap_or(sulam_core::ERAVON_OPEN_WINDOW_SECS);
        self.old_offers_until = self.old_offers_until.max(Some(until));
    }

    /// The published plan `id`.
    pub fn published(&self, id: &str) -> Option<&PublishedPlan> {
        self.plans.iter().find(|p| p.id == id)
    }

    /// The largest deposit an order of a plan not revoked needs, as far as
    /// recorded.
    pub fn largest_deposit(&self) -> Option<u64> {
        self.plans
            .iter()
            .filter(|p| !p.revoked)
            .filter_map(|p| self.deposits.get(&p.id).copied())
            .max()
    }

    /// Moves the one plan of a state written before `[[plans]]` (`plan`,
    /// `draft`) to the plan id `config.legacy_plan_id()` (`[plan].id`,
    /// `p100` unless set). Answers whether anything changed; the caller
    /// saves the state.
    ///
    /// That state did not record the settings a plan was published or
    /// drafted with. They are taken from the current sulam.toml: the plan
    /// with that id there is taken as what was published. If the file has
    /// no plan with that id, nothing is moved and the error says what to do.
    pub fn migrate_plans(&mut self, config: &Config) -> Result<bool, String> {
        if self.plan.is_none() && self.draft.is_none() {
            return Ok(false);
        }
        let id = config.legacy_plan_id();
        let in_file = config.plans().into_iter().find(|p| p.id == id);
        if let Some(old) = &self.plan {
            let Some(p) = &in_file else {
                return Err(format!(
                    "the install state records one plan published before plans had ids; \
                     it is taken as plan {id:?}, which sulam.toml does not list. Add it \
                     back to [[plans]] with id = {id:?} and the settings it was published \
                     with, then run again"
                ));
            };
            if self.published(&id).is_none() {
                self.plans.push(PublishedPlan {
                    id: id.clone(),
                    product: old.product.clone(),
                    link: old.link.clone(),
                    terms_hash: old.terms_hash.clone(),
                    // Not recorded then: the file's settings stand for
                    // what was published until step 9 has compared them
                    // with Eravon's product.
                    settings: PlanSettings::of(p),
                    from_file: true,
                    open_window_secs: None,
                    expiry: None,
                    revoked: false,
                    contract: None,
                    key: None,
                    earlier: vec![],
                });
            }
            // The old draft id is the product just moved.
            self.plan = None;
            self.draft = None;
            return Ok(true);
        }
        if let (Some(product), Some(p)) = (self.draft.take(), &in_file) {
            self.drafts.entry(id).or_insert(Draft {
                product,
                // Not recorded then: taken from the file, as above.
                settings: PlanSettings::of(p),
            });
        }
        // A draft for a plan no longer in the file is dropped: it was never
        // posted, and step 9 drafts the file's plans afresh.
        Ok(true)
    }
}

/// The order limit step 9 sets for the published plan `rec`, when the
/// file's plan `p` asks for another one that Eravon can take: both on
/// (above 0), the offer not revoked. Turning a limit on or off for a
/// published product is not done: step 9 says so.
pub fn limit_change(rec: &PublishedPlan, p: &Plan) -> Option<u64> {
    let now = rec.settings.limit();
    (!rec.revoked && now > 0 && p.order_limit > 0 && p.order_limit != now).then_some(p.order_limit)
}

pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub schema: u32,
    role: String,
    network: String,
    /// The token the service is paid in (`--token`, "usdc" or "usdt";
    /// docs/design/chains.md, "One token per install"). A state written
    /// before this field reads as "usdc". Not named "token": the state
    /// never holds the word, so a join token cannot hide in it.
    #[serde(default = "usdc_name")]
    currency: String,
    /// The `--config` file, as an absolute path, read again on `--resume`.
    pub config: Option<PathBuf>,
    /// The steps done, in the order they finished.
    pub done: Vec<Step>,
    #[serde(default)]
    pub components: BTreeMap<String, Installed>,
    #[serde(default)]
    pub tls: Option<Tls>,
    #[serde(default)]
    pub seller: Seller,
    /// Services to restart because step 1 replaced their program
    /// (system/restart.rs). Recorded before the file is replaced and
    /// cleared once restarted, so a failed restart is tried again on the
    /// next run. Absent in a state written before this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restarts: Vec<String>,
    /// The ACME directory whose terms the operator agreed to for the node's
    /// certificate, when it was not step 3's yes (`--role node`, which has
    /// no step 3). Absent in a state written before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_terms_agreed: Option<String>,
    /// `sulam install --unattended` (docs/design/unattended.md): set by
    /// the first unattended run and kept, with or without the flag, until
    /// `sulam hand-back` finishes. Absent, and so false, otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unattended: bool,
    /// The user who ran the unattended install through sudo (`SUDO_USER`),
    /// whose `authorized_keys` the hand-back lists. Absent: not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_user: Option<String>,
    /// `sulam hand-back` under way or done
    /// (docs/design/unattended.md#hand-back).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand_back: Option<HandBack>,
    /// The sulam.toml settings step 10 last wrote into the control
    /// server's config and the node's, as a SHA-256 per table
    /// (`install::start_settings`), so a later run sees when one changed and
    /// runs steps 10 and 11 again. Digests only: an RPC URL may carry an
    /// access key. Absent: not recorded (step 10 not done yet, or done by
    /// an installer from before this field).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_settings: Option<BTreeMap<String, String>>,
    /// Off Sepolia, the last step 1 ran with `--no-record-check` and could
    /// not read the release record: why. Step 11 says so again; a run that
    /// checks the record clears it (docs/design/release.md, "How the
    /// installer checks a release"). Absent: checked, or on Sepolia.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_unchecked: Option<String>,
}

/// A step of `sulam hand-back`, in order (docs/design/unattended.md#hand-back,
/// as Eravon 0.1.5 lets it run: see `crate::handback`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandStep {
    /// SSH keys removed and root's password set, or skipped by the owner.
    Root,
    /// The rotation ran to its end (`seller-vault-rotate --send true`).
    Rotate,
    /// The new key's recovery words were shown and three typed back.
    Confirm,
    /// What the old key still held moved to the new key.
    Move,
    /// The split set again as the payout address, for the new key.
    Payout,
    /// The vault has a new passcode, in `/etc/sulam/control/eravon.pass`.
    Lock,
    /// Eravon may draw deposits from the new key (`seller-fund-setup`).
    /// Missing in a state written by 0.0.3 or before, whose hand-back did
    /// not do it: it is then done on the next run.
    Allow,
    /// Every plan of sulam.toml published, under the new key.
    Plans,
    /// The shop open, sending on, the control server restarted.
    Open,
}

/// What `sulam hand-back` has done: public facts only, never a secret.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandBack {
    /// The steps done, in the order they finished.
    #[serde(default)]
    pub done: Vec<HandStep>,
    /// The seller address before the rotation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<String>,
    /// The seller address the rotation made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<String>,
    /// The new vault passcode was handed to `seller-vault-passcode`. Until
    /// it is known to be in force, a rerun finds which passcode opens the
    /// vault before changing anything.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lock_sent: bool,
    /// The rotation was handed to Eravon and its answer has not been read.
    /// A rerun that finds nothing left to rotate then knows that it was this
    /// hand-back that finished it, not someone before it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rotate_sent: bool,
}

impl HandBack {
    pub fn is_done(&self, s: HandStep) -> bool {
        self.done.contains(&s)
    }

    pub fn mark_done(&mut self, s: HandStep) {
        if !self.is_done(s) {
            self.done.push(s);
        }
    }
}

fn usdc_name() -> String {
    Token::Usdc.name().into()
}

impl State {
    /// A new state, paid in USDC; [`State::paid_in`] picks another token.
    pub fn new(role: Role, network: Network, config: Option<PathBuf>) -> State {
        State {
            schema: SCHEMA,
            role: role.name().into(),
            network: network.name().into(),
            currency: usdc_name(),
            config,
            done: Vec::new(),
            components: BTreeMap::new(),
            tls: None,
            seller: Seller::default(),
            restarts: Vec::new(),
            node_terms_agreed: None,
            unattended: false,
            install_user: None,
            hand_back: None,
            start_settings: None,
            record_unchecked: None,
        }
    }

    pub fn role(&self) -> Role {
        Role::parse(&self.role).expect("checked in load")
    }

    pub fn network(&self) -> Network {
        Network::from_name(&self.network).expect("checked in load")
    }

    /// The same state, paid in `token`.
    pub fn paid_in(mut self, token: Token) -> State {
        self.currency = token.name().into();
        self
    }

    /// The token the service is paid in.
    pub fn token(&self) -> Token {
        Token::from_name(&self.currency).expect("checked in load")
    }

    /// The state with Eravon `version` installed by step 1.
    #[cfg(test)]
    pub fn on_eravon(mut self, version: &str) -> State {
        let installed = Installed {
            version: version.into(),
            download_sha256: "aa".into(),
            sha256: "aa".into(),
            local: false,
        };
        self.components.insert("eravon".into(), installed);
        self
    }

    /// The contract the installed Eravon opens new orders on:
    /// [`NEW_CONTRACT`], or `None` for the one before it (or when no version
    /// is recorded).
    pub fn contract(&self) -> Option<&'static str> {
        let v = &self.components.get("eravon")?.version;
        (!below(v, NEW_CONTRACT)).then_some(NEW_CONTRACT)
    }

    /// Whether the published plan's offer takes no order any more: it was
    /// signed for an earlier contract, or by a key the seller changed away
    /// from. It is not sold until it is signed again.
    pub fn stale(&self, rec: &PublishedPlan) -> bool {
        let moved = self.contract().is_some() && rec.contract.as_deref() != self.contract();
        let rekeyed = match (&rec.key, &self.seller.address) {
            (Some(k), Some(now)) => !k.eq_ignore_ascii_case(now),
            _ => false,
        };
        !rec.revoked && (moved || rekeyed)
    }

    /// The ids of sulam.toml's plans that are [`State::stale`], in order.
    pub fn stale_plans(&self, config: &Config) -> Vec<String> {
        let plans = config.plans().into_iter().map(|p| p.id);
        plans
            .filter(|id| self.seller.published(id).is_some_and(|r| self.stale(r)))
            .collect()
    }

    /// The programs installed from local builds (`--binaries`), by name.
    pub fn local_builds(&self) -> Vec<&str> {
        self.components
            .iter()
            .filter(|(_, i)| i.local)
            .map(|(n, _)| n.as_str())
            .collect()
    }

    pub fn is_done(&self, step: Step) -> bool {
        self.done.contains(&step)
    }

    pub fn mark_done(&mut self, step: Step) {
        if !self.is_done(step) {
            self.done.push(step);
        }
    }

    /// Marks `step` as not done, so the next run does it again.
    pub fn unmark_done(&mut self, step: Step) {
        self.done.retain(|s| *s != step);
    }

    /// Whether sulam.toml's plans differ from what steps 9 and 10 last
    /// did: a plan in the file not published yet, or a for-sale list (ids
    /// and order) other than the one step 10 last wrote, as when a plan
    /// was taken out of the file, or an order limit that step 9 can change
    /// ([`limit_change`]). A changed published plan is not looked at here:
    /// step 9 stops on it. A file that lists no plan at all counts as
    /// changed, so step 9 says what to write.
    pub fn plans_changed(&self, config: &Config) -> bool {
        if !config.lists_plans() {
            return true;
        }
        let plans = config.plans();
        let mut file: Vec<String> = plans.iter().map(|p| p.id.clone()).collect();
        if file.iter().any(|id| self.seller.published(id).is_none()) {
            return true;
        }
        if plans.iter().any(|p| {
            self.seller
                .published(&p.id)
                .and_then(|rec| limit_change(rec, p))
                .is_some()
        }) {
            return true;
        }
        let written = self
            .seller
            .for_sale
            .clone()
            .unwrap_or_else(|| self.seller.plans.iter().map(|p| p.id.clone()).collect());
        // One that waits to be signed again is kept off sale.
        let waits = self.stale_plans(config);
        file.retain(|id| !waits.contains(id));
        written != file
    }

    /// Whether a plan of sulam.toml is published with no open window
    /// recorded (an install from before step 9 read it): steps 9–11 run
    /// again to read it and write it into the control config. A plan taken
    /// out of the file does not count: step 9 tries it, but a failed read
    /// does not reopen the steps on every run.
    pub fn windows_unread(&self, config: &Config) -> bool {
        config.plans().iter().any(|p| {
            self.seller
                .published(&p.id)
                .is_some_and(|d| d.open_window_secs.is_none() && !self.stale(d))
        })
    }

    /// The first step of the role not done yet.
    pub fn next_step(&self) -> Option<Step> {
        Step::for_role(self.role())
            .iter()
            .copied()
            .find(|s| !self.is_done(*s))
    }

    /// Reads the state, or `None` if there is none yet.
    pub fn load(path: &Path) -> Result<Option<State>, String> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let state: State = serde_json::from_str(&text)
            .map_err(|e| format!("{} is damaged: {e}", path.display()))?;
        if state.schema != SCHEMA {
            return Err(format!(
                "{} has schema {}; this installer knows only {SCHEMA}",
                path.display(),
                state.schema
            ));
        }
        if Role::parse(&state.role).is_none()
            || Network::from_name(&state.network).is_none()
            || Token::from_name(&state.currency).is_none()
        {
            return Err(format!(
                "{} names an unknown role, network or currency",
                path.display()
            ));
        }
        Ok(Some(state))
    }

    /// Writes the state atomically, readable by root only.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let mut json = serde_json::to_string_pretty(self).expect("state serializes");
        json.push('\n');
        if let Some(dir) = path.parent() {
            fsutil::ensure_dir(dir, 0o755)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        fsutil::write_atomic(path, json.as_bytes(), 0o600)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::{TestDir, mode_of};

    #[test]
    fn steps_by_role() {
        let all = Step::for_role(Role::All);
        assert_eq!(all.len(), 11);
        assert_eq!(Step::for_role(Role::Control), all);
        for (i, s) in all.iter().enumerate() {
            assert_eq!(usize::from(s.number()), i + 1, "{s}");
        }
        assert_eq!(
            Step::for_role(Role::Node),
            [Step::Download, Step::System, Step::Start, Step::Done]
        );
        assert_eq!(Step::Tls.to_string(), "Step 3 (Domain and TLS)");
        assert_eq!(Step::Start.to_string(), "Step 10 (Start and check)");
    }

    #[test]
    fn an_older_state_file_without_seller_facts_still_reads() {
        let t = TestDir::new("state-old");
        let path = t.0.join("s.json");
        fs::write(
            &path,
            r#"{"schema":1,"role":"all","network":"sepolia","config":null,"done":["download"]}"#,
        )
        .unwrap();
        let s = State::load(&path).unwrap().unwrap();
        assert_eq!(s.seller, Seller::default());
        // Written before --token: paid in USDC.
        assert_eq!(s.token(), Token::Usdc);
    }

    #[test]
    fn the_token_is_kept_and_an_unknown_one_refused() {
        let t = TestDir::new("state-token");
        let path = t.0.join("s.json");
        let s = State::new(Role::All, Network::Sepolia, None).paid_in(Token::Usdt);
        s.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"currency\": \"usdt\""), "{text}");
        let back = State::load(&path).unwrap().unwrap();
        assert_eq!(back.token(), Token::Usdt);
        assert_eq!(back, s);

        fs::write(&path, text.replace("\"usdt\"", "\"dai\"")).unwrap();
        assert!(
            State::load(&path)
                .unwrap_err()
                .contains("unknown role, network or currency")
        );
    }

    #[test]
    fn an_older_state_without_the_local_field_reads_as_pinned() {
        let t = TestDir::new("state-old-components");
        let path = t.0.join("s.json");
        fs::write(
            &path,
            r#"{"schema":1,"role":"all","network":"sepolia","config":null,"done":["download"],
               "components":{"xray":{"version":"v26.11.9","download_sha256":"aa","sha256":"bb"}}}"#,
        )
        .unwrap();
        let s = State::load(&path).unwrap().unwrap();
        assert!(!s.components["xray"].local);
        assert!(s.local_builds().is_empty());

        // A local build round-trips with its marker.
        let mut s = s;
        s.components.insert(
            "sulam-node".into(),
            Installed {
                version: "local".into(),
                download_sha256: "cc".into(),
                sha256: "cc".into(),
                local: true,
            },
        );
        s.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"local\": true"), "{text}");
        let back = State::load(&path).unwrap().unwrap();
        assert_eq!(back.local_builds(), ["sulam-node"]);
    }

    #[test]
    fn the_state_holds_no_secret_fields() {
        let mut s = State::new(Role::All, Network::Sepolia, None);
        s.seller.address = Some("0x00000000000000000000000000000000000000a1".into());
        s.unattended = true;
        s.install_user = Some("agent".into());
        s.hand_back = Some(HandBack {
            done: vec![
                HandStep::Root,
                HandStep::Rotate,
                HandStep::Confirm,
                HandStep::Move,
                HandStep::Payout,
                HandStep::Lock,
                HandStep::Allow,
                HandStep::Plans,
                HandStep::Open,
            ],
            old: Some("0x00000000000000000000000000000000000000a1".into()),
            new: Some("0x00000000000000000000000000000000000000b2".into()),
            lock_sent: true,
            rotate_sent: false,
        });
        let json = serde_json::to_string(&s).unwrap();
        for word in ["pass", "phrase", "words", "token", "key\""] {
            assert!(!json.contains(word), "{word} in {json}");
        }
    }

    #[test]
    fn next_step_skips_done_steps() {
        let mut s = State::new(Role::All, Network::Sepolia, None);
        assert_eq!(s.next_step(), Some(Step::Download));
        s.mark_done(Step::Download);
        s.mark_done(Step::Download);
        assert_eq!(s.done, [Step::Download]);
        assert_eq!(s.next_step(), Some(Step::System));
        s.mark_done(Step::System);
        s.mark_done(Step::Tls);
        assert_eq!(s.next_step(), Some(Step::SellerKey));
        for &step in Step::for_role(Role::All) {
            s.mark_done(step);
        }
        assert_eq!(s.next_step(), None);
    }

    #[test]
    fn round_trips_through_the_file() {
        let t = TestDir::new("state");
        let path = t.0.join("var/lib/sulam/install-state.json");
        assert_eq!(State::load(&path), Ok(None));

        let mut s = State::new(
            Role::Node,
            Network::OpMainnet,
            Some("/root/sulam.toml".into()),
        );
        s.mark_done(Step::Download);
        s.components.insert(
            "xray".into(),
            Installed {
                version: "1".into(),
                download_sha256: "aa".into(),
                sha256: "bb".into(),
                local: false,
            },
        );
        s.save(&path).unwrap();
        // A program from a pinned release writes no `local` field.
        assert!(!fs::read_to_string(&path).unwrap().contains("local"));
        assert_eq!(mode_of(&path).unwrap(), 0o600);

        let back = State::load(&path).unwrap().unwrap();
        assert_eq!(back, s);
        assert_eq!(back.role(), Role::Node);
        assert_eq!(back.network(), Network::OpMainnet);
    }

    #[test]
    fn refuses_a_damaged_or_foreign_file() {
        let t = TestDir::new("state-bad");
        let path = t.0.join("s.json");
        fs::write(&path, "{").unwrap();
        assert!(State::load(&path).unwrap_err().contains("damaged"));

        let mut s = State::new(Role::All, Network::Sepolia, None);
        s.schema = 9;
        fs::write(&path, serde_json::to_string(&s).unwrap()).unwrap();
        assert!(State::load(&path).unwrap_err().contains("schema 9"));

        let mut s = State::new(Role::All, Network::Sepolia, None);
        s.role = "everything".into();
        fs::write(&path, serde_json::to_string(&s).unwrap()).unwrap();
        assert!(State::load(&path).unwrap_err().contains("unknown role"));
    }
}
