// @salsa/sdk: Salsa from TypeScript on Node, as an agent file's principal. `Run`, a task for an
// agent Salsa runs; `Desktop`, a desktop session an agent loop of yours drives; and beneath them the
// whole API, over REST (`salsa.api`, @salsa/api's client) and MCP (`salsa.mcp`). It is the Python
// SDK, sdk/python, in TypeScript, without its vendor adapters.
//
//     import { Salsa } from '@salsa/sdk';
//
//     const salsa = await Salsa.connect(); // $SALSA_AGENT_FILE, or salsa serve --dev's dev-agent.json
//     const run = await salsa.startRun('Which kernel does this machine run?', { target: 'dev-ssh' });
//     console.log(await run.result());

import { type Api, type EmbedTicket, type RunRequest, createApi } from '@salsa/api';

import { loadAgentFile, locate } from './auth.ts';
import { Desktop, type DesktopOptions } from './desktop.ts';
import { SalsaError } from './errors.ts';
import { httpsFetch } from './https.ts';
import { Mcp } from './mcp.ts';
import { RUN_WAIT_MS, Run, type StartRunOptions, start } from './run.ts';
import { type TicketOptions, ticketBody } from './ticket.ts';
import { Transport } from './transport.ts';

export type { Api, Run as RunInfo, RunEvent } from '@salsa/api';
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
export { Run, type FollowOptions, type ResultOptions, type StartRunOptions } from './run.ts';
export type { TicketOptions } from './ticket.ts';
export { readWebhook, type WebhookMessage } from './webhook.ts';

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
  /** The REST client (@salsa/api's `Api`): a method per operation. */
  readonly api: Api;
  /** Salsa's MCP tools. */
  readonly mcp: Mcp;
  readonly #transport: Transport;
  readonly #runWaitMs: number;
  readonly #close: () => void;

  private constructor(transport: Transport, timeoutMs: number, close: () => void) {
    this.#transport = transport;
    // A read that waits for a run's event ends well within a request's limit.
    this.#runWaitMs = Math.min(RUN_WAIT_MS, timeoutMs / 2);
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
    const timeoutMs = options.timeoutMs ?? 60_000;
    const transport = new Transport(agent, {
      dev: found.dev,
      url: options.url,
      timeoutMs,
      fetch: options.fetch ?? own!.fetch,
    });
    return new Salsa(transport, timeoutMs, () => own?.close());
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

  /** Gives an agent `task` on `options.target` (or on several), and resolves to its `Run`, started.
   * With `options.skill`, the task may be empty. A start whose answer doesn't come is sent again for
   * half a minute, and never starts a second run: each has a key (`options.startKey`). */
  async startRun(task: string, options: StartRunOptions): Promise<Run> {
    const { target, provider, skill, inputs, startKey } = options;
    const body: RunRequest = {
      ...(typeof target === 'string' ? { target } : { targets: [...target] }),
      ...(task !== '' || skill === undefined ? { task } : {}),
      ...(provider === undefined ? {} : { provider }),
      ...(skill === undefined ? {} : { skill }),
      ...(inputs === undefined ? {} : { inputs: { ...inputs } }),
    };
    return new Run(this.api, await start(this.api, body, startKey), this.#runWaitMs);
  }

  /** The run `id` of yours, going or ended, from its first event. */
  async run(id: string): Promise<Run> {
    const newest = await this.api.runEvents(id, { after: Number.MAX_SAFE_INTEGER });
    return new Run(this.api, newest.run, this.#runWaitMs);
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

  /** The ticket a page of yours asked for, to show a session (the embedder's guide): `request` is
   * what `@salsa/client` or `@salsa/elements` gave the page's `tickets` function, and the answer
   * is what that function resolves to. A target or a session `options` doesn't name rejects with
   * `SalsaError` `forbidden`, without asking Salsa. */
  async ticket(request: unknown, options: TicketOptions): Promise<EmbedTicket> {
    return this.api.embedTicket(ticketBody(request, options));
  }

  /** Ends the connections it keeps open. */
  close(): void {
    this.#close();
  }

  [Symbol.dispose](): void {
    this.close();
  }
}
