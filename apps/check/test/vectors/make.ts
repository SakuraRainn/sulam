// Makes the ABI test vectors with Foundry's `cast`, so the decoder is tested
// against an encoder that is not its own.
//
//   nix develop -c node apps/check/test/vectors/make.ts
//
// Writes topics.json and abi.json next to this file. The addresses come from
// the fixed test keys in ../fixtures/keys.json.

import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { SIG } from '../../src/core/abi.ts';

const here = dirname(fileURLToPath(import.meta.url));
const keys = JSON.parse(readFileSync(join(here, '../fixtures/keys.json'), 'utf8')) as Record<string, string>;

function cast(...args: string[]): string {
  return execFileSync('cast', args, { encoding: 'utf8' }).trim();
}

// ---------- topics and selectors ----------

const EVENT_KEYS = new Set([
  'Opened', 'Closed', 'Refunded', 'Swept', 'Settled', 'Ruled', 'Lapsed', 'LapsedTrial', 'Resigned',
  'Disputed', 'DeliveryClaimed', 'Posted', 'Revoked', 'Withdrawn', 'Credited', 'Distributed', 'Transfer',
]);
const topics: Record<string, string> = {};
for (const [k, sig] of Object.entries(SIG)) {
  topics[sig] = EVENT_KEYS.has(k) ? cast('sig-event', sig) : cast('sig', sig);
}
writeFileSync(join(here, 'topics.json'), `${JSON.stringify(topics, null, 2)}\n`);

// ---------- calldata and return data ----------

const OFFER =
  '(address,address,address,address,address,address,uint256,uint32,uint32,uint32,bool,(uint16,uint16,uint8)[],bytes32,bytes32,bytes32,uint256,uint256)';
const h = (n: number) => `0x${n.toString(16).padStart(64, '0')}`;
const Z = '0x0000000000000000000000000000000000000000';

interface Rung { buyerBps: number; sellerBps: number; feeBearer: number }
interface Case {
  name: string;
  shape: 'current' | 'trial';
  judge: string;
  guild: string;
  ladder: Rung[];
  confirmWindow: number;
  members: string[];
  amanahHashes: string[];
}

const ladder2: Rung[] = [
  { buyerBps: 0, sellerBps: 10000, feeBearer: 0 },
  { buyerBps: 10000, sellerBps: 0, feeBearer: 1 },
];
const ladder5: Rung[] = [0, 2500, 5000, 7500, 10000].map((b, i) => ({
  buyerBps: b,
  sellerBps: 10000 - b,
  feeBearer: i === 0 ? 0 : 1,
}));

const cases: Case[] = [
  { name: 'named_2', shape: 'current', judge: keys.judge!, guild: Z, ladder: ladder2, confirmWindow: 259200, members: [], amanahHashes: [] },
  {
    name: 'guild_5',
    shape: 'current',
    judge: Z,
    guild: keys.guild!,
    ladder: ladder5,
    confirmWindow: 259200,
    members: [keys.judge!, keys.other!],
    amanahHashes: [h(0xa1), h(0xa2)],
  },
  { name: 'trial_named_2', shape: 'trial', judge: keys.judge!, guild: Z, ladder: ladder2, confirmWindow: 345600, members: [], amanahHashes: [] },
];

const init = cases.map((c) => {
  const rungs = `[${c.ladder.map((r) => `(${r.buyerBps},${r.sellerBps},${r.feeBearer})`).join(',')}]`;
  const offer = `(${keys.seller},${c.judge},${c.guild},${keys.split},${keys.seller},${keys.token},5000000,604800,${c.confirmWindow},86400,false,${rungs},${h(0x7e)},${h(0xaa)},${h(0xbb)},7,1900000000)`;
  const terms = c.shape === 'current'
    ? `(${offer},${keys.buyer},${keys.buyerPayout},1800000000,${Z})`
    : `(${offer},${keys.buyer},${keys.buyerPayout},1800000000)`;
  const sig = c.shape === 'current'
    ? `init((${OFFER},address,address,uint64,address),bytes,bytes,bytes,address[],bytes32[])`
    : `init((${OFFER},address,address,uint64),bytes,bytes,bytes,address[],bytes32[])`;
  const calldata = cast('calldata', sig, terms, '0x1234', `0x${'11'.repeat(65)}`, '0x', `[${c.members.join(',')}]`, `[${c.amanahHashes.join(',')}]`);
  return {
    name: c.name,
    shape: c.shape,
    calldata,
    expect: {
      sellerKey: keys.seller,
      judge: c.judge,
      guild: c.guild,
      sellerPayout: keys.split,
      token: keys.token,
      amount: '5000000',
      deliveryWindow: 604800,
      confirmWindow: c.confirmWindow,
      ladder: c.ladder,
      termsHash: h(0x7e),
    },
  };
});

const stageRet = cast('abi-encode', 'f(address,address,bool,uint16,address,bytes32)', keys.seller!, keys.buyer!, 'true', '2500', keys.judge!, h(0x5a));
const statusWords = ['5', '1', '100', '200', '0', '0', '1700000000', '1700000500', 'false', '0', '0', '0', h(0), '0', Z, Z];
const statusRet = cast(
  'abi-encode',
  'f(uint8,uint256,uint256,uint256,uint256,uint256,uint64,uint64,bool,uint64,uint64,uint256,bytes32,uint256,address,address)',
  ...statusWords,
);
const statusTrialRet = cast(
  'abi-encode',
  'f(uint8,uint256,uint256,uint256,uint256,uint256,uint64,uint64,bool,uint64,uint64,uint256,bytes32,uint256)',
  ...statusWords.slice(0, 14),
);
const aggCall = cast('calldata', 'aggregate3((address,bool,bytes)[])', `[(${keys.order},true,0x200d2ed2),(${keys.order},true,0xc040e6b8)]`);
const aggRet = cast('abi-encode', 'f((bool,bytes)[])', `[(true,0x${'ab'.repeat(40)}),(false,0x)]`);
const splitViews = cast('abi-encode', 'f(address[],uint256[])', `[${keys.maintainer},${keys.other}]`, '[300,200]');
const openedData = cast('abi-encode', 'f(address,uint256,bytes32)', keys.judge!, '5000000', h(0x7e));
const postedData = cast('abi-encode', 'f(bytes)', `0x${Buffer.from('{"v":"eravon.listing/1"}').toString('hex')}`);
const revokedCall = cast('calldata', 'revoked(address,bytes32)', keys.seller!, h(0x7e));

const abi = {
  init,
  stage: { data: stageRet, expect: { ended: true, buyerBps: 2500, judge: keys.judge, salt: h(0x5a) } },
  status: { data: statusRet, expect: { phase: 5, claimedAt: 1700000000 } },
  statusTrial: { data: statusTrialRet, expect: { phase: 5, claimedAt: 1700000000 } },
  aggregate3Call: { data: aggCall, targets: [keys.order, keys.order], calls: ['0x200d2ed2', '0xc040e6b8'] },
  aggregate3Return: { data: aggRet, expect: [{ success: true, data: `0x${'ab'.repeat(40)}` }, { success: false, data: '0x' }] },
  splitViews: { data: splitViews, expect: { addresses: [keys.maintainer, keys.other], shares: [300, 200] } },
  opened: { data: openedData, expect: { judge: keys.judge, amount: '5000000', termsHash: h(0x7e) } },
  posted: { data: postedData, expect: '{"v":"eravon.listing/1"}' },
  revokedCall: { data: revokedCall },
};
writeFileSync(join(here, 'abi.json'), `${JSON.stringify(abi, null, 2)}\n`);
console.log('wrote topics.json and abi.json');
