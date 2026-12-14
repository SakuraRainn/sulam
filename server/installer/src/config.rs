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
//! ```

use std::fs;
use std::net::IpAddr;
use std::path::Path;

use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub server: Server,
    #[serde(default)]
    pub acme: Acme,
    #[serde(default)]
    pub limits: Limits,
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
    fn refuses_unknown_keys_and_bad_addresses() {
        assert!(Config::parse("[server]\ndomian = \"x\"\n").is_err());
        assert!(Config::parse("[server]\npublic_ip = \"1.2.3\"\n").is_err());
        assert!(Config::parse("[sever]\n").is_err());
    }
}
