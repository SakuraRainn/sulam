// Test 18: L1.1 and L1.2 through the real RPC layer, against sulam-split
// deployed on a local anvil chain (a test chain on this machine: no
// transaction reaches any public chain). Skipped when anvil or forge is not
// on PATH (run inside `nix develop`).

import assert from 'node:assert/strict';
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { existsSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { T, decode, encode } from '../src/core/abi.ts';
import { chainByKey } from '../src/core/chains.ts';
import { createCalldata, predictCalldata, predictSplit, proveByFactory } from '../src/core/factory.ts';
import { checkL11, checkL12, crossChecked } from '../src/core/level1.ts';
import { releaseFor } from '../src/core/release.ts';
import { Rpc } from '../src/core/rpc.ts';
import { SPLIT_INITCODE } from '../src/core/split-initcode.ts';
import { proveCreation, readViews, sameViews } from '../src/core/split.ts';
import { K, USDC, XRAY } from './fixtures/chain.ts';

const has = (bin: string) => {
  try {
    execFileSync(bin, ['--version'], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
};
const skip = !has('anvil') || !has('forge') ? 'anvil or forge not on PATH' : false;

const PORT = 18545 + (process.pid % 1000);
const URL_A = `http://127.0.0.1:${PORT}`;
const URL_B = `http://localhost:${PORT}`; // the same node under a second name: the cross-check path runs
const sepolia = chainByKey('sepolia')!;
const release = releaseFor(sepolia);
let anvil: ChildProcess | null = null;
let id = 0;

async function raw(method: string, params: unknown[]): Promise<unknown> {
  const res = await globalThis.fetch(URL_A, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ jsonrpc: '2.0', id: ++id, method, params }) });
  const j = (await res.json()) as { result?: unknown; error?: { message: string } };
  if (j.error) throw new Error(j.error.message);
  return j.result;
}

before(async () => {
  if (skip) return;
  // Sepolia's chain id, so the chain's tokens and the Sepolia preview record apply.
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

async function deploySplit(donation: [string, number][], contributors: [string, number][], trailing = ''): Promise<string> {
  const dir = fileURLToPath(new URL('../../../contracts/split', import.meta.url));
  const creation = execFileSync('forge', ['inspect', 'SulamSplit', 'bytecode'], { cwd: dir, encoding: 'utf8' }).trim();
  const args = encode(
    [T.address, T.array(T.address), T.array(T.uint(256)), T.array(T.address), T.array(T.uint(256))],
    [USDC, donation.map((d) => d[0]), donation.map((d) => BigInt(d[1])), contributors.map((d) => d[0]), contributors.map((d) => BigInt(d[1]))],
  );
  const [from] = (await raw('eth_accounts', [])) as string[];
  const tx = await raw('eth_sendTransaction', [{ from, data: creation + args.slice(2) + trailing, gas: '0x989680' }]);
  type Receipt = { contractAddress: string; status: string };
  for (let i = 0; i < 100; i++) {
    const receipt = (await raw('eth_getTransactionReceipt', [tx])) as Receipt | null;
    if (receipt) {
      assert.equal(receipt.status, '0x1');
      return receipt.contractAddress;
    }
    await new Promise((r) => setTimeout(r, 50));
  }
  throw new Error('no receipt');
}

async function level1(split: string) {
  const rpc = new Rpc([URL_A, URL_B]);
  const ev = crossChecked(await readViews(rpc.main, split), await readViews(rpc.crossCheck!, split), sameViews);
  const head = Number(BigInt((await raw('eth_blockNumber', [])) as string));
  const proof = ev.kind === 'read' && release.ok
    ? await proveCreation(rpc, rpc.crossCheck, split, ev.views, release.release.splitCreationCodes, 0, head)
    : null;
  return [checkL11(ev, release, proof), checkL12(ev, release, sepolia, USDC)].map((i) => [i.status, i.reason ?? null]);
}

test('anvil: a deployed sulam-split passes; 299 in storage fails L1.2; other code fails L1.1', { skip }, async () => {
  // The split's constructor wants code at the token's address.
  await raw('anvil_setCode', [USDC, '0x00']);
  const split = await deploySplit([[XRAY, 300]], [[K.other!, 9700]]);
  assert.deepEqual(await level1(split), [['pass', null], ['pass', null]]);

  // Same runtime code, other storage: what other init code could write (contracts/split/README.md, "Code hash").
  await raw('anvil_setStorageAt', [split, '0x1', `0x${(299).toString(16).padStart(64, '0')}`]);
  assert.deepEqual(await level1(split), [['pass', null], ['fail', 'donation-low']]);

  // Other bytecode that still answers 299: the code hash no longer matches.
  const code = (await raw('eth_getCode', [split, 'latest'])) as string;
  await raw('anvil_setCode', [split, `${code}00`]);
  assert.deepEqual(await level1(split), [['fail', 'code-hash'], ['fail', 'donation-low']]);
});

test('anvil: a split paying a non-maintainer fails L1.2', { skip }, async () => {
  await raw('anvil_setCode', [USDC, '0x00']);
  const split = await deploySplit([[K.maintainer!, 300]], [[K.other!, 9700]]);
  assert.deepEqual(await level1(split), [['pass', null], ['fail', 'not-maintainer']]);
});

test('anvil: a split created with bytes after the arguments is not proved (L1.1)', { skip }, async () => {
  await raw('anvil_setCode', [USDC, '0x00']);
  // The constructor ignores the extra bytes: same runtime code, same views.
  const split = await deploySplit([[XRAY, 300]], [[K.other!, 9700]], '00');
  assert.deepEqual(await level1(split), [['fail', 'creation-not-proved'], ['pass', null]]);
});

test('anvil: whether the public CREATE2 deployer is present (reported, not required)', { skip }, async () => {
  const code = (await raw('eth_getCode', ['0x4e59b44847b379578588920cA78FbF26c0B4956C', 'latest'])) as string;
  console.log(`CREATE2 deployer on anvil: ${code.length > 2 ? 'present' : 'absent'}`);
});

// The split factory (docs/design/split-factory.md), end to end on anvil:
// deploy it from contracts/split, compare its predict with the address
// computed here, create a split through it, and prove that split by the
// factory rule. Skipped until the factory's source is in contracts/split.
const SPLIT_DIR = fileURLToPath(new URL('../../../contracts/split', import.meta.url));
const noFactory = skip || (!existsSync(`${SPLIT_DIR}/src/SulamSplitFactory.sol`) ? 'contracts/split/src/SulamSplitFactory.sol not present' : false);

async function mined(tx: unknown): Promise<{ status: string; contractAddress: string | null }> {
  for (let i = 0; i < 100; i++) {
    const r = (await raw('eth_getTransactionReceipt', [tx])) as { status: string; contractAddress: string | null } | null;
    if (r) return r;
    await new Promise((res) => setTimeout(res, 50));
  }
  throw new Error('no receipt');
}

test('anvil: a split created by the factory is at predict’s address and passes L1.1 by the factory rule', { skip: noFactory }, async () => {
  await raw('anvil_setCode', [USDC, '0x00']);
  const [from] = (await raw('eth_accounts', [])) as string[];
  const bytecode = execFileSync('forge', ['inspect', 'SulamSplitFactory', 'bytecode'], { cwd: SPLIT_DIR, encoding: 'utf8' }).trim();
  const deployed = await mined(await raw('eth_sendTransaction', [{ from, data: bytecode, gas: '0x1c9c380' }]));
  assert.equal(deployed.status, '0x1');
  const factory = deployed.contractAddress!;
  const shares = { token: USDC, donation: [{ address: XRAY, shareBps: 300 }], contributors: [{ address: K.other!, shareBps: 9700 }] };
  const local = predictSplit(factory, SPLIT_INITCODE, shares);
  const predicted = decode([T.address], (await raw('eth_call', [{ to: factory, data: predictCalldata(shares) }, 'latest'])) as string)[0];
  assert.equal(predicted, local, 'predict equals the address computed here');

  const created = await mined(await raw('eth_sendTransaction', [{ from, to: factory, data: createCalldata(shares), gas: '0x1c9c380' }]));
  assert.equal(created.status, '0x1');
  const rpc = new Rpc([URL_A, URL_B]);
  const ev = crossChecked(await readViews(rpc.main, local), await readViews(rpc.crossCheck!, local), sameViews);
  assert.equal(ev.kind, 'read');
  if (ev.kind !== 'read' || !release.ok) return;
  const proof = proveByFactory(local, ev.views, [factory], release.release.splitCreationCodes);
  assert.deepEqual(proof, { ok: true, factory });
  const withFactory = { ok: true as const, release: { ...release.release, splitFactories: [factory] } };
  assert.deepEqual([checkL11(ev, withFactory, proof), checkL12(ev, withFactory, sepolia, USDC)].map((i) => [i.status, i.reason ?? null]), [['pass', null], ['pass', null]]);
  // Without the factory recorded, the same split is not proved: its creation was a call, not a plain creation.
  assert.deepEqual(await level1(local), [['fail', 'creation-not-proved'], ['pass', null]]);

  // A second create with the same shares reverts: the address is taken.
  const again = await mined(await raw('eth_sendTransaction', [{ from, to: factory, data: createCalldata(shares), gas: '0x1c9c380' }]));
  assert.equal(again.status, '0x0');
});
