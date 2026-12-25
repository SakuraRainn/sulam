# 发布

[English](README.md) | 中文

Sulam 各程序的可复现构建，以及在 Zikaron 中记录每个版本所用的文件（[发布（`release/`）](../docs/design/release.zh.md)，[Zikaron：每个版本的记录](../PROPOSAL.zh.md#zikaron每个版本的记录)）。

## 文件

| 文件 | 是什么 |
|---|---|
| `defaults.toml` | 判断规范符合性所依据的默认配置。每个用到其中数值的 crate 都有一个测试，代码与本文件不一致时失败。 |
| `changeable.toml` | `sulam.toml` 的每个键：可修改（以及允许的取值）或固定。缺了某个键，测试就失败。 |
| `chains.toml` | 每条链：G4 允许的代币、维护者的捐赠地址、接受的 Eravon 各代合约。 |
| `manifest/` | `sulam-release`：写出清单，检查固定版本。 |
| `build.sh` | 构建一个版本。 |
| `rebuild.sh` | 重新构建一个版本，并与草稿比对。 |
| `record.sh` | 列出发布账本已经记录了哪些文件；为其余文件打印命令。 |
| `verify-record.sh` | 对照链上检查账本记录包，再对照记录包检查各文件。 |
| `check-eravon.sh` | 把 `chains.toml` 与 Eravon 自己的源码比对。 |
| `sepolia-preview-*` | Sepolia 预览版，它们不是正式版本（[Sepolia 预览版](../docs/design/release.zh.md#sepolia-预览版)）。 |

## 发布一个版本

只有作者发布版本（[发布流程](../docs/design/release.zh.md#发布流程)）。每一步都可以重新运行。

1. **第一次构建。** 在发布提交的新克隆中（其 `Cargo.toml` 里的工作区版本号就是该版本号）：

   ```sh
   nix develop -c release/build.sh 0.1.0 out
   ```

   它为 x86_64 和 aarch64 构建 `sulam`、`sulam-control` 和 `sulam-node`（静态 musl），构建 sulam-split 及其工厂，并写入 `out/`：各程序、`sulam-split-<ver>.runtime.bin` 和 `.initcode.bin`、`sulam-split-factory-<ver>.runtime.bin` 和 `.initcode.bin`、`release-pins-<ver>.toml`、`defaults-<ver>.toml`、`changeable-<ver>.toml`、清单 `sulam-release-<ver>.toml`、`SHA256SUMS` 和 `BUILD-INFO.txt`。它打印每个文件的 SHA-256。

   以下情况它拒绝运行：工作树有改动或未跟踪的文件；设置了 `RUSTC_WRAPPER`、`RUSTFLAGS` 或 `CARGO_TARGET_DIR`；版本号不符；`out/` 不是空的。如果 sulam-split 或其工厂的字节码与 `server/installer/assets` 中的文件不同，或清单中工厂的地址与 `sulam-split-factory.address` 不同，它就停下。它在 `target/release-build` 中构建，并先把它清空。aarch64 构建失败时它就停下。`--unavailable aarch64=<原因>` 不构建 aarch64，并在清单中写明原因。
2. **固定版本提交。** 把 `sulam-control` 和 `sulam-node` 的哈希和网址写入 `server/installer/release-pins.toml`（或写 `unavailable = { aarch64 = "<原因>" }`），合并，再推送标签 `v<ver>`。
3. **CI 构建。** `.github/workflows/release.yml` 在该标签上运行：检查格式、Clippy、测试、`forge test`、`build.sh`，以及 `sulam-release check-pins`：`sulam-control` 或 `sulam-node` 与固定版本不一致时失败。它创建一个**草稿**版本。它不持有密钥，也不发布任何东西。
4. **重新构建并比对。** 在另一台机器或另一个路径上：

   ```sh
   release/rebuild.sh v0.1.0
   ```

   它把该标签克隆到一个新文件夹，构建，下载草稿（`gh release download`，只读；或用 `--draft-dir <文件夹>`），并逐字节比对每个文件。有任何不同就以 1 退出：停止这次发布。
5. **记录。** 在 Zikaron 桌面程序打开发布身份的情况下：

   ```sh
   release/record.sh --home <桌面程序数据文件夹> --dir <重新构建的文件> --kit <上一个 sulam-releases.zkit>
   ```

   它列出账本已经记录了哪些文件，并为其余文件打印 `zikaron history` 和 `zikaron anchor` 命令。这两条命令它都不运行，也不接受密钥。在桌面程序中记录，然后「全部上链」：卡片上显示 gas，这就是作者的同意。
6. **导出并自查。** 把整本账本导出为 `sulam-releases.zkit`，不含程序文件。然后：

   ```sh
   release/verify-record.sh --kit sulam-releases.zkit --root 0x<发布根地址> --dir <文件> \
     --endpoint <主网 RPC> --endpoint <另一个主网 RPC>
   ```

   它运行与安装程序相同的 `zikaron` 检查，结果必须是 `COMPLETE`。如果发布根已把权限交给另一个密钥，用 `--keys` 给出根的各个密钥（即安装程序的 `RELEASE_KEYS`）。
7. **发布。** 把记录包放到草稿和[网站](../docs/design/site.zh.md)的 `/zikaron/sulam-releases.zkit`，然后发布草稿。

## 可复现性

在 `nix develop` 中，位于不同路径、使用不同 `CARGO_HOME` 的两个克隆构建出相同的字节（[不含机器路径的构建](../docs/design/release.zh.md#不含机器路径的构建)）。手动检查：在两个克隆中各运行一次 `build.sh`，再对两个输出文件夹运行 `diff -r`。

## 其他检查

```sh
nix develop -c cargo test -p sulam-release           # 清单与各脚本
release/check-eravon.sh /path/to/eravon v0.1.5       # 对照 Eravon 检查 chains.toml
```
