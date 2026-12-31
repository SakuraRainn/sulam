// The texts for operators and the level-2 checklist (docs/design/wiki.md):
// both languages say the same things, and their figures are the release's.

import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { test } from 'node:test';

const dir = new URL('../src/templates/', import.meta.url);
const read = (f: string) => readFileSync(new URL(f, dir), 'utf8');
const defaults = readFileSync(new URL('../../../release/defaults.toml', import.meta.url), 'utf8');
const value = (key: string): string => {
  const m = new RegExp(`^${key} = (.+)$`, 'm').exec(defaults);
  assert.ok(m, `release/defaults.toml has no ${key}`);
  return m[1]!;
};
const NAMES = ['use-policy', 'terms', 'legal-requests', 'audit-checklist'];

test('each text has its twin, with the same headings, items and blanks', () => {
  assert.deepEqual(readdirSync(dir).sort(), NAMES.flatMap((n) => [`${n}.md`, `${n}.zh.md`]).sort());
  const count = (s: string, re: RegExp) => [...s.matchAll(re)].length;
  for (const n of NAMES) {
    const [en, zh] = [read(`${n}.md`), read(`${n}.zh.md`)];
    for (const re of [/^#+ /gm, /^- /gm, /^\d+\. /gm, /^\|/gm]) assert.equal(count(en, re), count(zh, re), `${n}: ${re}`);
    // [BLANK] in English, 【空白】 in Chinese.
    assert.equal(count(en, /\[[A-Z0-9]/g), count(zh, /【/g), `${n}: blanks`);
    assert.doesNotMatch(en, /[\u4e00-\u9fff]/, n);
  }
  const ids = (s: string) => [...s.matchAll(/\*\*([A-E]\d)\./g)].map((m) => m[1]);
  assert.deepEqual(ids(read('audit-checklist.md')), ids(read('audit-checklist.zh.md')));
});

test('the figures are those of release/defaults.toml', () => {
  const days = Number(value('confirm_window_secs')) / 86_400;
  const hours = Number(value('delivery_window_secs')) / 3600;
  const levels = JSON.parse(value('refund_levels_percent')) as number[];
  const cap = value('cap_percent');
  const terms = read('terms.md');
  const zh = read('terms.zh.md');
  assert.ok(terms.includes(`Refund within ${days} days`) && zh.includes(`${days} 天内退款`));
  assert.ok(terms.includes(`[${hours} HOUR]`) && zh.includes(`【${hours} 小时】`));
  assert.ok(terms.includes(`up to ${cap}% of the plan`) && zh.includes(`流量的 ${cap}%`));
  const list = `${levels.slice(0, -1).join(', ')} or ${levels.at(-1)}%`;
  assert.ok(terms.includes(list), list);
  assert.ok(zh.includes(`${levels.slice(0, -1).join('、')} 或 ${levels.at(-1)}%`));
  assert.ok(terms.includes(`${Number(value('min_bps')) / 100}% of every released payment is donated to the upstream projects`));
  for (const f of ['audit-checklist.md', 'audit-checklist.zh.md']) {
    const c = read(f);
    for (const n of [value('connections_per_source'), value('syn_per_second'), value('syn_burst'), `${cap}%`, '25']) {
      assert.ok(c.includes(n), `${f}: ${n}`);
    }
  }
});

test('no-logs is only claimed, and the policy bans what the proposal lists', () => {
  for (const n of ['use-policy', 'terms', 'legal-requests']) {
    assert.match(read(`${n}.md`), /No-logs status: \*\*claimed\*\*/, n);
    assert.match(read(`${n}.zh.md`), /不记日志状态：\*\*自称\*\*/, n);
  }
  const en = read('use-policy.md').toLowerCase();
  for (const w of ['intrusion', 'denial-of-service', 'malware', 'spam', 'phishing and fraud', 'identity theft', 'ransomware', 'child sexual abuse', 'private communication', 'censorship', 'security research']) {
    assert.ok(en.includes(w), w);
  }
});
