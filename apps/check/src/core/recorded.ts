// The releases recorded in Zikaron on Ethereum mainnet that this build of
// sulam-check knows (docs/design/check.md, "What it needs from the release
// record"). Each entry is what `sulam-release check-record` prints, pasted
// at publishing (docs/design/first-mainnet-release.md). None yet.

import type { ChainKey } from './chains.ts';

export interface RecordedChain {
  readonly tokens: readonly string[];
  readonly maintainers: readonly { readonly address: string; readonly name: string }[];
  readonly eravonProxyCodeHashes: readonly string[];
}

export interface RecordedRelease {
  readonly version: string;
  readonly manifestSha256: string;
  /** The ledger entry that records the manifest: the hash the registry logs. */
  readonly entryId: string;
  /** The key that anchored it: one of the release root's. */
  readonly anchoredBy: string;
  /** The block of the anchoring transaction on Ethereum mainnet. */
  readonly block: number;
  /** Set by hand when the release is withdrawn. */
  readonly withdrawn: boolean;
  readonly splitCodeHash: string;
  readonly splitInitcodeKeccak: string;
  readonly splitFactory: string;
  readonly minDonationBps: number;
  readonly confirmWindow: number;
  readonly lastRungBuyerBps: number;
  readonly chains: { readonly [K in ChainKey]?: RecordedChain };
}

/** The keys of the "Sulam releases" root (the installer's RELEASE_KEYS), lower case. */
export const RELEASE_KEYS: readonly string[] = ['0x56e432add0c5dd38816c095ce4ef9e07ae5680d7'];

/** Oldest first. */
export const RECORDED: readonly RecordedRelease[] = [];
