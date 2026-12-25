// The reads before sending, the one `create` call, and the proof after it
// (docs/design/split-factory.md#the-split-page).
//
// - Reads go through a Reader: the browser wallet's provider, or one public
//   RPC URL the operator typed in (through sulam-check's rpc.ts, the only
//   module that calls fetch). Nothing is read before the operator asks.
// - The only transaction is `create(…)` to the recorded factory, sent with
//   EIP-1193 `eth_sendTransaction`. The wallet shows it and the operator
//   confirms there. Nothing here asks for, holds or signs with a key.

import { SEL, T, decode, hexToBytes, isAddress, isHash, keccakHex, sameAddress, type AbiValue } from '../../../check/src/core/abi.ts';
import { createCalldata, predictCalldata, proveByFactory } from '../../../check/src/core/factory.ts';
import { Rpc, allowedUrl } from '../../../check/src/core/rpc.ts';
import type { SplitViews } from '../../../check/src/core/split.ts';
import type { Plan, Setup } from './plan.ts';

/** EIP-1193: what `window.ethereum` offers. */
export interface Eip1193 {
  request(args: { method: string; params?: readonly unknown[] }): Promise<unknown>;
}

/** One JSON-RPC read. Throws when the read fails. */
export type Reader = (method: string, params: readonly unknown[]) => Promise<unknown>;

export function walletReader(provider: Eip1193): Reader {
  return (method, params) => provider.request({ method, params });
}

/** One endpoint the operator typed in: https, or http to this machine. */
export function rpcReader(url: string, options: ConstructorParameters<typeof Rpc>[1] = {}): Reader {
  if (!allowedUrl(url)) throw new Error('endpoint-refused');
  const rpc = new Rpc([url], options);
  return (method, params) => Rpc.on(rpc.main, method, params);
}

export type CheckId = 'reader-chain' | 'factory-code' | 'predict' | 'address';

export interface CheckResult {
  readonly id: CheckId;
  readonly ok: boolean;
  /** Why it failed, a word from text.ts. */
  readonly reason?: string;
}

/** What is at the split's address now. */
export type AtAddress = 'free' | 'created' | 'other-code';

export interface Preflight {
  readonly checks: readonly CheckResult[];
  /** Known only when the factory checks passed. */
  readonly at: AtAddress | null;
  /** Every check passed and nothing is at the address yet. */
  readonly canSend: boolean;
}

const chainIdOf = (v: unknown): number | null => {
  if (typeof v !== 'string' || !/^0x[0-9a-fA-F]{1,16}$/.test(v)) return null;
  return Number(BigInt(v));
};

async function codeHashAt(read: Reader, address: string): Promise<string | null> {
  const code = await read('eth_getCode', [address, 'latest']);
  if (typeof code !== 'string') throw new Error('bad-answer');
  if (code === '0x') return null;
  return keccakHex(hexToBytes(code));
}

function pairs(data: string): { address: string; shareBps: number }[] {
  const [addrs, shares] = decode([T.array(T.address), T.array(T.uint(256))], data) as [AbiValue[], AbiValue[]];
  if (addrs.length !== shares.length) throw new Error('bad-answer');
  return addrs.map((a, i) => ({ address: a as string, shareBps: Number(shares[i] as bigint) }));
}

/**
 * Whether a split at `address` is SulamSplit as released and was created by
 * the factory: its code hash is listed, and its own token and shares give
 * its address by the factory rule (the same proof sulam-check runs).
 */
export async function provedAt(read: Reader, address: string, setup: Setup): Promise<{ ok: boolean; codeHash: string | null }> {
  const codeHash = await codeHashAt(read, address);
  if (!codeHash || !setup.splitCodeHashes.some((h) => h.toLowerCase() === codeHash)) return { ok: false, codeHash };
  const call = async (data: string) => {
    const r = await read('eth_call', [{ to: address, data }, 'latest']);
    if (typeof r !== 'string' || r === '0x') throw new Error('bad-answer');
    return r;
  };
  const views: SplitViews = {
    codeHash,
    token: decode([T.address], await call(SEL.token))[0] as string,
    donationBps: Number(decode([T.uint(256)], await call(SEL.donationBps))[0] as bigint),
    donation: pairs(await call(SEL.donationRecipients)),
    contributors: pairs(await call(SEL.contributors)),
  };
  return { ok: proveByFactory(address, views, [setup.factory], [setup.creationCode]) !== null, codeHash };
}

/**
 * The checks before the page offers to send: the reader is on the plan's
 * chain; the code at the factory's address has the recorded code hash; the
 * factory's `predict` gives the address computed here; and what is at that
 * address already. A read that fails fails its check.
 */
export async function preflight(read: Reader, plan: Plan): Promise<Preflight> {
  const checks: CheckResult[] = [];
  const done = (at: AtAddress | null): Preflight => ({
    checks, at, canSend: at === 'free' && checks.every((c) => c.ok) && plan.problems.length === 0,
  });
  const setup = plan.setup;
  if (!plan.chain || !setup || !plan.predicted || plan.problems.length) return done(null);
  const guard = async (id: CheckId, f: () => Promise<string | null>): Promise<boolean> => {
    try {
      const reason = await f();
      checks.push(reason ? { id, ok: false, reason } : { id, ok: true });
      return !reason;
    } catch {
      checks.push({ id, ok: false, reason: 'read-failed' });
      return false;
    }
  };
  if (!await guard('reader-chain', async () => (chainIdOf(await read('eth_chainId', [])) === plan.chain!.id ? null : 'wrong-chain'))) return done(null);
  if (!await guard('factory-code', async () => {
    const h = await codeHashAt(read, setup.factory);
    return h && h === setup.factoryCodeHash.toLowerCase() ? null : h ? 'factory-code-differs' : 'factory-absent';
  })) return done(null);
  if (!await guard('predict', async () => {
    const r = await read('eth_call', [{ to: setup.factory, data: predictCalldata(plan.input) }, 'latest']);
    if (typeof r !== 'string') return 'read-failed';
    const got = decode([T.address], r)[0] as string;
    return sameAddress(got, plan.predicted) ? null : 'predict-differs';
  })) return done(null);
  try {
    const at: AtAddress = !(await codeHashAt(read, plan.predicted))
      ? 'free'
      : (await provedAt(read, plan.predicted, setup)).ok ? 'created' : 'other-code';
    checks.push(at === 'other-code' ? { id: 'address', ok: false, reason: 'other-code' } : { id: 'address', ok: true });
    return done(at);
  } catch {
    checks.push({ id: 'address', ok: false, reason: 'read-failed' });
    return done(null);
  }
}

export type SwitchResult = { ok: true } | { ok: false; reason: 'wallet-chain-refused' | 'wallet-chain-unknown' | 'wallet-chain-still-wrong' };

/** The wallet on the plan's chain: asks it to switch when it is not (EIP-3326). */
export async function ensureChain(provider: Eip1193, chainId: number): Promise<SwitchResult> {
  if (chainIdOf(await provider.request({ method: 'eth_chainId' })) === chainId) return { ok: true };
  try {
    await provider.request({ method: 'wallet_switchEthereumChain', params: [{ chainId: `0x${chainId.toString(16)}` }] });
  } catch (e) {
    // 4902: the wallet does not know this chain. The page does not add one.
    return { ok: false, reason: (e as { code?: number }).code === 4902 ? 'wallet-chain-unknown' : 'wallet-chain-refused' };
  }
  if (chainIdOf(await provider.request({ method: 'eth_chainId' })) === chainId) return { ok: true };
  return { ok: false, reason: 'wallet-chain-still-wrong' };
}

export type SendResult =
  | { ok: true; tx: string; from: string }
  | { ok: false; reason: string; preflight?: Preflight };

/**
 * Connects the wallet, puts it on the plan's chain, runs every check again,
 * and only then asks the wallet to send `create(…)` to the factory. Any
 * failure: nothing is sent. `reader` null: the reads go through the wallet.
 */
export async function sendCreate(provider: Eip1193, plan: Plan, reader: Reader | null): Promise<SendResult> {
  if (!plan.setup || !plan.chain || !plan.predicted || plan.problems.length) return { ok: false, reason: 'plan-not-ready' };
  let from: string;
  try {
    const accounts = await provider.request({ method: 'eth_requestAccounts' });
    const first = Array.isArray(accounts) ? accounts[0] : null;
    if (typeof first !== 'string' || !isAddress(first)) return { ok: false, reason: 'no-account' };
    from = first;
  } catch {
    return { ok: false, reason: 'wallet-refused' };
  }
  const sw = await ensureChain(provider, plan.chain.id);
  if (!sw.ok) return { ok: false, reason: sw.reason };
  const pf = await preflight(reader ?? walletReader(provider), plan);
  if (!pf.canSend) {
    const failed = pf.checks.find((c) => !c.ok);
    return { ok: false, reason: failed?.reason ?? (pf.at === 'created' ? 'already-created' : 'checks-failed'), preflight: pf };
  }
  let tx: unknown;
  try {
    // No value, no gas fields: the wallet estimates the gas and shows the call.
    tx = await provider.request({ method: 'eth_sendTransaction', params: [{ from, to: plan.setup.factory, data: createCalldata(plan.input) }] });
  } catch {
    return { ok: false, reason: 'wallet-refused' };
  }
  if (typeof tx !== 'string' || !isHash(tx)) return { ok: false, reason: 'bad-answer' };
  return { ok: true, tx, from };
}

export type WaitResult =
  | { ok: true; split: string; codeHash: string }
  | { ok: false; reason: 'tx-failed' | 'not-proved' | 'timeout' | 'read-failed' };

/** Polls the receipt, then proves the split at the planned address. */
export async function waitForSplit(
  read: Reader, tx: string, plan: Plan,
  options: { sleep?: (ms: number) => Promise<void>; everyMs?: number; tries?: number; onPoll?: (n: number) => void } = {},
): Promise<WaitResult> {
  const sleep = options.sleep ?? ((ms: number) => new Promise<void>((r) => setTimeout(r, ms)));
  const every = options.everyMs ?? 3000;
  const tries = options.tries ?? 400;
  if (!plan.setup || !plan.predicted) return { ok: false, reason: 'not-proved' };
  for (let n = 0; n < tries; n++) {
    options.onPoll?.(n);
    let receipt: unknown = null;
    try {
      receipt = await read('eth_getTransactionReceipt', [tx]);
    } catch {
      /* a failed poll is tried again */
    }
    if (receipt && typeof receipt === 'object') {
      if ((receipt as { status?: unknown }).status !== '0x1') return { ok: false, reason: 'tx-failed' };
      try {
        const p = await provedAt(read, plan.predicted, plan.setup);
        return p.ok && p.codeHash ? { ok: true, split: plan.predicted, codeHash: p.codeHash } : { ok: false, reason: 'not-proved' };
      } catch {
        return { ok: false, reason: 'read-failed' };
      }
    }
    await sleep(every);
  }
  return { ok: false, reason: 'timeout' };
}
