# Sulam — 组件设计

[English](DESIGN.md) | 中文

状态：草案 · 2026-12-08 · 配套文档：[PROPOSAL.zh.md](PROPOSAL.zh.md)

提案说明 Sulam 承诺什么、为什么这样承诺。本文件说明软件分成哪些部分，以及这些部分如何配合。

## 概览

Sulam 是一个 monorepo。按运行位置，各部分分为五组：

| 分组 | 运行在 | 组成部分 |
|---|---|---|
| 公开静态页面 | sulamproject.org，托管在 GitHub Pages（[site.zh.md](docs/design/site.zh.md)） | 主页、Wiki、sulam-check、分账页面 |
| 运营者网页应用 | 运营者的控制服务器 | 控制面板（买家）、管理后台（运营者） |
| 收银台 | 买家的设备 | Eravon 应用（MVP）；Sulam 收银台弹窗日后再做 |
| 服务器 | 运营者的 Linux 服务器 | 控制服务器、sulam-node、安装程序 |
| 链上 | Base（默认）、OP Mainnet 或以太坊主网（测试用 Sepolia） | sulam-split、分账工厂 |

作者只托管公开静态页面。其余部分都由各运营者自行部署。

资金从不经过任何 Sulam 服务器。买家把钱付进 Eravon 托管合约，分账由分账合约支付。服务器只监视链上状态，并根据看到的情况行动。

## 仓库结构

核心库和所有在服务器上运行的部分用 Rust；网页部分用 TypeScript。

```
sulam/
├── apps/                  # TypeScript
│   ├── wiki/              # 文档、模板、审计清单（sulamproject.org，/wiki 和 /）
│   ├── check/             # sulam-check：静态页面，读取链上数据（sulamproject.org/check）
│   ├── split/             # 分账页面：用运营者的钱包创建机场的分账合约（sulamproject.org/split）
│   ├── checkout/          # 支付弹窗（后期阶段）；构建哈希记录在 Zikaron
│   └── web/               # 买家控制面板 + 运营者管理后台
├── server/                # Rust
│   ├── control/           # 订单监视、Eravon 卖家席位、筛查、开通、API
│   ├── node/              # sulam-node：Xray（VLESS）+ Hysteria 2
│   └── installer/         # Linux 安装程序：--role all | control | node
├── contracts/
│   └── split/             # sulam-split 及其工厂
├── packages/
│   └── core/              # Rust：共享类型、以太坊基础部件、共用的检查
├── docs/                  # proposal/、design/：提案与设计的细节
├── rules/                 # 本项目自己的 lint 规则（ast-grep），连同 rule-utils/ 和 rule-tests/；由 rules/check.sh 运行
└── release/               # 可复现构建、Zikaron 签名
```

## 组件

每个组件都有自己的设计文件：

- [网站](docs/design/site.zh.md)
- [Wiki（`apps/wiki`）](docs/design/wiki.zh.md)
- [sulam-check（`apps/check`）](docs/design/check.zh.md)
- [收银台](docs/design/checkout.zh.md)
- [网页应用（`apps/web`）](docs/design/web.zh.md)
- [控制服务器（`server/control`）](docs/design/control.zh.md)
- [sulam-node（`server/node`）](docs/design/node.zh.md)
- [控制服务器 ↔ 节点协议](docs/design/protocol.zh.md)
- [Sulam 如何使用 Eravon](docs/design/eravon.zh.md)
- [链](docs/design/chains.zh.md)：用哪些链、各链的代币（每次安装一种）、默认链，以及如何测试 Base。
- [管理套餐](docs/design/plans.zh.md)：安装后添加和下架套餐。
- [安装程序（`server/installer`）](docs/design/installer.zh.md)
- [无人值守安装](docs/design/unattended.zh.md)：没有终端时的安装，供脚本或代理使用。
- [sulam-split（`contracts/split`）](docs/design/split.zh.md)
- [分账工厂](docs/design/split-factory.zh.md)：用一笔钱包交易创建机场的分账合约（已实现，仅部署在 Sepolia 上）。
- [核心库（`packages/core`）](docs/design/core.zh.md)
- [发布（`release/`）](docs/design/release.zh.md)
- [第一个主网版本](docs/design/first-mainnet-release.zh.md)

## 供应方的安装与自动化

单靠 Eravon 只能转移资金。Sulam 对供应方的价值在于其余的一切：搭建节点、把付款变成可用的订阅、无需逐单人工处理就能运营服务。目标是：供应方从一台全新服务器到可以开卖，用时不超过 15 分钟。

详细内容：

- [安装流程](docs/design/installer.zh.md#安装流程)
- [自动运行的部分](docs/design/operations.zh.md#自动运行的部分)
- [两种接入方式](docs/design/adopt.zh.md)
- [密钥与签名](docs/design/operations.zh.md#密钥与签名)
- [在单台服务器上测试](docs/design/installer.zh.md#在单台服务器上测试)

### 优先级

1. **先做新手安装。** 用 `sulam install --role all` 把一台全新的 Linux 服务器变成可以开卖的服务（[安装流程](docs/design/installer.zh.md#安装流程)），并在 Sepolia 上完成端到端测试（[在单台服务器上测试](docs/design/installer.zh.md#在单台服务器上测试)）。
2. **其次是多节点：** `--role control` + `--role node --join`。
3. **最后是现有服务商：** 新手流程顺畅之后，再做 `--adopt` 和旧订阅（[两种接入方式](docs/design/adopt.zh.md)）。

Sulam 自带面板，而不是接入现有面板（3x-ui、Marzban、Xboard），这样节点软件、其不记日志的行为（G6）以及构建哈希（第 3 级硬件证明）都由 Sulam 掌控。

## 各部分如何连接

```
买家浏览器 ──► 网页应用 ──(付款)──► Eravon 应用 ──► Eravon 订单（链上）
     ▲                                   │                  │
     │                           (返回 + 收据)              │
     │                                   ▼                  │
     └──(登录)────────────────────► 控制服务器 ◄──(监视)────┘
                                      │
                                      ├──(开通)──► sulam-node × N
                                      └──(订阅 URL)──► 买家的代理客户端

Eravon 放款 ──► sulam-split ──► 贡献者 + 上游捐赠
sulam-check / 行会 ──► 读取链上数据 + Zikaron ──► 合规等级
```

## 待解决问题

1. Base、OP Mainnet 与以太坊主网上每笔订单的 gas 成本，以及由此决定的最低套餐价格。**已回答：** 每条链上每笔订单约 1.12 百万 gas（[每笔订单的 gas](docs/design/chains.zh.md#每笔订单的-gas)）。没有最低价格：价格由运营者设定，一笔订单的 gas 超过价格的 2% 时 Sulam 发出警告。
2. 收银台弹窗（日后）：从哪里提供，以及将 Eravon 的核验编译为 WebAssembly（[待决问题](PROPOSAL.zh.md#待决问题) 问题 2）。
3. `--adopt` 首先应支持哪些面板？（后期阶段）
4. Eravon 何时推出 iPhone 版？
