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
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| e.to_string())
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
    }

    #[test]
    fn refuses_unknown_keys_and_bad_addresses() {
        assert!(Config::parse("[server]\ndomian = \"x\"\n").is_err());
        assert!(Config::parse("[server]\npublic_ip = \"1.2.3\"\n").is_err());
        assert!(Config::parse("[sever]\n").is_err());
    }
}
