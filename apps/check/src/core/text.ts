// The words of the page and the command line, in English and Chinese.
// Chinese terms follow PROPOSAL.zh.md: 机场, 判官, 行会, 等级, 自称, 经证明.
// No judge or guild is ever called recommended, official or Sulam's.

import type { Standard } from './chains.ts';
import type { Item, OrderRow, Report, Verdict } from './types.ts';

export type Lang = 'en' | 'zh';

type Words = Record<string, { en: string; zh: string }>;

export const W = {
  title: { en: 'sulam-check', zh: 'sulam-check' },
  lede: {
    en: 'Reads the public chain from your browser and shows one service’s orders, refunds, payouts and donations, and whether it meets conformance level 1.',
    zh: '在你的浏览器里读取公开的链上数据，显示一个机场的订单、退款、出款和捐赠，以及它是否达到规范符合等级 1。',
  },
  evidence: {
    en: 'A failed check is evidence, not a ruling. A Galeed judge decides whether a deviation breaks Sulam’s principles.',
    zh: '检查不通过只是证据，不是裁决。偏离是否违背 Sulam 的原则，由 Galeed 判官裁定。',
  },
  service: { en: 'Service', zh: '机场' },
  chain: { en: 'Chain', zh: '链' },
  seller: { en: 'Seller’s public address', zh: '卖家公开地址' },
  sellerHint: {
    en: 'Starts with 0x, 42 characters. Never enter a private key or recovery words here.',
    zh: '以 0x 开头，共 42 个字符。不要在这里输入私钥或助记词。',
  },
  link: { en: 'or an Eravon payment link', zh: '或一个 Eravon 付款链接' },
  fromBlock: { en: 'Start block (optional)', zh: '起始区块（可选）' },
  endpoints: { en: 'Chain endpoints, one per line', zh: '链节点，每行一个' },
  check: { en: 'Check', zh: '检查' },
  noticeTitle: { en: 'Before you press Check', zh: '按下检查之前' },
  noticeSends: {
    en: 'Nothing has been sent yet. When you press Check, this page sends requests to these endpoints only:',
    zh: '目前还没有发送任何东西。按下检查后，本页只向以下节点发送请求：',
  },
  learnTitle: { en: 'What each endpoint operator can learn', zh: '每个节点的运营者能得知' },
  learn1: { en: 'your IP address and the time;', zh: '你的 IP 地址和时间；' },
  learn2: {
    en: 'the headers your browser sends: User-Agent, Accept-Language, and Origin, which shows the request came from this page;',
    zh: '浏览器发送的请求头：User-Agent、Accept-Language，以及表明请求来自本页的 Origin；',
  },
  learn3: {
    en: 'the seller’s public address and split addresses in the queries, so it can link your IP to an interest in this service. In some countries, interest in a proxy service is itself sensitive;',
    zh: '查询中的卖家公开地址和分账合约地址，因此它能把你的 IP 与对这个机场的兴趣联系起来。在有些国家，对代理服务感兴趣本身就是敏感的；',
  },
  learn4: {
    en: 'whatever it keeps of that. Each provider has its own logging policy, which Sulam does not control.',
    zh: '以及它保留下来的这些内容。每家服务商有自己的日志政策，Sulam 无法控制。',
  },
  cannotLearn: {
    en: 'They cannot learn any wallet of yours: this page never asks for one. To avoid these costs, use your own node, Tor or a VPN, or run this page or the command line on your own machine.',
    zh: '它们无法得知你的任何钱包：本页从不要求钱包。想避免这些代价，可以用自己的节点、Tor 或 VPN，或在自己的电脑上运行本页或命令行。',
  },
  host: {
    en: 'The web host learns your IP and that you loaded this page, but not which service: that part of the address stays in your browser.',
    zh: '网站主机得知你的 IP 和你打开了本页，但不知道查的是哪个机场：地址中的那部分只留在你的浏览器里。',
  },
  noscript: {
    en: 'This page needs JavaScript: the reads run in your browser. Without it, run the command line on your own machine: nix develop -c node apps/check/src/cli.ts --chain <chain> --seller <address>',
    zh: '本页需要 JavaScript：读取在你的浏览器里进行。没有 JavaScript 时，可以在自己的电脑上运行命令行：nix develop -c node apps/check/src/cli.ts --chain <链> --seller <地址>',
  },
  reading: { en: 'Reading the chain…', zh: '正在读取链上数据…' },
  failed: { en: 'Could not check', zh: '无法检查' },

  conformance: { en: 'Conformance', zh: '规范符合' },
  level1: { en: 'Level 1', zh: '等级 1' },
  level2: { en: 'Level 2: not read by this page', zh: '等级 2：本页不读取' },
  level3: { en: 'Level 3: not attested', zh: '等级 3：未经证明' },
  noLogs: { en: 'No-logs: claimed', zh: '不记日志：自称' },
  met: { en: 'met', zh: '达到' },
  'not-met': { en: 'not met', zh: '未达到' },
  unknown: { en: 'could not check', zh: '无法检查' },
  pass: { en: 'passed', zh: '通过' },
  fail: { en: 'failed', zh: '不通过' },
  scanned: { en: 'Blocks read', zh: '读取的区块' },
  hinted: {
    en: 'Orders before the start block were not read.',
    zh: '起始区块之前的订单没有读取。',
  },
  endpointsUsed: { en: 'Endpoints', zh: '节点' },
  crossCheck: { en: 'cross-check', zh: '交叉核对' },
  releaseUsed: { en: 'Release record', zh: '发布记录' },
  ignored: { en: 'ignored: not an Eravon order', zh: '已忽略：不是 Eravon 订单' },

  orders: { en: 'Orders', zh: '订单' },
  noOrders: { en: 'No orders found.', zh: '没有找到订单。' },
  opened: { en: 'opened', zh: '开启' },
  delivered: { en: 'delivered', zh: '交付' },
  endedAt: { en: 'ended', zh: '结束' },
  paidToSplit: { en: 'paid to the split', zh: '付给分账合约' },
  standardCurrent: { en: 'on the current Eravon contract', zh: '在现行的 Eravon 合约上' },
  standardEarlier: { en: 'on an earlier Eravon contract, which takes no new orders', zh: '在旧版 Eravon 合约上，该合约不再接受新订单' },
  standardTrial: { en: 'on Eravon’s trial contract', zh: '在 Eravon 的试用合约上' },
  judge: { en: 'judge', zh: '判官' },
  guild: { en: 'guild', zh: '行会' },
  copy: { en: 'full address', zh: '完整地址' },

  totals: { en: 'Totals', zh: '合计' },
  tOpened: { en: 'opened', zh: '已开启' },
  tEnded: { en: 'ended', zh: '已结束' },
  tReleased: { en: 'released', zh: '已放款' },
  tRefundedFull: { en: 'refunded in full', zh: '全额退款' },
  tPartly: { en: 'partly refunded', zh: '部分退款' },
  tOpen: { en: 'open now', zh: '进行中' },
  tDispute: { en: 'in dispute', zh: '争议中' },
  tRevenue: { en: 'revenue paid to the split', zh: '付给分账合约的收入' },
  tRefunds: { en: 'refunds', zh: '退款' },
  tRateCount: { en: 'refund rate by count', zh: '按笔数计的退款率' },
  tRateAmount: { en: 'refund rate by amount', zh: '按金额计的退款率' },
  neverOpened: {
    en: 'Orders that were never opened (for example, refused at screening) are not shown: they emit no Opened event, and their payment went back through Eravon.',
    zh: '从未开启的订单（例如筛查时被拒的）不显示：它们没有 Opened 事件，货款已经通过 Eravon 退回。',
  },

  payouts: { en: 'Payouts and donations', zh: '出款与捐赠' },
  share: { en: 'share', zh: '份额' },
  donationRow: { en: 'donation', zh: '捐赠' },
  contributor: { en: 'contributor', zh: '贡献者' },
  credited: { en: 'credited', zh: '已入账' },
  withdrawn: { en: 'withdrawn', zh: '已提取' },
  owed: { en: 'still owed', zh: '尚欠' },
  undistributed: { en: 'undistributed', zh: '未分配' },
  withdrawals: { en: 'withdrawals', zh: '提取记录' },
  elsewhere: { en: 'not from this shop’s orders', zh: '不是来自本机场的订单' },
  explorer: { en: 'explorer', zh: '区块浏览器' },

  plans: { en: 'Plans on sale now', zh: '当前在售套餐' },
  noPlans: { en: 'No plans on sale found.', zh: '没有找到在售套餐。' },
  windows: { en: 'delivery window / refund window', zh: '交付期限 / 退款期限' },
  ladder: { en: 'refund levels', zh: '退款档位' },
} satisfies Words;

export type Key = keyof typeof W;

/** The words for the Eravon contract an order is on. */
export const STANDARD: Readonly<Record<Standard, Key>> = {
  current: 'standardCurrent',
  earlier: 'standardEarlier',
  trial: 'standardTrial',
};

export function t(lang: Lang, key: Key): string {
  return W[key][lang];
}

const REASONS: Words = {
  'no-release-recorded': { en: 'no release recorded in Zikaron yet', zh: 'Zikaron 中尚无发布记录' },
  'release-withdrawn': { en: 'every release recorded for this chain was withdrawn', zh: '为这条链记录的版本都已撤回' },
  'anchor-unread': { en: 'the release record could not be read on Ethereum mainnet', zh: '无法在以太坊主网上读取发布记录' },
  'anchor-not-found': { en: 'the release record was not found on Ethereum mainnet', zh: '在以太坊主网上没有找到发布记录' },
  'terms-not-readable': { en: 'terms not readable', zh: '读不到条款' },
  'read-failed': { en: 'a read failed', zh: '读取失败' },
  'view-reverted': { en: 'a view call reverted', zh: '视图调用被回退' },
  'no-code': { en: 'the payout has no contract code', zh: '收款地址没有合约代码' },
  'no-cross-check': { en: 'no second endpoint to cross-check', zh: '没有第二个节点用于交叉核对' },
  'cross-check-failed': { en: 'the second endpoint did not answer', zh: '第二个节点没有回答' },
  'endpoints-disagree': { en: 'the endpoints disagree', zh: '节点的答案不一致' },
  'code-hash': { en: 'the split’s code is not the released sulam-split', zh: '分账合约的代码不是发布的 sulam-split' },
  'creation-not-found': { en: 'the transaction that created the split was not found', zh: '没有找到创建分账合约的交易' },
  'creation-not-proved': { en: 'the transaction that created the split is not a plain creation of sulam-split with these shares', zh: '创建分账合约的交易不是用这些份额对 sulam-split 的普通创建' },
  'donation-low': { en: 'the donation is below the minimum', zh: '捐赠低于最低份额' },
  'donation-sum': { en: 'donationBps is not the sum of the donation shares', zh: 'donationBps 不等于各捐赠份额之和' },
  'shares-not-whole': { en: 'the shares do not sum to 10000', zh: '份额之和不是 10000' },
  duplicate: { en: 'an address appears twice', zh: '有地址重复' },
  'not-maintainer': { en: 'a donation recipient is not a maintainer in the release record', zh: '有捐赠接收方不是发布记录中的维护者' },
  'token-not-allowed': { en: 'the split’s token is not one G4 allows on this chain', zh: '分账合约的代币不是 G4 在这条链上允许的代币' },
  'token-mismatch': { en: 'the split’s token is not the order’s token', zh: '分账合约的代币不是订单的代币' },
  window: { en: 'the refund window is not 3 days', zh: '退款期限不是 3 天' },
  'last-rung': { en: 'the last refund level is not 100%', zh: '最后一个退款档位不是 100%' },
  'token-not-shop': { en: 'the token is not the shop’s token', zh: '代币不是这个机场的代币' },
  'payout-not-read': { en: 'the payout split was not read', zh: '收款分账合约没有读取' },
  'payout-not-split': { en: 'the payout is not a split that passes L1.1 and L1.2', zh: '收款地址不是通过 L1.1 和 L1.2 的分账合约' },
  'payout-not-checked': { en: 'the payout split could not be checked', zh: '收款分账合约无法检查' },
  'board-not-eravon': { en: 'the board on this chain is not Eravon’s', zh: '这条链上的看板不是 Eravon 的' },
  'nothing-to-check': { en: 'no orders or plans found', zh: '没有找到订单或套餐' },
};

export function reason(lang: Lang, code: string | null | undefined): string {
  if (!code) return '';
  return REASONS[code]?.[lang] ?? code;
}

export const ITEM_NAMES: Record<Item['id'], { en: string; zh: string }> = {
  'L1.1': { en: 'the split is sulam-split as released', zh: '分账合约就是发布的 sulam-split' },
  'L1.2': { en: 'the donation is at least 3% and goes to the maintainers', zh: '捐赠不低于 3%，且给维护者' },
  'L1.3': { en: 'the 3-day refund window and the 100% refund level', zh: '3 天退款期限和 100% 退款档位' },
};

export function itemText(lang: Lang, it: Item): string {
  const head = `${it.id} ${ITEM_NAMES[it.id][lang]}: ${t(lang, it.status)}`;
  return it.reason ? `${head} (${reason(lang, it.reason)})` : head;
}

export function verdictText(lang: Lang, v: Verdict): string {
  return `${t(lang, 'level1')}: ${t(lang, v)}`;
}

const CAUSES: { en: string; zh: string }[] = [
  { en: 'the delivery window passed', zh: '交付期限已过' },
  { en: 'the judge’s offer window passed', zh: '判官的受理期限已过' },
  { en: 'not opened in time', zh: '未按时开启' },
  { en: 'the shop refunded', zh: '机场退款' },
  { en: 'the buyer cancelled', zh: '买家取消' },
];

/**
 * A window in seconds as people say it: whole days as days; under a day,
 * or a part of one, as hours and minutes (seconds only when nothing else
 * is left). "3 days", "2 h", "1 day 6 h", "1 h 30 min"; "3 天", "2 小时".
 */
export function duration(lang: Lang, secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  const rest = s % 60;
  const en = lang === 'en';
  const parts: string[] = [];
  if (d) parts.push(en ? `${d} ${d === 1 ? 'day' : 'days'}` : `${d} 天`);
  if (h) parts.push(en ? `${h} h` : `${h} 小时`);
  if (m) parts.push(en ? `${m} min` : `${m} 分钟`);
  if (rest && parts.length === 0) parts.push(en ? `${rest} s` : `${rest} 秒`);
  if (parts.length === 0) parts.push(en ? '0 h' : '0 小时');
  return parts.join(' ');
}

export function date(lang: Lang, unix: number | null): string {
  if (unix === null) return '—';
  return new Date(unix * 1000).toISOString().slice(0, lang === 'en' ? 16 : 16).replace('T', ' ') + ' UTC';
}

/** An order's state in plain words. */
export function stateText(lang: Lang, r: OrderRow): string {
  const pct = (bps: number | null) => (bps === null ? '?' : `${bps / 100}%`);
  const s = (en: string, zh: string) => (lang === 'en' ? en : zh);
  switch (r.phase) {
    case 'funded':
      return s('waiting for delivery', '等待交付');
    case 'claimed':
      return s(`delivered, refund window open until ${date(lang, r.windowEndsAt)}`, `已交付，退款期限至 ${date(lang, r.windowEndsAt)}`);
    case 'disputed':
      return s('in dispute', '争议中');
    case 'released':
      return s('released', '已放款');
    case 'refunded': {
      const c = r.refundCause !== null ? CAUSES[r.refundCause] : undefined;
      const base = s('refunded in full', '已全额退款');
      return c ? `${base} (${c[lang]})` : base;
    }
    case 'ruled':
      return s(`ruled (buyer’s share ${pct(r.buyerBps)})`, `已裁决（买家得 ${pct(r.buyerBps)}）`);
    case 'settled':
      return s(`settled (buyer’s share ${pct(r.buyerBps)})`, `已和解（买家得 ${pct(r.buyerBps)}）`);
    case 'resigned':
      return s('judge resigned', '判官已辞任');
    case 'lapsed':
      return s('lapsed', '已逾期');
    default:
      return s('state not read', '状态未读取');
  }
}

/** A token amount in its own units (6 decimals for USDC and USDT). */
export function money(amount: string, symbol: string | null): string {
  const v = BigInt(amount);
  const whole = v / 1_000_000n;
  const frac = (v % 1_000_000n).toString().padStart(6, '0').replace(/0+$/, '');
  return `${whole}${frac ? `.${frac}` : ''}${symbol ? ` ${symbol}` : ''}`;
}

export function rate(bps: number | null): string {
  return bps === null ? '—' : `${(bps / 100).toFixed(2)}%`;
}

/** The report as plain text, for the command line. */
export function reportText(lang: Lang, r: Report): string {
  const L: string[] = [];
  const sym = r.tokenSymbol;
  L.push(`sulam-check · ${r.chain} · ${r.seller}`);
  L.push('');
  L.push(`${t(lang, 'conformance')}`);
  L.push(`  ${verdictText(lang, r.level1.verdict)}${r.level1.reason ? ` (${reason(lang, r.level1.reason)})` : ''}`);
  for (const f of r.level1.failures) L.push(`    ${f.where}: ${itemText(lang, f.item)}`);
  L.push(`  ${t(lang, 'level2')}`);
  L.push(`  ${t(lang, 'level3')}`);
  L.push(`  ${t(lang, 'noLogs')}`);
  L.push(`  ${t(lang, 'evidence')}`);
  L.push(`  ${t(lang, 'scanned')}: ${r.range.from}–${r.range.to}`);
  if (r.range.hinted) L.push(`  ${t(lang, 'hinted')}`);
  L.push(`  ${t(lang, 'endpointsUsed')}: ${r.endpoints.main}${r.endpoints.crossCheck ? `; ${t(lang, 'crossCheck')} ${r.endpoints.crossCheck}` : ''}`);
  L.push(`  ${t(lang, 'releaseUsed')}: ${r.release.label ? r.release.label[lang] : reason(lang, r.release.reason)}`);
  if (r.ignored) L.push(`  ${r.ignored} ${t(lang, 'ignored')}`);
  L.push('');
  L.push(t(lang, 'orders'));
  if (r.orders.length === 0) L.push(`  ${t(lang, 'noOrders')}`);
  for (const o of r.orders) {
    L.push(`  ${o.number}  ${o.order}`);
    L.push(`    ${money(o.amount, o.tokenSymbol)}${o.goods ? ` · ${o.goods}` : ''}`);
    L.push(`    ${stateText(lang, o)}`);
    L.push(`    ${t(lang, STANDARD[o.standard])}`);
    L.push(`    ${t(lang, 'opened')} ${date(lang, o.openedAt)} · ${t(lang, 'delivered')} ${date(lang, o.deliveredAt)} · ${t(lang, 'endedAt')} ${date(lang, o.endedAt)}`);
    L.push(`    ${t(lang, 'paidToSplit')} ${money(o.paidToSplit, o.tokenSymbol)}`);
    if (o.judge) L.push(`    ${t(lang, 'judge')} ${o.judge}`);
    if (o.guild) L.push(`    ${t(lang, 'guild')} ${o.guild}`);
    L.push(`    ${itemText(lang, o.level1)}`);
  }
  L.push('');
  const T2 = r.totals;
  L.push(t(lang, 'totals'));
  L.push(`  ${t(lang, 'tOpened')} ${T2.opened} · ${t(lang, 'tEnded')} ${T2.ended} · ${t(lang, 'tReleased')} ${T2.released} · ${t(lang, 'tRefundedFull')} ${T2.refundedInFull} · ${t(lang, 'tPartly')} ${T2.partlyRefunded} · ${t(lang, 'tOpen')} ${T2.open} · ${t(lang, 'tDispute')} ${T2.inDispute}`);
  L.push(`  ${t(lang, 'tRevenue')} ${money(T2.revenue, sym)} · ${t(lang, 'tRefunds')} ${money(T2.refunds, sym)}`);
  L.push(`  ${t(lang, 'tRateCount')} ${rate(T2.refundRateByCount)} · ${t(lang, 'tRateAmount')} ${rate(T2.refundRateByAmount)}`);
  L.push(`  ${t(lang, 'neverOpened')}`);
  L.push('');
  L.push(t(lang, 'payouts'));
  for (const s of r.splits) {
    L.push(`  ${s.address}`);
    L.push(`    ${itemText(lang, s.l11)}`);
    L.push(`    ${itemText(lang, s.l12)}`);
    for (const x of s.recipients) {
      const who = x.donation ? `${t(lang, 'donationRow')}${x.maintainer ? ` ${x.maintainer}` : ''}` : t(lang, 'contributor');
      L.push(`    ${x.address} ${who} ${t(lang, 'share')} ${x.shareBps / 100}% · ${t(lang, 'credited')} ${x.credited !== null ? money(x.credited, sym) : '—'} · ${t(lang, 'withdrawn')} ${x.withdrawn !== null ? money(x.withdrawn, sym) : '—'} · ${t(lang, 'owed')} ${x.owed !== null ? money(x.owed, sym) : '—'}`);
    }
    if (s.undistributed !== null) L.push(`    ${t(lang, 'undistributed')} ${money(s.undistributed, sym)}`);
    for (const w of s.withdrawals) L.push(`    ${t(lang, 'withdrawn')} ${date(lang, w.at)} ${w.recipient} ${money(w.amount, sym)}`);
    if (s.fromElsewhere.count) L.push(`    ${t(lang, 'elsewhere')}: ${s.fromElsewhere.count} · ${money(s.fromElsewhere.amount, sym)}`);
  }
  L.push('');
  L.push(t(lang, 'plans'));
  if (r.plans.length === 0) L.push(`  ${r.plansNote ? reason(lang, r.plansNote) : t(lang, 'noPlans')}`);
  for (const p of r.plans) {
    L.push(`  ${money(p.amount, p.tokenSymbol)}${p.goods ? ` · ${p.goods}` : ''}`);
    L.push(`    ${t(lang, 'windows')}: ${duration(lang, p.deliveryWindow)} / ${duration(lang, p.confirmWindow)}`);
    L.push(`    ${t(lang, 'ladder')}: ${p.ladder.map((x) => `${x.buyerBps / 100}%`).join(' / ')}`);
    L.push(`    ${itemText(lang, p.level1)}`);
  }
  return `${L.join('\n')}\n`;
}
