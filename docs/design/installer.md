# Installer (`server/installer`)

English | [中文](installer.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

- One command on a fresh Linux server (x86_64 or aarch64, systemd).
- `--role control`: installs the control server and web app.
- `--role node --join <token>`: installs sulam-node and registers it with a control server (not built yet: today it runs only steps 1 and 2).
- `--role all`: control server and one node on the same server, for testing or a very small service.
- `--adopt`: takes over an existing proxy service and its customers ([Two ways in](adopt.md), later phase).
- Checks each downloaded build's hash against the release it pins, so it doesn't have to trust the download server; later, against the release recorded in Zikaron on chain. No Sulam release is pinned yet, so step 1 stops for now.

## Setup flow

```
sulam install --role all --network sepolia      # one server
sulam install --role control                    # or the control server alone
```

Every step records its progress in `/var/lib/sulam/install-state.json`; after a failure, `sulam install --resume` continues from that step. Every question can also be answered in a config file (`--config sulam.toml`).

0. **Preflight:** Linux on x86_64 or aarch64 with systemd and kernel 5.10 or newer, root, a public IP, ports 443/tcp, 443/udp, 80/tcp and 8443/tcp free. Preflight names the distro and warns if it has not been tested yet. The binaries are static (musl). The only distro package needed is nftables (`nft`); preflight fails without it. For the control role, preflight also needs x86_64 and glibc 2.31 or later until Eravon's server build exists (step 1). `sulam preflight [--role …]` runs the same checks alone and changes nothing. A missing public address is only a warning: preflight does not ask an outside service, and the server may be behind 1:1 NAT; steps 3 and 10 find out whether it can be reached. A port held by one of Sulam's own systemd units (all named `sulam-*.service`) counts as free, so preflight passes again on `--resume`. Preflight also reads the firewall rules already loaded (`nft list ruleset`) and warns if they would reject one of the role's ports, and warns below 512 MiB of memory or 2 GiB free under `/var`. These minimums are provisional until measured.
1. **Download and verify:** Sulam, the Eravon command line, Xray and Hysteria, at the versions the release pins; each file's hash is checked against the release record (in Zikaron, once releases are recorded there). Until Eravon publishes a headless static build, the `eravon` command line comes from Eravon's 0.1.4 `.deb` for x86_64: the installer checks the package's SHA-256, extracts only `usr/bin/eravon`, checks its own SHA-256, and installs it. It needs glibc 2.31 or later. The control role is not yet available on aarch64 ([How Sulam uses Eravon](eravon.md)).
2. **System:** a `sulam` system user (and for a node a `sulam-node` group, which only sulam-node runs with), systemd services, and nftables firewall rules (preflight warns if ufw or firewalld is active): 443/tcp and 443/udp open (and 80/tcp and 8443/tcp for the control role); outbound port 25 blocked on every role; port-forwarded traffic dropped, so ports published from containers (`docker run -p`) don't work, while other routing on the server (containers' own traffic, WireGuard) keeps working; per-source connection limits and a SYN rate limit that use only kernel counters and write no logs ([Network defaults (in sulam-node)](../proposal/operator-duties.md#network-defaults-in-sulam-node)); the proxies' new connections to any address of this server refused, except the few loopback ports sulam-node and Hysteria need and DNS to a local resolver ([Network defaults](node.md)). Sulam adds its own nftables table and never flushes the existing rules: some providers need their own (Oracle's `InstanceServices` chain protects the boot volume and metadata service). On a later run, including `--resume` of a finished install, the installer applies this step's outputs again: it makes sure the user and group exist and writes again each unit and the firewall script whose content a newer release changed. A new script is first checked with `nft -c`; if the check fails, the old one stays and the run stops. Then it reloads systemd and Sulam's firewall table, and restarts each changed service that is running (`systemctl try-restart`), saying so for each one. If step 10 runs in the same run, it is the one that restarts the control server. If nothing changed, nothing is written or restarted. If a reload or restart fails, the old files are put back, so the next run tries again.
3. **Domain and TLS:** the operator's domain, or a free `<ip>.sslip.io` name for testing. A Let's Encrypt certificate for the dashboard. A domain is required: Eravon only returns buyers to `https://` addresses with a domain name. The operator agrees to Let's Encrypt's Subscriber Agreement explicitly, at a prompt or with `acme.accept_terms = true` in `sulam.toml`; without that, the step stops, and `--resume` continues once they agree. No contact email is sent.
4. **Seller key:** creates the Eravon seller identity on the server (`eravon seller-vault-init`). Its 12 recovery words are shown **once**, for the operator to write down; they are not stored. The vault passcode (8 letters or digits) is kept in `/etc/sulam/control/eravon.pass`, which only root can read; systemd hands it to the control server with `LoadCredential=`, so it never sits in a file the `sulam` user can read.
5. **Funding:** shows the seller address and waits until it holds ETH for gas and USDC for judge fees and deposits (`seller-fund-check`). On Sepolia it links to faucets.
6. **Split:** asks for the co-owners' addresses and shares, shows the donation share, deploys sulam-split from the seller key (not built yet; see below), and sets it as the Eravon payout address (`seller-payout-set`). The split has no owner, so it doesn't matter which key deploys it. Until Eravon can deploy from the vault ([What Sulam needs from Eravon](eravon.md#what-sulam-needs-from-eravon)), on Sepolia only, the operator may deploy the split themselves and give its address (`split.address`); the installer checks its code hash and shares before using it. The installer reads the chain for this check with JSON-RPC (`eth_getCode`, `eth_call`), using Eravon's Sepolia nodes (`seller-chain-list`) or `split.rpc_url`: `eravon` has no verb that reads contract code, and Eravon's peer programs that can are not on the server. It also creates the payout key ([sulam-split](split.md)) and shows its address, which needs a little ETH for gas. So for now an install can finish on Sepolia only.
7. **Vault and opening:** sets the vault allowance (`seller-fund-setup`) and turns off "open on payment", so every order is screened first, and sets the open window to 2 days (`seller-payways-set`). The control server's checkout lifetime counts on this window ([Storage and access](control.md#storage-and-access)).
8. **Judges:** adds the judges and guilds listed in `sulam.toml` as candidates (`seller-candidate-add`), or asks for one judge's address; there is no default judge. The candidate table is local, so this step sends nothing.
9. **Plans:** each plan in `sulam.toml` (`[[plans]]`, each with its own `id`; the older single `[plan]` still counts as one plan) is published as an Eravon product with a 1-hour delivery window, a 3-day confirmation window and refund levels of 0%, 25%, 50%, 75% and 100% (`seller-product-new`, `seller-product-publish --send true`). The default is one plan, "100 GB / 30 days / 5 USDC". On a later run, only plans not yet published are published, each after its own yes. A published plan cannot change: if its settings in the file differ from what was published, the step stops and asks for a new `id`. A plan taken out of the file stays known to the control server as not for sale (see [Plans](control.md#plans)). A yearly plan (a series of 12 installments) is not set up by the installer yet. A GB is 1024³ bytes, the unit proxy apps use when they show traffic, so a 100 GB plan shows as 100 GB there; the 10% trial cap follows from it.
10. **Start and check:** starts the services; on a later run, restarts the control server first so it loads the config just written (the control server lets an Eravon command in progress finish first, up to its timeout; the unit gives it 330 seconds to stop); checks that VLESS and Hysteria answer, the subscription URL works and the order watcher reads the chain. Only after these checks pass does it turn on sending: from then on the control server signs order openings, deliveries, refunds and releases with the seller key. Until then, and whenever the operator turns it off, the server only reads the chain. Before that, it asks for the chain RPC endpoints the control server reads payments through, installs the daily sanctions-list timer and fetches the list once; if that fetch fails, the step says so and paid orders wait for the operator until a list is in place. It also turns on the daily payout timer once the split and the payout key exist.
11. **Done:** prints the shop page, where buyers start (its Buy button makes a checkout whose pay link brings the buyer back after paying), the plan's Eravon link labelled as not returning to the shop, a note that the sulam-check page is not built yet, the seller address, and where the config is kept. The operator's own wallet is only needed as a split recipient (and, once the console is built, to sign into it); the installer never asks it to sign anything.

`--role node --join <token>` is to install only steps 0–2 and sulam-node, then register with the control server; today it runs steps 0–2 only, and `--join` is not used yet. `--role all` puts the control server and one node on the same server, for testing or a very small service.

**Ports**

| Port | Use |
|---|---|
| 443/tcp | VLESS with Reality |
| 443/udp | Hysteria 2 |
| 8443/tcp | Dashboard, console and the Eravon return page (HTTPS) |
| 80/tcp | Let's Encrypt only |
| 9443/tcp | Node management (mutual TLS); control role, only when nodes run on other servers ([Control ↔ node protocol](protocol.md#transport)) |

## Testing on one server

The first test target is one VPS running `--role all` on Sepolia with test USDC. Ubuntu and Debian are tested first; other systemd distros count as untested until someone runs this list on them:

1. Install, publish one plan.
2. Pay with a test wallet through the Eravon app (call and return).
3. Check the subscription link works in Clash / sing-box / v2rayN.
4. Within 3 days: check the 10% cap holds; request a refund and check the credential is revoked. On a second order, press "Keep and unlock" and check the payment is released and the cap lifts.
5. Time each step. Anything that needs the docs is a bug in the setup.
