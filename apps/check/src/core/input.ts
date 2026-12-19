// Naming a service (docs/design/check.md#naming-a-service): "#<chain>/0x<seller>[/from=<block>]",
// or an Eravon payment link (eravon.link/1 §3.2), resolved to its listing's chain and seller.

import { T, TOPIC, decode, hexToBytes, isAddress, isHash, sameAddress } from './abi.ts';
import { BOARD, chainById, chainByKey, type Chain } from './chains.ts';
import { sha256Hex } from './eravon.ts';
import type { Rpc } from './rpc.ts';

export class InputError extends Error {
  override name = 'InputError';
  readonly code: string;
  constructor(code: string) {
    super(code);
    this.code = code;
  }
}

export interface Service {
  readonly chain: Chain;
  readonly seller: string;
  readonly from: number | null;
}

/** "#base/0xabc…[/from=123]" or the same without "#". */
export function parseFragment(fragment: string): Service {
  const parts = fragment.replace(/^#/, '').split('/');
  if (parts.length < 2 || parts.length > 3) throw new InputError('bad-fragment');
  const chain = chainByKey(parts[0]!);
  if (!chain) throw new InputError('unknown-chain');
  const seller = parts[1]!;
  if (!isAddress(seller)) throw new InputError('bad-address');
  let from: number | null = null;
  if (parts.length === 3) {
    const m = /^from=([0-9]{1,15})$/.exec(parts[2]!);
    if (!m) throw new InputError('bad-from');
    from = Number(m[1]);
  }
  return { chain, seller, from };
}

export function fragmentOf(s: Service): string {
  return `#${s.chain.key}/${s.seller}${s.from !== null ? `/from=${s.from}` : ''}`;
}

export interface Link {
  readonly chainId: number;
  readonly tx: string;
  readonly hash: string;
}

const PREFIX = 'eravon://open?e=';
const B64URL = /^[A-Za-z0-9_-]+$/;

function base64urlDecode(s: string): Uint8Array {
  if (!s || !B64URL.test(s) || s.length % 4 === 1) throw new InputError('bad-base64');
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_';
  const out: number[] = [];
  let bits = 0;
  let acc = 0;
  for (const ch of s) {
    acc = (acc << 6) | alphabet.indexOf(ch);
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out.push((acc >> bits) & 0xff);
    }
  }
  if ((acc & ((1 << bits) - 1)) !== 0) throw new InputError('bad-base64'); // unused bits must be zero (§3.2)
  return new Uint8Array(out);
}

/** decodeLink (eravon.link/1 §3.2) and the members of §3.1. */
export function parseLink(text: string): Link {
  if (!text.startsWith(PREFIX)) throw new InputError('bad-link-prefix');
  const bytes = base64urlDecode(text.slice(PREFIX.length));
  let j: Record<string, unknown>;
  try {
    j = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes)) as Record<string, unknown>;
  } catch {
    throw new InputError('bad-link');
  }
  if (!j || typeof j !== 'object' || Array.isArray(j)) throw new InputError('bad-link');
  const keys = Object.keys(j).sort().join(',');
  if (keys !== 'chainId,hash,tx,v') throw new InputError('bad-link');
  if (j.v !== 'eravon.link/1') throw new InputError('bad-link-v');
  if (typeof j.chainId !== 'number' || !Number.isSafeInteger(j.chainId)) throw new InputError('bad-link');
  if (typeof j.tx !== 'string' || !isHash(j.tx) || typeof j.hash !== 'string' || !isHash(j.hash)) throw new InputError('bad-link');
  return { chainId: j.chainId, tx: j.tx, hash: j.hash.toLowerCase() };
}

export function chainOfLink(link: Link): Chain {
  const chain = chainById(link.chainId);
  if (!chain) throw new InputError('unknown-chain');
  return chain;
}

/** Fetches the receipt of the link's transaction, takes the board's Posted log with the link's hash, and reads the listing's seller. */
export async function resolveLink(rpc: Rpc, link: Link): Promise<Service> {
  const chain = chainOfLink(link);
  const receipt = (await rpc.list('eth_getTransactionReceipt', [link.tx])) as { logs?: { address: string; topics: string[]; data: string }[] } | null;
  const log = receipt?.logs?.find((l) => sameAddress(l.address, BOARD) && l.topics[0] === TOPIC.Posted && l.topics[3]?.toLowerCase() === link.hash);
  if (!log) throw new InputError('link-not-found');
  const doc = decode([T.bytes], log.data)[0] as string;
  const bytes = hexToBytes(doc);
  if ((await sha256Hex(bytes)) !== link.hash) throw new InputError('link-hash');
  let j: Record<string, unknown>;
  try {
    j = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes)) as Record<string, unknown>;
  } catch {
    throw new InputError('link-not-listing');
  }
  const seller = (j?.order as { sellerKey?: unknown } | undefined)?.sellerKey;
  if (j?.v !== 'eravon.listing/1' || j.chainId !== chain.id || typeof seller !== 'string' || !isAddress(seller)) {
    throw new InputError('link-not-listing');
  }
  return { chain, seller, from: null };
}
