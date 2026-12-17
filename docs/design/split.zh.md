# sulam-split（`contracts/split`）

[English](split.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

- [分账（G2）](../proposal/mechanisms.zh.md#分账g2) 中的分账合约：不可变，没有所有者。
- 支付上游捐赠和贡献者分成；每个收款人自行提取自己的份额。
- 提取：`distribute()` 和 `withdraw(recipient)` 任何人都可以调用。控制服务器每天进行一次简短的提取运行（`sulam-control payout`，有自己的定时器），读取 `undistributed()` 和 `totalOwed()`。达到 50 个机场代币（USDC 或 USDT）（`[split] payout_threshold`）时，先调用 `distribute()`，再为每个有应得份额的收款人调用 `withdraw`；中途被打断的运行，会在下一次运行中完成剩余的提取。会失败的提取（例如收款人被冻结）会被跳过，并提示运营者。这些交易由安装程序创建的独立提取密钥发送。该密钥只有 root 能读取，并且只交给提取运行；面向互联网、长期运行的服务器从不持有它。该密钥只持有用于 gas 的 ETH：合约只付给固定的收款人，所以这个密钥无法把收入转到别处。密钥 gas 不足时，提醒运营者，不发送任何交易。
- 字节码哈希记录在 Zikaron。
