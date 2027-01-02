# sulam-check (`apps/check`)

English | [中文](check.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

A static page that reads the chain from the visitor's browser and shows, for one service: its orders, refunds, payouts and donations, and whether it meets conformance level 1 ([Transparency and conformance (G1)](../proposal/mechanisms.md#transparency-and-conformance-g1)). There is no Sulam server behind it. The same code also runs as a command line, for guilds, scripts and tests.

The choices marked "(D<n>)" are listed under [Decisions](#decisions).

## What it never does

- It never shows a buyer's address (G1). It never sends a buyer's address in a request, and it never asks for the token transfers that fund an order. Those transfers name the buyer.
- It never asks for a wallet and never signs or sends anything.
- It shows the no-logs status as "claimed" (levels 1 and 2) or "attested" (level 3), never as a bare "no logs". In the MVP the page reads only level 1, so it always says "claimed".
- It loads nothing from a third party except the chain endpoints the visitor can see and change. There are no analytics, no fonts from other sites and no error reporting.
- A failed check is evidence, not a ruling. The page says so. A Galeed judge decides whether a deviation breaks Sulam's principles ([When a deviation is found](../proposal/mechanisms.md#transparency-and-conformance-g1)).
- It treats every judge and guild alike. It does not rate them, does not mark any as recommended, and does not check them against any list. There is no "Sulam guild", and the templates suggest no judge or guild.

## Naming a service

A service is named by its **chain and its Eravon seller key** (D2). One install sells on one chain with one seller key ([Chains](chains.md)). Every order it opens carries that key in Eravon's `Opened` event, so the key finds refunded orders too. A split address would find only released orders.

The page takes either of these:

- the chain and the seller address, for example `…/check/#base/0x<seller>`. The part after `#` is never sent to the web host;
- an Eravon payment link (`eravon://open?e=…`). The page decodes it (`eravon.link/1` §3.2), fetches the receipt of the transaction it names, takes the board's `Posted` log with the link's hash, and reads `chainId` and `order.sellerKey` from the listing (`eravon.link/1` §2.1, §2.2, §10).

An optional start block (`#base/0x<seller>/from=<block>`) shortens the scan. The page then says plainly that orders before that block were not read. Without it, the scan starts at the chain's first Eravon block (Eravon v0.1.7 `crates/eravon-literals/src/constants.rs`: Base 70,877,371; OP Mainnet 159,372,716; Ethereum mainnet 26,496,124; Sepolia 11,998,635).

The form starts on Base.

The operator's shop page links to the check page with its own chain and seller address. That link is a follow-up change in the [web app](web.md). The installer's last step then prints the link ([Setup flow](installer.md#setup-flow)).

A seller key that was moved on Galeed's succession book (`eravon.link/1` §10, "Rotation") is out of the MVP. The page reads only the key it was given.

## What level 1 checks

Level 1 has three items ([Transparency and conformance (G1)](../proposal/mechanisms.md#transparency-and-conformance-g1)). The page checks them for every split that any opened order pays, for every opened order, and for every plan on sale now.

| # | Item | How it is read | Passes when |
|---|---|---|---|
| L1.1 | The split is sulam-split as released | `eth_getCode(split)`, then keccak-256 of the code; the transaction that created the split (below); or the split's CREATE2 address from the recorded factory | The hash is one the release record lists (today `0xcd2645…daab`, `contracts/split/README.md`), and the split's creation is proved |
| L1.2 | The donation is at least 3% and goes to the maintainers | `donationBps()`, `donationRecipients()`, `contributors()`, `token()` on the split | `donationBps` ≥ 300 and equals the sum of the donation shares; all shares sum to 10000; every donation recipient is a maintainer address in the release record; no address appears twice; `token()` is the order's token and a token G4 allows on this chain ([Chains](chains.md)) |
| L1.3 | Each order has the 3-day window and the 100% refund level | The order's own terms, decoded from the calldata of the transaction that emitted its `Opened` event (`init(OrderTerms,…)`; Eravon v0.1.7 `Eravon.sol`, "the terms are in the init calldata and the Opened event") | `confirmWindow` = 259200 seconds (D5); the last rung's `buyerBps` = 10000 (D6); `sellerPayout` is a split that passes L1.1 and L1.2; `token` is the shop's token |

The code hash alone is not enough. It covers only the runtime code, and other creation code could write other storage, for example amounts already owed (`contracts/split/README.md`, "Code hash"). A split counts as conformant only when its creation transaction is proved, not on its code hash and getters alone ([Proving a split](split.md#proving-a-split)). The page proves it as the installer does:

- It finds the transaction by the split's `RecipientSet` events, which only the constructor emits (`contracts/split/src/SulamSplit.sol`). All of them must come from one transaction. It searches from Eravon's first block on the chain.
- The transaction must be a plain creation (no `to`) that succeeded. Its receipt must name the split as `contractAddress`.
- The split's address must be the last 20 bytes of keccak-256(rlp([sender, nonce])).
- Its input must be exactly sulam-split's creation code, followed by the ABI encoding of the token and the shares that the split's views return, with nothing after them. The release record lists the creation code. For the Sepolia preview it is `server/installer/assets/sulam-split.initcode.hex`.
- The transaction and the receipt are read on both endpoints, and the two must agree (D3).
- A split created by the [split factory](split-factory.md) is proved from its CREATE2 address: the getters' token and shares, the recorded factory and the released creation code must give the split's address ([Proving a split made by the factory](split-factory.md#proving-a-split-made-by-the-factory)). The page tries this first and needs no transaction for it. A split at an address that does not match is proved only by its creation transaction, as above.

A creation that is not found, or a read that fails, is "could not check". A creation that breaks any of these rules fails L1.1. L1.2 still reads the shares from the views. A proved creation means the views return the arguments the constructor was given.

L1.3 reads the order's real terms, not the listing. The contract does not check that an offer matches the document it names, so only the calldata shows what the order runs under. Eravon sends `init` straight from the party's key, not through Multicall3 (Eravon v0.1.5 `crates/eravon-standard/src/call.rs`, line 289). So the transaction's `to` is the order contract and its input is the `init` call. If `to` is anything else, the page cannot read the terms. That order shows "could not check", not "passed".

**Before buying.** The same L1.3 rules run on each plan on sale now. The page reads the seller's own listings from the Eravon board: `Posted` logs whose `poster` is the seller key (`eravon.link/1` §2.7, §6.2). For each one it checks that `sha256(terms.inline_md)` = `terms.hash` (`eravon.link/1` §2.1). It skips a plan that the seller revoked (`revoked(seller, termsHash)` on Eravon's logic) or whose `order.expiry` has passed. It reads the numbers only. It does not run Eravon's checks on signatures, judges or quotes. The Eravon app runs those before the buyer pays.

**Genuine orders.** An `Opened` event counts only when its emitter's code hash is the proxy code hash of an Eravon logic listed for the chain (Eravon v0.1.7 `CODEHASH.md`; `constants.rs`, `STANDARD_TABLE` and each network's `past`). Anyone can emit a fake `Opened` event naming any seller. The page ignores those and counts them as "ignored: not an Eravon order".

**Two contracts.** The page reads orders on every contract listed for the chain and says which one an order is on. A listing on an earlier contract is not counted as on sale, because it takes no new order.

**The Sepolia trial generation.** On Sepolia, Eravon also lists a past generation (logic `0x092d…1Bca`, `constants.rs`, `TRIAL_SEPOLIA`). Its ABI is older (Eravon v0.1.7 `crates/eravon-standard/past/trial/src/Eravon.sol`): `OrderTerms` has no `prev`, `status()` returns 14 values, and there is no `stage()`. The page decodes its `init` with that shape and takes the buyer's share from the order's own events (`Refunded`, `Settled`, `Ruled`, `Lapsed`) and its phase.

**Results.** Level 1 is **met** when every item passes for every order read, and for every split and plan. It is **not met** when any item fails. The page names the item and the order or plan. It is **could not check** when a read failed, when no release record covers the chain, when an order's terms could not be read, or when no order and no plan was found. The page never rounds "could not check" up to "met".

**Levels 2 and 3** are not read in the MVP. The page shows "Level 2: not read by this page" and "Level 3: not attested", and "No-logs: claimed".

## Reading the chain

All reads are JSON-RPC: `eth_blockNumber`, `eth_getLogs`, `eth_getCode`, `eth_call`, `eth_getTransactionByHash`, `eth_getTransactionReceipt`, `eth_getBlockByNumber`.

1. **Orders.** `eth_getLogs` for `Opened` with topic 2 = the seller key, from any address, in block ranges that adapt to the endpoint's limits. Topic 3 is the buyer. The decoder drops it at once.
2. **Genuine.** `eth_getCode` for each emitter. The code hash must be Eravon's proxy code hash.
3. **Terms.** `eth_getTransactionByHash` of each `Opened` log, decoded as `init`. Only the offer's seller-side fields are kept: `sellerPayout`, `token`, `amount`, `deliveryWindow`, `confirmWindow`, `ladder`, `termsHash`, `judge` and `guild`. `buyerKey`, `buyerPayout` and `openBy` are dropped by the decoder.
4. **State.** On each order contract, through Multicall3 (`0xcA11…CA11`, Eravon v0.1.7 `constants.rs`): `status()` (phase, `claimedAt`) and `stage()` (ended, buyer share in basis points). `stage()` also returns the buyer key; the decoder drops it.
5. **Events of the order.** `eth_getLogs` with the order contracts as the address list: `Refunded(cause)`, `Closed(…)`, `Settled`, `Ruled`, `Lapsed`, `Resigned`, `Disputed`, `DeliveryClaimed`. `Swept` is read only where its `who` topic is the split.
6. **Money into the split.** `eth_getLogs` on the token contract: `Transfer` with topic 2 = the split. A transfer from a genuine order of this seller is revenue. Any other transfer into the split is shown apart, as "not from this shop's orders".
7. **The split.** Views: `donationBps`, `donationRecipients`, `contributors`, `token`, `totalCredited`, `totalWithdrawn`, `owed`, `totalOwed`, `undistributed`. Events: `Withdrawn`, `Distributed`. Creation: `eth_getLogs` for `RecipientSet` on the split, then `eth_getTransactionByHash` and `eth_getTransactionReceipt` of that transaction.
8. **Plans on sale.** First `eth_getCode` of the Eravon board (`0x62D4…6420`, `CODEHASH.md`): its code hash must be the board's. Then `eth_getLogs` on the board: `Posted` with topic 1 = the seller key. Then `revoked(seller, termsHash)` on the logic.
9. **Times.** `eth_getBlockByNumber` for the blocks of `Opened` and `Closed`, once per block.

Results are kept in memory for the visit only (D7). Leaving the page forgets them.

## What the page shows

**For each order** (newest first):

- the order number as the Eravon app shows it: `<chain> · 0x<8 hex>…<4 hex>` of the order contract, with the full address to copy (D10);
- the plan: price, token and the first line of `goods_md` from its terms, as plain text. The terms come from the seller's own listing with the order's `termsHash` on the board; without one, the line is left out;
- opened (date), delivered (date, from `claimedAt`), ended (date);
- its state in plain words: waiting for delivery; delivered, refund window open until <date>; in dispute; released; refunded in full; ruled (buyer's share N%); settled (buyer's share N%); judge resigned; lapsed;
- for a refund, who ended it: the shop refunded (cause 3), the delivery window passed (cause 0), the judge's offer window passed (cause 1), not opened in time (cause 2), the buyer cancelled (cause 4) (`Eravon.sol`, `event Refunded`);
- the amount paid to the split by this order;
- the judge's address (named track) or the guild's address (guild track);
- its level-1 result (L1.3), with the reason when it fails.

**Totals:** orders opened; ended; released; refunded in full; partly refunded; open now; in dispute. Revenue paid to the split. Refunds: the sum of `amount × buyer share` over ended orders. Refund rate by count (ended orders with a buyer share above 0, out of all ended orders) and by amount.

**Payouts and donations**, per split: each recipient's address, its share, and whether it is a maintainer (named "Xray (XTLS)" or "Hysteria (apernet)" only where the release record names that address); credited, withdrawn and still owed; the undistributed balance; the list of withdrawals with dates. Donations are the maintainers' rows. Contributors' addresses are shown: they are the operator's side, public by G1.

**Plans on sale now:** price, the first line of `goods_md`, windows, the refund levels, and the L1.3 result. A window of whole days is shown in days; one under a day, or with part of a day, in hours and minutes ("2 h", "1 day 6 h").

**Conformance panel:** level 1 met, not met or could not check, with each item; the scanned block range; the endpoints used; the release record used; the lines for levels 2 and 3 and no-logs.

**Never shown:** buyer keys, buyer payout addresses, the `Opened` buyer topic, funding transfers, refund transfers to the buyer, `seatOf` parties. Orders that were never opened (for example, refused at screening) are not shown. They emit no `Opened` event, and their payment went back through Eravon. The page says this once, under the totals.

## What it needs from the release record

[Recording a release in Zikaron](release.md#recording-a-release-in-zikaron) gives sulam-check what it needs:

1. A machine-readable record per release, with at least: the accepted split runtime code hashes and creation codes; the minimum donation share (300); the maintainer addresses per chain; the required confirmation window (259200 seconds) and the refund rule (D5, D6); the tokens G4 allows per chain; the Eravon logic and proxy code hashes the release accepts.
2. The record's hash anchored by the authors' Zikaron identity, and a way to tell that it was not revoked. Zikaron's registry on Ethereum mainnet is `0x36Ea…809A`, from block 26,087,229 (Zikaron v0.2.4 `README.en.md`, "Networks"). Its `Anchored(author, hash)` event has both fields indexed (`ZikaronRegistry.sol`), so one `eth_getLogs` checks it.
3. The authors' Zikaron identity address, published in this repository, so the check build can pin it.

The build holds each recorded release's values in `apps/check/src/core/recorded.ts`, printed by `sulam-release check-record` from the release's manifest and defaults, so the page fetches no file at run time. The release root's keys are pinned in the same file. For a service off Sepolia, the page asks two Ethereum mainnet endpoints, one `eth_getLogs` each, whether the root's key anchored the entry in the block named there. Both must show it: otherwise L1.1 to L1.3 are "could not check". The page's notice lists these two endpoints with the others.

What the page does not check itself: that the entry records this manifest, and that it was not withdrawn. Both are in the ledger, not on the chain. The authors check them with `release/verify-record.sh` before adding a release, and mark a withdrawn one by hand.

With several releases, a split, factory, token, maintainer or Eravon generation that any of them accepts is accepted; the donation share, window and last refund level are the newest one's.

What each chain is compared with:

- **Sepolia:** the page compares against the values built from this repository (the split code hash in `contracts/split/README.md`, the split creation code in `server/installer/assets/sulam-split.initcode.hex`, the Xray address in [Revenue split (G2)](../proposal/mechanisms.md#revenue-split-g2)). It labels them "Sepolia test: compared with values built into sulam-check, not read from a release record" (D11).
- **Base, OP Mainnet, Ethereum mainnet:** the recorded releases, 0.1.0 first. Without one that covers the chain, L1.1 to L1.3 are "could not check: no release recorded in Zikaron yet".

In the code, `apps/check/src/core/release.ts` is the only place that holds these values. It returns, per chain, either a release record or the reason there is none. Nothing else in the check knows where they come from.

## Chain endpoints and the visitor's privacy

The page talks only to the endpoints shown on it. By default these are the ones Eravon lists for the chain (Eravon v0.1.7 `crates/eravon-literals/src/factory.rs`, `constants.rs`):

| Chain | Default endpoints |
|---|---|
| Base | `mainnet.base.org`, `base.gateway.tenderly.co`, `base-rpc.publicnode.com` |
| OP Mainnet | `mainnet.optimism.io`, `optimism.gateway.tenderly.co`, `optimism-rpc.publicnode.com` |
| Ethereum mainnet | `mainnet.gateway.tenderly.co`, `rpc.mevblocker.io`, `ethereum-rpc.publicnode.com` |
| Sepolia | `rpc.sepolia.ethpandaops.io`, `sepolia.gateway.tenderly.co`, `ethereum-sepolia-rpc.publicnode.com` |

The visitor can replace them with their own, including a node on their own machine (`http://127.0.0.1:…`).

Lists and per-order reads go to one endpoint. The level-1 items (the split's code and views, and the listings' numbers) are read again from a second endpoint run by another operator (D3). If the two answers differ, the item is "could not check". With only one endpoint, nothing can be cross-checked, so the level-1 items are "could not check" too. A visitor with their own node lists it first and a public endpoint second. This follows the rule Eravon and Galeed use: take a value only where the nodes asked agree (`eravon.link/1` §10).

Before the first read, the page shows which endpoints it will contact and what they learn. Nothing is sent until the visitor presses **Check** (D4). A link with the service in it fills in the form; it does not start the reads.

**What each endpoint operator can learn:**

- the visitor's IP address and the time;
- the headers the browser sends: `User-Agent`, `Accept-Language`, and `Origin`, which shows the request came from the sulam-check page;
- the seller key and split addresses in the queries. So the endpoint can link this IP to an interest in this service. In some countries, interest in a proxy service is itself sensitive;
- whatever it keeps of that. Each provider has its own logging policy, which Sulam does not control.

**What they cannot learn from the page:** any wallet of the visitor, since none is asked for. Nothing about buyers beyond what the chain already shows to anyone.

**The web host** (GitHub Pages, D9) learns the visitor's IP and that they loaded the page. It does not learn which service, because that is in the part after `#`.

To avoid these costs, the visitor can use their own node, Tor or a VPN, or run the page or the command line on their own machine.

The page sets `Referrer-Policy: no-referrer` and a Content Security Policy (as `<meta>`, since GitHub Pages cannot set headers). Scripts and styles come only from the page itself. Connections go only to `https:` endpoints and to `localhost`. It keeps nothing in cookies, local storage or IndexedDB.

## Hosting and running locally

- `apps/check` is its own Astro app, with English at `/check/` and Chinese at `/check/zh/` (D9). The Pages workflow builds the wiki and the check page and publishes one site. The check page goes under `check/`. The wiki's [conformance page](wiki.md) links to it.
- Unlike the wiki, the check page needs JavaScript: the reads run in the browser. Without JavaScript it shows one paragraph that says so and how to run the command line.
- It follows the wiki's look: system fonts, light or dark from the reader's setting, text contrast of at least 4.5:1.
- **Run locally:** `nix develop -c pnpm --filter @sulam/check build`, then `nix develop -c pnpm --filter @sulam/check preview`. This serves the page on `127.0.0.1`, so no web host is involved.
- **Command line:** `nix develop -c node apps/check/src/cli.ts --chain <chain> --seller <address> [--rpc <url>]… [--from-block <n>] [--json] [--lang en|zh]`. `--link <eravon://…>` names the service by an Eravon payment link instead of `--seller`. Node 24 runs the TypeScript directly. It prints the same results as the page, as text or JSON, and exits 0 for met, 1 for not met, 2 for could not check, 64 for bad arguments.
- The build is reproducible: two builds from one commit give the same bytes.

## Dependencies

- `astro`, the exact version the wiki pins (7.4.14), for the page.
- `@noble/hashes` at an exact version, for keccak-256 only. Browsers and Node have no keccak-256. SHA-256 comes from WebCrypto (D8).
- A small ABI decoder of its own, for the few shapes it reads. Its test vectors come from Foundry's `cast` in `nix develop`.
- Tests use Node's built-in test runner. No test framework is added.

This differs from [Core library](core.md), which said the check page uses shared types from `packages/core`. That library is Rust. The MVP check page has its own small TypeScript reader instead.

## Reading Eravon's contracts directly

AGENTS.md says to call Eravon through its command line instead of reimplementing its checks or contract calls. sulam-check is a documented exception to that rule (D1), and the exception is recorded here only:

- A browser cannot run the `eravon` command line, and `eravon` has no verb for another seller's history.
- So the page reads Eravon's contracts directly: events, views and calldata.
- It is read only. It never sends a transaction and never asks for a key.
- It does not repeat Eravon's checks on signatures, judges or quotes. The Eravon app runs those before a buyer pays.
- The exception covers `apps/check` only. Every other part of Sulam still calls `eravon …`.

## Out of scope for the MVP

- Levels 2 and 3: reading guild audits and hardware reports.
- Judges' names and records from Galeed (`Published` and `Anchored` logs on the registry `0x5dA2…04d8`, Galeed v0.1.4 `GaleedRegistry.sol`). The page shows judge and guild addresses only. A later version can show a judge's own name, labelled as the judge's own claim.
- Seller keys moved on the succession book (`0x3db7…668c`, the same address on Ethereum mainnet, OP Mainnet and Base). Reading it is the way to follow a moved key later (`eravon.link/1` §1, "the book's replay").
- Yearly plans as installment series (`series`, `prev`): each installment shows as its own order.
- Orders that were never opened.
- Comparing the terms' prose with the Sulam template.
- Checking the hashes of transparency reports (G10).
- A list or directory of services.
- A cache that lasts between visits, and log indexers (Eravon lists `logs.galeed.xyz`, `constants.rs`).
- Eravon's own checks compiled to WebAssembly.
- Legacy subscriptions from `--adopt`, which are never counted ([Two ways in](adopt.md)).

## Decisions

Decided by the user on 2026-12-18.

| # | Question | Decision |
|---|---|---|
| D1 | May the static page read Eravon's contracts directly? | Yes, as a read-only exception for `apps/check` ([Reading Eravon's contracts directly](#reading-eravons-contracts-directly)) |
| D2 | How is a service named? | Chain and seller key, also taken from an Eravon link |
| D3 | Which endpoints, and is the verdict cross-checked? | Eravon's three per chain; the level-1 items are read again from a second endpoint |
| D4 | Start reading on page load? | No. Only after **Check**, once the page has shown the endpoints and what they learn |
| D5 | What is "the 3-day window"? | `confirmWindow` exactly 259200 seconds |
| D6 | What is "the 100% refund level"? | The last rung's `buyerBps` is 10000 |
| D7 | Keep scan results between visits? | No. Memory only in the MVP |
| D8 | Which libraries? | `@noble/hashes` for keccak-256 and a small ABI decoder of its own |
| D9 | Where does the page live? | Its own app, `apps/check`, published under `/check/` of the [project site](site.md) |
| D10 | Link orders to a block explorer? | No. The order address is shown to copy. Splits and recipients may link to an explorer |
| D11 | What is compared before the first release is recorded? | On Sepolia, the values built from this repository, labelled "Sepolia test: compared with values built into sulam-check, not read from a release record". On the other chains, "could not check" |
| D12 | Record the check page's own build hash in the release record? | Yes, once releases are recorded, after the MVP |
