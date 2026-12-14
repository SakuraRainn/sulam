# sulam-node（`server/node`）

[English](node.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

每台代理服务器一个。

- 配置并运行 Xray（VLESS）和 Hysteria 2。
- 网络默认设置（[网络层默认限制（内置于 sulam-node）](../proposal/operator-duties.zh.md#网络层默认限制内置于-sulam-node)）：封锁 25 端口、不做入站转发、连接数上限、防 DoS 攻击。
- 按凭证统计流量；向控制服务器上报总量。
- 执行每个凭证当前的流量上限：退款期限内为套餐的 10%，之后为完整套餐。
- 不保留活动日志（G6）。这只涵盖 Sulam 自己的软件；服务器上没有其他软件记录日志，只有在等级 3 才能证明。
- 用一次性令牌加入，换取自己的密钥；此后通过双向 TLS 与控制服务器通信，所用的管理通道与用户流量分开（[控制服务器 ↔ 节点协议](protocol.zh.md)）。
