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

## Looking like an ordinary website

Built (2026-12-16), including the library mirror and the two-IP rule; not yet tried on a live server. A node set up this way no longer uses the two bullets above about Reality's target and Hysteria's self-signed certificate; they describe a node joined without a domain of its own.

**Why.** Today every node shows two things that give it away, the same way on every install:

- Reality imitates `www.microsoft.com`. A censor can resolve that name and see it does not point to the node's IP ([XTLS/BBS#47](https://github.com/XTLS/BBS/issues/47); open-source DPI such as nDPI already flags this). A Microsoft certificate on an IP outside Microsoft's network is an easy mark against the IP ([XTLS/BBS#54](https://github.com/XTLS/BBS/issues/54)).
- 443/tcp and 443/udp show different certificates (Microsoft's and a self-signed one). A self-signed certificate on a high-traffic UDP port is something scanners look for. RPRX names this exact pair in XTLS/BBS#54.

The same defaults on every node would let anyone list all Sulam nodes with one scan. The answer the Xray community gives is for Reality to imitate the node's own site ([XTLS/Xray-core#2230](https://github.com/XTLS/Xray-core/issues/2230#issuecomment-1598256976)).

**Design.**

- **Each node has its own domain.** The operator points the domain's A/AAAA records at the node. It must not be a subdomain of the shop's domain, and should not look related to it: every Let's Encrypt certificate is public in Certificate Transparency logs, so `node1.<shop domain>` would tie the node to the shop. The installer warns when the node's domain and the shop's share a registered domain. `<ip>.sslip.io` is accepted on Sepolia only.
- **The node serves a real site.** sulam-node serves a folder of static files that the operator supplies (`[node] site` in `sulam.toml`): over HTTPS with TLS 1.3 and HTTP/2 on a loopback port, and on 80/tcp, where it answers ACME challenges and redirects everything else to `https://`. Its responses carry no `Server` header and nothing that names Sulam or a proxy. The site's HTTPS responses advertise HTTP/3 on 443 (`Alt-Svc: h3=":443"`), as a site behind a QUIC-capable server would. On mainnet a node needs either the operator's own folder or a library mirror (next bullet): a page shipped with Sulam would be the same on every node. On Sepolia a plain placeholder page is used if neither is set. An operator who already runs a web server can instead give its loopback address (`[node] site_target`), and then serves port 80 themselves, including the folder `/var/lib/sulam/acme-challenge` at `/.well-known/acme-challenge/`, so sulam-node can still get the certificate Hysteria uses.
- **Library mirror.** With `[node] site = "library"`, the installer builds the site from free documentation instead, for an operator who has no content of their own. Nothing is shipped with Sulam: every file is downloaded at install from the project's own download point. The builder is in the installer (`server/installer/src/site/library/`); step 10 of the installer builds it into `/var/lib/sulam/library/site` and keeps its manifest in `/var/lib/sulam/library/state` (root only).
  - **Sources:**
    - **GNU manuals** (GNU Free Documentation License): the list at `https://www.gnu.org/manual/` (388 entries; 120 have a manual page on www.gnu.org). Each manual is the `PKG.html_node.tar.gz` its manual page links; manuals without one are skipped. Some also have older editions in GNU's archive (`https://ftp.gnu.org/old-gnu/Manuals/`, 61 entries, mostly 2002–2003). An older edition is used when its page links a complete tarball. Many hold no license text and are then skipped.
    - **Python documentation** (PSF License v2): the HTML zip of one release, from `https://docs.python.org/<x.y>/archives/` (for example `python-3.12.2-docs-html.zip`: 12.9 MB, about 50–67 MB unpacked). Per-release zips exist from 3.8 on. 3.8 to 3.10 are not used, because docs.python.org's robots.txt disallows `/3.8/`–`/3.10/`. So releases come from 3.11 on. The newest minor versions only have a zip that keeps changing, and it is not used.
    - **PostgreSQL documentation** (PostgreSQL License): `postgresql-<version>-docs.tar.gz` from `https://ftp.postgresql.org/pub/source/v<version>/` (17.0: 3.7 MB, about 19 MB unpacked). Published from 17.0 on only; none for 10.0–16.x.
  - **What a node gets:** 2 or 3 of these sources, picked at random. From GNU, 3 to 8 manuals, each in its current or an older edition. From Python and PostgreSQL, one or two releases each. If one source fails, the other two are enough.
  - **Each copy stays as published, with its license.** Pages are not changed. The site's index and each source's entry page say it is an unofficial mirror, link to the original, and say the projects do not endorse it. The pages follow the projects' trademark policies (checked 2026-12-16): marks are used as adjectives, Python and PostgreSQL carry ® on first mention, each source has one trademark line, and there are no logos. A site name holding a mark leaves that source out. A GNU manual with no license text, no named GFDL version and no permission notice is skipped. If the manual names a GFDL version but lacks the text, the installer fetches it from www.gnu.org and records its hash.
  - **At most 200 MB per node.** A pick that would go over is dropped and another is made.
  - **The index page is made per node:** the site name (`[node] site_name`, default the node's domain), and the chosen sources in random order with their titles and versions. There is no fixed template.
  - **The installer records the SHA-256 of each file it fetched,** so a rerun serves the same files and nothing changes silently. It does not check them against a list kept in Sulam, since such a list would be the same for every node.
  - **Downloads go one at a time,** 60 s apart on ftp.gnu.org (its robots.txt `Crawl-delay`) and 2 s apart on the other hosts. The User-Agent is the HTTP library's default and names nothing about the operator.
  - **No new dependency:** every source above is a gzip tarball or a zip, which the installer already reads.
  - **The operator can add pages or switch to their own folder at any time.** Their own content stays the better choice.
  - **Checked on 2026-12-16:** licenses, download points, and GreatFire's tests from mainland China. None of the three sites had a page blocked outright; most were "disrupted some of the time", as most foreign sites are.
  - **Possible later, each with a new dependency:** Arch Wiki (`arch-wiki-docs`, 238 MB unpacked, so a subset; zstd), and the Debian Reference and Debian Administrator's Handbook (Debian packages; probably xz). **Not used:**
    - FreeBSD Handbook: the FreeBSD Foundation's trademark terms need written permission for use on commercial websites.
    - Project Gutenberg: some of its pages are blocked in China, and its robot policy asks automated downloads to use mirrors.
    - Linux man-pages: no HTML is published.
    - The Rust Book: only inside the 83 MB `rust-docs` tarball.
  - **Limit:** a censor that downloads all of these can still match a node's pages, but it would also flag real mirrors. This makes a node harder and costlier to single out. It does not hide it.
- **One certificate for both protocols.** sulam-node gets a Let's Encrypt certificate for the node's domain (HTTP-01 on port 80), with the same ACME code and the same explicit agreement as the dashboard's ([Setup flow](installer.md#setup-flow)), and renews it when it has under 30 days left.
  - Reality's target becomes the local site, and its server name the node's domain. A probe that is not a valid Reality client is passed through to the local site and sees that certificate and that page.
  - Hysteria uses the same certificate, and its masquerade passes HTTP/3 requests that are not valid clients to the same local site. Hysteria reloads the certificate files by itself when they change (Hysteria `app/internal/utils/certloader.go`), so a renewal needs no restart.
  - Subscriptions give the node's domain as the server name for both, and clients check the certificate normally. The Hysteria pin and `insecure=1` go away.
- **Firewall.** The proxies' connections to this server stay refused, with one more loopback exception: the local site's port, so Reality and Hysteria can pass probes to it. Buyers cannot open that site through the proxies: the proxies refuse 127.0.0.0/8.
- **Ports on a node:** 443/tcp, 443/udp and now 80/tcp.

**Shop and nodes on separate IPs.** The shop and console (8443/tcp) name the service in public. On the same IP as a node, they tie the node to a proxy service for anyone who scans. So on mainnet a control server and a node must not share a public IP. They may share a server: `--role all` on mainnet needs two public IPs, one for the shop and one for the node. Each service then listens only on its own address (the shop's 8443/tcp and 80/tcp on the first; 443/tcp, 443/udp and 80/tcp on the second), and the installer refuses `--role all` on mainnet when there is only one. Buyers' traffic also leaves from the node's address: Xray sends from it (`sendThrough`) and Hysteria binds to it (`bindIPv4` or `bindIPv6`). Sites that buyers visit, and any abuse report, see the node's address, not the shop's. Only destinations of that address's family are reached: with an IPv4 node address, IPv6 destinations are refused, so nothing leaves from another address of the server. With one IP nothing changes. On Sepolia one IP is still allowed. The control server also checks the rule when a node joins, against the address the node reports. The addresses are `[server] ip` and `[node] ip` in sulam.toml. sulam-node takes the node's address with `--listen`. The control server's check, on mainnet only: a node whose reported host resolves to one of the shop's addresses is refused (`same_address_as_shop`).

**What this does not fix.** Anyone who buys a plan learns the node addresses in it. And the node's web server is the same program on every install, so it can still be fingerprinted from how it answers HTTP. Whether all this is enough against a given censor is only known by testing from inside that network; Sulam makes no claim about it until operators there have run nodes and reported.

## Traffic to China

A node refuses traffic to Chinese addresses, as a second line behind the apps' rules ([Traffic to China](control.md#traffic-to-china)). Without it, a buyer in global mode, or an app without the bypass setting, would send Chinese apps' traffic out from the node's IP.

- **Xray:** two routing rules send `geosite:cn` (by domain) and `geoip:cn` (by address) to a blackhole outbound. Domain rules are needed as well as IP rules: an IP list alone misses some sites. The routing resolves a domain that matches no domain rule, to check its IP (`domainStrategy: IPIfNonMatch`).
- **Hysteria:** ACL rules `reject(geosite:cn)` and `reject(geoip:cn)`, with `acl.geoip` and `acl.geosite` set to local files. With a file given, Hysteria loads it and never downloads one (app/v2.14.0, `app/internal/utils/geoloader.go`).
- **The data:** `geoip.dat` and `geosite.dat` from the Xray release the installer already pins (`Xray-linux-64.zip` holds both). The installer takes them out of the zip with the `xray` program, checks each against its own hash in `release-pins.toml` (`assets`), and puts them next to it in `/opt/sulam/bin`. Xray finds them there through `XRAY_LOCATION_ASSET`; Hysteria is given their paths. Both proxies use the same files. They change only when the pinned Xray changes. If either file is missing or empty, sulam-node starts neither proxy and says why.
- **The cost:** a buyer whose app sends Chinese sites through the proxy gets an error for those sites, never a leak. If the app's lists and the node's lists differ, a site the app sends through the proxy may be refused.
