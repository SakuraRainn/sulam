# `@sulam/wiki`

Static Astro site for the Sulam project site: the main page and the wiki, in English and Chinese ([Site](../../docs/design/site.md), [Wiki (`apps/wiki`)](../../docs/design/wiki.md)).

- Main page: `/` (English), `/zh/` (Chinese)
- Wiki, English: `/wiki/`, `/wiki/vision/`, `/wiki/buy/`, `/wiki/install/`, `/wiki/features/`, `/wiki/conformance/`, `/wiki/operators/`, `/wiki/limits/`
- Wiki, Chinese: `/wiki/zh/`, `/wiki/zh/vision/`, … (the same pages under `/wiki/zh/`)
- Old wiki addresses (`/install/`, `/zh/install/`, …) are static redirect pages to their `/wiki/` address (`src/lib/redirects.mjs`).
- sulam-check (`apps/check`) and the split page (`apps/split`) are built separately and copied to `check/` and `split/` by the Pages workflow.

All paths are under the base path (`BASE_PATH`, below).

## Development and build

Run commands inside the repository dev shell (provides Node 24 and pnpm):

```sh
nix develop -c pnpm install
nix develop -c pnpm --filter @sulam/wiki dev
nix develop -c pnpm --filter @sulam/wiki build
nix develop -c pnpm --filter @sulam/wiki preview
nix develop -c pnpm --filter @sulam/wiki test
```

The static build is written to `apps/wiki/dist/`.

## Configuring `site` and `base` (GitHub Pages)

The GitHub owner and repository name are not hardcoded. `astro.config.mjs` reads two environment variables:

| Variable | Default | Purpose |
|---|---|---|
| `SITE_URL` | `http://localhost:4321` | Full site origin passed to Astro's `site` option (e.g. `https://<owner>.github.io` or a custom domain). |
| `BASE_PATH` | `/` | Base path passed to Astro's `base` option (e.g. `/<repo>` for a project Pages site, or `/` for a root/custom domain). |

Example build for a project site at `https://example-org.github.io/sulam/` (main page at `/sulam/`, wiki at `/sulam/wiki/`):

```sh
SITE_URL=https://example-org.github.io BASE_PATH=/sulam \
  nix develop -c pnpm --filter @sulam/wiki build
```

### GitHub Actions deployment

`.github/workflows/pages.yml` builds `@sulam/wiki` and `@sulam/check`, copies sulam-check to `apps/wiki/dist/check`, and deploys `apps/wiki/dist` to GitHub Pages using `actions/configure-pages`:

1. Enable **Settings → Pages → Build and deployment → Source: GitHub Actions** on the repository.
2. By default, the workflow derives `SITE_URL` and `BASE_PATH` automatically from `actions/configure-pages` (`origin` and `base_path`), so it works for any owner/repo name or custom domain.
3. To override them manually, set repository variables `WIKI_SITE_URL` and/or `WIKI_BASE_PATH` under **Settings → Secrets and variables → Actions → Variables**.
