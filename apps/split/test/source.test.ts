// What the page's source may not contain or do.

import assert from 'node:assert/strict';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { PREFERRED } from '../../check/test/fixtures/words.ts';
import { REASONS, W } from '../src/core/text.ts';

const src = fileURLToPath(new URL('../src/', import.meta.url));

function files(dir: string): string[] {
  return readdirSync(dir).flatMap((f) => {
    const p = join(dir, f);
    return statSync(p).isDirectory() ? files(p) : [p];
  });
}

test('no innerHTML, no eval, nothing kept in cookies, local storage or IndexedDB, no fetch of its own', () => {
  for (const f of files(src)) {
    const s = readFileSync(f, 'utf8');
    for (const bad of ['innerHTML', 'outerHTML', 'insertAdjacentHTML', 'document.write', 'localStorage', 'sessionStorage', 'indexedDB', 'document.cookie', 'eval(', 'fetch(', 'XMLHttpRequest', 'WebSocket']) {
      assert.ok(!s.includes(bad), `${f} uses ${bad}`);
    }
  }
});

test('the only wallet and node methods are reads, the account request, the chain switch and one eth_sendTransaction', () => {
  const allowed = new Set([
    'eth_chainId', 'eth_requestAccounts', 'wallet_switchEthereumChain', 'eth_sendTransaction',
    'eth_getCode', 'eth_call', 'eth_getTransactionReceipt',
  ]);
  for (const f of files(src)) {
    const s = readFileSync(f, 'utf8');
    for (const m of s.matchAll(/'((?:eth|wallet|personal|net)_[A-Za-z0-9]+)'/g)) assert.ok(allowed.has(m[1]!), `${f}: ${m[1]}`);
    assert.doesNotMatch(s, /eth_sign|personal_sign|signTypedData|eth_signTransaction|wallet_addEthereumChain|walletconnect/i, f);
    assert.ok((s.match(/'eth_sendTransaction'/g) ?? []).length <= (f.endsWith('onchain.ts') ? 1 : 0), `${f}: eth_sendTransaction`);
  }
});

test('every word has English and Chinese, and none calls a judge or guild recommended, official or Sulam’s', () => {
  for (const [k, v] of [...Object.entries(W), ...Object.entries(REASONS)]) {
    assert.ok(v.en.trim() && v.zh.trim(), k);
    assert.doesNotMatch(v.en, PREFERRED, k);
    assert.doesNotMatch(v.zh, PREFERRED, k);
  }
  // A bare "no logs" claim never appears (AGENTS.md "Do not" 7).
  for (const f of files(src)) assert.doesNotMatch(readFileSync(f, 'utf8'), /no[- ]logs/i, f);
});
