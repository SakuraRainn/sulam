// Wiki pages that were served at the site root before the wiki moved under
// /wiki/ (docs/design/site.md). Each old address keeps a static redirect.
// `/` and `/zh/` are not here: they are now the main page.
export const MOVED_WIKI_SLUGS = [
  'vision',
  'buy',
  'install',
  'features',
  'conformance',
  'operators',
  'limits',
];

/** Astro `redirects`: old path -> new path, both with the base path. */
export function movedWikiRedirects(base) {
  const b = base.endsWith('/') ? base : `${base}/`;
  const out = {};
  for (const slug of MOVED_WIKI_SLUGS) {
    out[`/${slug}`] = `${b}wiki/${slug}/`;
    out[`/zh/${slug}`] = `${b}wiki/zh/${slug}/`;
  }
  return out;
}
