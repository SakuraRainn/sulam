# How the guarantees work

English | [中文](mechanisms.zh.md)

Part of [PROPOSAL.md](../../PROPOSAL.md).

## Payment (G3, G4)

Every payment goes into an Eravon order contract and meets G3.

**MVP: the Eravon app (call and return)**

Eravon 0.1.2 lets a website hand a payment to the Eravon app and get the buyer back afterwards (Eravon manual §5.13).

1. On the operator's site, the buyer picks a plan and presses **Pay with Eravon**. The site opens `eravon://launch?e=<payment link>&back=<return address>`.
2. The Eravon app (desktop or Android) opens on the payment page and runs its own checks: the terms, the seller's registration, the judge details and quotes, and that the offer isn't revoked.
3. The buyer picks a judge or guild and pays from the app's built-in wallet, or by QR code / "Open in wallet" from another wallet. Only the shop's one token is offered: USDC or USDT on Base, OP Mainnet or Ethereum mainnet.
4. Once the money reaches the order, Eravon sends the buyer back to the operator's site with the receipt, the chain and the order address.
5. The operator's server checks the receipt and the chain before treating the order as paid. A return can be forged; only these checks count.

Why this first:
- **No Sulam checkout to build, host or verify.** Eravon's own checks run in Eravon's own app, so there is nothing to compile to WebAssembly and no page hash to audit.
- **Harder to fake.** Payment happens in an installed app, not a web page that a fake site could copy.

Limits:
- The buyer must install Eravon. There is no iPhone app yet.
- Browser extension wallets and WalletConnect are not offered directly.
- If Eravon isn't installed, the operator's site shows how to install it.

**Later: the Sulam checkout window**

A PayPal-style popup for buyers who can't or won't install Eravon (for example on iPhone). It would pay the same Eravon order from a browser extension or a WalletConnect phone wallet. Its design rules, to be kept when it is built:
- a popup window, not a frame, so the buyer sees the address bar;
- it never holds keys or funds;
- one published build, its hash recorded in Zikaron and checked in level-2 audits;
- it opens only on a direct click;
- it reuses Eravon's checks rather than rewriting them.

## Plans, delivery and refunds (G5)

| Eravon setting | Default |
|---|---|
| Opening | Manual, after screening ([Sanctions screening](operator-duties.md#sanctions-screening)); "Open on payment" is off |
| Delivery window | Short (proposed: 1 hour), since provisioning is automatic |
| Confirmation window | 3 days |
| Refund levels | 0% … 100%, with 100% when the refund rule below is met (written into the terms) |
| Case fee | Paid by the seller at every level above 0% |

- Delivery means handing over the subscription link. Only a hash of what was delivered goes on chain; the link itself is sent privately.
- The refund clock starts when the link is delivered, not when the buyer pays.
- If the buyer doesn't ask for a refund within 3 days, the payment is released to the service's split contract.

**Plans**

- **Monthly** (default): each month is its own Eravon order with its own refund window.
- **Yearly as 12 installments** (after the MVP): one Eravon installment per month. The buyer can pay all of them at once, but each month's money stays in escrow until that month starts, and comes back if an earlier month is refunded. If the operator disappears in month 4, months 5–12 are not lost.

**The refund window**

- For **3 days** after delivery, the buyer can get a full refund, no questions asked.
- During those 3 days, the subscription runs at **full speed** but is capped at **10% of the plan's traffic**. The node enforces the cap, so nobody can use a whole plan and then ask for their money back.
- **Trial nodes.** An operator can mark some nodes as trial nodes. During the 3 days, the subscription lists only those. When the cap lifts, it lists every node, and the buyer's app picks this up at its next refresh. The shop page says this before payment, with the regions of the trial nodes and of the others. Trial nodes run the same software and should be in the same regions as the rest, so the trial shows what the service is like. An operator who marks no trial node offers every node during the window, as today.
- The cap lifts to the full plan when either:
  - the 3 days pass with no refund (the payment is released to the split), or
  - the buyer presses **Keep and unlock**. The dashboard opens the order in the Eravon app, where the buyer confirms it. Eravon can also hand out a signed confirmation, which the operator's server submits so the buyer pays no gas. Either way, the payment is released to the operator at once and the refund window ends; the control server sees this on chain and lifts the cap. The dashboard says plainly that unlocking gives up the refund.
- After the MVP, for yearly plans sold as installments, each month has its own window and its own cap of 10% of that month's traffic.
- Within the window, the buyer can also open a dispute about quality instead of asking for a refund ([Disputes about quality](#disputes-about-quality)). After the window the order is closed and its money released, so a judge has nothing left to rule on.

**How a refund works**

1. The buyer presses **Refund** in the dashboard at any time during the window.
2. The operator's server refunds the order through Eravon and revokes the credential. Outside a dispute, Eravon lets the seller refund at any time: the buyer gets the full price back. The judge keeps the standing fee the operator paid when the case opened; that is the operator's cost. No dispute is opened, so the buyer pays no case fee and no ruling is needed.
3. If the operator doesn't refund, the buyer requests a refund in Eravon. The terms tell the judge to rule 100% for any request made within the window.

**What abuse still costs:** someone can use up to 10% of a plan and then get a refund. Each refund costs the operator that traffic and the judge's standing fee, and costs the buyer the gas for a new order. Sanctions screening and per-wallet limits catch obvious repeat abuse.

**Harvesting node addresses.** Anyone who buys a plan learns the addresses of the nodes in their subscription, and a censor can buy plans to collect addresses and block them ([XTLS/BBS#32](https://github.com/XTLS/BBS/issues/32)). With a full refund, that costs only gas. Trial nodes limit it: an order that is refunded only ever sees the trial nodes, so learning the other nodes means paying for a plan and giving up the refund. A trial node that gets blocked is replaced; it is cheap to replace by design. This does not stop a censor who pays in full.

## Revenue split (G2)

Eravon's settlement pays only the buyer, the seller and the judge. So each service's Eravon **payout address is its split contract**:

```
Buyer pays → Eravon escrow → (3 days pass) → released to the split contract
                                                ├─ 3%   → VLESS / Hysteria maintainers
                                                └─ rest → contributors, by fixed shares
                                                          (e.g. operator 30%, node host A 35%, node host B 35%)
```

- **Immutable, with no owner.** Shares are fixed when the split is deployed. No one can redirect money later. Changing who is in the split means deploying a new split and publishing new product versions that pay to it.
- **Recipients withdraw their own share.** USDC and USDT let their issuers (Circle and Tether) freeze any address. If the contract pushed payments out and one recipient were frozen, every payment would fail. So the contract keeps a balance per recipient, and each one withdraws their own.
- **Anyone can trigger a distribution,** so no single party has to be online.
- **Only released payments are split.** Refunded orders produce no donation and no contributor revenue. The judge fee is paid out by Eravon before the split.
- **The authors are never a recipient.** The software does not include a fee to the authors.
- **Shares by usage are out of the MVP.** Paying node hosts by traffic carried would need per-node traffic totals reported to the split. The contract can't see traffic, so this brings trust back in. Fixed shares only for now.

**Maintainer addresses.** Each maintainer's share goes to one fixed EVM address that the project itself publishes. A share cannot wait for a claim: a contract with no owner can't check who is claiming.

- Xray (XTLS): `0xDc3Fe44F0f25D13CACb1C4896CD0D321df3146Ee`, published in the Xray-core README and in [XTLS/Xray-core#3668](https://github.com/XTLS/Xray-core/issues/3668) for ETH/USDT/USDC. It is an account held by a private key, not a contract, so the same address receives on every chain Sulam supports: Ethereum mainnet, OP Mainnet and Base. Checked on chain on 2026-12-20: XTLS has sent transactions from it on all three, and it held USDC on Ethereum and OP Mainnet and USDT on Ethereum. A question to XTLS about OP Mainnet ([XTLS/Xray-core#7668](https://github.com/XTLS/Xray-core/discussions/7668), 2026-12-16) has no answer yet; the check on chain is enough to use it.
- Hysteria (apernet): no EVM address yet; its Donation page lists GitHub Sponsors, NOWPayments and Monero. Asked for one by email on 2026-12-16. Until one is published, the whole 3% goes to Xray. Once it exists, new splits divide the 3% between the two.

**A donation, not sponsorship.** Sulam and the services built with it never say that Xray or Hysteria sponsor or endorse them. XTLS takes no sponsorship from 机场 or VPS sellers, and nothing here asks for a listing in return. A shop page may say only: "3% of every released payment is donated to the upstream projects," with the addresses.

**Who answers to the buyer**

- **The operator alone.** The Eravon order is between the buyer and the operator. Every refund and ruling comes from that order's own escrow. Node hosts and other contributors are never a party to it.
- **Contributors are partners, not sellers.** They share only in released revenue. When a server goes down and the buyer is refunded, nothing from that order reaches the split, so every contributor loses that order's income automatically. No second escrow or second judge is needed.
- **Who is in the split is the operator's choice.** If one contributor keeps causing refunds, the operator removes them: a new split, and new product versions that pay to it.
- **Servers rented from a hosting company are a cost, not a contributor.** The operator pays the hosting bill. The split is only for people who co-own the service.
- **Later, not in the MVP:** bonds posted by node hosts, or pay by measured uptime. Only worth it for marketplace-style services with many unrelated hosts.

## Transparency and conformance (G1)

sulam-check reads the public chain for any service and shows:

- Every order: the amount, its state, and whether it ended released, refunded or ruled. Buyer addresses are never shown.
- Total revenue, total refunds and the refund rate.
- Donations paid to each maintainer, and each contributor's payouts.
- The service's conformance level (below).

**Three levels of conformance**

| Level | What is checked | Who checks | What it can't see |
|---|---|---|---|
| **1. On chain** | The split contract matches the bytecode recorded in Zikaron; the donation share is at least 3%; the Eravon terms have the 3-day window and the 100% refund level | sulam-check, automatically. No one decides anything. | Anything on the servers. A fork can keep these identical and strip only the node safeguards. |
| **2. Audited** | Verifiers buy a subscription and test the nodes from outside: outbound port 25 blocked, no inbound ports, connection caps. They also check that the operator publishes transparency reports. (Once the checkout window exists, they also check that the page the operator serves matches the build recorded in Zikaron.) | An independent Galeed guild, using the published audit checklist | Logging, sanctions screening, and misbehaviour that happens only some of the time |
| **3. Attested** | The node runs in a confidential VM (AMD SEV-SNP or Intel TDX). The CPU signs a report of what the VM booted, configuration included. The report must match the release recorded in Zikaron. | A verifier compares the report to Zikaron | It relies on trusting AMD or Intel. Only some cloud providers offer it, and it costs more. |

Only level 3 can show that the running program is the published one, and so that it keeps no logs (G6). At levels 1 and 2, no-logs is only **claimed**: logging is invisible from outside, so no test can catch it, and the operator could run other software on the same server. Level 3 is optional: operators who can prove G6 have a real selling point. Wherever a service is shown (sulam-check, the operator's site, listings), its no-logs status appears as "claimed" or "attested", never as a bare "no logs".

Even level 3 has a limit. It proves the software inside the VM keeps no logs, but someone outside the VM, such as the cloud provider or the operator through their cloud account, can still see which destinations the server connects to. Traffic content stays encrypted.

**When a deviation is found**

1. **Evidence:** a failed level-1 check, a failed level-2 test, or a level-3 report that doesn't match Zikaron.
2. **Judgment:** a Galeed judge decides whether the deviation breaks Sulam's published text: the audit checklist, the list of changeable settings (`release/changeable.toml`) and the release recorded in Zikaron. A setting on the changeable list is not a deviation. Nor is a security fix the operator applies before the authors release it, if the ruling names the fix and the advisory it answers. Where the published text does not settle a case, the ruling says so, and the gap is closed by a public change to Sulam's text, not by the judge's reading of the authors' intent. A plain hash comparison can't tell these cases apart; a judge can.
3. **Consequence:** the operator loses that conformance level, and the guild's published results show it as lost. This is not an Eravon refund case, since no buyer order is involved.

The authors write the software and the audit checklist. A conformance result counts because anyone can repeat it from the published checklist and report, not because of who ran it. A guild run by an author has no more weight than any other, and says that an author runs it. No result depends on whether the shop names that guild as its judge.

A published result names the shop and holds the hash of the full test report, but never node addresses, subscription links or buyer data: a censor could collect them ("Harvesting node addresses" in [Plans, delivery and refunds (G5)](#plans-delivery-and-refunds-g5)). The full report is shown to a judge or another guild on request.

## Disputes about quality

Within the 3-day window, a buyer who believes the service doesn't match the plan can open a dispute in the Eravon app instead of asking for a refund:

1. The judge sends a Galeed verifier to test the nodes listed in the subscription.
2. The verifier signs a report covering reachability, handshakes and speed.
3. The judge rules on a refund level based on that report.

After the window, Eravon allows no dispute. A longer window that keeps quality disputes open is an open question ([Open questions](../../PROPOSAL.md#open-questions)).

## Termination after the refund window (G9)

If the operator cuts off a subscription after the 3-day window (for an acceptable-use breach, for example), the Eravon order is already closed and its money released. A judge could still hear an appeal, but has nothing to enforce it with. G9 stays a goal until Eravon has a long-term escrow contract type. Until then, the operator's terms say plainly what happens to the remaining time, and every termination is counted in the transparency report.
