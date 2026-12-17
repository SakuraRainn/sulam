# sulam-split (`contracts/split`)

English | [中文](split.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

- The split contract from [Revenue split (G2)](../proposal/mechanisms.md#revenue-split-g2): immutable, no owner.
- Pays the upstream donation and the contributors; each recipient withdraws their own share.
- Payout: `distribute()` and `withdraw(recipient)` may be called by anyone. Once a day a short run of the control server (`sulam-control payout`, its own timer) reads `undistributed()` and `totalOwed()`. At 50 of the service's token (USDC or USDT) or more (`[split] payout_threshold`) it calls `distribute()` and then `withdraw` for each recipient owed something; a run that was cut off finishes its withdrawals on the next run. A withdrawal that would fail, such as for a frozen recipient, is skipped and shown to the operator. The transactions come from a separate payout key that the installer creates. It is stored root-only, and only the payout run receives it; the long-running server, which faces the internet, never holds it. The key only ever holds ETH for gas: the contract pays only its fixed recipients, so this key cannot move revenue anywhere else. If the key lacks gas, the operator is warned and nothing is sent.
- Bytecode hash recorded in Zikaron.
