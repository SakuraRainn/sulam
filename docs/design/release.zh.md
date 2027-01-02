# 发布（`release/`）

[English](release.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

- 网页应用、控制服务器、sulam-node 的可复现构建（收银台弹窗推出后也包括它）。
- 将各构建哈希、分账合约字节码哈希、默认配置以及可修改设置清单签入 Zikaron（[Zikaron：每个版本的记录](../../PROPOSAL.zh.md#zikaron每个版本的记录)）。

## Sepolia 预览版

Sepolia 预览版是一组用于 Sepolia 测试网的测试程序。它不是正式版本：没有被固定，也没有记录在 Zikaron 里（[Zikaron：每个版本的记录](../../PROPOSAL.zh.md#zikaron每个版本的记录)）。

- **触发：** 只有用户在决定之后推送名为 `sepolia-preview-<日期>` 的标签（例如 `sepolia-preview-2026-12-16`）才会开始。工作流（`.github/workflows/sepolia-preview.yml`）也可以手动启动，但只针对已经存在的这类标签。它从不创建标签。
- **步骤：** 在 `nix develop` 中检查格式、运行 Clippy 和测试；构建静态的 x86_64 程序（`cargo build --release --locked --target x86_64-unknown-linux-musl`）；然后创建名为 "Sepolia preview <日期> — not for mainnet" 的 GitHub 预发布版本。只有最后这一步可以写入仓库。
- **内容：** `sulam`、`sulam-control`、`sulam-node`、`SHA256SUMS` 和 `BUILD-INFO.txt`（提交、标签、Rust 与 Cargo 版本、`flake.lock` 中的 nixpkgs 版本、构建命令）。说明文字来自 `release/sepolia-preview-notes.md`。
- **使用：** 安装程序只在 `--network sepolia --binaries <目录>` 时接受这些程序，在主网上拒绝它们。
- 工作流不持有任何钱包密钥，也不连接任何服务器。

## 不含机器路径的构建

- 发布构建不含构建机器的路径。`.cargo/config.toml` 让 rustc 经由 `.cargo/remap-paths.sh` 运行，它把工作区映射为 `/sulam`，把 `CARGO_HOME` 映射为 `/cargo`（`--remap-path-prefix`）。panic 信息里的路径因此是 `/cargo/registry/src/…`，每台机器上都一样。普通的 `cargo build` 命令不需要环境变量，在 `nix develop` 中和用 rustup 时都一样。
- 为什么用包装脚本：配置里的 `rustflags` 是固定列表，不能引用 `$HOME`。Cargo 的 `trim-paths` 能做到，但在 Rust 1.97 中尚不稳定。
- aws-lc-sys 的 C 代码已把文件名写成 `/aws-lc/…`，Rust 标准库写成 `/rustc/<commit>/…`。
- musl 目标用 rust-lld 链接（在 `.cargo/config.toml` 中设定），它随 Rust 工具链提供，不添加 build ID。
- 从新的克隆或空的 `target/` 构建发布版本：包装脚本改变时，Cargo 不会重新构建。环境中的 `RUSTC_WRAPPER`（例如 sccache）会取代包装脚本，路径会重新出现。
- 在 `nix develop` 中，位于不同目录、`CARGO_HOME` 不同的两个克隆得到相同的字节。rustup 构建同样不含机器路径，但字节不同：它的 C 编译器不同。

## 在 Zikaron 中记录一个版本

一个 Sulam 版本是从一个打了标签的提交构建出的一组文件，由作者记录在以太坊主网上的 Zikaron 中。每一项规范符合性检查里所说的「原版程序」，指的就是这份记录（[公开透明与规范符合性（G1）](../proposal/mechanisms.zh.md#公开透明与规范符合性g1)）。安装程序在 Sepolia 以外安装任何东西之前都会对照它，sulam-check 也读取其中的数值。

### Zikaron 提供什么，不提供什么

- 每个身份有一本签名的、只增不改的账本。一条记录是一个 `history` 条目：一个 32 字节的摘要、生成它的方式，以及可选的备注（`zikaron-v2.md` 6.2）。`zikaron history --file <f>` 记录文件字节的 SHA-256，与 Sulam 固定版本所用的 SHA-256 相同。
- 锚定把条目 id 放上链。登记合约只发出 `Anchored(sender, hash)`：链上只表明这把密钥在某个时间锚定了一些哈希，看不出它们是什么。读者需要一份账本副本。
- 账本副本以记录包（`.zkit`）的形式传递。`zikaron audit` 对照链上数据判断一份副本，列出副本缺少的每个已锚定哈希（`MISSING`；标记为 `GAPS`，而不是 `COMPLETE`），所以藏起后来某个条目（例如撤回）的副本会被发现（`zikaron-v2.md` 8.5、8.6）。
- 记录不能修改。可以用 `retraction` 条目撤回，用 `annotation` 条目说明（6.7、6.8）。两者都留在账本里。
- 一本账本同一时间只有一个作者。Zikaron 0.2.4 没有需要多个身份共同签署的记录。

### 每个版本记录什么

每个文件一个 `history` 条目，全部在一笔交易中锚定：

| 文件（版本附件） | 是什么 |
|---|---|
| `sulam-<ver>-linux-<arch>`（x86_64、aarch64） | 安装程序。它带着 `release-pins.toml`、systemd 单元和防火墙脚本。 |
| `sulam-control-<ver>-linux-<arch>` | 控制服务器，含它提供的页面。 |
| `sulam-node-<ver>-linux-<arch>` | sulam-node。 |
| `sulam-split-<ver>.runtime.bin` | sulam-split 的运行时代码，按字节存放。 |
| `sulam-split-<ver>.initcode.bin` | sulam-split 的创建代码，按字节存放：安装程序和 sulam-check 用它证明分账合约的创建交易（[证明一个分账合约](split.zh.md#证明一个分账合约)）。 |
| `sulam-split-factory-<ver>.runtime.bin` | 分账工厂的运行时代码，按字节存放。 |
| `sulam-split-factory-<ver>.initcode.bin` | 分账工厂的创建代码，按字节存放。通过确定性 CREATE2 部署合约用盐值 0 部署它，就得到工厂在每条链上的地址（[分账工厂](split-factory.zh.md)）。 |
| `release-pins-<ver>.toml` | 编译进安装程序的固定版本：Eravon、Xray、Hysteria、zikaron 以及 Sulam 自己的程序。 |
| `defaults-<ver>.toml` | 规范符合性据以判断的默认配置。 |
| `changeable-<ver>.toml` | 运营者可以改动、且不算偏离的设置。 |
| `sulam-release-<ver>.toml` | 清单，列出以上全部文件。 |

只有当 aarch64 文件的两次独立构建逐字节一致时，版本才包含它们。否则该版本的固定版本把 aarch64 标为 `unavailable`。

**清单**按固定顺序保存以下内容，不带时间戳：

- `version`、`tag`、`commit`；
- 构建信息：Rust 和 Cargo 版本、`flake.lock` 中的 nixpkgs 版本、构建命令、solc 以及 sulam-split 的 `foundry.toml` 设置；
- 表中其他每个文件：文件名、架构（如有）、大小和 SHA-256；
- sulam-split 的代码哈希（运行时代码的 keccak-256，即 `eth_getCode` 给出的内容）以及其创建代码的 keccak-256。Zikaron 只记录 SHA-256；链上读者要比对的哈希是写在这里的这些；
- 分账工厂的地址（由 `0x4e59b44847b379578588920cA78FbF26c0B4956C` 以盐值 0 经 CREATE2 得到）以及其运行时代码和创建代码的 keccak-256；
- 该版本支持的每条链（以太坊主网、OP Mainnet、Base，以及用于测试的 Sepolia）：G4 允许的代币、维护者的捐赠地址，以及该版本接受的 Eravon 各代合约：逻辑合约地址、其创建代码哈希和代理合约代码哈希（Eravon `CODEHASH.md`）；
- Eravon、Xray 和 Hysteria 的固定版本，抄自 `release-pins.toml`。

sulam-check 只读清单和 `defaults-<ver>.toml`，从不需要程序文件本身。

**默认配置。** `release/defaults.toml` 列出各项保证和等级 1 所读取的数值：

- 捐赠：至少 300 bps，付给清单中的维护者地址；
- Eravon 条款：1 小时交付期限、3 天确认窗口（259200 秒）、退款档位 0/25/50/75/100%，最后一档为 100%；
- 窗口期内流量上限 10%，且只列出试用节点；
- 「付款即开案」关闭，每笔订单开启前都经过筛查；
- Xray 和 Hysteria 的访问日志关闭；
- 网络默认设置：屏蔽出站 25 端口、丢弃端口转发流量、连接数和 SYN 限速；
- 每个套餐的默认订单上限（50）；
- 卖家密钥只能通过卖家密钥助手所列的 Eravon 命令使用。

每个用到其中某个数值的 crate 都有一个测试读取这个文件（`include_str!`），代码与文件不一致时测试失败，所以记录不会与程序脱节。

**可改动的设置。** `release/changeable.toml` 列出每个 `sulam.toml` 键及其允许范围。它为本版本回答了[待决问题](../../PROPOSAL.zh.md#待决问题)第 6 条：

- 可改动：域名和名称；`[server] ip` 和 `[node] ip`；站点选项；链（`chains.md` 中的一条）和代币（USDC 或 USDT，每店一种）；套餐（流量、天数、价格、订单上限）；判官和行会；共同所有人及其份额，捐赠至少 3%；提取门槛；RPC 节点；`ip_check`；每个套餐的交付期限（1 到 168 小时）；运营者自己的步骤（`acme`、`install`、`eravon`、`funding`、`vault`、手动部署的分账合约）。
- 固定：低于 3% 或付给其他接收者的捐赠；3 天窗口和 100% 退款档位；10% 上限；开启前筛查；访问日志；网络默认设置，包括 sulam.toml 中的 `[limits]`：改动其中的限制即算偏离。

每个版本固定自己的清单。以后的版本可以改动它们（规则在每个版本内固定，Sulam 保留在新版本中修改它们的权利）；一个机场按它运行的版本来判断。

### 谁签署

- **一个只用于 Sulam 版本的 Zikaron 身份**，由作者以「Recorder」角色保管在自己的电脑上。它的根地址就是「Sulam 版本」根；安装程序、sulam-check 和文档都固定这个根。它不是作者的任何其他身份：安装程序的检查需要公开整本账本，所以版本账本里不放别的东西。
- **任何人如何确认 Sulam 出自 SakuraRainn。** 两条公开的链接，各自都能核对，不必信任作者：
  1. 版本根写入一个身份面条目，绑定 GitHub 账户 `SakuraRainn`（`zikaron face-account --platform github --handle SakuraRainn`；手册「An identity's faces」）。它在根的主链上上链。
  2. 拥有 `github.com/SakuraRainn/sulam` 的 GitHub 账户 `SakuraRainn`，在其个人主页和仓库 README 中写上根的标记（`zikaron:0x<root>`）。Zikaron 的身份面检查会读取两边。

  也就是说：仓库的所有者指明这个根，这个根指明仓库的所有者，而每个版本都由这个根签署。
- 不绑定任何与作者现实身份相关的账户（AGENTS.md，「Do not」第 12 条）。
- 密钥从不离开 Zikaron 桌面程序的保险库：不进 CI、不上服务器、不进仓库。命令行通过正在运行的桌面程序工作（`--home <数据文件夹>`），所以命令行也不持有密钥（`CLI-SCHEMA.md` 第 11 节）。
- 这把密钥只存少量用于 gas 的 ETH。它不能转走任何收入，也不替任何人保管钱。
- 若密钥泄露：作者在 Zikaron 中更换密钥（「Key handover」，手册第 1 节）。根不变，但安装程序只读取它为该根固定的密钥所做的锚定（目前只有根密钥），所以更换密钥还需要发布一个固定新密钥的安装程序。在运营者更新之前，他们的安装程序看不到新密钥锚定的记录，撤回也包括在内。撤回泄露的密钥不该做出的记录。若根密钥本身丢失，Zikaron 的「Move to a new root」会把身份面带到一个新根；之后发布的新版安装程序固定新根。
- **见证（可选）。** 任何重新构建某个版本的人，都可以在自己的账本里记录同样的文件哈希。sulam-check 和版本说明可以列出他们。安装程序不需要他们。MVP 阶段由一个身份单独签署。

### 用哪条链

以太坊主网，链 id 1，登记合约 `0x36Ea8A857a5FE813429d4D9947000C644A88809A`，起始区块 26087229（Zikaron `README.en.md`，「Networks」）。它也是这个根的身份面主链。Sepolia 登记合约（`0xC29410B882c4C3b77e33659d2f06ac563e7B08a3`，起始区块 11715660）只用于演练。

### 发布流程

只有作者能启动一次发布。每一步都可以重新运行；发现自己的工作已完成的步骤会说明，然后继续。

1. **第一次构建。** 在作者的电脑上，从发布提交的全新克隆、在 `nix develop` 中：`release/build.sh` 构建 sulam-control 和 sulam-node（musl，两种架构）并打印它们的 SHA-256。发布提交把 `Cargo.toml` 中的工作区版本号设为 `<ver>`；版本号不同时 `build.sh` 拒绝构建。
2. **固定版本提交。** 作者把这些哈希和发布地址（每个都以 `/v<ver>/<文件名>` 结尾）写入 `release-pins.toml` 并合并，然后在该提交上推送标签 `v<ver>`。
3. **CI 构建。** `.github/workflows/release.yml` 只在 `v*` 标签上运行。在 `nix develop` 中：格式检查、Clippy、测试；两种架构的全部程序；用 forge 构建 sulam-split；清单、`SHA256SUMS`、`BUILD-INFO.txt`。sulam-control 或 sulam-node 与固定版本不一致时失败。它生成一个 GitHub **草稿**版本，不持有密钥，不发送交易，什么也不发布。
4. **重新构建并比对。** `release/rebuild.sh v<ver>` 在另一个全新克隆中再构建一遍全部内容，与草稿的每个文件逐字节比对。有任何不同，发布就停止。
5. **记录。** 作者在 Zikaron 桌面程序中记录第 4 步的文件。`release/record.sh` 先列出账本已经记录了哪些，因为同一个文件记录两次会产生两个条目。「Put all on chain」：桌面程序的确认卡显示 gas；这就是作者对这笔交易的同意（AGENTS.md，「Do」第 7 条）。
6. **导出并自检。** 作者把整本账本导出为一个记录包（`sulam-releases.zkit`），小文件附原件，程序文件不附。`release/verify-record.sh` 运行与安装程序相同的 `zikaron` 检查，结果必须是 `COMPLETE`。
7. **发布。** 记录包放到草稿版本和[网站](site.zh.md)的 `/zikaron/sulam-releases.zkit`；然后作者发布该版本。版本说明给出根地址，以及用 `zikaron` 核对下载文件的命令。同一次发布中，把 `apps/wiki/src/lib/release.ts` 更新为新版本号和 `SHA256SUMS` 中安装程序的 SHA-256，使安装指南安装新版本。

版本只有在记录之后才公开。

### 安装程序如何检查一个版本

固定版本已经检查每个下载文件。记录额外保证：这些文件正是版本根在链上记录的那些；已撤回的版本会被拒绝；藏起后来条目的账本副本会被发现。

- **工具。** `zikaron` 命令行像 Eravon 一样固定在 `release-pins.toml` 中（静态 musl 压缩包，使用前对照其固定哈希检查），运行时 `ZIKARON_DATA` 指向一个为此新建、用后删除的空文件夹。它是每种角色都要多下载的一个程序；理由是 AGENTS.md 的规则：调用兄弟项目的命令行，而不是重写它的检查。
- **编译进去的常量：** 版本根、链 id 1、登记合约和读取的第一个区块；另有一个测试根和 Sepolia 登记合约，只在 `--network sepolia` 时使用。
- **账本副本：** 来自[网站](site.zh.md)路径，或 `--record <file>`。它没有固定哈希：由签名和链上数据证明。在 Sepolia 上只读取 `--record <file>`，即测试根的账本包：网站上的副本是主网根的账本。
- **链：** 两个以太坊主网 RPC 节点，用 Zikaron 内置的，或 `[release] rpc_urls`。它们会知道这台服务器的 IP 和它查询的根。不会有任何东西发给作者。读取从版本根的第一笔交易（区块 26688841）开始，而不是从登记合约的起始区块开始，因为免费节点会拒绝过长的范围。起点绝不能更晚：否则即使漏掉更早的条目，审计仍会显示 `COMPLETE`。如果节点没有回应，第 1 步会停下，并说明如何设置其他节点。

每次运行一次，在替换任何程序之前：`zikaron scan`（从两个节点得到链上读数，读到两者最新区块中较低者之前 64 个区块为止），然后用它 `zikaron audit` 这份副本，结果必须是 `COMPLETE`；只有它列为 `anchored` 的条目才算数。再由 `zikaron kit-verify` 给出每条记录的内容和 `deleted`，并取出小文件。安装程序从副本中取出与自己版本对应的清单。不到 64 个区块（约 13 分钟）之前发出的锚定还读不到：回答会写明读到的最后一个区块。确切的参数在 Sepolia 演练中确认。

- **一致：** 清单已锚定且未撤回，编译进去的 `release-pins.toml` 的哈希与清单相同，每个下载文件的哈希都在其中。Eravon、Xray、Hysteria 和 zikaron 通过固定版本文件一并覆盖。
- **不一致：** 哈希不同、固定版本文件不同，或版本已撤回（显示其备注）。下载文件被删除，什么也不替换。
- **无记录：** Sepolia 上使用 `--binaries` 或没有 `--record`，或读不到记录。在 Sepolia 上这只是一条提示。在 Sepolia 以外，它会让第 1 步停下，除非运营者给出 `--no-record-check`；这时本次运行说明一次只检查了固定版本，把这一点记入安装状态，第 11 步再说一遍。

安装程序自己的 SHA-256 不在清单中时，它会发出警告。这只是警告：被改过的安装程序可以跳过这项检查。对安装程序真正的检查由运营者在运行它之前，用 `zikaron kit-verify` 完成，版本说明里有示例。

之后再运行时，会重新读取记录。若已安装的版本被撤回，本次运行会说明、不替换任何东西并停止；正在运行的服务不受影响。若有更新的版本已记录，本次运行用一行说明。

测试：调用 `zikaron` 的部分是一个 trait，单元测试中用假实现；录下的 `zikaron scan --fixture` 读数让真实命令行可以离线测试；整个流程先在 Sepolia 上演练。

### sulam-check 如何使用记录

- sulam-check 是静态页面，不能运行 `zikaron`。作者运行上述检查，然后用 `sulam-release check-record` 把该版本的值加入 `apps/check/src/core/recorded.ts`，连同条目 id、密钥和锚定所在的区块（[它需要发布记录提供什么](check.zh.md#它需要发布记录提供什么)）。
- 页面随后自己读取锚定：向两个以太坊主网节点各发一次 `eth_getLogs`，检查 Base 上的机场时也一样。这说明根锚定了该条目。至于该条目记录的就是这份清单、且没有被撤回，则以作者的核对为准。
- 等级 1 接受代码哈希和创建代码出现在任一这类清单中的分账合约；维护者地址、代币和 Eravon 代码哈希取自所检查的那条链在清单中的值。

### 撤回或替换一个版本

- **被替换：** 不撤回任何东西。旧版本仍然有效；旧清单上可以加一条备注，指明新版本。
- **撤回**（安全漏洞、构建错误）：作者记录对旧清单及其文件的撤回，以及一条说明原因和替代版本的备注，在一笔交易中锚定，并发布新的记录包。此后安装程序拒绝该版本；sulam-check 显示它已撤回。对仍在运行它的机场意味着什么，由判官裁定。

### 每个版本的费用

全部条目（约 13 个）在主网上一笔锚定交易。粗略估计，未实测：约 50,000 gas，按 1 到 10 gwei 的基础费约为 0.00005 到 0.0005 ETH。桌面程序在发送前显示确切数字。绑定 GitHub 身份面多一笔交易，只需一次。撤回和更换密钥在需要时各一笔。

### 留在 Sepolia 上的部分

- Sepolia 预览版仍不固定、不记录；`--binaries` 仍只用于 Sepolia。
- 整个流程先在 Sepolia 上演练：一个测试模式的 Zikaron 身份、一个候选版本标签、同样的流程，以及只在 `--network sepolia` 时接受该测试根的安装程序。
- 主网记录由作者决定，要花真实的 ETH。0.1.0 是第一个有主网记录的版本，从它开始默认网络为 `base`。

### 保证

- G1：记录只列出文件和代码哈希，没有买家地址。
- G2：捐赠比例和接收者写在 `defaults.toml` 和清单中；付得更少的分账合约就是偏离。
- G6：检查不发送任何买家数据；它对外只联系账本副本和两个 RPC 节点。
- 不托管、不收费、无遥测：版本密钥不能转走任何收入；不会有任何东西发给作者。

### Sulam 需要 Zikaron 提供什么

向 Zikaron 提出的请求，不是修改：

1. 对只含部分条目的记录包使用 `kit-verify --root <root>`，这样不必公开整本账本。
2. `kit-verify --endpoint`，自己读取链上数据，不再单独运行 `scan`。
3. `history` 的 `--supersedes`，像 `grant` 那样。
4. 需要 N 个身份中 M 个签署的记录。
5. 能在浏览器中运行的核验程序，供 sulam-check 使用。
6. 确认对下载的记录包运行 `scan` 和 `audit` 不需要桌面程序、保险库或本机文件夹。
7. 能沿着根的密钥历史读取的 `scan`，这样读者只需固定根。
