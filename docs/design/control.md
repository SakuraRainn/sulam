# Control server (`server/control`)

English | [中文](control.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

One per service.

- Runs Eravon's seller seat (the `eravon` command line) with the operator's seller key: reads orders, checks returned receipts, opens cases.
- Return page: checks each return from Eravon (`seller-receipt-paste`, then the chain) before the order counts as paid. A return can be forged; only these checks count.
- Order watcher: also follows the operator's Eravon orders on chain, so a buyer who doesn't come back is still served.
- Screening queue and provisioning: creates credentials on nodes once an order is opened ([Control ↔ node protocol](protocol.md)).
- Serves the web app and its API (behind wallet sign-in).
- Subscription endpoint: the URL proxy apps (Clash, sing-box, v2rayN) fetch configs from.
- Stores only what [Data retention](../proposal/operator-duties.md#data-retention) allows. The link between a buyer's wallet and their subscription is kept only until the subscription expires.

## Storage and access

- State is one JSON file, `/var/lib/sulam/control/state.json` (0600), rewritten atomically after each change. It holds only what [Data retention](../proposal/operator-duties.md#data-retention) allows.
- The buyer's order key is kept until the subscription expires. The refund address is deleted once screening is done.
- The delivered subscription link is kept in a file until the subscription expires, for a later quality dispute, then deleted. It is also deleted on a refund.
- Screening uses a local sanctions list file. A match, or no list at all, makes the order wait in the console for the operator. There is no blocking by region: it would need buyers' IP addresses, which G6 forbids keeping.
- Eravon is called as `eravon <verb> --data … --now … --passcode-file …` ([How Sulam uses Eravon](eravon.md)). The passcode arrives through systemd `LoadCredential=` and never appears on a command line. `HOME` is set to `/var/lib/sulam/control`, where Eravon keeps its per-machine mark.
- Sending (`--send true`) is off until installer step 10 turns it on ([Setup flow](installer.md#setup-flow)). The operator can turn it off again; orders that need a transaction then wait in the console.
- A buyer reaches their order with a checkout secret carried in the return address; only its SHA-256 is stored. Wallet sign-in is not built yet.
