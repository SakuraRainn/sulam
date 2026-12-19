# Control ↔ node protocol

English | [中文](protocol.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

How the [control server](control.md) and each [sulam-node](node.md) talk: joining, the management channel, the messages, what may cross it, and what happens when something fails. Approved 2026-12-13.

## Model

- The control server is the source of truth for which credentials exist and what each may use. A node holds a copy and converges to it.
- The node dials the control server; the control server never connects to a node. A node then needs no inbound port besides user traffic, works behind NAT, and has no management port for scanners to find.
- The node enforces caps and expiry itself, so they hold while the control server is unreachable.

## Join

1. On the control server, `sulam node add [--name <label>]` prints a join token. `--role all` runs this step itself.
2. Token: `sulam-join1.` followed by base64url (no padding) of the JSON `{"a": "<host>:<port>", "f": "sha256:<hex>", "s": "<secret>"}`. `a` is the management address, `f` the SHA-256 of the management CA certificate (DER), `s` 32 random bytes in base64url.
3. The control server stores only the SHA-256 of `s`, the label and an expiry. A token lasts 1 hour and works once. `sulam node tokens` lists unused tokens; `sulam node revoke-token` cancels one.
4. `sulam install --role node --join <token>` (or `--join -`, the token on stdin): the node makes an ECDSA P-256 key, which never leaves it, and a certificate request.
5. The node opens TLS to `a` without a client certificate. It accepts the server only if its chain ends at a CA whose fingerprint is `f`; no public CA is trusted on this channel.
6. `POST /v1/join` with `{secret, csr, name, version, endpoints}` (endpoints: [Messages](#messages)). The control server checks the secret, marks the token used, picks a random `node_id` (UUID v4), and returns `{node_id, cert, ca_cert}`. The certificate is signed by the management CA, carries `node_id` as its only identity (URI SAN `urn:sulam:node:<node_id>`), and is valid for 90 days. On mainnet the control server first refuses a node on the shop's address (`403 same_address_as_shop`; `503 address_check_failed` when a name does not resolve). Malformed endpoints are refused with `400 bad_endpoint_<field>` ([Messages](#messages)). In each case the token is not marked used.
7. From then on every request uses mutual TLS with that certificate. A repeat of step 6 after a crash returns the same result if the request's CSR matches the one already signed; any other reuse of the token is refused.

**`--role all`.** The installer issues a token internally and joins over `127.0.0.1`. The management listener binds to loopback only, and its port stays closed in the firewall. The first `sulam node add` on such a host asks whether to listen publicly, then rebinds and opens the port in Sulam's nftables table.

**Files.** Directories `0700`, files `0600`, all owned by the `sulam` user. The control server's PKI is under `/var/lib/sulam/control/pki`, because `/etc` is read-only for the service.

| Host | Path | Content |
|---|---|---|
| Control | `/var/lib/sulam/control/pki/mgmt-ca.{key,crt}` | Management CA (made at install, valid 10 years) |
| Control | `/var/lib/sulam/control/pki/mgmt-server.{key,crt}` | Listener certificate, signed by the CA, SAN = the address in tokens |
| Node | `/etc/sulam/node/node.{key,crt}`, `ca.crt`, `control.toml` | Node key and certificate, pinned CA, control address |
| Node | `/var/lib/sulam/node/state.json` | Current credentials (they include secrets) and the last applied revision |
| Node | `/var/lib/sulam/node/counters.json` | Counter epoch and per-credential totals |

**Rotation.** When its certificate has under 30 days left, the node makes a new key and calls `POST /v1/renew` with a new CSR over the existing mutual TLS. The old certificate works until it expires.

**Removal.** `sulam node remove <node_id>` marks the node removed. The control server checks its node table on every request (no revocation list is needed, since it is the only party that checks node certificates) and answers `403 {"error":"node_removed"}`. On that answer the node deletes all credentials from Xray and Hysteria, wipes `state.json` and `counters.json`, and stops. `sulam node leave` on the node does the same locally.

## Transport

- TLS 1.3, mutual, on a dedicated port: **9443/tcp** on the control server. It is separate from the dashboard on 8443 (a public Let's Encrypt certificate and buyers' browsers) and from user traffic on 443 ([Network defaults (in sulam-node)](../proposal/operator-duties.md#network-defaults-in-sulam-node)). Nodes need no new port.
- The installer's [port table](installer.md#setup-flow) gains a row: `9443/tcp | Node management (mutual TLS); control role, only when nodes run on other servers`.
- JSON over HTTP/1.1, path prefix `/v1/`. Byte counts are integers; times are Unix seconds (UTC). Errors: an HTTP status plus `{"error": "<code>"}`.
- Versioning: unknown fields are ignored, so adding a field needs no new version. Removing or changing a field's meaning needs `/v2/`. The control server serves the current and the previous major version for at least one release; the node sends its `version` in every report so the console can show outdated nodes.

## Messages

**State (control → node).** The node long-polls `GET /v1/state?since=<rev>`. `rev` is a per-service counter that rises with every change to any credential. The answer comes when there is a change, or after 30 s with no change:

```
{"rev": 42, "full": false, "server_time": 1765600000,
 "upsert": [{"id", "vless_uuid", "hy2_password", "cap_bytes", "used_other_bytes", "expires_at"}],
 "remove": ["<id>", …]}
```

- `since=0`, or a `since` older than the control server keeps, returns `"full": true` with every live credential; the node then drops any credential not listed. This is the full-state sync after a restart, a reconnect or a lost state file.
- **Create** is an upsert of a new `id`. **Update** is an upsert of an existing one; the cap moves from 10% of the plan to the full plan when the payment is released or the buyer presses "Keep and unlock" ([Plans, delivery and refunds (G5)](../proposal/mechanisms.md#plans-delivery-and-refunds-g5)). **Revoke** (refund, suspension, expiry) is a `remove`. The node is not told why. A reinstated subscription is upserted again.
- `id` is a random UUID made by the control server; it is not the Eravon order ID and does not name the buyer. It is the Xray `email` and the Hysteria user ID, so both count traffic under it.
- `vless_uuid` and `hy2_password` are made by the control server, so one subscription works on every node.
- The plan size is not sent. The node only needs the current cap, and without the plan size it can never lift a cap on its own.
- `used_other_bytes` is the subscription's use on all other nodes, as the control server last knew it.
- Applying is idempotent: the same upsert twice changes nothing. The node writes `state.json` and then asks with `since=<rev>`, which tells the control server what it has applied (`applied_rev`).

**Report (node → control).** `POST /v1/report` every 60 s, and at once when a credential hits its cap:

```
{"epoch": "<uuid>", "seq": 1234, "applied_rev": 42, "version": "…",
 "totals": [{"id", "up", "down", "state": "active" | "capped" | "expired"}],
 "health": {"xray": "ok" | "down", "hysteria": "ok" | "down", "clock": "ok" | "skewed", "load1": 0.4, "mem_pct": 31,
            "cert_expires_at": …,
            "endpoints": {"vless": {"host", "port", "sni", "reality_public_key", "short_id"},
                          "hy2": {"host", "port", "sni"}}}}
```

- `up` and `down` are totals since the credential first appeared under this `epoch`, not deltas. `epoch` is a random ID made when `counters.json` is created; it changes only if the counters are lost.
- The control server keeps, per (node, credential), the last `epoch`, `up` and `down`. Same epoch: it adds the increase. New epoch: it adds the new totals in full. A total that went down under the same epoch is refused and flagged in the console. Sending the same report twice adds nothing.
- Node hosts are trusted with quota accounting: a node can report traffic that did not happen and so use up any buyer's quota. Two bounds limit this. A report may add at most what a 10 Gbit/s line carries, per direction and summed over all credentials, in the time since the node's last counted report plus 10 s. A report above that is not counted: its health is taken, its totals are not, and the console counts it. The totals are running totals, so an honest burst is counted with a later report. The console also flags a node that has counted more than ten times the median of the other nodes, and at least 10 GiB.
- `seq` rises by one per report; a report with a `seq` not above the last one seen is ignored.
- `endpoints` holds what subscription configs need (the node's own public host, never a buyer's). It is also sent at join.
- The control server checks `endpoints` at join and in every report, because they go into buyers' links. Each host is a DNS name or an IP address; ports are not 0; `vless.sni` is a DNS name and `hy2.sni` is empty, a DNS name or an address; `reality_public_key` is 1 to 64 characters of base64url; `short_id` is up to 16 hex digits; `flow` is up to 32 of `a-z`, `0-9` and `-`; `pin_sha256` is empty or 64 hex digits (colons allowed). A report that fails is refused whole with `400 bad_endpoint_<field>`. The links also percent-encode the host (an IPv6 address stays in brackets).
- The host is fixed at join. A report that names another host is taken with the old endpoints, and the console shows the new host. To change a node's host, the operator removes the node and adds it again. On mainnet each report also checks the shop's address again, since a name can come to resolve to it; a node that now shares it is left out of subscriptions until it does not.
- `vless.sni` and `hy2.sni`: the server name clients send. A node with its own site sends its domain in both. `hy2.pin_sha256`: optional; empty when the certificate is publicly trusted (a node with its own site). Clients then verify it as usual, with no pin and no `insecure`.

## Enforcement

- The node reads its own counters every 5 s: Xray's per-user stats with reset, Hysteria's `GET /traffic?clear=1`. It adds them to `counters.json` and writes the file before the next read.
- A credential is capped when `used_other_bytes + up + down >= cap_bytes` on this node; expired when `expires_at` has passed (corrected by the clock offset below). The node removes it from Xray, rejects it in Hysteria's auth and kicks it (`POST /kick`), and reports `capped` or `expired` at once. This needs no answer from the control server.
- An upsert with a higher cap or a later expiry turns the credential back on.
- Limit: with several nodes and the control server down, each node only knows the others' use up to the outage, so a buyer can go over the cap by what they use on other nodes meanwhile. With one node (`--role all`) the cap is exact. Between reads, a buyer can also go over by at most 5 s of traffic.

## What crosses and what is stored (G6)

Only the fields named under [Messages](#messages) cross the channel. On the control server, per credential: `id`, the two secrets, cap, expiry, and per node the last `epoch`, `seq`, `up`, `down`. Per node: `node_id`, label, certificate fingerprint and expiry, last `health`, last report time. Each report overwrites the last one; there is no history, so nothing is finer than "total so far". This is the "traffic remaining" and "overall server load" of [Data retention](../proposal/operator-duties.md#data-retention).

Checklist for reviewers. Each line is a test ([Tests](#tests)):

- [ ] No message or stored record holds a buyer's source IP, connection history, destination, DNS query, traffic content, a record per connection, or a time per connection.
- [ ] Counters are per credential and summed; no per-node time series is kept on either side.
- [ ] Xray runs with the access log off; Hysteria has no access log. Xray's API is on a Unix socket in a folder only sulam-node can open; Hysteria's stats API listens on `127.0.0.1` only and has a secret. Both log at `error` only.
- [ ] sulam-node never calls Hysteria's `/online` or `/dump/streams` (the second lists destinations), nor Xray's per-connection or routing APIs.
- [ ] Hysteria uses HTTP auth against sulam-node on `127.0.0.1`. Its request carries the client's `addr`; sulam-node's request type has no such field, so it is dropped while parsing, never stored or logged.
- [ ] Xray's and Hysteria's output goes through sulam-node, which drops every line holding an IPv4 or IPv6 address before it reaches the journal. Sulam's own logs never print an IP of a buyer, a credential secret or a token.
- [ ] The control server logs no management request bodies.

## Failure behaviour

| Case | What happens |
|---|---|
| Control server down | Nodes keep serving their last state and keep enforcing caps and expiry. They retry with backoff (1 s doubling to 60 s, with jitter). Credentials made meanwhile reach the nodes when it returns. |
| Node down | Its long-poll stops; after 3 missed reports the control server drops it from subscriptions ([What runs automatically](operations.md#what-runs-automatically)). On return it syncs from its last `rev`, or in full. |
| Node loses its state | It asks `since=0` and gets the full state. A lost `counters.json` gives a new epoch; the control server keeps the use it already counted. |
| Clock skew | Every state answer carries `server_time`. The node keeps the offset and uses it for expiry and certificate renewal. Over 5 minutes of skew it reports `health.clock: "skewed"`; the console shows it. |
| Replay | Mutual TLS stops replays on the wire. All messages are idempotent anyway: state is keyed by `rev` and `id`, reports by `epoch` and `seq`, the token works once. |
| Partial sync | The node writes `state.json` and moves `applied_rev` only after every change in an answer is applied. After a crash it asks again from the old `rev` and gets the same changes. |
| Report lost | The next one carries the totals, which include the missing increase. |

Every retry is safe because every message is either a full desired state or a running total.

## Tests

- One unit test per message: encode, decode, unknown fields ignored, old `seq` ignored, epoch change, falling total refused, `full` sync drops unlisted credentials.
- Endpoints: hosts and fields that would break a link are refused at join and in reports; a new host is not taken; links stay one per line; a report above the line rate is not counted.
- Join: wrong fingerprint refused, expired token refused, second use refused, crash-and-repeat accepted, removed node gets 403 and wipes its state.
- A loopback mutual TLS test: control and node in one process on `127.0.0.1`, through create, cap change, revoke and restart.
- Cap test with the control server stopped: the node disables a credential at its cap.
- G6 test: run a session through both protocols from a known client address, then grep the journal, `/var/lib/sulam`, the control database and every captured message for that address and for any IPv4/IPv6 pattern. Any match fails.

## Facts relied on (Xray v26.11.9, Hysteria app/v2.14.0)

- Xray: stats names `user>>>[email]>>>traffic>>>uplink|downlink`, counted only for users with an `email` (Xray docs, "Statistics"). Users are added and removed at run time with HandlerService `AlterInbound` (`AddUserOperation`, `RemoveUserOperation`); removing a user does not close its open connections. StatsService `QueryStats{pattern, reset}` returns and zeroes the counters. `log.access: "none"` turns the access log off; a `log` block without `access` turns it on. `statsUserOnline` stays off, since it keeps users' IPs. (checked: Xray-core source)
- Hysteria 2: `trafficStats` with `listen` and `secret`; `GET /traffic?clear=1`, `POST /kick`, `/online`, `/dump/streams`; HTTP auth posts `{addr, auth, tx}` and expects `{ok, id}` (Hysteria 2 docs). In `/traffic`, `tx` is the upload and `rx` the download. It writes no access log, but at `info` it logs each client's address and at `warn` destinations, so it runs with `--log-level error`. It checks for updates unless started with `--disable-update-check`. A kick closes one connection. (checked: Hysteria source, and live in the G6 test)

## Decisions

Approved by the user on 2026-12-13.

1. The management port is 9443/tcp; `sulam.toml` can change it.
2. With several nodes, the cap can be overshot while the control server is down ([Enforcement](#enforcement)). Accepted for the MVP; the operator docs say so. To be revisited when services run several nodes.
3. A node that has not reached the control server for 7 days stops serving: it disables every credential until it reaches it again. `sulam.toml` can change the 7 days. This keeps a stolen or abandoned node from running forever.
4. The plan size is never sent to a node.
5. Rotating the management CA is not in the MVP. A manual `sulam node rotate-ca` comes later.
