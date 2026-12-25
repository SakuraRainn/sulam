// Browser glue: form → plan → summary; buttons → reads, the one call, the
// proof. Nothing is read or sent until the operator presses a button. The
// fragment only fills the form. Nothing is stored: no cookies, no local
// storage, no IndexedDB. Values reach the page only through textContent and
// attributes (render.ts).

import { chainById } from '../../../check/src/core/chains.ts';
import { FragmentError, formatFragment, formatLines, parseFragment, parseLines, toChecksum, type SplitInput } from '../core/fragment.ts';
import { ensureChain, preflight, rpcReader, sendCreate, waitForSplit, walletReader, type Eip1193, type Reader } from '../core/onchain.ts';
import { makePlan, type Plan } from '../core/plan.ts';
import { reason, t, type Lang } from '../core/text.ts';
import { renderChecks, renderCreated, renderSummary, type LineError, type MiniDocument } from './render.ts';

const lang = (document.body.dataset.lang === 'zh' ? 'zh' : 'en') as Lang;
const $ = <E extends HTMLElement>(id: string) => document.getElementById(id) as E;
const chainSel = $<HTMLSelectElement>('f-chain');
const tokenSel = $<HTMLSelectElement>('f-token');
const donations = $<HTMLTextAreaElement>('f-donations');
const coowners = $<HTMLTextAreaElement>('f-coowners');
const rpcIn = $<HTMLInputElement>('f-rpc');
const fragmentError = $<HTMLParagraphElement>('fragment-error');
const summary = $<HTMLDivElement>('summary');
const checksOut = $<HTMLDivElement>('checks');
const result = $<HTMLDivElement>('result');
const status = $<HTMLParagraphElement>('status');
const checkBtn = $<HTMLButtonElement>('b-check');
const createBtn = $<HTMLButtonElement>('b-create');
const doc = document as unknown as MiniDocument;
const wallet = (): Eip1193 | null => (window as unknown as { ethereum?: Eip1193 }).ethereum ?? null;

let plan: Plan;
let lineErrors: LineError[] = [];
let busy = false;

function say(text: string): void {
  status.textContent = text;
}

/** The chain's USDC and USDT; a token from the link that is neither is kept, marked, and refused by the plan. */
function fillTokens(chainId: number, keep: string | null): void {
  const chain = chainById(chainId);
  const options = (chain?.tokens ?? []).map((tk) => {
    const o = document.createElement('option');
    o.value = tk.address;
    o.textContent = `${tk.symbol} ${tk.address}`;
    return o;
  });
  if (keep && !options.some((o) => o.value.toLowerCase() === keep.toLowerCase())) {
    const o = document.createElement('option');
    o.value = keep;
    o.textContent = `${keep} (${t(lang, 'tokenUnknown')})`;
    options.push(o);
  }
  tokenSel.replaceChildren(...options);
  if (keep) {
    const match = options.find((o) => o.value.toLowerCase() === keep.toLowerCase());
    if (match) tokenSel.value = match.value;
  }
}

function readForm(): SplitInput {
  const d = parseLines(donations.value);
  const c = parseLines(coowners.value);
  lineErrors = [
    ...d.errors.map((e) => ({ field: 'donations' as const, ...e })),
    ...c.errors.map((e) => ({ field: 'coowners' as const, ...e })),
  ];
  return { chainId: Number(chainSel.value), token: tokenSel.value, donation: d.recipients, contributors: c.recipients };
}

/** Recomputes the plan from the form, in the page only. Any change needs a new check before sending. */
function update(): void {
  plan = makePlan(readForm());
  summary.replaceChildren(renderSummary(doc, lang, plan, lineErrors) as unknown as Node);
  createBtn.disabled = true;
  checksOut.replaceChildren();
  // Keeps the split in the address bar; the part after # is never sent.
  if (lineErrors.length === 0) {
    try {
      // A form with no donation row yet is not a link: the address bar keeps no fragment.
      const hash = plan.input.donation.length ? `#${formatFragment(plan.input)}` : '';
      history.replaceState(null, '', `${location.pathname}${hash}`);
    } catch {
      /* an address the fragment cannot hold: the form still shows it */
    }
  }
}

function ready(): boolean {
  return lineErrors.length === 0 && plan.problems.length === 0;
}

/** The typed RPC URL, else null (the wallet reads). Throws endpoint-refused. */
function typedReader(): Reader | null {
  const url = rpcIn.value.trim();
  return url ? rpcReader(url) : null;
}

// The fragment fills the form; it starts nothing.
try {
  if (location.hash.length > 1) {
    const raw = location.hash.includes('%') ? decodeURIComponent(location.hash) : location.hash;
    const input = parseFragment(raw);
    if (!chainById(input.chainId)) throw new FragmentError('unknown-chain', String(input.chainId));
    chainSel.value = String(input.chainId);
    fillTokens(input.chainId, toChecksum(input.token));
    donations.value = formatLines(input.donation);
    coowners.value = formatLines(input.contributors);
  }
} catch (e) {
  const code = e instanceof FragmentError ? e.code : 'malformed';
  fragmentError.textContent = `${t(lang, 'fragmentBad')}${lang === 'zh' ? '：' : ': '}${reason(lang, code)}`;
}
update();

chainSel.addEventListener('change', () => {
  fillTokens(Number(chainSel.value), null);
  update();
});
for (const el of [tokenSel, donations, coowners]) el.addEventListener('input', update);
tokenSel.addEventListener('change', update);
rpcIn.addEventListener('input', () => {
  createBtn.disabled = true;
  checksOut.replaceChildren();
});

checkBtn.addEventListener('click', async () => {
  if (busy) return;
  if (!ready()) return say(reason(lang, 'plan-not-ready'));
  busy = true;
  checkBtn.disabled = true;
  createBtn.disabled = true;
  result.replaceChildren();
  say('…');
  try {
    let read = typedReader();
    if (!read) {
      const eth = wallet();
      if (!eth) return say(reason(lang, 'no-reader'));
      // The wallet reads the chain it is on: ask it to switch first.
      const sw = await ensureChain(eth, plan.chain!.id);
      if (!sw.ok) return say(reason(lang, sw.reason));
      read = walletReader(eth);
    }
    const pf = await preflight(read, plan);
    checksOut.replaceChildren(renderChecks(doc, lang, pf) as unknown as Node);
    createBtn.disabled = !pf.canSend;
    say('');
  } catch (e) {
    say(reason(lang, (e as Error).message === 'endpoint-refused' ? 'endpoint-refused' : 'read-failed'));
  } finally {
    busy = false;
    checkBtn.disabled = false;
  }
});

createBtn.addEventListener('click', async () => {
  if (busy) return;
  const eth = wallet();
  if (!eth) return say(t(lang, 'noWallet'));
  busy = true;
  checkBtn.disabled = true;
  createBtn.disabled = true;
  try {
    const read = typedReader();
    // Every check runs again right before the call; any failure sends nothing.
    const sent = await sendCreate(eth, plan, read);
    if (!sent.ok) {
      if (sent.preflight) checksOut.replaceChildren(renderChecks(doc, lang, sent.preflight) as unknown as Node);
      return say(reason(lang, sent.reason));
    }
    say(`${t(lang, 'sent')} ${sent.tx}. ${t(lang, 'waiting')}`);
    const done = await waitForSplit(read ?? walletReader(eth), sent.tx, plan);
    if (!done.ok) return say(`${t(lang, 'sent')} ${sent.tx}: ${reason(lang, done.reason)}`);
    result.replaceChildren(renderCreated(doc, lang, done.split, done.codeHash, sent.tx) as unknown as Node);
    say('');
  } catch (e) {
    say(reason(lang, (e as Error).message === 'endpoint-refused' ? 'endpoint-refused' : 'read-failed'));
  } finally {
    busy = false;
    checkBtn.disabled = false;
  }
});
