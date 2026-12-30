// Renders a Report into DOM nodes. Chain data only ever goes into text
// nodes and attribute values, never parsed as markup (docs/design/check.md,
// "What the page shows"). Takes a minimal document so tests can render
// without a browser.

import {
  STANDARD, date, duration, itemText, money, rate, reason, stateText, t, verdictText, type Key, type Lang,
} from '../core/text.ts';
import type { Report } from '../core/types.ts';

export interface MiniElement {
  setAttribute(name: string, value: string): void;
  append(...nodes: (MiniElement | string)[]): void;
}

export interface MiniDocument {
  createElement(tag: string): MiniElement;
}

export function render(doc: MiniDocument, lang: Lang, r: Report): MiniElement {
  const el = (tag: string, attrs: Record<string, string> = {}, ...kids: (MiniElement | string | null)[]): MiniElement => {
    const e = doc.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
    e.append(...kids.filter((k): k is MiniElement | string => k !== null));
    return e;
  };
  const w = (k: Key) => t(lang, k);
  const sym = r.tokenSymbol;
  const code = (s: string) => el('code', {}, s);

  // Conformance panel.
  const panel = el('section', { class: `verdict v-${r.level1.verdict}`, 'aria-labelledby': 'h-conf' },
    el('h2', { id: 'h-conf' }, w('conformance')),
    el('p', { class: 'big' }, verdictText(lang, r.level1.verdict), r.level1.reason ? ` (${reason(lang, r.level1.reason)})` : null),
    r.level1.failures.length
      ? el('ul', {}, ...r.level1.failures.map((f) => el('li', {}, code(f.where), ` ${itemText(lang, f.item)}`)))
      : null,
    el('ul', { class: 'levels' },
      el('li', {}, w('level2')),
      el('li', {}, w('level3')),
      el('li', {}, el('strong', {}, w('noLogs')))),
    el('p', { class: 'note' }, w('evidence')),
    el('dl', {},
      el('dt', {}, w('scanned')), el('dd', {}, `${r.range.from}–${r.range.to}`, r.range.hinted ? ` · ${w('hinted')}` : ''),
      el('dt', {}, w('endpointsUsed')), el('dd', {}, code(r.endpoints.main), r.endpoints.crossCheck ? ` · ${w('crossCheck')} ` : '', r.endpoints.crossCheck ? code(r.endpoints.crossCheck) : ''),
      el('dt', {}, w('releaseUsed')), el('dd', {}, r.release.label ? r.release.label[lang] : reason(lang, r.release.reason)),
      ...(r.ignored ? [el('dt', {}, '—'), el('dd', {}, `${r.ignored} ${w('ignored')}`)] : [])));

  // Totals.
  const T = r.totals;
  const totals = el('section', { 'aria-labelledby': 'h-tot' },
    el('h2', { id: 'h-tot' }, w('totals')),
    el('dl', { class: 'grid' },
      ...([
        ['tOpened', String(T.opened)], ['tEnded', String(T.ended)], ['tReleased', String(T.released)],
        ['tRefundedFull', String(T.refundedInFull)], ['tPartly', String(T.partlyRefunded)], ['tOpen', String(T.open)],
        ['tDispute', String(T.inDispute)], ['tRevenue', money(T.revenue, sym)], ['tRefunds', money(T.refunds, sym)],
        ['tRateCount', rate(T.refundRateByCount)], ['tRateAmount', rate(T.refundRateByAmount)],
      ] as [Key, string][]).flatMap(([k, v]) => [el('dt', {}, w(k)), el('dd', {}, v)])),
    el('p', { class: 'note' }, w('neverOpened')));

  // Orders. No explorer link for an order (D10): its explorer page shows the buyer.
  const orders = el('section', { 'aria-labelledby': 'h-ord' },
    el('h2', { id: 'h-ord' }, w('orders')),
    r.orders.length === 0 ? el('p', {}, w('noOrders')) : null,
    ...r.orders.map((o) => el('article', { class: `order i-${o.level1.status}` },
      el('h3', {}, o.number),
      el('p', { class: 'mono' }, el('span', { class: 'label' }, `${w('copy')} `), code(o.order)),
      el('p', {}, money(o.amount, o.tokenSymbol), o.goods ? ` · ${o.goods}` : ''),
      el('p', { class: 'state' }, stateText(lang, o)),
      el('p', { class: 'meta' }, w(STANDARD[o.standard])),
      el('p', { class: 'meta' }, `${w('opened')} ${date(lang, o.openedAt)} · ${w('delivered')} ${date(lang, o.deliveredAt)} · ${w('endedAt')} ${date(lang, o.endedAt)}`),
      el('p', { class: 'meta' }, `${w('paidToSplit')} ${money(o.paidToSplit, o.tokenSymbol)}`),
      o.judge ? el('p', { class: 'meta' }, `${w('judge')} `, code(o.judge)) : null,
      o.guild ? el('p', { class: 'meta' }, `${w('guild')} `, code(o.guild)) : null,
      el('p', { class: 'item' }, itemText(lang, o.level1)))));

  // Payouts and donations. Splits and recipients are the operator's side and may link to an explorer.
  const payouts = el('section', { 'aria-labelledby': 'h-pay' },
    el('h2', { id: 'h-pay' }, w('payouts')),
    ...r.splits.map((s) => el('article', { class: 'split' },
      el('h3', {}, code(s.address), ' ', el('a', { href: s.explorer, rel: 'noreferrer noopener', target: '_blank' }, w('explorer'))),
      el('p', { class: 'item' }, itemText(lang, s.l11)),
      el('p', { class: 'item' }, itemText(lang, s.l12)),
      el('table', {},
        el('thead', {}, el('tr', {}, ...['', w('share'), w('credited'), w('withdrawn'), w('owed')].map((h) => el('th', { scope: 'col' }, h)))),
        el('tbody', {}, ...s.recipients.map((x) => el('tr', {},
          el('td', {}, code(x.address), el('br'), x.donation ? `${w('donationRow')}${x.maintainer ? ` · ${x.maintainer}` : ''}` : w('contributor')),
          el('td', {}, `${x.shareBps / 100}%`),
          el('td', {}, x.credited !== null ? money(x.credited, sym) : '—'),
          el('td', {}, x.withdrawn !== null ? money(x.withdrawn, sym) : '—'),
          el('td', {}, x.owed !== null ? money(x.owed, sym) : '—'))))),
      s.undistributed !== null ? el('p', {}, `${w('undistributed')} ${money(s.undistributed, sym)}`) : null,
      s.withdrawals.length
        ? el('details', {}, el('summary', {}, `${w('withdrawals')} (${s.withdrawals.length})`),
          el('ul', {}, ...s.withdrawals.map((x) => el('li', {}, `${date(lang, x.at)} `, code(x.recipient), ` ${money(x.amount, sym)}`))))
        : null,
      s.fromElsewhere.count ? el('p', { class: 'note' }, `${w('elsewhere')}: ${s.fromElsewhere.count} · ${money(s.fromElsewhere.amount, sym)}`) : null)));

  // Plans on sale now.
  const plans = el('section', { 'aria-labelledby': 'h-plan' },
    el('h2', { id: 'h-plan' }, w('plans')),
    r.plans.length === 0 ? el('p', {}, r.plansNote ? reason(lang, r.plansNote) : w('noPlans')) : null,
    ...r.plans.map((p) => el('article', { class: `plan i-${p.level1.status}` },
      el('h3', {}, money(p.amount, p.tokenSymbol), p.goods ? ` · ${p.goods}` : ''),
      el('p', { class: 'meta' }, `${w('windows')}: ${duration(lang, p.deliveryWindow)} / ${duration(lang, p.confirmWindow)}`),
      el('p', { class: 'meta' }, `${w('ladder')}: ${p.ladder.map((x) => `${x.buyerBps / 100}%`).join(' / ')}`),
      el('p', { class: 'item' }, itemText(lang, p.level1)))));

  return el('div', { class: 'report' }, panel, totals, orders, payouts, plans);
}
