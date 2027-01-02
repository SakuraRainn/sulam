# Sulam

English | [中文](README.zh.md)

Open-source software for running a transparent proxy subscription service: escrowed payment through Eravon, disputes through Galeed judges, and public revenue splits.

- [PROPOSAL.md](PROPOSAL.md): what Sulam promises and why.
- [DESIGN.md](DESIGN.md): how the software is split into parts.
- [docs/](docs/): the details of both, one file per topic.

## Layout

| Path | What | Language |
|---|---|---|
| `apps/wiki` | Main page, docs and templates (sulamproject.org) | TypeScript |
| `apps/check` | sulam-check (sulamproject.org/check) | TypeScript |
| `apps/split` | Split page (sulamproject.org/split) | TypeScript |
| `apps/web` | Buyer dashboard and operator console | TypeScript |
| `apps/checkout` | Checkout popup (later phase) | TypeScript |
| `server/control` | Control server | Rust |
| `server/node` | sulam-node | Rust |
| `server/installer` | `sulam install` | Rust |
| `packages/core` | Shared types, Ethereum building blocks, shared checks | Rust |
| `contracts/split` | sulam-split and its factory | Solidity (Foundry) |
| `release` | Reproducible builds, Zikaron signing | |

## Build

```
cargo build        # Rust workspace (toolchain pinned in rust-toolchain.toml)
cargo test
pnpm install       # TypeScript workspace
```

## Command manuals

Run `man sulam`, `man sulam-control` or `man sulam-node`. To read the Chinese manual, run `man -L zh_CN.UTF-8 sulam`. If `man` cannot find a page, add `-M /usr/local/share/man`. From the repository root, use `man -M "$PWD/docs/man" sulam`. For Chinese, use `man -M "$PWD/docs/man/zh_CN" sulam`.

## Release identity

Sulam releases are signed by this Zikaron identity (root on Ethereum mainnet): `zikaron:0x56e432add0c5dd38816c095ce4ef9e07ae5680d7`

## Licence

MIT, see [LICENSE](LICENSE).

Contributing: [CONTRIBUTING.md](CONTRIBUTING.md). Security reports: [SECURITY.md](SECURITY.md).
