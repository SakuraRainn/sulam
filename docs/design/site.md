# Site

English | [中文](site.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

- The project's site is `sulamproject.org`, served by GitHub Pages from `.github/workflows/pages.yml`. The domain belongs to the project. The old `github.io` address redirects to it.
- One site, five parts:
  - `/`: the main page. What Sulam is, in a few lines, with links to the other parts. English at `/`, Chinese at `/zh/`.
  - `/wiki/`: the [wiki](wiki.md). Chinese at `/wiki/zh/`.
  - `/check/`: [sulam-check](check.md). Chinese at `/check/zh/`.
  - `/split/`: the [split page](split-factory.md#the-split-page), for creating a shop's split with the operator's wallet. Chinese at `/split/zh/`. Like `/check/`, it needs JavaScript and says so without it.
  - `/zikaron/sulam-releases.zkit`: the release record ([release.md](release.md#recording-a-release-in-zikaron)).
- No list of shops or sellers. Shops link to `/check/` to let buyers check them.
- Pages that moved keep a redirect from their old address.
- The main page follows the wiki's rules: system fonts only, nothing from a third party, works without JavaScript.
- While Sulam is only on a testnet, the main page says so, and says whether readers can try it.
