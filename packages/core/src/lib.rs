//! Sulam core: chain client and shared types (docs/design/core.md).

pub mod eth;
pub mod out;
pub mod protocol;

/// Eravon's open window, in seconds: how long after the buyer signs the
/// seller may still open the case (`openWindow`,
/// ../eravon base/docs/eravon-terms-v1.md §5.5). The installer sets it with
/// `seller-payways-set --open-window` (step 7); it applies to offers
/// published after that, and each order keeps the window of the offer the
/// buyer signed (../eravon/crates/eravon-cli/src/shared.rs `open_by_at`).
/// The control server keeps an unbound checkout for its plan's own window
/// plus a day, and for this plus a day when the plan's window is not
/// recorded. 2 days, Eravon's default
/// (../eravon crates/eravon-payways/src/ways.rs `OPEN_WINDOW_DEFAULT`).
pub const ERAVON_OPEN_WINDOW_SECS: u64 = 2 * 86_400;

/// The system user every Sulam service runs as. The installer creates it
/// (step 2); `sulam-control` switches to it when root runs an admin command
/// (docs/design/control.md).
pub const SERVICE_USER: &str = "sulam";

/// The control server's config, written by the installer (step 10) and read
/// by `sulam-control` when `--config` is not given.
pub const CONTROL_CONFIG: &str = "/etc/sulam/control/control.json";

/// Networks a Sulam service can run on (PROPOSAL G4, docs/design/installer.md, "Setup flow").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Network {
    /// Test network; the default until the operator switches.
    Sepolia,
    /// Base: the default live network (docs/design/chains.md).
    Base,
    OpMainnet,
    EthereumMainnet,
}

impl Network {
    /// Every network, in the order the usage text lists them.
    pub const ALL: [Network; 4] = [
        Network::Sepolia,
        Network::Base,
        Network::OpMainnet,
        Network::EthereumMainnet,
    ];

    pub fn chain_id(self) -> u64 {
        match self {
            Network::Sepolia => 11_155_111,
            Network::Base => 8453,
            Network::OpMainnet => 10,
            Network::EthereumMainnet => 1,
        }
    }

    /// The network's name, as Eravon names it
    /// (`../eravon/crates/eravon-vault/src/own.rs`, `chains.rs`; Base:
    /// v0.1.5 `crates/eravon-literals/src/factory.rs` `BASE`).
    pub fn name(self) -> &'static str {
        match self {
            Network::Sepolia => "sepolia",
            Network::Base => "base",
            Network::OpMainnet => "op-mainnet",
            Network::EthereumMainnet => "mainnet",
        }
    }

    pub fn from_name(name: &str) -> Option<Network> {
        Network::ALL.into_iter().find(|n| n.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_ids() {
        assert_eq!(Network::Sepolia.chain_id(), 11_155_111);
        assert_eq!(Network::Base.chain_id(), 8453);
        assert_eq!(Network::OpMainnet.chain_id(), 10);
        assert_eq!(Network::EthereumMainnet.chain_id(), 1);
    }

    #[test]
    fn names_round_trip() {
        for n in Network::ALL {
            assert_eq!(Network::from_name(n.name()), Some(n));
        }
        assert_eq!(Network::from_name("base"), Some(Network::Base));
        assert_eq!(Network::from_name("ethereum"), None);
    }
}
