// Tests 5 to 8: L1.1, L1.2, L1.3 and the verdict, on their rules alone
// (docs/design/check.md#what-level-1-checks).

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chainByKey } from '../src/core/chains.ts';
import { checkL11, checkL12, checkL13, crossChecked, verdict, type SplitEvidence } from '../src/core/level1.ts';
import { releaseFor } from '../src/core/release.ts';
import { sameViews, type SplitViews } from '../src/core/split.ts';
import type { Item } from '../src/core/types.ts';
import { K, LADDER2, LADDER5, USDC, XRAY } from './fixtures/chain.ts';

const sepolia = chainByKey('sepolia')!;
const base = chainByKey('base')!;
const rel = releaseFor(sepolia);
const HASH = '0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab';

const views = (over: Partial<SplitViews> = {}): SplitViews => ({
  codeHash: HASH, token: USDC, donationBps: 300, donation: [{ address: XRAY, shareBps: 300 }],
  contributors: [{ address: K.other!, shareBps: 9700 }], ...over,
});
const read = (v: SplitViews): SplitEvidence => ({ kind: 'read', views: v });
const st = (i: Item) => [i.status, i.reason ?? null];

test('L1.1: the released code hash with a proved creation passes, another fails, an unrecorded chain could not check', () => {
  const proved = { ok: true as const, tx: `0x${'11'.repeat(32)}` };
  assert.deepEqual(st(checkL11(read(views()), rel, proved)), ['pass', null]);
  assert.deepEqual(st(checkL11(read(views({ codeHash: `0x${'00'.repeat(32)}` })), rel, proved)), ['fail', 'code-hash']);
  assert.deepEqual(st(checkL11({ kind: 'failed', reason: 'no-code' }, rel, null)), ['fail', 'no-code']);
  assert.deepEqual(st(checkL11(read(views()), releaseFor(base), proved)), ['unknown', 'no-release-recorded']);
});

test('L1.1: the code hash alone is not enough (docs/design/split.md#proving-a-split)', () => {
  assert.deepEqual(st(checkL11(read(views()), rel, null)), ['unknown', 'creation-not-found']);
  assert.deepEqual(st(checkL11(read(views()), rel, { ok: false, status: 'fail', reason: 'creation-not-proved' })), ['fail', 'creation-not-proved']);
  assert.deepEqual(st(checkL11(read(views()), rel, { ok: false, status: 'unknown', reason: 'endpoints-disagree' })), ['unknown', 'endpoints-disagree']);
});

test('L1.2: 300 to the Xray address passes', () => {
  assert.deepEqual(st(checkL12(read(views()), rel, sepolia, USDC)), ['pass', null]);
});

test('L1.2 fails: 299; not a maintainer; the wrong token; a token G4 does not allow; shares not whole; duplicates; bps not the sum', () => {
  const f = (v: SplitViews, token = USDC) => st(checkL12(read(v), rel, sepolia, token));
  assert.deepEqual(f(views({ donationBps: 299, donation: [{ address: XRAY, shareBps: 299 }], contributors: [{ address: K.other!, shareBps: 9701 }] })), ['fail', 'donation-low']);
  assert.deepEqual(f(views({ donation: [{ address: K.maintainer!, shareBps: 300 }] })), ['fail', 'not-maintainer']);
  assert.deepEqual(f(views(), sepolia.tokens[1]!.address), ['fail', 'token-mismatch']);
  assert.deepEqual(f(views({ token: '0xfFf9976782d46CC05630D1f6eBAb18b2324d6B14' }), '0xfFf9976782d46CC05630D1f6eBAb18b2324d6B14'), ['fail', 'token-not-allowed']);
  assert.deepEqual(f(views({ contributors: [{ address: K.other!, shareBps: 9600 }] })), ['fail', 'shares-not-whole']);
  assert.deepEqual(f(views({ contributors: [{ address: K.other!, shareBps: 4850 }, { address: K.other!, shareBps: 4850 }] })), ['fail', 'duplicate']);
  assert.deepEqual(f(views({ donationBps: 500 })), ['fail', 'donation-sum']);
});

test('L1.2 could not check: a view reverted, the endpoints disagree, no second endpoint', () => {
  const reverted = crossChecked({ ok: false, reason: 'view-reverted' }, { ok: true, views: views() }, sameViews);
  assert.deepEqual(st(checkL12(reverted, rel, sepolia, USDC)), ['unknown', 'view-reverted']);
  const disagree = crossChecked({ ok: true, views: views() }, { ok: true, views: views({ donationBps: 301 }) }, sameViews);
  assert.deepEqual(st(checkL12(disagree, rel, sepolia, USDC)), ['unknown', 'endpoints-disagree']);
  const alone = crossChecked({ ok: true, views: views() }, null, sameViews);
  assert.deepEqual(st(checkL12(alone, rel, sepolia, USDC)), ['unknown', 'no-cross-check']);
  // Same answers in a different letter case agree.
  const agree = crossChecked({ ok: true, views: views() }, { ok: true, views: views({ token: USDC.toLowerCase() }) }, sameViews);
  assert.equal(agree.kind, 'read');
});

test('L1.3', () => {
  const passing = (): readonly [Item, Item] => [{ id: 'L1.1', status: 'pass' }, { id: 'L1.2', status: 'pass' }];
  const terms = (over = {}) => ({ confirmWindow: 259200, ladder: LADDER2, sellerPayout: K.split!, token: USDC, ...over });
  const f = (tm: ReturnType<typeof terms> | null, items: (s: string) => readonly [Item, Item] | undefined = passing) => st(checkL13(tm, rel, USDC, items));
  assert.deepEqual(f(terms()), ['pass', null]);
  assert.deepEqual(f(terms({ ladder: LADDER5 })), ['pass', null]);
  assert.deepEqual(f(terms({ confirmWindow: 259199 })), ['fail', 'window']);
  assert.deepEqual(f(terms({ confirmWindow: 345600 })), ['fail', 'window']);
  assert.deepEqual(f(terms({ ladder: [{ buyerBps: 0, sellerBps: 10000, feeBearer: 0 }, { buyerBps: 9000, sellerBps: 1000, feeBearer: 1 }] })), ['fail', 'last-rung']);
  assert.deepEqual(f(terms({ token: sepolia.tokens[1]!.address })), ['fail', 'token-not-shop']);
  assert.deepEqual(f(terms(), () => [{ id: 'L1.1', status: 'fail', reason: 'code-hash' }, { id: 'L1.2', status: 'pass' }]), ['fail', 'payout-not-split']);
  assert.deepEqual(f(terms(), () => [{ id: 'L1.1', status: 'pass' }, { id: 'L1.2', status: 'unknown', reason: 'read-failed' }]), ['unknown', 'payout-not-checked']);
  assert.deepEqual(f(null), ['unknown', 'terms-not-readable']);
  assert.deepEqual(st(checkL13(terms(), releaseFor(base), USDC, passing)), ['unknown', 'no-release-recorded']);
});

test('the verdict: one failure is not met, one unread is could not check, all pass is met, nothing read is could not check', () => {
  const p: Item = { id: 'L1.3', status: 'pass' };
  const u: Item = { id: 'L1.3', status: 'unknown', reason: 'terms-not-readable' };
  const x: Item = { id: 'L1.3', status: 'fail', reason: 'window' };
  assert.equal(verdict([p, p, x]), 'not-met');
  assert.equal(verdict([p, u, x]), 'not-met');
  assert.equal(verdict([p, u, p]), 'unknown');
  assert.equal(verdict([p, p]), 'met');
  assert.equal(verdict([]), 'unknown');
});
