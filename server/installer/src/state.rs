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
use sulam_core::Network;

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
}

impl Step {
    pub fn number(self) -> u8 {
        match self {
            Step::Download => 1,
            Step::System => 2,
            Step::Tls => 3,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Step::Download => "Download and verify",
            Step::System => "System",
            Step::Tls => "Domain and TLS",
        }
    }

    /// The steps a role runs (docs/design/installer.md, "Setup flow"):
    /// a node stops after step 2 and registers with its control server.
    pub fn for_role(role: Role) -> &'static [Step] {
        match role {
            Role::All | Role::Control => &[Step::Download, Step::System, Step::Tls],
            Role::Node => &[Step::Download, Step::System],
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
    pub version: String,
    /// SHA-256 of the downloaded file, as pinned.
    pub download_sha256: String,
    /// SHA-256 of the installed program (differs when it came out of an archive).
    pub sha256: String,
}

/// The certificate step 3 obtained.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tls {
    pub domain: String,
    /// The ACME directory URL the certificate came from.
    pub directory: String,
    /// Expiry, seconds since the Unix epoch.
    pub not_after: i64,
}

pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub schema: u32,
    role: String,
    network: String,
    /// The `--config` file, as an absolute path, read again on `--resume`.
    pub config: Option<PathBuf>,
    /// The steps done, in the order they finished.
    pub done: Vec<Step>,
    #[serde(default)]
    pub components: BTreeMap<String, Installed>,
    #[serde(default)]
    pub tls: Option<Tls>,
}

impl State {
    pub fn new(role: Role, network: Network, config: Option<PathBuf>) -> State {
        State {
            schema: SCHEMA,
            role: role.name().into(),
            network: network.name().into(),
            config,
            done: Vec::new(),
            components: BTreeMap::new(),
            tls: None,
        }
    }

    pub fn role(&self) -> Role {
        Role::parse(&self.role).expect("checked in load")
    }

    pub fn network(&self) -> Network {
        Network::from_name(&self.network).expect("checked in load")
    }

    pub fn is_done(&self, step: Step) -> bool {
        self.done.contains(&step)
    }

    pub fn mark_done(&mut self, step: Step) {
        if !self.is_done(step) {
            self.done.push(step);
        }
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
        if Role::parse(&state.role).is_none() || Network::from_name(&state.network).is_none() {
            return Err(format!(
                "{} names an unknown role or network",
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
        assert_eq!(
            Step::for_role(Role::All),
            [Step::Download, Step::System, Step::Tls]
        );
        assert_eq!(Step::for_role(Role::Node), [Step::Download, Step::System]);
        assert_eq!(Step::Tls.to_string(), "Step 3 (Domain and TLS)");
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
            },
        );
        s.save(&path).unwrap();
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
