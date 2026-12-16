# 发布（`release/`）

[English](release.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

- 网页应用、控制服务器、sulam-node 的可复现构建（收银台弹窗推出后也包括它）。
- 将各构建哈希、分账合约字节码哈希、默认配置以及可修改设置清单签入 Zikaron（[Zikaron：每个版本的记录](../../PROPOSAL.zh.md#zikaron每个版本的记录)）。

## Sepolia 预览版

Sepolia 预览版是一组用于 Sepolia 测试网的测试程序。它不是正式版本：没有被固定，也没有记录在 Zikaron 里（[Zikaron：每个版本的记录](../../PROPOSAL.zh.md#zikaron每个版本的记录)）。

- **触发：** 只有用户在决定之后推送名为 `sepolia-preview-<日期>` 的标签（例如 `sepolia-preview-2026-12-16`）才会开始。工作流（`.github/workflows/sepolia-preview.yml`）也可以手动启动，但只针对已经存在的这类标签。它从不创建标签。
- **步骤：** 在 `nix develop` 中检查格式、运行 Clippy 和测试；构建静态的 x86_64 程序（`cargo build --release --locked --target x86_64-unknown-linux-musl`）；然后创建名为 "Sepolia preview <日期> — not for mainnet" 的 GitHub 预发布版本。只有最后这一步可以写入仓库。
- **内容：** `sulam`、`sulam-control`、`sulam-node`、`SHA256SUMS` 和 `BUILD-INFO.txt`（提交、标签、Rust 与 Cargo 版本、`flake.lock` 中的 nixpkgs 版本、构建命令）。说明文字来自 `release/sepolia-preview-notes.md`。
- **使用：** 安装程序只在 `--network sepolia --binaries <目录>` 时接受这些程序，在主网上拒绝它们。
- 工作流不持有任何钱包密钥，也不连接任何服务器。
