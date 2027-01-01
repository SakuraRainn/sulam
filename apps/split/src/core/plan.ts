// One split before it is created: what the page shows and checks without
// reading the chain (docs/design/split-factory.md#the-split-page).
//
// The rules are SulamSplit's constructor rules (contracts/split/src/SulamSplit.sol:
// MIN_DONATION_BPS, MAX_RECIPIENTS, TOTAL_BPS and the reverts), checked here
// first so that the operator never pays for a call that would revert, and
// the release values sulam-check judges by (apps/check/src/core/release.ts).

import { sameAddress } from '../../../check/src/core/abi.ts';
import { chainById, tokenOf, type Chain, type Token } from '../../../check/src/core/chains.ts';
import { FACTORY_ADDRESS, FACTORY_CODE_HASH, factoryRecorded, predictSplit } from '../../../check/src/core/factory.ts';
import { builtInRelease, type Maintainer, type Records } from '../../../check/src/core/release.ts';
import type { Recipient, SplitInput } from './fragment.ts';

/** SulamSplit.MAX_RECIPIENTS: donation recipients and co-owners together. */
export const MAX_RECIPIENTS = 32;
const TOTAL_BPS = 10_000;
const ZERO = '0x0000000000000000000000000000000000000000';

/** What the page compares against on one chain: the release values and the recorded factory. */
export interface Setup {
  readonly factory: string;
  readonly factoryCodeHash: string;
  /** SulamSplit's creation code, without arguments. */
  readonly creationCode: string;
  /** Accepted runtime code hashes of SulamSplit. */
  readonly splitCodeHashes: readonly string[];
  readonly minDonationBps: number;
  readonly maintainers: readonly Maintainer[];
}

export type SetupLookup =
  | { readonly ok: true; readonly setup: Setup }
  | { readonly ok: false; readonly reason: 'no-release-recorded' | 'release-withdrawn' | 'factory-not-recorded' };

/** The setup this build has for a chain: its release record and the factory in apps/check/src/core/factory.ts. */
export function setupFor(chain: Chain, records?: Records): SetupLookup {
  const r = builtInRelease(chain, records);
  if (!r.ok) return { ok: false, reason: r.reason === 'release-withdrawn' ? r.reason : 'no-release-recorded' };
  // This build knows one factory's code: a release that records another needs another build.
  const factory = r.release.splitFactories.find((f) => sameAddress(f, FACTORY_ADDRESS));
  if (!factory || !factoryRecorded(factory, FACTORY_CODE_HASH)) {
    return { ok: false, reason: 'factory-not-recorded' };
  }
  return {
    ok: true,
    setup: {
      factory,
      factoryCodeHash: FACTORY_CODE_HASH,
      creationCode: r.release.splitCreationCodes[0]!,
      splitCodeHashes: r.release.splitCodeHashes,
      minDonationBps: r.release.minDonationBps,
      maintainers: r.release.maintainers,
    },
  };
}

export type Problem =
  | 'unknown-chain' | 'no-release-recorded' | 'release-withdrawn' | 'factory-not-recorded' | 'unknown-token' | 'no-donation'
  | 'too-many' | 'zero-address' | 'zero-share' | 'token-recipient' | 'duplicate' | 'shares-not-whole' | 'donation-low'
  | 'not-maintainer';

export interface Row extends Recipient {
  readonly kind: 'donation' | 'co-owner';
  /** The maintainer the release record names at this address, for a donation row. */
  readonly maintainer: string | null;
}

export interface Plan {
  readonly input: SplitInput;
  readonly chain: Chain | null;
  readonly token: Token | null;
  readonly rows: readonly Row[];
  readonly donationBps: number;
  readonly totalBps: number;
  /** Every rule that fails, in a fixed order. Empty: the plan may be sent. */
  readonly problems: readonly Problem[];
  /** Donation rows paid to an address the release record does not list as a maintainer's: L1.2 would fail. A problem off Sepolia, a warning on it. */
  readonly notMaintainer: readonly string[];
  /** The split's address by the factory rule, or null when there is no setup or the input is unusable. */
  readonly predicted: string | null;
  readonly setup: Setup | null;
}

/**
 * Checks one input against SulamSplit's rules and the release values, and
 * computes the split's address. `lookup` is replaced in tests (a factory this
 * build does not record yet).
 */
export function makePlan(input: SplitInput, lookup: (c: Chain) => SetupLookup = (c) => setupFor(c)): Plan {
  const problems: Problem[] = [];
  const chain = chainById(input.chainId) ?? null;
  const found = chain ? lookup(chain) : null;
  const setup = found?.ok ? found.setup : null;
  if (!chain) problems.push('unknown-chain');
  else if (found && !found.ok) problems.push(found.reason);
  const token = chain ? tokenOf(chain, input.token) ?? null : null;
  if (chain && !token) problems.push('unknown-token');

  const all = [...input.donation, ...input.contributors];
  if (input.donation.length === 0) problems.push('no-donation');
  if (all.length > MAX_RECIPIENTS) problems.push('too-many');
  if (all.some((r) => sameAddress(r.address, ZERO))) problems.push('zero-address');
  if (all.some((r) => !Number.isInteger(r.shareBps) || r.shareBps <= 0)) problems.push('zero-share');
  if (all.some((r) => sameAddress(r.address, input.token))) problems.push('token-recipient');
  const lower = all.map((r) => r.address.toLowerCase());
  if (new Set(lower).size !== lower.length) problems.push('duplicate');
  const donationBps = input.donation.reduce((n, r) => n + r.shareBps, 0);
  const totalBps = all.reduce((n, r) => n + r.shareBps, 0);
  if (totalBps !== TOTAL_BPS) problems.push('shares-not-whole');
  const min = setup?.minDonationBps ?? 300;
  if (donationBps < min) problems.push('donation-low');

  const maintainers = setup?.maintainers ?? [];
  const nameOf = (a: string) => maintainers.find((m) => sameAddress(m.address, a))?.name ?? null;
  const rows: Row[] = [
    ...input.donation.map((r) => ({ ...r, kind: 'donation' as const, maintainer: nameOf(r.address) })),
    ...input.contributors.map((r) => ({ ...r, kind: 'co-owner' as const, maintainer: null })),
  ];
  const notMaintainer = rows.filter((r) => r.kind === 'donation' && !r.maintainer).map((r) => r.address);
  // Off Sepolia, a donation to an address the release does not list as a
  // maintainer's blocks sending (sulam-check L1.2 would fail). On Sepolia it
  // is a warning only (decided by the user, 2026-12-24).
  if (chain && chain.key !== 'sepolia' && notMaintainer.length) problems.push('not-maintainer');

  let predicted: string | null = null;
  if (setup && token) {
    try {
      predicted = predictSplit(setup.factory, setup.creationCode, { token: input.token, donation: input.donation, contributors: input.contributors });
    } catch {
      predicted = null;
    }
  }
  return { input, chain, token, rows, donationBps, totalBps, problems, notMaintainer, predicted, setup };
}

/** A share in basis points as a percentage: 300 → "3%", 250 → "2.5%", 1 → "0.01%". */
export function percent(bps: number): string {
  const whole = Math.floor(bps / 100);
  const frac = String(bps % 100).padStart(2, '0').replace(/0+$/, '');
  return frac ? `${whole}.${frac}%` : `${whole}%`;
}
