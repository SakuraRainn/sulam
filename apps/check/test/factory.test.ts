// The split factory (docs/design/split-factory.md): the recorded address and
// code hash against the release assets, the CREATE2 rule and the calldata
// against vectors from Foundry's `cast`, and L1.1 for a split proved by the
// factory rule, on the synthetic chain of fixtures/chain.ts.
//
// The vectors were made inside `nix develop` (cast 1.8.6) with the test
// factory address F below and the creation code
// server/installer/assets/sulam-split.initcode.hex:
//   ARGS=$(cast abi-encode "f(address,address[],uint256[],address[],uint256[])" <token> "[<d>…]" "[<bps>…]" "[<c>…]" "[<bps>…]")
//   SALT=$(cast keccak $ARGS); IH=$(cast keccak $(cast concat-hex <initcode> $ARGS))
//   cast create2 --deployer F --salt $SALT --init-code-hash $IH
//   cast calldata "create(address,address[],uint256[],address[],uint256[])" <the same arguments>

import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { keccakHex, hexToBytes } from '../src/core/abi.ts';
import {
  FACTORY_ADDRESS, FACTORY_CODE_HASH, FACTORY_SEL, create2Address, createCalldata, factoryRecorded, predictCalldata,
  predictSplit, proveByFactory, splitSalt, type Shares,
} from '../src/core/factory.ts';
import { releaseFor, type ReleaseLookup } from '../src/core/release.ts';
import { runCheck } from '../src/core/report.ts';
import { SPLIT_INITCODE } from '../src/core/split-initcode.ts';
import { FakeChain, K, SEPOLIA, USDC, XRAY, goodSplit } from './fixtures/chain.ts';

const ASSETS = new URL('../../../server/installer/assets/', import.meta.url);
const F = '0x00000000000000000000000000000000000fac70';

const ONE: Shares = { token: USDC, donation: [{ address: XRAY, shareBps: 300 }], contributors: [{ address: K.other!, shareBps: 9700 }] };
const TWO: Shares = {
  token: USDC,
  donation: [{ address: XRAY, shareBps: 300 }, { address: K.maintainer!, shareBps: 200 }],
  contributors: [{ address: K.other!, shareBps: 6000 }, { address: K.stranger!, shareBps: 3500 }],
};

test('the factory address and code hash are the release assets, or the placeholders until they exist', () => {
  const addrFile = new URL('sulam-split-factory.address', ASSETS);
  const runtimeFile = new URL('sulam-split-factory.runtime.hex', ASSETS);
  if (existsSync(addrFile)) {
    const text = readFileSync(addrFile, 'utf8');
    assert.match(text, /^0x[0-9a-fA-F]{40}\n$/, 'one line, 0x…, newline at end');
    assert.equal(FACTORY_ADDRESS, text.trim(), 'factory.ts FACTORY_ADDRESS (checksummed, as in the asset)');
  } else {
    assert.equal(FACTORY_ADDRESS, '0x0000000000000000000000000000000000000000');
  }
  if (existsSync(runtimeFile)) {
    const hex = readFileSync(runtimeFile, 'utf8').trim();
    assert.equal(FACTORY_CODE_HASH, keccakHex(hexToBytes(hex.startsWith('0x') ? hex : `0x${hex}`)), 'factory.ts FACTORY_CODE_HASH');
  } else {
    assert.equal(FACTORY_CODE_HASH, `0x${'00'.repeat(32)}`);
  }
  // A build without the factory proves and sends nothing through one.
  const sepolia = releaseFor(SEPOLIA);
  assert.ok(sepolia.ok);
  assert.deepEqual(sepolia.release.splitFactories, factoryRecorded() ? [FACTORY_ADDRESS] : []);
});

test('CREATE2 address, salt and calldata match cast', () => {
  assert.equal(splitSalt(ONE), '0x70dbdfcff15ed0a54030fe1bc8dbdb6836938241ba2ad1d89678827da8be4dd7');
  assert.equal(
    create2Address(F, splitSalt(ONE), '0xb47f52eedd776dc4f42adc8add97f22dc92622da69cd18f80a61871f957caa69'),
    '0x73E738210B3875244f21dd8b5ddEb9DAb443e418'.toLowerCase(),
  );
  assert.equal(predictSplit(F, SPLIT_INITCODE, ONE), '0x73E738210B3875244f21dd8b5ddEb9DAb443e418'.toLowerCase());
  assert.equal(splitSalt(TWO), '0x5493d05e0272d049647498f79314f76fd5ec18a56d558aabad86dbb29ce56c23');
  assert.equal(predictSplit(F, SPLIT_INITCODE, TWO), '0x57fa6853F59F95E5467bB9B90794148E06234E60'.toLowerCase());

  assert.equal(FACTORY_SEL.create, '0xcdaa63b0');
  assert.equal(FACTORY_SEL.predict, '0x62297450');
  assert.equal(createCalldata(ONE),
    '0xcdaa63b0'
    + '0000000000000000000000001c7d4b196cb0c7b01d743fbc6116a902379c7238'
    + '00000000000000000000000000000000000000000000000000000000000000a0'
    + '00000000000000000000000000000000000000000000000000000000000000e0'
    + '0000000000000000000000000000000000000000000000000000000000000120'
    + '0000000000000000000000000000000000000000000000000000000000000160'
    + '0000000000000000000000000000000000000000000000000000000000000001'
    + '000000000000000000000000dc3fe44f0f25d13cacb1c4896cd0d321df3146ee'
    + '0000000000000000000000000000000000000000000000000000000000000001'
    + '000000000000000000000000000000000000000000000000000000000000012c'
    + '0000000000000000000000000000000000000000000000000000000000000001'
    + '000000000000000000000000c3d8008ae66fea0044187cc7cd0e3fb202fd4041'
    + '0000000000000000000000000000000000000000000000000000000000000001'
    + '00000000000000000000000000000000000000000000000000000000000025e4');
  assert.equal(predictCalldata(ONE), `0x62297450${createCalldata(ONE).slice(10)}`);
});

test('proveByFactory: the recorded factory gives the address; another factory, other shares or no factory do not', () => {
  const at = predictSplit(F, SPLIT_INITCODE, ONE);
  const views = { codeHash: '', donationBps: 300, ...ONE };
  assert.deepEqual(proveByFactory(at, views, [F], [SPLIT_INITCODE]), { ok: true, factory: F });
  assert.deepEqual(proveByFactory(at.toUpperCase().replace('0X', '0x'), views, [F], [SPLIT_INITCODE]), { ok: true, factory: F });
  assert.equal(proveByFactory(at, views, ['0x00000000000000000000000000000000000fac71'], [SPLIT_INITCODE]), null);
  assert.equal(proveByFactory(at, { ...views, contributors: [{ address: K.other!, shareBps: 9699 }] }, [F], [SPLIT_INITCODE]), null);
  assert.equal(proveByFactory(at, views, [], [SPLIT_INITCODE]), null);
  // The placeholder address is never a factory.
  const zero = '0x0000000000000000000000000000000000000000';
  assert.equal(proveByFactory(predictSplit(zero, SPLIT_INITCODE, ONE), views, [zero], [SPLIT_INITCODE]), null);
});

// ---------- L1.1 through runCheck ----------

const EPS = ['https://a.example', 'https://b.example'];

function withFactory(factories: string[]): ReleaseLookup {
  const r = releaseFor(SEPOLIA);
  assert.ok(r.ok);
  return { ok: true, release: { ...r.release, splitFactories: factories } };
}

/** A shop with one released order paying `split`, created by a `create` call to the factory F. */
function factoryShop(split: string): FakeChain {
  const c = new FakeChain();
  c.addSplit({ ...goodSplit(split), creation: { to: F, input: createCalldata(ONE), from: K.seller! } });
  c.addOrder({
    address: K.order!, buyer: K.buyer!, buyerPayout: K.buyerPayout!, amount: 5_000_000n, block: 12_000_010,
    phase: 5, buyerBps: 0, payout: split, paidToSplit: 5_000_000n,
  });
  return c;
}

async function l11(c: FakeChain, release: ReleaseLookup) {
  const { report } = await runCheck(
    { chain: SEPOLIA, seller: K.seller!, from: 12_000_000, endpoints: EPS },
    { fetchImpl: c.fetch(), sleep: async () => {}, release },
  );
  const s = report.splits[0]!;
  return [s.l11.status, s.l11.reason ?? null];
}

test('L1.1: a split at the factory’s CREATE2 address for its shares passes, with no creation transaction to find', async () => {
  const at = predictSplit(F, SPLIT_INITCODE, ONE);
  assert.deepEqual(await l11(factoryShop(at), withFactory([F])), ['pass', null]);
  // Its RecipientSet logs are not needed: the address alone proves it.
  const c = new FakeChain();
  c.addSplit({ ...goodSplit(at), creation: null });
  c.addOrder({ address: K.order!, buyer: K.buyer!, buyerPayout: K.buyerPayout!, amount: 5_000_000n, block: 12_000_010, phase: 5, buyerBps: 0, payout: at });
  assert.deepEqual(await l11(c, withFactory([F])), ['pass', null]);
});

test('L1.1: a split made through a contract at an address that does not match the factory rule is refused', async () => {
  // Same shares, but not at F's CREATE2 address: the factory proof fails, and
  // the creation transaction is a call (to: F), not a plain creation.
  assert.deepEqual(await l11(factoryShop(K.split!), withFactory([F])), ['fail', 'creation-not-proved']);
  // At F's address, but this build records another factory (or none).
  const at = predictSplit(F, SPLIT_INITCODE, ONE);
  assert.deepEqual(await l11(factoryShop(at), withFactory(['0x00000000000000000000000000000000000fac71'])), ['fail', 'creation-not-proved']);
  assert.deepEqual(await l11(factoryShop(at), withFactory([])), ['fail', 'creation-not-proved']);
});

test('L1.1: a split created plainly still passes by its creation transaction when a factory is recorded', async () => {
  const c = new FakeChain();
  c.addSplit(goodSplit());
  c.addOrder({ address: K.order!, buyer: K.buyer!, buyerPayout: K.buyerPayout!, amount: 5_000_000n, block: 12_000_010, phase: 5, buyerBps: 0 });
  assert.deepEqual(await l11(c, withFactory([F])), ['pass', null]);
});
