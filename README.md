# Sulam

English | [中文](README.zh.md)

Open-source software for running a transparent proxy subscription service: escrowed payment through Eravon, disputes through Galeed judges, and public revenue splits.

- [PROPOSAL.md](PROPOSAL.md): what Sulam promises and why.
- [DESIGN.md](DESIGN.md): how the software is split into parts.
- [docs/](docs/): the details of both, one file per topic.

## Layout

| Path | What | Language |
|---|---|---|
| `apps/wiki` | Docs and templates (github.io) | TypeScript |
| `apps/check` | sulam-check (github.io) | TypeScript |
| `apps/web` | Buyer dashboard and operator console | TypeScript |
| `apps/checkout` | Checkout popup (later phase) | TypeScript |
| `server/control` | Control server | Rust |
| `server/node` | sulam-node | Rust |
| `server/installer` | `sulam install` | Rust |
| `packages/core` | Chain client, shared types | Rust |
| `contracts/split` | sulam-split | Solidity (Foundry) |
| `release` | Reproducible builds, Zikaron signing | |

## Build

```
cargo build        # Rust workspace (toolchain pinned in rust-toolchain.toml)
cargo test
pnpm install       # TypeScript workspace
```

## Licence

MIT, see [LICENSE](LICENSE).

Contributing: [CONTRIBUTING.md](CONTRIBUTING.md). Security reports: [SECURITY.md](SECURITY.md).
