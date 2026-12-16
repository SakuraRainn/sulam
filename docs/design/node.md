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

## Looking like an ordinary website (planned)

Not built yet. When it is, it replaces the two bullets above about Reality's target and Hysteria's self-signed certificate.

**Why.** Today every node shows two things that give it away, the same way on every install:

- Reality imitates `www.microsoft.com`. A censor can resolve that name and see it does not point to the node's IP ([XTLS/BBS#47](https://github.com/XTLS/BBS/issues/47); open-source DPI such as nDPI already flags this). A Microsoft certificate on an IP outside Microsoft's network is an easy mark against the IP ([XTLS/BBS#54](https://github.com/XTLS/BBS/issues/54)).
- 443/tcp and 443/udp show different certificates (Microsoft's and a self-signed one). A self-signed certificate on a high-traffic UDP port is something scanners look for. RPRX names this exact pair in XTLS/BBS#54.

The same defaults on every node would let anyone list all Sulam nodes with one scan. The answer the Xray community gives is for Reality to imitate the node's own site ([XTLS/Xray-core#2230](https://github.com/XTLS/Xray-core/issues/2230#issuecomment-1598256976)).

**Design.**

- **Each node has its own domain.** The operator points the domain's A/AAAA records at the node. It must not be a subdomain of the shop's domain, and should not look related to it: every Let's Encrypt certificate is public in Certificate Transparency logs, so `node1.<shop domain>` would tie the node to the shop. The installer warns when the node's domain and the shop's share a registered domain. `<ip>.sslip.io` is accepted on Sepolia only.
- **The node serves a real site.** sulam-node serves a folder of static files that the operator supplies (`[node] site` in `sulam.toml`): over HTTPS with TLS 1.3 and HTTP/2 on a loopback port, and on 80/tcp, where it answers ACME challenges and redirects everything else to `https://`. Its responses carry no `Server` header and nothing that names Sulam or a proxy. The site's HTTPS responses advertise HTTP/3 on 443 (`Alt-Svc: h3=":443"`), as a site behind a QUIC-capable server would. On mainnet a node needs either the operator's own folder or a library mirror (next bullet): a page shipped with Sulam would be the same on every node. On Sepolia a plain placeholder page is used if neither is set. An operator who already runs a web server can instead give its loopback address (`[node] site_target`), and then serves port 80 themselves.
- **Library mirror.** With `[node] site = "library"`, the installer builds the site from GNU manuals instead, for an operator who has no content of their own.
  - **Nothing is shipped with Sulam.** At install, the installer reads the list at `https://www.gnu.org/manual/` and picks 3 to 8 manuals at random. For each, it downloads the HTML tarball the package publishes from `www.gnu.org` (for example `coreutils.html_node.tar.gz`). Manuals without such a tarball are skipped; how many of the about 245 listed have one was not counted.
  - **The edition is picked at random too.** Some manuals also have older editions in GNU's archive (`https://ftp.gnu.org/old-gnu/Manuals/`, about 60 entries, mostly from 2002–2003), each with a complete `html_node` tarball (for example `coreutils-4.5.4/html_node/coreutils.texi_html_node.tar.gz`). For such a manual, the installer picks the current edition or one of the older ones at random. Each tarball holds the whole edition, so every link in it works. The index page shows each manual's version, as a mirror would.
  - **Each manual is copied as published, with its license.** GNU manuals are under the GNU Free Documentation License, which allows verbatim copies that include the license; this keeps any invariant sections as they are.
  - **The index page is made per node:** the site name (`[node] site_name`, default the node's domain), the chosen manuals in random order, and their titles. There is no fixed template.
  - **The installer records the SHA-256 of each tarball it fetched,** so a rerun serves the same files and nothing changes silently. It does not check them against a list kept in Sulam, since such a list would be the same for every node.
  - **The operator can add pages or switch to their own folder at any time.** Their own content stays the better choice.
  - **Limit:** a censor that downloads every GNU manual can still match a node's pages, but it would also flag real mirrors. This makes a node harder and costlier to single out. It does not hide it.
- **One certificate for both protocols.** sulam-node gets a Let's Encrypt certificate for the node's domain (HTTP-01 on port 80), with the same ACME code and the same explicit agreement as the dashboard's ([Setup flow](installer.md#setup-flow)), and renews it when it has under 30 days left.
  - Reality's target becomes the local site, and its server name the node's domain. A probe that is not a valid Reality client is passed through to the local site and sees that certificate and that page.
  - Hysteria uses the same certificate, and its masquerade passes HTTP/3 requests that are not valid clients to the same local site. After a renewal sulam-node restarts Hysteria so it loads the new certificate (whether Hysteria reloads certificate files by itself was not checked).
  - Subscriptions give the node's domain as the server name for both, and clients check the certificate normally. The Hysteria pin and `insecure=1` go away.
- **Firewall.** The proxies' connections to this server stay refused, with one more loopback exception: the local site's port, so Reality and Hysteria can pass probes to it. A buyer can reach that site through the proxy too; it is the same public site.
- **Ports on a node:** 443/tcp, 443/udp and now 80/tcp.

**Shop and nodes on separate IPs.** The shop and console (8443/tcp) name the service in public. On the same IP as a node, they tie the node to a proxy service for anyone who scans. So on mainnet a control server and a node must not share a public IP. They may share a server: `--role all` on mainnet needs two public IPs, one for the shop and one for the node. Each service then listens only on its own address (the shop's 8443/tcp and 80/tcp on the first; 443/tcp, 443/udp and 80/tcp on the second), and the installer refuses `--role all` on mainnet when there is only one. On Sepolia one IP is still allowed. The control server also checks the rule when a node joins, against the address the node reports.

**What this does not fix.** Anyone who buys a plan learns the node addresses in it. And the node's web server is the same program on every install, so it can still be fingerprinted from how it answers HTTP. Whether all this is enough against a given censor is only known by testing from inside that network; Sulam makes no claim about it until operators there have run nodes and reported.
