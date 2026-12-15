//! The `--config sulam.toml` file: answers to the installer's questions
//! (docs/design/installer.md, "Setup flow"). Every key is optional.
//!
//! ```toml
//! [server]
//! domain = "vpn.example.com"   # default: <public-ip>.sslip.io, for testing
//! public_ip = "203.0.113.7"    # when the server is behind 1:1 NAT
//!
//! [acme]
//! directory = "production"     # or "staging", or an ACME directory URL
//! accept_terms = true          # agree to Let's Encrypt's Subscriber Agreement
//!
//! [limits]                     # denial-of-service limits in nftables; 0 = off
//! syn_per_second = 50          # new TCP connections per second, per source
//! syn_burst = 200              # ... allowed in a burst above that rate
//! connections_per_source = 512 # open connections to 443/tcp, per source
//!
//! [install]
//! confirm_transactions = true  # false: send steps 6–9's transactions unasked
//!
//! [funding]                    # step 5: what the seller address must hold
//! min_eth = "0.05"             # ETH for gas (default by network, see Funding)
//! min_usdc = "25"              # USDC for judge fees and deposits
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
//! address = "0x…"              # Sepolia only: a split you deployed yourself
//! rpc_url = "https://…"        # Sepolia node for checking it, if Eravon has none
//! payout_threshold = "50"      # USDC: the daily payout runs from this much
//!
//! [vault]
//! allowance = "25"             # step 7: USDC Eravon may draw for deposits
//!
//! [[judges]]                   # step 8: no default; at least one
//! address = "0x…"              # a judge, or
//! guild = "galeed:guild:1:0x…" # a guild
//! label = "…"
//!
//! [plan]                       # step 9: the first plan
//! id = "p100"
//! title = "100 GB / 30 days"
//! gb = 100
//! days = 30
//! price = "5"                  # USDC
//! delivery_hours = 1           # Eravon's delivery window
//!
//! [control]                    # step 10
//! rpc_urls = ["https://…"]     # the chain's JSON-RPC endpoints, for reading
//!                              # who paid each order; asked when absent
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
    pub funding: Funding,
    #[serde(default)]
    pub split: Split,
    #[serde(default)]
    pub vault: Vault,
    #[serde(default)]
    pub judges: Vec<Judge>,
    #[serde(default)]
    pub plan: Plan,
    #[serde(default)]
    pub control: Control,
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
/// The defaults are estimates, not measurements. Setup sends about 2
/// million gas (the split deployment, about 1.1 million for its 4252 bytes
/// of init code, 2453 bytes of runtime code and a few recipients; the vault
/// allowance; posting the plan), and each order about half a million more
/// (opening, delivery, release or refund). The ETH defaults cover setup and
/// roughly the first ten orders: on Sepolia at a few gwei, 0.05 ETH; on OP
/// Mainnet, where gas costs a small fraction of that, 0.002 ETH; on
/// Ethereum mainnet at 10–15 gwei, 0.1 ETH.
///
/// USDC pays judge fees and deposits when cases open, drawn through the
/// vault allowance of step 7; the default is that allowance, so the vault
/// can be used in full. Keep it small: the server's key can spend the vault
/// (docs/design/operations.md, "Keys and signing").
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Funding {
    /// ETH for gas, in ETH (e.g. "0.05"). Default by network.
    pub min_eth: Option<String>,
    /// USDC for fees and deposits, in USDC. Default: `vault.allowance`.
    pub min_usdc: Option<String>,
    /// Seconds between two balance reads.
    pub poll_seconds: u64,
}

impl Default for Funding {
    fn default() -> Funding {
        Funding {
            min_eth: None,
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
            Network::OpMainnet => "0.002",
            Network::EthereumMainnet => "0.1",
        });
        units(text, 18).map_err(|e| format!("funding.min_eth: {e}"))
    }

    /// The USDC needed, in its smallest units.
    pub fn min_usdc_units(&self, vault: &Vault) -> Result<u128, String> {
        match &self.min_usdc {
            Some(t) => units(t, USDC_DECIMALS).map_err(|e| format!("funding.min_usdc: {e}")),
            None => vault.allowance_units(),
        }
    }
}

/// USDC has 6 decimals on every chain Sulam takes
/// (../eravon/crates/eravon-literals/src/constants.rs, settlement tokens).
pub const USDC_DECIMALS: u32 = 6;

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
    /// The upstream maintainers. No default: their addresses are not
    /// confirmed yet (mechanisms.md, "Open").
    #[serde(default)]
    pub donations: Vec<Share>,
    /// The co-owners. Asked at a prompt when absent.
    #[serde(default)]
    pub contributors: Vec<Share>,
    /// A split the operator deployed themselves. Sepolia only, until Eravon
    /// can deploy from the vault (docs/design/installer.md, "Setup flow",
    /// step 6); checked on chain before it is used.
    #[serde(default)]
    pub address: Option<String>,
    /// A Sepolia JSON-RPC endpoint for that check, used only when Eravon's
    /// own node list for Sepolia cannot be read. Never printed.
    #[serde(default)]
    pub rpc_url: Option<String>,
    /// The daily payout (docs/design/split.md, "Payout") calls the split's
    /// `distribute()` and `withdraw()` once it holds this much, in USDC.
    /// Default [`PAYOUT_THRESHOLD`].
    #[serde(default)]
    pub payout_threshold: Option<String>,
}

/// The default payout threshold, in USDC (docs/design/split.md, "Payout").
pub const PAYOUT_THRESHOLD: &str = "50";

impl Split {
    /// The payout threshold in USDC's smallest units.
    pub fn payout_threshold_units(&self) -> Result<u128, String> {
        let t = self.payout_threshold.as_deref().unwrap_or(PAYOUT_THRESHOLD);
        let n = units(t, USDC_DECIMALS).map_err(|e| format!("split.payout_threshold: {e}"))?;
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
    /// The USDC allowance Eravon's logic contract may draw for judge fees
    /// and deposits (`seller-fund-setup --amount`), in USDC.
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
        units(&self.allowance, USDC_DECIMALS).map_err(|e| format!("vault.allowance: {e}"))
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

/// Step 9: the first plan. The confirmation window (3 days) and the refund
/// levels are G5 and not settings.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Plan {
    pub id: String,
    pub title: String,
    /// Traffic, in GB of [`BYTES_PER_GB`] bytes.
    pub gb: u64,
    pub days: u32,
    /// Price in USDC.
    pub price: String,
    /// Eravon's delivery window, in hours (docs/proposal/mechanisms.md:
    /// "Short (proposed: 1 hour), since provisioning is automatic").
    pub delivery_hours: u32,
}

impl Default for Plan {
    fn default() -> Plan {
        Plan {
            id: "p100".into(),
            title: "100 GB / 30 days".into(),
            gb: 100,
            days: 30,
            price: "5".into(),
            delivery_hours: 1,
        }
    }
}

impl Plan {
    /// The plan's traffic in bytes; `None` if it does not fit in a u64.
    pub fn bytes(&self) -> Option<u64> {
        self.gb.checked_mul(BYTES_PER_GB)
    }

    fn check(&self) -> Result<(), String> {
        if self.id.is_empty()
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("plan.id: letters, digits and - only".into());
        }
        if self.title.trim().is_empty() || self.title.contains('\n') {
            return Err("plan.title: one line, not empty".into());
        }
        if self.gb == 0 || self.days == 0 {
            return Err("plan: gb and days must be above 0".into());
        }
        if self.bytes().is_none() {
            return Err(format!("plan.gb: at most {}", u64::MAX / BYTES_PER_GB));
        }
        if units(&self.price, USDC_DECIMALS).map_err(|e| format!("plan.price: {e}"))? == 0 {
            return Err("plan.price: must be above 0".into());
        }
        if self.delivery_hours == 0 || self.delivery_hours > 24 * 7 {
            return Err("plan.delivery_hours: 1 to 168".into());
        }
        Ok(())
    }
}

/// Settings written into the control server's config (step 10).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    /// JSON-RPC endpoints of the install's network, tried in order. The
    /// control server reads the USDC `Transfer` logs to each order's budget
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

/// An Ethereum address: `0x` and 40 hex digits.
pub fn check_address(a: &str) -> Result<(), String> {
    let ok = a.len() == 42 && a.starts_with("0x") && a[2..].bytes().all(|b| b.is_ascii_hexdigit());
    if ok {
        Ok(())
    } else {
        Err(format!("{a:?} is not an address (0x and 40 hex digits)"))
    }
}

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
    /// The operator's domain for the dashboard.
    pub domain: Option<String>,
    /// The server's public address, when its interfaces don't show it.
    pub public_ip: Option<IpAddr>,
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

/// Denial-of-service limits in Sulam's nftables table. They keep no history:
/// see `system/nft.rs`.
///
/// The defaults are meant never to touch a real buyer. One address can stand
/// for many people (a household, carrier-grade NAT), a browser opens dozens
/// of connections at once, and VLESS without multiplexing opens one TCP
/// connection per proxied connection. So: 512 open connections to 443/tcp
/// per source, which a single flooding host reaches quickly but several busy
/// users behind one address do not; and 50 new TCP connections per second
/// per source with a burst of 200, enough for page loads, while cutting a
/// SYN flood from one source. Floods from spoofed addresses are left to the
/// kernel's SYN cookies, which per-source limits cannot replace.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// New TCP connections (SYN) per second per source address; 0 = no limit.
    pub syn_per_second: u32,
    /// Packets allowed in a burst above `syn_per_second`.
    pub syn_burst: u32,
    /// Open connections to 443/tcp per source address; 0 = no limit.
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
        let c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        c.limits.check()?;
        c.plan.check()?;
        c.vault.allowance_units()?;
        if let Some(t) = &c.funding.min_eth {
            units(t, 18).map_err(|e| format!("funding.min_eth: {e}"))?;
        }
        c.funding.min_usdc_units(&c.vault)?;
        for s in c.split.donations.iter().chain(&c.split.contributors) {
            check_address(&s.address).map_err(|e| format!("split: {e}"))?;
            if s.bps == 0 || s.bps > 10_000 {
                return Err(format!("split: {}: bps must be 1 to 10000", s.address));
            }
        }
        if let Some(a) = &c.split.address {
            check_address(a).map_err(|e| format!("split.address: {e}"))?;
        }
        if let Some(u) = &c.split.rpc_url
            && !(u.starts_with("https://") || u.starts_with("http://"))
        {
            // The URL may carry an access key: it is not repeated.
            return Err("split.rpc_url: not an http:// or https:// URL".into());
        }
        c.split.payout_threshold_units()?;
        for j in &c.judges {
            j.candidate()?;
        }
        for u in &c.control.rpc_urls {
            check_rpc_url(u).map_err(|e| format!("control.rpc_urls: {e}"))?;
        }
        Ok(c)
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
        assert!(Config::parse("[acme]\naccept_terms = \"yes\"\n").is_err());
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

    #[test]
    fn seller_sections_have_defaults() {
        let c = Config::parse("").unwrap();
        assert!(c.install.confirm_transactions);
        assert_eq!(c.plan, Plan::default());
        assert_eq!(c.vault.allowance_units(), Ok(25_000_000));
        assert_eq!(c.funding.min_usdc_units(&c.vault), Ok(25_000_000));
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
        assert_eq!(c.plan.price, "7.5");
        assert_eq!(c.plan.title, "100 GB / 30 days");
        // docs/design/split.md, "Payout": 50 USDC unless set.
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
            // G5: the confirmation window is not a setting.
            "[plan]\nconfirmation_days = 1\n",
            "[vault]\nallowance = \"1.0000001\"\n",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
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
        let c = Config::parse("[plan]\ngb = 100\n").unwrap();
        assert_eq!(c.plan.bytes(), Some(107_374_182_400));
        let max = u64::MAX / BYTES_PER_GB;
        assert!(Config::parse(&format!("[plan]\ngb = {max}\n")).is_ok());
        let err = Config::parse(&format!("[plan]\ngb = {}\n", max + 1)).unwrap_err();
        assert!(err.contains("plan.gb"), "{err}");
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
    fn refuses_unknown_keys_and_bad_addresses() {
        assert!(Config::parse("[server]\ndomian = \"x\"\n").is_err());
        assert!(Config::parse("[server]\npublic_ip = \"1.2.3\"\n").is_err());
        assert!(Config::parse("[sever]\n").is_err());
    }
}
