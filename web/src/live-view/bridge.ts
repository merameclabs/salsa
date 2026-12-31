// The MCP Apps bridge, as a view (SEP-1865, 2026-01-26): JSON-RPC 2.0 over
// postMessage with the window's parent, the host or its sandbox proxy.
//
// - A message is taken only if `event.source` is `window.parent` and it is a JSON-RPC 2.0 object.
// - `ui/initialize` goes to the parent with target origin `*`; the origin its answer came from is
//   pinned, every later message goes to that origin only, and messages from any other are
//   ignored.
// - Then `ui/notifications/initialized`; the host sends the call's `tool-input` and `tool-result`.
// - The view sends `tools/call` and `ui/open-link` requests and `size-changed` notifications, and
//   answers `ui/resource-teardown` (after closing what it holds) and `ping` with `{}`.

export const PROTOCOL_VERSION = '2026-01-26';

/** What the bridge needs of the window: its parent, and its message events. */
export interface BridgeWindow {
  readonly parent: unknown;
  addEventListener(type: 'message', listener: (event: MessageEvent) => void): void;
}

/** A target the bridge posts to: the parent window. */
interface Poster {
  postMessage(message: unknown, targetOrigin: string): void;
}

/** What `ui/initialize` answered. */
export interface HostInfo {
  protocolVersion?: string;
  hostInfo?: { name?: string; version?: string };
  hostCapabilities?: { openLinks?: unknown; serverTools?: unknown; serverResources?: unknown };
  hostContext?: Record<string, unknown>;
}

/** A JSON-RPC error from the host. */
export class BridgeError extends Error {
  readonly code: number;

  constructor(code: number, message: string) {
    super(message);
    this.code = code;
  }
}

export interface BridgeHandlers {
  /** The host's context: `ui/initialize`'s answer's `hostContext`, then what each
   * `ui/notifications/host-context-changed` says has changed (its `theme`, `light` or `dark`). */
  hostContext?(context: Record<string, unknown>): void;
  /** `ui/notifications/tool-input`'s `arguments`. */
  toolInput?(args: Record<string, unknown>): void;
  /** `ui/notifications/tool-result`: the `CallToolResult`. */
  toolResult?(result: Record<string, unknown>): void;
  /** `ui/resource-teardown`: the view closes what it holds; then the bridge answers `{}`. */
  teardown?(): void | Promise<void>;
}

type Pending = { resolve(value: unknown): void; reject(error: Error): void };

export type Json = Record<string, unknown>;

export function isObject(v: unknown): v is Json {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

export class Bridge {
  readonly #win: BridgeWindow;
  readonly #handlers: BridgeHandlers;
  readonly #pending = new Map<number, Pending>();
  #nextId = 1;
  /** `ui/initialize`'s id: only its answer pins the origin. */
  #initId: number | null = null;
  /** The origin that answered `ui/initialize`: every later message goes there only. */
  #origin: string | null = null;
  #host: HostInfo | null = null;

  constructor(win: BridgeWindow, handlers: BridgeHandlers) {
    this.#win = win;
    this.#handlers = handlers;
    win.addEventListener('message', (event) => this.#receive(event));
  }

  /** The pinned origin, once the host answered. */
  get origin(): string | null {
    return this.#origin;
  }

  get host(): HostInfo | null {
    return this.#host;
  }

  /** `ui/initialize`, then `ui/notifications/initialized`: what the host answered. */
  async initialize(version: string): Promise<HostInfo> {
    const answer = await this.request('ui/initialize', {
      appInfo: { name: 'salsa-live-view', version },
      appCapabilities: { availableDisplayModes: ['inline'] },
      protocolVersion: PROTOCOL_VERSION,
    });
    this.#host = isObject(answer) ? (answer as HostInfo) : {};
    if (isObject(this.#host.hostContext)) this.#handlers.hostContext?.(this.#host.hostContext);
    this.notify('ui/notifications/initialized', {});
    return this.#host;
  }

  /** A request to the host: its result, or a `BridgeError`. */
  request(method: string, params: Json): Promise<unknown> {
    const id = this.#nextId++;
    if (method === 'ui/initialize') this.#initId = id;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      this.#post({ jsonrpc: '2.0', id, method, params });
    });
  }

  notify(method: string, params: Json): void {
    this.#post({ jsonrpc: '2.0', method, params });
  }

  /** `tools/call` through the host. */
  callTool(name: string, args: Json): Promise<unknown> {
    return this.request('tools/call', { name, arguments: args });
  }

  /** Before the host answered `ui/initialize`, only that request goes, to any origin. */
  #post(message: Json): void {
    const parent = this.#win.parent as Poster | null;
    if (parent === null || typeof parent.postMessage !== 'function') return;
    if (this.#origin === null) {
      if (message.method !== 'ui/initialize') return;
      parent.postMessage(message, '*');
      return;
    }
    parent.postMessage(message, this.#origin);
  }

  #receive(event: MessageEvent): void {
    if (event.source !== this.#win.parent) return;
    const m: unknown = event.data;
    if (!isObject(m) || m.jsonrpc !== '2.0') return;
    if (this.#origin !== null && event.origin !== this.#origin) return;
    if ('id' in m && !('method' in m)) {
      this.#answer(m, event.origin);
      return;
    }
    // Requests and notifications only from the pinned origin.
    if (this.#origin === null || typeof m.method !== 'string') return;
    const params = isObject(m.params) ? m.params : {};
    if ('id' in m && (typeof m.id === 'number' || typeof m.id === 'string')) {
      void this.#serve(m.id, m.method);
      return;
    }
    if (m.method === 'ui/notifications/tool-input') {
      this.#handlers.toolInput?.(isObject(params.arguments) ? params.arguments : {});
    } else if (m.method === 'ui/notifications/tool-result') {
      this.#handlers.toolResult?.(params);
    } else if (m.method === 'ui/notifications/host-context-changed') {
      this.#handlers.hostContext?.(params);
    }
  }

  #answer(m: Json, origin: string): void {
    const id = m.id;
    if (typeof id !== 'number') return;
    const pending = this.#pending.get(id);
    if (pending === undefined) return;
    // The answer to ui/initialize pins its origin; before it, nothing else was sent, so no
    // other answer is one.
    if (this.#origin === null) {
      if (id !== this.#initId) return;
      this.#origin = origin;
    }
    this.#pending.delete(id);
    if (isObject(m.error)) {
      const code = typeof m.error.code === 'number' ? m.error.code : -32603;
      const message = typeof m.error.message === 'string' ? m.error.message : 'the host refused';
      pending.reject(new BridgeError(code, message));
    } else {
      pending.resolve(m.result);
    }
  }

  async #serve(id: number | string, method: string): Promise<void> {
    if (method === 'ui/resource-teardown') {
      try {
        await this.#handlers.teardown?.();
      } finally {
        this.#post({ jsonrpc: '2.0', id, result: {} });
      }
      return;
    }
    if (method === 'ping') {
      this.#post({ jsonrpc: '2.0', id, result: {} });
      return;
    }
    this.#post({ jsonrpc: '2.0', id, error: { code: -32601, message: `${method} isn't served` } });
  }
}
