// Tests 4 and 8 to 14: a full run against the synthetic chain of
// fixtures/chain.ts, through the real RPC layer with a fake fetch.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { TOPIC, addressTopic } from '../src/core/abi.ts';
import { duration, reportText } from '../src/core/text.ts';
import { exitCode, runCheck, toJson } from '../src/core/report.ts';
import { Rpc, getLogs } from '../src/core/rpc.ts';
import type { Report } from '../src/core/types.ts';
import { render, type MiniDocument, type MiniElement } from '../src/scripts/render.ts';
import { BUYER_ADDRESSES, FakeChain, K, SEPOLIA, USDC, goodSplit, shop } from './fixtures/chain.ts';

const EPS = ['https://a.example', 'https://b.example'];
const noSleep = async () => {};

async function run(c: FakeChain, patch?: Parameters<FakeChain['fetch']>[0], endpoints = EPS) {
  return runCheck({ chain: SEPOLIA, seller: K.seller!, from: 12_000_000, endpoints }, { fetchImpl: c.fetch(patch), sleep: noSleep });
}

/** A minimal DOM that serializes to HTML, escaping text and attributes. */
const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
class Node implements MiniElement {
  attrs: [string, string][] = [];
  kids: (Node | string)[] = [];
  readonly tag: string;
  constructor(tag: string) {
    this.tag = tag;
  }
  setAttribute(n: string, v: string) { this.attrs.push([n, v]); }
  append(...k: (MiniElement | string)[]) { this.kids.push(...(k as (Node | string)[])); }
  html(): string {
    const a = this.attrs.map(([n, v]) => ` ${n}="${esc(v)}"`).join('');
    return `<${this.tag}${a}>${this.kids.map((k) => (typeof k === 'string' ? esc(k) : k.html())).join('')}</${this.tag}>`;
  }
}
const miniDoc: MiniDocument = { createElement: (t) => new Node(t) };
const html = (r: Report, lang: 'en' | 'zh') => (render(miniDoc, lang, r) as Node).html();

/** Every form an address can take in text: with and without 0x, any case, and as a 32-byte topic. */
function forms(a: string): string[] {
  const hex = a.slice(2).toLowerCase();
  return [hex, `000000000000000000000000${hex}`];
}
function assertNoBuyer(where: string, text: string) {
  const low = text.toLowerCase();
  for (const b of BUYER_ADDRESSES) for (const f of forms(b)) assert.ok(!low.includes(f), `${where} contains a buyer address`);
}

test('test 4: a fake Opened from other code is ignored and counted', async () => {
  const { report } = await run(await shop());
  assert.equal(report.ignored, 1);
  assert.ok(!report.orders.some((o) => o.order.endsWith('fa4e0')));
});

test('test 9: totals, sums, rates and the "not from this shop’s orders" line', async () => {
  const { report } = await run(await shop());
  const T = report.totals;
  assert.deepEqual(
    [T.opened, T.ended, T.released, T.refundedInFull, T.partlyRefunded, T.open, T.inDispute],
    [5, 4, 2, 1, 1, 1, 0],
  );
  assert.equal(T.revenue, '13750000'); // 5 + 5 + 3.75 USDC from the orders
  assert.equal(T.refunds, '6250000'); // 5 × 100% + 5 × 25%
  assert.equal(T.refundRateByCount, 5000); // 2 of 4 ended orders
  assert.equal(T.refundRateByAmount, 3125); // 6.25 of 20
  const s = report.splits[0]!;
  assert.deepEqual(s.fromElsewhere, { count: 1, amount: '1000000' });
  assert.equal(s.fromOrders, '13750000');
  const ruled = report.orders.find((o) => o.phase === 'ruled')!;
  assert.equal(ruled.buyerBps, 2500);
  assert.equal(ruled.paidToSplit, '3750000');
  const refunded = report.orders.find((o) => o.phase === 'refunded')!;
  assert.equal(refunded.refundCause, 3);
  assert.match(reportText('en', report), /refunded in full \(the shop refunded\)/);
  assert.match(reportText('en', report), /not from this shop’s orders: 1 · 1 USDC/);
  // The maintainer is named only because the release record names its address.
  assert.equal(s.recipients.find((x) => x.donation)!.maintainer, 'Xray (XTLS)');
  assert.equal(s.recipients.find((x) => !x.donation)!.maintainer, null);
  // Newest first.
  assert.deepEqual(report.orders.map((o) => o.openedBlock), [...report.orders.map((o) => o.openedBlock)].sort((a, b) => b - a));
});

test('test 8: all pass is met (exit 0)', async () => {
  const { report } = await run(await shop());
  assert.equal(report.level1.verdict, 'met');
  assert.equal(exitCode(report), 0);
  assert.equal(report.noLogs, 'claimed');
  assert.equal(report.level2, 'not-read');
  assert.equal(report.level3, 'not-attested');
});

test('test 8: one failing order makes not met (exit 1), naming the order and the item', async () => {
  const c = await shop();
  c.addOrder({ address: '0x00000000000000000000000000000000000c0006', buyer: K.buyer!, buyerPayout: K.buyerPayout!, amount: 1n, block: 12_000_097, phase: 1, confirmWindow: 345600 });
  const { report } = await run(c);
  assert.equal(report.level1.verdict, 'not-met');
  assert.equal(exitCode(report), 1);
  const f = report.level1.failures.find((x) => x.item.status === 'fail')!;
  assert.equal(f.item.reason, 'window');
  assert.match(f.where, /^Sepolia · 0x00000000…0006$/);
});

test('test 8 and 7: one unreadable order (init through another contract) makes could not check (exit 2)', async () => {
  const c = await shop();
  c.addOrder({ address: '0x00000000000000000000000000000000000c0007', buyer: K.buyer!, buyerPayout: K.buyerPayout!, amount: 1n, block: 12_000_098, phase: 1, viaOther: true });
  const { report } = await run(c);
  const o = report.orders.find((x) => x.order.endsWith('c0007'))!;
  assert.deepEqual([o.level1.status, o.level1.reason], ['unknown', 'terms-not-readable']);
  assert.equal(report.level1.verdict, 'unknown');
  assert.equal(exitCode(report), 2);
});

test('test 7: a payout that is not a passing split fails the order', async () => {
  const c = await shop();
  c.addSplit({ ...goodSplit(K.split2!), code: '0x6001' });
  c.addOrder({ address: '0x00000000000000000000000000000000000c0008', buyer: K.buyer!, buyerPayout: K.buyerPayout!, amount: 1n, block: 12_000_098, phase: 1, payout: K.split2! });
  const { report } = await run(c);
  const o = report.orders.find((x) => x.order.endsWith('c0008'))!;
  assert.deepEqual([o.level1.status, o.level1.reason], ['fail', 'payout-not-split']);
  assert.equal(report.splits.find((s) => s.address === K.split2!.toLowerCase())!.l11.reason, 'code-hash');
});

test('the trial shape is decoded and its buyer share comes from its events', async () => {
  const c = new FakeChain();
  c.addSplit(goodSplit());
  c.addOrder({ address: K.order!, shape: 'trial', buyer: K.buyer!, buyerPayout: K.buyerPayout!, amount: 2_000_000n, block: 12_000_010, phase: 4, events: [{ ...{ topic: TOPIC.Refunded, data: `0x${'3'.padStart(64, '0')}` }, block: 12_000_011 }] });
  const { report } = await run(c);
  assert.equal(report.orders.length, 1);
  assert.equal(report.orders[0]!.shape, 'trial');
  assert.equal(report.orders[0]!.standard, 'trial');
  assert.equal(report.orders[0]!.buyerBps, 10000);
  assert.equal(report.orders[0]!.level1.status, 'pass');
});

test('orders on both Eravon contracts are read and named; only a listing on the current one is on sale', async () => {
  const c = new FakeChain();
  c.addSplit(goodSplit());
  const paid = { buyer: K.buyer!, buyerPayout: K.buyerPayout!, amount: 5_000_000n, phase: 5, buyerBps: 0 };
  c.addOrder({ ...paid, address: K.order!, block: 12_000_010, earlier: true });
  c.addOrder({ ...paid, address: K.order2!, block: 12_000_020 });
  await c.postListing({ block: 12_000_002, goods: 'Before the move', earlier: true });
  await c.postListing({ block: 12_000_003, goods: 'After the move' });
  const { report } = await run(c);
  assert.equal(report.ignored, 0);
  const at = new Map(report.orders.map((o) => [o.order.toLowerCase(), o]));
  assert.deepEqual([K.order!, K.order2!].map((a) => at.get(a.toLowerCase())?.standard), ['earlier', 'current']);
  assert.ok(report.orders.every((o) => o.buyerBps === 0 && o.level1.status === 'pass'));
  assert.deepEqual(report.plans.map((p) => p.goods), ['After the move']);
  assert.match(reportText('en', report), /on an earlier Eravon contract, which takes no new orders/);
  assert.match(reportText('zh', report), /在旧版 Eravon 合约上/);
});

test('test 10: revoked, expired and bad-hash listings are left out; another poster is not read', async () => {
  const { report, rpc } = await run(await shop());
  assert.deepEqual(report.plans.map((p) => p.goods), ['Monthly plan, 200 GB']);
  assert.equal(report.plans[0]!.level1.status, 'pass');
  // The order whose terms match the listing shows its goods line.
  assert.equal(report.orders.find((o) => o.order === K.order!.toLowerCase())!.goods, 'Monthly plan, 200 GB');
  // Posted is only ever asked with poster = the seller.
  for (const r of rpc.log.filter((x) => x.method === 'eth_getLogs')) {
    const f = (r.params as { topics: unknown[] }[])[0]!;
    if (f.topics[0] === TOPIC.Posted) assert.equal(f.topics[1], addressTopic(K.seller!));
  }
});

test('windows read as days, or as hours and minutes under a day, in both languages', async () => {
  assert.equal(duration('en', 259200), '3 days');
  assert.equal(duration('en', 86400), '1 day');
  assert.equal(duration('en', 7200), '2 h');
  assert.equal(duration('en', 5400), '1 h 30 min');
  assert.equal(duration('en', 108000), '1 day 6 h');
  assert.equal(duration('en', 1800), '30 min');
  assert.equal(duration('en', 45), '45 s');
  assert.equal(duration('zh', 259200), '3 天');
  assert.equal(duration('zh', 7200), '2 小时');
  assert.equal(duration('zh', 5400), '1 小时 30 分钟');
  const { report } = await run(await shop());
  report.plans[0]!.deliveryWindow = 7200;
  assert.match(reportText('en', report), /delivery window \/ refund window: 2 h \/ 3 days/);
  assert.match(reportText('zh', report), /交付期限 \/ 退款期限: 2 小时 \/ 3 天/);
  assert.match(html(report, 'en'), /delivery window \/ refund window: 2 h \/ 3 days/);
  assert.match(html(report, 'zh'), /交付期限 \/ 退款期限: 2 小时 \/ 3 天/);
  assert.doesNotMatch(html(report, 'en'), /0\.08/);
});

test('test 11 (G1): no buyer address in the report, the text, the HTML or any request', async () => {
  const { report, rpc } = await run(await shop());
  assertNoBuyer('report JSON', toJson(report));
  assertNoBuyer('CLI text (en)', reportText('en', report));
  assertNoBuyer('CLI text (zh)', reportText('zh', report));
  assertNoBuyer('HTML (en)', html(report, 'en'));
  assertNoBuyer('HTML (zh)', html(report, 'zh'));
  assertNoBuyer('request log', JSON.stringify(rpc.log));
  // The fixture's chain does hold the buyers, so the check can fail.
  assert.ok(BUYER_ADDRESSES.length >= 6);
  const c = await shop();
  assert.throws(() => assertNoBuyer('chain logs', JSON.stringify(c.logs)));
  assert.throws(() => assertNoBuyer('upper case', BUYER_ADDRESSES[0]!.toUpperCase()));
});

test('test 12: no request asks for a Transfer whose recipient is an order (the funding)', async () => {
  const { report, rpc } = await run(await shop());
  const orders = new Set(report.orders.map((o) => addressTopic(o.order)));
  for (const r of rpc.log.filter((x) => x.method === 'eth_getLogs')) {
    const f = (r.params as { topics: (string | string[] | null)[] }[])[0]!;
    const t0 = f.topics[0];
    const isTransfer = t0 === TOPIC.Transfer || (Array.isArray(t0) && t0.includes(TOPIC.Transfer));
    if (!isTransfer) continue;
    const t2 = f.topics[2];
    assert.ok(t2 && !Array.isArray(t2) && !orders.has(t2), 'a Transfer query names an order as recipient');
    assert.equal(f.topics[1] ?? null, null);
  }
  // And the buyer topic of Opened is never set in a query.
  for (const r of rpc.log.filter((x) => x.method === 'eth_getLogs')) {
    const f = (r.params as { topics: unknown[] }[])[0]!;
    if (f.topics[0] === TOPIC.Opened) assert.equal(f.topics.length, 3);
  }
});

test('test 13: three 429 answers move list reads to the next endpoint', async () => {
  const c = await shop();
  c.fail429 = 3;
  const { report, rpc } = await run(c, undefined, ['https://a.example', 'https://b.example', 'https://c.example']);
  assert.equal(report.endpoints.main, 'https://b.example');
  assert.equal(report.endpoints.crossCheck, 'https://c.example');
  assert.equal(report.level1.verdict, 'met');
  assert.ok(rpc.log.some((x) => x.url === 'https://a.example'));
});

test('a JSON-RPC rate-limit answer is backed off and retried like HTTP 429', async () => {
  const c = await shop();
  let limited = 2;
  const waits: number[] = [];
  const { report } = await runCheck({ chain: SEPOLIA, seller: K.seller!, from: 12_000_000, endpoints: EPS }, {
    sleep: async (ms) => { waits.push(ms); },
    fetchImpl: c.fetch((_m, _p, r) => (limited-- > 0 ? { error: { code: -32005, message: 'rate-limit exceeded' } } : r)),
  });
  assert.deepEqual(waits.slice(0, 2), [1000, 2000]);
  assert.equal(report.endpoints.main, EPS[0]);
  assert.equal(report.level1.verdict, 'met');
});

test('test 13: the second endpoint disagrees on donationBps: L1.2 could not check', async () => {
  const c = await shop();
  let main = true;
  const { report } = await runCheck(
    { chain: SEPOLIA, seller: K.seller!, from: 12_000_000, endpoints: EPS },
    {
      sleep: noSleep,
      fetchImpl: async (url, init) => {
        main = url === EPS[0];
        return c.fetch((method, params, r) => {
          const p = params[0] as { data?: string } | undefined;
          if (!main && method === 'eth_call' && p?.data === '0xccfdfd10') return { result: `0x${(301).toString(16).padStart(64, '0')}` };
          return r;
        })(url, init);
      },
    },
  );
  assert.deepEqual([report.splits[0]!.l12.status, report.splits[0]!.l12.reason], ['unknown', 'endpoints-disagree']);
  assert.equal(report.level1.verdict, 'unknown');
});

test('one endpoint only: the level-1 items cannot be cross-checked', async () => {
  const { report } = await run(await shop(), undefined, ['https://a.example']);
  assert.equal(report.splits[0]!.l11.reason, 'no-cross-check');
  assert.equal(report.level1.verdict, 'unknown');
});

test('a chain whose release anchor is not found: could not check, never met', async () => {
  const c = await shop();
  const base = (await import('../src/core/chains.ts')).chainByKey('base')!;
  const { report } = await runCheck({ chain: base, seller: K.seller!, from: 12_000_000, endpoints: EPS }, { fetchImpl: c.fetch(), sleep: noSleep });
  assert.equal(report.release.reason, 'anchor-not-found');
  assert.equal(report.level1.verdict, 'unknown');
});

test('test 14: an endpoint that refuses ranges above 2,000 blocks still yields every log, once', async () => {
  const c = await shop();
  for (let i = 0; i < 40; i++) c.transfer(K.stranger!, K.split!, 1n, 12_000_000 + i * 2_499);
  c.maxRange = 2_000;
  const rpc = new Rpc(EPS, { fetchImpl: c.fetch(), sleep: noSleep });
  const logs = await getLogs(rpc, { address: USDC, topics: [TOPIC.Transfer, null, addressTopic(K.split!)] }, 12_000_000, c.head);
  const want = c.logs.filter((l) => l.topics[0] === TOPIC.Transfer && l.topics[2] === addressTopic(K.split!));
  assert.equal(logs.length, want.length);
  assert.equal(new Set(logs.map((l) => `${l.transactionHash}:${l.logIndex}`)).size, logs.length);
  // After a refusal the span never grows past what the endpoint took.
  const before = rpc.log.length;
  await getLogs(rpc, { address: USDC, topics: [TOPIC.Transfer] }, 12_000_000, 12_000_000 + 99_999);
  const spans = rpc.log.slice(before).map((r) => {
    const f = (r.params as { fromBlock: string; toBlock: string }[])[0]!;
    return Number(BigInt(f.toBlock)) - Number(BigInt(f.fromBlock)) + 1;
  });
  const refused = spans.filter((n) => n > 2_000).length;
  assert.ok(refused <= 3, `refused spans asked ${refused} times`);
  // A whole run under the same limit gives the same report as without it.
  const limited = await run(c);
  c.maxRange = Infinity;
  const free = await run(c);
  assert.equal(toJson(limited.report), toJson(free.report));
});

test('an endpoint that refuses eth_getLogs without an address: list reads move to the next one', async () => {
  const c = await shop();
  const { report, rpc } = await run(c, undefined, EPS);
  const refusing = await runCheck({ chain: SEPOLIA, seller: K.seller!, from: 12_000_000, endpoints: EPS }, {
    sleep: noSleep,
    fetchImpl: async (url, init) => c.fetch((method, params, r) => {
      const f = params[0] as { address?: unknown };
      if (url === EPS[0] && method === 'eth_getLogs' && f.address === undefined) return { error: { code: -32600, message: 'Please specify an address' } };
      return r;
    })(url, init),
  });
  assert.equal(refusing.report.endpoints.main, EPS[1]);
  assert.equal(refusing.report.orders.length, report.orders.length);
  // The first endpoint still answers the views, so it serves as the cross-check.
  assert.equal(refusing.report.endpoints.crossCheck, EPS[0]);
  assert.equal(refusing.report.level1.verdict, 'met');
  void rpc;
});

test('JSON-RPC batches: used where taken, one at a time where refused', async () => {
  const a = await run(await shop());
  assert.equal(a.rpc.endpoints[0]!.batches, true);
  const c = await shop();
  c.noBatch = true;
  const b = await run(c);
  assert.equal(b.rpc.endpoints[0]!.batches, false);
  assert.equal(toJson(a.report), toJson(b.report));
});

test('endpoints: only https, or http to this machine', () => {
  for (const ok of ['https://x.example', 'http://127.0.0.1:8545', 'http://localhost:8545', 'http://[::1]:8545']) assert.doesNotThrow(() => new Rpc([ok]));
  for (const bad of ['http://x.example', 'ftp://x', 'https://u:p@x.example', 'http://10.0.0.1', 'javascript:alert(1)']) assert.throws(() => new Rpc([bad]));
});

test('every request is a credential-free, referrer-free, uncached POST with one header', async () => {
  const c = await shop();
  const inits: unknown[] = [];
  await runCheck({ chain: SEPOLIA, seller: K.seller!, from: 12_000_000, endpoints: EPS }, {
    sleep: noSleep,
    fetchImpl: async (url, init) => {
      inits.push(init);
      return c.fetch()(url, init);
    },
  });
  for (const i of inits as Record<string, unknown>[]) {
    assert.equal(i.method, 'POST');
    assert.equal(i.credentials, 'omit');
    assert.equal(i.referrerPolicy, 'no-referrer');
    assert.equal(i.cache, 'no-store');
    assert.deepEqual(i.headers, { 'content-type': 'application/json' });
  }
});
