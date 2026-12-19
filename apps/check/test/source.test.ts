// Tests 0 and 15: what the source and the words may not contain.

import assert from 'node:assert/strict';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { W, reportText } from '../src/core/text.ts';
import { runCheck } from '../src/core/report.ts';
import { K, SEPOLIA, shop } from './fixtures/chain.ts';
import { PREFERRED } from './fixtures/words.ts';

const src = fileURLToPath(new URL('../src/', import.meta.url));

function files(dir: string): string[] {
  return readdirSync(dir).flatMap((f) => {
    const p = join(dir, f);
    return statSync(p).isDirectory() ? files(p) : [p];
  });
}


test('test 0: no word in the page or the CLI calls a judge or guild recommended, official or Sulam’s', async () => {
  for (const [k, v] of Object.entries(W)) {
    assert.doesNotMatch(v.en, PREFERRED, k);
    assert.doesNotMatch(v.zh, PREFERRED, k);
  }
  const { report } = await runCheck({ chain: SEPOLIA, seller: K.seller!, from: 12_000_000, endpoints: ['https://a.example', 'https://b.example'] }, { fetchImpl: (await shop()).fetch(), sleep: async () => {} });
  assert.doesNotMatch(reportText('en', report), PREFERRED);
  assert.doesNotMatch(reportText('zh', report), PREFERRED);
  // The page's own markup, without comments.
  for (const f of files(src).filter((p) => p.endsWith('.astro'))) {
    const markup = readFileSync(f, 'utf8').replace(/\/\/.*$/gm, '').replace(/<!--[\s\S]*?-->/g, '');
    assert.doesNotMatch(markup, PREFERRED, f);
  }
});

test('test 15: fetch( appears only in src/core/rpc.ts', () => {
  for (const f of files(src)) {
    if (f.endsWith(join('core', 'rpc.ts'))) continue;
    assert.ok(!readFileSync(f, 'utf8').includes('fetch('), `${f} calls fetch`);
  }
});

test('no innerHTML, and nothing kept in cookies, local storage or IndexedDB', () => {
  for (const f of files(src)) {
    const s = readFileSync(f, 'utf8');
    for (const bad of ['innerHTML', 'outerHTML', 'insertAdjacentHTML', 'document.write', 'localStorage', 'sessionStorage', 'indexedDB', 'document.cookie', 'eval(']) {
      assert.ok(!s.includes(bad), `${f} uses ${bad}`);
    }
  }
});
