// The built page (docs/design/split-factory.md#the-split-page, docs/design/site.md):
// both languages, CSP and no-referrer, only same-site scripts and styles,
// no inline code, nothing from a third party, the noscript line, and two
// builds giving the same bytes.

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { after, test } from 'node:test';
import { PREFERRED } from '../../check/test/fixtures/words.ts';

const app = fileURLToPath(new URL('..', import.meta.url));
const astro = join(app, 'node_modules', '.bin', 'astro');
// Inside the app: Astro moves files by rename, which fails across file systems.
mkdirSync(join(app, '.test-build'), { recursive: true });
const work = mkdtempSync(join(app, '.test-build', 'run-'));
after(() => rmSync(work, { recursive: true, force: true }));

function build(name: string): string {
  const out = join(work, name);
  // The same base as in the Pages workflow for a project site.
  execFileSync(astro, ['build', '--outDir', out], {
    cwd: app,
    env: { ...process.env, BASE_PATH: '/sulam/split', SITE_URL: 'https://example.github.io', ASTRO_TELEMETRY_DISABLED: '1' },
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

test('the page builds in English and Chinese, links each other, with CSP, no-referrer, the noscript line, no inline or remote code', () => {
  for (const [page, other, lang] of [['index.html', '/sulam/split/zh/', 'en'], ['zh/index.html', '/sulam/split/', 'zh-Hans']] as const) {
    const html = readFileSync(join(first, page), 'utf8');
    assert.match(html, new RegExp(`<html lang="${lang}">`), page);
    assert.ok(html.includes(`href="${other}"`), `${page}: no link to the other language`);
    assert.match(html, /<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src https: http:\/\/127\.0\.0\.1:\* http:\/\/localhost:\*; base-uri 'none'; form-action 'none'">/, page);
    assert.match(html, /<meta name="referrer" content="no-referrer">/, page);
    assert.match(html, /<noscript><p class="callout">[^<]*JavaScript[^<]*<\/p><\/noscript>/, page);
    let scripts = 0;
    for (const m of html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)) {
      scripts++;
      assert.match(m[1]!, /src="\/sulam\/split\/_assets\/[^"]+\.js"/, `${page}: a script that is not a same-site file`);
      assert.equal(m[2]!.trim(), '', `${page}: inline script`);
    }
    assert.equal(scripts, 1, page);
    for (const m of html.matchAll(/<link\b[^>]*href="([^"]+)"/g)) assert.match(m[1]!, /^\/sulam\/split\//, `${page}: link off the site`);
    assert.doesNotMatch(html, /<style\b|\sstyle="/, `${page}: inline style`);
    assert.doesNotMatch(html, /@font-face|fonts\.googleapis|https?:\/\/(?!example\.github\.io)[^"'\s<]*\.(js|css|woff2?)/, `${page}: remote asset`);
    assert.doesNotMatch(html, PREFERRED, page);
    for (const id of ['f-chain', 'f-token', 'f-donations', 'f-coowners', 'f-rpc', 'b-check', 'b-create']) assert.ok(html.includes(`id="${id}"`), `${page}: ${id}`);
    // Nothing that asks for a key.
    assert.doesNotMatch(html, /type="password"|private key"|name="(key|seed|mnemonic)/i, page);
  }
  for (const [f] of tree(first)) {
    if (f.endsWith('.css')) assert.doesNotMatch(readFileSync(join(first, f), 'utf8'), /@import|@font-face|url\(\s*["']?https?:/, f);
    if (f.endsWith('.js')) {
      const js = readFileSync(join(first, f), 'utf8');
      assert.doesNotMatch(js, /\/home\/|\/nix\/store\//, `${f}: a build path`);
      assert.doesNotMatch(js, /localStorage|sessionStorage|indexedDB|document\.cookie/, f);
    }
  }
});

test('two builds give the same bytes', () => {
  const second = build('b');
  const a = tree(first);
  const b = tree(second);
  assert.deepEqual([...a.keys()].sort(), [...b.keys()].sort());
  for (const [f, h] of a) assert.equal(b.get(f), h, f);
});
