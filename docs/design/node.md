# sulam-node (`server/node`)

English | [中文](node.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

One per proxy server.

- Configures and runs Xray (VLESS) and Hysteria 2.
- Network defaults ([Network defaults (in sulam-node)](../proposal/operator-duties.md#network-defaults-in-sulam-node)): port 25 blocked, no inbound port forwarding, no access to private networks or cloud metadata. Per-source connection limits and a SYN rate limit are in the installer's nftables table ([Setup flow](installer.md#setup-flow)); neither Xray nor Hysteria can cap connections per credential. The proxies also refuse NAT64 (`64:ff9b::/96`, `64:ff9b:1::/48`) and the node's own address when `host` or `listen` is an IP address. The installer's nftables table covers every other way back to this server: sulam-node runs with a group of its own, `sulam-node`, which Xray and Hysteria inherit, and new connections from that group to any address of this server (IPv4 and IPv6, loopback included) are refused, whatever name or address the buyer gave. Only a few loopback ports stay open to it: sulam-node and Hysteria talking to each other, DNS to a local resolver, and with `--role all` the control server's management port. Reality's target therefore cannot be a site on this server. An address the server has only through 1:1 NAT is not on an interface and is not covered. The output filter also drops lines holding a domain name.
- Per-credential traffic counters; reports totals to the control server.
- Enforces each credential's current traffic cap: 10% of the plan during the refund window, the full plan after.
- VLESS uses Reality, imitating `www.microsoft.com:443` by default; the operator can change it.
- Hysteria uses a self-signed certificate. Subscription configs pin its SHA-256, so a node needs no domain and no port 80.
- Xray cannot close one user's open connections. A revoked user who is still connected causes an Xray restart, at most once a minute.
- Xray and Hysteria log at `error` only: lower levels log client addresses or destinations. Their output passes through sulam-node, which drops any line that holds an address. Xray's management API is on a Unix socket in a folder only sulam-node can open.
- Keeps no activity logs (G6). This covers Sulam's own software only; that nothing else on the server logs can be proven only at level 3.
- Joins with a one-time token, which it exchanges for its own key; after that it talks to the control server over mutual TLS, on a management channel separate from user traffic ([Control ↔ node protocol](protocol.md)).
