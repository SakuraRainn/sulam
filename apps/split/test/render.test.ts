// The summary, the checks and the result as DOM nodes, through a minimal
// document: values go into text only.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { makePlan } from '../src/core/plan.ts';
import { renderChecks, renderCreated, renderSummary, type MiniDocument, type MiniElement } from '../src/scripts/render.ts';
import { GOOD, MAINTAINER, OTHER, XRAY, testLookup } from './fixtures.ts';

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
