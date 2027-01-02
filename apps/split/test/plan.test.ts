// The checks made in the page before any read (src/core/plan.ts), and the
// split's address against a fixed vector.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { makePlan, percent, setupFor, MAX_RECIPIENTS } from '../src/core/plan.ts';
import { BASE, GOOD, MAINTAINER, OTHER, SEPOLIA, STRANGER, USDC, XRAY, testLookup, testSetup } from './fixtures.ts';
import { hexToBytes, keccakHex } from '../../check/src/core/abi.ts';
import { FACTORY_ADDRESS, FACTORY_CODE_HASH } from '../../check/src/core/factory.ts';
import { chainByKey } from '../../check/src/core/chains.ts';
import type { RecordedRelease } from '../../check/src/core/recorded.ts';
import { SPLIT_INITCODE } from '../../check/src/core/split-initcode.ts';

const plan = (over: Partial<typeof GOOD> = {}) => makePlan({ ...GOOD, ...over }, testLookup());
const addr = (n: number) => `0x${n.toString(16).padStart(40, '0')}`;

test('the good plan has no problem and the address cast gives', () => {
  const p = plan();
  assert.deepEqual(p.problems, []);
  // cast create2 with the test factory 0x…0fac70, salt keccak256(args) and
  // keccak256(initcode ‖ args); see apps/check/test/factory.test.ts.
  assert.equal(p.predicted, '0x73E738210B3875244f21dd8b5ddEb9DAb443e418'.toLowerCase());
  assert.equal(p.donationBps, 300);
  assert.equal(p.totalBps, 10_000);
  assert.equal(p.token?.symbol, 'USDC');
  assert.deepEqual(p.rows.map((r) => [r.kind, r.maintainer]), [['donation', 'Xray (XTLS)'], ['co-owner', null]]);
  assert.deepEqual(p.notMaintainer, []);
  const two = plan({
    donation: [{ address: XRAY, shareBps: 300 }, { address: MAINTAINER, shareBps: 200 }],
    contributors: [{ address: OTHER, shareBps: 6000 }, { address: STRANGER, shareBps: 3500 }],
  });
  assert.equal(two.predicted, '0x57fa6853F59F95E5467bB9B90794148E06234E60'.toLowerCase());
  assert.deepEqual(two.notMaintainer, [MAINTAINER], 'shown, not refused: L1.2 would fail');
  assert.deepEqual(two.problems, []);
});

test('share rules: sum 10000, donation at least 300, at most 32, no duplicate, no zero address or share, not the token', () => {
  const cases: [Partial<typeof GOOD>, string][] = [
    [{ contributors: [{ address: OTHER, shareBps: 9600 }] }, 'shares-not-whole'],
    [{ donation: [{ address: XRAY, shareBps: 299 }], contributors: [{ address: OTHER, shareBps: 9701 }] }, 'donation-low'],
    [{ donation: [] , contributors: [{ address: OTHER, shareBps: 10000 }] }, 'no-donation'],
    [{ contributors: [{ address: XRAY, shareBps: 9700 }] }, 'duplicate'],
    [{ contributors: [{ address: XRAY.toLowerCase(), shareBps: 9700 }] }, 'duplicate'],
    [{ contributors: [{ address: addr(0), shareBps: 9700 }] }, 'zero-address'],
    [{ contributors: [{ address: OTHER, shareBps: 0 }, { address: STRANGER, shareBps: 9700 }] }, 'zero-share'],
    [{ contributors: [{ address: USDC, shareBps: 9700 }] }, 'token-recipient'],
    [{ token: addr(0x70c) }, 'unknown-token'],
    [{ token: BASE.tokens[0]!.address }, 'unknown-token'],
    [{ chainId: 5 }, 'unknown-chain'],
  ];
  for (const [over, want] of cases) assert.ok(plan(over).problems.includes(want as never), `${want}: ${JSON.stringify(plan(over).problems)}`);
  const many = Array.from({ length: MAX_RECIPIENTS }, (_, i) => ({ address: addr(i + 1), shareBps: i ? 300 : 10_000 - 300 * (MAX_RECIPIENTS - 1) }));
  assert.deepEqual(plan({ donation: many.slice(0, 1), contributors: many.slice(1) }).problems, [], '32 is allowed');
  assert.ok(plan({ donation: many.slice(0, 1), contributors: [...many.slice(1), { address: addr(99), shareBps: 1 }] }).problems.includes('too-many'));
  assert.equal(MAX_RECIPIENTS, 32, 'SulamSplit.MAX_RECIPIENTS');
  // Unknown token: no address is predicted, nothing can be sent.
  assert.equal(plan({ token: addr(0x70c) }).predicted, null);
});

test('this build: a split can be planned on Sepolia, and with release 0.1.0 on each mainnet chain', () => {
  const s = setupFor(SEPOLIA);
  assert.ok(s.ok);
  assert.equal(s.setup.factory, FACTORY_ADDRESS);
  assert.equal(s.setup.factoryCodeHash, FACTORY_CODE_HASH);
  const p = makePlan(GOOD);
  assert.ok(!p.problems.includes('factory-not-recorded'));
  assert.ok(p.predicted);
  for (const key of ['base', 'op-mainnet', 'mainnet']) {
    const c = chainByKey(key)!;
    const on = setupFor(c);
    assert.ok(on.ok, key);
    assert.equal(on.setup.factory, FACTORY_ADDRESS, key);
    const q = makePlan({ ...GOOD, chainId: c.id, token: c.tokens[0]!.address });
    assert.deepEqual(q.problems, [], key);
    assert.ok(q.predicted, key);
    assert.deepEqual(setupFor(c, { releases: [], keys: [] }), { ok: false, reason: 'no-release-recorded' }, key);
  }
});

test('off Sepolia, the recorded release built into the page is what a split is made with', () => {
  const KEY = `0x${'ab'.repeat(20)}`;
  const recorded = (over: Partial<RecordedRelease> = {}): RecordedRelease => ({
    version: '9.9.9', manifestSha256: '11'.repeat(32), entryId: `0x${'cd'.repeat(32)}`, anchoredBy: KEY, block: 1, withdrawn: false,
    splitCodeHash: `0x${'ef'.repeat(32)}`, splitInitcodeKeccak: keccakHex(hexToBytes(SPLIT_INITCODE)), splitFactory: FACTORY_ADDRESS,
    minDonationBps: 400, confirmWindow: 259_200, lastRungBuyerBps: 10_000,
    chains: { base: { tokens: [BASE.tokens[0]!.address], maintainers: [{ address: XRAY, name: 'Xray (XTLS)' }], eravonProxyCodeHashes: [] } },
    ...over,
  });
  const on = (...releases: RecordedRelease[]) => setupFor(BASE, { releases, keys: [KEY] });
  const s = on(recorded());
  assert.ok(s.ok);
  assert.equal(s.setup.minDonationBps, 400);
  assert.deepEqual(s.setup.splitCodeHashes, [`0x${'ef'.repeat(32)}`]);
  const make = (bps: number) => makePlan({
    chainId: BASE.id, token: BASE.tokens[0]!.address,
    donation: [{ address: XRAY, shareBps: bps }], contributors: [{ address: OTHER, shareBps: 10_000 - bps }],
  }, () => s);
  assert.deepEqual(make(400).problems, []);
  assert.ok(make(400).predicted);
  assert.deepEqual(make(300).problems, ['donation-low']);

  const why = (r: RecordedRelease) => { const l = on(r); return l.ok ? 'ok' : l.reason; };
  assert.equal(why(recorded({ withdrawn: true })), 'release-withdrawn');
  assert.equal(why(recorded({ anchoredBy: `0x${'01'.repeat(20)}` })), 'no-release-recorded', 'not a key of the root');
  assert.equal(why(recorded({ splitInitcodeKeccak: `0x${'00'.repeat(32)}` })), 'no-release-recorded', 'another sulam-split');
  assert.equal(why(recorded({ chains: {} })), 'no-release-recorded', 'not for this chain');
  assert.equal(why(recorded({ splitFactory: OTHER })), 'factory-not-recorded');
});

test('percent', () => {
  assert.deepEqual([300, 250, 1, 10_000, 9_705, 0].map(percent), ['3%', '2.5%', '0.01%', '100%', '97.05%', '0%']);
});

test('off Sepolia, a donation to an address the release does not list blocks sending; on Sepolia it is a warning only', () => {
  // A Base release that lists Xray, on a test setup.
  const baseLookup = (c: { key: string }) => (c.key === 'base'
    ? { ok: true as const, setup: testSetup({ maintainers: [{ address: XRAY, name: 'Xray (XTLS)' }] }) }
    : { ok: false as const, reason: 'no-release-recorded' as const });
  const onBase = (donation: typeof GOOD.donation) =>
    makePlan({ ...GOOD, chainId: BASE.id, token: BASE.tokens[0]!.address, donation }, baseLookup);

  const unlisted = onBase([{ address: MAINTAINER, shareBps: 300 }]);
  assert.deepEqual(unlisted.problems, ['not-maintainer']);
  assert.deepEqual(unlisted.notMaintainer, [MAINTAINER]);

  const listed = onBase([{ address: XRAY, shareBps: 300 }]);
  assert.deepEqual(listed.problems, []);
  assert.deepEqual(listed.notMaintainer, []);

  const mixed = onBase([{ address: XRAY, shareBps: 300 }, { address: STRANGER, shareBps: 100 }]);
  assert.ok(mixed.problems.includes('not-maintainer'));

  const sepolia = plan({ donation: [{ address: MAINTAINER, shareBps: 300 }] });
  assert.deepEqual(sepolia.problems, [], 'Sepolia: not a problem');
  assert.deepEqual(sepolia.notMaintainer, [MAINTAINER], 'Sepolia: still shown as a warning');
});
