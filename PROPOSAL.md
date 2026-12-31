# Sulam — Project Proposal

English | [中文](PROPOSAL.zh.md)

Status: draft · 2026-12-02

## Summary

Sulam is open-source software for running a **transparent proxy subscription service** (in Chinese, 机场). It runs VLESS and Hysteria 2 nodes, sells subscriptions through Eravon escrow, handles disputes through Galeed judges, and splits revenue automatically and publicly among the people who run the service.

Sulam is a tool, not a service. Its authors publish the code. They do not operate a service or sell subscriptions, and the split pays them nothing. An author may act as a Galeed judge like anyone else; a seller who names them pays that judge's quoted fees, outside the split ([Galeed: judges, guilds and verifiers](#galeed-judges-guilds-and-verifiers)). One author, SakuraRainn, runs Nayotake, a Galeed guild that judges orders and audits conformance. Sulam's software and pages give it no special place. Anyone who wants to run a service sets it up with Sulam, runs it under their own law, and keeps their share.

Every service built with Sulam ships with the same defaults: escrowed payment, a 3-day refund, no activity logs, public accounts, and a fixed donation to the upstream protocols. Each release is recorded in Zikaron, so there is a permanent public record of what the original program is. Anyone can check on chain whether a service has kept the defaults. Independent Galeed guilds test whether its servers run the program as published, and a judge decides whether any deviation breaks Sulam's principles.

## Problem

Buying from a proxy service today means trusting the provider blindly:

- The buyer pays up front, often through a payment channel that can't be traced and gives no way to get money back.
- When nodes go down or speeds fall below what was advertised, the buyer has no recourse beyond complaining.
- Providers profit from open-source protocols (Xray/VLESS, Hysteria) that are maintained mostly by volunteers, and usually give nothing back.
- Buyers can't tell honest providers from ones that run off with the money.
- When several people run a service together (one sells, others host nodes), revenue sharing rests on private trust between them.

Existing panel software for 机场 ([Prior art](#prior-art)) makes running a service easy but builds in none of these protections.

## Roles

| Role | Who | What they do |
|---|---|---|
| **Authors** | Sulam's developers | Write and publish the software. Operate no service and get nothing from the split. May act as a Galeed judge or run a guild, paid only the fees it quotes. |
| **Operator** | Whoever sets up a service | Publishes plans, runs the operator console, handles abuse and legal requests, and is responsible under their own law. |
| **Contributors** | The operator plus anyone who runs nodes or support for the service | Receive a fixed share of released revenue through the split contract. |
| **Buyer** | Anyone with a self-custody wallet | Pays, uses the subscription, and can ask for a refund or raise a dispute. |
| **Judge / guild / verifier** | Registered in Galeed | Rule on disputes; test nodes when a judge sends a verifier. |
| **Upstream maintainers** | Xray/XTLS (VLESS), apernet (Hysteria) | Receive a fixed donation share from every service. |

## Guarantees

These are the defaults every Sulam service ships with. An operator can change the code, but a service that does is no longer "Sulam-conformant", and the conformance check ([Transparency and conformance (G1)](docs/proposal/mechanisms.md#transparency-and-conformance-g1)) shows it.

| # | Guarantee | How it can be checked |
|---|---|---|
| G1 | Every transaction and balance **on the operator's side** (orders, refunds, payouts, donations) is public and searchable on chain. Sulam's own tools never show buyers' addresses. They are still visible to anyone who looks up an order contract on a block explorer, since that's how the chain works. | Any block explorer: order contracts, split contract, payouts. |
| G2 | A fixed percentage of revenue (**3%**) goes to the upstream maintainers: Xray-core (XTLS project) and Hysteria (apernet), each to an address it publishes. Until Hysteria publishes one, Xray receives the whole 3%. | The split contract's code and shares ([Revenue split (G2)](docs/proposal/mechanisms.md#revenue-split-g2)). |
| G3 | Buyers pay only from a crypto wallet they control: the Eravon app's built-in wallet, or (once the checkout window exists, [Payment (G3, G4)](docs/proposal/mechanisms.md#payment-g3-g4)) a browser extension (MetaMask, Phantom, Rabby and the like) or a phone wallet connected through WalletConnect. No cards, no paying from an exchange account, and no wallet hosted by a third party, including email or social logins (Google, X and so on). | Payment goes only through Eravon; every payment comes from an ordinary wallet address on chain. |
| G4 | Payment is in ERC-20 tokens only. For the MVP, only **USDC or USDT on Base, OP Mainnet or Ethereum mainnet** is accepted. Each shop takes one token on one chain, chosen when it is set up. The default is USDC on Base: gas there is much cheaper (OP Mainnet costs about the same), and USDT on Base is a bridged token with less trading. | The order contracts' token address. |
| G5 | **Refund guarantee.** Within **3 days** of delivery, the buyer gets a full refund, no questions asked. During those 3 days the subscription runs at full speed but is capped at **10% of the plan's traffic**, and uses only the service's trial nodes, if it has any. The buyer can lift the cap early by confirming the order, which gives up the refund. | The product's published Eravon terms: confirmation window and refund levels. The cap is enforced by the node software; the subscription lists only trial nodes until the cap lifts. |
| G6 | **No activity logs in Sulam's software.** Sulam's node software keeps no record of buyers' source IPs, connection history, destinations, DNS queries or traffic content. It keeps only what the service needs to run ([Data retention](docs/proposal/operator-duties.md#data-retention)). Sulam can't stop an operator from logging with other software on their servers, so every service shows how its no-logs promise is backed: **claimed** or **attested**. | **Attested** (level 3): a hardware report shows the server runs only the release recorded in Zikaron ([Transparency and conformance (G1)](docs/proposal/mechanisms.md#transparency-and-conformance-g1)). **Claimed** (levels 1–2): only the operator's word and the open-source code. |
| G7 | **Acceptable use.** The service may not be used for the specific crimes listed in the policy ([Acceptable use policy (template)](docs/proposal/operator-duties.md#acceptable-use-policy-template)). Censorship circumvention, private communication and lawful security research are explicitly allowed. | The published policy. |
| G8 | **Legal process.** The operator answers valid, verified legal requests under the law that applies to them. They hand over only data they actually hold, and never data that was never collected. | Published law-enforcement guide; transparency reports. |
| G10 | **Transparency reports.** Every quarter, the operator publishes aggregate counts: abuse complaints, suspensions, legal requests, data actually handed over, appeals and reinstatements. No identities, wallets or evidence. | Each report's hash anchored on chain. |

**Goal (not yet a guarantee)**

| # | Goal | Blocked on |
|---|---|---|
| G9 | **Appealing a termination.** A buyer whose service is cut off can appeal to an independent judge, and the ruling is enforced from money still held in escrow. | Eravon needs a long-term escrow contract type that releases the buyer's payment gradually over the subscription. Today the money is released after the confirmation window, so there's nothing left for a later ruling to act on. |

## Building blocks

### Eravon: selling and escrow

- Each plan (for example "100 GB / 30 days") is published as an Eravon product with a payment link.
- Each order deploys its own Eravon standard contract (an EIP-1167 proxy) that holds the buyer's payment (USDC or USDT) in escrow.
- Each product sets a delivery window and a confirmation window, plus refund levels from 0% to 100%.
- For each product, the operator chooses which judges and guilds to offer. When paying, the buyer picks one of them. If the buyer picks a guild, the guild draws one of its members to sit on the case. If only one candidate is offered, the buyer has no real choice. Sulam suggests no judge or guild: the templates leave the choice to the operator.
- In a dispute, that judge rules on which refund level applies.

### Galeed: judges, guilds and verifiers

- Judges publish covenants and rule on cases. Guilds vouch for their judges.
- Verifiers carry out tasks that judges dispatch. For Sulam, that means testing node reachability, protocol handshakes, speed and how much traffic was actually used, then signing a report.
- Every ledger is anchored to the registry contract, which stands at the same address on Ethereum mainnet, OP Mainnet and Base. (Zikaron release records stay on Ethereum mainnet, [Zikaron: the record of each release](#zikaron-the-record-of-each-release).)
- Guilds also audit Sulam operators for conformance ([Transparency and conformance (G1)](docs/proposal/mechanisms.md#transparency-and-conformance-g1)).

### Zikaron: the record of each release

- Zikaron keeps a signed, append-only ledger of content hashes, anchored on Ethereum.
- For each Sulam release, the authors sign into Zikaron:
  - the hashes of the installer, control server and sulam-node builds (and the checkout window's, once it exists);
  - the split contract's code hash and creation code;
  - the pins of the upstream programs (Eravon, Xray, Hysteria);
  - the default configuration;
  - the list of settings operators may change.
- Releases are signed by a Zikaron identity used only for them. It names the GitHub account that owns the repository, and that account names it, so anyone can check who made a release ([Recording a release in Zikaron](docs/design/release.md#recording-a-release-in-zikaron)).
- Builds are reproducible: anyone can rebuild from source and get exactly the hashes in Zikaron.
- The Zikaron record is the reference for "the original program" in every conformance check ([Transparency and conformance (G1)](docs/proposal/mechanisms.md#transparency-and-conformance-g1)).

### Sulam's own components (to be built)

| Component | What it does |
|---|---|
| **sulam-node** | Configures Xray (VLESS) and Hysteria 2 on a server with the network defaults ([Network defaults (in sulam-node)](docs/proposal/operator-duties.md#network-defaults-in-sulam-node)). Manages each subscription's credential and traffic counter. Keeps no activity logs. |
| **Operator console** | Publishes plans as Eravon products, screens each paid order before opening it ([Sanctions screening](docs/proposal/operator-duties.md#sanctions-screening)), provisions subscriptions, handles suspensions and abuse cases, and produces transparency reports. |
| **sulam-split** | The split contract: immutable, no owner, pays the donation and the contributors ([Revenue split (G2)](docs/proposal/mechanisms.md#revenue-split-g2)). |
| **sulam-check** | A public, read-only page anyone can run. For any service, it reads the chain and shows its orders, refunds, payouts and donations, and whether it is Sulam-conformant ([Transparency and conformance (G1)](docs/proposal/mechanisms.md#transparency-and-conformance-g1)). |
| **Checkout** (later) | A PayPal-style payment window for buyers without the Eravon app. In the MVP, the Eravon app is the checkout ([Payment (G3, G4)](docs/proposal/mechanisms.md#payment-g3-g4)). |

## How the guarantees work

How each guarantee is kept, in detail, is in [docs/proposal/mechanisms.md](docs/proposal/mechanisms.md):

- [Payment (G3, G4)](docs/proposal/mechanisms.md#payment-g3-g4)
- [Plans, delivery and refunds (G5)](docs/proposal/mechanisms.md#plans-delivery-and-refunds-g5)
- [Revenue split (G2)](docs/proposal/mechanisms.md#revenue-split-g2)
- [Transparency and conformance (G1)](docs/proposal/mechanisms.md#transparency-and-conformance-g1)
- [Disputes about quality](docs/proposal/mechanisms.md#disputes-about-quality)
- [Termination after the refund window (G9)](docs/proposal/mechanisms.md#termination-after-the-refund-window-g9)

## Operator duties: legal, abuse and compliance

The details are in [docs/proposal/operator-duties.md](docs/proposal/operator-duties.md):

- [Acceptable use policy (template)](docs/proposal/operator-duties.md#acceptable-use-policy-template)
- [Network defaults (in sulam-node)](docs/proposal/operator-duties.md#network-defaults-in-sulam-node)
- [Data retention](docs/proposal/operator-duties.md#data-retention)
- [Sanctions screening](docs/proposal/operator-duties.md#sanctions-screening)
- [Handling abuse](docs/proposal/operator-duties.md#handling-abuse)
- [Questions every operator should take to counsel](docs/proposal/operator-duties.md#questions-every-operator-should-take-to-counsel)
- [What Sulam can and cannot prevent](docs/proposal/operator-duties.md#what-sulam-can-and-cannot-prevent)

## Prior art

| | Paid decentralized VPNs (Orchid, Mysterium, Sentinel, Nym) | 机场 panel software (SSPanel, V2Board, Xboard) | Tor | Sulam |
|---|---|---|---|---|
| Payment | Their own token | Ordinary payment channels | Free | USDC or USDT, no token of its own |
| Buyer protection | Minimal | None | n/a | Escrow, 3-day refund, a judge |
| Revenue sharing | Per use, by the protocol | Referral commissions | Unpaid volunteers | Fixed shares, public on chain |
| Who runs nodes | Anyone, often on home connections | The service owner | Volunteers | Contributors, in data centres, with network defaults |
| Proof of service quality | Little | None | None | Galeed verifiers |

Lessons taken:
- **No token.** dVPN tokens brought speculation and regulatory questions, and confused buyers.
- **No home exit nodes.** Those put abuse complaints and police contact on ordinary people.
- **Usability matters.** Panel software won because it's easy to run, and "decentralized" alone didn't sell.

Sulam is closest to **panel software plus Eravon escrow, Galeed judges and public split contracts**.

## Risks

| Risk | Notes |
|---|---|
| **Buyer privacy** | G1 covers only the operator's side, and Sulam's tools never show buyer addresses. But every order contract is still readable on a block explorer, so a buyer whose wallet can be linked to their real identity (for example through a KYC exchange) can still be seen paying for a circumvention service. Buyers should pay from a fresh wallet. |
| **Gas** | Each order deploys a contract, then needs an approval and a payment; a refund adds more. On Ethereum mainnet that's too expensive for cheap monthly plans. Base is the default for this reason (OP Mainnet costs about the same). Yearly plans, after the MVP, are to be sold as monthly installments ([Plans, delivery and refunds (G5)](docs/proposal/mechanisms.md#plans-delivery-and-refunds-g5)) so that a longer term doesn't widen the G9 gap. |
| **Refund abuse** | See [Plans, delivery and refunds (G5)](docs/proposal/mechanisms.md#plans-delivery-and-refunds-g5). |
| **Hosting providers end the contract** | Providers can drop an operator over abuse complaints even when no law was broken. Likely more pressing than criminal exposure. |
| **Node IPs blocklisted** | Spam or attacks from one buyer lead to captchas or blocks for everyone on that node. |
| **Adverse selection** | A service that accepts customers others refuse attracts them. The network defaults ([Network defaults (in sulam-node)](docs/proposal/operator-duties.md#network-defaults-in-sulam-node)) are the main defence. |
| **Non-conforming forks** | Anyone can change the code and still call their service "Sulam". The defence is the three conformance levels: checked, not claimed ([Transparency and conformance (G1)](docs/proposal/mechanisms.md#transparency-and-conformance-g1), [What Sulam can and cannot prevent](docs/proposal/operator-duties.md#what-sulam-can-and-cannot-prevent)). Level 1 alone can't catch a fork that strips only node safeguards. |
| **Few guilds doing audits** | Levels 2 and 3 need guilds willing to audit operators. Without them, only level 1 exists. |
| **Authors' legal exposure** | Writing and publishing code is generally protected, but developers have been prosecuted where they also operated, profited from each use, or marketed for misuse. The authors operate no service, get nothing from the split, and describe the software only for lawful use. |
| **Upstream acceptance** | Maintainers may not want donations from commercial proxy services, or may have no address to receive them. |
| **Dependence on Eravon and Galeed** | Both are young: Eravon is at 0.1.7 and Galeed at 0.1.5.3. Sulam has not audited either, and inherits their bugs and any contract changes. |

## MVP scope

The authors publish software under the MIT licence; the MVP is proven on the Sepolia testnet (Eravon supports test USDC and USDT there). Running the first mainnet service is a decision for an independent operator.

In scope:
- sulam-node for VLESS and Hysteria 2, with the network defaults and no activity logs.
- The operator console: Eravon products, sanctions screening before opening, provisioning, suspension, transparency reports.
- sulam-split with fixed shares and withdrawals by each recipient.
- Reproducible builds, with each release signed into Zikaron.
- sulam-check with level-1 conformance.
- The level-2 audit checklist for guilds.
- Payment through the Eravon app (call and return): "Pay with Eravon" on the operator's site, and a return page that checks the receipt and the chain.
- USDC or USDT on Base, OP Mainnet and Ethereum mainnet; one token per shop.
- Monthly plans.
- The 3-day refund window: unconditional refunds issued by the operator's server, a 10% traffic cap enforced by sulam-node, and "Keep and unlock" through Eravon's confirmation.
- Templates: acceptable use policy, terms (3-day refund), and a guide for legal requests.

Out of scope for the MVP:
- Other tokens and other chains.
- Shares by usage.
- Automatically dispatching verifiers.
- Renewing a subscription without a new order.
- Yearly plans as Eravon installments.
- G9 enforcement (waits on Eravon).
- Level-3 conformance (hardware attestation). It is designed now and built after the MVP.
- The Sulam checkout window (browser extension and WalletConnect, iPhone).
- Two hops across independent operators, so that no single operator sees both who a buyer is and where they connect. This is the long-term answer to G6: it makes one operator's logs useless instead of relying on their word.

## Open questions

1. The donation share is 3%. What is the confirmed address for each maintainer?
2. The checkout window (later): where is it served from (each operator's domain, a shared address, or IPFS), and can Eravon's Rust checks be compiled to WebAssembly for it?
3. Default plan prices on Base, OP Mainnet and Ethereum mainnet. **Answered:** there are none. Each operator sets their own plans and prices. Sulam warns when a price is low for the chain's gas ([Gas per order](docs/design/chains.md#gas-per-order)).
4. A longer confirmation window (for example 30 days), so that quality disputes stay possible after the 3-day refund: after the MVP. Galeed puts no limit on it; Eravon's limits are being asked.
5. G9: when will Eravon have a long-term escrow contract type, and how should it release funds (monthly stages, a daily stream)?
6. Which settings may operators change without it counting as a deviation (ports, domain, plan sizes, …)? **Answered:** each release lists them in its changeable settings ([Recording a release in Zikaron](docs/design/release.md#recording-a-release-in-zikaron)).
7. Which guilds will audit operators, and how is an audit paid for?
8. Should level-3 attestation stay optional, or become required for some guarantees (for example, to claim G6)?
9. Penalties for logging: should operators post a bond that a judge can take if they are shown to have kept logs (for example, by handing over data they said they never collected)? How would it fit the operator rules?
