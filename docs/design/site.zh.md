# 网站

[English](site.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

- 项目网站是 `sulamproject.org`，由 GitHub Pages 通过 `.github/workflows/pages.yml` 发布。域名属于项目。旧的 `github.io` 地址会重定向到这里。
- 一个网站，分五部分：
  - `/`：主页。用几行话说明 Sulam 是什么，并链接到其他部分。英文在 `/`，中文在 `/zh/`。
  - `/wiki/`：[Wiki](wiki.zh.md)。中文在 `/wiki/zh/`。
  - `/check/`：[sulam-check](check.zh.md)。中文在 `/check/zh/`。
  - `/split/`：[分账页面](split-factory.zh.md#分账页面)，供运营者用自己的钱包创建机场的分账合约。中文在 `/split/zh/`。它和 `/check/` 一样需要 JavaScript，没有 JavaScript 时会说明。
  - `/zikaron/sulam-releases.zkit`：版本记录（[release.zh.md](release.zh.md#在-zikaron-中记录一个版本)）。
- 不列出机场或卖家。机场链接到 `/check/`，让买家自己检查。
- 地址变了的页面，旧地址保留一个重定向。
- 主页遵循与 Wiki 相同的规则：只用系统字体，不从第三方加载任何内容，不依赖 JavaScript。
- Sulam 只在测试网上时，首页会写明这一点，并说明读者现在能否试用。
