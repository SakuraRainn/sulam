// Seller-side types only. No type here has a field that can hold a buyer's
// key or payout address (G1, docs/design/check.md#what-it-never-does).

import type { Standard } from './chains.ts';

export interface Rung {
  readonly buyerBps: number;
  readonly sellerBps: number;
  readonly feeBearer: number;
}

/** The seller's side of an order's offer, decoded from its `init` calldata. */
export interface SellerTerms {
  readonly sellerKey: string;
  readonly judge: string;
  readonly guild: string;
  readonly sellerPayout: string;
  readonly token: string;
  readonly amount: bigint;
  readonly deliveryWindow: number;
  readonly confirmWindow: number;
  readonly ladder: readonly Rung[];
  readonly termsHash: string;
}

/** One check: passed, failed, or could not be checked, with the reason. */
export type ItemStatus = 'pass' | 'fail' | 'unknown';

export interface Item {
  readonly id: 'L1.1' | 'L1.2' | 'L1.3';
  readonly status: ItemStatus;
  /** A reason code; text.ts turns it into words. */
  readonly reason?: string;
  /** Values for the reason's words, never an address of a buyer. */
  readonly detail?: Readonly<Record<string, string | number>>;
}

export type Verdict = 'met' | 'not-met' | 'unknown';

/** The phase of an Eravon order (Eravon.sol, enum Phase). */
export const PHASES = [
  'none', 'funded', 'claimed', 'disputed', 'refunded', 'released', 'settled', 'ruled', 'resigned', 'lapsed',
] as const;
export type Phase = (typeof PHASES)[number];

export interface OrderRow {
  readonly order: string;
  readonly number: string;
  readonly shape: 'current' | 'trial';
  /** The Eravon contract it is on (chains.ts, Standard). */
  readonly standard: Standard;
  readonly openedBlock: number;
  readonly openedAt: number | null;
  readonly deliveredAt: number | null;
  readonly endedAt: number | null;
  readonly amount: string;
  readonly token: string | null;
  readonly tokenSymbol: string | null;
  /** First line of `goods_md`, from the seller's listing for this order's terms. */
  readonly goods: string | null;
  readonly phase: Phase | null;
  readonly ended: boolean;
  /** The buyer's share at the end, in basis points; null while open or unknown. */
  readonly buyerBps: number | null;
  /** Refunded(cause), when the order was refunded. */
  readonly refundCause: number | null;
  readonly disputed: boolean;
  /** The time the refund window closes, for a delivered order. */
  readonly windowEndsAt: number | null;
  readonly paidToSplit: string;
  readonly judge: string | null;
  readonly guild: string | null;
  readonly sellerPayout: string | null;
  readonly level1: Item;
}

export interface SplitRecipient {
  readonly address: string;
  readonly shareBps: number;
  readonly donation: boolean;
  /** The maintainer's name, only where the release record names this address. */
  readonly maintainer: string | null;
  readonly credited: string | null;
  readonly withdrawn: string | null;
  readonly owed: string | null;
}

export interface SplitRow {
  readonly address: string;
  readonly explorer: string;
  readonly codeHash: string | null;
  readonly token: string | null;
  readonly donationBps: number | null;
  readonly recipients: readonly SplitRecipient[];
  readonly totalOwed: string | null;
  readonly undistributed: string | null;
  readonly withdrawals: readonly { readonly recipient: string; readonly amount: string; readonly block: number; readonly at: number | null }[];
  readonly fromOrders: string;
  /** Money into the split that came from no genuine order of this seller. Only the sum: never who sent it. */
  readonly fromElsewhere: { readonly count: number; readonly amount: string };
  readonly l11: Item;
  readonly l12: Item;
}

export interface PlanRow {
  readonly termsHash: string;
  readonly goods: string | null;
  readonly amount: string;
  readonly token: string;
  readonly tokenSymbol: string | null;
  readonly deliveryWindow: number;
  readonly confirmWindow: number;
  readonly ladder: readonly Rung[];
  readonly sellerPayout: string;
  readonly expiry: number;
  readonly level1: Item;
}

export interface Totals {
  readonly opened: number;
  readonly ended: number;
  readonly released: number;
  readonly refundedInFull: number;
  readonly partlyRefunded: number;
  readonly open: number;
  readonly inDispute: number;
  readonly revenue: string;
  readonly refunds: string;
  /** Refund rate by count and by amount, in basis points; null with no ended order. */
  readonly refundRateByCount: number | null;
  readonly refundRateByAmount: number | null;
}

export interface Report {
  readonly v: 'sulam-check/1';
  readonly chain: string;
  readonly chainId: number;
  readonly seller: string;
  readonly range: { readonly from: number; readonly to: number; readonly hinted: boolean };
  readonly endpoints: { readonly main: string; readonly crossCheck: string | null };
  readonly release: { readonly label: { readonly en: string; readonly zh: string } | null; readonly reason: string | null };
  readonly token: string | null;
  readonly tokenSymbol: string | null;
  readonly orders: readonly OrderRow[];
  readonly ignored: number;
  readonly totals: Totals;
  readonly splits: readonly SplitRow[];
  readonly plans: readonly PlanRow[];
  readonly plansNote: string | null;
  readonly level1: { readonly verdict: Verdict; readonly reason: string | null; readonly failures: readonly { readonly where: string; readonly item: Item }[] };
  readonly level2: 'not-read';
  readonly level3: 'not-attested';
  readonly noLogs: 'claimed';
}
