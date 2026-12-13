# 控制服务器（`server/control`）

[English](control.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

每个服务一台。

- 用运营者的卖家密钥运行 Eravon 卖家席位（`eravon` 命令行）：读取订单、核验返回的收据、开启案件。
- 返回页：对 Eravon 的每次返回先做核验（`seller-receipt-paste`，再查链上），之后才算订单已付款。返回可以伪造，只有这些核验才算数。
- 订单监视：同时跟踪运营者在链上的 Eravon 订单，即使买家没有返回，也照样为其开通服务。
- 筛查队列与开通：订单开启后，在节点上创建凭证（[控制服务器 ↔ 节点协议](protocol.zh.md)）。
- 提供网页应用及其 API（需钱包登录）。
- 订阅端点：代理客户端（Clash、sing-box、v2rayN）获取配置的 URL。
- 只保存[数据保留](../proposal/operator-duties.zh.md#数据保留) 允许的数据。买家钱包与其订阅之间的关联只保留到订阅到期为止。
