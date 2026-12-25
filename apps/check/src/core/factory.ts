// The split factory (docs/design/split-factory.md): its recorded address and
// runtime code hash, the CREATE2 rule, the calls the split page sends, and
// the proof of a split it created ("Proving a split made by the factory").
//
// This is the only place in apps/ that holds the factory's address and code
// hash. A test (test/factory.test.ts) compares both with the release assets
// server/installer/assets/sulam-split-factory.address and
// sulam-split-factory.runtime.hex once they exist.

import { T, encode, encodeCall, hexToBytes, isAddress, keccakHex, selector } from './abi.ts';
import type { Proof, SplitViews } from './split.ts';

const ZERO_ADDRESS = '0x0000000000000000000000000000000000000000';
const ZERO_HASH = `0x${'00'.repeat(32)}`;

// server/installer/assets/sulam-split-factory.address
export const FACTORY_ADDRESS = '0x779d8e7A67897cF81494f46B3BCaf34683274088';

// keccak-256 of server/installer/assets/sulam-split-factory.runtime.hex
export const FACTORY_CODE_HASH = '0x7a16526ed281cc49aae777b8bfd57f4c432239d885fef7c6625e9d2c295a3c0a';

/** Whether this build knows a factory. Until it does, nothing is proved or sent through one. */
export function factoryRecorded(address = FACTORY_ADDRESS, codeHash = FACTORY_CODE_HASH): boolean {
  return isAddress(address) && address.toLowerCase() !== ZERO_ADDRESS && codeHash.toLowerCase() !== ZERO_HASH;
}

/** The token and the shares: SulamSplit's constructor arguments, in its order. */
export type Shares = Pick<SplitViews, 'token' | 'donation' | 'contributors'>;

const ARG_TYPES = [T.address, T.array(T.address), T.array(T.uint(256)), T.array(T.address), T.array(T.uint(256))];

function argValues(s: Shares) {
  return [
    s.token,
    s.donation.map((d) => d.address), s.donation.map((d) => BigInt(d.shareBps)),
    s.contributors.map((d) => d.address), s.contributors.map((d) => BigInt(d.shareBps)),
  ];
}

/** abi.encode(token, donationRecipients, donationShares, contributors, contributorShares). */
export function splitArgs(s: Shares): string {
  return encode(ARG_TYPES, argValues(s));
}

/** The factory's salt: keccak256(args). */
export function splitSalt(s: Shares): string {
  return keccakHex(hexToBytes(splitArgs(s)));
}

/** The address CREATE2 gives: keccak256(0xff ‖ deployer ‖ salt ‖ initCodeHash)[12:], lower case. */
export function create2Address(deployer: string, salt: string, initCodeHash: string): string {
  const bytes = new Uint8Array([0xff, ...hexToBytes(deployer), ...hexToBytes(salt), ...hexToBytes(initCodeHash)]);
  if (bytes.length !== 85) throw new Error('create2: bad lengths');
  return `0x${keccakHex(bytes).slice(26)}`;
}

/** The split the factory makes for these shares, from SulamSplit's creation code (without arguments). */
export function predictSplit(factory: string, creationCode: string, s: Shares): string {
  const args = splitArgs(s);
  const initHash = keccakHex(hexToBytes(`${creationCode}${args.slice(2)}`));
  return create2Address(factory, keccakHex(hexToBytes(args)), initHash);
}

const SIG_ARGS = '(address,address[],uint256[],address[],uint256[])';
export const FACTORY_SEL = {
  create: selector(`create${SIG_ARGS}`),
  predict: selector(`predict${SIG_ARGS}`),
} as const;

/** Calldata of `create(token, donationRecipients, donationShares, contributors, contributorShares)`. */
export function createCalldata(s: Shares): string {
  return encodeCall(FACTORY_SEL.create, ARG_TYPES, argValues(s));
}

/** Calldata of `predict(…)`, the same arguments. */
export function predictCalldata(s: Shares): string {
  return encodeCall(FACTORY_SEL.predict, ARG_TYPES, argValues(s));
}

/**
 * The factory proof: the split's own views (read on two endpoints that
 * agree), the recorded factory and the released creation code give the
 * split's address by CREATE2. The caller has checked the runtime code hash.
 * null when no recorded factory and creation code give this address; the
 * caller then tries the creation-transaction proof.
 */
export function proveByFactory(
  split: string, views: SplitViews, factories: readonly string[], creationCodes: readonly string[],
): Proof | null {
  const want = split.toLowerCase();
  for (const f of factories) {
    if (!isAddress(f) || f.toLowerCase() === ZERO_ADDRESS) continue;
    for (const c of creationCodes) {
      if (predictSplit(f, c, views) === want) return { ok: true, factory: f };
    }
  }
  return null;
}
