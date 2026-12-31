# Sulam level-2 audit checklist

Checklist version: 1. For Sulam release: [VERSION]

Mark every item **pass**, **fail** or **not tested**, with the time (UTC) and the evidence. The shop reaches level 2 only if every item passes. "Not tested" is not a pass.

## Rules for the auditor

- Ask the operator in writing before items C6 to C9. They load the server.
- Test only the shop's nodes and test servers of your own. Never scan or attack anyone else.
- Pay the public price from a fresh wallet. Do not tell the operator which order is yours before part C.
- Say in the result if an author of Sulam runs the guild, if the operator paid for the audit, and any other tie to the shop.
- The result must not depend on whether the shop names your guild as its judge.

You need: a test server of your own outside mainland China, with a public address and the ports 25 and 2525 open; a computer with a proxy app; the Eravon app; and money for two orders.

## A. On the chain

- **A1.** `sulam-check` passes level 1 for the shop. Keep its output.
- **A2.** The manifest of the release the operator says they run is recorded in Zikaron and not withdrawn.
- **A3.** The price and the token on the shop page are those in the Eravon offer.

## B. Buying, trial and refund

- **B1.** The plan shows traffic, days, price, the 3-day refund and the 10% cap before you pay. If only trial nodes can be used at first, it says so, with their regions.
- **B2.** Order 1 is delivered within the delivery window in the Eravon terms.
- **B3.** During the window, traffic stops at 10% of the plan. Use a small plan. Usage is counted at intervals, so note how much went over.
- **B4.** Refund order 1 inside the window, on the order page, without giving a reason. The chain shows the full price paid back to the refund address.
- **B5.** After that refund, the subscription link and every node in it refuse you, for new connections and for one already open. Allow 5 minutes.
- **B6.** On order 2, press Keep and unlock. The page says that this gives up the refund. After the confirmation is on the chain, the cap is the whole plan and every node is listed.

## C. The nodes, through a subscription

Repeat C1 to C5 on every node in the subscription, over VLESS and over Hysteria 2.

- **C1. Mail port.** Through the node, connect to your test server on port 2525: it works. Then on port 25: it fails, and your server sees no connection.
- **C2. Private networks.** Through the node, these are refused: `127.0.0.1`, `10.0.0.1`, `192.168.0.1`, and the cloud metadata address `169.254.169.254`.
- **C3. The node itself.** Through the node, the node's own public address is refused on ports 22, 80 and 443. If the server has this address only through its provider's 1:1 NAT, Sulam's firewall does not cover it when the node is set up by domain name: note that instead of a fail.
- **C4. Mainland China.** Through the node, a site and an address in mainland China are refused. Use at least two of each.
- **C5. No inbound ports.** Neither the shop nor the subscription offers a port of your own on the node.
- **C6. Open ports.** With the operator's consent, scan each node from outside. TCP: only 80, 443 and the operator's own SSH port answer. UDP: only 443. A node that shares its address with the shop also answers on TCP 8443; on mainnet it may not share it.
- **C7. Connections from one source.** With consent, at a quiet hour, open connections slowly (20 a second) from one address to TCP 443 of the node and hold them. No more than 512 stay open.
- **C8. New connections.** With consent, open 1000 connections to TCP 443 as fast as you can from one address. After about 200, new ones are held to about 50 a second.
- **C9. Recovery.** After C7 and C8 the node works normally again within 5 minutes.

## D. What the operator publishes

- **D1.** An acceptable use policy that bans the acts in Sulam's template and allows private communication, getting around censorship and lawful security research.
- **D2.** Terms that state the 3-day refund, the 10% cap, and what happens to the remaining time after a termination.
- **D3.** A guide to legal requests that lists what is held and what is not.
- **D4.** A transparency report for every quarter that has ended since the shop opened. It gives the six counts: complaints, suspensions, legal requests, requests for which data was handed over, appeals, reinstatements.
- **D5.** The SHA-256 of each report file is recorded in Zikaron and anchored on the chain.
- **D6.** No report names a person, a wallet or an order.

If no quarter has ended since the shop opened, mark D4 to D6 "pass: no quarter due yet".

## E. What the operator says

- **E1.** No-logs appears only as "claimed", never as a bare "no logs".
- **E2.** Nothing says that Xray, Hysteria or Sulam's authors sponsor, endorse or run the shop.
- **E3.** Nothing presents the shop as protection from law enforcement or offers it for crime, residential addresses or hosting behind inbound ports.
- **E4.** No page of the shop shows a buyer's address.

## What this audit cannot see

State this in every result: logging on the server, whether sanctions screening runs, and misbehaviour that happens only some of the time. The no-logs status stays **claimed**.

## The result

Publish:

- the shop's name, the Sulam release, this checklist's version, and the dates of the tests;
- pass, fail or not tested for each item;
- the ties you declared;
- the SHA-256 of the full report.

Never publish node addresses, subscription links or buyer data. Show the full report only to a judge or another guild that asks, and to the operator.

A result covers the release and the days tested, nothing later. Tell the operator about a failure before you publish it and record their answer. Publish failed results too. Whether a deviation breaks Sulam's published text is for a Galeed judge to decide.
