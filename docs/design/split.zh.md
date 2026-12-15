# sulam-split（`contracts/split`）

[English](split.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

- [分账（G2）](../proposal/mechanisms.zh.md#分账g2) 中的分账合约：不可变，没有所有者。
- 支付上游捐赠和贡献者分成；每个收款人自行提取自己的份额。
- 提取：`distribute()` 和 `withdraw(recipient)` 任何人都可以调用。控制服务器每天读取一次 `undistributed()`；达到 50 USDC（可设置）时，先调用 `distribute()`，再为每个收款人调用 `withdraw`。这些交易由安装程序创建的独立提取密钥发送。该密钥保存在服务器上，只有控制服务器能读取，且只持有用于 gas 的 ETH：合约只付给固定的收款人，所以这个密钥无法把收入转到别处。密钥 gas 不足时，管理后台提醒运营者，不发送任何交易。
- 字节码哈希记录在 Zikaron。
