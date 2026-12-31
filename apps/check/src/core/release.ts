// The release record that level 1 compares against (docs/design/check.md,
// "What it needs from the release record").
//
// - Sepolia uses the values built from this repository, labelled "Sepolia
//   test: compared with values built into sulam-check, not read from a
//   release record" (D11).
// - Every other chain uses the releases in recorded.ts, bundled at build
//   time. Each one counts only once its anchor is read on Ethereum mainnet
//   (`Anchored(author, hash)` on the Zikaron registry), from two endpoints.
// - Without such a release, L1.1 to L1.3 are "could not check".
//
// Nothing else in the check knows where the values come from: every other
// module sees only the `Release` type below.

import { addressTopic, eventTopic, hexToBytes, keccakHex } from './abi.ts';
import { ZIKARON_REGISTRY, chainByKey, type Chain } from './chains.ts';
import { FACTORY_ADDRESS, factoryRecorded } from './factory.ts';
import { RECORDED, RELEASE_KEYS, type RecordedRelease } from './recorded.ts';
import { Rpc, RpcError, UnreachableError, type RawLog, type RpcOptions } from './rpc.ts';
import { SPLIT_INITCODE } from './split-initcode.ts';

export interface Maintainer {
  readonly address: string;
  /** Shown only because the record names this address. */
  readonly name: string;
}

export interface Release {
  /** Shown in the conformance panel. */
  readonly label: { readonly en: string; readonly zh: string };
  readonly kind: 'sepolia-preview' | 'zikaron';
  /** Accepted runtime code hashes of sulam-split (L1.1). */
  readonly splitCodeHashes: readonly string[];
  /** Accepted creation codes of sulam-split, without constructor arguments (L1.1, docs/design/split.md#proving-a-split). */
  readonly splitCreationCodes: readonly string[];
  /** Recorded split factories: a split they created is proved by its CREATE2 address (docs/design/split-factory.md). */
  readonly splitFactories: readonly string[];
  /** The least donation share, in basis points (L1.2). */
  readonly minDonationBps: number;
  /** The maintainers' addresses on this chain (L1.2). */
  readonly maintainers: readonly Maintainer[];
  /** The required confirmation window, in seconds (L1.3, D5: exactly). */
  readonly confirmWindow: number;
  /** The last rung's buyer share, in basis points (L1.3, D6). */
  readonly lastRungBuyerBps: number;
  /** The tokens G4 allows on this chain. */
  readonly tokens: readonly string[];
  /** The Eravon proxy code hashes this release accepts. */
  readonly eravonProxyCodeHashes: readonly string[];
}

export type ReleaseLookup =
  | { readonly ok: true; readonly release: Release }
  | { readonly ok: false; readonly reason: 'no-release-recorded' | 'release-withdrawn' | 'anchor-unread' | 'anchor-not-found' };

/** sulam-split's code hash, built from contracts/split (contracts/split/README.md, "Code hash"). */
const SPLIT_CODE_HASH_PREVIEW = '0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab';

/** Xray (XTLS), docs/proposal/mechanisms.md#revenue-split-g2. */
const XRAY: Maintainer = { address: '0xDc3Fe44F0f25D13CACb1C4896CD0D321df3146Ee', name: 'Xray (XTLS)' };

function sepoliaPreview(chain: Chain): Release {
  return {
    label: {
      en: 'Sepolia test: compared with values built into sulam-check, not read from a release record',
      zh: 'Sepolia 测试：对照 sulam-check 内置的值，不是从发布记录读取的',
    },
    kind: 'sepolia-preview',
    splitCodeHashes: [SPLIT_CODE_HASH_PREVIEW],
    splitCreationCodes: [SPLIT_INITCODE],
    // None until the factory is merged and recorded (factory.ts).
    splitFactories: factoryRecorded() ? [FACTORY_ADDRESS] : [],
    minDonationBps: 300,
    // Hysteria (apernet) has published no EVM address yet; until it does the
    // whole donation goes to Xray (docs/proposal/mechanisms.md).
    maintainers: [XRAY],
    confirmWindow: 259_200,
    lastRungBuyerBps: 10_000,
    tokens: chain.tokens.map((t) => t.address),
    eravonProxyCodeHashes: chain.eravon.map((r) => r.proxyCodeHash),
  };
}

/** What this build knows without a read: Sepolia's values, or why there is none. */
export function releaseFor(chain: Chain): ReleaseLookup {
  if (chain.key === 'sepolia') return { ok: true, release: sepoliaPreview(chain) };
  return { ok: false, reason: 'no-release-recorded' };
}

export interface Records {
  readonly releases: readonly RecordedRelease[];
  /** The release root's keys, lower case. */
  readonly keys: readonly string[];
}

const BUILT_IN: Records = { releases: RECORDED, keys: RELEASE_KEYS };
const ANCHORED = eventTopic('Anchored(address,bytes32)');

/** The recorded releases that cover `chain`, withdrawn ones included. */
function covering(chain: Chain, records: Records): readonly RecordedRelease[] {
  return chain.key === 'sepolia' ? [] : records.releases.filter((r) => r.chains[chain.key]);
}

/** The Ethereum mainnet endpoints asked for the anchors when `chain` is checked: none when nothing is to be read. */
export function anchorEndpoints(chain: Chain, records: Records = BUILT_IN): readonly string[] {
  return covering(chain, records).some((r) => !r.withdrawn) ? chainByKey('mainnet')!.endpoints.slice(0, 2) : [];
}

/** Whether one endpoint shows the release's anchor, in its own block. */
async function anchored(rpc: Rpc, endpoint: number, r: RecordedRelease): Promise<boolean> {
  const at = `0x${r.block.toString(16)}`;
  const topics = [ANCHORED, addressTopic(r.anchoredBy), r.entryId.toLowerCase()];
  const logs = await Rpc.on(rpc.endpoints[endpoint]!, 'eth_getLogs', [{ address: ZIKARON_REGISTRY, topics, fromBlock: at, toBlock: at }]);
  // The filter is checked here too: an endpoint may ignore it.
  return Array.isArray(logs) && (logs as RawLog[]).some((l) =>
    l.address?.toLowerCase() === ZIKARON_REGISTRY.toLowerCase()
    && topics.every((t, i) => l.topics?.[i]?.toLowerCase() === t.toLowerCase())
    && Number(BigInt(l.blockNumber)) === r.block);
}

/** What recorded releases of `chain`, oldest first and at least one, accept together. */
function merged(chain: Chain, found: readonly RecordedRelease[]): Release {
  const newest = found.at(-1)!;
  const each = <T>(f: (r: RecordedRelease) => readonly T[]): T[] => [...new Set(found.flatMap(f))];
  const names = found.map((r) => r.version).join(', ');
  return {
    label: { en: `Sulam ${names}, recorded in Zikaron`, zh: `Sulam ${names}，已记录在 Zikaron 中` },
    kind: 'zikaron',
    splitCodeHashes: each((r) => [r.splitCodeHash]),
    splitCreationCodes: [SPLIT_INITCODE],
    splitFactories: each((r) => [r.splitFactory]),
    // A service may run any of these releases: the lists hold what any of
    // them accepts, the numbers are the newest one's.
    minDonationBps: newest.minDonationBps,
    maintainers: found.flatMap((r) => r.chains[chain.key]!.maintainers)
      .filter((m, i, l) => l.findIndex((x) => x.address.toLowerCase() === m.address.toLowerCase()) === i),
    confirmWindow: newest.confirmWindow,
    lastRungBuyerBps: newest.lastRungBuyerBps,
    tokens: each((r) => r.chains[chain.key]!.tokens),
    eravonProxyCodeHashes: each((r) => r.chains[chain.key]!.eravonProxyCodeHashes),
  };
}

type Usable = { readonly ok: true; readonly releases: readonly RecordedRelease[] } | Extract<ReleaseLookup, { ok: false }>;

/** The recorded releases of `chain` this build can judge by: not withdrawn, of the sulam-split it carries, under the release root's keys. */
function usable(chain: Chain, records: Records): Usable {
  const all = covering(chain, records);
  const live = all.filter((r) => !r.withdrawn);
  if (all.length > 0 && live.length === 0) return { ok: false, reason: 'release-withdrawn' };
  const creation = keccakHex(hexToBytes(SPLIT_INITCODE)).toLowerCase();
  const releases = live.filter((r) => r.splitInitcodeKeccak.toLowerCase() === creation && records.keys.includes(r.anchoredBy.toLowerCase()));
  return releases.length > 0 ? { ok: true, releases } : { ok: false, reason: 'no-release-recorded' };
}

/**
 * The release built into this page for `chain`, without reading its anchor.
 * For the split page only, which judges nothing: the installer and
 * sulam-check prove every split it creates. A check uses readRelease.
 */
export function builtInRelease(chain: Chain, records: Records = BUILT_IN): ReleaseLookup {
  if (chain.key === 'sepolia') return releaseFor(chain);
  const known = usable(chain, records);
  return known.ok ? { ok: true, release: merged(chain, known.releases) } : known;
}

/**
 * The release a check of `chain` compares with. Off Sepolia it reads each
 * recorded release's anchor on Ethereum mainnet, from two endpoints that
 * must both show it.
 */
export async function readRelease(chain: Chain, options: RpcOptions = {}, records: Records = BUILT_IN): Promise<ReleaseLookup> {
  if (chain.key === 'sepolia') return releaseFor(chain);
  const known = usable(chain, records);
  if (!known.ok) return known;
  const rpc = new Rpc(anchorEndpoints(chain, records), options);
  const found: RecordedRelease[] = [];
  let unread = false;
  for (const r of known.releases) {
    try {
      const [a, b] = await Promise.all([anchored(rpc, 0, r), anchored(rpc, 1, r)]);
      if (a && b) found.push(r);
      else if (a !== b) unread = true;
    } catch (e) {
      if (!(e instanceof RpcError) && !(e instanceof UnreachableError)) throw e;
      unread = true;
    }
  }
  if (found.length === 0) return { ok: false, reason: unread ? 'anchor-unread' : 'anchor-not-found' };
  return { ok: true, release: merged(chain, found) };
}
