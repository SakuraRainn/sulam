//! The `--config sulam.toml` file: answers to the installer's questions
//! (docs/design/installer.md, "Setup flow"). Every key is optional.
//!
//! ```toml
//! [server]
//! name = "Night Owl"           # shown on the buyer pages; default: the domain
//! domain = "vpn.example.com"   # default: <public-ip>.sslip.io, for testing
//! public_ip = "203.0.113.7"    # when the server is behind 1:1 NAT
//! # ip = "203.0.113.7"         # the shop's own address on this server; the
//!                              # shop (8443/tcp, its port 80) listens only
//!                              # there. With [node] ip, for --role all on
//!                              # two public IPs (needed on mainnet).
//!
//! [acme]
//! directory = "production"     # or "staging", or an ACME directory URL
//! accept_terms = true          # agree to Let's Encrypt's Subscriber Agreement
//!
//! [limits]                     # denial-of-service limits in nftables; 0 = off
//! syn_per_second = 50          # new TCP connections per second, per source
//! syn_burst = 200              # ... allowed in a burst above that rate
//! connections_per_source = 512 # open connections per source, to 443/tcp
//!                              # and, apart, to the shop's 8443/tcp
//!
//! [install]
//! confirm_transactions = true  # false: send steps 6–9's transactions unasked
//!
//! [release]                    # step 1: the release record in Zikaron
//! rpc_urls = ["https://…", "https://…"]  # two or more nodes of the chain
//!                              # the record is on (Ethereum mainnet;
//!                              # Sepolia for --network sepolia); default:
//!                              # Zikaron's built-in two
//!
//! [eravon]
//! upgrade = true               # step 1: agree that a newer Eravon upgrades
//!                              # the seller's data root, which the older
//!                              # one then cannot open; asked when absent
//! log_index = true             # false: Eravon does not look up logs at
//!                              # logs.galeed.xyz
//! log_index_urls = ["https://…"]  # your own log services, beside Galeed's
//!                              # (or alone, with log_index = false)
//!
//! [funding]                    # step 5: what the seller address must hold
//! min_eth = "0.05"             # ETH for gas (default by network, see Funding)
//! min_token = "25"             # USDC or USDT (--token) for judge fees and
//!                              # deposits; the older min_usdc still reads
//! poll_seconds = 15
//!
//! [split]                      # step 6 (docs/proposal/mechanisms.md, G2)
//! donations = [                # upstream maintainers; no default; >= 300 bps
//!   { address = "0x…", bps = 150, label = "Xray-core / XTLS" },
//!   { address = "0x…", bps = 150, label = "Hysteria / apernet" },
//! ]
//! contributors = [             # co-owners; asked at a prompt when absent
//!   { address = "0x…", bps = 9700, label = "operator" },
//! ]
//! address = "0x…"              # not needed for a split made by the factory;
//!                              # a split you deployed yourself (any network)
//! tx = "0x…"                   # the transaction that created it; needed with
//!                              # address for a split deployed directly
//! rpc_url = "https://…"        # a node for checking it, if Eravon has none
//! payout_threshold = "50"      # in the token: the daily payout runs from this much
//!
//! [vault]
//! allowance = "25"             # step 7: the token Eravon may draw for deposits
//!
//! [[judges]]                   # step 8: no default; at least one
//! address = "0x…"              # a judge, or
//! guild = "galeed:guild:1:0x…" # a guild
//! label = "…"
//!
//! [[plans]]                    # step 9: the plans, each published once.
//! id = "p100"                  # No default: the install stops before step 9
//! title = "100 GB / 30 days"   # until there is one. a-z, 0-9 and -, at most
//! gb = 100                     # 32; unique. A published plan cannot change:
//! days = 30                    # give a changed plan a new id. One taken out
//! price = "5"                  # stays known to the control server, not for
//!                              # sale. Price in the token (--token)
//! delivery_hours = 1           # Eravon's delivery window; default 1
//! order_limit = 50             # orders Eravon opens for the plan, then takes
//!                              # it off sale; default 50; 0: no limit
//!
//! [[plans]]                    # id, title, gb, days and price are needed
//! id = "p1"                    # in each [[plans]]
//! title = "1 GB / 30 days"
//! gb = 1
//! days = 30
//! price = "1"
//!
//! # plans = []                 # at the top: no plan for sale (written by
//!                              # `sulam plan retire --last`)
//!
//! # The older single plan, instead of [[plans]] (not both): the same keys,
//! # and id may be left out (then "p100").
//! # [plan]
//! # id = "p100"
//! # title = "100 GB / 30 days"
//! # gb = 100
//! # days = 30
//! # price = "5"
//!
//! [control]                    # step 10
//! rpc_urls = ["https://…"]     # the chain's JSON-RPC endpoints, for reading
//!                              # who paid each order; asked when absent
//!
//! [node]                       # the node's own site (docs/design/node.md)
//! domain = "notes.example.net" # required on mainnet; not under the shop's
//!                              # domain; default on Sepolia: <ip>.sslip.io
//! site = "/srv/www"            # a folder of static files, or "library" (a
//!                              # mirror of free documentation, built at
//!                              # install), or
//! # site_target = "127.0.0.1:8444"  # your own HTTPS server on loopback
//!                              # (it then serves port 80 too). Mainnet needs
//!                              # one of the three; Sepolia shows a placeholder.
//! site_name = "Field Notes"    # the library's or placeholder's title;
//!                              # default the domain
//! # ip = "198.51.100.4"        # the node's own address on this server;
//!                              # 443/tcp, 443/udp and its port 80 listen
//!                              # only there (see [server] ip)
//! # ip_check = "blacklists"    # step 0 on --role all|node: "off",
//!                              # "blacklists" or "all" (blacklists and
//!                              # IP databases). Absent: asked at the
//!                              # terminal, skipped without one
//! ```

use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sulam_core::Network;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub server: Server,
    #[serde(default)]
    pub acme: Acme,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub install: Install,
    #[serde(default)]
    pub eravon: Eravon,
    #[serde(default)]
    pub release: Release,
    #[serde(default)]
    pub funding: Funding,
    #[serde(default)]
    pub split: Split,
    #[serde(default)]
    pub vault: Vault,
    #[serde(default)]
    pub judges: Vec<Judge>,
    /// The older single plan; see [`Config::plans`].
    #[serde(default)]
    pub plan: Option<Plan>,
    /// `[[plans]]`; see [`Config::plans`].
    #[serde(default, deserialize_with = "plan_list")]
    pub plans: Option<Vec<Plan>>,
    #[serde(default)]
    pub control: Control,
    #[serde(default)]
    pub node: Node,
}

/// The node's own domain and site (docs/design/node.md, "Looking like an
/// ordinary website"); checked against the network and the shop's domain
/// by [`crate::nodesite`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// The node's own domain. Required on mainnet; on Sepolia the default
    /// is the sslip.io name of the server's public address.
    pub domain: Option<String>,
    /// A folder of static files to serve, or `"library"` (a mirror of free
    /// documentation that step 10 builds; `crate::site::library`).
    pub site: Option<String>,
    /// The loopback `host:port` of the operator's own HTTPS server, instead
    /// of `site`. That server then also serves port 80.
    pub site_target: Option<String>,
    /// The site's name (the library's index or the placeholder page's
    /// title); default the domain.
    pub site_name: Option<String>,
    /// The node's own address on this server: VLESS, Hysteria and the
    /// node's port 80 listen only there. With `[server] ip`, the shop and
    /// the node have separate public IPs (docs/design/node.md, "Shop and
    /// nodes on separate IPs"); `--role all` on mainnet needs both.
    pub ip: Option<IpAddr>,
    /// The answer to step 0's IP check (docs/design/installer.md, "IP
    /// check"); absent: asked at the terminal, skipped without one.
    pub ip_check: Option<IpCheck>,
}

/// `[node] ip_check`: how much of `sulam ip-check` the install runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IpCheck {
    /// No check.
    Off,
    /// DNS blacklists only.
    Blacklists,
    /// DNS blacklists and the IP databases, without asking.
    All,
}

/// How the install runs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Install {
    /// Ask yes or no before each on-chain transaction of steps 6–9
    /// (AGENTS.md, "Do" 7). `false` is for unattended runs; the installer
    /// then says so before it sends anything.
    pub confirm_transactions: bool,
}

impl Default for Install {
    fn default() -> Install {
        Install {
            confirm_transactions: true,
        }
    }
}

/// Step 5: what the seller address must hold before the install goes on.
///
/// The defaults are estimates. On Base, OP Mainnet and Ethereum mainnet,
/// setup sends about 1.2 million gas (the split deployment, 0.9 to 1.15
/// million; the vault allowance; posting a plan), and the seller sends
/// about 1.06 million more for each order (opening, delivery, release or
/// refund), measured 2026-12-19 (docs/design/chains.md#gas-per-order).
/// Sepolia charges more since its Glamsterdam upgrade: the split alone
/// takes about 5.5 million there. The ETH defaults: on Sepolia, 0.05 ETH;
/// on Base and OP Mainnet, 0.002 ETH, setup and well over a hundred
/// orders at today's prices; on Ethereum mainnet, 0.1 ETH, setup and about
/// seven orders at 10 gwei.
///
/// The service's token (USDC or USDT, `--token`) pays judge fees and
/// deposits when cases open, drawn through the vault allowance of step 7;
/// the default is that allowance, so the vault can be used in full. Keep it
/// small: the server's key can spend the vault
/// (docs/design/operations.md, "Keys and signing").
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Funding {
    /// ETH for gas, in ETH (e.g. "0.05"). Default by network.
    pub min_eth: Option<String>,
    /// The service's token for fees and deposits, in whole tokens.
    /// Default: `vault.allowance`.
    pub min_token: Option<String>,
    /// The older name of `min_token`, from when Sulam took USDC only.
    /// Still read; setting both is refused.
    pub min_usdc: Option<String>,
    /// Seconds between two balance reads.
    pub poll_seconds: u64,
}

impl Default for Funding {
    fn default() -> Funding {
        Funding {
            min_eth: None,
            min_token: None,
            min_usdc: None,
            poll_seconds: 15,
        }
    }
}

impl Funding {
    /// The ETH needed, in wei.
    pub fn min_wei(&self, network: Network) -> Result<u128, String> {
        let text = self.min_eth.as_deref().unwrap_or(match network {
            Network::Sepolia => "0.05",
            Network::Base | Network::OpMainnet => "0.002",
            Network::EthereumMainnet => "0.1",
        });
        units(text, 18).map_err(|e| format!("funding.min_eth: {e}"))
    }

    /// The service's token needed, in its smallest units.
    pub fn min_token_units(&self, vault: &Vault) -> Result<u128, String> {
        match (&self.min_token, &self.min_usdc) {
            (Some(_), Some(_)) => Err(
                "funding: min_token and min_usdc are the same setting; keep min_token only".into(),
            ),
            (Some(t), None) => {
                units(t, TOKEN_DECIMALS).map_err(|e| format!("funding.min_token: {e}"))
            }
            (None, Some(t)) => {
                units(t, TOKEN_DECIMALS).map_err(|e| format!("funding.min_usdc: {e}"))
            }
            (None, None) => vault.allowance_units(),
        }
    }
}

/// USDC and USDT have 6 decimals on every chain Sulam takes
/// (sulam_core::TOKEN_DECIMALS).
pub const TOKEN_DECIMALS: u32 = sulam_core::TOKEN_DECIMALS;

/// One recipient of the split.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Share {
    pub address: String,
    /// Basis points of each released payment (10000 = all of it).
    pub bps: u32,
    #[serde(default)]
    pub label: Option<String>,
}

/// Step 6: the split (docs/proposal/mechanisms.md, "Revenue split (G2)").
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Split {
    /// The upstream maintainers. No default: the operator lists them. Off
    /// Sepolia only the release's maintainers are taken
    /// (release/chains.toml).
    #[serde(default)]
    pub donations: Vec<Share>,
    /// The co-owners. Asked at a prompt when absent.
    #[serde(default)]
    pub contributors: Vec<Share>,
    /// A split made earlier, checked on chain before it is used
    /// (docs/design/installer.md, "Setup flow", step 6): one the operator
    /// deployed directly (with `tx`), or one the split factory made (alone).
    /// Not needed for a factory split: step 6 finds it from the shares.
    #[serde(default)]
    pub address: Option<String>,
    /// The hash of the transaction that created `address`. Needed with it
    /// for a split deployed directly: the check proves the split was made
    /// by SulamSplit's creation code and these arguments
    /// (docs/design/split.md, "Proving a split").
    #[serde(default)]
    pub tx: Option<String>,
    /// A JSON-RPC endpoint of the install's chain for that check, used only
    /// when Eravon's own node list for the chain cannot be read. Never
    /// printed.
    #[serde(default)]
    pub rpc_url: Option<String>,
    /// The daily payout (docs/design/split.md, "Payout") calls the split's
    /// `distribute()` and `withdraw()` once it holds this much, in the
    /// service's token.
    /// Default [`PAYOUT_THRESHOLD`].
    #[serde(default)]
    pub payout_threshold: Option<String>,
}

/// The default payout threshold, in the service's token
/// (docs/design/split.md, "Payout").
pub const PAYOUT_THRESHOLD: &str = "50";

impl Split {
    /// The payout threshold in the token's smallest units.
    pub fn payout_threshold_units(&self) -> Result<u128, String> {
        let t = self.payout_threshold.as_deref().unwrap_or(PAYOUT_THRESHOLD);
        let n = units(t, TOKEN_DECIMALS).map_err(|e| format!("split.payout_threshold: {e}"))?;
        if n == 0 {
            return Err("split.payout_threshold: must be above 0".into());
        }
        Ok(n)
    }
}

/// Step 7: the vault.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Vault {
    /// The allowance of the service's token Eravon's logic contract may
    /// draw for judge fees and deposits (`seller-fund-setup --amount`), in
    /// whole tokens.
    pub allowance: String,
}

impl Default for Vault {
    fn default() -> Vault {
        Vault {
            allowance: "25".into(),
        }
    }
}

impl Vault {
    pub fn allowance_units(&self) -> Result<u128, String> {
        units(&self.allowance, TOKEN_DECIMALS).map_err(|e| format!("vault.allowance: {e}"))
    }
}

/// Step 8: a judge or a guild offered to buyers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Judge {
    /// A judge's address.
    #[serde(default)]
    pub address: Option<String>,
    /// A guild's pointer, `galeed:guild:1:0x…`.
    #[serde(default)]
    pub guild: Option<String>,
    pub label: String,
}

impl Judge {
    /// What `seller-candidate-add --candidate` takes, and its `--kind`.
    pub fn candidate(&self) -> Result<(&str, &'static str), String> {
        match (&self.address, &self.guild) {
            (Some(a), None) => {
                check_address(a).map_err(|e| format!("judges: {e}"))?;
                Ok((a, "judge"))
            }
            (None, Some(g)) => {
                let addr = g
                    .strip_prefix("galeed:guild:")
                    .and_then(|r| r.split_once(':'))
                    .map(|(_, a)| a)
                    .ok_or_else(|| {
                        format!("judges: {g:?} is not a galeed:guild:<v>:0x… pointer")
                    })?;
                check_address(addr).map_err(|e| format!("judges: {e}"))?;
                Ok((g, "guild"))
            }
            _ => Err(format!(
                "judges: {:?} needs exactly one of address or guild",
                self.label
            )),
        }
    }

    /// Checks the entry as `judges[<n>]` (1-based, in file order), naming
    /// the field that is wrong.
    pub fn check(&self, n: usize) -> Result<(), String> {
        const WHAT: &str = "the judge's address";
        match (&self.address, &self.guild) {
            (Some(a), None) => check_address_field(&format!("judges[{n}].address"), a, WHAT),
            (None, Some(g)) => {
                let field = format!("judges[{n}].guild");
                let addr = g
                    .strip_prefix("galeed:guild:")
                    .and_then(|r| r.split_once(':'))
                    .map(|(_, a)| a)
                    .ok_or_else(|| {
                        format!("{field}: {g:?} is not a galeed:guild:<v>:0x… pointer")
                    })?;
                check_address_field(&field, addr, WHAT)
            }
            _ => Err(format!(
                "judges[{n}]: {:?} needs exactly one of address or guild",
                self.label
            )),
        }
    }

    /// The address that stands for this candidate in a product's `cands`.
    pub fn cand_address(&self) -> Result<String, String> {
        let (c, kind) = self.candidate()?;
        let a = if kind == "guild" {
            c.rsplit(':').next().unwrap_or(c)
        } else {
            c
        };
        Ok(a.to_ascii_lowercase())
    }
}

/// Bytes in a plan's GB: 1024³, the unit proxy apps use when they show
/// traffic, so a 100 GB plan shows as 100 GB there.
pub const BYTES_PER_GB: u64 = 1024 * 1024 * 1024;

/// Step 9: a plan. The confirmation window (3 days) and the refund levels
/// are G5 and not settings. Sulam has no default plan or price: the
/// operator sets each one.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// Only the older `[plan]` may leave it out: then `p100`, the id an
    /// install state from before `[[plans]]` gives its one plan.
    #[serde(default = "legacy_id")]
    pub id: String,
    pub title: String,
    /// Traffic, in GB of [`BYTES_PER_GB`] bytes.
    pub gb: u64,
    pub days: u32,
    /// Price in the service's token (USDC or USDT), in whole tokens.
    pub price: String,
    /// Eravon's delivery window, in hours (docs/proposal/mechanisms.md:
    /// "Short (proposed: 1 hour), since provisioning is automatic").
    #[serde(default = "default_delivery_hours")]
    pub delivery_hours: u32,
    /// Eravon's order limit for the plan ("Limit orders for this item",
    /// draft cells `limitOrders` and `maxOrders`): Eravon opens this many
    /// orders for it, then takes it off sale on its chain (v0.1.5
    /// docs/manual.en.md:214, crates/eravon-goods/src/draft.rs:87-90).
    /// It bounds how much buyer money the plan can put in Eravon's
    /// contracts. 0: no limit.
    #[serde(default = "default_order_limit")]
    pub order_limit: u64,
}

/// The order limit of a plan that does not set one.
pub const ORDER_LIMIT_DEFAULT: u64 = 50;

/// The highest order limit Eravon takes (v0.1.5
/// crates/eravon-goods/src/draft.rs:90 `MAX_ORDERS_TOP`).
pub const ORDER_LIMIT_MAX: u64 = i64::MAX as u64;

fn legacy_id() -> String {
    LEGACY_PLAN_ID.into()
}

/// The id of the one plan of an install state from before `[[plans]]`,
/// unless `[plan].id` says otherwise.
pub const LEGACY_PLAN_ID: &str = "p100";

/// The delivery window of a plan that does not set one, in hours.
pub const DELIVERY_HOURS_DEFAULT: u32 = 1;

fn default_delivery_hours() -> u32 {
    DELIVERY_HOURS_DEFAULT
}

fn default_order_limit() -> u64 {
    ORDER_LIMIT_DEFAULT
}

#[cfg(test)]
impl Plan {
    /// A plan for tests: "100 GB / 30 days" for 5 tokens, id `p100`.
    pub fn example() -> Plan {
        Plan {
            id: "p100".into(),
            title: "100 GB / 30 days".into(),
            gb: 100,
            days: 30,
            price: "5".into(),
            delivery_hours: 1,
            order_limit: ORDER_LIMIT_DEFAULT,
        }
    }
}

/// One `[[plans]]` entry: like [`Plan`], but the id has no default.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanEntry {
    id: String,
    title: String,
    gb: u64,
    days: u32,
    price: String,
    #[serde(default = "default_delivery_hours")]
    delivery_hours: u32,
    #[serde(default = "default_order_limit")]
    order_limit: u64,
}

fn plan_list<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<Plan>>, D::Error> {
    let list = Vec::<PlanEntry>::deserialize(d)?;
    Ok(Some(
        list.into_iter()
            .map(|e| Plan {
                id: e.id,
                title: e.title,
                gb: e.gb,
                days: e.days,
                price: e.price,
                delivery_hours: e.delivery_hours,
                order_limit: e.order_limit,
            })
            .collect(),
    ))
}

/// The longest plan id in `[[plans]]`.
pub const PLAN_ID_MAX: usize = 32;

impl Plan {
    /// The plan's traffic in bytes; `None` if it does not fit in a u64.
    pub fn bytes(&self) -> Option<u64> {
        self.gb.checked_mul(BYTES_PER_GB)
    }

    /// Checks the settings; `at` names the plan in errors (`plan`,
    /// `plans[1]`).
    pub(crate) fn check(&self, at: &str) -> Result<(), String> {
        if self.title.trim().is_empty() || self.title.contains('\n') {
            return Err(format!("{at}.title: one line, not empty"));
        }
        if self.gb == 0 || self.days == 0 {
            return Err(format!("{at}: gb and days must be above 0"));
        }
        if self.bytes().is_none() {
            return Err(format!("{at}.gb: at most {}", u64::MAX / BYTES_PER_GB));
        }
        if units(&self.price, TOKEN_DECIMALS).map_err(|e| format!("{at}.price: {e}"))? == 0 {
            return Err(format!("{at}.price: must be above 0"));
        }
        if self.delivery_hours == 0 || self.delivery_hours > 24 * 7 {
            return Err(format!("{at}.delivery_hours: 1 to 168"));
        }
        if self.order_limit > ORDER_LIMIT_MAX {
            return Err(format!(
                "{at}.order_limit: 0 (no limit) to {ORDER_LIMIT_MAX}"
            ));
        }
        Ok(())
    }
}

/// `[plan].id`: letters, digits and `-`, as before `[[plans]]`, so an
/// earlier sulam.toml still reads.
fn check_legacy_id(id: &str) -> Result<(), String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("plan.id: letters, digits and - only".into());
    }
    Ok(())
}

/// A `[[plans]]` id: 1 to [`PLAN_ID_MAX`] of `a`–`z`, `0`–`9` and `-`. It
/// goes into the control server's pages and forms, and names the plan in
/// the install state for good.
pub(crate) fn check_plan_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= PLAN_ID_MAX
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(format!("{id:?}: 1 to {PLAN_ID_MAX} of a-z, 0-9 and - only"))
    }
}

/// `[release]`: how step 1 reads the release record in Zikaron
/// (docs/design/release.md, "How the installer checks a release").
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    /// JSON-RPC nodes of the chain the record is on, at least two, from
    /// different providers: zikaron reads the chain from both and needs
    /// them to agree. Empty: Zikaron's built-in nodes. They learn this
    /// server's IP and the root it looks up. They may carry an access key:
    /// never printed.
    #[serde(default)]
    pub rpc_urls: Vec<String>,
}

/// Settings written into the control server's config (step 10).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    /// JSON-RPC endpoints of the install's network, tried in order. The
    /// control server reads the token's `Transfer` logs to each order's budget
    /// address through them, to screen every payer
    /// (docs/design/control.md#sanctions-list); Eravon does not share its
    /// own. Asked at a prompt when absent. They may carry an access key:
    /// never printed. None at all: every paid order waits for the operator.
    #[serde(default)]
    pub rpc_urls: Vec<String>,
    /// No longer used: the list is fetched daily to a path the installer
    /// sets itself (`paths::SANCTIONS_LIST`). Still read, so a sulam.toml
    /// from an earlier install parses on a rerun; step 10 says it is ignored.
    #[serde(default)]
    pub sanctions_list: Option<PathBuf>,
}

/// An `http://` or `https://` URL. The error never repeats the URL: it may
/// carry an access key.
pub fn check_rpc_url(u: &str) -> Result<(), String> {
    let rest = u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("http://"))
        .ok_or("not an http:// or https:// URL")?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || u.chars().any(char::is_whitespace) {
        return Err("not a URL with a host".into());
    }
    Ok(())
}

/// The most characters of `[server] name`; the control server checks the
/// same (server/control/src/config.rs `NAME_MAX`).
pub const NAME_MAX: usize = 60;

/// `[server] name`: one line of 1 to [`NAME_MAX`] characters, no control
/// characters, not only spaces.
pub fn check_name(n: &str) -> Result<(), String> {
    if n.trim().is_empty() || n.chars().count() > NAME_MAX || n.chars().any(char::is_control) {
        return Err(format!(
            "server.name: one line of 1 to {NAME_MAX} characters, no control characters"
        ));
    }
    Ok(())
}

/// An Ethereum address: `0x` and 40 hex digits.
pub fn check_address(a: &str) -> Result<(), String> {
    let ok = a.len() == 42 && a.starts_with("0x") && a[2..].bytes().all(|b| b.is_ascii_hexdigit());
    if ok {
        Ok(())
    } else {
        Err(format!("{a:?} is not an address (0x and 40 hex digits)"))
    }
}

/// An address from `sulam.toml`, named by its `field`: says whether it is
/// empty, still the example's `FILL_IN_…` placeholder (to be replaced with
/// `what`), or not an address.
pub fn check_address_field(field: &str, a: &str, what: &str) -> Result<(), String> {
    if a.trim().is_empty() {
        return Err(format!(
            "{field} is empty: put an address (0x and 40 hex digits) there."
        ));
    }
    if a.starts_with("FILL_IN_") {
        return Err(format!(
            "{field} is still the placeholder {a}: replace it with {what}."
        ));
    }
    check_address(a).map_err(|e| format!("{field}: {e}"))
}

/// What a `FILL_IN_…` address is replaced with when nothing more is known.
pub const AN_ADDRESS: &str = "an address (0x and 40 hex digits)";

/// A decimal amount (`"12.5"`) in units of 10^-`decimals`.
pub fn units(text: &str, decimals: u32) -> Result<u128, String> {
    let t = text.trim();
    let (whole, frac) = t.split_once('.').unwrap_or((t, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(frac) || t.ends_with('.') {
        return Err(format!("{text:?} is not a decimal amount"));
    }
    if frac.len() > decimals as usize {
        return Err(format!("{text:?} has more than {decimals} decimals"));
    }
    let too_large = || format!("{text:?} is too large");
    let w: u128 = whole.parse().map_err(|_| too_large())?;
    let f: u128 = if frac.is_empty() {
        0
    } else {
        frac.parse::<u128>().map_err(|_| too_large())? * 10u128.pow(decimals - frac.len() as u32)
    };
    w.checked_mul(10u128.pow(decimals))
        .and_then(|x| x.checked_add(f))
        .ok_or_else(too_large)
}

/// `units` back to a decimal text, trailing zeros dropped.
pub fn decimal(amount: u128, decimals: u32) -> String {
    let scale = 10u128.pow(decimals);
    let (w, f) = (amount / scale, amount % scale);
    if f == 0 {
        return w.to_string();
    }
    let frac = format!("{f:0width$}", width = decimals as usize);
    format!("{w}.{}", frac.trim_end_matches('0'))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    /// The service's name, shown in the header of the buyer pages. Written
    /// into the control server's config (step 10). Absent: the pages show
    /// the domain.
    pub name: Option<String>,
    /// The operator's domain for the dashboard.
    pub domain: Option<String>,
    /// The server's public address, when its interfaces don't show it.
    pub public_ip: Option<IpAddr>,
    /// The shop's own address on this server: the control server's 8443/tcp
    /// and step 3's port 80 listen only there. See [`Node::ip`].
    pub ip: Option<IpAddr>,
}

/// Checks an address the shop or the node listens on (`at` names it).
fn check_listen_ip(at: &str, ip: IpAddr) -> Result<(), String> {
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return Err(format!(
            "{at} {ip}: give one public address of this server, not a loopback, \
             wildcard or multicast one"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Acme {
    /// `production` (default), `staging`, or an ACME directory URL.
    pub directory: Option<String>,
    /// The operator agrees to Let's Encrypt's Subscriber Agreement
    /// (https://letsencrypt.org/repository/). Without it, step 3 asks on a
    /// terminal, and stops where there is none.
    pub accept_terms: Option<bool>,
}

/// `[eravon]`: step 1's question when a newer Eravon upgrades an existing
/// seller home for good (docs/design/eravon.md, "Moving to 0.1.5"), and
/// whether Eravon may ask Galeed's log index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Eravon {
    /// The operator agrees to the one-way upgrade of the data root. Without
    /// it, step 1 asks on a terminal, and stops where there is none.
    pub upgrade: Option<bool>,
    /// `false`: Eravon does not look up logs at logs.galeed.xyz
    /// (`seller/log_index.rs`). Unset or `true`: Eravon's default, which does.
    pub log_index: Option<bool>,
    /// The operator's own log services, asked beside Galeed's, or alone with
    /// `log_index = false`. They may carry an access token: only scheme and
    /// host are ever printed.
    #[serde(default)]
    pub log_index_urls: Vec<String>,
}

/// A log service's URL, read as Eravon reads it (v0.1.7
/// vendor/zikaron-crates/crates/zikaron-net/src/lib.rs `read_address`).
#[derive(Debug, PartialEq, Eq)]
pub struct LogService {
    host: String,
    port: u16,
}

impl LogService {
    /// The error never repeats the URL.
    pub fn read(u: &str) -> Result<LogService, String> {
        if u.is_empty() || !u.chars().all(|c| c.is_ascii_graphic()) {
            return Err("empty, or with a space or a character a URL cannot hold".into());
        }
        let (tls, rest) = match u.split_once("://") {
            Some((s, rest)) if s.eq_ignore_ascii_case("https") => (true, rest),
            Some((s, rest)) if s.eq_ignore_ascii_case("http") => (false, rest),
            _ => return Err("not an https:// URL".into()),
        };
        if rest.contains('#') {
            return Err(
                "it has a part after \"#\", which is never sent: take that part out".into(),
            );
        }
        let authority = rest.split(['/', '?']).next().unwrap_or("");
        if authority.contains('@') {
            return Err(
                "it has a name or password before the host, which Eravon does not \
                        take: use an address that holds the token in its path"
                    .into(),
            );
        }
        let bad = || "not a URL with a host".to_string();
        let v6 = authority.find(']').map(|i| i + 1);
        let (host, port) = match authority[v6.unwrap_or(0)..].find(':') {
            Some(i) => {
                let i = i + v6.unwrap_or(0);
                (
                    &authority[..i],
                    authority[i + 1..].parse().map_err(|_| bad())?,
                )
            }
            None => (authority, if tls { 443 } else { 80 }),
        };
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let ip: Option<IpAddr> = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            Some(h) => Some(IpAddr::V6(h.parse().map_err(|_| bad())?)),
            None if host.is_empty()
                || !host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)) =>
            {
                return Err(bad());
            }
            None => host.parse().ok(),
        };
        if !tls && host != "localhost" && !ip.is_some_and(|i| i.is_loopback()) {
            return Err(
                "http:// is taken only for a service on this server (127.0.0.1, ::1 or \
                        localhost): use https://, as anyone on the way could read and change \
                        the answers"
                    .into(),
            );
        }
        Ok(LogService { host, port })
    }
}

impl Eravon {
    fn check(&self) -> Result<(), String> {
        let mut seen: Vec<LogService> = Vec::new();
        for (i, u) in self.log_index_urls.iter().enumerate() {
            let at = |e: String| format!("eravon.log_index_urls, entry {}: {e}", i + 1);
            let s = LogService::read(u).map_err(at)?;
            if s.host == "logs.galeed.xyz" {
                return Err(at(
                    "logs.galeed.xyz is Eravon's default and needs no entry: take it out, and \
                     turn it on or off with eravon.log_index"
                        .into(),
                ));
            }
            // Eravon takes one off its list by scheme, host and port.
            if seen.contains(&s) {
                return Err(at(
                    "a second one on the same host and port: Eravon tells them apart by host \
                     only, so keep one"
                        .into(),
                ));
            }
            seen.push(s);
        }
        Ok(())
    }
}

/// Why sulam.toml did not parse. The TOML reader quotes the line, and one
/// with a URL can hold an access token: then only its number is said.
fn unread(text: &str, e: &toml::de::Error) -> String {
    let said = e.to_string();
    if !said.to_ascii_lowercase().contains("http") {
        return said;
    }
    let line = e.span().and_then(|s| text.get(..s.start)).map_or_else(
        || "one line".into(),
        |t| format!("line {}", t.matches('\n').count() + 1),
    );
    format!(
        "{line} does not read as TOML, or holds a key or a value Sulam does not know. The line \
         is not shown, as a URL in it may hold an access token"
    )
}

/// Denial-of-service limits in Sulam's nftables table. They keep no history:
/// see `system/nft.rs`.
///
/// The defaults are meant never to touch a real buyer. One address can stand
/// for many people (a household, carrier-grade NAT), a browser opens dozens
/// of connections at once, and VLESS without multiplexing opens one TCP
/// connection per proxied connection. So: 512 open connections to 443/tcp
/// per source, and 512 more to the shop's 8443/tcp, which a single flooding
/// host reaches quickly but several busy users behind one address do not;
/// and 50 new TCP connections per second per source with a burst of 200,
/// enough for page loads, while cutting a SYN flood from one source. Floods
/// from spoofed addresses are left to the kernel's SYN cookies, which
/// per-source limits cannot replace.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// New TCP connections (SYN) per second per source address; 0 = no limit.
    pub syn_per_second: u32,
    /// Packets allowed in a burst above `syn_per_second`.
    pub syn_burst: u32,
    /// Open connections per source address to 443/tcp, and separately to the
    /// shop's 8443/tcp; 0 = no limit.
    pub connections_per_source: u32,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            syn_per_second: 50,
            syn_burst: 200,
            connections_per_source: 512,
        }
    }
}

impl Limits {
    fn check(&self) -> Result<(), String> {
        if self.syn_per_second > 0 && self.syn_burst == 0 {
            return Err("limits.syn_burst must be at least 1 when syn_per_second is set".into());
        }
        if self.syn_per_second > 1_000_000 || self.connections_per_source > 1_000_000 {
            return Err("limits: values above 1000000 are not limits".into());
        }
        Ok(())
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let c: Config = toml::from_str(text).map_err(|e| unread(text, &e))?;
        if let Some(n) = &c.server.name {
            check_name(n)?;
        }
        c.limits.check()?;
        c.eravon.check()?;
        c.check_plans()?;
        c.vault.allowance_units()?;
        if let Some(t) = &c.funding.min_eth {
            units(t, 18).map_err(|e| format!("funding.min_eth: {e}"))?;
        }
        c.funding.min_token_units(&c.vault)?;
        let lists = [
            ("donations", &c.split.donations, AN_ADDRESS),
            (
                "contributors",
                &c.split.contributors,
                "your own wallet's address",
            ),
        ];
        for (list, shares, what) in lists {
            for (i, s) in shares.iter().enumerate() {
                let field = format!("split.{list}[{}].address", i + 1);
                check_address_field(&field, &s.address, what)?;
                if s.bps == 0 || s.bps > 10_000 {
                    return Err(format!("split: {}: bps must be 1 to 10000", s.address));
                }
            }
        }
        if let Some(a) = &c.split.address {
            check_address_field("split.address", a, AN_ADDRESS)?;
        }
        if let Some(u) = &c.split.rpc_url
            && !(u.starts_with("https://") || u.starts_with("http://"))
        {
            // The URL may carry an access key: it is not repeated.
            return Err("split.rpc_url: not an http:// or https:// URL".into());
        }
        c.split.payout_threshold_units()?;
        for (i, j) in c.judges.iter().enumerate() {
            j.check(i + 1)?;
        }
        for u in &c.control.rpc_urls {
            check_rpc_url(u).map_err(|e| format!("control.rpc_urls: {e}"))?;
        }
        for u in &c.release.rpc_urls {
            check_rpc_url(u).map_err(|e| format!("release.rpc_urls: {e}"))?;
        }
        if c.release.rpc_urls.len() == 1 {
            return Err(
                "release.rpc_urls: give at least two nodes, from different providers, \
                        or none for Zikaron's built-in ones"
                    .into(),
            );
        }
        crate::nodesite::check_static(&c.node)?;
        c.check_ips()?;
        Ok(c)
    }

    /// `[server] ip` and `[node] ip`: real addresses, not the same one, and
    /// `[server] ip` not with `public_ip` (that one names an address the
    /// server does not have, behind 1:1 NAT; `ip` must be on the server).
    fn check_ips(&self) -> Result<(), String> {
        if let Some(ip) = self.server.ip {
            check_listen_ip("server.ip", ip)?;
            if self.server.public_ip.is_some() {
                return Err("server.ip and server.public_ip are both set: keep one. \
                            public_ip is for a server behind 1:1 NAT; ip is an address \
                            on this server that the shop listens on"
                    .into());
            }
        }
        if let Some(ip) = self.node.ip {
            check_listen_ip("node.ip", ip)?;
            if self.server.ip == Some(ip) {
                return Err(format!(
                    "server.ip and node.ip are both {ip}: the shop and the node need \
                     separate addresses (docs/design/node.md, \"Shop and nodes on \
                     separate IPs\")"
                ));
            }
        }
        Ok(())
    }

    /// The plans of step 9, in file order: `[[plans]]`, or else the single
    /// `[plan]`. None of them: no plan, and Sulam has no default one.
    /// `plans = []` is no plan for sale: `sulam plan retire --last` writes
    /// it (docs/design/plans.md).
    pub fn plans(&self) -> Vec<Plan> {
        match (&self.plans, &self.plan) {
            (Some(list), _) => list.clone(),
            (None, Some(p)) => vec![p.clone()],
            (None, None) => Vec::new(),
        }
    }

    /// Whether the file says which plans to sell: `[[plans]]` (also
    /// `plans = []`) or `[plan]`. Without either, step 9 stops: Sulam sets
    /// no plan or price for the operator.
    pub fn lists_plans(&self) -> bool {
        self.plans.is_some() || self.plan.is_some()
    }

    /// The id an install state from before `[[plans]]` gives its one
    /// published plan: `[plan].id`, which is `p100` unless set (also when
    /// the file now has `[[plans]]` instead).
    pub fn legacy_plan_id(&self) -> String {
        self.plan
            .as_ref()
            .map_or_else(|| LEGACY_PLAN_ID.into(), |p| p.id.clone())
    }

    fn check_plans(&self) -> Result<(), String> {
        match (&self.plan, &self.plans) {
            (Some(_), Some(_)) => Err(
                "[plan] and [[plans]] are both set: keep one. [plan] is the older form \
                 for a single plan; move it into [[plans]] with its id."
                    .into(),
            ),
            (Some(p), None) => {
                check_legacy_id(&p.id)?;
                p.check("plan")
            }
            (None, Some(list)) => {
                // An empty list is no plan for sale (`sulam plan retire
                // --last`); the published plans stay known, not for sale.
                let mut ids = std::collections::BTreeSet::new();
                for (i, p) in list.iter().enumerate() {
                    check_plan_id(&p.id).map_err(|e| format!("plans[{i}].id: {e}"))?;
                    if !ids.insert(p.id.as_str()) {
                        return Err(format!("plans[{i}].id: {:?} is used twice", p.id));
                    }
                    p.check(&format!("plans[{i}]"))?;
                }
                Ok(())
            }
            (None, None) => Ok(()),
        }
    }

    /// Reads `path`, or gives the defaults when there is no config file.
    pub fn load(path: Option<&Path>) -> Result<Config, String> {
        let Some(path) = path else {
            return Ok(Config::default());
        };
        let text =
            fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(Config::parse(""), Ok(Config::default()));
        assert_eq!(Config::load(None), Ok(Config::default()));
    }

    #[test]
    fn reads_every_key() {
        let c = Config::parse(
            "[server]\ndomain = \"vpn.example.com\"\npublic_ip = \"203.0.113.7\"\n\
             [acme]\ndirectory = \"staging\"\n",
        )
        .unwrap();
        assert_eq!(c.server.domain.as_deref(), Some("vpn.example.com"));
        assert_eq!(c.server.public_ip, Some("203.0.113.7".parse().unwrap()));
        assert_eq!(c.acme.directory.as_deref(), Some("staging"));
        assert_eq!(c.acme.accept_terms, None);
        let c = Config::parse("[acme]\naccept_terms = true\n").unwrap();
        assert_eq!(c.acme.accept_terms, Some(true));
        assert_eq!(Config::default().eravon.upgrade, None);
        let c = Config::parse("[eravon]\nupgrade = true\n").unwrap();
        assert_eq!(c.eravon.upgrade, Some(true));
        assert!(Config::parse("[eravon]\nupgrade = \"yes\"\n").is_err());
        assert!(Config::parse("[eravon]\nupgrad = true\n").is_err());
        assert!(Config::parse("[acme]\naccept_terms = \"yes\"\n").is_err());
    }

    #[test]
    fn release_rpc_urls_are_two_or_more_urls_and_never_repeated() {
        assert!(Config::parse("").unwrap().release.rpc_urls.is_empty());
        let c = Config::parse(
            "[release]\nrpc_urls = [\"https://a.example/k1\", \"https://b.example\"]\n",
        )
        .unwrap();
        assert_eq!(c.release.rpc_urls.len(), 2);
        let e =
            Config::parse("[release]\nrpc_urls = [\"https://a.example/secret\"]\n").unwrap_err();
        assert!(e.contains("at least two"), "{e}");
        assert!(!e.contains("secret"), "{e}");
        let e = Config::parse(
            "[release]\nrpc_urls = [\"https://a.example\", \"ftp://b.example/secret\"]\n",
        )
        .unwrap_err();
        assert!(e.starts_with("release.rpc_urls:"), "{e}");
        assert!(!e.contains("secret"), "{e}");
        assert!(Config::parse("[release]\nrpc = []\n").is_err());
    }

    #[test]
    fn limits_have_defaults_and_can_be_set_or_turned_off() {
        assert_eq!(Config::parse("").unwrap().limits, Limits::default());
        let c =
            Config::parse("[limits]\nsyn_per_second = 0\nconnections_per_source = 64\n").unwrap();
        assert_eq!(
            c.limits,
            Limits {
                syn_per_second: 0,
                syn_burst: 200,
                connections_per_source: 64
            }
        );
        assert!(Config::parse("[limits]\nsyn_burst = 0\n").is_err());
        assert!(Config::parse("[limits]\nconnections_per_source = -1\n").is_err());
        assert!(Config::parse("[limits]\nsyn_per_second = 2000000\n").is_err());
        assert!(Config::parse("[limits]\nper_ip_log = true\n").is_err());
    }

    /// An address that is empty, still a placeholder or not an address
    /// names its entry in sulam.toml.
    #[test]
    fn a_bad_address_names_its_field() {
        const A: &str = "0x1111111111111111111111111111111111111111";
        const B: &str = "0x2222222222222222222222222222222222222222";
        let split = |contributors: &str| {
            format!(
                "[[split.donations]]\naddress = \"{A}\"\nbps = 300\n\
                 [[split.contributors]]\naddress = \"{B}\"\nbps = 4850\n\
                 [[split.contributors]]\naddress = \"{contributors}\"\nbps = 4850\n"
            )
        };
        assert!(Config::parse(&split(A)).is_ok());

        // Empty.
        assert_eq!(
            Config::parse(&split("")).unwrap_err(),
            "split.contributors[2].address is empty: put an address (0x and 40 hex digits) there."
        );
        // The example's placeholder.
        assert_eq!(
            Config::parse(&split("FILL_IN_YOUR_WALLET")).unwrap_err(),
            "split.contributors[2].address is still the placeholder FILL_IN_YOUR_WALLET: \
             replace it with your own wallet's address."
        );
        // Anything else.
        assert_eq!(
            Config::parse(&split("0x12")).unwrap_err(),
            "split.contributors[2].address: \"0x12\" is not an address (0x and 40 hex digits)"
        );

        let e =
            Config::parse("[[split.donations]]\naddress = \"FILL_IN_X\"\nbps = 300\n").unwrap_err();
        assert_eq!(
            e,
            "split.donations[1].address is still the placeholder FILL_IN_X: \
             replace it with an address (0x and 40 hex digits)."
        );
        let e = Config::parse("[split]\naddress = \"\"\n").unwrap_err();
        assert!(e.starts_with("split.address is empty:"), "{e}");

        let judges = |second: &str| {
            format!(
                "[[judges]]\naddress = \"{A}\"\nlabel = \"J\"\n\
                 [[judges]]\n{second}\nlabel = \"K\"\n"
            )
        };
        assert!(Config::parse(&judges(&format!("guild = \"galeed:guild:1:{B}\""))).is_ok());
        assert_eq!(
            Config::parse(&judges("address = \"FILL_IN_JUDGE_ADDRESS\"")).unwrap_err(),
            "judges[2].address is still the placeholder FILL_IN_JUDGE_ADDRESS: \
             replace it with the judge's address."
        );
        assert_eq!(
            Config::parse(&judges("address = \"\"")).unwrap_err(),
            "judges[2].address is empty: put an address (0x and 40 hex digits) there."
        );
        let e = Config::parse(&judges("guild = \"galeed:guild:1:0x12\"")).unwrap_err();
        assert_eq!(
            e,
            "judges[2].guild: \"0x12\" is not an address (0x and 40 hex digits)"
        );
        let e = Config::parse(&judges("guild = \"FILL_IN_GUILD\"")).unwrap_err();
        assert!(e.starts_with("judges[2].guild: "), "{e}");
    }

    #[test]
    fn min_token_and_the_older_min_usdc() {
        let c = Config::parse("[funding]\nmin_token = \"10\"\n").unwrap();
        assert_eq!(c.funding.min_token_units(&c.vault), Ok(10_000_000));
        // A sulam.toml from before --token still reads.
        let c = Config::parse("[funding]\nmin_usdc = \"12.5\"\n").unwrap();
        assert_eq!(c.funding.min_token_units(&c.vault), Ok(12_500_000));
        let e = Config::parse("[funding]\nmin_token = \"10\"\nmin_usdc = \"10\"\n").unwrap_err();
        assert!(e.contains("min_token and min_usdc"), "{e}");
        let e = Config::parse("[funding]\nmin_token = \"x\"\n").unwrap_err();
        assert!(e.starts_with("funding.min_token:"), "{e}");
    }

    #[test]
    fn seller_sections_have_defaults() {
        let c = Config::parse("").unwrap();
        assert!(c.install.confirm_transactions);
        // No plan, and no default one (docs/design/installer.md, step 9).
        assert!(c.plans().is_empty() && !c.lists_plans());
        assert_eq!(c.vault.allowance_units(), Ok(25_000_000));
        assert_eq!(c.funding.min_token_units(&c.vault), Ok(25_000_000));
        assert_eq!(
            c.funding.min_wei(Network::Sepolia),
            Ok(50_000_000_000_000_000)
        );
        assert!(c.judges.is_empty() && c.split.donations.is_empty());
    }

    #[test]
    fn reads_the_seller_sections() {
        let c = Config::parse(
            r#"
[install]
confirm_transactions = false
[split]
donations = [{ address = "0x00000000000000000000000000000000000000d1", bps = 300 }]
contributors = [{ address = "0x00000000000000000000000000000000000000c1", bps = 9700, label = "me" }]
address = "0x00000000000000000000000000000000000000e1"
rpc_url = "https://sepolia.example/key"
[[judges]]
address = "0x00000000000000000000000000000000000000a1"
label = "J"
[[judges]]
guild = "galeed:guild:1:0x00000000000000000000000000000000000000A2"
label = "G"
[plan]
title = "100 GB / 30 days"
gb = 100
days = 30
price = "7.5"
"#,
        )
        .unwrap();
        assert!(!c.install.confirm_transactions);
        assert_eq!(c.split.donations[0].bps, 300);
        assert_eq!(
            c.split.address.as_deref(),
            Some("0x00000000000000000000000000000000000000e1")
        );
        assert_eq!(
            c.split.rpc_url.as_deref(),
            Some("https://sepolia.example/key")
        );
        assert_eq!(c.judges[0].candidate().unwrap().1, "judge");
        assert_eq!(c.judges[1].candidate().unwrap().1, "guild");
        assert_eq!(
            c.judges[1].cand_address().unwrap(),
            "0x00000000000000000000000000000000000000a2"
        );
        assert_eq!(c.plans()[0].price, "7.5");
        assert_eq!(c.plans()[0].title, "100 GB / 30 days");
        // docs/design/split.md, "Payout": 50 of the token unless set.
        assert_eq!(c.split.payout_threshold_units(), Ok(50_000_000));
        let p = Config::parse("[split]\npayout_threshold = \"12.5\"\n").unwrap();
        assert_eq!(p.split.payout_threshold_units(), Ok(12_500_000));
        for bad in [
            "[split]\npayout_threshold = \"0\"\n",
            "[split]\npayout_threshold = \"1.0000001\"\n",
            "[[judges]]\nlabel = \"x\"\n",
            "[[judges]]\naddress = \"0x1\"\nlabel = \"x\"\n",
            "[split]\ndonations = [{ address = \"0xzz\", bps = 1 }]\n",
            "[split]\naddress = \"0x12\"\n",
            "[split]\nrpc_url = \"sepolia.example\"\n",
            "[plan]\nprice = \"0\"\n",
            // No default plan: [plan] needs its title, gb, days and price.
            "[plan]\nprice = \"7.5\"\n",
            // G5: the confirmation window is not a setting.
            "[plan]\nconfirmation_days = 1\n",
            "[vault]\nallowance = \"1.0000001\"\n",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_service_name_is_optional_and_one_line() {
        assert_eq!(Config::parse("").unwrap().server.name, None);
        let c = Config::parse("[server]\nname = \"夜行机场\"\n").unwrap();
        assert_eq!(c.server.name.as_deref(), Some("夜行机场"));
        for bad in [
            "[server]\nname = \"\"\n",
            "[server]\nname = \"  \"\n",
            "[server]\nname = \"a\\nb\"\n",
        ] {
            assert!(
                Config::parse(bad).unwrap_err().starts_with("server.name"),
                "{bad}"
            );
        }
        let long = format!("[server]\nname = \"{}\"\n", "x".repeat(NAME_MAX + 1));
        assert!(Config::parse(&long).is_err());
    }

    #[test]
    fn own_log_services_are_checked_and_never_repeated() {
        let read = |urls: &str| Config::parse(&format!("[eravon]\nlog_index_urls = {urls}\n"));
        assert!(Config::default().eravon.log_index_urls.is_empty());
        for ok in [
            "[]",
            r#"["https://a.example/TOKEN"]"#,
            r#"["https://a.example/TOKEN?x=1", "https://a.example:8443/TOKEN", "HTTPS://b.example"]"#,
            r#"["http://127.0.0.1:8080/x", "http://localhost", "http://[::1]:9/x", "http://127.8.0.1"]"#,
        ] {
            assert!(read(ok).is_ok(), "{ok}: {:?}", read(ok).err());
        }
        for (bad, says) in [
            (r#"[""]"#, "empty"),
            (r#"["https://a.example/TOKEN x"]"#, "a space"),
            (r#"["ftp://a.example/TOKEN"]"#, "not an https"),
            (r#"["a.example/TOKEN"]"#, "not an https"),
            (r#"["https:///TOKEN"]"#, "a host"),
            (r#"["https://a.example:TOKEN/x"]"#, "a host"),
            (r#"["https://[::1/TOKEN"]"#, "a host"),
            (r#"["http://a.example/TOKEN"]"#, "use https://"),
            (r#"["http://10.0.0.1/TOKEN"]"#, "use https://"),
            (r#"["http://127.0.0.1.a.example/TOKEN"]"#, "use https://"),
            (r#"["https://me:TOKEN@a.example/x"]"#, "in its path"),
            (r#"["https://a.example/x#TOKEN"]"#, "take that part out"),
            (r#"["https://logs.galeed.xyz/sepolia"]"#, "eravon.log_index"),
            (
                r#"["https://Logs.Galeed.xyz.:443/TOKEN"]"#,
                "eravon.log_index",
            ),
            (
                r#"["https://a.example/TOKEN", "https://a.example/TOKEN/"]"#,
                "entry 2",
            ),
            (
                r#"["https://a.example/TOKEN", "https://A.example:443/other"]"#,
                "keep one",
            ),
            // Not even the TOML reader's own words quote it.
            (r#""https://a.example/TOKEN""#, "line 2 "),
            (r#"["https://a.example/TOKEN" x]"#, "line 2 "),
            (r#"["https://a.example/TOKEN"#, "line 2 "),
        ] {
            let e = read(bad).unwrap_err();
            assert!(e.contains(says) && !e.contains("TOKEN"), "{bad}: {e}");
        }
        let e = Config::parse("[eravon]\nlog_index_url = [\"https://a.example/TOKEN\"]\n");
        assert!(!e.clone().unwrap_err().contains("TOKEN"), "{e:?}");
        // A line without a URL is still quoted.
        let e = Config::parse("[eravon]\nlog_indx = true\n").unwrap_err();
        assert!(e.contains("log_indx = true"), "{e}");
    }

    #[test]
    fn rpc_urls_are_checked_and_never_repeated() {
        let c = Config::parse(
            "[control]\nrpc_urls = [\"https://sepolia.example/v3/KEY\", \"http://127.0.0.1:8545\"]\n",
        )
        .unwrap();
        assert_eq!(c.control.rpc_urls.len(), 2);
        assert!(Config::parse("").unwrap().control.rpc_urls.is_empty());
        for bad in [
            "[control]\nrpc_urls = [\"sepolia.example/KEY\"]\n",
            "[control]\nrpc_urls = [\"https:///KEY\"]\n",
            "[control]\nrpc_urls = [\"https://a b/KEY\"]\n",
            "[control]\nrpc_urls = \"https://sepolia.example/KEY\"\n",
        ] {
            let e = Config::parse(bad).unwrap_err();
            assert!(!e.contains("KEY") || e.contains("invalid type"), "{e}");
        }
        assert!(
            Config::parse("[control]\nrpc_urls = [\"ftp://x/KEY\"]\n")
                .unwrap_err()
                .starts_with("control.rpc_urls")
        );
    }

    #[test]
    fn the_old_sanctions_list_key_still_parses() {
        // A sulam.toml from an earlier install (AGENTS.md "Do" 6): read,
        // then ignored by step 10.
        let c = Config::parse("[control]\nsanctions_list = \"/etc/sulam/control/sanctions.txt\"\n")
            .unwrap();
        assert_eq!(
            c.control.sanctions_list.as_deref(),
            Some(Path::new("/etc/sulam/control/sanctions.txt"))
        );
    }

    #[test]
    fn a_gb_is_1024_cubed_bytes() {
        let plan =
            |gb: u64| format!("[plan]\ntitle = \"t\"\ngb = {gb}\ndays = 30\nprice = \"5\"\n");
        let c = Config::parse(&plan(100)).unwrap();
        assert_eq!(c.plans()[0].bytes(), Some(107_374_182_400));
        let max = u64::MAX / BYTES_PER_GB;
        assert!(Config::parse(&plan(max)).is_ok());
        let err = Config::parse(&plan(max + 1)).unwrap_err();
        assert!(err.contains("plan.gb"), "{err}");
    }

    const TWO_PLANS: &str = r#"
[[plans]]
id = "p100"
title = "100 GB / 30 days"
gb = 100
days = 30
price = "5"
delivery_hours = 1

[[plans]]
id = "p1"
title = "1 GB / 30 days"
gb = 1
days = 30
price = "5"
"#;

    #[test]
    fn reads_several_plans_in_file_order() {
        let c = Config::parse(TWO_PLANS).unwrap();
        let plans = c.plans();
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0], Plan::example());
        assert_eq!(
            plans[1],
            Plan {
                id: "p1".into(),
                title: "1 GB / 30 days".into(),
                gb: 1,
                days: 30,
                price: "5".into(),
                delivery_hours: 1,
                order_limit: ORDER_LIMIT_DEFAULT,
            }
        );
        // An install state from before [[plans]] names its plan p100.
        assert_eq!(c.legacy_plan_id(), "p100");
    }

    #[test]
    fn plan_ids_are_unique_short_and_plain() {
        let e = Config::parse(&TWO_PLANS.replace("\"p1\"", "\"p100\"")).unwrap_err();
        assert!(e.contains("plans[1].id") && e.contains("used twice"), "{e}");
        for bad in ["P1", "p_1", "p 1", "", "plan/1", &"a".repeat(33)] {
            let e = Config::parse(&TWO_PLANS.replace("\"p1\"", &format!("{bad:?}"))).unwrap_err();
            assert!(e.starts_with("plans[1].id"), "{bad}: {e}");
        }
        assert!(
            Config::parse(&TWO_PLANS.replace("\"p1\"", &format!("{:?}", "a".repeat(32)))).is_ok()
        );
        // id, title, gb, days and price have no default in [[plans]];
        // delivery_hours does (1).
        let one = "[[plans]]\nid = \"p1\"\ntitle = \"t\"\ngb = 1\ndays = 30\nprice = \"1\"\n";
        assert_eq!(Config::parse(one).unwrap().plans()[0].delivery_hours, 1);
        for key in ["id", "title", "gb", "days", "price"] {
            let text: String = one
                .lines()
                .filter(|l| !l.starts_with(&format!("{key} =")))
                .map(|l| format!("{l}\n"))
                .collect();
            let e = Config::parse(&text).unwrap_err();
            assert!(e.contains(&format!("`{key}`")), "{key}: {e}");
        }
        // The same checks as [plan].
        let e = Config::parse(&TWO_PLANS.replace("gb = 1\n", "gb = 0\n")).unwrap_err();
        assert!(e.starts_with("plans[1]"), "{e}");
        for bad in [
            one.replace("price = \"1\"", "price = \"0\""),
            one.replace("title = \"t\"", "title = \" \""),
            format!("{one}delivery_hours = 200\n"),
            format!("{one}confirmation_days = 1\n"),
        ] {
            assert!(Config::parse(&bad).is_err(), "{bad}");
        }
        // `plans = []`: no plan for sale, said on purpose.
        let none = Config::parse("plans = []\n").unwrap();
        assert!(none.plans().is_empty() && none.lists_plans());
    }

    /// The older single plan, every needed key set.
    const SINGLE: &str =
        "[plan]\ntitle = \"100 GB / 30 days\"\ngb = 100\ndays = 30\nprice = \"7\"\n";

    #[test]
    fn each_plan_has_an_order_limit_of_50_unless_set() {
        let one = "[[plans]]\nid = \"p1\"\ntitle = \"t\"\ngb = 1\ndays = 30\nprice = \"1\"\n";
        assert_eq!(Config::parse(one).unwrap().plans()[0].order_limit, 50);
        let set = Config::parse(&format!("{one}order_limit = 7\n")).unwrap();
        assert_eq!(set.plans()[0].order_limit, 7);
        // 0: no limit.
        let off = Config::parse(&format!("{one}order_limit = 0\n")).unwrap();
        assert_eq!(off.plans()[0].order_limit, 0);
        assert_eq!(Config::parse(SINGLE).unwrap().plans()[0].order_limit, 50);
        assert!(Config::parse(&format!("{one}order_limit = {}\n", ORDER_LIMIT_MAX + 1)).is_err());
        assert!(Config::parse(&format!("{one}order_limit = -1\n")).is_err());
        // `sulam plan add --order-limit` is checked the same way.
        let mut p = Plan::example();
        p.order_limit = ORDER_LIMIT_MAX + 1;
        assert!(p.check("plan").unwrap_err().contains("order_limit"));
    }

    #[test]
    fn plan_and_plans_together_are_refused() {
        let e = Config::parse(&format!("{SINGLE}{TWO_PLANS}")).unwrap_err();
        assert!(e.contains("[plan] and [[plans]] are both set"), "{e}");
    }

    #[test]
    fn the_single_plan_still_reads() {
        let c = Config::parse(&format!("{SINGLE}id = \"P100\"\n")).unwrap();
        let plans = c.plans();
        assert_eq!(plans.len(), 1);
        assert_eq!(
            (plans[0].id.as_str(), plans[0].price.as_str()),
            ("P100", "7")
        );
        assert_eq!(plans[0].title, "100 GB / 30 days");
        assert_eq!(c.legacy_plan_id(), "P100");
        assert_eq!(Config::parse("").unwrap().legacy_plan_id(), "p100");
        assert!(
            Config::parse(&format!("{SINGLE}id = \"p_1\"\n"))
                .unwrap_err()
                .starts_with("plan.id")
        );
        // Without an id it is p100, the id of a state from before [[plans]].
        assert_eq!(Config::parse(SINGLE).unwrap().plans()[0].id, "p100");
        for key in ["title", "gb", "days", "price"] {
            let text: String = SINGLE
                .lines()
                .filter(|l| !l.starts_with(&format!("{key} =")))
                .map(|l| format!("{l}\n"))
                .collect();
            let e = Config::parse(&text).unwrap_err();
            assert!(e.contains(&format!("`{key}`")), "{key}: {e}");
        }
    }

    #[test]
    fn amounts() {
        assert_eq!(units("5", 6), Ok(5_000_000));
        assert_eq!(units("0.05", 18), Ok(50_000_000_000_000_000));
        assert_eq!(units("12.5", 6), Ok(12_500_000));
        for bad in ["1.2.3", "", "-1", ".5", "5.", "1e3"] {
            assert!(units(bad, 6).is_err(), "{bad}");
        }
        assert_eq!(decimal(12_500_000, 6), "12.5");
        assert_eq!(decimal(5_000_000, 6), "5");
        assert_eq!(decimal(1, 18), "0.000000000000000001");
    }

    #[test]
    fn the_shop_and_the_node_may_each_name_their_own_address() {
        let c =
            Config::parse("[server]\nip = \"45.77.10.5\"\n[node]\nip = \"2a01:4f8::7\"\n").unwrap();
        assert_eq!(c.server.ip, Some("45.77.10.5".parse().unwrap()));
        assert_eq!(c.node.ip, Some("2a01:4f8::7".parse().unwrap()));
        assert_eq!(Config::parse("").unwrap().node.ip, None);
        for (toml, says) in [
            (
                "[server]\nip = \"45.77.10.5\"\n[node]\nip = \"45.77.10.5\"\n",
                "separate",
            ),
            ("[server]\nip = \"0.0.0.0\"\n", "server.ip 0.0.0.0"),
            ("[node]\nip = \"127.0.0.1\"\n", "node.ip 127.0.0.1"),
            ("[node]\nip = \"::\"\n", "node.ip ::"),
            (
                "[server]\nip = \"45.77.10.5\"\npublic_ip = \"45.77.10.6\"\n",
                "keep one",
            ),
            ("[node]\nip = \"node.example\"\n", "invalid IP address"),
        ] {
            let e = Config::parse(toml).unwrap_err();
            assert!(e.contains(says), "{toml}: {e}");
        }
    }

    #[test]
    fn the_ip_check_answer_is_off_blacklists_or_all() {
        assert_eq!(Config::parse("").unwrap().node.ip_check, None);
        for (v, want) in [
            ("off", IpCheck::Off),
            ("blacklists", IpCheck::Blacklists),
            ("all", IpCheck::All),
        ] {
            let c = Config::parse(&format!("[node]\nip_check = \"{v}\"\n")).unwrap();
            assert_eq!(c.node.ip_check, Some(want), "{v}");
        }
        for bad in ["\"databases\"", "\"ALL\"", "true"] {
            assert!(
                Config::parse(&format!("[node]\nip_check = {bad}\n")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn refuses_unknown_keys_and_bad_addresses() {
        assert!(Config::parse("[server]\ndomian = \"x\"\n").is_err());
        assert!(Config::parse("[server]\npublic_ip = \"1.2.3\"\n").is_err());
        assert!(Config::parse("[sever]\n").is_err());
    }
}
