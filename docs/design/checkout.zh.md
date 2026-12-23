# 收银台

[English](checkout.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

**MVP：Eravon 调用与返回**（Eravon 手册 §5.13）。付款不经过任何 Sulam 代码。

- “用 Eravon 付款”链接到 `eravon://launch?e=<付款链接>&back=<返回地址>`。
- 返回地址是控制服务器的返回页（[控制服务器（`server/control`）](control.zh.md)），带有 Sulam 自己的订单号。
- Eravon 应用（桌面版或 Android 版）自行核验，买家用应用内置的钱包付款，或扫二维码、用“在钱包中打开”从别的钱包付款。
- 如果没有安装 Eravon，页面会说明如何安装。

### 一次付款多个订单

从 Eravon 0.1.6 起，付款页有一个数量控件（1 到 10）。Sulam 生成的付款链接不带 `&n`，所以从 1 开始，但买家可以调高，而 Eravon 没有可以为某个商品禁止这样做的设置（Eravon `docs/manual.en.md` §5.13，7924dd25，尚未发布）。一次 Sulam 结账就是一个订单、一份订阅。

- **付款前。** 结账页写明：每次结账买一份订阅，在 Eravon 应用中保持数量为 1。要第二份订阅，就再结账一次。
- **带多个订单的返回**（`eravon_count` 大于 1，或收据以 `eravon-receipts:` 开头）不绑定任何订单。返回页说明本店每次结账只收一个订单，并说明如何绑定其中一个：在 Eravon 应用中打开“订单”，选其中一个订单，点**复制收据**，贴到订单页。其余订单永远不会被开启；买家等各自的开启期过后，用**退回未开启的订单**逐个取回。页面列出 `eravon_orders` 中的订单号（`<链> · 0x<8 位十六进制>…<4 位十六进制>`，与订单页相同），不显示买家地址（G1）。
- **贴入的合并收据**在调用 Eravon 之前就被拒绝，无论在返回页、订单页还是 `POST /api/receipt`。Eravon 0.1.5 本来就会拒绝它（`E_RECEIPT_PREFIX`）；Eravon 0.1.6 会记录其中每个订单，包括 Sulam 不绑定的订单，所以 Sulam 从不把它交给 Eravon。Sulam 只读它的 `eravon-receipts:` 前缀，不拆分也不核验。
- 未绑定的订单不保存任何内容，不计入套餐的订单上限，也不计入等待付款的 200 个结账。
- 只有一个订单的返回不变：Eravon 0.1.6 发出的内容与 0.1.5 逐字节相同。

日后，若 Eravon 提供每个商品的最大数量（[Sulam 需要 Eravon 提供的](eravon.zh.md#sulam-需要-eravon-提供的)，第 8 项），安装程序把它设为 1，多出的订单就根本无法付款。

**日后：收银台弹窗（`apps/checkout`）。** 即[付款（G3、G4）](../proposal/mechanisms.zh.md#付款g3g4) 所述，供没有 Eravon 的买家使用（iPhone、只用浏览器）。只有一个已发布构建，其哈希记录在 Zikaron。
