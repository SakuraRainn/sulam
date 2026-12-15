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
- 筛查使用本地制裁名单文件（[制裁名单](#制裁名单)）。不按地区拦截：那需要买家的 IP 地址，而 G6 禁止保存。
- 以 `eravon <命令> --data … --now … --passcode-file …` 调用 Eravon（[Sulam 如何使用 Eravon](eravon.zh.md)）。口令经 systemd `LoadCredential=` 传入，从不出现在命令行上。`HOME` 设为 `/var/lib/sulam/control`，Eravon 在那里保存本机标记。
- 发送（`--send true`）在安装程序第 10 步开启之前一直关闭（[安装流程](installer.zh.md#安装流程)）。运营者可以再关闭它；此时需要交易的订单在管理后台等待。
- 买家凭返回地址中的结账密钥访问订单；只存其 SHA-256。钱包登录尚未实现。

## 争议

- 订单等待确认期间，买家可以在 Eravon 应用里发起争议。争议进行中（`disputed`）时，订阅照常可用，仍受上限约束。订单页提示争议进行中，不提供“退款”和“保留并解锁”，服务器也拒绝这两项请求。
- 证据不是必需的：Galeed 判官可以在没有证据的情况下裁决（../galeed crates/app/src/verdict.rs，签署前检查）。卖家交付时已把所交付文件的清单提交到链上。服务器另行提交证据的功能尚未实现。
- 裁决在同一笔交易中结案并付款。随后控制服务器从 `seller-order-show`（`detail.fee.split`，../eravon crates/eravon-cli/src/deskops/orderpage.rs）读取各方实得金额，按卖家所得占价格的比例设置凭证：
  - 0：吊销凭证，订单以已退款结束，与卖家退款相同。
  - 全价：上限提升到完整套餐，与“保留并解锁”相同。
  - 介于两者之间：上限改为套餐流量的同一比例，直到订阅到期。卖家得到价格的 60%，买家保留 60% 的流量。
- 买家签署的和解（`settled`）按同样方式处理。判官未按时裁决（`lapsed`）时只提示运营者；链上之后如何进行尚未核实。

## 制裁名单

- 名单为美国财政部 OFAC SDN 名单（[制裁筛查](../proposal/operator-duties.zh.md#制裁筛查)）。每个运营者的服务器每天由 systemd 定时器直接从财政部获取（`https://sanctionslistservice.ofac.treas.gov/api/PublicationPreview/exports/SDN.XML`），不经过 Sulam 作者。
- 从文件中取出所有“Digital Currency Address”条目里的 `0x` 地址，不论条目标注哪条链：以太坊格式的地址在所有 EVM 链上相同。结果连同名单发布日期写成本地名单文件（每行一个地址），完整写好后才替换旧文件。
- 获取失败时，继续使用上一次成功的名单，并在管理后台提醒运营者。名单超过 7 天或没有名单时，每笔已付款订单都在管理后台等待运营者处理，与命中名单相同。
- 筛查用名单检查三类地址：收据中买家的密钥地址和收款地址，以及筛查前向订单预算地址转入 USDC 的每个钱包。Eravon 不报告转账方（[Sulam 如何使用 Eravon](eravon.zh.md)），所以控制服务器通过自身配置中的 RPC 端点（由安装程序设置；Eravon 不提供它的端点）自行读取代币转入预算地址的 `Transfer` 日志。没有端点应答时，订单等待运营者处理。退款总是退到收款地址，而不是转账方，因此两边都要检查。
- 命中名单的订单永不开启，交付期限过后资金经托管退回。某些制度是否要求冻结并报告而非退回，仍待各运营者自行确认（[制裁筛查](../proposal/operator-duties.zh.md#制裁筛查)）。
