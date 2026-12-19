# 核心库（`packages/core`）

[English](core.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

- 链客户端：读取订单、商品、分账支付。
- 网页应用和服务器共用的类型。
- MVP 的检查页不使用它：这个库是 Rust，[sulam-check](check.zh.md#依赖) 用自己的小型 TypeScript 读取器。
- 日后为收银台弹窗：如可行，将 Eravon 的核验编译为 WebAssembly。
