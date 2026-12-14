//! `state.json` and `counters.json` in `/var/lib/sulam/node`
//! (docs/design/protocol.md#join, "Files").
//!
//! G6: neither file has a field for an address, a destination, a DNS query
//! or a time per connection. `state.json` holds the credentials as the
//! control server sent them (with their secrets), the applied revision and
//! two times about the control server itself: when it was last reached and
//! how far its clock is from ours. `counters.json` holds one running total
//! per credential.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sulam_core::protocol::{Credential, CredentialState};

use crate::fsutil;
use crate::paths::{self, Root};
use crate::util;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StateFile {
    /// The last revision fully applied; the next poll asks `since=<this>`.
    pub applied_rev: u64,
    /// Local Unix time the control server last answered (the 7-day rule).
    pub last_contact: i64,
    /// `server_time - local time` from the last state answer.
    pub clock_offset: i64,
    pub credentials: Vec<Credential>,
}

/// One credential's running totals under the current epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CounterEntry {
    pub up: u64,
    pub down: u64,
    /// Its state when last evaluated.
    pub state: CredentialState,
    /// The credential was removed; its totals are kept so they never go down
    /// under this epoch if it comes back.
    #[serde(default)]
    pub gone: bool,
    /// A removed credential's final totals were accepted by the control
    /// server; it is no longer reported.
    #[serde(default)]
    pub final_reported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counters {
    /// Random ID made when this file is created; it changes only if the
    /// counters are lost (docs/design/protocol.md#messages, "Report").
    pub epoch: String,
    /// The `seq` of the last report built.
    pub seq: u64,
    pub totals: BTreeMap<String, CounterEntry>,
}

impl Counters {
    pub fn new() -> Counters {
        Counters {
            epoch: util::uuid_v4(),
            seq: 0,
            totals: BTreeMap::new(),
        }
    }
}

impl Default for Counters {
    fn default() -> Self {
        Counters::new()
    }
}

/// Loads `state.json`. Missing: an empty state (the first poll asks
/// `since=0`, a full sync). Unreadable: the same, with a warning to log.
pub fn load_state(root: &Root) -> (StateFile, Option<String>) {
    match fsutil::read_opt(&root.path(paths::STATE)) {
        Ok(None) => (StateFile::default(), None),
        Ok(Some(text)) => match serde_json::from_str(&text) {
            Ok(s) => (s, None),
            Err(_) => (
                StateFile::default(),
                Some("state.json is not valid; starting with a full sync".into()),
            ),
        },
        Err(e) => (
            StateFile::default(),
            Some(format!(
                "cannot read state.json ({e}); starting with a full sync"
            )),
        ),
    }
}

pub fn save_state(root: &Root, s: &StateFile) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(s).expect("state serializes");
    fsutil::write_private(&root.path(paths::STATE), &bytes)
        .map_err(|e| format!("cannot write state.json: {e}"))
}

/// Loads `counters.json`. Missing or unreadable: new counters with a new
/// epoch (the control server keeps the use it already counted).
pub fn load_counters(root: &Root) -> (Counters, Option<String>) {
    match fsutil::read_opt(&root.path(paths::COUNTERS)) {
        Ok(None) => (Counters::new(), None),
        Ok(Some(text)) => match serde_json::from_str(&text) {
            Ok(c) => (c, None),
            Err(_) => (
                Counters::new(),
                Some("counters.json is not valid; starting a new epoch".into()),
            ),
        },
        Err(e) => (
            Counters::new(),
            Some(format!(
                "cannot read counters.json ({e}); starting a new epoch"
            )),
        ),
    }
}

pub fn save_counters(root: &Root, c: &Counters) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(c).expect("counters serialize");
    fsutil::write_private(&root.path(paths::COUNTERS), &bytes)
        .map_err(|e| format!("cannot write counters.json: {e}"))
}

/// Deletes the credentials and counters, and the generated configs that
/// hold credentials (removal and `sulam-node leave`).
pub fn wipe(root: &Root) -> Result<(), String> {
    for p in [
        paths::STATE,
        paths::COUNTERS,
        paths::XRAY_CONFIG,
        paths::HYSTERIA_CONFIG,
    ] {
        fsutil::remove(&root.path(p)).map_err(|e| format!("cannot delete {p}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sulam_core::protocol::Secret;

    fn root() -> Root {
        Root::at(std::env::temp_dir().join(format!("sulam-store-{}", util::uuid_v4())))
    }

    #[test]
    fn counters_keep_their_epoch_and_seq() {
        let r = root();
        let (mut c, w) = load_counters(&r);
        assert!(w.is_none());
        c.seq = 41;
        c.totals.insert(
            "id1".into(),
            CounterEntry {
                up: 5,
                down: 7,
                state: CredentialState::Active,
                gone: false,
                final_reported: false,
            },
        );
        save_counters(&r, &c).unwrap();
        let (again, w) = load_counters(&r);
        assert!(w.is_none());
        assert_eq!(again, c);
        // Lost counters: a new epoch.
        std::fs::remove_file(r.path(paths::COUNTERS)).unwrap();
        let (fresh, _) = load_counters(&r);
        assert_ne!(fresh.epoch, c.epoch);
        assert_eq!(fresh.seq, 0);
        // Broken counters: a new epoch, with a warning.
        std::fs::write(r.path(paths::COUNTERS), b"{not json").unwrap();
        let (fresh, w) = load_counters(&r);
        assert_ne!(fresh.epoch, c.epoch);
        assert!(w.is_some());
    }

    #[test]
    fn state_round_trips_and_wipes() {
        let r = root();
        let s = StateFile {
            applied_rev: 42,
            last_contact: 1_765_600_000,
            clock_offset: -3,
            credentials: vec![Credential {
                id: "c1".into(),
                vless_uuid: Secret::new("11111111-1111-4111-8111-111111111111"),
                hy2_password: Secret::new("pw"),
                cap_bytes: 100,
                used_other_bytes: 0,
                expires_at: 1_800_000_000,
            }],
        };
        save_state(&r, &s).unwrap();
        assert_eq!(load_state(&r).0, s);
        wipe(&r).unwrap();
        assert_eq!(load_state(&r).0, StateFile::default());
        wipe(&r).unwrap();
    }
}
