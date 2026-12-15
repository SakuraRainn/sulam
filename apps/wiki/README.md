# `@sulam/wiki`

Static Astro site for the Sulam wiki (English and Chinese, [Wiki (`apps/wiki`)](../../docs/design/wiki.md)).

- English: `/`, `/vision/`, `/buy/`, `/install/`, `/features/`, `/conformance/`, `/operators/`, `/limits/`
- Chinese: `/zh/`, `/zh/vision/`, `/zh/buy/`, `/zh/install/`, `/zh/features/`, `/zh/conformance/`, `/zh/operators/`, `/zh/limits/`

## Development and build

Run commands inside the repository dev shell (provides Node 24 and pnpm):

```sh
nix develop -c pnpm install
nix develop -c pnpm --filter @sulam/wiki dev
nix develop -c pnpm --filter @sulam/wiki build
nix develop -c pnpm --filter @sulam/wiki preview
```

The static build is written to `apps/wiki/dist/`.

## Configuring `site` and `base` (GitHub Pages)

The GitHub owner and repository name are not hardcoded. `astro.config.mjs` reads two environment variables:

| Variable | Default | Purpose |
|---|---|---|
| `SITE_URL` | `http://localhost:4321` | Full site origin passed to Astro's `site` option (e.g. `https://<owner>.github.io` or a custom domain). |
| `BASE_PATH` | `/` | Base path passed to Astro's `base` option (e.g. `/<repo>` for a project Pages site, or `/` for a root/custom domain). |

Example build for a project site at `https://example-org.github.io/sulam/`:

```sh
SITE_URL=https://example-org.github.io BASE_PATH=/sulam \
  nix develop -c pnpm --filter @sulam/wiki build
```

### GitHub Actions deployment

`.github/workflows/wiki-pages.yml` builds `@sulam/wiki` and deploys `apps/wiki/dist` to GitHub Pages using `actions/configure-pages`:

1. Enable **Settings → Pages → Build and deployment → Source: GitHub Actions** on the repository.
2. By default, the workflow derives `SITE_URL` and `BASE_PATH` automatically from `actions/configure-pages` (`origin` and `base_path`), so it works for any owner/repo name or custom domain.
3. To override them manually, set repository variables `WIKI_SITE_URL` and/or `WIKI_BASE_PATH` under **Settings → Secrets and variables → Actions → Variables**.
