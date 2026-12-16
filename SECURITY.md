# Security policy

English | [中文](SECURITY.zh.md)

## Reporting a vulnerability

Report it privately through GitHub: **Security → Report a vulnerability** on this repository. Do not open a public issue or discussion.

Please include what is affected, how to reproduce it, and what an attacker could do. Do not test against services you do not run, and do not touch other people's funds or traffic.

## What counts

Anything that could break a [guarantee](PROPOSAL.md#guarantees), for example:

- a way to move, freeze or redirect payments or revenue;
- a way to learn a buyer's address, IP or traffic, or to link a buyer to an order;
- a way to get a working subscription without paying, or past a refund;
- a node, control server or installer flaw that gives access to the server;
- a release that does not match its source.

Flaws in Xray, Hysteria, Eravon, Galeed or Zikaron belong to those projects; we will help pass them on.

## What to expect

Sulam is run by volunteers. There is no bug bounty. We will confirm the report, work on a fix, and credit you in the release notes if you wish. Please give us time to release a fix before you publish.
