// The reads before sending, the one call and the proof after it
// (src/core/onchain.ts), on the fake chain of fixtures.ts.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createCalldata } from '../../check/src/core/factory.ts';
import { ensureChain, preflight, rpcReader, sendCreate, waitForSplit } from '../src/core/onchain.ts';
import { makePlan } from '../src/core/plan.ts';
import { BASE, FakeNode, GOOD, MAINTAINER, OTHER, SENDER, SPLIT_CODE, XRAY, testLookup, testSetup } from './fixtures.ts';

const plan = makePlan(GOOD, testLookup());
const ids = (pf: Awaited<ReturnType<typeof preflight>>) => pf.checks.map((c) => [c.id, c.ok, c.reason ?? null]);
const noSleep = { sleep: async () => {} };

test('all checks pass on the right chain with the recorded factory and an empty address', async () => {
  const node = new FakeNode();
  const pf = await preflight(node.reader(), plan);
  assert.deepEqual(ids(pf), [['reader-chain', true, null], ['factory-code', true, null], ['predict', true, null], ['address', true, null]]);
  assert.equal(pf.at, 'free');
  assert.equal(pf.canSend, true);
});

test('a reader on the wrong chain is refused, and nothing more is read', async () => {
  const node = new FakeNode();
  node.chainId = BASE.id;
  const pf = await preflight(node.reader(), plan);
  assert.deepEqual(ids(pf), [['reader-chain', false, 'wrong-chain']]);
  assert.equal(pf.canSend, false);
  assert.equal(node.log.length, 1);
});

test('wrong factory code, no factory, or another predict answer is refused', async () => {
  const other = new FakeNode();
  other.code.set('0x00000000000000000000000000000000000fac70', '0x6080604052fac8');
  assert.deepEqual(ids(await preflight(other.reader(), plan)).at(-1), ['factory-code', false, 'factory-code-differs']);
  const none = new FakeNode();
  none.code.delete('0x00000000000000000000000000000000000fac70');
  assert.deepEqual(ids(await preflight(none.reader(), plan)).at(-1), ['factory-code', false, 'factory-absent']);
  const lies = new FakeNode();
  lies.predictOverride = OTHER;
  const pf = await preflight(lies.reader(), plan);
  assert.deepEqual(ids(pf).at(-1), ['predict', false, 'predict-differs']);
  assert.equal(pf.canSend, false);
});

test('a split already there and proved: "already created", nothing to send; other code there: refused', async () => {
  const node = new FakeNode();
  node.addSplit(GOOD);
  const pf = await preflight(node.reader(), plan);
  assert.equal(pf.at, 'created');
  assert.equal(pf.canSend, false);
  assert.deepEqual(ids(pf).at(-1), ['address', true, null]);

  const odd = new FakeNode();
  odd.addSplit(GOOD, `${SPLIT_CODE}00`);
  const pf2 = await preflight(odd.reader(), plan);
  assert.equal(pf2.at, 'other-code');
  assert.deepEqual(ids(pf2).at(-1), ['address', false, 'other-code']);
  // The released code, but shares that do not give this address.
  const wrong = new FakeNode();
  wrong.addSplit({ ...GOOD, contributors: [{ address: XRAY, shareBps: 9700 }] }, SPLIT_CODE, plan.predicted!);
  assert.equal((await preflight(wrong.reader(), plan)).at, 'other-code');
});

test('a failed read fails its check', async () => {
  const node = new FakeNode();
  const read = node.reader();
  const pf = await preflight(async (m, p) => {
    if (m === 'eth_getCode') throw new Error('down');
    return read(m, p);
  }, plan);
  assert.deepEqual(ids(pf).at(-1), ['factory-code', false, 'read-failed']);
});

test('a plan with problems reads nothing and cannot send', async () => {
  const node = new FakeNode();
  const bad = makePlan({ ...GOOD, donation: [{ address: XRAY, shareBps: 200 }], contributors: [{ address: OTHER, shareBps: 9800 }] }, testLookup());
  const pf = await preflight(node.reader(), bad);
  assert.equal(pf.canSend, false);
  assert.equal(node.log.length, 0);
  const sent = await sendCreate(node.provider(), bad, null);
  assert.deepEqual(sent, { ok: false, reason: 'plan-not-ready' });
  assert.equal(node.log.length, 0, 'not even the wallet is asked');
});

test('sending: connects, checks again, sends create(…) to the factory with the encoded shares, then proves the split', async () => {
  const node = new FakeNode();
  node.minePolls = 3;
  const sent = await sendCreate(node.provider(), plan, null);
  assert.ok(sent.ok, JSON.stringify(sent));
  assert.equal(sent.from, SENDER);
  const tx = node.sent();
  assert.equal(tx.length, 1);
  assert.deepEqual(tx[0]!.params, [{ from: SENDER, to: '0x00000000000000000000000000000000000fac70', data: createCalldata(GOOD) }]);
  // No key, no signing method, no value: only these methods reach the wallet.
  assert.deepEqual([...new Set(node.log.map((l) => l.method))].sort(),
    ['eth_call', 'eth_chainId', 'eth_getCode', 'eth_requestAccounts', 'eth_sendTransaction'].sort());
  const done = await waitForSplit(node.reader(), sent.tx, plan, noSleep);
  assert.deepEqual(done, { ok: true, split: plan.predicted, codeHash: '0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab' });
});

test('the wallet on another chain is asked to switch; refused or unknown: nothing is sent', async () => {
  const node = new FakeNode();
  node.walletChainId = BASE.id;
  const sent = await sendCreate(node.provider(), plan, null);
  assert.ok(sent.ok);
  assert.deepEqual(node.log.find((l) => l.method === 'wallet_switchEthereumChain')!.params, [{ chainId: '0xaa36a7' }]);

  for (const [setup, want] of [
    [(n: FakeNode) => { n.switchError = { code: 4001 }; }, 'wallet-chain-refused'],
    [(n: FakeNode) => { n.switchError = { code: 4902 }; }, 'wallet-chain-unknown'],
    [(n: FakeNode) => { n.switchWorks = false; }, 'wallet-chain-still-wrong'],
  ] as const) {
    const n = new FakeNode();
    n.walletChainId = BASE.id;
    setup(n);
    assert.deepEqual(await sendCreate(n.provider(), plan, null), { ok: false, reason: want });
    assert.equal(n.sent().length, 0, want);
  }
  const ok = new FakeNode();
  assert.deepEqual(await ensureChain(ok.provider(), plan.chain!.id), { ok: true });
  assert.equal(ok.log.length, 1, 'no switch when already there');
});

test('the checks run again right before sending: wrong factory code at that moment sends nothing', async () => {
  const node = new FakeNode();
  node.code.set('0x00000000000000000000000000000000000fac70', '0x00');
  const sent = await sendCreate(node.provider(), plan, null);
  assert.equal(sent.ok, false);
  assert.equal(!sent.ok && sent.reason, 'factory-code-differs');
  assert.equal(node.sent().length, 0);
  // Already created: nothing is sent either.
  const there = new FakeNode();
  there.addSplit(GOOD);
  assert.deepEqual((await sendCreate(there.provider(), plan, null) as { reason: string }).reason, 'already-created');
  assert.equal(there.sent().length, 0);
});

test('reads through a typed RPC: its chain is checked, not the wallet’s', async () => {
  const node = new FakeNode();
  node.chainId = BASE.id; // the RPC the operator typed is on Base
  const sent = await sendCreate(node.provider(), plan, node.reader());
  assert.equal(!sent.ok && sent.reason, 'wrong-chain');
  assert.equal(node.sent().length, 0);
  assert.throws(() => rpcReader('http://example.org'), /endpoint-refused/);
  assert.throws(() => rpcReader('https://user:pw@example.org'), /endpoint-refused/);
  rpcReader('http://127.0.0.1:8545');
});

test('wallet refusals and a reverted transaction', async () => {
  const node = new FakeNode();
  node.sendRefused = true;
  assert.deepEqual(await sendCreate(node.provider(), plan, null), { ok: false, reason: 'wallet-refused' });
  const none = new FakeNode();
  none.accounts = [];
  assert.deepEqual(await sendCreate(none.provider(), plan, null), { ok: false, reason: 'no-account' });
  const reverts = new FakeNode();
  reverts.txStatus = '0x0';
  const sent = await sendCreate(reverts.provider(), plan, null);
  assert.ok(sent.ok);
  assert.deepEqual(await waitForSplit(reverts.reader(), sent.tx, plan, noSleep), { ok: false, reason: 'tx-failed' });
  const slow = new FakeNode();
  slow.minePolls = 1000;
  const s2 = await sendCreate(slow.provider(), plan, null);
  assert.ok(s2.ok);
  assert.deepEqual(await waitForSplit(slow.reader(), s2.tx, plan, { ...noSleep, tries: 5 }), { ok: false, reason: 'timeout' });
});

test('off Sepolia, an unlisted donation recipient: nothing is read or sent', async () => {
  const lookup = (c: { key: string }) => (c.key === 'base'
    ? { ok: true as const, setup: testSetup({ maintainers: [{ address: XRAY, name: 'Xray (XTLS)' }] }) }
    : { ok: false as const, reason: 'no-release-recorded' as const });
  const p = makePlan({ ...GOOD, chainId: BASE.id, token: BASE.tokens[0]!.address, donation: [{ address: MAINTAINER, shareBps: 300 }] }, lookup);
  const node = new FakeNode();
  node.chainId = BASE.id;
  node.walletChainId = BASE.id;
  assert.deepEqual(await sendCreate(node.provider(), p, null), { ok: false, reason: 'plan-not-ready' });
  assert.equal(node.log.length, 0);
});
