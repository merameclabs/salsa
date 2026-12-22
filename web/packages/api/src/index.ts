// @salsa/api: Salsa's API client. `api.ts` is generated from
// api/openapi.json by sdk/python/gen.py; this file is its transport, which makes each call with
// `fetch` (or, for a body of bytes whose progress is asked for, `XMLHttpRequest`: fetch can't say
// how much of a body has gone), and the error every failed call rejects with.

import { Api, type ApiRequest, type FieldError } from './api.ts';

export * from './api.ts';

/** How `createApi` reaches the server. */
export interface ApiOptions {
  /** The API's base URL: `/api/v1` by default, on the page's own origin. */
  readonly baseUrl?: string;
  /**
   * The `fetch` that sends each request: `globalThis.fetch` by default. Every request asks for
   * `credentials: 'same-origin'`, so a page on Salsa's origin sends its sign-in cookie. An
   * embedder's backend passes one that adds its DPoP headers.
   */
  readonly fetch?: typeof fetch;
  /**
   * An `Authorization` header sent with every call, in place of the cookie: the iframe page at
   * Guacamole's address sends its sign-in's session so (`Guacamole SESSION`, the security scheme
   * `guacamole`), which only `launch_create` takes.
   */
  readonly authorization?: string;
}

/**
 * A failed call: the server's error, from problem details (`code`, `detail`, `retryable` and
 * `errors`) or from the agent API's envelope (`detail` its `message`; `errors` null), or else
 * `internal` with the status. A `fetch` that rejects rejects the call as it is, not as this.
 */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly detail: string;
  readonly retryable: boolean;
  readonly errors: readonly FieldError[] | null;

  constructor(
    status: number,
    code: string,
    detail: string,
    retryable: boolean,
    errors: readonly FieldError[] | null,
  ) {
    super(`${code}: ${detail}`);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
    this.detail = detail;
    this.retryable = retryable;
    this.errors = errors;
  }
}

/** An `Api` whose calls go to `options.baseUrl` through `options.fetch`. */
export function createApi(options: ApiOptions = {}): Api {
  const base = (options.baseUrl ?? '/api/v1').replace(/\/+$/, '');
  const send: typeof fetch = options.fetch ?? ((input, init) => globalThis.fetch(input, init));
  // Progress needs the page's own network: a `fetch` of the embedder's sends as it does.
  const progress = options.fetch === undefined && typeof XMLHttpRequest !== 'undefined';
  const { authorization } = options;
  return new Api({
    call: (request) =>
      call(send, base, authorization === undefined ? request : { ...request, headers: { ...request.headers, Authorization: authorization } }, progress),
  });
}

/** Guacamole's answer to a sign-in, with Salsa's own member: the target each
 * connection opens as, and the connections Salsa refused with why (when a blob was posted), or each
 * connection's kind (when a token was). */
export interface GuacamoleTokens {
  readonly authToken: string;
  readonly username: string;
  readonly dataSource: string;
  readonly availableDataSources: readonly string[];
  readonly salsa: {
    readonly connections: Readonly<Record<string, { readonly target: string; readonly kind?: 'ssh' | 'vnc' | 'rdp'; readonly notes?: readonly string[] }>>;
    readonly refused?: Readonly<Record<string, string>>;
  };
}

/**
 * Guacamole's `POST /api/tokens`, outside the API's base: `form` (`data`, the
 * encrypted JSON, or `token`, a token it answered) posted form-encoded to `url` (`/api/tokens`, or
 * `/guacamole/api/tokens`, Guacamole's address). Its answer, or null when it refused the sign-in
 * (Guacamole's 403 `INVALID_CREDENTIALS`, or any other failure). `authToken` is the token a
 * browser opens Salsa with, for `data`, and the sign-in's session, for `token`.
 */
export async function guacamoleTokens(
  url: string,
  form: Readonly<Record<string, string>>,
  send: typeof fetch = (input, init) => globalThis.fetch(input, init),
): Promise<GuacamoleTokens | null> {
  const response = await send(url, {
    method: 'POST',
    credentials: 'omit',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams(form).toString(),
  });
  if (!response.ok) return null;
  return (await response.json()) as GuacamoleTokens;
}

async function call(send: typeof fetch, base: string, request: ApiRequest, progress: boolean): Promise<unknown> {
  let url = base + request.path;
  if (request.query) {
    const params = new URLSearchParams();
    for (const [name, value] of Object.entries(request.query)) {
      if (value !== undefined) params.append(name, String(value));
    }
    const query = params.toString();
    if (query) url += `?${query}`;
  }
  // A binary operation accepts its own media type, and problem details for a failure.
  const accept = `${request.raw ?? 'application/json'}, application/problem+json`;
  const headers: Record<string, string> = { Accept: accept };
  for (const [name, value] of Object.entries(request.headers ?? {})) {
    if (value !== undefined) headers[name] = value;
  }
  const init: RequestInit = { method: request.method, credentials: 'same-origin', headers };
  if (request.body !== undefined) {
    headers['Content-Type'] = 'application/json';
    init.body = JSON.stringify(request.body);
  }
  if (request.data !== undefined) {
    headers['Content-Type'] = request.data.type;
    if (request.progress !== undefined && progress) return sendBytes(url, request, headers, request.progress);
    init.body = request.data.body;
  }
  if (request.signal) init.signal = request.signal;
  const response = await send(url, init);
  if (!response.ok) throw await errorOf(response);
  // A binary answer is the response itself, its body unread: the caller streams it.
  if (request.raw !== undefined) return response;
  if (response.status === 204) return undefined;
  const text = await response.text();
  return text ? (JSON.parse(text) as unknown) : undefined;
}

/** A body of bytes, by `XMLHttpRequest`, saying how much has gone as it goes; an abort of
 * `request.signal` rejects as fetch's does, with an `AbortError`. */
function sendBytes(url: string, request: ApiRequest, headers: Record<string, string>, progress: (sent: number, total: number) => void): Promise<unknown> {
  const body = request.data!.body;
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    const aborted = () => reject(new DOMException('The call was aborted', 'AbortError'));
    if (request.signal?.aborted === true) {
      aborted();
      return;
    }
    request.signal?.addEventListener('abort', () => xhr.abort(), { once: true });
    xhr.open(request.method, url);
    xhr.withCredentials = false;
    for (const [name, value] of Object.entries(headers)) xhr.setRequestHeader(name, value);
    xhr.upload.onprogress = (e) => progress(e.loaded, e.lengthComputable ? e.total : body.size);
    xhr.onabort = aborted;
    xhr.onerror = () => reject(new TypeError('Failed to send the request'));
    xhr.onload = () => {
      const response = new Response(xhr.status === 204 ? null : xhr.responseText, { status: xhr.status });
      if (!response.ok) {
        void errorOf(response).then(reject);
        return;
      }
      const text = xhr.status === 204 ? '' : xhr.responseText;
      resolve(text ? (JSON.parse(text) as unknown) : undefined);
    };
    xhr.send(body);
  });
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** The `ApiError` for a response that isn't a success. */
async function errorOf(response: Response): Promise<ApiError> {
  let body: unknown = null;
  try {
    body = JSON.parse(await response.text());
  } catch {
    // Not JSON: neither form.
  }
  if (isObject(body) && typeof body.code === 'string' && typeof body.status === 'number') {
    const errors = Array.isArray(body.errors) ? (body.errors as FieldError[]) : null;
    const detail = typeof body.detail === 'string' ? body.detail : body.code;
    return new ApiError(response.status, body.code, detail, body.retryable === true, errors);
  }
  const envelope = isObject(body) ? body.error : null;
  if (isObject(envelope) && typeof envelope.code === 'string') {
    const detail = typeof envelope.message === 'string' ? envelope.message : envelope.code;
    return new ApiError(response.status, envelope.code, detail, envelope.retryable === true, null);
  }
  return new ApiError(response.status, 'internal', `HTTP ${response.status}`, false, null);
}
