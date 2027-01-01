# Sulam — Component Design

English | [中文](DESIGN.zh.md)

Status: draft · 2026-12-08 · Companion to [PROPOSAL.md](PROPOSAL.md)

The proposal says what Sulam promises and why. This file says how the software is split into parts and how they fit together.

## Overview

Sulam is one monorepo. Its parts fall into five groups by where they run:

| Group | Runs on | Parts |
|---|---|---|
| Public static pages | sulamproject.org on GitHub Pages ([site.md](docs/design/site.md)) | Main page, wiki, sulam-check, split page |
| Operator web app | The operator's control server | Dashboard (buyers), Console (operators) |
| Checkout | The buyer's device | Eravon app (MVP); Sulam checkout popup later |
| Servers | The operator's Linux servers | Control server, sulam-node, installer |
| On chain | Base (default), OP Mainnet or Ethereum mainnet (Sepolia for testing) | sulam-split, split factory |

The authors host only the public static pages. Everything else is deployed by each operator.

Money never passes through any Sulam server. Buyers pay into Eravon escrow contracts, and payouts come from the split contract. Servers only watch the chain and act on what they see.

## Repository layout

Rust for the core library and everything that runs on servers; TypeScript for the web parts.

```
sulam/
├── apps/                  # TypeScript
│   ├── wiki/              # docs, templates, audit checklist (sulamproject.org, /wiki and /)
│   ├── check/             # sulam-check: static, reads the chain (sulamproject.org/check)
│   ├── split/             # split page: creates a shop's split with the operator's wallet (sulamproject.org/split)
│   ├── checkout/          # payment popup (later phase); build hash recorded in Zikaron
│   └── web/               # buyer dashboard + operator console
├── server/                # Rust
│   ├── control/           # order watcher, Eravon seller seat, screening, provisioning, API
│   ├── node/              # sulam-node: Xray (VLESS) + Hysteria 2
│   └── installer/         # Linux installer: --role all | control | node
├── contracts/
│   └── split/             # sulam-split and its factory
├── packages/
│   └── core/              # Rust: shared types, Ethereum building blocks, shared checks
├── docs/                  # proposal/, design/: the details of PROPOSAL and DESIGN
├── rules/                 # the project's own lint rules (ast-grep), with rule-utils/ and rule-tests/; run by rules/check.sh
└── release/               # reproducible builds, Zikaron signing
```

## Components

Each component has its own design file:

- [Site](docs/design/site.md)
- [Wiki (`apps/wiki`)](docs/design/wiki.md)
- [sulam-check (`apps/check`)](docs/design/check.md)
- [Checkout](docs/design/checkout.md)
- [Web app (`apps/web`)](docs/design/web.md)
- [Control server (`server/control`)](docs/design/control.md)
- [sulam-node (`server/node`)](docs/design/node.md)
- [Control ↔ node protocol](docs/design/protocol.md)
- [How Sulam uses Eravon](docs/design/eravon.md)
- [Chains](docs/design/chains.md): which chains, their tokens (one per install), the default, and how Base is tested.
- [Managing plans](docs/design/plans.md): adding and retiring plans after setup.
- [Installer (`server/installer`)](docs/design/installer.md)
- [Unattended install](docs/design/unattended.md): installing without a terminal, for a script or an agent.
- [sulam-split (`contracts/split`)](docs/design/split.md)
- [Split factory](docs/design/split-factory.md): creating a shop's split with one wallet transaction (built; deployed on Sepolia only).
- [Core library (`packages/core`)](docs/design/core.md)
- [Release (`release/`)](docs/design/release.md)
- [The first mainnet release](docs/design/first-mainnet-release.md)

## Supplier setup and automation

Eravon alone moves money. Sulam's value to a supplier is everything around it: setting up nodes, turning payments into working subscriptions, and running the service without manual work per order. The goal is that a supplier goes from a fresh server to a sellable service in under 15 minutes.

Details:

- [Setup flow](docs/design/installer.md#setup-flow)
- [What runs automatically](docs/design/operations.md#what-runs-automatically)
- [Two ways in](docs/design/adopt.md)
- [Keys and signing](docs/design/operations.md#keys-and-signing)
- [Testing on one server](docs/design/installer.md#testing-on-one-server)

### Priorities

1. **Newcomer setup first.** A fresh Linux server to a sellable service with `sulam install --role all` ([Setup flow](docs/design/installer.md#setup-flow)), tested end to end on Sepolia ([Testing on one server](docs/design/installer.md#testing-on-one-server)).
2. **Multiple nodes next:** `--role control` + `--role node --join`.
3. **Existing providers later:** `--adopt` and legacy subscriptions ([Two ways in](docs/design/adopt.md)), once the newcomer flow is smooth.

Sulam includes its own panel rather than plugging into existing ones (3x-ui, Marzban, Xboard), so that the node software, its no-logs behaviour (G6) and its build hash (level-3 attestation) are under Sulam's control.

## How the parts connect

```
Buyer browser ──► Web app ──(Pay)──► Eravon app ──► Eravon order (chain)
     ▲                                   │                  │
     │                     (return + receipt)               │
     │                                   ▼                  │
     └──(sign-in)──────────────► Control server ◄──(watches)┘
                                      │
                                      ├──(provisions)──► sulam-node × N
                                      └──(subscription URL)──► buyer's proxy app

Eravon release ──► sulam-split ──► contributors + upstream donation
sulam-check / guilds ──► read chain + Zikaron ──► conformance level
```

## Open questions

1. Gas cost per order on Base, OP Mainnet and Ethereum mainnet, and the minimum plan price it implies. **Answered:** about 1.12 million gas per order on each chain ([Gas per order](docs/design/chains.md#gas-per-order)). There is no minimum price: the operator sets prices, and Sulam warns when one order's gas is more than 2% of a price.
2. Checkout popup (later): where it's served from, and Eravon's checks in WebAssembly ([Open questions](PROPOSAL.md#open-questions) Q2).
3. Which panels should `--adopt` support first? (later phase)
4. When will Eravon have an iPhone app?
