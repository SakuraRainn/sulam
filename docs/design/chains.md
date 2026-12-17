# Chains

English | [中文](chains.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

Sulam runs on the chains where Eravon takes orders ([G4](../../PROPOSAL.md#guarantees)). Facts below are from Eravon v0.1.5 (`crates/eravon-literals/src/constants.rs`, `factory.rs`).

| `--network` | Chain | Chain id | USDC | Use |
|---|---|---|---|---|
| `base` | Base | 8453 | `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913` | Production, default |
| `op-mainnet` | OP Mainnet | 10 | `0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85` | Production |
| `mainnet` | Ethereum mainnet | 1 | `0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48` | Production |
| `sepolia` | Sepolia | 11155111 | `0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238` | Testing |

- **One service, one chain.** An install sells on one chain. Its plans, orders, sulam-split and payouts are all on that chain. An operator who wants a second chain runs a second install.
- **The same contracts everywhere.** The Eravon standard contract (`0x63c2…0875`) and the judge registry (`0x5da2…04d8`) have the same address on every chain. On Base the registry starts at block 70,877,419.
- **The seller home** is made on the install's chain only: `seller-vault-init --chain <chain id>`.
- **Chain reads** use the nodes Eravon lists for the chain (`seller-chain-list`; for Base: `mainnet.base.org`, `base.gateway.tenderly.co`, `base-rpc.publicnode.com`), or the operator's own (step 10).
- **The default.** Production docs and examples use `--network base`. Without `--network` the installer still means `sepolia`, until the first Sulam release is pinned. A pinned release changes the default to `base`.
- **Testing Base.** Eravon's test mode is fixed to Sepolia and OP Sepolia, so Base cannot be tested before production. Sulam's code for Base differs from Sepolia only in settings: the chain id, the USDC address, the nodes and sulam-split's address. The flows are tested on Sepolia. A first Base service starts small: one cheap plan, and the operator checks the first opened order, the first release and the first payout on chain before selling more.
