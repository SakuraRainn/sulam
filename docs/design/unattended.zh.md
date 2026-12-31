# 无人值守安装

[English](unattended.md) | 中文

[DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

`sulam install --unattended` 在没有终端的情况下运行安装，供脚本或通过 SSH 登录的代理使用。它不提任何问题，所有回答都来自 `sulam.toml`（`--config`）。

## root 掌控店铺

服务器上拥有 root 的人就掌控卖家密钥：root 能读取保险库密码（`/etc/sulam/control/eravon.pass`）和下文的恢复词文件。因此，拿到 root 的代理能以卖家身份签名，并转走保险库里的资金，无论安装程序怎么做。无人值守模式只让恢复词不出现在代理的输出里，并不能防止代理拿到密钥。

安装程序在第 0 步之前打印这段说明，第 11 步再打印一次。安装完成后，所有者运行[交还](#交还)。

## 回答来自文件

- 在第 0 步之前，安装程序按该角色要运行的每一步检查 `sulam.toml`，一次列出所有缺少的回答，然后停止。不做任何改动。
- 需要的回答：`acme.accept_terms = true`、`[[split.contributors]]`、`[[judges]]`、`[control] rpc_urls`，以及 `install.confirm_transactions = false`。只有服务器上已有旧版卖家主目录时，才需要 `eravon.upgrade`。
- 第 8 步完成后仍需要 `[[judges]]`：每次运行都会应用文件里的列表（[修改过的判官列表](installer.zh.md#修改过的判官列表)）。列表为空会被拒绝，因为店铺至少要保留一位判官或一个行会。
- `accept_terms` 和 `confirm_transactions = false` 是所有者本人的同意。安装程序按文件中所写记录它们，与现在相同，从不自己设置。
- 有终端时也可以用 `--unattended`，它仍然不提问。

## 恢复词写入只有 root 能读的文件

第 4 步照现在的方式生成 12 个恢复词（`crate::secret`）。在无人值守模式下不显示它们，而是把它们连同卖家地址写入 `/root/sulam-recovery-words.txt`（root:root 0600，新建；文件已存在则本步停止），然后照旧运行 `seller-vault-init`。

- 只打印路径，从不打印恢复词。
- 不要求输回恢复词，因为还没有人看过。
- 只要该文件还在，第 11 步和之后每次运行都会提示，请所有者把恢复词抄到纸上并删除文件。所有者应在自己的 SSH 会话中读取，不要经由代理，否则恢复词还是会进入代理的输出。
- 再次运行时会发现保险库已存在，不再生成新的恢复词，与现在相同。
- 交还会换掉这些恢复词；只有从未运行交还时，这个文件才有用。

Eravon 0.1.5 能自己生成恢复词（`seller-vault-init --mnemonic-out`，`../eravon/crates/eravon-cli/src/home.rs` `words_asked`）。Sulam 不用它：Eravon 以 `sulam` 用户运行，那个文件会属于 `sulam` 而不是 root。两种模式共用一个生成器也更简单。

## 充值时干净地停止

第 5 步只检查一次余额。若不足，就打印卖家地址、需要转入的金额，以及 `sulam install --resume --unattended`，然后以退出码 3 退出。第 6 步的提取密钥没有 ETH 时也同样停止。分账合约尚未创建时，第 6 步也同样停止。

| 退出码 | 含义 |
|---|---|
| 0 | 完成 |
| 1 | 失败，消息说明原因 |
| 2 | 命令行有误 |
| 3 | 等待所有者：转入资金后运行 `--resume` |

## 交还

无人值守安装结束时商店是关闭的：第 10 步不打开发送，商店显示尚未开业。只有所有者运行交还之后才开业，因为在此之前代理一直拥有 root，也就拥有卖家密钥。

`sudo sulam hand-back` 由所有者在自己的 SSH 会话中、在终端上运行（它拒绝 `--unattended`，也拒绝没有终端的会话）：

1. **收回 root。** 列出 root 和安装用户的 `authorized_keys` 中的 SSH 密钥，询问删除哪些。然后请所有者用 `passwd` 设置新的 root 密码。它从不读取或打印密码。
2. **生成新的卖家密钥。** `eravon seller-vault-rotate --continue false` 生成新密钥，不发送任何交易。新的 12 个恢复词只在终端上显示一次，并像第 4 步那样要求输回其中三个。
3. **把代币转到新密钥。** 卖家密钥上还有任何代币时，Eravon 拒绝轮换（`E_V_ROTATE_HELD`），而卖家密钥正持有用作保证金的代币。得到同意后，它把全部代币余额转到新密钥（`seller-wallet-send --token … --to <新地址> --to-again <新地址>`）。ETH 留下，用来支付轮换。
4. **轮换。** 显示 `seller-vault-rotate` 列出的内容，得到同意后发送（`--send true`）。轮换在换钥簿上把卖家的记录交给新密钥，并为新密钥登记每笔进行中的订单和每个已发布的要约。要约不重新签名，因此保留原有条款、收款地址和链接。若保证金库是单独的地址，会通知它接受新密钥（`acceptFunding`）。不撤销任何要约：不给 `--revoke`。
5. **转移 ETH。** `seller-wallet-former-move` 把旧地址上剩余的资金转到新密钥。
6. **重新设置收款地址。** 轮换生成的密钥默认付给自己，所以用 `seller-payout-set` 把分账合约设为新密钥的收款地址，适用于此后签署的要约。
7. **新的保险库密码。** 生成新密码，用 `eravon seller-vault-passcode` 更换，并替换 `/etc/sulam/control/eravon.pass`。此后旧恢复词和 `/root/sulam-recovery-words.txt` 都已作废；它删除该文件。
8. **开业。** 把新的卖家地址写入控制服务器的配置，打开发送并重启控制服务器。

每一步都记入安装状态，中断的运行会从停下的地方继续。终端安装之后也可以运行交还，供想换新密钥的所有者使用。

### 套餐在交还时发布

无人值守安装不发布任何套餐。第 9 步记下发布要等到交还，并说明：“套餐在交还时用新密钥发布。”第 10 步写入的控制服务器配置里没有在售套餐，商店显示尚未开业。交还完成之前，`sulam plan add` 和 `retire` 都会拒绝。如果 `sulam.toml` 没有列出任何套餐，第 9 步还会用一行说明，不询问：Sulam 没有默认套餐，交还会停在这一步，直到加上 `[[plans]]`。

交还在开业前的最后一步，用新密钥发布 `sulam.toml` 里的套餐：在轮换、转移代币和 ETH、设置收款地址、更换密码以及设置保证金库授权额度之后。第一次发布之前，它读回收款地址；如果不是分账合约，就停下，什么也不发布（[收款地址](split.zh.md#收款地址)）。价格相对该链的 gas 偏低时，先像第 9 步那样发出警告并询问（[每笔订单的 gas](chains.zh.md#每笔订单的-gas)），每个套餐也像第 9 步那样设定订单上限。每次发布都像交还的其他交易一样在终端上询问，并立即记入状态，所以再次运行不会重复发布。然后写入带有在售套餐的控制服务器配置，商店开业。

因此，能收款的要约从不由代理拿到过的密钥签署。终端安装不变：第 9 步发布套餐。

轮换是一场竞速：在完成之前，持有旧密钥的人都能把它轮换到自己的密钥（`../galeed` v0.1.4 `GaleedSuccessionBook.sol`，`declare` 和 `accede`），而且无法撤回。所以所有者应在安装结束后立即运行交还。如果代理先轮换，商店就丢了；安装程序无法阻止，只能说明。

来源：`../eravon` v0.1.5 CLI-SCHEMA.md:1187（`vault-rotate`，其回答以 `phrase` 给出新恢复词）、:1172（`vault-passcode`）、:1188（`payout-set`）、:1250（`wallet-former-move`）；`crates/eravon-cli/src/vaultverbs/rotate.rs`（`held_gate`、`hand_on` REGISTER、`fund_new`，以及测试 `an_identity_made_by_rotating_without_keeping_takes_the_seller_key_as_payout`）；`seller-wallet-send` :1249。

### 实现前要在 Sepolia 上确认

从 Eravon 0.1.5 的源代码读到、尚未在链上见到的：
- 已发布的要约为新密钥登记，而不是重新签名，所以套餐链接不变。
- 单独的保证金库会接受新密钥。卖家密钥本身就是保证金库时（安装程序的设置），改由第 3 步转移代币。

仍未确定的：
- 一次轮换要花多少。源代码按每笔进行中的订单、每个要约和每笔应付款最多 2 笔交易计算，单独的保证金库再加 2 笔。
- 轮换后进行中的仲裁案件如何继续。列出时会统计案件；没有找到因案件而阻止轮换的规则。
- 要约为新密钥登记后，商店的“购买”按钮用第 9 步记录的要约是否仍然可用。
- `--continue false` 的回答里是否给出新恢复词，还是只有之后的 `--send true` 才给（那里列有 `phrase`）。第 2 步取决于此。

这项确认应在全新的 Sepolia 安装上进行，不要在测试商店上做：轮换无法撤回。

## 实现与上文的不同

上面的步骤写于实现之前。在 Eravon 0.1.5 需要的地方，安装程序有所不同（`server/installer/src/handback.rs`）：

1. 交还时用 `seller-vault-rotate --continue true --leave-coins true --send true` 轮换。`--continue false` 加 `--send true` 会另建一个身份，什么都不交接；不加 `--send true` 则不生成新密钥。
2. 新恢复词只在生成新密钥的那一次轮换回答里出现；否则交还用 `seller-vault-phrase --address <新地址>` 读取。
3. 新密钥要轮换之后才知道，所以代币在轮换之后用 `seller-wallet-former-move` 转移（先代币，后 ETH）。上文第 3 步和第 5 步合为一步。
4. 更换密码用文件形式 `--new-passcode-file` 和 `--again-file`。
5. 无人值守安装从 `SUDO_USER` 记下安装用户；交还时列出该用户和 root 的 SSH 密钥。
6. 交还执行 Eravon 各步期间控制服务器停止，最后重新启动。
7. 控制服务器配置增加 `not_open` 键。配置里没有卖家地址：控制服务器用 Eravon 当前的密钥签名。
8. 无人值守预检还要求 `split.donations`。`eravon.upgrade` 留给第 1 步。
9. 提取密钥的 ETH 余额用 `eth_getBalance` 读取。
10. 换好新密码之后、发布套餐之前，交还会允许 Eravon 从新密钥支取保证金：与安装第 7 步一样，用 `seller-fund-setup --address <新密钥>` 设置 `[vault] allowance` 的额度。授权额度属于授予它的密钥，轮换不会给新密钥设置额度。此步在终端上询问并记录；额度已在时不发送任何交易。0.0.3 的交还没有这一步，无论当时中断还是已完成，再次运行 `sudo sulam hand-back` 时都会补上。
11. 轮换密钥会撤下各套餐的报价。商店开放前，收回步骤用新密钥重新签名每个套餐，id 不变。如果没有判官就绪，商店照常开放，但该套餐不出售。只有在没有已付款订单需要时，才收回旧密钥的额度。轮换前签名、轮换后在报价期限内付款的买家会得到全额退款。

## 无人值守模式之外

- `sulam plan add` 和 `retire` 仍会在每笔交易前询问，除非设置了 `confirm_transactions = false`（[管理套餐](plans.zh.md)）。无人值守安装之后，交还完成之前它们会拒绝。
- 无人值守模式不支持 `--adopt`。
