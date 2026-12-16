# Web app (`apps/web`)

English | [中文](web.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

Served by the control server. One app, two views, same wallet sign-in.

**Buyer pages (served now)**

- Until `apps/web` exists, the control server serves plain buyer pages: the shop (`/`), the order page (`/order?c=…`), the refund confirmation (`/order/refund`) and the return page's errors (`/paid`). They are HTML with one stylesheet (`/style.css`) and one script that only adds Copy buttons (`/copy.js`). Both are named by a hash of their content and cached. Nothing loads from another site. They work without JavaScript and follow the system's light or dark setting.
- Language: `?lang=en|zh` in the address, else the browser's `Accept-Language`, else English; no cookie. Links and forms keep the language, and the header has a switch.
- The order page's heading is the order's state in plain words. The page shows the subscription link (with a QR code drawn on the server), traffic against the cap, the refund window and time left, Refund and Keep and unlock, and the order number as the Eravon app shows it (`<chain> · 0x<8 hex>…<4 hex>` of the order contract), with the full address to paste into the app's Orders search. It never shows a buyer's address or the refund transaction (G1). The header shows the service's `name`, else its host.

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
