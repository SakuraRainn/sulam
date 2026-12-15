# sulam-node（`server/node`）

[English](node.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

每台代理服务器一个。

- 配置并运行 Xray（VLESS）和 Hysteria 2。
- 网络默认设置（[网络层默认限制（内置于 sulam-node）](../proposal/operator-duties.zh.md#网络层默认限制内置于-sulam-node)）：封锁 25 端口、不做入站端口转发、不得访问私有网络和云元数据。按来源的连接数限制和 SYN 速率限制在安装程序的 nftables 表中（[安装流程](installer.zh.md#安装流程)）；Xray 和 Hysteria 都无法按凭证限制连接数。代理还会拒绝 NAT64（`64:ff9b::/96`、`64:ff9b:1::/48`），以及 `host` 或 `listen` 为 IP 地址时节点自身的地址。回到本服务器的其他途径由安装程序的 nftables 表封住：sulam-node 以自己的组 `sulam-node` 运行，Xray 和 Hysteria 继承这个组；该组向本服务器任何地址（IPv4 和 IPv6，含回环）发起的新连接都会被拒绝，无论买家给出的是名称还是地址。只有少数回环端口对它开放：sulam-node 与 Hysteria 之间的通信、发往本地解析器的 DNS，以及 `--role all` 时控制服务器的管理端口。因此 Reality 的目标不能是本服务器上的站点。服务器仅通过 1:1 NAT 拥有的地址不在网卡上，不在此列。输出过滤器还会丢弃含有域名的行。
- 按凭证统计流量；向控制服务器上报总量。
- 执行每个凭证当前的流量上限：退款期限内为套餐的 10%，之后为完整套餐。
- VLESS 使用 Reality，默认模仿 `www.microsoft.com:443`；运营者可以更改。
- Hysteria 使用自签证书。订阅配置固定其 SHA-256，因此节点不需要域名，也不需要 80 端口。
- Xray 无法断开单个用户已有的连接。被撤销的用户仍在连接时，Xray 会重启，每分钟最多一次。
- Xray 和 Hysteria 只记录 `error` 级别日志：更低的级别会记录客户端地址或访问目标。它们的输出经过 sulam-node，任何含地址的行都被丢弃。Xray 的管理 API 位于 Unix 套接字上，所在目录只有 sulam-node 能打开。
- 不保留活动日志（G6）。这只涵盖 Sulam 自己的软件；服务器上没有其他软件记录日志，只有在等级 3 才能证明。
- 用一次性令牌加入，换取自己的密钥；此后通过双向 TLS 与控制服务器通信，所用的管理通道与用户流量分开（[控制服务器 ↔ 节点协议](protocol.zh.md)）。
