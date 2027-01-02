# sulam-check（`apps/check`）

[English](check.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

一个静态页面，在访问者的浏览器里读取链上数据，针对一个机场显示：它的订单、退款、分账出款和捐赠，以及它是否达到规范符合等级 1（[公开透明与规范符合性（G1）](../proposal/mechanisms.zh.md#公开透明与规范符合性g1)）。背后没有 Sulam 的服务器。同一套代码也可以作为命令行运行，供行会、脚本和测试使用。

标为“(D<n>)”的选择列在[决定](#决定)一节。

## 它从不做的事

- 从不显示买家地址（G1）。从不在请求中发送买家地址，也从不查询为订单付款的代币转账：那些转账写着买家。
- 从不要求连接钱包，从不签名或发送任何东西。
- 不记日志的状态只显示为“自称”（等级 1 和 2）或“经证明”（等级 3），绝不只写“不记日志”。MVP 中页面只读等级 1，所以总是显示“自称”。
- 除了访问者能看到并能更换的链节点之外，不从任何第三方加载内容。没有统计分析，没有外站字体，没有错误上报。
- 检查不通过只是证据，不是裁决。页面会写明这一点。偏离是否违背 Sulam 的原则，由 Galeed 判官裁定（[发现偏离时](../proposal/mechanisms.zh.md#公开透明与规范符合性g1)）。
- 对所有判官和行会一视同仁：不评分，不标“推荐”，也不对照任何名单。没有“Sulam 行会”，模板也不推荐任何判官或行会。

## 如何指定一个机场

一个机场由**链和它的 Eravon 卖家密钥**指定（D2）。一次安装只在一条链上、用一个卖家密钥出售（[链](chains.zh.md)）。它开启的每笔订单都在 Eravon 的 `Opened` 事件里带着这个密钥，所以用它也能找到已退款的订单。只用分账合约地址，只能找到已放款的订单。

页面接受以下两种输入之一：

- 链和卖家地址，例如 `…/check/#base/0x<卖家>`。`#` 之后的部分从不发送给网站主机；
- 一个 Eravon 付款链接（`eravon://open?e=…`）。页面解码它（`eravon.link/1` §3.2），取回它所指交易的回执，取出看板上哈希与链接一致的 `Posted` 日志，再从挂单中读出 `chainId` 和 `order.sellerKey`（`eravon.link/1` §2.1、§2.2、§10）。

可选的起始区块（`#base/0x<卖家>/from=<区块>`）可以缩短扫描。页面会明说：该区块之前的订单没有读取。不给起始区块时，从该链上第一个 Eravon 区块开始扫描（Eravon v0.1.7 `crates/eravon-literals/src/constants.rs`：Base 70,877,371；OP Mainnet 159,372,716；以太坊主网 26,496,124；Sepolia 11,998,635）。

表单默认选择 Base。

运营者的商店页会用自己的链和卖家地址链接到检查页。这个链接是[网页应用](web.zh.md)的后续改动；之后安装器最后一步会打印这个链接（[安装流程](installer.zh.md#安装流程)）。

在 Galeed 继承簿上转移过的卖家密钥（`eravon.link/1` §10，“Rotation”）不在 MVP 内。页面只读它拿到的那个密钥。

## 等级 1 检查什么

等级 1 有三项（[公开透明与规范符合性（G1）](../proposal/mechanisms.zh.md#公开透明与规范符合性g1)）。页面对任一已开启订单所付款的每个分账合约、每笔已开启的订单，以及当前在售的每个套餐，都做这些检查。

| # | 检查项 | 怎样读取 | 何时通过 |
|---|---|---|---|
| L1.1 | 分账合约就是发布的 sulam-split | `eth_getCode(分账合约)`，再算 keccak-256；以及创建分账合约的那笔交易（见下文）；或由记录的工厂算出的分账合约 CREATE2 地址 | 哈希是发布记录列出的值之一（目前为 `0xcd2645…daab`，`contracts/split/README.md`），并且分账合约的创建已被证明 |
| L1.2 | 捐赠不低于 3%，且给维护者 | 分账合约上的 `donationBps()`、`donationRecipients()`、`contributors()`、`token()` | `donationBps` ≥ 300 且等于各捐赠份额之和；全部份额之和为 10000；每个捐赠接收方都是发布记录中的维护者地址；没有地址重复；`token()` 是订单的代币，并且是 G4 在这条链上允许的代币（[链](chains.zh.md)） |
| L1.3 | 每笔订单都有 3 天期限和 100% 退款档位 | 订单自己的条款，从发出其 `Opened` 事件的那笔交易的 calldata 解码（`init(OrderTerms,…)`；Eravon v0.1.7 `Eravon.sol`：“the terms are in the init calldata and the Opened event”） | `confirmWindow` = 259200 秒（D5）；最后一档的 `buyerBps` = 10000（D6）；`sellerPayout` 是通过 L1.1 和 L1.2 的分账合约；`token` 是这个机场的代币 |

只比对代码哈希是不够的。它只覆盖运行时代码，别的创建代码可以写入别的存储，例如预先记下已欠的金额（`contracts/split/README.md`，“Code hash”）。只有证明了创建交易的分账合约才算符合规范，只凭代码哈希和读取函数不算（[证明一个分账合约](split.zh.md#证明一个分账合约)）。页面和安装器一样地证明它：

- 它通过分账合约的 `RecipientSet` 事件找到这笔交易，这个事件只有构造函数会发出（`contracts/split/src/SulamSplit.sol`）。这些事件必须都来自同一笔交易。页面从这条链上 Eravon 的第一个区块开始查找。
- 这笔交易必须是成功的普通创建交易（没有 `to`）。它的回执必须把这个分账合约列为 `contractAddress`。
- 分账合约的地址必须是 keccak-256(rlp([发送者, nonce])) 的最后 20 个字节。
- 它的输入必须正好是 sulam-split 的创建代码，后面跟着分账合约视图所返回的代币和份额的 ABI 编码，之后没有别的内容。创建代码由发布记录列出。Sepolia 预览版用的是 `server/installer/assets/sulam-split.initcode.hex`。
- 交易和回执在两个节点上都读取，两者必须一致（D3）。
- 由[分账工厂](split-factory.zh.md)创建的分账合约，由其 CREATE2 地址证明：读取函数返回的代币和份额、记录的工厂和已发布的创建代码，必须算出这个分账合约的地址（[证明由工厂创建的分账合约](split-factory.zh.md#证明由工厂创建的分账合约)）。页面先尝试这种证明，它不需要任何交易。地址不符的分账合约只能如上用创建交易证明。

找不到创建交易或读取失败，结果是“无法检查”。创建交易违反其中任何一条，L1.1 不通过。L1.2 仍从视图读取份额。创建已被证明，就说明视图返回的正是构造函数收到的参数。

L1.3 读的是订单真实的条款，不是挂单。合约不检查报价与它所指的文件是否一致，只有 calldata 才说明订单按什么条款运行。Eravon 直接从当事方的密钥发送 `init`，不经过 Multicall3（Eravon v0.1.5 `crates/eravon-standard/src/call.rs` 第 289 行）。所以这笔交易的 `to` 就是订单合约，输入就是 `init` 调用。如果 `to` 是别的地址，页面读不到条款，这笔订单显示“无法检查”，而不是“通过”。

**购买之前。** 同样的 L1.3 规则也用于当前在售的每个套餐。页面从 Eravon 看板读取卖家自己的挂单：`poster` 为卖家密钥的 `Posted` 日志（`eravon.link/1` §2.7、§6.2）。对每一份，它检查 `sha256(terms.inline_md)` = `terms.hash`（`eravon.link/1` §2.1）。卖家已撤回的（Eravon 逻辑合约上的 `revoked(seller, termsHash)`）或 `order.expiry` 已过的套餐不计入。它只读数字，不重复 Eravon 对签名、判官和报价的检查；这些检查由 Eravon 应用在买家付款前完成。

**真实的订单。** 只有发出者的代码哈希等于该链所列 Eravon 逻辑合约的代理代码哈希时，`Opened` 事件才算数（Eravon v0.1.7 `CODEHASH.md`；`constants.rs` 中的 `STANDARD_TABLE` 和各网络的 `past`）。任何人都能发出写着任意卖家的假 `Opened` 事件。页面忽略这些，记为“已忽略：不是 Eravon 订单”。

**两个合约。** 页面读取该链列出的每个合约上的订单，并说明订单在哪个合约上。旧合约上的商品不算在售，因为它不再接收新订单。

**Sepolia 上的试行代。** 在 Sepolia 上，Eravon 还列出一个过去的版本（逻辑合约 `0x092d…1Bca`，`constants.rs` 中的 `TRIAL_SEPOLIA`）。它的 ABI 较旧（Eravon v0.1.7 `crates/eravon-standard/past/trial/src/Eravon.sol`）：`OrderTerms` 没有 `prev`，`status()` 返回 14 个值，也没有 `stage()`。页面按这个结构解码它的 `init`，买家所得份额则从订单自己的事件（`Refunded`、`Settled`、`Ruled`、`Lapsed`）和阶段得出。

**结果。** 所读取的每笔订单、每个分账合约和每个套餐都通过全部检查项时，等级 1 为**达到**。任一项不通过时为**未达到**，页面写明是哪一项、哪笔订单或哪个套餐。读取失败、没有覆盖这条链的发布记录、某笔订单的条款读不到，或者没有找到任何订单和套餐时，为**无法检查**。页面从不把“无法检查”算成“达到”。

**等级 2 和 3** 在 MVP 中不读取。页面显示“等级 2：本页不读取”“等级 3：未经证明”，以及“不记日志：自称”。

## 读取链上数据

所有读取都用 JSON-RPC：`eth_blockNumber`、`eth_getLogs`、`eth_getCode`、`eth_call`、`eth_getTransactionByHash`、`eth_getTransactionReceipt`、`eth_getBlockByNumber`。

1. **订单。** 用 `eth_getLogs` 查询 `Opened`，第 2 个 topic = 卖家密钥，不限地址，按区块范围分段，段长随节点的限制调整。第 3 个 topic 是买家，解码器立即丢弃它。
2. **真伪。** 对每个发出者调用 `eth_getCode`，代码哈希必须是 Eravon 的代理代码哈希。
3. **条款。** 对每条 `Opened` 日志调用 `eth_getTransactionByHash`，按 `init` 解码。只保留报价中卖家一方的字段：`sellerPayout`、`token`、`amount`、`deliveryWindow`、`confirmWindow`、`ladder`、`termsHash`、`judge` 和 `guild`。`buyerKey`、`buyerPayout` 和 `openBy` 由解码器丢弃。
4. **状态。** 通过 Multicall3（`0xcA11…CA11`，Eravon v0.1.7 `constants.rs`）在每个订单合约上读取：`status()`（阶段、`claimedAt`）和 `stage()`（是否结束、买家所得份额，以基点计）。`stage()` 也返回买家密钥，解码器将其丢弃。
5. **订单的事件。** 以订单合约列表为地址调用 `eth_getLogs`：`Refunded(cause)`、`Closed(…)`、`Settled`、`Ruled`、`Lapsed`、`Resigned`、`Disputed`、`DeliveryClaimed`。`Swept` 只在其 `who` topic 为分账合约时读取。
6. **进入分账合约的钱。** 在代币合约上调用 `eth_getLogs`：第 2 个 topic = 分账合约的 `Transfer`。来自这个卖家真实订单的转账算收入。其他转入分账合约的钱单独显示为“不是来自本机场的订单”。
7. **分账合约。** 视图：`donationBps`、`donationRecipients`、`contributors`、`token`、`totalCredited`、`totalWithdrawn`、`owed`、`totalOwed`、`undistributed`。事件：`Withdrawn`、`Distributed`。创建：在分账合约上用 `eth_getLogs` 查询 `RecipientSet`，再对那笔交易调用 `eth_getTransactionByHash` 和 `eth_getTransactionReceipt`。
8. **在售套餐。** 先对 Eravon 看板（`0x62D4…6420`，`CODEHASH.md`）调用 `eth_getCode`：它的代码哈希必须是看板的代码哈希。再在看板上调用 `eth_getLogs`：第 1 个 topic = 卖家密钥的 `Posted`。再在逻辑合约上调用 `revoked(seller, termsHash)`。
9. **时间。** 对 `Opened` 和 `Closed` 所在区块调用 `eth_getBlockByNumber`，每个区块一次。

结果只在本次访问中保存在内存里（D7）。离开页面即忘掉。

## 页面显示什么

**每笔订单**（最新的在前）：

- 订单编号，与 Eravon 应用的显示方式相同：订单合约的 `<链> · 0x<8 位十六进制>…<4 位十六进制>`，并附完整地址供复制（D10）；
- 套餐：价格、代币，以及条款中 `goods_md` 的第一行，作为纯文本显示。条款取自看板上卖家自己发布、`termsHash` 与订单相同的挂单；没有这样的挂单时，不显示这一行；
- 开启时间、交付时间（来自 `claimedAt`）、结束时间；
- 用平白的话说明状态：等待交付；已交付，退款期限至 <日期>；争议中；已放款；已全额退款；已裁决（买家得 N%）；已和解（买家得 N%）；判官已辞任；已逾期；
- 对退款，说明是怎样结束的：机场退款（cause 3）、交付期限已过（cause 0）、判官的受理期限已过（cause 1）、未按时开启（cause 2）、买家取消（cause 4）（`Eravon.sol`，`event Refunded`）；
- 这笔订单付给分账合约的金额；
- 判官地址（指定判官）或行会地址（行会抽选）；
- 它的等级 1 结果（L1.3），不通过时附原因。

**合计：** 已开启、已结束、已放款、全额退款、部分退款、进行中、争议中的订单数。付给分账合约的收入。退款：已结束订单 `金额 × 买家份额` 之和。按笔数计的退款率（买家份额大于 0 的已结束订单占全部已结束订单的比例）和按金额计的退款率。

**出款与捐赠**，按分账合约列出：每个接收方的地址、份额、是否为维护者（只有发布记录写明该地址时才标为“Xray (XTLS)”或“Hysteria (apernet)”）；已入账、已提取、尚欠；未分配余额；带日期的提取记录。捐赠就是维护者那几行。贡献者的地址会显示：他们属于运营者一方，按 G1 公开。

**当前在售套餐：** 价格、`goods_md` 的第一行、各期限、退款档位，以及 L1.3 结果。整天的期限以天显示；不足一天或带零头的期限以小时和分钟显示（“2 小时”“1 天 6 小时”）。

**规范符合面板：** 等级 1 达到、未达到或无法检查，并列出每一项；扫描的区块范围；所用节点；所用发布记录；等级 2、3 和不记日志那几行。

**从不显示：** 买家密钥、买家收款地址、`Opened` 的买家 topic、付款转账、退给买家的转账、`seatOf` 中的当事方。从未开启的订单（例如筛查时被拒的）不显示：它们没有 `Opened` 事件，货款已经通过 Eravon 退回。页面在合计下方说明一次。

## 它需要发布记录提供什么

[在 Zikaron 中记录一个版本](release.zh.md#在-zikaron-中记录一个版本)为 sulam-check 提供它需要的：

1. 每个版本一份机器可读的记录，至少包括：认可的分账合约运行时代码哈希和创建代码；最低捐赠份额（300）；各链的维护者地址；要求的确认期限（259200 秒）和退款规则（D5、D6）；G4 在各链允许的代币；该版本认可的 Eravon 逻辑合约与代理代码哈希。
2. 这份记录的哈希由作者的 Zikaron 身份锚定，并能判断它未被撤销。Zikaron 在以太坊主网上的登记合约为 `0x36Ea…809A`，起始区块 26,087,229（Zikaron v0.2.4 `README.en.md`，“Networks”）。它的 `Anchored(author, hash)` 事件两个字段都是 indexed（`ZikaronRegistry.sol`），一次 `eth_getLogs` 即可核对。
3. 作者的 Zikaron 身份地址，发布在本仓库中，供检查页的构建固定下来。

构建把每个已记录版本的值放在 `apps/check/src/core/recorded.ts` 中，由 `sulam-release check-record` 从该版本的清单文件和默认配置打印出来，所以页面运行时不取任何文件。发布根的密钥也固定在这个文件里。检查 Sepolia 以外的机场时，页面向两个以太坊主网节点各发一次 `eth_getLogs`，询问根的密钥是否在所写的区块锚定了该条目。两个节点都必须显示它，否则 L1.1 至 L1.3 为“无法检查”。页面的提示会把这两个节点和其他节点一起列出。

页面自己不检查的是：该条目记录的就是这份清单文件，以及它没有被撤回。这两点在账本里，不在链上。作者在加入一个版本之前用 `release/verify-record.sh` 核对，撤回的版本由作者手动标记。

有多个版本时，其中任何一个认可的分账合约、工厂、代币、维护者或 Eravon 代次都算认可；捐赠份额、期限和最后一档退款以最新版本为准。

每条链对照什么：

- **Sepolia：** 页面对照本仓库构建出的值（`contracts/split/README.md` 中的分账合约代码哈希，`server/installer/assets/sulam-split.initcode.hex` 中的分账合约创建代码，[分账（G2）](../proposal/mechanisms.zh.md#分账g2)中的 Xray 地址），并标为“Sepolia 测试：对照 sulam-check 内置的值，不是从发布记录读取的”（D11）。
- **Base、OP Mainnet、以太坊主网：** 对照已记录的版本，从 0.1.0 起。没有覆盖该链的版本时，L1.1 至 L1.3 显示“无法检查：Zikaron 中尚无发布记录”。

在代码中，只有 `apps/check/src/core/release.ts` 保存这些值。它对每条链返回一份发布记录，或者没有记录的原因。检查的其余部分不知道这些值从哪里来。

## 链节点与访问者的隐私

页面只与页面上列出的节点通信。默认是 Eravon 为各链列出的节点（Eravon v0.1.7 `crates/eravon-literals/src/factory.rs`、`constants.rs`）：

| 链 | 默认节点 |
|---|---|
| Base | `mainnet.base.org`、`base.gateway.tenderly.co`、`base-rpc.publicnode.com` |
| OP Mainnet | `mainnet.optimism.io`、`optimism.gateway.tenderly.co`、`optimism-rpc.publicnode.com` |
| 以太坊主网 | `mainnet.gateway.tenderly.co`、`rpc.mevblocker.io`、`ethereum-rpc.publicnode.com` |
| Sepolia | `rpc.sepolia.ethpandaops.io`、`sepolia.gateway.tenderly.co`、`ethereum-sepolia-rpc.publicnode.com` |

访问者可以换成自己的节点，包括自己电脑上的节点（`http://127.0.0.1:…`）。

列表和逐笔订单的读取发往一个节点。等级 1 的各项（分账合约的代码和视图、挂单的数字）再从另一家运营的第二个节点读一次（D3）。两个答案不同时，该项为“无法检查”。只有一个节点时无法交叉核对，等级 1 的各项也为“无法检查”。有自己节点的访问者把它列在第一位，再列一个公共节点。这与 Eravon 和 Galeed 的规则一致：只有所问的节点答案一致时才采用（`eravon.link/1` §10）。

第一次读取之前，页面先显示将联系哪些节点、它们能得知什么。访问者按下**检查**之前，什么都不发送（D4）。带有机场信息的链接只填好表单，不会开始读取。

**每个节点的运营者能得知：**

- 访问者的 IP 地址和时间；
- 浏览器发送的请求头：`User-Agent`、`Accept-Language`，以及 `Origin`，后者表明请求来自 sulam-check 页面；
- 查询中的卖家密钥和分账合约地址。因此节点能把这个 IP 与对这个机场的兴趣联系起来。在有些国家，对代理服务感兴趣本身就是敏感的；
- 以及它保留下来的这些内容。每家服务商有自己的日志政策，Sulam 无法控制。

**它们无法从页面得知：** 访问者的任何钱包，因为页面从不要求钱包；以及链上已对所有人公开的内容之外的任何买家信息。

**网站主机**（GitHub Pages，D9）得知访问者的 IP 和他打开了这个页面。它不知道查的是哪个机场，因为那部分在 `#` 之后。

想避免这些代价，访问者可以用自己的节点、Tor 或 VPN，或在自己的电脑上运行页面或命令行。

页面设置 `Referrer-Policy: no-referrer` 和内容安全策略（用 `<meta>`，因为 GitHub Pages 不能设置响应头）。脚本和样式只来自页面自身。连接只发往 `https:` 节点和 `localhost`。它不在 cookie、本地存储或 IndexedDB 中保存任何东西。

## 托管与本地运行

- `apps/check` 是一个独立的 Astro 应用，英文在 `/check/`，中文在 `/check/zh/`（D9）。Pages 工作流构建 Wiki 和检查页，发布为同一个站点，检查页放在 `check/` 下。Wiki 的[规范符合页](wiki.zh.md)链接到它。
- 与 Wiki 不同，检查页需要 JavaScript：读取在浏览器里进行。没有 JavaScript 时，它显示一段说明，并告诉读者如何运行命令行。
- 外观与 Wiki 一致：只用系统字体，浅色或深色跟随读者的设置，文字对比度不低于 4.5:1。
- **本地运行：** `nix develop -c pnpm --filter @sulam/check build`，然后 `nix develop -c pnpm --filter @sulam/check preview`。页面在 `127.0.0.1` 上提供，不经过任何网站主机。
- **命令行：** `nix develop -c node apps/check/src/cli.ts --chain <链> --seller <地址> [--rpc <url>]… [--from-block <n>] [--json] [--lang en|zh]`。也可以用 `--link <eravon://…>` 代替 `--seller`，以 Eravon 付款链接指明机场。Node 24 直接运行 TypeScript。输出与页面相同的结果，文本或 JSON；达到时退出码为 0，未达到为 1，无法检查为 2，参数错误为 64。
- 构建可复现：同一提交的两次构建得到相同的字节。

## 依赖

- `astro`，与 Wiki 固定的版本相同（7.4.14），用于页面。
- `@noble/hashes`，固定确切版本，只用于 keccak-256：浏览器和 Node 都没有 keccak-256。SHA-256 用 WebCrypto（D8）。
- 一个自己的小型 ABI 解码器，只处理它读取的那几种结构。测试向量用 `nix develop` 中 Foundry 的 `cast` 生成。
- 测试用 Node 自带的测试运行器，不另加测试框架。

这与[核心库](core.zh.md)原来的说法不同：那里说检查页使用 `packages/core` 的共享类型，但那个库是 Rust。MVP 的检查页改用自己的小型 TypeScript 读取器。

## 直接读取 Eravon 的合约

AGENTS.md 要求通过 Eravon 的命令行调用它，而不是重新实现它的检查或合约调用。sulam-check 是这条规则的一个有文档的例外（D1），这个例外只记录在这里：

- 浏览器无法运行 `eravon` 命令行，而且 `eravon` 没有读取其他卖家历史的命令。
- 所以页面直接读取 Eravon 的合约：事件、视图和 calldata。
- 它只读：从不发送交易，从不要求密钥。
- 它不重复 Eravon 对签名、判官和报价的检查；这些检查由 Eravon 应用在买家付款前完成。
- 这个例外只适用于 `apps/check`。Sulam 的其他部分仍然调用 `eravon …`。

## 不在 MVP 内

- 等级 2 和 3：读取行会审核和硬件报告。
- 来自 Galeed 的判官名称和记录（登记合约 `0x5dA2…04d8` 上的 `Published` 和 `Anchored` 日志，Galeed v0.1.4 `GaleedRegistry.sol`）。页面只显示判官和行会的地址。以后的版本可以显示判官自己取的名字，并标为判官自称。
- 在继承簿上转移过的卖家密钥（`0x3db7…668c`，在以太坊主网、OP Mainnet 和 Base 上地址相同）。以后要跟踪转移过的密钥，就读这个继承簿（`eravon.link/1` §1，“the book's replay”）。
- 按分期出售的年付套餐（`series`、`prev`）：每一期作为单独的订单显示。
- 从未开启的订单。
- 把条款文字与 Sulam 模板比对。
- 核对透明度报告的哈希（G10）。
- 机场的列表或目录。
- 跨访问保存的缓存，以及日志索引服务（Eravon 列出了 `logs.galeed.xyz`，见 `constants.rs`）。
- 编译为 WebAssembly 的 Eravon 检查。
- 通过 `--adopt` 接入的旧订阅，它们从不计入（[两种接入方式](adopt.zh.md)）。

## 决定

由用户于 2026-12-18 决定。

| # | 问题 | 决定 |
|---|---|---|
| D1 | 静态页面能否直接读取 Eravon 的合约？ | 可以，作为 `apps/check` 的只读例外（[直接读取 Eravon 的合约](#直接读取-eravon-的合约)） |
| D2 | 如何指定一个机场？ | 链和卖家密钥，也可从 Eravon 链接中取得 |
| D3 | 用哪些节点，结论是否交叉核对？ | 用 Eravon 为每条链列出的三个节点；等级 1 的各项再从第二个节点读一次 |
| D4 | 页面一打开就开始读取吗？ | 不。页面先列出节点和它们能得知的内容，按下**检查**之后才读取 |
| D5 | 什么算“3 天期限”？ | `confirmWindow` 恰好为 259200 秒 |
| D6 | 什么算“100% 退款档位”？ | 最后一档的 `buyerBps` 为 10000 |
| D7 | 跨访问保存扫描结果吗？ | 不。MVP 中只保存在内存里 |
| D8 | 用哪些库？ | `@noble/hashes`（用于 keccak-256）和一个自己的小型 ABI 解码器 |
| D9 | 页面放在哪里？ | 独立的应用 `apps/check`，发布在[项目网站](site.zh.md)的 `/check/` 下 |
| D10 | 订单是否链接到区块浏览器？ | 不。订单地址只供复制。分账合约和接收方可以链接到区块浏览器 |
| D11 | 第一个版本被记录之前，对照什么？ | 在 Sepolia 上对照本仓库构建出的值，标为“Sepolia 测试：对照 sulam-check 内置的值，不是从发布记录读取的”；在其他链上显示“无法检查” |
| D12 | 是否在发布记录中记录检查页自己的构建哈希？ | 是，在开始记录发布版本之后，MVP 之后进行 |
