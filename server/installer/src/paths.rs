//! Where the installer reads and writes.
//!
//! Every path the install steps touch is an absolute system path joined onto
//! a [`Root`]. On a server the root is `/`. Tests, and anyone who wants to see
//! what an install would write, set `SULAM_ROOT` to another directory; with a
//! root other than `/` the installer runs no system commands at all (it only
//! prints them, see `runner::DryRun`), so it never changes the real system.

use std::path::{Path, PathBuf};

/// The install state (docs/design/installer.md, "Setup flow").
pub const STATE: &str = "/var/lib/sulam/install-state.json";
/// Downloads in progress, and verified downloads not installed yet.
pub const DOWNLOADS: &str = "/var/lib/sulam/downloads";
/// The installed programs: sulam-control, sulam-node, eravon, xray, hysteria.
pub const BIN_DIR: &str = "/opt/sulam/bin";
/// Where the operator's commands are linked, so `sudo sulam-control queue`
/// finds them: it is on sudo's `secure_path` and root's PATH.
pub const LINK_DIR: &str = "/usr/local/bin";
/// Sulam's configuration.
pub const ETC: &str = "/etc/sulam";
/// sulam-node's key, certificates and control address (written by
/// `sulam-node join`, renewed in place by sulam-node).
pub const ETC_NODE: &str = "/etc/sulam/node";
/// The node's own certificate (`fullchain.pem`, `key.pem`), written by
/// sulam-node (server/node/src/paths.rs, `SITE_TLS_DIR`).
pub const NODE_SITE_TLS: &str = "/etc/sulam/node/tls";
/// HTTP-01 challenge files shared by whoever needs port 80 while another
/// program holds it (server/node/src/paths.rs, `ACME_CHALLENGE_DIR`): step 3
/// writes the dashboard's there when sulam-node (or, with `[node]
/// site_target`, the operator's web server) holds port 80.
pub const ACME_CHALLENGE: &str = "/var/lib/sulam/acme-challenge";
/// The library mirror (`[node] site = "library"`): root's, 0755, holding
/// the site and the builder's state.
pub const LIBRARY: &str = "/var/lib/sulam/library";
/// The library mirror's pages, which sulam-node serves: root's, folders
/// 0755 and files 0644, so the `sulam` user can read them and nothing else
/// can write them.
pub const LIBRARY_SITE: &str = "/var/lib/sulam/library/site";
/// The builder's manifest (the SHA-256 of every file it fetched): root
/// only, 0700.
pub const LIBRARY_STATE: &str = "/var/lib/sulam/library/state";
/// sulam-node's state (`state.json`, `counters.json`); its unit's StateDirectory.
pub const VAR_NODE: &str = "/var/lib/sulam/node";
/// sulam-control's state directory (its unit's StateDirectory=) and HOME.
pub const VAR_CONTROL: &str = "/var/lib/sulam/control";
/// The payout's own folder (`StateDirectory=sulam/payout`), owned by
/// [`crate::system::PAYOUT_USER`], group `sulam`, 0750: its lock file and
/// the status file `sulam-control queue` reads.
pub const PAYOUT_DIR: &str = "/var/lib/sulam/payout";
/// The Eravon vault passcode (root:root, 0600), created by step 4 and handed
/// to the seller-key helper (`sulam-eravon.service`) with systemd's
/// LoadCredential=.
pub const ERAVON_PASS: &str = "/etc/sulam/control/eravon.pass";
/// The new vault passcode while `sulam hand-back` changes it (root:root,
/// 0600): written before `seller-vault-passcode`, renamed over
/// [`ERAVON_PASS`] once the change is known to be in force.
pub const ERAVON_PASS_NEW: &str = "/etc/sulam/control/eravon.pass.new";
/// The payout key (root:root, 0600), created by step 6 and handed to the
/// daily payout (`sulam-payout.service`) with systemd's LoadCredential=.
pub const PAYOUT_KEY: &str = "/etc/sulam/control/payout.key";
/// The control server's config folder (0755: its files guard themselves).
pub const ETC_CONTROL: &str = "/etc/sulam/control";
/// The control server's config (`sulam-control --config`), written by step 10.
pub const CONTROL_CONFIG: &str = sulam_core::CONTROL_CONFIG;
/// The seller-key helper's state directory (its unit's StateDirectory=)
/// and `HOME`, owned by [`crate::system::ERAVON_USER`], 0700. Eravon keeps
/// its machine mark under `HOME` (`.local/share/ERAVON`).
pub const ERAVON_HOME: &str = "/var/lib/sulam/eravon";
/// The Eravon data root of the seller seat (`eravon --data`), in the
/// helper's state directory: only the helper's user can enter it.
pub const ERAVON_DATA: &str = "/var/lib/sulam/eravon/eravon";
/// Where an installer from before the helper kept the data root, in the
/// control server's state directory; moved to [`ERAVON_DATA`]
/// (`system::eravon_move`).
pub const OLD_ERAVON_DATA: &str = "/var/lib/sulam/control/eravon";
/// Where Eravon kept its machine mark then (under the control server's
/// `HOME`); moved to `ERAVON_HOME/.local`.
pub const OLD_ERAVON_LOCAL: &str = "/var/lib/sulam/control/.local";
/// Set while the move from the old place is not finished: the services it
/// stopped are started again once it is (root only).
pub const ERAVON_MOVE_MARK: &str = "/var/lib/sulam/eravon-move-pending";
/// Where the seller-key helper listens (its unit's
/// `RuntimeDirectory=sulam-eravon`).
pub const ERAVON_SOCKET: &str = "/run/sulam-eravon/eravon.sock";
/// The control server's management CA and listener certificate. In its
/// state directory: the server checks the folder's mode and renews the
/// listener certificate there, and /etc is read-only to it.
pub const CONTROL_PKI: &str = "/var/lib/sulam/control/pki";
/// The control server's admin socket (`sulam-control node add`, `send on`).
pub const CONTROL_ADMIN_SOCKET: &str = "/var/lib/sulam/control/admin/control.sock";
/// The sanctions list the daily fetch writes and screening reads
/// (docs/design/control.md#sanctions-list), with `sanctions.txt.status`
/// beside it. In the control server's state directory: both the fetch and
/// the server run as `sulam`, and /etc is read-only to them.
pub const SANCTIONS_LIST: &str = "/var/lib/sulam/control/sanctions.txt";
/// Short-lived secret files for `eravon` (passcode, recovery words): on
/// /run, which is memory, and deleted as soon as each step is done.
pub const SECRETS: &str = "/run/sulam-install";
/// Where an unattended install's step 4 writes the seller key's recovery
/// words (root:root 0600, created new), instead of showing them
/// (docs/design/unattended.md#recovery-words-to-a-root-only-file).
/// Deleted by `sulam hand-back` once its new words are in force.
pub const RECOVERY_WORDS: &str = "/root/sulam-recovery-words.txt";
/// The nftables script for Sulam's own table.
pub const FIREWALL_SCRIPT: &str = "/etc/sulam/firewall.nft";
/// The dashboard certificate, its key and the ACME account.
pub const TLS_DIR: &str = "/etc/sulam/tls";
/// Where the installer writes systemd units.
pub const UNIT_DIR: &str = "/etc/systemd/system";

/// The environment variable that moves the root (for tests).
pub const ROOT_ENV: &str = "SULAM_ROOT";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root(PathBuf);

impl Root {
    pub fn system() -> Root {
        Root(PathBuf::from("/"))
    }

    pub fn at(dir: impl Into<PathBuf>) -> Root {
        Root(dir.into())
    }

    /// `SULAM_ROOT` if it is set and not empty, otherwise `/`.
    pub fn from_env() -> Root {
        match std::env::var_os(ROOT_ENV) {
            Some(dir) if !dir.is_empty() => Root::at(dir),
            _ => Root::system(),
        }
    }

    /// True when this is the real system (`/`).
    pub fn is_system(&self) -> bool {
        self.0 == Path::new("/")
    }

    /// `abs`, an absolute system path, under this root.
    pub fn path(&self, abs: &str) -> PathBuf {
        debug_assert!(abs.starts_with('/'), "{abs} is not absolute");
        self.0.join(abs.trim_start_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_under_the_root() {
        assert_eq!(Root::system().path(STATE), PathBuf::from(STATE));
        assert!(Root::system().is_system());
        let r = Root::at("/tmp/x");
        assert_eq!(
            r.path(STATE),
            PathBuf::from("/tmp/x/var/lib/sulam/install-state.json")
        );
        assert!(!r.is_system());
    }
}
