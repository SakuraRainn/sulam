// Reading sulam-split (contracts/split/src/SulamSplit.sol): its code, its
// views and its events, and the token transfers into it.

import { SEL, T, TOPIC, addressTopic, decode, encode, encodeCall, eventTopic, hexToBytes, keccakHex, type AbiValue } from './abi.ts';
import { Endpoint, Rpc, RpcError, UnreachableError, getLogs } from './rpc.ts';

/** What L1.1 and L1.2 read: the code hash and the share views. */
export interface SplitViews {
  readonly codeHash: string;
  readonly token: string;
  readonly donationBps: number;
  readonly donation: readonly { readonly address: string; readonly shareBps: number }[];
  readonly contributors: readonly { readonly address: string; readonly shareBps: number }[];
}

export type ViewsRead = { ok: true; views: SplitViews } | { ok: false; reason: 'read-failed' | 'no-code' | 'view-reverted' };

function pairs(data: string): { address: string; shareBps: number }[] {
  const [addrs, shares] = decode([T.array(T.address), T.array(T.uint(256))], data) as [AbiValue[], AbiValue[]];
  if (addrs.length !== shares.length) throw new RpcError(-32603, 'lengths differ');
  return addrs.map((a, i) => {
    const s = shares[i] as bigint;
    if (s > 10_000n) throw new RpcError(-32603, 'share out of range');
    return { address: a as string, shareBps: Number(s) };
  });
}

/** The verdict reads of one split, on one given endpoint (no failover). */
export async function readViews(endpoint: Endpoint, split: string): Promise<ViewsRead> {
  try {
    const [code, token, bps, donation, contributors] = await Rpc.onMany(endpoint, [
      { method: 'eth_getCode', params: [split, 'latest'] },
      { method: 'eth_call', params: [{ to: split, data: SEL.token }, 'latest'] },
      { method: 'eth_call', params: [{ to: split, data: SEL.donationBps }, 'latest'] },
      { method: 'eth_call', params: [{ to: split, data: SEL.donationRecipients }, 'latest'] },
      { method: 'eth_call', params: [{ to: split, data: SEL.contributors }, 'latest'] },
    ]);
    if (code instanceof RpcError || typeof code !== 'string') return { ok: false, reason: 'read-failed' };
    if (code === '0x') return { ok: false, reason: 'no-code' };
    for (const r of [token, bps, donation, contributors]) {
      if (r instanceof RpcError || typeof r !== 'string' || r === '0x') return { ok: false, reason: 'view-reverted' };
    }
    const bpsValue = decode([T.uint(256)], bps as string)[0] as bigint;
    if (bpsValue > 10_000n) return { ok: false, reason: 'view-reverted' };
    return {
      ok: true,
      views: {
        codeHash: keccakHex(hexToBytes(code)),
        token: decode([T.address], token as string)[0] as string,
        donationBps: Number(bpsValue),
        donation: pairs(donation as string),
        contributors: pairs(contributors as string),
      },
    };
  } catch (e) {
    if (e instanceof UnreachableError || e instanceof RpcError || (e as Error).name === 'AbiError') return { ok: false, reason: 'read-failed' };
    throw e;
  }
}

/** Same answer from two endpoints, compared field by field. */
export function sameViews(a: SplitViews, b: SplitViews): boolean {
  const norm = (v: SplitViews) => JSON.stringify({
    ...v,
    codeHash: v.codeHash.toLowerCase(),
    token: v.token.toLowerCase(),
    donation: v.donation.map((d) => [d.address.toLowerCase(), d.shareBps]),
    contributors: v.contributors.map((d) => [d.address.toLowerCase(), d.shareBps]),
  });
  return norm(a) === norm(b);
}

export interface SplitMoney {
  readonly perRecipient: Map<string, { credited: bigint | null; withdrawn: bigint | null; owed: bigint | null }>;
  readonly totalOwed: bigint | null;
  readonly undistributed: bigint | null;
  readonly withdrawals: { recipient: string; amount: bigint; block: number }[];
  /** Transfers into the split: each sender is kept only to tell an order of this seller from anything else. */
  readonly transfersIn: { from: string; amount: bigint; block: number }[];
}

/** The money views and the events of a split (list reads). */
export async function readMoney(
  rpc: Rpc, split: string, token: string, recipients: readonly string[], from: number, to: number,
): Promise<SplitMoney> {
  const word = (r: unknown): bigint | null => {
    if (r instanceof RpcError || typeof r !== 'string' || r === '0x') return null;
    try {
      return decode([T.uint(256)], r)[0] as bigint;
    } catch {
      return null;
    }
  };
  const calls = [
    { method: 'eth_call', params: [{ to: split, data: SEL.totalOwed }, 'latest'] },
    { method: 'eth_call', params: [{ to: split, data: SEL.undistributed }, 'latest'] },
  ];
  for (const r of recipients) {
    for (const sel of [SEL.totalCredited, SEL.totalWithdrawn, SEL.owedSplit]) {
      calls.push({ method: 'eth_call', params: [{ to: split, data: encodeCall(sel, [T.address], [r]) }, 'latest'] });
    }
  }
  const res = await rpc.listMany(calls);
  const perRecipient = new Map<string, { credited: bigint | null; withdrawn: bigint | null; owed: bigint | null }>();
  recipients.forEach((r, i) => {
    perRecipient.set(r.toLowerCase(), { credited: word(res[2 + 3 * i]), withdrawn: word(res[3 + 3 * i]), owed: word(res[4 + 3 * i]) });
  });

  const withdrawals: SplitMoney['withdrawals'] = [];
  for (const l of await getLogs(rpc, { address: split, topics: [TOPIC.Withdrawn] }, from, to)) {
    try {
      withdrawals.push({
        recipient: `0x${l.topics[1]!.slice(26)}`,
        amount: decode([T.uint(256)], l.data)[0] as bigint,
        block: Number(BigInt(l.blockNumber)),
      });
    } catch { /* left unread */ }
  }
  // Transfer with topic 2 = the split: money in. Never a query on an order's funding.
  const transfersIn: SplitMoney['transfersIn'] = [];
  for (const l of await getLogs(rpc, { address: token, topics: [TOPIC.Transfer, null, addressTopic(split)] }, from, to)) {
    try {
      if (l.topics.length !== 3) continue;
      transfersIn.push({
        from: `0x${l.topics[1]!.slice(26)}`.toLowerCase(),
        amount: decode([T.uint(256)], l.data)[0] as bigint,
        block: Number(BigInt(l.blockNumber)),
      });
    } catch { /* left unread */ }
  }
  return { perRecipient, totalOwed: word(res[0]), undistributed: word(res[1]), withdrawals, transfersIn };
}

// ---------- proving a split by its creation (docs/design/split.md#proving-a-split) ----------

const RECIPIENT_SET = eventTopic('RecipientSet(address,uint256,bool)');

/** The address CREATE gives: keccak(rlp([sender, nonce]))[12:]. */
export function createAddress(sender: string, nonce: bigint): string {
  const n = nonce === 0n ? new Uint8Array() : hexToBytes(`0x${nonce.toString(16).padStart(Math.ceil(nonce.toString(16).length / 2) * 2, '0')}`);
  const nonceRlp = n.length === 1 && n[0]! < 0x80 ? n : new Uint8Array([0x80 + n.length, ...n]);
  const payload = new Uint8Array([0x94, ...hexToBytes(sender), ...nonceRlp]);
  return `0x${keccakHex(new Uint8Array([0xc0 + payload.length, ...payload])).slice(26)}`;
}

/** The one ABI encoding of the constructor's arguments for these views. */
export function constructorArgs(v: Pick<SplitViews, 'token' | 'donation' | 'contributors'>): string {
  return encode(
    [T.address, T.array(T.address), T.array(T.uint(256)), T.array(T.address), T.array(T.uint(256))],
    [v.token, v.donation.map((d) => d.address), v.donation.map((d) => BigInt(d.shareBps)), v.contributors.map((d) => d.address), v.contributors.map((d) => BigInt(d.shareBps))],
  );
}

export type Proof =
  | { ok: true; tx: string }
  | { ok: true; factory: string }
  | { ok: false; status: 'fail' | 'unknown'; reason: string };

interface CreationFacts {
  to: string | null;
  from: string;
  nonce: string;
  input: string;
  status: string;
  contractAddress: string | null;
}

async function creationFacts(endpoint: Endpoint, tx: string): Promise<CreationFacts | null> {
  const [t, r] = await Rpc.onMany(endpoint, [
    { method: 'eth_getTransactionByHash', params: [tx] },
    { method: 'eth_getTransactionReceipt', params: [tx] },
  ]);
  if (!t || !r || t instanceof RpcError || r instanceof RpcError) return null;
  const tt = t as { to?: string | null; from?: string; nonce?: string; input?: string };
  const rr = r as { status?: string; contractAddress?: string | null };
  if (typeof tt.from !== 'string' || typeof tt.nonce !== 'string' || typeof tt.input !== 'string' || typeof rr.status !== 'string') return null;
  // Only the fields the proof needs; the rest of the answer is dropped here.
  return { to: tt.to ?? null, from: tt.from, nonce: tt.nonce, input: tt.input.toLowerCase(), status: rr.status, contractAddress: rr.contractAddress ?? null };
}

/**
 * Proves a split by the transaction that created it: a plain creation that
 * succeeded, whose receipt and sender-and-nonce both give the split's
 * address, and whose input is exactly sulam-split's creation code followed by
 * the constructor arguments the views show. The transaction is found by the
 * constructor's RecipientSet events. Read on two endpoints, which must agree.
 */
export async function proveCreation(
  rpc: Rpc, second: Endpoint | null, split: string, views: SplitViews, creationCodes: readonly string[], from: number, to: number,
): Promise<Proof> {
  const unknown = (reason: string): Proof => ({ ok: false, status: 'unknown', reason });
  const fail = (reason: string): Proof => ({ ok: false, status: 'fail', reason });
  if (!second) return unknown('no-cross-check');
  let txs: string[];
  try {
    const logs = await getLogs(rpc, { address: split, topics: [RECIPIENT_SET] }, from, to);
    txs = [...new Set(logs.map((l) => l.transactionHash.toLowerCase()))];
  } catch (e) {
    if (e instanceof RpcError || e instanceof UnreachableError) return unknown('read-failed');
    throw e;
  }
  if (txs.length === 0) return unknown('creation-not-found');
  if (txs.length > 1) return fail('creation-not-proved');
  const tx = txs[0]!;
  let a: CreationFacts | null;
  let b: CreationFacts | null;
  try {
    [a, b] = await Promise.all([creationFacts(rpc.main, tx), creationFacts(second, tx)]);
  } catch (e) {
    if (e instanceof UnreachableError) return unknown('read-failed');
    throw e;
  }
  if (!a) return unknown('read-failed');
  if (!b) return unknown('cross-check-failed');
  if (JSON.stringify({ ...a, from: a.from.toLowerCase(), contractAddress: a.contractAddress?.toLowerCase() ?? null })
    !== JSON.stringify({ ...b, from: b.from.toLowerCase(), contractAddress: b.contractAddress?.toLowerCase() ?? null })) {
    return unknown('endpoints-disagree');
  }
  if (a.to !== null || a.status !== '0x1') return fail('creation-not-proved');
  if (!a.contractAddress || a.contractAddress.toLowerCase() !== split.toLowerCase()) return fail('creation-not-proved');
  if (createAddress(a.from, BigInt(a.nonce)) !== split.toLowerCase()) return fail('creation-not-proved');
  const args = constructorArgs(views).slice(2);
  if (!creationCodes.some((c) => a!.input === `${c.toLowerCase()}${args}`)) return fail('creation-not-proved');
  return { ok: true, tx };
}
