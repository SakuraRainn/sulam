// Tests 1 and 2 (docs/design/check.md#dependencies): the decoder against
// vectors made with Foundry's `cast` (test/vectors/make.ts), and every topic
// and selector against `cast sig-event` / `cast sig`.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { AbiError, SEL, SIG, T, TOPIC, decode, encode, hexToBytes } from '../src/core/abi.ts';
import { decodeAggregate3, decodeInit, decodeStage, decodeStatus, encodeAggregate3 } from '../src/core/eravon.ts';

const vec = (f: string) => JSON.parse(readFileSync(new URL(`./vectors/${f}`, import.meta.url), 'utf8'));
const topics = vec('topics.json') as Record<string, string>;
const abi = vec('abi.json');
const lc = (s: string) => s.toLowerCase();

test('topics and selectors equal cast', () => {
  const events = new Set(Object.keys(TOPIC));
  for (const [k, sig] of Object.entries(SIG)) {
    const mine = events.has(k) ? TOPIC[k as keyof typeof TOPIC] : SEL[k as keyof typeof SEL];
    assert.equal(mine, topics[sig], sig);
  }
  // The values of the build spec, computed with cast.
  assert.equal(TOPIC.Opened, '0x134d4fbd3d49f10c4ceaf0151ac322e34cf9bbb86390fba208bb02246c3022d7');
  assert.equal(TOPIC.Posted, '0xca08031897382908b25024f5c37159ed851efd7da524f9c97c2c18aded6a0c50');
  assert.equal(SEL.stage, '0xc040e6b8');
  assert.equal(SEL.status, '0x200d2ed2');
});

test('init calldata: named judge with 2 rungs, guild with 5 rungs, and the trial shape', () => {
  assert.equal(abi.init.length, 3);
  for (const v of abi.init) {
    const t = decodeInit(v.calldata, v.shape);
    assert.equal(lc(t.sellerKey), lc(v.expect.sellerKey), v.name);
    assert.equal(lc(t.judge), lc(v.expect.judge), v.name);
    assert.equal(lc(t.guild), lc(v.expect.guild), v.name);
    assert.equal(lc(t.sellerPayout), lc(v.expect.sellerPayout), v.name);
    assert.equal(lc(t.token), lc(v.expect.token), v.name);
    assert.equal(t.amount.toString(), v.expect.amount, v.name);
    assert.equal(t.deliveryWindow, v.expect.deliveryWindow, v.name);
    assert.equal(t.confirmWindow, v.expect.confirmWindow, v.name);
    assert.deepEqual(t.ladder, v.expect.ladder, v.name);
    assert.equal(t.termsHash, v.expect.termsHash, v.name);
    // The decoded object has no field beyond the seller's side.
    assert.deepEqual(Object.keys(t).sort(), ['amount', 'confirmWindow', 'deliveryWindow', 'guild', 'judge', 'ladder', 'sellerKey', 'sellerPayout', 'termsHash', 'token']);
  }
});

test('init of one shape is refused as the other', () => {
  const cur = abi.init.find((v: { shape: string }) => v.shape === 'current');
  assert.throws(() => decodeInit(cur.calldata, 'trial'), AbiError);
});

test('stage(), status() and the trial status()', () => {
  const s = decodeStage(abi.stage.data);
  assert.equal(s.ended, true);
  assert.equal(s.buyerBps, 2500);
  assert.equal(lc(s.judge), lc(abi.stage.expect.judge));
  assert.equal(s.salt, abi.stage.expect.salt);
  assert.ok(!(Object.values(s) as unknown[]).includes(null));
  assert.deepEqual(decodeStatus(abi.status.data, 'current'), { phase: 'released', claimedAt: 1700000000 });
  assert.deepEqual(decodeStatus(abi.statusTrial.data, 'trial'), { phase: 'released', claimedAt: 1700000000 });
  assert.throws(() => decodeStatus(abi.status.data, 'trial'), AbiError);
});

test('Multicall3: our aggregate3 call equals cast, and its answer decodes', () => {
  const mine = encodeAggregate3(abi.aggregate3Call.targets.map((t: string, i: number) => ({ target: t, data: abi.aggregate3Call.calls[i] })));
  assert.equal(mine, abi.aggregate3Call.data);
  assert.deepEqual(decodeAggregate3(abi.aggregate3Return.data), abi.aggregate3Return.expect);
});

test('split views, Opened data and Posted data', () => {
  const [a, s] = decode([T.array(T.address), T.array(T.uint(256))], abi.splitViews.data) as [string[], bigint[]];
  assert.deepEqual(a.map(lc), abi.splitViews.expect.addresses.map(lc));
  assert.deepEqual(s.map(Number), abi.splitViews.expect.shares);
  const [j, amt, th] = decode([T.address, T.uint(256), T.bytes32], abi.opened.data);
  assert.equal(lc(j as string), lc(abi.opened.expect.judge));
  assert.equal((amt as bigint).toString(), abi.opened.expect.amount);
  assert.equal(th, abi.opened.expect.termsHash);
  const [doc] = decode([T.bytes], abi.posted.data);
  assert.equal(new TextDecoder().decode(hexToBytes(doc as string)), abi.posted.expect);
});

test('the encoder gives the same bytes as cast', () => {
  assert.equal(encode([T.array(T.address), T.array(T.uint(256))], [abi.splitViews.expect.addresses, [300n, 200n]]), abi.splitViews.data);
});

test('malformed input is refused: short, bad offset, offset out of range, bad words', () => {
  const v = abi.init[0].calldata as string;
  assert.throws(() => decodeInit(v.slice(0, 200), 'current'), AbiError); // short
  // The first argument's offset (word 0 after the selector) pointed past the end.
  const far = `${v.slice(0, 10)}${'f'.repeat(64)}${v.slice(74)}`;
  assert.throws(() => decodeInit(far, 'current'), AbiError);
  // An offset that lands inside the data but on garbage.
  const off = `${v.slice(0, 10)}${(32).toString(16).padStart(64, '0')}${v.slice(74)}`;
  assert.throws(() => decodeInit(off, 'current'), AbiError);
  // Words out of range: an address with high bits, a bool of 2, a uint16 of 70000.
  assert.throws(() => decode([T.address], `0x${'1'.repeat(64)}`), AbiError);
  assert.throws(() => decode([T.bool], `0x${'2'.padStart(64, '0')}`), AbiError);
  assert.throws(() => decode([T.uint(16)], `0x${(70000).toString(16).padStart(64, '0')}`), AbiError);
  // A bytes whose length runs past the end, and an array too long for the data.
  assert.throws(() => decode([T.bytes], `0x${'20'.padStart(64, '0')}${'ff'.padStart(64, '0')}`), AbiError);
  assert.throws(() => decode([T.array(T.address)], `0x${'20'.padStart(64, '0')}${'05'.padStart(64, '0')}`), AbiError);
  assert.throws(() => hexToBytes('0x123'), AbiError);
  assert.throws(() => decodeStage('0x'), AbiError);
});

test('Eravon’s proxy runtime (prefix ‖ logic ‖ suffix) hashes to the proxy code hashes chains.ts lists', async () => {
  const { keccakHex } = await import('../src/core/abi.ts');
  const { CHAINS } = await import('../src/core/chains.ts');
  const { proxyCode } = await import('./fixtures/chain.ts');
  for (const c of CHAINS) for (const r of c.eravon) assert.equal(keccakHex(hexToBytes(proxyCode(r.logic))), r.proxyCodeHash, `${c.key} ${r.shape}`);
});
