//! Sulam core: chain client and shared types (docs/design/core.md).

pub mod eth;
pub mod protocol;

/// Networks a Sulam service can run on (PROPOSAL G4, docs/design/installer.md, "Setup flow").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Network {
    /// Test network; the default until the operator switches.
    Sepolia,
    /// Recommended live network.
    OpMainnet,
    EthereumMainnet,
}

impl Network {
    pub fn chain_id(self) -> u64 {
        match self {
            Network::Sepolia => 11_155_111,
            Network::OpMainnet => 10,
            Network::EthereumMainnet => 1,
        }
    }

    /// The network's name, as Eravon names it
    /// (`../eravon/crates/eravon-vault/src/own.rs`, `chains.rs`).
    pub fn name(self) -> &'static str {
        match self {
            Network::Sepolia => "sepolia",
            Network::OpMainnet => "op-mainnet",
            Network::EthereumMainnet => "mainnet",
        }
    }

    pub fn from_name(name: &str) -> Option<Network> {
        [
            Network::Sepolia,
            Network::OpMainnet,
            Network::EthereumMainnet,
        ]
        .into_iter()
        .find(|n| n.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_ids() {
        assert_eq!(Network::Sepolia.chain_id(), 11_155_111);
        assert_eq!(Network::OpMainnet.chain_id(), 10);
        assert_eq!(Network::EthereumMainnet.chain_id(), 1);
    }

    #[test]
    fn names_round_trip() {
        for n in [
            Network::Sepolia,
            Network::OpMainnet,
            Network::EthereumMainnet,
        ] {
            assert_eq!(Network::from_name(n.name()), Some(n));
        }
        assert_eq!(Network::from_name("ethereum"), None);
    }
}
