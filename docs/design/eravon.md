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
| Publish a plan (e.g. 100 GB / 30 days / 5 USDC or USDT; delivery window 1 hour, confirmation window 3 days, refund levels) | `seller-product-new`, `seller-product-publish --send true` |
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

- Non-interactive, on a server with no desktop, run by the seller-key helper as the `sulam-eravon` user, for the control server ([Seller-key helper](control.md#seller-key-helper)). Only the verbs the control server needs are allowed.
- `--data <dir> --now <unix>` on every verb. The passcode comes from `--passcode-file`, owner-only, handed to the helper's unit with systemd `LoadCredential=`.
- Sending (`--send true`) only after the operator turns it on. Retries are safe because a repeated send first checks the earlier one (Eravon `CLI-SCHEMA.md` §12).
- Server programs are static (musl), for x86_64 and aarch64. The installer checks each download's SHA-256 against pinned values ([Setup flow](installer.md#setup-flow)). `eravon` comes from Eravon's own server archives ([What Sulam needs from Eravon](#what-sulam-needs-from-eravon), item 1).

## One writer per data root

- Eravon locks its data root for one run (`E_STORE_LOCKED`, exit 4; Eravon v0.1.5 `CLI-SCHEMA.md:125`), not for a sequence of runs. Sulam adds its own lock, so that a sequence of the installer's runs is not mixed with the control server's.
- The lock is an exclusive `flock` on `/var/lib/sulam/eravon/eravon.sulam-lock`, beside the data root, in the helper's 0700 folder: only `sulam-eravon` and root can open it. The file is 0600 and holds nothing; the installer gives it to `sulam-eravon` when it makes it. The lock goes with the open file, so it is released when its holder ends, even if it is killed.
- Whoever starts `eravon` on the data root takes it. The seller-key helper takes it for each run. The installer takes it for each run, and for each sequence that must not be split: step 7's allowance send and settings, after the yes; step 8's candidate read and adds; a plan's draft (judges read, product saved); a plan's publish and the read of its offer, after the yes (step 9, `sulam plan add`, the hand-back); a published plan's new order limit (read, then set); and the revoke of `sulam plan retire`. The hand-back also stops the control server first.
- It is never held while the operator is asked something: a sequence takes it after the answer. It is not held while step 5 waits for funds.
- The helper waits at most 30 seconds for it. Then nothing runs, and the step is tried again on the next pass, as with Eravon's own exit 4. The control server waits 30 seconds longer for the helper's answer.
- The installer waits at most 330 seconds (one run's timeout and 30 seconds), and says it is waiting for the control server's current Eravon step. Then it stops before the sequence, with nothing of it run; running the command again goes on.

## Judge check

Sulam does not check a judge itself. It asks Eravon: `seller-candidate-show --candidate <address>` reads one candidate on chain and answers whether a buyer can choose it (`selectable`), the judge's ledger (`ledger.ok`, `ledger.inLineage`) and its quotes by token (`quotes[].token`, `usable`) (Eravon v0.1.5 `crates/eravon-cli/src/deskops/candsview.rs`).
- A candidate passes when it is selectable, a judge's ledger reads and holds its address in its lineage, and it has a usable quote in the shop's token. A guild has no ledger in the answer, so for a guild only the other two are checked.
- Not checked: the quote's windows and its lapse default. Eravon shows them only as Chinese text, so Sulam does not parse them; each result says so.
- Installer step 8 runs the check after adding the candidates. A candidate that fails, or that Eravon cannot read now, stops the step with what failed. The step asks nothing, also unattended, and is safe to run again.
- The control server runs it at start and once a day, for every row of the candidate table (`seller-candidate-list`). `sulam-control queue` shows `judges`: each candidate's label, `pass`, `fail` or `unread`, what failed, and what was not checked. A failing candidate is a warning: the operator replaces it before the next offers are signed. Plans stay on sale.
- **A judge's new covenant.** When a judge offers a new covenant entry after a plan was signed, the plan's offers name the old one (`amanahHash`), and Eravon lists the products in `resignItems`. A new judge document that keeps the same covenant entry, for example a new name, changes nothing for the plan (Eravon v0.1.5 `crates/eravon-goods/src/resign.rs`, `due_with`; `crates/eravon-cands/src/judge.rs`, `resign_due`). Eravon's command line has no product-level re-sign (`seller-product-resign` needs a terms block; only the desktop app signs again on its own). So `queue` shows `needs_resign` with the plans and the fix: retire the plan and add it again under a new id (`sulam plan retire <id>`, then `sulam plan add …`). `sulam plan list` shows it on the plan's row.

## Log services

Eravon reads the order list by event alone, and asks a log service for it. By default that is Galeed's, `logs.galeed.xyz`. If no log service answers, the order list may not be readable (`E_CHAIN_LOG_INDEX`, or `E_CHAIN_OVER_ASKS` on Base): new orders are not seen, and deliveries, unlocks and refunds can stop until one answers. An order not delivered in time is refunded to the buyer in full. One good service is enough, so the remedy is a second one.

- `[eravon] log_index_urls = ["https://…"]` adds your own beside Galeed's. With `log_index = false`, only yours are used. Change it and run `sudo sulam install --resume`.
- https only, or http on this server. One entry per host and port. Sulam takes off only what it added.
- Whoever runs a log service sees the server's IP address and which seller and orders it looks up. `buyer-open`, run once after a plan is published, still asks Galeed's about that public listing.
- A URL can hold an access token. Sulam prints only scheme and host. The full URL is in `sulam.toml`, in the state file (readable by root only) and in Eravon's own settings, and on Eravon's command line while it is being set. Keep `sulam.toml` readable by its owner only.
- `sulam-control queue` shows `log_services`: whether the order list is read and, while a read fails, which host, since when and a warning. `sulam plan list` prints the warning. When one service fails and another answers, Eravon does not say so, and Sulam cannot know.

## What Sulam needs from Eravon

Asked of Eravon's maintainers on 2026-12-13.

1. A standalone `eravon` command line for Linux servers. **Delivered in 0.1.5:** `eravon-0.1.5-linux-x86_64-musl.tar.gz` and `…-aarch64-musl.tar.gz`, static, with SHA-256 in the release's `SHA256SUMS.txt`.
2. A way to find paid orders whose buyer never came back. Without the receipt the seller doesn't know the order's budget address, and `seller-watch --scan` only finds orders it already knows. No money is lost (the order lapses back to the buyer), but that buyer is not served. The fix has to come from the buyer's side (for example, a notice the seller can find); that is Eravon's design decision.
3. The address(es) that funded an order, so screening checks the real payer ([Sanctions screening](../proposal/operator-duties.md#sanctions-screening)). Answered on 2026-12-15: no verb reports them, and Eravon reads funding only as a balance. Sulam reads the token's `Transfer` logs to the budget address itself ([Sanctions list](control.md#sanctions-list)). Refunds always go to `buyerPayout`.
4. `termsHash` in each `seller-order-list` row, to match orders to plans. Answer pending.
5. A verb that deploys a contract from an initcode file with a seat's key, with the same resend safety as other sends. It was asked so that the installer could deploy sulam-split from the seller key; no verb does this today (`seller-wallet-send` sends tokens only). Asked on 2026-12-14. Answer pending. The split factory makes this unnecessary for Sulam ([Split factory](split-factory.md)); the ask is kept open only as a convenience.
6. A seller verb that reports a published piece's `openWindow` and `expiry`, for example in `seller-product-show`. Until then the installer reads them with `buyer-open --link` on a separate, empty data root, so nothing can be stored in the seller's data whatever keys exist ([Setup flow](installer.md#setup-flow)). Asked on 2026-12-15. Answer pending.
7. What an order contract still owes the buyer, in `seller-order-show`. Until then the control server reads `owed` itself with JSON-RPC, at the refund address it reads back from `seatOf` ([Refunds](control.md#refunds)). Eravon 0.1.5 has no seller verb that reports it (`seller-sweep` needs `--who`). Not asked yet.
8. A per-product maximum quantity on the pay page, so a seller can set 1. In 0.1.5.1 the buyer can raise Quantity to 10 on any product that is not a series, and the order limit does not stop payment: paid orders over it stay unopened ([Several orders in one payment](checkout.md#several-orders-in-one-payment)). Asked on 2026-12-23 (kaptonia/eravon#8). **Delivered:** `--max-count`; Sulam sets 1.

## Moving to 0.1.5

The installer now pins Eravon 0.1.7 ([Moving to 0.1.7](#moving-to-017)). Changes in the command line of 0.1.5 that Sulam handles:
- `seller-watch --send true` answers `ok:false` for an order whose open or send-back was tried and not sent, with the reason in `reason`. The watcher treats this as a failed step for that order only, notes it on the order and tries again on the next pass.
- A send that every node refuses answers `E_SEND_REFUSED` (before: `E_UNREACHABLE`). It is shown to the operator with the nodes' words. The order's pending transaction is dropped, so the next pass sends again.
- `seller-claim` refuses a late or early delivery up front (`E_DELIVER_LATE`, `E_DELIVER_PHASE`); nothing is sent. The control server shows these as order notes.
- `seller-order-list` has four overdue states (acceptance overdue, delivery overdue, confirmation closed, ruling overdue). The control server maps each to the order state it already knows: `acceptOverdue` as `awaitAccept`, `deliveryOverdue` as `awaitDelivery`, `confirmPassed` as `awaitConfirm`, `judgeOverdue` as `disputed`. An overdue delivery lapses, and an overdue confirmation is released, by the chain's time, not this server's clock.
- An order the judge never accepted (`acceptOverdue`) is ended at once: the control server revokes the credential, marks the order `delivery_lapsed` with the note `judge_not_accepted`, and sends `seller-refund`, which returns the whole price to the buyer on every judge track. It does not send `seller-advance` for this: on a guild with seats left, `advance` draws another judge and the case goes on (Eravon v0.1.5 `base/eravon-standard/src/Eravon.sol`, `_due`, `advance`, `_refund`). A lapsed order that reads `awaitAccept` or `awaitRedraw` is refunded the same way. Only Eravon's overdue state decides, not this server's clock. With sending off or a failed send, the order shows in the operator queue as `judge_not_accepted[:<error>]` and the next pass sends again.
- `seller-product-publish --send` refuses a piece that was not posted and keeps its draft. Step 9 stops with the reason; the next run tries again.
- **A data root is upgraded once.** After 0.1.5 has opened a seller home, 0.1.4 cannot open it again. Before step 1 replaces an older `eravon` on a server with a seller home, the installer says so and asks for a yes (or `[eravon] upgrade = true` in sulam.toml). Then it stops the control server, copies the data root next to itself (`eravon.<old version>-backup-<UTC date>`, readable by root only), and starts the server again. Without the yes the step stops; `--resume` asks again. A fresh install is not asked.

## Moving to 0.1.7

- **A new contract.** New orders open on a new contract. Orders begun before stay on the earlier one and run to their end.
- **Judges first.** A judge quotes on each contract separately. Before the move, the installer asks the plans' judges with the new program, on a throwaway home, and says which are not ready.
- **The data root is upgraded once**, after a yes, with a backup, as for 0.1.5. It cannot go back.
- **Plans are signed again** under the same id. Until then a plan is not for sale. Each needs a yes and at most the number of transactions the installer names. A plan with no judge ready waits; `sudo sulam install --resume` tries again.
- **Allowance.** The new contract needs its own. The earlier contract's is offered back once none of its offers is up and one opening window has passed, on a terminal only.
- **One order per payment** on every plan (`--max-count 1`).
- Eravon's automatic relisting stays off.
- **Not covered.** An offer Eravon leaves up for a paid order can still be bought from a saved link with an app of 0.1.6 or older. The shop never gives that link.
