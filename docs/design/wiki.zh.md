# Wiki（`apps/wiki`）

[English](wiki.md) | 中文

本文件是 [DESIGN.zh.md](../../DESIGN.zh.md) 的一部分。

- [项目网站](site.zh.md) `/wiki/` 下的静态网站，从一开始就提供英文和中文。
- 介绍 Sulam 是什么、如何运营一个服务（Sepolia 安装指南，以及一页说明主网还缺什么）、如何验证一个服务，以及如何购买和退款（买家指南）。
- 模板：可接受使用政策、服务条款（3 天退款）、司法请求处理指南。文本是 `src/templates/` 中的 Markdown 文件，原样显示，供人复制。
- 供行会使用的等级 2 审核清单，存放方式相同。其中的数字取自 `release/defaults.toml`，由测试比对。
- 规范符合页链接到 [sulam-check](check.zh.md)，它发布在同一站点的 `check/` 下。
- 只用系统字体，不从第三方加载任何内容。页面不依赖 JavaScript。浅色或深色跟随读者的系统设置。文字对比度不低于 4.5:1。
