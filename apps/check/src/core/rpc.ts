// The only module that talks to the network (docs/design/check.md,
// "Chain endpoints and the visitor's privacy").
//
// - POST JSON-RPC only, with no credentials, no referrer and no cache.
// - At most 4 requests at a time per endpoint.
// - On HTTP 429, a JSON-RPC "rate limit" answer, 5xx or a network failure:
//   back off 1, 2, then 4 seconds,
//   then move to the next endpoint (list reads) or give up (verdict reads).
// - JSON-RPC batches of up to 20 calls where the endpoint takes them.
// - Every request is noted in an in-memory log (method and params) that is
//   never shown, sent or kept. Tests read it.

export interface LoggedRequest {
  readonly url: string;
  readonly method: string;
  readonly params: unknown;
}

export type FetchLike = (url: string, init: {
  method: 'POST';
  headers: Record<string, string>;
  body: string;
  credentials: 'omit';
  referrerPolicy: 'no-referrer';
  cache: 'no-store';
  redirect: 'error';
}) => Promise<{ status: number; text(): Promise<string> }>;

export interface RpcOptions {
  /** Replaced in tests. Defaults to the platform's own. */
  readonly fetchImpl?: FetchLike;
  readonly sleep?: (ms: number) => Promise<void>;
}

/** A JSON-RPC error answer (the node answered, and refused). */
export class RpcError extends Error {
  override name = 'RpcError';
  readonly code: number;
  constructor(code: number, message: string) {
    super(message);
    this.code = code;
  }
}

/** No endpoint could be reached (HTTP failures after the back-off). */
export class UnreachableError extends Error {
  override name = 'UnreachableError';
}

const BACKOFF_MS = [1000, 2000, 4000];
const MAX_IN_FLIGHT = 4;
const MAX_BATCH = 20;
const LOCAL_HOSTS = new Set(['127.0.0.1', 'localhost', '[::1]']);

/** `https:` anywhere, or `http:` to this machine only. Anything else is refused. */
export function allowedUrl(raw: string): boolean {
  let u: URL;
  try {
    u = new URL(raw);
  } catch {
    return false;
  }
  if (u.username || u.password) return false;
  if (u.protocol === 'https:') return true;
  return u.protocol === 'http:' && LOCAL_HOSTS.has(u.hostname);
}

class Gate {
  private active = 0;
  private readonly waiting: (() => void)[] = [];
  async run<R>(f: () => Promise<R>): Promise<R> {
    if (this.active >= MAX_IN_FLIGHT) await new Promise<void>((r) => this.waiting.push(r));
    this.active++;
    try {
      return await f();
    } finally {
      this.active--;
      this.waiting.shift()?.();
    }
  }
}

class HttpFailure extends Error {}

const RATE_LIMITED = /rate.?limit|too many requests|request limit|exceeded .*(quota|capacity)/i;

/** A JSON-RPC answer that says "slow down": treated as HTTP 429. */
function rateLimited(json: unknown): boolean {
  const one = (r: unknown) => {
    const e = (r as { error?: { code?: unknown; message?: unknown } } | null)?.error;
    return !!e && (e.code === 429 || RATE_LIMITED.test(String(e.message ?? '')));
  };
  return Array.isArray(json) ? json.some(one) : one(json);
}

interface Call {
  readonly method: string;
  readonly params: readonly unknown[];
}

export class Endpoint {
  readonly url: string;
  private readonly gate = new Gate();
  private nextId = 1;
  /** Whether this endpoint takes JSON-RPC batches: unknown until tried. */
  batches: boolean | null = null;
  private readonly fetchImpl: FetchLike;
  private readonly log: LoggedRequest[];
  private readonly sleep: (ms: number) => Promise<void>;

  constructor(url: string, fetchImpl: FetchLike, log: LoggedRequest[], sleep: (ms: number) => Promise<void>) {
    if (!allowedUrl(url)) throw new Error(`endpoint refused: ${url}`);
    this.url = url;
    this.fetchImpl = fetchImpl;
    this.log = log;
    this.sleep = sleep;
  }

  private async post(body: unknown): Promise<unknown> {
    return this.gate.run(async () => {
      let res: { status: number; text(): Promise<string> };
      try {
        res = await this.fetchImpl(this.url, {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify(body),
          credentials: 'omit',
          referrerPolicy: 'no-referrer',
          cache: 'no-store',
          redirect: 'error',
        });
      } catch (e) {
        throw new HttpFailure(`network: ${(e as Error).message}`);
      }
      if (res.status === 429 || res.status >= 500) throw new HttpFailure(`http ${res.status}`);
      const text = await res.text();
      let json: unknown;
      try {
        json = JSON.parse(text);
      } catch {
        if (res.status >= 400) throw new RpcError(-32000, `http ${res.status}`);
        throw new HttpFailure('not JSON');
      }
      if (rateLimited(json)) throw new HttpFailure('rate limited');
      return json;
    });
  }

  /** One POST, with the back-off. Throws HttpFailure after the last wait. */
  private async postRetrying(body: unknown): Promise<unknown> {
    for (let attempt = 0; ; attempt++) {
      try {
        return await this.post(body);
      } catch (e) {
        if (!(e instanceof HttpFailure)) throw e;
        if (attempt >= BACKOFF_MS.length - 1) {
          await this.sleep(BACKOFF_MS[attempt]!);
          throw e;
        }
        await this.sleep(BACKOFF_MS[attempt]!);
      }
    }
  }

  private answer(json: unknown, id: number): unknown {
    if (!json || typeof json !== 'object' || (json as { id?: unknown }).id !== id) {
      throw new RpcError(-32603, 'malformed answer');
    }
    const r = json as { result?: unknown; error?: { code?: number; message?: string } };
    if (r.error) throw new RpcError(r.error.code ?? -32000, String(r.error.message ?? 'error'));
    if (!('result' in r)) throw new RpcError(-32603, 'no result');
    return r.result;
  }

  async call(method: string, params: readonly unknown[]): Promise<unknown> {
    const id = this.nextId++;
    this.log.push({ url: this.url, method, params });
    const json = await this.postRetrying({ jsonrpc: '2.0', id, method, params });
    return this.answer(json, id);
  }

  /** Several calls; each answer is a value or an RpcError. */
  async many(calls: readonly Call[]): Promise<(unknown | RpcError)[]> {
    const out: (unknown | RpcError)[] = new Array(calls.length);
    const chunks: number[][] = [];
    for (let i = 0; i < calls.length; i += MAX_BATCH) {
      chunks.push(Array.from({ length: Math.min(MAX_BATCH, calls.length - i) }, (_, k) => i + k));
    }
    const single = async (i: number) => {
      try {
        out[i] = await this.call(calls[i]!.method, calls[i]!.params);
      } catch (e) {
        if (e instanceof RpcError) out[i] = e;
        else throw e;
      }
    };
    await Promise.all(chunks.map(async (idx) => {
      if (idx.length > 1 && this.batches !== false) {
        const ids = idx.map(() => this.nextId++);
        for (const i of idx) this.log.push({ url: this.url, method: calls[i]!.method, params: calls[i]!.params });
        const body = idx.map((i, k) => ({ jsonrpc: '2.0', id: ids[k], method: calls[i]!.method, params: calls[i]!.params }));
        let json: unknown;
        try {
          json = await this.postRetrying(body);
        } catch (e) {
          if (!(e instanceof RpcError)) throw e;
          json = null;
        }
        if (Array.isArray(json) && json.length === idx.length) {
          this.batches = true;
          const byId = new Map<unknown, unknown>(json.map((r) => [(r as { id?: unknown })?.id, r]));
          idx.forEach((i, k) => {
            try {
              out[i] = this.answer(byId.get(ids[k]), ids[k]!);
            } catch (e) {
              out[i] = e;
            }
          });
          return;
        }
        // The endpoint refused the batch: one at a time from now on.
        this.batches = false;
      }
      await Promise.all(idx.map(single));
    }));
    return out;
  }
}

/** The endpoints of one chain: the first is the main endpoint, the second the cross-check. */
export class Rpc {
  readonly endpoints: readonly Endpoint[];
  readonly log: LoggedRequest[] = [];
  private current = 0;

  constructor(urls: readonly string[], options: RpcOptions = {}) {
    const unique = [...new Set(urls)];
    if (unique.length === 0) throw new Error('no endpoint');
    const fetchImpl = options.fetchImpl ?? (globalThis.fetch.bind(globalThis) as unknown as FetchLike);
    const sleep = options.sleep ?? ((ms: number) => new Promise<void>((r) => setTimeout(r, ms)));
    this.endpoints = unique.map((u) => new Endpoint(u, fetchImpl, this.log, sleep));
  }

  /** The endpoint list reads use now. */
  get main(): Endpoint {
    return this.endpoints[this.current]!;
  }

  /** The endpoint that reads the verdict items again: the next one after the main endpoint. */
  get crossCheck(): Endpoint | null {
    if (this.endpoints.length < 2) return null;
    return this.endpoints[(this.current + 1) % this.endpoints.length]!;
  }

  private async failover<R>(f: (e: Endpoint) => Promise<R>): Promise<R> {
    for (;;) {
      try {
        return await f(this.main);
      } catch (e) {
        if (!(e instanceof HttpFailure)) throw e;
        if (!this.next()) throw new UnreachableError(`no endpoint answered (${e.message})`);
      }
    }
  }

  /** Moves list reads to the next endpoint, if there is one. */
  next(): boolean {
    if (this.current + 1 >= this.endpoints.length) return false;
    this.current++;
    return true;
  }

  /** A list read: moves to the next endpoint when one fails. */
  list(method: string, params: readonly unknown[]): Promise<unknown> {
    return this.failover((e) => e.call(method, params));
  }

  listMany(calls: readonly Call[]): Promise<(unknown | RpcError)[]> {
    return this.failover((e) => e.many(calls));
  }

  /** A verdict read on one given endpoint: no failover. A failure is the caller's "could not check". */
  static async on(endpoint: Endpoint, method: string, params: readonly unknown[]): Promise<unknown> {
    try {
      return await endpoint.call(method, params);
    } catch (e) {
      if (e instanceof HttpFailure) throw new UnreachableError(e.message);
      throw e;
    }
  }

  static async onMany(endpoint: Endpoint, calls: readonly Call[]): Promise<(unknown | RpcError)[]> {
    try {
      return await endpoint.many(calls);
    } catch (e) {
      if (e instanceof HttpFailure) throw new UnreachableError(e.message);
      throw e;
    }
  }
}

// ---------- logs in adaptive block ranges ----------

export interface LogFilter {
  readonly address?: string | readonly string[];
  readonly topics: readonly (string | readonly string[] | null)[];
}

export interface RawLog {
  readonly address: string;
  readonly topics: readonly string[];
  readonly data: string;
  readonly blockNumber: string;
  readonly transactionHash: string;
  readonly logIndex: string;
}

/** Anything that answers list reads: an Rpc, or one endpoint pinned for a cross-check. */
export interface Lister {
  list(method: string, params: readonly unknown[]): Promise<unknown>;
  /** Moves to another endpoint; absent where the reader is pinned to one. */
  next?(): boolean;
}

/** One endpoint, no failover: for the cross-check reads. */
export function pinned(endpoint: Endpoint): Lister {
  return { list: (method, params) => Rpc.on(endpoint, method, params) };
}

const START_SPAN = 10_000;
const MAX_SPAN = 500_000;

const hexNum = (n: number) => `0x${n.toString(16)}`;

/**
 * `eth_getLogs` over [from, to] in chunks: start at 10,000 blocks, halve on a
 * refusal down to 1 block (then the next endpoint, or fail), double after 3
 * successes up to 500,000, but never again past a span the endpoint refused.
 */
export async function getLogs(
  rpc: Lister,
  filter: LogFilter,
  from: number,
  to: number,
  onProgress?: (done: number, total: number) => void,
): Promise<RawLog[]> {
  const out: RawLog[] = [];
  const seen = new Set<string>();
  let span = START_SPAN;
  let cap = MAX_SPAN;
  let wins = 0;
  let at = from;
  while (at <= to) {
    const end = Math.min(to, at + span - 1);
    let logs: unknown;
    try {
      logs = await rpc.list('eth_getLogs', [{ ...filter, fromBlock: hexNum(at), toBlock: hexNum(end) }]);
      if (!Array.isArray(logs)) throw new RpcError(-32603, 'logs not a list');
    } catch (e) {
      if (!(e instanceof RpcError)) throw e;
      if (span === 1) {
        // The endpoint refuses even one block (some refuse eth_getLogs without
        // an address): list reads move to the next endpoint.
        if (!rpc.next?.()) throw e;
        span = START_SPAN;
        cap = MAX_SPAN;
        wins = 0;
        continue;
      }
      span = Math.max(1, Math.floor(span / 2));
      cap = span; // the endpoint refused more: never grow past what it took
      wins = 0;
      continue;
    }
    for (const l of logs as RawLog[]) {
      const k = `${l.transactionHash}:${l.logIndex}`;
      if (seen.has(k)) continue;
      seen.add(k);
      out.push(l);
    }
    at = end + 1;
    onProgress?.(at - from, to - from + 1);
    if (++wins >= 3) {
      span = Math.min(cap, span * 2);
      wins = 0;
    }
  }
  return out;
}
