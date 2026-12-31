# Sulam 如何使用 Eravon

[English](eravon.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

Sulam 通过 Eravon 托管收款。每个运营者用自己的 Eravon 卖家密钥销售。[控制服务器](control.zh.md)以子进程方式调用 `eravon` 命令行来操作卖家席位，并解析其 JSON 回答；它从不重新实现 Eravon 的检查或合约调用（[AGENTS.md](../../AGENTS.md)，“Do”）。[sulam-node](node.zh.md) 从不与 Eravon 通信。收款地址是 [sulam-split](split.zh.md)。

## 组成

```
买家 ──（用 Eravon 支付：eravon://launch?e=…&back=…）──► Eravon 应用 ──► Eravon 订单（链上）
  ▲                                                                         │
  │（带回执返回）                                                            │ 监视
  │                                                                         ▼
  └──────────────────────────────► 控制服务器 ──（eravon 命令行）──► 卖家席位
                                         │
                                         ├──（双向 TLS）──► sulam-node × N（Xray、Hysteria）
                                         └──（订阅链接）──► 买家的代理应用

订单放款 ──► 收款地址 = sulam-split ──► 贡献者 + 3% 上游捐赠
```

## 一笔订单

| 步骤 | Eravon 命令（卖家席位） |
|---|---|
| 发布套餐（如 “100 GB / 30 天 / 5 USDC 或 USDT”；交付期限 1 小时，确认期限 3 天，退款等级） | `seller-product-new`、`seller-product-publish --send true` |
| “付款即开案”关闭，每笔订单先经筛查 | `seller-payways-set` |
| 买家在 Eravon 应用中付款，带回执返回（Eravon 手册 §5.13） | `seller-receipt-paste` |
| 筛查通过；订单到账后开启 | `seller-watch --id … --send true` |
| 交付订阅链接；只有清单哈希上链 | `seller-claim --manifest-dir …` |
| 买家在 3 天内申请退款 | `seller-refund` |
| 买家按下“保留并解锁”；服务器代为提交签好的确认 | `seller-confirm-bysig` |
| 期限结束且无退款：放款给分账合约。或错过交付期限：退款给买家。同一调用也处理判官沉默（期满失效）的情形；此时 Sulam 把订单交给运营者。不带 `--send` 时只检查是否到期；结果由 Sulam 从订单状态读出 | `seller-advance --case … --seat …`（seat = `seller-order-show` 中的 `status.seats - 1`） |
| 每笔订单的状态 | `seller-order-list`、`seller-order-show` |

3 天内订阅上限为套餐流量的 10%。链上显示订单已放款，或买家的确认已上链后，上限解除（[套餐、交付与退款（G5）](../proposal/mechanisms.zh.md#套餐交付与退款g5)）。

## 运行命令行

- 非交互，服务器上没有桌面，由卖家密钥助手以 `sulam-eravon` 用户替控制服务器运行（[卖家密钥助手](control.zh.md#卖家密钥助手)）。只允许控制服务器需要的命令。
- 每个命令都带 `--data <目录> --now <unix 时间>`。口令来自 `--passcode-file`，只有属主可读，经 systemd `LoadCredential=` 交给助手的服务单元。
- 运营者打开发送之后才发送（`--send true`）。重试是安全的，因为重复发送会先核对上一次（Eravon `CLI-SCHEMA.md` §12）。
- 服务器程序是静态编译的（musl），支持 x86_64 和 aarch64。安装程序按固定值核对每个下载文件的 SHA-256（[安装流程](installer.zh.md#安装流程)）。`eravon` 取自 Eravon 自己的服务器压缩包（[Sulam 需要 Eravon 提供的](#sulam-需要-eravon-提供的)，第 1 项）。

## 每个数据目录只有一个写入者

- Eravon 只在一次运行内锁住数据目录（`E_STORE_LOCKED`，退出码 4；Eravon v0.1.5 `CLI-SCHEMA.md:125`），不锁一串运行。Sulam 另加一把锁，使安装程序的一串运行不会和控制服务器的运行交错。
- 这把锁是对 `/var/lib/sulam/eravon/eravon.sulam-lock` 的独占 `flock`。这个文件在数据目录旁边，在助手的 0700 文件夹里：只有 `sulam-eravon` 和 root 能打开它。文件权限 0600，内容为空；安装程序创建它时把它交给 `sulam-eravon`。锁随打开的文件存在，持有者结束时（即使被强行终止）就会释放。
- 谁在这个数据目录上启动 `eravon`，谁就要先拿锁。卖家密钥助手每次运行都拿。安装程序每次运行都拿，并且在每一串不能拆开的运行期间一直持有：第 7 步得到同意后的授权额度发送和设置；第 8 步读取候选表并添加候选；套餐的草稿（读取判官、保存商品）；得到同意后发布套餐并读取其要约（第 9 步、`sulam plan add`、交还）；已发布套餐的新订单上限（先读后设）；以及 `sulam plan retire` 的撤销。交还还会先停止控制服务器。
- 向运营者提问时从不持有这把锁：一串运行在得到回答之后才拿锁。第 5 步等待资金时也不持有。
- 助手最多等 30 秒。超时则什么都不运行，这一步在下一轮再试，与 Eravon 自己的退出码 4 一样。控制服务器等待助手回答的时间相应多 30 秒。
- 安装程序最多等 330 秒（一次运行的超时再加 30 秒），并说明它在等控制服务器当前的 Eravon 步骤。超时则在这串运行开始之前停下，其中什么都没有运行；再次运行该命令即可继续。

## 判官检查

Sulam 不自己检查判官，而是问 Eravon：`seller-candidate-show --candidate <地址>` 在链上读取一个候选，回答买家能否选它（`selectable`）、判官的账本（`ledger.ok`、`ledger.inLineage`），以及按代币列出的报价（`quotes[].token`、`usable`）（Eravon v0.1.5 `crates/eravon-cli/src/deskops/candsview.rs`）。
- 候选通过的条件：可选；若是判官，其账本读得出，且其地址在密钥的传承中；并在本店代币下有一份可用的报价。回答里行会没有账本，所以行会只查另外两项。
- 不检查：报价的各个期限和期满时的默认处理。Eravon 只以中文文字显示它们，Sulam 不解析；每个结果都写明这一点。
- 安装程序第 8 步在加入候选之后运行这项检查。有候选未通过，或 Eravon 此刻读不到它，这一步就停下并说明哪一项未通过。这一步不询问任何事，无人值守时也一样，可以安全地重新运行。
- 控制服务器在启动时和每天一次，对候选表（`seller-candidate-list`）的每一行运行这项检查。`sulam-control queue` 显示 `judges`：每个候选的名称、`pass`、`fail` 或 `unread`、未通过的项目，以及未检查的项目。未通过的候选只是警告：运营者在签下一批要约之前换掉它。套餐照常在售。
- **判官的新约法。** 套餐签署之后判官提供了新的约法条目，套餐的要约就仍指向旧条目（`amanahHash`），Eravon 在 `resignItems` 里列出这些商品。判官重新发布文件但约法条目不变（例如只改名称），对套餐没有影响（Eravon v0.1.5 `crates/eravon-goods/src/resign.rs`，`due_with`；`crates/eravon-cands/src/judge.rs`，`resign_due`）。Eravon 命令行没有按商品重新签署的命令（`seller-product-resign` 需要条款块文件；只有桌面应用会自己重新签署）。所以 `queue` 显示 `needs_resign`，列出套餐和处理办法：下架该套餐，再用新的 id 重新加入（先 `sulam plan retire <id>`，再 `sulam plan add …`）。`sulam plan list` 在该套餐那一行也会显示。

## 日志服务

Eravon 只按事件读取订单列表，并向日志服务查询。默认是 Galeed 的 `logs.galeed.xyz`。如果没有日志服务应答，订单列表可能读不到（`E_CHAIN_LOG_INDEX`，在 Base 上是 `E_CHAIN_OVER_ASKS`）：看不到新订单，交付、解锁和退款也可能停下，直到有一个应答。未按时交付的订单会全额退给买家。有一个可用就够，所以补救办法是再加一个。

- `[eravon] log_index_urls = ["https://…"]` 在 Galeed 的之外加上你自己的。设 `log_index = false` 时只用你自己的。改完后运行 `sudo sulam install --resume`。
- 只接受 https，或本机上的 http。每个主机和端口一条。Sulam 只移除它自己加的。
- 日志服务的运行者能看到服务器的 IP 地址，以及它查询的卖家和订单。套餐发布后运行一次的 `buyer-open` 仍会向 Galeed 的服务查询那个公开商品。
- URL 里可能有访问令牌。Sulam 只显示协议和主机。完整 URL 存在 `sulam.toml`、状态文件（只有 root 能读）和 Eravon 自己的设置里，设置时也会出现在 Eravon 的命令行上。请让 `sulam.toml` 只有所有者能读。
- `sulam-control queue` 显示 `log_services`：订单列表是否读得到；读取失败时显示哪个主机、从何时起，并给出警告。`sulam plan list` 会打印这条警告。一个服务失败而另一个应答时，Eravon 不会说明，Sulam 也无从得知。

## Sulam 需要 Eravon 提供的

已于 2026-12-13 向 Eravon 维护者提出。

1. 供 Linux 服务器使用的独立 `eravon` 命令行。**0.1.5 已提供：** `eravon-0.1.5-linux-x86_64-musl.tar.gz` 和 `…-aarch64-musl.tar.gz`，静态构建，SHA-256 见该发布的 `SHA256SUMS.txt`。
2. 找到已付款但买家没有返回的订单。没有回执，卖家就不知道订单的预算地址，而 `seller-watch --scan` 只能找到它已经知道的订单。钱不会丢（订单期满退回买家），但该买家得不到服务。解决办法只能来自买家一侧（例如留下卖家能找到的通知）；这由 Eravon 设计决定。
3. 为订单付款的地址，使筛查核对真正的付款人（[制裁筛查](../proposal/operator-duties.zh.md#制裁筛查)）。2026-12-15 已答复：没有命令报告这些地址，Eravon 只把资金当作余额读取。Sulam 自行读取转入预算地址的代币 `Transfer` 日志（[制裁名单](control.zh.md#制裁名单)）。退款总是退到 `buyerPayout`。
4. 在 `seller-order-list` 的每一行加上 `termsHash`，以便把订单对应到套餐。尚待答复。
5. 一个用某个席位的密钥、从 initcode 文件部署合约的命令，与其他发送一样防止重复发送。当时提出它，是为了让安装程序用卖家密钥部署 sulam-split；目前没有命令能做到（`seller-wallet-send` 只发送代币）。2026-12-14 提出。尚待答复。分账工厂使 Sulam 不再需要它（[分账工厂](split-factory.zh.md)）；这项请求只作为便利保留。
6. 一个报告已发布商品 `openWindow` 和 `expiry` 的卖家命令，例如放在 `seller-product-show` 里。在此之前，安装程序在一个单独的空数据目录上用 `buyer-open --link` 读取它们，这样不论有哪些密钥，卖家数据里都不会存下任何东西（[安装流程](installer.zh.md#安装流程)）。2026-12-15 提出。尚待答复。
7. 在 `seller-order-show` 中报告订单合约仍欠买家的金额。在此之前，控制服务器自行用 JSON-RPC 读取 `owed`，地址是它从 `seatOf` 读回的退款地址（[退款](control.zh.md#退款)）。Eravon 0.1.5 没有报告它的卖家命令（`seller-sweep` 需要 `--who`）。尚未提出。
8. 付款页上每个商品的最大数量，让卖家可以设为 1。在 0.1.5.1 中，除分期商品外，买家可在任何商品上把数量调到 10；订单上限不阻止付款：超出上限的已付订单保持未开启（[一次付款多个订单](checkout.zh.md#一次付款多个订单)）。2026-12-23 已提出（kaptonia/eravon#8）。**已提供：** `--max-count`；Sulam 设为 1。

## 升级到 0.1.5

安装程序现在固定 Eravon 0.1.7（[升级到 0.1.7](#升级到-017)）。Sulam 要处理的 0.1.5 命令行变化：
- `seller-watch --send true` 对尝试过开案或退回、但没有发出的订单回答 `ok:false`，原因写在 `reason` 中。订单监视器只把它当作该订单这一步失败，在订单上记下，下一轮再试。
- 所有节点都拒绝的发送回答 `E_SEND_REFUSED`（以前是 `E_UNREACHABLE`）。连同各节点的原话显示给运营者。该订单待发的交易被丢弃，所以下一轮会重新发送。
- `seller-claim` 事先拒绝过晚或过早的交付（`E_DELIVER_LATE`、`E_DELIVER_PHASE`）；什么都不发送。控制服务器把它们显示为订单备注。
- `seller-order-list` 新增四种逾期状态（接受逾期、交付逾期、确认已关闭、裁定逾期）。控制服务器把每一种对应到它已有的订单状态：`acceptOverdue` 读作 `awaitAccept`，`deliveryOverdue` 读作 `awaitDelivery`，`confirmPassed` 读作 `awaitConfirm`，`judgeOverdue` 读作 `disputed`。交付逾期按链上时间失效，确认期已过按链上时间放款，不看本机时钟。
- 判官始终未接单的订单（`acceptOverdue`）立即结束：控制服务器吊销凭证，把订单标为 `delivery_lapsed`，备注 `judge_not_accepted`，并发送 `seller-refund`，无论哪种判官方式都把全额退还给买家。这里不发送 `seller-advance`：若选的是行会且还有席位，`advance` 会再抽一名判官，案件继续（Eravon v0.1.5 `base/eravon-standard/src/Eravon.sol`，`_due`、`advance`、`_refund`）。已失效的订单若读到 `awaitAccept` 或 `awaitRedraw`，也同样退款。只看 Eravon 的逾期状态，不看本机时钟。发送关闭或发送失败时，订单以 `judge_not_accepted[:<错误>]` 出现在运营者队列中，下一轮再次发送。
- `seller-product-publish --send` 拒绝没有发布出去的部分，并保留其草稿。第 9 步说明原因后停止；下次运行再试。
- **数据目录只升级一次。** 0.1.5 打开过的卖家主目录，0.1.4 无法再打开。服务器上已有卖家主目录、且第 1 步要换掉旧版 `eravon` 时，安装程序先说明这一点，并请运营者同意（或在 sulam.toml 里写 `[eravon] upgrade = true`）。之后它停下控制服务器，把数据目录复制到旁边（`eravon.<旧版本>-backup-<UTC 日期>`，只有 root 能读），再启动控制服务器。没有同意，这一步就停下；`--resume` 会再问一次。全新安装不问。

## 升级到 0.1.7

- **新合约。** 新订单在新合约上开案。之前开始的订单留在旧合约上，直到结束。
- **先看判官。** 判官在每个合约上分别报价。升级前，安装程序用新版程序在一个临时主目录里查询各套餐的判官，并说明哪些还没准备好。
- **数据目录只升级一次**，先征得同意并备份，与 0.1.5 相同。升级后不能退回。
- **套餐重新签名**，id 不变。签名前该套餐不出售。每个套餐需要一次同意，交易数不超过安装程序写明的数目。没有判官就绪的套餐会等待；`sudo sulam install --resume` 会再试。
- **授权额度。** 新合约需要自己的额度。旧合约的报价全部撤下、并再过一个开案期限后，安装程序才在终端上询问是否收回旧额度。
- **每次付款一个订单**，适用于每个套餐（`--max-count 1`）。
- Eravon 的自动重新上架保持关闭。
- **未覆盖的情况。** Eravon 为已付款订单保留的旧报价，仍可能被 0.1.6 或更旧的应用用保存的链接购买。商店从不给出那个链接。
