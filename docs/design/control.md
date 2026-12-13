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
