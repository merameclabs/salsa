// @salsa/sdk: Salsa from TypeScript on Node. The agent API as an agent file's principal, over
// REST (`salsa.api`, @salsa/api's client) and MCP (`salsa.mcp`), and `Desktop`, a desktop session
// an agent loop drives (the Python SDK's, sdk/python, in TypeScript; no vendor adapters).
//
//     import { Salsa } from '@salsa/sdk';
//
//     const salsa = await Salsa.connect(); // $SALSA_AGENT_FILE, or salsa serve --dev's dev-agent.json
//     const desk = await salsa.openDesktop('dev-vnc');

import { type Api, createApi } from '@salsa/api';

import { loadAgentFile, locate } from './auth.ts';
import { Desktop, type DesktopOptions } from './desktop.ts';
import { SalsaError } from './errors.ts';
import { httpsFetch } from './https.ts';
import { Mcp } from './mcp.ts';
import { Transport } from './transport.ts';

export { ApiError } from '@salsa/api';
export type { Api } from '@salsa/api';
export { Key, locate, loadAgentFile, parseServer, type AgentFile, type PublicJwk, type Server } from './auth.ts';
export {
  Desktop,
  MAX_ACTIONS,
  MAX_ONE_WAIT_MS,
  MAX_TYPE,
  MAX_WAIT_MS,
  Screenshot,
  planActs,
  type Action,
  type ActOptions,
  type ActOutcome,
  type ActStatus,
  type DesktopOptions,
} from './desktop.ts';
export { SalsaError, type Image, type SalsaErrorInit } from './errors.ts';
export { CLIENT_NAME, Mcp, PROTOCOL_VERSION, type Tool, type ToolResult } from './mcp.ts';

/** The SDK's version: MCP's `clientInfo` names it. */
export const VERSION = '0.1.0';
const INSPECT = Symbol.for('nodejs.util.inspect.custom');

/** How `Salsa.connect` finds and reaches the server. */
export interface SalsaOptions {
  /** The agent file; else `$SALSA_AGENT_FILE`, else `dev-agent.json` in `stateDir`, in
   * `$SALSA_STATE_DIR`, in `$XDG_STATE_HOME/salsa`, in `~/.local/state/salsa`. */
  readonly agentFile?: string;
  readonly stateDir?: string;
  /** Overrides the agent file's `url`. */
  readonly url?: string;
  /** Each request's limit, in milliseconds: a minute by default. */
  readonly timeoutMs?: number;
  /** What sends each request: by default, HTTPS that trusts exactly the agent file's `ca_file`
   * when it names one. Tests pass a stand-in. */
  readonly fetch?: typeof fetch;
}

/** What `Salsa.openDesktop` takes besides the target. */
export interface OpenDesktopOptions extends DesktopOptions {
  /** The screenshots' size: the screen fitted into it, its aspect kept. 1366 × 768 by default. */
  readonly image?: { readonly width: number; readonly height: number };
  /** Reuses the session this key opened (a fresh key by default). */
  readonly openKey?: string;
  /** How long the session may idle before Salsa suspends it. */
  readonly idleTtlMs?: number;
}

/** A connection to `salsa serve` as an agent file's principal. */
export class Salsa {
  /** The REST client (@salsa/api's `Api`): a method per operation. Its refusals are `ApiError`s. */
  readonly api: Api;
  /** Salsa's MCP tools. */
  readonly mcp: Mcp;
  readonly #transport: Transport;
  readonly #close: () => void;

  private constructor(transport: Transport, close: () => void) {
    this.#transport = transport;
    this.#close = close;
    this.api = createApi({ baseUrl: `${transport.url}/api/v1`, fetch: transport.fetch });
    this.mcp = new Mcp(transport, VERSION);
  }

  /** Reads the agent file and its key (a missing or bad one rejects with `SalsaError`
   * `agent_file`). Nothing is sent until the first call. */
  static async connect(options: SalsaOptions = {}): Promise<Salsa> {
    const found = locate(options.agentFile, options.stateDir);
    const agent = await loadAgentFile(found.path, found.dev, options.url);
    const own = options.fetch === undefined ? httpsFetch(agent.caFile) : null;
    const transport = new Transport(agent, {
      dev: found.dev,
      url: options.url,
      timeoutMs: options.timeoutMs ?? 60_000,
      fetch: options.fetch ?? own!.fetch,
    });
    return new Salsa(transport, () => own?.close());
  }

  [INSPECT](): string {
    return `Salsa(url=${JSON.stringify(this.url)}, principal=${JSON.stringify(this.#transport.principal)})`;
  }

  /** The server's URL. */
  get url(): string {
    return this.#transport.url;
  }

  /** Whether the last REST answer carried `Salsa-Resumed: true`: its session had idled out and
   * was reconnected, and this is the first success since (an MCP result's `resumed` says it there). */
  get lastResumed(): boolean {
    return this.#transport.lastResumed;
  }

  /** The wall time spent inside HTTP requests to the server, token requests included, in seconds. */
  get httpSeconds(): number {
    return this.#transport.httpSeconds;
  }

  /** Opens (or reuses, by `openKey`) a desktop session on `target` over MCP. A target that isn't
   * a desktop rejects with `SalsaError` `invalid_request` (its session closed). */
  async openDesktop(target: string, options: OpenDesktopOptions = {}): Promise<Desktop> {
    const image = options.image ?? { width: 1366, height: 768 };
    const args: Record<string, unknown> = {
      target,
      open_key: options.openKey ?? `salsa-sdk-${Buffer.from(crypto.getRandomValues(new Uint8Array(8))).toString('hex')}`,
      image: { width: image.width, height: image.height },
    };
    if (options.runId !== undefined) args.run_id = options.runId;
    if (options.idleTtlMs !== undefined) args.idle_ttl_ms = options.idleTtlMs;
    const opened = await this.mcp.call('session_open', args);
    if (!Desktop.isDesktop(opened)) {
      await this.mcp.call('session_close', { handle: opened.structured.handle }).catch(() => undefined);
      throw new SalsaError('invalid_request', `the target ${JSON.stringify(target)} isn't a desktop: its session has no screen`);
    }
    return new Desktop(this.mcp, opened, options);
  }

  /** Ends the connections it keeps open. */
  close(): void {
    this.#close();
  }

  [Symbol.dispose](): void {
    this.close();
  }
}
