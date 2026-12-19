// The split creation proof (docs/design/split.md#proving-a-split): the CREATE
// address, the creation code sulam-check holds, and each way a creation is
// not proved, on the synthetic chain of fixtures/chain.ts.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { exitCode, runCheck } from '../src/core/report.ts';
import type { FetchLike } from '../src/core/rpc.ts';
import { constructorArgs, createAddress, type SplitViews } from '../src/core/split.ts';
import { SPLIT_INITCODE } from '../src/core/split-initcode.ts';
import { FakeChain, K, SEPOLIA, XRAY, goodSplit, shop } from './fixtures/chain.ts';

const EPS = ['https://a.example', 'https://b.example'];

async function run(c: FakeChain, patch?: Parameters<FakeChain['fetch']>[0]) {
  return runCheck({ chain: SEPOLIA, seller: K.seller!, from: 12_000_000, endpoints: EPS }, { fetchImpl: c.fetch(patch), sleep: async () => {} });
}

test('createAddress matches cast compute-address', () => {
  // `cast compute-address --nonce <n> <seller>`, foundry from nix develop.
  const want: [number, string][] = [
    [0, '0xAF855e9f97a4Aa6128255a9fEE792fddD7869bCE'],
    [1, '0xB74D1612E6956a125c3EE3221F291a17838b5114'],
    [127, '0x793905658223A3Dad8718Fc458e7bd0d7fAAA384'],
    [128, '0x5a8e665c5BC770e3498E4A280Fa8aA8FF4A14722'],
    [255, '0xb521E4B65d6020b7D13381F3115369788d7CE94f'],
    [256, '0xdfB3446B8c7702e665ee1e2a2a01a094296441aC'],
    [70000, '0x22134221cCfc44292026dd65d684721f3CE14918'],
  ];
  for (const [n, a] of want) assert.equal(createAddress(K.seller!, BigInt(n)), a.toLowerCase(), `nonce ${n}`);
});

test('the creation code is the installer’s sulam-split creation code', () => {
  const asset = readFileSync(new URL('../../../server/installer/assets/sulam-split.initcode.hex', import.meta.url), 'utf8').trim();
  assert.equal(SPLIT_INITCODE.toLowerCase(), (asset.startsWith('0x') ? asset : `0x${asset}`).toLowerCase());
});

/** The shop with its split created as `creation` says. */
async function shopWith(creation: Parameters<FakeChain['addSplit']>[0]['creation']) {
  const c = await shop();
  c.addSplit({ ...goodSplit(), creation });
  return c;
}
const l11 = (r: Awaited<ReturnType<typeof run>>['report']) => [r.splits[0]!.l11.status, r.splits[0]!.l11.reason ?? null];

test('a split created plainly with these shares, found before the first order, passes L1.1', async () => {
  const { report } = await run(await shop());
  assert.deepEqual(l11(report), ['pass', null]);
  assert.equal(report.level1.verdict, 'met');
});

test('no creation found: L1.1 could not check, never met', async () => {
  const { report } = await run(await shopWith(null));
  assert.deepEqual(l11(report), ['unknown', 'creation-not-found']);
  assert.equal(report.level1.verdict, 'unknown');
  assert.equal(exitCode(report), 2);
});

test('creations that are not proved fail L1.1: through a contract, bytes after the arguments, other shares, other address, other nonce, reverted, two transactions', async () => {
  const views = (contributor: string): SplitViews => ({
    codeHash: '', token: SEPOLIA.tokens[0]!.address, donationBps: 300,
    donation: [{ address: XRAY, shareBps: 300 }], contributors: [{ address: contributor, shareBps: 9700 }],
  });
  const cases = [
    { to: K.stranger! },
    { input: `${SPLIT_INITCODE}${constructorArgs(views(K.other!)).slice(2)}00` },
    { input: `${SPLIT_INITCODE}${constructorArgs(views(K.stranger!)).slice(2)}` },
    { contractAddress: K.split2!.toLowerCase() },
    { nonce: 5 },
    { status: '0x0' },
    { twoTxs: true },
  ];
  for (const creation of cases) {
    const { report } = await run(await shopWith(creation));
    assert.deepEqual(l11(report), ['fail', 'creation-not-proved'], JSON.stringify(Object.keys(creation)));
    assert.equal(report.level1.verdict, 'not-met');
  }
});

test('the second endpoint gives another creation input: L1.1 could not check', async () => {
  const c = await shop();
  let second = false;
  const fetchImpl: FetchLike = async (url, init) => {
    second = url === EPS[1];
    return c.fetch((method, _params, r) => {
      if (second && method === 'eth_getTransactionByHash' && r.result) return { result: { ...(r.result as object), input: `${SPLIT_INITCODE}00` } };
      return r;
    })(url, init);
  };
  const { report } = await runCheck({ chain: SEPOLIA, seller: K.seller!, from: 12_000_000, endpoints: EPS }, { fetchImpl, sleep: async () => {} });
  assert.deepEqual(l11(report), ['unknown', 'endpoints-disagree']);
  assert.equal(report.level1.verdict, 'unknown');
});
