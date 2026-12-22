// A `fetch` over `node:https`, so that the agent file's `ca_file` can be the only trust anchors:
// Node's own `fetch` takes no CA of a request's own.

import { readFileSync } from 'node:fs';
import { Agent, request } from 'node:https';

/** A `fetch` for HTTPS URLs that trusts exactly `caFile`'s certificates when given (the system's
 * otherwise), and keeps connections open between requests; `close` ends them. */
export function httpsFetch(caFile: string | null): { fetch: typeof fetch; close: () => void } {
  const agent = new Agent({ keepAlive: true, ...(caFile === null ? {} : { ca: readFileSync(caFile) }) });
  const send = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = new URL(input instanceof Request ? input.url : String(input));
    if (url.protocol !== 'https:') throw new TypeError(`only https URLs are fetched, not ${url.protocol}`);
    const headers: Record<string, string> = {};
    new Headers(init?.headers).forEach((value, name) => {
      headers[name] = value;
    });
    const body = await bytesOf(init?.body);
    if (body !== null) headers['content-length'] = String(body.byteLength);
    const signal = init?.signal ?? null;
    signal?.throwIfAborted();
    return await new Promise<Response>((resolve, reject) => {
      const req = request(url, { method: init?.method ?? 'GET', headers, agent }, (res) => {
        const chunks: Buffer[] = [];
        res.on('data', (chunk: Buffer) => chunks.push(chunk));
        res.on('error', reject);
        res.on('end', () => {
          const status = res.statusCode ?? 0;
          const answer = new Headers();
          for (const [name, value] of Object.entries(res.headers)) {
            if (value === undefined) continue;
            for (const one of Array.isArray(value) ? value : [value]) answer.append(name, one);
          }
          const nobody = status === 204 || status === 205 || status === 304;
          resolve(new Response(nobody ? null : Buffer.concat(chunks), { status, headers: answer }));
        });
      });
      const abort = () => req.destroy(signal?.reason instanceof Error ? signal.reason : new DOMException('aborted', 'AbortError'));
      signal?.addEventListener('abort', abort, { once: true });
      req.on('close', () => signal?.removeEventListener('abort', abort));
      req.on('error', reject);
      req.end(body ?? undefined);
    });
  };
  return { fetch: send as typeof fetch, close: () => agent.destroy() };
}

async function bytesOf(body: BodyInit | null | undefined): Promise<Uint8Array | null> {
  if (body === null || body === undefined) return null;
  if (typeof body === 'string') return new TextEncoder().encode(body);
  if (body instanceof Uint8Array) return body;
  if (body instanceof ArrayBuffer) return new Uint8Array(body);
  if (body instanceof URLSearchParams) return new TextEncoder().encode(body.toString());
  return new Uint8Array(await new Response(body).arrayBuffer());
}
