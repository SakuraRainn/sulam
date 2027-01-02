# 核心库（`packages/core`）

[English](core.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

- 由控制服务器、sulam-node、安装程序和发布工具使用。
- 共用的类型：网络和代币，以及[控制服务器 ↔ 节点协议](protocol.zh.md)的消息。
- 以太坊基础部件：Keccak-256、地址、ABI 调用数据、RLP，以及用提取密钥签名（[sulam-split](split.zh.md)）。它自己不读取链：订单和商品通过 `eravon` 命令行读取（[Sulam 如何使用 Eravon](eravon.zh.md)），少数直接的 JSON-RPC 读取在控制服务器和安装程序中。
- 安装程序和控制服务器共用的检查：[判官检查](eravon.zh.md#判官检查)和[收款地址](split.zh.md#收款地址)检查，以及 Eravon 数据目录上的锁（[每个数据目录只有一个写入者](eravon.zh.md#每个数据目录只有一个写入者)）。
- 读取 `eravon` 拒绝时仍已完成的内容；显示 URL 之前只保留协议和主机，因为路径里可能有访问令牌。
- MVP 的检查页不使用它：这个库是 Rust，[sulam-check](check.zh.md#依赖) 用自己的小型 TypeScript 读取器。
- 日后为收银台弹窗：如可行，将 Eravon 的核验编译为 WebAssembly。
