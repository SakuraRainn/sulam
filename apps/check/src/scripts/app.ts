// Browser glue: form → core → render. Nothing is sent before the visitor
// presses Check (D4). A "#<chain>/0x<seller>[/from=n]" fragment only fills
// the form. Nothing is stored: no cookies, no local storage, no IndexedDB (D7).
// Chain data reaches the page only through textContent (render.ts).

import { chainByKey } from '../core/chains.ts';
import { InputError, chainOfLink, fragmentOf, parseFragment, parseLink, resolveLink } from '../core/input.ts';
import { anchorEndpoints } from '../core/release.ts';
import { runCheck } from '../core/report.ts';
import { Rpc, allowedUrl } from '../core/rpc.ts';
import { reason, t, type Lang } from '../core/text.ts';
import { isAddress } from '../core/abi.ts';
import { render, type MiniDocument } from './render.ts';

const lang = (document.body.dataset.lang === 'zh' ? 'zh' : 'en') as Lang;
const $ = <E extends HTMLElement>(id: string) => document.getElementById(id) as E;
const form = $<HTMLFormElement>('check-form');
const chainSel = $<HTMLSelectElement>('f-chain');
const seller = $<HTMLInputElement>('f-seller');
const linkIn = $<HTMLInputElement>('f-link');
const fromIn = $<HTMLInputElement>('f-from');
const eps = $<HTMLTextAreaElement>('f-endpoints');
const noticeList = $<HTMLUListElement>('notice-endpoints');
const status = $<HTMLParagraphElement>('status');
const out = $<HTMLDivElement>('report');
const button = $<HTMLButtonElement>('f-check');

let endpointsEdited = false;

function endpointLines(): string[] {
  return eps.value.split('\n').map((s) => s.trim()).filter(Boolean);
}

/** The notice lists exactly the endpoints the reads would go to. */
function showNotice(): void {
  // Off Sepolia, two Ethereum mainnet endpoints are asked for the release record.
  const chain = chainByKey(chainSel.value);
  const urls = [...new Set([...endpointLines(), ...(chain ? anchorEndpoints(chain) : [])])];
  const items = urls.map((u) => {
    const li = document.createElement('li');
    const code = document.createElement('code');
    code.textContent = u;
    li.append(code);
    if (!allowedUrl(u)) li.append(lang === 'en' ? ' (refused: https or this machine only)' : '（拒绝：只接受 https 或本机）');
    return li;
  });
  noticeList.replaceChildren(...items);
}

function chainEndpoints(): string {
  return chainSel.selectedOptions[0]?.dataset.endpoints ?? '';
}

chainSel.addEventListener('change', () => {
  if (!endpointsEdited) eps.value = chainEndpoints();
  showNotice();
});
eps.addEventListener('input', () => {
  endpointsEdited = true;
  showNotice();
});

// The fragment fills the form; it starts nothing.
try {
  if (location.hash.length > 1) {
    const s = parseFragment(decodeURIComponent(location.hash));
    chainSel.value = s.chain.key;
    eps.value = chainEndpoints();
    seller.value = s.seller;
    if (s.from !== null) fromIn.value = String(s.from);
  }
} catch {
  /* a fragment that names no service: the form stays empty */
}
showNotice();

function say(text: string): void {
  status.textContent = text;
}

form.addEventListener('submit', async (e) => {
  e.preventDefault();
  const urls = endpointLines();
  if (urls.length === 0 || urls.some((u) => !allowedUrl(u))) {
    say(`${t(lang, 'failed')}: ${lang === 'en' ? 'endpoints must be https, or http to this machine' : '节点必须是 https，或本机的 http'}`);
    return;
  }
  const from = fromIn.value.trim();
  if (from && !/^[0-9]{1,15}$/.test(from)) {
    say(`${t(lang, 'failed')}: ${t(lang, 'fromBlock')}`);
    return;
  }
  button.disabled = true;
  out.replaceChildren();
  say(t(lang, 'reading'));
  try {
    let chain = chainByKey(chainSel.value)!;
    let sellerKey = seller.value.trim();
    const rpcFor = (u: string[]) => new Rpc(u);
    let rpc: Rpc;
    if (linkIn.value.trim()) {
      const link = parseLink(linkIn.value.trim());
      chain = chainOfLink(link);
      chainSel.value = chain.key;
      showNotice();
      rpc = rpcFor(urls);
      sellerKey = (await resolveLink(rpc, link)).seller;
      seller.value = sellerKey;
    } else {
      if (!isAddress(sellerKey)) throw new InputError('bad-address');
      rpc = rpcFor(urls);
    }
    const service = { chain, seller: sellerKey, from: from ? Number(from) : null };
    // Keeps the service in the address bar for a later visit; the part after # is never sent.
    history.replaceState(null, '', fragmentOf(service));
    const { report } = await runCheck({ ...service, endpoints: urls }, {
      rpc,
      progress: (step, done, total) => say(`${t(lang, 'reading')} ${step}${total ? ` ${Math.floor(((done ?? 0) * 100) / total)}%` : ''}`),
    });
    out.replaceChildren(render(document as unknown as MiniDocument, lang, report) as unknown as Node);
    say('');
  } catch (err) {
    const code = err instanceof InputError ? err.code : (err as Error).message;
    say(`${t(lang, 'failed')}: ${reason(lang, code) || code}`);
  } finally {
    button.disabled = false;
  }
});
