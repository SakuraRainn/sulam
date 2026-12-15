# sulam-split (`contracts/split`)

English | [中文](split.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

- The split contract from [Revenue split (G2)](../proposal/mechanisms.md#revenue-split-g2): immutable, no owner.
- Pays the upstream donation and the contributors; each recipient withdraws their own share.
- Payout: `distribute()` and `withdraw(recipient)` may be called by anyone. Once a day the control server reads `undistributed()`; at 50 USDC or more (a setting) it calls `distribute()` and then `withdraw` for each recipient. It sends them from a separate payout key that the installer creates, kept on the server and readable by the control server only, which only ever holds ETH for gas: the contract pays only its fixed recipients, so this key cannot move revenue anywhere else. If the key lacks gas, the console warns the operator and nothing is sent.
- Bytecode hash recorded in Zikaron.
