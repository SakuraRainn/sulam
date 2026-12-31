//! Sulam core: shared types, Ethereum building blocks and shared checks (docs/design/core.md).

pub mod eth;
pub mod judges;
pub mod manual;
pub mod out;
pub mod payout;
pub mod protocol;
pub mod refusal;
pub mod urls;
#[cfg(unix)]
pub mod writer_lock;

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

/// The tokens a Sulam service can be paid in: one per install, chosen with
/// `--token` (PROPOSAL G4; docs/design/chains.md, "One token per install").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    /// The default.
    Usdc,
    Usdt,
}

/// Both tokens have 6 decimals on every network Sulam runs on (Eravon
/// v0.1.5 crates/eravon-literals/src/constants.rs:54-93,
/// `SETTLEMENT_TOKENS_*`).
pub const TOKEN_DECIMALS: u32 = 6;

impl Token {
    /// Every token, in the order the usage text lists them.
    pub const ALL: [Token; 2] = [Token::Usdc, Token::Usdt];

    /// The name `--token` takes and the install state keeps.
    pub fn name(self) -> &'static str {
        match self {
            Token::Usdc => "usdc",
            Token::Usdt => "usdt",
        }
    }

    pub fn from_name(name: &str) -> Option<Token> {
        Token::ALL.into_iter().find(|t| t.name() == name)
    }

    /// The symbol shown to people, as Eravon's token table labels it.
    pub fn symbol(self) -> &'static str {
        match self {
            Token::Usdc => "USDC",
            Token::Usdt => "USDT",
        }
    }

    pub fn decimals(self) -> u32 {
        TOKEN_DECIMALS
    }

    /// The token's address on `network`, as Eravon's token table has it
    /// (v0.1.5 crates/eravon-literals/src/constants.rs: mainnet 55-56
    /// `SETTLEMENT_TOKENS_MAINNET`, OP 69-70 `SETTLEMENT_TOKENS_OP`, Base
    /// 76-77 `SETTLEMENT_TOKENS_BASE`, Sepolia 91 and 93
    /// `SETTLEMENT_TOKENS_SEPOLIA`).
    pub fn address(self, network: Network) -> &'static str {
        match (self, network) {
            (Token::Usdc, Network::Sepolia) => "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238",
            (Token::Usdc, Network::Base) => "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
            (Token::Usdc, Network::OpMainnet) => "0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85",
            (Token::Usdc, Network::EthereumMainnet) => "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
            (Token::Usdt, Network::Sepolia) => "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0",
            // Bridged USDT on Base.
            (Token::Usdt, Network::Base) => "0xfde4C96c8593536E31F229EA8f37b2ADa2699bb2",
            // The older bridged USDT on OP (Eravon's `OP_OLD_USDT`), not
            // USD₮0.
            (Token::Usdt, Network::OpMainnet) => "0x94b008aA00579c1307B0EF2c499aD98a8ce58e58",
            // Not a standard ERC-20: `transfer` and `approve` return nothing.
            (Token::Usdt, Network::EthereumMainnet) => "0xdAC17F958D2ee523a2206206994597C13D831ec7",
        }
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

    #[test]
    fn token_names_round_trip() {
        for t in Token::ALL {
            assert_eq!(Token::from_name(t.name()), Some(t));
            assert_eq!(t.decimals(), 6);
        }
        assert_eq!(Token::from_name("usdt"), Some(Token::Usdt));
        assert_eq!(Token::from_name("USDT"), None);
        assert_eq!(Token::from_name("dai"), None);
        assert_eq!(Token::Usdc.symbol(), "USDC");
        assert_eq!(Token::Usdt.symbol(), "USDT");
    }

    #[test]
    fn token_addresses_by_network() {
        assert_eq!(
            Token::Usdc.address(Network::Base),
            "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"
        );
        assert_eq!(
            Token::Usdt.address(Network::Base),
            "0xfde4C96c8593536E31F229EA8f37b2ADa2699bb2"
        );
        assert_eq!(
            Token::Usdc.address(Network::Sepolia),
            "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238"
        );
        assert_eq!(
            Token::Usdt.address(Network::Sepolia),
            "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0"
        );
        assert_eq!(
            Token::Usdc.address(Network::OpMainnet),
            "0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85"
        );
        assert_eq!(
            Token::Usdt.address(Network::OpMainnet),
            "0x94b008aA00579c1307B0EF2c499aD98a8ce58e58"
        );
        assert_eq!(
            Token::Usdc.address(Network::EthereumMainnet),
            "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"
        );
        assert_eq!(
            Token::Usdt.address(Network::EthereumMainnet),
            "0xdAC17F958D2ee523a2206206994597C13D831ec7"
        );
        // Eight different addresses, each 0x and 40 hex digits.
        let mut all: Vec<_> = Token::ALL
            .into_iter()
            .flat_map(|t| Network::ALL.into_iter().map(move |n| t.address(n)))
            .collect();
        for a in &all {
            assert!(
                a.len() == 42 && a[2..].bytes().all(|b| b.is_ascii_hexdigit()),
                "{a}"
            );
        }
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 8);
    }
}
