# 安装程序（`server/installer`）

[English](installer.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

- 在全新的 Linux 服务器（x86_64 或 aarch64，使用 systemd）上一条命令完成安装。
- `--role control`：安装控制服务器和网页应用。
- `--role node --join <令牌>`：安装 sulam-node 并加入控制服务器：执行第 0–2 步，再执行第 10 和第 11 步。`--join -` 从标准输入读取令牌。
- `--role all`：在同一台服务器上安装控制服务器和一个节点，用于测试或很小的服务。
- `--network base|op-mainnet|mainnet|sepolia`：机场出售所用的链（[链](chains.zh.md)）。在固定发布版本之前，默认为 `sepolia`。
- `--token usdc|usdt`：机场收款所用的代币（[每次安装一种代币](chains.zh.md#每次安装一种代币)）。默认为 `usdc`。
- `--adopt`：接管已有的代理服务及其客户（[两种接入方式](adopt.zh.md)，后期阶段）。
- `--binaries <dir>`：仅限 Sepolia。在 Sulam 尚未固定任何发布版本时，从运营者自己用源代码构建的文件夹中取 Sulam 自己的程序（sulam-control、sulam-node）。见第 1 步。
- `--unattended`：不提任何问题，所有回答都来自 `sulam.toml`。恢复词写入只有 root 能读的文件；在资金到账之前，第 5 步以退出码 3 停止。见[无人值守安装](unattended.zh.md)。
- `sulam ip-check`：检查本服务器的公网 IP 在黑名单和 IP 数据库中的情况，并给出从中国测试它的链接。见 [IP 检查](#ip-检查)。
- 将每个下载的构建的哈希与安装程序固定的版本比对，因此无需信任下载服务器；以后改为与链上 Zikaron 记录的版本比对。Sulam 目前还没有固定任何发布版本，所以第 1 步暂时会停下，除非在 Sepolia 上使用 `--binaries`。

## 安装流程

```
sulam install --role all --network sepolia      # 单台服务器，用于测试
sulam install --role all --network base         # 生产环境，默认链
sulam install --role control                    # 或只装控制服务器
```

每一步都会把进度记录在 `/var/lib/sulam/install-state.json`；失败后，`sulam install --resume` 从该步继续。所有问题也都可以在配置文件中回答（`--config sulam.toml`）。

0. **预检：** x86_64 或 aarch64 架构、使用 systemd、内核 5.10 或更新的 Linux，root 权限、公网 IP，以及 443/tcp、443/udp、80/tcp、8443/tcp 端口空闲。预检会显示发行版名称，若该发行版尚未测试过则给出警告。程序是静态编译的（musl）。唯一需要的发行版软件包是 nftables（`nft`）；缺少它时预检失败。`sulam preflight [--role …]` 单独运行同样的检查，不做任何改动。找不到公网地址只给出警告：预检不向外部服务查询，而服务器也可能位于 1:1 NAT 之后；能否从外部访问由第 3 步和第 10 步确认。被 Sulam 自己的 systemd 单元（一律命名为 `sulam-*.service`）占用的端口视为空闲，所以 `--resume` 时预检仍能通过。预检还会读取已加载的防火墙规则（`nft list ruleset`），若其会拒绝该角色所需的端口则给出警告；内存低于 512 MiB 或 `/var` 下可用空间低于 2 GiB 时也会警告。这些下限在实测之前只是暂定值。`[server] ip` 和 `[node] ip` 给店铺和节点各一个自己的地址：控制服务器的 8443/tcp 和它的 80 端口只在 `[server] ip` 上监听；443/tcp、443/udp 和节点的 80 端口只在 `[node] ip` 上监听。两者不能相同；`[server] ip` 不能与 `public_ip` 同时设置。预检检查这两个地址都在本服务器上。主网上 `--role all` 需要两者；只有一个 IP 时拒绝。Sepolia 仍可只用一个 IP。若 sulam.toml 同时写了它们的域名，预检会询问系统的解析器，域名没有指向自己的地址时给出警告。预检唯一的对外联系，就是查询运营者自己的域名。
1. **下载并核验：** 按发布版本固定的版本下载 Sulam、Eravon 命令行、Xray 和 Hysteria；每个文件的哈希都与其固定版本核对，版本本身则与 Zikaron 中的记录核对（[安装程序如何检查一个版本](release.zh.md#安装程序如何检查一个版本)）。每次运行时，在下载或替换任何东西之前，安装程序从下载文件夹运行固定版本的 `zikaron` 命令行一次。它读取版本账本（来自 wiki，或用 `--record <file>` 给出的副本），对照记录所在链的两个节点（Zikaron 内置的节点，或 `[release] rpc_urls`）检查它，并从中取出本版本的清单。版本已撤回、账本副本缺少链上可见的条目，或固定版本与该版本不符，都会让第 1 步停止；清单未列出其哈希的 Sulam 自己的程序会被拒绝。目前还没有固定任何版本根。在 Sepolia 上这只是一条提示。在其他任何网络上，第 1 步会停止（「no release record yet」），除非运营者给出 `--no-record-check`：此时只核对固定版本，安装状态会记下这一点，第 11 步会再说一次。之后再次运行会重新读取记录；只要记录仍读不到，就需要再次给出该选项。`eravon` 命令行取自 Eravon 的 musl 静态构建（`eravon-<版本>-linux-<架构>-musl.tar.gz`），支持 x86_64 和 aarch64；安装程序核对压缩包的 SHA-256 和程序自己的 SHA-256 后安装（[Sulam 如何使用 Eravon](eravon.zh.md)）。若服务器上的卖家主目录是旧版 Eravon 建的，它先征得同意再升级数据目录，并先备份（[升级到 0.1.5](eravon.zh.md#升级到-015)）。Sulam 目前还没有固定任何发布版本。在 Sepolia 上测试时，`--binaries <dir>`（也可与 `--resume` 一起用）从运营者用源代码构建的文件中取 sulam-control 和 sulam-node。每个文件都必须是本服务器架构的、可执行的普通 ELF 程序；安装程序显示其 SHA-256，并在安装状态中记为本地构建（版本 `local`）。这些构建不是固定的发布版本，也没有记录在 Zikaron 中，安装程序会明确说明。Eravon 命令行、Xray 和 Hysteria 仍然按固定版本下载并核验。在其他任何网络上，`--binaries` 会在任何操作之前被拒绝；用过它的安装也不能改到其他网络。再次运行并带 `--binaries` 时，哈希变了的构建会重新安装。第 1 步用不同的程序替换已有程序时（本地构建或新固定版本的下载），安装程序在第 2 步的文件就位后，重启运行它的服务（仅当它正在运行，`systemctl try-restart`）：sulam-control 对应 sulam-control.service；sulam-node、Xray 和 Hysteria 对应 sulam-node.service。Eravon 命令行无需重启：控制服务器每次调用都重新启动它。替换文件之前，该服务先记入安装状态，因此重启失败时本次运行停止，新程序保留，下次运行会再试一次重启。只计入本次运行写入的程序。之后再次运行时（包括对已完成安装的 `--resume`），第 1 步会重新核对每个固定版本的下载。固定版本变了的，先下载并校验，并询问 Eravon 升级，然后才替换任何程序；之后才把新下载和本地构建放到位。缺少某个下载或升级的同意时，运行停止，什么都不替换。已经在位的下载不会再次获取。再次运行而不带 `--binaries` 时，保留本地构建。
2. **系统：** 一个 `sulam` 系统用户（节点另有 `sulam-node` 组，只有 sulam-node 以它运行）、systemd 服务和 nftables 防火墙规则（若 ufw 或 firewalld 正在运行，预检会给出警告）：开放 443/tcp 与 443/udp（控制角色另开 80/tcp 和 8443/tcp）；所有角色都封锁对外 25 端口；丢弃端口转发的流量，因此容器发布的端口（`docker run -p`）无法使用，而服务器上的其他路由（容器自身的流量、WireGuard）照常工作；按来源的连接数限制（443/tcp 一份，店铺的 8443/tcp 另计一份）和 SYN 速率限制，只用内核计数，不写任何日志（[网络层默认限制（内置于 sulam-node）](../proposal/operator-duties.zh.md#网络层默认限制内置于-sulam-node)）；拒绝代理向本服务器任何地址发起的新连接，只放行 sulam-node 与 Hysteria 所需的少数回环端口和发往本地解析器的 DNS（[网络默认设置](node.zh.md)）。Sulam 添加自己的 nftables 表，绝不清空已有规则：有些服务商需要保留自己的规则（例如 Oracle 的 `InstanceServices` 链保护启动卷和元数据服务）。对控制角色，第 2 步还会创建两个属于 `sulam` 组的系统用户：卖家密钥助手所用的 `sulam-eravon`（[卖家密钥助手](control.zh.md#卖家密钥助手)），和每日提取所用的 `sulam-payout`（[分账](split.zh.md)）。它还把 `sulam-control` 链接到 `/usr/local/bin`（在 root 的 PATH 和 sudo 的 `secure_path` 中），运营者因此可以直接输入 `sudo sulam-control queue`。`sulam-node` 不链接：它是服务，其 `join` 由安装程序运行。已指向该程序的链接会保留；该路径上若有其他东西，此步骤停止，安装程序不改动它。再次运行时（包括对已完成安装的 `--resume`），安装程序会重新执行此步骤的输出：确认用户和组存在，补上缺少的链接，并重新写入新版本改动过内容的服务单元和防火墙脚本。新脚本先用 `nft -c` 检查；检查失败时保留旧脚本，本次运行停止。随后重新加载 systemd 和 Sulam 自己的防火墙表，并重启每个正在运行、且服务单元改动过或程序被第 1 步替换过的服务（`systemctl try-restart`），每个只重启一次，并逐一说明。若同一次运行中还会执行第 10 步，则由第 10 步重启控制服务器。没有改动时，不写入也不重启任何东西。对卖家密钥助手出现之前的安装，安装程序在写入服务单元之前，把 Eravon 数据目录从 `/var/lib/sulam/control/eravon` 移到 `/var/lib/sulam/eravon/eravon`，把 Eravon 的本机标记从 `/var/lib/sulam/control/.local` 移到 `/var/lib/sulam/eravon/.local`，把它们交给 `sulam-eravon`，并让控制服务器的配置指向新的数据目录和助手的套接字。移动期间控制服务器停止。之后启用助手；若控制服务器原本在运行，再把两者一起启动。一个标记文件（`/var/lib/sulam/eravon-move-pending`）让中途被打断的运行可以在下次完成移动。若两个位置都已有数据目录，本次运行停止，不移动任何东西。若重新加载或重启失败，旧的服务单元和脚本会被放回，下次运行会再试一次；第 1 步替换的程序则保留，下次运行再试重启。第 2 步将三份中英文手册安装到 `/usr/local/share/man`。再次运行时补齐缺失的手册页，更新 Sulam 自己的手册页，无需重启服务。其他文件保持原样。
3. **域名与 TLS：** 运营者自己的域名，或用于测试的免费 `<ip>.sslip.io` 名称。为控制面板申请 Let's Encrypt 证书。域名是必需的：Eravon 只会把买家送回带域名的 `https://` 地址。运营者须明确同意 Let's Encrypt 的订户协议：在提示时确认，或在 `sulam.toml` 中设 `acme.accept_terms = true`；否则此步停止，同意后用 `--resume` 继续。不发送联系邮箱。`sulam.toml` 中的 `[server] name`：显示在买家页面上的机场名称（默认：域名）。在第 10 步写入控制服务器的配置。只在申请证书时占用 80 端口。`--role all` 只有一个 IP 时，sulam-node 运行后占用 80 端口；之后的运行把验证文件写入 `/var/lib/sulam/acme-challenge`，由 sulam-node 提供。设了 `[server] ip` 时，只在店铺的地址上占用 80 端口，不使用共享目录。设了 `[node] site_target` 时，运营者的网站服务器须在 `/.well-known/acme-challenge/` 提供该目录。运营者对 Let's Encrypt 条款的同意随证书记录。
4. **卖家密钥：** 在服务器上创建 Eravon 卖家身份（`eravon seller-vault-init`）。它的 12 个恢复词只显示**一次**，由运营者抄下，不做保存。在 Sepolia 以外，保险库以非测试模式创建（`--test-mode off`）。新建的和之前建好的保险库，其主链都必须是安装所用的链，并且（Sepolia 以外）不处于 Eravon 测试模式（[链](chains.zh.md)）；否则这一步停下。保险库的主链记录在安装状态中。保险库密码（8 位字母或数字）保存在 `/etc/sulam/control/eravon.pass`，只有 root 能读取；systemd 通过 `LoadCredential=` 把它交给卖家密钥助手，因此它从不放在 `sulam` 用户能读取的文件里（[卖家密钥助手](control.zh.md#卖家密钥助手)）。使用 `--unattended` 时，恢复词改为写入 `/root/sulam-recovery-words.txt`（[无人值守安装](unattended.zh.md#恢复词写入只有-root-能读的文件)）。
5. **充值：** 显示卖家地址，等待其中有支付 gas 的 ETH 和支付仲裁费、保证金的机场代币（`seller-fund-check`；`[funding] min_token`，旧的 `min_usdc` 仍可读取）。在 Sepolia 上会给出水龙头链接。Sepolia 上选 USDT 时，暂不提供水龙头链接。
6. **分账：** 询问各共有人的地址和份额，显示捐赠份额，用卖家密钥部署 sulam-split（尚未完成，见下文），并将其设为 Eravon 收款地址（`seller-payout-set`）。分账合约没有所有者，因此由哪个密钥部署都无所谓。在 Eravon 能从保证金库部署之前（[Sulam 需要 Eravon 提供的](eravon.zh.md#sulam-需要-eravon-提供的)），运营者可以在任何网络上自己部署分账合约，并提供其地址和创建它的交易哈希（`split.address`、`split.tx`）。使用之前，安装程序核对其代码哈希，用这笔交易证明分账合约是由 sulam-split 的创建代码、以 sulam.toml 中的代币和份额创建的（[证明一个分账合约](split.zh.md#证明一个分账合约)），并读回代币和份额。安装程序不为此发送任何交易。安装程序通过 JSON-RPC（`eth_getCode`、`eth_call`、`eth_getTransactionByHash`、`eth_getTransactionReceipt`）读取链上数据来做这项核对，使用 Eravon 为本次安装所在链列出的节点（`seller-chain-list`）或 `split.rpc_url`：`eravon` 没有读取合约代码或交易的命令，而能做到的 Eravon 配套程序不在服务器上。它还创建提取密钥（[sulam-split](split.zh.md)），并显示其地址；该地址需要少量 ETH 支付 gas。之后每次运行，在任何后续步骤之前，安装程序都核对 Eravon 的收款地址是否仍是分账合约，不是就停下（[收款地址](split.zh.md#收款地址)）。
7. **保证金库与开案：** 设置保证金库授权额度（`seller-fund-setup`），关闭“付款即开案”，让每笔订单先经筛查，并把开案期限设为 2 天（`seller-payways-set`）。这个期限只适用于此步之后发布的套餐。每笔订单沿用买家所签要约的开案期限，因此更早发布的套餐保留自己的期限。控制服务器按每个套餐自己的期限保留其结账（第 9 步；[存储与访问](control.zh.md#存储与访问)）。
8. **判官：** 把 `sulam.toml` 里列出的判官和行会加为候选（`seller-candidate-add`），没有列出时询问一位判官的地址；没有默认判官。候选表保存在本地，所以这一步不发送任何交易。之后通过 Eravon 检查每一个候选（[判官检查](eravon.zh.md#判官检查)）；有候选未通过，这一步就停下并说明哪一项未通过。
9. **套餐：** `sulam.toml` 里的每个套餐（`[[plans]]`，各有自己的 `id`；旧的单个 `[plan]` 仍算作一个套餐）发布为 Eravon 商品，交付期限 1 小时，确认期限 3 天，退款档位为 0%、25%、50%、75% 和 100%（`seller-product-new`、`seller-product-publish --send true`）。商品的代币字段填该安装所选代币的地址，Eravon 无需再按符号查找。发布后，它读取已发布要约的开案期限（`buyer-open`：在为这次读取新建的空数据目录上运行，用完即删，从不用卖家数据目录；经 `seller-chain-list` 列出的节点），记入该套餐。第 10 步把它写进控制服务器的配置。旧版安装程序发布的套餐在下次运行时补读，为此重新执行第 9–11 步。读取失败时，文件中的套餐会让此步骤停下；套餐仍记为已发布，下次运行只读取期限。读取同时得到要约的到期时间。若到期时间不晚于这次读取所给的时间，要约已过期：期限照样记录（到期前已付款的订单仍按它计算），此步骤用一行说明该套餐不能再付款下新单，然后继续。Sulam 没有默认套餐，也没有默认价格：每个套餐都由运营者自己设定。`sulam.toml` 若没有列出任何套餐（既无 `[[plans]]` 也无 `[plan]`），此步骤在发送任何交易之前停下。错误信息给出一个待填写的 `[[plans]]` 块，并提到 `sulam plan add`：安装过程中，它发布第一个套餐，第 10 步留给 `sulam install --resume`。旧版安装程序从没有套餐的文件发布过的套餐（即它旧的默认套餐），会在那里按发布时的设置列出。`plans = []` 表示商店没有在售套餐。价格相对该链的 gas 偏低时，在询问是否发布之前先发出警告并单独询问是否保留这个价格；从不拒绝（[每笔订单的 gas](chains.zh.md#每笔订单的-gas)）。每个套餐都有订单上限（`order_limit`，默认 50，0 表示不设上限），设为 Eravon 的“限制该商品的订单数”（草稿字段 `limitOrders`、`maxOrders`）：Eravon 为该套餐开案这么多笔订单后，就把它下架（v0.1.5 `docs/manual.en.md`，Products）。它限制一个套餐能放进 Eravon 合约的买家资金。第 10 步把它写进控制服务器的配置。上限不属于条款。已发布套餐的 `order_limit` 改变时，用 `seller-product-left` 立即设定，已接的订单计算在内；上限不高于已接订单数时，此步骤停下。已发布的套餐不能开启或关闭上限，被 Eravon 下架的套餐也不会恢复：两者都需要新的 `id`。再次运行时，只发布尚未发布的套餐，每个都单独询问是否继续。已发布的套餐不能更改：若文件里的设置与已发布的不同，此步骤停下，要求换一个新的 `id`。从文件中移除的套餐，控制服务器仍会记住它，标为停售（见[套餐](control.zh.md#套餐)）。年付套餐（一组 12 期分期）目前还不由安装程序设置。1 GB 为 1024³ 字节，即代理软件显示流量时所用的单位，因此 100 GB 的套餐在软件里显示为 100 GB；10% 试用上限也按此计算。若只想添加或下架一个套餐而不运行每一步，使用 `sulam plan`（[管理套餐](plans.zh.md)）。
10. **启动并检查：** 启动各项服务；再次运行时，先重启控制服务器，使其载入刚写入的配置（控制服务器先让正在进行的 Eravon 命令完成，最长到其超时；服务单元给它 330 秒停止）；检查 VLESS 和 Hysteria 能否连通、订阅 URL 能否使用、订单监视器能否读取链上数据。这些检查通过后才开启发送：此后控制服务器用卖家密钥签署开案、交付、退款和放款。在此之前，以及运营者关闭发送的任何时候，服务器只读取链上数据。只有第 10 步第一次走到这里时才开启发送，并记录下来。之后再次运行第 10 步时，它先询问控制服务器（`sulam-control send`），并保持发送原来的状态：开着的仍开着，关着的仍关着，并用一行说明：“sending: left off, as the operator set it; `sulam-control send on` turns it on”。读不出回答时，此步骤停止。有这项记录之前的安装，会再开启一次发送。在此之前，它询问控制服务器读取付款所用的链上 RPC 端点，安装每日更新制裁名单的定时器并立即获取一次；若这次获取失败，此步骤会说明，已付款订单在名单就位前都等待运营者处理。分账合约和提取密钥都已存在时，它还开启每日提取定时器。`--role all` 和 `--role node` 时，它检查 `[node]` 并显示提示，取得对 ACME 条款的同意：沿用第 3 步的，或在此询问（`--role node` 没有第 3 步）并记录。`site = "library"` 时，它把文库镜像构建到 `/var/lib/sulam/library/site`；再次运行时只恢复改动过的部分，构建失败则此步骤停止。它以 `--host <节点域名>`、网站选项以及（设了 `[node] ip` 时）`--listen <ip>` 加入节点。`--role node` 时用 `--join` 给出的令牌，令牌从不保存。已加入的节点用 `sulam-node configure` 更新，有变化则重启。它启动节点，最多等 3 分钟取得 Let's Encrypt 证书：没有证书，代理不启动。然后检查 443/tcp 和 443/udp 在监听，网站在 `127.0.0.1:62792` 应答，80 端口重定向到 `https://<节点域名>/`；设了 `site_target` 时跳过后两项。节点有自己的地址时，在 `http://<节点 IP>/` 检查 80 端口。
11. **完成：** 打印商店页面，买家从这里开始（其“购买”按钮创建一个结账，付款链接会在付款后把买家带回来）；打印该套餐的 Eravon 链接，并注明经它付款的买家不会回到商店；说明如何运行 sulam-check（wiki 站点下的 `check/` 页面，或用该套餐的 Eravon 链接运行其命令行：[托管与本地运行](check.zh.md#托管与本地运行)）；打印卖家地址，以及配置保存的位置。运营者自己的钱包只用作分账收款人（管理后台完成后，也用于登录）；安装程序从不要求它签署任何东西。

`--role node --join <令牌>` 执行第 0–2、10、11 步：第 10 步用令牌加入，第 11 步说明节点文件的位置。已加入的节点再次运行时不需要令牌。`--role all` 把控制服务器和一个节点装在同一台服务器上，用于测试或很小的服务。

### 修改过的 sulam.toml

之后的每次运行（包括对已完成安装的 `--resume`）都会重新读取 `sulam.toml`。第 10 步完成时，安装状态为第 10 步写入的每一组设置记录一个 SHA-256。只记录摘要，从不记录值本身：RPC 地址里可能带有访问密钥。这些设置是：

- 控制服务器上（`control`、`all`）：`[server]` 的 `name` 和 `ip`、`[control]` 的 `rpc_urls`、`[split]` 的 `payout_threshold`，第 10 步把它们写进 `/etc/sulam/control/control.json`；
- 节点上（`node`、`all`）：`[node]`（不含 `ip_check`，它只由第 0 步读取）、`[acme]` 的 `directory`，以及 `[server]` 的 `public_ip`，第 10 步把它们交给 `sulam-node join` 或 `configure`。

其中任何一组变了，安装程序会指出是哪一组，并重新执行第 10 和第 11 步，例如：“[control] in sulam.toml changed since step 10 last ran: running steps 10–11 again.” 第 10 步不发送任何交易，其他步骤也不会重新执行。套餐的改动另有规则（第 9 步）。第 10 步在有这项记录之前就已完成的安装，会把第 10 和第 11 步执行一次，然后记录下来。无人值守运行也一样，并且什么都不问。改动其他任何设置，都不会让已完成的步骤重新执行。

**端口**

| 端口 | 用途 |
|---|---|
| 443/tcp | VLESS（Reality） |
| 443/udp | Hysteria 2 |
| 8443/tcp | 控制面板、管理后台和 Eravon 返回页（HTTPS） |
| 80/tcp | 仅用于 Let's Encrypt（控制）。节点（`all`、`node`）上：节点域名的 Let's Encrypt HTTP-01 验证，并重定向到 HTTPS；设了 `site_target` 时由运营者的服务器占用 |
| 127.0.0.1:62792/tcp | 仅本机：节点的网站，即 Reality 的目标和 Hysteria 的伪装 |
| 9443/tcp | 节点管理（双向 TLS）；控制角色，仅当节点运行在其他服务器上时（[控制服务器 ↔ 节点协议](protocol.zh.md#传输)） |

设了 `[server] ip` 和 `[node] ip` 时，每一行只在对应服务的地址上开放：8443/tcp 和店铺的 80/tcp 在前者；443/tcp、443/udp 和节点的 80/tcp 在后者。

## IP 检查

已实现。`sulam ip-check [--ip <地址>] [--databases] [--config sulam.toml]`。不给 `--ip` 时，检查 `[node] ip`，否则 `[server] public_ip`，否则本服务器网卡上的第一个公网地址。无论结果如何都以 0 退出。
- 黑名单：DroneBL（`dnsbl.dronebl.org`）、PSBL（`psbl.surriel.com`）和 dan.me.uk 的 Tor 名单（`tor.dan.me.uk`）。选它们是因为其条款允许任何人使用，包括收费服务。未用 Spamhaus：它的免费使用只限非商业。拒绝应答（127.255.255.x）算作"无法检查"。只查 IPv4。
- IP 数据库：freeipapi.com 和 ipwho.is。两者都不需要账号，都允许商业使用。它们的免费回答标记很少：freeipapi.com 的 `isProxy` 也包括主机商，所以只显示，不发警告。
- 中国：打印 `https://ping.pe/<ip>`，由运营者在该页面对 443 端口运行 TCP 测试。
- 每次查询和请求在 5–10 秒后超时。

`sulam ip-check [--ip <地址>] [--databases]` 报告节点公网 IP 在外部看来如何。它只是建议：从不阻止安装。检查结果不会保存。

- **黑名单。** 它通过系统的解析器在公开的 DNS 黑名单中查询该 IP，并对每个名单说明：已列入、未列入，或无法检查（有些名单拒绝来自公共解析器的查询）。名单在实现时选定，只选条款允许这种用法的。
- **IP 数据库**，仅在使用 `--databases` 或在提示时同意后查询。它先说明要询问哪些数据库，再向两三个公开的 IP 数据库查询它们对该 IP 的判断：数据中心、住宅或移动网络，以及是否为已知的 VPN 或代理。数据库在实现时选定，只选不需要账户、且条款允许付费服务使用的。查询会让它们知道有人在检查这个 IP；除此之外不发送任何内容。
- **警告。** IP 在黑名单上、有数据库认为它是住宅或移动网络 IP（Sulam 不使用住宅出口 IP：[Sulam 能防止什么，不能防止什么](../proposal/operator-duties.zh.md#sulam-能防止什么不能防止什么)），或有数据库已把它列为 VPN 或代理时，它给出警告。各数据库常常不一致；报告如实列出每个答案。
- **中国。** 服务器无法从外部看到自己是否在中国被封锁。该命令打印从中国测试该 IP 和 443 端口的链接（例如 `https://ping.pe/<ip>`），由运营者自己打开。它不会访问这些链接。中国境内的测试者才是真正的检查。
- **在安装中。** `--role all` 和 `--role node` 时，第 0 步提议运行它：黑名单总是检查，数据库只在同意后查询。`sulam.toml` 中的 `[node] ip_check = "off"`、`"blacklists"` 或 `"all"` 可回答这个问题；未设置时，没有终端的安装会跳过检查。设了 `[node] ip` 时，检查的是那个地址。
- Sulam 的作者不运行其中任何部分；没有请求发给他们。

## 在单台服务器上测试

第一个测试目标是一台 VPS，在 Sepolia 上用测试 USDC 运行 `--role all`，再用测试 USDT 运行一次。先在 Ubuntu 和 Debian 上测试；其他使用 systemd 的发行版在有人按此清单测过之前都算未测试：

1. 安装，发布一个套餐。
2. 用测试钱包通过 Eravon 应用付款（调用与返回）。
3. 检查订阅链接能否在 Clash / sing-box / v2rayN 中使用。
4. 3 天内：检查 10% 上限是否生效；申请退款，检查凭证是否被撤销。再下一笔订单，按下“保留并解锁”，检查货款是否放出、上限是否解除。
5. 记录每一步所用的时间。凡是需要查文档才能完成的步骤，都算安装流程的缺陷。
