# Sulam — Component Design

English | [中文](DESIGN.zh.md)

Status: draft · 2026-12-08 · Companion to [PROPOSAL.md](PROPOSAL.md)

The proposal says what Sulam promises and why. This file says how the software is split into parts and how they fit together.

## 1. Overview

Sulam is one monorepo. Its parts fall into five groups by where they run:

| Group | Runs on | Parts |
|---|---|---|
| Public static pages | github.io (or any static host) | Wiki, sulam-check |
| Operator web app | The operator's control server | Dashboard (buyers), Console (operators) |
| Checkout | The buyer's device | Eravon app (MVP); Sulam checkout popup later |
| Servers | The operator's Ubuntu servers | Control server, sulam-node, installer |
| On chain | OP Mainnet (default) or Ethereum mainnet (Sepolia for testing) | sulam-split |

The authors host only the public static pages. Everything else is deployed by each operator.

Money never passes through any Sulam server. Buyers pay into Eravon escrow contracts, and payouts come from the split contract. Servers only watch the chain and act on what they see.

## 2. Repository layout

Rust for the core library and everything that runs on servers; TypeScript for the web parts.

```
sulam/
├── apps/                  # TypeScript
│   ├── wiki/              # docs, templates, audit checklist (github.io)
│   ├── check/             # sulam-check: static, reads the chain (github.io)
│   ├── checkout/          # payment popup (later phase); build hash recorded in Zikaron
│   └── web/               # buyer dashboard + operator console
├── server/                # Rust
│   ├── control/           # order watcher, Eravon seller seat, screening, provisioning, API
│   ├── node/              # sulam-node: Xray (VLESS) + Hysteria 2
│   └── installer/         # Ubuntu installer: --role all | control | node
├── contracts/
│   └── split/             # sulam-split
├── packages/
│   └── core/              # Rust: chain client, shared types
└── release/               # reproducible builds, Zikaron signing
```

## 3. Components

### 3.1 Wiki (`apps/wiki`)

- Static site on github.io, in English and Chinese from the start.
- What Sulam is, how to run a service, how to verify one.
- Templates: acceptable use policy, terms (3-day refund), legal-request guide.
- The level-2 audit checklist for guilds.

### 3.2 sulam-check (`apps/check`)

- Static page, no server. Reads the chain directly from the browser.
- For any service: orders, refunds, payouts, donations, conformance level 1.
- Hosted next to the wiki on github.io. Anyone can also run it locally.
- Shows each service's no-logs status as "claimed" (levels 1–2) or "attested" (level 3), never as a bare "no logs".
- Never shows buyer addresses: only orders, amounts and outcomes.

### 3.3 Checkout

**MVP: Eravon call and return** (Eravon manual §5.13). No Sulam code runs the payment.

- "Pay with Eravon" links to `eravon://launch?e=<payment link>&back=<return address>`.
- The return address is the control server's return page (§3.5), carrying Sulam's own order number.
- The Eravon app (desktop or Android) runs its own checks, and the buyer pays from its built-in wallet, or by QR code / "Open in wallet" from another wallet.
- If Eravon isn't installed, the page shows how to install it.

**Later: checkout popup (`apps/checkout`).** As in PROPOSAL §6.1, for buyers without Eravon (iPhone, browser only). One published build, its hash recorded in Zikaron.

### 3.4 Web app (`apps/web`)

Served by the control server. One app, two views, same wallet sign-in.

**Sign-in**

1. **Connect:** the buyer connects their wallet. This is enough to show public, on-chain data (orders, escrow state, refunds).
2. **Sign:** to see private data, the wallet signs a one-time message (Sign-In with Ethereum, no gas). The control server checks it and returns a short-lived session.

- No email, password or social login (G3). No sign-up: the first order creates the account.

**Buyer dashboard**

- Subscriptions: subscription link, traffic used and left, expiry, node list.
- Refund window: a countdown, traffic used against the 10% cap, a **Refund** button (unconditional during the window), and **Keep and unlock**, which signs Eravon's confirmation, gives up the refund and lifts the cap.
- Orders: status, refund window countdown, refund / dispute actions (through Eravon).
- "Buy / Renew" opens the Eravon app (call and return).

**Operator console**

- Shown only if the signing wallet is on the operator's list.
- Plans: publish as Eravon products.
- Orders: screening (PROPOSAL §7.4), opening, provisioning.
- Suspensions and abuse cases.
- Nodes: status and load.
- Transparency reports: generate, publish, anchor hash on chain.

### 3.5 Control server (`server/control`)

One per service.

- Runs Eravon's seller seat (the `eravon` command line) with the operator's seller key: reads orders, checks returned receipts, opens cases.
- Return page: checks each return from Eravon (`seller-receipt-paste`, then the chain) before the order counts as paid. A return can be forged; only these checks count.
- Order watcher: also follows the operator's Eravon orders on chain, so a buyer who doesn't come back is still served.
- Screening queue and provisioning: creates credentials on nodes once an order is opened.
- Serves the web app and its API (behind wallet sign-in).
- Subscription endpoint: the URL proxy apps (Clash, sing-box, v2rayN) fetch configs from.
- Stores only what PROPOSAL §7.3 allows. The link between a buyer's wallet and their subscription is kept only until the subscription expires.

### 3.6 sulam-node (`server/node`)

One per proxy server.

- Configures and runs Xray (VLESS) and Hysteria 2.
- Network defaults (PROPOSAL §7.2): port 25 blocked, no inbound forwarding, connection caps, DoS protection.
- Per-credential traffic counters; reports totals to the control server.
- Enforces each credential's current traffic cap: 10% of the plan during the refund window, the full plan after.
- Keeps no activity logs (G6). This covers Sulam's own software only; that nothing else on the server logs can be proven only at level 3.
- Joins with a one-time token, which it exchanges for its own key; after that it talks to the control server over mutual TLS, on a management channel separate from user traffic.

### 3.7 Installer (`server/installer`)

- One command on a fresh Ubuntu server.
- `--role control`: installs the control server and web app.
- `--role node --join <token>`: installs sulam-node and registers it with a control server.
- `--role all`: control server and one node on the same server, for testing or a very small service.
- `--adopt`: takes over an existing proxy service and its customers (§4.3, later phase).
- Checks each downloaded build's hash against the release recorded in Zikaron on chain, so it doesn't have to trust the download server.

### 3.8 sulam-split (`contracts/split`)

- The split contract from PROPOSAL §6.3: immutable, no owner.
- Pays the upstream donation and the contributors; each recipient withdraws their own share.
- Bytecode hash recorded in Zikaron.

### 3.9 Core library (`packages/core`)

- Chain client: reading orders, products, split payouts.
- Shared types used by the check page, web app and servers.
- Later, for the checkout popup: Eravon's checks compiled to WebAssembly, if practical.

### 3.10 Release (`release/`)

- Reproducible builds of the web app, control server and sulam-node (and the checkout popup, once it exists).
- Signs the hashes, split bytecode hash, default config and the list of changeable settings into Zikaron (PROPOSAL §5.3).

## 4. Supplier setup and automation

Eravon alone moves money. Sulam's value to a supplier is everything around it: setting up nodes, turning payments into working subscriptions, and running the service without manual work per order. The goal is that a supplier goes from a fresh server to a sellable service in under 15 minutes.

### 4.0 Priorities

1. **Newcomer setup first.** A fresh Ubuntu server to a sellable service with `sulam install --role all` (§4.1), tested end to end on Sepolia (§4.5).
2. **Multiple nodes next:** `--role control` + `--role node --join`.
3. **Existing providers later:** `--adopt` and legacy subscriptions (§4.3), once the newcomer flow is smooth.

Sulam includes its own panel rather than plugging into existing ones (3x-ui, Marzban, Xboard), so that the node software, its no-logs behaviour (G6) and its build hash (level-3 attestation) are under Sulam's control.

### 4.1 Setup flow

```
sulam install --role control      # or --role all on a single server
```

1. **Network:** Sepolia (test), OP Mainnet or Ethereum mainnet. Sepolia is the default until the operator switches; OP Mainnet is the recommended live network.
2. **Keys:** the installer sets up an Eravon seller seat on the server; its seller key publishes plans and opens orders (§4.4). The operator's own wallet, connected through WalletConnect by scanning a QR code in the terminal, deploys the split and signs into the console.
3. **Split:** list the co-owners and their shares. The installer shows the donation share (X%) and deploys sulam-split. The split becomes the Eravon payout address.
4. **Plans:** e.g. "100 GB / 30 days / 5 USDC". Each monthly plan is published as an Eravon product with the Sulam defaults (3-day confirmation window, refund rule in the terms). A yearly plan, if the operator offers one, is published as a series of 12 Eravon installments.
5. **Judges:** pick from the suggested judges and guilds.
6. **Nodes:** prints a one-line command with a join token:

   ```
   sulam install --role node --join <token>
   ```

7. **Done:** prints the dashboard URL, the payment links and the service's sulam-check page (conformance level 1).

`--role all` puts the control server and one node on the same server, for testing or a very small service.

### 4.2 What runs automatically

| Event | What Sulam does |
|---|---|
| Buyer pays | Buyer returns from Eravon, or the order watcher sees the payment; receipt and chain are checked, screening runs, the case is opened, the credential is created on every node; the dashboard shows the subscription link |
| Screening flags an order | Order waits in the console for the operator to decide |
| Traffic used up / plan expired | Credential disabled; dashboard shows "Renew" |
| Buyer asks for a refund (within 3 days) | Refunded through Eravon with the seller key; credential revoked |
| Buyer presses "Keep and unlock", or 3 days pass | Confirmation submitted (or window ends), payment released to the split, cap lifted to the full plan |
| Node unreachable | Removed from subscriptions until it recovers; buyers' apps switch to another node |
| Order released | Funds go to sulam-split; each recipient withdraws their share |
| End of quarter | Transparency report drafted for the operator to review and publish |

### 4.3 Two ways in

| | Newcomer | Existing provider |
|---|---|---|
| Starts with | A fresh server | Running nodes, a panel, paying customers |
| Install | `sulam install --role all`, or `control` + `node` | `sulam install --adopt` |
| Customers | All new, all through escrow | Existing ones migrated, new ones through escrow |

**Newcomer**

The setup flow in §4.1, unchanged.

**Existing provider: `sulam install --adopt` (later phase)**

1. **Detect:** finds the existing panel and Xray / Hysteria setup. First supported panels: TBD (e.g. 3x-ui, Marzban, V2Board/Xboard).
2. **Adopt nodes:** takes over the existing Xray / Hysteria config instead of adding a second one, and applies the Sulam network defaults (port 25 blocked, connection caps). Shows every change before applying it, and can roll back.
3. **Import customers:** copies each customer's credential (UUID / password), remaining traffic and expiry. Their existing subscription links and app configs keep working; customers notice nothing.
4. **Drop what Sulam doesn't keep:** emails, passwords, IP logs and connection history are not imported (PROPOSAL §7.3). The importer lists what it skipped.
5. **Link wallets:** each imported customer gets a claim link. They open it, connect a wallet, and from then on use the dashboard like any Sulam buyer. Until they claim, the operator reaches them the way they did before.
6. **Switch over:** the old panel can be stopped once the operator is satisfied. Until then, both can run side by side.

**Legacy subscriptions**

Imported customers did not pay through Eravon, so:

- they are marked **legacy** in the console and dashboard;
- they have no escrow and no 3-day refund (G5) for the time they already paid for;
- they are not counted anywhere public: not in the service's order stats and not in sulam-check;
- at their next renewal they buy a Sulam plan through Eravon, and from then on they are ordinary escrowed subscriptions.

### 4.4 Keys and signing

| Action | How often | Signed by |
|---|---|---|
| Deploy split | Once | Operator's own wallet, in the installer |
| Publish or change plans | Rarely | Seller key on the control server, started from the console |
| Open a paid order (after screening) | Every order | Seller key on the control server (Eravon requires the seller to open) |
| Issue a refund | When a buyer asks within the window (§4.2) | Seller key on the control server |
| Submit a buyer's confirmation | When a buyer unlocks | Seller key on the control server (the buyer signs; the server only submits it) |
| Withdraw revenue | Whenever the operator chooses | Each recipient's own wallet |

The server never holds a key that can move revenue: released payments go to the fixed payout address (the split). Its seller key can, however, spend the seller's vault, which pays judge fees and deposits when cases open. Keep the vault topped up only as far as the next orders need.

If the control server is compromised, the attacker could also refund any open order still inside its 3-day window. That money goes back to the buyers, not to the attacker, but the operator loses that revenue and the judge fees already paid. The same limits apply: a small vault and short windows keep the damage bounded.

### 4.5 Testing on one server

The first test target is one VPS running `--role all` on Sepolia with test USDC:

1. Install, publish one plan.
2. Pay with a test wallet through the Eravon app (call and return).
3. Check the subscription link works in Clash / sing-box / v2rayN.
4. Within 3 days: check the 10% cap holds; request a refund and check the credential is revoked. On a second order, press "Keep and unlock" and check the payment is released and the cap lifts.
5. Time each step. Anything that needs the docs is a bug in the setup.

## 5. How the parts connect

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

## 6. Open questions

1. Gas cost per order on OP Mainnet and Ethereum mainnet, and the minimum plan price it implies.
2. Checkout popup (later): where it's served from, and Eravon's checks in WebAssembly (PROPOSAL §11 Q2).
3. Which panels should `--adopt` support first? (later phase)
4. When will Eravon have an iPhone app?
