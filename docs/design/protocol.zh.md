# 控制服务器 ↔ 节点协议

[English](protocol.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

说明[控制服务器](control.zh.md)与每个 [sulam-node](node.zh.md) 之间如何通信：加入、管理通道、消息、哪些数据可以经过通道，以及出故障时怎么办。已于 2026-12-13 批准。

## 模型

- 控制服务器是唯一的事实来源：有哪些凭证、每个凭证能用多少，都以它为准。节点持有一份副本，并向它收敛。
- 由节点连接控制服务器；控制服务器从不主动连接节点。这样节点除了用户流量之外不需要任何入站端口，可以位于 NAT 之后，也没有可被扫描到的管理端口。
- 节点自己执行流量上限和到期，因此控制服务器无法连接时，这些限制照样有效。

## 加入

1. 在控制服务器上，`sulam node add [--name <标签>]` 打印一个加入令牌。`--role all` 会自动完成这一步。
2. 令牌格式：`sulam-join1.` 后接 JSON `{"a": "<主机>:<端口>", "f": "sha256:<十六进制>", "s": "<密钥>"}` 的 base64url 编码（不补齐）。`a` 是管理地址，`f` 是管理 CA 证书（DER）的 SHA-256，`s` 是 32 个随机字节的 base64url。
3. 控制服务器只保存 `s` 的 SHA-256、标签和到期时间。令牌有效期 1 小时，只能用一次。`sulam node tokens` 列出未使用的令牌；`sulam node revoke-token` 作废其中一个。
4. `sulam install --role node --join <令牌>`（或 `--join -`，令牌经标准输入给出）：节点生成一个 ECDSA P-256 密钥（密钥从不离开节点）和一个证书请求。
5. 节点不带客户端证书，向 `a` 建立 TLS 连接。只有当服务器的证书链终止于指纹为 `f` 的 CA 时，节点才接受它；这条通道不信任任何公共 CA。
6. `POST /v1/join`，内容为 `{secret, csr, name, version, endpoints}`（endpoints 见[消息](#消息)）。控制服务器核验密钥，把令牌标为已用，随机生成 `node_id`（UUID v4），返回 `{node_id, cert, ca_cert}`。证书由管理 CA 签发，唯一的身份是 `node_id`（URI SAN `urn:sulam:node:<node_id>`），有效期 90 天。主网上，控制服务器先拒绝与店铺共用地址的节点（`403 same_address_as_shop`；名称无法解析时 `503 address_check_failed`）。格式不对的 endpoints 以 `400 bad_endpoint_<字段>` 拒绝（见[消息](#消息)）。这些情况下令牌都不标记为已用。
7. 此后每个请求都用这张证书做双向 TLS。崩溃后重做第 6 步时，若请求中的 CSR 与已签发的相同，返回相同结果；令牌的其他任何重复使用都被拒绝。

**`--role all`。** 安装程序在内部签发令牌，并通过 `127.0.0.1` 加入。管理监听只绑定回环地址，防火墙中该端口保持关闭。在这样的主机上第一次运行 `sulam node add` 时，会询问是否对外监听，然后重新绑定，并在 Sulam 的 nftables 表中开放该端口。

**文件。** 目录 `0700`，文件 `0600`，属主均为 `sulam` 用户。控制服务器的 PKI 放在 `/var/lib/sulam/control/pki`，因为 `/etc` 对该服务是只读的。

| 主机 | 路径 | 内容 |
|---|---|---|
| 控制 | `/var/lib/sulam/control/pki/mgmt-ca.{key,crt}` | 管理 CA（安装时生成，有效期 10 年） |
| 控制 | `/var/lib/sulam/control/pki/mgmt-server.{key,crt}` | 监听证书，由该 CA 签发，SAN 为令牌中的地址 |
| 节点 | `/etc/sulam/node/node.{key,crt}`、`ca.crt`、`control.toml` | 节点密钥和证书、固定的 CA、控制服务器地址 |
| 节点 | `/var/lib/sulam/node/state.json` | 当前凭证（含密钥）和最后应用的版本号 |
| 节点 | `/var/lib/sulam/node/counters.json` | 计数周期和每个凭证的总量 |

**轮换。** 证书剩余不足 30 天时，节点生成新密钥，通过现有的双向 TLS 用新的 CSR 调用 `POST /v1/renew`。旧证书在到期前仍然有效。

**移除。** `sulam node remove <node_id>` 把节点标为已移除。控制服务器每个请求都查节点表（不需要吊销列表，因为只有它自己核验节点证书），并回答 `403 {"error":"node_removed"}`。收到这个回答后，节点从 Xray 和 Hysteria 中删除所有凭证，清空 `state.json` 和 `counters.json`，然后停止。在节点上运行 `sulam node leave` 会在本地做同样的事。

## 传输

- TLS 1.3，双向认证，使用专用端口：控制服务器上的 **9443/tcp**。它与 8443 上的控制面板（使用公共 Let's Encrypt 证书，面向买家的浏览器）分开，也与 443 上的用户流量分开（[网络层默认限制（内置于 sulam-node）](../proposal/operator-duties.zh.md#网络层默认限制内置于-sulam-node)）。节点不需要新端口。
- 安装程序的[端口表](installer.zh.md#安装流程)增加一行：`9443/tcp | 节点管理（双向 TLS）；控制角色，仅当节点运行在其他服务器上时`。
- 基于 HTTP/1.1 的 JSON，路径前缀 `/v1/`。字节数为整数；时间为 Unix 秒（UTC）。错误：HTTP 状态码加 `{"error": "<代码>"}`。
- 版本：忽略未知字段，因此新增字段不需要新版本。删除字段或改变字段含义需要 `/v2/`。控制服务器至少在一个发布版本内同时支持当前和上一个主版本；节点在每次上报中带上 `version`，管理后台据此显示过时的节点。

## 消息

**状态（控制 → 节点）。** 节点对 `GET /v1/state?since=<rev>` 做长轮询。`rev` 是整个服务的计数器，任何凭证变化都会使它增加。有变化时立即回答，30 秒内无变化也回答：

```
{"rev": 42, "full": false, "server_time": 1765600000,
 "upsert": [{"id", "vless_uuid", "hy2_password", "cap_bytes", "used_other_bytes", "expires_at"}],
 "remove": ["<id>", …]}
```

- `since=0`，或 `since` 早于控制服务器保留的范围时，返回 `"full": true` 和全部有效凭证；节点随即删除未列出的凭证。这就是重启、重连或状态文件丢失后的全量同步。
- **创建**是对新 `id` 的 upsert。**更新**是对已有 `id` 的 upsert；货款放出或买家按下“保留并解锁”后，上限从套餐的 10% 变为完整套餐（[套餐、交付与退款（G5）](../proposal/mechanisms.zh.md#套餐交付与退款g5)）。**撤销**（退款、暂停、到期）是一个 `remove`。节点不会被告知原因。恢复的订阅会被重新 upsert。
- `id` 是控制服务器生成的随机 UUID；它不是 Eravon 订单号，也不指向买家。它用作 Xray 的 `email` 和 Hysteria 的用户 ID，两者都按它统计流量。
- `vless_uuid` 和 `hy2_password` 由控制服务器生成，因此同一个订阅在每个节点上都能用。
- 不发送套餐大小。节点只需要当前上限；没有套餐大小，节点就永远无法自行解除上限。
- `used_other_bytes` 是该订阅在其他所有节点上的用量，以控制服务器最后所知为准。
- 应用是幂等的：同一个 upsert 应用两次不会有任何变化。节点先写入 `state.json`，再以 `since=<rev>` 请求，这就告诉了控制服务器它已应用到哪里（`applied_rev`）。

**上报（节点 → 控制）。** 每 60 秒 `POST /v1/report` 一次；某个凭证达到上限时立即上报：

```
{"epoch": "<uuid>", "seq": 1234, "applied_rev": 42, "version": "…",
 "totals": [{"id", "up", "down", "state": "active" | "capped" | "expired"}],
 "health": {"xray": "ok" | "down", "hysteria": "ok" | "down", "clock": "ok" | "skewed", "load1": 0.4, "mem_pct": 31,
            "cert_expires_at": …,
            "endpoints": {"vless": {"host", "port", "sni", "reality_public_key", "short_id"},
                          "hy2": {"host", "port", "sni"}}}}
```

- `up` 和 `down` 是该凭证在本 `epoch` 下首次出现以来的总量，不是增量。`epoch` 是创建 `counters.json` 时生成的随机 ID；只有计数丢失时才会改变。
- 控制服务器为每个（节点，凭证）保存最后的 `epoch`、`up` 和 `down`。epoch 相同：加上增加的部分。epoch 不同：把新的总量全部加上。同一 epoch 下总量变小的上报会被拒绝，并在管理后台标出。同一份上报发两次不会多加。
- 流量额度的计算信任节点主机：节点可以上报没有发生的流量，从而用完任何买家的额度。有两个限制。一份上报最多只能加上一条 10 Gbit/s 线路在这段时间内能传的量（每个方向分别计算，对所有凭证求和），这段时间是从该节点上一次被计入的上报到现在，再加 10 秒。超过的上报不计入：取其健康状况，不取其总量，管理后台记下次数。总量是累计值，所以正常的突发流量会在之后的上报中计入。某个节点计入的流量超过其他节点中位数的十倍且至少 10 GiB 时，管理后台也会标出。
- `seq` 每次上报加一；`seq` 不大于已见最大值的上报被忽略。
- `endpoints` 包含订阅配置需要的信息（节点自己的公网主机，从不含买家的地址）。加入时也会发送。
- 因为 `endpoints` 会进入买家的链接，控制服务器在加入时和每份上报中都检查它。每个主机是 DNS 名称或 IP 地址；端口不为 0；`vless.sni` 是 DNS 名称，`hy2.sni` 为空、DNS 名称或地址；`reality_public_key` 是 1 到 64 个 base64url 字符；`short_id` 最多 16 个十六进制数字；`flow` 最多 32 个 `a-z`、`0-9` 和 `-`；`pin_sha256` 为空或 64 个十六进制数字（可带冒号）。不合格的上报整份以 `400 bad_endpoint_<字段>` 拒绝。链接中的主机也做百分号编码（IPv6 地址保留方括号）。
- 主机在加入时固定。上报中换了主机时，上报照收，但 endpoints 保持原样，管理后台显示新的主机。要更换节点的主机，运营者需移除该节点再重新添加。主网上每份上报还会重新检查店铺的地址，因为名称可能改为解析到店铺；此时与店铺共用地址的节点不列入订阅，直到不再共用。
- `vless.sni` 和 `hy2.sni`：客户端发送的服务器名。有自有网站的节点两者都填其域名。`hy2.pin_sha256`：可选；证书受公众信任时为空（有自有网站的节点），客户端照常验证，不固定指纹，也不设 `insecure`。

## 执行

- 节点每 5 秒读取自己的计数：Xray 的按用户统计（读取并清零）、Hysteria 的 `GET /traffic?clear=1`。读到的数加到 `counters.json`，并在下一次读取前写入文件。
- 当本节点上 `used_other_bytes + up + down >= cap_bytes` 时，凭证达到上限；`expires_at` 已过（按下文的时钟偏差校正）时，凭证到期。节点从 Xray 中删除该凭证，在 Hysteria 的认证中拒绝它并踢下线（`POST /kick`），并立即上报 `capped` 或 `expired`。这一切不需要控制服务器回应。
- 收到上限更高或到期更晚的 upsert 时，凭证重新启用。
- 局限：有多个节点且控制服务器宕机时，每个节点只知道断开之前其他节点上的用量，因此买家在此期间在其他节点上用的流量可能使总量超过上限。只有一个节点时（`--role all`），上限是精确的。在两次读取之间，买家最多还能多用 5 秒的流量。

## 哪些数据经过通道、哪些被保存（G6）

只有[消息](#消息)中列出的字段会经过通道。控制服务器上，每个凭证保存：`id`、两个密钥、上限、到期时间，以及每个节点最后的 `epoch`、`seq`、`up`、`down`。每个节点保存：`node_id`、标签、证书指纹和到期时间、最后的 `health`、最后上报时间。每次上报覆盖上一次；没有历史，所以没有比“到目前为止的总量”更细的数据。这就是[数据保留](../proposal/operator-duties.zh.md#数据保留)中的“剩余流量”和“服务器整体负载”。

审阅清单。每一行都是一项测试（[测试](#测试)）：

- [ ] 任何消息或保存的记录都不含买家的来源 IP、连接历史、访问目标、DNS 查询、通信内容、按连接的记录或按连接的时间。
- [ ] 计数按凭证汇总；两端都不保存按节点的时间序列。
- [ ] Xray 关闭访问日志；Hysteria 没有访问日志。Xray 的 API 位于 Unix 套接字上，所在目录只有 sulam-node 能打开；Hysteria 的统计 API 只监听 `127.0.0.1`，并设有密钥。两者都只记录 `error` 级别日志。
- [ ] sulam-node 从不调用 Hysteria 的 `/online` 或 `/dump/streams`（后者会列出访问目标），也不调用 Xray 按连接或路由的 API。
- [ ] Hysteria 使用 HTTP 认证，指向 `127.0.0.1` 上的 sulam-node。它的请求带有客户端的 `addr`；sulam-node 的请求类型没有这个字段，所以它在解析时就被丢弃，从不保存或记录。
- [ ] Xray 和 Hysteria 的输出经过 sulam-node，任何含 IPv4 或 IPv6 地址的行都在写入日志（journal）之前被丢弃。Sulam 自己的日志从不打印买家的 IP、凭证密钥或令牌。
- [ ] 控制服务器不记录管理请求的内容。

## 故障时的行为

| 情况 | 结果 |
|---|---|
| 控制服务器宕机 | 节点按最后的状态继续服务，继续执行上限和到期。按退避重试（从 1 秒起翻倍到 60 秒，带随机抖动）。期间创建的凭证在它恢复后送达节点。 |
| 节点宕机 | 它的长轮询停止；连续 3 次没有上报后，控制服务器把它从订阅中移除（[自动运行的部分](operations.zh.md#自动运行的部分)）。恢复后从最后的 `rev` 同步，或做全量同步。 |
| 节点丢失状态 | 用 `since=0` 请求，取得全量状态。`counters.json` 丢失会产生新的 epoch；控制服务器保留已经统计的用量。 |
| 时钟偏差 | 每个状态回答都带 `server_time`。节点记下偏差，用于到期判断和证书轮换。偏差超过 5 分钟时上报 `health.clock: "skewed"`；管理后台会显示。 |
| 重放 | 双向 TLS 阻止线路上的重放。所有消息本身也都是幂等的：状态以 `rev` 和 `id` 为键，上报以 `epoch` 和 `seq` 为键，令牌只能用一次。 |
| 部分同步 | 只有一个回答中的所有变化都应用完，节点才写入 `state.json` 并推进 `applied_rev`。崩溃后从旧的 `rev` 重新请求，得到同样的变化。 |
| 上报丢失 | 下一次上报带有总量，已包含丢失的增量。 |

每次重试都是安全的，因为每条消息要么是完整的目标状态，要么是累计总量。

## 测试

- 每种消息一个单元测试：编码、解码、忽略未知字段、忽略旧 `seq`、epoch 变化、拒绝变小的总量、`full` 同步删除未列出的凭证。
- endpoints：会破坏链接的主机和字段在加入时和上报中被拒绝；新的主机不被采用；链接仍是一行一条；超过线路速率的上报不计入。
- 加入：拒绝错误的指纹、拒绝过期令牌、拒绝第二次使用、接受崩溃后的重做、被移除的节点收到 403 并清空状态。
- 回环双向 TLS 测试：控制和节点在同一进程中、使用 `127.0.0.1`，依次走过创建、上限变更、撤销和重启。
- 控制服务器停止时的上限测试：节点在凭证达到上限时停用它。
- G6 测试：从已知客户端地址经两种协议各跑一次会话，然后在 journal、`/var/lib/sulam`、控制服务器数据库和抓到的每条消息中搜索该地址以及任何 IPv4/IPv6 模式。有任何匹配即失败。

## 所依赖的事实（Xray v26.11.9、Hysteria app/v2.14.0）

- Xray：统计名称 `user>>>[email]>>>traffic>>>uplink|downlink`，只统计设置了 `email` 的用户（Xray 文档 “Statistics”）。运行时通过 HandlerService `AlterInbound`（`AddUserOperation`、`RemoveUserOperation`）增删用户；删除用户不会断开其已有连接。StatsService `QueryStats{pattern, reset}` 读取并清零计数。`log.access: "none"` 关闭访问日志；`log` 块中不写 `access` 反而会打开它。`statsUserOnline` 保持关闭，因为它会记录用户 IP。（已核对：Xray-core 源码）
- Hysteria 2：`trafficStats` 的 `listen` 和 `secret`；`GET /traffic?clear=1`、`POST /kick`、`/online`、`/dump/streams`；HTTP 认证发送 `{addr, auth, tx}`，期望返回 `{ok, id}`（Hysteria 2 文档）。`/traffic` 中 `tx` 是上传，`rx` 是下载。它没有访问日志，但 `info` 级别会记录每个客户端的地址，`warn` 级别会记录访问目标，所以以 `--log-level error` 运行。不加 `--disable-update-check` 会检查更新。一次 kick 只断开一个连接。（已核对：Hysteria 源码，并在 G6 测试中实测）

## 决定

用户已于 2026-12-13 批准。

1. 管理端口为 9443/tcp；可在 `sulam.toml` 中修改。
2. 有多个节点时，控制服务器宕机期间上限可能被超出（[执行](#执行)）。MVP 接受这一点，并在运营者文档中写明。等服务运行多个节点时再重新考虑。
3. 节点连续 7 天连不上控制服务器时停止服务：停用所有凭证，直到再次连上。7 天可在 `sulam.toml` 中修改。这样被盗或被弃置的节点不会一直运行。
4. 从不向节点发送套餐大小。
5. 管理 CA 的轮换不在 MVP 内。以后提供手动的 `sulam node rotate-ca`。
