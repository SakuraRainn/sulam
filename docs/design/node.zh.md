# sulam-node（`server/node`）

[English](node.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

每台代理服务器一个。

- 配置并运行 Xray（VLESS）和 Hysteria 2。
- 网络默认设置（[网络层默认限制（内置于 sulam-node）](../proposal/operator-duties.zh.md#网络层默认限制内置于-sulam-node)）：封锁 25 端口、不做入站端口转发、不得访问私有网络和云元数据。按来源的连接数限制和 SYN 速率限制在安装程序的 nftables 表中（[安装流程](installer.zh.md#安装流程)）；Xray 和 Hysteria 都无法按凭证限制连接数。代理还会拒绝 NAT64（`64:ff9b::/96`、`64:ff9b:1::/48`），以及 `host` 或 `listen` 为 IP 地址时节点自身的地址。回到本服务器的其他途径由安装程序的 nftables 表封住：sulam-node 以自己的组 `sulam-node` 运行，Xray 和 Hysteria 继承这个组；该组向本服务器任何地址（IPv4 和 IPv6，含回环）发起的新连接都会被拒绝，无论买家给出的是名称还是地址。只有少数回环端口对它开放：sulam-node 与 Hysteria 之间的通信、发往本地解析器的 DNS，以及 `--role all` 时控制服务器的管理端口。因此 Reality 的目标不能是本服务器上的站点。服务器仅通过 1:1 NAT 拥有的地址不在网卡上，不在此列。输出过滤器还会丢弃含有域名的行。
- 按凭证统计流量；向控制服务器上报总量。
- 执行每个凭证当前的流量上限：退款期限内为套餐的 10%，之后为完整套餐。
- VLESS 使用 Reality，默认模仿 `www.microsoft.com:443`；运营者可以更改。
- Hysteria 使用自签证书。订阅配置固定其 SHA-256，因此节点不需要域名，也不需要 80 端口。
- Xray 无法断开单个用户已有的连接。被撤销的用户仍在连接时，Xray 会重启，每分钟最多一次。
- Xray 和 Hysteria 只记录 `error` 级别日志：更低的级别会记录客户端地址或访问目标。它们的输出经过 sulam-node，任何含地址的行都被丢弃。Xray 的管理 API 位于 Unix 套接字上，所在目录只有 sulam-node 能打开。
- 不保留活动日志（G6）。这只涵盖 Sulam 自己的软件；服务器上没有其他软件记录日志，只有在等级 3 才能证明。
- 用一次性令牌加入，换取自己的密钥；此后通过双向 TLS 与控制服务器通信，所用的管理通道与用户流量分开（[控制服务器 ↔ 节点协议](protocol.zh.md)）。

## 看起来像普通网站

已实现（2026-12-16），包括文库镜像和两个 IP 的规则；尚未在真实服务器上试过。按这种方式设置的节点不再适用上面关于 Reality 模仿目标和 Hysteria 自签证书的两条；那两条描述的是没有自己域名而加入的节点。

**原因。** 目前每个节点都有两处暴露特征，而且每次安装都一样：

- Reality 模仿 `www.microsoft.com`。审查者解析这个域名，就能看出它并不指向节点的 IP（[XTLS/BBS#47](https://github.com/XTLS/BBS/issues/47)；nDPI 等开源 DPI 已经会标记这种情况）。微软网络之外的 IP 上出现微软证书，很容易让这个 IP 被扣分（[XTLS/BBS#54](https://github.com/XTLS/BBS/issues/54)）。
- 443/tcp 和 443/udp 出示的证书不同（微软的和自签的）。高流量 UDP 端口上的自签证书正是扫描者要找的。RPRX 在 XTLS/BBS#54 中点名的就是这种组合。

如果每个节点的默认设置都一样，任何人扫一遍就能列出所有 Sulam 节点。Xray 社区给出的办法是让 Reality 模仿节点自己的网站（[XTLS/Xray-core#2230](https://github.com/XTLS/Xray-core/issues/2230#issuecomment-1598256976)）。

**设计。**

- **每个节点有自己的域名。** 运营者把域名的 A/AAAA 记录指向节点。它不能是店铺域名的子域名，也不应看起来与之相关：每张 Let's Encrypt 证书都公开记录在证书透明度日志中，`node1.<店铺域名>` 会把节点和店铺联系起来。节点域名与店铺域名属于同一个注册域名时，安装程序会警告。`<ip>.sslip.io` 只在 Sepolia 上接受。
- **节点提供一个真实网站。** sulam-node 提供运营者给出的一个静态文件目录（`sulam.toml` 中的 `[node] site`）：在一个回环端口上用 TLS 1.3 和 HTTP/2 提供 HTTPS，并在 80/tcp 上回应 ACME 验证，其余请求都重定向到 `https://`。它的响应不带 `Server` 头，也没有任何内容提到 Sulam 或代理。网站的 HTTPS 响应声明 443 上可用 HTTP/3（`Alt-Svc: h3=":443"`），与支持 QUIC 的服务器后面的网站一样。在主网上，节点需要运营者自己的目录或一个文库镜像（见下一条）：随 Sulam 附带的页面会在每个节点上都一样。在 Sepolia 上，若两者都未设置，就用一个简单的占位页面。已经在运行网页服务器的运营者，可以改为给出它的回环地址（`[node] site_target`），并自己提供 80 端口，包括在 `/.well-known/acme-challenge/` 提供 `/var/lib/sulam/acme-challenge` 目录，使 sulam-node 仍能取得 Hysteria 所用的证书。
- **文库镜像。** 设置 `[node] site = "library"` 时，安装程序改用自由文档搭建网站，供没有自己内容的运营者使用。Sulam 不附带任何页面：每个文件都在安装时从项目自己的下载点下载。构建代码在安装程序中（`server/installer/src/site/library/`）；安装程序第 10 步把它构建到 `/var/lib/sulam/library/site`，清单保存在 `/var/lib/sulam/library/state`（仅 root 可读）。
  - **来源：**
    - **GNU 手册**（GNU 自由文档许可证）：`https://www.gnu.org/manual/` 的列表（388 项，其中 120 项在 www.gnu.org 上有手册页）。每本取其手册页链接的 `PKG.html_node.tar.gz`；没有的跳过。部分手册在 GNU 存档（`https://ftp.gnu.org/old-gnu/Manuals/`，61 项，多为 2002–2003 年）中还有旧版。页面链接了完整 tarball 的旧版才会使用。许多旧版不含任何许可证文本，因此跳过。
    - **Python 文档**（PSF 许可证 v2）：某一发行版的 HTML zip，来自 `https://docs.python.org/<x.y>/archives/`（例如 `python-3.12.2-docs-html.zip`，压缩 12.9 MB，解压约 50–67 MB）。3.8 起每个发行版都有单独的 zip。3.8 至 3.10 不使用，因为 docs.python.org 的 robots.txt 禁止访问 `/3.8/`–`/3.10/`，所以只从 3.11 起选取。最新的小版本只有会变动的 zip，不使用。
    - **PostgreSQL 文档**（PostgreSQL 许可证）：`https://ftp.postgresql.org/pub/source/v<版本>/` 下的 `postgresql-<版本>-docs.tar.gz`（17.0：3.7 MB，解压约 19 MB）。仅从 17.0 起提供；10.0–16.x 没有。
  - **每个节点得到：** 随机选 2 或 3 个来源。GNU 选 3 到 8 本手册，每本取当前版或某个旧版。Python 和 PostgreSQL 各选一到两个发行版。某个来源失败时，另外两个已足够。
  - **每份副本保持原样，并附其许可证。** 页面不作改动。站点首页和每个来源的入口页注明是非官方镜像，链接到原始出处，并说明各项目未认可本站。页面遵循各项目的商标政策（2026-12-16 核对）：商标作形容词用，Python 和 PostgreSQL 首次出现加 ®，每个来源一行商标说明，不用标志。站点名含某个商标时，不选该来源。GNU 手册若既无许可证文本，也未写明 GFDL 版本，又无许可声明，则跳过。若手册写明了 GFDL 版本但不含全文，安装程序从 www.gnu.org 获取，并记录其哈希。
  - **每个节点最多 200 MB。** 会超出的选择被放弃，另选一个。
  - **首页按节点生成：** 网站名称（`[node] site_name`，默认为节点域名），以及随机排序的所选来源及其标题和版本。没有固定模板。
  - **安装程序记录所下载每个文件的 SHA-256，** 因此再次运行时提供相同的文件，不会悄悄改变。它不与 Sulam 中保存的列表比对，因为这样的列表在每个节点上都一样。
  - **下载逐个进行：** ftp.gnu.org 上每次间隔 60 秒（按其 robots.txt 的 `Crawl-delay`），其他网站间隔 2 秒。User-Agent 是 HTTP 库的默认值，不含任何关于运营者的信息。
  - **没有新依赖：** 以上来源都是 gzip 压缩包或 zip，安装程序已能读取。
  - **运营者随时可以添加页面或改用自己的目录。** 自己的内容仍是更好的选择。
  - **2026-12-16 已核实：** 许可证、下载点，以及 GreatFire 在中国大陆的测试结果。这三个网站都没有页面被直接封锁；大多数“有时受干扰”，与大多数境外网站一样。
  - **以后可能加入，各需一个新依赖：** Arch Wiki（`arch-wiki-docs`，解压后 238 MB，因此只取一部分；zstd），以及 Debian 参考手册和 Debian 管理员手册（Debian 软件包；可能需要 xz）。**不使用：**
    - FreeBSD 手册：FreeBSD 基金会的商标条款要求商业网站使用须获书面许可。
    - Project Gutenberg：部分页面在中国被封锁，其机器人政策要求自动下载使用镜像站。
    - Linux man-pages：不发布 HTML。
    - Rust 程序设计语言（Rust Book）：只包含在 83 MB 的 `rust-docs` 压缩包里。
  - **局限：** 下载了以上全部内容的审查者仍能比对出节点的页面，但它也会标记真正的镜像站。这让单独识别一个节点更难、成本更高，但不能把它隐藏起来。
- **两种协议用同一张证书。** sulam-node 为节点域名申请 Let's Encrypt 证书（在 80 端口上用 HTTP-01），所用的 ACME 代码和明确同意的方式与控制台证书相同（[安装流程](installer.zh.md#安装流程)），并在剩余不足 30 天时续期。
  - Reality 的模仿目标改为本地网站，服务器名称改为节点域名。不是有效 Reality 客户端的探测会被转给本地网站，看到的就是这张证书和这个页面。
  - Hysteria 使用同一张证书，它的伪装（masquerade）把不是有效客户端的 HTTP/3 请求转给同一个本地网站。证书文件变化时，Hysteria 会自行重新加载（Hysteria `app/internal/utils/certloader.go`），因此续期不需要重启。
  - 订阅中两种协议的服务器名称都是节点域名，客户端按常规校验证书。Hysteria 的证书固定和 `insecure=1` 不再需要。
- **防火墙。** 代理到本服务器的连接仍被拒绝，只多一个回环例外：本地网站的端口，使 Reality 和 Hysteria 能把探测转给它。买家无法通过代理打开这个网站：代理拒绝 127.0.0.0/8。
- **节点上的端口：** 443/tcp、443/udp，以及新增的 80/tcp。

**店铺和节点使用不同的 IP。** 店铺和控制台（8443/tcp）会公开说明这是什么服务。若与节点在同一个 IP 上，任何扫描的人都能把这个节点和代理服务联系起来。所以在主网上，控制服务器和节点不能共用一个公网 IP。它们可以在同一台服务器上：主网上的 `--role all` 需要两个公网 IP，一个给店铺，一个给节点。这时每个服务只监听自己的地址（店铺的 8443/tcp 和 80/tcp 在第一个上；443/tcp、443/udp 和 80/tcp 在第二个上），只有一个 IP 时，安装程序在主网上拒绝 `--role all`。买家的流量也从节点的地址发出：Xray 从这个地址发送（`sendThrough`），Hysteria 绑定这个地址（`bindIPv4` 或 `bindIPv6`）。买家访问的网站和任何滥用投诉看到的是节点的地址，而不是店铺的地址。只能访问与这个地址同一地址族的目标：节点地址是 IPv4 时，IPv6 目标会被拒绝，所以不会有流量从服务器的其他地址发出。只有一个 IP 时，一切不变。在 Sepolia 上仍可只用一个 IP。节点加入时，控制服务器也按节点报告的地址检查这条规则。地址写在 sulam.toml 的 `[server] ip` 和 `[node] ip` 中；sulam-node 用 `--listen` 取得节点的地址。控制服务器的检查仅在主网上进行：节点报告的主机解析到店铺的某个地址时拒绝加入（`same_address_as_shop`）。每份上报都会再检查一次：名称后来解析到店铺地址的节点不列入订阅，直到不再如此。主机本身在加入时固定；要换主机，需移除节点再重新添加（见[消息](protocol.zh.md#消息)）。

**这解决不了的问题。** 任何买了套餐的人都会知道其中节点的地址。节点的网页服务器在每次安装中都是同一个程序，仍可能从它回应 HTTP 的方式被识别出来。这些措施对某个审查者是否足够，只有在那个网络内部测试才能知道；在那里的运营者运行节点并反馈之前，Sulam 对此不作任何声明。

## 发往中国的流量

节点拒绝发往中国地址的流量，作为应用规则之后的第二道防线（[发往中国的流量](control.zh.md#发往中国的流量)）。没有这一条，使用全局模式的买家，或没有打开绕过设置的应用，会让中国应用的流量从节点的 IP 发出。

- **Xray：** 两条路由规则把 `geosite:cn`（按域名）和 `geoip:cn`（按地址）发往黑洞出站。除了 IP 规则还需要域名规则：只用 IP 列表会漏掉一些网站。对不匹配任何域名规则的域名，路由会解析它以检查其 IP（`domainStrategy: IPIfNonMatch`）。
- **Hysteria：** ACL 规则 `reject(geosite:cn)` 和 `reject(geoip:cn)`，并把 `acl.geoip` 和 `acl.geosite` 设为本地文件。给了文件时，Hysteria 只加载它，从不下载（app/v2.14.0，`app/internal/utils/geoloader.go`）。
- **数据：** 取自安装程序已固定的 Xray 发布版中的 `geoip.dat` 和 `geosite.dat`（`Xray-linux-64.zip` 包含这两个文件）。安装程序在解压 `xray` 程序时一并解压它们，按 `release-pins.toml` 中各自的哈希（`assets`）核对，放在 `/opt/sulam/bin` 中程序旁边。Xray 通过 `XRAY_LOCATION_ASSET` 找到它们；Hysteria 直接得到它们的路径。两个代理使用同一份文件。只有固定的 Xray 版本改变时，它们才会改变。任一文件缺失或为空时，sulam-node 不启动任何代理，并说明原因。
- **代价：** 应用把中国网站发往代理的买家，访问这些网站时会得到错误，而不会泄露。若应用的列表和节点的列表不一致，应用发往代理的某个网站可能被拒绝。
