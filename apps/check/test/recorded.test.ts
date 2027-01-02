// The recorded releases (docs/design/check.md, "What it needs from the
// release record"): a release counts only with its anchor on two endpoints.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { addressTopic, eventTopic, hexToBytes, keccakHex } from '../src/core/abi.ts';
import { ZIKARON_REGISTRY, chainByKey } from '../src/core/chains.ts';
import { FACTORY_ADDRESS } from '../src/core/factory.ts';
import { RECORDED, RELEASE_KEYS, type RecordedRelease } from '../src/core/recorded.ts';
import { anchorEndpoints, readRelease, releaseFor, type Records } from '../src/core/release.ts';
import type { FetchLike } from '../src/core/rpc.ts';
import { SPLIT_INITCODE } from '../src/core/split-initcode.ts';
import { reason } from '../src/core/text.ts';

const base = chainByKey('base')!;
const sepolia = releaseFor(chainByKey('sepolia')!);
assert.ok(sepolia.ok);
const KEY = `0x${'ab'.repeat(20)}`;

function recorded(over: Partial<RecordedRelease> = {}): RecordedRelease {
  return {
    version: '9.9.9', manifestSha256: '11'.repeat(32), entryId: `0x${'cd'.repeat(32)}`, anchoredBy: KEY, block: 27_000_000,
    withdrawn: false,
    splitCodeHash: sepolia.ok ? sepolia.release.splitCodeHashes[0]! : '',
    splitInitcodeKeccak: keccakHex(hexToBytes(SPLIT_INITCODE)),
    splitFactory: FACTORY_ADDRESS, minDonationBps: 300, confirmWindow: 259_200, lastRungBuyerBps: 10_000,
    chains: { base: { tokens: base.tokens.map((t) => t.address), maintainers: [{ address: `0x${'01'.repeat(20)}`, name: 'M' }], eravonProxyCodeHashes: base.eravon.map((r) => r.proxyCodeHash) } },
    ...over,
  };
}
const records = (...releases: RecordedRelease[]): Records => ({ releases, keys: [KEY] });
const log = (r: RecordedRelease, over = {}) => ({
  address: ZIKARON_REGISTRY, topics: [eventTopic('Anchored(address,bytes32)'), addressTopic(r.anchoredBy), r.entryId],
  data: '0x', blockNumber: `0x${r.block.toString(16)}`, transactionHash: `0x${'22'.repeat(32)}`, logIndex: '0x0', ...over,
});

/** One answer per endpoint, in anchorEndpoints' order: logs, or null for a node that is down. */
function chain(answers: readonly (readonly unknown[] | null)[], seen: string[] = []) {
  const urls = chainByKey('mainnet')!.endpoints;
  const fetchImpl: FetchLike = async (url, init) => {
    seen.push(url);
    const { id, method } = JSON.parse(init.body) as { id: number; method: string };
    assert.equal(method, 'eth_getLogs');
    const logs = answers[urls.indexOf(url)];
    if (!logs) return { status: 503, text: async () => '' };
    return { status: 200, text: async () => JSON.stringify({ jsonrpc: '2.0', id, result: logs }) };
  };
  return { fetchImpl, sleep: async () => {} };
}
const why = async (r: Records, answers: readonly (readonly unknown[] | null)[]) => {
  const l = await readRelease(base, chain(answers), r);
  return l.ok ? 'ok' : l.reason;
};

test('a release anchored on both endpoints is the one Base is judged by', async () => {
  const r = recorded();
  const seen: string[] = [];
  const l = await readRelease(base, chain([[log(r)], [log(r)]], seen), records(r));
  assert.ok(l.ok);
  assert.equal(l.release.kind, 'zikaron');
  assert.match(l.release.label.en, /9\.9\.9/);
  assert.deepEqual(l.release.maintainers.map((m) => m.name), ['M']);
  assert.deepEqual([...seen].sort(), [...anchorEndpoints(base, records(r))].sort(), 'asks only the endpoints the notice lists');
});

test('without the anchor on both endpoints there is no release', async () => {
  const r = recorded();
  const one = records(r);
  assert.equal(await why(one, [[], []]), 'anchor-not-found');
  assert.equal(await why(one, [[log(r)], []]), 'anchor-unread');
  assert.equal(await why(one, [[log(r)], null]), 'anchor-unread');
  // An endpoint that ignores the filter.
  const other = [log(recorded({ entryId: `0x${'ee'.repeat(32)}` }))];
  assert.equal(await why(one, [other, other]), 'anchor-not-found');
  const elsewhere = [log(r, { address: `0x${'09'.repeat(20)}` })];
  assert.equal(await why(one, [elsewhere, elsewhere]), 'anchor-not-found');
});

test('withdrawn releases, other keys, other split code and other chains do not count', async () => {
  const yes = (r: RecordedRelease) => [[log(r)], [log(r)]];
  const w = recorded({ withdrawn: true });
  assert.equal(await why(records(w), yes(w)), 'release-withdrawn');
  assert.deepEqual(anchorEndpoints(base, records(w)), []);
  const k = recorded({ anchoredBy: `0x${'0c'.repeat(20)}` });
  assert.equal(await why(records(k), yes(k)), 'no-release-recorded');
  const s = recorded({ splitInitcodeKeccak: `0x${'00'.repeat(32)}` });
  assert.equal(await why(records(s), yes(s)), 'no-release-recorded');
  const l = await readRelease(chainByKey('op-mainnet')!, chain([[], []]), records(recorded()));
  assert.ok(!l.ok && l.reason === 'no-release-recorded');
});

test('two live releases are both accepted, a withdrawn one is left out', async () => {
  const a = recorded({ version: '1.0.0' });
  const b = recorded({ version: '1.1.0', entryId: `0x${'ce'.repeat(32)}`, splitCodeHash: `0x${'0f'.repeat(32)}`, minDonationBps: 400 });
  const logs = [log(a), log(b)];
  const l = await readRelease(base, chain([logs, logs]), records(a, b, recorded({ version: '1.0.1', withdrawn: true })));
  assert.ok(l.ok);
  assert.equal(l.release.splitCodeHashes.length, 2);
  assert.equal(l.release.minDonationBps, 400);
  assert.match(l.release.label.en, /1\.0\.0, 1\.1\.0/);
  assert.doesNotMatch(l.release.label.en, /1\.0\.1/);
});

test('this build: 0.1.0 is the release each mainnet chain is judged by, once its anchor is read', async () => {
  const r = RECORDED.find((x) => x.version === '0.1.0');
  assert.ok(r);
  for (const key of ['base', 'op-mainnet', 'mainnet'] as const) {
    const c = chainByKey(key)!;
    assert.equal(anchorEndpoints(c).length, 2, key);
    const l = await readRelease(c, chain([[log(r)], [log(r)]]));
    assert.ok(l.ok, key);
    assert.match(l.release.label.en, /0\.1\.0/, key);
    assert.deepEqual(l.release.splitFactories, [FACTORY_ADDRESS], key);
    const none = await readRelease(c, chain([[], []]));
    assert.ok(!none.ok && none.reason === 'anchor-not-found', key);
  }
});

test('what is built in is well formed, and every reason has words', () => {
  for (const k of RELEASE_KEYS) assert.match(k, /^0x[0-9a-f]{40}$/);
  for (const r of RECORDED) {
    assert.match(r.entryId, /^0x[0-9a-f]{64}$/);
    assert.ok(RELEASE_KEYS.includes(r.anchoredBy), `${r.version}: anchored by a key of the root`);
  }
  for (const c of ['release-withdrawn', 'anchor-unread', 'anchor-not-found']) {
    assert.ok(reason('en', c) && reason('zh', c), c);
  }
});
