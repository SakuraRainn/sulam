# Web app (`apps/web`)

English | [中文](web.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

Served by the control server. One app, two views, same wallet sign-in.

**Sign-in**

1. **Connect:** the buyer connects their wallet. This is enough to show public, on-chain data (orders, escrow state, refunds).
2. **Sign:** to see private data, the wallet signs a one-time message (Sign-In with Ethereum, no gas). The control server checks it and returns a short-lived session.

- No email, password or social login (G3). No sign-up: the first order creates the account.

**Buyer dashboard**

- Subscriptions: subscription link, traffic used and left, expiry, node list.
- Refund window: a countdown, traffic used against the 10% cap, a **Refund** button (unconditional during the window), and **Keep and unlock**, which opens the order in the Eravon app for the buyer to confirm; confirming gives up the refund, and the cap lifts once the confirmation is on chain.
- Orders: status, refund window countdown, refund / dispute actions (through Eravon).
- An order page with no paid order yet: a form to paste the Eravon receipt, for a buyer the app did not bring back.
- "Buy / Renew" opens the Eravon app (call and return).

**Operator console**

- Shown only if the signing wallet is on the operator's list.
- Plans: publish as Eravon products.
- Orders: screening ([Sanctions screening](../proposal/operator-duties.md#sanctions-screening)), opening, provisioning.
- Suspensions and abuse cases.
- Nodes: status and load.
- Transparency reports: generate, publish, anchor hash on chain.
