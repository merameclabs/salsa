// The MCP client: Salsa's `/mcp`, stateless MCP 2026-07-28, one JSON-RPC message per HTTPS
// request, with the same DPoP auth as REST (the Python SDK's mcp.py).
//
// Every request carries `MCP-Protocol-Version`, `Mcp-Method`, and for `tools/call` `Mcp-Name` and
// `Mcp-Param-Handle` (when the arguments name a handle), and `params._meta` with the protocol
// version, empty client capabilities (no elicitation, so a held act answers `approval_required`),
// and the client's name. No call has a `progressToken`, so every answer is JSON.

import { type Image, SalsaError, isObject, oneLine } from './errors.ts';
import type { Transport } from './transport.ts';

export const PROTOCOL_VERSION = '2026-07-28';
export const CLIENT_NAME = 'salsa-sdk-typescript';
const INSPECT = Symbol.for('nodejs.util.inspect.custom');

/** The most bytes one `fs_read` gives. */
const MAX_READ = 1_048_576;

/** A successful `tools/call`. */
export interface ToolResult {
  /** Its `structuredContent`. */
  readonly structured: Record<string, unknown>;
  /** Its text blocks, a line each. */
  readonly text: string;
  /** Its first image, decoded, with its media type. */
  readonly image: Image | null;
  /** Whether it was the first answer for its session after the session resumed. */
  readonly resumed: boolean;
  /** Its content blocks as Salsa sent them. */
  readonly content: readonly Record<string, unknown>[];
}

/** An MCP tool, as `tools/list` describes it. */
export interface Tool {
  readonly name: string;
  readonly description?: string;
  readonly inputSchema?: Record<string, unknown>;
  readonly [member: string]: unknown;
}

function imageOf(content: readonly Record<string, unknown>[]): Image | null {
  for (const block of content) {
    if (block.type === 'image' && typeof block.data === 'string') {
      const mimeType = typeof block.mimeType === 'string' ? block.mimeType : 'image/png';
      return { data: new Uint8Array(Buffer.from(block.data, 'base64')), mimeType };
    }
  }
  return null;
}

function textOf(content: readonly Record<string, unknown>[]): string {
  return content
    .filter((b) => b.type === 'text')
    .map((b) => String(b.text ?? ''))
    .join('\n');
}

/** Salsa's MCP tools, called as the agent file's principal. */
export class Mcp {
  readonly #transport: Transport;
  readonly #version: string;
  #ids = 0;

  constructor(transport: Transport, version: string) {
    this.#transport = transport;
    this.#version = version;
  }

  [INSPECT](): string {
    return `Mcp(${this.#transport.url})`;
  }

  #meta(): Record<string, unknown> {
    return {
      'io.modelcontextprotocol/protocolVersion': PROTOCOL_VERSION,
      'io.modelcontextprotocol/clientCapabilities': {},
      'io.modelcontextprotocol/clientInfo': { name: CLIENT_NAME, version: this.#version },
      // Else a result has its text and picture alone.
      'salsa/structuredContent': true,
    };
  }

  /** One JSON-RPC request: its `result`, or a `SalsaError` (`protocol` for a JSON-RPC error or
   * an answer that isn't one; the transport's own). */
  async request(
    method: string,
    params: Record<string, unknown>,
    options: { headers?: Record<string, string>; timeoutMs?: number } = {},
  ): Promise<Record<string, unknown>> {
    this.#ids += 1;
    const body = { jsonrpc: '2.0', id: this.#ids, method, params: { ...params, _meta: this.#meta() } };
    const headers = {
      Accept: 'application/json, text/event-stream',
      'Content-Type': 'application/json',
      'MCP-Protocol-Version': PROTOCOL_VERSION,
      'Mcp-Method': method,
      ...options.headers,
    };
    const response = await this.#transport.request(
      `${this.#transport.url}/mcp`,
      { method: 'POST', headers, body: JSON.stringify(body) },
      options.timeoutMs,
    );
    const text = await response.text();
    let message: unknown = null;
    try {
      message = JSON.parse(text);
    } catch {
      // Said below.
    }
    if (response.status === 401) {
      // Refused before MCP read it (the transport renews a token once): REST's error envelope.
      const challenge = oneLine(response.headers.get('www-authenticate') ?? '');
      const error = isObject(message) && isObject(message.error) ? message.error : {};
      const code = typeof error.code === 'string' ? error.code : 'unauthenticated';
      throw new SalsaError(code, String(error.message ?? '') || challenge, { status: 401, data: { www_authenticate: challenge } });
    }
    if (!isObject(message)) {
      throw new SalsaError('protocol', `the MCP answer (HTTP ${response.status}) isn't a JSON-RPC message: ${oneLine(text, 200)}`, {
        status: response.status,
      });
    }
    const error = message.error;
    if (isObject(error)) {
      throw new SalsaError('protocol', `${String(error.code)}: ${oneLine(String(error.message ?? ''))}`, { status: response.status, data: error });
    }
    const result = message.result;
    if (!isObject(result)) throw new SalsaError('protocol', `the MCP answer (HTTP ${response.status}) has no result`, { status: response.status });
    return result;
  }

  /** `server/discover`. */
  async discover(): Promise<Record<string, unknown>> {
    return await this.request('server/discover', {});
  }

  /** `tools/list`'s tools. */
  async listTools(): Promise<Tool[]> {
    const tools = (await this.request('tools/list', {})).tools;
    return Array.isArray(tools) ? tools.filter((t): t is Tool => isObject(t) && typeof t.name === 'string') : [];
  }

  /** `tools/call`: its result as Salsa sent it (`content`, `structuredContent`, `isError`), a
   * tool error included. */
  async callRaw(tool: string, args: Record<string, unknown>, options: { timeoutMs?: number } = {}): Promise<Record<string, unknown>> {
    const headers: Record<string, string> = { 'Mcp-Name': tool };
    if (typeof args.handle === 'string') headers['Mcp-Param-Handle'] = args.handle;
    return await this.request('tools/call', { name: tool, arguments: args }, { headers, ...options });
  }

  /** `tools/call`: the result, or its tool error as a `SalsaError` (`data` its
   * `structuredContent`, `image` its image). An `fs_read` with no `limit` asks for as much as one
   * call gives, 1 MiB (/mcp's own default is 20,000 bytes); `truncated` says if it goes on. */
  async call(tool: string, args: Record<string, unknown>, options: { timeoutMs?: number } = {}): Promise<ToolResult> {
    const result = await this.callRaw(tool, tool === 'fs_read' ? { limit: MAX_READ, ...args } : args, options);
    const content = Array.isArray(result.content) ? result.content.filter(isObject) : [];
    const structured = isObject(result.structuredContent) ? result.structuredContent : {};
    const text = textOf(content);
    const image = imageOf(content);
    if (result.isError === true) {
      const code = typeof structured.code === 'string' ? structured.code : 'tool_error';
      const after = structured.retry_after;
      throw new SalsaError(code, String(structured.message || text), {
        retryable: structured.retryable === true,
        retryAfter: typeof after === 'number' ? after : null,
        data: structured,
        image,
      });
    }
    return { structured, text, image, resumed: structured.resumed === true, content };
  }
}
