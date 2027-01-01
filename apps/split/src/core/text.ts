// The words of the split page, in English and Chinese. Chinese terms follow
// PROPOSAL.zh.md and docs/design/split-factory.zh.md: 机场 (shop),
// 分账合约 (split), 分账工厂 (split factory), 分账页面, 共有人 (co-owner),
// 捐赠 (donation), 等级, 判官, 行会.

export type Lang = 'en' | 'zh';

type Words = Record<string, { readonly en: string; readonly zh: string }>;

export const W = {
  title: { en: 'Create a split', zh: '创建分账合约' },
  lede: {
    en: 'This page creates your shop’s split with one call to the split factory, sent from your own browser wallet. Check every line before you confirm the call in the wallet.',
    zh: '本页通过对分账工厂的一次调用创建你的机场的分账合约，这次调用由你自己的浏览器钱包发送。在钱包里确认之前，请核对每一行。',
  },
  noscript: {
    en: 'This page needs JavaScript to read the chain and to send the call. Without it, use the factory’s “Write contract” page on a block explorer, or the cast send command the installer prints.',
    zh: '本页需要 JavaScript 才能读取链上数据和发送调用。没有 JavaScript 时，请使用区块浏览器上分账工厂的“Write contract”页面，或安装程序给出的 cast send 命令。',
  },
  neverKey: {
    en: 'This page never asks for a private key or recovery words, and holds no key. It keeps nothing in cookies or local storage.',
    zh: '本页从不要求私钥或助记词，也不持有任何密钥。它不在 cookie 或本地存储中保存任何内容。',
  },
  fragmentNote: {
    en: 'The link the installer prints fills in this form. The part after # is never sent to the web host.',
    zh: '安装程序给出的链接会填好这个表单。# 之后的部分从不发送给网站主机。',
  },
  fragmentBad: { en: 'The link could not be read', zh: '无法读取这个链接' },
  split: { en: 'The split', zh: '分账合约' },
  chain: { en: 'Chain', zh: '链' },
  token: { en: 'Token', zh: '代币' },
  tokenUnknown: { en: 'not USDC or USDT on this chain', zh: '不是这条链上的 USDC 或 USDT' },
  donations: {
    en: 'Donation recipients, one per line: the address and the share in basis points (300 = 3%)',
    zh: '捐赠对象，每行一个：地址和以基点计的份额（300 = 3%）',
  },
  coOwners: { en: 'Co-owners, one per line, in the same way', zh: '共有人，每行一个，格式相同' },
  summary: { en: 'What will be created', zh: '将要创建的内容' },
  recipient: { en: 'Recipient', zh: '收款人' },
  share: { en: 'Share', zh: '份额' },
  kind: { en: 'Kind', zh: '类别' },
  kindDonation: { en: 'donation', zh: '捐赠' },
  kindCoOwner: { en: 'co-owner', zh: '共有人' },
  notMaintainer: {
    en: 'not a maintainer address in the release record: sulam-check will show level 1 as not met (L1.2)',
    zh: '不是发布记录中的维护者地址：sulam-check 会显示未达到等级 1（L1.2）',
  },
  donationTotal: { en: 'Donation total', zh: '捐赠合计' },
  total: { en: 'All shares', zh: '全部份额' },
  address: { en: 'Split address', zh: '分账合约地址' },
  factory: { en: 'Split factory', zh: '分账工厂' },
  addressNote: {
    en: 'Computed in this page from the recorded factory, the released creation code and these shares. The same shares always give this address.',
    zh: '由本页根据记录的分账工厂、发布的创建代码和这些份额算出。同样的份额总是得出同一个地址。',
  },
  notReady: { en: 'Not ready to send', zh: '尚不能发送' },
  ready: { en: 'The shares follow the rules. Check them on the chain next.', zh: '份额符合规则。下一步在链上核对。' },
  reads: { en: 'Reading the chain', zh: '读取链上数据' },
  rpc: {
    en: 'Public RPC URL (optional). Left empty, the page reads through your wallet.',
    zh: '公共 RPC 地址（可选）。留空时，本页通过你的钱包读取。',
  },
  readsNote: {
    en: 'Nothing is read until you press a button. Your wallet’s node, or the RPC you name, learns your IP address and the addresses in the queries.',
    zh: '在你按下按钮之前，本页不读取任何内容。你的钱包所用的节点，或你填写的 RPC，能得知你的 IP 地址和查询中的地址。',
  },
  checkBtn: { en: 'Check on the chain', zh: '在链上核对' },
  createBtn: { en: 'Create the split with my wallet', zh: '用我的钱包创建分账合约' },
  noWallet: {
    en: 'No browser wallet found (EIP-1193, such as MetaMask or Rabby).',
    zh: '没有找到浏览器钱包（EIP-1193，例如 MetaMask 或 Rabby）。',
  },
  passed: { en: 'passed', zh: '通过' },
  failed: { en: 'failed', zh: '未通过' },
  'check-reader-chain': { en: 'The chain read is the split’s chain', zh: '读取的链就是分账合约所在的链' },
  'check-factory-code': { en: 'The code at the factory’s address has the recorded code hash', zh: '分账工厂地址上的代码具有记录的代码哈希' },
  'check-predict': { en: 'The factory’s predict gives the same address', zh: '分账工厂的 predict 给出同一个地址' },
  'check-address': { en: 'What is at the split address', zh: '分账合约地址上有什么' },
  'at-free': { en: 'Nothing is there yet. The split can be created.', zh: '那里还没有合约，可以创建分账合约。' },
  'at-created': {
    en: 'Already created: this split is there and is proved. Nothing to send.',
    zh: '已经创建：这个分账合约已经在那里，并已证明。无需发送。',
  },
  'at-other-code': { en: 'Other code is at this address. Nothing will be sent.', zh: '这个地址上有别的代码。不会发送任何内容。' },
  sent: { en: 'Sent. Transaction', zh: '已发送。交易' },
  waiting: { en: 'Waiting for the transaction to be mined…', zh: '等待交易上链…' },
  createdTitle: { en: 'The split is created', zh: '分账合约已创建' },
  codeHash: { en: 'Code hash (the released one)', zh: '代码哈希（与发布的一致）' },
  installerNote: {
    en: 'The installer finds the split by itself. You do not need to type its address back.',
    zh: '安装程序会自己找到这个分账合约，不需要你再填回地址。',
  },
  proveNote: {
    en: 'The installer and sulam-check prove every split from the chain, whatever sent the call. This page cannot make a wrong split pass.',
    zh: '安装程序和 sulam-check 都从链上证明每一个分账合约，不论调用由谁发送。本页无法让错误的分账合约通过。',
  },
  donationsField: { en: 'donation recipients', zh: '捐赠对象' },
  coOwnersField: { en: 'co-owners', zh: '共有人' },
} as const satisfies Words;

export type Key = keyof typeof W;

/** Why something failed or cannot be done: problems, check reasons, link errors. */
export const REASONS: Words = {
  // plan problems (plan.ts)
  'unknown-chain': { en: 'not a chain Sulam sells on', zh: '不是 Sulam 支持的链' },
  'no-release-recorded': { en: 'no release is recorded for this chain yet', zh: '这条链还没有记录任何发布' },
  'release-withdrawn': { en: 'every release recorded for this chain was withdrawn', zh: '为这条链记录的版本都已撤回' },
  'factory-not-recorded': {
    en: 'this build of the page records no split factory for this chain yet',
    zh: '本页的这个版本还没有记录这条链上的分账工厂',
  },
  'unknown-token': { en: 'the token is not USDC or USDT on this chain', zh: '这个代币不是这条链上的 USDC 或 USDT' },
  'no-donation': { en: 'at least one donation recipient is needed', zh: '至少需要一个捐赠对象' },
  'too-many': { en: 'at most 32 recipients in all', zh: '收款人合计最多 32 个' },
  'zero-address': { en: 'the zero address cannot be a recipient', zh: '零地址不能做收款人' },
  'zero-share': { en: 'every share must be at least 1 basis point', zh: '每个份额至少 1 个基点' },
  'token-recipient': { en: 'the token’s own address cannot be a recipient', zh: '代币自己的地址不能做收款人' },
  duplicate: { en: 'an address appears twice', zh: '有地址出现了两次' },
  'shares-not-whole': { en: 'all shares must add up to 10000 basis points (100%)', zh: '全部份额之和必须是 10000 基点（100%）' },
  'donation-low': { en: 'the donation must be at least 300 basis points (3%)', zh: '捐赠至少 300 基点（3%）' },
  'not-maintainer': {
    en: 'every donation recipient must be a maintainer the release lists (sulam-check L1.2)',
    zh: '每个捐赠对象都必须是发布记录列出的维护者（sulam-check L1.2）',
  },
  // checks and sending (onchain.ts)
  'wrong-chain': { en: 'the node is on another chain', zh: '节点在另一条链上' },
  'factory-absent': {
    en: 'no code at the factory’s address: the factory is not deployed on this chain',
    zh: '分账工厂地址上没有代码：这条链上还没有部署分账工厂',
  },
  'factory-code-differs': { en: 'the code there is not the recorded factory’s', zh: '那里的代码不是记录的分账工厂' },
  'predict-differs': { en: 'the factory’s predict gives another address', zh: '分账工厂的 predict 给出了另一个地址' },
  'other-code': { en: 'other code is at the split address', zh: '分账合约地址上有别的代码' },
  'read-failed': { en: 'the read failed', zh: '读取失败' },
  'endpoint-refused': { en: 'the RPC URL must be https, or http to this machine', zh: 'RPC 地址必须是 https，或本机的 http' },
  'wallet-chain-refused': { en: 'the wallet did not switch to this chain', zh: '钱包没有切换到这条链' },
  'wallet-chain-unknown': { en: 'the wallet does not know this chain; add it in the wallet first', zh: '钱包不认识这条链；请先在钱包里添加' },
  'wallet-chain-still-wrong': { en: 'the wallet is still on another chain', zh: '钱包仍在另一条链上' },
  'wallet-refused': { en: 'the wallet refused the request or was closed', zh: '钱包拒绝了请求或已关闭' },
  'no-wallet': { en: 'no browser wallet found', zh: '没有找到浏览器钱包' },
  'no-reader': { en: 'no wallet and no RPC URL to read the chain with', zh: '没有钱包，也没有用来读取链上数据的 RPC 地址' },
  'no-account': { en: 'the wallet gave no account', zh: '钱包没有给出账户' },
  'bad-answer': { en: 'unexpected answer', zh: '意外的回答' },
  'plan-not-ready': { en: 'fix the problems above first', zh: '请先解决上面的问题' },
  'already-created': { en: 'the split is already created; nothing to send', zh: '分账合约已经创建；无需发送' },
  'checks-failed': { en: 'a check failed', zh: '有一项核对未通过' },
  'tx-failed': { en: 'the transaction failed (reverted); nothing was created', zh: '交易失败（被回退），没有创建任何内容' },
  'not-proved': { en: 'the code at the split address is not proved as the released split', zh: '分账合约地址上的代码未被证明是发布的分账合约' },
  timeout: {
    en: 'no receipt yet; look up the transaction in your wallet or a block explorer',
    zh: '还没有回执；请在钱包或区块浏览器里查看这笔交易',
  },
  // link and form (fragment.ts)
  empty: { en: 'it is empty', zh: '内容为空' },
  malformed: { en: 'it is not in the format of version 1', zh: '不符合第 1 版的格式' },
  'unknown-key': { en: 'it has a field this page does not know', zh: '含有本页不认识的字段' },
  'duplicate-key': { en: 'a field appears twice', zh: '有字段出现了两次' },
  missing: { en: 'a field is missing', zh: '缺少字段' },
  'unsupported-version': { en: 'it is of a version this page does not read', zh: '版本不是本页能读取的' },
  'bad-chain': { en: 'the chain id is not a number', zh: '链 ID 不是数字' },
  'bad-address': { en: 'an address is not 0x and 40 hex digits', zh: '有地址不是 0x 加 40 位十六进制数' },
  'bad-checksum': { en: 'an address has a wrong checksum (letter case)', zh: '有地址的校验和（大小写）不对' },
  'bad-share': { en: 'a share is not a whole number from 1 to 10000', zh: '有份额不是 1 到 10000 的整数' },
  'bad-recipient': { en: 'a recipient is not an address and a share', zh: '有收款人不是“地址和份额”' },
};

export function t(lang: Lang, key: Key): string {
  return W[key][lang];
}

/** The 'not-maintainer' problem, for one address: it names the chain and the address. */
export function notMaintainerText(lang: Lang, chain: string, address: string): string {
  return lang === 'en'
    ? `On ${chain}, every donation recipient must be a maintainer the release lists (sulam-check L1.2). ${address} is not one.`
    : `在 ${chain} 上，每个捐赠对象都必须是发布记录列出的维护者（sulam-check L1.2）。${address} 不是。`;
}

/** "line 3" / "第 3 行". */
export function lineOf(lang: Lang, n: number): string {
  return lang === 'en' ? `line ${n}` : `第 ${n} 行`;
}

/** The words for a reason code; the code itself when there are none. */
export function reason(lang: Lang, code: string): string {
  return REASONS[code]?.[lang] ?? code;
}
