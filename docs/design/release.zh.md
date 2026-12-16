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

## 不含机器路径的构建

- 发布构建不含构建机器的路径。`.cargo/config.toml` 让 rustc 经由 `.cargo/remap-paths.sh` 运行，它把工作区映射为 `/sulam`，把 `CARGO_HOME` 映射为 `/cargo`（`--remap-path-prefix`）。panic 信息里的路径因此是 `/cargo/registry/src/…`，每台机器上都一样。普通的 `cargo build` 命令不需要环境变量，在 `nix develop` 中和用 rustup 时都一样。
- 为什么用包装脚本：配置里的 `rustflags` 是固定列表，不能引用 `$HOME`。Cargo 的 `trim-paths` 能做到，但在 Rust 1.97 中尚不稳定。
- aws-lc-sys 的 C 代码已把文件名写成 `/aws-lc/…`，Rust 标准库写成 `/rustc/<commit>/…`。
- musl 目标用 rust-lld 链接（在 `.cargo/config.toml` 中设定），它随 Rust 工具链提供，不添加 build ID。
- 从新的克隆或空的 `target/` 构建发布版本：包装脚本改变时，Cargo 不会重新构建。环境中的 `RUSTC_WRAPPER`（例如 sccache）会取代包装脚本，路径会重新出现。
- 在 `nix develop` 中，位于不同目录、`CARGO_HOME` 不同的两个克隆得到相同的字节。rustup 构建同样不含机器路径，但字节不同：它的 C 编译器不同。
