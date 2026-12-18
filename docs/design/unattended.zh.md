# 无人值守安装

[English](unattended.md) | 中文

[DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。尚未实现。

`sulam install --unattended` 在没有终端的情况下运行安装，供脚本或通过 SSH 登录的代理使用。它不提任何问题，所有回答都来自 `sulam.toml`（`--config`）。

## root 掌控店铺

服务器上拥有 root 的人就掌控卖家密钥：root 能读取保险库密码（`/etc/sulam/control/eravon.pass`）和下文的恢复词文件。因此，拿到 root 的代理能以卖家身份签名，并转走保险库里的资金，无论安装程序怎么做。无人值守模式只让恢复词不出现在代理的输出里，并不能防止代理拿到密钥。

安装程序在第 0 步之前打印这段说明，第 11 步再打印一次。安装完成后，所有者应收回 root：修改 root 密码，并删除代理的 SSH 密钥。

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

Eravon 0.1.5 能自己生成恢复词（`seller-vault-init --mnemonic-out`，`../eravon/crates/eravon-cli/src/home.rs` `words_asked`）。Sulam 不用它：Eravon 以 `sulam` 用户运行，那个文件会属于 `sulam` 而不是 root。两种模式共用一个生成器也更简单。

## 充值时干净地停止

第 5 步只检查一次余额。若不足，就打印卖家地址、需要转入的金额，以及 `sulam install --resume --unattended`，然后以退出码 3 退出。第 6 步的提取密钥没有 ETH 时也同样停止。

| 退出码 | 含义 |
|---|---|
| 0 | 完成 |
| 1 | 失败，消息说明原因 |
| 2 | 命令行有误 |
| 3 | 等待所有者：转入资金后运行 `--resume` |

## 无人值守模式之外

- `sulam plan add` 和 `retire` 仍会在每笔交易前询问，除非设置了 `confirm_transactions = false`（[管理套餐](plans.zh.md)）。
- 无人值守模式不支持 `--adopt`。
