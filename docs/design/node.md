# sulam-node (`server/node`)

English | [中文](node.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

One per proxy server.

- Configures and runs Xray (VLESS) and Hysteria 2.
- Network defaults ([Network defaults (in sulam-node)](../proposal/operator-duties.md#network-defaults-in-sulam-node)): port 25 blocked, no inbound forwarding, connection caps, DoS protection.
- Per-credential traffic counters; reports totals to the control server.
- Enforces each credential's current traffic cap: 10% of the plan during the refund window, the full plan after.
- Keeps no activity logs (G6). This covers Sulam's own software only; that nothing else on the server logs can be proven only at level 3.
- Joins with a one-time token, which it exchanges for its own key; after that it talks to the control server over mutual TLS, on a management channel separate from user traffic ([Control ↔ node protocol](protocol.md)).
