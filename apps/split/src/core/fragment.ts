// The part after `#` in the link the installer prints
// (docs/design/split-factory.md#the-split-page). The browser never sends it
// to the web host. It only fills the form: nothing is read or sent because
// of it.
//
// Format, version 1:
//
//   v=1&chain=<chain id>&token=<address>&d=<address>:<bps>[,<address>:<bps>…][&c=<address>:<bps>[,…]]
//
// - Fields are `key=value`, joined by `&`. Each key at most once, in any
//   order. No other keys.
// - `v`: the format version, `1`.
// - `chain`: the chain id in decimal (8453 Base, 10 OP Mainnet, 1 Ethereum
//   mainnet, 11155111 Sepolia).
// - `token`: the token's address (USDC or USDT on that chain).
// - `d`: the donation recipients, one or more, joined by `,`. Each is
//   `<address>:<bps>`, the share in basis points: a whole number from 1 to
//   10000, no leading zeros.
// - `c`: the co-owners (the split's contributors), the same form. May be
//   empty (`c=`) or left out.
// - An address is `0x` and 40 hex digits, in any case. Mixed case must be a
//   valid EIP-55 checksum.
// - Recipients keep their order: it is the order of SulamSplit's constructor
//   arguments, and so it changes the split's address.
//
// Example:
//   v=1&chain=11155111&token=0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238&d=0xDc3Fe44F0f25D13CACb1C4896CD0D321df3146Ee:300&c=0xc3D8008aE66FeA0044187cc7cd0E3Fb202FD4041:9700

import { isAddress, keccakHex } from '../../../check/src/core/abi.ts';

export interface Recipient {
  readonly address: string;
  readonly shareBps: number;
}

/** What the link or the form says, before any check. */
export interface SplitInput {
  readonly chainId: number;
  readonly token: string;
  readonly donation: readonly Recipient[];
  readonly contributors: readonly Recipient[];
}

export class FragmentError extends Error {
  override name = 'FragmentError';
  readonly code: string;
  constructor(code: string, detail = '') {
    super(detail ? `${code}: ${detail}` : code);
    this.code = code;
  }
}

export const FRAGMENT_VERSION = '1';
const KEYS = new Set(['v', 'chain', 'token', 'd', 'c']);
const MAX_LENGTH = 8192;

/** EIP-55: the address with the checksum's letter case. */
export function toChecksum(address: string): string {
  if (!isAddress(address)) throw new FragmentError('bad-address', address);
  const lower = address.slice(2).toLowerCase();
  const hash = keccakHex(lower).slice(2);
  let out = '0x';
  for (let i = 0; i < 40; i++) out += parseInt(hash[i]!, 16) >= 8 ? lower[i]!.toUpperCase() : lower[i]!;
  return out;
}

/** An address in any one case, or in mixed case with a valid checksum. Returned checksummed. */
export function parseAddress(raw: string): string {
  const s = raw.trim();
  if (!isAddress(s)) throw new FragmentError('bad-address', s);
  const body = s.slice(2);
  const mixed = body !== body.toLowerCase() && body !== body.toUpperCase();
  const sum = toChecksum(s);
  if (mixed && sum !== s) throw new FragmentError('bad-checksum', s);
  return sum;
}

/** A share in basis points: 1 to 10000, no sign, no leading zeros. */
export function parseBps(raw: string): number {
  if (!/^[1-9][0-9]{0,4}$/.test(raw)) throw new FragmentError('bad-share', raw);
  const n = Number(raw);
  if (n > 10_000) throw new FragmentError('bad-share', raw);
  return n;
}

/** `<address>:<bps>` (the fragment), also `<address> <bps>` (a line of the form). */
export function parseRecipient(raw: string): Recipient {
  const m = /^\s*(\S+?)\s*[:\s]\s*(\S+)\s*$/.exec(raw);
  if (!m) throw new FragmentError('bad-recipient', raw);
  return { address: parseAddress(m[1]!), shareBps: parseBps(m[2]!) };
}

function recipients(raw: string): Recipient[] {
  if (raw === '') return [];
  return raw.split(',').map((r) => {
    if (!/^[^:\s]+:[^:\s]+$/.test(r)) throw new FragmentError('bad-recipient', r);
    return parseRecipient(r);
  });
}

/** Reads the fragment, with or without its `#`. Refuses anything not in the format above. */
export function parseFragment(hash: string): SplitInput {
  const s = hash.startsWith('#') ? hash.slice(1) : hash;
  if (s === '') throw new FragmentError('empty');
  if (s.length > MAX_LENGTH) throw new FragmentError('malformed', 'too long');
  const fields = new Map<string, string>();
  for (const part of s.split('&')) {
    const eq = part.indexOf('=');
    if (eq <= 0) throw new FragmentError('malformed', part);
    const key = part.slice(0, eq);
    const value = part.slice(eq + 1);
    if (!KEYS.has(key)) throw new FragmentError('unknown-key', key);
    if (fields.has(key)) throw new FragmentError('duplicate-key', key);
    fields.set(key, value);
  }
  const v = fields.get('v');
  if (v === undefined) throw new FragmentError('missing', 'v');
  if (v !== FRAGMENT_VERSION) throw new FragmentError('unsupported-version', v);
  const chain = fields.get('chain');
  if (chain === undefined) throw new FragmentError('missing', 'chain');
  if (!/^[1-9][0-9]{0,15}$/.test(chain)) throw new FragmentError('bad-chain', chain);
  const token = fields.get('token');
  if (token === undefined) throw new FragmentError('missing', 'token');
  const d = fields.get('d');
  if (d === undefined || d === '') throw new FragmentError('missing', 'd');
  return {
    chainId: Number(chain),
    token: parseAddress(token),
    donation: recipients(d),
    contributors: recipients(fields.get('c') ?? ''),
  };
}

/** The fragment for this input, without `#`. `c` is left out when there is no co-owner. */
export function formatFragment(input: SplitInput): string {
  const list = (rs: readonly Recipient[]) => rs.map((r) => `${toChecksum(r.address)}:${r.shareBps}`).join(',');
  const parts = [`v=${FRAGMENT_VERSION}`, `chain=${input.chainId}`, `token=${toChecksum(input.token)}`, `d=${list(input.donation)}`];
  if (input.contributors.length) parts.push(`c=${list(input.contributors)}`);
  return parts.join('&');
}

/** The lines of a form field, one recipient each; empty lines are skipped. */
export function parseLines(text: string): { recipients: Recipient[]; errors: { line: number; code: string }[] } {
  const recipients: Recipient[] = [];
  const errors: { line: number; code: string }[] = [];
  text.split('\n').forEach((raw, i) => {
    if (raw.trim() === '') return;
    try {
      recipients.push(parseRecipient(raw));
    } catch (e) {
      errors.push({ line: i + 1, code: e instanceof FragmentError ? e.code : 'bad-recipient' });
    }
  });
  return { recipients, errors };
}

/** The lines of a form field for these recipients. */
export function formatLines(rs: readonly Recipient[]): string {
  return rs.map((r) => `${toChecksum(r.address)} ${r.shareBps}`).join('\n');
}
