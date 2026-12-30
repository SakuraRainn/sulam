// The site layout (docs/design/site.md): main page at / and /zh/, the wiki
// under /wiki/, and a static redirect from each old wiki address.

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { after, test } from 'node:test';

import { RELEASE } from '../src/lib/release.ts';

const app = fileURLToPath(new URL('..', import.meta.url));
const astro = join(app, 'node_modules', '.bin', 'astro');
// Inside the app: Astro moves files by rename, which fails across file systems.
mkdirSync(join(app, '.test-build'), { recursive: true });
const work = mkdtempSync(join(app, '.test-build', 'run-'));
after(() => rmSync(work, { recursive: true, force: true }));

// The wiki pages served at the site root before the move, other than / and
// /zh/ (now the main page). Written out here, not read from the config, so
// a page dropped from the redirect list fails the test.
const OLD_SLUGS = ['vision', 'buy', 'install', 'features', 'conformance', 'operators', 'limits'];
const OLD_PATHS = [...OLD_SLUGS.map((s) => `${s}/`), ...OLD_SLUGS.map((s) => `zh/${s}/`)];

function build(name: string, base: string): string {
  const out = join(work, name);
  execFileSync(astro, ['build', '--outDir', out], {
    cwd: app,
    env: { ...process.env, BASE_PATH: base, SITE_URL: 'https://example.org', ASTRO_TELEMETRY_DISABLED: '1' },
    stdio: 'pipe',
  });
  return out;
}

function htmlFiles(dir: string): string[] {
  const found: string[] = [];
  const walk = (d: string) => {
    for (const f of readdirSync(d)) {
      const p = join(d, f);
      if (statSync(p).isDirectory()) walk(p);
      else if (f.endsWith('.html')) found.push(relative(dir, p));
    }
  };
  walk(dir);
  return found.sort();
}

const read = (out: string, page: string) => readFileSync(join(out, page), 'utf8');
const hrefs = (html: string) => [...html.matchAll(/\shref="([^"]*)"/g)].map((m) => m[1]!);

for (const [name, base, prefix] of [
  ['root', '/', '/'],
  ['project', '/sulam', '/sulam/'],
] as const) {
  const out = build(name, base);

  test(`${name}: the main page links to the wiki, sulam-check and the other language`, () => {
    const en = hrefs(read(out, 'index.html'));
    for (const h of [`${prefix}wiki/`, `${prefix}check/`, `${prefix}zh/`, prefix]) assert.ok(en.includes(h), `EN main page lacks ${h}`);
    const zh = hrefs(read(out, 'zh/index.html'));
    for (const h of [`${prefix}wiki/zh/`, `${prefix}check/zh/`, prefix, `${prefix}zh/`]) assert.ok(zh.includes(h), `ZH main page lacks ${h}`);
    for (const page of ['index.html', 'zh/index.html']) {
      const html = read(out, page);
      assert.doesNotMatch(html, /<script\b/, `${page}: needs no JavaScript`);
      assert.doesNotMatch(html, /@font-face|fonts\.googleapis|https?:\/\/(?!github\.com\/SakuraRainn\/sulam"|example\.org)[^"'\s<]+/, `${page}: third-party address`);
    }
  });

  test(`${name}: the main page says Sulam is on a testnet and not open for trial`, () => {
    for (const [page, status, notice] of [
      ['index.html', 'Mainnet is not live', 'Not open for trial yet.'],
      ['zh/index.html', '主网尚未上线', '暂未开放试用。'],
    ] as const) {
      const html = read(out, page);
      assert.ok(html.includes(status), `${page}: the test status`);
      assert.ok(html.includes(notice), `${page}: the trial notice`);
    }
  });

  test(`${name}: the wiki is built under wiki/ and wiki/zh/`, () => {
    for (const p of ['', ...OLD_PATHS]) {
      assert.ok(existsSync(join(out, 'wiki', p, 'index.html')), `wiki/${p} missing`);
    }
  });

  test(`${name}: every old wiki address redirects to its new one, without JavaScript`, () => {
    for (const p of OLD_PATHS) {
      const html = read(out, join(p, 'index.html'));
      const target = `${prefix}wiki/${p}`;
      assert.match(html, new RegExp(`<meta http-equiv="refresh" content="0;url=${target}">`), `${p} does not redirect to ${target}`);
      assert.doesNotMatch(html, /<script\b/, `${p}: script in redirect`);
    }
    // Nothing else is left at the old addresses.
    const rootPages = htmlFiles(out).filter((f) => !f.startsWith('wiki/') && !f.startsWith('check/'));
    const expected = ['index.html', 'zh/index.html', ...OLD_PATHS.map((p) => `${p}index.html`)].sort();
    assert.deepEqual(rootPages, expected);
  });

  test(`${name}: every release download URL is the guide's release`, () => {
    for (const page of htmlFiles(out)) {
      for (const m of read(out, page).matchAll(/releases\/download\/([^/"'\s<]+)\//g)) {
        assert.equal(m[1], RELEASE.tag, `${page}: another release, ${m[1]}`);
      }
    }
    for (const page of ['wiki/install/index.html', 'wiki/zh/install/index.html']) {
      const html = read(out, page);
      assert.ok(html.includes(RELEASE.download), `${page}: lacks the release URL`);
      for (const i of Object.values(RELEASE.installers)) {
        assert.ok(html.includes(i.sha256), `${page}: lacks ${i.name}'s SHA-256`);
      }
      assert.ok(html.includes(`--record ~/${RELEASE.record}`), `${page}: lacks --record`);
      // Building from source is the optional last section, the only place for --binaries.
      const build = html.indexOf('id="build"');
      assert.ok(build > 0, `${page}: lacks the build-from-source section`);
      assert.ok(!html.slice(0, build).includes('--binaries'), `${page}: --binaries before the build section`);
    }
  });

  test(`${name}: every same-site link points at a built page or file`, () => {
    for (const page of htmlFiles(out)) {
      for (const h of hrefs(read(out, page))) {
        if (!h.startsWith('/')) continue;
        assert.ok(h.startsWith(prefix), `${page}: ${h} is outside the base path`);
        const path = h.slice(prefix.length).replace(/#.*$/, '');
        // sulam-check is a separate app, copied in by the Pages workflow.
        if (path === 'check/' || path === 'check/zh/') continue;
        const file = path === '' || path.endsWith('/') ? join(out, path, 'index.html') : join(out, path);
        assert.ok(existsSync(file), `${page}: broken link ${h}`);
      }
    }
  });
}
