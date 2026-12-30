// Tests 16 and 17: the built page (docs/design/check.md, "Chain endpoints and
// the visitor's privacy", "Hosting and running locally").

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { after, test } from 'node:test';
import { PREFERRED } from './fixtures/words.ts';

const app = fileURLToPath(new URL('..', import.meta.url));
const astro = join(app, 'node_modules', '.bin', 'astro');
// Inside the app: Astro moves files by rename, which fails across file systems.
mkdirSync(join(app, '.test-build'), { recursive: true });
const work = mkdtempSync(join(app, '.test-build', 'run-'));
after(() => rmSync(work, { recursive: true, force: true }));

function build(name: string): string {
  const out = join(work, name);
  // The same base as in the Pages workflow, so the check covers the real paths.
  execFileSync(astro, ['build', '--outDir', out], {
    cwd: app,
    env: { ...process.env, BASE_PATH: '/sulam/check', SITE_URL: 'https://example.github.io', ASTRO_TELEMETRY_DISABLED: '1' },
    stdio: 'pipe',
  });
  return out;
}

function tree(dir: string): Map<string, string> {
  const m = new Map<string, string>();
  const walk = (d: string) => {
    for (const f of readdirSync(d)) {
      const p = join(d, f);
      if (statSync(p).isDirectory()) walk(p);
      else m.set(relative(dir, p), createHash('sha256').update(readFileSync(p)).digest('hex'));
    }
  };
  walk(dir);
  return m;
}

const first = build('a');

test('test 16: CSP and no-referrer, only same-site scripts and styles, no inline code, the noscript text', () => {
  for (const page of ['index.html', 'zh/index.html']) {
    const html = readFileSync(join(first, page), 'utf8');
    assert.match(html, /<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src https: http:\/\/127\.0\.0\.1:\* http:\/\/localhost:\*; base-uri 'none'; form-action 'none'">/, page);
    assert.match(html, /<meta name="referrer" content="no-referrer">/, page);
    assert.match(html, /<noscript><p class="callout">[^<]*(JavaScript)[^<]*<\/p><\/noscript>/, page);
    for (const m of html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)) {
      assert.match(m[1]!, /src="\/sulam\/check\/_assets\/[^"]+\.js"/, `${page}: a script that is not a same-site file`);
      assert.equal(m[2]!.trim(), '', `${page}: inline script`);
    }
    for (const m of html.matchAll(/<link\b[^>]*href="([^"]+)"/g)) assert.match(m[1]!, /^\/sulam\/check\//, `${page}: link off the site`);
    assert.doesNotMatch(html, /<style\b|\sstyle="/, `${page}: inline style`);
    assert.doesNotMatch(html, /@font-face|fonts\.googleapis|https?:\/\/(?!example\.github\.io)[^"'\s<]*\.(js|css|woff2?)/, `${page}: remote asset`);
    assert.doesNotMatch(html, PREFERRED, page);
  }
  for (const [f] of tree(first)) {
    if (!f.endsWith('.css')) continue;
    assert.doesNotMatch(readFileSync(join(first, f), 'utf8'), /@import|@font-face|url\(\s*["']?https?:/, f);
  }
});

test('test 17: two builds give the same bytes', () => {
  const second = build('b');
  const a = tree(first);
  const b = tree(second);
  assert.deepEqual([...a.keys()].sort(), [...b.keys()].sort());
  for (const [f, h] of a) assert.equal(b.get(f), h, f);
});

test('the form starts on Sepolia and warns against entering a secret (docs/design/check.md, "Naming a service")', () => {
  for (const [page, warning] of [
    ['index.html', 'Never enter a private key or recovery words here.'],
    ['zh/index.html', '不要在这里输入私钥或助记词。'],
  ] as const) {
    const html = readFileSync(join(first, page), 'utf8');
    const chosen = [...html.matchAll(/<option\b[^>]*>/g)].map((m) => m[0]).filter((o) => /\sselected\b/.test(o));
    assert.equal(chosen.length, 1, `${page}: one chain is selected`);
    assert.match(chosen[0]!, /value="sepolia"/, page);
    // The endpoints shown before anything is sent are the selected chain's.
    const notice = /<ul id="notice-endpoints">([\s\S]*?)<\/ul>/.exec(html)![1]!;
    assert.match(notice, /sepolia/, page);
    assert.doesNotMatch(notice, /base/, page);
    assert.match(html, /aria-describedby="seller-hint"/, page);
    assert.ok(html.includes(warning), `${page}: the warning`);
  }
});
