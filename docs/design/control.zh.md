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

## 存储与访问

- 状态存于一个 JSON 文件 `/var/lib/sulam/control/state.json`（0600），每次改动后原子地重写。只存[数据保留](../proposal/operator-duties.zh.md#数据保留)允许的内容。
- 买家的订单密钥保留到订阅到期。退款地址在筛查完成后即删除。
- 交付的订阅链接保存在文件中，直到订阅到期，以备之后的服务质量争议，然后删除。退款时也会删除。
- 筛查使用本地制裁名单文件。命中，或根本没有名单时，订单在管理后台等待运营者决定。不按地区拦截：那需要买家的 IP 地址，而 G6 禁止保存。
- 以 `eravon <命令> --data … --now … --passcode-file …` 调用 Eravon（[Sulam 如何使用 Eravon](eravon.zh.md)）。口令经 systemd `LoadCredential=` 传入，从不出现在命令行上。`HOME` 设为 `/var/lib/sulam/control`，Eravon 在那里保存本机标记。
- 发送（`--send true`）在安装程序第 10 步开启之前一直关闭（[安装流程](installer.zh.md#安装流程)）。运营者可以再关闭它；此时需要交易的订单在管理后台等待。
- 买家凭返回地址中的结账密钥访问订单；只存其 SHA-256。钱包登录尚未实现。
