// Test 3: naming a service (docs/design/check.md#naming-a-service), and the
// command line's arguments.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { parseArgs, main } from '../src/cli.ts';
import { InputError, fragmentOf, parseFragment, parseLink, resolveLink } from '../src/core/input.ts';
import { Rpc } from '../src/core/rpc.ts';
import { FakeChain, K } from './fixtures/chain.ts';

const S = K.seller!;
const link = (o: unknown, raw = false) => `eravon://open?e=${Buffer.from(raw ? (o as string) : JSON.stringify(o)).toString('base64url')}`;
const H = `0x${'ab'.repeat(32)}`;

test('fragments with and without from=', () => {
  const a = parseFragment(`#base/${S}`);
  assert.equal(a.chain.key, 'base');
  assert.equal(a.seller, S);
  assert.equal(a.from, null);
  const b = parseFragment(`sepolia/${S}/from=12345`);
  assert.equal(b.chain.id, 11155111);
  assert.equal(b.from, 12345);
  assert.equal(fragmentOf(b), `#sepolia/${S}/from=12345`);
});

test('bad fragments are refused', () => {
  const code = (f: string) => {
    try {
      parseFragment(f);
      return 'accepted';
    } catch (e) {
      assert.ok(e instanceof InputError);
      return e.code;
    }
  };
  assert.equal(code(`#arbitrum/${S}`), 'unknown-chain');
  assert.equal(code('#base/0x1234'), 'bad-address');
  assert.equal(code(`#base/${S}x`), 'bad-address');
  assert.equal(code(`#base/${S}/from=-1`), 'bad-from');
  assert.equal(code(`#base/${S}/from=1/x`), 'bad-fragment');
  assert.equal(code('#base'), 'bad-fragment');
});

test('links: good, bad prefix, bad base64url, wrong v, extra members', () => {
  const good = { v: 'eravon.link/1', chainId: 11155111, tx: H, hash: H };
  assert.deepEqual(parseLink(link(good)), { chainId: 11155111, tx: H, hash: H });
  const code = (s: string) => {
    try {
      parseLink(s);
      return 'accepted';
    } catch (e) {
      return (e as InputError).code;
    }
  };
  assert.equal(code(link(good).replace('eravon://', 'https://')), 'bad-link-prefix');
  assert.equal(code('eravon://open?e=ab+c'), 'bad-base64');
  assert.equal(code('eravon://open?e='), 'bad-base64');
  assert.equal(code('eravon://open?e=abcde'), 'bad-base64'); // length ≡ 1 (mod 4)
  assert.equal(code('eravon://open?e=ab'), 'bad-base64'); // unused trailing bits not zero
  assert.equal(code(link({ ...good, v: 'eravon.link/2' })), 'bad-link-v');
  assert.equal(code(link({ ...good, extra: 1 })), 'bad-link');
  assert.equal(code(link('not json', true)), 'bad-link');
});

test('a link resolves to the listing’s chain and seller', async () => {
  const c = new FakeChain();
  const { tx, docHash: sha } = await c.postListing({ block: 12_000_001 });
  const rpc = new Rpc(['https://a.example'], { fetchImpl: c.fetch(), sleep: async () => {} });
  const s = await resolveLink(rpc, parseLink(link({ v: 'eravon.link/1', chainId: 11155111, tx, hash: sha })));
  assert.equal(s.chain.key, 'sepolia');
  assert.equal(s.seller.toLowerCase(), S.toLowerCase());
  await assert.rejects(resolveLink(rpc, parseLink(link({ v: 'eravon.link/1', chainId: 11155111, tx, hash: H }))), /link-not-found/);
  await assert.rejects(resolveLink(rpc, parseLink(link({ v: 'eravon.link/1', chainId: 42161, tx, hash: sha }))), /unknown-chain/);
});

test('command-line arguments', async () => {
  const a = parseArgs(['--chain', 'base', '--seller', S, '--rpc', 'http://127.0.0.1:8545', '--rpc', 'https://x.example', '--from-block', '7', '--json', '--lang', 'zh']);
  assert.equal(a.chain?.key, 'base');
  assert.deepEqual(a.rpc, ['http://127.0.0.1:8545', 'https://x.example']);
  assert.equal(a.from, 7);
  assert.equal(a.json, true);
  assert.equal(a.lang, 'zh');
  for (const bad of [
    [], ['--chain', 'base'], ['--chain', 'nope', '--seller', S], ['--chain', 'base', '--seller', '0x1'],
    ['--chain', 'base', '--seller', S, '--rpc', 'http://10.0.0.1:8545'], ['--chain', 'base', '--seller', S, '--wallet'],
  ]) {
    assert.throws(() => parseArgs(bad), InputError, bad.join(' '));
    let errText = '';
    assert.equal(await main(bad, () => {}, (s) => { errText += s; }), 64);
    assert.match(errText, /usage/);
  }
});
