import { defineConfig } from 'astro/config';

// As the wiki (apps/wiki/astro.config.mjs): the GitHub owner and repository
// are not hardcoded. The Pages workflow sets BASE_PATH to the wiki's base
// plus "/check" (docs/design/check.md#hosting-and-running-locally).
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
