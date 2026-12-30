// The SDK's tests' stand-in for `salsa serve` (not part of the package's entry): an agent file
// with a fresh key, and `FakeSalsa`, a scripted server behind a `fetch` (the token endpoint,
// `/mcp` and `/api/v1`), as sdk/python/tests/conftest.py's.

import { generateKeyPairSync } from 'node:crypto';
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { Salsa, type SalsaOptions } from './index.ts';

export const SERVER_URL = 'https://127.0.0.1:8443';
export const HANDLE = `sh-${'a'.repeat(24)}`;

/** A tiny stand-in image's bytes: what the scripted tools send as a screen. */
export function picture(shade = 0): Uint8Array {
  return new Uint8Array([0x89, 0x50, 0x4e, 0x47, shade]);
}

/** A stand-in JPEG's bytes: the screen Salsa sends when its PNG is over the observation's
 * `max_bytes` (the scripted desktop's PNG counts as `PLAYED_PNG_BYTES`). */
export const JPEG = new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46, 0x00, 0xff, 0xd9]);
export const PLAYED_PNG_BYTES = 20_000;

/** An image's media type, by its first bytes. */
export function mimeOf(image: Uint8Array): string {
  return image[0] === 0xff && image[1] === 0xd8 && image[2] === 0xff ? 'image/jpeg' : 'image/png';
}

/** A P-256 (or `curve`) PKCS#8 PEM key in `file`, with `mode`. */
export function writeKey(file: string, curve = 'P-256', mode = 0o600): void {
  const { privateKey } = generateKeyPairSync('ec', { namedCurve: curve });
  writeFileSync(file, privateKey.export({ format: 'pem', type: 'pkcs8' }));
  chmodSync(file, mode);
}

/** A directory of its own under the system's temporary one, removed when the process ends. */
export function scratch(): string {
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-sdk-test-'));
  process.once('exit', () => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

/** An agent file (and its key, `key.pem`) in `dir`: its path. */
export function writeAgent(dir: string, doc: Record<string, unknown> = {}, name = 'agent.json'): string {
  mkdirSync(dir, { recursive: true });
  writeKey(path.join(dir, 'key.pem'));
  const file = path.join(dir, name);
  writeFileSync(file, JSON.stringify({ url: SERVER_URL, principal: 'dev', key_file: 'key.pem', ...doc }));
  return file;
}

export function observation(
  width = 1365,
  height = 768,
  frame = 1,
  more: Record<string, unknown> = {},
  mimeType = 'image/png',
): Record<string, unknown> {
  return {
    frame,
    screen: { width: 1920, height: 1080 },
    image: { width, height, mime_type: mimeType },
    omitted: false,
    region: null,
    cursor: null,
    age_ms: 0,
    settle: null,
    events: [],
    silent_ms: null,
    active_regions: [],
    ...more,
  };
}

/** Thrown by a scripted tool: answered as an MCP tool error. */
export class ToolError extends Error {
  readonly sc: Record<string, unknown>;
  readonly image: Uint8Array | null;

  constructor(sc: Record<string, unknown>, image: Uint8Array | null = null) {
    super(String(sc.code));
    this.sc = sc;
    this.image = image;
  }
}

export type Answer = Record<string, unknown> | [Record<string, unknown>, Uint8Array];
export type ScriptedTool = (args: Record<string, unknown>) => Answer;

/** A request the fake was sent. */
export interface Sent {
  readonly url: string;
  readonly method: string;
  readonly headers: Headers;
  readonly body: string;
}

function json(status: number, body: unknown, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json', ...headers } });
}

function content(image: Uint8Array | null, text: string): Record<string, unknown>[] {
  const out: Record<string, unknown>[] = [];
  if (image !== null) out.push({ type: 'image', data: Buffer.from(image).toString('base64'), mimeType: mimeOf(image) });
  out.push({ type: 'text', text });
  return out;
}

/**
 * A scripted server. `tools[name](args)` answers `tools/call` (a structuredContent, or
 * [structuredContent, image]); throwing `ToolError` answers a tool error. `rest(sent)` answers
 * `/api/v1`. Every request is in `requests`; token requests are counted in `tokens`.
 * `unauthorized` is a queue of challenges: each answers the next request but a token's with a 401.
 */
export class FakeSalsa {
  readonly requests: Sent[] = [];
  tokens = 0;
  expiresIn = 600;
  readonly tools: Record<string, ScriptedTool> = {};
  readonly calls: [string, Record<string, unknown>][] = [];
  rest: (sent: Sent) => Response = () => json(200, {});
  unauthorized: string[] = [];
  /** When set, the token endpoint answers this instead. */
  tokenAnswer: (() => Response) | null = null;

  readonly fetch = (async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = String(input);
    const sent: Sent = {
      url,
      method: init?.method ?? 'GET',
      headers: new Headers(init?.headers),
      body: typeof init?.body === 'string' ? init.body : init?.body ? await new Response(init.body).text() : '',
    };
    this.requests.push(sent);
    const { pathname } = new URL(url);
    if (pathname === '/oauth/token') {
      this.tokens += 1;
      if (this.tokenAnswer !== null) return this.tokenAnswer();
      return json(200, { access_token: `tok-${this.tokens}`, token_type: 'DPoP', expires_in: this.expiresIn });
    }
    const challenge = this.unauthorized.shift();
    if (challenge !== undefined) {
      return json(
        401,
        { error: { code: 'unauthenticated', message: 'the access token is not valid', retryable: false } },
        { 'WWW-Authenticate': challenge },
      );
    }
    if (pathname === '/mcp') return this.#mcp(sent);
    return this.rest(sent);
  }) as typeof fetch;

  #mcp(sent: Sent): Response {
    const msg = JSON.parse(sent.body) as { id: number; method: string; params: Record<string, unknown> };
    let result: Record<string, unknown>;
    if (msg.method === 'tools/list') {
      result = { tools: Object.keys(this.tools).map((name) => ({ name, description: name, inputSchema: { type: 'object', properties: {} } })) };
    } else if (msg.method === 'server/discover') {
      result = { serverInfo: { name: 'salsa' } };
    } else if (msg.method === 'tools/call') {
      const name = msg.params.name as string;
      const args = msg.params.arguments as Record<string, unknown>;
      this.calls.push([name, structuredClone(args)]);
      const tool = this.tools[name];
      if (tool === undefined) return json(200, { jsonrpc: '2.0', id: msg.id, error: { code: -32602, message: `no tool ${name}` } });
      try {
        const answer = tool(args);
        const [sc, image] = Array.isArray(answer) ? answer : [answer, null];
        result = { content: content(image, 'ok'), structuredContent: sc };
      } catch (e) {
        if (!(e instanceof ToolError)) throw e;
        result = { content: content(e.image, `error=${String(e.sc.code)}`), structuredContent: e.sc, isError: true };
      }
    } else {
      return json(200, { jsonrpc: '2.0', id: msg.id, error: { code: -32601, message: 'no' } });
    }
    return json(200, { jsonrpc: '2.0', id: msg.id, result });
  }

  async salsa(agentFile: string, options: SalsaOptions = {}): Promise<Salsa> {
    return await Salsa.connect({ agentFile, fetch: this.fetch, ...options });
  }

  toolCalls(name: string): Record<string, unknown>[] {
    return this.calls.filter(([n]) => n === name).map(([, a]) => a);
  }
}

/** Scripts `session_open`, `observe`, `act` and `session_close` for a desktop whose step advances
 * at each act. */
export function desktopServer(fake: FakeSalsa, width = 1365, height = 768, options: { jpeg?: boolean } = {}): void {
  let n = 0;
  // With `jpeg`, every screen is a JPEG, as a busy screen's whose PNG is over max_bytes is; else an
  // observe whose max_bytes is under PLAYED_PNG_BYTES gets one.
  const shot = (shade: number, small = false): Uint8Array => (options.jpeg === true || small ? JPEG : picture(shade));
  fake.tools.session_open = (args) => {
    const image = shot(0);
    return [
      { handle: HANDLE, target: args.target, open_key: args.open_key, step: '0.1.0', observation: observation(width, height, 1, {}, mimeOf(image)) },
      image,
    ];
  };
  fake.tools.observe = (args) => {
    const step = { handle: args.handle, step: `0.${n + 1}.0` };
    const region = args.region as { width: number; height: number } | undefined;
    const small = typeof args.max_bytes === 'number' && args.max_bytes < PLAYED_PNG_BYTES;
    if (region !== undefined) {
      const image = shot(1, small);
      return [{ ...observation(region.width, region.height, 1, { region: { x: 0, y: 0 } }, mimeOf(image)), ...step }, image];
    }
    const image = shot(0, small);
    return [{ ...observation(width, height, 1, {}, mimeOf(image)), ...step }, image];
  };
  fake.tools.act = (args) => {
    n += 1;
    const sc: Record<string, unknown> = {
      actions: (args.actions as unknown[]).length,
      method_used: null,
      acknowledged: ((args.model_safety as { id: string }[] | undefined) ?? []).map((c) => ({ id: c.id })),
      step: `0.${n + 1}.${n}`,
    };
    if (args.return === 'none') return { ...sc, observation: null };
    const image = shot(n % 255);
    return [{ ...sc, observation: observation(width, height, n + 1, {}, mimeOf(image)) }, image];
  };
  fake.tools.session_close = (args) => ({ handle: args.handle, closed: true });
}

/** Makes the `nth` act sent from now on one Salsa stopped part-way: its first `at` actions ran,
 * and its result says `stopped`. */
export function stopActs(fake: FakeSalsa, at: number, nth = 1, why = 'the window changed to one where Salsa holds the rest'): void {
  const ran = fake.tools.act!;
  let sent = 0;
  fake.tools.act = (args) => {
    const out = ran(args);
    sent += 1;
    if (sent === nth) {
      const sc = Array.isArray(out) ? out[0] : out;
      sc.actions = at;
      sc.stopped = why;
    }
    return out;
  };
}
