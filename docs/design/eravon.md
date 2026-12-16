# How Sulam uses Eravon

English | [中文](eravon.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

Sulam sells through Eravon escrow. Each operator sells with their own Eravon seller key. The [control server](control.md) drives the seller seat through the `eravon` command line as a subprocess and parses its JSON answers; it never reimplements Eravon's checks or contract calls ([AGENTS.md](../../AGENTS.md), "Do"). [sulam-node](node.md) never talks to Eravon. The payout address is [sulam-split](split.md).

## Parts

```
Buyer ──(Pay with Eravon: eravon://launch?e=…&back=…)──► Eravon app ──► Eravon order (chain)
  ▲                                                                         │
  │ (return with receipt)                                                   │ watches
  │                                                                         ▼
  └──────────────────────────────► Control server ──(eravon CLI)──► seller seat
                                         │
                                         ├──(mutual TLS)──► sulam-node × N  (Xray, Hysteria)
                                         └──(subscription URL)──► buyer's proxy app

Order released ──► payout address = sulam-split ──► contributors + 3% upstream donation
```

## One order

| Step | Eravon command (seller seat) |
|---|---|
| Publish a plan (e.g. 100 GB / 30 days / 5 USDC; delivery window 1 hour, confirmation window 3 days, refund levels) | `seller-product-new`, `seller-product-publish --send true` |
| "Open on payment" is off, so every order is screened first | `seller-payways-set` |
| The buyer pays in the Eravon app and returns with the receipt (Eravon manual §5.13) | `seller-receipt-paste` |
| Screening passes; the order is opened once funded | `seller-watch --id … --send true` |
| The subscription link is delivered; only the manifest hash goes on chain | `seller-claim --manifest-dir …` |
| The buyer asks for a refund within 3 days | `seller-refund` |
| The buyer presses "Keep and unlock"; the server relays the signed confirmation | `seller-confirm-bysig` |
| The window ends with no refund: release to the split. Or the delivery window was missed: refund the buyer. The same call also covers the judge's silence (a lapse); Sulam then leaves the order to the operator. Without `--send` it only checks that advancing is due; Sulam reads the outcome from the order's state | `seller-advance --case … --seat …` (seat = `status.seats - 1` from `seller-order-show`) |
| The state of each order | `seller-order-list`, `seller-order-show` |

During the 3 days the subscription is capped at 10% of the plan's traffic. The cap lifts when the chain shows the order released, or the buyer's confirmation has landed ([Plans, delivery and refunds (G5)](../proposal/mechanisms.md#plans-delivery-and-refunds-g5)).

## Running the command line

- Non-interactive, as a systemd service under the `sulam` user, on a server with no desktop.
- `--data <dir> --now <unix>` on every verb. The passcode comes from `--passcode-file`, owner-only, handed to the service with systemd `LoadCredential=`.
- Sending (`--send true`) only after the operator turns it on. Retries are safe because a repeated send first checks the earlier one (Eravon `CLI-SCHEMA.md` §12).
- Server programs are static (musl), for x86_64 and aarch64. The installer checks each download's SHA-256 against pinned values ([Setup flow](installer.md#setup-flow)). Until Eravon's server build exists, `eravon` comes from its x86_64 `.deb` (same section).

## What Sulam needs from Eravon

Asked of Eravon's maintainers on 2026-12-13.

1. A standalone `eravon` command line for Linux servers: static builds for x86_64 and aarch64, with checksums. 0.1.4 ships only a glibc x86_64 `.deb` and an AppImage bundled with the desktop app; The command line only links the desktop libraries; it builds without them. Agreed with Eravon's author; the build is in progress.
2. A way to find paid orders whose buyer never came back. Without the receipt the seller doesn't know the order's budget address, and `seller-watch --scan` only finds orders it already knows. No money is lost (the order lapses back to the buyer), but that buyer is not served. The fix has to come from the buyer's side (for example, a notice the seller can find); that is Eravon's design decision.
3. The address(es) that funded an order, so screening checks the real payer ([Sanctions screening](../proposal/operator-duties.md#sanctions-screening)). Answered on 2026-12-15: no verb reports them, and Eravon reads funding only as a balance. Sulam reads the USDC `Transfer` logs to the budget address itself ([Sanctions list](control.md#sanctions-list)). Refunds always go to `buyerPayout`.
4. `termsHash` in each `seller-order-list` row, to match orders to plans. Answer pending.
5. A verb that deploys a contract from an initcode file with a seat's key, with the same resend safety as other sends. The installer deploys sulam-split from the seller key ([Setup flow](installer.md#setup-flow)); no verb does this today (`seller-wallet-send` sends tokens only). Asked on 2026-12-14. Answer pending.
6. A seller verb that reports a published piece's `openWindow` and `expiry`, for example in `seller-product-show`. Until then the installer reads them with `buyer-open --link` on a separate, empty data root, so nothing can be stored in the seller's data whatever keys exist ([Setup flow](installer.md#setup-flow)). Asked on 2026-12-15. Answer pending.
