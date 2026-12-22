// The stand-in MCP Apps host: a stand-in for claude.ai that renders Salsa's
// live view, for the e2e tests and checks by hand. Test code: plain Node 24 (type-stripped),
// no npm dependency.
//
//   node web/tests/apps-host/serve.ts --state DIR [--dev-bin BIN] [--port P]
//
// BIN is `salsa-dev`: by default this checkout's `target/debug/salsa-dev`, else its release
// build, else the one on PATH (the dev shell has none there).
// DIR is a `salsa serve --dev` state directory: its `dev-agent.json` (whose `url` names the
// server) and `tls/cert.pem`. It prints `apps-host: http://127.0.0.1:P/` and serves:
// - the host page, on http://127.0.0.1:P/ (host.html, host.js);
// - the sandbox proxy, on http://localhost:P+1/sandbox.html, another origin, with a
//   Content-Security-Policy header built from the resource's `_meta.ui.csp` (`?csp=`) as the MCP
//   Apps spec's "CSP Construction from Metadata" does;
// - POST /mcp on the host's origin, forwarded to the server's /mcp as the dev agent: a token from
//   `salsa-dev agent token`, kept until it is refused, and a fresh DPoP proof per request from
//   `salsa-dev agent headers`. The MCP headers come from the JSON-RPC body.

import { execFile } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { type IncomingMessage, type Server, type ServerResponse, createServer } from 'node:http';
import { request as httpsRequest } from 'node:https';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));

function arg(name: string): string | undefined {
  const i = process.argv.indexOf(name);
  return i >= 0 ? process.argv[i + 1] : undefined;
}

const state = arg('--state');
if (state === undefined) {
  console.error('usage: serve.ts --state DIR [--dev-bin BIN] [--port P]');
  process.exit(2);
}
const built = ['debug', 'release']
  .map((profile) => path.join(HERE, '..', '..', '..', 'target', profile, 'salsa-dev'))
  .find((bin) => existsSync(bin));
const devBin = arg('--dev-bin') ?? built ?? 'salsa-dev';
const agentFile = path.join(state, 'dev-agent.json');
const agent = JSON.parse(readFileSync(agentFile, 'utf8')) as { url: string };
const server = agent.url.replace(/\/+$/, '');
const mcpUrl = `${server}/mcp`;
const ca = readFileSync(path.join(state, 'tls', 'cert.pem'));

/** Runs `salsa-dev ARGS…`: its stdout. */
function dev(args: string[]): Promise<string> {
  return new Promise((resolve, reject) => {
    execFile(devBin, args, { encoding: 'utf8', timeout: 30_000 }, (error, stdout, stderr) => {
      if (error !== null) reject(new Error(`salsa-dev ${args[0]} ${args[1]}: ${stderr || error.message}`));
      else resolve(stdout);
    });
  });
}

let token: string | null = null;

async function freshToken(): Promise<string> {
  const out = JSON.parse(await dev(['agent', 'token', '--agent-file', agentFile])) as { status: number; body: unknown };
  const body = (typeof out.body === 'string' ? JSON.parse(out.body) : out.body) as { access_token?: string };
  if (out.status !== 200 || typeof body.access_token !== 'string') {
    throw new Error(`the token request answered ${out.status}`);
  }
  return body.access_token;
}

/** `Authorization` and `DPoP` for a POST to /mcp. */
async function authHeaders(): Promise<Record<string, string>> {
  token ??= await freshToken();
  const out = await dev(['agent', 'headers', '--agent-file', agentFile, '--method', 'POST', '--url', mcpUrl, '--token', token]);
  const headers: Record<string, string> = {};
  for (const line of out.split('\n')) {
    const at = line.indexOf(': ');
    if (at > 0) headers[line.slice(0, at)] = line.slice(at + 2);
  }
  return headers;
}

/** A header's value by MCP's rule: as it is, or `=?base64?…?=` outside printable ASCII. */
function headerValue(v: string): string {
  return /^[\x20-\x7e]*$/.test(v) && v === v.trim() ? v : `=?base64?${Buffer.from(v).toString('base64')}?=`;
}

function post(body: string, headers: Record<string, string>): Promise<{ status: number; body: string }> {
  return new Promise((resolve, reject) => {
    const req = httpsRequest(mcpUrl, { method: 'POST', headers, ca }, (res) => {
      const chunks: Buffer[] = [];
      res.on('data', (c: Buffer) => chunks.push(c));
      res.on('end', () => resolve({ status: res.statusCode ?? 0, body: Buffer.concat(chunks).toString('utf8') }));
    });
    req.on('error', reject);
    req.end(body);
  });
}

/** Forwards one JSON-RPC request to the server's /mcp; a refused token is replaced once. */
async function forward(body: string): Promise<{ status: number; body: string }> {
  const message = JSON.parse(body) as { method?: string; params?: { name?: string; arguments?: { handle?: unknown } } };
  const mcp: Record<string, string> = {
    'content-type': 'application/json',
    accept: 'application/json, text/event-stream',
    'mcp-protocol-version': '2026-07-28',
    'mcp-method': String(message.method ?? ''),
  };
  if (typeof message.params?.name === 'string') mcp['mcp-name'] = headerValue(message.params.name);
  const handle = message.params?.arguments?.handle;
  if (typeof handle === 'string') mcp['mcp-param-handle'] = headerValue(handle);
  let answer = await post(body, { ...mcp, ...(await authHeaders()) });
  if (answer.status === 401) {
    token = null;
    answer = await post(body, { ...mcp, ...(await authHeaders()) });
  }
  return answer;
}

/** The CSP a host builds from a resource's `_meta.ui.csp` (MCP Apps, "CSP Construction from
 * Metadata"): only `connectDomains` and `resourceDomains` widen it. */
export function cspFor(csp: { connectDomains?: string[]; resourceDomains?: string[] }): string {
  const clean = (list: unknown) =>
    (Array.isArray(list) ? list : []).filter((d): d is string => typeof d === 'string' && /^[a-z]+:\/\/[^\s;,'"]+$/i.test(d));
  const connect = clean(csp.connectDomains);
  const resources = clean(csp.resourceDomains);
  const res = resources.length > 0 ? ` ${resources.join(' ')}` : '';
  return [
    "default-src 'none'",
    `script-src 'self' 'unsafe-inline'${res}`,
    `style-src 'self' 'unsafe-inline'${res}`,
    `connect-src 'self'${connect.length > 0 ? ` ${connect.join(' ')}` : ''}`,
    `img-src 'self' data:${res}`,
    `font-src 'self'${res}`,
    `media-src 'self' data:${res}`,
    "frame-src 'none'",
    "object-src 'none'",
    "base-uri 'self'",
  ].join('; ');
}

function send(res: ServerResponse, status: number, type: string, body: string | Buffer, headers: Record<string, string> = {}): void {
  res.writeHead(status, { 'content-type': type, 'cache-control': 'no-store', ...headers });
  res.end(body);
}

function file(name: string): Buffer {
  return readFileSync(path.join(HERE, name));
}

function readBody(req: IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    req.on('data', (c: Buffer) => chunks.push(c));
    req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    req.on('error', reject);
  });
}

const given = arg('--port') === undefined ? undefined : Number(arg('--port'));
// Set by listen(): the host's port P, the proxy's P+1.
let port = 0;
let proxyOrigin = '';

const host = createServer((req, res) => {
  void (async () => {
    const url = new URL(req.url ?? '/', `http://127.0.0.1:${port}`);
    try {
      if (req.method === 'GET' && url.pathname === '/') {
        const page = file('host.html').toString('utf8').replace('__PROXY_ORIGIN__', proxyOrigin);
        send(res, 200, 'text/html; charset=utf-8', page);
      } else if (req.method === 'GET' && url.pathname === '/host.js') {
        send(res, 200, 'text/javascript; charset=utf-8', file('host.js'));
      } else if (req.method === 'POST' && url.pathname === '/mcp') {
        const answer = await forward(await readBody(req));
        send(res, answer.status, 'application/json', answer.body);
      } else {
        send(res, 404, 'text/plain', 'not found');
      }
    } catch (e) {
      send(res, 502, 'text/plain', e instanceof Error ? e.message : String(e));
    }
  })();
});

const proxy = createServer((req, res) => {
  const url = new URL(req.url ?? '/', proxyOrigin);
  if (req.method === 'GET' && url.pathname === '/sandbox.html') {
    let csp: { connectDomains?: string[]; resourceDomains?: string[] } = {};
    try {
      csp = JSON.parse(url.searchParams.get('csp') ?? '{}') as typeof csp;
    } catch {
      csp = {};
    }
    send(res, 200, 'text/html; charset=utf-8', file('sandbox.html'), { 'content-security-policy': cspFor(csp) });
  } else {
    send(res, 404, 'text/plain', 'not found');
  }
});

/** Whether `server` listens on `address`:`p` now: false when the port is in use. */
function listenOn(server: Server, p: number, address: string): Promise<boolean> {
  return new Promise((resolve, reject) => {
    const failed = (e: NodeJS.ErrnoException) => (e.code === 'EADDRINUSE' ? resolve(false) : reject(e));
    server.once('error', failed);
    server.listen(p, address, () => {
      server.off('error', failed);
      resolve(true);
    });
  });
}

/** The host on P and the proxy on P+1: P is --port's, else one picked below the kernel's ephemeral
 * range (where no connection's source port takes it) and bound here, not picked and let go; a
 * pair whose port another process has is let go, and another is picked. */
async function listen(): Promise<void> {
  let low = 0;
  try {
    low = Number(readFileSync('/proc/sys/net/ipv4/ip_local_port_range', 'utf8').trim().split(/\s+/)[0]);
  } catch {
    // Not Linux.
  }
  const top = Number.isInteger(low) && low > 21_000 ? low - 1 : 50_000;
  for (let i = 0; i < 50; i++) {
    const p = given ?? 20_000 + Math.floor(Math.random() * (top - 20_000));
    if (await listenOn(host, p, '127.0.0.1')) {
      if (await listenOn(proxy, p + 1, '127.0.0.1')) {
        port = p;
        proxyOrigin = `http://localhost:${p + 1}`;
        return;
      }
      await new Promise((r) => host.close(r));
    }
    if (given !== undefined) throw new Error(`apps-host: port ${given} or ${given + 1} is in use`);
  }
  throw new Error('apps-host: no two free ports');
}

await listen();
// localhost is both of the loopback addresses: the proxy answers on each.
const v6 = createServer((req, res) => proxy.emit('request', req, res));
v6.on('error', () => {});
v6.listen(port + 1, '::1');
console.log(`apps-host: http://127.0.0.1:${port}/`);

for (const signal of ['SIGINT', 'SIGTERM'] as const) {
  process.on(signal, () => {
    host.close();
    proxy.close();
    process.exit(0);
  });
}
