# 无人值守安装

[English](unattended.md) | 中文

[DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。尚未实现。

`sulam install --unattended` 在没有终端的情况下运行安装，供脚本或通过 SSH 登录的代理使用。它不提任何问题，所有回答都来自 `sulam.toml`（`--config`）。

## root 掌控店铺

服务器上拥有 root 的人就掌控卖家密钥：root 能读取保险库密码（`/etc/sulam/control/eravon.pass`）和下文的恢复词文件。因此，拿到 root 的代理能以卖家身份签名，并转走保险库里的资金，无论安装程序怎么做。无人值守模式只让恢复词不出现在代理的输出里，并不能防止代理拿到密钥。

安装程序在第 0 步之前打印这段说明，第 11 步再打印一次。安装完成后，所有者运行[交还](#交还)。

## 回答来自文件

- 在第 0 步之前，安装程序按该角色要运行的每一步检查 `sulam.toml`，一次列出所有缺少的回答，然后停止。不做任何改动。
- 需要的回答：`acme.accept_terms = true`、`[[split.contributors]]`、`[[judges]]`、`[control] rpc_urls`，以及 `install.confirm_transactions = false`。只有服务器上已有旧版卖家主目录时，才需要 `eravon.upgrade`。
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

第 5 步只检查一次余额。若不足，就打印卖家地址、需要转入的金额，以及 `sulam install --resume --unattended`，然后以退出码 3 退出。第 6 步的提取密钥没有 ETH 时也同样停止。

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
2. **轮换卖家密钥。** 显示 `eravon seller-vault-rotate` 列出的内容：新旧地址、交易，以及会转移的订单、要约或保证金。得到同意后，发送轮换（`seller-vault-rotate --send true`），并像第 4 步那样，只在终端上显示一次新的 12 个恢复词，要求输回其中三个。此后旧恢复词和 `/root/sulam-recovery-words.txt` 都已作废；它删除该文件。
3. **新的保险库密码。** 生成新密码，用 `eravon seller-vault-passcode` 更换，然后替换 `/etc/sulam/control/eravon.pass`。
4. **启用新密钥。** 把旧地址上剩余的资金转到新密钥（`seller-wallet-former-move`），把分账合约设为新密钥的收款地址（`seller-payout-set`），并把新的卖家地址写入控制服务器的配置。
5. **开业。** 打开发送并重启控制服务器。

每一步都记入安装状态，中断的运行会从停下的地方继续。终端安装之后也可以运行交还，供想换新密钥的所有者使用。

轮换是一场竞速：在完成之前，持有旧密钥的人都能把它轮换到自己的密钥（`../galeed` v0.1.4 `GaleedSuccessionBook.sol`，`declare` 和 `accede`），而且无法撤回。所以所有者应在安装结束后立即运行交还。如果代理先轮换，商店就丢了；安装程序无法阻止，只能说明。

来源：`../eravon` v0.1.5 CLI-SCHEMA.md:1187（`vault-rotate`，其回答以 `phrase` 给出新恢复词）、:1172（`vault-passcode`）、:1188（`payout-set`）、:1250（`wallet-former-move`）。

### 实现前要在 Sepolia 上确认

- 轮换对已发布的要约及其收款地址有什么影响：套餐是否要用新密钥重新发布，那样它们的链接会改变。
- 保证金库授权额度（`seller-fund-setup`）和付款方式设置是否沿用到新密钥。
- 轮换要花多少 gas，以及它如何处理进行中的订单或仲裁案件。

## 无人值守模式之外

- `sulam plan add` 和 `retire` 仍会在每笔交易前询问，除非设置了 `confirm_transactions = false`（[管理套餐](plans.zh.md)）。
- 无人值守模式不支持 `--adopt`。
