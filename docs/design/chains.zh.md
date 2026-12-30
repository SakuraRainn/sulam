# 链

[English](chains.md) | 中文

[DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

Sulam 运行在 Eravon 接受订单的链上（[G4](../../PROPOSAL.zh.md#承诺)）。以下事实取自 Eravon v0.1.7（`crates/eravon-literals/src/constants.rs`、`factory.rs`）。

| `--network` | 链 | 链 ID | 代币 | 用途 |
|---|---|---|---|---|
| `base` | Base | 8453 | USDC `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`, USDT `0xfde4C96c8593536E31F229EA8f37b2ADa2699bb2`（桥接） | 生产，默认 |
| `op-mainnet` | OP Mainnet | 10 | USDC `0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85`, USDT `0x94b008aA00579c1307B0EF2c499aD98a8ce58e58` | 生产 |
| `mainnet` | 以太坊主网 | 1 | USDC `0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48`, USDT `0xdAC17F958D2ee523a2206206994597C13D831ec7` | 生产 |
| `sepolia` | Sepolia | 11155111 | USDC `0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238`, USDT `0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0` | 测试 |

- **一个机场，一条链。** 一次安装只在一条链上出售。它的套餐、订单、sulam-split 和提取都在这条链上。想用第二条链的运营者，再做一次安装。
- **各链上是同一组合约。** Eravon 标准合约（`0xAabe…2F80`）和判官登记合约（`0x5da2…04d8`）在每条链上地址相同。在 Base 上，登记合约从第 70,877,419 块开始。
- **两代合约。** 每条链有两个 Eravon 合约：当前合约接收新订单，0.1.7 之前的合约让旧订单走完。Sepolia 另有试用合约。`release/chains.toml` 列出它们。
- **卖家主目录**只建在安装所用的链上：`seller-vault-init --chain <链 ID>`，在 Sepolia 以外还加上 `--test-mode off`。无论保险库是第 4 步新建的，还是数据目录中已有的，第 4 步都会把主目录读回来（`seller-chain-list`：`home` 和 `testMode`）：其主链必须是安装所用的链，并且（Sepolia 以外）不能处于 Eravon 测试模式。否则第 4 步停下：例如，Sepolia 试用留下的数据目录，还在一台现在用 `--network base` 安装的服务器上。请换一台新服务器，或把旧数据目录移走。主链记录在安装状态中（`seller.vault_chain_id`）。
- **读取链上数据**使用 Eravon 为该链列出的节点（`seller-chain-list`；Base 为 `mainnet.base.org`、`base.gateway.tenderly.co`、`base-rpc.publicnode.com`），或运营者自己的节点（第 10 步）。
- **默认链。** 生产环境的文档和示例使用 `--network base`。在 Sulam 固定第一个发布版本之前，不给 `--network` 时安装程序仍表示 `sepolia`。固定发布版本后，默认改为 `base`。
- **测试 Base。** Eravon 的测试模式固定在 Sepolia 和 OP Sepolia 上，所以 Base 在上线生产之前无法测试。Eravon 0.1.7 也支持 Base Sepolia，Sulam 目前还不支持。Sulam 针对 Base 的代码与 Sepolia 只在设置上不同：链 ID、代币地址、节点和 sulam-split 的地址。各流程在 Sepolia 上测试。第一个 Base 机场从小规模开始：一个便宜的套餐；运营者先在链上核对第一笔开案的订单、第一次放款和第一次提取，再扩大出售。

## 每笔订单的 gas

2026-12-19 用 forge 在 Base、OP Mainnet 和以太坊主网的分叉上测得，使用各链上已部署的 Eravon 逻辑合约（v0.1.5）和各链真实的 USDC。没有发送任何交易。各链相差不到 0.1%；以太坊主网上的 USDT 约便宜 1%。

| 一笔订单的路径 | 卖家 | 买家 | 合计 |
|---|---|---|---|
| 正常：付款、开案、交付、放款 | 1,062,077 | 62,159 | 1,124,236 |
| 买家提前解锁 | 1,078,166 | 62,159 | 1,140,325 |
| 期限内退款 | 1,080,384 | 62,159 | 1,142,543 |
| 争议与裁决 | 846,309 | 251,860 | 1,098,169 |

开案（`init`）约占 62%。判官自己的 gas 由其仲裁费支付。

按 2026-12-19 读到的 gas 价格、ETH 为 1,557 美元计算，一笔正常订单在 Base 上约 0.01 美元（0.006 gwei），在 OP Mainnet 上约 0.002 美元（0.001 gwei）。在以太坊主网上，平常一天约 1.75 美元（1 gwei），繁忙时约 17.50 美元（10 gwei）。Base 和 OP Mainnet 上的 L1 数据费每笔订单不到 0.0001 美元。

- **价格由运营者设定。** Sulam 没有默认套餐，也没有默认价格。当平常一天一笔订单的 gas 超过套餐价格的 2% 时，第 9 步和 `sulam plan add` 发出警告，并询问是否保留这个价格。它们从不拒绝。警告的起点约为：Base 上 0.53 USDC 以下，OP Mainnet 上 0.09 以下，以太坊主网上 88 以下。在以太坊主网上，约 100 USDC 以下的套餐会有很大一部分价格花在 gas 上。代码把这些数字放在一处（`server/installer/src/seller/gas.rs`）。
- **设置。** 部署 sulam-split 约需 0.9 百万 gas（一个捐赠对象、一个共有人）到 1.15 百万（五个收款方）。资金库授权约 56,000，发布一个套餐按大小需 100,000 到 350,000。
- **Sepolia 更贵。** Sepolia 完成 Glamsterdam 升级（EIP-8037）后，新代码、新账户和新存储在那里更贵：部署 sulam-split 约需 5.5 百万 gas。Base、OP Mainnet 和以太坊主网还没有这次升级。升级之后，一笔订单的 gas 可能约为现在的三倍。
- **未测量：** 行会的流程（多一次重新抽选，`init` 更大），以及 `seller-payout-set` 和 `seller-payways-set` 是否发送交易。

## 每次安装一种代币

- `--token usdc|usdt` 选定机场收款所用的代币，默认为 `usdc`。和链一样，这个选择记在安装状态里；之后用不同的代币运行会被拒绝。想收第二种代币，再做一次安装。
- 所有与钱有关的部分都用这一种代币：套餐价格、仲裁费和保证金的充值检查、资金库授权额度、sulam-split（部署时固定代币）、每日提取及其阈值，以及读取该代币 `Transfer` 日志的付款人筛查。
- 买家页面写明代币，例如「只收 Base 上的 USDT」。
- **以太坊主网上的 USDT 不是标准的 ERC-20 代币。** 它的 `transfer` 不返回值。sulam-split 已能处理这种情况（`_safeTransfer`）。Eravon 给自己合约的授权由 Eravon 负责。Eravon 改额度前会先把非零额度清零（v0.1.5 `crates/eravon-goods/src/fund.rs` `setup`），正符合这种 USDT 的要求。OP Mainnet 上 Eravon 列出的 USDT 是旧的桥接 USDT，不是 USD₮0。
- **测试。** Sepolia 上两种代币都有，所以两种都在那里测试。OP Sepolia 没有 USDT；Sulam 不在 OP Sepolia 上测试，所以没有影响。
