import { defineConfig } from 'astro/config';
import { movedWikiRedirects } from './src/lib/redirects.mjs';

const site = process.env.SITE_URL || 'http://localhost:4321';
const rawBase = process.env.BASE_PATH || '/';
const base = rawBase.startsWith('/') ? rawBase : `/${rawBase}`;

export default defineConfig({
  output: 'static',
  site,
  base,
  redirects: movedWikiRedirects(base),
});
