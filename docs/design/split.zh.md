# sulam-split（`contracts/split`）

[English](split.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

- [分账（G2）](../proposal/mechanisms.zh.md#分账g2) 中的分账合约：不可变，没有所有者。
- 支付上游捐赠和贡献者分成；每个收款人自行提取自己的份额。
- 提取：`distribute()` 和 `withdraw(recipient)` 任何人都可以调用。控制服务器每天进行一次简短的提取运行（`sulam-control payout`，有自己的定时器），读取 `undistributed()` 和 `totalOwed()`。达到 50 个机场代币（USDC 或 USDT）（`[split] payout_threshold`）时，先调用 `distribute()`，再为每个有应得份额的收款人调用 `withdraw`；中途被打断的运行，会在下一次运行中完成剩余的提取。会失败的提取（例如收款人被冻结）会被跳过，并提示运营者。这些交易由安装程序创建的独立提取密钥发送。该密钥只有 root 能读取，并且只交给提取运行；面向互联网、长期运行的服务器从不持有它。提取运行使用独立的用户 `sulam-payout`（组 `sulam`，用于读取控制服务器的配置），所以服务器的用户无法读取密钥的 systemd 凭据，也无法跟踪这次运行。它的锁文件和状态文件放在自己的目录 `/var/lib/sulam/payout`（0750）中；状态文件（0640）不含密钥，`sulam-control queue` 读取它。`sulam install --resume` 会把旧安装的状态文件移到那里。该密钥只持有用于 gas 的 ETH：合约只付给固定的收款人，所以这个密钥无法把收入转到别处。密钥 gas 不足时，提醒运营者，不发送任何交易。
- 字节码哈希记录在 Zikaron。

## 收款地址

- 第 6 步把分账合约设为卖家的 Eravon 收款地址（`seller-payout-set`）。Eravon 对此后签署的条款使用这个收款地址（Eravon v0.1.5 `CLI-SCHEMA.md`，`<seat>-payout-set`）。
- 之后每次运行安装程序，在任何后续步骤之前，它都会读回收款地址（`seller-payout-show`）。如果它不是分账合约，或者 Eravon 付给卖家密钥本身，运行就停下，并说明读到了什么。它不做任何修改：收款地址被改，可能意味着服务器已被入侵，由运营者决定怎么办。
- 这项核对放在 `sulam_core::payout` 中。控制服务器在启动时和每天一次做同样的核对。如果收款地址不是分账合约，`sulam-control queue` 在 `payout_address` 下显示醒目的警告，店铺不再创建新的结账，也不接受收据粘贴（`payout_not_split`），直到之后某次核对重新读到分账合约。已有的订单照常进行。读取失败不改变任何状态，下一轮再试。

## 证明一个分账合约

- 代码哈希只覆盖运行时代码。别的创建代码可以先写入存储，再返回同样的运行时代码，例如预先记下已欠的金额。这时每个读取函数的结果仍然和预期一样。所以代码哈希和读取函数都不能证明一个分账合约。
- 证明分账合约的，是创建它的那笔交易。这笔交易必须是成功的普通创建交易（没有 `to`）。它的回执必须把这个分账合约列为 `contractAddress`，分账合约的地址也必须由它的发送者和 nonce 得出。它的输入必须正好是 sulam-split 的创建代码，后面跟着 ABI 编码的构造函数参数，参数之后没有别的内容。这些参数必须是机场的代币和所列的份额。
- 构造函数只写入代币、份额和收款人列表，不为任何地址写入应得金额（`contracts/split` 中的 `test_constructor_writesOnlyTheSharesAndToken`）。所以这样证明过的分账合约，开始时谁也不欠。
- 对运营者自己部署的分账合约（`split.address`、`split.tx`；[安装流程](installer.zh.md#安装流程)，第 6 步），安装程序做这项核对。sulam-check 在判定一个分账合约符合规范之前，也需要做同样的核对（[sulam-check](check.zh.md)）。
- 由计划中的[分账工厂](split-factory.zh.md)创建的分账合约，改由其 CREATE2 地址证明，不需要找交易（[证明由工厂创建的分账合约](split-factory.zh.md#证明由工厂创建的分账合约)）。

## 审计状态

SulamSplit 尚未经过外部审计。已做的检查：

- 单元测试和模糊测试（`contracts/split/test/SulamSplit.t.sol`）：构造函数检查、分配、舍入与结转、提取、被冻结和被封禁的收款人、不返回值或返回 false 的代币、重入、拒收 ETH、其他代币、代码哈希。
- 不变量测试（`contracts/split/test/SulamSplit.invariants.t.sol`）：随机的 2 到 32 个收款人、随机份额、至少 300 bps 的捐赠，以及随机顺序的付款、分配、提取、冻结、重入调用、ETH 和其他代币。每次调用后检查：资金不会凭空产生或丢失；应付金额相加一致；舍入每个收款人损失不到一个单位，并留到下一次分配；被冻结的收款人不阻碍任何人；一次提取只付给该收款人；收款人、份额、捐赠和代码哈希从不改变。发布检查中运行 128 轮，每轮 64 次调用。
- 用 Slither 0.11.6 做静态分析（`contracts/split/analyze.sh`）。共六个结果：三个误报，一个有意使用的底层调用，两个使用 `immutable` 的建议（不采纳，因为会改变代码哈希）。每条结论写在脚本中。

未覆盖：转账时收取手续费的代币。USDT 可以开启手续费，目前为 0。这些检查只覆盖上面列出的行为，不能代替审计。
