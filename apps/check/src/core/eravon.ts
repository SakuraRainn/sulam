// Reading Eravon's contracts directly: events, views and calldata. This is
// the read-only exception of docs/design/check.md#reading-eravons-contracts-directly.
// Nothing here sends a transaction or repeats Eravon's checks on signatures,
// judges or quotes.
//
// Sources: Eravon v0.1.7 base/eravon-standard/src/Eravon.sol (init, stage,
// status, the events), crates/eravon-standard/past/trial/src/Eravon.sol (the
// Sepolia trial shape), base/eravon-standard/src/EravonBoard.sol (Posted),
// base/docs/eravon-link-v1.md (listing §2, link §3).

import {
  AbiError, SEL, T, TOPIC, addressTopic, decode, encodeCall, hexToBytes, keccakHex, sameAddress,
  type AbiType, type AbiValue,
} from './abi.ts';
import { BOARD, BOARD_CODE_HASH, MULTICALL3, rowByCodeHash, rowByLogic, type Chain, type EravonRow, type Shape, type Standard } from './chains.ts';
import { Rpc, RpcError, getLogs, type RawLog } from './rpc.ts';
import { PHASES, type Phase, type Rung, type SellerTerms } from './types.ts';

// ---------- decoders ----------

const RUNG = T.tuple(T.uint(16), T.uint(16), T.uint(8));
const OFFER = T.tuple(
  T.address, // sellerKey
  T.address, // judge
  T.address, // guild
  T.address, // sellerPayout
  T.skip(T.address), // sellerFund
  T.address, // token
  T.uint(256), // amount
  T.uint(32), // deliveryWindow
  T.uint(32), // confirmWindow
  T.skip(T.uint(32)), // openWindow
  T.skip(T.bool), // buyerMayOpen
  T.array(RUNG), // ladder
  T.bytes32, // termsHash
  T.skip(T.bytes32), // amanahHash
  T.skip(T.bytes32), // quoteHash
  T.skip(T.uint(256)), // nonce
  T.skip(T.uint(256)), // expiry
);
// The buyer's key, the buyer's payout and openBy are read and checked, never kept.
const ORDER_TERMS: Record<Shape, AbiType> = {
  current: T.tuple(OFFER, T.skip(T.address), T.skip(T.address), T.skip(T.uint(64)), T.skip(T.address)),
  trial: T.tuple(OFFER, T.skip(T.address), T.skip(T.address), T.skip(T.uint(64))),
};
const INIT_REST: AbiType[] = [T.skip(T.bytes), T.skip(T.bytes), T.skip(T.bytes), T.skip(T.array(T.address)), T.skip(T.array(T.bytes32))];

const num = (v: AbiValue) => Number(v as bigint);

/** The seller's side of `init` calldata. Throws AbiError on anything else. */
export function decodeInit(calldata: string, shape: Shape): SellerTerms {
  const sel = shape === 'current' ? SEL.init : SEL.initTrial;
  if (typeof calldata !== 'string' || calldata.slice(0, 10).toLowerCase() !== sel) throw new AbiError('not init');
  const [terms] = decode([ORDER_TERMS[shape], ...INIT_REST], `0x${calldata.slice(10)}`);
  const offer = (terms as AbiValue[])[0] as AbiValue[];
  const ladder = (offer[11] as AbiValue[][]).map((r): Rung => ({ buyerBps: num(r[0]!), sellerBps: num(r[1]!), feeBearer: num(r[2]!) }));
  return {
    sellerKey: offer[0] as string,
    judge: offer[1] as string,
    guild: offer[2] as string,
    sellerPayout: offer[3] as string,
    token: offer[5] as string,
    amount: offer[6] as bigint,
    deliveryWindow: num(offer[7]!),
    confirmWindow: num(offer[8]!),
    ladder,
    termsHash: offer[12] as string,
  };
}

/** `stage()`: ended, the buyer's share and the salt. The buyer key (word 1) is skipped. */
export function decodeStage(data: string): { sellerKey: string; ended: boolean; buyerBps: number; judge: string; salt: string } {
  const v = decode([T.address, T.skip(T.address), T.bool, T.uint(16), T.address, T.bytes32], data);
  return { sellerKey: v[0] as string, ended: v[2] as boolean, buyerBps: num(v[3]!), judge: v[4] as string, salt: v[5] as string };
}

const STATUS_HEAD: AbiType[] = [
  T.uint(8), T.uint(256), T.uint(256), T.uint(256), T.uint(256), T.uint(256), T.uint(64), T.uint(64),
  T.bool, T.uint(64), T.uint(64), T.uint(256), T.bytes32, T.uint(256),
];

/** `status()`: the phase and claimedAt. Current: 16 words; trial: 14. */
export function decodeStatus(data: string, shape: Shape): { phase: Phase; claimedAt: number } {
  const types = shape === 'current' ? [...STATUS_HEAD, T.address, T.address] : STATUS_HEAD;
  const bytes = hexToBytes(data);
  if (bytes.length !== types.length * 32) throw new AbiError('status: wrong length');
  const v = decode(types, bytes);
  const p = num(v[0]!);
  const phase = PHASES[p];
  if (!phase) throw new AbiError('status: unknown phase');
  return { phase, claimedAt: num(v[6]!) };
}

/** Opened's data: (judge, amount, termsHash). Its buyer topic is never read. */
export function decodeOpened(log: RawLog): { order: string; caseId: string; judge: string; amount: bigint; termsHash: string; block: number; tx: string; logIndex: number } {
  if (log.topics.length !== 4 || log.topics[0] !== TOPIC.Opened) throw new AbiError('not Opened');
  const v = decode([T.address, T.uint(256), T.bytes32], log.data);
  return {
    order: log.address.toLowerCase(),
    caseId: log.topics[1]!,
    judge: v[0] as string,
    amount: v[1] as bigint,
    termsHash: v[2] as string,
    block: Number(BigInt(log.blockNumber)),
    tx: log.transactionHash,
    logIndex: Number(BigInt(log.logIndex)),
  };
}

const AGG_RESULT = T.array(T.tuple(T.bool, T.bytes));

export function encodeAggregate3(calls: readonly { target: string; data: string }[]): string {
  return encodeCall(SEL.aggregate3, [T.array(T.tuple(T.address, T.bool, T.bytes))], [calls.map((c) => [c.target, true, c.data])]);
}

export function decodeAggregate3(data: string): { success: boolean; data: string }[] {
  const [v] = decode([AGG_RESULT], data);
  return (v as AbiValue[][]).map((r) => ({ success: r[0] as boolean, data: r[1] as string }));
}

// ---------- reads ----------

export interface Found {
  readonly order: string;
  readonly shape: Shape;
  readonly standard: Standard;
  readonly block: number;
  readonly tx: string;
  readonly amount: bigint;
  readonly judge: string;
  readonly termsHash: string;
}

/** Step 1 and 2: `Opened` with topic 2 = seller, kept only where the emitter carries an Eravon proxy code hash. */
export async function findOrders(
  rpc: Rpc, chain: Chain, seller: string, from: number, to: number,
  onProgress?: (done: number, total: number) => void,
): Promise<{ orders: Found[]; ignored: number }> {
  const logs = await getLogs(rpc, { topics: [TOPIC.Opened, null, addressTopic(seller)] }, from, to, onProgress);
  const opened = logs.map(decodeOpened);
  const emitters = [...new Set(opened.map((o) => o.order))];
  const codes = await rpc.listMany(emitters.map((a) => ({ method: 'eth_getCode', params: [a, 'latest'] })));
  const rowOf = new Map<string, EravonRow>();
  emitters.forEach((a, i) => {
    const code = codes[i];
    if (code instanceof RpcError) throw code;
    if (typeof code !== 'string' || code === '0x') return;
    const row = rowByCodeHash(chain, keccakHex(hexToBytes(code)));
    if (row) rowOf.set(a, row);
  });
  const orders: Found[] = [];
  let ignored = 0;
  const once = new Set<string>();
  for (const o of opened) {
    const row = rowOf.get(o.order);
    if (!row) {
      ignored++;
      continue;
    }
    if (once.has(o.order)) continue; // an instance opens once (Eravon.sol, AlreadyInitialized)
    once.add(o.order);
    orders.push({ order: o.order, shape: row.shape, standard: row.standard, block: o.block, tx: o.tx, amount: o.amount, judge: o.judge, termsHash: o.termsHash });
  }
  return { orders, ignored };
}

export type TermsRead = { ok: true; terms: SellerTerms } | { ok: false; reason: 'terms-not-readable' };

/** Step 3: the order's terms from the calldata of the transaction that emitted Opened. */
export async function readTerms(rpc: Rpc, orders: readonly Found[], seller: string): Promise<TermsRead[]> {
  const txs = await rpc.listMany(orders.map((o) => ({ method: 'eth_getTransactionByHash', params: [o.tx] })));
  return orders.map((o, i): TermsRead => {
    const tx = txs[i] as { to?: string | null; input?: string } | RpcError | null;
    // Only `to` and `input` are read; the rest of the transaction is dropped here.
    if (!tx || tx instanceof RpcError || !sameAddress(tx.to ?? null, o.order) || typeof tx.input !== 'string') {
      return { ok: false, reason: 'terms-not-readable' };
    }
    try {
      const terms = decodeInit(tx.input, o.shape);
      if (!sameAddress(terms.sellerKey, seller) || terms.termsHash.toLowerCase() !== o.termsHash.toLowerCase() || terms.amount !== o.amount) {
        return { ok: false, reason: 'terms-not-readable' };
      }
      return { ok: true, terms };
    } catch {
      return { ok: false, reason: 'terms-not-readable' };
    }
  });
}

export interface OrderState {
  readonly phase: Phase | null;
  readonly claimedAt: number | null;
  /** From stage() on the current shape; null on trial or when unread. */
  readonly ended: boolean | null;
  readonly buyerBps: number | null;
  readonly owedToSplit: bigint | null;
}

/** Step 4: status(), stage() and owed(split, token) through Multicall3, in one call per 50 orders. */
export async function readState(
  rpc: Rpc, orders: readonly Found[], payout: (o: Found) => { split: string; token: string } | null,
): Promise<OrderState[]> {
  const out: OrderState[] = [];
  for (let i = 0; i < orders.length; i += 50) {
    const chunk = orders.slice(i, i + 50);
    const calls: { target: string; data: string }[] = [];
    for (const o of chunk) {
      calls.push({ target: o.order, data: SEL.status });
      calls.push({ target: o.order, data: o.shape === 'current' ? SEL.stage : SEL.status });
      const p = payout(o);
      calls.push({
        target: o.order,
        data: p ? encodeCall(SEL.owedOrder, [T.address, T.address], [p.split, p.token]) : SEL.status,
      });
    }
    const ret = await rpc.list('eth_call', [{ to: MULTICALL3, data: encodeAggregate3(calls) }, 'latest']);
    const res = decodeAggregate3(ret as string);
    if (res.length !== calls.length) throw new AbiError('multicall: wrong length');
    chunk.forEach((o, k) => {
      const [st, sg, ow] = [res[3 * k]!, res[3 * k + 1]!, res[3 * k + 2]!];
      let phase: Phase | null = null;
      let claimedAt: number | null = null;
      let ended: boolean | null = null;
      let buyerBps: number | null = null;
      let owedToSplit: bigint | null = null;
      try {
        if (st.success) ({ phase, claimedAt } = decodeStatus(st.data, o.shape));
      } catch { /* unread */ }
      try {
        if (o.shape === 'current' && sg.success) ({ ended, buyerBps } = decodeStage(sg.data));
      } catch { /* unread */ }
      try {
        if (payout(o) && ow.success) owedToSplit = decode([T.uint(256)], ow.data)[0] as bigint;
      } catch { /* unread */ }
      out.push({ phase, claimedAt: claimedAt || null, ended, buyerBps: ended ? buyerBps : null, owedToSplit });
    });
  }
  return out;
}

export interface OrderEvents {
  refundCause: number | null;
  closedBlock: number | null;
  settledBps: number | null;
  ruledRung: number | null;
  lapsed: { bps: number | null; rung: number | null } | null;
  resigned: boolean;
  disputed: boolean;
  deliveryClaimed: boolean;
  sweptToSplit: bigint;
}

/** Step 5: the order's own events, and `Swept` only where `who` is the order's split. */
export async function readOrderEvents(
  rpc: Rpc, orders: readonly Found[], splitOf: (order: string) => string | null, to: number,
): Promise<Map<string, OrderEvents>> {
  const ev = new Map<string, OrderEvents>();
  for (const o of orders) {
    ev.set(o.order, {
      refundCause: null, closedBlock: null, settledBps: null, ruledRung: null, lapsed: null,
      resigned: false, disputed: false, deliveryClaimed: false, sweptToSplit: 0n,
    });
  }
  if (orders.length === 0) return ev;
  const from = Math.min(...orders.map((o) => o.block));
  const kinds = [TOPIC.Refunded, TOPIC.Closed, TOPIC.Settled, TOPIC.Ruled, TOPIC.Lapsed, TOPIC.LapsedTrial, TOPIC.Resigned, TOPIC.Disputed, TOPIC.DeliveryClaimed];
  const addrs = orders.map((o) => o.order);
  const splits = [...new Set(orders.map((o) => splitOf(o.order)).filter((s): s is string => !!s))];
  for (let i = 0; i < addrs.length; i += 50) {
    const address = addrs.slice(i, i + 50);
    const logs = await getLogs(rpc, { address, topics: [kinds] }, from, to);
    for (const l of logs) {
      const e = ev.get(l.address.toLowerCase());
      if (!e) continue;
      try {
        switch (l.topics[0]) {
          case TOPIC.Refunded: e.refundCause = num(decode([T.uint(8)], l.data)[0]!); break;
          case TOPIC.Closed: e.closedBlock = Number(BigInt(l.blockNumber)); break;
          case TOPIC.Settled: e.settledBps = num(decode([T.uint(16)], l.data)[0]!); break;
          case TOPIC.Ruled: e.ruledRung = num(decode([T.uint(64), T.bytes32], l.data)[0]!); break;
          case TOPIC.Lapsed: e.lapsed = { bps: num(decode([T.uint(16)], l.data)[0]!), rung: null }; break;
          case TOPIC.LapsedTrial: e.lapsed = { bps: null, rung: num(decode([T.uint(64)], l.data)[0]!) }; break;
          case TOPIC.Resigned: e.resigned = true; break;
          case TOPIC.Disputed: e.disputed = true; break;
          case TOPIC.DeliveryClaimed: e.deliveryClaimed = true; break;
        }
      } catch { /* a malformed log of a genuine order: left unread */ }
    }
    for (const split of splits) {
      const swept = await getLogs(rpc, { address, topics: [TOPIC.Swept, addressTopic(split)] }, from, to);
      for (const l of swept) {
        const e = ev.get(l.address.toLowerCase());
        if (!e || !sameAddress(splitOf(l.address.toLowerCase()), split)) continue;
        try {
          e.sweptToSplit += decode([T.address, T.uint(256)], l.data)[1] as bigint;
        } catch { /* left unread */ }
      }
    }
  }
  return ev;
}

// ---------- listings on the board ----------

export interface Listing {
  readonly termsHash: string;
  readonly logic: string;
  readonly token: string;
  readonly sellerPayout: string;
  readonly amount: bigint;
  readonly deliveryWindow: number;
  readonly confirmWindow: number;
  readonly ladder: readonly Rung[];
  readonly expiry: number;
  readonly goods: string | null;
  readonly tx: string;
  readonly logIndex: number;
}

export async function sha256Hex(bytes: Uint8Array): Promise<string> {
  const d = await crypto.subtle.digest('SHA-256', bytes as BufferSource);
  return `0x${[...new Uint8Array(d)].map((b) => b.toString(16).padStart(2, '0')).join('')}`;
}

/** The first line of `goods_md` in a terms document's machine block (eravon.terms/1 §2.2, §2.3), at most 120 characters. */
export function goodsLine(inlineMd: string): string | null {
  const lines = inlineMd.split('\n');
  const open = lines.indexOf('```eravon.terms/1');
  if (open < 0) return null;
  const close = lines.indexOf('```', open + 1);
  if (close < 0) return null;
  try {
    const block = JSON.parse(lines.slice(open + 1, close).join('\n')) as { goods_md?: unknown };
    if (typeof block.goods_md !== 'string') return null;
    const first = block.goods_md.split('\n').find((l) => l.trim() !== '') ?? '';
    return [...first.trim()].slice(0, 120).join('') || null;
  } catch {
    return null;
  }
}

const dec = new TextDecoder('utf-8', { fatal: true });
const isInt = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v) && v >= 0;
const isHex = (v: unknown, n: number): v is string => typeof v === 'string' && new RegExp(`^0x[0-9a-fA-F]{${n}}$`).test(v);

/**
 * Parses one board document as the seller's listing. Reads the numbers
 * only: no signature, judge or quote check (docs/design/check.md, "Before buying").
 */
export async function parseListing(document: string, chain: Chain, seller: string): Promise<Omit<Listing, 'tx' | 'logIndex'> | null> {
  let j: Record<string, unknown>;
  try {
    j = JSON.parse(dec.decode(hexToBytes(document))) as Record<string, unknown>;
  } catch {
    return null;
  }
  if (!j || typeof j !== 'object' || j.v !== 'eravon.listing/1' || j.chainId !== chain.id) return null;
  const terms = j.terms as Record<string, unknown> | undefined;
  const order = j.order as Record<string, unknown> | undefined;
  if (!terms || !order || typeof terms.inline_md !== 'string' || !isHex(terms.hash, 64)) return null;
  if (!isHex(j.logic, 40) || !isHex(j.token, 40) || !rowByLogic(chain, j.logic)) return null;
  if (!isHex(order.sellerKey, 40) || !sameAddress(order.sellerKey, seller)) return null;
  if (!isHex(order.sellerPayout, 40) || typeof order.amount !== 'string' || !/^[1-9][0-9]*$/.test(order.amount)) return null;
  if (!isInt(order.deliveryWindow) || !isInt(order.confirmWindow) || !isInt(order.expiry) || !Array.isArray(order.ladder)) return null;
  const ladder: Rung[] = [];
  for (const r of order.ladder as Record<string, unknown>[]) {
    if (!r || !isInt(r.buyerBps) || !isInt(r.sellerBps) || !isInt(r.feeBearer)) return null;
    ladder.push({ buyerBps: r.buyerBps, sellerBps: r.sellerBps, feeBearer: r.feeBearer });
  }
  if (ladder.length === 0) return null;
  const hash = await sha256Hex(new TextEncoder().encode(terms.inline_md));
  if (hash !== terms.hash.toLowerCase()) return null;
  return {
    termsHash: hash,
    logic: j.logic,
    token: j.token,
    sellerPayout: order.sellerPayout,
    amount: BigInt(order.amount),
    deliveryWindow: order.deliveryWindow,
    confirmWindow: order.confirmWindow,
    ladder,
    expiry: order.expiry,
    goods: goodsLine(terms.inline_md),
  };
}

export type ListingsRead =
  | { ok: true; all: Listing[]; onSale: Listing[] }
  | { ok: false; reason: 'board-not-eravon' };

/**
 * Step 8: the seller's own posts on the board. Every listing, and those on sale now: not revoked, not expired, and
 * on the current contract, as a listing on an earlier one takes no new order (Eravon v0.1.7 E_A1_PAST_LISTING). */
export async function readListings(rpc: Rpc, chain: Chain, seller: string, from: number, to: number, now: number): Promise<ListingsRead> {
  const code = await rpc.list('eth_getCode', [BOARD, 'latest']);
  if (typeof code !== 'string' || keccakHex(hexToBytes(code)) !== BOARD_CODE_HASH) return { ok: false, reason: 'board-not-eravon' };
  const logs = await getLogs(rpc, { address: BOARD, topics: [TOPIC.Posted, addressTopic(seller)] }, from, to);
  const all: Listing[] = [];
  const byHash = new Map<string, Listing>();
  for (const l of logs) {
    if (!sameAddress(l.address, BOARD)) continue;
    let doc: string;
    try {
      doc = decode([T.bytes], l.data)[0] as string;
    } catch {
      continue;
    }
    const parsed = await parseListing(doc, chain, seller);
    if (!parsed) continue;
    const listing: Listing = { ...parsed, tx: l.transactionHash, logIndex: Number(BigInt(l.logIndex)) };
    all.push(listing);
    byHash.set(listing.termsHash, listing); // the latest post of one document wins
  }
  const live = [...byHash.values()].filter((x) => x.expiry >= now && rowByLogic(chain, x.logic)?.standard === 'current');
  const revoked = await rpc.listMany(live.map((x) => ({
    method: 'eth_call',
    params: [{ to: rowByLogic(chain, x.logic)!.logic, data: encodeCall(SEL.revoked, [T.address, T.bytes32], [seller, x.termsHash]) }, 'latest'],
  })));
  const onSale = live.filter((_, i) => {
    const r = revoked[i];
    if (r instanceof RpcError || typeof r !== 'string') return false;
    try {
      return decode([T.bool], r)[0] === false;
    } catch {
      return false;
    }
  });
  return { ok: true, all, onSale };
}

/** The seller's listing for one terms hash, from the listings read. */
export function listingFor(all: readonly Listing[], termsHash: string): Listing | undefined {
  return all.find((l) => l.termsHash === termsHash.toLowerCase());
}
