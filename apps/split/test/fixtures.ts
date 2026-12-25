// A fake chain behind EIP-1193 and a Reader, for the offline tests. It
// answers the few methods the split page uses, and records every request,
// so a test can tell whether anything was sent.

import { readFileSync } from 'node:fs';
import { SEL, T, decode, encode, hexToBytes, keccakHex } from '../../check/src/core/abi.ts';
import { chainByKey } from '../../check/src/core/chains.ts';
import { FACTORY_SEL, predictSplit, type Shares } from '../../check/src/core/factory.ts';
import { releaseFor } from '../../check/src/core/release.ts';
import { SPLIT_INITCODE } from '../../check/src/core/split-initcode.ts';
import type { Eip1193, Reader } from '../src/core/onchain.ts';
import type { Setup, SetupLookup } from '../src/core/plan.ts';

export const SEPOLIA = chainByKey('sepolia')!;
export const BASE = chainByKey('base')!;
export const USDC = SEPOLIA.tokens[0]!.address;
export const XRAY = '0xDc3Fe44F0f25D13CACb1C4896CD0D321df3146Ee';
/** Fixture addresses from apps/check/test/fixtures/keys.json. */
const K = JSON.parse(readFileSync(new URL('../../check/test/fixtures/keys.json', import.meta.url), 'utf8')) as Record<string, string>;
export const OTHER = K.other!;
export const STRANGER = K.stranger!;
export const MAINTAINER = K.maintainer!;
export const SENDER = K.seller!;

/** A test factory address (not a real one) and its fake runtime code. */
export const F = '0x00000000000000000000000000000000000fac70';
export const FACTORY_CODE = '0x6080604052fac7';
export const SPLIT_CODE = readFileSync(new URL('../../check/test/fixtures/split-runtime.hex', import.meta.url), 'utf8').trim();

export function testSetup(over: Partial<Setup> = {}): Setup {
  const r = releaseFor(SEPOLIA);
  if (!r.ok) throw new Error('no Sepolia release');
  return {
    factory: F,
    factoryCodeHash: keccakHex(hexToBytes(FACTORY_CODE)),
    creationCode: SPLIT_INITCODE,
    splitCodeHashes: r.release.splitCodeHashes,
    minDonationBps: r.release.minDonationBps,
    maintainers: r.release.maintainers,
    ...over,
  };
}

/** The lookup makePlan uses in tests: the test factory on Sepolia, the real answer elsewhere. */
export const testLookup = (over: Partial<Setup> = {}) => (c: { key: string }): SetupLookup =>
  c.key === 'sepolia' ? { ok: true, setup: testSetup(over) } : { ok: false, reason: 'no-release-recorded' };

export const GOOD = {
  chainId: SEPOLIA.id,
  token: USDC,
  donation: [{ address: XRAY, shareBps: 300 }],
  contributors: [{ address: OTHER, shareBps: 9700 }],
};

const word = (data: string) => data.slice(0, 10);
const lc = (s: string) => s.toLowerCase();

export interface Logged { readonly method: string; readonly params: readonly unknown[] }

/** One chain: a wallet's provider and a Reader on the same state. */
export class FakeNode {
  chainId = SEPOLIA.id;
  /** The wallet's own chain, which may differ from the node a Reader reads. */
  walletChainId = SEPOLIA.id;
  code = new Map<string, string>([[lc(F), FACTORY_CODE], [lc(USDC), '0x6080']]);
  /** Set by a `create` call: the split's shares. */
  splits = new Map<string, Shares>();
  log: Logged[] = [];
  /** What `predict` answers; default: the true address for the call's shares. */
  predictOverride: string | null = null;
  switchError: { code: number } | null = null;
  switchWorks = true;
  sendRefused = false;
  /** Receipts appear after this many polls. */
  minePolls = 1;
  txStatus = '0x1';
  accounts = [SENDER];
  private polls = 0;
  private pending: { tx: string; shares: Shares } | null = null;

  addSplit(s: Shares, code = SPLIT_CODE, at = predictSplit(F, SPLIT_INITCODE, s)): string {
    this.code.set(lc(at), code);
    this.splits.set(lc(at), s);
    return at;
  }

  private decodeShares(data: string): Shares {
    // The factory's arguments are SulamSplit's constructor arguments.
    const [token, d, ds, c, cs] = decode(
      [T.address, T.array(T.address), T.array(T.uint(256)), T.array(T.address), T.array(T.uint(256))], `0x${data.slice(10)}`,
    ) as [string, string[], bigint[], string[], bigint[]];
    return {
      token,
      donation: d.map((a, i) => ({ address: a, shareBps: Number(ds[i]) })),
      contributors: c.map((a, i) => ({ address: a, shareBps: Number(cs[i]) })),
    };
  }

  private answer(method: string, params: readonly unknown[], wallet: boolean): unknown {
    switch (method) {
      case 'eth_chainId':
        return `0x${(wallet ? this.walletChainId : this.chainId).toString(16)}`;
      case 'eth_requestAccounts':
        return this.accounts;
      case 'wallet_switchEthereumChain': {
        if (this.switchError) throw Object.assign(new Error('switch'), this.switchError);
        if (this.switchWorks) this.walletChainId = Number(BigInt((params[0] as { chainId: string }).chainId));
        return null;
      }
      case 'eth_getCode':
        return this.code.get(lc(params[0] as string)) ?? '0x';
      case 'eth_call': {
        const { to, data } = params[0] as { to: string; data: string };
        if (lc(to) === lc(F) && word(data) === FACTORY_SEL.predict) {
          const at = this.predictOverride ?? predictSplit(F, SPLIT_INITCODE, this.decodeShares(data));
          return encode([T.address], [at]);
        }
        const s = this.splits.get(lc(to));
        if (!s) return '0x';
        const pair = (rs: Shares['donation']) => encode([T.array(T.address), T.array(T.uint(256))], [rs.map((r) => r.address), rs.map((r) => BigInt(r.shareBps))]);
        if (data === SEL.token) return encode([T.address], [s.token]);
        if (data === SEL.donationBps) return encode([T.uint(256)], [BigInt(s.donation.reduce((n, r) => n + r.shareBps, 0))]);
        if (data === SEL.donationRecipients) return pair(s.donation);
        if (data === SEL.contributors) return pair(s.contributors);
        return '0x';
      }
      case 'eth_sendTransaction': {
        if (this.sendRefused) throw Object.assign(new Error('User rejected'), { code: 4001 });
        const { to, data } = params[0] as { to: string; data: string };
        const tx = `0x${'ab'.repeat(32)}`;
        if (lc(to) === lc(F) && word(data) === FACTORY_SEL.create) this.pending = { tx, shares: this.decodeShares(data) };
        return tx;
      }
      case 'eth_getTransactionReceipt': {
        if (!this.pending || this.pending.tx !== params[0]) return null;
        if (++this.polls < this.minePolls) return null;
        if (this.txStatus === '0x1') this.addSplit(this.pending.shares);
        return { status: this.txStatus };
      }
      default:
        throw new Error(`unexpected method ${method}`);
    }
  }

  provider(): Eip1193 {
    return {
      request: async ({ method, params = [] }) => {
        this.log.push({ method, params });
        return this.answer(method, params, true);
      },
    };
  }

  reader(): Reader {
    return async (method, params) => {
      this.log.push({ method, params });
      return this.answer(method, params, false);
    };
  }

  sent(): Logged[] {
    return this.log.filter((l) => l.method === 'eth_sendTransaction');
  }
}
