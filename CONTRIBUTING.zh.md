# 为 Sulam 做贡献

[English](CONTRIBUTING.md) | 中文

感谢你的帮助。请先阅读 [PROPOSAL.zh.md](PROPOSAL.zh.md)（Sulam 承诺什么）和 [DESIGN.zh.md](DESIGN.zh.md)（它如何构建）。代码遵循 DESIGN；DESIGN 遵循 PROPOSAL。

## 硬性限制

[承诺](PROPOSAL.zh.md#承诺)（G1–G10）绝不削弱。会削弱某项承诺的改动，先以 issue 提出，而不是直接提交 pull request。Sulam 绝不加入：

- 托管买家的钱，或任何能转移收入的密钥；
- 买家流量、IP、连接、目的地或 DNS 查询的日志，调试日志也不行；
- 遥测、统计分析、崩溃报告或更新检查；
- 给作者的费用，或分账中隐藏的收款方；
- 买家自有钱包以外的付款方式（MVP 中只用 USDC 或 USDT，每个机场一种）；
- 为犯罪而建的功能（见 [Sulam 能防止什么、不能防止什么](docs/proposal/operator-duties.zh.md#sulam-能防止什么不能防止什么)）。

## 构建与测试

- 在 `nix develop` 中工作。工具链版本固定。
- Rust：`cargo test --workspace`、`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`。
- 本项目自己的 lint 规则（所有语言）：`ast-grep test --skip-snapshot-tests && ast-grep scan`。说明见 [AGENTS.md](AGENTS.md#7-lint-rules)（英文）。
- 网页和 wiki：`pnpm install`，然后运行对应包的 `build`。
- 构建必须可复现：输出中不含时间戳、路径或随机值。
- 在 Sepolia 上测试，绝不在主网上测试。
- 新依赖需要在提交说明中写明理由，并使用确切版本。

## 改动

- 每个分支、每个提交只做一件事。每种行为都写测试。
- 每份英文文档都有中文对应文件（`*.zh.md`），在同一个提交中修改。如果你不会写中文，请在 pull request 中说明，由维护者补上。
- 句子简单、简短。关于日志的说法写"自称"或"经证明"，绝不只写"无日志"。
- 设计改动与代码放在同一个 pull request 中，写入 `DESIGN.md` 或 `docs/design/`。

## 安全问题

不要公开提 issue。见 [SECURITY.zh.md](SECURITY.zh.md)。
