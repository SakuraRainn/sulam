// The link's fragment (src/core/fragment.ts): the format of version 1.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { FragmentError, formatFragment, formatLines, parseFragment, parseLines, toChecksum } from '../src/core/fragment.ts';
import { GOOD, OTHER, SEPOLIA, USDC, XRAY } from './fixtures.ts';

const EXAMPLE = `v=1&chain=11155111&token=${USDC}&d=${XRAY}:300&c=${OTHER}:9700`;

const code = (f: () => unknown) => {
  try {
    f();
  } catch (e) {
    assert.ok(e instanceof FragmentError, String(e));
    return e.code;
  }
  return 'no error';
};

test('a good fragment: with or without #, any key order, lower case, c left out or empty', () => {
  assert.deepEqual(parseFragment(EXAMPLE), GOOD);
  assert.deepEqual(parseFragment(`#${EXAMPLE}`), GOOD);
  assert.deepEqual(parseFragment(`c=${OTHER}:9700&d=${XRAY}:300&token=${USDC}&chain=11155111&v=1`), GOOD);
  assert.deepEqual(parseFragment(EXAMPLE.toLowerCase()), GOOD, 'addresses come back checksummed');
  const onlyDonation = parseFragment(`v=1&chain=11155111&token=${USDC}&d=${XRAY}:10000`);
  assert.deepEqual(onlyDonation.contributors, []);
  assert.deepEqual(parseFragment(`v=1&chain=11155111&token=${USDC}&d=${XRAY}:10000&c=`).contributors, []);
  const two = parseFragment(`v=1&chain=8453&token=${USDC}&d=${XRAY}:200,${OTHER}:100&c=0x${'1'.repeat(40)}:9700`);
  assert.equal(two.chainId, 8453);
  assert.deepEqual(two.donation.map((r) => r.shareBps), [200, 100], 'order kept');
});

test('formatFragment gives the format back, and parses to the same input', () => {
  assert.equal(formatFragment(GOOD), EXAMPLE);
  assert.deepEqual(parseFragment(formatFragment(GOOD)), GOOD);
  assert.equal(formatFragment({ ...GOOD, contributors: [] }), `v=1&chain=11155111&token=${USDC}&d=${XRAY}:300`);
});

test('missing fields are refused', () => {
  for (const drop of ['v', 'chain', 'token', 'd']) {
    const s = EXAMPLE.split('&').filter((p) => !p.startsWith(`${drop}=`)).join('&');
    assert.equal(code(() => parseFragment(s)), 'missing', drop);
  }
  assert.equal(code(() => parseFragment(`v=1&chain=1&token=${USDC}&d=`)), 'missing');
  assert.equal(code(() => parseFragment('')), 'empty');
  assert.equal(code(() => parseFragment('#')), 'empty');
});

test('a version other than 1 is refused', () => {
  for (const v of ['2', '0', '01', '1.0', '']) {
    assert.equal(code(() => parseFragment(EXAMPLE.replace('v=1', `v=${v}`))), 'unsupported-version', v);
  }
});

test('malformed fragments are refused', () => {
  const cases: [string, string][] = [
    [`${EXAMPLE}&x=1`, 'unknown-key'],
    [`${EXAMPLE}&v=1`, 'duplicate-key'],
    [`${EXAMPLE}&`, 'malformed'],
    [`v&${EXAMPLE}`, 'malformed'],
    [EXAMPLE.replace('chain=11155111', 'chain=0x1'), 'bad-chain'],
    [EXAMPLE.replace('chain=11155111', 'chain=011155111'), 'bad-chain'],
    [EXAMPLE.replace('chain=11155111', 'chain='), 'bad-chain'],
    [EXAMPLE.replace(USDC, '0x1234'), 'bad-address'],
    [EXAMPLE.replace(`${XRAY}:300`, `${XRAY}:0300`), 'bad-share'],
    [EXAMPLE.replace(`${XRAY}:300`, `${XRAY}:0`), 'bad-share'],
    [EXAMPLE.replace(`${XRAY}:300`, `${XRAY}:10001`), 'bad-share'],
    [EXAMPLE.replace(`${XRAY}:300`, `${XRAY}:+300`), 'bad-share'],
    [EXAMPLE.replace(`${XRAY}:300`, `${XRAY}:3.5`), 'bad-share'],
    [EXAMPLE.replace(`${XRAY}:300`, `${XRAY}`), 'bad-recipient'],
    [EXAMPLE.replace(`${XRAY}:300`, `${XRAY}:300:1`), 'bad-recipient'],
    [EXAMPLE.replace(`${XRAY}:300`, `${XRAY}:300,`), 'bad-recipient'],
    [EXAMPLE.replace(`${XRAY}:300`, `${XRAY} 300`), 'bad-recipient'],
    // One letter's case changed: the checksum no longer holds.
    [EXAMPLE.replace(XRAY, XRAY.replace('Dc3F', 'dc3F')), 'bad-checksum'],
    [`${EXAMPLE}${'0'.repeat(9000)}`, 'malformed'],
  ];
  for (const [s, want] of cases) assert.equal(code(() => parseFragment(s)), want, s.slice(0, 200));
});

test('EIP-55 checksums match cast to-check-sum-address', () => {
  // `cast to-check-sum-address <lower case>`, foundry from nix develop.
  assert.equal(toChecksum(XRAY.toLowerCase()), XRAY);
  assert.equal(toChecksum(USDC.toLowerCase()), USDC);
  assert.equal(toChecksum(SEPOLIA.tokens[1]!.address.toLowerCase()), SEPOLIA.tokens[1]!.address);
});

test('form lines: address and share, by space or colon; errors name the line', () => {
  const { recipients, errors } = parseLines(`${XRAY} 300\n\n  ${OTHER.toLowerCase()}:9700  \n0x12 5\n${XRAY} abc`);
  assert.deepEqual(recipients, [{ address: XRAY, shareBps: 300 }, { address: OTHER, shareBps: 9700 }]);
  assert.deepEqual(errors, [{ line: 4, code: 'bad-address' }, { line: 5, code: 'bad-share' }]);
  assert.equal(formatLines(GOOD.donation), `${XRAY} 300`);
});
