// A synthetic chain behind a fake `fetch`, for the offline tests. It answers
// the JSON-RPC methods sulam-check uses from an in-memory model. Every
// address comes from keys.json; buyers' keys and payouts are the roles whose
// names start with "buyer".

import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  SEL, T, TOPIC, addressTopic, decode, encode, encodeCall, eventTopic, hexToBytes, bytesToHex, type AbiValue,
} from '../../src/core/abi.ts';
import { BOARD, MULTICALL3, chainByKey } from '../../src/core/chains.ts';
import type { FetchLike } from '../../src/core/rpc.ts';
import { SPLIT_INITCODE } from '../../src/core/split-initcode.ts';
import { constructorArgs, createAddress } from '../../src/core/split.ts';

const here = dirname(fileURLToPath(import.meta.url));
export const K = JSON.parse(readFileSync(join(here, 'keys.json'), 'utf8')) as Record<string, string>;
// The splits are created by the seller's key with nonces 0 and 1, so their
// creation can be proved (docs/design/split.md#proving-a-split).
K.split = createAddress(K.seller!, 0n);
K.split2 = createAddress(K.seller!, 1n);
export const BUYER_ADDRESSES = Object.entries(K).filter(([k]) => k.startsWith('buyer')).map(([, v]) => v);
export const BOARD_CODE = readFileSync(join(here, 'board-runtime.hex'), 'utf8').trim();
export const SPLIT_CODE = readFileSync(join(here, 'split-runtime.hex'), 'utf8').trim();

export const SEPOLIA = chainByKey('sepolia')!;
export const USDC = SEPOLIA.tokens[0]!.address;
export const XRAY = '0xDc3Fe44F0f25D13CACb1C4896CD0D321df3146Ee';
const CURRENT = SEPOLIA.eravon[0]!;
const EARLIER = SEPOLIA.eravon[1]!;
const TRIAL = SEPOLIA.eravon[2]!;

/** The proxy runtime Eravon's constructor writes (Eravon.sol: RUNTIME_PREFIX ‖ logic ‖ RUNTIME_SUFFIX). */
export function proxyCode(logic: string): string {
  return `0x363d3d373d3d3d363d73${logic.slice(2).toLowerCase()}5af43d82803e903d91602b57fd5bf3`;
}

const h32 = (n: number | bigint) => `0x${BigInt(n).toString(16).padStart(64, '0')}`;
const Z = '0x0000000000000000000000000000000000000000';
const hex = (n: number) => `0x${n.toString(16)}`;
const lc = (s: string) => s.toLowerCase();

export interface Rung { buyerBps: number; sellerBps: number; feeBearer: number }
export const LADDER2: Rung[] = [{ buyerBps: 0, sellerBps: 10000, feeBearer: 0 }, { buyerBps: 10000, sellerBps: 0, feeBearer: 1 }];
export const LADDER5: Rung[] = [0, 2500, 5000, 7500, 10000].map((b, i) => ({ buyerBps: b, sellerBps: 10000 - b, feeBearer: i ? 1 : 0 }));

export interface OrderSpec {
  address: string;
  shape?: 'current' | 'trial';
  buyer: string;
  buyerPayout: string;
  amount: bigint;
  confirmWindow?: number;
  ladder?: Rung[];
  payout?: string;
  token?: string;
  judge?: string;
  guild?: string;
  termsHash?: string;
  block: number;
  /** 0 none … 9 lapsed (Eravon.sol, enum Phase). */
  phase: number;
  claimedAt?: number;
  buyerBps?: number;
  events?: { topic: string; data: string; block: number }[];
  paidToSplit?: bigint;
  /** Send init through another contract: `to` is not the order. */
  viaOther?: boolean;
  /** On the contract before Eravon 0.1.7. */
  earlier?: boolean;
}

interface Log { address: string; topics: string[]; data: string; blockNumber: number; transactionHash: string; logIndex: number }

export interface SplitSpec {
  address: string;
  code?: string;
  token: string;
  donationBps: number;
  donation: [string, number][];
  contributors: [string, number][];
  revert?: string[];
  /**
   * How the split was created. Default: a plain creation by the seller's key
   * with the nonce that gives this address, the creation code and these
   * shares. null: no RecipientSet logs, so no creation is found.
   */
  creation?: null | { from?: string; nonce?: number; to?: string | null; input?: string; status?: string; contractAddress?: string; block?: number; twoTxs?: boolean };
}

const RECIPIENT_SET = eventTopic('RecipientSet(address,uint256,bool)');

export class FakeChain {
  head = 12_100_000;
  code = new Map<string, string>();
  logs: Log[] = [];
  txs = new Map<string, { to: string | null; input: string; from: string; nonce?: string }>();
  receipts = new Map<string, { logs: { address: string; topics: string[]; data: string }[]; status?: string; contractAddress?: string | null }>();
  orders = new Map<string, OrderSpec>();
  splits = new Map<string, SplitSpec>();
  revokedSet = new Set<string>();
  /** eth_getLogs refuses ranges wider than this (test 14). */
  maxRange = Infinity;
  /** Refuse JSON-RPC batches. */
  noBatch = false;
  /** HTTP 429 for the next n requests. */
  fail429 = 0;
  private nTx = 0;

  constructor() {
    this.code.set(lc(BOARD), BOARD_CODE);
    this.code.set(lc(USDC), '0x6080');
  }

  time(block: number): number {
    return 1_760_000_000 + block * 12;
  }

  private txHash(): string {
    return h32(0xabc000 + ++this.nTx);
  }

  private pushLog(l: Omit<Log, 'logIndex' | 'transactionHash'> & { transactionHash?: string }): string {
    const transactionHash = l.transactionHash ?? this.txHash();
    this.logs.push({ ...l, transactionHash, logIndex: this.logs.length });
    return transactionHash;
  }

  addSplit(s: SplitSpec): void {
    this.splits.set(lc(s.address), s);
    this.code.set(lc(s.address), s.code ?? SPLIT_CODE);
    // Adding a split again replaces its creation.
    this.logs = this.logs.filter((l) => !(lc(l.address) === lc(s.address) && l.topics[0] === RECIPIENT_SET));
    if (s.creation === null) return;
    const c = s.creation ?? {};
    const from = c.from ?? K.seller!;
    let nonce = c.nonce;
    for (let n = 0; nonce === undefined && n < 16; n++) if (createAddress(from, BigInt(n)) === lc(s.address)) nonce = n;
    const views = {
      codeHash: '', token: s.token, donationBps: s.donationBps,
      donation: s.donation.map(([address, shareBps]) => ({ address, shareBps })),
      contributors: s.contributors.map(([address, shareBps]) => ({ address, shareBps })),
    };
    const block = c.block ?? 11_999_000;
    const tx = this.txHash();
    this.txs.set(tx, { to: c.to ?? null, from, nonce: hex(nonce ?? 99), input: c.input ?? `${SPLIT_INITCODE}${constructorArgs(views).slice(2)}` });
    this.receipts.set(tx, { logs: [], status: c.status ?? '0x1', contractAddress: c.contractAddress ?? lc(s.address) });
    [...s.donation.map((d) => [...d, true] as const), ...s.contributors.map((d) => [...d, false] as const)].forEach(([r, bps, don], i) => {
      const t = c.twoTxs && i > 0 ? this.txHash() : tx;
      this.pushLog({ address: s.address, topics: [RECIPIENT_SET, addressTopic(r)], data: encode([T.uint(256), T.bool], [BigInt(bps), don]), blockNumber: block, transactionHash: t });
    });
  }

  addOrder(o: OrderSpec): void {
    const shape = o.shape ?? 'current';
    const row = o.earlier ? EARLIER : shape === 'current' ? CURRENT : TRIAL;
    this.orders.set(lc(o.address), o);
    this.code.set(lc(o.address), proxyCode(row.logic));
    const ladder = o.ladder ?? LADDER2;
    const termsHash = o.termsHash ?? h32(0x7e);
    const judge = o.judge ?? (o.guild ? Z : K.judge!);
    const offer: AbiValue[] = [
      K.seller!, judge, o.guild ?? Z, o.payout ?? K.split!, K.seller!, o.token ?? USDC, o.amount, 604800n,
      BigInt(o.confirmWindow ?? 259200), 86400n, false, ladder.map((r) => [BigInt(r.buyerBps), BigInt(r.sellerBps), BigInt(r.feeBearer)]),
      termsHash, h32(0xaa), h32(0xbb), 7n, 1_900_000_000n,
    ];
    const OFFER = T.tuple(T.address, T.address, T.address, T.address, T.address, T.address, T.uint(256), T.uint(32), T.uint(32), T.uint(32), T.bool,
      T.array(T.tuple(T.uint(16), T.uint(16), T.uint(8))), T.bytes32, T.bytes32, T.bytes32, T.uint(256), T.uint(256));
    const termsType = shape === 'current'
      ? T.tuple(OFFER, T.address, T.address, T.uint(64), T.address)
      : T.tuple(OFFER, T.address, T.address, T.uint(64));
    const termsValue: AbiValue[] = shape === 'current' ? [offer, o.buyer, o.buyerPayout, 1_800_000_000n, Z] : [offer, o.buyer, o.buyerPayout, 1_800_000_000n];
    const input = encodeCall(shape === 'current' ? SEL.init : SEL.initTrial,
      [termsType, T.bytes, T.bytes, T.bytes, T.array(T.address), T.array(T.bytes32)],
      [termsValue, '0x12', `0x${'11'.repeat(65)}`, '0x', [], []]);
    const tx = this.txHash();
    this.txs.set(tx, { to: o.viaOther ? K.stranger! : o.address, input, from: o.buyer });
    this.pushLog({
      address: o.address,
      topics: [TOPIC.Opened, h32(0x5a), addressTopic(K.seller!), addressTopic(o.buyer)],
      data: encode([T.address, T.uint(256), T.bytes32], [judge, o.amount, termsHash]),
      blockNumber: o.block,
      transactionHash: tx,
    });
    // The funding transfer names the buyer: it exists on the chain, and the check must never ask for it.
    this.pushLog({
      address: o.token ?? USDC,
      topics: [TOPIC.Transfer, addressTopic(o.buyerPayout), addressTopic(o.address)],
      data: encode([T.uint(256)], [o.amount]),
      blockNumber: o.block - 1,
    });
    for (const e of o.events ?? []) this.pushLog({ address: o.address, topics: [e.topic], data: e.data, blockNumber: e.block });
    if (o.paidToSplit) this.transfer(o.address, o.payout ?? K.split!, o.paidToSplit, o.block + 100, o.token);
  }

  transfer(from: string, to: string, amount: bigint, block: number, token?: string): void {
    this.pushLog({
      address: token ?? USDC,
      topics: [TOPIC.Transfer, addressTopic(from), addressTopic(to)],
      data: encode([T.uint(256)], [amount]),
      blockNumber: block,
    });
  }

  /** A fake Opened from a contract with other code (test 4). */
  addFakeOpened(at: string, block: number): void {
    this.code.set(lc(at), '0x6001600055');
    this.pushLog({
      address: at,
      topics: [TOPIC.Opened, h32(1), addressTopic(K.seller!), addressTopic(K.buyer3!)],
      data: encode([T.address, T.uint(256), T.bytes32], [K.judge!, 1n, h32(0x7e)]),
      blockNumber: block,
    });
  }

  /** Posts a document on the board from `poster`. */
  post(poster: string, document: string, block: number, termsHash: string): void {
    const bytes = new TextEncoder().encode(document);
    const tx = this.txHash();
    const log = {
      address: BOARD,
      // EravonBoard.sol: hash = sha256(document)
      topics: [TOPIC.Posted, addressTopic(poster), termsHash, `0x${createHash('sha256').update(bytes).digest('hex')}`],
      data: encode([T.bytes], [bytesToHex(bytes)]),
    };
    this.pushLog({ ...log, blockNumber: block, transactionHash: tx });
    this.receipts.set(tx, { logs: [log] });
  }

  async postListing(opts: {
    poster?: string; block: number; expiry?: number; confirmWindow?: number; goods?: string; badHash?: boolean; payout?: string; ladder?: Rung[]; earlier?: boolean;
  }): Promise<{ termsHash: string; tx: string; docHash: string }> {
    const goods = opts.goods ?? 'Monthly plan, 200 GB';
    const block = JSON.stringify({ v: 'eravon.terms/1', goods_md: `${goods}\nmore lines`, chainId: SEPOLIA.id });
    const inline = `\`\`\`eravon.terms/1\n${block}\n\`\`\``;
    const d = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(inline));
    const hash = `0x${[...new Uint8Array(d)].map((b) => b.toString(16).padStart(2, '0')).join('')}`;
    const termsHash = opts.badHash ? h32(0xbad) : hash;
    const listing = {
      v: 'eravon.listing/1',
      chainId: SEPOLIA.id,
      token: USDC,
      logic: (opts.earlier ? EARLIER : CURRENT).logic,
      proxyCodeHash: (opts.earlier ? EARLIER : CURRENT).proxyCodeHash,
      terms: { hash: termsHash, inline_md: inline },
      order: {
        sellerKey: K.seller, sellerPayout: opts.payout ?? K.split, sellerFund: K.seller, amount: '5000000',
        deliveryWindow: 604800, confirmWindow: opts.confirmWindow ?? 259200, openWindow: 86400, buyerMayOpen: false,
        ladder: opts.ladder ?? LADDER2, nonce: 1, expiry: opts.expiry ?? 2_100_000_000,
      },
      judges: [{ address: K.judge, sig: '' }],
      guilds: [],
    };
    this.post(opts.poster ?? K.seller!, JSON.stringify(listing), opts.block, termsHash);
    const last = this.logs.at(-1)!;
    return { termsHash: hash, tx: last.transactionHash, docHash: last.topics[3]! };
  }

  revoke(termsHash: string): void {
    this.revokedSet.add(lc(termsHash));
  }

  // ---------- answering ----------

  private call(to: string, data: string): { ok: boolean; ret: string } {
    const sel = data.slice(0, 10);
    const args = `0x${data.slice(10)}`;
    if (lc(to) === lc(MULTICALL3) && sel === SEL.aggregate3) {
      const [calls] = decode([T.array(T.tuple(T.address, T.bool, T.bytes))], args) as [AbiValue[][]];
      const res = calls.map((c) => {
        const r = this.call(c[0] as string, c[2] as string);
        return [r.ok, r.ok ? r.ret : '0x'] as AbiValue[];
      });
      return { ok: true, ret: encode([T.array(T.tuple(T.bool, T.bytes))], [res]) };
    }
    const o = this.orders.get(lc(to));
    if (o) {
      const shape = o.shape ?? 'current';
      if (sel === SEL.status) {
        const words: [ReturnType<typeof T.uint>, AbiValue][] = [
          [T.uint(8), BigInt(o.phase)], [T.uint(256), 1n], [T.uint(256), 0n], [T.uint(256), 0n], [T.uint(256), 0n], [T.uint(256), 0n],
          [T.uint(64), BigInt(o.claimedAt ?? 0)], [T.uint(64), 0n], [T.bool, false], [T.uint(64), 0n], [T.uint(64), 0n],
          [T.uint(256), 0n], [T.bytes32, h32(0)], [T.uint(256), 0n],
        ];
        if (shape === 'current') words.push([T.address, Z], [T.address, Z]);
        return { ok: true, ret: encode(words.map((w) => w[0]), words.map((w) => w[1])) };
      }
      if (sel === SEL.stage && shape === 'current') {
        const ended = o.phase >= 4;
        return {
          ok: true,
          ret: encode([T.address, T.address, T.bool, T.uint(16), T.address, T.bytes32], [K.seller!, o.buyer, ended, BigInt(ended ? o.buyerBps ?? 0 : 0), K.judge!, h32(0x5a)]),
        };
      }
      if (sel === SEL.owedOrder) return { ok: true, ret: encode([T.uint(256)], [0n]) };
      return { ok: false, ret: '0x' };
    }
    const s = this.splits.get(lc(to));
    if (s) {
      const name = Object.entries(SEL).find(([, v]) => v === sel)?.[0];
      if (!name || s.revert?.includes(name)) return { ok: false, ret: '0x' };
      switch (name) {
        case 'token': return { ok: true, ret: encode([T.address], [s.token]) };
        case 'donationBps': return { ok: true, ret: encode([T.uint(256)], [BigInt(s.donationBps)]) };
        case 'donationRecipients':
        case 'contributors': {
          const list = name === 'contributors' ? s.contributors : s.donation;
          return { ok: true, ret: encode([T.array(T.address), T.array(T.uint(256))], [list.map((x) => x[0]), list.map((x) => BigInt(x[1]))]) };
        }
        case 'totalOwed':
        case 'undistributed':
        case 'totalCredited':
        case 'totalWithdrawn':
        case 'owedSplit':
          return { ok: true, ret: encode([T.uint(256)], [0n]) };
      }
      return { ok: false, ret: '0x' };
    }
    if ([CURRENT, EARLIER, TRIAL].some((r) => lc(to) === lc(r.logic)) && sel === SEL.revoked) {
      const [, th] = decode([T.address, T.bytes32], args);
      return { ok: true, ret: encode([T.bool], [this.revokedSet.has(lc(th as string))]) };
    }
    return { ok: false, ret: '0x' };
  }

  private topicMatch(want: unknown, got: string | undefined): boolean {
    if (want === null || want === undefined) return true;
    if (Array.isArray(want)) return want.some((w) => lc(w as string) === lc(got ?? ''));
    return lc(want as string) === lc(got ?? '');
  }

  answer(method: string, params: unknown[]): { result?: unknown; error?: { code: number; message: string } } {
    switch (method) {
      case 'eth_blockNumber': return { result: hex(this.head) };
      case 'eth_getBlockByNumber': {
        const n = Number(BigInt(params[0] as string));
        return { result: { number: hex(n), timestamp: hex(this.time(n)) } };
      }
      case 'eth_getCode': return { result: this.code.get(lc(params[0] as string)) ?? '0x' };
      case 'eth_getTransactionByHash': return { result: this.txs.get(params[0] as string) ?? null };
      case 'eth_getTransactionReceipt': return { result: this.receipts.get(params[0] as string) ?? null };
      case 'eth_call': {
        const p = params[0] as { to: string; data: string };
        const r = this.call(p.to, p.data);
        return r.ok ? { result: r.ret } : { error: { code: 3, message: 'execution reverted' } };
      }
      case 'eth_getLogs': {
        const f = params[0] as { address?: string | string[]; topics: unknown[]; fromBlock: string; toBlock: string };
        const from = Number(BigInt(f.fromBlock));
        const to = Number(BigInt(f.toBlock));
        if (to - from + 1 > this.maxRange) return { error: { code: -32005, message: 'query returned more than 10000 results' } };
        const addrs = f.address === undefined ? null : (Array.isArray(f.address) ? f.address : [f.address]).map(lc);
        const result = this.logs
          .filter((l) => l.blockNumber >= from && l.blockNumber <= to)
          .filter((l) => !addrs || addrs.includes(lc(l.address)))
          .filter((l) => f.topics.every((w, i) => this.topicMatch(w, l.topics[i])))
          .map((l) => ({ ...l, blockNumber: hex(l.blockNumber), logIndex: hex(l.logIndex) }));
        return { result };
      }
      default: return { error: { code: -32601, message: 'method not found' } };
    }
  }

  /** A fetch that answers from this chain. `patch` can change one answer (test 13). */
  fetch(patch?: (method: string, params: unknown[], r: ReturnType<FakeChain['answer']>) => ReturnType<FakeChain['answer']>): FetchLike {
    return async (_url, init) => {
      if (this.fail429 > 0) {
        this.fail429--;
        return { status: 429, text: async () => 'slow down' };
      }
      const body = JSON.parse(init.body) as { id: number; method: string; params: unknown[] } | { id: number; method: string; params: unknown[] }[];
      if (Array.isArray(body) && this.noBatch) return { status: 400, text: async () => JSON.stringify({ jsonrpc: '2.0', id: null, error: { code: -32600, message: 'batch not allowed' } }) };
      const one = (b: { id: number; method: string; params: unknown[] }) => {
        let r = this.answer(b.method, b.params);
        if (patch) r = patch(b.method, b.params, r);
        return { jsonrpc: '2.0', id: b.id, ...r };
      };
      const out = Array.isArray(body) ? body.map(one) : one(body);
      return { status: 200, text: async () => JSON.stringify(out) };
    };
  }
}

export const ev = {
  refunded: (cause: number, block: number) => ({ topic: TOPIC.Refunded, data: encode([T.uint(8)], [BigInt(cause)]), block }),
  closed: (terminal: number, block: number) => ({ topic: TOPIC.Closed, data: encode([T.uint(8), T.uint(256), T.uint(256), T.uint(256), T.uint(256)], [BigInt(terminal), 0n, 0n, 0n, 0n]), block }),
  ruled: (rung: number, block: number) => ({ topic: TOPIC.Ruled, data: encode([T.uint(64), T.bytes32], [BigInt(rung), h32(9)]), block }),
  disputed: (block: number) => ({ topic: TOPIC.Disputed, data: '0x', block }),
  claimed: (block: number) => ({ topic: TOPIC.DeliveryClaimed, data: encode([T.bytes32], [h32(1)]), block }),
};

/** The standard Sepolia preview split: 3% to Xray, the rest to the operator. */
export function goodSplit(address = K.split!): SplitSpec {
  return { address, token: USDC, donationBps: 300, donation: [[XRAY, 300]], contributors: [[K.other!, 9700]] };
}

/**
 * The shop of tests 9 and 11: 2 released, 1 refunded by the shop, 1 ruled at
 * 25%, 1 open, 1 transfer into the split from elsewhere, 1 fake Opened, and
 * listings (one on sale, one revoked, one expired, one with a bad hash, one by another poster).
 */
export async function shop(): Promise<FakeChain> {
  const c = new FakeChain();
  c.addSplit(goodSplit());
  const base = 12_000_000;
  const plan = await c.postListing({ block: base + 1, goods: 'Monthly plan, 200 GB' });
  c.addOrder({ termsHash: plan.termsHash, address: K.order!, buyer: K.buyer!, buyerPayout: K.buyerPayout!, amount: 5_000_000n, block: base + 10, phase: 5, claimedAt: c.time(base + 20), buyerBps: 0, paidToSplit: 5_000_000n, events: [ev.claimed(base + 20), ev.closed(1, base + 50)] });
  c.addOrder({ address: K.order2!, buyer: K.buyer2!, buyerPayout: K.buyerPayout2!, amount: 5_000_000n, block: base + 30, phase: 5, buyerBps: 0, paidToSplit: 5_000_000n, events: [ev.closed(1, base + 60)] });
  const o3 = '0x00000000000000000000000000000000000c0003';
  const o4 = '0x00000000000000000000000000000000000c0004';
  const o5 = '0x00000000000000000000000000000000000c0005';
  c.addOrder({ address: o3, buyer: K.buyer3!, buyerPayout: K.buyerPayout3!, amount: 5_000_000n, block: base + 40, phase: 4, buyerBps: 10000, events: [ev.refunded(3, base + 70), ev.closed(0, base + 70)] });
  c.addOrder({ address: o4, buyer: K.buyer!, buyerPayout: K.buyerPayout!, amount: 5_000_000n, block: base + 80, phase: 7, buyerBps: 2500, ladder: LADDER5, paidToSplit: 3_750_000n, events: [ev.disputed(base + 85), ev.ruled(1, base + 90), ev.closed(3, base + 90)] });
  c.addOrder({ address: o5, buyer: K.buyer2!, buyerPayout: K.buyerPayout2!, amount: 5_000_000n, block: base + 95, phase: 1 });
  c.transfer(K.stranger!, K.split!, 1_000_000n, base + 99);
  c.addFakeOpened('0x00000000000000000000000000000000000fa4e0', base + 15);
  const revoked = await c.postListing({ block: base + 2, goods: 'Old plan' });
  c.revoke(revoked.termsHash);
  await c.postListing({ block: base + 3, goods: 'Expired plan', expiry: 1_000 });
  await c.postListing({ block: base + 4, goods: 'Bad hash', badHash: true });
  await c.postListing({ block: base + 5, goods: 'Repost by someone else', poster: K.stranger! });
  return c;
}

export { hexToBytes };
