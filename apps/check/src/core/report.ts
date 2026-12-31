// One run of the check: reads the chain (docs/design/check.md#reading-the-chain)
// and builds one Report. The Report type has no field for a buyer.

import { sameAddress } from './abi.ts';
import { orderNumber, tokenOf, type Chain } from './chains.ts';
import {
  findOrders, listingFor, readListings, readOrderEvents, readState, readTerms,
  type Found, type Listing, type OrderEvents, type OrderState, type TermsRead,
} from './eravon.ts';
import { checkL11, checkL12, checkL13, crossChecked, hashListed, verdict, type SplitEvidence } from './level1.ts';
import { readRelease, type ReleaseLookup } from './release.ts';
import { Rpc, RpcError, getLogs, pinned, type RpcOptions } from './rpc.ts';
import { TOPIC, addressTopic } from './abi.ts';
import { BOARD } from './chains.ts';
import { proveByFactory } from './factory.ts';
import { proveCreation, readMoney, readViews, sameViews, type Proof, type SplitMoney } from './split.ts';
import type { Item, OrderRow, Phase, PlanRow, Report, SplitRow, Totals } from './types.ts';

export interface CheckInput {
  readonly chain: Chain;
  readonly seller: string;
  readonly from: number | null;
  readonly endpoints: readonly string[];
}

export interface Progress {
  (step: 'head' | 'orders' | 'terms' | 'splits' | 'state' | 'events' | 'plans' | 'times' | 'done', done?: number, total?: number): void;
}

const ENDED: readonly Phase[] = ['refunded', 'released', 'settled', 'ruled', 'resigned', 'lapsed'];

/** The buyer's share on the trial shape, which has no stage(): from the phase and the order's events. */
function trialBuyerBps(phase: Phase | null, ev: OrderEvents, ladder: readonly { buyerBps: number }[] | null): number | null {
  switch (phase) {
    case 'refunded':
    case 'resigned':
      return 10_000;
    case 'released':
      return 0;
    case 'settled':
      return ev.settledBps;
    case 'ruled':
      return ev.ruledRung !== null && ladder ? ladder[ev.ruledRung]?.buyerBps ?? null : null;
    case 'lapsed':
      if (ev.lapsed?.bps != null) return ev.lapsed.bps;
      return ev.lapsed?.rung != null && ladder ? ladder[ev.lapsed.rung]?.buyerBps ?? null : null;
    default:
      return null;
  }
}

/** `release` replaces the chain's release record: for tests only (a factory that this build does not record yet). */
export async function runCheck(
  input: CheckInput, options: RpcOptions & { progress?: Progress; rpc?: Rpc; release?: ReleaseLookup } = {},
): Promise<{ report: Report; rpc: Rpc }> {
  const { chain, seller } = input;
  const progress: Progress = options.progress ?? (() => {});
  const rpc = options.rpc ?? new Rpc(input.endpoints, options);
  const release = options.release ?? await readRelease(chain, options);

  progress('head');
  const head = Number(BigInt((await rpc.list('eth_blockNumber', [])) as string));
  const headBlock = (await rpc.list('eth_getBlockByNumber', [`0x${head.toString(16)}`, false])) as { timestamp: string };
  const now = Number(BigInt(headBlock.timestamp));
  const from = input.from ?? chain.firstBlock;

  // 1-2. Orders.
  const { orders, ignored } = await findOrders(rpc, chain, seller, from, head, (d, t) => progress('orders', d, t));
  orders.sort((a, b) => b.block - a.block);

  // 3. Terms.
  progress('terms');
  const terms: TermsRead[] = await readTerms(rpc, orders, seller);
  const termsOf = new Map<string, TermsRead>(orders.map((o, i) => [o.order, terms[i]!]));

  // 8. Plans: the seller's listings (read before the splits: a plan's payout is a split too).
  progress('plans');
  const listings = await readListings(rpc, chain, seller, from, head, now);
  const second = rpc.crossCheck;
  let plansSame = false;
  if (listings.ok && second) {
    try {
      const key = (l: { transactionHash: string; logIndex: string; data: string }) => `${l.transactionHash}:${Number(BigInt(l.logIndex))}:${l.data}`.toLowerCase();
      const filter = { address: BOARD, topics: [TOPIC.Posted, addressTopic(seller)] };
      const [a, b] = await Promise.all([getLogs(rpc, filter, from, head), getLogs(pinned(second), filter, from, head)]);
      plansSame = JSON.stringify(a.map(key).sort()) === JSON.stringify(b.map(key).sort());
    } catch (e) {
      if (!(e instanceof RpcError) && (e as Error).name !== 'UnreachableError') throw e;
    }
  }

  // The shop's token: the newest order's, else the newest plan's.
  const newestTerms = orders.map((o) => termsOf.get(o.order)!).find((t) => t.ok);
  const shopToken = newestTerms?.ok ? newestTerms.terms.token : listings.ok ? (listings.onSale.at(-1)?.token ?? null) : null;

  // 9. Splits: every payout of an order or of a plan on sale, read on two endpoints.
  progress('splits');
  const splitAddrs = [...new Set([
    ...terms.filter((t) => t.ok).map((t) => (t.ok ? t.terms.sellerPayout.toLowerCase() : '')),
    ...(listings.ok ? listings.onSale.map((l) => l.sellerPayout.toLowerCase()) : []),
  ])];
  const evidence = new Map<string, SplitEvidence>();
  const items = new Map<string, readonly [Item, Item]>();
  for (const s of splitAddrs) {
    const [a, b] = await Promise.all([readViews(rpc.main, s), second ? readViews(second, s) : Promise.resolve(null)]);
    const ev = crossChecked(a, b, sameViews);
    evidence.set(s, ev);
    // The creation proof, for a listed code hash only: first by the
    // factory's CREATE2 address (no read needed), else by the creation
    // transaction, searched from Eravon's first block: a split is made before
    // its first order.
    let proof: Proof | null = null;
    if (ev.kind === 'read' && release.ok && hashListed(ev, release)) {
      proof = proveByFactory(s, ev.views, release.release.splitFactories, release.release.splitCreationCodes)
        ?? await proveCreation(rpc, second, s, ev.views, release.release.splitCreationCodes, Math.min(from, chain.firstBlock), head);
    }
    items.set(s, [checkL11(ev, release, proof), checkL12(ev, release, chain, shopToken)]);
  }

  // 4. State.
  progress('state');
  const payout = (o: Found) => {
    const t = termsOf.get(o.order);
    return t?.ok ? { split: t.terms.sellerPayout, token: t.terms.token } : null;
  };
  const states: OrderState[] = await readState(rpc, orders, payout);

  // 5. Events.
  progress('events');
  const events = await readOrderEvents(rpc, orders, (o) => payout(orders.find((x) => x.order === o)!)?.split ?? null, head);

  // 6-7. Money in each split.
  const scanFrom = orders.length ? Math.min(...orders.map((o) => o.block)) : from;
  const money = new Map<string, SplitMoney>();
  for (const s of splitAddrs) {
    const ev = evidence.get(s)!;
    const token = ev.kind === 'read' ? ev.views.token : shopToken;
    if (!token) continue;
    const recipients = ev.kind === 'read' ? [...ev.views.donation, ...ev.views.contributors].map((r) => r.address) : [];
    money.set(s, await readMoney(rpc, s, token, recipients, scanFrom, head));
  }

  // 9. Times.
  progress('times');
  const blocks = [...new Set([
    ...orders.map((o) => o.block),
    ...[...events.values()].map((e) => e.closedBlock).filter((b): b is number => b !== null),
    ...[...money.values()].flatMap((m) => m.withdrawals.map((w) => w.block)),
  ])];
  const stamps = await rpc.listMany(blocks.map((b) => ({ method: 'eth_getBlockByNumber', params: [`0x${b.toString(16)}`, false] })));
  const timeOf = new Map<number, number>();
  blocks.forEach((b, i) => {
    const r = stamps[i] as { timestamp?: string } | RpcError | null;
    if (r && !(r instanceof RpcError) && typeof r.timestamp === 'string') timeOf.set(b, Number(BigInt(r.timestamp)));
  });

  // Orders.
  const orderSet = new Set(orders.map((o) => o.order));
  const allListings: readonly Listing[] = listings.ok ? listings.all : [];
  const rows: OrderRow[] = orders.map((o, i) => {
    const t = termsOf.get(o.order)!;
    const st = states[i]!;
    const ev = events.get(o.order)!;
    const ladder = t.ok ? t.terms.ladder : null;
    const phase = st.phase;
    const ended = st.ended ?? (phase !== null && ENDED.includes(phase));
    const buyerBps = o.shape === 'current' ? st.buyerBps : trialBuyerBps(phase, ev, ladder);
    const split = t.ok ? t.terms.sellerPayout.toLowerCase() : null;
    const paid = split ? (money.get(split)?.transfersIn ?? []).filter((x) => x.from === o.order).reduce((n, x) => n + x.amount, 0n) : 0n;
    const confirmWindow = t.ok ? t.terms.confirmWindow : null;
    const level1 = checkL13(t.ok ? t.terms : null, release, shopToken, (s) => items.get(s.toLowerCase()));
    return {
      order: o.order,
      number: orderNumber(chain, o.order),
      shape: o.shape,
      standard: o.standard,
      openedBlock: o.block,
      openedAt: timeOf.get(o.block) ?? null,
      deliveredAt: st.claimedAt,
      endedAt: ev.closedBlock !== null ? timeOf.get(ev.closedBlock) ?? null : null,
      amount: o.amount.toString(),
      token: t.ok ? t.terms.token : null,
      tokenSymbol: t.ok ? tokenOf(chain, t.terms.token)?.symbol ?? null : null,
      goods: listingFor(allListings, o.termsHash)?.goods ?? null,
      phase,
      ended,
      buyerBps: ended ? buyerBps : null,
      refundCause: ev.refundCause,
      disputed: ev.disputed || phase === 'disputed',
      windowEndsAt: phase === 'claimed' && st.claimedAt !== null && confirmWindow !== null ? st.claimedAt + confirmWindow : null,
      paidToSplit: paid.toString(),
      judge: t.ok ? (/^0x0{40}$/.test(t.terms.judge) ? null : t.terms.judge) : o.judge,
      guild: t.ok && !/^0x0{40}$/.test(t.terms.guild) ? t.terms.guild : null,
      sellerPayout: t.ok ? t.terms.sellerPayout : null,
      level1,
    };
  });

  // Totals.
  const endedRows = rows.filter((r) => r.ended);
  const refundOf = (r: OrderRow) => (BigInt(r.amount) * BigInt(r.buyerBps ?? 0)) / 10_000n;
  const refunds = endedRows.reduce((n, r) => n + refundOf(r), 0n);
  const endedAmount = endedRows.reduce((n, r) => n + BigInt(r.amount), 0n);
  const revenue = [...money.values()].flatMap((m) => m.transfersIn).filter((x) => orderSet.has(x.from)).reduce((n, x) => n + x.amount, 0n);
  const unknownShare = endedRows.some((r) => r.buyerBps === null);
  const totals: Totals = {
    opened: rows.length,
    ended: endedRows.length,
    released: rows.filter((r) => r.phase === 'released').length,
    refundedInFull: endedRows.filter((r) => r.buyerBps === 10_000).length,
    partlyRefunded: endedRows.filter((r) => r.buyerBps !== null && r.buyerBps > 0 && r.buyerBps < 10_000).length,
    open: rows.filter((r) => !r.ended).length,
    inDispute: rows.filter((r) => !r.ended && r.phase === 'disputed').length,
    revenue: revenue.toString(),
    refunds: refunds.toString(),
    refundRateByCount: endedRows.length && !unknownShare
      ? Math.round((endedRows.filter((r) => (r.buyerBps ?? 0) > 0).length * 10_000) / endedRows.length)
      : null,
    refundRateByAmount: endedAmount > 0n && !unknownShare ? Number((refunds * 10_000n) / endedAmount) : null,
  };

  // Splits.
  const splits: SplitRow[] = splitAddrs.map((s) => {
    const ev = evidence.get(s)!;
    const m = money.get(s);
    const r = release.ok ? release.release : null;
    const recipients = ev.kind === 'read'
      ? [...ev.views.donation.map((d) => ({ ...d, donation: true })), ...ev.views.contributors.map((d) => ({ ...d, donation: false }))].map((d) => {
          const pr = m?.perRecipient.get(d.address.toLowerCase());
          return {
            address: d.address,
            shareBps: d.shareBps,
            donation: d.donation,
            maintainer: d.donation ? r?.maintainers.find((x) => sameAddress(x.address, d.address))?.name ?? null : null,
            credited: pr?.credited?.toString() ?? null,
            withdrawn: pr?.withdrawn?.toString() ?? null,
            owed: pr?.owed?.toString() ?? null,
          };
        })
      : [];
    const fromOrders = (m?.transfersIn ?? []).filter((x) => orderSet.has(x.from));
    const elsewhere = (m?.transfersIn ?? []).filter((x) => !orderSet.has(x.from));
    const [l11, l12] = items.get(s)!;
    return {
      address: s,
      explorer: `https://${chain.explorer}/address/${s}`,
      codeHash: ev.kind === 'read' ? ev.views.codeHash : null,
      token: ev.kind === 'read' ? ev.views.token : null,
      donationBps: ev.kind === 'read' ? ev.views.donationBps : null,
      recipients,
      totalOwed: m?.totalOwed?.toString() ?? null,
      undistributed: m?.undistributed?.toString() ?? null,
      withdrawals: (m?.withdrawals ?? []).map((w) => ({ recipient: w.recipient, amount: w.amount.toString(), block: w.block, at: timeOf.get(w.block) ?? null })),
      fromOrders: fromOrders.reduce((n, x) => n + x.amount, 0n).toString(),
      fromElsewhere: { count: elsewhere.length, amount: elsewhere.reduce((n, x) => n + x.amount, 0n).toString() },
      l11,
      l12,
    };
  });

  // Plans on sale now.
  const plans: PlanRow[] = listings.ok
    ? listings.onSale.map((l) => {
        let level1 = checkL13(l, release, shopToken, (s) => items.get(s.toLowerCase()));
        if (level1.status === 'pass' && !plansSame) {
          level1 = { id: 'L1.3', status: 'unknown', reason: second ? 'endpoints-disagree' : 'no-cross-check' };
        }
        return {
          termsHash: l.termsHash,
          goods: l.goods,
          amount: l.amount.toString(),
          token: l.token,
          tokenSymbol: tokenOf(chain, l.token)?.symbol ?? null,
          deliveryWindow: l.deliveryWindow,
          confirmWindow: l.confirmWindow,
          ladder: l.ladder,
          sellerPayout: l.sellerPayout,
          expiry: l.expiry,
          level1,
        };
      })
    : [];

  // The verdict.
  const failures: { where: string; item: Item }[] = [];
  for (const s of splits) for (const it of [s.l11, s.l12]) failures.push({ where: s.address, item: it });
  for (const r of rows) failures.push({ where: r.number, item: r.level1 });
  for (const p of plans) failures.push({ where: `plan ${p.termsHash.slice(0, 10)}…`, item: p.level1 });
  if (!listings.ok) failures.push({ where: 'plans', item: { id: 'L1.3', status: 'unknown', reason: listings.reason } });
  const v = verdict(failures.map((f) => f.item));
  const reason = !release.ok ? release.reason : failures.length === 0 ? 'nothing-to-check' : null;

  progress('done');
  const report: Report = {
    v: 'sulam-check/1',
    chain: chain.key,
    chainId: chain.id,
    seller,
    range: { from, to: head, hinted: input.from !== null },
    endpoints: { main: rpc.main.url, crossCheck: second?.url ?? null },
    release: release.ok ? { label: release.release.label, reason: null } : { label: null, reason: release.reason },
    token: shopToken,
    tokenSymbol: shopToken ? tokenOf(chain, shopToken)?.symbol ?? null : null,
    orders: rows,
    ignored,
    totals,
    splits,
    plans,
    plansNote: listings.ok ? null : listings.reason,
    level1: { verdict: v, reason, failures: failures.filter((f) => f.item.status !== 'pass') },
    level2: 'not-read',
    level3: 'not-attested',
    noLogs: 'claimed',
  };
  return { report, rpc };
}

/** The CLI's exit code: 0 met, 1 not met, 2 could not check. */
export function exitCode(r: Report): 0 | 1 | 2 {
  return r.level1.verdict === 'met' ? 0 : r.level1.verdict === 'not-met' ? 1 : 2;
}

/** JSON with bigints as decimal strings. */
export function toJson(r: Report): string {
  return JSON.stringify(r, (_k, v) => (typeof v === 'bigint' ? v.toString() : v), 2);
}
