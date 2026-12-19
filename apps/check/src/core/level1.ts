// Level 1 (docs/design/check.md#what-level-1-checks): L1.1, L1.2, L1.3 and the verdict.
// Pure functions: the reads happen elsewhere.

import { sameAddress } from './abi.ts';
import type { Chain } from './chains.ts';
import type { ReleaseLookup } from './release.ts';
import type { Proof, SplitViews, ViewsRead } from './split.ts';
import type { Item, Rung, Verdict } from './types.ts';

const pass = (id: Item['id']): Item => ({ id, status: 'pass' });
const fail = (id: Item['id'], reason: string, detail?: Item['detail']): Item => ({ id, status: 'fail', reason, ...(detail ? { detail } : {}) });
const unknown = (id: Item['id'], reason: string): Item => ({ id, status: 'unknown', reason });

/** What one split read gave, on the main endpoint and on the cross-check. */
export type SplitEvidence =
  | { kind: 'read'; views: SplitViews }
  | { kind: 'failed'; reason: string };

/** Combines the two endpoints' answers (D3): a value is taken only where both agree. */
export function crossChecked(main: ViewsRead, second: ViewsRead | null, same: (a: SplitViews, b: SplitViews) => boolean): SplitEvidence {
  if (!main.ok) return { kind: 'failed', reason: main.reason };
  if (!second) return { kind: 'failed', reason: 'no-cross-check' };
  if (!second.ok) return { kind: 'failed', reason: 'cross-check-failed' };
  if (!same(main.views, second.views)) return { kind: 'failed', reason: 'endpoints-disagree' };
  return { kind: 'read', views: main.views };
}

/** Whether the split's runtime code hash is one the release record lists. */
export function hashListed(ev: SplitEvidence, release: ReleaseLookup): boolean {
  return release.ok && ev.kind === 'read'
    && release.release.splitCodeHashes.some((h) => h.toLowerCase() === ev.views.codeHash.toLowerCase());
}

/**
 * L1.1: the split's runtime code hash is one the release record lists, and
 * the transaction that created it is proved (docs/design/split.md#proving-a-split).
 * `proof` is null where it was not read; it is read only for a listed hash.
 */
export function checkL11(ev: SplitEvidence, release: ReleaseLookup, proof: Proof | null): Item {
  if (!release.ok) return unknown('L1.1', release.reason);
  if (ev.kind === 'failed') return ev.reason === 'no-code' ? fail('L1.1', 'no-code') : unknown('L1.1', ev.reason);
  if (!hashListed(ev, release)) return fail('L1.1', 'code-hash', { hash: ev.views.codeHash });
  if (!proof) return unknown('L1.1', 'creation-not-found');
  if (!proof.ok) return proof.status === 'fail' ? fail('L1.1', proof.reason) : unknown('L1.1', proof.reason);
  return pass('L1.1');
}

/** L1.2: the donation is at least the minimum, goes to the maintainers only, and the shares make the whole. */
export function checkL12(ev: SplitEvidence, release: ReleaseLookup, chain: Chain, orderToken: string | null): Item {
  if (!release.ok) return unknown('L1.2', release.reason);
  if (ev.kind === 'failed') return ev.reason === 'no-code' ? fail('L1.2', 'no-code') : unknown('L1.2', ev.reason);
  const r = release.release;
  const v = ev.views;
  const donationSum = v.donation.reduce((n, d) => n + d.shareBps, 0);
  const total = donationSum + v.contributors.reduce((n, d) => n + d.shareBps, 0);
  if (v.donationBps < r.minDonationBps) return fail('L1.2', 'donation-low', { bps: v.donationBps, min: r.minDonationBps });
  if (v.donationBps !== donationSum) return fail('L1.2', 'donation-sum', { bps: v.donationBps, sum: donationSum });
  if (total !== 10_000) return fail('L1.2', 'shares-not-whole', { total });
  const all = [...v.donation, ...v.contributors].map((x) => x.address.toLowerCase());
  if (new Set(all).size !== all.length) return fail('L1.2', 'duplicate');
  if (v.donation.some((d) => !r.maintainers.some((m) => sameAddress(m.address, d.address)))) return fail('L1.2', 'not-maintainer');
  if (!r.tokens.some((t) => sameAddress(t, v.token)) || !chain.tokens.some((t) => sameAddress(t.address, v.token))) {
    return fail('L1.2', 'token-not-allowed');
  }
  if (orderToken && !sameAddress(orderToken, v.token)) return fail('L1.2', 'token-mismatch');
  return pass('L1.2');
}

/** The numbers L1.3 reads, from an order's calldata or a listing. */
export interface TermsNumbers {
  readonly confirmWindow: number;
  readonly ladder: readonly Rung[];
  readonly sellerPayout: string;
  readonly token: string;
}

/**
 * L1.3: the 3-day window (D5: exactly 259200 s), the 100% refund level (D6:
 * the last rung's buyerBps is 10000), a payout that is a passing split, and
 * the shop's token. `splitItems` gives L1.1 and L1.2 of the payout.
 */
export function checkL13(
  terms: TermsNumbers | null, release: ReleaseLookup, shopToken: string | null,
  splitItems: (split: string) => readonly [Item, Item] | undefined,
): Item {
  if (!terms) return unknown('L1.3', 'terms-not-readable');
  if (!release.ok) return unknown('L1.3', release.reason);
  const r = release.release;
  if (terms.confirmWindow !== r.confirmWindow) return fail('L1.3', 'window', { seconds: terms.confirmWindow, want: r.confirmWindow });
  const last = terms.ladder[terms.ladder.length - 1];
  if (!last || last.buyerBps !== r.lastRungBuyerBps) return fail('L1.3', 'last-rung', { bps: last?.buyerBps ?? 0 });
  if (shopToken && !sameAddress(terms.token, shopToken)) return fail('L1.3', 'token-not-shop');
  const items = splitItems(terms.sellerPayout);
  if (!items) return unknown('L1.3', 'payout-not-read');
  if (items.some((i) => i.status === 'fail')) return fail('L1.3', 'payout-not-split');
  if (items.some((i) => i.status === 'unknown')) return unknown('L1.3', 'payout-not-checked');
  return pass('L1.3');
}

/** Any failure: not met. Else anything unread: could not check. Else met. Nothing read at all: could not check. */
export function verdict(items: readonly Item[]): Verdict {
  if (items.length === 0) return 'unknown';
  if (items.some((i) => i.status === 'fail')) return 'not-met';
  if (items.some((i) => i.status === 'unknown')) return 'unknown';
  return 'met';
}
