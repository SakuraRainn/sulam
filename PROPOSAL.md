# Sulam — Project Proposal

English | [中文](PROPOSAL.zh.md)

Status: draft · 2026-12-02

## 1. Summary

Sulam is open-source software for running a **transparent proxy subscription service** (in Chinese, 机场). It runs VLESS and Hysteria 2 nodes, sells subscriptions through Eravon escrow, handles disputes through Galeed judges, and splits revenue automatically and publicly among the people who run the service.

Sulam is a tool, not a service. Its authors publish the code. They do not operate a service, sell subscriptions, or take a share of any revenue. Anyone who wants to run a service sets it up with Sulam, runs it under their own law, and keeps their share.

Every service built with Sulam ships with the same defaults: escrowed payment, a 3-day refund, no activity logs, public accounts, and a fixed donation to the upstream protocols. Each release is recorded in Zikaron, so there is a permanent public record of what the original program is. Anyone can check on chain whether a service has kept the defaults. Independent Galeed guilds test whether its servers run the program as published, and a judge decides whether any deviation breaks Sulam's principles.

## 2. Problem

Buying from a proxy service today means trusting the provider blindly:

- The buyer pays up front, often through a payment channel that can't be traced and gives no way to get money back.
- When nodes go down or speeds fall below what was advertised, the buyer has no recourse beyond complaining.
- Providers profit from open-source protocols (Xray/VLESS, Hysteria) that are maintained mostly by volunteers, and usually give nothing back.
- Buyers can't tell honest providers from ones that run off with the money.
- When several people run a service together (one sells, others host nodes), revenue sharing rests on private trust between them.

Existing panel software for 机场 (§8) makes running a service easy but builds in none of these protections.

## 3. Roles

| Role | Who | What they do |
|---|---|---|
| **Authors** | Sulam's developers | Write and publish the software. Operate nothing and take no revenue. |
| **Operator** | Whoever sets up a service | Publishes plans, runs the operator console, handles abuse and legal requests, and is responsible under their own law. |
| **Contributors** | The operator plus anyone who runs nodes or support for the service | Receive a fixed share of released revenue through the split contract. |
| **Buyer** | Anyone with a self-custody wallet | Pays, uses the subscription, and can ask for a refund or raise a dispute. |
| **Judge / guild / verifier** | Registered in Galeed | Rule on disputes; test nodes when a judge sends a verifier. |
| **Upstream maintainers** | Xray/XTLS (VLESS), apernet (Hysteria) | Receive a fixed donation share from every service. |

## 4. Guarantees

These are the defaults every Sulam service ships with. An operator can change the code, but a service that does is no longer "Sulam-conformant", and the conformance check (§6.4) shows it.

| # | Guarantee | How it can be checked |
|---|---|---|
| G1 | Every transaction and balance **on the operator's side** (orders, refunds, payouts, donations) is public and searchable on chain. Sulam's own tools never show buyers' addresses. They are still visible to anyone who looks up an order contract on a block explorer, since that's how the chain works. | Any block explorer: order contracts, split contract, payouts. |
| G2 | A fixed percentage of revenue (**X%, TBD**) goes to the upstream maintainers of VLESS (Xray-core, XTLS project) and Hysteria (apernet). | The split contract's code and shares (§6.3). |
| G3 | Buyers pay only from a crypto wallet they control: the Eravon app's built-in wallet, or (once the checkout window exists, §6.1) a browser extension (MetaMask, Phantom, Rabby and the like) or a phone wallet connected through WalletConnect. No cards, no paying from an exchange account, and no wallet hosted by a third party, including email or social logins (Google, X and so on). | Payment goes only through Eravon; every payment comes from an ordinary wallet address on chain. |
| G4 | Payment is in ERC-20 tokens only. For the MVP, only **USDC on OP Mainnet or Ethereum mainnet** is accepted. OP Mainnet is the default because gas there is much cheaper. | The order contracts' token address. |
| G5 | **Refund guarantee.** Within **3 days** of delivery, the buyer gets a full refund, no questions asked. During those 3 days the subscription runs at full speed but is capped at **10% of the plan's traffic**. The buyer can lift the cap early by confirming the order, which gives up the refund. | The product's published Eravon terms: confirmation window and refund levels. The cap is enforced by the node software. |
| G6 | **No activity logs in Sulam's software.** Sulam's node software keeps no record of buyers' source IPs, connection history, destinations, DNS queries or traffic content. It keeps only what the service needs to run (§7.3). Sulam can't stop an operator from logging with other software on their servers, so every service shows how its no-logs promise is backed: **claimed** or **attested**. | **Attested** (level 3): a hardware report shows the server runs only the release recorded in Zikaron (§6.4). **Claimed** (levels 1–2): only the operator's word and the open-source code. |
| G7 | **Acceptable use.** The service may not be used for the specific crimes listed in the policy (§7.1). Censorship circumvention, private communication and lawful security research are explicitly allowed. | The published policy. |
| G8 | **Legal process.** The operator answers valid, verified legal requests under the law that applies to them. They hand over only data they actually hold, and never data that was never collected. | Published law-enforcement guide; transparency reports. |
| G10 | **Transparency reports.** Every quarter, the operator publishes aggregate counts: abuse complaints, suspensions, legal requests, data actually handed over, appeals and reinstatements. No identities, wallets or evidence. | Each report's hash anchored on chain. |

**Goal (not yet a guarantee)**

| # | Goal | Blocked on |
|---|---|---|
| G9 | **Appealing a termination.** A buyer whose service is cut off can appeal to an independent judge, and the ruling is enforced from money still held in escrow. | Eravon needs a long-term escrow contract type that releases the buyer's payment gradually over the subscription. Today the money is released after the confirmation window, so there's nothing left for a later ruling to act on. |

## 5. Building blocks

### 5.1 Eravon: selling and escrow

- Each plan (for example "100 GB / 30 days") is published as an Eravon product with a payment link.
- Each order deploys its own Eravon standard contract (an EIP-1167 proxy) that holds the buyer's USDC in escrow.
- Each product sets a delivery window and a confirmation window, plus refund levels from 0% to 100%.
- For each product, the operator chooses which judges and guilds to offer. When paying, the buyer picks one of them. If the buyer picks a guild, the guild draws one of its members to sit on the case. If only one candidate is offered, the buyer has no real choice.
- In a dispute, that judge rules on which refund level applies.

### 5.2 Galeed: judges, guilds and verifiers

- Judges publish covenants and rule on cases. Guilds vouch for their judges.
- Verifiers carry out tasks that judges dispatch. For Sulam, that means testing node reachability, protocol handshakes, speed and how much traffic was actually used, then signing a report.
- Every ledger is anchored to the registry contract, which stands at the same address on Ethereum mainnet and OP Mainnet. (Zikaron release records stay on Ethereum mainnet, §5.3.)
- Guilds also audit Sulam operators for conformance (§6.4).

### 5.3 Zikaron: the record of each release

- Zikaron keeps a signed, append-only ledger of content hashes, anchored on Ethereum.
- For each Sulam release, the authors sign into Zikaron:
  - the hashes of the sulam-node and operator-console builds (and the checkout window's, once it exists);
  - the split contract's bytecode hash;
  - the default configuration;
  - the list of settings operators may change.
- Builds are reproducible: anyone can rebuild from source and get exactly the hashes in Zikaron.
- The Zikaron record is the reference for "the original program" in every conformance check (§6.4).

### 5.4 Sulam's own components (to be built)

| Component | What it does |
|---|---|
| **sulam-node** | Configures Xray (VLESS) and Hysteria 2 on a server with the network defaults (§7.2). Manages each subscription's credential and traffic counter. Keeps no activity logs. |
| **Operator console** | Publishes plans as Eravon products, screens each paid order before opening it (§7.4), provisions subscriptions, handles suspensions and abuse cases, and produces transparency reports. |
| **sulam-split** | The split contract: immutable, no owner, pays the donation and the contributors (§6.3). |
| **sulam-check** | A public, read-only page anyone can run. For any service, it reads the chain and shows its orders, refunds, payouts and donations, and whether it is Sulam-conformant (§6.4). |
| **Checkout** (later) | A PayPal-style payment window for buyers without the Eravon app. In the MVP, the Eravon app is the checkout (§6.1). |

## 6. Design

### 6.1 Payment (G3, G4)

Every payment goes into an Eravon order contract and meets G3.

**MVP: the Eravon app (call and return)**

Eravon 0.1.2 lets a website hand a payment to the Eravon app and get the buyer back afterwards (Eravon manual §5.13).

1. On the operator's site, the buyer picks a plan and presses **Pay with Eravon**. The site opens `eravon://launch?e=<payment link>&back=<return address>`.
2. The Eravon app (desktop or Android) opens on the payment page and runs its own checks: the terms, the seller's registration, the judge details and quotes, and that the offer isn't revoked.
3. The buyer picks a judge or guild and pays from the app's built-in wallet, or by QR code / "Open in wallet" from another wallet. Only USDC on OP Mainnet or Ethereum mainnet is offered.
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

### 6.2 Plans, delivery and refunds (G5)

| Eravon setting | Default |
|---|---|
| Opening | Manual, after screening (§7.4); "Open on payment" is off |
| Delivery window | Short (proposed: 1 hour), since provisioning is automatic |
| Confirmation window | 3 days |
| Refund levels | 0% … 100%, with 100% when the refund rule below is met (written into the terms) |
| Case fee | Paid by the seller at every level above 0% |

- Delivery means handing over the subscription link. Only a hash of what was delivered goes on chain; the link itself is sent privately.
- The refund clock starts when the link is delivered, not when the buyer pays.
- If the buyer doesn't ask for a refund within 3 days, the payment is released to the service's split contract.

**Plans**

- **Monthly** (default): each month is its own Eravon order with its own refund window.
- **Yearly as 12 installments**: one Eravon installment per month. The buyer can pay all of them at once, but each month's money stays in escrow until that month starts, and comes back if an earlier month is refunded. If the operator disappears in month 4, months 5–12 are not lost.

**The refund window**

- For **3 days** after delivery, the buyer can get a full refund, no questions asked.
- During those 3 days, the subscription runs at **full speed** but is capped at **10% of the plan's traffic**. The node enforces the cap, so nobody can use a whole plan and then ask for their money back.
- The cap lifts to the full plan when either:
  - the 3 days pass with no refund (the payment is released to the split), or
  - the buyer presses **Keep and unlock**. The dashboard opens the order in the Eravon app, where the buyer confirms it. Eravon can also hand out a signed confirmation, which the operator's server submits so the buyer pays no gas. Either way, the payment is released to the operator at once and the refund window ends; the control server sees this on chain and lifts the cap. The dashboard says plainly that unlocking gives up the refund.
- For yearly plans sold as installments, each month has its own window and its own cap of 10% of that month's traffic.
- After the window, the buyer can still raise a dispute about quality (§6.5).

**How a refund works**

1. The buyer presses **Refund** in the dashboard at any time during the window.
2. The operator's server refunds the order through Eravon and revokes the credential. Outside a dispute, Eravon lets the seller refund at any time: the buyer gets the full price back. The judge keeps the standing fee the operator paid when the case opened; that is the operator's cost. No dispute is opened, so the buyer pays no case fee and no ruling is needed.
3. If the operator doesn't refund, the buyer requests a refund in Eravon. The terms tell the judge to rule 100% for any request made within the window.

**What abuse still costs:** someone can use up to 10% of a plan and then get a refund. Each refund costs the operator that traffic and the judge's standing fee, and costs the buyer the gas for a new order. Sanctions screening and per-wallet limits catch obvious repeat abuse.

### 6.3 Revenue split (G2)

Eravon's settlement pays only the buyer, the seller and the judge. So each service's Eravon **payout address is its split contract**:

```
Buyer pays → Eravon escrow → (3 days pass) → released to the split contract
                                                ├─ X%   → VLESS / Hysteria maintainers
                                                └─ rest → contributors, by fixed shares
                                                          (e.g. operator 30%, node host A 35%, node host B 35%)
```

- **Immutable, with no owner.** Shares are fixed when the split is deployed. No one can redirect money later. Changing who is in the split means deploying a new split and publishing new product versions that pay to it.
- **Recipients withdraw their own share.** USDC lets Circle freeze any address. If the contract pushed payments out and one recipient were frozen, every payment would fail. So the contract keeps a balance per recipient, and each one withdraws their own.
- **Anyone can trigger a distribution,** so no single party has to be online.
- **Only released payments are split.** Refunded orders produce no donation and no contributor revenue. The judge fee is paid out by Eravon before the split.
- **The authors are never a recipient.** The software does not include a fee to the authors.
- **Shares by usage are out of the MVP.** Paying node hosts by traffic carried would need per-node traffic totals reported to the split. The contract can't see traffic, so this brings trust back in. Fixed shares only for now.

**Open:** confirm that the Xray/XTLS and Hysteria/apernet maintainers publish Ethereum addresses that accept USDC. If they don't, hold their share in the split contract until they claim it.

**Who answers to the buyer**

- **The operator alone.** The Eravon order is between the buyer and the operator. Every refund and ruling comes from that order's own escrow. Node hosts and other contributors are never a party to it.
- **Contributors are partners, not sellers.** They share only in released revenue. When a server goes down and the buyer is refunded, nothing from that order reaches the split, so every contributor loses that order's income automatically. No second escrow or second judge is needed.
- **Who is in the split is the operator's choice.** If one contributor keeps causing refunds, the operator removes them: a new split, and new product versions that pay to it.
- **Servers rented from a hosting company are a cost, not a contributor.** The operator pays the hosting bill. The split is only for people who co-own the service.
- **Later, not in the MVP:** bonds posted by node hosts, or pay by measured uptime. Only worth it for marketplace-style services with many unrelated hosts.

### 6.4 Transparency and conformance (G1)

sulam-check reads the public chain for any service and shows:

- Every order: the amount, its state, and whether it ended released, refunded or ruled. Buyer addresses are never shown.
- Total revenue, total refunds and the refund rate.
- Donations paid to each maintainer, and each contributor's payouts.
- The service's conformance level (below).

**Three levels of conformance**

| Level | What is checked | Who checks | What it can't see |
|---|---|---|---|
| **1. On chain** | The split contract matches the bytecode recorded in Zikaron; the donation share is at least X%; the Eravon terms have the 3-day window and the 100% refund level | sulam-check, automatically. No one decides anything. | Anything on the servers. A fork can keep these identical and strip only the node safeguards. |
| **2. Audited** | Verifiers buy a subscription and test the nodes from outside: outbound port 25 blocked, no inbound ports, connection caps. They also check that the operator publishes transparency reports. (Once the checkout window exists, they also check that the page the operator serves matches the build recorded in Zikaron.) | An independent Galeed guild, using the published audit checklist | Logging, sanctions screening, and misbehaviour that happens only some of the time |
| **3. Attested** | The node runs in a confidential VM (AMD SEV-SNP or Intel TDX). The CPU signs a report of what the VM booted, configuration included. The report must match the release recorded in Zikaron. | A verifier compares the report to Zikaron | It relies on trusting AMD or Intel. Only some cloud providers offer it, and it costs more. |

Only level 3 can show that the running program is the published one, and so that it keeps no logs (G6). At levels 1 and 2, no-logs is only **claimed**: logging is invisible from outside, so no test can catch it, and the operator could run other software on the same server. Level 3 is optional: operators who can prove G6 have a real selling point. Wherever a service is shown (sulam-check, the operator's site, listings), its no-logs status appears as "claimed" or "attested", never as a bare "no logs".

Even level 3 has a limit. It proves the software inside the VM keeps no logs, but someone outside the VM, such as the cloud provider or the operator through their cloud account, can still see which destinations the server connects to. Traffic content stays encrypted.

**When a deviation is found**

1. **Evidence:** a failed level-1 check, a failed level-2 test, or a level-3 report that doesn't match Zikaron.
2. **Judgment:** a Galeed judge decides whether the deviation breaks Sulam's principles. Not every deviation does: an urgent security patch the authors haven't released yet, or a setting on the published list of changeable settings, does not. A plain hash comparison can't tell these apart; a judge can.
3. **Consequence:** the operator loses that conformance level and the guild's listing. This is not an Eravon refund case, since no buyer order is involved.

The authors write the software and the audit checklist. They do not decide who is conformant: guilds do, by evidence anyone can check.

### 6.5 Disputes about quality

Beyond the 3-day refund, a buyer who believes the service doesn't match the plan can raise it with the judge:

1. The judge sends a Galeed verifier to test the nodes listed in the subscription.
2. The verifier signs a report covering reachability, handshakes and speed.
3. The judge rules on a refund level based on that report.

### 6.6 Termination after the refund window (G9)

If the operator cuts off a subscription after the 3-day window (for an acceptable-use breach, for example), the Eravon order is already closed and its money released. A judge could still hear an appeal, but has nothing to enforce it with. G9 stays a goal until Eravon has a long-term escrow contract type. Until then, the operator's terms say plainly what happens to the remaining time, and every termination is counted in the transparency report.

## 7. Operator duties: legal, abuse and compliance

Each operator runs their service under the law that applies to them. Sulam provides the tools and defaults below; using them responsibly is the operator's job.

### 7.1 Acceptable use policy (template)

The policy lists specific banned acts: unauthorized intrusion, DDoS attacks, spreading malware, spam, phishing and fraud, identity theft, ransomware, and CSAM. It deliberately does not say "don't break any country's law", since that would turn reading banned news into a breach of contract.

### 7.2 Network defaults (in sulam-node)

These limits need no logs:
- outbound SMTP (port 25) is blocked;
- no inbound port forwarding;
- the nodes' management network is kept separate from user traffic;
- caps on concurrent connections;
- protection against denial-of-service attacks at the network level;
- each plan's traffic quota.

There is no deep packet inspection and no automated scanning of content.

### 7.3 Data retention

| Kept | Never kept |
|---|---|
| Order ID, payment transaction hash (already public on chain), service credential and expiry date, traffic remaining, suspension status, overall server load | Source IPs, connection history, destination history, DNS queries, traffic content |

Evidence in an abuse case is kept only as far as needed and only as the law requires.

### 7.4 Sanctions screening

"Open on payment" is off by default. Before opening each paid order, the operator console:
1. checks the paying address against sanctions lists (for example the OFAC SDN list) and blockchain risk data;
2. blocks checkout from regions the operator's law forbids serving.

An order that fails is never opened, and its delivery window lapses. **Open:** some sanctions regimes require a sanctioned payer's funds to be frozen and reported rather than returned. Each operator needs advice on how that works with escrow nobody controls.

### 7.5 Handling abuse

When a complaint or legal request comes in:
1. Verify that it is genuine and which law applies.
2. If it can't be tied to a specific subscription (for example, only a shared node IP and a time), say so honestly, tighten network protections where useful, and don't guess or punish anyone.
3. If there is credible evidence that points to a specific subscription, suspend that subscription, preserve and report as the law requires, and record the outcome.
4. Publish the aggregate counts in the transparency report (G10).

### 7.6 Questions every operator should take to counsel

- Whether a paid proxy service is legal where they live, and which regions they may serve.
- Sanctions: blocking versus returning funds held in escrow.
- Export controls on encrypted services, where they apply.
- Tax on USDC income, and business registration.
- Liability protections for a pure transit provider in their jurisdiction.

### 7.7 What Sulam can and cannot prevent

Software cannot fully stop unlawful use, and no other proxy or VPN software can either. Sulam does four things:

1. **Lawful defaults.** Network limits, sanctions screening, the use-policy template, the abuse workflow and transparency reports come built in (§7.1–7.5).
2. **Visibility.** Removing a safeguard costs the operator its conformance level (§6.4). Buyers, judges and hosting providers can see that.
3. **Refusal by others.** Guilds and judges choose which operators they serve, and can refuse those that aren't conformant or ignore abuse. Hosting providers drop operators that generate abuse. Circle can freeze USDC at sanctioned or criminal addresses.
4. **Nothing built for crime.** The authors never advertise to criminals, never present Sulam as protection from law enforcement, and never add features whose main purpose is crime, such as bulletproof hosting, residential exit IPs, or inbound ports for hosting services.

What stays unsolved: a determined operator can fork the code, strip every safeguard, and serve criminals. Sulam can't prevent that. Such a service fails conformance, loses every listing, and has no judges willing to serve it. The authors have no part in it and receive nothing from it.

An operator can also log buyers' traffic with other software on their own servers. Sulam can't detect this below level 3, and even level 3 can't stop the network around a server from being watched. Sulam's answer is to say so plainly ("claimed" vs "attested") rather than promise more than it can check.

## 8. Prior art

| | Paid decentralized VPNs (Orchid, Mysterium, Sentinel, Nym) | 机场 panel software (SSPanel, V2Board, Xboard) | Tor | Sulam |
|---|---|---|---|---|
| Payment | Their own token | Ordinary payment channels | Free | USDC, no token |
| Buyer protection | Minimal | None | n/a | Escrow, 3-day refund, a judge |
| Revenue sharing | Per use, by the protocol | Referral commissions | Unpaid volunteers | Fixed shares, public on chain |
| Who runs nodes | Anyone, often on home connections | The service owner | Volunteers | Contributors, in data centres, with network defaults |
| Proof of service quality | Little | None | None | Galeed verifiers |

Lessons taken:
- **No token.** dVPN tokens brought speculation and regulatory questions, and confused buyers.
- **No home exit nodes.** Those put abuse complaints and police contact on ordinary people.
- **Usability matters.** Panel software won because it's easy to run, and "decentralized" alone didn't sell.

Sulam is closest to **panel software plus Eravon escrow, Galeed judges and public split contracts**.

## 9. Risks

| Risk | Notes |
|---|---|
| **Buyer privacy** | G1 covers only the operator's side, and Sulam's tools never show buyer addresses. But every order contract is still readable on a block explorer, so a buyer whose wallet can be linked to their real identity (for example through a KYC exchange) can still be seen paying for a circumvention service. Buyers should pay from a fresh wallet. |
| **Gas** | Each order deploys a contract, then needs an approval and a payment; a refund adds more. On Ethereum mainnet that's too expensive for cheap monthly plans. OP Mainnet is the default for this reason, and yearly plans are sold as monthly installments (§6.2) so that a longer term doesn't widen the G9 gap. |
| **Refund abuse** | See §6.2. |
| **Hosting providers end the contract** | Providers can drop an operator over abuse complaints even when no law was broken. Likely more pressing than criminal exposure. |
| **Node IPs blocklisted** | Spam or attacks from one buyer lead to captchas or blocks for everyone on that node. |
| **Adverse selection** | A service that accepts customers others refuse attracts them. The network defaults (§7.2) are the main defence. |
| **Non-conforming forks** | Anyone can change the code and still call their service "Sulam". The defence is the three conformance levels: checked, not claimed (§6.4, §7.7). Level 1 alone can't catch a fork that strips only node safeguards. |
| **Few guilds doing audits** | Levels 2 and 3 need guilds willing to audit operators. Without them, only level 1 exists. |
| **Authors' legal exposure** | Writing and publishing code is generally protected, but developers have been prosecuted where they also operated, profited from each use, or marketed for misuse. The authors operate nothing, take no share, and describe the software only for lawful use. |
| **Upstream acceptance** | Maintainers may not want donations from commercial proxy services, or may have no address to receive them. |
| **Dependence on Eravon and Galeed** | Both are at version 0.1.0. Sulam inherits their bugs and any contract changes. |

## 10. MVP scope

The authors publish software; the MVP is proven on the Sepolia testnet (Eravon supports test USDC there). Running the first mainnet service is a decision for an independent operator.

In scope:
- sulam-node for VLESS and Hysteria 2, with the network defaults and no activity logs.
- The operator console: Eravon products, sanctions screening before opening, provisioning, suspension, transparency reports.
- sulam-split with fixed shares and withdrawals by each recipient.
- Reproducible builds, with each release signed into Zikaron.
- sulam-check with level-1 conformance.
- The level-2 audit checklist for guilds.
- Payment through the Eravon app (call and return): "Pay with Eravon" on the operator's site, and a return page that checks the receipt and the chain.
- USDC on OP Mainnet and Ethereum mainnet.
- Monthly plans, and yearly plans as Eravon installments.
- The 3-day refund window: unconditional refunds issued by the operator's server, a 10% traffic cap enforced by sulam-node, and "Keep and unlock" through Eravon's confirmation.
- Templates: acceptable use policy, terms (3-day refund), and a guide for legal requests.

Out of scope for the MVP:
- Other tokens and other chains.
- Shares by usage.
- Automatically dispatching verifiers.
- Renewing a subscription without a new order.
- G9 enforcement (waits on Eravon).
- Level-3 conformance (hardware attestation). It is designed now and built after the MVP.
- The Sulam checkout window (browser extension and WalletConnect, iPhone).
- Two hops across independent operators, so that no single operator sees both who a buyer is and where they connect. This is the long-term answer to G6: it makes one operator's logs useless instead of relying on their word.

## 11. Open questions

1. What is the donation percentage X, and what is the confirmed address for each maintainer?
2. The checkout window (later): where is it served from (each operator's domain, a shared address, or IPFS), and can Eravon's Rust checks be compiled to WebAssembly for it?
3. Default plan prices on OP Mainnet and Ethereum mainnet.
4. Which judges and guilds should the templates suggest as candidates?
5. G9: when will Eravon have a long-term escrow contract type, and how should it release funds (monthly stages, a daily stream)?
6. Which settings may operators change without it counting as a deviation (ports, domain, plan sizes, …)?
7. Which guilds will audit operators, and how is an audit paid for?
8. Should level-3 attestation stay optional, or become required for some guarantees (for example, to claim G6)?
9. Which open-source licence?
10. Penalties for logging: should operators post a bond that a judge can take if they are shown to have kept logs (for example, by handing over data they said they never collected)? How would it fit the operator rules?
