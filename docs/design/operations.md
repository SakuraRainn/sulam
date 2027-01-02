# Running a service

English | [中文](operations.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

## What runs automatically

| Event | What Sulam does |
|---|---|
| Buyer pays | Buyer returns from Eravon, or the order watcher sees the payment; receipt and chain are checked, screening runs, the case is opened, the credential is created on every node; the dashboard shows the subscription link |
| Screening flags an order | Order waits in `sulam-control queue` for the operator to decide |
| Traffic used up / plan expired | Credential disabled; dashboard shows "Renew" |
| Buyer asks for a refund (within 3 days) | Refunded through Eravon with the seller key; credential revoked |
| Buyer confirms in Eravon ("Keep and unlock"), or 3 days pass | The buyer's confirmation lands on chain, sent by the buyer or relayed by the server from Eravon's signed confirmation (`seller-confirm-bysig`), or the window ends; payment released to the split, cap lifted to the full plan |
| Node unreachable | Removed from subscriptions until it recovers; buyers' apps switch to another node |
| Order released | Funds go to sulam-split. Once a day, when it holds at least `[split] payout_threshold`, the payout run sends each recipient their share ([sulam-split](split.md)) |
| End of quarter | Nothing by itself. The server has counted suspensions; the operator enters the other counts, drafts the report with `sulam-control report draft`, reviews and publishes it ([Transparency reports](control.md#transparency-reports)) |

## Keys and signing

| Action | How often | Signed by |
|---|---|---|
| Create split | Once | A wallet of the operator's own, never the seller key: one call to the split factory, from the split page, the explorer or `cast send` (the split has no owner, so the wallet does not matter) |
| Publish or change plans | Rarely | Seller key on the control server, started with the installer or `sulam plan` ([Managing plans](plans.md)) |
| Open a paid order (after screening) | Every order | Seller key on the control server (Eravon requires the seller to open) |
| Issue a refund | When a buyer asks within the window ([What runs automatically](#what-runs-automatically)) | Seller key on the control server |
| Relay a buyer's signed confirmation | When a buyer unlocks with Eravon's signed confirmation | Seller key on the control server (the buyer signs in Eravon; the server only submits it) |
| Pay out revenue | Once a day, from the payout threshold up | The payout key on the control server, which holds only ETH for gas. Anyone may also call `distribute()` and `withdraw` from a wallet of their own |

The server never holds a key that can move revenue: released payments go to the fixed payout address (the split), and the split pays only its fixed recipients, whoever calls it. Its seller key can, however, spend the seller's vault, which pays judge fees and deposits when cases open. Keep the vault topped up only as far as the next orders need.

If the control server is compromised, the attacker could also refund any open order still inside its 3-day window. That money goes back to the buyers, not to the attacker, but the operator loses that revenue and the judge fees already paid. The same limits apply: a small vault and short windows keep the damage bounded.
