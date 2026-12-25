// The summary, the checks and the result as DOM nodes, through a minimal
// document: values go into text only.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { makePlan } from '../src/core/plan.ts';
import { renderChecks, renderCreated, renderSummary, type MiniDocument, type MiniElement } from '../src/scripts/render.ts';
import { BASE, GOOD, MAINTAINER, OTHER, XRAY, testLookup, testSetup } from './fixtures.ts';

class El implements MiniElement {
  attrs = new Map<string, string>();
  kids: (El | string)[] = [];
  readonly tag: string;
  constructor(tag: string) { this.tag = tag; }
  setAttribute(n: string, v: string) { this.attrs.set(n, v); }
  append(...nodes: (MiniElement | string)[]) { this.kids.push(...(nodes as (El | string)[])); }
  text(): string { return this.kids.map((k) => (typeof k === 'string' ? k : k.text())).join(''); }
}
const doc: MiniDocument = { createElement: (t) => new El(t) };

test('the summary shows the chain, token, each recipient with share and kind, totals and the address', () => {
  const en = (renderSummary(doc, 'en', makePlan(GOOD, testLookup()), []) as El).text();
  for (const s of ['Sepolia', 'USDC', XRAY, OTHER, '3% (300)', '97% (9700)', 'donation · Xray (XTLS)', 'co-owner', '100% (10000)', '0x73E738210B3875244f21dd8b5ddEb9DAb443e418', 'The shares follow the rules']) {
    assert.ok(en.includes(s), s);
  }
  const zh = (renderSummary(doc, 'zh', makePlan({ ...GOOD, donation: [{ address: MAINTAINER, shareBps: 200 }], contributors: [{ address: OTHER, shareBps: 9800 }] }, testLookup()), [{ field: 'coowners', line: 2, code: 'bad-share' }]) as El).text();
  for (const s of ['尚不能发送', '捐赠至少 300 基点', '共有人，第 2 行：有份额不是', '不是发布记录中的维护者地址']) assert.ok(zh.includes(s), s);
});

test('checks and the created split', () => {
  const t = (renderChecks(doc, 'en', { checks: [{ id: 'reader-chain', ok: true }, { id: 'factory-code', ok: false, reason: 'factory-absent' }], at: null, canSend: false }) as El).text();
  assert.ok(t.includes('The chain read is the split’s chain: passed'));
  assert.ok(t.includes('failed (no code at the factory’s address'));
  const c = (renderCreated(doc, 'zh', XRAY.toLowerCase(), '0xcd26', `0x${'ab'.repeat(32)}`) as El).text();
  assert.ok(c.includes('分账合约已创建') && c.includes(XRAY) && c.includes('安装程序会自己找到'));
});

test('Chinese checks use Chinese punctuation', () => {
  const t = (renderChecks(doc, 'zh', { checks: [{ id: 'predict', ok: false, reason: 'predict-differs' }], at: null, canSend: false }) as El).text();
  assert.equal(t, '分账工厂的 predict 给出同一个地址：未通过（分账工厂的 predict 给出了另一个地址）');
});

test('off Sepolia, the not-maintainer problem names the chain and the address, in English and Chinese', () => {
  const lookup = (c: { key: string }) => (c.key === 'base'
    ? { ok: true as const, setup: testSetup({ maintainers: [{ address: XRAY, name: 'Xray (XTLS)' }] }) }
    : { ok: false as const, reason: 'no-release-recorded' as const });
  const p = makePlan({ ...GOOD, chainId: BASE.id, token: BASE.tokens[0]!.address, donation: [{ address: MAINTAINER, shareBps: 300 }] }, lookup);
  const en = (renderSummary(doc, 'en', p, []) as El).text();
  assert.ok(en.includes(`On Base, every donation recipient must be a maintainer the release lists (sulam-check L1.2). ${MAINTAINER} is not one.`), en);
  assert.ok(en.includes('Not ready to send'));
  const zh = (renderSummary(doc, 'zh', p, []) as El).text();
  assert.ok(zh.includes(`在 Base 上，每个捐赠对象都必须是发布记录列出的维护者（sulam-check L1.2）。${MAINTAINER} 不是。`), zh);
  // On Sepolia: the row warning only, no blocking problem.
  const sep = (renderSummary(doc, 'en', makePlan({ ...GOOD, donation: [{ address: MAINTAINER, shareBps: 300 }], contributors: [{ address: OTHER, shareBps: 9700 }] }, testLookup()), []) as El).text();
  assert.ok(sep.includes('not a maintainer address in the release record') && !sep.includes('Not ready to send'), sep);
});
