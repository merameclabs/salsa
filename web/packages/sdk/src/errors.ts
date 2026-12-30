// `SalsaError`: every failure the SDK reports (the README's "Errors").

/** An image as Salsa sent it: its bytes and its media type (`image/png`, or `image/jpeg` for a
 * PNG over the observation's `max_bytes`). */
export interface Image {
  readonly data: Uint8Array;
  readonly mimeType: string;
}

/** What a `SalsaError` carries besides its code and its words. */
export interface SalsaErrorInit {
  /** The HTTP status, when there was one. */
  readonly status?: number | null;
  readonly retryable?: boolean;
  /** Seconds, from a tool error's `retry_after` or REST's `Retry-After`. */
  readonly retryAfter?: number | null;
  /** REST's error object, an MCP tool error's `structuredContent`, a JSON-RPC error object, or the
   * run that `Run.result` couldn't bring to `done`. */
  readonly data?: Record<string, unknown> | null;
  /** An MCP tool error's image, when it carries one (a stale act's new screen). */
  readonly image?: Image | null;
}

/**
 * A failure: REST's refusal, an MCP tool error, a JSON-RPC error, the agent file's, the token endpoint's, or the
 * transport's.
 *
 * - `code`: the server's (`policy_denied`, `stale_observation`, …), `protocol` for a JSON-RPC
 *   error or an answer that isn't one, `unreachable` for the network, `agent_file` for a bad
 *   agent file, `unauthenticated` (or the token endpoint's own) for a refused sign-in.
 * - `detail`: the words, for people; `message` is `CODE: DETAIL`.
 * - `ranActions`: from `Desktop.actAll`, how many of the caller's actions the acts before the
 *   failing one ran in full (0 when nothing ran).
 *
 * It never holds a credential: the SDK builds it from the server's answers and its own words,
 * never from a request's headers.
 */
export class SalsaError extends Error {
  readonly code: string;
  readonly detail: string;
  readonly status: number | null;
  readonly retryable: boolean;
  readonly retryAfter: number | null;
  readonly data: Record<string, unknown> | null;
  readonly image: Image | null;
  ranActions = 0;

  constructor(code: string, detail: string, init: SalsaErrorInit = {}) {
    super(`${code}: ${detail}`);
    this.name = 'SalsaError';
    this.code = code;
    this.detail = detail;
    this.status = init.status ?? null;
    this.retryable = init.retryable ?? false;
    this.retryAfter = init.retryAfter ?? null;
    this.data = init.data ?? null;
    this.image = init.image ?? null;
  }
}

/** `text` on one line, at most `limit` characters. */
export function oneLine(text: string, limit = 300): string {
  const line = text.split(/\s+/).filter(Boolean).join(' ');
  return line.length <= limit ? line : `${line.slice(0, limit)}…`;
}

export function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}
