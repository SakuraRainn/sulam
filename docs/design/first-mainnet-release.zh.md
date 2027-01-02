# 第一个主网版本

[English](first-mainnet-release.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。这里写的是 0.1.0 只做一次的步骤，配合平常的[发布流程](release.zh.md#发布流程)。

0.1.0 已于 2027-01-02（UTC）发布，其记录在 `apps/check/src/core/recorded.ts` 中。Base 上的首次小规模试运行还没有做。标有**所有者**的步骤需要 SakuraRainn：要用密钥、要用真钱发交易，或要对外发布。每笔交易都要单独同意。

## 发布提交之前

1. **发布身份（所有者）。** 在 Zikaron 桌面应用中新建一个只用于 Sulam 发布的身份，在以太坊主网上，角色为记录者（[谁签署](release.zh.md#谁签署)）。把恢复词写在纸上。不要复用 Sepolia 测试根。只把公开的根地址交给仓库。
2. **Gas（所有者）。** 在以太坊主网上给这个身份转少量 ETH，约够三笔交易：开设主链、绑定 GitHub 账号，以及上链记录。以桌面应用显示的数字为准。
3. **GitHub 关联（所有者）。** 在桌面应用中，在以太坊主网开设主链，并绑定 GitHub 账号 `SakuraRainn`。把标记 `zikaron:0x<root>` 放到该 GitHub 主页上。仓库 README 中的标记随发布提交加入。然后读回核对：

   ```sh
   zikaron face-table --root 0x<root> --endpoint 1=<主网 RPC>
   ```

4. **写入根地址。** 用小写，放在发布提交中：
   - `server/installer/src/download/record.rs` 中的 `RELEASE_ROOT` 和 `RELEASE_KEYS`，以及期望它们为空的测试；
   - `apps/check/src/core/recorded.ts` 中的 `RELEASE_KEYS`；
   - `README.md` 和 `README.zh.md` 中的标记。
5. **版本与网络。** `Cargo.toml` 中的工作区版本改为 `0.1.0`。安装程序的默认网络改为 `base`（`server/installer/src/main.rs`），帮助文本和手册一并修改。

## 分账工厂

它在每条链上的地址都相同：`0x779d8e7A67897cF81494f46B3BCaf34683274088`。对 Base、OP Mainnet 和以太坊主网分别执行：

1. 读取它是否已在链上。这一步不发送任何交易：

   ```sh
   nix develop -c contracts/split/deploy-factory.sh <该链的 RPC>
   ```

2. **部署（所有者）。** 用一个只存放 gas 的钱包，运行脚本打印出的 `cast send` 命令。该钱包对工厂没有任何控制权。约需 122 万 gas。
3. 再次运行脚本。它必须显示工厂已部署，且运行时代码与仓库中的一致。
4. 在该链的区块浏览器上验证源代码。

2026-12-31 读取的结果：三条链上都有 CREATE2 部署器，都还没有工厂。0.1.0 的发布说明称，三条链上现在都已有工厂。

没有工厂的链仍可使用：运营者手动部署分账合约。工厂先部署或后部署都可以，但在第 3 步通过之前，网站不得说该链已就绪。

## 发布

`v0.1.0` 按[发布流程](release.zh.md#发布流程)进行。与 Sepolia 演练不同的是：

- 记录由新的根在以太坊主网上写入。`release/verify-record.sh` 用 `--network mainnet` 运行，结果必须是 `COMPLETE`。锚定要等 64 个区块（约 13 分钟）之后才算数。
- 版本说明采用 Eravon 和 Galeed 的形式：有什么新内容、如何更新，以及哪些没有测试。
- 记录包还要放到 `apps/wiki/public/zikaron/sulam-releases.zkit`：在 Sepolia 以外，安装程序从网站读取它。

## 发布之后

1. **sulam-check。** 打印该版本的条目，加入 `apps/check/src/core/recorded.ts` 的 `RECORDED`：

   ```sh
   nix develop -c cargo run -p sulam-release -- check-record \
     --manifest sulam-release-0.1.0.toml --defaults defaults-0.1.0.toml \
     --entry 0x<清单文件的条目编号> --by 0x<root> --block <锚定交易所在区块>
   ```

   分账页面使用同一个条目：没有它，就不会在主网链上创建分账合约。

   把 `apps/check/src/core/chains.ts` 中的 `START_CHAIN` 改为 `base`。
2. **网站。** 更新 `apps/wiki/src/lib/release.ts`、主网安装页、写着“计划在 0.1.0 提供”的文字，以及主页上的状态。“暂未开放试用”的提示保留到所有者决定撤下为止。
3. **在 Base 上首次小规模试运行（所有者）。** 必须在发布之后：在 Sepolia 以外，安装程序只接受已发布并已记录的文件。用新机场、几 USDC 的套餐，`order_limit` 只设几笔。一笔订单走退款，一笔走“保留并解锁”，一笔走每日自动提取。然后运行 sulam-check：在 Base 上必须达到等级 1。
4. 如果试运行发现涉及资金或隐私的缺陷，撤回该版本（[撤回或替换一个版本](release.zh.md#撤回或替换一个版本)）。

## 由所有者决定

- 每笔交易何时发送、用哪个钱包。
- 2027-01-02 决定：0.1.0 在没有外部审计的情况下发布。与 Eravon 和 Galeed 一样，网站和版本说明不提及审计。
- 发布之前，是否用该版本自己的文件在 Sepolia 上再跑一次争议和每日自动提取。
- 供运营者使用的文本和等级 2 审核清单：没有律师或行会审阅过。
- 何时撤下“暂未开放试用”的提示。
