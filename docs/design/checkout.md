# Checkout

English | [中文](checkout.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

**MVP: Eravon call and return** (Eravon manual §5.13). No Sulam code runs the payment.

- "Pay with Eravon" links to `eravon://launch?e=<payment link>&back=<return address>`.
- The return address is the control server's return page ([Control server (`server/control`)](control.md)), carrying Sulam's own order number.
- The Eravon app (desktop or Android) runs its own checks, and the buyer pays from its built-in wallet, or by QR code / "Open in wallet" from another wallet.
- If Eravon isn't installed, the page shows how to install it.

**Later: checkout popup (`apps/checkout`).** As in [Payment (G3, G4)](../proposal/mechanisms.md#payment-g3-g4), for buyers without Eravon (iPhone, browser only). One published build, its hash recorded in Zikaron.
