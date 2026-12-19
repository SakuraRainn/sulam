# Web app (`apps/web`)

English | [中文](web.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

Served by the control server. One app, two views, same wallet sign-in.

**Buyer pages (served now)**

- Until `apps/web` exists, the control server serves plain buyer pages: the shop (`/`), the order page (`/order?c=…`), the refund confirmation (`/order/refund`) and the return page's errors (`/paid`). They are HTML with one stylesheet (`/style.css`) and one script that only adds Copy buttons (`/copy.js`). Both are named by a hash of their content and cached. Nothing loads from another site. They work without JavaScript and follow the system's light or dark setting.
- A plan at its order limit stays on the shop, marked **Sold out**, with no Buy button ([Plans](control.md#plans)).
- An order whose refund is on chain but whose money did not reach the refund address says so: the money waits in the order's escrow contract, and the buyer takes it back with **Take back** in the Eravon app ([Refunds](control.md#refunds)).
- Language: `?lang=en|zh` in the address, else the browser's `Accept-Language`, else English; no cookie. Links and forms keep the language, and the header has a switch.
- The order page's heading is the order's state in plain words. The page shows the subscription link (with a QR code drawn on the server), traffic against the cap, the nodes the subscription lists now (name and region, no address; with trial nodes, a note to refresh the app once the cap lifts), the refund window and time left, Refund and Keep and unlock, and the order number as the Eravon app shows it (`<chain> · 0x<8 hex>…<4 hex>` of the order contract), with the full address to paste into the app's Orders search. It never shows a buyer's address or the refund transaction (G1). The header shows the service's `name`, else its host. An order that ended without being opened (no credential and no opening transaction) keeps the heading Not opened. If its payment is known to be back (the seller's send returned it, or the chain reads `cancelled`), the page says it was returned. Otherwise the page says: if you have not taken it back yet, use Refund unopened order in the Eravon app. Eravon reads `expired` as soon as the opening window passes, even while the payment is still in escrow, and it does not report the buyer's own refund.

**Adding the subscription to an app (planned)**

- The order page shows, next to the subscription link, one button per app family. Each button is a plain link that opens the app with the subscription filled in, so it works without JavaScript:
  - Clash family (Clash Verge Rev, FlClash, mihomo-based apps): `clash://install-config?url=<sub URL with ?format=clash>&name=<name>` (Clash Verge Rev guide, "URL schemes"; older versions on macOS ignore it). FlClash moved to github.com/concord-net/FlClash and now runs its own core; whether it takes the link is to be tried.
  - sing-box (SFA, SFI, SFM): `sing-box://import-remote-profile?url=<sub URL with ?format=sing-box>#<name>` (sing-box docs, "Clients › General").
  - v2rayNG (Android): `v2rayng://install-sub?url=<sub URL with ?format=v2rayn>` (v2rayNG `UrlSchemeViewModel.kt`).
  - Hiddify: `hiddify://install-sub?url=<sub URL>#<name>` (hiddify.com, "URL scheme"). Which format suits Hiddify best is to be tried before release.

  The URL inside is always percent-encoded. `<name>` is the service's `name`, else its host; never "Sulam".
- Below the buttons, a short guide per app and device, folded by default: where to get the app, the one-click way, and the manual way (copy the link, or scan the QR code). The "get the app" links go only to each project's own release page (for example its GitHub Releases), never to download mirrors: many unofficial mirror sites sell nodes or repackage apps.
- For apps with no import link (desktop v2rayN, Shadowrocket until its link format is checked), the guide shows the manual way only.
- The subscription link stays a secret. It goes only from the page to an app on the buyer's own device. No button sends it to another site, such as a public subscription converter.
- Both languages, like the other buyer pages.
- Each button and guide is tried in the real app before it is shown. Until then it is left out. The code lists the tried ones; the control server's `import_apps` can name others, for a test server ([Control server](control.md)).
- Each guide for an app that takes base64 links (v2rayN, v2rayNG, Shadowrocket) says to turn on the app's own setting that sends mainland China direct, and where to find it (v2rayN: routing `V4-绕过大陆(Whitelist)`; v2rayNG: predefined ruleset China Whitelist; Shadowrocket: general advice, its setting is not checked). Clash and sing-box configs carry the rule themselves ([Traffic to China](control.md#traffic-to-china)).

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
