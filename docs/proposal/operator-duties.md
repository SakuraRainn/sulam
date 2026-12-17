# Operator duties: legal, abuse and compliance

English | [中文](operator-duties.zh.md)

Part of [PROPOSAL.md](../../PROPOSAL.md).

Each operator runs their service under the law that applies to them. Sulam provides the tools and defaults below; using them responsibly is the operator's job.

## Acceptable use policy (template)

The policy lists specific banned acts: unauthorized intrusion, DDoS attacks, spreading malware, spam, phishing and fraud, identity theft, ransomware, and CSAM. It deliberately does not say "don't break any country's law", since that would turn reading banned news into a breach of contract.

## Network defaults (in sulam-node)

These limits need no logs:
- outbound SMTP (port 25) is blocked;
- no inbound port forwarding;
- the nodes' management network is kept separate from user traffic;
- caps on concurrent connections;
- protection against denial-of-service attacks at the network level;
- each plan's traffic quota;
- traffic to addresses in mainland China is refused (buyers' apps send it direct).

There is no deep packet inspection and no automated scanning of content.

## Data retention

| Kept | Never kept |
|---|---|
| Order ID, payment transaction hash (already public on chain), service credential and expiry date, traffic remaining, suspension status, overall server load. The buyer's wallet address (order key) until the subscription ends. Eravon's order archive on the server also keeps each order's receipt for good, which holds the buyer's wallet and refund addresses; both are public on chain once the order opens | Source IPs, connection history, destination history, DNS queries, traffic content |

Evidence in an abuse case is kept only as far as needed and only as the law requires.

## Sanctions screening

"Open on payment" is off by default. Before opening each paid order, the operator console checks the paying address against sanctions lists (for example the OFAC SDN list) and blockchain risk data.

There is no blocking by region: that would need buyers' IP addresses, which G6 forbids keeping. An operator whose law forbids serving a region must handle that another way, and should ask counsel how.

An order that fails is never opened, and its delivery window lapses. **Open:** some sanctions regimes require a sanctioned payer's funds to be frozen and reported rather than returned. Each operator needs advice on how that works with escrow nobody controls.

## Handling abuse

When a complaint or legal request comes in:
1. Verify that it is genuine and which law applies.
2. If it can't be tied to a specific subscription (for example, only a shared node IP and a time), say so honestly, tighten network protections where useful, and don't guess or punish anyone.
3. If there is credible evidence that points to a specific subscription, suspend that subscription, preserve and report as the law requires, and record the outcome.
4. Publish the aggregate counts in the transparency report (G10).

## Questions every operator should take to counsel

- Whether a paid proxy service is legal where they live, and which regions they may serve.
- Sanctions: blocking versus returning funds held in escrow.
- Export controls on encrypted services, where they apply.
- Tax on USDC or USDT income, and business registration.
- Liability protections for a pure transit provider in their jurisdiction.

## What Sulam can and cannot prevent

Software cannot fully stop unlawful use, and no other proxy or VPN software can either. Sulam does four things:

1. **Lawful defaults.** Network limits, sanctions screening, the use-policy template, the abuse workflow and transparency reports come built in ([Operator duties: legal, abuse and compliance](operator-duties.md)).
2. **Visibility.** Removing a safeguard costs the operator its conformance level ([Transparency and conformance (G1)](mechanisms.md#transparency-and-conformance-g1)). Buyers, judges and hosting providers can see that.
3. **Refusal by others.** Guilds and judges choose which operators they serve, and can refuse those that aren't conformant or ignore abuse. Hosting providers drop operators that generate abuse. Circle and Tether can freeze USDC and USDT at sanctioned or criminal addresses.
4. **Nothing built for crime.** The authors never advertise to criminals, never present Sulam as protection from law enforcement, and never add features whose main purpose is crime, such as bulletproof hosting, residential exit IPs, or inbound ports for hosting services.

What stays unsolved: a determined operator can fork the code, strip every safeguard, and serve criminals. Sulam can't prevent that. Such a service fails conformance, loses every listing, and has no judges willing to serve it. The authors have no part in it and receive nothing from it.

An operator can also log buyers' traffic with other software on their own servers. Sulam can't detect this below level 3, and even level 3 can't stop the network around a server from being watched. Sulam's answer is to say so plainly ("claimed" vs "attested") rather than promise more than it can check.
