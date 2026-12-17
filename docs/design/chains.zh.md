# 链

[English](chains.md) | 中文

[DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

Sulam 运行在 Eravon 接受订单的链上（[G4](../../PROPOSAL.zh.md#承诺)）。以下事实取自 Eravon v0.1.5（`crates/eravon-literals/src/constants.rs`、`factory.rs`）。

| `--network` | 链 | 链 ID | USDC | 用途 |
|---|---|---|---|---|
| `base` | Base | 8453 | `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913` | 生产，默认 |
| `op-mainnet` | OP Mainnet | 10 | `0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85` | 生产 |
| `mainnet` | 以太坊主网 | 1 | `0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48` | 生产 |
| `sepolia` | Sepolia | 11155111 | `0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238` | 测试 |

- **一个机场，一条链。** 一次安装只在一条链上出售。它的套餐、订单、sulam-split 和提取都在这条链上。想用第二条链的运营者，再做一次安装。
- **各链上是同一组合约。** Eravon 标准合约（`0x63c2…0875`）和判官登记合约（`0x5da2…04d8`）在每条链上地址相同。在 Base 上，登记合约从第 70,877,419 块开始。
- **卖家主目录**只建在安装所用的链上：`seller-vault-init --chain <链 ID>`。
- **读取链上数据**使用 Eravon 为该链列出的节点（`seller-chain-list`；Base 为 `mainnet.base.org`、`base.gateway.tenderly.co`、`base-rpc.publicnode.com`），或运营者自己的节点（第 10 步）。
- **默认链。** 生产环境的文档和示例使用 `--network base`。在 Sulam 固定第一个发布版本之前，不给 `--network` 时安装程序仍表示 `sepolia`。固定发布版本后，默认改为 `base`。
- **测试 Base。** Eravon 的测试模式固定在 Sepolia 和 OP Sepolia 上，所以 Base 在上线生产之前无法测试。Sulam 针对 Base 的代码与 Sepolia 只在设置上不同：链 ID、USDC 地址、节点和 sulam-split 的地址。各流程在 Sepolia 上测试。第一个 Base 机场从小规模开始：一个便宜的套餐；运营者先在链上核对第一笔开案的订单、第一次放款和第一次提取，再扩大出售。
