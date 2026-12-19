// sulam-check on the command line (docs/design/check.md#hosting-and-running-locally).
//
//   node apps/check/src/cli.ts --chain <base|op-mainnet|mainnet|sepolia> --seller <0x…>
//       [--link <eravon://…>] [--rpc <url>]… [--from-block <n>] [--json] [--lang en|zh]
//
// Running it is the consent to contact the endpoints. Exit: 0 met, 1 not met,
// 2 could not check, 64 bad arguments.

import { isAddress } from './core/abi.ts';
import { chainByKey, type Chain } from './core/chains.ts';
import { InputError, chainOfLink, parseLink, resolveLink } from './core/input.ts';
import { exitCode, runCheck, toJson } from './core/report.ts';
import { Rpc, allowedUrl } from './core/rpc.ts';
import { reportText, type Lang } from './core/text.ts';

const USAGE = 'usage: cli.ts --chain <base|op-mainnet|mainnet|sepolia> --seller <0x…> | --link <eravon://…> [--rpc <url>]… [--from-block <n>] [--json] [--lang en|zh]';

export interface Args {
  chain: Chain | null;
  seller: string | null;
  link: string | null;
  rpc: string[];
  from: number | null;
  json: boolean;
  lang: Lang;
}

export function parseArgs(argv: readonly string[]): Args {
  const a: Args = { chain: null, seller: null, link: null, rpc: [], from: null, json: false, lang: 'en' };
  for (let i = 0; i < argv.length; i++) {
    const k = argv[i]!;
    const v = () => {
      const x = argv[++i];
      if (x === undefined) throw new InputError('missing-value');
      return x;
    };
    switch (k) {
      case '--chain': {
        const c = chainByKey(v());
        if (!c) throw new InputError('unknown-chain');
        a.chain = c;
        break;
      }
      case '--seller': {
        const s = v();
        if (!isAddress(s)) throw new InputError('bad-address');
        a.seller = s;
        break;
      }
      case '--link': a.link = v(); break;
      case '--rpc': {
        const u = v();
        if (!allowedUrl(u)) throw new InputError('bad-endpoint');
        a.rpc.push(u);
        break;
      }
      case '--from-block': {
        const n = v();
        if (!/^[0-9]{1,15}$/.test(n)) throw new InputError('bad-from');
        a.from = Number(n);
        break;
      }
      case '--json': a.json = true; break;
      case '--lang': {
        const l = v();
        if (l !== 'en' && l !== 'zh') throw new InputError('bad-lang');
        a.lang = l;
        break;
      }
      default:
        throw new InputError(`unknown-argument ${k}`);
    }
  }
  if (a.link ? a.seller !== null : !(a.chain && a.seller)) throw new InputError('need-chain-and-seller-or-link');
  return a;
}

export async function main(argv: readonly string[], out: (s: string) => void, err: (s: string) => void): Promise<number> {
  let args: Args;
  try {
    args = parseArgs(argv);
  } catch (e) {
    err(`${(e as Error).message}\n${USAGE}\n`);
    return 64;
  }
  try {
    let chain = args.chain;
    let seller = args.seller;
    let link = null;
    if (args.link) {
      link = parseLink(args.link);
      const c = chainOfLink(link);
      if (chain && chain.id !== c.id) throw new InputError('link-chain');
      chain = c;
    }
    const endpoints = args.rpc.length ? args.rpc : [...chain!.endpoints];
    const rpc = new Rpc(endpoints);
    if (link) seller = (await resolveLink(rpc, link)).seller;
    const { report } = await runCheck({ chain: chain!, seller: seller!, from: args.from, endpoints }, { rpc });
    out(args.json ? `${toJson(report)}\n` : reportText(args.lang, report));
    return exitCode(report);
  } catch (e) {
    if (e instanceof InputError && !e.code.startsWith('link-')) {
      err(`${e.message}\n${USAGE}\n`);
      return 64;
    }
    err(`could not check: ${(e as Error).message}\n`);
    return 2;
  }
}

if (import.meta.main) {
  const code = await main(process.argv.slice(2), (s) => process.stdout.write(s), (s) => process.stderr.write(s));
  process.exitCode = code;
}
