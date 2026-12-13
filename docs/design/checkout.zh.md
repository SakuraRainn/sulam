# 收银台

[English](checkout.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

**MVP：Eravon 调用与返回**（Eravon 手册 §5.13）。付款不经过任何 Sulam 代码。

- “用 Eravon 付款”链接到 `eravon://launch?e=<付款链接>&back=<返回地址>`。
- 返回地址是控制服务器的返回页（[控制服务器（`server/control`）](control.zh.md)），带有 Sulam 自己的订单号。
- Eravon 应用（桌面版或 Android 版）自行核验，买家用应用内置的钱包付款，或扫二维码、用“在钱包中打开”从别的钱包付款。
- 如果没有安装 Eravon，页面会说明如何安装。

**日后：收银台弹窗（`apps/checkout`）。** 即[付款（G3、G4）](../proposal/mechanisms.zh.md#付款g3g4) 所述，供没有 Eravon 的买家使用（iPhone、只用浏览器）。只有一个已发布构建，其哈希记录在 Zikaron。
