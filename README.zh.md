# Sulam

[English](README.md) | 中文

用于运营透明代理订阅服务（机场）的开源软件：通过 Eravon 托管付款，由 Galeed 判官处理争议，收入公开分账。

- [PROPOSAL.zh.md](PROPOSAL.zh.md)：Sulam 承诺什么，为什么。
- [DESIGN.zh.md](DESIGN.zh.md)：软件分成哪些部分。
- [docs/](docs/)：两者的细节，每个主题一个文件。

## 目录结构

| 路径 | 内容 | 语言 |
|---|---|---|
| `apps/wiki` | 主页、文档和模板（sulamproject.org） | TypeScript |
| `apps/check` | sulam-check（sulamproject.org/check） | TypeScript |
| `apps/split` | 分账页面（sulamproject.org/split） | TypeScript |
| `apps/web` | 买家控制面板与运营者管理后台 | TypeScript |
| `apps/checkout` | 收银台弹窗（后期阶段） | TypeScript |
| `server/control` | 控制服务器 | Rust |
| `server/node` | sulam-node | Rust |
| `server/installer` | `sulam install` | Rust |
| `packages/core` | 共享类型、以太坊基础部件、共用的检查 | Rust |
| `contracts/split` | sulam-split 及其工厂 | Solidity（Foundry） |
| `release` | 可复现构建、Zikaron 签名 | |

## 构建

```
cargo build        # Rust 工作区（工具链固定在 rust-toolchain.toml）
cargo test
pnpm install       # TypeScript 工作区
```

## 命令手册

运行 `man sulam`、`man sulam-control` 或 `man sulam-node`。用 `man -L zh_CN.UTF-8 sulam` 查看中文手册。如果找不到手册页，加上 `-M /usr/local/share/man`。在仓库根目录下可用 `man -M "$PWD/docs/man" sulam`。 中文版用 `man -M "$PWD/docs/man/zh_CN" sulam`。

## 发布身份

Sulam 的发布由这个 Zikaron 身份签名（根在以太坊主网）：`zikaron:0x56e432add0c5dd38816c095ce4ef9e07ae5680d7`

## 许可证

MIT，见 [LICENSE](LICENSE)。

贡献：[CONTRIBUTING.zh.md](CONTRIBUTING.zh.md)。安全报告：[SECURITY.zh.md](SECURITY.zh.md)。
