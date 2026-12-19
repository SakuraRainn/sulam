# 链

[English](chains.md) | 中文

[DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

Sulam 运行在 Eravon 接受订单的链上（[G4](../../PROPOSAL.zh.md#承诺)）。以下事实取自 Eravon v0.1.5（`crates/eravon-literals/src/constants.rs`、`factory.rs`）。

| `--network` | 链 | 链 ID | 代币 | 用途 |
|---|---|---|---|---|
| `base` | Base | 8453 | USDC `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`, USDT `0xfde4C96c8593536E31F229EA8f37b2ADa2699bb2`（桥接） | 生产，默认 |
| `op-mainnet` | OP Mainnet | 10 | USDC `0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85`, USDT `0x94b008aA00579c1307B0EF2c499aD98a8ce58e58` | 生产 |
| `mainnet` | 以太坊主网 | 1 | USDC `0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48`, USDT `0xdAC17F958D2ee523a2206206994597C13D831ec7` | 生产 |
| `sepolia` | Sepolia | 11155111 | USDC `0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238`, USDT `0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0` | 测试 |

- **一个机场，一条链。** 一次安装只在一条链上出售。它的套餐、订单、sulam-split 和提取都在这条链上。想用第二条链的运营者，再做一次安装。
- **各链上是同一组合约。** Eravon 标准合约（`0x63c2…0875`）和判官登记合约（`0x5da2…04d8`）在每条链上地址相同。在 Base 上，登记合约从第 70,877,419 块开始。
- **卖家主目录**只建在安装所用的链上：`seller-vault-init --chain <链 ID>`。数据目录中已有的保险库，只有在其主链就是安装所用的链，并且（Sepolia 以外）不处于 Eravon 测试模式时，才会被继续使用（`seller-chain-list`：`home` 和 `testMode`）。否则第 4 步停下：例如，Sepolia 试用留下的数据目录，还在一台现在用 `--network base` 安装的服务器上。请换一台新服务器，或把旧数据目录移走。
- **读取链上数据**使用 Eravon 为该链列出的节点（`seller-chain-list`；Base 为 `mainnet.base.org`、`base.gateway.tenderly.co`、`base-rpc.publicnode.com`），或运营者自己的节点（第 10 步）。
- **默认链。** 生产环境的文档和示例使用 `--network base`。在 Sulam 固定第一个发布版本之前，不给 `--network` 时安装程序仍表示 `sepolia`。固定发布版本后，默认改为 `base`。
- **测试 Base。** Eravon 的测试模式固定在 Sepolia 和 OP Sepolia 上，所以 Base 在上线生产之前无法测试。Sulam 针对 Base 的代码与 Sepolia 只在设置上不同：链 ID、代币地址、节点和 sulam-split 的地址。各流程在 Sepolia 上测试。第一个 Base 机场从小规模开始：一个便宜的套餐；运营者先在链上核对第一笔开案的订单、第一次放款和第一次提取，再扩大出售。

## 每次安装一种代币

- `--token usdc|usdt` 选定机场收款所用的代币，默认为 `usdc`。和链一样，这个选择记在安装状态里；之后用不同的代币运行会被拒绝。想收第二种代币，再做一次安装。
- 所有与钱有关的部分都用这一种代币：套餐价格、仲裁费和保证金的充值检查、资金库授权额度、sulam-split（部署时固定代币）、每日提取及其阈值，以及读取该代币 `Transfer` 日志的付款人筛查。
- 买家页面写明代币，例如「只收 Base 上的 USDT」。
- **以太坊主网上的 USDT 不是标准的 ERC-20 代币。** 它的 `transfer` 不返回值。sulam-split 已能处理这种情况（`_safeTransfer`）。Eravon 给自己合约的授权由 Eravon 负责。Eravon 改额度前会先把非零额度清零（v0.1.5 `crates/eravon-goods/src/fund.rs` `setup`），正符合这种 USDT 的要求。OP Mainnet 上 Eravon 列出的 USDT 是旧的桥接 USDT，不是 USD₮0。
- **测试。** Sepolia 上两种代币都有，所以两种都在那里测试。OP Sepolia 没有 USDT；Sulam 不在 OP Sepolia 上测试，所以没有影响。
