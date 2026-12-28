// The release record that level 1 compares against.
//
// This file is the seam for the release record (docs/design/check.md,
// "What it needs from the release record"; docs/design/release.md, "How
// sulam-check uses the record"). Until a release is recorded in Zikaron:
// - Sepolia uses the values built from this repository, labelled
//   "Sepolia test: compared with values built into sulam-check, not read
//   from a release record" (D11);
// - every other chain has no record, so L1.1 and L1.2 are "could not check".
//
// When releases are recorded, `releaseFor` reads the record bundled at build
// time and checks its anchor (`Anchored(author, hash)` on the Zikaron
// registry, chains.ts) on Ethereum mainnet. Nothing else in the check
// changes: every other module sees only the `Release` type below.

import type { Chain } from './chains.ts';
import { FACTORY_ADDRESS, factoryRecorded } from './factory.ts';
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
  | { readonly ok: false; readonly reason: 'no-release-recorded' };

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
    // None while factory.ts holds no factory.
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

export function releaseFor(chain: Chain): ReleaseLookup {
  if (chain.key === 'sepolia') return { ok: true, release: sepoliaPreview(chain) };
  return { ok: false, reason: 'no-release-recorded' };
}

