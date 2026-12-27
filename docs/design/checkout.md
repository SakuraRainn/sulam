# Checkout

English | [中文](checkout.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

**MVP: Eravon call and return** (Eravon manual §5.13). No Sulam code runs the payment.

- "Pay with Eravon" links to `eravon://launch?e=<payment link>&back=<return address>`.
- The return address is the control server's return page ([Control server (`server/control`)](control.md)), carrying a checkout secret ([Storage and access](control.md#storage-and-access)).
- The Eravon app (desktop or Android) runs its own checks, and the buyer pays from its built-in wallet, or by QR code / "Open in wallet" from another wallet.
- If Eravon isn't installed, the page shows how to install it.

### Several orders in one payment

From Eravon 0.1.5.1 (a preview released on 2026-12-23) the pay page has a Quantity control (1 to 10). The pay link Sulam makes carries no `&n`, so it starts at 1, but the buyer can raise it, and Eravon has no setting that stops this for a product (Eravon 0.1.5.1 `docs/manual.en.md` §5.13). A Sulam checkout is one order and one subscription.

- **Before paying.** The checkout page says: buy one subscription per checkout and leave Quantity at 1 in the Eravon app. For a second subscription, start a second checkout.
- **A return with several orders** (`eravon_count` above 1, or a receipt that starts with `eravon-receipts:`) binds no order. The return page says that the shop takes one order per checkout. It also says how to bind one: in the Eravon app, Orders, pick one of the orders, then **Copy receipt** and paste it on the order page. The other orders are never opened. The buyer takes each one back with **Refund unopened order** once its opening window has passed. The page lists the order numbers from `eravon_orders` (`<chain> · 0x<8 hex>…<4 hex>`, as on the order page); it does not show a buyer's address (G1).
- **A pasted combined receipt** is refused before Eravon runs, on the return page, the order page and `POST /api/receipt`. Eravon 0.1.5 refuses it anyway (`E_RECEIPT_PREFIX`). Eravon 0.1.5.1 would record every order in it, also ones Sulam does not bind, so Sulam never passes it on. Sulam only reads its `eravon-receipts:` prefix; it does not split or check it.
- Nothing is stored for the orders not bound. They do not count against the plan's order limit or the 200 checkouts waiting for payment.
- A return with one order is unchanged: Eravon 0.1.5.1 sends it byte for byte as 0.1.5 does.

Later, if Eravon adds a maximum quantity ([What Sulam needs from Eravon](eravon.md#what-sulam-needs-from-eravon), item 8), Sulam sets it to 1: in the pay link if it is a launch parameter, or in the plan's offer if it is part of the signed terms. The extra orders then cannot be paid at all.

**Later: checkout popup (`apps/checkout`).** As in [Payment (G3, G4)](../proposal/mechanisms.md#payment-g3-g4), for buyers without Eravon (iPhone, browser only). One published build, its hash recorded in Zikaron.
