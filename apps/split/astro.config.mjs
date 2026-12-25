import { defineConfig } from 'astro/config';

// As sulam-check (apps/check/astro.config.mjs): the Pages workflow sets
// BASE_PATH to the site's base plus "/split" (docs/design/site.md).
// The page reuses sulam-check's core (apps/check/src/core) by relative
// import: the chains, tokens, release values, ABI codec, keccak and RPC.
const site = process.env.SITE_URL || 'http://localhost:4321';
const rawBase = process.env.BASE_PATH || '/';
const base = rawBase.startsWith('/') ? rawBase : `/${rawBase}`;

export default defineConfig({
  output: 'static',
  site,
  base,
  // Every script and style is its own file on the site, so the page's
  // Content Security Policy can allow 'self' only, with no inline code.
  build: {
    inlineStylesheets: 'never',
    assets: '_assets',
  },
  vite: {
    build: {
      assetsInlineLimit: 0,
      modulePreload: { polyfill: false },
    },
  },
  devToolbar: { enabled: false },
});
