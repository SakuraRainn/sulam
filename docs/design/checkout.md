# Checkout

English | [中文](checkout.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

**MVP: Eravon call and return** (Eravon manual §5.13). No Sulam code runs the payment.

- "Pay with Eravon" links to `eravon://launch?e=<payment link>&back=<return address>`.
- The return address is the control server's return page ([Control server (`server/control`)](control.md)), carrying a checkout secret ([Storage and access](control.md#storage-and-access)).
- The Eravon app (desktop or Android) runs its own checks, and the buyer pays from its built-in wallet, or by QR code / "Open in wallet" from another wallet.
- If Eravon isn't installed, the page shows how to install it.

### Several orders in one payment

Every plan is published with a maximum of one order per payment. The checkout page says: "Each checkout buys one subscription. For a second one, start a second checkout." and "Needs Eravon 0.1.7 or newer. If yours is older, update it first." The rules below stay for orders paid from a listing signed before that.

- **A return with several orders** (`eravon_count` above 1, or a receipt that starts with `eravon-receipts:`) binds no order. The return page says that the shop takes one order per checkout. It also says how to bind one: in the Eravon app, Orders, pick one of the orders, then **Copy receipt** and paste it on the order page. The other orders are never opened. The buyer takes each one back with **Refund unopened order** once its opening window has passed. The page lists the order numbers from `eravon_orders` (`<chain> · 0x<8 hex>…<4 hex>`, as on the order page); it does not show a buyer's address (G1).
- **A pasted combined receipt** is refused before Eravon runs, on the return page, the order page and `POST /api/receipt`. Eravon 0.1.5 refuses it anyway (`E_RECEIPT_PREFIX`). Eravon 0.1.5.1 would record every order in it, also ones Sulam does not bind, so Sulam never passes it on. Sulam only reads its `eravon-receipts:` prefix; it does not split or check it.
- Nothing is stored for the orders not bound. They do not count against the plan's order limit or the 200 checkouts waiting for payment.
- A return with one order is unchanged: Eravon 0.1.5.1 sends it byte for byte as 0.1.5 does.

**Later: checkout popup (`apps/checkout`).** As in [Payment (G3, G4)](../proposal/mechanisms.md#payment-g3-g4), for buyers without Eravon (iPhone, browser only). One published build, its hash recorded in Zikaron.
