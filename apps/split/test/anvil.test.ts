// The split page's flow on a local anvil chain (no transaction reaches any
// public chain): the factory deployed from contracts/split, the checks
// through a typed RPC URL (sulam-check's rpc.ts), the one `create` call
// through an EIP-1193 provider backed by anvil's unlocked account, and the
// proof after it. Skipped when anvil or forge is not on PATH (run inside
// `nix develop`), or until the factory's source is in contracts/split.

import assert from 'node:assert/strict';
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { existsSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { hexToBytes, keccakHex } from '../../check/src/core/abi.ts';
import { preflight, rpcReader, sendCreate, waitForSplit, type Eip1193 } from '../src/core/onchain.ts';
import { makePlan } from '../src/core/plan.ts';
import { GOOD, USDC, testSetup } from './fixtures.ts';

const has = (bin: string) => {
  try {
    execFileSync(bin, ['--version'], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
};
const SPLIT_DIR = fileURLToPath(new URL('../../../contracts/split', import.meta.url));
const skip = !has('anvil') || !has('forge')
  ? 'anvil or forge not on PATH'
  : !existsSync(`${SPLIT_DIR}/src/SulamSplitFactory.sol`) ? 'contracts/split/src/SulamSplitFactory.sol not present' : false;

const PORT = 19545 + (process.pid % 1000);
const URL_A = `http://127.0.0.1:${PORT}`;
let anvil: ChildProcess | null = null;
let id = 0;

async function raw(method: string, params: readonly unknown[]): Promise<unknown> {
  const res = await globalThis.fetch(URL_A, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ jsonrpc: '2.0', id: ++id, method, params }) });
  const j = (await res.json()) as { result?: unknown; error?: { message: string } };
  if (j.error) throw new Error(j.error.message);
  return j.result;
}

before(async () => {
  if (skip) return;
  anvil = spawn('anvil', ['--port', String(PORT), '--chain-id', '11155111', '--silent'], { stdio: 'ignore' });
  for (let i = 0; i < 100; i++) {
    try {
      await raw('eth_blockNumber', []);
      return;
    } catch {
      await new Promise((r) => setTimeout(r, 100));
    }
  }
  throw new Error('anvil did not start');
});
after(() => anvil?.kill());

test('anvil: check, create through the wallet, then the split is proved; a second check says already created', { skip }, async () => {
  await raw('anvil_setCode', [USDC, '0x00']);
  const [from] = (await raw('eth_accounts', [])) as string[];
  const bytecode = execFileSync('forge', ['inspect', 'SulamSplitFactory', 'bytecode'], { cwd: SPLIT_DIR, encoding: 'utf8' }).trim();
  const tx = await raw('eth_sendTransaction', [{ from, data: bytecode, gas: '0x1c9c380' }]);
  let factory = '';
  for (let i = 0; i < 100 && !factory; i++) {
    const r = (await raw('eth_getTransactionReceipt', [tx])) as { contractAddress: string } | null;
    if (r) factory = r.contractAddress;
    else await new Promise((res) => setTimeout(res, 50));
  }
  const runtime = (await raw('eth_getCode', [factory, 'latest'])) as string;
  const lookup = () => ({ ok: true as const, setup: testSetup({ factory, factoryCodeHash: keccakHex(hexToBytes(runtime)) }) });
  const plan = makePlan(GOOD, lookup);
  assert.deepEqual(plan.problems, []);

  const read = rpcReader(URL_A);
  const pf = await preflight(read, plan);
  assert.deepEqual(pf.checks.map((c) => [c.id, c.ok]), [['reader-chain', true], ['factory-code', true], ['predict', true], ['address', true]]);
  assert.equal(pf.canSend, true);

  // A wallet backed by anvil's unlocked account. It sees every request.
  const seen: string[] = [];
  const wallet: Eip1193 = {
    request: async ({ method, params = [] }) => {
      seen.push(method);
      return raw(method === 'eth_requestAccounts' ? 'eth_accounts' : method, params);
    },
  };
  const sent = await sendCreate(wallet, plan, read);
  assert.ok(sent.ok, JSON.stringify(sent));
  assert.deepEqual(seen, ['eth_requestAccounts', 'eth_chainId', 'eth_sendTransaction']);
  const done = await waitForSplit(read, sent.tx, plan, { everyMs: 50 });
  assert.deepEqual(done, { ok: true, split: plan.predicted, codeHash: '0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab' });

  const again = await preflight(read, plan);
  assert.equal(again.at, 'created');
  assert.equal(again.canSend, false);

  // A factory whose code is not the recorded one is refused before anything is sent.
  const other = makePlan(GOOD, () => ({ ok: true as const, setup: testSetup({ factory, factoryCodeHash: `0x${'00'.repeat(31)}01` }) }));
  const refused = await sendCreate(wallet, other, read);
  assert.deepEqual(refused.ok ? null : refused.reason, 'factory-code-differs');
  assert.equal(seen.filter((m) => m === 'eth_sendTransaction').length, 1);
});
