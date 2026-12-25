// Renders the summary, the checks and the result into DOM nodes. Every
// value goes into text nodes and attribute values, never parsed as markup.
// Takes a minimal document so tests can render without a browser.

import { toChecksum } from '../core/fragment.ts';
import type { Preflight } from '../core/onchain.ts';
import { percent, type Plan } from '../core/plan.ts';
import { lineOf, notMaintainerText, reason, t, type Key, type Lang } from '../core/text.ts';

export interface MiniElement {
  setAttribute(name: string, value: string): void;
  append(...nodes: (MiniElement | string)[]): void;
}

export interface MiniDocument {
  createElement(tag: string): MiniElement;
}

export interface LineError {
  readonly field: 'donations' | 'coowners';
  readonly line: number;
  readonly code: string;
}

function maker(doc: MiniDocument) {
  return (tag: string, attrs: Record<string, string> = {}, ...kids: (MiniElement | string | null)[]): MiniElement => {
    const e = doc.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
    e.append(...kids.filter((k): k is MiniElement | string => k !== null));
    return e;
  };
}

const sum = (a: string) => {
  try {
    return toChecksum(a);
  } catch {
    return a;
  }
};

export function renderSummary(doc: MiniDocument, lang: Lang, plan: Plan, lineErrors: readonly LineError[]): MiniElement {
  const el = maker(doc);
  const w = (k: Key) => t(lang, k);
  const code = (s: string) => el('code', {}, s);
  const tokenText = plan.token ? [`${plan.token.symbol} `, code(sum(plan.input.token))] : [code(sum(plan.input.token)), ` (${w('tokenUnknown')})`];
  const rows = plan.rows.map((r) => el('tr', {},
    el('td', {}, code(sum(r.address))),
    el('td', {}, `${percent(r.shareBps)} (${r.shareBps})`),
    el('td', {},
      r.kind === 'donation' ? w('kindDonation') : w('kindCoOwner'),
      r.kind === 'donation' && r.maintainer ? ` · ${r.maintainer}` : null,
      r.kind === 'donation' && !r.maintainer ? el('span', { class: 'caution' }, ` · ${w('notMaintainer')}`) : null)));
  const problems = [
    ...lineErrors.map((e) => {
      const field = e.field === 'donations' ? w('donationsField') : w('coOwnersField');
      return lang === 'zh' ? `${field}，${lineOf(lang, e.line)}：${reason(lang, e.code)}` : `${field}, ${lineOf(lang, e.line)}: ${reason(lang, e.code)}`;
    }),
    ...plan.problems.flatMap((p) => (p === 'not-maintainer' && plan.chain
      ? plan.notMaintainer.map((a) => notMaintainerText(lang, plan.chain!.name[lang], sum(a)))
      : [reason(lang, p)])),
  ];
  return el('div', {},
    el('dl', {},
      el('dt', {}, w('chain')), el('dd', {}, plan.chain ? plan.chain.name[lang] : `${plan.input.chainId} (${reason(lang, 'unknown-chain')})`),
      el('dt', {}, w('token')), el('dd', {}, ...tokenText),
      el('dt', {}, w('donationTotal')), el('dd', {}, `${percent(plan.donationBps)} (${plan.donationBps})`),
      el('dt', {}, w('total')), el('dd', {}, `${percent(plan.totalBps)} (${plan.totalBps})`),
      el('dt', {}, w('address')), el('dd', {}, plan.predicted ? code(sum(plan.predicted)) : '—'),
      el('dt', {}, w('factory')), el('dd', {}, plan.setup ? code(sum(plan.setup.factory)) : '—')),
    plan.predicted ? el('p', { class: 'note' }, w('addressNote')) : null,
    el('table', {},
      el('thead', {}, el('tr', {}, el('th', {}, w('recipient')), el('th', {}, w('share')), el('th', {}, w('kind')))),
      el('tbody', {}, ...rows)),
    problems.length
      ? el('div', { class: 'callout' }, el('p', {}, el('strong', {}, w('notReady'))), el('ul', {}, ...problems.map((p) => el('li', {}, p))))
      : el('p', { class: 'ok' }, w('ready')));
}

export function renderChecks(doc: MiniDocument, lang: Lang, pf: Preflight): MiniElement {
  const el = maker(doc);
  const items = pf.checks.map((c) => el('li', { class: c.ok ? 'ok' : 'bad' },
    lang === 'zh'
      ? `${t(lang, `check-${c.id}` as Key)}：${c.ok ? t(lang, 'passed') : `${t(lang, 'failed')}（${reason(lang, c.reason ?? 'checks-failed')}）`}`
      : `${t(lang, `check-${c.id}` as Key)}: ${c.ok ? t(lang, 'passed') : `${t(lang, 'failed')} (${reason(lang, c.reason ?? 'checks-failed')})`}`));
  const at = pf.at ? el('p', { class: pf.at === 'other-code' ? 'bad' : 'ok' }, t(lang, `at-${pf.at}` as Key)) : null;
  return el('div', {}, el('ul', { class: 'checks' }, ...items), at);
}

export function renderCreated(doc: MiniDocument, lang: Lang, split: string, codeHash: string, tx: string): MiniElement {
  const el = maker(doc);
  return el('section', { class: 'verdict v-met' },
    el('h2', {}, t(lang, 'createdTitle')),
    el('dl', {},
      el('dt', {}, t(lang, 'address')), el('dd', {}, el('code', {}, sum(split))),
      el('dt', {}, t(lang, 'codeHash')), el('dd', {}, el('code', {}, codeHash)),
      el('dt', {}, t(lang, 'sent')), el('dd', {}, el('code', {}, tx))),
    el('p', {}, t(lang, 'installerNote')));
}
