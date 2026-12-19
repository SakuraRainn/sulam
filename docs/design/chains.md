# Chains

English | [中文](chains.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

Sulam runs on the chains where Eravon takes orders ([G4](../../PROPOSAL.md#guarantees)). Facts below are from Eravon v0.1.5 (`crates/eravon-literals/src/constants.rs`, `factory.rs`).

| `--network` | Chain | Chain id | Tokens | Use |
|---|---|---|---|---|
| `base` | Base | 8453 | USDC `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`, USDT `0xfde4C96c8593536E31F229EA8f37b2ADa2699bb2` (bridged) | Production, default |
| `op-mainnet` | OP Mainnet | 10 | USDC `0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85`, USDT `0x94b008aA00579c1307B0EF2c499aD98a8ce58e58` | Production |
| `mainnet` | Ethereum mainnet | 1 | USDC `0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48`, USDT `0xdAC17F958D2ee523a2206206994597C13D831ec7` | Production |
| `sepolia` | Sepolia | 11155111 | USDC `0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238`, USDT `0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0` | Testing |

- **One service, one chain.** An install sells on one chain. Its plans, orders, sulam-split and payouts are all on that chain. An operator who wants a second chain runs a second install.
- **The same contracts everywhere.** The Eravon standard contract (`0x63c2…0875`) and the judge registry (`0x5da2…04d8`) have the same address on every chain. On Base the registry starts at block 70,877,419.
- **The seller home** is made on the install's chain only: `seller-vault-init --chain <chain id>`. A vault already in the data root is reused only if its home chain is the install's chain and, off Sepolia, it is not in Eravon's test mode (`seller-chain-list`: `home` and `testMode`). Otherwise step 4 stops: for example, a Sepolia trial's data root left on a server now installed with `--network base`. Use a fresh server, or move the old data root away.
- **Chain reads** use the nodes Eravon lists for the chain (`seller-chain-list`; for Base: `mainnet.base.org`, `base.gateway.tenderly.co`, `base-rpc.publicnode.com`), or the operator's own (step 10).
- **The default.** Production docs and examples use `--network base`. Without `--network` the installer still means `sepolia`, until the first Sulam release is pinned. A pinned release changes the default to `base`.
- **Testing Base.** Eravon's test mode is fixed to Sepolia and OP Sepolia, so Base cannot be tested before production. Sulam's code for Base differs from Sepolia only in settings: the chain id, the token's address, the nodes and sulam-split's address. The flows are tested on Sepolia. A first Base service starts small: one cheap plan, and the operator checks the first opened order, the first release and the first payout on chain before selling more.

## One token per install

- `--token usdc|usdt` picks the token the service is paid in. The default is `usdc`. Like the network, the choice is kept in the install state; a later run with a different token is refused. A second token means a second install.
- Everything money-related uses that one token: the plans' prices, the funding check for judge fees and deposits, the vault allowance, sulam-split (its token is fixed when it is deployed), the daily payout and its threshold, and the payer screening, which reads that token's `Transfer` logs.
- The buyer pages name the token: "USDT on Base only", for example.
- **USDT on Ethereum mainnet is not a standard ERC-20 token.** `transfer` returns nothing. sulam-split already accepts this (`_safeTransfer`). The allowance Eravon gives to its own contracts is Eravon's own work. Eravon sets an allowance to zero before changing it (v0.1.5 `crates/eravon-goods/src/fund.rs` `setup`), as this USDT needs. On OP Mainnet the USDT Eravon lists is the older bridged USDT, not USD₮0.
- **Testing.** Sepolia has both tokens, so both are tested there. OP Sepolia has no USDT. That doesn't matter, because Sulam doesn't test on OP Sepolia.
