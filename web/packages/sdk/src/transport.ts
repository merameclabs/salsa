// The transport: HTTPS to `salsa serve` as the agent file's principal, with an access token and
// a fresh DPoP proof on every request (the Python SDK's _http.py).
//
// - **Tokens:** `POST URL/oauth/token` (the client credentials grant, a client assertion and a
//   proof). A token is reused until 60 s before it expires; requests at once share one fetch of
//   it. Each token request reads the agent file and its key again, since a restarted
//   `salsa serve --dev` writes a new key.
// - **A 401:** with `invalid_token`, a new token and the request sent once more with a new proof;
//   any other 401, or a second one, is the answer.
// - **REST's refusals:** `fetch` rejects with the server's error as a `SalsaError`, so that REST, MCP
//   and the network all fail with one class.
// - **TLS:** the agent file's `ca_file` as the only trust anchors, else the system's.
// - **`httpSeconds`:** the wall time spent inside HTTP requests to the server, token requests
//   included (overlapping requests each count).
//
// No error or inspection holds the key, a token or a proof: the errors raised here are built from
// the server's answers and this file's words.

import { ASSERTION_TYPE, type AgentFile, loadAgentFile } from './auth.ts';
import { SalsaError, isObject, oneLine } from './errors.ts';

/** A token is renewed this long before it expires. */
const TOKEN_MARGIN_S = 60;
/** An access token as a header can carry it: visible ASCII, no space. */
const TOKEN_SHAPE = /^[\x21-\x7e]{1,4096}$/;
const INSPECT = Symbol.for('nodejs.util.inspect.custom');

export interface TransportOptions {
  readonly dev: boolean;
  /** Overrides the agent file's `url`. */
  readonly url?: string | undefined;
  /** Each request's limit, in milliseconds. */
  readonly timeoutMs: number;
  /** What sends each request (the HTTPS one that trusts the agent file's `ca_file` by default). */
  readonly fetch: typeof fetch;
}

/** A REST refusal: problem details, or the agent API's envelope, whose members are `data`. */
async function restError(response: Response): Promise<SalsaError> {
  const text = await response.text();
  let body: unknown = null;
  try {
    body = JSON.parse(text);
  } catch {
    // Not JSON: a proxy's page, say.
  }
  const { status } = response;
  const after = Number(response.headers.get('retry-after') ?? NaN);
  const retryAfter = Number.isFinite(after) && after >= 0 ? after : null;
  const error = isObject(body) && isObject(body.error) ? body.error : body;
  if (!isObject(error) || typeof error.code !== 'string') {
    return new SalsaError('http_error', `HTTP ${status}: ${oneLine(text, 200)}`, { status, retryAfter });
  }
  const detail = String(error.detail ?? error.message ?? error.code);
  return new SalsaError(error.code, detail, { status, retryable: error.retryable === true, retryAfter, data: error });
}

/** HTTPS to the server, with tokens and proofs. */
export class Transport {
  #agent: AgentFile;
  /** The server, as the agent file named it when the transport was made: the file read again
   * (`#fetchToken`) brings a new key, never another server. */
  readonly #url: string;
  readonly #options: TransportOptions;
  #token: string | null = null;
  #tokenUntil = 0;
  #pending: Promise<string> | null = null;
  /** Whether the last REST answer carried `Salsa-Resumed: true`. */
  lastResumed = false;
  httpSeconds = 0;

  constructor(agent: AgentFile, options: TransportOptions) {
    this.#agent = agent;
    this.#url = agent.server.url;
    this.#options = options;
  }

  get url(): string {
    return this.#url;
  }

  get principal(): string {
    return this.#agent.principal;
  }

  [INSPECT](): string {
    return `Transport(url=${JSON.stringify(this.url)}, principal=${JSON.stringify(this.principal)})`;
  }

  /** One request through the `fetch`: its response, or `unreachable` (never with the request). */
  async #send(url: string, init: RequestInit, timeoutMs: number | undefined): Promise<Response> {
    const limit = AbortSignal.timeout(timeoutMs ?? this.#options.timeoutMs);
    const caller = init.signal ?? null;
    const signal = caller === null ? limit : AbortSignal.any([caller, limit]);
    const start = performance.now();
    let failure: string;
    try {
      const response = await this.#options.fetch(url, { ...init, signal });
      // Read whole here, so that a timeout covers the body too.
      const body = response.status === 204 || response.status === 205 || response.status === 304 ? null : await response.arrayBuffer();
      return new Response(body, { status: response.status, headers: response.headers });
    } catch (e) {
      if (caller?.aborted === true) throw caller.reason;
      // The error's own words, never its cause: a request in a cause would hold its headers.
      failure = limit.aborted
        ? `salsa serve at ${this.url} didn't answer in time`
        : `can't reach salsa serve at ${this.url}: ${e instanceof Error ? `${e.name}: ${e.message}` : String(e)}`;
    } finally {
      this.httpSeconds += (performance.now() - start) / 1000;
    }
    throw new SalsaError('unreachable', oneLine(failure), { retryable: true });
  }

  async #fetchToken(): Promise<string> {
    // The file and the key again: a restarted --dev server has a new key.
    this.#agent = await loadAgentFile(this.#agent.path, this.#options.dev, this.#options.url);
    const endpoint = `${this.url}/oauth/token`;
    const at = Math.floor(Date.now() / 1000);
    const form = new URLSearchParams({
      grant_type: 'client_credentials',
      client_assertion_type: ASSERTION_TYPE,
      client_assertion: await this.#agent.key.assertion(this.#agent.principal, endpoint, at),
    });
    const response = await this.#send(
      endpoint,
      {
        method: 'POST',
        headers: { 'Content-Type': 'application/x-www-form-urlencoded', DPoP: await this.#agent.key.proof('POST', endpoint, undefined, at) },
        body: form.toString(),
      },
      undefined,
    );
    const text = await response.text();
    let body: unknown = null;
    try {
      body = JSON.parse(text);
    } catch {
      // Not JSON: said below.
    }
    if (response.status === 200 && isObject(body)) {
      const token = body.access_token;
      if (typeof token === 'string' && !TOKEN_SHAPE.test(token)) {
        // Never quoted: a header would refuse it, and its message would hold it.
        throw new SalsaError('unauthenticated', "the token endpoint's access_token isn't 1 to 4,096 visible ASCII characters", { status: 200 });
      }
      if (typeof token === 'string' && body.token_type === 'DPoP') {
        const life = typeof body.expires_in === 'number' ? body.expires_in : 600;
        this.#token = token;
        this.#tokenUntil = performance.now() / 1000 + life - TOKEN_MARGIN_S;
        return token;
      }
      throw new SalsaError('unauthenticated', "the token endpoint's answer has no DPoP access_token", { status: 200 });
    }
    if (isObject(body) && typeof body.error === 'string') {
      const data: Record<string, unknown> = { error: body.error };
      if (body.error_description !== undefined) data.error_description = body.error_description;
      throw new SalsaError(body.error, oneLine(String(body.error_description ?? '')), { status: response.status, data });
    }
    throw new SalsaError('unauthenticated', `the token request failed: HTTP ${response.status}: ${oneLine(text, 200)}`, {
      status: response.status,
    });
  }

  /** The access token: the one held, or a new one. */
  async token(): Promise<string> {
    if (this.#token !== null && performance.now() / 1000 < this.#tokenUntil) return this.#token;
    this.#pending ??= this.#fetchToken().finally(() => {
      this.#pending = null;
    });
    return await this.#pending;
  }

  /**
   * `init` to `url` (on the server) with the token and a fresh proof (whose `htu` has no query):
   * the response, read. A 401 with `invalid_token` is sent once more with a new token; another
   * is the answer. `timeoutMs` overrides the transport's limit.
   */
  async request(url: string, init: RequestInit = {}, timeoutMs?: number): Promise<Response> {
    if (!url.startsWith(`${this.url}/`)) throw new SalsaError('invalid_request', `${url} isn't on the agent file's server, ${this.url}`);
    const method = (init.method ?? 'GET').toUpperCase();
    let renewed = false;
    for (;;) {
      const token = await this.token();
      const headers = new Headers(init.headers);
      headers.set('Authorization', `DPoP ${token}`);
      headers.set('DPoP', await this.#agent.key.proof(method, url, token));
      const response = await this.#send(url, { ...init, method, headers }, timeoutMs);
      if (response.status !== 401) return response;
      const challenge = response.headers.get('www-authenticate') ?? '';
      if (!challenge.includes('invalid_token') || renewed) return response;
      renewed = true;
      this.#token = null;
    }
  }

  /** The `fetch` @salsa/api makes its calls with: `request`, and `lastResumed` from each answer. A
   * refusal rejects with its `SalsaError`, which @salsa/api passes on unchanged. */
  readonly fetch = (async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = input instanceof Request ? input.url : String(input);
    this.lastResumed = false;
    const response = await this.request(url, init);
    if (!response.ok) throw await restError(response);
    this.lastResumed = response.headers.get('salsa-resumed') === 'true';
    return response;
  }) as typeof fetch;
}
