// A small ABI codec for the few shapes sulam-check reads (docs/design/check.md#dependencies).
//
// Decoding refuses malformed input with an AbiError: it never reads out of
// bounds and never guesses. A `skip` type is read and checked like its inner
// type but yields no value, so a field such as a buyer key is never held by
// any decoded object.

import { keccak_256 } from '@noble/hashes/sha3.js';

export class AbiError extends Error {
  override name = 'AbiError';
}

// ---------- hex ----------

const HEX = /^0x([0-9a-fA-F]{2})*$/;

export function hexToBytes(hex: string): Uint8Array {
  if (typeof hex !== 'string' || !HEX.test(hex)) throw new AbiError('not hex');
  const out = new Uint8Array((hex.length - 2) / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(2 + i * 2, 4 + i * 2), 16);
  return out;
}

export function bytesToHex(b: Uint8Array): string {
  let s = '0x';
  for (const x of b) s += x.toString(16).padStart(2, '0');
  return s;
}

export function isAddress(s: string): boolean {
  return typeof s === 'string' && /^0x[0-9a-fA-F]{40}$/.test(s);
}

export function isHash(s: string): boolean {
  return typeof s === 'string' && /^0x[0-9a-fA-F]{64}$/.test(s);
}

export function sameAddress(a: string | null | undefined, b: string | null | undefined): boolean {
  return !!a && !!b && a.toLowerCase() === b.toLowerCase();
}

/** An address as a 32-byte topic. */
export function addressTopic(address: string): string {
  if (!isAddress(address)) throw new AbiError('not an address');
  return `0x${'0'.repeat(24)}${address.slice(2).toLowerCase()}`;
}

export function keccakHex(data: Uint8Array | string): string {
  const bytes = typeof data === 'string' ? new TextEncoder().encode(data) : data;
  return bytesToHex(keccak_256(bytes));
}

export function selector(signature: string): string {
  return keccakHex(signature).slice(0, 10);
}

export function eventTopic(signature: string): string {
  return keccakHex(signature);
}

// ---------- types ----------

export type AbiType =
  | { readonly t: 'uint'; readonly bits: number }
  | { readonly t: 'address' }
  | { readonly t: 'bool' }
  | { readonly t: 'bytes32' }
  | { readonly t: 'bytes' }
  | { readonly t: 'array'; readonly of: AbiType }
  | { readonly t: 'tuple'; readonly of: readonly AbiType[] }
  | { readonly t: 'skip'; readonly of: AbiType };

export const T = {
  uint: (bits: number): AbiType => ({ t: 'uint', bits }),
  address: { t: 'address' } as AbiType,
  bool: { t: 'bool' } as AbiType,
  bytes32: { t: 'bytes32' } as AbiType,
  bytes: { t: 'bytes' } as AbiType,
  array: (of: AbiType): AbiType => ({ t: 'array', of }),
  tuple: (...of: AbiType[]): AbiType => ({ t: 'tuple', of }),
  skip: (of: AbiType): AbiType => ({ t: 'skip', of }),
};

/** A decoded value: bigint, string (address, bytes32, bytes as hex), boolean, array, or null for a skipped field. */
export type AbiValue = bigint | string | boolean | null | readonly AbiValue[];

function inner(t: AbiType): AbiType {
  return t.t === 'skip' ? inner(t.of) : t;
}

function isDynamic(type: AbiType): boolean {
  const t = inner(type);
  if (t.t === 'bytes' || t.t === 'array') return true;
  if (t.t === 'tuple') return t.of.some(isDynamic);
  return false;
}

function headSize(type: AbiType): number {
  const t = inner(type);
  if (isDynamic(t)) return 32;
  if (t.t === 'tuple') return t.of.reduce((n, x) => n + headSize(x), 0);
  return 32;
}

// ---------- decoding ----------

const MAX_ITEMS = 1 << 16;

function readWord(data: Uint8Array, at: number): bigint {
  if (!Number.isSafeInteger(at) || at < 0 || at + 32 > data.length) throw new AbiError('read past the end');
  let v = 0n;
  for (let i = 0; i < 32; i++) v = (v << 8n) | BigInt(data[at + i]!);
  return v;
}

function readOffset(data: Uint8Array, at: number, base: number): number {
  const v = readWord(data, at);
  const target = BigInt(base) + v;
  if (target > BigInt(data.length)) throw new AbiError('offset out of range');
  return Number(target);
}

function decodeStatic(type: AbiType, data: Uint8Array, at: number): AbiValue {
  const w = readWord(data, at);
  switch (type.t) {
    case 'uint':
      if (w >> BigInt(type.bits) !== 0n) throw new AbiError(`uint${type.bits} out of range`);
      return w;
    case 'address':
      if (w >> 160n !== 0n) throw new AbiError('address out of range');
      return `0x${w.toString(16).padStart(40, '0')}`;
    case 'bool':
      if (w > 1n) throw new AbiError('bool out of range');
      return w === 1n;
    case 'bytes32':
      return `0x${w.toString(16).padStart(64, '0')}`;
    default:
      throw new AbiError('not a word type');
  }
}

function decodeAt(type: AbiType, data: Uint8Array, at: number): AbiValue {
  if (type.t === 'skip') {
    decodeAt(type.of, data, at);
    return null;
  }
  switch (type.t) {
    case 'bytes': {
      const len = readWord(data, at);
      if (len > BigInt(data.length - at - 32)) throw new AbiError('bytes past the end');
      return bytesToHex(data.subarray(at + 32, at + 32 + Number(len)));
    }
    case 'array': {
      const len = readWord(data, at);
      const each = headSize(type.of);
      if (len > BigInt(MAX_ITEMS) || len * BigInt(each) > BigInt(data.length - at - 32)) {
        throw new AbiError('array past the end');
      }
      return decodeSeq(Array(Number(len)).fill(type.of), data, at + 32);
    }
    case 'tuple':
      return decodeSeq(type.of, data, at);
    default:
      return decodeStatic(type, data, at);
  }
}

/** Head-and-tail sequence starting at `base` (a tuple's or an array's body). */
function decodeSeq(types: readonly AbiType[], data: Uint8Array, base: number): AbiValue[] {
  const out: AbiValue[] = [];
  let head = base;
  for (const ty of types) {
    if (isDynamic(ty)) {
      const target = readOffset(data, head, base);
      const v = decodeAt(ty, data, target);
      out.push(ty.t === 'skip' ? null : v);
      head += 32;
    } else {
      out.push(decodeAt(ty, data, head));
      head += headSize(ty);
    }
  }
  return out;
}

/** Decodes `data` (hex or bytes) as the given sequence of types. */
export function decode(types: readonly AbiType[], data: string | Uint8Array): AbiValue[] {
  const bytes = typeof data === 'string' ? hexToBytes(data) : data;
  return decodeSeq(types, bytes, 0);
}

// ---------- encoding ----------

function word(v: bigint): Uint8Array {
  if (v < 0n || v >> 256n !== 0n) throw new AbiError('word out of range');
  const out = new Uint8Array(32);
  for (let i = 31; i >= 0; i--) {
    out[i] = Number(v & 0xffn);
    v >>= 8n;
  }
  return out;
}

function concat(parts: readonly Uint8Array[]): Uint8Array {
  const n = parts.reduce((s, p) => s + p.length, 0);
  const out = new Uint8Array(n);
  let o = 0;
  for (const p of parts) {
    out.set(p, o);
    o += p.length;
  }
  return out;
}

function encodeValue(type: AbiType, v: AbiValue): Uint8Array {
  const t = inner(type);
  switch (t.t) {
    case 'uint': {
      if (typeof v !== 'bigint' || v >> BigInt(t.bits) !== 0n) throw new AbiError(`bad uint${t.bits}`);
      return word(v);
    }
    case 'address':
      if (typeof v !== 'string' || !isAddress(v)) throw new AbiError('bad address');
      return word(BigInt(v));
    case 'bool':
      if (typeof v !== 'boolean') throw new AbiError('bad bool');
      return word(v ? 1n : 0n);
    case 'bytes32':
      if (typeof v !== 'string' || !isHash(v)) throw new AbiError('bad bytes32');
      return word(BigInt(v));
    case 'bytes': {
      if (typeof v !== 'string') throw new AbiError('bad bytes');
      const b = hexToBytes(v);
      const pad = new Uint8Array((32 - (b.length % 32)) % 32);
      return concat([word(BigInt(b.length)), b, pad]);
    }
    case 'array': {
      if (!Array.isArray(v)) throw new AbiError('bad array');
      return concat([word(BigInt(v.length)), encodeSeq(Array(v.length).fill(t.of), v)]);
    }
    case 'tuple':
      if (!Array.isArray(v) || v.length !== t.of.length) throw new AbiError('bad tuple');
      return encodeSeq(t.of, v);
    default:
      throw new AbiError('bad type');
  }
}

function encodeSeq(types: readonly AbiType[], values: readonly AbiValue[]): Uint8Array {
  if (types.length !== values.length) throw new AbiError('arity');
  const heads: Uint8Array[] = [];
  const tails: Uint8Array[] = [];
  let tailOffset = types.reduce((n, t) => n + headSize(t), 0);
  types.forEach((ty, i) => {
    const enc = encodeValue(ty, values[i]!);
    if (isDynamic(ty)) {
      heads.push(word(BigInt(tailOffset)));
      tails.push(enc);
      tailOffset += enc.length;
    } else {
      heads.push(enc);
    }
  });
  return concat([...heads, ...tails]);
}

export function encode(types: readonly AbiType[], values: readonly AbiValue[]): string {
  return bytesToHex(encodeSeq(types, values));
}

/** Calldata: a selector (0x + 8 hex) followed by the encoded arguments. */
export function encodeCall(sel: string, types: readonly AbiType[], values: readonly AbiValue[]): string {
  return sel + encode(types, values).slice(2);
}

// ---------- the signatures sulam-check reads ----------
//
// Eravon v0.1.5 base/eravon-standard/src/Eravon.sol (and, for `trial`,
// crates/eravon-standard/past/trial/src/Eravon.sol), EravonBoard.sol;
// contracts/split/src/SulamSplit.sol; ERC-20; Multicall3.

const OFFER =
  '(address,address,address,address,address,address,uint256,uint32,uint32,uint32,bool,(uint16,uint16,uint8)[],bytes32,bytes32,bytes32,uint256,uint256)';

export const SIG = {
  // events
  Opened: 'Opened(bytes32,address,address,address,uint256,bytes32)',
  Closed: 'Closed(uint8,uint256,uint256,uint256,uint256)',
  Refunded: 'Refunded(uint8)',
  Swept: 'Swept(address,address,uint256)',
  Settled: 'Settled(uint16)',
  Ruled: 'Ruled(uint64,bytes32)',
  Lapsed: 'Lapsed(uint16)',
  LapsedTrial: 'Lapsed(uint64)',
  Resigned: 'Resigned(bytes32,uint8)',
  Disputed: 'Disputed()',
  DeliveryClaimed: 'DeliveryClaimed(bytes32)',
  Posted: 'Posted(address,bytes32,bytes32,bytes)',
  Revoked: 'Revoked(address,bytes32)',
  Withdrawn: 'Withdrawn(address,uint256)',
  Credited: 'Credited(address,uint256)',
  Distributed: 'Distributed(uint256,uint256)',
  Transfer: 'Transfer(address,address,uint256)',
  // functions
  init: `init((${OFFER},address,address,uint64,address),bytes,bytes,bytes,address[],bytes32[])`,
  initTrial: `init((${OFFER},address,address,uint64),bytes,bytes,bytes,address[],bytes32[])`,
  stage: 'stage()',
  status: 'status()',
  owedOrder: 'owed(address,address)',
  revoked: 'revoked(address,bytes32)',
  aggregate3: 'aggregate3((address,bool,bytes)[])',
  token: 'token()',
  donationBps: 'donationBps()',
  donationRecipients: 'donationRecipients()',
  contributors: 'contributors()',
  totalCredited: 'totalCredited(address)',
  totalWithdrawn: 'totalWithdrawn(address)',
  owedSplit: 'owed(address)',
  totalOwed: 'totalOwed()',
  undistributed: 'undistributed()',
} as const;

const EVENTS = [
  'Opened', 'Closed', 'Refunded', 'Swept', 'Settled', 'Ruled', 'Lapsed', 'LapsedTrial', 'Resigned',
  'Disputed', 'DeliveryClaimed', 'Posted', 'Revoked', 'Withdrawn', 'Credited', 'Distributed', 'Transfer',
] as const;

type EventName = (typeof EVENTS)[number];
type FnName = Exclude<keyof typeof SIG, EventName>;

export const TOPIC = Object.fromEntries(EVENTS.map((e) => [e, eventTopic(SIG[e])])) as Record<EventName, string>;

export const SEL = Object.fromEntries(
  (Object.keys(SIG) as (keyof typeof SIG)[])
    .filter((k): k is FnName => !(EVENTS as readonly string[]).includes(k))
    .map((k) => [k, selector(SIG[k])]),
) as Record<FnName, string>;
